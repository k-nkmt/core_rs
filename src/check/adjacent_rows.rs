use crate::check::table_checks::decimal_key;
use crate::core::budget::{Budget, WorkingPermit};
use crate::core::decimal::{DecimalParts, cmp_decimal_parts, supported_decimal128};
use crate::core::error::{CapacityResource, EvaluationError};
use crate::core::outcome::RowOutcome;
use arrow_array::{
    Array, Decimal128Array, Float32Array, Float64Array, Int64Array, LargeStringArray, RecordBatch,
    StringArray,
};
use arrow_schema::DataType;
use std::cmp::Ordering;
use std::collections::HashMap;

#[derive(Debug, Clone)]
pub(crate) enum AdjacentRows<T> {
    NextCorrespondingRecord {
        name: T,
        value: T,
        within: T,
        ordering: T,
        negated: bool,
    },
    EmptyWithinExceptLastRow {
        name: T,
        value: T,
        ordering: Option<T>,
        negated: bool,
    },
}

impl AdjacentRows<String> {
    pub(crate) fn map_names(
        &mut self,
        expand: impl Fn(String) -> Result<String, String>,
    ) -> Result<(), String> {
        match self {
            AdjacentRows::NextCorrespondingRecord {
                name,
                value,
                within,
                ordering,
                ..
            } => {
                *name = expand(std::mem::take(name))?;
                *value = expand(std::mem::take(value))?;
                *within = expand(std::mem::take(within))?;
                *ordering = expand(std::mem::take(ordering))?;
            }
            AdjacentRows::EmptyWithinExceptLastRow {
                name,
                value,
                ordering,
                ..
            } => {
                *name = expand(std::mem::take(name))?;
                *value = expand(std::mem::take(value))?;
                if let Some(ordering) = ordering {
                    *ordering = expand(std::mem::take(ordering))?;
                }
            }
        }
        Ok(())
    }
}

impl<T: AsRef<str>> AdjacentRows<T> {
    pub(crate) fn column_names(&self) -> Vec<&str> {
        match self {
            AdjacentRows::NextCorrespondingRecord {
                name,
                value,
                within,
                ordering,
                ..
            } => vec![
                name.as_ref(),
                value.as_ref(),
                within.as_ref(),
                ordering.as_ref(),
            ],
            AdjacentRows::EmptyWithinExceptLastRow {
                name,
                value,
                ordering,
                ..
            } => {
                let mut names = vec![name.as_ref(), value.as_ref()];
                if let Some(ordering) = ordering {
                    names.push(ordering.as_ref());
                }
                names
            }
        }
    }

    pub(crate) fn bind(
        &self,
        name_to_index: &HashMap<String, usize>,
        field_types: &[DataType],
    ) -> Result<BoundAdjacentRows, EvaluationError> {
        match self {
            AdjacentRows::NextCorrespondingRecord {
                name,
                value,
                within,
                ordering,
                negated,
            } => {
                let (name_index, name_domain) =
                    bind_column(name_to_index, field_types, name.as_ref())?;
                let (value_index, value_domain) =
                    bind_column(name_to_index, field_types, value.as_ref())?;
                let (group, _) = bind_column(name_to_index, field_types, within.as_ref())?;
                let (ordering, _) = bind_column(name_to_index, field_types, ordering.as_ref())?;
                if name_domain != value_domain {
                    return Err(EvaluationError::IncompatibleTypes {
                        reason: format!(
                            "adjacent columns {:?} and {:?} declare different comparison domains",
                            name.as_ref(),
                            value.as_ref()
                        ),
                    });
                }
                Ok(BoundAdjacentRows {
                    name: name_index,
                    group,
                    ordering: Some(ordering),
                    next_value: Some(value_index),
                    negated: *negated,
                })
            }
            AdjacentRows::EmptyWithinExceptLastRow {
                name,
                value,
                ordering,
                negated,
            } => {
                let (name, _) = bind_column(name_to_index, field_types, name.as_ref())?;
                let (group, _) = bind_column(name_to_index, field_types, value.as_ref())?;
                let ordering = ordering
                    .as_ref()
                    .map(|ordering| {
                        bind_column(name_to_index, field_types, ordering.as_ref())
                            .map(|(index, _)| index)
                    })
                    .transpose()?;
                Ok(BoundAdjacentRows {
                    name,
                    group,
                    ordering,
                    next_value: None,
                    negated: *negated,
                })
            }
        }
    }
}

