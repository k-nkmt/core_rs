//! Standalone aggregation, metadata, and reference-data query operations.
//!
//! These are the same operations a rule's `Operations` block evaluates,
//! callable directly over caller-supplied Arrow tables and reference inputs —
//! no rule definition and no `$id` indirection:
//!
//! - Counts and distinct values: [`record_count`], [`distinct`],
//!   [`grouped_record_count`], [`grouped_distinct`], and the multi-column
//!   typed/null-aware `*_by` grouped variants.
//! - Extrema, means, and dates: [`min`], [`max`], [`mean`], [`min_date`],
//!   [`max_date`], and the CDISC `--DY` study-day difference [`dy`].
//! - Row transformations: [`map`] and [`split_by`], producing per-row
//!   columns in original row order.
//! - Submission metadata queries: [`dataset_names`], [`variable_exists`],
//!   [`variable_is_null`], [`variable_count`], [`study_domains`],
//!   [`get_column_order_from_dataset`], [`referenced_domain_variable_names`],
//!   [`extract_metadata`], and the variable-length summaries.
//! - Reference queries: Library domain/variable queries, CT codelist queries,
//!   external-dictionary version and validity lookups, and the bundled
//!   [`get_countries`] codelists.
//! - Table-free list operations: [`minus`] and [`intersect`].
//!
//! Every operation binds all referenced columns against validated table
//! metadata before scanning any row, so zero-row tables still report missing
//! or mistyped columns. An optional filter is a conjunction of byte-exact
//! string equality tests — case and whitespace significant, nothing trimmed —
//! where a null cell never matches. Memory for working space and returned
//! results is reserved up front against a [`Budget`], so a
//! capacity failure never leaves a partial allocation behind.

use crate::check::engine::{TableMetadata, validate_table};
use crate::check::table_checks::{Cell, cell_at, exact_i64};
use crate::core::budget::{Budget, ResultPermit, WorkingPermit};
use crate::core::dataset::DatasetEntry;
use crate::core::decimal::{DecimalParts, cmp_decimal_parts, supported_decimal128};
use crate::core::error::{CapacityResource, EvaluationError};
use crate::reference::define_xml::{DatasetResolution, DefineDataset, DefineMetadata};
use crate::reference::external_dictionary::{ExternalDictionary, ExternalDictionaryType};
use crate::reference::metadata::{MetadataInputError, submission_name, submission_size};
use crate::rule::OutputValue;
use arrow_array::{
    Array, BooleanArray, Decimal128Array, Float16Array, Float32Array, Float64Array, Int8Array,
    Int16Array, Int32Array, Int64Array, LargeStringArray, RecordBatch, StringArray,
    StringViewArray, UInt8Array, UInt16Array, UInt32Array, UInt64Array,
};
use arrow_schema::{DataType, Schema};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::mem::size_of;
use std::sync::Arc;

mod aggregate;
mod ct;
mod grouped;
mod library;
mod row_dictionary;
mod row_lists;
mod row_map;
mod row_split;
pub(crate) mod variable_lengths;

pub use aggregate::{AggregateValue, dy, max, max_date, mean, min, min_date};
pub(crate) use aggregate::{ExtremaKind, rule_scalar_extrema, rule_scalar_mean};
pub use ct::{
    CodelistLevel, CodelistReturnType, CtAttribute, CtCondition, codelist_extensible,
    codelist_terms, define_extended_terms_in_ct, define_extensible_codelists,
    get_codelist_attributes, valid_codelist_dates,
};
pub(crate) use ct::{
    CtListQuery, FixedCtVersion, matching_codelists_for_code, select_single_ct_body,
    select_study_ct_bodies,
};
pub(crate) use grouped::{
    BoundGroupedCountBy, BoundGroupedDistinctBy, BoundGroupedExtrema, CompositeGroupedSet,
    GroupColumns, NumericKey, grouped_numeric_distinct,
};
pub use grouped::{
    GroupKeyPart, GroupedValues, grouped_distinct_by, grouped_max_by, grouped_max_date_by,
    grouped_min_by, grouped_min_date_by, grouped_record_count_by,
};
pub(crate) use library::LibraryListQuery;
pub use library::{
    domain_is_custom, domain_label, expected_variables, get_column_order_from_library,
    get_dataset_filtered_variables, get_library_class_domains, get_model_column_order,
    get_model_filtered_variables, get_parent_model_column_order,
    label_referenced_variable_metadata, permissible_variables, related_domain_is_custom,
    required_variables, standard_domains, variable_names,
};
pub use row_dictionary::{
    DictionaryMatchColumn, valid_external_dictionary_code, valid_external_dictionary_value,
};
pub(crate) use row_dictionary::{
    RowDictionaryLookup, bind_row_dictionary, preflight_dictionary_lookup,
};
pub(crate) use row_lists::{RowListKind, RowListQuery, RowLists, collect_row_lists};
pub use row_map::{MapEntry, MappedColumn, map};
pub(crate) use row_map::{MapStructureError, RowMap, analyze_map_entries, bind_row_map};
pub(crate) use row_split::{RowSplit, bind_row_split, split_list_data_type};
pub use row_split::{SplitColumn, split_by};
pub use variable_lengths::{
    VariableLengthValues, global_max_variable_length, global_min_variable_length,
    max_variable_value_length,
};

