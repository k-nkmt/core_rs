//! `Dataset Contents Check against Define XML` — the loaded table's rows
//! carry the resolved `ItemGroupDef`'s declared attributes.
//!
//! `Record` sensitivity adds `KeySequence` projections (uniqueness: every
//! occurrence of a duplicated tuple reads `false`); `Dataset` sensitivity
//! adds class/domain attributes. Metadata columns replace — never duplicate
//! — a colliding raw field, and findings keep the original row coordinates.

use super::*;
use crate::check::table_checks::{self, TableCheck, TableOperator, WholeTableOutcomes};
use crate::core::dataset::DatasetKind;
use crate::matching::{SuppValueError, Supplemental};
use crate::reference::define_xml::DefineVlmItem;
use crate::rule::term_columns;
use arrow_array::builder::{BooleanBuilder, StringBuilder};
use arrow_array::{ArrayRef, RecordBatch};
use arrow_schema::{DataType, Field, Schema};
use std::collections::HashSet;
use std::mem::size_of;
use std::sync::Arc;

/// The exposed key-text column — the ordered key names, comma-joined.
const KEY_SEQUENCE_COLUMN: &str = "define_dataset_key_sequence";
/// The exposed per-row uniqueness flag.
const KEY_UNIQUE_COLUMN: &str = "define_key_sequence_is_unique";
/// The group's `def:Class` name column.
const CLASS_COLUMN: &str = "define_dataset_class";
/// The group's `def:IsNonStandard` attribute text column.
const NON_STANDARD_COLUMN: &str = "define_dataset_is_non_standard";
/// The `domain` output's projected alias column — the raw `DOMAIN`
/// array when present, the declared domain text otherwise.
const DOMAIN_ALIAS_COLUMN: &str = "domain";
/// The raw uppercase domain column the membership leaf and the
/// `DOMAIN`/`domain` outputs read.
const RAW_DOMAIN_COLUMN: &str = "DOMAIN";
/// One `KeySequence` ordinal text parsed: a nonempty positive
/// base-10 ordinal, or an `InvalidDefinition` error naming the
/// declaration site.
fn key_ordinal(text: &str, describe: impl FnOnce() -> String) -> Result<usize, EvaluationError> {
    let valid = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    valid
        .then(|| text.parse::<usize>())
        .and_then(Result::ok)
        .filter(|ordinal| *ordinal > 0)
        .ok_or_else(|| EvaluationError::InvalidDefinition { reason: describe() })
}

/// The `ItemRef KeySequence` ordinals of `group` plus the virtual
/// key names a supplemental `QVAL` value list declares — merged in
/// declared order, sorted by ordinal. Key parsing runs only when
/// the check or the outputs actually read one of the key columns,
/// so a malformed or duplicated ordinal on an unread declaration
/// never fails the rule. A `KeySequence` that is not a nonempty
/// positive base-10 ordinal, or two declarations sharing an
/// ordinal, is an `InvalidDefinition` error naming the
/// `ItemGroupDef` and the offending attribute. A physical key name
/// shadows a same-named virtual key — the parent column wins — and
/// a keyed virtual item naming no declared `ItemDef` contributes
/// nothing, matching the fixed reader. Returns the ordered key
/// names, the contributing virtual names (the columns the parent
/// table lacks and uniqueness must project), and the permit.
fn key_columns<'a>(
    group: &'a DefineDataset,
    virtual_items: &'a [DefineVlmItem],
    budget: &Budget,
) -> Result<(Vec<&'a str>, Vec<&'a str>, WorkingPermit), EvaluationError> {
    let mut working = budget.reserve_working(0)?;
    let count = group
        .variables()
        .iter()
        .filter(|variable| variable.key_sequence().is_some())
        .count()
        .checked_add(
            virtual_items
                .iter()
                .filter(|item| item.key_sequence.is_some())
                .count(),
        )
        .ok_or_else(table_checks::capacity)?;
    let bytes = count
        .checked_mul(size_of::<(usize, &str)>() + size_of::<&str>() * 3 + 96)
        .filter(|bytes| *bytes <= isize::MAX as usize)
        .ok_or_else(|| EvaluationError::CapacityExceeded {
            resource: CapacityResource::WorkingSet,
            needed: usize::MAX,
            limit: isize::MAX as usize,
        })?;
    working.grow(bytes)?;
    let mut keyed: Vec<(usize, &str)> = Vec::with_capacity(count);
    let mut seen: HashSet<&str> = HashSet::with_capacity(count);
    for variable in group.variables() {
        let Some(text) = variable.key_sequence() else {
            continue;
        };
        let ordinal = key_ordinal(text, || {
            format!(
                "ItemRef for ItemDef {:?} in ItemGroupDef {:?} declares invalid \
                 KeySequence {text:?}",
                variable.oid(),
                group.oid()
            )
        })?;
        seen.insert(variable.name());
        keyed.push((ordinal, variable.name()));
    }
    let mut virtual_names: Vec<&str> = Vec::with_capacity(count);
    for item in virtual_items {
        let Some(text) = item.key_sequence.as_deref() else {
            continue;
        };
        // A keyed virtual item whose `ItemOID` resolves to no
        // `ItemDef` contributes nothing — the pinned reader drops
        // it; a resolved item without a `Name` is malformed.
        if !item.item_exists {
            continue;
        }
        let ordinal = key_ordinal(text, || {
            format!(
                "a supplemental ItemRef for ItemDef {:?} declares invalid \
                 KeySequence {text:?} against ItemGroupDef {:?}",
                item.item_oid.as_deref().unwrap_or_default(),
                group.oid()
            )
        })?;
        let name = item
            .name
            .as_deref()
            .ok_or_else(|| EvaluationError::InvalidDefinition {
                reason: format!(
                    "a supplemental ItemRef for ItemDef {:?} declares KeySequence \
                     but the ItemDef has no Name",
                    item.item_oid.as_deref().unwrap_or_default()
                ),
            })?;
        // A real parent key name wins over a same-named virtual key.
        if !seen.insert(name) {
            continue;
        }
        virtual_names.push(name);
        keyed.push((ordinal, name));
    }
    // Declared order — `KeySequence` ordinals — not `ItemRef` order.
    keyed.sort_unstable_by_key(|entry| entry.0);
    for adjacent in keyed.windows(2) {
        if adjacent[0].0 == adjacent[1].0 {
            return Err(EvaluationError::InvalidDefinition {
                reason: format!(
                    "ItemGroupDef {:?} declares KeySequence ordinal {} more than once",
                    group.oid(),
                    adjacent[0].0
                ),
            });
        }
    }
    let names: Vec<&str> = keyed.iter().map(|entry| entry.1).collect();
    Ok((names, virtual_names, working))
}

