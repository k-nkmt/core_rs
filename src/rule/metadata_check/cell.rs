//! `Rule Type: Value Check against Define XML Variable` and
//! `Value Check against Library Metadata` — the cell runtimes. Each
//! raw table column becomes, per original batch, a projected batch of
//! `(variable_name, variable_value, row_number)`. The shared
//! plan/evaluator machinery scans the projection; findings carry the
//! scanned variable's name and keep the original row coordinates.

use super::*;
use crate::operations::{CtCondition, matching_codelists_for_code};
use crate::operations::{
    DEFINE_VARIABLE_ATTRIBUTES, DefineAttribute, DefineLookupError, define_attribute,
};
use crate::reference::library::CtMetadata;
use crate::rule::eval::cell_rowspace::{CellRowspaceError, ScanLane, ScanUnitPreparation};
use arrow_array::{ArrayRef, Int64Array, RecordBatch, builder::StringBuilder};
use arrow_schema::SchemaRef;
use std::collections::HashMap;
use std::mem::size_of;
use std::sync::Arc;

/// `variable_name` — the scanned field's raw name, repeated.
const VARIABLE_NAME: usize = 0;
/// `variable_value` — the raw column, shared by `Arc`, never copied.
const VARIABLE_VALUE: usize = 1;
/// `row_number` — the 1-based global row, `Int64`.
const ROW_NUMBER: usize = 2;
/// Fixed projected columns in every cell batch.
const FIXED_COLUMNS: usize = 3;

pub(crate) fn validate_source_fields(
    target: DatasetEntry<'_>,
    batches: &[RecordBatch],
    fail: &dyn Fn(ExecutionStatus, RuleDiagnostic) -> RuleReport,
) -> Result<engine::TableMetadata, RuleReport> {
    let table = match engine::validate_table(batches) {
        Ok(table) => table,
        Err(error) => return Err(fail(ExecutionStatus::Error, (&error).into())),
    };
    // An explicitly supplied schema pledges the loaded table's
    // ordered field list.
    if let Some(pledged) = target.schema()
        && !engine::declared_schema_matches(batches[0].schema().as_ref(), pledged)
    {
        return Err(fail(
            ExecutionStatus::Error,
            RuleDiagnostic {
                code: "metadata_mismatch",
                message: "the target table's field list does not match the submitted schema"
                    .to_string(),
                path: None,
                line: None,
                column: None,
            },
        ));
    }
    Ok(table)
}

/// The Define cell check's source validation — the shared field
/// pledge plus the Define-submission identity: each batch's
/// `itemGroupOID`/`name` schema metadata against the entry's
/// declared attributes. The group resolution already validated the
/// identity keys; a caller that did not resolve Define reports an
/// invalid identity as a metadata input failure instead.
pub(crate) fn validate_define_source_table(
    target: DatasetEntry<'_>,
    batches: &[RecordBatch],
    fail: &dyn Fn(ExecutionStatus, RuleDiagnostic) -> RuleReport,
) -> Result<engine::TableMetadata, RuleReport> {
    let table = validate_source_fields(target, batches, fail)?;
    // The identity the dataset resolution consumed — `itemGroupOID`
    // when set, the name otherwise — is compared against every
    // loaded batch's schema metadata; an unused `name` with an OID
    // pledge never mismatches.
    let identity = match metadata::submission_item_group_oid(target) {
        Ok(Some(oid)) => Some(("itemGroupOID", oid)),
        Ok(None) => match metadata::submission_name(target) {
            Ok(name) => Some(("name", name)),
            Err(_) => None,
        },
        Err(error) => return Err(metadata_failure(error, None, fail)),
    };
    if let Some((key, pledged)) = identity {
        for batch in batches {
            if let Some(loaded) = batch.schema().metadata().get(key)
                && loaded != pledged
            {
                return Err(fail(
                    ExecutionStatus::Error,
                    RuleDiagnostic {
                        code: "metadata_mismatch",
                        message: format!(
                            "the loaded table's {key} attribute does not match the submission \
                             metadata"
                        ),
                        path: None,
                        line: None,
                        column: None,
                    },
                ));
            }
        }
    }
    Ok(table)
}