/// Whether every cell of `name` is missing. A missing column, zero rows,
/// Arrow logical nulls, Float16/32/64 NaN, empty text, and text containing
/// only ASCII space/tab/newline/carriage-return count as missing; numeric
/// zero, `false`, and other text do not. Other Arrow types treat only
/// logical nulls as missing.
pub fn variable_is_null(batches: &[RecordBatch], name: &str) -> Result<bool, EvaluationError> {
    let metadata = validate_table(batches)?;
    let Some(index) = metadata.name_to_index.get(name).copied() else {
        return Ok(true);
    };
    for batch in batches {
        let column = batch.column(index);
        let logical_nulls = column.logical_nulls();
        for row in 0..batch.num_rows() {
            let logically_null = logical_nulls
                .as_ref()
                .is_some_and(|nulls| nulls.is_null(row));
            if !logically_null && !missing_cell(column.as_ref(), row) {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

fn missing_cell(array: &dyn Array, row: usize) -> bool {
    if array.is_null(row) {
        return true;
    }
    macro_rules! typed {
        ($ty:ty, $missing:expr) => {{
            let typed = array
                .as_any()
                .downcast_ref::<$ty>()
                .expect("array type matches its declared data type");
            let missing: fn(&$ty, usize) -> bool = $missing;
            missing(typed, row)
        }};
    }
    match array.data_type() {
        DataType::Utf8 => typed!(StringArray, |array, row| {
            array
                .value(row)
                .bytes()
                .all(|byte| matches!(byte, b' ' | b'\t' | b'\n' | b'\r'))
        }),
        DataType::LargeUtf8 => typed!(LargeStringArray, |array, row| {
            array
                .value(row)
                .bytes()
                .all(|byte| matches!(byte, b' ' | b'\t' | b'\n' | b'\r'))
        }),
        DataType::Utf8View => typed!(StringViewArray, |array, row| {
            array
                .value(row)
                .bytes()
                .all(|byte| matches!(byte, b' ' | b'\t' | b'\n' | b'\r'))
        }),
        DataType::Float16 => typed!(Float16Array, |array, row| array.value(row).is_nan()),
        DataType::Float32 => typed!(Float32Array, |array, row| array.value(row).is_nan()),
        DataType::Float64 => typed!(Float64Array, |array, row| array.value(row).is_nan()),
        DataType::Boolean => typed!(BooleanArray, |_, _| false),
        DataType::Int8 => typed!(Int8Array, |_, _| false),
        DataType::Int16 => typed!(Int16Array, |_, _| false),
        DataType::Int32 => typed!(Int32Array, |_, _| false),
        DataType::Int64 => typed!(Int64Array, |_, _| false),
        DataType::UInt8 => typed!(UInt8Array, |_, _| false),
        DataType::UInt16 => typed!(UInt16Array, |_, _| false),
        DataType::UInt32 => typed!(UInt32Array, |_, _| false),
        DataType::UInt64 => typed!(UInt64Array, |_, _| false),
        _ => false,
    }
}

/// Approximate per-entry bytes reserved for a distinct value: the
/// `String` header plus its hash-table slot. The value payload itself
/// is accounted separately by `value.len()`.
pub(crate) const DISTINCT_ENTRY_OVERHEAD_BYTES: usize = 32;

/// Which aggregation an [`Operation`] performs, and the column it
/// reads.
#[derive(Debug)]
pub(crate) enum OperationKind {
    /// Count matching physical rows. `name`, when given, must resolve
    /// to a column but any declared type is accepted and its nulls are
    /// still counted.
    RecordCount { name: Option<String> },
    /// Collect the set of distinct values of `name` over matching
    /// rows; `name` must resolve to a `Utf8`/`LargeUtf8`,
    /// `Int64`, or `Float64` column.
    Distinct { name: String },
}

/// A `record_count` or `distinct` operation with an optional row filter.
#[derive(Debug)]
pub(crate) struct Operation {
    kind: OperationKind,
    /// `(column, value)` equality conditions, ANDed per row.
    filter: Vec<(String, String)>,
    /// Whether count filters treat one trailing `&` as a prefix marker.
    prefix_filters: bool,
}

/// The value produced by [`Operation::evaluate`].
pub(crate) enum OperationValue {
    /// Number of matching rows.
    Count(i64),
    /// Sorted distinct values plus the working reservation that
    /// approximates their storage.
    Distinct(TypedDistinctValues),
}

/// Owned result of a `distinct` operation.
///
/// Obtained from [`distinct`].
pub struct DistinctValues {
    values: Vec<String>,
    permit: WorkingPermit,
}

impl DistinctValues {
    /// The deduplicated non-null values, sorted byte-wise. Case,
    /// whitespace, and `""` are preserved verbatim.
    pub fn values(&self) -> &[String] {
        &self.values
    }

    /// Splits the result so the membership leaf can take ownership of
    /// the sorted list while the caller keeps the reservation alive.
    pub(crate) fn into_parts(self) -> (Vec<String>, WorkingPermit) {
        (self.values, self.permit)
    }
}

impl std::fmt::Debug for DistinctValues {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DistinctValues")
            .field("values", &self.values)
            .finish_non_exhaustive()
    }
}

/// The typed result of an ungrouped `distinct`: a text set for
/// `Utf8`/`LargeUtf8` sources, a numeric set for `Int64`/`Float64`
/// sources — each sorted under its own type so membership tests stay
/// exact and no value round-trips through a lossy representation.
///
/// Obtained from [`distinct_typed`].
#[derive(Debug)]
pub enum TypedDistinctValues {
    /// Byte-sorted text values — the result [`distinct`] returns.
    Text(DistinctValues),
    /// Numerically sorted values in the source column's declared type.
    Numeric(NumericDistinctValues),
}

/// Owned numeric result of [`distinct_typed`].
pub struct NumericDistinctValues {
    values: NumericDistinctMembers,
    _permit: WorkingPermit,
}

/// The sorted members of a numeric `distinct` result, keyed by the
/// source column's declared type.
#[derive(Debug)]
pub enum NumericDistinctMembers {
    /// `Int64` source values in numeric order.
    Int64(Vec<i64>),
    /// `Float32` source values in `total_cmp` order — `NaN` never
    /// occurs and `-0.0` stores as `0.0`.
    Float32(Vec<f32>),
    /// `Float64` source values in `total_cmp` order — `NaN` never
    /// occurs (a `NaN` cell is missing) and `-0.0` stores as `0.0`.
    Float64(Vec<f64>),
    /// Decimal128 source coefficients in numeric order, retained in the
    /// source column's scale.
    Decimal128(Vec<i128>, i8),
}

impl NumericDistinctValues {
    /// The sorted members, keyed by the source type.
    pub fn values(&self) -> &NumericDistinctMembers {
        &self.values
    }

    /// Whether the set holds no members.
    pub(crate) fn is_empty(&self) -> bool {
        match &self.values {
            NumericDistinctMembers::Int64(values) => values.is_empty(),
            NumericDistinctMembers::Float32(values) => values.is_empty(),
            NumericDistinctMembers::Float64(values) => values.is_empty(),
            NumericDistinctMembers::Decimal128(values, _) => values.is_empty(),
        }
    }

    /// Copies the typed members into a shared form for rule binding.
    /// The copy carries its own measured working reservation, so the
    /// standalone result and every plan leaf can drop independently.
    pub(crate) fn shared_copy(&self, budget: &Budget) -> Result<Arc<Self>, EvaluationError> {
        let (len, width) = match &self.values {
            NumericDistinctMembers::Int64(values) => (values.len(), size_of::<i64>()),
            NumericDistinctMembers::Float32(values) => (values.len(), size_of::<f32>()),
            NumericDistinctMembers::Float64(values) => (values.len(), size_of::<f64>()),
            NumericDistinctMembers::Decimal128(values, _) => (values.len(), size_of::<i128>()),
        };
        let bytes = len
            .checked_mul(width)
            .and_then(|payload| {
                len.checked_mul(DISTINCT_ENTRY_OVERHEAD_BYTES)
                    .and_then(|entries| payload.checked_add(entries))
            })
            .and_then(|payload| {
                payload.checked_add(size_of::<Self>() + size_of::<NumericDistinctMembers>())
            })
            .ok_or_else(|| EvaluationError::CapacityExceeded {
                resource: CapacityResource::WorkingSet,
                needed: usize::MAX,
                limit: usize::MAX,
            })?;
        let permit = budget.reserve_working(bytes)?;
        let values = match &self.values {
            NumericDistinctMembers::Int64(values) => NumericDistinctMembers::Int64(values.clone()),
            NumericDistinctMembers::Float32(values) => {
                NumericDistinctMembers::Float32(values.clone())
            }
            NumericDistinctMembers::Float64(values) => {
                NumericDistinctMembers::Float64(values.clone())
            }
            NumericDistinctMembers::Decimal128(values, scale) => {
                NumericDistinctMembers::Decimal128(values.clone(), *scale)
            }
        };
        Ok(Arc::new(Self {
            values,
            _permit: permit,
        }))
    }

    /// Whether `cell` is a member. Binary numeric values compare by
    /// their exact held values across `Int64`/`Float32`/`Float64`;
    /// Decimal members compare mathematically with Decimal and integer
    /// cells. Decimal and binary floating-point values never meet here —
    /// binding rejects that pair before rows are scanned.
    pub(crate) fn contains(&self, cell: Cell<'_>) -> bool {
        fn binary_value(cell: Cell<'_>) -> Option<f64> {
            match cell {
                Cell::Int(value) => {
                    let value64 = value as f64;
                    (exact_i64(value64) == Some(value)).then_some(value64)
                }
                Cell::Float32(bits) => Some(f64::from(f32::from_bits(bits))),
                Cell::Float(bits) => Some(f64::from_bits(bits)),
                _ => None,
            }
        }
        fn integer_value(cell: Cell<'_>) -> Option<i64> {
            match cell {
                Cell::Int(value) => Some(value),
                Cell::Float32(bits) => exact_i64(f64::from(f32::from_bits(bits))),
                Cell::Float(bits) => exact_i64(f64::from_bits(bits)),
                Cell::Decimal(coefficient, 0) => i64::try_from(coefficient).ok(),
                _ => None,
            }
        }
        fn decimal_cmp(coefficient: i128, scale: i8, cell: Cell<'_>) -> Option<std::cmp::Ordering> {
            let member = DecimalParts::decimal128(coefficient, scale);
            let cell = match cell {
                Cell::Decimal(coefficient, scale) => DecimalParts::decimal128(coefficient, scale),
                Cell::Int(value) => DecimalParts::int64(value),
                _ => return None,
            };
            Some(cmp_decimal_parts(&member, &cell))
        }
        match (&self.values, cell) {
            (NumericDistinctMembers::Int64(values), cell) => {
                integer_value(cell).is_some_and(|value| values.binary_search(&value).is_ok())
            }
            (NumericDistinctMembers::Float32(values), cell) => {
                binary_value(cell).is_some_and(|value| {
                    values
                        .binary_search_by(|member| f64::from(*member).total_cmp(&value))
                        .is_ok()
                })
            }
            (NumericDistinctMembers::Float64(values), cell) => {
                binary_value(cell).is_some_and(|value| {
                    values
                        .binary_search_by(|member| member.total_cmp(&value))
                        .is_ok()
                })
            }
            (NumericDistinctMembers::Decimal128(values, scale), cell) => values
                .binary_search_by(|member| {
                    decimal_cmp(*member, *scale, cell).unwrap_or(std::cmp::Ordering::Greater)
                })
                .is_ok(),
        }
    }
}

impl std::fmt::Debug for NumericDistinctValues {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NumericDistinctValues")
            .field("values", &self.values)
            .finish_non_exhaustive()
    }
}

/// Owned result of [`minus`]: the surviving left values.
///
/// Obtained from [`minus`].
pub struct StringList {
    values: Vec<String>,
    _permit: ResultPermit,
}

impl StringList {
    /// The surviving values in left first-occurrence order — case,
    /// whitespace, and `""` preserved verbatim.
    pub fn values(&self) -> &[String] {
        &self.values
    }

    /// An owned copy of borrowed text values in iterator order —
    /// `""` and duplicates preserved — reserved before copying: the
    /// text payload plus one `String` slot per value.
    pub(crate) fn copy<'a>(
        values: impl Iterator<Item = &'a str> + Clone,
        budget: &Budget,
    ) -> Result<Self, EvaluationError> {
        let count = values.clone().count();
        let bytes = count
            .checked_mul(size_of::<String>())
            .and_then(|slots| {
                values
                    .clone()
                    .try_fold(slots, |payload, text| payload.checked_add(text.len()))
            })
            .ok_or_else(|| EvaluationError::CapacityExceeded {
                resource: CapacityResource::ResultSet,
                needed: usize::MAX,
                limit: usize::MAX,
            })?;
        let _permit = budget.reserve_result_owned(bytes)?;
        Ok(Self {
            values: values.map(str::to_string).collect(),
            _permit,
        })
    }

    /// Wraps the list in an `Arc`, reserving the shared allocation
    /// once inside the result's own permit, so report findings can
    /// hold a reference without copying.
    pub(crate) fn into_shared(mut self) -> Result<Arc<Self>, EvaluationError> {
        self._permit
            .grow(size_of::<Self>() + 2 * size_of::<usize>())?;
        Ok(Arc::new(self))
    }
}

/// One `minus`/`intersect` operand inside a rule `Operations`
/// item: a literal string list, or the `$id` of an earlier
/// operation's list/set result.
#[derive(Debug, Clone)]
pub enum ListOperand {
    /// Literal string items — `$`-shaped text stays literal.
    Values(Arc<[String]>),
    /// A `$id` reference to an earlier operation's string result.
    Operation(String),
}

impl PartialEq for StringList {
    fn eq(&self, other: &Self) -> bool {
        self.values == other.values
    }
}

impl std::fmt::Debug for StringList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StringList")
            .field("values", &self.values)
            .finish_non_exhaustive()
    }
}

