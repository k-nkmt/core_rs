use crate::core::budget::{Budget, WorkingPermit};
use crate::core::decimal::supported_decimal128;
use crate::core::error::{CapacityResource, EvaluationError};
use crate::core::outcome::RowOutcome;
use arrow_array::{
    Array, Decimal128Array, Float32Array, Float64Array, Int64Array, LargeStringArray, RecordBatch,
    StringArray,
};
use arrow_schema::DataType;
use std::collections::HashMap;
use std::mem::size_of;

fn capacity_overflow() -> EvaluationError {
    EvaluationError::CapacityExceeded {
        resource: CapacityResource::WorkingSet,
        needed: usize::MAX,
        limit: usize::MAX,
    }
}

#[derive(Debug, Clone)]
pub(crate) enum EnumeratedPredicate {
    Inconsistent,
    NotIn(String),
}

impl EnumeratedPredicate {
    fn accepts(&self, data_type: &DataType) -> bool {
        match self {
            Self::Inconsistent => {
                matches!(
                    data_type,
                    DataType::Utf8
                        | DataType::LargeUtf8
                        | DataType::Int64
                        | DataType::Float64
                        | DataType::Float32
                ) || matches!(data_type, DataType::Decimal128(_, _) if supported_decimal128(data_type))
            }
            Self::NotIn(_) => matches!(data_type, DataType::Utf8 | DataType::LargeUtf8),
        }
    }
}

#[derive(Debug)]
pub(crate) struct EnumeratedCheck {
    name: String,
    predicate: EnumeratedPredicate,
}

#[derive(Debug)]
pub(crate) struct BoundEnumerated<'a> {
    predicate: &'a EnumeratedPredicate,
    columns: Vec<usize>,
    _permit: WorkingPermit,
}

#[derive(Debug)]
pub(crate) enum EnumeratedBinding<'a> {
    Constant(RowOutcome),
    Scan(BoundEnumerated<'a>),
}

impl EnumeratedCheck {
    pub(crate) fn new(name: String, predicate: EnumeratedPredicate) -> Self {
        Self { name, predicate }
    }

    /// The series base name the leaf selects columns from.
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// The predicate the enumerated columns are tested with.
    pub(crate) fn predicate(&self) -> &EnumeratedPredicate {
        &self.predicate
    }

    /// The same check over a renamed series base — `--` expansion
    /// clones the leaf once per domain.
    pub(crate) fn with_name(&self, name: String) -> Self {
        Self {
            name,
            predicate: self.predicate.clone(),
        }
    }

    /// The ASCII-numeric suffix of a series member (empty for the base).
    pub(crate) fn suffix<'a>(base: &str, column: &'a str) -> Option<&'a str> {
        if !column.get(..base.len())?.eq_ignore_ascii_case(base) {
            return None;
        }
        let suffix = column.get(base.len()..)?;
        suffix
            .bytes()
            .all(|byte| byte.is_ascii_digit())
            .then_some(suffix)
    }

    fn sort_key(suffix: &str) -> (bool, usize, &str, &str) {
        let trimmed = suffix.trim_start_matches('0');
        (!suffix.is_empty(), trimmed.len(), trimmed, suffix)
    }

    pub(crate) fn bind(
        &self,
        name_to_index: &HashMap<String, usize>,
        field_types: &[DataType],
        budget: &Budget,
    ) -> Result<EnumeratedBinding<'_>, EvaluationError> {
        let count = name_to_index
            .iter()
            .filter(|(name, _)| Self::suffix(&self.name, name).is_some())
            .count();
        if count == 0 {
            let outcome = match self.predicate {
                EnumeratedPredicate::Inconsistent => RowOutcome::Pass,
                EnumeratedPredicate::NotIn(_) => RowOutcome::Fail,
            };
            return Ok(EnumeratedBinding::Constant(outcome));
        }
        let candidate_bytes = size_of::<Vec<(usize, &str)>>()
            .checked_add(
                count
                    .checked_mul(size_of::<(usize, &str)>())
                    .ok_or_else(capacity_overflow)?,
            )
            .ok_or_else(capacity_overflow)?;
        let _temporary = budget.reserve_working(candidate_bytes)?;
        let mut candidates: Vec<(usize, &str)> = Vec::with_capacity(count);
        candidates.extend(
            name_to_index
                .iter()
                .filter(|(name, _)| Self::suffix(&self.name, name).is_some())
                .map(|(name, index)| (*index, name.as_str())),
        );
        let base = self.name.len();
        candidates.sort_unstable_by(|a, b| {
            Self::sort_key(&a.1[base..]).cmp(&Self::sort_key(&b.1[base..]))
        });

        for pair in candidates.windows(2) {
            if pair[0].1[base..] == pair[1].1[base..] {
                return Err(EvaluationError::IncompatibleTypes {
                    reason: format!(
                        "enumerated column family {:?} is ambiguous: {:?} and {:?} \
                         differ only by case",
                        self.name, pair[0].1, pair[1].1
                    ),
                });
            }
        }

        for (index, name) in &candidates {
            let data_type = &field_types[*index];
            if !self.predicate.accepts(data_type) {
                return Err(EvaluationError::IncompatibleTypes {
                    reason: format!(
                        "enumerated column {name:?} declares unsupported type {data_type}"
                    ),
                });
            }
        }

        let constant = match &self.predicate {
            EnumeratedPredicate::Inconsistent if count == 1 => Some(RowOutcome::Pass),
            EnumeratedPredicate::NotIn(literal) if literal.is_empty() => Some(RowOutcome::Fail),
            _ => None,
        };
        if let Some(outcome) = constant {
            return Ok(EnumeratedBinding::Constant(outcome));
        }

        let index_bytes = size_of::<Vec<usize>>()
            .checked_add(
                count
                    .checked_mul(size_of::<usize>())
                    .ok_or_else(capacity_overflow)?,
            )
            .ok_or_else(capacity_overflow)?;
        let permit = budget.reserve_working(index_bytes)?;
        let columns: Vec<usize> = candidates.iter().map(|(index, _)| *index).collect();
        Ok(EnumeratedBinding::Scan(BoundEnumerated {
            predicate: &self.predicate,
            columns,
            _permit: permit,
        }))
    }
}

