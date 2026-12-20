//! Comparison plan nodes: operators, operand type rules, and direct
//! evaluation to typed row outcomes.
//!
//! A [`Comparison`] owns the operator-specific rules — which Arrow
//! types form a comparison domain and how absent values participate in
//! `equal_to`/`not_equal_to`. The engine resolves names, types, and row
//! counts generically and borrows the operand arrays for the direct scan.

use crate::check::plan::{Column, Operand};
use crate::core::budget::Budget;
use crate::core::decimal::{
    DecimalParts, cmp_decimal_parts, format_decimal128, supported_decimal128,
};
use crate::core::error::EvaluationError;
use crate::core::outcome::RowOutcome;
use crate::operations::string_column;
use arrow_array::{Array, BooleanArray, Decimal128Array, Float32Array, Float64Array, Int64Array};
use arrow_schema::DataType;
use std::borrow::Cow;
use std::cmp::Ordering;
use std::fmt::Write as _;

/// The comparison operation of a [`Comparison`] node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Operator {
    EqualTo,
    NotEqualTo,
    LessThan,
    LessThanOrEqualTo,
    GreaterThan,
    GreaterThanOrEqualTo,
}

impl Operator {
    /// Whether the operator is one of the numeric ordering relations.
    pub(crate) fn is_ordering(self) -> bool {
        matches!(
            self,
            Operator::LessThan
                | Operator::LessThanOrEqualTo
                | Operator::GreaterThan
                | Operator::GreaterThanOrEqualTo
        )
    }
}

/// The `type_insensitive` conversion an `equal_to`/`not_equal_to`
/// comparison applies before comparing — the YAML `true` (compare
/// both sides as text) and `numeric` (compare through the safe
/// numeric cast) forms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EqualityConversion {
    /// Both operands compare as text: numeric cells use Rust's
    /// shortest decimal display (`1` stays `"1"`, `0.5` becomes
    /// `"0.5"`); comparison is byte-exact with no trimming.
    Text,
    /// Both operands parse through the pinned numeric grammar;
    /// unconvertible cells compare as equal only to each other.
    Numeric,
}

/// A comparison plan node: `left` compared against `right` per row.
#[derive(Debug)]
pub(crate) struct Comparison {
    left: Column,
    right: Operand,
    operator: Operator,
    conversion: Option<EqualityConversion>,
}

/// Comparison domains supported by the engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Domain {
    /// `Utf8` and `LargeUtf8` share one case-sensitive string domain.
    Text,
    /// `Boolean`; equality only, with null as the absent value.
    Boolean,
    /// Both operands convert to one representation at scan time —
    /// text or safe-numeric — instead of lowering to an expression.
    Converted,
    /// Numeric text and mixed text/native ordering operands compare
    /// exactly at scan time without rounding either side through binary64.
    MixedNumeric,
    /// Native `Int64`/`Float32`/`Float64`/supported `Decimal128`
    /// operands compare exactly in one shared domain, with NaN treated
    /// as absent.
    NativeNumeric,
}

/// Whether `data_type` is one of the native numeric input types. An
/// invalid Decimal128 precision/scale is a type incompatibility rather
/// than an unsupported Arrow family.
fn native_numeric(data_type: &DataType) -> Result<bool, EvaluationError> {
    match data_type {
        DataType::Int64 | DataType::Float32 | DataType::Float64 => Ok(true),
        DataType::Decimal128(_, _) if supported_decimal128(data_type) => Ok(true),
        DataType::Decimal128(_, _) => Err(EvaluationError::IncompatibleTypes {
            reason: format!("unsupported Decimal128 precision or scale: {data_type}"),
        }),
        _ => Ok(false),
    }
}

/// The `type_insensitive` type gate: both sides need a convertible
/// declared type — text, the native numerics, or a supported
/// Decimal128 — because conversion lifts every accepted logical
/// family into one representation at scan time.
pub(crate) fn validate_convertible_types(
    left: &DataType,
    right: &DataType,
) -> Result<(), EvaluationError> {
    for data_type in [left, right] {
        let convertible = matches!(
            data_type,
            DataType::Utf8
                | DataType::LargeUtf8
                | DataType::Int64
                | DataType::Float32
                | DataType::Float64
        ) || (decimal_type(data_type) && supported_decimal128(data_type));
        if !convertible {
            if decimal_type(data_type) {
                return Err(EvaluationError::IncompatibleTypes {
                    reason: format!("unsupported Decimal128 precision or scale: {data_type}"),
                });
            }
            return Err(EvaluationError::UnsupportedType {
                data_type: data_type.clone(),
            });
        }
    }
    Ok(())
}

fn decimal_type(data_type: &DataType) -> bool {
    matches!(data_type, DataType::Decimal128(_, _))
}

fn binary_float_type(data_type: &DataType) -> bool {
    matches!(data_type, DataType::Float32 | DataType::Float64)
}

fn validate_native_numeric_pair(left: &DataType, right: &DataType) -> Result<(), EvaluationError> {
    if (decimal_type(left) && binary_float_type(right))
        || (binary_float_type(left) && decimal_type(right))
    {
        return Err(EvaluationError::IncompatibleTypes {
            reason: format!(
                "Decimal128 and binary floating-point operands do not compare directly: {left} vs {right}"
            ),
        });
    }
    Ok(())
}

