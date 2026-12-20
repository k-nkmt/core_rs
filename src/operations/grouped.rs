//! Composite group keys and the direct `_by` grouped aggregations —
//! the multi-column, typed/null-aware counterpart of the
//! single-string-key `grouped_record_count`/`grouped_distinct`. These
//! entry points retain every observed key tuple (a group exists even
//! when no row passes `filter` or contributes a value), keep `Null`
//! key parts distinct from `""` across batches, and preserve the
//! declared component order inside each key.

use super::aggregate::{Candidate, CandidateColumn, ExtremaKind};
use super::{
    DISTINCT_ENTRY_OVERHEAD_BYTES, StringColumn, bind_filter, bind_string, conditions,
    increment_count, matches_filter_with_mode, minus_capacity, string_column, validate_filter,
};
use crate::check::engine::{TableMetadata, validate_table};
use crate::check::table_checks::{
    Cell, cell_at, checked_add, checked_mul, decimal_key, exact_i64, float_bits, float32_bits,
    reserve_map_insert,
};
use crate::core::budget::{Budget, WorkingPermit};
use crate::core::decimal::supported_decimal128;
use crate::core::error::{CapacityResource, EvaluationError};
use crate::rule::OutputValue;
use arrow_array::{Array, Decimal128Array, Float32Array, Float64Array, Int64Array, RecordBatch};
use arrow_schema::DataType;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::mem::size_of;

/// One component of a composite group key — text compares byte-wise,
/// numeric parts compare under the exact numeric domain the grouped
/// operations admit, and a null or NaN cell is `Null` rather than an
/// empty text. Numeric variants retain the source width and Decimal
/// scale exposed by the public result even though equality and hashing
/// canonicalize insignificant representation differences.
#[derive(Debug, Clone, Copy)]
pub enum GroupKeyPart<'a> {
    /// An Arrow null cell or a floating-point NaN.
    Null,
    /// A `Utf8`/`LargeUtf8` cell; the text borrows from the input
    /// batches.
    Text(&'a str),
    /// An `Int64` cell.
    Int64(i64),
    /// A `Float32` cell. Binary-numeric comparison widens it exactly
    /// to `Float64`; signed zero coalesces with unsigned zero.
    Float32(f32),
    /// A `Float64` cell; signed zero coalesces with unsigned zero.
    Float64(f64),
    /// A Decimal128 cell as its source coefficient and scale.
    Decimal128(i128, i8),
}

/// The canonical numeric equivalence class used by group-key lookup.
/// Integral values inside `i64` share one class so the `Int64` bridge
/// type meets both binary floats and Decimal exactly; non-integral
/// binary values compare after exact `Float32` widening, and Decimal
/// values compare after insignificant fractional zeros are removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum CanonicalNumeric {
    Integer(i64),
    Binary(u64),
    Decimal(i128, i8),
}

fn canonical_binary(value: f64) -> CanonicalNumeric {
    if let Some(integer) = exact_i64(value) {
        CanonicalNumeric::Integer(integer)
    } else {
        CanonicalNumeric::Binary(float_bits(value))
    }
}

fn canonical_decimal(coefficient: i128, scale: i8) -> CanonicalNumeric {
    let (coefficient, scale) = decimal_key(coefficient, scale);
    if scale == 0
        && let Ok(integer) = i64::try_from(coefficient)
    {
        return CanonicalNumeric::Integer(integer);
    }
    CanonicalNumeric::Decimal(coefficient, scale)
}

fn group_numeric(part: GroupKeyPart<'_>) -> Option<CanonicalNumeric> {
    match part {
        GroupKeyPart::Int64(value) => Some(CanonicalNumeric::Integer(value)),
        GroupKeyPart::Float32(value) => Some(canonical_binary(f64::from(value))),
        GroupKeyPart::Float64(value) => Some(canonical_binary(value)),
        GroupKeyPart::Decimal128(coefficient, scale) => Some(canonical_decimal(coefficient, scale)),
        GroupKeyPart::Null | GroupKeyPart::Text(_) => None,
    }
}

impl PartialEq for GroupKeyPart<'_> {
    fn eq(&self, other: &Self) -> bool {
        match (group_numeric(*self), group_numeric(*other)) {
            (Some(left), Some(right)) => left == right,
            (None, None) => match (self, other) {
                (Self::Null, Self::Null) => true,
                (Self::Text(left), Self::Text(right)) => left == right,
                _ => false,
            },
            _ => false,
        }
    }
}

impl Eq for GroupKeyPart<'_> {}

impl Hash for GroupKeyPart<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        if let Some(numeric) = group_numeric(*self) {
            (2u8, numeric).hash(state);
        } else {
            match self {
                Self::Null => 0u8.hash(state),
                Self::Text(text) => (1u8, text).hash(state),
                _ => unreachable!("numeric group key parts have a canonical class"),
            }
        }
    }
}

impl Ord for GroupKeyPart<'_> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        fn rank(part: &GroupKeyPart<'_>) -> u8 {
            match part {
                GroupKeyPart::Null => 0,
                GroupKeyPart::Text(_) => 1,
                GroupKeyPart::Int64(_)
                | GroupKeyPart::Float32(_)
                | GroupKeyPart::Float64(_)
                | GroupKeyPart::Decimal128(..) => 2,
            }
        }
        rank(self)
            .cmp(&rank(other))
            .then_with(|| match (self, other) {
                (Self::Text(left), Self::Text(right)) => left.cmp(right),
                _ => group_numeric(*self).cmp(&group_numeric(*other)),
            })
    }
}

impl PartialOrd for GroupKeyPart<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Owned grouped result of a `_by` aggregation. Every observed key
/// tuple — in declared
/// component order — owns an entry, including tuples whose rows all
/// failed the filter or contributed no value; `get` returns `None`
/// only for a key the table never produced, and the enumeration
/// order of `iter` is not part of the contract.
pub struct GroupedValues<'a, V> {
    values: HashMap<Box<[GroupKeyPart<'a>]>, V>,
    _permit: WorkingPermit,
}

