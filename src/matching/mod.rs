//! Match-key binding and left/right row pairing.
//!
//! [`BoundKeys::bind`] resolves `Match` key pairs against the left
//! (target) and right table metadata, fixing each pair's column
//! indices and key domain once — on metadata alone, so it works on
//! zero-row tables. [`RightIndex::build`] then scans the right table
//! once into a hash index keyed by borrowed key cells, and
//! [`RightIndex::match_batch`] expands each left batch into
//! `(left, right)` row pairs in left order, then right order. No Arrow
//! data is copied: index keys borrow the right batches' string values
//! and both sides contribute only [`RowOrigin`] coordinates.

mod cells;
pub(crate) mod child;
mod relrec;
mod supp;

pub(crate) use relrec::{RelrecLinks, has_relrec_relation, relrec_counterpart_domains};
pub(crate) use supp::{SuppValueError, Supplemental};

use crate::check::engine::TableMetadata;
use crate::check::table_checks::{decimal_key, exact_i64, float_bits};
use crate::core::budget::{Budget, WorkingPermit};
use crate::core::decimal::supported_decimal128;
use crate::core::error::{CapacityResource, EvaluationError};
use crate::core::origin::RowOrigin;
use arrow_array::builder::{
    Float32Builder, Float64Builder, Int64Builder, LargeStringBuilder, StringBuilder,
};
use arrow_array::{
    Array, ArrayRef, Decimal128Array, Float32Array, Float64Array, Int64Array, LargeStringArray,
    RecordBatch, RecordBatchOptions, StringArray,
};
use arrow_schema::{DataType, Field, FieldRef, Schema, SchemaRef};
use std::collections::HashMap;
use std::mem::size_of;
use std::sync::Arc;

/// Accounting convention: per right-table row this covers the boxed
/// key header, the per-key `Vec` header, and hash-table slot/control
/// bytes. The bound is an upper bound because rows whose missing keys
/// exclude them from the index are still counted.
const INDEX_ENTRY_OVERHEAD: usize = 64;

/// Accounting convention: per gathered column this covers the
/// `ArrayData` allocation, the `Arc` header, and builder bookkeeping.
const GATHER_COLUMN_OVERHEAD: usize = 128;

/// How unmatched left rows are treated during expansion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinType {
    /// Only left rows with at least one matching right row appear.
    Inner,
    /// Every left row appears; unmatched rows pair with `None`.
    Left,
}

/// One `Match` key: `left` names a column in the left (target) table,
/// `right` a column in the right table.
#[derive(Debug, Clone)]
pub(crate) struct KeyPair {
    pub(crate) left: String,
    pub(crate) right: String,
}

/// One output row pair. `right` is `None` for a [`JoinType::Left`]
/// row with no matching right row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MatchedRow {
    pub(crate) left: RowOrigin,
    pub(crate) right: Option<RowOrigin>,
}

/// The comparison domain a bound key pair shares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyDomain {
    /// `Utf8` and `LargeUtf8` interoperate.
    Text,
    /// `Int64`, `Float32`, and `Float64` interoperate exactly — a
    /// Float32 widens exactly and an integer-valued float equals the
    /// equal integer; nothing rounds an integer.
    BinaryNumeric,
    /// Decimal128 values interoperate exactly with each other and with
    /// Int64. Decimal keys never mix with binary floating-point keys.
    Decimal,
}

/// A key pair resolved against both tables' metadata.
struct BoundKey {
    left_index: usize,
    right_index: usize,
    domain: KeyDomain,
}

/// `Match` key pairs bound against left and right table metadata.
pub(crate) struct BoundKeys {
    keys: Vec<BoundKey>,
}

impl BoundKeys {
    /// Resolves every pair's column indices and shared key domain.
    /// Pairs are checked in declaration order and the first failure
    /// wins: a missing column reports [`EvaluationError::UnknownColumn`]
    /// and a pair outside the shared `Utf8`/`LargeUtf8` or
    /// `Int64`/`Float64` domains reports
    /// [`EvaluationError::IncompatibleTypes`].
    pub(crate) fn bind(
        keys: &[KeyPair],
        left: &TableMetadata,
        right: &TableMetadata,
    ) -> Result<BoundKeys, EvaluationError> {
        if keys.is_empty() {
            return Err(EvaluationError::InvalidDefinition {
                reason: "match requires at least one key".to_string(),
            });
        }
        let mut bound = Vec::with_capacity(keys.len());
        for (ordinal, pair) in keys.iter().enumerate() {
            if keys[..ordinal]
                .iter()
                .any(|earlier| earlier.left == pair.left && earlier.right == pair.right)
            {
                return Err(EvaluationError::InvalidDefinition {
                    reason: format!(
                        "match key pair {:?}/{:?} is declared more than once",
                        pair.left, pair.right
                    ),
                });
            }
            let left_index = left.name_to_index.get(&pair.left).copied().ok_or_else(|| {
                EvaluationError::UnknownColumn {
                    name: pair.left.clone(),
                }
            })?;
            let right_index = right
                .name_to_index
                .get(&pair.right)
                .copied()
                .ok_or_else(|| EvaluationError::UnknownColumn {
                    name: pair.right.clone(),
                })?;
            let left_type = &left.field_types[left_index];
            let right_type = &right.field_types[right_index];
            let domain = match (left_type, right_type) {
                (DataType::Utf8 | DataType::LargeUtf8, DataType::Utf8 | DataType::LargeUtf8) => {
                    KeyDomain::Text
                }
                (
                    DataType::Int64 | DataType::Float32 | DataType::Float64,
                    DataType::Int64 | DataType::Float32 | DataType::Float64,
                ) => KeyDomain::BinaryNumeric,
                _ if decimal_key_pair(left_type, right_type) => KeyDomain::Decimal,
                _ => {
                    return Err(EvaluationError::IncompatibleTypes {
                        reason: format!(
                            "key pair {:?}/{:?} declares {left_type} vs {right_type}: \
                             match keys accept text pairs, Int64/Float32/Float64 binary numeric pairs, or Int64/Decimal128 exact decimal pairs",
                            pair.left, pair.right
                        ),
                    });
                }
            };
            bound.push(BoundKey {
                left_index,
                right_index,
                domain,
            });
        }
        Ok(BoundKeys { keys: bound })
    }
}