/// Maps a declared Arrow type to its comparison domain.
fn domain_of(data_type: &DataType) -> Result<Domain, EvaluationError> {
    match data_type {
        DataType::Utf8 | DataType::LargeUtf8 => Ok(Domain::Text),
        DataType::Int64 | DataType::Float32 | DataType::Float64 => Ok(Domain::NativeNumeric),
        DataType::Decimal128(_, _) if supported_decimal128(data_type) => Ok(Domain::NativeNumeric),
        DataType::Boolean => Ok(Domain::Boolean),
        other => Err(EvaluationError::UnsupportedType {
            data_type: other.clone(),
        }),
    }
}

/// Validates that two operand declared types share one comparison
/// domain and returns it.
fn shared_domain(left: &DataType, right: &DataType) -> Result<Domain, EvaluationError> {
    let left_domain = domain_of(left)?;
    let right_domain = domain_of(right)?;
    if left_domain != right_domain {
        return Err(EvaluationError::IncompatibleTypes {
            reason: format!("operands have different comparison domains: {left} vs {right}"),
        });
    }
    Ok(left_domain)
}

impl Comparison {
    pub(crate) fn new(operator: Operator, left: Column, right: Operand) -> Self {
        Self {
            left,
            right,
            operator,
            conversion: None,
        }
    }

    /// Returns a copy carrying `conversion` — the adopted shape only
    /// exists on `equal_to`/`not_equal_to`; constructors enforce it.
    pub(crate) fn with_conversion(mut self, conversion: Option<EqualityConversion>) -> Self {
        self.conversion = conversion;
        self
    }

    /// The `type_insensitive` conversion this comparison applies, or
    /// `None` for an ordinary comparison.
    pub(crate) fn conversion(&self) -> Option<EqualityConversion> {
        self.conversion
    }

    pub(crate) fn left(&self) -> &Column {
        &self.left
    }

    pub(crate) fn right(&self) -> &Operand {
        &self.right
    }

    pub(crate) fn operator(&self) -> Operator {
        self.operator
    }

    /// Validates that the operand declared types are compatible with
    /// this operator and returns their shared domain. Runs during
    /// preflight — before any expression is compiled — so the same
    /// check applies to zero-row inputs.
    pub(crate) fn validate_operand_types(
        &self,
        left: &DataType,
        right: &DataType,
    ) -> Result<Domain, EvaluationError> {
        match self.operator {
            // Native numerics share one exact equality domain; text and
            // Boolean keep their own domains. An explicit conversion
            // instead lifts every accepted logical family into one
            // representation, so each side only needs a convertible
            // declared type.
            Operator::EqualTo | Operator::NotEqualTo => {
                if self.conversion.is_some() {
                    validate_convertible_types(left, right)?;
                    return Ok(Domain::Converted);
                }
                if native_numeric(left)? && native_numeric(right)? {
                    validate_native_numeric_pair(left, right)?;
                    return Ok(Domain::NativeNumeric);
                }
                shared_domain(left, right)
            }
            Operator::LessThan
            | Operator::LessThanOrEqualTo
            | Operator::GreaterThan
            | Operator::GreaterThanOrEqualTo => {
                if self.conversion.is_some() {
                    validate_convertible_types(left, right)?;
                    return Ok(Domain::Converted);
                }
                self.validate_ordering_types(left, right)
            }
        }
    }

    /// Ordering operators compare numeric text as a decimal number as
    /// well as native numeric cells. Native numeric operand pairs keep
    /// their direct exact domain; every other accepted pair —
    /// including mixed native numerics and any pair involving
    /// `Utf8`/`LargeUtf8` — scans through exact mixed numeric ordering.
    /// Other declared types are `UnsupportedType`. Runs during preflight,
    /// so the checks apply to zero-row inputs.
    fn validate_ordering_types(
        &self,
        left: &DataType,
        right: &DataType,
    ) -> Result<Domain, EvaluationError> {
        if native_numeric(left)? && native_numeric(right)? {
            validate_native_numeric_pair(left, right)?;
            return Ok(Domain::NativeNumeric);
        }
        let orderable = |data_type: &DataType| {
            matches!(
                data_type,
                DataType::Int64
                    | DataType::Float32
                    | DataType::Float64
                    | DataType::Utf8
                    | DataType::LargeUtf8
                    | DataType::Decimal128(_, _)
            )
        };
        for data_type in [left, right] {
            if !orderable(data_type) {
                return Err(EvaluationError::UnsupportedType {
                    data_type: data_type.clone(),
                });
            }
            if decimal_type(data_type) && !supported_decimal128(data_type) {
                return Err(EvaluationError::IncompatibleTypes {
                    reason: format!("unsupported Decimal128 precision or scale: {data_type}"),
                });
            }
        }
        if (decimal_type(left) && binary_float_type(right))
            || (binary_float_type(left) && decimal_type(right))
        {
            return Err(EvaluationError::IncompatibleTypes {
                reason: format!(
                    "Decimal128 and binary floating-point operands do not compare directly: {left} vs {right}"
                ),
            });
        }
        Ok(Domain::MixedNumeric)
    }