/// The `name` values that survive removing every `subtract` value —
/// a standalone list difference needing no Arrow table or dataset.
/// Matching is raw UTF-8 equality: case, whitespace, and `""` are
/// ordinary values, nothing folds or trims. `name` keeps each
/// surviving value's first occurrence in input order, so `subtract`
/// doubles as a deduplicator when empty. Either list may be empty:
/// an empty `name` yields an empty [`StringList`] without touching
/// working capacity.
///
/// # Errors
///
/// Returns [`EvaluationError::CapacityExceeded`] when the working or
/// result reservation would exceed `budget`'s limits.
pub fn minus(
    name: &[String],
    subtract: &[String],
    budget: &Budget,
) -> Result<StringList, EvaluationError> {
    /// Records `value` in `seen` once, reserving the entry's slot
    /// overhead; returns whether the value was newly seen.
    fn remember<'a>(
        seen: &mut HashSet<&'a str>,
        value: &'a str,
        working: &mut WorkingPermit,
    ) -> Result<bool, EvaluationError> {
        if seen.contains(value) {
            return Ok(false);
        }
        working.grow(DISTINCT_ENTRY_OVERHEAD_BYTES)?;
        seen.try_reserve(1)
            .map_err(|_| minus_capacity(CapacityResource::WorkingSet))?;
        Ok(seen.insert(value))
    }

    let mut values = Vec::new();
    let mut permit = budget.reserve_result_owned(0)?;
    if !name.is_empty() {
        let mut working = budget.reserve_working(0)?;
        let mut seen = HashSet::new();
        for value in subtract {
            remember(&mut seen, value, &mut working)?;
        }
        for value in name {
            if !remember(&mut seen, value, &mut working)? {
                continue;
            }
            if values.len() == values.capacity() {
                let additional = values.capacity().max(4);
                let bytes = additional
                    .checked_mul(size_of::<String>())
                    .ok_or_else(|| minus_capacity(CapacityResource::ResultSet))?;
                permit.grow(bytes)?;
                values
                    .try_reserve_exact(additional)
                    .map_err(|_| minus_capacity(CapacityResource::ResultSet))?;
            }
            permit.grow(value.len())?;
            values.push(value.clone());
        }
    }
    Ok(StringList {
        values,
        _permit: permit,
    })
}

/// The `name` values that also appear in `subtract`, in left
/// first-occurrence order — a standalone list intersection reading no
/// Arrow table or submission inventory. `None` items never
/// participate and `""` is an ordinary value. With
/// `case_sensitive: false` both sides fold through Unicode uppercase;
/// the surviving text is the matched right value's — verbatim
/// case-sensitively, its uppercase fold otherwise. Each right value
/// matches once, so a repeated left value drops with the right
/// occurrence it consumed.
///
/// # Errors
///
/// Returns [`EvaluationError::CapacityExceeded`] when a reservation
/// would exceed `budget`'s limits.
pub fn intersect(
    name: &[Option<&str>],
    subtract: &[Option<&str>],
    case_sensitive: bool,
    budget: &Budget,
) -> Result<StringList, EvaluationError> {
    ordered_intersection(
        name.iter().copied().flatten(),
        subtract.iter().copied().flatten(),
        case_sensitive,
        budget,
    )
}

/// `text` under the comparison fold; the permit guard holds the
/// owned copy's exact `to_uppercase` bytes as a transient
/// reservation the caller drops at iteration end.
fn folded<'a>(
    text: &'a str,
    case_sensitive: bool,
    budget: &Budget,
) -> Result<(Cow<'a, str>, Option<WorkingPermit>), EvaluationError> {
    if case_sensitive {
        return Ok((Cow::Borrowed(text), None));
    }
    let mut bytes = 0usize;
    for c in text.chars().flat_map(char::to_uppercase) {
        bytes = bytes
            .checked_add(c.len_utf8())
            .ok_or_else(|| minus_capacity(CapacityResource::WorkingSet))?;
    }
    let transient = budget.reserve_working(bytes)?;
    Ok((Cow::Owned(text.to_uppercase()), Some(transient)))
}

/// The shared engine of [`intersect`], taking any iterator of
/// `&str` per operand so callers can hand over filtered views. The
/// right values index under the comparison fold — borrowed verbatim
/// case-sensitively, an owned Unicode uppercase otherwise — and each
/// left value survives when its folded form removes a right entry;
/// `take` makes every right value consumable once and yields the
/// surviving text, so first left occurrence wins and later
/// duplicates drop. The folded copies'
/// transient bytes are reserved exactly before allocation and
/// released when each iteration ends; surviving right entries stay
/// accounted under the shared working permit until the loop is done.
pub(crate) fn ordered_intersection<'a>(
    name: impl IntoIterator<Item = &'a str>,
    subtract: impl IntoIterator<Item = &'a str>,
    case_sensitive: bool,
    budget: &Budget,
) -> Result<StringList, EvaluationError> {
    let mut working = budget.reserve_working(0)?;
    let mut right: HashSet<Cow<'a, str>> = HashSet::new();
    for text in subtract {
        let (key, _transient) = folded(text, case_sensitive, budget)?;
        if right.contains(key.as_ref()) {
            continue;
        }
        working.grow(key.len() + DISTINCT_ENTRY_OVERHEAD_BYTES)?;
        right
            .try_reserve(1)
            .map_err(|_| minus_capacity(CapacityResource::WorkingSet))?;
        right.insert(key);
    }
    let mut values = Vec::new();
    let mut permit = budget.reserve_result_owned(0)?;
    for text in name {
        let (key, _transient) = folded(text, case_sensitive, budget)?;
        let Some(matched) = right.take(key.as_ref()) else {
            continue;
        };
        if values.len() == values.capacity() {
            let additional = values.capacity().max(4);
            let bytes = additional
                .checked_mul(size_of::<String>())
                .ok_or_else(|| minus_capacity(CapacityResource::ResultSet))?;
            permit.grow(bytes)?;
            values
                .try_reserve_exact(additional)
                .map_err(|_| minus_capacity(CapacityResource::ResultSet))?;
        }
        permit.grow(matched.len())?;
        values.push(matched.into_owned());
    }
    Ok(StringList {
        values,
        _permit: permit,
    })
}

/// The shared engine of a rule `minus` — the `name` values whose
/// fold appears in no `subtract` value, in left first-occurrence
/// order, taking any iterator of `&str` per operand like
/// [`ordered_intersection`]. Each side folds through the comparison
/// fold — verbatim case-sensitively, Unicode uppercase otherwise —
/// and the surviving text is that fold, so a folded difference
/// reports the retained left values uppercased. Left values dedup
/// on the fold; `""` is an ordinary value.
///
/// # Errors
///
/// Returns [`EvaluationError::CapacityExceeded`] when a reservation
/// would exceed `budget`'s limits.
pub(crate) fn ordered_difference<'a>(
    name: impl IntoIterator<Item = &'a str>,
    subtract: impl IntoIterator<Item = &'a str>,
    case_sensitive: bool,
    budget: &Budget,
) -> Result<StringList, EvaluationError> {
    let mut values = Vec::new();
    let mut permit = budget.reserve_result_owned(0)?;
    let mut working = budget.reserve_working(0)?;
    let mut seen: HashSet<Cow<'a, str>> = HashSet::new();
    for text in subtract {
        let (key, _transient) = folded(text, case_sensitive, budget)?;
        if seen.contains(key.as_ref()) {
            continue;
        }
        working.grow(key.len() + DISTINCT_ENTRY_OVERHEAD_BYTES)?;
        seen.try_reserve(1)
            .map_err(|_| minus_capacity(CapacityResource::WorkingSet))?;
        seen.insert(key);
    }
    for text in name {
        let (key, _transient) = folded(text, case_sensitive, budget)?;
        if seen.contains(key.as_ref()) {
            continue;
        }
        working.grow(key.len() + DISTINCT_ENTRY_OVERHEAD_BYTES)?;
        seen.try_reserve(1)
            .map_err(|_| minus_capacity(CapacityResource::WorkingSet))?;
        if values.len() == values.capacity() {
            let additional = values.capacity().max(4);
            let bytes = additional
                .checked_mul(size_of::<String>())
                .ok_or_else(|| minus_capacity(CapacityResource::ResultSet))?;
            permit.grow(bytes)?;
            values
                .try_reserve_exact(additional)
                .map_err(|_| minus_capacity(CapacityResource::ResultSet))?;
        }
        permit.grow(key.len())?;
        values.push(key.to_string());
        seen.insert(key);
    }
    drop(working);
    Ok(StringList {
        values,
        _permit: permit,
    })
}

/// The sorted `alpha_3` codes of the selected codelist —
/// `Some("ISO 3166")` the ISO 3166 list, `Some("GENC")` the GENC
/// list, and anything else, including `None`, their combination.
/// Reads no table or submission input: the bundled code files are
/// transcribed from the MIT-licensed CDISC CORE rules engine
/// country-code tables (see THIRD_PARTY_NOTICES.yml).
///
/// # Errors
///
/// Returns [`EvaluationError::CapacityExceeded`] when the result
/// reservation would exceed `budget`'s limits.
pub fn get_countries(
    codelist: Option<&str>,
    budget: &Budget,
) -> Result<StringList, EvaluationError> {
    let codes = match codelist {
        Some("ISO 3166") => include_str!("country_alpha3_iso.txt"),
        Some("GENC") => include_str!("country_alpha3_genc.txt"),
        _ => include_str!("country_alpha3_combined.txt"),
    };
    let mut values = Vec::new();
    let mut permit = budget.reserve_result_owned(0)?;
    for code in codes.split_ascii_whitespace() {
        if values.len() == values.capacity() {
            let additional = values.capacity().max(4);
            let bytes = additional
                .checked_mul(size_of::<String>())
                .ok_or_else(|| minus_capacity(CapacityResource::ResultSet))?;
            permit.grow(bytes)?;
            values
                .try_reserve_exact(additional)
                .map_err(|_| minus_capacity(CapacityResource::ResultSet))?;
        }
        permit.grow(code.len())?;
        values.push(code.to_string());
    }
    Ok(StringList {
        values,
        _permit: permit,
    })
}

