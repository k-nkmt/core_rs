//! Shared Decimal128 validation, exact decimal comparison, canonical
//! text formatting, and YAML decimal-literal conversion.

use arrow_schema::DataType;

/// Whether `data_type` is a Decimal128 type core_rs accepts as numeric
/// input: precision 1 through 38 with a nonnegative scale no larger
/// than the precision.
pub(crate) fn supported_decimal128(data_type: &DataType) -> bool {
    match data_type {
        DataType::Decimal128(precision, scale) => {
            (1..=38).contains(precision)
                && *scale >= 0
                && *scale <= i8::try_from(*precision).unwrap_or(i8::MAX)
        }
        _ => false,
    }
}

/// Writes the canonical non-exponential decimal rendering of a
/// Decimal128 coefficient/scale pair: insignificant fractional zeroes
/// and a bare decimal point are removed, and zero renders as `0`.
pub(crate) fn format_decimal128(coefficient: i128, scale: i8, out: &mut String) {
    out.clear();
    if coefficient == 0 {
        out.push('0');
        return;
    }
    if coefficient < 0 {
        out.push('-');
    }
    let digits = coefficient.unsigned_abs().to_string();
    let scale = usize::try_from(scale).expect("supported Decimal128 scale is nonnegative");
    if scale == 0 {
        out.push_str(&digits);
        return;
    }
    let split = digits.len().saturating_sub(scale);
    if split == 0 {
        out.push_str("0.");
        for _ in 0..scale - digits.len() {
            out.push('0');
        }
        out.push_str(&digits);
    } else {
        out.push_str(&digits[..split]);
        out.push('.');
        out.push_str(&digits[split..]);
    }
    while out.ends_with('0') {
        out.pop();
    }
    if out.ends_with('.') {
        out.pop();
    }
}

/// One nonzero decimal magnitude in normalized scientific form:
/// `0.digits * 10^order`, with missing trailing digits read as zero.
#[derive(Clone, Copy)]
pub(crate) struct DecimalParts {
    negative: bool,
    order: i64,
    digits: [u8; 39],
    len: usize,
}

impl DecimalParts {
    /// Converts a Decimal128 coefficient/scale pair. Values outside the
    /// declared precision still compare mathematically; the type-level
    /// precision check is the caller's job.
    pub(crate) fn decimal128(coefficient: i128, scale: i8) -> Self {
        let mut value = coefficient.unsigned_abs();
        let mut digits = [0u8; 39];
        let mut len = digits.len();
        while value != 0 && len > 0 {
            len -= 1;
            digits[len] = (value % 10) as u8;
            value /= 10;
        }
        let used = digits.len() - len;
        digits.copy_within(len.., 0);
        Self::parts(coefficient < 0, used, i64::from(scale), &digits[..used])
    }

    /// Converts a signed integer as a scale-zero decimal.
    pub(crate) fn int64(value: i64) -> Self {
        Self::decimal128(i128::from(value), 0)
    }

    fn parts(negative: bool, len: usize, scale: i64, digits: &[u8]) -> Self {
        if len == 0 {
            return Self {
                negative: false,
                order: 0,
                digits: [0; 39],
                len: 0,
            };
        }
        let mut stored = [0u8; 39];
        stored[..len].copy_from_slice(digits);
        Self {
            negative,
            order: len as i64 - scale,
            digits: stored,
            len,
        }
    }

    fn sign(&self) -> i8 {
        if self.len == 0 {
            0
        } else if self.negative {
            -1
        } else {
            1
        }
    }
}

/// Compares two exact decimal magnitudes mathematically. Digit vectors
/// compare lexicographically with absent trailing digits read as zero,
/// so representations with different scales or trailing zeroes remain equal.
pub(crate) fn cmp_decimal_parts(left: &DecimalParts, right: &DecimalParts) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match left.sign().cmp(&right.sign()) {
        Ordering::Equal => {}
        ordering => return ordering,
    }
    if left.len == 0 {
        return Ordering::Equal;
    }
    let magnitude = left.order.cmp(&right.order).then_with(|| {
        let len = left.len.max(right.len);
        for index in 0..len {
            let a = left.digits.get(index).copied().unwrap_or(0);
            let b = right.digits.get(index).copied().unwrap_or(0);
            match a.cmp(&b) {
                Ordering::Equal => {}
                ordering => return ordering,
            }
        }
        Ordering::Equal
    });
    if left.negative {
        magnitude.reverse()
    } else {
        magnitude
    }
}