/// Per-row uniqueness lookup for one projected batch: the bound
/// `UniqueSet` outcome (`Skip` — which `UniqueSet` never produces —
/// would read `false`), `Some(true)` for every row when the group
/// declares no keys, `None` (null) when the flag column is not
/// consumed at all.
fn uniqueness_at(
    outcomes: Option<&WholeTableOutcomes>,
    consumed: bool,
    batch_ordinal: usize,
    row: usize,
) -> Option<bool> {
    match outcomes {
        Some(WholeTableOutcomes::Constant(outcome)) => Some(*outcome == RowOutcome::Pass),
        Some(others) => others
            .batch(batch_ordinal)
            .and_then(|rows| rows.get(row))
            .map(|outcome| *outcome == RowOutcome::Pass),
        // No keys declared — every record is unique.
        None if consumed => Some(true),
        None => None,
    }
}

/// One appended column's payload for the contents projection.
enum ContentsColumn<'a> {
    /// A nullable Utf8 column repeating one text value — or null —
    /// for every row.
    Text(Option<&'a str>),
    /// The key-uniqueness flag: the bound `UniqueSet` outcomes
    /// mapped row by row, all `true` when the group declares no keys
    /// but the flag is read, all null when it is not consumed.
    BoolKey {
        outcomes: Option<&'a WholeTableOutcomes>,
        consumed: bool,
    },
    /// A zero-copy borrow of a source column under a new field name
    /// — the `domain` output's alias of the raw `DOMAIN` array.
    Alias(usize),
}

