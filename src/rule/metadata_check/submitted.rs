//! `Value Check with Dataset/Variable Metadata` — the submitted-cell runtimes.
//!
//! A field selector picks the raw Arrow columns; selected columns project
//! per batch into the shared `(variable_name, variable_value, row_number)`
//! cell layout (the value array is Arc-shared, never copied) plus the typed
//! extras in `metadata_columns` order. A selector matching no field `Skip`s
//! with `no_matching_columns`; non-selected columns are never type-checked.

use super::*;
use arrow_array::builder::{Int64Builder, StringBuilder};
use arrow_array::{ArrayRef, RecordBatch};
use arrow_schema::{DataType, Field, Schema, SchemaRef};
use std::mem::size_of;
use std::sync::Arc;

/// The dataset kind's dataset-name extra column.
const DATASET_NAME_COLUMN: &str = "dataset_name";
/// The variable kind's submitted `Char`/`Num` type column.
const DATA_TYPE_COLUMN: &str = "variable_data_type";
/// The variable kind's declared `length` field-metadata column.
const VARIABLE_LENGTH_COLUMN: &str = "variable_length";
/// The variable kind's per-cell character-count column.
const VALUE_LENGTH_COLUMN: &str = "variable_value_length";

/// The consumed typed extras — which `metadata_columns` entries
/// beyond the fixed `(variable_name, variable_value, row_number)`
/// cell layout the check or the outputs read. An unconsumed extra
/// is never allocated.
#[derive(Default, Clone, Copy)]
pub(crate) struct Extras {
    pub(crate) dataset_name: bool,
    pub(crate) data_type: bool,
    pub(crate) length: bool,
    pub(crate) value_length: bool,
}

impl Extras {
    /// The extra columns in `metadata_columns` schema order —
    /// `dataset_name` only ever sets on the dataset kind, the
    /// three variable extras only on the variable kind.
    fn names(&self) -> impl Iterator<Item = &'static str> {
        [
            self.dataset_name.then_some(DATASET_NAME_COLUMN),
            self.data_type.then_some(DATA_TYPE_COLUMN),
            self.length.then_some(VARIABLE_LENGTH_COLUMN),
            self.value_length.then_some(VALUE_LENGTH_COLUMN),
        ]
        .into_iter()
        .flatten()
    }

    /// The extra column count — the Vec slots
    /// [`cell::project_cell_arrays`] reserves for the appends.
    fn count(&self) -> usize {
        usize::from(self.dataset_name)
            + usize::from(self.data_type)
            + usize::from(self.length)
            + usize::from(self.value_length)
    }
}

/// The context the per-batch projection closure reads: the
/// consumed extras, the resolved dataset name (uppercased once),
/// each field's parsed `variable_length`, and the raw schema.
/// Operation results never become hand-appended rowspace columns here;
/// keyed `$id` results are appended by the typed binder after this
/// base projection.
pub(crate) struct Projection<'a> {
    pub(crate) extras: Extras,
    pub(crate) dataset_name: Option<&'a str>,
    pub(crate) lengths: &'a [Option<i64>],
    pub(crate) fields: &'a arrow_schema::Fields,
}

/// One `Int64` column's buffer requirement: `rows` `i64` values
/// plus the validity bitmap.
fn int64_bytes(rows: usize) -> Option<usize> {
    rows.checked_mul(size_of::<i64>())?
        .checked_add(rows.div_ceil(8))
}

/// The repeated-`Utf8` extra's payload: `text.len() * rows`,
/// i32-bounded like every projected Utf8 column.
fn repeated_payload(text: &str, rows: usize) -> Result<usize, EvaluationError> {
    text.len()
        .checked_mul(rows)
        .filter(|bytes| *bytes <= i32::MAX as usize)
        .ok_or_else(|| EvaluationError::CapacityExceeded {
            resource: CapacityResource::WorkingSet,
            needed: usize::MAX,
            limit: i32::MAX as usize,
        })
}

/// Parses the Arrow `length` field metadata as a nonnegative
/// decimal — `Ok(None)` when undeclared, `invalid_variable_length`
/// on empty/non-digit/overflow text. Called only when the check or
/// outputs consume `variable_length`.
pub(crate) fn parse_variable_length(field: &Field) -> Result<Option<i64>, RuleDiagnostic> {
    let Some(raw) = field.metadata().get("length") else {
        return Ok(None);
    };
    let valid = !raw.is_empty() && raw.bytes().all(|byte| byte.is_ascii_digit());
    let parsed = valid.then(|| raw.parse::<i64>().ok()).flatten();
    match parsed {
        Some(length) => Ok(Some(length)),
        None => Err(RuleDiagnostic {
            code: "invalid_variable_length",
            message: format!(
                "field {:?} declares a non-numeric length metadata value {raw:?}",
                field.name()
            ),
            path: None,
            line: None,
            column: None,
        }),
    }
}