fn decimal_key_pair(left: &DataType, right: &DataType) -> bool {
    fn decimal_side(data_type: &DataType) -> bool {
        data_type == &DataType::Int64 || supported_decimal128(data_type)
    }
    (supported_decimal128(left) || supported_decimal128(right))
        && decimal_side(left)
        && decimal_side(right)
}

/// One borrowed key cell. `Text` and the numeric variants are
/// distinct, so a string cell never equals a numeric cell. A
/// `Float64` cell carrying an exact integer becomes `Int`, so `0`
/// and `-0.0` equal the `Int64` `0`; a fractional or
/// out-of-`i64`-range float keys on its normalized bits.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum KeyCell<'a> {
    Text(&'a str),
    Int(i64),
    Float(u64),
    Decimal(i128, i8),
}

/// A key column downcast once per batch, yielding borrowed cells.
/// Only constructed for arrays consistent with the bound domain.
enum KeyArray<'a> {
    Utf8(&'a StringArray),
    LargeUtf8(&'a LargeStringArray),
    Int64(&'a Int64Array),
    Int64Decimal(&'a Int64Array),
    Float32(&'a Float32Array),
    Float64(&'a Float64Array),
    Decimal128(&'a Decimal128Array, i8),
}

impl<'a> KeyArray<'a> {
    fn bind(array: &'a dyn Array, domain: KeyDomain) -> Result<KeyArray<'a>, EvaluationError> {
        macro_rules! typed {
            ($array_ty:ty, $variant:ident) => {
                array
                    .as_any()
                    .downcast_ref::<$array_ty>()
                    .map(KeyArray::$variant)
                    .ok_or_else(|| EvaluationError::Backend {
                        reason: "match key column has an unexpected array type".to_string(),
                    })
            };
        }
        match (domain, array.data_type()) {
            (KeyDomain::Text, DataType::Utf8) => typed!(StringArray, Utf8),
            (KeyDomain::Text, DataType::LargeUtf8) => typed!(LargeStringArray, LargeUtf8),
            (KeyDomain::BinaryNumeric, DataType::Int64) => typed!(Int64Array, Int64),
            (KeyDomain::BinaryNumeric, DataType::Float32) => typed!(Float32Array, Float32),
            (KeyDomain::BinaryNumeric, DataType::Float64) => typed!(Float64Array, Float64),
            (KeyDomain::Decimal, DataType::Int64) => typed!(Int64Array, Int64Decimal),
            (KeyDomain::Decimal, DataType::Decimal128(_, scale))
                if supported_decimal128(array.data_type()) =>
            {
                array
                    .as_any()
                    .downcast_ref::<Decimal128Array>()
                    .map(|typed| KeyArray::Decimal128(typed, *scale))
                    .ok_or_else(|| EvaluationError::Backend {
                        reason: "match key column has an unexpected array type".to_string(),
                    })
            }
            _ => Err(EvaluationError::Backend {
                reason: format!(
                    "match key column declares {}, outside its bound domain",
                    array.data_type()
                ),
            }),
        }
    }

    /// The cell at `row`, or `None` when the cell is Arrow null or
    /// NaN — such cells never match, on either side.
    fn cell(&self, row: usize) -> Option<KeyCell<'a>> {
        match self {
            KeyArray::Utf8(array) => (!array.is_null(row)).then(|| KeyCell::Text(array.value(row))),
            KeyArray::LargeUtf8(array) => {
                (!array.is_null(row)).then(|| KeyCell::Text(array.value(row)))
            }
            KeyArray::Int64(array) => (!array.is_null(row)).then(|| KeyCell::Int(array.value(row))),
            KeyArray::Int64Decimal(array) => {
                (!array.is_null(row)).then(|| KeyCell::Decimal(i128::from(array.value(row)), 0))
            }
            KeyArray::Float32(array) => {
                if array.is_null(row) {
                    return None;
                }
                let value = f64::from(array.value(row));
                if value.is_nan() {
                    return None;
                }
                Some(
                    exact_i64(value)
                        .map_or_else(|| KeyCell::Float(float_bits(value)), KeyCell::Int),
                )
            }
            KeyArray::Float64(array) => {
                if array.is_null(row) {
                    return None;
                }
                let value = array.value(row);
                if value.is_nan() {
                    return None;
                }
                Some(
                    exact_i64(value)
                        .map_or_else(|| KeyCell::Float(float_bits(value)), KeyCell::Int),
                )
            }
            KeyArray::Decimal128(array, scale) => {
                if array.is_null(row) {
                    return None;
                }
                let (coefficient, scale) = decimal_key(array.value(row), *scale);
                Some(KeyCell::Decimal(coefficient, scale))
            }
        }
    }
}

/// Downcast one key column per bound pair for `batch`, in pair order.
fn key_columns<'a>(
    keys: &BoundKeys,
    batch: &'a RecordBatch,
    side: fn(&BoundKey) -> usize,
) -> Result<Vec<KeyArray<'a>>, EvaluationError> {
    keys.keys
        .iter()
        .map(|key| KeyArray::bind(batch.column(side(key)).as_ref(), key.domain))
        .collect()
}

/// The key cells for `row`, or `None` when any cell is null or an
/// empty string — such rows never match because the right index
/// excludes them symmetrically.
fn row_key<'a>(columns: &[KeyArray<'a>], row: usize, buffer: &mut Vec<KeyCell<'a>>) -> bool {
    buffer.clear();
    for column in columns {
        match column.cell(row) {
            Some(KeyCell::Text("")) | None => return false,
            Some(cell) => buffer.push(cell),
        }
    }
    true
}

/// Hash index of a right table's rows by their key cells, built once
/// and borrowed from the right batches. Rows with any null or empty
/// key cell are not indexed. Strings compare exactly: case and
/// whitespace are preserved.
pub(crate) struct RightIndex<'a> {
    map: HashMap<Box<[KeyCell<'a>]>, Vec<RowOrigin>>,
    /// Held for the index's lifetime; declared last so the map is
    /// dropped before the reservation is released.
    #[allow(dead_code)]
    permit: WorkingPermit,
}

impl<'a> RightIndex<'a> {
    /// Reserves the working bytes for the whole index up front — an
    /// upper bound of `total_right_rows` key boxes, origin vectors, and
    /// hash-table overhead — then scans `right` in batch order. Empty
    /// batches count toward `batch_ordinal`; each indexed key maps to
    /// its right origins in original row order.
    pub(crate) fn build(
        keys: &BoundKeys,
        right: &'a [RecordBatch],
        budget: &Budget,
    ) -> Result<RightIndex<'a>, EvaluationError> {
        let mut total_rows = 0usize;
        for batch in right {
            total_rows = total_rows
                .checked_add(batch.num_rows())
                .ok_or_else(capacity_overflow)?;
        }
        let per_row = keys
            .keys
            .len()
            .checked_mul(size_of::<KeyCell>())
            .and_then(|bytes| bytes.checked_add(size_of::<RowOrigin>()))
            .and_then(|bytes| bytes.checked_add(INDEX_ENTRY_OVERHEAD))
            .ok_or_else(capacity_overflow)?;
        let reservation = total_rows
            .checked_mul(per_row)
            .ok_or_else(capacity_overflow)?;
        let permit = budget.reserve_working(reservation)?;

        let mut map: HashMap<Box<[KeyCell<'a>]>, Vec<RowOrigin>> = HashMap::new();
        let mut cells = Vec::with_capacity(keys.keys.len());
        let mut global_row = 0usize;
        for (batch_ordinal, batch) in right.iter().enumerate() {
            let columns = key_columns(keys, batch, |key| key.right_index)?;
            for row in 0..batch.num_rows() {
                if row_key(&columns, row, &mut cells) {
                    map.entry(cells.clone().into_boxed_slice())
                        .or_default()
                        .push(RowOrigin {
                            batch_ordinal,
                            row_in_batch: row,
                            global_row,
                        });
                }
                global_row += 1;
            }
        }
        Ok(RightIndex { map, permit })
    }

    /// Expands one left batch into `(left, right)` row pairs. Rows are
    /// emitted in left row order; a left row with several matches
    /// repeats once per right origin, in right original order. Under
    /// [`JoinType::Left`] a left row with no match — including a null
    /// or empty key — emits one pair with `right: None`; under
    /// [`JoinType::Inner`] it emits none. `global_base` is the number
    /// of left rows in earlier batches. A zero-row batch yields an
    /// empty result.
    ///
    /// The `&'a` borrows let lookup buffers reuse the index's key
    /// lifetime: the left batch must outlive the call, never the
    /// index itself.
    pub(crate) fn match_batch(
        &'a self,
        keys: &BoundKeys,
        join: JoinType,
        left_batch: &'a RecordBatch,
        batch_ordinal: usize,
        global_base: usize,
        budget: &Budget,
    ) -> Result<MatchedRows, EvaluationError> {
        let columns = key_columns(keys, left_batch, |key| key.left_index)?;
        let mut buffer = Vec::with_capacity(columns.len());

        // Pass 1 counts pairs without allocating.
        let mut count = 0usize;
        for row in 0..left_batch.num_rows() {
            let matched = row_key(&columns, row, &mut buffer)
                .then(|| self.map.get(buffer.as_slice()))
                .flatten();
            count = count
                .checked_add(match matched {
                    Some(origins) => origins.len(),
                    None if join == JoinType::Left => 1,
                    None => 0,
                })
                .ok_or_else(capacity_overflow)?;
        }

        let reservation = count
            .checked_mul(size_of::<MatchedRow>())
            .filter(|bytes| *bytes <= isize::MAX as usize)
            .ok_or_else(capacity_overflow)?;
        let permit = budget.reserve_working(reservation)?;

        // Pass 2 fills in the same order pass 1 counted.
        let mut rows = Vec::with_capacity(count);
        for row in 0..left_batch.num_rows() {
            let left = RowOrigin {
                batch_ordinal,
                row_in_batch: row,
                global_row: global_base + row,
            };
            match row_key(&columns, row, &mut buffer)
                .then(|| self.map.get(buffer.as_slice()))
                .flatten()
            {
                Some(origins) => {
                    rows.extend(origins.iter().map(|&right| MatchedRow {
                        left,
                        right: Some(right),
                    }));
                }
                None if join == JoinType::Left => rows.push(MatchedRow { left, right: None }),
                None => {}
            }
        }
        Ok(MatchedRows { rows, permit })
    }
}

/// The owned expansion of one left batch, holding its working-set
/// reservation for the result's lifetime.
pub(crate) struct MatchedRows {
    rows: Vec<MatchedRow>,
    /// Declared last so `rows` is freed before the reservation is
    /// released.
    #[allow(dead_code)]
    permit: WorkingPermit,
}

impl MatchedRows {
    /// Wraps an already-materialized pair list, charging its
    /// reservation for the result's lifetime. Pair producers that
    /// build their rows outside [`RightIndex::match_batch`] use this
    /// to return the shared type.
    pub(crate) fn new(rows: Vec<MatchedRow>, permit: WorkingPermit) -> MatchedRows {
        MatchedRows { rows, permit }
    }

    /// The emitted row pairs, in left order then right order.
    pub(crate) fn rows(&self) -> &[MatchedRow] {
        &self.rows
    }
}

/// Arithmetic overflow can never come from a real input; report it as
/// an unbounded request rather than a usable byte count.
fn capacity_overflow() -> EvaluationError {
    EvaluationError::CapacityExceeded {
        resource: CapacityResource::WorkingSet,
        needed: usize::MAX,
        limit: usize::MAX,
    }
}

/// Which input table a projected column reads.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Left,
    Right,
}

/// One unique gathered source column: several projected names may
/// share it.
struct SourceColumn {
    side: Side,
    /// Column index inside its source table's batches.
    index: usize,
    data_type: DataType,
}

/// One projected output column, referencing a [`SourceColumn`].
struct ProjectedColumn {
    /// Index into `sources`.
    source: usize,
}

/// Column resolution for the joined projection: which gathered cells
/// feed each field the caller's Check and outputs reference.
///
/// [`JoinedColumns::resolve`] fixes, per requested name and in order,
/// the projected field name (verbatim, e.g. `TV.VISITDY`), which side
/// and source column it reads, and its declared type. Names absent
/// from both tables are omitted so the Check engine's own
/// presence/unknown-column handling applies. Every projected field is
/// nullable: a [`JoinType::Left`] row without a match produces null
/// right cells. [`JoinedColumns::gather`] then materializes one
/// joined batch per [`MatchedRows`] span without consulting names
/// again.
pub(crate) struct JoinedColumns {
    columns: Vec<ProjectedColumn>,
    /// Unique `(side, source index)` pairs in first-reference order.
    sources: Vec<SourceColumn>,
    /// Name index and declared types of the projected schema.
    metadata: TableMetadata,
    schema: SchemaRef,
}

impl JoinedColumns {
    /// Resolves `names` against both tables' metadata. `right_name`
    /// qualifies right-table references (`"TV"` resolves `TV.VISITDY`
    /// to right `VISITDY`). Resolution per name, in order:
    ///
    /// 1. `{right_name}.{col}` with `col` a right column reads the
    ///    right column; a left column literally named `{name}` too
    ///    makes it [`EvaluationError::AmbiguousColumn`].
    /// 2. Otherwise a left column `name` reads the left table.
    /// 3. Otherwise a right column `name` reads the right table.
    /// 4. Otherwise the name is omitted from the projection.
    ///
    /// Duplicated names keep their first resolution. Projected
    /// columns must declare `Utf8`, `LargeUtf8`, `Int64`, `Float32`,
    /// `Float64`, or supported `Decimal128`; any other type is
    /// [`EvaluationError::IncompatibleTypes`].
    pub(crate) fn resolve(
        right_name: &str,
        left: &TableMetadata,
        right: &TableMetadata,
        names: &[&str],
    ) -> Result<JoinedColumns, EvaluationError> {
        let prefix = format!("{right_name}.");
        let mut columns = Vec::new();
        let mut sources: Vec<SourceColumn> = Vec::new();
        let mut name_to_index = HashMap::new();
        let mut field_types = Vec::new();
        let mut fields = Vec::new();
        for &name in names {
            if name_to_index.contains_key(name) {
                continue;
            }
            let qualified = name
                .strip_prefix(&prefix)
                .and_then(|remainder| right.name_to_index.get(remainder));
            let resolved = match qualified {
                Some(&index) => {
                    if left.name_to_index.contains_key(name) {
                        return Err(EvaluationError::AmbiguousColumn {
                            name: name.to_string(),
                        });
                    }
                    Some((Side::Right, index))
                }
                None => left
                    .name_to_index
                    .get(name)
                    .map(|&index| (Side::Left, index))
                    .or_else(|| {
                        right
                            .name_to_index
                            .get(name)
                            .map(|&index| (Side::Right, index))
                    }),
            };
            let Some((side, index)) = resolved else {
                continue;
            };
            let data_type = match side {
                Side::Left => left.field_types[index].clone(),
                Side::Right => right.field_types[index].clone(),
            };
            match data_type {
                DataType::Utf8
                | DataType::LargeUtf8
                | DataType::Int64
                | DataType::Float32
                | DataType::Float64 => {}
                DataType::Decimal128(_, _) if supported_decimal128(&data_type) => {}
                ref other => {
                    return Err(EvaluationError::IncompatibleTypes {
                        reason: format!(
                            "joined column {name:?} declares {other}: projected columns \
                             accept Utf8, LargeUtf8, Int64, Float32, Float64, or supported Decimal128"
                        ),
                    });
                }
            }
            let source = match sources
                .iter()
                .position(|s| s.side == side && s.index == index)
            {
                Some(position) => position,
                None => {
                    sources.push(SourceColumn {
                        side,
                        index,
                        data_type: data_type.clone(),
                    });
                    sources.len() - 1
                }
            };
            name_to_index.insert(name.to_string(), columns.len());
            field_types.push(data_type.clone());
            fields.push(Field::new(name, data_type, true));
            columns.push(ProjectedColumn { source });
        }
        Ok(JoinedColumns {
            columns,
            sources,
            metadata: TableMetadata {
                name_to_index,
                field_types,
            },
            schema: Arc::new(Schema::new(fields)),
        })
    }

    /// The projected schema as engine metadata: `R.V` resolves like
    /// any other column name.
    pub(crate) fn metadata(&self) -> &TableMetadata {
        &self.metadata
    }

    /// The original source a projected column reads: `true` when it
    /// comes from the right table, plus its column index there.
    pub(crate) fn source_of(&self, index: usize) -> (bool, usize) {
        let source = &self.sources[self.columns[index].source];
        (source.side == Side::Right, source.index)
    }

    /// A typed zero-row batch of the projected schema, for preflight
    /// evaluation when a join produced no pairs.
    pub(crate) fn empty_batch(&self) -> RecordBatch {
        RecordBatch::new_empty(self.schema.clone())
    }

    /// Binds every right-side source column's typed views — one per
    /// right batch — once for a whole join, reserving their slots in
    /// the working budget for the join's lifetime. Left views stay
    /// per left batch inside [`JoinedColumns::gather`].
    pub(crate) fn bind_right<'a>(
        &self,
        right: &'a [RecordBatch],
        budget: &Budget,
    ) -> Result<RightViews<'a>, EvaluationError> {
        let right_sources = self
            .sources
            .iter()
            .filter(|source| source.side == Side::Right)
            .count();
        let bytes = checked_mul(self.sources.len(), std::mem::size_of::<Vec<ValueArray>>())?;
        let bytes = checked_add(
            bytes,
            checked_mul(
                checked_mul(right_sources, right.len())?,
                std::mem::size_of::<ValueArray>(),
            )?,
        )?;
        let permit = budget.reserve_working(bytes)?;
        let mut views = Vec::with_capacity(self.sources.len());
        for source in &self.sources {
            views.push(match source.side {
                Side::Left => Vec::new(),
                Side::Right => right
                    .iter()
                    .map(|batch| ValueArray::bind(batch.column(source.index).as_ref()))
                    .collect::<Result<Vec<_>, _>>()?,
            });
        }
        Ok(RightViews { views, permit })
    }

    /// Materializes the projected columns for `rows` — one output row
    /// per [`MatchedRow`] in order. Left fields read `left_batch` at
    /// `row.left.row_in_batch`; right fields read
    /// `right_views[origin.batch_ordinal]` at `origin.row_in_batch`,
    /// with `right: None` producing a null. Source nulls stay null and
    /// empty strings stay `""`. Names resolving to the same source
    /// column share one gathered array.
    ///
    /// One working-set reservation, taken before any builder
    /// allocates, covers every unique gathered column: its
    /// [`GATHER_COLUMN_OVERHEAD`], validity bitmap, offset buffer,
    /// and — for strings — the summed byte length of selected
    /// non-null cells.
    pub(crate) fn gather(
        &self,
        left_batch: &RecordBatch,
        right_views: &RightViews<'_>,
        rows: &[MatchedRow],
        budget: &Budget,
    ) -> Result<JoinedBatch, EvaluationError> {
        let count = rows.len();
        // Downcast each left source once per gather; right views were
        // bound for the whole join by `bind_right`.
        let mut prepared = Vec::with_capacity(self.sources.len());
        for (position, source) in self.sources.iter().enumerate() {
            prepared.push(match source.side {
                Side::Left => {
                    SourceViews::Left(ValueArray::bind(left_batch.column(source.index).as_ref())?)
                }
                Side::Right => SourceViews::Right(&right_views.views[position]),
            });
        }

        let bitmap = round64(checked_add(count, 7)? / 8)?;
        let mut payloads = Vec::with_capacity(self.sources.len());
        let mut reservation = 0usize;
        for (source, views) in self.sources.iter().zip(&prepared) {
            let mut payload = 0usize;
            if matches!(source.data_type, DataType::Utf8 | DataType::LargeUtf8) {
                for row in rows {
                    if let Some(ValueCell::Text(text)) = cell(views, row) {
                        payload = checked_add(payload, text.len())?;
                    }
                }
            }
            if source.data_type == DataType::Utf8 && payload > i32::MAX as usize {
                return Err(EvaluationError::CapacityExceeded {
                    resource: CapacityResource::WorkingSet,
                    needed: payload,
                    limit: i32::MAX as usize,
                });
            }
            let values = match source.data_type {
                DataType::Int64 | DataType::Float64 => round64(checked_mul(count, 8)?)?,
                DataType::Float32 => round64(checked_mul(count, 4)?)?,
                DataType::Decimal128(_, _) => round64(checked_mul(count, 16)?)?,
                DataType::Utf8 => checked_add(
                    round64(checked_mul(checked_add(count, 1)?, 4)?)?,
                    round64(payload)?,
                )?,
                DataType::LargeUtf8 => checked_add(
                    round64(checked_mul(checked_add(count, 1)?, 8)?)?,
                    round64(payload)?,
                )?,
                ref other => {
                    return Err(EvaluationError::Backend {
                        reason: format!("joined column declares unsupported type {other}"),
                    });
                }
            };
            let column_bytes = checked_add(checked_add(GATHER_COLUMN_OVERHEAD, bitmap)?, values)?;
            reservation = checked_add(reservation, column_bytes)?;
            payloads.push(payload);
        }
        let permit = budget.reserve_working(reservation)?;

        // Pass 2: build each unique source column once, then map the
        // projected fields onto the gathered arrays.
        let mut gathered = Vec::with_capacity(self.sources.len());
        for ((source, views), payload) in self.sources.iter().zip(&prepared).zip(payloads) {
            gathered.push(build_column(views, source, rows, count, payload)?);
        }
        let arrays: Vec<ArrayRef> = self
            .columns
            .iter()
            .map(|column| gathered[column.source].clone())
            .collect();
        let batch = RecordBatch::try_new_with_options(
            self.schema.clone(),
            arrays,
            &RecordBatchOptions::new().with_row_count(Some(count)),
        )
        .map_err(|error| EvaluationError::Backend {
            reason: format!("joined batch construction failed: {error}"),
        })?;
        Ok(JoinedBatch { batch, permit })
    }
}

