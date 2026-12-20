//! Presence plan nodes: `exists`/`not_exists`/`empty`/`non_empty`
//! leaf semantics over named columns.
//!
//! Presence leaves differ from comparisons in two ways: a missing
//! column is a legitimate bind (constant outcome), and value-scanning
//! operators accept every Arrow type in the adopted set rather than a
//! comparison domain. The leaf produces typed [`RowOutcome`] values —
//! `Fail` where the operator's condition holds — for direct Boolean
//! composition.

use crate::core::decimal::supported_decimal128;
use crate::core::error::EvaluationError;
use crate::core::outcome::RowOutcome;
use arrow_array::{
    Array, BooleanArray, Decimal128Array, Float32Array, Float64Array, Int8Array, Int16Array,
    Int32Array, Int64Array, LargeListArray, LargeStringArray, ListArray, StringArray, UInt8Array,
    UInt16Array, UInt32Array, UInt64Array,
};
use arrow_schema::DataType;

/// The presence operation of a [`Presence`] leaf.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PresenceOperator {
    /// Fails where the named column is declared.
    Exists,
    /// Fails where the named column is absent.
    NotExists,
    /// Fails where the cell is null or empty text.
    Empty,
    /// Fails where the cell is non-empty.
    NonEmpty,
}

/// A presence leaf: `operator` applied to the named column.
#[derive(Debug)]
pub(crate) struct Presence {
    name: String,
    operator: PresenceOperator,
}

/// How a presence leaf binds after schema resolution.
#[derive(Debug, Clone, Copy)]
pub(crate) enum PresenceBinding {
    /// Every row gets this outcome; no column data is needed.
    Constant(RowOutcome),
    /// Scan the column at this physical index for empty cells.
    Scan(usize),
}

/// Declared types the value-scanning operators can classify.
fn is_scannable(data_type: &DataType) -> bool {
    match data_type {
        DataType::Utf8
        | DataType::LargeUtf8
        | DataType::Int8
        | DataType::Int16
        | DataType::Int32
        | DataType::Int64
        | DataType::UInt8
        | DataType::UInt16
        | DataType::UInt32
        | DataType::UInt64
        | DataType::Float32
        | DataType::Float64
        | DataType::Boolean
        | DataType::List(_)
        | DataType::LargeList(_) => true,
        DataType::Decimal128(_, _) => supported_decimal128(data_type),
        _ => false,
    }
}

impl Presence {
    pub(crate) fn new(name: String, operator: PresenceOperator) -> Self {
        Self { name, operator }
    }

    /// The declared column name the leaf tests.
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// The presence operation this leaf applies.
    pub(crate) fn operator(&self) -> PresenceOperator {
        self.operator
    }

    /// Binds the leaf against resolved table metadata. `index` is
    /// `None` when the column is absent — always legitimate for
    /// presence leaves, which never report `UnknownColumn`.
    ///
    /// `exists`/`not_exists` resolve to constants without reading the
    /// declared type. `empty`/`non_empty` validate the declared type
    /// here — before any scan and even for zero-row inputs — so an
    /// unsupported type fails deterministically.
    pub(crate) fn bind(
        &self,
        index: Option<usize>,
        field_types: &[DataType],
    ) -> Result<PresenceBinding, EvaluationError> {
        match (self.operator, index) {
            (PresenceOperator::Exists, index) => {
                Ok(PresenceBinding::Constant(if index.is_some() {
                    RowOutcome::Fail
                } else {
                    RowOutcome::Pass
                }))
            }
            (PresenceOperator::NotExists, index) => {
                Ok(PresenceBinding::Constant(if index.is_some() {
                    RowOutcome::Pass
                } else {
                    RowOutcome::Fail
                }))
            }
            (PresenceOperator::Empty | PresenceOperator::NonEmpty, None) => {
                Ok(PresenceBinding::Constant(RowOutcome::Skip))
            }
            (PresenceOperator::Empty | PresenceOperator::NonEmpty, Some(index)) => {
                let data_type = &field_types[index];
                if is_scannable(data_type) {
                    Ok(PresenceBinding::Scan(index))
                } else {
                    Err(EvaluationError::UnsupportedType {
                        data_type: data_type.clone(),
                    })
                }
            }
        }
    }