impl<'a, V> GroupedValues<'a, V> {
    /// The value grouped under `key`, or `None` when the key tuple
    /// was never observed.
    pub fn get<'s>(&'s self, key: &[GroupKeyPart<'s>]) -> Option<&'s V>
    where
        'a: 's,
    {
        let values: &HashMap<Box<[GroupKeyPart<'s>]>, V> = &self.values;
        values.get(key)
    }

    /// Every observed `(key, value)` pair, keys in declared component
    /// order; the enumeration order is not contractual.
    pub fn iter(&self) -> impl Iterator<Item = (&[GroupKeyPart<'a>], &V)> + '_ {
        self.values.iter().map(|(key, value)| (&key[..], value))
    }

    /// Converts every group value into the result `map_values`'
    /// caller publishes: `convert` charges each payload to the new
    /// permit before allocating, and the map rebuild reserves its key
    /// bytes and slot growth the same way. Both maps exist during the
    /// conversion; the original — and its reservation — releases when
    /// it ends.
    fn map_values<U>(
        self,
        budget: &Budget,
        mut convert: impl FnMut(V, &mut WorkingPermit) -> Result<U, EvaluationError>,
    ) -> Result<GroupedValues<'a, U>, EvaluationError> {
        let mut permit = budget.reserve_working(0)?;
        let mut values: HashMap<Box<[GroupKeyPart<'a>]>, U> = HashMap::new();
        for (key, value) in self.values {
            let converted = convert(value, &mut permit)?;
            permit.grow(checked_mul(key.len(), size_of::<GroupKeyPart<'a>>())?)?;
            reserve_map_insert(&mut values, &mut permit)?;
            values.insert(key, converted);
        }
        Ok(GroupedValues {
            values,
            _permit: permit,
        })
    }
}

impl<V: fmt::Debug> fmt::Debug for GroupedValues<'_, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GroupedValues")
            .field("values", &self.values)
            .finish_non_exhaustive()
    }
}

/// The declared type domain a group column binds to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum GroupDomain {
    Text,
    Int64,
    Float32,
    Float64,
    Decimal128,
}

impl GroupDomain {
    fn binary_numeric(self) -> bool {
        matches!(self, Self::Int64 | Self::Float32 | Self::Float64)
    }

    fn decimal_numeric(self) -> bool {
        matches!(self, Self::Int64 | Self::Decimal128)
    }

    /// Whether two key positions share a grouping domain. `Int64`
    /// intentionally bridges both exact numeric domains; Decimal and
    /// binary floating point never meet directly.
    fn compatible(self, other: Self) -> bool {
        (self == Self::Text && other == Self::Text)
            || (self.binary_numeric() && other.binary_numeric())
            || (self.decimal_numeric() && other.decimal_numeric())
    }
}

/// The resolved group columns — `(index, domain)` in declared order,
/// held under the permit backing their allocation.
pub(crate) struct GroupColumns {
    columns: Vec<(usize, GroupDomain)>,
    _permit: WorkingPermit,
}

impl fmt::Debug for GroupColumns {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GroupColumns")
            .field("columns", &self.columns.len())
            .finish_non_exhaustive()
    }
}

/// One batch's group columns downcast to their bound domain.
enum KeyColumn<'a> {
    Text(StringColumn<'a>),
    Int64(&'a Int64Array),
    Float32(&'a Float32Array),
    Float64(&'a Float64Array),
    Decimal128(&'a Decimal128Array, i8),
}

impl GroupColumns {
    /// Resolves each `group` name to `(index, domain)` up front —
    /// names must be non-empty, unique, and declared `Utf8`,
    /// `LargeUtf8`, `Int64`, `Float32`, `Float64`, or supported
    /// Decimal128 — before any row is scanned, including on a typed
    /// zero-row table.
    pub(crate) fn bind(
        metadata: &TableMetadata,
        group: &[&str],
        budget: &Budget,
    ) -> Result<Self, EvaluationError> {
        Self::bind_fields(
            &metadata.name_to_index,
            &metadata.field_types,
            group,
            budget,
        )
    }

    /// [`GroupColumns::bind`] against a caller's own
    /// `(name_to_index, field_types)` pair — the shape a rule's
    /// augmented target metadata resolves through without a
    /// [`TableMetadata`] wrapper.
    pub(crate) fn bind_fields(
        name_to_index: &HashMap<String, usize>,
        field_types: &[DataType],
        group: &[&str],
        budget: &Budget,
    ) -> Result<Self, EvaluationError> {
        if group.is_empty() {
            return Err(EvaluationError::InvalidDefinition {
                reason: "group requires at least one column".to_string(),
            });
        }
        let permit =
            budget.reserve_working(checked_mul(group.len(), size_of::<(usize, GroupDomain)>())?)?;
        let mut columns = Vec::with_capacity(group.len());
        for name in group {
            if group[..columns.len()].contains(name) {
                return Err(EvaluationError::InvalidDefinition {
                    reason: format!("group column {name:?} is repeated"),
                });
            }
            let index = name_to_index.get(*name).copied().ok_or_else(|| {
                EvaluationError::UnknownColumn {
                    name: (*name).to_string(),
                }
            })?;
            let domain = match &field_types[index] {
                DataType::Utf8 | DataType::LargeUtf8 => GroupDomain::Text,
                DataType::Int64 => GroupDomain::Int64,
                DataType::Float32 => GroupDomain::Float32,
                DataType::Float64 => GroupDomain::Float64,
                data_type @ DataType::Decimal128(_, _) if supported_decimal128(data_type) => {
                    GroupDomain::Decimal128
                }
                other => {
                    return Err(EvaluationError::IncompatibleTypes {
                        reason: format!("group column {name:?} declares unsupported type {other}"),
                    });
                }
            };
            columns.push((index, domain));
        }
        Ok(Self {
            columns,
            _permit: permit,
        })
    }

    /// Downcasts this batch's group arrays once against their bound
    /// domains.
    fn columns<'a>(&self, batch: &'a RecordBatch) -> Result<Vec<KeyColumn<'a>>, EvaluationError> {
        let mut columns = Vec::with_capacity(self.columns.len());
        for (index, domain) in &self.columns {
            let array = batch.column(*index).as_ref();
            columns.push(match domain {
                GroupDomain::Text => KeyColumn::Text(string_column(array)?),
                GroupDomain::Int64 => {
                    KeyColumn::Int64(array.as_any().downcast_ref::<Int64Array>().ok_or_else(
                        || EvaluationError::Backend {
                            reason: "group column has an unexpected array type".to_string(),
                        },
                    )?)
                }
                GroupDomain::Float32 => {
                    KeyColumn::Float32(array.as_any().downcast_ref::<Float32Array>().ok_or_else(
                        || EvaluationError::Backend {
                            reason: "group column has an unexpected array type".to_string(),
                        },
                    )?)
                }
                GroupDomain::Float64 => {
                    KeyColumn::Float64(array.as_any().downcast_ref::<Float64Array>().ok_or_else(
                        || EvaluationError::Backend {
                            reason: "group column has an unexpected array type".to_string(),
                        },
                    )?)
                }
                GroupDomain::Decimal128 => {
                    let typed = array
                        .as_any()
                        .downcast_ref::<Decimal128Array>()
                        .ok_or_else(|| EvaluationError::Backend {
                            reason: "group column has an unexpected array type".to_string(),
                        })?;
                    let DataType::Decimal128(_, scale) = array.data_type() else {
                        unreachable!("a bound decimal group column declares Decimal128")
                    };
                    KeyColumn::Decimal128(typed, *scale)
                }
            });
        }
        Ok(columns)
    }

    /// `Ok(())` when every `other` key position shares this binding's
    /// grouping domain — a target row's key can only look up a source
    /// group through a compatible numeric or text domain. Checked at
    /// preflight so a type
    /// mismatch reports even on a zero-row table.
    pub(crate) fn require_compatible(&self, other: &Self) -> Result<(), EvaluationError> {
        let same = self.columns.len() == other.columns.len()
            && self
                .columns
                .iter()
                .zip(&other.columns)
                .all(|((_, a), (_, b))| a.compatible(*b));
        if !same {
            return Err(EvaluationError::IncompatibleTypes {
                reason: "group key column types differ between source and target".to_string(),
            });
        }
        Ok(())
    }

    /// Calls `f` once with `row`'s composite key — the transient key
    /// columns and the reusable key buffer charge a working
    /// reservation before allocating.
    pub(crate) fn with_row_key<'b, T>(
        &self,
        batch: &'b RecordBatch,
        row: usize,
        budget: &Budget,
        f: impl FnOnce(&[GroupKeyPart<'b>]) -> Result<T, EvaluationError>,
    ) -> Result<T, EvaluationError> {
        let transient = checked_add(
            checked_mul(self.columns.len(), size_of::<KeyColumn<'_>>())?,
            checked_mul(self.columns.len(), size_of::<GroupKeyPart<'_>>())?,
        )?;
        let _permit = budget.reserve_working(transient)?;
        let columns = self.columns(batch)?;
        let mut key = Vec::with_capacity(columns.len());
        row_key(&columns, row, &mut key);
        f(&key)
    }

    /// Calls `f` once per row with that row index and composite key,
    /// propagating evaluation failures — the transient key columns and
    /// reusable key buffer charge one working reservation across the span.
    pub(crate) fn try_visit<'b>(
        &self,
        batch: &'b RecordBatch,
        budget: &Budget,
        mut f: impl FnMut(usize, &[GroupKeyPart<'b>]) -> Result<(), EvaluationError>,
    ) -> Result<(), EvaluationError> {
        let transient = checked_add(
            checked_mul(self.columns.len(), size_of::<KeyColumn<'_>>())?,
            checked_mul(self.columns.len(), size_of::<GroupKeyPart<'_>>())?,
        )?;
        let _permit = budget.reserve_working(transient)?;
        let columns = self.columns(batch)?;
        let mut key: Vec<GroupKeyPart<'b>> = Vec::with_capacity(self.columns.len());
        for row in 0..batch.num_rows() {
            row_key(&columns, row, &mut key);
            f(row, &key)?;
        }
        Ok(())
    }

    /// Calls `f` once per row with that row's composite key — the
    /// transient key columns and the reusable key buffer charge a
    /// working reservation before allocating.
    pub(crate) fn visit<'b>(
        &self,
        batch: &'b RecordBatch,
        budget: &Budget,
        mut f: impl FnMut(&[GroupKeyPart<'b>]),
    ) -> Result<(), EvaluationError> {
        self.try_visit(batch, budget, |_, key| {
            f(key);
            Ok(())
        })
    }
}

/// Clears `buffer` and re-extends it with `row`'s key parts.
fn row_key<'a>(columns: &[KeyColumn<'a>], row: usize, buffer: &mut Vec<GroupKeyPart<'a>>) {
    buffer.clear();
    for column in columns {
        buffer.push(match column {
            KeyColumn::Text(column) => match column.get(row) {
                Some(text) => GroupKeyPart::Text(text),
                None => GroupKeyPart::Null,
            },
            KeyColumn::Int64(array) => {
                if array.is_null(row) {
                    GroupKeyPart::Null
                } else {
                    GroupKeyPart::Int64(array.value(row))
                }
            }
            KeyColumn::Float32(array) => {
                if array.is_null(row) || array.value(row).is_nan() {
                    GroupKeyPart::Null
                } else {
                    GroupKeyPart::Float32(array.value(row))
                }
            }
            KeyColumn::Float64(array) => {
                if array.is_null(row) || array.value(row).is_nan() {
                    GroupKeyPart::Null
                } else {
                    GroupKeyPart::Float64(array.value(row))
                }
            }
            KeyColumn::Decimal128(array, scale) => {
                if array.is_null(row) {
                    GroupKeyPart::Null
                } else {
                    GroupKeyPart::Decimal128(array.value(row), *scale)
                }
            }
        });
    }
}

/// The shared grouped scan behind every `_by` entry point:
/// `prepare_batch` binds the per-batch source once (the `C` the
/// aggregation needs — `()`, a value column, a candidate column),
/// each row's composite key is built into one transient buffer and
/// its group materialized on the first unfiltered encounter, and
/// `update` runs on the bound source only for filter-matching rows.
/// Group state grows under the returned permit; the transient
/// key/filter buffers borrow a separate reservation released when
/// the scan ends.
fn grouped_rows<'a, C, V: Default>(
    batches: &'a [RecordBatch],
    groups: &GroupColumns,
    filter: &[(String, String)],
    filter_indexes: &[usize],
    prefix_filters: bool,
    budget: &Budget,
    mut prepare_batch: impl FnMut(&'a RecordBatch) -> Result<C, EvaluationError>,
    mut update: impl FnMut(&C, usize, &mut V, &mut WorkingPermit) -> Result<(), EvaluationError>,
) -> Result<GroupedValues<'a, V>, EvaluationError> {
    let group_len = groups.columns.len();
    let transient = checked_add(
        checked_mul(filter_indexes.len(), size_of::<(StringColumn<'_>, &str)>())?,
        checked_add(
            checked_mul(group_len, size_of::<KeyColumn<'_>>())?,
            checked_mul(group_len, size_of::<GroupKeyPart<'_>>())?,
        )?,
    )?;
    let _transient = budget.reserve_working(transient)?;
    let mut permit = budget.reserve_working(0)?;
    let mut values: HashMap<Box<[GroupKeyPart<'a>]>, V> = HashMap::new();
    let mut key: Vec<GroupKeyPart<'a>> = Vec::with_capacity(group_len);
    for batch in batches {
        let columns = groups.columns(batch)?;
        let source = prepare_batch(batch)?;
        let conditions = conditions(batch, filter, filter_indexes)?;
        for row in 0..batch.num_rows() {
            row_key(&columns, row, &mut key);
            let entry = match values.get_mut(&key[..]) {
                Some(entry) => entry,
                None => {
                    permit.grow(checked_mul(group_len, size_of::<GroupKeyPart<'a>>())?)?;
                    reserve_map_insert(&mut values, &mut permit)?;
                    values.entry(key.clone().into_boxed_slice()).or_default()
                }
            };
            if matches_filter_with_mode(&conditions, row, prefix_filters) {
                update(&source, row, entry, &mut permit)?;
            }
        }
    }
    Ok(GroupedValues {
        values,
        _permit: permit,
    })
}

/// A grouped `record_count` pre-bound against source-table metadata:
/// key columns, filter indexes, and `name` existence all resolve at
/// bind time, so `evaluate` only needs the source batches — the shape
/// the rule evaluator reuses per source dataset.
pub(crate) struct BoundGroupedCountBy<'a> {
    groups: GroupColumns,
    filter: &'a [(String, String)],
    filter_indexes: Vec<usize>,
    prefix_filters: bool,
    budget: &'a Budget,
    _permit: WorkingPermit,
}

impl<'a> BoundGroupedCountBy<'a> {
    pub(crate) fn bind(
        source: &TableMetadata,
        name: Option<&str>,
        group: &[&str],
        filter: &'a [(String, String)],
        budget: &'a Budget,
        prefix_filters: bool,
    ) -> Result<Self, EvaluationError> {
        validate_filter(filter)?;
        let permit = budget.reserve_working(checked_mul(filter.len(), size_of::<usize>())?)?;
        let filter_indexes = bind_filter(source, filter)?;
        if let Some(name) = name {
            source.name_to_index.get(name).copied().ok_or_else(|| {
                EvaluationError::UnknownColumn {
                    name: name.to_string(),
                }
            })?;
        }
        let groups = GroupColumns::bind(source, group, budget)?;
        Ok(Self {
            groups,
            filter,
            filter_indexes,
            prefix_filters,
            budget,
            _permit: permit,
        })
    }

    /// Consumes the binding and returns its source-side key columns so
    /// an evaluated result can carry the key layout it was scanned with.
    pub(crate) fn into_groups(self) -> GroupColumns {
        self.groups
    }

    pub(crate) fn evaluate<'b>(
        &self,
        batches: &'b [RecordBatch],
    ) -> Result<GroupedValues<'b, i64>, EvaluationError> {
        grouped_rows(
            batches,
            &self.groups,
            self.filter,
            &self.filter_indexes,
            self.prefix_filters,
            self.budget,
            |_batch| Ok(()),
            |_source, _row, count, _permit| increment_count(count),
        )
    }
}

/// The physical-row count per composite `group` key over
/// `filter`-matching rows. `group` names one or more columns —
/// `Utf8`/`LargeUtf8` parts compare byte-wise, `Int64` parts stay
/// typed, and a null part is `Null`, distinct from `""`. Every key
/// tuple observed in any row keeps an entry, so a group whose rows
/// all fail `filter` reports `0` and `get` returns `None` only for a
/// tuple never produced. `name`, when given, must resolve to a
/// column but any declared type is accepted and its nulls are still
/// counted. `filter` is a conjunction of byte-exact equality tests
/// that rejects `""` values like [`grouped_record_count`]; a null
/// cell never matches.
///
/// # Errors
///
/// Returns [`EvaluationError`] when the table is invalid, `group` is
/// empty or repeats a name, a `group`/`filter`/`name` column is
/// missing or declares an unsupported type, working capacity fails,
/// or a count overflows `i64`.
///
/// [`grouped_record_count`]: crate::operations::grouped_record_count
pub fn grouped_record_count_by<'a>(
    batches: &'a [RecordBatch],
    name: Option<&str>,
    group: &[&str],
    filter: Vec<(String, String)>,
    budget: &Budget,
) -> Result<GroupedValues<'a, i64>, EvaluationError> {
    let table = validate_table(batches)?;
    BoundGroupedCountBy::bind(&table, name, group, &filter, budget, false)?.evaluate(batches)
}

/// A grouped `distinct` scan pre-bound against source-table
/// metadata — [`BoundGroupedCountBy`]'s shape whose groups collect
/// sorted non-null `name` values instead of a row count. Unlike the
/// count form the `filter` owns its conditions: `""` is an ordinary
/// match value like the ungrouped `distinct`.
pub(crate) struct BoundGroupedDistinctBy {
    groups: GroupColumns,
    index: usize,
    filter: Vec<(String, String)>,
    filter_indexes: Vec<usize>,
    _permit: WorkingPermit,
}

/// The membership key a numeric source cell contributes. Exact
/// integers inside `i64` share one key across the numeric bridge type;
/// non-integral binary floats retain their input width while equality
/// widens `Float32` exactly, and Decimal retains its canonical
/// coefficient/scale so mathematically equal decimal representations
/// meet. NaN and null are treated as missing before this map.
#[derive(Debug, Clone, Copy)]
pub(crate) enum NumericKey {
    Integer(i64),
    Float32(u32),
    Float(u64),
    Decimal(i128, i8),
}

impl NumericKey {
    fn canonical(self) -> CanonicalNumeric {
        match self {
            Self::Integer(value) => CanonicalNumeric::Integer(value),
            Self::Float32(bits) => canonical_binary(f64::from(f32::from_bits(bits))),
            Self::Float(bits) => canonical_binary(f64::from_bits(bits)),
            Self::Decimal(coefficient, scale) => canonical_decimal(coefficient, scale),
        }
    }

    /// `Some` for a member key; `None` for a null or NaN cell and for
    /// a nonnumeric value (the caller decides its verdict).
    pub(crate) fn member(cell: Cell<'_>) -> Option<Self> {
        match cell {
            Cell::Int(value) => Some(Self::Integer(value)),
            Cell::Float32(bits) => {
                let value = f32::from_bits(bits);
                if value.is_nan() {
                    return None;
                }
                if let Some(integer) = exact_i64(f64::from(value)) {
                    Some(Self::Integer(integer))
                } else {
                    Some(Self::Float32(float32_bits(value)))
                }
            }
            Cell::Float(bits) => {
                let value = f64::from_bits(bits);
                if value.is_nan() {
                    return None;
                }
                if let Some(integer) = exact_i64(value) {
                    Some(Self::Integer(integer))
                } else {
                    Some(Self::Float(float_bits(value)))
                }
            }
            Cell::Decimal(coefficient, scale) => match canonical_decimal(coefficient, scale) {
                CanonicalNumeric::Integer(value) => Some(Self::Integer(value)),
                CanonicalNumeric::Decimal(coefficient, scale) => {
                    Some(Self::Decimal(coefficient, scale))
                }
                CanonicalNumeric::Binary(_) => {
                    unreachable!("a decimal cell never canonicalizes as binary")
                }
            },
            Cell::Missing | Cell::Text(_) => None,
        }
    }

    /// The `Int64`-typed reconstruction: only integer keys carry —
    /// a float or Decimal key cannot occur in an `Int64`-sourced set
    /// (the source column's type governs which conversion runs).
    pub(crate) fn as_i64(self) -> i64 {
        match self {
            Self::Integer(value) => value,
            Self::Float32(bits) => f32::from_bits(bits) as i64,
            Self::Float(bits) => f64::from_bits(bits) as i64,
            Self::Decimal(coefficient, _) => coefficient as i64,
        }
    }

    /// The `Float32`-typed reconstruction. Integral keys in a
    /// `Float32`-sourced set are exactly representable in `f32`, so the
    /// integer conversion restores the originating cell exactly.
    pub(crate) fn as_f32(self) -> f32 {
        match self {
            Self::Integer(value) => value as f32,
            Self::Float32(bits) => f32::from_bits(bits),
            Self::Float(bits) => f64::from_bits(bits) as f32,
            Self::Decimal(..) => {
                unreachable!("a decimal key cannot occur in a Float32-sourced set")
            }
        }
    }

    /// The `Float64`-typed reconstruction: `Integer` keys in a
    /// binary-float-sourced set normalized only when they round-trip,
    /// so `value as f64` restores the cell exactly; float keys carry
    /// their bit pattern after exact `Float32` widening — infinities
    /// included. Zero values normalize to `Integer` first.
    pub(crate) fn as_f64(self) -> f64 {
        match self {
            Self::Integer(value) => value as f64,
            Self::Float32(bits) => f64::from(f32::from_bits(bits)),
            Self::Float(bits) => f64::from_bits(bits),
            Self::Decimal(..) => {
                unreachable!("a decimal key cannot occur in a Float64-sourced set")
            }
        }
    }

    /// The Decimal128 reconstruction in the source column's declared
    /// scale. Canonical decimal keys rescale exactly; integer keys are
    /// the canonical form of integral decimal members.
    pub(crate) fn as_decimal(self, scale: i8) -> Result<(i128, i8), EvaluationError> {
        let (coefficient, member_scale) = match self {
            Self::Integer(value) => (i128::from(value), 0),
            Self::Decimal(coefficient, scale) => (coefficient, scale),
            Self::Float32(_) | Self::Float(_) => {
                unreachable!("a binary float key cannot occur in a Decimal128-sourced set")
            }
        };
        let shift = scale
            .checked_sub(member_scale)
            .and_then(|shift| u32::try_from(shift).ok())
            .ok_or_else(|| EvaluationError::Arithmetic {
                reason: "the grouped decimal distinct scale cannot be represented".to_string(),
            })?;
        let multiplier = 10i128
            .checked_pow(shift)
            .ok_or_else(|| EvaluationError::Arithmetic {
                reason: "the grouped decimal distinct coefficient overflowed".to_string(),
            })?;
        let coefficient =
            coefficient
                .checked_mul(multiplier)
                .ok_or_else(|| EvaluationError::Arithmetic {
                    reason: "the grouped decimal distinct coefficient overflowed".to_string(),
                })?;
        Ok((coefficient, scale))
    }
}

impl PartialEq for NumericKey {
    fn eq(&self, other: &Self) -> bool {
        self.canonical() == other.canonical()
    }
}

impl Eq for NumericKey {}

impl Hash for NumericKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.canonical().hash(state);
    }
}

impl BoundGroupedDistinctBy {
    pub(crate) fn bind(
        source: &TableMetadata,
        name: &str,
        group: &[&str],
        filter: Vec<(String, String)>,
        budget: &Budget,
    ) -> Result<Self, EvaluationError> {
        let permit = budget.reserve_working(checked_mul(filter.len(), size_of::<usize>())?)?;
        let filter_indexes = bind_filter(source, &filter)?;
        let index = bind_string(source, name)?;
        let groups = GroupColumns::bind(source, group, budget)?;
        Ok(Self {
            groups,
            index,
            filter,
            filter_indexes,
            _permit: permit,
        })
    }

    /// Consumes the binding and returns its source-side key columns so
    /// an evaluated result can carry the key layout it was scanned with.
    pub(crate) fn into_groups(self) -> GroupColumns {
        self.groups
    }

    pub(crate) fn evaluate<'a>(
        &self,
        batches: &'a [RecordBatch],
        budget: &Budget,
    ) -> Result<GroupedValues<'a, Vec<&'a str>>, EvaluationError> {
        let index = self.index;
        let grouped = grouped_rows(
            batches,
            &self.groups,
            &self.filter,
            &self.filter_indexes,
            false,
            budget,
            |batch| string_column(batch.column(index).as_ref()),
            |column: &StringColumn<'a>, row, seen: &mut HashSet<&'a str>, permit| {
                let Some(value) = column.get(row) else {
                    return Ok(());
                };
                if seen.contains(value) {
                    return Ok(());
                }
                permit.grow(DISTINCT_ENTRY_OVERHEAD_BYTES)?;
                seen.try_reserve(1)
                    .map_err(|_| minus_capacity(CapacityResource::WorkingSet))?;
                seen.insert(value);
                Ok(())
            },
        )?;
        // Finalize each group's set into its sorted vector under the
        // new result's own reservation.
        grouped.map_values(budget, |set, permit| {
            permit.grow(checked_mul(set.len(), size_of::<&'a str>())?)?;
            let mut sorted: Vec<&'a str> = Vec::new();
            sorted
                .try_reserve_exact(set.len())
                .map_err(|_| minus_capacity(CapacityResource::WorkingSet))?;
            sorted.extend(set.iter().copied());
            sorted.sort_unstable();
            Ok(sorted)
        })
    }
}

/// Evaluates typed, first-occurrence numeric membership on the same grouped scan as text distinct.
pub(crate) fn grouped_numeric_distinct<'a>(
    batches: &'a [RecordBatch],
    metadata: &TableMetadata,
    index: usize,
    groups: &GroupColumns,
    filter: &[(String, String)],
    budget: &Budget,
) -> Result<GroupedValues<'a, HashMap<NumericKey, usize>>, EvaluationError> {
    let _permit = budget.reserve_working(checked_mul(filter.len(), size_of::<usize>())?)?;
    let filter_indexes = bind_filter(metadata, filter)?;
    grouped_rows(
        batches,
        groups,
        filter,
        &filter_indexes,
        false,
        budget,
        |batch| Ok(batch.column(index).as_ref()),
        |column: &&dyn Array, row, members: &mut HashMap<NumericKey, usize>, permit| {
            let Some(value) = NumericKey::member(cell_at(*column, row, false)?) else {
                return Ok(());
            };
            if !members.contains_key(&value) {
                reserve_map_insert(members, permit)?;
                members.insert(value, members.len());
            }
            Ok(())
        },
    )
}

/// The sorted distinct non-null `name` values per composite `group`
/// key over `filter`-matching rows — `group` and `filter` follow
/// [`grouped_record_count_by`] except `filter` adopts `""` as an
/// ordinary match value like the ungrouped `distinct`. Every observed
/// key tuple keeps an entry, so a group seen only on filtered-out or
/// null-valued rows reports the empty slice rather than `None`.
///
/// # Errors
///
/// Returns [`EvaluationError`] under the same conditions as
/// [`grouped_record_count_by`], except `name` must be
/// `Utf8`/`LargeUtf8` and `filter` values may be empty.
pub fn grouped_distinct_by<'a>(
    batches: &'a [RecordBatch],
    name: &str,
    group: &[&str],
    filter: Vec<(String, String)>,
    budget: &Budget,
) -> Result<GroupedValues<'a, Vec<&'a str>>, EvaluationError> {
    let table = validate_table(batches)?;
    BoundGroupedDistinctBy::bind(&table, name, group, filter, budget)?.evaluate(batches, budget)
}

/// An owned copy of one composite key part — the storage a rule
/// keeps once the borrowed source batches release.
#[derive(Debug)]
enum StoredGroupPart {
    Null,
    Text(String),
    Int64(i64),
    Float32(f32),
    Float64(f64),
    Decimal128(i128, i8),
}

impl StoredGroupPart {
    fn borrowed(&self) -> GroupKeyPart<'_> {
        match self {
            Self::Null => GroupKeyPart::Null,
            Self::Text(text) => GroupKeyPart::Text(text),
            Self::Int64(value) => GroupKeyPart::Int64(*value),
            Self::Float32(value) => GroupKeyPart::Float32(*value),
            Self::Float64(value) => GroupKeyPart::Float64(*value),
            Self::Decimal128(coefficient, scale) => GroupKeyPart::Decimal128(*coefficient, *scale),
        }
    }
}

/// The owned, key-sorted membership view of a composite
/// `grouped_distinct` result a rule binds into `contains`/
/// `does_not_contain` leaves — the plan cannot borrow the source
/// batches, so each key and member is copied once under the held
/// reservation and lookups binary-search typed tuples, never a
/// string-joined key.
#[derive(Debug)]
pub(crate) struct CompositeGroupedSet {
    groups: Vec<(Box<[StoredGroupPart]>, Vec<String>)>,
    _permit: WorkingPermit,
}

impl CompositeGroupedSet {
    /// Copies a scanned result into owned, key-sorted storage — the
    /// outer slots reserve up front, then key parts, member
    /// strings, and their text payloads grow the permit before any
    /// allocation. Groups holding no member are omitted: an absent
    /// tuple already reads as the empty set.
    pub(crate) fn from_borrowed(
        values: &GroupedValues<'_, Vec<&str>>,
        budget: &Budget,
    ) -> Result<Self, EvaluationError> {
        let nonempty = values
            .iter()
            .filter(|(_, members)| !members.is_empty())
            .count();
        let mut permit = budget.reserve_working(checked_mul(
            nonempty,
            size_of::<(Box<[StoredGroupPart]>, Vec<String>)>(),
        )?)?;
        let mut groups = Vec::new();
        groups
            .try_reserve_exact(nonempty)
            .map_err(|_| minus_capacity(CapacityResource::WorkingSet))?;
        for (key, members) in values.iter() {
            if members.is_empty() {
                continue;
            }
            let mut bytes = checked_mul(key.len(), size_of::<StoredGroupPart>())?;
            for part in key {
                if let GroupKeyPart::Text(text) = part {
                    bytes = bytes
                        .checked_add(text.len())
                        .ok_or_else(|| minus_capacity(CapacityResource::WorkingSet))?;
                }
            }
            bytes = bytes
                .checked_add(checked_mul(members.len(), size_of::<String>())?)
                .and_then(|bytes| {
                    members
                        .iter()
                        .try_fold(bytes, |bytes, member| bytes.checked_add(member.len()))
                })
                .ok_or_else(|| minus_capacity(CapacityResource::WorkingSet))?;
            permit.grow(bytes)?;
            let stored: Box<[StoredGroupPart]> = key
                .iter()
                .map(|part| match part {
                    GroupKeyPart::Null => StoredGroupPart::Null,
                    GroupKeyPart::Text(text) => StoredGroupPart::Text((*text).to_string()),
                    GroupKeyPart::Int64(value) => StoredGroupPart::Int64(*value),
                    GroupKeyPart::Float32(value) => StoredGroupPart::Float32(*value),
                    GroupKeyPart::Float64(value) => StoredGroupPart::Float64(*value),
                    GroupKeyPart::Decimal128(coefficient, scale) => {
                        StoredGroupPart::Decimal128(*coefficient, *scale)
                    }
                })
                .collect();
            let members: Vec<String> = members.iter().map(|m| (*m).to_string()).collect();
            groups.push((stored, members));
        }
        groups.sort_unstable_by(|(left, _), (right, _)| {
            left.iter()
                .map(StoredGroupPart::borrowed)
                .cmp(right.iter().map(StoredGroupPart::borrowed))
        });
        Ok(Self {
            groups,
            _permit: permit,
        })
    }

    /// The members of `key`'s group — a tuple never produced by the
    /// source, or produced only with filtered/null members, reads as
    /// the empty set.
    pub(crate) fn members(&self, key: &[GroupKeyPart<'_>]) -> &[String] {
        let index = self
            .groups
            .binary_search_by(|(stored, _)| {
                stored
                    .iter()
                    .map(StoredGroupPart::borrowed)
                    .cmp(key.iter().copied())
            })
            .unwrap_or_else(|_| return usize::MAX);
        if index == usize::MAX {
            return &[];
        }
        &self.groups[index].1
    }

    /// Whether `key`'s group holds `value` — a tuple never produced
    /// by the source, or produced only with filtered/null members,
    /// reads as the empty set.
    pub(crate) fn contains(&self, key: &[GroupKeyPart<'_>], value: &str) -> bool {
        let index = self
            .groups
            .binary_search_by(|(stored, _)| {
                stored
                    .iter()
                    .map(StoredGroupPart::borrowed)
                    .cmp(key.iter().copied())
            })
            .unwrap_or_else(|_| return usize::MAX);
        if index == usize::MAX {
            return false;
        }
        self.groups[index]
            .1
            .binary_search_by(|candidate| candidate.as_str().cmp(value))
            .is_ok()
    }
}

/// A grouped extrema scan pre-bound against source-table metadata —
/// [`BoundGroupedCountBy`]'s shape with the `CandidateColumn` cell
/// selector of `kind` in place of the row count.
pub(crate) struct BoundGroupedExtrema<'a> {
    groups: GroupColumns,
    index: usize,
    filter: &'a [(String, String)],
    filter_indexes: Vec<usize>,
    budget: &'a Budget,
    kind: ExtremaKind,
    data_type: DataType,
    _permit: WorkingPermit,
}

impl<'a> BoundGroupedExtrema<'a> {
    pub(crate) fn bind(
        source: &TableMetadata,
        name: &str,
        group: &[&str],
        filter: &'a [(String, String)],
        budget: &'a Budget,
        kind: ExtremaKind,
    ) -> Result<Self, EvaluationError> {
        let permit = budget.reserve_working(checked_mul(filter.len(), size_of::<usize>())?)?;
        let filter_indexes = bind_filter(source, filter)?;
        let index = kind.bind(source, name)?;
        let input_type = &source.field_types[index];
        let mut data_type = kind.output_type(input_type);
        if matches!(kind, ExtremaKind::Max) && input_type == &DataType::Float32 {
            data_type = DataType::Float32;
        }
        let groups = GroupColumns::bind(source, group, budget)?;
        Ok(Self {
            groups,
            index,
            filter,
            filter_indexes,
            budget,
            kind,
            data_type,
            _permit: permit,
        })
    }

    /// Consumes the binding and returns its source-side key columns so
    /// an evaluated result can carry the key layout it was scanned with.
    pub(crate) fn into_groups(self) -> GroupColumns {
        self.groups
    }

    /// The [`DataType`] the evaluated result projects — the widened
    /// numeric or text type `kind` reports for the bound column.
    pub(crate) fn output_type(&self) -> DataType {
        self.data_type.clone()
    }

    /// The cell a key tuple with no matching group takes in the
    /// projected column — `""` for a date extrema, `Null` for `max`.
    pub(crate) fn empty_value(&self) -> OutputValue {
        self.kind.empty()
    }

    /// Each group keeps the best `Candidate` under `self.kind`,
    /// then `map_values` converts it to the typed `OutputValue` —
    /// a group with no qualifying cell reports `kind`'s empty
    /// result rather than `None`.
    pub(crate) fn evaluate<'b>(
        &self,
        batches: &'b [RecordBatch],
    ) -> Result<GroupedValues<'b, OutputValue>, EvaluationError> {
        let grouped = grouped_rows(
            batches,
            &self.groups,
            self.filter,
            &self.filter_indexes,
            false,
            self.budget,
            |batch| CandidateColumn::bind(batch.column(self.index).as_ref()),
            |column: &CandidateColumn<'b>, row, best: &mut Option<Candidate<'b>>, _permit| {
                self.kind.update(best, column.cell(row, self.kind));
                Ok(())
            },
        )?;
        grouped.map_values(self.budget, |best, permit| {
            best.map_or_else(
                || Ok(self.kind.empty()),
                |candidate| candidate.into_output(|len| permit.grow(len)),
            )
        })
    }
}

/// The shared `_by` extrema scan: each group keeps the best
/// `Candidate` under `kind`, then `map_values` converts it to the
/// typed `OutputValue` — a group with no qualifying cell reports
/// `kind`'s empty result rather than `None`.
fn grouped_extrema<'a>(
    batches: &'a [RecordBatch],
    name: &str,
    group: &[&str],
    filter: Vec<(String, String)>,
    budget: &Budget,
    kind: ExtremaKind,
) -> Result<GroupedValues<'a, OutputValue>, EvaluationError> {
    let table = validate_table(batches)?;
    BoundGroupedExtrema::bind(&table, name, group, &filter, budget, kind)?.evaluate(batches)
}

/// The earliest complete local calendar date of `name` per composite
/// `group` key, as `OutputValue::Text` — `""` for a group with no
/// qualifying cell. `name` must resolve to `Utf8`/`LargeUtf8`;
/// `group` and `filter` follow [`grouped_distinct_by`].
///
/// # Errors
///
/// Returns [`EvaluationError`] under the same conditions as
/// [`grouped_distinct_by`].
pub fn grouped_min_date_by<'a>(
    batches: &'a [RecordBatch],
    name: &str,
    group: &[&str],
    filter: Vec<(String, String)>,
    budget: &Budget,
) -> Result<GroupedValues<'a, OutputValue>, EvaluationError> {
    grouped_extrema(batches, name, group, filter, budget, ExtremaKind::MinDate)
}