#[derive(Debug)]
pub(crate) struct BoundAdjacentRows {
    name: usize,
    group: usize,
    ordering: Option<usize>,
    next_value: Option<usize>,
    negated: bool,
}

impl BoundAdjacentRows {
    pub(crate) fn evaluate(
        &self,
        batches: &[RecordBatch],
        budget: &Budget,
    ) -> Result<AdjacentOutcomes, EvaluationError> {
        let mut rows = 0usize;
        for batch in batches {
            rows = rows
                .checked_add(batch.num_rows())
                .ok_or_else(capacity_overflow)?;
        }
        if rows == 0 {
            return Ok(AdjacentOutcomes {
                outcomes: Vec::new(),
                offsets: BatchOffsets::Empty(batches.len()),
                _permit: budget.reserve_working(0)?,
            });
        }
        let record_count = if self.ordering.is_some() { rows } else { 0 };
        let record_permit = budget.reserve_working(reserve_bytes::<Record>(record_count)?)?;
        let mut records = Vec::with_capacity(record_count);
        if let Some(ordering) = self.ordering {
            for batch in batches {
                if batch.num_rows() == 0 {
                    continue;
                }
                let name = column_reader(batch, self.name)?;
                let group = column_reader(batch, self.group)?;
                let ordering = column_reader(batch, ordering)?;
                let next_value = self
                    .next_value
                    .map(|index| column_reader(batch, index))
                    .transpose()?;
                for row in 0..batch.num_rows() {
                    records.push(Record {
                        group: group.cell(row),
                        ordering: ordering.cell(row),
                        name: name.cell(row),
                        operand: next_value.map_or(Cell::Null, |reader| reader.cell(row)),
                        position: records.len(),
                    });
                }
            }
            records.sort_unstable_by(|a, b| {
                a.group
                    .compare(&b.group)
                    .then_with(|| a.ordering.compare(&b.ordering))
                    .then_with(|| a.position.cmp(&b.position))
            });
        }
        let slot_count = batches.len().checked_add(1).ok_or_else(capacity_overflow)?;
        let retained = reserve_bytes::<RowOutcome>(rows)?
            .checked_add(reserve_bytes::<usize>(slot_count)?)
            .ok_or_else(capacity_overflow)?;
        let outcome_permit = budget.reserve_working(retained)?;
        let mut offsets = Vec::with_capacity(slot_count);
        offsets.push(0);
        let mut running = 0usize;
        for batch in batches {
            running += batch.num_rows();
            offsets.push(running);
        }
        let mut outcomes = vec![RowOutcome::Pass; rows];
        if self.ordering.is_none() {
            self.mark_in_input_order(batches, budget, &mut outcomes)?;
        }
        for pair in records.windows(2) {
            let (current, next) = (&pair[0], &pair[1]);
            if current.group != next.group {
                continue;
            }
            let failed = if self.next_value.is_some() {
                corresponds(&current.name, &next.operand) != self.negated
            } else {
                missing(&current.name) != self.negated
            };
            if failed {
                outcomes[current.position] = RowOutcome::Fail;
            }
        }
        drop(records);
        drop(record_permit);
        Ok(AdjacentOutcomes {
            outcomes,
            offsets: BatchOffsets::NonEmpty(offsets),
            _permit: outcome_permit,
        })
    }

