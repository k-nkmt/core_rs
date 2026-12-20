//! Scalar aggregations over one resolved Arrow table — [`min_date`] and
//! [`max_date`] over complete local calendar dates, [`min`]/[`max`] extrema,
//! and the numeric [`mean`] — plus [`dy`], the study-day difference of two
//! supplied date texts. All ungrouped.

use super::{StringColumn, bind_filter, conditions, matches_filter, string_column};
use crate::check::date;
use crate::check::engine::{TableMetadata, validate_table};
use crate::core::budget::{Budget, ResultPermit, WorkingPermit};
use crate::core::decimal::supported_decimal128;
use crate::core::error::EvaluationError;
use crate::rule::OutputValue;
use arrow_array::types::{
    ArrowPrimitiveType, Float32Type, Float64Type, Int8Type, Int16Type, Int32Type, Int64Type,
    UInt8Type, UInt16Type, UInt32Type, UInt64Type,
};
use arrow_array::{Array, Decimal128Array, Float32Array, PrimitiveArray, RecordBatch};
use arrow_buffer::i256;
use arrow_schema::DataType;
use chrono::{Datelike, NaiveDate};
use std::fmt;

/// One scalar aggregation result: the typed output cell plus the
/// result-set reservation backing any owned payload — held until
/// the value drops.
pub struct AggregateValue {
    value: OutputValue,
    /// The widened Arrow type the value projects as when a rule
    /// binds it beside row values — significant for a null maximum,
    /// whose `OutputValue` alone carries no type.
    data_type: DataType,
    _permit: AggregatePermit,
}

enum AggregatePermit {
    Result { _permit: ResultPermit },
    Working { _permit: WorkingPermit },
}

impl AggregateValue {
    /// The typed result cell.
    pub fn value(&self) -> &OutputValue {
        &self.value
    }

    /// Wraps an owned internal rule scalar, charging its text payload
    /// to the working set for the lifetime of the value.
    pub(crate) fn from_owned_output(
        value: OutputValue,
        data_type: DataType,
        budget: &Budget,
    ) -> Result<Self, EvaluationError> {
        let payload = match &value {
            OutputValue::Text(text) => text.len(),
            _ => 0,
        };
        let permit = budget.reserve_working(payload)?;
        Ok(Self {
            value,
            data_type,
            _permit: AggregatePermit::Working { _permit: permit },
        })
    }

    /// The widened Arrow type the scalar projects as in a rule
    /// evaluation — the type a null maximum would otherwise lose.
    pub(crate) fn data_type(&self) -> &DataType {
        &self.data_type
    }
}

impl fmt::Debug for AggregateValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AggregateValue")
            .field("value", &self.value)
            .finish()
    }
}

/// An owned text result: the reservation lands before the copy so a
/// capacity failure allocates nothing.
fn owned_text(
    text: &str,
    data_type: DataType,
    budget: &Budget,
) -> Result<AggregateValue, EvaluationError> {
    let permit = budget.reserve_result_owned(text.len())?;
    Ok(AggregateValue {
        value: OutputValue::Text(text.to_owned()),
        data_type,
        _permit: AggregatePermit::Result { _permit: permit },
    })
}

/// A numeric or null result — no heap payload to reserve.
fn scalar(
    value: OutputValue,
    data_type: DataType,
    budget: &Budget,
) -> Result<AggregateValue, EvaluationError> {
    let permit = budget.reserve_result_owned(0)?;
    Ok(AggregateValue {
        value,
        data_type,
        _permit: AggregatePermit::Result { _permit: permit },
    })
}

/// One extrema candidate — a borrowed or widened cell competing in a
/// scan. Text compares byte-wise and the numeric variants carry
/// lossless widenings within their type family, so the derived order
/// reproduces the native comparison.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
pub(super) enum Candidate<'a> {
    Text(&'a str),
    Int64(i64),
    UInt64(u64),
    Float64(f64),
    Decimal128(i128, i8),
}

impl<'a> Candidate<'a> {
    /// The typed output cell — `charge` reserves the payload bytes
    /// before any text is copied; the numeric variants reserve
    /// nothing.
    pub(super) fn into_output(
        self,
        charge: impl FnOnce(usize) -> Result<(), EvaluationError>,
    ) -> Result<OutputValue, EvaluationError> {
        match self {
            Candidate::Text(text) => {
                charge(text.len())?;
                Ok(OutputValue::Text(text.to_owned()))
            }
            Candidate::Int64(value) => Ok(OutputValue::Int64(value)),
            Candidate::UInt64(value) => Ok(OutputValue::UInt64(value)),
            Candidate::Float64(value) => Ok(OutputValue::Float64(value)),
            Candidate::Decimal128(coefficient, scale) => {
                Ok(OutputValue::Decimal128(coefficient, scale))
            }
        }
    }
}