/// Parses a Define-XML `CheckValue` as the exact Decimal128 coefficient
/// of a target `(precision, scale)` type. Decimal and exponent notation
/// are interpreted mathematically; values are accepted only when the
/// target scale represents them losslessly and the coefficient fits the
/// precision. No rounding is applied.
pub(crate) fn parse_decimal128_for_target(text: &str, precision: u8, scale: i8) -> Option<i128> {
    if scale < 0 || scale > i8::try_from(precision).ok()? {
        return None;
    }
    let (negative, rest) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let exponent_at = rest.find(['e', 'E']);
    let (mantissa, exponent_text) = match exponent_at {
        Some(index) => (&rest[..index], &rest[index + 1..]),
        None => (rest, ""),
    };
    if mantissa.find(['e', 'E']).is_some() {
        return None;
    }
    let exponent = if exponent_at.is_some() {
        exponent_text.parse::<i64>().ok()?
    } else {
        0
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if mantissa.matches('.').count() > 1
        || (whole.is_empty() && fraction.is_empty())
        || !whole.bytes().all(|byte| byte.is_ascii_digit())
        || !fraction.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let mut digits = String::with_capacity(whole.len() + fraction.len());
    digits.push_str(whole);
    digits.push_str(fraction);
    let digits = digits.trim_start_matches('0');
    if digits.is_empty() {
        return Some(0);
    }
    let shift = exponent
        .checked_add(i64::from(scale))?
        .checked_sub(i64::try_from(fraction.len()).ok()?)?;
    let mut coefficient_text = digits.to_string();
    if shift >= 0 {
        let shifted_digits = i64::try_from(coefficient_text.len())
            .ok()?
            .checked_add(shift)?;
        if shifted_digits > i64::from(precision) {
            return None;
        }
        let shift = usize::try_from(shift).ok()?;
        coefficient_text.reserve(shift);
        for _ in 0..shift {
            coefficient_text.push('0');
        }
    } else {
        let remove = usize::try_from(shift.checked_neg()?).ok()?;
        if remove >= coefficient_text.len() {
            return None;
        }
        let split = coefficient_text.len() - remove;
        if coefficient_text[split..].bytes().any(|byte| byte != b'0') {
            return None;
        }
        coefficient_text.truncate(split);
        coefficient_text = coefficient_text.trim_start_matches('0').to_string();
        if coefficient_text.is_empty() {
            return Some(0);
        }
    }
    if coefficient_text.len() > usize::from(precision) {
        return None;
    }
    let magnitude = coefficient_text.parse::<i128>().ok()?;
    Some(if negative { -magnitude } else { magnitude })
}

/// The exact Decimal128 representation of a finite YAML decimal/exponent
/// literal, when Decimal128 can represent it at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct YamlDecimalLiteral {
    pub(crate) coefficient: i128,
    pub(crate) precision: u8,
    pub(crate) scale: i8,
}

/// Parses the YAML 1.2 core decimal/exponent float shape into its exact
/// coefficient and scale. Leading zeroes do not count toward precision;
/// fractional trailing zeroes remain part of the coefficient and scale
/// when that original representation fits. If it does not fit, insignificant
/// fractional zeroes are removed once before deciding whether any Decimal128
/// precision and scale can represent the same exact value. Returns `None`
/// when the shape is malformed or no such representation exists.
pub(crate) fn parse_yaml_decimal128_literal(text: &str) -> Option<YamlDecimalLiteral> {
    let negative = text.starts_with('-');
    let rest = text.strip_prefix(['-', '+']).unwrap_or(text);
    let (mantissa, exponent) = match rest.find(['e', 'E']) {
        Some(index) => (&rest[..index], &rest[index + 1..]),
        None => (rest, "0"),
    };
    let exponent = exponent.parse::<i64>().ok()?;
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if whole.is_empty() && fraction.is_empty() {
        return None;
    }
    if !whole.bytes().all(|b| b.is_ascii_digit()) || !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }

    let mut digits = String::with_capacity(whole.len() + fraction.len());
    digits.push_str(whole);
    digits.push_str(fraction);
    let zero_value = digits.bytes().all(|byte| byte == b'0');
    let fractional_len = fraction.len() as i64;
    let mut scale = fractional_len.checked_sub(exponent)?;
    let mut significant = digits.trim_start_matches('0').to_string();
    if significant.is_empty() {
        significant.push('0');
    }
    if scale < 0 {
        let zeros = scale.checked_neg()?;
        if zeros > 38 {
            if !zero_value {
                return None;
            }
        } else {
            let zeros = usize::try_from(zeros).ok()?;
            significant.reserve(zeros);
            for _ in 0..zeros {
                significant.push('0');
            }
        }
        scale = 0;
    }

    fn valid_representation(significant: &str, scale: i64) -> bool {
        if !(0..=38).contains(&scale) {
            return false;
        }
        let coefficient_digits = if significant.bytes().all(|byte| byte == b'0') {
            1
        } else {
            significant.len()
        };
        coefficient_digits.max(scale as usize) <= 38
    }

    if !valid_representation(&significant, scale) {
        if zero_value {
            significant = "0".to_string();
            scale = 0;
        } else {
            while scale > 0 && significant.ends_with('0') {
                significant.pop();
                scale -= 1;
            }
        }
    }
    if !valid_representation(&significant, scale) {
        return None;
    }

    let coefficient = significant.parse::<i128>().ok()?;
    let coefficient = if negative { -coefficient } else { coefficient };
    let scale_u8 = u8::try_from(scale).ok()?;
    let coefficient_digits = if coefficient == 0 {
        1
    } else {
        significant.len()
    };
    let precision = coefficient_digits.max(usize::from(scale_u8));
    Some(YamlDecimalLiteral {
        coefficient,
        precision: precision as u8,
        scale: scale as i8,
    })
}

#[cfg(test)]
#[path = "decimal_tests.rs"]
mod tests;
