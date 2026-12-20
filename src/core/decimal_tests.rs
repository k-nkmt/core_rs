use super::*;

#[test]
fn decimal_parts_compare_scale_and_sign_exactly() {
    let cases = [
        ((12, 1), (120, 2), std::cmp::Ordering::Equal),
        ((12, 1), (119, 2), std::cmp::Ordering::Greater),
        ((-12, 1), (-119, 2), std::cmp::Ordering::Less),
        ((1, 3), (999, 4), std::cmp::Ordering::Less),
    ];
    for ((left, left_scale), (right, right_scale), expected) in cases {
        let left = DecimalParts::decimal128(left, left_scale);
        let right = DecimalParts::decimal128(right, right_scale);
        let ordering = cmp_decimal_parts(&left, &right);
        assert_eq!(ordering, expected);
    }
}

#[test]
fn yaml_decimal_literal_preserves_significant_scale() {
    assert_eq!(
        parse_yaml_decimal128_literal("0.125"),
        Some(YamlDecimalLiteral {
            coefficient: 125,
            precision: 3,
            scale: 3,
        })
    );
    assert_eq!(
        parse_yaml_decimal128_literal("1000.0"),
        Some(YamlDecimalLiteral {
            coefficient: 10000,
            precision: 5,
            scale: 1,
        })
    );
    assert_eq!(
        parse_yaml_decimal128_literal("1e2"),
        Some(YamlDecimalLiteral {
            coefficient: 100,
            precision: 3,
            scale: 0,
        })
    );
    assert_eq!(
        parse_yaml_decimal128_literal("1.000000000000000001"),
        Some(YamlDecimalLiteral {
            coefficient: 1000000000000000001,
            precision: 19,
            scale: 18,
        })
    );
    assert_eq!(parse_yaml_decimal128_literal("1e40"), None);
    assert_eq!(parse_yaml_decimal128_literal("1e-39"), None);
}

#[test]
fn yaml_decimal_literal_trims_only_unrepresentable_trailing_zeroes() {
    assert_eq!(
        parse_yaml_decimal128_literal(&format!("1.{}", "0".repeat(40))),
        Some(YamlDecimalLiteral {
            coefficient: 1,
            precision: 1,
            scale: 0,
        })
    );
    assert_eq!(
        parse_yaml_decimal128_literal("0e-40"),
        Some(YamlDecimalLiteral {
            coefficient: 0,
            precision: 1,
            scale: 0,
        })
    );
    assert_eq!(parse_yaml_decimal128_literal("1e-39"), None);
}

#[test]
fn define_decimal_literal_checks_shifted_width_before_materializing_zeroes() {
    assert_eq!(
        parse_decimal128_for_target("1e37", 38, 0),
        Some(10i128.pow(37))
    );
    assert_eq!(parse_decimal128_for_target("1e38", 38, 0), None);
    assert_eq!(
        parse_decimal128_for_target("1e1000000000000000000", 38, 0),
        None
    );
}