    /// Evaluates one span in the validated comparison domain. Each side
    /// reads through its own offset; `right_scalar` pins the right operand
    /// to row 0 of its one-element literal array. A satisfied comparison
    /// condition produces [`RowOutcome::Fail`]; undecided null/`NaN`/empty
    /// cases follow the operator's absence rules.
    pub(crate) fn evaluate_span(
        &self,
        domain: Domain,
        left: &dyn Array,
        left_offset: usize,
        right: &dyn Array,
        right_offset: usize,
        right_scalar: bool,
        rows: usize,
        budget: &Budget,
    ) -> Result<Vec<RowOutcome>, EvaluationError> {
        match domain {
            Domain::Text => {
                self.text_outcomes(left, left_offset, right, right_offset, right_scalar, rows)
            }
            Domain::Boolean => {
                self.boolean_outcomes(left, left_offset, right, right_offset, right_scalar, rows)
            }
            Domain::Converted => self.converted_outcomes(
                left,
                left_offset,
                right,
                right_offset,
                right_scalar,
                rows,
                budget,
            ),
            Domain::MixedNumeric => self.mixed_numeric_outcomes(
                left,
                left_offset,
                right,
                right_offset,
                right_scalar,
                rows,
                budget,
            ),
            Domain::NativeNumeric => self.native_numeric_outcomes(
                left,
                left_offset,
                right,
                right_offset,
                right_scalar,
                rows,
            ),
        }
    }

    fn text_outcomes(
        &self,
        left: &dyn Array,
        left_offset: usize,
        right: &dyn Array,
        right_offset: usize,
        right_scalar: bool,
        rows: usize,
    ) -> Result<Vec<RowOutcome>, EvaluationError> {
        let left = string_column(left)?;
        let right = string_column(right)?;
        let mut outcomes = Vec::with_capacity(rows);
        for row in 0..rows {
            let left = left.get(left_offset + row).filter(|text| !text.is_empty());
            let right = right
                .get(right_offset + if right_scalar { 0 } else { row })
                .filter(|text| !text.is_empty());
            outcomes.push(equality_outcome(
                self.operator,
                left.is_some(),
                right.is_some(),
                left == right,
            ));
        }
        Ok(outcomes)
    }

    fn boolean_outcomes(
        &self,
        left: &dyn Array,
        left_offset: usize,
        right: &dyn Array,
        right_offset: usize,
        right_scalar: bool,
        rows: usize,
    ) -> Result<Vec<RowOutcome>, EvaluationError> {
        let left = downcast::<BooleanArray>(left, "Boolean comparison")?;
        let right = downcast::<BooleanArray>(right, "Boolean comparison")?;
        let mut outcomes = Vec::with_capacity(rows);
        for row in 0..rows {
            let left_index = left_offset + row;
            let right_index = right_offset + if right_scalar { 0 } else { row };
            let left_present = !left.is_null(left_index);
            let right_present = !right.is_null(right_index);
            outcomes.push(equality_outcome(
                self.operator,
                left_present,
                right_present,
                left_present && right_present && left.value(left_index) == right.value(right_index),
            ));
        }
        Ok(outcomes)
    }
}