/// The submission names of `entries`, ASCII-uppercased and
/// deduplicated in first-occurrence order — a standalone operation
/// over the submission inventory that reads no table data. Each
/// entry's name is its explicit name or its schema's `name` metadata
/// compared by exact text; an entry with neither fails the call.
///
/// # Errors
///
/// Returns [`MetadataInputError`] when an entry's name is missing or
/// conflicts with its schema metadata, or when a reservation would
/// exceed `budget`'s limits.
pub fn dataset_names(
    entries: &[DatasetEntry<'_>],
    budget: &Budget,
) -> Result<StringList, MetadataInputError> {
    let mut permit = budget.reserve_result_owned(0)?;
    let mut values = Vec::new();
    if !entries.is_empty() {
        let mut working = budget.reserve_working(0)?;
        let mut seen = HashSet::new();
        for entry in entries {
            let name = submission_name(*entry)?;
            let _uppercase = budget.reserve_working(name.len())?;
            let upper = name.to_ascii_uppercase();
            if seen.contains(&upper) {
                continue;
            }
            working.grow(upper.len() + DISTINCT_ENTRY_OVERHEAD_BYTES)?;
            seen.try_reserve(1)
                .map_err(|_| minus_capacity(CapacityResource::WorkingSet))?;
            seen.insert(upper.clone());
            if values.len() == values.capacity() {
                let additional = values.capacity().max(4);
                let bytes = additional
                    .checked_mul(size_of::<String>())
                    .ok_or_else(|| minus_capacity(CapacityResource::ResultSet))?;
                permit.grow(bytes)?;
                values
                    .try_reserve_exact(additional)
                    .map_err(|_| minus_capacity(CapacityResource::ResultSet))?;
            }
            permit.grow(upper.len())?;
            values.push(upper);
        }
    }
    Ok(StringList {
        values,
        _permit: permit,
    })
}

/// Reads one submission metadata attribute as a typed scalar:
/// `"dataset_name"` resolves to the ASCII-uppercased submission name
/// and `"dataset_size"` to the byte size, from the entry's explicit
/// inputs or its Arrow schema metadata. Any other `name` reports
/// [`MetadataInputError::UnknownAttribute`]. Reads no table rows.
///
/// # Errors
///
/// Returns [`MetadataInputError`] when the attribute is missing or
/// malformed, the explicit and schema values conflict, or `name` is
/// not a known metadata column.
pub fn extract_metadata(
    entry: DatasetEntry<'_>,
    name: &str,
) -> Result<crate::OutputValue, MetadataInputError> {
    match name {
        "dataset_name" => Ok(crate::OutputValue::Text(
            submission_name(entry)?.to_ascii_uppercase(),
        )),
        "dataset_size" => Ok(crate::OutputValue::Int64(submission_size(entry)?)),
        _ => Err(MetadataInputError::UnknownAttribute(name.to_owned())),
    }
}

/// Whether `entry`'s schema declares a field named `name` — the
/// `variable_exists` result. `name` compares byte-exactly against
/// the Arrow field names; a `--`-prefixed name expands against the
/// entry's domain. The entry's schema is required before the lookup.
///
/// # Errors
///
/// Returns [`MetadataInputError::MissingSchema`] when the entry
/// carries no schema, or [`MetadataInputError::MissingDomain`] when a
/// `--` name needs a domain the entry does not carry.
pub fn variable_exists(entry: DatasetEntry<'_>, name: &str) -> Result<bool, MetadataInputError> {
    let schema = entry.schema().ok_or(MetadataInputError::MissingSchema)?;
    if let Some(suffix) = name.strip_prefix("--") {
        let domain = entry.domain().ok_or(MetadataInputError::MissingDomain)?;
        Ok(schema
            .fields()
            .iter()
            .any(|field| field.name().strip_prefix(domain) == Some(suffix)))
    } else {
        Ok(schema.fields().iter().any(|field| field.name() == name))
    }
}

pub(crate) fn variable_exists_in_domain(
    entries: &[DatasetEntry<'_>],
    domain: &str,
    name: &str,
) -> Result<Option<bool>, MetadataInputError> {
    let matching: Vec<_> = entries
        .iter()
        .enumerate()
        .filter_map(|(i, entry)| (entry.domain() == Some(domain)).then_some(i))
        .collect();
    match matching.as_slice() {
        [] => Ok(None),
        [i] => variable_exists(entries[*i], name).map(Some),
        _ => {
            let groups = crate::core::domain_table::DomainGroups::new(entries);
            let Some(group) = groups.group_for_inputs(&matching) else {
                return Ok(None);
            };
            group.dataset_class(entries)?;
            let mut exists = false;
            for &i in group.sources() {
                exists |= variable_exists(entries[i], name)?;
            }
            Ok(Some(exists))
        }
    }
}

/// The number of listed datasets whose schema declares `name` — the
/// `variable_count` result over the whole submission. `name`
/// starting `--` is a wildcard over `<physical name><suffix>`: each
/// entry's uppercase submission name is the prefix a matching field
/// must carry. Otherwise a nonempty `target_domain` whose
/// ASCII-case-insensitive prefix `name` carries strips to the same
/// suffix wildcard; a `name` matching neither form is an exact field
/// name (so a plain `STUDYID` counts across every dataset).
/// `target_domain` itself never contributes a prefix.
///
/// Every listed entry's schema — and, for the wildcard form, its
/// submission name — is required, including entries outside the
/// caller's Scope. Each dataset counts at most once.
///
/// # Errors
///
/// Returns [`MetadataInputError`] when an entry's schema or a needed
/// submission name is missing or conflicts with schema metadata, or
/// the count overflows `i64`.
pub fn variable_count(
    entries: &[DatasetEntry<'_>],
    target_domain: Option<&str>,
    name: &str,
) -> Result<i64, MetadataInputError> {
    // `None` for an exact field name; `Some(suffix)` for a
    // `<physical name><suffix>` wildcard.
    let suffix = if let Some(rest) = name.strip_prefix("--") {
        Some(rest)
    } else {
        target_domain
            .filter(|domain| !domain.is_empty())
            .filter(|domain| {
                name.get(..domain.len())
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case(domain))
            })
            .map(|domain| &name[domain.len()..])
    };
    let mut count = 0i64;
    for entry in entries {
        let schema = entry.schema().ok_or(MetadataInputError::MissingSchema)?;
        let matched = match suffix {
            Some(suffix) => {
                let physical = submission_name(*entry)?;
                schema.fields().iter().any(|field| {
                    field.name().strip_suffix(suffix).is_some_and(|prefix| {
                        prefix
                            .bytes()
                            .eq(physical.bytes().map(|b| b.to_ascii_uppercase()))
                    })
                })
            }
            None => schema.fields().iter().any(|field| field.name() == name),
        };
        if matched {
            count = count
                .checked_add(1)
                .ok_or_else(|| minus_capacity(CapacityResource::WorkingSet))?;
        }
    }
    Ok(count)
}

/// The submitted datasets' domain codes in first-appearance order —
/// a `study_domains` result reading no table data. Every entry
/// contributes its own declared domain, not its parent: an absent domain
/// is [`MetadataInputError::MissingDomain`], while an explicitly
/// empty domain is an ordinary value listed like any other.
///
/// # Errors
///
/// Returns [`MetadataInputError`] when an entry's domain is missing
/// or a reservation would exceed `budget`'s limits.
pub fn study_domains(
    entries: &[DatasetEntry<'_>],
    budget: &Budget,
) -> Result<StringList, MetadataInputError> {
    let mut permit = budget.reserve_result_owned(0)?;
    let mut values = Vec::new();
    if !entries.is_empty() {
        let mut working = budget.reserve_working(0)?;
        let mut seen = HashSet::new();
        for entry in entries {
            let domain = entry.domain().ok_or(MetadataInputError::MissingDomain)?;
            if seen.contains(domain) {
                continue;
            }
            working.grow(domain.len() + DISTINCT_ENTRY_OVERHEAD_BYTES)?;
            seen.try_reserve(1)
                .map_err(|_| minus_capacity(CapacityResource::WorkingSet))?;
            seen.insert(domain);
            if values.len() == values.capacity() {
                let additional = values.capacity().max(4);
                let bytes = additional
                    .checked_mul(size_of::<String>())
                    .ok_or_else(|| minus_capacity(CapacityResource::ResultSet))?;
                permit.grow(bytes)?;
                values
                    .try_reserve_exact(additional)
                    .map_err(|_| minus_capacity(CapacityResource::ResultSet))?;
            }
            permit.grow(domain.len())?;
            values.push(domain.to_string());
        }
    }
    Ok(StringList {
        values,
        _permit: permit,
    })
}

/// The dataset's declared column names, ASCII-uppercased and in
/// schema order — a `get_column_order_from_dataset` result. Only the
/// schema is read, so a typed zero-row table still reports its
/// declared order.
///
/// # Errors
///
/// Returns [`EvaluationError::CapacityExceeded`] when the result
/// reservation would exceed `budget`'s limits.
pub fn get_column_order_from_dataset(
    schema: &Schema,
    budget: &Budget,
) -> Result<StringList, EvaluationError> {
    let capacity = || minus_capacity(CapacityResource::ResultSet);
    let mut bytes = schema
        .fields()
        .len()
        .checked_mul(size_of::<String>())
        .ok_or_else(capacity)?;
    for field in schema.fields() {
        bytes = bytes.checked_add(field.name().len()).ok_or_else(capacity)?;
    }
    let permit = budget.reserve_result_owned(bytes)?;
    let values = schema
        .fields()
        .iter()
        .map(|field| field.name().to_ascii_uppercase())
        .collect();
    Ok(StringList {
        values,
        _permit: permit,
    })
}

/// A capacity failure on the `minus` reservations: allocator
/// refusals carry no byte counts, so report the saturated sentinel.
fn minus_capacity(resource: CapacityResource) -> EvaluationError {
    EvaluationError::CapacityExceeded {
        resource,
        needed: usize::MAX,
        limit: usize::MAX,
    }
}

/// Declared variable names of the referenced domain. Matching is
/// ASCII-case-insensitive. A split domain uses its complete table
/// when supplied, or every fragment schema in input order. For other
/// matches the first entry carrying a schema supplies the names.
/// An absent, empty, or unmatched domain yields an empty list.
///
/// The names are the schema's declared field names ASCII-uppercased,
/// deduplicated in first declared-field order, minus the pinned
/// internal columns `id`, `source_filename`, `source_row_number`,
/// `source_ds`, and every `__`-prefixed internal alias. No table
/// body is loaded, and unrelated
/// entries' schemas are never touched.
///
/// # Errors
///
/// Returns [`MetadataInputError::MissingSchema`] when at least one
/// entry matches `domain` but a required schema is absent, and
/// [`MetadataInputError`]'s capacity form when the result
/// reservation exceeds `budget`'s limits.
pub fn referenced_domain_variable_names(
    entries: &[DatasetEntry<'_>],
    domain: Option<&str>,
    budget: &Budget,
) -> Result<StringList, MetadataInputError> {
    const INTERNAL: [&str; 4] = ["id", "source_filename", "source_row_number", "source_ds"];
    let Some(domain) = domain.filter(|domain| !domain.is_empty()) else {
        return Ok(StringList::copy(std::iter::empty(), budget)?);
    };
    let matching: Vec<_> = entries
        .iter()
        .enumerate()
        .filter_map(|(i, entry)| {
            entry
                .domain()
                .is_some_and(|value| value.eq_ignore_ascii_case(domain))
                .then_some(i)
        })
        .collect();
    if matching.is_empty() {
        return Ok(StringList::copy(std::iter::empty(), budget)?);
    }
    let groups = crate::core::domain_table::DomainGroups::new(entries);
    let schemas = if let Some(group) = groups.group_for_inputs(&matching) {
        group.dataset_class(entries)?;
        group
            .sources()
            .iter()
            .map(|&i| entries[i].schema().ok_or(MetadataInputError::MissingSchema))
            .collect::<Result<Vec<_>, _>>()?
    } else {
        vec![
            matching
                .iter()
                .find_map(|&i| entries[i].schema())
                .ok_or(MetadataInputError::MissingSchema)?,
        ]
    };
    let fields = || schemas.iter().flat_map(|schema| schema.fields().iter());
    let is_external = |name: &str| {
        !name.starts_with("__")
            && !INTERNAL
                .iter()
                .any(|internal| name.eq_ignore_ascii_case(internal))
    };
    let capacity = || minus_capacity(CapacityResource::ResultSet);
    let mut bytes = 0usize;
    let mut count = 0usize;
    for field in fields() {
        let name = field.name();
        if !is_external(name) {
            continue;
        }
        bytes = bytes.checked_add(name.len()).ok_or_else(capacity)?;
        count += 1;
    }
    bytes = bytes
        .checked_add(
            count
                .checked_mul(size_of::<String>())
                .ok_or_else(capacity)?,
        )
        .ok_or_else(capacity)?;
    let permit = budget.reserve_result_owned(bytes)?;
    let mut working = budget.reserve_working(0)?;
    let mut seen = HashSet::new();
    let mut values = Vec::with_capacity(count);
    for field in fields() {
        let name = field.name();
        if !is_external(name) {
            continue;
        }
        // The transient uppercase copy runs under the working
        // reservation — a duplicate still pays for it.
        working.grow(name.len())?;
        let upper = name.to_ascii_uppercase();
        if seen.contains(upper.as_str()) {
            continue;
        }
        working.grow(name.len() + DISTINCT_ENTRY_OVERHEAD_BYTES)?;
        seen.try_reserve(1)
            .map_err(|_| minus_capacity(CapacityResource::WorkingSet))?;
        seen.insert(upper.clone());
        values.push(upper);
    }
    Ok(StringList {
        values,
        _permit: permit,
    })
}

/// Counts the physical rows of `batches` that satisfy `filter` — a
/// conjunction of byte-exact string equality tests where a null cell
/// never matches. `batches` must hold at least one batch sharing one
/// ordered field list; `name`, when given, must resolve to a column
/// but any declared type is accepted and its nulls are still counted.
/// A typed zero-row table yields `0`.
///
/// Malformed filters (an empty `filter` value) are rejected before the
/// table itself is validated, and every referenced column binds before
/// any row is scanned.
///
/// # Errors
///
/// Returns [`EvaluationError`] when the filter is malformed, the table
/// is invalid, `name` or a `filter` column is missing, a `filter`
/// column is not `Utf8`/`LargeUtf8` (`name` itself accepts any
/// declared type), or the count exceeds `i64`.
/// The distribution version carried by `dictionary` — the
/// `Version` a rule's `get_external_dictionary_version` operation
/// reports.
///
/// # Errors
///
/// Returns [`EvaluationError::MissingReference`] when the loaded
/// dictionary carries no distribution version.
pub fn get_external_dictionary_version(
    dictionary: &ExternalDictionary,
) -> Result<&str, EvaluationError> {
    dictionary
        .version()
        .ok_or_else(|| EvaluationError::MissingReference {
            reason: format!(
                "the {} dictionary carries no distribution version",
                dictionary.dictionary_type().as_str(),
            ),
        })
}

/// The version the selected `MetaDataVersion` declares for
/// `dictionary_type` — the `Version` a rule's
/// `get_define_external_dictionary_version` operation reports.
///
/// # Errors
///
/// Returns [`EvaluationError::MissingReference`] when the document
/// declares no non-empty `ExternalCodeList` `Version` for the
/// dictionary family.
pub fn get_define_external_dictionary_version(
    define: &DefineMetadata,
    dictionary_type: ExternalDictionaryType,
) -> Result<&str, EvaluationError> {
    define
        .external_dictionary_version(dictionary_type)
        .ok_or_else(|| EvaluationError::MissingReference {
            reason: format!(
                "the Define-XML declares no {} version",
                dictionary_type.as_str(),
            ),
        })
}

/// Whether the Define-declared external-dictionary version exactly
/// equals the loaded dictionary's distribution version.
///
/// # Errors
///
/// Returns [`EvaluationError::MissingReference`] when either side has
/// no version; the comparison never treats absence as equality.
pub fn valid_define_external_dictionary_version(
    define: &DefineMetadata,
    dictionary: &ExternalDictionary,
) -> Result<bool, EvaluationError> {
    let declared = get_define_external_dictionary_version(define, dictionary.dictionary_type())?;
    let loaded = get_external_dictionary_version(dictionary)?;
    Ok(declared == loaded)
}

/// Counts the rows of `batches` satisfying `filter` — optionally
/// requiring `name` to exist.
pub fn record_count(
    batches: &[RecordBatch],
    name: Option<&str>,
    filter: Vec<(String, String)>,
    budget: &Budget,
) -> Result<i64, EvaluationError> {
    record_count_with_filter_mode(batches, name, filter, budget, false)
}

pub(crate) fn record_count_with_filter_mode(
    batches: &[RecordBatch],
    name: Option<&str>,
    filter: Vec<(String, String)>,
    budget: &Budget,
    prefix_filters: bool,
) -> Result<i64, EvaluationError> {
    let mut operation = Operation::record_count(name.map(String::from), filter);
    operation.prefix_filters = prefix_filters;
    match operation.evaluate(batches, budget)? {
        OperationValue::Count(count) => Ok(count),
        OperationValue::Distinct(_) => unreachable!("record_count yields a count"),
    }
}

/// Collects the distinct non-null values of `name` over the rows of
/// `batches` that satisfy `filter`, sorted byte-wise — `""`,
/// whitespace, and case are preserved verbatim. `name` must resolve to
/// a `Utf8`/`LargeUtf8` column; validation follows [`record_count`]'s
/// ordering.
///
/// Unlike [`record_count`] and the grouped forms, this ungrouped
/// operation adopts an empty `""` filter value: it is ordinary
/// equality matching the rows whose filter column is the empty
/// string — a null cell still never matches.
///
/// # Errors
///
/// Returns [`EvaluationError`] under the same conditions as
/// [`record_count`], plus working-capacity failure while new values
/// are reserved.
pub fn distinct(
    batches: &[RecordBatch],
    name: &str,
    filter: Vec<(String, String)>,
    budget: &Budget,
) -> Result<DistinctValues, EvaluationError> {
    let operation = Operation::distinct(name.to_string(), filter);
    let table = validate_table(batches)?;
    let bound = operation.bind(&table)?;
    match bound.value_type() {
        Some(DataType::Utf8 | DataType::LargeUtf8) => {}
        Some(data_type) => {
            return Err(EvaluationError::IncompatibleTypes {
                reason: format!("operation column {name:?} declares unsupported type {data_type}"),
            });
        }
        None => unreachable!("a distinct operation binds its source type"),
    }
    match bound.evaluate(batches, budget)? {
        OperationValue::Distinct(TypedDistinctValues::Text(values)) => Ok(values),
        OperationValue::Distinct(TypedDistinctValues::Numeric(_)) => {
            Err(EvaluationError::IncompatibleTypes {
                reason: format!("operation column {name:?} declares a numeric type"),
            })
        }
        OperationValue::Count(_) => unreachable!("distinct yields values"),
    }
}

/// Collects the distinct non-null values of `name` over the rows of
/// `batches` that satisfy `filter`, like [`distinct`] but returning
/// the typed result: `Utf8`/`LargeUtf8` sources sort byte-wise into a
/// text set while `Int64`/`Float64` sources sort numerically into a
/// numeric set, with `NaN` cells treated as missing and `-0.0`
/// normalized to `0.0`. The engine evaluates every ungrouped
/// `distinct` through this path; [`distinct`] remains the text-only
/// convenience wrapper.
///
/// # Errors
///
/// Returns [`EvaluationError`] under the same conditions as
/// [`distinct`].
pub fn distinct_typed(
    batches: &[RecordBatch],
    name: &str,
    filter: Vec<(String, String)>,
    budget: &Budget,
) -> Result<TypedDistinctValues, EvaluationError> {
    match Operation::distinct(name.to_string(), filter).evaluate(batches, budget)? {
        OperationValue::Distinct(values) => Ok(values),
        OperationValue::Count(_) => unreachable!("distinct yields values"),
    }
}

/// Counts the physical rows of `batches` per value of the `group`
/// column — which must resolve to `Utf8`/`LargeUtf8` — over the rows
/// satisfying `filter`. Null group keys count as one group,
/// retrievable via [`GroupedCounts::get`]`(None)`; `""` is an
/// ordinary key. `name`, when given, must resolve to a column of any
/// declared type but does not change the counts. A typed zero-row
/// table yields an empty [`GroupedCounts`]. Validation follows
/// [`record_count`]'s ordering.
///
/// # Errors
///
/// Returns [`EvaluationError`] under the same conditions as
/// [`record_count`], plus working-capacity failure while group keys
/// are reserved.
pub fn grouped_record_count(
    batches: &[RecordBatch],
    name: Option<&str>,
    group: &str,
    filter: Vec<(String, String)>,
    budget: &Budget,
) -> Result<GroupedCounts, EvaluationError> {
    validate_filter(&filter)?;
    let table = validate_table(batches)?;
    BoundGroupedRecordCount::bind(&table, name, group, &filter, budget)?.evaluate(batches, true)
}

impl Operation {
    /// A `record_count` operation. `name`, when given, must resolve to
    /// a column but any declared type is accepted and its nulls are
    /// still counted.
    pub(crate) fn record_count(name: Option<String>, filter: Vec<(String, String)>) -> Self {
        Self {
            kind: OperationKind::RecordCount { name },
            filter,
            prefix_filters: false,
        }
    }

    /// A `distinct` operation over `name`, which must resolve to a
    /// `Utf8`/`LargeUtf8`, `Int64`, or `Float64` column.
    pub(crate) fn distinct(name: String, filter: Vec<(String, String)>) -> Self {
        Self {
            kind: OperationKind::Distinct { name },
            filter,
            prefix_filters: false,
        }
    }

    /// Evaluates the operation against `batches`.
    ///
    /// Definition problems are rejected first — `record_count` still
    /// rejects an empty `filter` value while `distinct` adopts `""` as
    /// equality — then table shape is validated, then every referenced
    /// column is bound: existence for `record_count`'s `name`,
    /// existence plus a `Utf8`/`LargeUtf8`/`Int64`/`Float64` declared
    /// type for `distinct`'s `name` and a `Utf8`/`LargeUtf8` declared
    /// type for each filter column — all before any row is scanned.
    ///
    /// # Errors
    ///
    /// Returns [`EvaluationError`] when validation, binding, resource
    /// accounting fails, or the row count overflows `i64`.
    pub(crate) fn evaluate(
        &self,
        batches: &[RecordBatch],
        budget: &Budget,
    ) -> Result<OperationValue, EvaluationError> {
        if matches!(self.kind, OperationKind::RecordCount { .. }) {
            validate_filter(&self.filter)?;
        }
        let table = validate_table(batches)?;
        self.bind_validated(&table)?.evaluate(batches, budget)
    }

    pub(crate) fn bind<'a>(
        &'a self,
        table: &TableMetadata,
    ) -> Result<BoundOperation<'a>, EvaluationError> {
        if matches!(self.kind, OperationKind::RecordCount { .. }) {
            validate_filter(&self.filter)?;
        }
        self.bind_validated(table)
    }

    fn bind_validated<'a>(
        &'a self,
        table: &TableMetadata,
    ) -> Result<BoundOperation<'a>, EvaluationError> {
        let filter_indexes = bind_filter(table, &self.filter)?;
        let (name_index, value_type) = match &self.kind {
            OperationKind::RecordCount { name } => {
                (
                    name.as_ref()
                        .map(|name| {
                            table.name_to_index.get(name).copied().ok_or_else(|| {
                                EvaluationError::UnknownColumn { name: name.clone() }
                            })
                        })
                        .transpose()?,
                    None,
                )
            }
            OperationKind::Distinct { name } => {
                let index = table
                    .name_to_index
                    .get(name)
                    .copied()
                    .ok_or_else(|| EvaluationError::UnknownColumn { name: name.clone() })?;
                match &table.field_types[index] {
                    data_type @ (DataType::Utf8
                    | DataType::LargeUtf8
                    | DataType::Int64
                    | DataType::Float32
                    | DataType::Float64) => (Some(index), Some(data_type.clone())),
                    data_type @ DataType::Decimal128(_, _) if supported_decimal128(data_type) => {
                        (Some(index), Some(data_type.clone()))
                    }
                    other => Err(EvaluationError::IncompatibleTypes {
                        reason: format!(
                            "operation column {name:?} declares unsupported type {other}"
                        ),
                    })?,
                }
            }
        };
        Ok(BoundOperation {
            operation: self,
            name_index,
            value_type,
            filter_indexes,
        })
    }

    /// Counts matching physical rows with checked accumulation.
    fn count(
        &self,
        batches: &[RecordBatch],
        filter_indexes: &[usize],
    ) -> Result<OperationValue, EvaluationError> {
        let mut total: i64 = 0;
        for batch in batches {
            let conditions = conditions(batch, &self.filter, filter_indexes)?;
            for row in 0..batch.num_rows() {
                if matches_filter_with_mode(&conditions, row, self.prefix_filters) {
                    increment_count(&mut total)?;
                }
            }
        }
        Ok(OperationValue::Count(total))
    }

    /// Collects the deduplicated non-null `name` values of matching
    /// rows, growing the working reservation once per newly seen
    /// value. The declared source type picks the collection: text
    /// sorts byte-wise; `Int64`/`Float64` collect raw key bits and
    /// sort numerically, with `NaN` cells missing and `-0.0`
    /// normalized to `0.0`.
    fn distinct_values(
        &self,
        batches: &[RecordBatch],
        name_index: usize,
        data_type: &DataType,
        filter_indexes: &[usize],
        budget: &Budget,
    ) -> Result<OperationValue, EvaluationError> {
        if matches!(
            data_type,
            DataType::Int64 | DataType::Float32 | DataType::Float64 | DataType::Decimal128(_, _)
        ) {
            return self.numeric_distinct_values(
                batches,
                name_index,
                data_type,
                filter_indexes,
                budget,
            );
        }
        let mut permit = budget.reserve_working(0)?;
        let mut values: HashSet<String> = HashSet::new();
        for batch in batches {
            let name_column = string_column(batch.column(name_index).as_ref())?;
            let conditions = conditions(batch, &self.filter, filter_indexes)?;
            for row in 0..batch.num_rows() {
                if !matches_filter(&conditions, row) {
                    continue;
                }
                if let Some(value) = name_column.get(row) {
                    if !values.contains(value) {
                        permit.grow(value.len() + DISTINCT_ENTRY_OVERHEAD_BYTES)?;
                        values.insert(value.to_string());
                    }
                }
            }
        }
        let mut values: Vec<String> = values.into_iter().collect();
        values.sort_unstable();
        Ok(OperationValue::Distinct(TypedDistinctValues::Text(
            DistinctValues { values, permit },
        )))
    }

    /// Collects numeric members in the source column's declared type.
    /// Binary floats keep their own width and bit-exact values; Decimal
    /// deduplicates exact coefficients, which is mathematical equality
    /// because one source column carries one scale.
    fn numeric_distinct_values(
        &self,
        batches: &[RecordBatch],
        name_index: usize,
        data_type: &DataType,
        filter_indexes: &[usize],
        budget: &Budget,
    ) -> Result<OperationValue, EvaluationError> {
        let mut permit = budget.reserve_working(0)?;
        if let DataType::Decimal128(_, source_scale) = data_type {
            let mut keys: HashSet<i128> = HashSet::new();
            for batch in batches {
                let array = batch
                    .column(name_index)
                    .as_any()
                    .downcast_ref::<Decimal128Array>()
                    .ok_or_else(|| EvaluationError::Backend {
                        reason: "numeric distinct column has an unexpected array type".to_string(),
                    })?;
                let conditions = conditions(batch, &self.filter, filter_indexes)?;
                for row in 0..batch.num_rows() {
                    if !matches_filter(&conditions, row) || array.is_null(row) {
                        continue;
                    }
                    let coefficient = array.value(row);
                    if !keys.contains(&coefficient) {
                        permit.grow(DISTINCT_ENTRY_OVERHEAD_BYTES + size_of::<i128>())?;
                        keys.insert(coefficient);
                    }
                }
            }
            let mut values: Vec<i128> = keys.into_iter().collect();
            values.sort_unstable();
            return Ok(OperationValue::Distinct(TypedDistinctValues::Numeric(
                NumericDistinctValues {
                    values: NumericDistinctMembers::Decimal128(values, *source_scale),
                    _permit: permit,
                },
            )));
        }

        let mut keys: HashSet<u64> = HashSet::new();
        for batch in batches {
            let array = batch.column(name_index).as_ref();
            let conditions = conditions(batch, &self.filter, filter_indexes)?;
            for row in 0..batch.num_rows() {
                if !matches_filter(&conditions, row) {
                    continue;
                }
                let key = match cell_at(array, row, false)? {
                    Cell::Int(value) => value as u64,
                    Cell::Float32(bits) => u64::from(bits),
                    Cell::Float(bits) => bits,
                    Cell::Missing => continue,
                    Cell::Text(_) | Cell::Decimal(..) => {
                        unreachable!("a numeric distinct binds only numeric columns")
                    }
                };
                if !keys.contains(&key) {
                    permit.grow(DISTINCT_ENTRY_OVERHEAD_BYTES + size_of::<u64>())?;
                    keys.insert(key);
                }
            }
        }
        let values = match data_type {
            DataType::Int64 => {
                let mut values: Vec<i64> = keys.iter().map(|key| *key as i64).collect();
                values.sort_unstable();
                NumericDistinctMembers::Int64(values)
            }
            DataType::Float32 => {
                let mut values: Vec<f32> =
                    keys.iter().map(|key| f32::from_bits(*key as u32)).collect();
                values.sort_unstable_by(f32::total_cmp);
                NumericDistinctMembers::Float32(values)
            }
            DataType::Float64 => {
                let mut values: Vec<f64> = keys.iter().map(|key| f64::from_bits(*key)).collect();
                values.sort_unstable_by(f64::total_cmp);
                NumericDistinctMembers::Float64(values)
            }
            _ => unreachable!("a numeric distinct binds a numeric column"),
        };
        Ok(OperationValue::Distinct(TypedDistinctValues::Numeric(
            NumericDistinctValues {
                values,
                _permit: permit,
            },
        )))
    }
}