/// Right-side source-column views bound once per join, holding their
/// working-set reservation for the join's lifetime.
pub(crate) struct RightViews<'a> {
    /// One entry per `JoinedColumns::sources` position: empty for left
    /// sources, one [`ValueArray`] per right batch for right sources.
    views: Vec<Vec<ValueArray<'a>>>,
    /// Declared last so `views` is freed before the reservation is
    /// released.
    #[allow(dead_code)]
    permit: WorkingPermit,
}

/// A gathered joined batch holding its working-set reservation.
pub(crate) struct JoinedBatch {
    batch: RecordBatch,
    /// Declared last so `batch` is freed before the reservation is
    /// released.
    #[allow(dead_code)]
    permit: WorkingPermit,
}

impl JoinedBatch {
    /// The projected record batch; one row per input [`MatchedRow`].
    pub(crate) fn batch(&self) -> &RecordBatch {
        &self.batch
    }
}

/// Builds a gathered span batch plus one projected `$id` `Int64`
/// column: `fill` appends `span.num_rows()` values into the builder,
/// and the result lands after the gathered columns in `span.rows`
/// order. Shared by the joined `dy` read and the joined grouped
/// count's `$id` projection. The reservation covers the builder, the
/// Int64 payload and validity bitmap, and the rebuilt batch's extra
/// field and column slot.
pub(crate) fn with_joined_int64(
    span: &RecordBatch,
    id: &str,
    budget: &Budget,
    fill: impl FnOnce(&mut Int64Builder) -> Result<(), EvaluationError>,
) -> Result<(RecordBatch, WorkingPermit), EvaluationError> {
    let capacity = || EvaluationError::CapacityExceeded {
        resource: CapacityResource::WorkingSet,
        needed: usize::MAX,
        limit: usize::MAX,
    };
    let rows = span.num_rows();
    let bytes = rows
        .checked_mul(size_of::<i64>())
        .and_then(|payload| payload.checked_add(rows / 8 + 1))
        .and_then(|payload| {
            payload.checked_add(size_of::<Int64Builder>() + size_of::<Int64Array>())
        })
        .and_then(|payload| {
            payload.checked_add(
                size_of::<FieldRef>()
                    + size_of::<Field>()
                    + id.len()
                    + size_of::<String>()
                    + size_of::<Schema>()
                    + size_of::<ArrayRef>()
                    + size_of::<RecordBatch>(),
            )
        })
        .and_then(|payload| {
            payload.checked_add(
                span.num_columns()
                    .checked_add(1)?
                    .checked_mul(size_of::<(FieldRef, ArrayRef)>())?,
            )
        })
        .ok_or_else(capacity)?;
    let permit = budget.reserve_working(bytes)?;
    let mut builder = Int64Builder::with_capacity(rows);
    fill(&mut builder)?;
    let mut fields: Vec<FieldRef> = Vec::with_capacity(span.num_columns() + 1);
    fields.extend(span.schema().fields().iter().cloned());
    fields.push(Arc::new(Field::new(id, DataType::Int64, true)));
    let mut arrays: Vec<ArrayRef> = Vec::with_capacity(span.num_columns() + 1);
    arrays.extend(span.columns().iter().cloned());
    arrays.push(Arc::new(builder.finish()));
    let batch = RecordBatch::try_new(Arc::new(Schema::new(fields)), arrays).map_err(|error| {
        EvaluationError::Backend {
            reason: format!("joined projection failed to assemble: {error}"),
        }
    })?;
    Ok((batch, permit))
}