/// The shared cell scan: every original batch's columns project one
/// at a time through `project`, evaluate through the per-field
/// evaluators, and collect findings — sorted row-major within each
/// original batch — keeping the original row coordinates. The
/// slot-selected schema is the input schema handed to `project`; a
/// caller that composes a further binder projection inside `project`
/// preflights its evaluator against that final schema. Ordinary
/// physical fields are zero-fanout lanes of the reusable cell
/// rowspace executor. `field_indices` must be schema-ordered — as all
/// current callers provide — so canonical lane order is also physical
/// field order.
#[allow(clippy::too_many_arguments)]
pub(crate) fn scan_cells(
    target: DatasetEntry<'_>,
    batches: &[RecordBatch],
    fields: &arrow_schema::Fields,
    field_indices: impl IntoIterator<Item = usize> + Clone,
    evaluators: &mut [engine::TableEvaluator<'_>],
    configs: &[Vec<ResolvedOutput<'_>>],
    projected_schemas: &[SchemaRef],
    output_names: &[String],
    message: &str,
    rule_id: Option<String>,
    budget: &Budget,
    fail: &dyn Fn(ExecutionStatus, RuleDiagnostic) -> RuleReport,
    mut project: impl FnMut(
        usize,
        usize,
        ArrayRef,
        &str,
        usize,
        usize,
        &SchemaRef,
        &Budget,
    ) -> Result<(RecordBatch, WorkingPermit), EvaluationError>,
) -> RuleReport {
    let mut collector =
        match FindingCollector::new(target.id(), message, output_names, Vec::new(), None, budget) {
            Ok(collector) => collector,
            Err(error) => return fail(status_of(&error), (&error).into()),
        };

    // Ordinary cells are one zero-fanout lane per scanned physical
    // field. The lane iterator's position is both the canonical scan
    // order and the historical slot used for the evaluator, projected
    // schema, and output configuration.
    let lanes = || {
        field_indices
            .clone()
            .into_iter()
            .enumerate()
            .map(|(slot, field_index)| ScanLane {
                scan_slot: slot,
                fanout_ordinal: 0,
                field_index,
                variable_name: fields[field_index].name(),
            })
    };
    let scan = crate::rule::eval::cell_rowspace::scan_cell_rowspace(
        batches,
        lanes,
        evaluators,
        configs,
        projected_schemas,
        budget,
        &mut collector,
        |_, _, _| Ok(ScanUnitPreparation::ScanUnmasked),
        |unit, batch, schema, _, budget| {
            project(
                unit.lane.scan_slot,
                unit.lane.field_index,
                batch.column(unit.lane.field_index).clone(),
                unit.lane.variable_name,
                unit.global_base,
                unit.rows,
                schema,
                budget,
            )
        },
    );
    if let Err(error) = scan {
        return match error {
            CellRowspaceError::Evaluation(error) => fail(status_of(&error), (&error).into()),
            CellRowspaceError::Engine(failure) => {
                fail(status_of(failure.error()), engine_diagnostic(&failure))
            }
        };
    }

    record_report(rule_id, target.id(), collector)
}

/// One field's resolved Library CT binding: the variable's single
/// linked codelist code (present only when the Library variable
/// links exactly one), the conditioned codelist's submission value,
/// and the conditioned term values as the sorted candidate list.
pub(crate) struct CellLibraryField<'a> {
    /// The variable's single linked C-code — `None` when the
    /// variable is unlinked or links several codes.
    pub(crate) ccode: Option<&'a str>,
    /// The first conditioned codelist's submission value for the
    /// code — `Some` iff `eligible` (the codelist match implies it).
    pub(crate) codelist_value: Option<&'a str>,
    /// The conditioned codelists' term submission values for the
    /// code, sorted — `Some` iff `eligible`.
    pub(crate) terms: Option<Arc<SortedList>>,
}

/// Resolves `Output Variables` for one scanned field's Library
/// binding: projected columns for the three raw outputs, and the
/// field's codelist code / conditioned codelist submission value as
/// borrowed `Text` (null when unlinked or ineligible). The
/// definition validator admits no other output names.
pub(crate) fn cell_library_outputs<'a>(
    output_names: &[String],
    binding: &CellLibraryField<'a>,
) -> Vec<ResolvedOutput<'a>> {
    output_names
        .iter()
        .map(|name| match name.as_str() {
            "variable_name" => ResolvedOutput::Column(VARIABLE_NAME),
            "variable_value" => ResolvedOutput::Column(VARIABLE_VALUE),
            "row_number" => ResolvedOutput::Column(ROW_NUMBER),
            "library_variable_ccode" => ResolvedOutput::Text(binding.ccode),
            "library_variable_codelist_value" => ResolvedOutput::Text(binding.codelist_value),
            name => unreachable!("the validator admits {name:?} outputs only for known columns"),
        })
        .collect()
}