pub(crate) struct BoundOperation<'a> {
    operation: &'a Operation,
    name_index: Option<usize>,
    /// The `distinct` source column's declared type — the batches
    /// may carry no column when the table is empty, so binding
    /// carries it. `None` on `record_count`.
    value_type: Option<DataType>,
    filter_indexes: Vec<usize>,
}

impl BoundOperation<'_> {
    /// The `distinct` source column's declared type — `None` on
    /// `record_count`.
    pub(crate) fn value_type(&self) -> Option<&DataType> {
        self.value_type.as_ref()
    }

    pub(crate) fn evaluate(
        &self,
        batches: &[RecordBatch],
        budget: &Budget,
    ) -> Result<OperationValue, EvaluationError> {
        match &self.operation.kind {
            OperationKind::RecordCount { .. } => {
                self.operation.count(batches, &self.filter_indexes)
            }
            OperationKind::Distinct { .. } => self.operation.distinct_values(
                batches,
                self.name_index.expect("distinct binds its name"),
                self.value_type
                    .as_ref()
                    .expect("distinct binds its source type"),
                &self.filter_indexes,
                budget,
            ),
        }
    }
}

/// Owned result of a [`grouped_record_count`] operation. Counts are
/// keyed by the group
/// column's observed values; a standalone evaluation counts null keys
/// as one additional group while `""` is an ordinary key.
pub struct GroupedCounts {
    values: HashMap<String, i64>,
    nulls: i64,
    _permit: WorkingPermit,
}