/// One borrowed joined span handed to the per-span callback: the
/// gathered batch and the row pairs that produced it, in the same
/// order.
pub(crate) struct JoinedSpan<'a> {
    pub(crate) batch: &'a RecordBatch,
    pub(crate) rows: &'a [MatchedRow],
}

/// Streams the join one left batch at a time: `match_batch`, skip
/// empty results, `gather`, invoke `f`, then drop that span's
/// [`MatchedRows`] and [`JoinedBatch`] before the next left batch —
/// joined data is never all resident. Errors propagate immediately
/// and nothing partial is retained.
///
/// `E` is the caller's error type; `From<EvaluationError>` adapts the
/// join machinery's errors. A caller evaluating the span with
/// [`crate::check::engine::evaluate_table`] passes
/// `std::slice::from_ref(span.batch)` and `columns.metadata()`.
// Only the unit tests drive the plain-index wrapper today; the rule
// path goes through `for_each_pairs_span` for every pair source.
#[allow(dead_code)]
pub(crate) fn for_each_span<'a, E: From<EvaluationError>>(
    index: &'a RightIndex<'a>,
    keys: &BoundKeys,
    join: JoinType,
    columns: &JoinedColumns,
    left: &'a [RecordBatch],
    right: &'a [RecordBatch],
    budget: &Budget,
    f: impl FnMut(&JoinedSpan<'_>) -> Result<(), E>,
) -> Result<(), E> {
    for_each_pairs_span(
        columns,
        left,
        right,
        budget,
        |batch, ordinal, base| index.match_batch(keys, join, batch, ordinal, base, budget),
        f,
    )
}