fn downcast<'a, T: 'static>(array: &'a dyn Array, context: &str) -> Result<&'a T, EvaluationError> {
    array
        .as_any()
        .downcast_ref::<T>()
        .ok_or_else(|| EvaluationError::Backend {
            reason: format!("{context} column has an unexpected array type"),
        })
}

/// Maps the equality operators' absent-value truth table to one row
/// outcome: `equal_to` fails only when two present values are equal,
/// while `not_equal_to` also fails when exactly one side is absent.
fn equality_outcome(
    operator: Operator,
    left_present: bool,
    right_present: bool,
    equal: bool,
) -> RowOutcome {
    let fails = match operator {
        Operator::EqualTo => left_present && right_present && equal,
        Operator::NotEqualTo => {
            (left_present != right_present) || (left_present && right_present && !equal)
        }
        _ => unreachable!("equality_outcome requires an equality operator"),
    };
    if fails {
        RowOutcome::Fail
    } else {
        RowOutcome::Pass
    }
}

fn ordering_holds(operator: Operator, ordering: Ordering) -> bool {
    matches!(
        (operator, ordering),
        (Operator::LessThan, Ordering::Less)
            | (Operator::LessThanOrEqualTo, Ordering::Less)
            | (Operator::LessThanOrEqualTo, Ordering::Equal)
            | (Operator::GreaterThan, Ordering::Greater)
            | (Operator::GreaterThanOrEqualTo, Ordering::Greater)
            | (Operator::GreaterThanOrEqualTo, Ordering::Equal)
    )
}

fn ordering_outcome(operator: Operator, ordering: Ordering) -> RowOutcome {
    if ordering_holds(operator, ordering) {
        RowOutcome::Fail
    } else {
        RowOutcome::Pass
    }
}

/// One operand column viewed through a conversion domain: text cells
/// borrow their string, numeric cells format through a reusable
/// scratch buffer charged under the span's working permit.
pub(crate) enum ConvertedCells<'a> {
    Text(crate::operations::StringColumn<'a>),
    Int64(&'a Int64Array),
    Float32(&'a Float32Array),
    Float64(&'a Float64Array),
    Decimal128(&'a Decimal128Array, i8),
}

impl<'a> ConvertedCells<'a> {
    pub(crate) fn new(array: &'a dyn Array) -> Result<Self, EvaluationError> {
        match array.data_type() {
            DataType::Int64 => array
                .as_any()
                .downcast_ref::<Int64Array>()
                .map(Self::Int64)
                .ok_or_else(|| EvaluationError::Backend {
                    reason: "converted comparison column has an unexpected array type".to_string(),
                }),
            DataType::Float32 => array
                .as_any()
                .downcast_ref::<Float32Array>()
                .map(Self::Float32)
                .ok_or_else(|| EvaluationError::Backend {
                    reason: "converted comparison column has an unexpected array type".to_string(),
                }),
            DataType::Float64 => array
                .as_any()
                .downcast_ref::<Float64Array>()
                .map(Self::Float64)
                .ok_or_else(|| EvaluationError::Backend {
                    reason: "converted comparison column has an unexpected array type".to_string(),
                }),
            DataType::Decimal128(_, scale) => array
                .as_any()
                .downcast_ref::<Decimal128Array>()
                .map(|array| Self::Decimal128(array, *scale))
                .ok_or_else(|| EvaluationError::Backend {
                    reason: "converted comparison column has an unexpected array type".to_string(),
                }),
            _ => string_column(array).map(Self::Text),
        }
    }

    /// Whether the column formats cells through `scratch` — a numeric
    /// array's per-cell `to_string` payload borrows it.
    pub(crate) fn numeric(&self) -> bool {
        !matches!(self, Self::Text(_))
    }

    /// The cell's text at `index`, or `None` for an Arrow null. Text
    /// borrows from the array; numeric cells format into `scratch` —
    /// `Int64` keeps full precision and a finite `Float64` uses Rust's
    /// shortest decimal display while non-finite values take their
    /// fixed spellings (`NaN`/`Infinity`/`-Infinity`), which the
    /// numeric cast then rejects as unconvertible.
    pub(crate) fn cell<'s>(
        &'s self,
        index: usize,
        scratch: &'s mut String,
    ) -> Option<Cow<'s, str>> {
        match self {
            Self::Text(column) => column.get(index).map(Cow::Borrowed),
            Self::Int64(array) => {
                if array.is_null(index) {
                    None
                } else {
                    scratch.clear();
                    let _ = write!(scratch, "{}", array.value(index));
                    Some(Cow::Borrowed(scratch.as_str()))
                }
            }
            Self::Float32(array) => {
                if array.is_null(index) {
                    None
                } else {
                    scratch.clear();
                    let value = array.value(index);
                    if value.is_finite() {
                        let _ = write!(scratch, "{value}");
                    } else if value.is_nan() {
                        scratch.push_str("NaN");
                    } else if value.is_sign_positive() {
                        scratch.push_str("Infinity");
                    } else {
                        scratch.push_str("-Infinity");
                    }
                    Some(Cow::Borrowed(scratch.as_str()))
                }
            }
            Self::Float64(array) => {
                if array.is_null(index) {
                    None
                } else {
                    scratch.clear();
                    let value = array.value(index);
                    if value.is_finite() {
                        let _ = write!(scratch, "{value}");
                    } else if value.is_nan() {
                        scratch.push_str("NaN");
                    } else if value.is_sign_positive() {
                        scratch.push_str("Infinity");
                    } else {
                        scratch.push_str("-Infinity");
                    }
                    Some(Cow::Borrowed(scratch.as_str()))
                }
            }
            Self::Decimal128(array, scale) => {
                if array.is_null(index) {
                    None
                } else {
                    format_decimal128(array.value(index), *scale, scratch);
                    Some(Cow::Borrowed(scratch.as_str()))
                }
            }
        }
    }
}

/// A parsed decimal in normalized form: `value = ±0.digits ×
/// 10^order` where `digits` is the byte range from the first through
/// the last nonzero digit (borrowing the source text, possibly
/// holding one `.`), and zero is normalized to `+0 × 10^0` with empty
/// digits so `-0.0` and `0` compare equal.
struct Decimal<'a> {
    negative: bool,
    order: i64,
    digits: &'a [u8],
}

impl PartialEq for Decimal<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.negative == other.negative
            && self.order == other.order
            && self
                .digits
                .iter()
                .filter(|&&b| b != b'.')
                .eq(other.digits.iter().filter(|&&b| b != b'.'))
    }
}