/// The `variable_value_length` column for one projected batch:
/// the Unicode scalar count for Utf8/LargeUtf8/Utf8View cells —
/// `0` for empty text — and `null` for null cells and non-text
/// dtypes.
fn value_length_column(column: &ArrayRef, rows: usize) -> ArrayRef {
    let mut builder = Int64Builder::with_capacity(rows);
    if !crate::operations::variable_lengths::visit_text_lengths(column, &mut |length| {
        builder.append_option(length)
    }) {
        builder.append_nulls(rows);
    }
    Arc::new(builder.finish())
}

/// Projects one selected column's batch: the shared base cell
/// arrays plus the consumed extras in schema order — repeated
/// `dataset_name`, repeated `variable_data_type`, repeated
/// `variable_length`, and the per-cell `variable_value_length` —
/// every buffer charged to the returned permit before allocation.
#[allow(clippy::too_many_arguments)]
pub(crate) fn project_submitted_column(
    column: ArrayRef,
    name: &str,
    field_index: usize,
    global_base: usize,
    rows: usize,
    schema: &SchemaRef,
    context: &Projection<'_>,
    budget: &Budget,
) -> Result<(RecordBatch, WorkingPermit), EvaluationError> {
    let (mut columns, mut permit) = cell::project_cell_arrays(
        column.clone(),
        name,
        global_base,
        rows,
        context.extras.count(),
        budget,
    )?;
    let capacity = |limit: usize| EvaluationError::CapacityExceeded {
        resource: CapacityResource::WorkingSet,
        needed: usize::MAX,
        limit,
    };
    let extras = context.extras;
    if let Some(dataset_name) = context.dataset_name.filter(|_| extras.dataset_name) {
        let payload = repeated_payload(dataset_name, rows)?;
        permit.grow(cell::utf8_bytes(rows, payload).ok_or_else(|| capacity(usize::MAX))?)?;
        let mut builder = StringBuilder::with_capacity(rows, payload);
        for _ in 0..rows {
            builder.append_value(dataset_name);
        }
        columns.push(Arc::new(builder.finish()));
    }
    if extras.data_type {
        let data_type = metadata::submitted_data_type(context.fields[field_index].data_type());
        let payload = repeated_payload(data_type.unwrap_or(""), rows)?;
        permit.grow(cell::utf8_bytes(rows, payload).ok_or_else(|| capacity(usize::MAX))?)?;
        let mut builder = StringBuilder::with_capacity(rows, payload);
        for _ in 0..rows {
            match data_type {
                Some(data_type) => builder.append_value(data_type),
                None => builder.append_null(),
            }
        }
        columns.push(Arc::new(builder.finish()));
    }
    if extras.length {
        permit.grow(int64_bytes(rows).ok_or_else(|| capacity(usize::MAX))?)?;
        let mut builder = Int64Builder::with_capacity(rows);
        for _ in 0..rows {
            builder.append_option(context.lengths[field_index]);
        }
        columns.push(Arc::new(builder.finish()));
    }
    if extras.value_length {
        permit.grow(int64_bytes(rows).ok_or_else(|| capacity(usize::MAX))?)?;
        columns.push(value_length_column(&column, rows));
    }
    RecordBatch::try_new(Arc::clone(schema), columns)
        .map_err(|error| EvaluationError::Backend {
            reason: format!("projected cell batch failed to build: {error}"),
        })
        .map(|batch| (batch, permit))
}