/// The latest complete local calendar date of `name` per composite
/// `group` key — the [`grouped_min_date_by`] scan with the reversed
/// comparison and the same `""` group result.
///
/// # Errors
///
/// Returns [`EvaluationError`] under the same conditions as
/// [`grouped_min_date_by`].
pub fn grouped_max_date_by<'a>(
    batches: &'a [RecordBatch],
    name: &str,
    group: &[&str],
    filter: Vec<(String, String)>,
    budget: &Budget,
) -> Result<GroupedValues<'a, OutputValue>, EvaluationError> {
    grouped_extrema(batches, name, group, filter, budget, ExtremaKind::MaxDate)
}

/// The greatest non-null value of `name` per composite `group` key,
/// as the typed `OutputValue` the column's dtype dictates — `Null`
/// for a group with no competing value. `name` follows the scalar
/// [`max`]'s adopted types; `group` and `filter` follow
/// [`grouped_distinct_by`].
///
/// # Errors
///
/// Returns [`EvaluationError`] under the same conditions as
/// [`grouped_distinct_by`], except `name` adopts `max`'s types.
///
/// [`max`]: crate::operations::max
pub fn grouped_max_by<'a>(
    batches: &'a [RecordBatch],
    name: &str,
    group: &[&str],
    filter: Vec<(String, String)>,
    budget: &Budget,
) -> Result<GroupedValues<'a, OutputValue>, EvaluationError> {
    grouped_extrema(batches, name, group, filter, budget, ExtremaKind::Max)
}

/// The smallest non-null `Int64`/`Float64` value of `name` per composite
/// `group` key — `Null` for a group with no competing value. `group` and
/// `filter` follow [`grouped_distinct_by`].
pub fn grouped_min_by<'a>(
    batches: &'a [RecordBatch],
    name: &str,
    group: &[&str],
    filter: Vec<(String, String)>,
    budget: &Budget,
) -> Result<GroupedValues<'a, OutputValue>, EvaluationError> {
    grouped_extrema(batches, name, group, filter, budget, ExtremaKind::Min)
}