/// Parses the safe numeric cast's grammar
/// `^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?$` after a space-only
/// `TRIM` — allocation-free over the source text. Returns `None` for
/// any other shape, an unrepresentable exponent, or an order
/// computation overflow; every `None` is one shared "unconvertible"
/// value, so two malformed cells compare equal.
fn parse_decimal(text: &str) -> Option<Decimal<'_>> {
    let text = text.trim_matches(' ');
    let (negative, rest) = match text.as_bytes().first() {
        Some(b'+') => (false, &text[1..]),
        Some(b'-') => (true, &text[1..]),
        _ => (false, text),
    };
    let (mantissa, exponent) = match rest.find(['e', 'E']) {
        Some(index) => (
            rest[..index].as_bytes(),
            rest[index + 1..].parse::<i64>().ok()?,
        ),
        None => (rest.as_bytes(), 0i64),
    };
    let mut dot = None;
    let mut digits = 0usize;
    for (index, &byte) in mantissa.iter().enumerate() {
        match byte {
            b'0'..=b'9' => digits += 1,
            b'.' => {
                if dot.replace(index).is_some() {
                    return None;
                }
            }
            _ => return None,
        }
    }
    if digits == 0 {
        return None;
    }
    // An all-zero mantissa is `0` regardless of sign or exponent —
    // the normalized zero needs no digit span.
    let Some(first) = mantissa
        .iter()
        .position(|byte| (b'1'..=b'9').contains(byte))
    else {
        return Some(Decimal {
            negative: false,
            order: 0,
            digits: &[],
        });
    };
    let last = mantissa
        .iter()
        .rposition(|byte| (b'1'..=b'9').contains(byte))
        .expect("a first nonzero digit implies a last");
    let integer_digits = dot.unwrap_or(mantissa.len()) as i64;
    let leading_zeros = mantissa[..first].iter().filter(|&&b| b == b'0').count() as i64;
    let order = integer_digits
        .checked_sub(leading_zeros)?
        .checked_add(exponent)?;
    Some(Decimal {
        negative,
        order,
        digits: &mantissa[first..=last],
    })
}

/// Compares two normalized decimals by exact mathematical value. The
/// digit spans may contain one `.`; it is ignored because `order` has
/// already accounted for its position. Equal numeric spellings such as
/// `1.8` and `1.80` normalize to the same significant digit sequence.
fn cmp_decimal(left: &Decimal<'_>, right: &Decimal<'_>) -> Ordering {
    let sign = |decimal: &Decimal<'_>| {
        if decimal.digits.is_empty() {
            0
        } else if decimal.negative {
            -1
        } else {
            1
        }
    };
    match sign(left).cmp(&sign(right)) {
        Ordering::Equal => {}
        ordering => return ordering,
    }
    let magnitude = left.order.cmp(&right.order).then_with(|| {
        left.digits
            .iter()
            .filter(|&&byte| byte != b'.')
            .cmp(right.digits.iter().filter(|&&byte| byte != b'.'))
    });
    if left.negative {
        magnitude.reverse()
    } else {
        magnitude
    }
}

/// A numeric ordering operand value. Finite decimals borrow either the
/// source text or one side's reusable formatting scratch.
enum OrderingNumeric<'a> {
    Finite(Decimal<'a>),
    PositiveInfinity,
    NegativeInfinity,
}

fn cmp_ordering_numeric(left: &OrderingNumeric<'_>, right: &OrderingNumeric<'_>) -> Ordering {
    let rank = |value: &OrderingNumeric<'_>| match value {
        OrderingNumeric::NegativeInfinity => -1,
        OrderingNumeric::Finite(_) => 0,
        OrderingNumeric::PositiveInfinity => 1,
    };
    match rank(left).cmp(&rank(right)) {
        Ordering::Equal => match (left, right) {
            (OrderingNumeric::Finite(left), OrderingNumeric::Finite(right)) => {
                cmp_decimal(left, right)
            }
            _ => Ordering::Equal,
        },
        ordering => ordering,
    }
}

