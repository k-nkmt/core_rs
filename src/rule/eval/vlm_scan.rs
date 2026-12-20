//! `Value Check against Define XML VLM` scan driver.
//!
//! The pure Define/schema binding pieces live in
//! [`crate::rule::eval::vlm`]. This driver owns only their runtime
//! orchestration: the selected variable's physical field fans out into
//! one virtual scan lane per `ItemRef` declaration, each lane prepares
//! its where-clause applicability mask per source batch, and the
//! reusable cell-rowspace executor performs projection, evaluation,
//! masking, collection, coordinate handling, and stable row ordering.
//! Missing where columns and output-only sibling columns remain
//! `unknown_column`; a missing check-reading sibling stays absent from
//! the projection so the typed engine represents it as row-level skip.
//! An entirely inapplicable lane does not project or evaluate for that
//! batch.

use crate::check::engine;
use crate::check::table_checks;
use crate::core::budget::Budget;
use crate::core::error::{CapacityResource, EvaluationError};
use crate::reference::define_xml::ReferenceData;
use crate::rule::eval::binding::bind_check;
use crate::rule::eval::cell_rowspace::{
    CellRowspaceError, RowApplicability, ScanApplicability, ScanLane, ScanUnitPreparation,
    scan_cell_rowspace,
};
use crate::rule::eval::diagnostics::check_bind_failure;
use crate::rule::eval::operations::OperationResults;
use crate::rule::eval::vlm::{self, ValueListBinding};
use crate::rule::ir::TypedCheck;
use crate::rule::metadata_check::{cell, define_failure, resolve_define_dataset};
use crate::rule::{
    ExecutionStatus, FindingCollector, Findings, RuleDiagnostic, RuleReport, TableCache,
    engine_diagnostic, record_report, resolve_output_columns_with_absent, skip_diagnostic,
    status_of,
};
use crate::{CheckOutcome, DatasetEntry, Sensitivity};
use arrow_array::RecordBatch;
use arrow_array::builder::StringBuilder;
use arrow_schema::{DataType, Field, Schema, SchemaRef};
use std::mem::size_of;
use std::sync::Arc;