enum Cell<'a> {
    Utf8(&'a StringArray),
    LargeUtf8(&'a LargeStringArray),
    Int64(&'a Int64Array),
    Float32(&'a Float32Array),
    Float64(&'a Float64Array),
    Decimal128(&'a Decimal128Array),
}

impl<'a> Cell<'a> {
    fn new(array: &'a dyn Array, name: &str) -> Result<Self, EvaluationError> {
        let typed = match array.data_type() {
            DataType::Utf8 => array.as_any().downcast_ref::<StringArray>().map(Self::Utf8),
            DataType::LargeUtf8 => array
                .as_any()
                .downcast_ref::<LargeStringArray>()
                .map(Self::LargeUtf8),
            DataType::Int64 => array.as_any().downcast_ref::<Int64Array>().map(Self::Int64),
            DataType::Float32 => array
                .as_any()
                .downcast_ref::<Float32Array>()
                .map(Self::Float32),
            DataType::Float64 => array
                .as_any()
                .downcast_ref::<Float64Array>()
                .map(Self::Float64),
            DataType::Decimal128(_, _) if supported_decimal128(array.data_type()) => array
                .as_any()
                .downcast_ref::<Decimal128Array>()
                .map(Self::Decimal128),
            _ => None,
        };
        typed.ok_or_else(|| EvaluationError::Backend {
            reason: format!("enumerated column {name:?} has an unexpected array type"),
        })
    }

    fn populated(&self, row: usize) -> bool {
        match self {
            Self::Utf8(array) => !array.is_null(row) && !array.value(row).is_empty(),
            Self::LargeUtf8(array) => !array.is_null(row) && !array.value(row).is_empty(),
            Self::Int64(array) => !array.is_null(row),
            Self::Float32(array) => !array.is_null(row) && !array.value(row).is_nan(),
            Self::Float64(array) => !array.is_null(row) && !array.value(row).is_nan(),
            Self::Decimal128(array) => !array.is_null(row),
        }
    }

    fn matches(&self, row: usize, literal: &str) -> Result<bool, EvaluationError> {
        match self {
            Self::Utf8(array) => Ok(!array.is_null(row) && array.value(row) == literal),
            Self::LargeUtf8(array) => Ok(!array.is_null(row) && array.value(row) == literal),
            _ => Err(EvaluationError::Backend {
                reason: "enumerated membership scan saw a non-string column".to_string(),
            }),
        }
    }
}

impl<'a> BoundEnumerated<'a> {
    pub(crate) fn codes(
        &self,
        batch: &RecordBatch,
        budget: &Budget,
    ) -> Result<Vec<RowOutcome>, EvaluationError> {
        let accessor_bytes = size_of::<Vec<Cell>>()
            .checked_add(
                self.columns
                    .len()
                    .checked_mul(size_of::<Cell>())
                    .ok_or_else(capacity_overflow)?,
            )
            .ok_or_else(capacity_overflow)?;
        let _accessors = budget.reserve_working(accessor_bytes)?;

        let fields = batch.schema();
        let mut cells: Vec<Cell<'_>> = Vec::with_capacity(self.columns.len());
        for &index in &self.columns {
            cells.push(Cell::new(
                batch.column(index).as_ref(),
                fields.field(index).name(),
            )?);
        }

        let rows = batch.num_rows();
        let mut codes = Vec::with_capacity(rows);
        for row in 0..rows {
            let fail = match self.predicate {
                EnumeratedPredicate::Inconsistent => cells
                    .windows(2)
                    .any(|pair| pair[1].populated(row) && !pair[0].populated(row)),
                EnumeratedPredicate::NotIn(literal) => {
                    let mut found = false;
                    for cell in &cells {
                        if cell.matches(row, literal)? {
                            found = true;
                            break;
                        }
                    }
                    !found
                }
            };
            codes.push(if fail {
                RowOutcome::Fail
            } else {
                RowOutcome::Pass
            });
        }
        Ok(codes)
    }
}