/// One ordering operand viewed as numeric input. Text borrows its
/// cell; numeric cells format through reusable scratch charged under
/// the span working permit.
enum OrderingCells<'a> {
    Text(crate::operations::StringColumn<'a>),
    Int64(&'a Int64Array),
    Float32(&'a Float32Array),
    Float64(&'a Float64Array),
    Decimal128(&'a Decimal128Array, i8),
}

impl<'a> OrderingCells<'a> {
    fn new(array: &'a dyn Array) -> Result<Self, EvaluationError> {
        match array.data_type() {
            DataType::Int64 => array
                .as_any()
                .downcast_ref::<Int64Array>()
                .map(Self::Int64)
                .ok_or_else(|| EvaluationError::Backend {
                    reason: "numeric ordering column has an unexpected array type".to_string(),
                }),
            DataType::Float32 => array
                .as_any()
                .downcast_ref::<Float32Array>()
                .map(Self::Float32)
                .ok_or_else(|| EvaluationError::Backend {
                    reason: "numeric ordering column has an unexpected array type".to_string(),
                }),
            DataType::Float64 => array
                .as_any()
                .downcast_ref::<Float64Array>()
                .map(Self::Float64)
                .ok_or_else(|| EvaluationError::Backend {
                    reason: "numeric ordering column has an unexpected array type".to_string(),
                }),
            DataType::Decimal128(_, scale) => array
                .as_any()
                .downcast_ref::<Decimal128Array>()
                .map(|array| Self::Decimal128(array, *scale))
                .ok_or_else(|| EvaluationError::Backend {
                    reason: "numeric ordering column has an unexpected array type".to_string(),
                }),
            _ => string_column(array).map(Self::Text),
        }
    }

    fn numeric(&self) -> bool {
        !matches!(self, Self::Text(_))
    }

    /// The exact numeric value at `index`, or `None` when ordering is
    /// undecided for the row: Arrow null, empty text, `NaN`, or text
    /// outside the decimal grammar.
    fn value<'s>(&'s self, index: usize, scratch: &'s mut String) -> Option<OrderingNumeric<'s>> {
        match self {
            Self::Text(column) => parse_decimal(column.get(index)?).map(OrderingNumeric::Finite),
            Self::Int64(array) => {
                if array.is_null(index) {
                    return None;
                }
                scratch.clear();
                write!(scratch, "{}", array.value(index)).expect("writing to a String cannot fail");
                parse_decimal(scratch).map(OrderingNumeric::Finite)
            }
            Self::Float32(array) => {
                if array.is_null(index) || array.value(index).is_nan() {
                    return None;
                }
                let value = f64::from(array.value(index));
                if value == f64::INFINITY {
                    return Some(OrderingNumeric::PositiveInfinity);
                }
                if value == f64::NEG_INFINITY {
                    return Some(OrderingNumeric::NegativeInfinity);
                }
                scratch.clear();
                write!(scratch, "{}", array.value(index)).expect("writing to a String cannot fail");
                parse_decimal(scratch).map(OrderingNumeric::Finite)
            }
            Self::Float64(array) => {
                if array.is_null(index) || array.value(index).is_nan() {
                    return None;
                }
                let value = array.value(index);
                if value == f64::INFINITY {
                    return Some(OrderingNumeric::PositiveInfinity);
                }
                if value == f64::NEG_INFINITY {
                    return Some(OrderingNumeric::NegativeInfinity);
                }
                scratch.clear();
                write!(scratch, "{value}").expect("writing to a String cannot fail");
                parse_decimal(scratch).map(OrderingNumeric::Finite)
            }
            Self::Decimal128(array, scale) => {
                if array.is_null(index) {
                    return None;
                }
                format_decimal128(array.value(index), *scale, scratch);
                parse_decimal(scratch).map(OrderingNumeric::Finite)
            }
        }
    }
}

/// The null-safe numeric cast equality: both operands convertible
/// compares their normalized decimals; both unconvertible is the
/// shared cast-null, which `IS NOT DISTINCT FROM` reports equal; one
/// unconvertible never equals a valid number.
pub(crate) fn numeric_equal(left: &str, right: &str) -> bool {
    match (parse_decimal(left), parse_decimal(right)) {
        (None, None) => true,
        (Some(left), Some(right)) => left == right,
        _ => false,
    }
}

/// `IDVARVAL`-style link equality for derived matches: both sides
/// parsing as decimals compare their normalized digit forms —
/// `"01.0"` links `1`, and two integers past `2^53` stay distinct,
/// which an `f64` parse would collapse. Anything else compares as
/// exact text: unlike [`numeric_equal`] two unconvertible texts are
/// not the shared cast-null.
pub(crate) fn linking_text_equal(left: &str, right: &str) -> bool {
    match (parse_decimal(left), parse_decimal(right)) {
        (Some(left), Some(right)) => left == right,
        _ => left == right,
    }
}

/// Compares an exact `i64` with an `f64` by mathematical value without
/// rounding the integer through binary64. `None` means unordered (`NaN`).
/// Infinities and finite values outside the `i64` range compare by the
/// range boundary; otherwise the float's exact floor decides the integer
/// side before its fractional part.
fn cmp_i64_f64(i: i64, f: f64) -> Option<Ordering> {
    if f.is_nan() {
        return None;
    }
    if f < -9223372036854775808.0 {
        return Some(Ordering::Greater);
    }
    if f >= 9223372036854775808.0 {
        return Some(Ordering::Less);
    }
    let floor_f = f.floor();
    let floor_i = floor_f as i64;
    match i.cmp(&floor_i) {
        Ordering::Equal => Some(if f == floor_f {
            Ordering::Equal
        } else {
            Ordering::Less
        }),
        ord => Some(ord),
    }
}

enum NativeNumericCells<'a> {
    Int64(&'a Int64Array),
    Float32(&'a Float32Array),
    Float64(&'a Float64Array),
    Decimal128(&'a Decimal128Array, i8),
}

#[derive(Clone, Copy)]
enum NativeNumericValue {
    Int64(i64),
    Float64(f64),
    Decimal128(i128, i8),
}

impl<'a> NativeNumericCells<'a> {
    fn new(array: &'a dyn Array) -> Result<Self, EvaluationError> {
        macro_rules! primitive {
            ($array_type:ty, $variant:ident) => {
                array
                    .as_any()
                    .downcast_ref::<$array_type>()
                    .map(Self::$variant)
                    .ok_or_else(|| EvaluationError::Backend {
                        reason: "native numeric comparison column has an unexpected array type"
                            .to_string(),
                    })
            };
        }
        match array.data_type() {
            DataType::Int64 => primitive!(Int64Array, Int64),
            DataType::Float32 => primitive!(Float32Array, Float32),
            DataType::Float64 => primitive!(Float64Array, Float64),
            DataType::Decimal128(_, scale) => array
                .as_any()
                .downcast_ref::<Decimal128Array>()
                .map(|array| Self::Decimal128(array, *scale))
                .ok_or_else(|| EvaluationError::Backend {
                    reason: "native numeric comparison column has an unexpected array type"
                        .to_string(),
                }),
            other => Err(EvaluationError::UnsupportedType {
                data_type: other.clone(),
            }),
        }
    }

    fn value(&self, index: usize) -> Option<NativeNumericValue> {
        match self {
            Self::Int64(array) if !array.is_null(index) => {
                Some(NativeNumericValue::Int64(array.value(index)))
            }
            Self::Float32(array) if !array.is_null(index) => {
                let value = f64::from(array.value(index));
                (!value.is_nan()).then_some(NativeNumericValue::Float64(value))
            }
            Self::Float64(array) if !array.is_null(index) => {
                let value = array.value(index);
                (!value.is_nan()).then_some(NativeNumericValue::Float64(value))
            }
            Self::Decimal128(array, scale) if !array.is_null(index) => {
                Some(NativeNumericValue::Decimal128(array.value(index), *scale))
            }
            _ => None,
        }
    }
}

fn native_numeric_cmp(left: NativeNumericValue, right: NativeNumericValue) -> Option<Ordering> {
    match (left, right) {
        (NativeNumericValue::Int64(left), NativeNumericValue::Int64(right)) => {
            Some(left.cmp(&right))
        }
        (NativeNumericValue::Float64(left), NativeNumericValue::Float64(right)) => {
            left.partial_cmp(&right)
        }
        (NativeNumericValue::Int64(left), NativeNumericValue::Float64(right)) => {
            cmp_i64_f64(left, right)
        }
        (NativeNumericValue::Float64(left), NativeNumericValue::Int64(right)) => {
            cmp_i64_f64(right, left).map(Ordering::reverse)
        }
        (
            NativeNumericValue::Decimal128(left, left_scale),
            NativeNumericValue::Decimal128(right, right_scale),
        ) => Some(cmp_decimal_parts(
            &DecimalParts::decimal128(left, left_scale),
            &DecimalParts::decimal128(right, right_scale),
        )),
        (NativeNumericValue::Decimal128(left, scale), NativeNumericValue::Int64(right)) => {
            Some(cmp_decimal_parts(
                &DecimalParts::decimal128(left, scale),
                &DecimalParts::int64(right),
            ))
        }
        (NativeNumericValue::Int64(left), NativeNumericValue::Decimal128(right, scale)) => Some(
            cmp_decimal_parts(
                &DecimalParts::decimal128(right, scale),
                &DecimalParts::int64(left),
            )
            .reverse(),
        ),
        (NativeNumericValue::Decimal128(_, _), NativeNumericValue::Float64(_))
        | (NativeNumericValue::Float64(_), NativeNumericValue::Decimal128(_, _)) => None,
    }
}

fn native_numeric_equal(left: NativeNumericValue, right: NativeNumericValue) -> bool {
    native_numeric_cmp(left, right) == Some(Ordering::Equal)
}

impl Comparison {
    /// Evaluates exact native numeric equality or ordering. Arrow nulls
    /// and NaN are absent; infinities compare as ordinary floating-point values.
    fn native_numeric_outcomes(
        &self,
        left: &dyn Array,
        left_offset: usize,
        right: &dyn Array,
        right_offset: usize,
        right_scalar: bool,
        rows: usize,
    ) -> Result<Vec<RowOutcome>, EvaluationError> {
        let left = NativeNumericCells::new(left)?;
        let right = NativeNumericCells::new(right)?;
        let mut outcomes = Vec::with_capacity(rows);
        for row in 0..rows {
            let left_value = left.value(left_offset + row);
            let right_value = right.value(right_offset + if right_scalar { 0 } else { row });
            if matches!(self.operator, Operator::EqualTo | Operator::NotEqualTo) {
                outcomes.push(equality_outcome(
                    self.operator,
                    left_value.is_some(),
                    right_value.is_some(),
                    matches!((left_value, right_value), (Some(left), Some(right)) if native_numeric_equal(left, right)),
                ));
            } else {
                outcomes.push(match (left_value, right_value) {
                    (Some(left), Some(right)) => native_numeric_cmp(left, right)
                        .map_or(RowOutcome::Pass, |ordering| {
                            ordering_outcome(self.operator, ordering)
                        }),
                    _ => RowOutcome::Pass,
                });
            }
        }
        Ok(outcomes)
    }
}

impl Comparison {
    /// Evaluates one span of exact mixed numeric ordering outcomes.
    /// Nulls, empty or non-numeric text, and `NaN` pass.
    /// Each side uses its own offset; `right_scalar` pins the right
    /// operand to row 0 of its one-element literal array.
    fn mixed_numeric_outcomes(
        &self,
        left: &dyn Array,
        left_offset: usize,
        right: &dyn Array,
        right_offset: usize,
        right_scalar: bool,
        rows: usize,
        budget: &Budget,
    ) -> Result<Vec<RowOutcome>, EvaluationError> {
        let orderable = |data_type: &DataType| {
            matches!(
                data_type,
                DataType::Int64
                    | DataType::Float32
                    | DataType::Float64
                    | DataType::Utf8
                    | DataType::LargeUtf8
                    | DataType::Decimal128(_, _)
            )
        };
        if !orderable(left.data_type()) || !orderable(right.data_type()) {
            return Err(EvaluationError::Backend {
                reason: format!(
                    "mixed numeric comparison column has unexpected array types: {} vs {}",
                    left.data_type(),
                    right.data_type()
                ),
            });
        }

        let mut outcomes = Vec::with_capacity(rows);

        // Every pair involving numeric text — including text/text — is
        // parsed as an exact decimal. Formatting native numerics reuses
        // bounded scratch buffers charged as working memory.
        let left = OrderingCells::new(left)?;
        let right = OrderingCells::new(right)?;
        let _scratch = (left.numeric() || right.numeric())
            .then(|| budget.reserve_working(2 * 384))
            .transpose()?;
        let mut left_scratch = String::new();
        let mut right_scratch = String::new();
        for row in 0..rows {
            let left_index = left_offset + row;
            let right_index = right_offset + if right_scalar { 0 } else { row };
            let ordering = match (
                left.value(left_index, &mut left_scratch),
                right.value(right_index, &mut right_scratch),
            ) {
                (Some(left), Some(right)) => cmp_ordering_numeric(&left, &right),
                _ => {
                    outcomes.push(RowOutcome::Pass);
                    continue;
                }
            };
            outcomes.push(ordering_outcome(self.operator, ordering));
        }
        Ok(outcomes)
    }

    /// Whether one converted row holds, given each side's text cell
    /// (or `None` for an Arrow null). The absent-value truth table is
    /// the unpinned-by-type one: an empty cell — null or `""` — never
    /// satisfies `equal_to` and satisfies `not_equal_to` only against
    /// a populated cell. Populated cells compare byte-exact as text or
    /// through the null-safe numeric cast.
    fn converted_holds(&self, left: Option<Cow<'_, str>>, right: Option<Cow<'_, str>>) -> bool {
        let left = left.filter(|text| !text.is_empty());
        let right = right.filter(|text| !text.is_empty());
        if self.operator.is_ordering() {
            let (Some(left), Some(right)) = (left, right) else {
                return false;
            };
            let conversion = self
                .conversion
                .expect("converted domain carries a conversion");
            let ordering = match conversion {
                EqualityConversion::Text => Some(left.as_bytes().cmp(right.as_bytes())),
                EqualityConversion::Numeric => {
                    match (parse_decimal(&left), parse_decimal(&right)) {
                        (Some(left), Some(right)) => Some(cmp_decimal(&left, &right)),
                        _ => None,
                    }
                }
            };
            return ordering.is_some_and(|ordering| ordering_holds(self.operator, ordering));
        }
        match (left, right) {
            (None, None) => false,
            (Some(_), None) | (None, Some(_)) => self.operator == Operator::NotEqualTo,
            (Some(left), Some(right)) => {
                let equal = match self
                    .conversion
                    .expect("converted domain carries a conversion")
                {
                    EqualityConversion::Text => left.as_bytes() == right.as_bytes(),
                    EqualityConversion::Numeric => numeric_equal(&left, &right),
                };
                match self.operator {
                    Operator::EqualTo => equal,
                    Operator::NotEqualTo => !equal,
                    _ => unreachable!("conversion exists only on equality operators"),
                }
            }
        }
    }

    /// Evaluates one span of converted-equality outcomes. Each side
    /// reads through a typed view with its slice
    /// offset — `right_scalar` pins the right operand to row 0 of its
    /// one-element literal array — and every row converts before the
    /// code emits, so a failed row means the predicate held.
    fn converted_outcomes(
        &self,
        left: &dyn Array,
        left_offset: usize,
        right: &dyn Array,
        right_offset: usize,
        right_scalar: bool,
        rows: usize,
        budget: &Budget,
    ) -> Result<Vec<RowOutcome>, EvaluationError> {
        let left = ConvertedCells::new(left)?;
        let right = ConvertedCells::new(right)?;
        // Numeric formatting reuses two bounded scratch buffers — one
        // per side — with a fixed charge covering Decimal128 and
        // floating-point displays.
        let _scratch = (left.numeric() || right.numeric())
            .then(|| budget.reserve_working(2 * 384))
            .transpose()?;
        let mut left_scratch = String::new();
        let mut right_scratch = String::new();
        let mut outcomes = Vec::with_capacity(rows);
        for row in 0..rows {
            let right_index = if right_scalar { 0 } else { row };
            let holds = self.converted_holds(
                left.cell(left_offset + row, &mut left_scratch),
                right.cell(right_offset + right_index, &mut right_scratch),
            );
            outcomes.push(if holds {
                RowOutcome::Fail
            } else {
                RowOutcome::Pass
            });
        }
        Ok(outcomes)
    }
}