/// Evaluates one adopted `Value Check against Define XML VLM` check.
///
/// Definition references bind before the target table load. The typed
/// check is bound once against the fixed projection plus sibling
/// schema, after the physical-field and sibling/where schema gates and
/// before evaluator construction and output resolution.
#[allow(clippy::too_many_arguments)]
pub(crate) fn evaluate_vlm_scan<'a, F, E>(
    target: DatasetEntry<'_>,
    references: &ReferenceData,
    check: &TypedCheck,
    variable: &str,
    check_siblings: impl Iterator<Item = &'a str> + Clone,
    output_names: &[String],
    message: &str,
    budget: &Budget,
    cache: &mut TableCache<F>,
    fail: &dyn Fn(ExecutionStatus, RuleDiagnostic) -> RuleReport,
    rule_id: Option<String>,
) -> Result<RuleReport, E>
where
    F: FnMut(&str) -> Result<Option<Vec<RecordBatch>>, E>,
{
    let incomplete = |code: &'static str, message: String| {
        fail(
            ExecutionStatus::Incomplete,
            RuleDiagnostic {
                code,
                message,
                path: None,
                line: None,
                column: None,
            },
        )
    };
    let skip = |rule_id: Option<String>, diagnostic: RuleDiagnostic| RuleReport {
        rule_metadata: crate::RuleMetadata::default(),
        rule_id,
        dataset_id: target.id().to_string(),
        status: ExecutionStatus::Succeeded,
        outcome: Some(CheckOutcome::Skip),
        diagnostic: Some(diagnostic),
        result_permit: None,
        matched_dataset_id: None,
        findings: Findings::Record(Vec::new()),
    };
    let skip_diagnostic_named = |code: &'static str, message: String| RuleDiagnostic {
        code,
        message,
        path: None,
        line: None,
        column: None,
    };

    let name = variable;
    let _name_permit = match budget.reserve_working(name.len()) {
        Ok(permit) => permit,
        Err(error) => return Ok(fail(status_of(&error), (&error).into())),
    };
    let variable = name.to_string();

    // The Define resolution and the selected variable's value-list
    // references precede every table load.
    let define_dataset = match resolve_define_dataset(target, references) {
        Ok(dataset) => dataset,
        Err(error) => return Ok(define_failure(error, fail)),
    };
    let define = references
        .define()
        .expect("resolve_define_dataset bound the Define reference");
    let bound = match vlm::bind_value_list(define, define_dataset, &variable, budget) {
        Ok(ValueListBinding::Skip { code, message }) => {
            return Ok(skip(rule_id, skip_diagnostic_named(code, message)));
        }
        Ok(ValueListBinding::Bound(bound)) => bound,
        Err(error) => {
            let (status, diagnostic) = error.into_failure();
            return Ok(fail(status, diagnostic));
        }
    };
    let vlm::BoundItems {
        items: bound,
        range_count,
        permit: _bound_permit,
    } = bound;

    let Some(batches) = cache.get(target.id())? else {
        return Ok(incomplete(
            "missing_input",
            "the target dataset table was not provided".to_string(),
        ));
    };
    let table = match cell::validate_source_fields(target, batches, fail) {
        Ok(table) => table,
        Err(report) => return Ok(report),
    };
    let fields = batches[0].schema().fields().clone();

    // Physical absence of the selected variable remains a plain skip
    // and takes priority over every sibling/where-column failure.
    let Some(&field_index) = table.name_to_index.get(variable.as_str()) else {
        return Ok(skip(
            rule_id,
            skip_diagnostic_named(
                "no_matching_columns",
                format!("the selected variable {variable} is not a column of the submitted table"),
            ),
        ));
    };

    let siblings = match vlm::bind_siblings(
        check_siblings,
        output_names,
        target.domain(),
        &table,
        budget,
    ) {
        Ok(siblings) => siblings,
        Err(error) => {
            let (status, diagnostic) = error.into_failure();
            return Ok(fail(status, diagnostic));
        }
    };
    let vlm::SiblingColumns {
        names: siblings,
        indices: sibling_indices,
        absent_check,
        permit: _siblings_permit,
    } = siblings;

    let prepared = match vlm::prepare_items(bound, range_count, &table, budget) {
        Ok(prepared) => prepared,
        Err(error) => {
            let (status, diagnostic) = error.into_failure();
            return Ok(fail(status, diagnostic));
        }
    };
    let vlm::PreparedItems {
        items: prepared,
        permit: _prepared_permit,
    } = prepared;

    // The fixed projection plus sibling fields in first-use order.
    // Sibling arrays are borrowed by Arc at projection time; only the
    // schema/metadata slots and name copies are charged here.
    let schema_bound = (|| -> Option<usize> {
        let count = siblings.len().checked_add(4)?;
        let mut names = [
            "variable_name",
            "variable_value",
            "row_number",
            "define_vlm_ccode",
        ]
        .iter()
        .map(|name| name.len())
        .sum::<usize>();
        for &index in &sibling_indices {
            names = names.checked_add(fields[index].name().len())?;
        }
        count
            .checked_mul(
                size_of::<Field>()
                    .checked_add(size_of::<(String, usize)>())?
                    .checked_add(size_of::<DataType>())?,
            )?
            .checked_add(names.checked_mul(2)?)
            .filter(|bytes| *bytes <= isize::MAX as usize)
    })();
    let _schema_permit = match schema_bound {
        Some(bytes) => match budget.reserve_working(bytes) {
            Ok(permit) => permit,
            Err(error) => return Ok(fail(status_of(&error), (&error).into())),
        },
        None => {
            let error = table_checks::capacity();
            return Ok(fail(status_of(&error), (&error).into()));
        }
    };
    let mut projected_fields = Vec::with_capacity(4 + siblings.len());
    projected_fields.push(Field::new("variable_name", DataType::Utf8, false));
    projected_fields.push(Field::new(
        "variable_value",
        fields[field_index].data_type().clone(),
        fields[field_index].is_nullable(),
    ));
    projected_fields.push(Field::new("row_number", DataType::Int64, false));
    projected_fields.push(Field::new("define_vlm_ccode", DataType::Utf8, true));
    for &index in &sibling_indices {
        projected_fields.push(fields[index].as_ref().clone());
    }
    let projected_schema: SchemaRef = Arc::new(Schema::new(projected_fields));
    let metadata = engine::TableMetadata {
        name_to_index: projected_schema
            .fields()
            .iter()
            .enumerate()
            .map(|(index, field)| (field.name().clone(), index))
            .collect(),
        field_types: projected_schema
            .fields()
            .iter()
            .map(|field| field.data_type().clone())
            .collect(),
    };

    // There are no operations in the adopted shape, but binding still
    // goes through the typed binder once so the Plan and its diagnostics
    // are the typed pipeline's, not a reimplemented VLM copy.
    let results = OperationResults::empty();
    let plan = match bind_check(check, &results, target.domain(), &metadata, budget) {
        Ok(bound) => bound.plan().clone(),
        Err(error) => {
            let (status, diagnostic) = check_bind_failure(error);
            return Ok(fail(status, diagnostic));
        }
    };
    let evaluator = match engine::TableEvaluator::new(&plan, &metadata, budget) {
        Ok(evaluator) => evaluator,
        Err(failure) => {
            return Ok(fail(
                status_of(failure.error()),
                engine_diagnostic(&failure),
            ));
        }
    };
    let (resolved_names, outputs) = match resolve_output_columns_with_absent(
        output_names,
        target.domain(),
        &metadata,
        Sensitivity::Record,
        None,
        &absent_check,
    ) {
        Ok(resolved) => resolved,
        Err(diagnostic) => return Ok(fail(ExecutionStatus::Incomplete, diagnostic)),
    };
    let mut collector = match FindingCollector::new(
        target.id(),
        message,
        &resolved_names,
        Vec::new(),
        None,
        budget,
    ) {
        Ok(collector) => collector,
        Err(error) => return Ok(fail(status_of(&error), (&error).into())),
    };

    // One virtual lane per ItemRef declaration. The iterator is lazy,
    // so lane fan-out adds no rowspace container or untracked lane copy.
    let lanes = || {
        prepared
            .iter()
            .enumerate()
            .map(|(fanout_ordinal, _)| ScanLane {
                scan_slot: 0,
                fanout_ordinal,
                field_index,
                variable_name: variable.as_str(),
            })
    };

    let mut any_applicable = false;
    let prepare = |unit: &crate::rule::eval::cell_rowspace::ScanUnit<'_>,
                   batch: &RecordBatch,
                   budget: &Budget|
     -> Result<ScanUnitPreparation, EvaluationError> {
        let item = &prepared[unit.lane.fanout_ordinal];
        let mut item_permit = budget.reserve_working(0)?;
        item_permit.grow(
            unit.rows
                .checked_mul(size_of::<RowApplicability>())
                .filter(|bytes| *bytes <= isize::MAX as usize)
                .ok_or_else(|| EvaluationError::CapacityExceeded {
                    resource: CapacityResource::WorkingSet,
                    needed: usize::MAX,
                    limit: isize::MAX as usize,
                })?,
        )?;
        let mut mask = vec![RowApplicability::Inapplicable; unit.rows];
        let mut any = false;
        for (row, applicable) in mask.iter_mut().enumerate() {
            let mut holds = true;
            for range in &item.ranges {
                match vlm::range_matches(range, &batch.columns()[range.column_index], row) {
                    Ok(true) => {}
                    Ok(false) => {
                        holds = false;
                        break;
                    }
                    Err(error) => return Err(error),
                }
            }
            if holds {
                *applicable = RowApplicability::Applicable;
                any = true;
            }
        }
        if !any {
            return Ok(ScanUnitPreparation::Skip);
        }
        any_applicable = true;
        Ok(ScanUnitPreparation::ScanMasked(ScanApplicability::new(
            mask,
            item_permit,
        )))
    };

    let project =
        |unit: &crate::rule::eval::cell_rowspace::ScanUnit<'_>,
         batch: &RecordBatch,
         schema: &SchemaRef,
         applicability_permit: Option<&mut crate::core::budget::WorkingPermit>,
         budget: &Budget|
         -> Result<(RecordBatch, crate::core::budget::WorkingPermit), EvaluationError> {
            let rows = unit.rows;
            let item = &prepared[unit.lane.fanout_ordinal];
            let (mut columns, projected_permit) = cell::project_cell_arrays(
                batch.column(field_index).clone(),
                &variable,
                unit.global_base,
                rows,
                1 + siblings.len(),
                budget,
            )?;
            let payload = rows
                .checked_mul(item.ccode.map_or(0, str::len))
                .filter(|bytes| *bytes <= i32::MAX as usize)
                .ok_or_else(table_checks::capacity)?;
            let ccode_bytes = cell::utf8_bytes(rows, payload).ok_or_else(table_checks::capacity)?;
            // The mask and ccode reservations share one per-item owner:
            // the scan executor hands that same live permit back here so
            // the ccode bytes are still reserved after the fixed cell
            // arrays and are released with the mask.
            let Some(applicability_permit) = applicability_permit else {
                return Err(EvaluationError::Backend {
                    reason: "vlm scan unit lost its applicability reservation".to_string(),
                });
            };
            applicability_permit.grow(ccode_bytes)?;
            let mut builder = StringBuilder::with_capacity(rows, payload);
            for _ in 0..rows {
                builder.append_option(item.ccode);
            }
            columns.push(Arc::new(builder.finish()));
            for &index in &sibling_indices {
                columns.push(batch.column(index).clone());
            }
            let projected = RecordBatch::try_new(Arc::clone(schema), columns).map_err(|error| {
                EvaluationError::Backend {
                    reason: format!("projected vlm batch failed to build: {error}"),
                }
            })?;
            Ok((projected, projected_permit))
        };

    let projected_schemas = [projected_schema];
    let configs = [outputs];
    let mut evaluators = [evaluator];
    let scan = scan_cell_rowspace(
        batches,
        lanes,
        &mut evaluators,
        &configs,
        &projected_schemas,
        budget,
        &mut collector,
        prepare,
        project,
    );
    if let Err(error) = scan {
        return Ok(match error {
            CellRowspaceError::Evaluation(error) => fail(status_of(&error), (&error).into()),
            CellRowspaceError::Engine(failure) => {
                fail(status_of(failure.error()), engine_diagnostic(&failure))
            }
        });
    }

    if !any_applicable {
        return Ok(skip(
            rule_id,
            if batches.iter().any(|batch| batch.num_rows() > 0) {
                skip_diagnostic_named(
                    "no_matching_rows",
                    "no row satisfied the value-level metadata where clause".to_string(),
                )
            } else {
                skip_diagnostic(false)
            },
        ));
    }
    Ok(record_report(rule_id, target.id(), collector))
}