/// One linked code's conditioned codelist match — the first
/// matching body's codelist submission value plus every matching
/// body's term submission values merged into the sorted candidate
/// list — resolved through the packages' normalized C-code index.
/// `None` when no conditioned list carries `code`.
pub(crate) fn library_cell_terms<'a>(
    bodies: &'a [&'a CtMetadata],
    conditions: &'a [CtCondition],
    code: &'a str,
    budget: &Budget,
) -> Result<Option<(&'a str, Arc<SortedList>)>, EvaluationError> {
    let lists = matching_codelists_for_code(bodies, conditions, code);
    let Some(first) = lists.clone().next() else {
        return Ok(None);
    };
    let values = lists
        .flat_map(|list| list.terms().iter())
        .map(|term| term.submission_value.as_str());
    let bytes = values.clone().try_fold(
        size_of::<SortedList>() + 2 * size_of::<usize>(),
        |total, value| {
            crate::check::table_checks::checked_add(
                total,
                crate::check::table_checks::checked_add(value.len(), size_of::<String>())?,
            )
        },
    )?;
    let permit = budget.reserve_working(bytes)?;
    let mut owned = Vec::with_capacity(values.clone().count());
    owned.extend(values.map(str::to_owned));
    let list = Arc::new(SortedList::new(owned, CaseFold::Sensitive, Some(permit)));
    Ok(Some((first.submission_value.as_str(), list)))
}

/// One projected Utf8 column's exact buffer requirement: `rows + 1`
/// `i32` offsets, `payload` content bytes, and the validity bitmap —
/// each bound checked independently.
pub(crate) fn utf8_bytes(rows: usize, payload: usize) -> Option<usize> {
    rows.checked_add(1)?
        .checked_mul(size_of::<i32>())?
        .checked_add(payload)?
        .checked_add(rows.div_ceil(8))
}

/// Builds the projected cell batch's column arrays for `column`
/// (raw, shared by `Arc`): `variable_name` repeated, `variable_value`
/// borrowed, and the 1-based global `row_number`. The working
/// reservation covers every buffer plus `extra_columns` trailing Vec
/// slots — the slots a caller appending typed extras fills without
/// reallocating — before any allocation lands.
pub(crate) fn project_cell_arrays(
    column: ArrayRef,
    name: &str,
    global_base: usize,
    rows: usize,
    extra_columns: usize,
    budget: &Budget,
) -> Result<(Vec<ArrayRef>, WorkingPermit), EvaluationError> {
    let capacity = |limit: usize| EvaluationError::CapacityExceeded {
        resource: CapacityResource::WorkingSet,
        needed: usize::MAX,
        limit,
    };
    // The repeated name's Utf8 payload has the per-column i32 bound.
    let name_bytes = name
        .len()
        .checked_mul(rows)
        .filter(|bytes| *bytes <= i32::MAX as usize)
        .ok_or_else(|| capacity(i32::MAX as usize))?;
    let total = utf8_bytes(rows, name_bytes)
        .and_then(|bytes| {
            bytes.checked_add(rows.checked_mul(size_of::<i64>()).unwrap_or(usize::MAX))
        })
        .and_then(|bytes| bytes.checked_add(size_of::<RecordBatch>()))
        .and_then(|bytes| bytes.checked_add(extra_columns.checked_mul(size_of::<ArrayRef>())?))
        .ok_or_else(|| capacity(usize::MAX))?;
    let mut permit = budget.reserve_working(0)?;
    permit.grow(total)?;

    // The 1-based row cursor must stay `i64`-representable.
    let end = global_base
        .checked_add(rows)
        .filter(|end| *end <= i64::MAX as usize)
        .ok_or_else(|| capacity(i64::MAX as usize))?;
    let mut names = StringBuilder::with_capacity(rows, name_bytes);
    for _ in 0..rows {
        names.append_value(name);
    }
    let row_numbers = Int64Array::from_iter_values((global_base + 1..=end).map(|row| row as i64));
    let mut columns: Vec<ArrayRef> = Vec::with_capacity(FIXED_COLUMNS + extra_columns);
    columns.push(Arc::new(names.finish()));
    columns.push(column);
    columns.push(Arc::new(row_numbers));
    Ok((columns, permit))
}