impl GroupedCounts {
    /// The count for `key` — `None` asks for the null-key group, and a
    /// key the table never produced returns `0`.
    pub fn get(&self, key: Option<&str>) -> i64 {
        match key {
            Some(key) => self.values.get(key).copied().unwrap_or(0),
            None => self.nulls,
        }
    }

    /// Every observed `(key, count)` pair — `None` appears only when
    /// null group keys were counted. The enumeration order is not
    /// part of the contract.
    pub fn iter(&self) -> impl Iterator<Item = (Option<&str>, i64)> + '_ {
        self.values
            .iter()
            .map(|(key, count)| (Some(key.as_str()), *count))
            .chain((self.nulls > 0).then_some((None, self.nulls)))
    }
}

impl std::fmt::Debug for GroupedCounts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GroupedCounts")
            .field("values", &self.values)
            .field("nulls", &self.nulls)
            .finish_non_exhaustive()
    }
}

pub(crate) struct BoundGroupedRecordCount<'a> {
    group: usize,
    filter: &'a [(String, String)],
    filter_indexes: Vec<usize>,
    budget: &'a Budget,
    _permit: WorkingPermit,
}

impl<'a> BoundGroupedRecordCount<'a> {
    pub(crate) fn bind(
        source: &TableMetadata,
        name: Option<&str>,
        group: &str,
        filter: &'a [(String, String)],
        budget: &'a Budget,
    ) -> Result<Self, EvaluationError> {
        validate_filter(filter)?;
        let permit = budget.reserve_working(
            filter
                .len()
                .checked_mul(std::mem::size_of::<usize>())
                .ok_or_else(|| EvaluationError::InvalidDefinition {
                    reason: "filter size exceeds the addressable range".to_string(),
                })?,
        )?;
        let filter_indexes = bind_filter(source, filter)?;
        if let Some(name) = name {
            source.name_to_index.get(name).copied().ok_or_else(|| {
                EvaluationError::UnknownColumn {
                    name: name.to_string(),
                }
            })?;
        }
        let group = bind_string(source, group)?;
        Ok(Self {
            group,
            filter,
            filter_indexes,
            budget,
            _permit: permit,
        })
    }

