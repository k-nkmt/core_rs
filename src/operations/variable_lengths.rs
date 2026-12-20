//! Keyed per-variable length results over evaluated variable-length
//! summary tables, plus the submitted-cell lane producer reading original
//! target batches through explicit selected field indices.

use super::{bind_string, string_column};
use crate::check::engine::validate_table;
use crate::check::table_checks::{checked_add, checked_mul, reserve_map_insert};
use crate::core::budget::{Budget, ResultPermit};
use crate::core::error::EvaluationError;
use arrow_array::{
    Array, ArrayRef, Int64Array, LargeStringArray, RecordBatch, StringArray, StringViewArray,
};
use arrow_schema::DataType;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::mem::size_of;

/// Rust's `BTreeMap` layout is private and uses fixed-capacity
/// B-tree nodes rather than red-black nodes. Do not pretend to know
/// its exact layout: reserve a generous fixed root/node allowance
/// plus a conservative per-entry allowance for leaf slots, internal
/// edges, and node splitting. Key payload bytes are added separately.
const BTREE_MAP_BASE_OVERHEAD_BYTES: usize = 1024;
const BTREE_ENTRY_OVERHEAD_BYTES: usize = 128;

/// Conservative result bytes for an owned keyed integer map with
/// `entries` keys whose payloads total `key_bytes`.
fn keyed_values_result_bytes(entries: usize, key_bytes: usize) -> Result<usize, EvaluationError> {
    if entries == 0 {
        // An empty `BTreeMap` allocates no nodes.
        return Ok(0);
    }
    let slots = checked_mul(
        entries,
        size_of::<(String, Option<i64>)>() + BTREE_ENTRY_OVERHEAD_BYTES,
    )?;
    checked_add(
        BTREE_MAP_BASE_OVERHEAD_BYTES,
        checked_add(slots, key_bytes)?,
    )
}

/// Which length column one aggregation folds — `variable_length`
/// for the declared extremes, `variable_max_value_length` for the
/// measured maximum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LengthMeasure {
    /// `variable_length`, keeping the greatest declared length.
    DeclaredMax,
    /// `variable_length`, keeping the smallest declared length.
    DeclaredMin,
    /// `variable_max_value_length`, keeping the greatest measured
    /// one.
    MeasuredMax,
}

impl LengthMeasure {
    /// The required `Int64` column this measure reads.
    fn column(self) -> &'static str {
        match self {
            Self::DeclaredMax | Self::DeclaredMin => "variable_length",
            Self::MeasuredMax => "variable_max_value_length",
        }
    }

    /// Folds one cell into the running aggregate: a null input never
    /// replaces a value and a value fills an all-null slot — `0`
    /// competes like any number.
    fn update(self, existing: Option<i64>, input: Option<i64>) -> Option<i64> {
        match (existing, input) {
            (Some(a), Some(b)) if matches!(self, Self::DeclaredMin) => Some(a.min(b)),
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        }
    }
}

/// Calls `visit` once per cell of a text column with the cell's
/// Unicode scalar count — `0` for empty text, `None` for null
/// cells — and returns `true`; returns `false` for non-text dtypes
/// without calling `visit`. Utf8, LargeUtf8, and Utf8View share this
/// exact measurement contract.
pub(crate) fn visit_text_lengths(column: &ArrayRef, visit: &mut impl FnMut(Option<i64>)) -> bool {
    macro_rules! visit_cells {
        ($array:ty) => {{
            let array = column
                .as_any()
                .downcast_ref::<$array>()
                .expect("a text column downcasts to its string array");
            for row in 0..array.len() {
                visit((!array.is_null(row)).then(|| array.value(row).chars().count() as i64));
            }
            true
        }};
    }
    match column.data_type() {
        DataType::Utf8 => visit_cells!(StringArray),
        DataType::LargeUtf8 => visit_cells!(LargeStringArray),
        DataType::Utf8View => visit_cells!(StringViewArray),
        _ => false,
    }
}