/// The pair-source-agnostic spine of [`for_each_span`]: `pairs`
/// expands one left batch into its row pairs — the basic right index
/// or a derived matcher such as `RELREC` — and the gather/callback
/// sequencing is identical for every source.
///
/// The `'a` ties the left batches and the right data the pair source
/// borrows together, so a source that resolves borrowed keys can
/// reuse that lifetime across calls.
pub(crate) fn for_each_pairs_span<'a, E: From<EvaluationError>>(
    columns: &JoinedColumns,
    left: &'a [RecordBatch],
    right: &'a [RecordBatch],
    budget: &Budget,
    mut pairs: impl FnMut(&'a RecordBatch, usize, usize) -> Result<MatchedRows, EvaluationError>,
    mut f: impl FnMut(&JoinedSpan<'_>) -> Result<(), E>,
) -> Result<(), E> {
    // Right views bind once for the whole join; left views stay per
    // left batch inside `gather`.
    let right_views = columns.bind_right(right, budget).map_err(E::from)?;
    let mut global_base = 0usize;
    for (batch_ordinal, left_batch) in left.iter().enumerate() {
        let next_base = global_base
            .checked_add(left_batch.num_rows())
            .ok_or_else(|| E::from(capacity_overflow()))?;
        {
            let matched = pairs(left_batch, batch_ordinal, global_base).map_err(E::from)?;
            if !matched.rows().is_empty() {
                let joined = columns
                    .gather(left_batch, &right_views, matched.rows(), budget)
                    .map_err(E::from)?;
                f(&JoinedSpan {
                    batch: joined.batch(),
                    rows: matched.rows(),
                })?;
            }
            // `matched` and `joined` drop here, releasing the span's
            // working reservations before the next left batch.
        }
        global_base = next_base;
    }
    Ok(())
}

/// A typed downcast of one gathered source array.
enum ValueArray<'a> {
    Utf8(&'a StringArray),
    LargeUtf8(&'a LargeStringArray),
    Int64(&'a Int64Array),
    Float32(&'a Float32Array),
    Float64(&'a Float64Array),
    Decimal128(&'a Decimal128Array),
}

/// One gathered cell value; `None` covers Arrow nulls and unmatched
/// left-join rows alike.
#[derive(Clone, Copy)]
enum ValueCell<'a> {
    Text(&'a str),
    Int(i64),
    Float32(f32),
    Float(f64),
    Decimal(i128),
}

impl<'a> ValueArray<'a> {
    fn bind(array: &'a dyn Array) -> Result<ValueArray<'a>, EvaluationError> {
        macro_rules! typed {
            ($array_ty:ty, $variant:ident) => {
                array
                    .as_any()
                    .downcast_ref::<$array_ty>()
                    .map(ValueArray::$variant)
                    .ok_or_else(|| EvaluationError::Backend {
                        reason: "joined column has an unexpected array type".to_string(),
                    })
            };
        }
        match array.data_type() {
            DataType::Utf8 => typed!(StringArray, Utf8),
            DataType::LargeUtf8 => typed!(LargeStringArray, LargeUtf8),
            DataType::Int64 => typed!(Int64Array, Int64),
            DataType::Float32 => typed!(Float32Array, Float32),
            DataType::Float64 => typed!(Float64Array, Float64),
            DataType::Decimal128(_, _) if supported_decimal128(array.data_type()) => {
                typed!(Decimal128Array, Decimal128)
            }
            other => Err(EvaluationError::Backend {
                reason: format!("joined column declares unsupported array type {other}"),
            }),
        }
    }

    fn cell(&self, row: usize) -> Option<ValueCell<'a>> {
        match self {
            ValueArray::Utf8(array) => {
                (!array.is_null(row)).then(|| ValueCell::Text(array.value(row)))
            }
            ValueArray::LargeUtf8(array) => {
                (!array.is_null(row)).then(|| ValueCell::Text(array.value(row)))
            }
            ValueArray::Int64(array) => {
                (!array.is_null(row)).then(|| ValueCell::Int(array.value(row)))
            }
            ValueArray::Float32(array) => {
                (!array.is_null(row)).then(|| ValueCell::Float32(array.value(row)))
            }
            ValueArray::Float64(array) => {
                (!array.is_null(row)).then(|| ValueCell::Float(array.value(row)))
            }
            ValueArray::Decimal128(array) => {
                (!array.is_null(row)).then(|| ValueCell::Decimal(array.value(row)))
            }
        }
    }
}

/// The typed views one source column reads during a gather: the left
/// batch's array for left sources, or the per-right-batch views bound
/// once per join for right sources.
enum SourceViews<'v, 'a> {
    Left(ValueArray<'a>),
    Right(&'v [ValueArray<'a>]),
}

/// The cell one [`MatchedRow`] selects — the left batch's row for a
/// left source, `right[batch_ordinal]` for a right source, `None`
/// when the pair is unmatched or the source cell is null.
fn cell<'v>(views: &'v SourceViews<'v, '_>, row: &MatchedRow) -> Option<ValueCell<'v>> {
    match views {
        SourceViews::Left(array) => array.cell(row.left.row_in_batch),
        SourceViews::Right(arrays) => row
            .right
            .and_then(|origin| arrays[origin.batch_ordinal].cell(origin.row_in_batch)),
    }
}

/// Builds one gathered column: `count` rows, `payload` reserved
/// string bytes (zero for numeric columns).
fn build_column(
    views: &SourceViews<'_, '_>,
    source: &SourceColumn,
    rows: &[MatchedRow],
    count: usize,
    payload: usize,
) -> Result<ArrayRef, EvaluationError> {
    match source.data_type {
        DataType::Utf8 => {
            let mut builder = StringBuilder::with_capacity(count, payload);
            for row in rows {
                match cell(views, row) {
                    Some(ValueCell::Text(text)) => builder.append_value(text),
                    _ => builder.append_null(),
                }
            }
            Ok(Arc::new(builder.finish()))
        }
        DataType::LargeUtf8 => {
            let mut builder = LargeStringBuilder::with_capacity(count, payload);
            for row in rows {
                match cell(views, row) {
                    Some(ValueCell::Text(text)) => builder.append_value(text),
                    _ => builder.append_null(),
                }
            }
            Ok(Arc::new(builder.finish()))
        }
        DataType::Int64 => {
            let mut builder = Int64Builder::with_capacity(count);
            for row in rows {
                match cell(views, row) {
                    Some(ValueCell::Int(value)) => builder.append_value(value),
                    _ => builder.append_null(),
                }
            }
            Ok(Arc::new(builder.finish()))
        }
        DataType::Float32 => {
            let mut builder = Float32Builder::with_capacity(count);
            for row in rows {
                match cell(views, row) {
                    Some(ValueCell::Float32(value)) => builder.append_value(value),
                    _ => builder.append_null(),
                }
            }
            Ok(Arc::new(builder.finish()))
        }
        DataType::Float64 => {
            let mut builder = Float64Builder::with_capacity(count);
            for row in rows {
                match cell(views, row) {
                    Some(ValueCell::Float(value)) => builder.append_value(value),
                    _ => builder.append_null(),
                }
            }
            Ok(Arc::new(builder.finish()))
        }
        DataType::Decimal128(precision, scale) => {
            let mut values = Vec::with_capacity(count);
            for row in rows {
                values.push(match cell(views, row) {
                    Some(ValueCell::Decimal(value)) => Some(value),
                    _ => None,
                });
            }
            let array = Decimal128Array::from(values)
                .with_precision_and_scale(precision, scale)
                .map_err(|error| EvaluationError::Backend {
                    reason: error.to_string(),
                })?;
            Ok(Arc::new(array))
        }
        ref other => Err(EvaluationError::Backend {
            reason: format!("joined column declares unsupported type {other}"),
        }),
    }
}

/// Pulls one original-table row outcome back out of a
/// [`crate::check::table_checks::WholeTableOutcomes`] result, addressed by
/// the row's `RowOrigin` — the rebasing a matched check applies when
/// its row-wise leaves all resolved to the same source table. `None`
/// (an unmatched left-join pair) is `Skip`; a `Constant` outcome
/// answers for every row; a per-batch result indexes by
/// `(batch_ordinal, row_in_batch)` and a missing position is
/// [`EvaluationError::RowAlignment`]. The caller decides which side's
/// origin to pass; the outcomes and origin must come from the same
/// source table.
pub(crate) fn take_source_outcome(
    outcomes: &crate::check::table_checks::WholeTableOutcomes,
    origin: Option<RowOrigin>,
) -> Result<crate::core::outcome::RowOutcome, EvaluationError> {
    let Some(origin) = origin else {
        return Ok(crate::core::outcome::RowOutcome::Skip);
    };
    match outcomes {
        crate::check::table_checks::WholeTableOutcomes::Constant(outcome) => Ok(*outcome),
        _ => outcomes
            .batch(origin.batch_ordinal)
            .and_then(|batch| batch.get(origin.row_in_batch))
            .copied()
            .ok_or_else(|| EvaluationError::RowAlignment {
                reason: format!(
                    "source outcome has no row at batch {} row {}",
                    origin.batch_ordinal, origin.row_in_batch
                ),
            }),
    }
}

/// Rounds `n` up to a multiple of 64 bytes, the Arrow buffer
/// alignment used for the gather's reservation estimate.
fn round64(n: usize) -> Result<usize, EvaluationError> {
    Ok(n.checked_add(63).ok_or_else(capacity_overflow)? & !63)
}

/// Checked arithmetic for `gather` reservations: any overflow is a
/// working-set capacity overflow.
fn checked_add(a: usize, b: usize) -> Result<usize, EvaluationError> {
    a.checked_add(b).ok_or_else(capacity_overflow)
}

fn checked_mul(a: usize, b: usize) -> Result<usize, EvaluationError> {
    a.checked_mul(b).ok_or_else(capacity_overflow)
}

#[cfg(test)]
mod tests;