    fn mark_in_input_order(
        &self,
        batches: &[RecordBatch],
        budget: &Budget,
        outcomes: &mut [RowOutcome],
    ) -> Result<(), EvaluationError> {
        // Allow for spare hash buckets and the temporary overlap during growth.
        const GROUP_BYTES: usize = 4 * (std::mem::size_of::<(Cell<'_>, Option<usize>)>() + 1) + 16;
        let mut permit = budget.reserve_working(0)?;
        let mut pending: HashMap<Cell<'_>, Option<usize>> = HashMap::new();
        let mut position = 0;
        for batch in batches {
            if batch.num_rows() == 0 {
                continue;
            }
            let name = column_reader(batch, self.name)?;
            let group = column_reader(batch, self.group)?;
            for row in 0..batch.num_rows() {
                let key = group.cell(row);
                let empty = (missing(&name.cell(row)) != self.negated).then_some(position);
                if let Some(previous) = pending.get_mut(&key) {
                    if let Some(previous) = std::mem::replace(previous, empty) {
                        outcomes[previous] = RowOutcome::Fail;
                    }
                } else if empty.is_some() {
                    permit.grow(GROUP_BYTES)?;
                    pending.try_reserve(1).map_err(|_| capacity_overflow())?;
                    pending.insert(key, empty);
                }
                position += 1;
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
enum BatchOffsets {
    Empty(usize),
    NonEmpty(Vec<usize>),
}

#[derive(Debug)]
pub(crate) struct AdjacentOutcomes {
    outcomes: Vec<RowOutcome>,
    offsets: BatchOffsets,
    _permit: WorkingPermit,
}

impl AdjacentOutcomes {
    pub(crate) fn batch(&self, ordinal: usize) -> Option<&[RowOutcome]> {
        match &self.offsets {
            BatchOffsets::Empty(batches) => (ordinal < *batches).then_some(&[][..]),
            BatchOffsets::NonEmpty(offsets) => {
                let start = *offsets.get(ordinal)?;
                let end = *offsets.get(ordinal + 1)?;
                Some(&self.outcomes[start..end])
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Domain {
    Text,
    Int,
    Float,
    Decimal,
}

fn bind_column(
    name_to_index: &HashMap<String, usize>,
    field_types: &[DataType],
    name: &str,
) -> Result<(usize, Domain), EvaluationError> {
    let index = *name_to_index
        .get(name)
        .ok_or_else(|| EvaluationError::UnknownColumn {
            name: name.to_string(),
        })?;
    let domain = match &field_types[index] {
        DataType::Utf8 | DataType::LargeUtf8 => Domain::Text,
        DataType::Int64 => Domain::Int,
        DataType::Float32 | DataType::Float64 => Domain::Float,
        DataType::Decimal128(_, _) if supported_decimal128(&field_types[index]) => Domain::Decimal,
        other => {
            return Err(EvaluationError::UnsupportedType {
                data_type: other.clone(),
            });
        }
    };
    Ok((index, domain))
}

#[derive(Debug, Clone, Copy)]
enum ColumnReader<'a> {
    Utf8(&'a StringArray),
    LargeUtf8(&'a LargeStringArray),
    Int64(&'a Int64Array),
    Float32(&'a Float32Array),
    Float64(&'a Float64Array),
    Decimal128(&'a Decimal128Array, i8),
}

impl<'a> ColumnReader<'a> {
    fn cell(&self, row: usize) -> Cell<'a> {
        match *self {
            ColumnReader::Utf8(array) => {
                if array.is_null(row) {
                    Cell::Null
                } else {
                    Cell::Text(array.value(row))
                }
            }
            ColumnReader::LargeUtf8(array) => {
                if array.is_null(row) {
                    Cell::Null
                } else {
                    Cell::Text(array.value(row))
                }
            }
            ColumnReader::Int64(array) => {
                if array.is_null(row) {
                    Cell::Null
                } else {
                    Cell::Int(array.value(row))
                }
            }
            ColumnReader::Float32(array) => {
                if array.is_null(row) {
                    Cell::Null
                } else {
                    let value = f64::from(array.value(row));
                    if value.is_nan() {
                        Cell::Null
                    } else {
                        Cell::Float(if value == 0.0 { 0 } else { value.to_bits() })
                    }
                }
            }
            ColumnReader::Float64(array) => {
                if array.is_null(row) {
                    Cell::Null
                } else {
                    let value = array.value(row);
                    if value.is_nan() {
                        Cell::Null
                    } else {
                        Cell::Float(if value == 0.0 { 0 } else { value.to_bits() })
                    }
                }
            }
            ColumnReader::Decimal128(array, scale) => {
                if array.is_null(row) {
                    Cell::Null
                } else {
                    let (coefficient, scale) = decimal_key(array.value(row), scale);
                    Cell::Decimal(coefficient, scale)
                }
            }
        }
    }
}

fn column_reader(batch: &RecordBatch, index: usize) -> Result<ColumnReader<'_>, EvaluationError> {
    let column = batch
        .columns()
        .get(index)
        .ok_or_else(|| EvaluationError::RowAlignment {
            reason: format!("adjacent-row column {index} exceeds the batch field list"),
        })?;
    let reader = match column.data_type() {
        DataType::Utf8 => column
            .as_any()
            .downcast_ref::<StringArray>()
            .map(ColumnReader::Utf8),
        DataType::LargeUtf8 => column
            .as_any()
            .downcast_ref::<LargeStringArray>()
            .map(ColumnReader::LargeUtf8),
        DataType::Int64 => column
            .as_any()
            .downcast_ref::<Int64Array>()
            .map(ColumnReader::Int64),
        DataType::Float32 => column
            .as_any()
            .downcast_ref::<Float32Array>()
            .map(ColumnReader::Float32),
        DataType::Float64 => column
            .as_any()
            .downcast_ref::<Float64Array>()
            .map(ColumnReader::Float64),
        DataType::Decimal128(_, scale) if supported_decimal128(column.data_type()) => column
            .as_any()
            .downcast_ref::<Decimal128Array>()
            .map(|array| ColumnReader::Decimal128(array, *scale)),
        other => {
            return Err(EvaluationError::UnsupportedType {
                data_type: other.clone(),
            });
        }
    };
    reader.ok_or_else(|| EvaluationError::Backend {
        reason: "adjacent-row column has an unexpected array type".to_string(),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Cell<'a> {
    Null,
    Text(&'a str),
    Int(i64),
    Float(u64),
    Decimal(i128, i8),
}

impl Cell<'_> {
    fn rank(&self) -> u8 {
        match self {
            Cell::Text(_) => 0,
            Cell::Int(_) => 1,
            Cell::Float(_) => 2,
            Cell::Decimal(..) => 3,
            Cell::Null => 4,
        }
    }

    fn compare(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Cell::Null, Cell::Null) => Ordering::Equal,
            (Cell::Text(a), Cell::Text(b)) => a.cmp(b),
            (Cell::Int(a), Cell::Int(b)) => a.cmp(b),
            (Cell::Float(a), Cell::Float(b)) => f64::from_bits(*a)
                .partial_cmp(&f64::from_bits(*b))
                .expect("float cells never hold NaN"),
            (Cell::Decimal(a, sa), Cell::Decimal(b, sb)) => cmp_decimal_parts(
                &DecimalParts::decimal128(*a, *sa),
                &DecimalParts::decimal128(*b, *sb),
            ),
            _ => self.rank().cmp(&other.rank()),
        }
    }
}

#[derive(Debug)]
struct Record<'a> {
    group: Cell<'a>,
    ordering: Cell<'a>,
    name: Cell<'a>,
    operand: Cell<'a>,
    position: usize,
}

fn corresponds(current: &Cell, next: &Cell) -> bool {
    if matches!(current, Cell::Null) || matches!(next, Cell::Null) {
        return false;
    }
    current == next
}

fn missing(cell: &Cell) -> bool {
    matches!(cell, Cell::Null | Cell::Text(""))
}

fn reserve_bytes<T>(rows: usize) -> Result<usize, EvaluationError> {
    let bytes = rows
        .checked_mul(std::mem::size_of::<T>())
        .ok_or_else(capacity_overflow)?;
    if bytes > isize::MAX as usize {
        return Err(EvaluationError::CapacityExceeded {
            resource: CapacityResource::WorkingSet,
            needed: bytes,
            limit: isize::MAX as usize,
        });
    }
    Ok(bytes)
}

fn capacity_overflow() -> EvaluationError {
    EvaluationError::CapacityExceeded {
        resource: CapacityResource::WorkingSet,
        needed: usize::MAX,
        limit: usize::MAX,
    }
}

#[cfg(test)]
#[path = "adjacent_rows_tests.rs"]
mod tests;