    pub(crate) fn evaluate(
        &self,
        batches: &[RecordBatch],
        same_dataset: bool,
    ) -> Result<GroupedCounts, EvaluationError> {
        let conditions_bytes = self
            .filter_indexes
            .len()
            .checked_mul(std::mem::size_of::<(StringColumn<'_>, &str)>())
            .ok_or_else(|| EvaluationError::InvalidDefinition {
                reason: "filter size exceeds the addressable range".to_string(),
            })?;
        let _conditions_permit = self.budget.reserve_working(conditions_bytes)?;
        let mut permit = self.budget.reserve_working(0)?;
        let mut values: HashMap<String, i64> = HashMap::new();
        let mut nulls: i64 = 0;
        for batch in batches {
            let group_column = string_column(batch.column(self.group).as_ref())?;
            let conditions = conditions(batch, self.filter, &self.filter_indexes)?;
            for row in 0..batch.num_rows() {
                if !matches_filter(&conditions, row) {
                    continue;
                }
                match group_column.get(row) {
                    Some(key) => match values.get_mut(key) {
                        Some(count) => increment_count(count)?,
                        None => {
                            let bytes = DISTINCT_ENTRY_OVERHEAD_BYTES
                                .checked_add(std::mem::size_of::<i64>())
                                .and_then(|bytes| bytes.checked_add(key.len()))
                                .ok_or_else(|| EvaluationError::InvalidOutcome {
                                    reason: "group key size exceeds the addressable range"
                                        .to_string(),
                                })?;
                            permit.grow(bytes)?;
                            values.insert(key.to_string(), 1);
                        }
                    },
                    None if same_dataset => increment_count(&mut nulls)?,
                    None => {}
                }
            }
        }
        Ok(GroupedCounts {
            values,
            nulls,
            _permit: permit,
        })
    }
}

/// Owned result of a [`grouped_distinct`] operation. Values are keyed
/// by every group
/// key observed with at least one non-null `name` value — `""` is an
/// ordinary key, a null key never forms a group, and a key absent
/// from the result reads as the empty set.
///
/// Obtained from [`grouped_distinct`] or
/// [`GroupedDistinctValues::from_groups`].
pub struct GroupedDistinctValues {
    values: HashMap<String, Vec<String>>,
    _permit: Option<WorkingPermit>,
}

impl GroupedDistinctValues {
    /// The sorted distinct non-null `name` values of `key`'s group.
    /// `None`, an unobserved key, and a key observed only with null
    /// values all return the empty slice.
    pub fn get(&self, key: Option<&str>) -> &[String] {
        key.and_then(|key| self.values.get(key))
            .map_or(&[], Vec::as_slice)
    }

    /// Every observed `(key, values)` pair — only keys with at least
    /// one non-null `name` value appear. The enumeration order is not
    /// part of the contract.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &[String])> + '_ {
        self.values
            .iter()
            .map(|(key, values)| (key.as_str(), values.as_slice()))
    }

    /// Wraps caller-owned group sets — sorted, deduplicated, and with
    /// empty groups dropped — into the same result shape a
    /// [`grouped_distinct`] scan produces. The values carry no
    /// working reservation: the caller already owns them.
    pub fn from_groups(mut values: HashMap<String, Vec<String>>) -> Self {
        values.retain(|_, group| {
            group.sort_unstable();
            group.dedup();
            !group.is_empty()
        });
        Self {
            values,
            _permit: None,
        }
    }
}

impl std::fmt::Debug for GroupedDistinctValues {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GroupedDistinctValues")
            .field("values", &self.values)
            .finish_non_exhaustive()
    }
}

/// Collects the distinct non-null values of `name` per non-null value
/// of the `group` column — both must resolve to `Utf8`/`LargeUtf8` —
/// sorted byte-wise within each group with case, whitespace, and `""`
/// preserved verbatim. `""` is an ordinary group key; a row with a
/// null key or null value is skipped, so a key seen only with null
/// values produces no group. A typed zero-row table yields an empty
/// [`GroupedDistinctValues`].
///
/// # Errors
///
/// Returns [`EvaluationError`] when the table is invalid, `name` or
/// `group` is missing or not `Utf8`/`LargeUtf8`, or working capacity
/// fails while new keys or values are reserved.
pub fn grouped_distinct(
    batches: &[RecordBatch],
    name: &str,
    group: &str,
    budget: &Budget,
) -> Result<GroupedDistinctValues, EvaluationError> {
    let table = validate_table(batches)?;
    BoundGroupedDistinct::bind(&table, name, group)?.evaluate(batches, budget)
}

/// A `grouped_distinct` evaluation with both column indexes bound —
/// the pre-bound form a rule scan reuses once the group key is
/// attached to a leaf.
pub(crate) struct BoundGroupedDistinct {
    name: usize,
    group: usize,
}

impl BoundGroupedDistinct {
    /// Binds `name` and `group` against validated table metadata —
    /// both must be `Utf8`/`LargeUtf8` columns, checked before any row
    /// is scanned, including on typed zero-row tables.
    pub(crate) fn bind(
        table: &TableMetadata,
        name: &str,
        group: &str,
    ) -> Result<Self, EvaluationError> {
        Ok(Self {
            name: bind_string(table, name)?,
            group: bind_string(table, group)?,
        })
    }

    /// Collects the per-group distinct sets, growing the working
    /// reservation once per new key and once per new value within a
    /// group.
    pub(crate) fn evaluate(
        &self,
        batches: &[RecordBatch],
        budget: &Budget,
    ) -> Result<GroupedDistinctValues, EvaluationError> {
        let mut permit = budget.reserve_working(0)?;
        let mut groups: HashMap<String, HashSet<String>> = HashMap::new();
        for batch in batches {
            let keys = string_column(batch.column(self.group).as_ref())?;
            let values = string_column(batch.column(self.name).as_ref())?;
            for row in 0..batch.num_rows() {
                let (Some(key), Some(value)) = (keys.get(row), values.get(row)) else {
                    continue;
                };
                let entry = match groups.get_mut(key) {
                    Some(entry) => entry,
                    None => {
                        let bytes = key
                            .len()
                            .checked_add(DISTINCT_ENTRY_OVERHEAD_BYTES)
                            .and_then(|bytes| {
                                bytes.checked_add(std::mem::size_of::<HashSet<String>>())
                            })
                            .ok_or_else(|| EvaluationError::InvalidOutcome {
                                reason: "group key size exceeds the addressable range".to_string(),
                            })?;
                        permit.grow(bytes)?;
                        groups.entry(key.to_owned()).or_default()
                    }
                };
                if !entry.contains(value) {
                    permit.grow(value.len() + DISTINCT_ENTRY_OVERHEAD_BYTES)?;
                    entry.insert(value.to_owned());
                }
            }
        }
        let values = groups
            .into_iter()
            .map(|(key, values)| {
                let mut sorted: Vec<_> = values.into_iter().collect();
                sorted.sort_unstable();
                (key, sorted)
            })
            .collect();
        Ok(GroupedDistinctValues {
            values,
            _permit: Some(permit),
        })
    }
}

fn validate_filter(filter: &[(String, String)]) -> Result<(), EvaluationError> {
    for (_, value) in filter {
        if value.is_empty() {
            return Err(EvaluationError::InvalidDefinition {
                reason: "filter value must not be empty".to_string(),
            });
        }
    }
    Ok(())
}