/// Appends `appended` columns to every source batch under the shared
/// contents-projection contract: an appended name colliding with a
/// source field replaces that field at its index (the metadata
/// column names are reserved for this projection), otherwise it
/// extends the schema. Returns the projected batches, the projected
/// table metadata, and the working permit covering the projection's
/// fields, schema, per-batch column slots, and builder allocations
/// — held until the caller's evaluation finishes.
fn project_contents_batches(
    batches: &[RecordBatch],
    appended: &[(&str, ContentsColumn<'_>)],
    budget: &Budget,
    fail: &dyn Fn(ExecutionStatus, RuleDiagnostic) -> RuleReport,
) -> Result<(Vec<RecordBatch>, engine::TableMetadata, WorkingPermit), RuleReport> {
    let base_schema = batches[0].schema();
    let base_fields = base_schema.fields();
    // The descriptor-position Vec leases before it collects — a
    // scratch Vec, not part of the projected allocation it sizes.
    let position_bytes = table_checks::checked_mul(appended.len(), size_of::<Option<usize>>())
        .map_err(|error| fail(status_of(&error), (&error).into()))?;
    let _positions_reserve = match budget.reserve_working(position_bytes) {
        Ok(permit) => permit,
        Err(error) => return Err(fail(status_of(&error), (&error).into())),
    };
    let positions: Vec<Option<usize>> = appended
        .iter()
        .map(|(name, _)| base_fields.iter().position(|field| field.name() == name))
        .collect();
    let column_count = table_checks::checked_add(
        base_fields.len(),
        positions.iter().filter(|pos| pos.is_none()).count(),
    )
    .map_err(|error| fail(status_of(&error), (&error).into()))?;

    // A safe field-name upper bound before any projected `Field`
    // exists: every base name plus each appended name twice — the
    // projected slot and its `name_to_index` key copy (a replaced
    // base name is over-counted, never under).
    let name_bytes = base_fields
        .iter()
        .try_fold(0usize, |total, field| {
            table_checks::checked_add(total, field.name().len())
        })
        .and_then(|total| {
            appended.iter().try_fold(total, |total, (name, _)| {
                name.len()
                    .checked_mul(2)
                    .and_then(|bytes| table_checks::checked_add(total, bytes).ok())
                    .ok_or_else(table_checks::capacity)
            })
        })
        .map_err(|error| fail(status_of(&error), (&error).into()))?;

    // The checked working estimate covers the projected batch Vec,
    // the shared schema Arc and its fields, the metadata name map,
    // each batch's column-Arc slots, and every appended column's
    // per-row payload — the Utf8 offset/payload/validity buffers the
    // `i32` offset limit bounds, both Boolean validity and value
    // bitmaps.
    let estimate = || -> Result<usize, EvaluationError> {
        let mut total = table_checks::checked_mul(batches.len(), size_of::<RecordBatch>())?;
        total = table_checks::checked_add(
            total,
            table_checks::checked_mul(column_count, size_of::<Arc<Field>>())?,
        )?;
        total = table_checks::checked_add(
            total,
            table_checks::checked_mul(appended.len(), size_of::<Field>())?,
        )?;
        total = table_checks::checked_add(total, size_of::<Schema>())?;
        total = table_checks::checked_add(total, name_bytes)?;
        total = table_checks::checked_add(
            total,
            table_checks::checked_mul(
                table_checks::checked_mul(batches.len(), column_count)?,
                size_of::<ArrayRef>(),
            )?,
        )?;
        total = table_checks::checked_add(
            total,
            table_checks::map_bytes::<String, usize>(column_count)?,
        )?;
        total = table_checks::checked_add(
            total,
            table_checks::checked_mul(column_count, size_of::<DataType>())?,
        )?;
        for (_, column) in appended {
            match column {
                ContentsColumn::Text(text) => {
                    let len = text.map_or(0, str::len);
                    for batch in batches {
                        let rows = batch.num_rows();
                        if rows > i32::MAX as usize
                            || table_checks::checked_mul(rows, len.max(1))? > i32::MAX as usize
                        {
                            return Err(table_checks::capacity());
                        }
                        total = table_checks::checked_add(
                            total,
                            table_checks::checked_mul(rows + 1, size_of::<i32>())?,
                        )?;
                        total = table_checks::checked_add(
                            total,
                            table_checks::checked_mul(rows, len)?,
                        )?;
                        total = table_checks::checked_add(total, rows.div_ceil(8))?;
                    }
                }
                ContentsColumn::BoolKey { .. } => {
                    for batch in batches {
                        total = table_checks::checked_add(
                            total,
                            table_checks::checked_mul(batch.num_rows().div_ceil(8), 2)?,
                        )?;
                    }
                }
                ContentsColumn::Alias(_) => {}
            }
        }
        Ok(total)
    };
    let bytes = match estimate() {
        Ok(bytes) => bytes,
        Err(error) => return Err(fail(status_of(&error), (&error).into())),
    };
    let working = match budget.reserve_working(bytes) {
        Ok(permit) => permit,
        Err(error) => return Err(fail(status_of(&error), (&error).into())),
    };

    // Shared `Arc<Field>` slots borrow the source fields unchanged —
    // only the appended descriptors allocate new `Field`s, and only
    // after the working reservation covers them.
    let mut projected_fields: Vec<Arc<Field>> = Vec::with_capacity(column_count);
    projected_fields.extend(base_fields.iter().cloned());
    for ((name, column), position) in appended.iter().zip(&positions) {
        let field = Arc::new(match column {
            ContentsColumn::Text(_) => Field::new(*name, DataType::Utf8, true),
            ContentsColumn::BoolKey { .. } => Field::new(*name, DataType::Boolean, true),
            // The alias shares the borrowed column's type and
            // nullability under the metadata name.
            ContentsColumn::Alias(source) => {
                let source_field = &base_fields[*source];
                Field::new(
                    *name,
                    source_field.data_type().clone(),
                    source_field.is_nullable(),
                )
            }
        });
        match position {
            Some(index) => projected_fields[*index] = field,
            None => projected_fields.push(field),
        }
    }
    let projected_schema = Arc::new(Schema::new(projected_fields));
    let projected_table = engine::TableMetadata {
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

    let mut projected = Vec::with_capacity(batches.len());
    for (ordinal, batch) in batches.iter().enumerate() {
        let rows = batch.num_rows();
        let mut columns: Vec<ArrayRef> = Vec::with_capacity(column_count);
        columns.extend(batch.columns().iter().cloned());
        for ((_, column), position) in appended.iter().zip(&positions) {
            let array: ArrayRef = match column {
                ContentsColumn::Text(text) => {
                    let mut builder = StringBuilder::with_capacity(
                        rows,
                        rows.saturating_mul(text.map_or(0, str::len)),
                    );
                    for _ in 0..rows {
                        builder.append_option(*text);
                    }
                    Arc::new(builder.finish())
                }
                ContentsColumn::BoolKey { outcomes, consumed } => {
                    let mut builder = BooleanBuilder::with_capacity(rows);
                    for row in 0..rows {
                        builder.append_option(uniqueness_at(*outcomes, *consumed, ordinal, row));
                    }
                    Arc::new(builder.finish())
                }
                ContentsColumn::Alias(source) => batch.columns()[*source].clone(),
            };
            match position {
                Some(index) => columns[*index] = array,
                None => columns.push(array),
            }
        }
        match RecordBatch::try_new(Arc::clone(&projected_schema), columns) {
            Ok(batch) => projected.push(batch),
            Err(error) => {
                let error = EvaluationError::Backend {
                    reason: format!("projected contents batch failed to build: {error}"),
                };
                return Err(fail(status_of(&error), (&error).into()));
            }
        }
    }
    Ok((projected, projected_table, working))
}

/// The uniqueness outcome when a supplemental `QVAL` value list
/// declares virtual key names: each declared name projects the
/// linked `QVAL` onto the parent's rows as a nullable `Utf8`
/// column — a name the qualifier rows never carry appends all
/// nulls — and the augmented batches feed the shared `UniqueSet`
/// machinery. The augmented data drops with this call; the final
/// projection still reads the original parent table.
#[allow(clippy::too_many_arguments)]
fn virtual_key_outcomes(
    uniqueness: &TableCheck,
    batches: &[RecordBatch],
    table: &engine::TableMetadata,
    supp_entry: DatasetEntry<'_>,
    supp_batches: &[RecordBatch],
    supp_table: &engine::TableMetadata,
    parent_domain: &str,
    virtual_names: &[&str],
    group: &DefineDataset,
    budget: &Budget,
    incomplete: &dyn Fn(&'static str, String) -> RuleReport,
    fail: &dyn Fn(ExecutionStatus, RuleDiagnostic) -> RuleReport,
) -> Result<WholeTableOutcomes, RuleReport> {
    let supp = Supplemental::bind(table, parent_domain, supp_batches, supp_table, budget)
        .map_err(|error| fail(status_of(&error), (&error).into()))?;

    // The augmented schema: the source fields plus one nullable
    // `Utf8` field per virtual key — a virtual name colliding with a
    // physical field resolves through `name_to_index` to the
    // appended virtual column.
    let parent_schema = batches[0].schema();
    let parent_fields = parent_schema.fields();
    let projection_bytes = table_checks::checked_mul(
        table.name_to_index.len() + virtual_names.len(),
        size_of::<(String, usize)>() + 64,
    )
    .and_then(|bytes| {
        bytes
            .checked_add(table.name_to_index.keys().map(String::len).sum::<usize>())
            .ok_or_else(table_checks::capacity)
    })
    .and_then(|bytes| {
        table_checks::checked_mul(
            virtual_names.iter().map(|name| name.len()).sum::<usize>(),
            3,
        )
        .and_then(|names| names.checked_add(bytes).ok_or_else(table_checks::capacity))
    })
    .and_then(|bytes| {
        table_checks::checked_mul(
            parent_fields.len() + virtual_names.len(),
            size_of::<Arc<Field>>() + size_of::<Field>() + 64,
        )
        .and_then(|fields| fields.checked_add(bytes).ok_or_else(table_checks::capacity))
    })
    .and_then(|bytes| {
        table_checks::checked_mul(
            batches.len(),
            size_of::<RecordBatch>()
                + table_checks::checked_add(parent_fields.len(), virtual_names.len())
                    .unwrap_or(usize::MAX)
                    * (size_of::<ArrayRef>() + size_of::<WorkingPermit>()),
        )
        .and_then(|per| per.checked_add(bytes).ok_or_else(table_checks::capacity))
    })
    .map_err(|error| fail(status_of(&error), (&error).into()))?;
    let _projection_permit = budget
        .reserve_working(projection_bytes)
        .map_err(|error| fail(status_of(&error), (&error).into()))?;
    let mut aug_fields: Vec<Arc<Field>> =
        Vec::with_capacity(parent_fields.len() + virtual_names.len());
    aug_fields.extend(parent_fields.iter().cloned());
    let mut aug_meta = engine::TableMetadata {
        name_to_index: table.name_to_index.clone(),
        field_types: table.field_types.clone(),
    };
    for name in virtual_names {
        aug_meta
            .name_to_index
            .insert((*name).to_string(), aug_fields.len());
        aug_meta.field_types.push(DataType::Utf8);
        aug_fields.push(Arc::new(Field::new(*name, DataType::Utf8, true)));
    }
    let aug_schema = Arc::new(Schema::new(aug_fields));

    let mut augmented: Vec<RecordBatch> = Vec::with_capacity(batches.len());
    let mut column_permits: Vec<WorkingPermit> =
        Vec::with_capacity(batches.len() * virtual_names.len());
    for batch in batches {
        let mut columns: Vec<ArrayRef> =
            Vec::with_capacity(batch.num_columns() + virtual_names.len());
        columns.extend(batch.columns().iter().cloned());
        for name in virtual_names {
            match supp.project_column(batch, name, budget) {
                Ok((column, permit)) => {
                    column_permits.push(permit);
                    columns.push(column);
                }
                Err(SuppValueError::Ambiguous) => {
                    return Err(incomplete(
                        "ambiguous_supp_value",
                        format!(
                            "conflicting qualifier values in the supplemental dataset {:?}",
                            supp_entry.id()
                        ),
                    ));
                }
                Err(SuppValueError::Evaluation(error)) => {
                    return Err(fail(status_of(&error), (&error).into()));
                }
            }
        }
        match RecordBatch::try_new(aug_schema.clone(), columns) {
            Ok(batch) => augmented.push(batch),
            Err(error) => {
                return Err(fail(
                    ExecutionStatus::Error,
                    (&EvaluationError::Backend {
                        reason: format!("augmented key batch: {error}"),
                    })
                        .into(),
                ));
            }
        }
    }
    let bound = match uniqueness.bind(&aug_meta.name_to_index, &aug_meta.field_types) {
        Ok(bound) => bound,
        Err(EvaluationError::UnknownColumn { name }) => {
            return Err(incomplete(
                "unknown_column",
                format!(
                    "Define ItemGroupDef {:?} declares KeySequence column {name:?} that \
                     is not in the dataset",
                    group.oid()
                ),
            ));
        }
        Err(error) => return Err(fail(status_of(&error), (&error).into())),
    };
    // `_projection_permit` and `column_permits` hold the augmented
    // leases until this evaluation returns.
    bound
        .evaluate_define_key_uniqueness(&augmented, budget)
        .map_err(|error| fail(status_of(&error), (&error).into()))
}

/// Evaluates Record-sensitivity contents using a bound check. The caller owns
/// Define resolution and plan construction; this body keeps the shared
/// supplemental virtual-key discovery, source loading, uniqueness
/// evaluation, projection, output resolution, and record reporting.
#[allow(clippy::too_many_arguments)]
pub(crate) fn evaluate_contents_record<F, E>(
    target: DatasetEntry<'_>,
    inventory: &Inventory<'_>,
    references: &ReferenceData,
    group: &DefineDataset,
    names: &[String],
    message: &str,
    output_names: &[String],
    budget: &Budget,
    cache: &mut TableCache<F>,
    incomplete: &dyn Fn(&'static str, String) -> RuleReport,
    fail: &dyn Fn(ExecutionStatus, RuleDiagnostic) -> RuleReport,
    rule_id: Option<String>,
    mut batch_outcomes: Option<&mut Vec<(bool, bool)>>,
    bind: impl FnOnce(&engine::TableMetadata) -> Result<crate::Plan, RuleReport>,
) -> Result<RuleReport, E>
where
    F: FnMut(&str) -> Result<Option<Vec<RecordBatch>>, E>,
{
    // The declared key ordinals parse only when the check or the
    // outputs read a key column.
    let consumed = |column: &str| {
        names
            .iter()
            .chain(output_names.iter())
            .any(|name| name == column)
    };
    let uses_unique = consumed(KEY_UNIQUE_COLUMN);
    let uses_text = consumed(KEY_SEQUENCE_COLUMN);

    // A supplemental dataset of the target's domain can declare
    // parent key variables through its `QVAL` value list —
    // discovered from declared metadata alone, before any table
    // load. Entries contributing no keyed names never participate;
    // more than one contributing supplemental is an unresolved
    // reference. A supplemental target itself keeps its own
    // physical keys even when its `QVAL` has a value list.
    let mut virtual_source: Option<(DatasetEntry<'_>, &[DefineVlmItem])> = None;
    let parent_domain = target.domain().filter(|domain| !domain.is_empty());
    if uses_unique || uses_text {
        if let Some(domain) = parent_domain {
            if target.kind() != Some(DatasetKind::Supplemental) {
                for entry in inventory.entries() {
                    if entry.id() == target.id()
                        || entry.kind() != Some(DatasetKind::Supplemental)
                        || entry.parent_domain() != Some(domain)
                    {
                        continue;
                    }
                    let supp_group = match resolve_define_dataset(*entry, references) {
                        Ok(group) => group,
                        // A supplemental entry with no declared
                        // `itemGroupOID` and no matching Define
                        // group contributes nothing — like a group
                        // whose `QVAL` declares no value list.
                        // An explicitly given OID that dangles still
                        // diagnoses.
                        Err(DefineInputError::DatasetNotFound)
                            if metadata::submission_item_group_oid(*entry)
                                .is_ok_and(|oid| oid.is_none()) =>
                        {
                            continue;
                        }
                        Err(error) => return Ok(define_failure(error, fail)),
                    };
                    let Some(value_list_oid) = supp_group
                        .variable_named("QVAL")
                        .and_then(|qval| qval.value_list_oid())
                    else {
                        continue;
                    };
                    let items = match references
                        .define()
                        .and_then(|define| define.value_list(value_list_oid))
                    {
                        Some(items) => items,
                        None => {
                            return Ok(incomplete(
                                "missing_reference",
                                format!(
                                    "variable QVAL in ItemGroupDef {:?} references \
                                     undeclared ValueListDef {value_list_oid}",
                                    supp_group.oid()
                                ),
                            ));
                        }
                    };
                    // A keyed item with no resolved `ItemDef` is
                    // deliberately ignored below — it does not make
                    // the source ambiguous.
                    if items
                        .iter()
                        .any(|item| item.key_sequence.is_some() && item.item_exists)
                        && virtual_source.replace((*entry, items)).is_some()
                    {
                        return Ok(incomplete(
                            "unresolved_reference",
                            format!(
                                "more than one supplemental dataset of domain {domain:?} \
                                 declares virtual key variables"
                            ),
                        ));
                    }
                }
            }
        }
    }

    // `key_permit` covers the borrowed name Vecs and the owned
    // strings the table check binds until the report is built.
    let (key_names, virtual_names, mut key_permit) = if uses_unique || uses_text {
        match key_columns(
            group,
            virtual_source.map(|(_, items)| items).unwrap_or_default(),
            budget,
        ) {
            Ok(parsed) => parsed,
            Err(error) => return Ok(fail(status_of(&error), (&error).into())),
        }
    } else {
        (
            Vec::new(),
            Vec::new(),
            budget
                .reserve_working(0)
                .expect("a zero working reservation always succeeds"),
        )
    };

    // One reserved join for the ordered key names — the comma text
    // every projected row shares — bounded by the Arrow `i32` offset
    // limit before allocation.
    let (key_text, _key_text_permit) = if uses_text && !key_names.is_empty() {
        let len = key_names
            .iter()
            .try_fold(key_names.len() - 1usize, |total, name| {
                total
                    .checked_add(name.len())
                    .filter(|sum| *sum <= i32::MAX as usize)
            });
        let Some(len) = len else {
            let error = table_checks::capacity();
            return Ok(fail(status_of(&error), (&error).into()));
        };
        let permit = match budget.reserve_working(len) {
            Ok(permit) => permit,
            Err(error) => return Ok(fail(status_of(&error), (&error).into())),
        };
        let mut text = String::with_capacity(len);
        for (index, name) in key_names.iter().enumerate() {
            if index > 0 {
                text.push(',');
            }
            text.push_str(name);
        }
        (Some(text), permit)
    } else {
        (
            None,
            budget
                .reserve_working(0)
                .expect("a zero working reservation always succeeds"),
        )
    };

    // Every needed table loads before either borrows `cache`: the
    // target always, the supplemental body only when virtual keys
    // must project values — metadata-only key text never loads it.
    let supp_id = virtual_source.map(|(entry, _)| entry.id());
    if cache.get(target.id())?.is_none() {
        return Ok(incomplete(
            "missing_input",
            "the target dataset table was not provided".to_string(),
        ));
    }
    let supp_needed = uses_unique && !virtual_names.is_empty();
    if supp_needed
        && cache
            .get(supp_id.expect("virtual keys imply a source"))?
            .is_none()
    {
        return Ok(incomplete(
            "missing_input",
            "the supplemental dataset table was not provided".to_string(),
        ));
    }
    let batches = cache.table(target.id()).expect("the target was loaded");
    let supp_batches = if supp_needed {
        Some(
            cache
                .table(supp_id.expect("virtual keys imply a source"))
                .expect("the supplemental was loaded"),
        )
    } else {
        None
    };
    let table = match cell::validate_source_fields(target, batches, fail) {
        Ok(table) => table,
        Err(report) => return Ok(report),
    };

    // Uniqueness binds and evaluates even on zero rows — a missing
    // declared key column is `Incomplete`, not `Skip`. When only the
    // key text is consumed the declared names still project, but the
    // columns themselves are never bound or read.
    let outcomes = if uses_unique && !key_names.is_empty() {
        // The `TableCheck` owns its key column names plus the bound
        // index Vec — charge both before the copies are made.
        let owned = (|| -> Result<usize, EvaluationError> {
            let mut total = table_checks::checked_mul(
                key_names.len(),
                size_of::<String>() + size_of::<usize>(),
            )?;
            for name in &key_names {
                total = table_checks::checked_add(total, name.len())?;
            }
            Ok(total)
        })();
        match owned.and_then(|bytes| key_permit.grow(bytes).map(|_| ())) {
            Ok(()) => {}
            Err(error) => return Ok(fail(status_of(&error), (&error).into())),
        }
        let uniqueness = TableCheck::new(
            TableOperator::UniqueSet { negated: true },
            key_names[0].to_string(),
            key_names[1..]
                .iter()
                .map(|name| (*name).to_string())
                .collect(),
        );
        if let Some(supp_batches) = supp_batches {
            let supp_entry = virtual_source
                .expect("supplemental batches imply a source")
                .0;
            let supp_table = match cell::validate_source_fields(supp_entry, supp_batches, fail) {
                Ok(table) => table,
                Err(report) => return Ok(report),
            };
            match virtual_key_outcomes(
                &uniqueness,
                batches,
                &table,
                supp_entry,
                supp_batches,
                &supp_table,
                parent_domain.expect("virtual keys imply a declared domain"),
                &virtual_names,
                group,
                budget,
                &incomplete,
                fail,
            ) {
                Ok(outcomes) => Some(outcomes),
                Err(report) => return Ok(report),
            }
        } else {
            let bound = match uniqueness.bind(&table.name_to_index, &table.field_types) {
                Ok(bound) => bound,
                Err(EvaluationError::UnknownColumn { name }) => {
                    return Ok(incomplete(
                        "unknown_column",
                        format!(
                            "Define ItemGroupDef {:?} declares KeySequence column {name:?} that \
                             is not in the dataset",
                            group.oid()
                        ),
                    ));
                }
                Err(error) => return Ok(fail(status_of(&error), (&error).into())),
            };
            match bound.evaluate_define_key_uniqueness(batches, budget) {
                Ok(outcomes) => Some(outcomes),
                Err(error) => return Ok(fail(status_of(&error), (&error).into())),
            }
        }
    } else {
        None
    };

    // The projected schema: the source fields plus the two metadata
    // columns — a colliding raw field is replaced by the derived
    // column (the names are reserved for this projection), never
    // duplicated.
    let appended = [
        (
            KEY_SEQUENCE_COLUMN,
            ContentsColumn::Text(if uses_text { key_text.as_deref() } else { None }),
        ),
        (
            KEY_UNIQUE_COLUMN,
            ContentsColumn::BoolKey {
                outcomes: outcomes.as_ref(),
                consumed: uses_unique,
            },
        ),
    ];
    // `_working` holds the projection reservation until the
    // evaluator returns.
    let (projected, projected_table, _working) =
        match project_contents_batches(batches, &appended, budget, fail) {
            Ok(projection) => projection,
            Err(report) => return Ok(report),
        };

    let plan = match bind(&projected_table) {
        Ok(plan) => plan,
        Err(report) => return Ok(report),
    };

    let mut outputs = Vec::with_capacity(output_names.len());
    for name in output_names {
        let Some(&index) = projected_table.name_to_index.get(name.as_str()) else {
            return Ok(fail(
                ExecutionStatus::Incomplete,
                super::output_diagnostic(format!(
                    "output variable {name:?} is not present in the contents projection"
                )),
            ));
        };
        outputs.push(ResolvedOutput::Column(index));
    }
    let mut collector =
        match FindingCollector::new(target.id(), message, output_names, outputs, None, budget) {
            Ok(collector) => collector,
            Err(error) => return Ok(fail(ExecutionStatus::Error, (&error).into())),
        };
    if let Some(outcomes) = batch_outcomes.as_deref_mut() {
        outcomes.resize(batches.len(), (false, false));
    }
    let result = engine::evaluate_table_with_references(
        &plan,
        &projected,
        &projected_table,
        references,
        budget,
        &mut |context, tags| {
            if let Some(outcomes) = batch_outcomes.as_deref_mut() {
                let outcome = &mut outcomes[context.batch_ordinal];
                outcome.0 = true;
                let mut tags = tags.inspect(|tag| outcome.1 |= matches!(tag, Ok(RowOutcome::Skip)));
                collector.on_span(context, &mut tags)
            } else {
                collector.on_span(context, tags)
            }
        },
    );
    if let Err(failure) = result {
        return Ok(fail(
            status_of(failure.error()),
            engine_diagnostic(&failure),
        ));
    }
    Ok(record_report(rule_id, target.id(), collector))
}

/// Projects the Dataset-sensitivity contents columns consumed by the
/// check or outputs: Define class attributes, the `domain` alias, and
/// caller-selected absent expanded `--TERM` sentinel outputs.
#[allow(clippy::too_many_arguments)]
pub(crate) fn project_contents_dataset(
    batches: &[RecordBatch],
    table: &engine::TableMetadata,
    group: &DefineDataset,
    domain: Option<&str>,
    names: &[String],
    output_names: &[String],
    absent_outputs: &[String],
    budget: &Budget,
    fail: &dyn Fn(ExecutionStatus, RuleDiagnostic) -> RuleReport,
) -> Result<(Vec<RecordBatch>, engine::TableMetadata, WorkingPermit), RuleReport> {
    let consumed = |column: &str| {
        names
            .iter()
            .chain(output_names.iter())
            .any(|name| name == column)
    };
    let domain_index = table.name_to_index.get(RAW_DOMAIN_COLUMN).copied();
    let mut appended: Vec<(&str, ContentsColumn<'_>)> = Vec::new();
    if consumed(CLASS_COLUMN) {
        appended.push((CLASS_COLUMN, ContentsColumn::Text(group.class())));
    }
    if consumed(NON_STANDARD_COLUMN) {
        appended.push((
            NON_STANDARD_COLUMN,
            ContentsColumn::Text(group.is_non_standard()),
        ));
    }
    if consumed(DOMAIN_ALIAS_COLUMN) {
        appended.push(match domain_index {
            Some(index) => (DOMAIN_ALIAS_COLUMN, ContentsColumn::Alias(index)),
            None => (DOMAIN_ALIAS_COLUMN, ContentsColumn::Text(domain)),
        });
    }
    appended.extend(absent_outputs.iter().map(|name| {
        (
            name.as_str(),
            ContentsColumn::Text(Some(term_columns::ABSENT_COLUMN_TEXT)),
        )
    }));
    project_contents_batches(batches, &appended, budget, fail)
}

/// Reports one projected Dataset-sensitivity contents result through
/// the shared dataset evaluator.
#[allow(clippy::too_many_arguments)]
pub(crate) fn report_contents_dataset(
    target: DatasetEntry<'_>,
    projected: &[RecordBatch],
    projected_table: &engine::TableMetadata,
    plan: crate::Plan,
    references: &ReferenceData,
    budget: &Budget,
    fail: &dyn Fn(ExecutionStatus, RuleDiagnostic) -> RuleReport,
    message: &str,
    output_names: &[String],
    rule_id: Option<String>,
) -> RuleReport {
    let domain = target.domain().filter(|domain| !domain.is_empty());
    let mut collector = match DatasetCollector::new(budget) {
        Ok(collector) => collector,
        Err(error) => return fail(ExecutionStatus::Error, (&error).into()),
    };
    let result = engine::evaluate_table_with_references(
        &plan,
        projected,
        projected_table,
        references,
        budget,
        &mut |context, tags| collector.on_span(context, tags),
    );
    if let Err(failure) = result {
        return fail(status_of(failure.error()), engine_diagnostic(&failure));
    }

    let saw_fail = !collector.failing_rows.is_empty();
    let outcome = aggregate_outcome(saw_fail, collector.saw_rows, collector.saw_skip);
    let mut report = RuleReport {
        rule_metadata: crate::RuleMetadata::default(),
        rule_id,
        dataset_id: target.id().to_string(),
        status: ExecutionStatus::Succeeded,
        outcome: Some(outcome),
        diagnostic: (outcome == CheckOutcome::Skip).then(|| skip_diagnostic(collector.saw_rows)),
        result_permit: None,
        matched_dataset_id: None,
        findings: Findings::Dataset(None),
    };
    if !saw_fail {
        return report;
    }

    let values = match project_dataset_outputs(
        output_names,
        domain,
        projected,
        projected_table,
        budget,
        &mut collector.permit,
    ) {
        Ok(values) => values,
        Err((status, diagnostic)) => return fail(status, diagnostic),
    };
    let shared =
        target.id().len() + message.len() + 2 * OWNED_OVERHEAD + size_of::<DatasetFinding>();
    if let Err(error) = collector.permit.grow(shared) {
        return fail(status_of(&error), (&error).into());
    }
    let DatasetCollector {
        permit,
        failing_rows,
        ..
    } = collector;
    report.findings = Findings::Dataset(Some(DatasetFinding {
        dataset_id: Arc::from(target.id()),
        message: Arc::from(message),
        failing_rows,
        matched_rows: Vec::new(),
        values,
        scalar_values: Vec::new(),
        variable_findings: Vec::new(),
    }));
    report.result_permit = Some(permit);
    report
}
