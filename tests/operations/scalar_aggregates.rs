//! Standalone scalar aggregations: `min_date`/`max_date` complete
//! local calendar dates, `max` over the numeric and text types, and
//! the `dy` study-day difference — evaluated directly against
//! caller-supplied record batches.

use crate::common::{batch, schema};
use arrow_array::{
    ArrayRef, Decimal128Array, Float32Array, Float64Array, Int8Array, Int64Array, RecordBatch,
    StringArray, UInt64Array,
};
use arrow_schema::DataType;
use core_rs::{Budget, EvaluationError, OutputValue, operations};
use std::sync::Arc;

fn strings(values: &[Option<&str>]) -> ArrayRef {
    Arc::new(StringArray::from(values.to_vec()))
}

fn columns(types: &[(&str, DataType)], columns: Vec<(&str, ArrayRef)>) -> Vec<RecordBatch> {
    vec![batch(
        schema(
            &types
                .iter()
                .map(|(name, data_type)| (*name, data_type.clone(), true))
                .collect::<Vec<_>>(),
        ),
        columns,
    )]
}

fn filter(conditions: &[(&str, &str)]) -> Vec<(String, String)> {
    conditions
        .iter()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect()
}

fn dtc_batches() -> Vec<RecordBatch> {
    columns(
        &[("DTC", DataType::Utf8)],
        vec![(
            "DTC",
            strings(&[
                None,
                Some("2020-02"),
                Some("2019-02-29"),
                Some("2020-02-29T23:30-05:00"),
                Some("2021-02-03 invalid time ignored"),
                Some("0000-01-01"),
            ]),
        )],
    )
}

#[test]
fn min_and_max_date_select_the_complete_calendar_dates() {
    // Only the two real complete dates compete: "2020-02" is partial,
    // "2019-02-29" and "0000-01-01" impossible, and the trailing text
    // of the datetime forms does not disqualify their date prefixes.
    let batches = dtc_batches();
    let min = operations::min_date(&batches, "DTC", vec![], &Budget::default()).unwrap();
    assert_eq!(min.value(), &OutputValue::Text("2020-02-29".to_string()));
    let max = operations::max_date(&batches, "DTC", vec![], &Budget::default()).unwrap();
    assert_eq!(max.value(), &OutputValue::Text("2021-02-03".to_string()));
}