/// Produces the submitted-cell `ProjectedValueLengthMax` result for
/// `selected_field_indices` of one validated raw target table.
///
/// Lowers physical field identity to exact `variable_name` keys — every
/// distinct selected field registers its key even when the maximum is
/// typed null, including an empty-named field (unlike the global length
/// aggregate, which skips empty `variable_name` cells). Text cells count
/// Unicode scalar values; empty text is a real `0`, nulls never
/// contribute, and an out-of-schema index is a caller-contract failure.
pub(crate) fn selected_variable_value_length_maxima(
    batches: &[RecordBatch],
    selected_field_indices: &[usize],
    budget: &Budget,
) -> Result<VariableLengthValues, EvaluationError> {
    validate_table(batches)?;
    let schema = batches[0].schema();
    let fields = schema.fields();
    let mut working = budget.reserve_working(0)?;
    let mut selected: HashMap<&str, (usize, Option<i64>)> = HashMap::new();
    for &field_index in selected_field_indices {
        let Some(field) = fields.get(field_index) else {
            return Err(EvaluationError::Backend {
                reason: format!(
                    "selected field index {field_index} is outside the validated table schema"
                ),
            });
        };
        if selected.contains_key(field.name().as_str()) {
            continue;
        }
        reserve_map_insert(&mut selected, &mut working)?;
        selected.insert(field.name().as_str(), (field_index, None));
    }

    for (field_index, maximum) in selected.values_mut() {
        for batch in batches {
            visit_text_lengths(batch.column(*field_index), &mut |cell| {
                if let Some(count) = cell {
                    *maximum = Some(maximum.map_or(count, |prior: i64| prior.max(count)));
                }
            });
        }
    }

    // Measure the ordered result before copying through the same
    // conservative B-tree allowance the summary aggregations use.
    // Empty names still occupy an entry even though their key payload
    // is zero bytes.
    let key_bytes = selected
        .keys()
        .try_fold(0usize, |bytes, name| checked_add(bytes, name.len()))?;
    let bytes = keyed_values_result_bytes(selected.len(), key_bytes)?;
    let permit = budget.reserve_result_owned(bytes)?;
    let values = selected
        .into_iter()
        .map(|(name, (_, maximum))| (name.to_string(), maximum))
        .collect();
    Ok(VariableLengthValues {
        values,
        _permit: permit,
    })
}

/// Owned result of a variable-length aggregation — the per-variable
/// values in lexical name order.
///
/// Keys are submitted-variable identities as exact, case-sensitive
/// UTF-8 strings. The representation never normalizes, filters, or
/// invents keys at lookup time; key-filtering rules belong to the
/// producer (the aggregate scan currently skips null and empty
/// `variable_name` cells). A present key may carry `None`, the typed
/// null measurement, which remains distinct from both a real `0` and
/// an absent key.
///
/// Obtained from [`global_max_variable_length`],
/// [`global_min_variable_length`], or [`max_variable_value_length`].
pub struct VariableLengthValues {
    values: BTreeMap<String, Option<i64>>,
    _permit: ResultPermit,
}

impl VariableLengthValues {
    /// The aggregated length per `variable_name` in lexical order —
    /// `None` where the variable appeared but every length cell was
    /// null (distinct from `Some(0)`).
    pub fn values(&self) -> &BTreeMap<String, Option<i64>> {
        &self.values
    }

    /// One variable's aggregate — `Some(None)` when it appeared
    /// only with null lengths, `None` when the table never named
    /// it.
    pub fn get(&self, name: &str) -> Option<Option<i64>> {
        self.values.get(name).copied()
    }
}

impl fmt::Debug for VariableLengthValues {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VariableLengthValues")
            .field("values", &self.values)
            .finish_non_exhaustive()
    }
}