/// One selected field's base projected schema and table metadata —
/// the fixed three columns (`variable_value` keeps the raw dtype and
/// field nullability) plus the consumed extras. Operation `$id`
/// projections are intentionally absent here; the typed binder appends
/// them after binding and owns their schema/metadata contribution.
pub(crate) fn projected_schema(
    field: &Field,
    extras: Extras,
) -> (SchemaRef, engine::TableMetadata) {
    let mut fields = Vec::with_capacity(3 + extras.count());
    fields.push(Field::new("variable_name", DataType::Utf8, false));
    fields.push(Field::new(
        "variable_value",
        field.data_type().clone(),
        field.is_nullable(),
    ));
    fields.push(Field::new("row_number", DataType::Int64, false));
    for name in extras.names() {
        let data_type = match name {
            VARIABLE_LENGTH_COLUMN | VALUE_LENGTH_COLUMN => DataType::Int64,
            _ => DataType::Utf8,
        };
        fields.push(Field::new(name, data_type, true));
    }
    let schema = Schema::new(fields);
    let metadata = engine::TableMetadata {
        name_to_index: schema
            .fields()
            .iter()
            .enumerate()
            .map(|(index, field)| (field.name().clone(), index))
            .collect(),
        field_types: schema
            .fields()
            .iter()
            .map(|field| field.data_type().clone())
            .collect(),
    };
    (Arc::new(schema), metadata)
}

/// Evaluates a `Value Check with Dataset Metadata` or
/// `Value Check with Variable Metadata` body.
///
/// The `variable_max_value_length` column's name — the measured
/// summary distinct from the per-cell [`VALUE_LENGTH_COLUMN`].
const MAX_VALUE_LENGTH_COLUMN: &str = "variable_max_value_length";

/// The per-dataset variable-length summary
/// `Global Value Check with Variable Metadata` contributes to its
/// evaluation table — one row per submitted field, in schema
/// order: `variable_name`, the submitted `variable_data_type`
/// (`Char`/`Num`/null via [`metadata::submitted_data_type`]),
/// `variable_length` (the field's declared `length` metadata),
/// and `variable_max_value_length` — the measured maximum Unicode
/// scalar count across every non-null cell of a text column,
/// `null` when the column holds no non-null text or its dtype is
/// not text at all (a non-text field keeps its declared type and
/// length with a `null` measure). The `Global Value Check with
/// Variable Metadata` rule and the `variable_length_*` operations
/// combine these per-table projections.
pub(crate) struct VariableLengthTable<'a> {
    /// The explicit `DatasetEntry` id — borrowed, never derived.
    pub(crate) dataset_id: &'a str,
    /// The summary batch — one row per field, in schema order.
    pub(crate) batch: RecordBatch,
    /// The working reservation covering `batch`'s buffers.
    _permit: WorkingPermit,
}

/// A length-projection failure: an engine-level input or budget
/// error, a malformed `length` declaration — the column is
/// unconditionally consumed — or a pledged-schema mismatch.
#[derive(Debug)]
#[allow(
    dead_code,
    reason = "the Group rule and length operations bind this projection together"
)]
pub(crate) enum VariableLengthError {
    Evaluation(EvaluationError),
    InvalidLength(RuleDiagnostic),
    SchemaMismatch,
}