    /// Decodes one borrowed source array into typed per-row outcomes.
    /// Only called for [`PresenceBinding::Scan`] columns, whose
    /// declared type was validated during `bind`; the defensive
    /// fallback still rejects a mismatched array.
    ///
    /// `UInt64` values beyond `i64::MAX` are reported as incompatible
    /// with the column name attached — the adopted range rule. It is a
    /// data error that fires even when a Boolean sibling would skip the row.
    pub(crate) fn codes(&self, array: &dyn Array) -> Result<Vec<RowOutcome>, EvaluationError> {
        let name = self.name.as_str();
        let fails_on_empty = self.operator == PresenceOperator::Empty;
        macro_rules! scan {
            ($array_ty:ty, $is_empty:expr) => {{
                let typed = array.as_any().downcast_ref::<$array_ty>().ok_or_else(|| {
                    EvaluationError::Backend {
                        reason: format!("presence column {name:?} has an unexpected array type"),
                    }
                })?;
                let is_empty = $is_empty;
                collect_codes(typed.len(), |row| is_empty(typed, row), fails_on_empty)
            }};
            ($array_ty:ty) => {
                scan!($array_ty, |a: &$array_ty, r| Ok(a.is_null(r)))
            };
        }
        match array.data_type() {
            DataType::Utf8 => scan!(StringArray, |a: &StringArray, r| Ok(
                a.is_null(r) || a.value(r).is_empty()
            )),
            DataType::LargeUtf8 => scan!(LargeStringArray, |a: &LargeStringArray, r| Ok(a
                .is_null(r)
                || a.value(r).is_empty())),
            DataType::Int8 => scan!(Int8Array),
            DataType::Int16 => scan!(Int16Array),
            DataType::Int32 => scan!(Int32Array),
            DataType::Int64 => scan!(Int64Array),
            DataType::UInt8 => scan!(UInt8Array),
            DataType::UInt16 => scan!(UInt16Array),
            DataType::UInt32 => scan!(UInt32Array),
            DataType::UInt64 => scan!(UInt64Array, |a: &UInt64Array, r| {
                if a.is_null(r) {
                    Ok(true)
                } else if a.value(r) > i64::MAX as u64 {
                    Err(EvaluationError::IncompatibleTypes {
                        reason: format!(
                            "presence column {name:?} holds a UInt64 value beyond Int64::MAX"
                        ),
                    })
                } else {
                    Ok(false)
                }
            }),
            DataType::Float32 => scan!(Float32Array),
            DataType::Float64 => scan!(Float64Array),
            DataType::Decimal128(_, _) => scan!(Decimal128Array),
            DataType::Boolean => scan!(BooleanArray),
            DataType::List(_) => scan!(ListArray, |a: &ListArray, r| Ok(
                a.is_null(r) || a.value_length(r) == 0
            )),
            DataType::LargeList(_) => scan!(LargeListArray, |a: &LargeListArray, r| Ok(a
                .is_null(r)
                || a.value_length(r) == 0)),
            other => Err(EvaluationError::UnsupportedType {
                data_type: other.clone(),
            }),
        }
    }
}

/// Runs `is_empty` per row and maps the answer to a code: `empty`
/// fails on empty cells, `non_empty` fails on non-empty cells.
fn collect_codes(
    len: usize,
    mut is_empty: impl FnMut(usize) -> Result<bool, EvaluationError>,
    fails_on_empty: bool,
) -> Result<Vec<RowOutcome>, EvaluationError> {
    let mut outcomes = Vec::with_capacity(len);
    for row in 0..len {
        let empty = is_empty(row)?;
        outcomes.push(if empty == fails_on_empty {
            RowOutcome::Fail
        } else {
            RowOutcome::Pass
        });
    }
    Ok(outcomes)
}

#[cfg(test)]
#[path = "presence_tests.rs"]
mod tests;