/// The extrema shape a scan runs — the two date directions and the
/// typed maximum.
#[derive(Clone, Copy)]
pub(crate) enum ExtremaKind {
    MinDate,
    MaxDate,
    Min,
    Max,
}

impl ExtremaKind {
    /// Resolves `name` to its column index after checking the
    /// declared type this kind adopts — `Utf8`/`LargeUtf8` for the
    /// date kinds, the numeric and text widths for `Max`.
    pub(super) fn bind(&self, table: &TableMetadata, name: &str) -> Result<usize, EvaluationError> {
        let index = table.name_to_index.get(name).copied().ok_or_else(|| {
            EvaluationError::UnknownColumn {
                name: name.to_string(),
            }
        })?;
        self.validate(&table.field_types[index], name)?;
        Ok(index)
    }

    /// The declared-type check shared by the scalar and grouped
    /// binding sites.
    pub(super) fn validate(&self, data_type: &DataType, name: &str) -> Result<(), EvaluationError> {
        let adopted = match self {
            ExtremaKind::MinDate | ExtremaKind::MaxDate => {
                matches!(data_type, DataType::Utf8 | DataType::LargeUtf8)
            }
            ExtremaKind::Min => {
                matches!(
                    data_type,
                    DataType::Int64 | DataType::Float32 | DataType::Float64
                ) || supported_decimal128(data_type)
            }
            ExtremaKind::Max => {
                matches!(
                    data_type,
                    DataType::Int8
                        | DataType::Int16
                        | DataType::Int32
                        | DataType::Int64
                        | DataType::UInt8
                        | DataType::UInt16
                        | DataType::UInt32
                        | DataType::UInt64
                        | DataType::Float32
                        | DataType::Float64
                        | DataType::Utf8
                        | DataType::LargeUtf8
                ) || supported_decimal128(data_type)
            }
        };
        if adopted {
            Ok(())
        } else {
            Err(EvaluationError::IncompatibleTypes {
                reason: format!("operation column {name:?} declares unsupported type {data_type}"),
            })
        }
    }

    /// `candidate` displaces `best` when it is strictly better for
    /// this kind — lower for `MinDate`, higher otherwise — with an
    /// equal candidate keeping the first.
    pub(super) fn update<'a>(
        self,
        best: &mut Option<Candidate<'a>>,
        candidate: Option<Candidate<'a>>,
    ) {
        let Some(candidate) = candidate else {
            return;
        };
        let wins = match (self, *best) {
            (_, None) => true,
            (ExtremaKind::MinDate | ExtremaKind::Min, Some(old)) => candidate < old,
            (_, Some(old)) => candidate > old,
        };
        if wins {
            *best = Some(candidate);
        }
    }

    /// The result of a scan where nothing competed — `""` for the
    /// date kinds, `Null` for `Max`.
    pub(super) fn empty(&self) -> OutputValue {
        match self {
            ExtremaKind::MinDate | ExtremaKind::MaxDate => OutputValue::Text(String::new()),
            ExtremaKind::Min | ExtremaKind::Max => OutputValue::Null,
        }
    }

    /// The projected [`DataType`] a scan over a column declared
    /// `input` produces: `LargeUtf8` for the date kinds, the widened
    /// numeric or text type `Max` reports — valid only for the types
    /// [`Self::validate`] adopts.
    pub(super) fn output_type(&self, input: &DataType) -> DataType {
        match self {
            ExtremaKind::MinDate | ExtremaKind::MaxDate => DataType::LargeUtf8,
            ExtremaKind::Min => input.clone(),
            ExtremaKind::Max => match input {
                DataType::Int8 | DataType::Int16 | DataType::Int32 | DataType::Int64 => {
                    DataType::Int64
                }
                DataType::UInt8 | DataType::UInt16 | DataType::UInt32 | DataType::UInt64 => {
                    DataType::UInt64
                }
                DataType::Float32 | DataType::Float64 => DataType::Float64,
                DataType::Decimal128(_, _) => input.clone(),
                _ => DataType::LargeUtf8,
            },
        }
    }
}