/// Builds one projected cell batch for `column` (raw, shared by
/// `Arc`) against the caller's per-field `schema`: the base arrays
/// [`project_cell_arrays`] builds, wrapped into a `RecordBatch`.
pub(crate) fn project_column(
    column: ArrayRef,
    name: &str,
    global_base: usize,
    rows: usize,
    schema: &SchemaRef,
    budget: &Budget,
) -> Result<(RecordBatch, WorkingPermit), EvaluationError> {
    let (columns, permit) = project_cell_arrays(column, name, global_base, rows, 0, budget)?;
    let batch = RecordBatch::try_new(Arc::clone(schema), columns).map_err(|error| {
        EvaluationError::Backend {
            reason: format!("projected cell batch failed to build: {error}"),
        }
    })?;
    Ok((batch, permit))
}

/// Resolves `Output Variables` for one scanned variable —
/// `field_name` is the raw Arrow name — into [`ResolvedOutput`]
/// slots: projected columns by name, caller-resolved `$id` operation
/// outputs, and the `define_variable_*` attributes of the scanned
/// variable itself (typed `Null` when the variable or attribute is
/// absent).
pub(crate) fn resolve_cell_outputs<'a>(
    output_names: &[String],
    field_name: &str,
    define: &'a crate::reference::define_xml::DefineMetadata,
    define_dataset: &'a DefineDataset,
    operation_outputs: &HashMap<String, ResolvedOutput<'a>>,
) -> Result<Vec<ResolvedOutput<'a>>, RuleDiagnostic> {
    let mut outputs = Vec::with_capacity(output_names.len());
    let mut seen = HashSet::with_capacity(output_names.len());
    for name in output_names {
        let output = match name.as_str() {
            "variable_name" => ResolvedOutput::Column(VARIABLE_NAME),
            "variable_value" => ResolvedOutput::Column(VARIABLE_VALUE),
            "row_number" => ResolvedOutput::Column(ROW_NUMBER),
            name if name.starts_with('$') => {
                let Some(output) = operation_outputs.get(name) else {
                    return Err(output_diagnostic(format!(
                        "output variable {name:?} is not a declared operation result"
                    )));
                };
                output.clone()
            }
            name if DEFINE_VARIABLE_ATTRIBUTES.contains(&name) => {
                let attribute = match define_attribute(define, define_dataset, field_name, name) {
                    Ok(attribute) => attribute,
                    // A submitted variable absent from the group
                    // yields typed null attributes, like a left join.
                    Err(DefineLookupError::VariableNotFound) => DefineAttribute::Null,
                    Err(DefineLookupError::CodeListNotFound) => {
                        let oid = define_dataset
                            .variable_named(field_name)
                            .and_then(|variable| variable.codelist_oid())
                            .unwrap_or_default();
                        return Err(output_diagnostic(format!(
                            "variable {field_name:?} CodeListRef {oid:?} names no declared \
                                 CodeList"
                        )));
                    }
                    Err(_) => unreachable!("the attribute name is adopted"),
                };
                ResolvedOutput::Define(attribute)
            }
            _ => {
                return Err(output_diagnostic(format!(
                    "output variable {name:?} is not present in the dataset"
                )));
            }
        };
        if !seen.insert(name.clone()) {
            return Err(output_diagnostic(format!(
                "output variable {name:?} resolves to a duplicate output"
            )));
        }
        outputs.push(output);
    }
    Ok(outputs)
}

#[cfg(test)]
#[path = "cell_tests.rs"]
mod tests;