#[test]
fn min_date_honors_the_filter_conjunction() {
    let batches = columns(
        &[("DTC", DataType::Utf8), ("KIND", DataType::Utf8)],
        vec![
            (
                "DTC",
                strings(&[Some("2020-01-05"), Some("2019-12-30"), Some("2020-03-01")]),
            ),
            ("KIND", strings(&[Some("x"), Some("y"), Some("x")])),
        ],
    );
    let min = operations::min_date(
        &batches,
        "DTC",
        filter(&[("KIND", "x")]),
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(min.value(), &OutputValue::Text("2020-01-05".to_string()));
    // An empty filter value is byte-exact too: it matches the empty
    // cells, never the null one.
    let batches = columns(
        &[("DTC", DataType::Utf8), ("KIND", DataType::Utf8)],
        vec![
            ("DTC", strings(&[Some("2020-01-05"), Some("2019-12-30")])),
            ("KIND", strings(&[Some(""), None])),
        ],
    );
    let max =
        operations::max_date(&batches, "DTC", filter(&[("KIND", "")]), &Budget::default()).unwrap();
    assert_eq!(max.value(), &OutputValue::Text("2020-01-05".to_string()));
}

#[test]
fn no_valid_date_is_an_empty_text_result() {
    let schema = schema(&[("DTC", DataType::Utf8, true)]);
    let zero_rows = vec![RecordBatch::new_empty(schema)];
    let result = operations::min_date(&zero_rows, "DTC", vec![], &Budget::default()).unwrap();
    assert_eq!(result.value(), &OutputValue::Text(String::new()));

    let batches = columns(
        &[("DTC", DataType::Utf8)],
        vec![("DTC", strings(&[None, Some("2020-02"), Some("not a date")]))],
    );
    let result = operations::max_date(&batches, "DTC", vec![], &Budget::default()).unwrap();
    assert_eq!(result.value(), &OutputValue::Text(String::new()));
}

#[test]
fn date_aggregation_validates_binding_before_scan() {
    let schema = schema(&[("N", DataType::Int64, true)]);
    let zero_rows = vec![RecordBatch::new_empty(schema)];
    let error = operations::min_date(&zero_rows, "DTC", vec![], &Budget::default()).unwrap_err();
    assert!(matches!(error, EvaluationError::UnknownColumn { .. }));
    let error = operations::max_date(&zero_rows, "N", vec![], &Budget::default()).unwrap_err();
    assert!(matches!(error, EvaluationError::IncompatibleTypes { .. }));

    let batches = dtc_batches();
    let error = operations::min_date(
        &batches,
        "DTC",
        filter(&[("MISSING", "x")]),
        &Budget::default(),
    )
    .unwrap_err();
    assert!(matches!(error, EvaluationError::UnknownColumn { .. }));
}

#[test]
fn max_compares_integers_natively() {
    // UInt64 beyond the Int64 range stays exact — no f64 detour.
    let batches = columns(
        &[("V", DataType::UInt64)],
        vec![(
            "V",
            Arc::new(UInt64Array::from(vec![(1 << 63) + 1, (1 << 63) + 2])),
        )],
    );
    let result = operations::max(&batches, "V", vec![], &Budget::default()).unwrap();
    assert_eq!(result.value(), &OutputValue::UInt64((1 << 63) + 2));

    let batches = columns(
        &[("V", DataType::Int64)],
        vec![("V", Arc::new(Int64Array::from(vec![-5, 0, -3])))],
    );
    let result = operations::max(&batches, "V", vec![], &Budget::default()).unwrap();
    assert_eq!(result.value(), &OutputValue::Int64(0));

    let batches = columns(
        &[("V", DataType::Int8)],
        vec![("V", Arc::new(Int8Array::from(vec![3, 7, 7])))],
    );
    let result = operations::max(&batches, "V", vec![], &Budget::default()).unwrap();
    assert_eq!(result.value(), &OutputValue::Int64(7));
}

#[test]
fn max_on_text_compares_byte_order() {
    // "2025-2" sorts after "2025-10" byte-wise — this is a text
    // maximum, not a date comparison.
    let batches = columns(
        &[("V", DataType::LargeUtf8)],
        vec![(
            "V",
            Arc::new(arrow_array::LargeStringArray::from(vec![
                Some("2025-2"),
                Some("2025-10"),
                Some(""),
                None,
            ])),
        )],
    );
    let result = operations::max(&batches, "V", vec![], &Budget::default()).unwrap();
    assert_eq!(result.value(), &OutputValue::Text("2025-2".to_string()));
}

#[test]
fn max_numeric_edge_cases() {
    // NaN never competes; infinity is an ordinary number.
    let batches = columns(
        &[("V", DataType::Float64)],
        vec![(
            "V",
            Arc::new(Float64Array::from(vec![
                Some(f64::NAN),
                Some(1.5),
                Some(f64::INFINITY),
                None,
            ])),
        )],
    );
    let result = operations::max(&batches, "V", vec![], &Budget::default()).unwrap();
    assert_eq!(result.value(), &OutputValue::Float64(f64::INFINITY));

    // Float32 widens to Float64 after comparing as f32.
    let batches = columns(
        &[("V", DataType::Float32)],
        vec![("V", Arc::new(Float32Array::from(vec![1.5, 2.25])))],
    );
    let result = operations::max(&batches, "V", vec![], &Budget::default()).unwrap();
    assert_eq!(result.value(), &OutputValue::Float64(2.25));

    // All null / all NaN / zero rows report Null — not a zero or "".
    let batches = columns(
        &[("V", DataType::Float64)],
        vec![(
            "V",
            Arc::new(Float64Array::from(vec![Some(f64::NAN), None])),
        )],
    );
    let result = operations::max(&batches, "V", vec![], &Budget::default()).unwrap();
    assert_eq!(result.value(), &OutputValue::Null);

    let zero_rows = vec![RecordBatch::new_empty(schema(&[(
        "V",
        DataType::Int64,
        true,
    )]))];
    let result = operations::max(&zero_rows, "V", vec![], &Budget::default()).unwrap();
    assert_eq!(result.value(), &OutputValue::Null);
}

#[test]
fn max_validates_binding_before_scan() {
    // An unadopted declared type reports IncompatibleTypes even on a
    // typed zero-row table.
    let zero_rows = vec![RecordBatch::new_empty(schema(&[(
        "V",
        DataType::Boolean,
        true,
    )]))];
    let error = operations::max(&zero_rows, "V", vec![], &Budget::default()).unwrap_err();
    assert!(matches!(error, EvaluationError::IncompatibleTypes { .. }));

    let batches = columns(
        &[("V", DataType::Int64)],
        vec![("V", Arc::new(Int64Array::from(vec![1])))],
    );
    let error = operations::max(&batches, "MISSING", vec![], &Budget::default()).unwrap_err();
    assert!(matches!(error, EvaluationError::UnknownColumn { .. }));
}

#[test]
fn max_filter_and_reservation() {
    let batches = columns(
        &[("V", DataType::Utf8), ("KIND", DataType::Utf8)],
        vec![
            ("V", strings(&[Some("a"), Some("zz"), Some("b")])),
            ("KIND", strings(&[Some("x"), Some("y"), Some("x")])),
        ],
    );
    let result =
        operations::max(&batches, "V", filter(&[("KIND", "x")]), &Budget::default()).unwrap();
    assert_eq!(result.value(), &OutputValue::Text("b".to_string()));

    // The owned text result holds a result-set reservation: a cap
    // smaller than the payload fails before the copy, and the usage
    // is released.
    let budget = Budget::new(None, Some(10));
    let batches = columns(
        &[("V", DataType::Utf8)],
        vec![("V", strings(&[Some("a much longer value")]))],
    );
    let error = operations::max(&batches, "V", vec![], &budget).unwrap_err();
    assert!(matches!(error, EvaluationError::CapacityExceeded { .. }));
    assert_eq!(budget.usage().1, 0);
}

#[test]
fn mean_averages_integers_as_float64() {
    let batches = columns(
        &[("V", DataType::Int64), ("KIND", DataType::Utf8)],
        vec![
            (
                "V",
                Arc::new(Int64Array::from(vec![Some(2), Some(3), None])),
            ),
            ("KIND", strings(&[Some("x"), Some("x"), Some("y")])),
        ],
    );
    let result = operations::mean(&batches, "V", vec![], &Budget::default()).unwrap();
    assert_eq!(result.value(), &OutputValue::Float64(2.5));
    let result =
        operations::mean(&batches, "V", filter(&[("KIND", "x")]), &Budget::default()).unwrap();
    assert_eq!(result.value(), &OutputValue::Float64(2.5));

    let zero_rows = vec![RecordBatch::new_empty(schema(&[(
        "V",
        DataType::Int64,
        true,
    )]))];
    let result = operations::mean(&zero_rows, "V", vec![], &Budget::default()).unwrap();
    assert_eq!(result.value(), &OutputValue::Null);

    let batches = columns(
        &[("V", DataType::UInt64)],
        vec![("V", Arc::new(UInt64Array::from(vec![1])))],
    );
    let error = operations::mean(&batches, "V", vec![], &Budget::default()).unwrap_err();
    assert!(matches!(error, EvaluationError::IncompatibleTypes { .. }));
}

#[test]
fn min_reads_float32_and_decimal_extrema() {
    let batches = columns(
        &[("V", DataType::Float32)],
        vec![(
            "V",
            Arc::new(Float32Array::from(vec![
                Some(2.5),
                Some(0.1),
                None,
                Some(f32::NAN),
            ])),
        )],
    );
    let result = operations::min(&batches, "V", vec![], &Budget::default()).unwrap();
    assert_eq!(result.value(), &OutputValue::Float64(f64::from(0.1f32)));

    let batches = columns(
        &[("V", DataType::Decimal128(10, 2))],
        vec![(
            "V",
            Arc::new(
                Decimal128Array::from(vec![Some(250), Some(-125), None, Some(0)])
                    .with_precision_and_scale(10, 2)
                    .unwrap(),
            ),
        )],
    );
    let result = operations::min(&batches, "V", vec![], &Budget::default()).unwrap();
    assert_eq!(result.value(), &OutputValue::Decimal128(-125, 2));

    let zero_rows = vec![RecordBatch::new_empty(schema(&[(
        "V",
        DataType::Decimal128(10, 2),
        true,
    )]))];
    let result = operations::min(&zero_rows, "V", vec![], &Budget::default()).unwrap();
    assert_eq!(result.value(), &OutputValue::Null);
}

#[test]
fn mean_averages_float32_by_exact_widening() {
    let batches = columns(
        &[("V", DataType::Float32)],
        vec![(
            "V",
            Arc::new(Float32Array::from(vec![Some(0.1), Some(0.1), Some(0.1)])),
        )],
    );
    let result = operations::mean(&batches, "V", vec![], &Budget::default()).unwrap();
    assert_eq!(result.value(), &OutputValue::Float64(f64::from(0.1f32)));
}

#[test]
fn decimal_mean_uses_output_scale_and_rounds_half_even_once() {
    let decimal = |values: Vec<Option<i128>>, precision, scale| {
        columns(
            &[("V", DataType::Decimal128(precision, scale))],
            vec![(
                "V",
                Arc::new(
                    Decimal128Array::from(values)
                        .with_precision_and_scale(precision, scale)
                        .unwrap(),
                ),
            )],
        )
    };

    let batches = decimal(vec![Some(10), Some(11)], 5, 2);
    let result = operations::mean(&batches, "V", vec![], &Budget::default()).unwrap();
    assert_eq!(
        result.value(),
        &OutputValue::Decimal128(10500000000000000000000000000000000, 35)
    );

    for (values, expected) in [
        (vec![Some(0), Some(1)], 0),
        (vec![Some(1), Some(2)], 2),
        (vec![Some(2), Some(3)], 2),
        (vec![Some(-1), Some(-2)], -2),
    ] {
        let batches = decimal(values, 38, 0);
        let result = operations::mean(&batches, "V", vec![], &Budget::default()).unwrap();
        assert_eq!(result.value(), &OutputValue::Decimal128(expected, 0));
    }

    let batches = decimal(vec![None], 5, 2);
    let result = operations::mean(&batches, "V", vec![], &Budget::default()).unwrap();
    assert_eq!(result.value(), &OutputValue::Null);
}

#[test]
fn decimal_mean_scale18_cancellation_and_sum_overflow_edges() {
    let decimal = |values: Vec<Option<i128>>, precision, scale| {
        columns(
            &[("V", DataType::Decimal128(precision, scale))],
            vec![(
                "V",
                Arc::new(
                    Decimal128Array::from(values)
                        .with_precision_and_scale(precision, scale)
                        .unwrap(),
                ),
            )],
        )
    };

    // At output scale 18, the true mean of 1e-18 and 2e-18 is exactly
    // half-way between 1e-18 and 2e-18; ties-to-even selects 2e-18.
    let batches = decimal(vec![Some(1), Some(2)], 38, 18);
    let result = operations::mean(&batches, "V", vec![], &Budget::default()).unwrap();
    assert_eq!(result.value(), &OutputValue::Decimal128(2, 18));

    let batches = decimal(vec![Some(1), Some(-1), None], 38, 18);
    let result = operations::mean(&batches, "V", vec![], &Budget::default()).unwrap();
    assert_eq!(result.value(), &OutputValue::Decimal128(0, 18));

    let maximum = 10i128.pow(38) - 1;
    let batches = decimal(vec![Some(maximum), Some(maximum)], 38, 0);
    let result = operations::mean(&batches, "V", vec![], &Budget::default()).unwrap();
    assert_eq!(result.value(), &OutputValue::Decimal128(maximum, 0));

    // The intermediate scaled sum is wider than the Decimal128 result:
    // 18 * 10^37 does not fit i128, while the representable mean does.
    let batches = decimal(vec![Some(9), Some(9)], 1, 0);
    let result = operations::mean(&batches, "V", vec![], &Budget::default()).unwrap();
    assert_eq!(
        result.value(),
        &OutputValue::Decimal128(9i128 * 10i128.pow(37), 37)
    );
}

#[test]
fn mean_excludes_nan_and_rejects_infinity() {
    let batches = columns(
        &[("V", DataType::Float64)],
        vec![(
            "V",
            Arc::new(Float64Array::from(vec![
                Some(f64::NAN),
                Some(2.5),
                None,
                Some(3.5),
            ])),
        )],
    );
    let result = operations::mean(&batches, "V", vec![], &Budget::default()).unwrap();
    assert_eq!(result.value(), &OutputValue::Float64(3.0));

    for infinity in [f64::INFINITY, f64::NEG_INFINITY] {
        let batches = columns(
            &[("V", DataType::Float64)],
            vec![("V", Arc::new(Float64Array::from(vec![infinity])))],
        );
        let error = operations::mean(&batches, "V", vec![], &Budget::default()).unwrap_err();
        assert!(matches!(error, EvaluationError::Arithmetic { .. }));
    }
}

#[test]
fn mean_preserves_small_terms_through_cancellation_independent_of_order() {
    for values in [vec![1e16, 1.0, -1e16], vec![1e16, -1e16, 1.0]] {
        let batches = columns(
            &[("V", DataType::Float64)],
            vec![("V", Arc::new(Float64Array::from(values)))],
        );
        let result = operations::mean(&batches, "V", vec![], &Budget::default()).unwrap();
        let OutputValue::Float64(mean) = result.value() else {
            panic!("mean must be a Float64");
        };
        assert!((mean - 1.0 / 3.0).abs() < 1e-15, "mean was {mean}");
    }
}

#[test]
fn mean_preserves_exact_zero_and_the_finite_boundary() {
    let batches = columns(
        &[("V", DataType::Float64)],
        vec![("V", Arc::new(Float64Array::from(vec![1.0, 2.0, -3.0])))],
    );
    let result = operations::mean(&batches, "V", vec![], &Budget::default()).unwrap();
    assert_eq!(result.value(), &OutputValue::Float64(0.0));

    let batches = columns(
        &[("V", DataType::Float64)],
        vec![("V", Arc::new(Float64Array::from(vec![f64::MAX; 11])))],
    );
    let result = operations::mean(&batches, "V", vec![], &Budget::default()).unwrap();
    assert_eq!(result.value(), &OutputValue::Float64(f64::MAX));
}

#[test]
fn identical_float_inputs_have_their_exact_mean() {
    for (value, count) in [(0.1, 3), (f64::MAX, 5)] {
        let batches = columns(
            &[("V", DataType::Float64)],
            vec![("V", Arc::new(Float64Array::from(vec![value; count])))],
        );
        let result = operations::mean(&batches, "V", vec![], &Budget::default()).unwrap();
        assert_eq!(result.value(), &OutputValue::Float64(value));
    }
}

#[test]
fn mean_scans_multiple_batches_without_overflowing_the_total() {
    let schema = schema(&[("V", DataType::Float64, true)]);
    let batches = vec![
        batch(
            schema.clone(),
            vec![("V", Arc::new(Float64Array::from(vec![1e308])) as ArrayRef)],
        ),
        batch(
            schema,
            vec![("V", Arc::new(Float64Array::from(vec![1e308])) as ArrayRef)],
        ),
    ];
    let result = operations::mean(&batches, "V", vec![], &Budget::default()).unwrap();
    assert_eq!(result.value(), &OutputValue::Float64(1e308));
}

#[test]
fn dy_computes_study_days() {
    // Same day is day 1; a prior target counts back from 0.
    assert_eq!(
        operations::dy(Some("2020-01-01"), Some("2020-01-01")),
        Some(1)
    );
    assert_eq!(
        operations::dy(Some("2019-12-31"), Some("2020-01-01")),
        Some(-1)
    );
    // Leap-year day count.
    assert_eq!(
        operations::dy(Some("2020-03-01"), Some("2020-02-28")),
        Some(3)
    );
    // Precision: year vs full in the same year truncates both to
    // Jan 1 -> day 1; month vs full counts month starts.
    assert_eq!(operations::dy(Some("2020"), Some("2020-06-15")), Some(1));
    assert_eq!(
        operations::dy(Some("2020-02"), Some("2020-01-15")),
        Some(32)
    );
    // Times and offsets choose the local calendar date — compact
    // `±HHMM` included — never the UTC-adjusted instant.
    assert_eq!(
        operations::dy(Some("2020-02-29T23:30-05:00"), Some("2020-02-28")),
        Some(2)
    );
    assert_eq!(
        operations::dy(Some("2020-02-29T23:30-0500"), Some("2020-02-29")),
        Some(1)
    );
    assert_eq!(
        operations::dy(Some("2020-02-29 23:30Z"), Some("2020-02-29")),
        Some(1)
    );
    // Absent, impossible, partial-short-of-year, or malformed input.
    assert_eq!(operations::dy(None, Some("2020-01-01")), None);
    assert_eq!(operations::dy(Some("2020-02-30"), Some("2020-01-01")), None);
    assert_eq!(operations::dy(Some("202"), Some("2020-01-01")), None);
    assert_eq!(
        operations::dy(Some("2020-02-29T99:00"), Some("2020-01-01")),
        None
    );
}