fn increment_count(count: &mut i64) -> Result<(), EvaluationError> {
    *count = count
        .checked_add(1)
        .ok_or_else(|| EvaluationError::InvalidOutcome {
            reason: "record count exceeds the i64 range".to_string(),
        })?;
    Ok(())
}

fn bind_filter(
    source: &TableMetadata,
    filter: &[(String, String)],
) -> Result<Vec<usize>, EvaluationError> {
    let mut indexes = Vec::with_capacity(filter.len());
    for (name, _) in filter {
        indexes.push(bind_string(source, name)?);
    }
    Ok(indexes)
}

/// Downcasts the filter columns of one batch into per-row testable
/// conditions.
fn conditions<'a, 'b>(
    batch: &'a RecordBatch,
    filter: &'b [(String, String)],
    filter_indexes: &[usize],
) -> Result<Vec<(StringColumn<'a>, &'b str)>, EvaluationError> {
    let mut conditions = Vec::with_capacity(filter_indexes.len());
    for (condition, index) in filter_indexes.iter().enumerate() {
        conditions.push((
            string_column(batch.column(*index).as_ref())?,
            filter[condition].1.as_str(),
        ));
    }
    Ok(conditions)
}

fn matches_filter_with_mode(
    conditions: &[(StringColumn<'_>, &str)],
    row: usize,
    prefix_filters: bool,
) -> bool {
    conditions.iter().all(|(column, value)| {
        if let Some(prefix) = prefix_filters.then(|| value.strip_suffix('&')).flatten() {
            column.get(row).is_some_and(|cell| cell.starts_with(prefix))
        } else {
            column.get(row) == Some(*value)
        }
    })
}

fn matches_filter(conditions: &[(StringColumn<'_>, &str)], row: usize) -> bool {
    matches_filter_with_mode(conditions, row, false)
}

/// Resolves `name` to its column index and requires a
/// `Utf8`/`LargeUtf8` declared type.
pub(crate) fn bind_string(table: &TableMetadata, name: &str) -> Result<usize, EvaluationError> {
    let index =
        table
            .name_to_index
            .get(name)
            .copied()
            .ok_or_else(|| EvaluationError::UnknownColumn {
                name: name.to_string(),
            })?;
    match &table.field_types[index] {
        DataType::Utf8 | DataType::LargeUtf8 => Ok(index),
        other => Err(EvaluationError::IncompatibleTypes {
            reason: format!("operation column {name:?} declares unsupported type {other}"),
        }),
    }
}

/// Borrowed view over one `Utf8` or `LargeUtf8` array.
pub(crate) enum StringColumn<'a> {
    Utf8(&'a StringArray),
    LargeUtf8(&'a LargeStringArray),
}

impl<'a> StringColumn<'a> {
    /// The cell at `row`, or `None` for an Arrow null. The text
    /// borrows from the backing array — the aggregation scans keep
    /// the selected value across batches without copying.
    pub(crate) fn get(&self, row: usize) -> Option<&'a str> {
        match self {
            StringColumn::Utf8(array) => {
                if array.is_null(row) {
                    None
                } else {
                    Some(array.value(row))
                }
            }
            StringColumn::LargeUtf8(array) => {
                if array.is_null(row) {
                    None
                } else {
                    Some(array.value(row))
                }
            }
        }
    }
}

/// Downcasts a column whose declared type was bound as
/// `Utf8`/`LargeUtf8`; the fallback is defensive since binding ran
/// against the shared field list.
pub(crate) fn string_column(array: &dyn Array) -> Result<StringColumn<'_>, EvaluationError> {
    match array.data_type() {
        DataType::Utf8 => array
            .as_any()
            .downcast_ref::<StringArray>()
            .map(StringColumn::Utf8)
            .ok_or_else(|| EvaluationError::Backend {
                reason: "operation column has an unexpected array type".to_string(),
            }),
        DataType::LargeUtf8 => array
            .as_any()
            .downcast_ref::<LargeStringArray>()
            .map(StringColumn::LargeUtf8)
            .ok_or_else(|| EvaluationError::Backend {
                reason: "operation column has an unexpected array type".to_string(),
            }),
        other => Err(EvaluationError::UnsupportedType {
            data_type: other.clone(),
        }),
    }
}

#[cfg(test)]
mod tests;

/// The `define_variable_metadata` attribute names — the projection
/// column names the cell check and `Output Variables` adopt.
pub(crate) const DEFINE_VARIABLE_ATTRIBUTES: &[&str] = &[
    "define_variable_name",
    "define_variable_label",
    "define_variable_origin_type",
    "define_variable_is_collected",
    "define_variable_ccode",
];

/// One Define-XML variable attribute resolved against a parsed
/// document — borrowed from it, or `Null` for a declared-but-absent
/// attribute (`label`/`origin_type`/`is_collected` only;
/// `define_variable_name` is always `Text`).
#[derive(Clone, Copy)]
pub(crate) enum DefineAttribute<'a> {
    /// `define_variable_name`, `define_variable_label`, or
    /// `define_variable_origin_type`.
    Text(&'a str),
    /// `define_variable_is_collected`.
    Boolean(bool),
    /// A declared attribute the variable does not carry.
    Null,
}

impl DefineAttribute<'_> {
    /// The typed `Output Variables` cell value — `Text` copies its
    /// payload, `Boolean`/`Null` are scalar-only.
    pub(crate) fn into_output(self) -> OutputValue {
        match self {
            Self::Text(text) => OutputValue::Text(text.to_string()),
            Self::Boolean(value) => OutputValue::Boolean(value),
            Self::Null => OutputValue::Null,
        }
    }
}

/// A `define_variable_metadata` lookup failure — the dataset,
/// variable, or attribute name could not be resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DefineLookupError {
    /// No `ItemGroupDef` matched the dataset name.
    DatasetNotFound,
    /// Several `ItemGroupDef`s share the name case-insensitively.
    AmbiguousDataset,
    /// The resolved `ItemGroupDef` carries no variable with the
    /// exact `ItemDef.Name`.
    VariableNotFound,
    /// The variable's `CodeListRef` names no declared `CodeList` —
    /// `define_variable_ccode` only.
    CodeListNotFound,
    /// `attribute_name` is not one of the adopted attributes.
    UnknownAttribute(String),
}

impl fmt::Display for DefineLookupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DatasetNotFound => f.write_str("the dataset matches no Define-XML ItemGroupDef"),
            Self::AmbiguousDataset => {
                f.write_str("the dataset name matches more than one Define-XML ItemGroupDef")
            }
            Self::VariableNotFound => {
                f.write_str("the variable is not in the resolved ItemGroupDef")
            }
            Self::CodeListNotFound => {
                f.write_str("the variable's CodeListRef names no declared CodeList")
            }
            Self::UnknownAttribute(name) => {
                write!(f, "unknown Define-XML attribute {name:?}")
            }
        }
    }
}

impl std::error::Error for DefineLookupError {}

/// Resolves `attribute_name` on the variable `name` inside the
/// already-resolved `dataset` — an exact `ItemDef.Name` match.
/// Callers that resolved the group once (a cell check binds every
/// operation against one `ItemGroupDef`) share this lookup instead
/// of re-resolving per attribute. `define_variable_ccode` reads the
/// variable's `CodeListRef` through `define`: a variable without a
/// reference, or a target without `nci:ExtCodeID`, yields `Null`; a
/// reference naming no declared `CodeList` is
/// [`DefineLookupError::CodeListNotFound`].
pub(crate) fn define_attribute<'a>(
    define: &'a DefineMetadata,
    dataset: &'a DefineDataset,
    name: &str,
    attribute_name: &str,
) -> Result<DefineAttribute<'a>, DefineLookupError> {
    let Some(variable) = dataset.variable_named(name) else {
        return Err(DefineLookupError::VariableNotFound);
    };
    match attribute_name {
        "define_variable_name" => Ok(DefineAttribute::Text(variable.name())),
        "define_variable_label" => Ok(variable
            .label()
            .map_or(DefineAttribute::Null, DefineAttribute::Text)),
        "define_variable_origin_type" => Ok(variable
            .origin_type()
            .map_or(DefineAttribute::Null, DefineAttribute::Text)),
        "define_variable_is_collected" => Ok(variable
            .is_collected()
            .map_or(DefineAttribute::Null, DefineAttribute::Boolean)),
        "define_variable_ccode" => Ok(match variable.codelist_oid() {
            Some(oid) => match define.codelist(oid) {
                Some(codelist) => codelist
                    .ccode()
                    .map_or(DefineAttribute::Null, DefineAttribute::Text),
                None => return Err(DefineLookupError::CodeListNotFound),
            },
            None => DefineAttribute::Null,
        }),
        other => Err(DefineLookupError::UnknownAttribute(other.to_string())),
    }
}

/// One `define_variable_metadata` attribute of one variable in one
/// dataset: the `ItemGroupDef` resolves by `dataset` matched
/// case-insensitively, the variable by exact `ItemDef.Name`. A
/// declared-but-absent attribute returns [`OutputValue::Null`];
/// `Err` reports an unresolvable dataset or variable and an
/// unadopted attribute name.
///
/// # Errors
///
/// [`DefineLookupError::DatasetNotFound`] or
/// [`DefineLookupError::AmbiguousDataset`] when the name resolves to
/// no or several `ItemGroupDef`s, [`DefineLookupError::VariableNotFound`]
/// when the resolved group carries no `ItemDef` named `name`,
/// [`DefineLookupError::CodeListNotFound`] when a
/// `define_variable_ccode` lookup follows a `CodeListRef` to no
/// declared `CodeList`, and [`DefineLookupError::UnknownAttribute`]
/// for an attribute outside the adopted set.
pub fn define_variable_metadata(
    define: &DefineMetadata,
    dataset: &str,
    name: &str,
    attribute_name: &str,
) -> Result<OutputValue, DefineLookupError> {
    let dataset = match define.resolve_dataset(dataset, None) {
        DatasetResolution::Unique(dataset) => dataset,
        DatasetResolution::Missing => return Err(DefineLookupError::DatasetNotFound),
        DatasetResolution::Ambiguous => return Err(DefineLookupError::AmbiguousDataset),
    };
    define_attribute(define, dataset, name, attribute_name).map(DefineAttribute::into_output)
}