/// The shared scan: group `variable_name` cells — null and `""` names
/// never register — and fold each row's `measure` cell. Columns bind
/// against the validated table before any row is scanned, so a typed
/// zero-row table still reports a missing or mistyped column.
///
/// # Errors
///
/// Returns [`EvaluationError`] when the table shape is invalid, a column
/// is missing or mistyped, or a reservation exceeds `budget`'s limits.
pub(crate) fn aggregate_variable_lengths(
    batches: &[RecordBatch],
    measure: LengthMeasure,
    budget: &Budget,
) -> Result<VariableLengthValues, EvaluationError> {
    let table = validate_table(batches)?;
    let name_index = bind_string(&table, "variable_name")?;
    let column = measure.column();
    let length_index =
        table
            .name_to_index
            .get(column)
            .copied()
            .ok_or_else(|| EvaluationError::UnknownColumn {
                name: column.to_string(),
            })?;
    if !matches!(table.field_types[length_index], DataType::Int64) {
        return Err(EvaluationError::IncompatibleTypes {
            reason: format!(
                "operation column {column:?} declares unsupported type {}",
                table.field_types[length_index]
            ),
        });
    }
    let mut working = budget.reserve_working(0)?;
    let mut grouped: HashMap<&str, Option<i64>> = HashMap::new();
    for batch in batches {
        let names = string_column(batch.column(name_index).as_ref())?;
        let lengths = batch
            .column(length_index)
            .as_any()
            .downcast_ref::<Int64Array>()
            .ok_or_else(|| EvaluationError::Backend {
                reason: "operation column has an unexpected array type".to_string(),
            })?;
        for row in 0..batch.num_rows() {
            let Some(name) = names.get(row) else { continue };
            if name.is_empty() {
                continue;
            }
            let input = (!lengths.is_null(row)).then(|| lengths.value(row));
            match grouped.get_mut(name) {
                Some(existing) => *existing = measure.update(*existing, input),
                None => {
                    reserve_map_insert(&mut grouped, &mut working)?;
                    grouped.insert(name, input);
                }
            }
        }
    }
    // Measure the ordered result before copying: a conservative
    // fixed B-tree node allowance, per-entry/splitting allowance, and
    // each owned key's payload.
    let key_bytes = grouped
        .keys()
        .try_fold(0usize, |bytes, name| checked_add(bytes, name.len()))?;
    let bytes = keyed_values_result_bytes(grouped.len(), key_bytes)?;
    let permit = budget.reserve_result_owned(bytes)?;
    let values: BTreeMap<String, Option<i64>> = grouped
        .into_iter()
        .map(|(name, length)| (name.to_string(), length))
        .collect();
    Ok(VariableLengthValues {
        values,
        _permit: permit,
    })
}

/// The greatest declared `variable_length` per `variable_name` —
/// the `global_max_variable_length` result over the evaluated
/// table's length-summary shape. Every distinct non-empty
/// `variable_name` cell registers a key — `Some` folding the
/// greatest non-null length across all batches, `None` when every
/// cell was null (`0` competes like any value); null and `""`
/// names are skipped. The result's keys sort lexicographically.
///
/// # Errors
///
/// Returns [`EvaluationError`] when the table shape is invalid,
/// `variable_name` or `variable_length` is missing or declares an
/// unadopted type, or a reservation exceeds `budget`'s limits.
pub fn global_max_variable_length(
    batches: &[RecordBatch],
    budget: &Budget,
) -> Result<VariableLengthValues, EvaluationError> {
    aggregate_variable_lengths(batches, LengthMeasure::DeclaredMax, budget)
}

/// The smallest declared `variable_length` per `variable_name` —
/// the `global_min_variable_length` counterpart of
/// [`global_max_variable_length`]: `None` only when every cell was
/// null, `0` an ordinary value.
///
/// # Errors
///
/// Returns [`EvaluationError`] under the same conditions as
/// [`global_max_variable_length`].
pub fn global_min_variable_length(
    batches: &[RecordBatch],
    budget: &Budget,
) -> Result<VariableLengthValues, EvaluationError> {
    aggregate_variable_lengths(batches, LengthMeasure::DeclaredMin, budget)
}

/// The greatest measured `variable_max_value_length` per
/// `variable_name` — the `max_variable_value_length` counterpart of
/// [`global_max_variable_length`] over the measured-length column.
///
/// # Errors
///
/// Returns [`EvaluationError`] under the same conditions as
/// [`global_max_variable_length`].
pub fn max_variable_value_length(
    batches: &[RecordBatch],
    budget: &Budget,
) -> Result<VariableLengthValues, EvaluationError> {
    aggregate_variable_lengths(batches, LengthMeasure::MeasuredMax, budget)
}

#[cfg(test)]
#[path = "variable_lengths_tests.rs"]
mod tests;