/// Projects one dataset's variable-length summary. `Ok(None)`
/// when the supplied batches carry no rows or no fields; an
/// empty batch list stays an engine error like every other table
/// input. Only the explicitly supplied batches and entry are
/// read — no implicit loader; the caller drives scope and loading.
pub(crate) fn project_variable_lengths<'a>(
    entry: DatasetEntry<'a>,
    batches: &[RecordBatch],
    budget: &Budget,
) -> Result<Option<VariableLengthTable<'a>>, VariableLengthError> {
    let capacity = |limit: usize| {
        VariableLengthError::Evaluation(EvaluationError::CapacityExceeded {
            resource: CapacityResource::WorkingSet,
            needed: usize::MAX,
            limit,
        })
    };
    engine::validate_table(batches).map_err(VariableLengthError::Evaluation)?;
    let fields = batches[0].schema_ref().fields();
    // An explicitly supplied schema pledges the loaded table's
    // ordered field list — the same pledge the cell scans honor.
    if let Some(pledged) = entry.schema()
        && !engine::declared_schema_matches(batches[0].schema().as_ref(), pledged)
    {
        return Err(VariableLengthError::SchemaMismatch);
    }
    if fields.is_empty() || !batches.iter().any(|batch| batch.num_rows() > 0) {
        return Ok(None);
    }

    // The summary-row slots lease before the parsed vector grows.
    let row_slots = fields
        .len()
        .checked_mul(size_of::<(Option<&'static str>, Option<i64>, Option<i64>)>())
        .filter(|bytes| *bytes <= isize::MAX as usize)
        .ok_or_else(|| capacity(isize::MAX as usize))?;
    let _rows_reserve = budget
        .reserve_working(row_slots)
        .map_err(VariableLengthError::Evaluation)?;

    // Each field's declared length resolves unconditionally — the
    // summary always carries the column — while the measured
    // maximum folds over the borrowed raw arrays, nulls ignored
    // and empty text counting as `0`.
    let mut parsed: Vec<(Option<&'static str>, Option<i64>, Option<i64>)> =
        Vec::with_capacity(fields.len());
    for (index, field) in fields.iter().enumerate() {
        let declared = parse_variable_length(field).map_err(VariableLengthError::InvalidLength)?;
        let mut maximum: Option<i64> = None;
        for batch in batches {
            crate::operations::variable_lengths::visit_text_lengths(
                batch.column(index),
                &mut |cell| {
                    if let Some(count) = cell {
                        maximum = Some(maximum.map_or(count, |best| best.max(count)));
                    }
                },
            );
        }
        parsed.push((
            metadata::submitted_data_type(field.data_type()),
            declared,
            maximum,
        ));
    }

    // The summary batch's buffers charge before allocation: the
    // schema and four `Field`s, the `ArrayRef` slots, and each
    // column — `variable_name`'s payload is the joined field
    // names, `variable_data_type` repeats `"Char"`/`"Num"`, and
    // the two Int64 columns carry validity bitmaps.
    let count = fields.len();
    let name_payload = fields
        .iter()
        .try_fold(0usize, |total, field| total.checked_add(field.name().len()))
        .filter(|bytes| *bytes <= i32::MAX as usize)
        .ok_or_else(|| capacity(i32::MAX as usize))?;
    let type_payload = count
        .checked_mul("Char".len())
        .filter(|bytes| *bytes <= i32::MAX as usize)
        .ok_or_else(|| capacity(i32::MAX as usize))?;
    let schema_names: usize = [
        "variable_name",
        DATA_TYPE_COLUMN,
        VARIABLE_LENGTH_COLUMN,
        MAX_VALUE_LENGTH_COLUMN,
    ]
    .iter()
    .map(|name| name.len())
    .sum();
    let bytes = [
        cell::utf8_bytes(count, name_payload),
        cell::utf8_bytes(count, type_payload),
        int64_bytes(count),
        int64_bytes(count),
    ]
    .iter()
    .try_fold(
        size_of::<RecordBatch>()
            + size_of::<Schema>()
            + 4 * size_of::<Field>()
            + 4 * size_of::<Arc<Field>>()
            + schema_names
            + 4 * size_of::<ArrayRef>(),
        |total, column| (*column).and_then(|column| total.checked_add(column)),
    )
    .filter(|bytes| *bytes <= isize::MAX as usize)
    .ok_or_else(|| capacity(usize::MAX))?;
    let working = budget
        .reserve_working(bytes)
        .map_err(VariableLengthError::Evaluation)?;

    let mut names = StringBuilder::with_capacity(count, name_payload);
    let mut types = StringBuilder::with_capacity(count, type_payload);
    let mut declared = Int64Builder::with_capacity(count);
    let mut maxima = Int64Builder::with_capacity(count);
    for (field, (data_type, length, maximum)) in fields.iter().zip(parsed) {
        names.append_value(field.name());
        match data_type {
            Some(data_type) => types.append_value(data_type),
            None => types.append_null(),
        }
        declared.append_option(length);
        maxima.append_option(maximum);
    }
    let columns: Vec<ArrayRef> = vec![
        Arc::new(names.finish()),
        Arc::new(types.finish()),
        Arc::new(declared.finish()),
        Arc::new(maxima.finish()),
    ];
    let schema = Schema::new(vec![
        Field::new("variable_name", DataType::Utf8, false),
        Field::new(DATA_TYPE_COLUMN, DataType::Utf8, true),
        Field::new(VARIABLE_LENGTH_COLUMN, DataType::Int64, true),
        Field::new(MAX_VALUE_LENGTH_COLUMN, DataType::Int64, true),
    ]);
    let batch = RecordBatch::try_new(Arc::new(schema), columns).map_err(|error| {
        VariableLengthError::Evaluation(EvaluationError::Backend {
            reason: format!("variable length summary failed to build: {error}"),
        })
    })?;
    Ok(Some(VariableLengthTable {
        dataset_id: entry.id(),
        batch,
        _permit: working,
    }))
}

#[cfg(test)]
#[path = "submitted_tests.rs"]
mod tests;