/// One batch's value column downcast to an adopted type — bound once
/// per batch, then `cell` maps each row.
pub(super) enum CandidateColumn<'a> {
    Text(StringColumn<'a>),
    Int8(&'a PrimitiveArray<Int8Type>),
    Int16(&'a PrimitiveArray<Int16Type>),
    Int32(&'a PrimitiveArray<Int32Type>),
    Int64(&'a PrimitiveArray<Int64Type>),
    UInt8(&'a PrimitiveArray<UInt8Type>),
    UInt16(&'a PrimitiveArray<UInt16Type>),
    UInt32(&'a PrimitiveArray<UInt32Type>),
    UInt64(&'a PrimitiveArray<UInt64Type>),
    Float32(&'a PrimitiveArray<Float32Type>),
    Float64(&'a PrimitiveArray<Float64Type>),
    Decimal128(&'a Decimal128Array, i8),
}

/// The non-null cell of a primitive array — `None` for an Arrow
/// null.
fn widened<T>(array: &PrimitiveArray<T>, row: usize) -> Option<T::Native>
where
    T: ArrowPrimitiveType,
{
    if array.is_null(row) {
        None
    } else {
        Some(array.value(row))
    }
}

impl<'a> CandidateColumn<'a> {
    /// Downcasts `array` once against its declared type — schema
    /// binding already rejected unadopted types, so the fallback is
    /// defensive.
    pub(super) fn bind(array: &'a dyn Array) -> Result<Self, EvaluationError> {
        macro_rules! typed {
            ($variant:ident, $arrow:ident) => {
                array
                    .as_any()
                    .downcast_ref::<PrimitiveArray<$arrow>>()
                    .map(CandidateColumn::$variant)
                    .ok_or_else(|| EvaluationError::IncompatibleTypes {
                        reason: "operation column data does not match its declared type"
                            .to_string(),
                    })
            };
        }
        match array.data_type() {
            DataType::Utf8 | DataType::LargeUtf8 => string_column(array).map(CandidateColumn::Text),
            DataType::Int8 => typed!(Int8, Int8Type),
            DataType::Int16 => typed!(Int16, Int16Type),
            DataType::Int32 => typed!(Int32, Int32Type),
            DataType::Int64 => typed!(Int64, Int64Type),
            DataType::UInt8 => typed!(UInt8, UInt8Type),
            DataType::UInt16 => typed!(UInt16, UInt16Type),
            DataType::UInt32 => typed!(UInt32, UInt32Type),
            DataType::UInt64 => typed!(UInt64, UInt64Type),
            DataType::Float32 => typed!(Float32, Float32Type),
            DataType::Float64 => typed!(Float64, Float64Type),
            DataType::Decimal128(_, scale) => array
                .as_any()
                .downcast_ref::<Decimal128Array>()
                .map(|typed| CandidateColumn::Decimal128(typed, *scale))
                .ok_or_else(|| EvaluationError::IncompatibleTypes {
                    reason: "operation column data does not match its declared type".to_string(),
                }),
            other => Err(EvaluationError::IncompatibleTypes {
                reason: format!("operation column declares unsupported type {other}"),
            }),
        }
    }

    /// `row`'s cell as a candidate — `None` for a null, a NaN, or a
    /// date-kind cell whose `YYYY-MM-DD` prefix is not a real
    /// calendar date.
    pub(super) fn cell(&self, row: usize, kind: ExtremaKind) -> Option<Candidate<'a>> {
        macro_rules! widen {
            ($array:expr, $variant:ident, $from:path) => {
                widened($array, row).map(|value| Candidate::$variant($from(value)))
            };
        }
        match self {
            CandidateColumn::Text(column) => {
                let text = column.get(row)?;
                match kind {
                    ExtremaKind::Max => Some(Candidate::Text(text)),
                    ExtremaKind::Min => None,
                    _ => date::complete_date_prefix_for_aggregation(text).map(Candidate::Text),
                }
            }
            CandidateColumn::Int8(array) => widen!(array, Int64, i64::from),
            CandidateColumn::Int16(array) => widen!(array, Int64, i64::from),
            CandidateColumn::Int32(array) => widen!(array, Int64, i64::from),
            CandidateColumn::Int64(array) => widen!(array, Int64, i64::from),
            CandidateColumn::UInt8(array) => widen!(array, UInt64, u64::from),
            CandidateColumn::UInt16(array) => widen!(array, UInt64, u64::from),
            CandidateColumn::UInt32(array) => widen!(array, UInt64, u64::from),
            CandidateColumn::UInt64(array) => widen!(array, UInt64, u64::from),
            CandidateColumn::Float32(array) => widened(array, row)
                .map(f64::from)
                .filter(|value| !value.is_nan())
                .map(Candidate::Float64),
            CandidateColumn::Float64(array) => widened(array, row)
                .filter(|value| !value.is_nan())
                .map(Candidate::Float64),
            CandidateColumn::Decimal128(array, scale) => {
                widened(*array, row).map(|value| Candidate::Decimal128(value, *scale))
            }
        }
    }
}

/// The borrowed selector stage behind every scalar extrema entry
/// point: binds `name` for `kind` and `filter` against the schema up
/// front, then keeps the best candidate over `filter`-matching rows
/// across every batch. The winner stays borrowed — the caller
/// decides how the single copy is charged (result reservation for
/// the standalone API, a working permit for rule evaluation).
fn select_scalar_candidate<'a>(
    batches: &'a [RecordBatch],
    name: &str,
    filter: &[(String, String)],
    kind: ExtremaKind,
) -> Result<(Option<Candidate<'a>>, DataType), EvaluationError> {
    let table = validate_table(batches)?;
    let index = kind.bind(&table, name)?;
    let data_type = kind.output_type(&table.field_types[index]);
    let filter_indexes = bind_filter(&table, filter)?;
    Ok((
        scan_scalar_candidate(batches, index, filter, &filter_indexes, kind)?,
        data_type,
    ))
}

/// The scan half of [`select_scalar_candidate`] over a pre-bound
/// value index and filter indexes.
fn scan_scalar_candidate<'a>(
    batches: &'a [RecordBatch],
    index: usize,
    filter: &[(String, String)],
    filter_indexes: &[usize],
    kind: ExtremaKind,
) -> Result<Option<Candidate<'a>>, EvaluationError> {
    let mut best = None;
    for batch in batches {
        let conditions = conditions(batch, filter, filter_indexes)?;
        let column = CandidateColumn::bind(batch.column(index).as_ref())?;
        for row in 0..batch.num_rows() {
            if !matches_filter(&conditions, row) {
                continue;
            }
            kind.update(&mut best, column.cell(row, kind));
        }
    }
    Ok(best)
}

fn arithmetic(reason: &str) -> EvaluationError {
    EvaluationError::Arithmetic {
        reason: reason.to_string(),
    }
}

/// One exact integer mean accumulation. Floating means use a
/// two-pass scaled compensated sum below, so a finite average does
/// not depend on an overflowing intermediate total or lose small
/// terms to later cancellation.
struct IntegerMean {
    sum: i128,
    count: usize,
}

impl IntegerMean {
    fn add(&mut self, value: i64) -> Result<(), EvaluationError> {
        self.sum = self
            .sum
            .checked_add(i128::from(value))
            .ok_or_else(|| arithmetic("the finite mean cannot be represented as Float64"))?;
        self.count = self
            .count
            .checked_add(1)
            .ok_or_else(|| arithmetic("the mean row count cannot be represented"))?;
        Ok(())
    }

    fn finish(&self) -> Result<Option<f64>, EvaluationError> {
        if self.count == 0 {
            return Ok(None);
        }
        let mean = self.sum as f64 / self.count as f64;
        if mean.is_finite() {
            Ok(Some(mean))
        } else {
            Err(arithmetic(
                "the finite mean cannot be represented as Float64",
            ))
        }
    }
}

#[derive(Default)]
struct CompensatedSum {
    sum: f64,
    compensation: f64,
}

impl CompensatedSum {
    fn add(&mut self, value: f64) {
        let total = self.sum + value;
        if self.sum.abs() >= value.abs() {
            self.compensation += (self.sum - total) + value;
        } else {
            self.compensation += (value - total) + self.sum;
        }
        self.sum = total;
    }
}

fn float_mean_value(array: &dyn Array, row: usize) -> Result<Option<f64>, EvaluationError> {
    let mismatch = || EvaluationError::IncompatibleTypes {
        reason: "operation column data does not match its declared type".to_string(),
    };
    match array.data_type() {
        DataType::Float64 => {
            let array = array
                .as_any()
                .downcast_ref::<PrimitiveArray<Float64Type>>()
                .ok_or_else(mismatch)?;
            Ok((!array.is_null(row)).then(|| array.value(row)))
        }
        DataType::Float32 => {
            let array = array
                .as_any()
                .downcast_ref::<Float32Array>()
                .ok_or_else(mismatch)?;
            Ok((!array.is_null(row)).then(|| f64::from(array.value(row))))
        }
        _ => Err(mismatch()),
    }
}

fn scan_float_mean(
    batches: &[RecordBatch],
    index: usize,
    filter: &[(String, String)],
    filter_indexes: &[usize],
) -> Result<Option<f64>, EvaluationError> {
    let mut count = 0usize;
    let mut max_abs = 0.0f64;
    for batch in batches {
        let conditions = conditions(batch, filter, filter_indexes)?;
        let column = batch.column(index).as_ref();
        for row in 0..batch.num_rows() {
            if matches_filter(&conditions, row) {
                let Some(value) = float_mean_value(column, row)? else {
                    continue;
                };
                if value.is_infinite() {
                    return Err(arithmetic("mean input contains infinity"));
                }
                if !value.is_nan() {
                    count = count
                        .checked_add(1)
                        .ok_or_else(|| arithmetic("the mean row count cannot be represented"))?;
                    max_abs = max_abs.max(value.abs());
                }
            }
        }
    }
    if count == 0 {
        return Ok(None);
    }

    // Divide by a power of two, never by the row count itself. Power-of-two
    // scaling preserves the bits of normal inputs, so exact cancellation
    // stays exact; scaling only when a same-sign total could approach the
    // finite range also keeps subnormal-only inputs unscaled. The scaled
    // positive or negative total is bounded by one input magnitude, so the
    // accumulation itself cannot overflow before cancellation.
    let count_f = count as f64;
    let scale_shift = if max_abs > f64::MAX / (count_f * 2.0) {
        let floor = usize::BITS - 1 - count.leading_zeros();
        if count.is_power_of_two() {
            floor
        } else {
            floor + 1
        }
    } else {
        0
    };
    let scale = 2.0f64.powi(scale_shift as i32);
    let mut positive = CompensatedSum::default();
    let mut negative = CompensatedSum::default();
    for batch in batches {
        let conditions = conditions(batch, filter, filter_indexes)?;
        let column = batch.column(index).as_ref();
        for row in 0..batch.num_rows() {
            if matches_filter(&conditions, row) {
                let Some(value) = float_mean_value(column, row)? else {
                    continue;
                };
                if value.is_nan() {
                    continue;
                }
                let scaled = value / scale;
                if scaled.is_sign_negative() {
                    negative.add(scaled);
                } else {
                    positive.add(scaled);
                }
            }
        }
    }
    let sum = positive.sum + negative.sum;
    let rounded_positive = sum - positive.sum;
    let error = (positive.sum - (sum - rounded_positive)) + (negative.sum - rounded_positive);
    let compensation = error + positive.compensation + negative.compensation;
    let scaled_mean = sum / count_f + compensation / count_f;
    let mean = scaled_mean * scale;
    if mean.is_finite() {
        Ok(Some(mean))
    } else {
        Err(arithmetic(
            "the finite mean cannot be represented as Float64",
        ))
    }
}

enum MeanValue {
    Float64(f64),
    Decimal128(i128, i8),
}

/// Divides exactly, rounding to the nearest integer and choosing the
/// even neighbor on an exact half. `denominator` must be positive;
/// the sign of `numerator` decides which neighbor is "away from zero".
fn round_half_even(numerator: i256, denominator: i256) -> Result<i256, EvaluationError> {
    if denominator <= i256::ZERO {
        return Err(arithmetic("the mean row count cannot be represented"));
    }
    let quotient = numerator
        .checked_div(denominator)
        .ok_or_else(|| arithmetic("the decimal mean coefficient overflowed"))?;
    let remainder = numerator
        .checked_rem(denominator)
        .ok_or_else(|| arithmetic("the decimal mean coefficient overflowed"))?;
    if remainder == i256::ZERO {
        return Ok(quotient);
    }
    let two = i256::from(2);
    let doubled_remainder = remainder
        .checked_abs()
        .and_then(|magnitude| magnitude.checked_mul(two))
        .ok_or_else(|| arithmetic("the decimal mean coefficient overflowed"))?;
    let over_half = doubled_remainder > denominator;
    let exact_half = doubled_remainder == denominator;
    let odd_quotient = quotient
        .checked_rem(two)
        .ok_or_else(|| arithmetic("the decimal mean coefficient overflowed"))?
        != i256::ZERO;
    if over_half || (exact_half && odd_quotient) {
        quotient
            .checked_add(if numerator.is_negative() {
                i256::MINUS_ONE
            } else {
                i256::ONE
            })
            .ok_or_else(|| arithmetic("the decimal mean coefficient overflowed"))
    } else {
        Ok(quotient)
    }
}

/// Scans a Decimal128 mean. The output scale is `t = 38 - (p - s)`, so
/// every input integer digit survives the result type; the sum, scaling
/// multiplication, division, and rounding use checked `i256` arithmetic so
/// an intermediate wider than `i128` does not reject a representable mean.
fn scan_decimal_mean(
    batches: &[RecordBatch],
    index: usize,
    filter: &[(String, String)],
    filter_indexes: &[usize],
    precision: u8,
    scale: i8,
) -> Result<Option<(i128, i8)>, EvaluationError> {
    let output_scale = 38i8 - (precision as i8 - scale);
    let shift = u32::try_from(output_scale - scale)
        .map_err(|_| arithmetic("the decimal mean scale cannot be represented"))?;
    let multiplier = i256::from(10)
        .checked_pow(shift)
        .ok_or_else(|| arithmetic("the decimal mean scale cannot be represented"))?;
    let mut sum = i256::ZERO;
    let mut count = 0usize;
    for batch in batches {
        let conditions = conditions(batch, filter, filter_indexes)?;
        let column = batch
            .column(index)
            .as_any()
            .downcast_ref::<Decimal128Array>()
            .ok_or_else(|| EvaluationError::IncompatibleTypes {
                reason: "operation column data does not match its declared type".to_string(),
            })?;
        for row in 0..batch.num_rows() {
            if matches_filter(&conditions, row) && !column.is_null(row) {
                sum = sum
                    .checked_add(i256::from_i128(column.value(row)))
                    .ok_or_else(|| arithmetic("the decimal mean coefficient sum overflowed"))?;
                count = count
                    .checked_add(1)
                    .ok_or_else(|| arithmetic("the mean row count cannot be represented"))?;
            }
        }
    }
    if count == 0 {
        return Ok(None);
    }
    let numerator = sum
        .checked_mul(multiplier)
        .ok_or_else(|| arithmetic("the decimal mean coefficient overflowed"))?;
    let count = i128::try_from(count)
        .map_err(|_| arithmetic("the mean row count cannot be represented"))
        .map(i256::from_i128)?;
    let coefficient = round_half_even(numerator, count)?;
    let coefficient = coefficient
        .to_i128()
        .ok_or_else(|| arithmetic("the decimal mean does not fit Decimal128(38, t)"))?;
    if coefficient.unsigned_abs() >= 10u128.pow(38) {
        return Err(arithmetic(
            "the decimal mean does not fit Decimal128(38, t)",
        ));
    }
    Ok(Some((coefficient, output_scale)))
}

/// The shared scalar mean scan over a pre-validated numeric column.
/// Null and NaN never compete; infinity is data the operation cannot
/// average rather than an ordinary candidate.
fn scan_mean(
    batches: &[RecordBatch],
    name: &str,
    filter: &[(String, String)],
) -> Result<(Option<MeanValue>, DataType), EvaluationError> {
    let table = validate_table(batches)?;
    let index =
        table
            .name_to_index
            .get(name)
            .copied()
            .ok_or_else(|| EvaluationError::UnknownColumn {
                name: name.to_string(),
            })?;
    let input_type = &table.field_types[index];
    let filter_indexes = bind_filter(&table, filter)?;
    match input_type {
        DataType::Float32 | DataType::Float64 => {
            return Ok((
                scan_float_mean(batches, index, filter, &filter_indexes)?.map(MeanValue::Float64),
                DataType::Float64,
            ));
        }
        DataType::Decimal128(precision, scale) if supported_decimal128(input_type) => {
            return Ok((
                scan_decimal_mean(batches, index, filter, &filter_indexes, *precision, *scale)?
                    .map(|(coefficient, scale)| MeanValue::Decimal128(coefficient, scale)),
                DataType::Decimal128(38, 38 - (*precision as i8 - *scale)),
            ));
        }
        DataType::Int64 => {}
        other => {
            return Err(EvaluationError::IncompatibleTypes {
                reason: format!("operation column {name:?} declares unsupported type {other}"),
            });
        }
    }

    let mut accumulator = IntegerMean { sum: 0, count: 0 };
    for batch in batches {
        let conditions = conditions(batch, filter, &filter_indexes)?;
        let column = batch
            .column(index)
            .as_any()
            .downcast_ref::<PrimitiveArray<Int64Type>>()
            .ok_or_else(|| EvaluationError::IncompatibleTypes {
                reason: "operation column data does not match its declared type".to_string(),
            })?;
        for row in 0..batch.num_rows() {
            if matches_filter(&conditions, row) && !column.is_null(row) {
                accumulator.add(column.value(row))?;
            }
        }
    }
    Ok((
        accumulator.finish()?.map(MeanValue::Float64),
        DataType::Float64,
    ))
}

fn mean_output(scan: (Option<MeanValue>, DataType)) -> (OutputValue, DataType) {
    let (value, data_type) = scan;
    let value = match value {
        None => OutputValue::Null,
        Some(MeanValue::Float64(value)) => OutputValue::Float64(value),
        Some(MeanValue::Decimal128(coefficient, scale)) => {
            OutputValue::Decimal128(coefficient, scale)
        }
    };
    (value, data_type)
}

/// Selects an internal rule scalar mean. Only public results use result capacity.
pub(crate) fn rule_scalar_mean(
    batches: &[RecordBatch],
    name: &str,
    filter: Vec<(String, String)>,
    budget: &Budget,
) -> Result<AggregateValue, EvaluationError> {
    let (value, data_type) = mean_output(scan_mean(batches, name, &filter)?);
    AggregateValue::from_owned_output(value, data_type, budget)
}

/// The arithmetic mean of the non-null values of an `Int64`, `Float32`,
/// `Float64`, or supported `Decimal128` column over `filter`-matching rows.
/// Integer and binary-float inputs return `OutputValue::Float64`; Decimal128
/// input returns `OutputValue::Decimal128` with precision 38 and scale
/// `38 - (p - s)` for input `Decimal128(p, s)`. Null and NaN never compete;
/// no candidate is `Null`. Infinite input or an unrepresentable finite mean
/// is an arithmetic error.
pub fn mean(
    batches: &[RecordBatch],
    name: &str,
    filter: Vec<(String, String)>,
    budget: &Budget,
) -> Result<AggregateValue, EvaluationError> {
    let (value, data_type) = mean_output(scan_mean(batches, name, &filter)?);
    scalar(value, data_type, budget)
}

/// The shared scalar extrema scan: the selected text — `""` for the
/// date kinds when no cell qualifies — is the only copy; `Max`
/// reports `Null` instead.
fn select_scalar(
    batches: &[RecordBatch],
    name: &str,
    filter: Vec<(String, String)>,
    budget: &Budget,
    kind: ExtremaKind,
) -> Result<AggregateValue, EvaluationError> {
    let (candidate, data_type) = select_scalar_candidate(batches, name, &filter, kind)?;
    match candidate {
        Some(Candidate::Text(text)) => owned_text(text, data_type, budget),
        Some(candidate) => scalar(candidate.into_output(|_| Ok(()))?, data_type, budget),
        None => scalar(kind.empty(), data_type, budget),
    }
}

/// Selects an internal rule scalar. Only public results use result capacity.
pub(crate) fn rule_scalar_extrema(
    batches: &[RecordBatch],
    name: &str,
    filter: Vec<(String, String)>,
    budget: &Budget,
    kind: ExtremaKind,
) -> Result<AggregateValue, EvaluationError> {
    let input_type = {
        let table = validate_table(batches)?;
        let index = kind.bind(&table, name)?;
        table.field_types[index].clone()
    };
    let (candidate, mut data_type) = select_scalar_candidate(batches, name, &filter, kind)?;
    if matches!(kind, ExtremaKind::Max) && input_type == DataType::Float32 {
        data_type = DataType::Float32;
    }
    let mut permit = budget.reserve_working(0)?;
    let value = match candidate {
        Some(candidate) => candidate.into_output(|len| permit.grow(len))?,
        None => kind.empty(),
    };
    Ok(AggregateValue {
        value,
        data_type,
        _permit: AggregatePermit::Working { _permit: permit },
    })
}

/// The earliest complete local calendar date in `name` over
/// `filter`-matching rows, as `OutputValue::Text` — `""` when no
/// cell qualifies. A cell qualifies when its `YYYY-MM-DD` prefix —
/// split at `T` or a space — is a real calendar date; partial dates,
/// impossible dates (year `0000` included), and nulls never
/// compete, and text after the date part is ignored. Fixed-width
/// ASCII dates compare chronologically byte-wise, so the candidates
/// stay borrowed until the single selected copy. `name` must
/// resolve to a `Utf8`/`LargeUtf8` column; `filter` is a
/// conjunction of byte-exact string equality tests — `""` an
/// ordinary match value — where a null cell never matches.
///
/// # Errors
///
/// Returns [`EvaluationError`] when the table shape is invalid,
/// `name` is missing or not a string column, a `filter` column is
/// missing or not `Utf8`/`LargeUtf8`, or the result reservation
/// exceeds `budget`'s limits.
pub fn min_date(
    batches: &[RecordBatch],
    name: &str,
    filter: Vec<(String, String)>,
    budget: &Budget,
) -> Result<AggregateValue, EvaluationError> {
    select_scalar(batches, name, filter, budget, ExtremaKind::MinDate)
}

/// The latest complete local calendar date in `name` over
/// `filter`-matching rows — the [`min_date`] scan with the reversed
/// comparison and the same `""` result when no cell qualifies.
///
/// # Errors
///
/// Returns [`EvaluationError`] under the same conditions as
/// [`min_date`].
pub fn max_date(
    batches: &[RecordBatch],
    name: &str,
    filter: Vec<(String, String)>,
    budget: &Budget,
) -> Result<AggregateValue, EvaluationError> {
    select_scalar(batches, name, filter, budget, ExtremaKind::MaxDate)
}

/// The greatest non-null value of `name` over `filter`-matching
/// rows, as a typed `OutputValue` — `Int64` for the signed widths,
/// `UInt64` for the unsigned, `Float64` for `Float32`/`Float64`
/// (converted after the native comparison, never cast for it), and
/// `Text` for `Utf8`/`LargeUtf8` comparing byte-wise with `""` an
/// ordinary value. `Null` reports no competing value — a `NaN`
/// never competes and infinities compare as ordinary numbers. Other
/// declared types are unadopted. `filter` follows [`min_date`]'s
/// conjunction.
///
/// # Errors
///
/// Returns [`EvaluationError`] when the table shape is invalid,
/// `name` is missing or declares an unadopted type, a `filter`
/// column is missing or not `Utf8`/`LargeUtf8`, or the result
/// reservation exceeds `budget`'s limits.
pub fn max(
    batches: &[RecordBatch],
    name: &str,
    filter: Vec<(String, String)>,
    budget: &Budget,
) -> Result<AggregateValue, EvaluationError> {
    select_scalar(batches, name, filter, budget, ExtremaKind::Max)
}

/// The smallest non-null `Int64`/`Float64` value of `name` over
/// `filter`-matching rows — NaN never competes and `Null` reports no
/// competing value. Other declared dtypes are rejected.
pub fn min(
    batches: &[RecordBatch],
    name: &str,
    filter: Vec<(String, String)>,
    budget: &Budget,
) -> Result<AggregateValue, EvaluationError> {
    select_scalar(batches, name, filter, budget, ExtremaKind::Min)
}

/// The study-day difference of two ISO date texts — the CDISC
/// `--DY` convention: `target` minus `reference` in days, `+1` when
/// `target` falls on or after `reference`. Each side parses
/// `YYYY`, `YYYY-MM`, or `YYYY-MM-DD` optionally followed by a
/// strict ISO time (the local date counts, never the UTC-adjusted
/// instant); the comparison truncates both dates to the coarser of
/// the two precisions before subtracting. `None` when either side
/// is absent or fails strict validation.
///
/// Reads no table.
pub fn dy(target: Option<&str>, reference: Option<&str>) -> Option<i64> {
    let (target, target_precision) = date::study_day_date(target?)?;
    let (reference, reference_precision) = date::study_day_date(reference?)?;
    let precision = target_precision.min(reference_precision);
    let truncate = |date: NaiveDate| match precision {
        4 => NaiveDate::from_ymd_opt(date.year(), 1, 1),
        7 => NaiveDate::from_ymd_opt(date.year(), date.month(), 1),
        _ => Some(date),
    };
    let difference = (truncate(target)? - truncate(reference)?).num_days();
    Some(if difference >= 0 {
        difference + 1
    } else {
        difference
    })
}
