//! Composite-key grouped aggregations: `grouped_record_count_by` and
//! `grouped_distinct_by` over ordered, typed key tuples — `Text` and
//! `Int64` parts stay distinct, a `Null` part is not `""`, and every
//! observed key keeps a group even when no row passes the filter.

use crate::common::{batch, decimal128, float32, int64, large_utf8, schema, utf8};
use arrow_array::{ArrayRef, RecordBatch, UInt64Array};
use arrow_schema::DataType;
use core_rs::operations::{
    GroupKeyPart, GroupedValues, grouped_distinct_by, grouped_max_by, grouped_max_date_by,
    grouped_min_date_by, grouped_record_count_by,
};
use core_rs::{Budget, CapacityResource, EvaluationError, OutputValue};
use std::sync::Arc;

fn visit_batches() -> Vec<RecordBatch> {
    let fields = schema(&[
        ("SUBJ", DataType::Utf8, true),
        ("VISIT", DataType::Int64, true),
        ("F", DataType::Utf8, true),
        ("VAL", DataType::Utf8, true),
        ("DTC", DataType::Utf8, true),
    ]);
    vec![
        batch(
            fields.clone(),
            vec![
                (
                    "SUBJ",
                    utf8(&[Some("A"), Some("A"), Some("A"), Some(""), None]),
                ),
                (
                    "VISIT",
                    int64(&[Some(1), Some(1), Some(2), Some(1), Some(1)]),
                ),
                (
                    "F",
                    utf8(&[Some("x"), Some("x"), Some("x"), Some("y"), Some("x")]),
                ),
                (
                    "VAL",
                    utf8(&[Some("z"), Some("a"), Some("z"), None, Some("nonempty")]),
                ),
                (
                    "DTC",
                    utf8(&[
                        Some("2020-02-29T23:30-05:00"),
                        Some("2021-02-03 invalid time ignored"),
                        Some("2020-02"),
                        Some("2020-01-01"),
                        Some("2022-05-20"),
                    ]),
                ),
            ],
        ),
        batch(
            fields,
            vec![
                ("SUBJ", utf8(&[Some("A"), Some("A"), None])),
                ("VISIT", int64(&[Some(1), Some(2), Some(1)])),
                ("F", utf8(&[Some("x"), Some("y"), Some("x")])),
                ("VAL", utf8(&[Some("z"), Some("other"), Some("cross")])),
                (
                    "DTC",
                    utf8(&[Some("0000-01-01"), Some("2020-06-15"), Some("2019-06-15")]),
                ),
            ],
        ),
    ]
}

fn filter_x() -> Vec<(String, String)> {
    vec![("F".to_string(), "x".to_string())]
}

fn group<'s>(
    values: &'s GroupedValues<'_, Vec<&str>>,
    key: &[GroupKeyPart<'s>],
) -> Option<&'s [&'s str]> {
    values.get(key).map(Vec::as_slice)
}

#[test]
fn record_count_by_counts_composite_typed_keys_across_batches() {
    let batches = visit_batches();
    let counts = grouped_record_count_by(
        &batches,
        None,
        &["SUBJ", "VISIT"],
        filter_x(),
        &Budget::default(),
    )
    .unwrap();
    use GroupKeyPart::{Int64, Null, Text};
    // (A,1) matches three F=x rows across both batches; (A,2) only
    // the first batch's; the "" and null subjects keep their own
    // groups — ("",1) exists with 0 because its row fails the filter.
    assert_eq!(counts.get(&[Text("A"), Int64(1)]), Some(&3));
    assert_eq!(counts.get(&[Text("A"), Int64(2)]), Some(&1));
    assert_eq!(counts.get(&[Text(""), Int64(1)]), Some(&0));
    assert_eq!(counts.get(&[Null, Int64(1)]), Some(&2));
    // Key tuples never observed — including a transposed key and a
    // Text "1" where the column holds Int64 1 — have no group.
    assert_eq!(counts.get(&[Text("B"), Int64(1)]), None);
    assert_eq!(counts.get(&[Int64(1), Text("A")]), None);
    assert_eq!(counts.get(&[Text("A"), Text("1")]), None);
    assert_eq!(counts.iter().count(), 4);
}

#[test]
fn distinct_by_collects_sorted_borrowed_sets_per_group() {
    let batches = visit_batches();
    let values = grouped_distinct_by(
        &batches,
        "VAL",
        &["SUBJ", "VISIT"],
        filter_x(),
        &Budget::default(),
    )
    .unwrap();
    use GroupKeyPart::{Int64, Null, Text};
    assert_eq!(
        group(&values, &[Text("A"), Int64(1)]),
        Some(&["a", "z"][..])
    );
    assert_eq!(group(&values, &[Text("A"), Int64(2)]), Some(&["z"][..]));
    assert_eq!(group(&values, &[Text(""), Int64(1)]), Some(&[][..]));
    assert_eq!(
        group(&values, &[Null, Int64(1)]),
        Some(&["cross", "nonempty"][..])
    );
    assert_eq!(group(&values, &[Text("A"), Int64(3)]), None);
    assert_eq!(values.iter().count(), 4);
}

#[test]
fn unfiltered_groups_count_every_row_and_key_part() {
    let batches = visit_batches();
    let counts = grouped_record_count_by(
        &batches,
        None,
        &["SUBJ", "VISIT"],
        vec![],
        &Budget::default(),
    )
    .unwrap();
    use GroupKeyPart::{Int64, Null, Text};
    assert_eq!(counts.get(&[Text("A"), Int64(1)]), Some(&3));
    assert_eq!(counts.get(&[Text("A"), Int64(2)]), Some(&2));
    assert_eq!(counts.get(&[Text(""), Int64(1)]), Some(&1));
    assert_eq!(counts.get(&[Null, Int64(1)]), Some(&2));

    let values = grouped_distinct_by(
        &batches,
        "VAL",
        &["SUBJ", "VISIT"],
        vec![],
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(
        group(&values, &[Text("A"), Int64(1)]),
        Some(&["a", "z"][..])
    );
    assert_eq!(
        group(&values, &[Text("A"), Int64(2)]),
        Some(&["other", "z"][..])
    );
    // ("",1) contributes only a null value: the group stays, empty.
    assert_eq!(group(&values, &[Text(""), Int64(1)]), Some(&[][..]));
    assert_eq!(
        group(&values, &[Null, Int64(1)]),
        Some(&["cross", "nonempty"][..])
    );
}

#[test]
fn large_utf8_and_int64_key_parts_share_their_domains() {
    let fields = schema(&[
        ("SUBJ", DataType::LargeUtf8, true),
        ("VISIT", DataType::Int64, true),
    ]);
    let batches = vec![batch(
        fields,
        vec![
            ("SUBJ", large_utf8(&[Some("A"), Some("A")])),
            ("VISIT", int64(&[Some(1), Some(1)])),
        ],
    )];
    let counts = grouped_record_count_by(
        &batches,
        None,
        &["SUBJ", "VISIT"],
        vec![],
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(
        counts.get(&[GroupKeyPart::Text("A"), GroupKeyPart::Int64(1)]),
        Some(&2)
    );
}

#[test]
fn count_accepts_any_name_type_but_distinct_requires_text() {
    let batches = visit_batches();
    // `name` is an existence-only preflight for the count — an Int64
    // column is accepted.
    let counts = grouped_record_count_by(
        &batches,
        Some("VISIT"),
        &["SUBJ", "VISIT"],
        vec![],
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(counts.iter().count(), 4);
    let error =
        grouped_distinct_by(&batches, "VISIT", &["SUBJ"], vec![], &Budget::default()).unwrap_err();
    assert!(matches!(error, EvaluationError::IncompatibleTypes { .. }));
}

#[test]
fn binding_rejects_bad_keys_and_filters_before_any_row() {
    let fields = schema(&[
        ("SUBJ", DataType::Utf8, true),
        ("VISIT", DataType::Int64, true),
        ("FLAG", DataType::Boolean, true),
        ("VAL", DataType::Utf8, true),
    ]);
    // A typed zero-row table still binds every referenced column.
    let zero = vec![batch(
        fields,
        vec![
            ("SUBJ", utf8(&[])),
            ("VISIT", int64(&[])),
            (
                "FLAG",
                Arc::new(arrow_array::BooleanArray::from(Vec::<bool>::new())),
            ),
            ("VAL", utf8(&[])),
        ],
    )];
    let error =
        grouped_record_count_by(&zero, None, &["MISSING"], vec![], &Budget::default()).unwrap_err();
    assert!(matches!(error, EvaluationError::UnknownColumn { .. }));
    let error = grouped_record_count_by(&zero, None, &["SUBJ", "SUBJ"], vec![], &Budget::default())
        .unwrap_err();
    assert!(matches!(error, EvaluationError::InvalidDefinition { .. }));
    let error = grouped_record_count_by(&zero, None, &[], vec![], &Budget::default()).unwrap_err();
    assert!(matches!(error, EvaluationError::InvalidDefinition { .. }));
    let error =
        grouped_record_count_by(&zero, None, &["FLAG"], vec![], &Budget::default()).unwrap_err();
    assert!(matches!(error, EvaluationError::IncompatibleTypes { .. }));
    let error = grouped_record_count_by(
        &zero,
        None,
        &["SUBJ"],
        vec![("MISSING".to_string(), "x".to_string())],
        &Budget::default(),
    )
    .unwrap_err();
    assert!(matches!(error, EvaluationError::UnknownColumn { .. }));
    let error =
        grouped_distinct_by(&zero, "MISSING", &["SUBJ"], vec![], &Budget::default()).unwrap_err();
    assert!(matches!(error, EvaluationError::UnknownColumn { .. }));
    // The count keeps the legacy nonempty-filter rule; the new
    // grouped distinct adopts "" like the ungrouped distinct.
    let error = grouped_record_count_by(
        &zero,
        None,
        &["SUBJ"],
        vec![("SUBJ".to_string(), "".to_string())],
        &Budget::default(),
    )
    .unwrap_err();
    assert!(matches!(error, EvaluationError::InvalidDefinition { .. }));
    grouped_distinct_by(
        &zero,
        "VAL",
        &["SUBJ"],
        vec![("VAL".to_string(), "".to_string())],
        &Budget::default(),
    )
    .unwrap();
}

#[test]
fn grouped_results_hold_then_release_the_working_reservation() {
    let budget = Budget::new(Some(1 << 20), None);
    let batches = visit_batches();

    let counts =
        grouped_record_count_by(&batches, None, &["SUBJ", "VISIT"], vec![], &budget).unwrap();
    assert!(budget.usage().0 > 0, "a live result holds its reservation");
    drop(counts);
    assert_eq!(budget.usage().0, 0);

    let values = grouped_distinct_by(&batches, "VAL", &["SUBJ", "VISIT"], vec![], &budget).unwrap();
    assert!(budget.usage().0 > 0, "a live result holds its reservation");
    drop(values);
    assert_eq!(budget.usage().0, 0);
}

#[test]
fn grouped_capacity_failure_releases_every_reservation() {
    // Room for the transient reservations but not the group state.
    let budget = Budget::new(Some(64), None);
    let batches = visit_batches();
    let error =
        grouped_record_count_by(&batches, None, &["SUBJ", "VISIT"], vec![], &budget).unwrap_err();
    assert!(matches!(
        error,
        EvaluationError::CapacityExceeded {
            resource: CapacityResource::WorkingSet,
            ..
        }
    ));
    assert_eq!(budget.usage().0, 0);

    let budget = Budget::new(Some(64), None);
    let error =
        grouped_distinct_by(&batches, "VAL", &["SUBJ", "VISIT"], vec![], &budget).unwrap_err();
    assert!(matches!(
        error,
        EvaluationError::CapacityExceeded {
            resource: CapacityResource::WorkingSet,
            ..
        }
    ));
    assert_eq!(budget.usage().0, 0);
}

#[test]
fn grouped_date_extrema_track_complete_dates_per_group() {
    let batches = visit_batches();
    use GroupKeyPart::{Int64, Null, Text};
    let min = grouped_min_date_by(
        &batches,
        "DTC",
        &["SUBJ", "VISIT"],
        filter_x(),
        &Budget::default(),
    )
    .unwrap();
    // (A,1): "2020-02-29T23:30-05:00" and "2021-02-03 invalid time
    // ignored" qualify — the datetime's date prefix counts and text
    // after the date part is ignored — while the second batch's
    // "0000-01-01" never competes.
    assert_eq!(
        min.get(&[Text("A"), Int64(1)]),
        Some(&OutputValue::Text("2020-02-29".to_string()))
    );
    // (A,2)'s only matching cell is the partial "2020-02", and
    // ("",1)'s row fails the filter: both groups keep the "" result.
    assert_eq!(
        min.get(&[Text("A"), Int64(2)]),
        Some(&OutputValue::Text(String::new()))
    );
    assert_eq!(
        min.get(&[Text(""), Int64(1)]),
        Some(&OutputValue::Text(String::new()))
    );
    assert_eq!(
        min.get(&[Null, Int64(1)]),
        Some(&OutputValue::Text("2019-06-15".to_string()))
    );
    assert_eq!(min.get(&[Text("A"), Int64(9)]), None);

    let max = grouped_max_date_by(
        &batches,
        "DTC",
        &["SUBJ", "VISIT"],
        filter_x(),
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(
        max.get(&[Text("A"), Int64(1)]),
        Some(&OutputValue::Text("2021-02-03".to_string()))
    );
    assert_eq!(
        max.get(&[Text("A"), Int64(2)]),
        Some(&OutputValue::Text(String::new()))
    );
    assert_eq!(
        max.get(&[Null, Int64(1)]),
        Some(&OutputValue::Text("2022-05-20".to_string()))
    );
}

#[test]
fn grouped_max_by_compares_uint64_exactly_per_group() {
    let fields = schema(&[
        ("SUBJ", DataType::Utf8, true),
        ("VISIT", DataType::Int64, true),
        ("F", DataType::Utf8, true),
        ("VAL", DataType::UInt64, true),
    ]);
    let batches = vec![batch(
        fields,
        vec![
            ("SUBJ", utf8(&[Some("A"), Some("A"), Some(""), None])),
            ("VISIT", int64(&[Some(1), Some(1), Some(1), Some(1)])),
            ("F", utf8(&[Some("x"), Some("x"), Some("y"), Some("x")])),
            (
                "VAL",
                Arc::new(UInt64Array::from(vec![
                    Some((1u64 << 63) + 1),
                    Some((1u64 << 63) + 2),
                    Some(u64::MAX),
                    Some(5),
                ])) as ArrayRef,
            ),
        ],
    )];
    use GroupKeyPart::{Int64, Null, Text};
    let max = grouped_max_by(
        &batches,
        "VAL",
        &["SUBJ", "VISIT"],
        filter_x(),
        &Budget::default(),
    )
    .unwrap();
    // (A,1) compares the two >i64::MAX values natively and stays
    // exact; ("",1) is filtered out entirely and keeps Null; a key
    // the table never produced has no group.
    assert_eq!(
        max.get(&[Text("A"), Int64(1)]),
        Some(&OutputValue::UInt64((1 << 63) + 2))
    );
    assert_eq!(max.get(&[Text(""), Int64(1)]), Some(&OutputValue::Null));
    assert_eq!(max.get(&[Null, Int64(1)]), Some(&OutputValue::UInt64(5)));
    assert_eq!(max.get(&[Text("B"), Int64(1)]), None);
}

#[test]
fn binary_numeric_group_keys_widen_float32_and_coalesce_signed_zero() {
    let fields = schema(&[("KEY", DataType::Float32, true)]);
    let batches = vec![batch(
        fields,
        vec![(
            "KEY",
            float32(&[Some(0.1), Some(-0.0), Some(0.0), Some(f32::NAN), None]),
        )],
    )];
    let counts =
        grouped_record_count_by(&batches, None, &["KEY"], vec![], &Budget::default()).unwrap();

    assert_eq!(
        counts.get(&[GroupKeyPart::Float32(0.1)]),
        Some(&1),
        "the source-width key remains addressable"
    );
    assert_eq!(
        counts.get(&[GroupKeyPart::Float64(f64::from(0.1f32))]),
        Some(&1),
        "Float32 widens exactly before binary numeric comparison"
    );
    assert_eq!(
        counts.get(&[GroupKeyPart::Float64(0.1)]),
        None,
        "the distinct Float64 representation of 0.1 is not the widened Float32 value"
    );
    assert_eq!(counts.get(&[GroupKeyPart::Float64(0.0)]), Some(&2));
    assert_eq!(counts.get(&[GroupKeyPart::Int64(0)]), Some(&2));
    assert_eq!(counts.get(&[GroupKeyPart::Null]), Some(&2));
    assert_eq!(counts.iter().count(), 3);
    assert!(
        counts
            .iter()
            .any(|(key, _)| key.len() == 1 && matches!(key[0], GroupKeyPart::Float32(_))),
        "public iteration retains the source Float32 key type"
    );

    let fields = schema(&[("KEY", DataType::Int64, true)]);
    let batches = vec![batch(
        fields,
        vec![("KEY", int64(&[Some(9007199254740993), Some(1)]))],
    )];
    let counts =
        grouped_record_count_by(&batches, None, &["KEY"], vec![], &Budget::default()).unwrap();
    assert_eq!(
        counts.get(&[GroupKeyPart::Float64(9007199254740992.0)]),
        None,
        "a nearby rounded Float64 does not equal the exact large integer"
    );
    assert_eq!(counts.get(&[GroupKeyPart::Float64(1.0)]), Some(&1));
    assert_eq!(counts.get(&[GroupKeyPart::Float32(1.0)]), Some(&1));
}

#[test]
fn decimal_group_keys_compare_mathematically_and_retain_source_scale() {
    let fields = schema(&[("KEY", DataType::Decimal128(5, 2), true)]);
    let batches = vec![batch(
        fields,
        vec![(
            "KEY",
            decimal128(&[Some(120), Some(100), Some(0), None], 5, 2),
        )],
    )];
    let counts =
        grouped_record_count_by(&batches, None, &["KEY"], vec![], &Budget::default()).unwrap();

    assert_eq!(counts.get(&[GroupKeyPart::Decimal128(12, 1)]), Some(&1));
    assert_eq!(counts.get(&[GroupKeyPart::Decimal128(1, 0)]), Some(&1));
    assert_eq!(counts.get(&[GroupKeyPart::Int64(1)]), Some(&1));
    assert_eq!(counts.get(&[GroupKeyPart::Int64(0)]), Some(&1));
    assert_eq!(counts.get(&[GroupKeyPart::Null]), Some(&1));
    assert_eq!(counts.iter().count(), 4);
    assert!(
        counts
            .iter()
            .any(|(key, _)| key.len() == 1 && matches!(key[0], GroupKeyPart::Decimal128(120, 2))),
        "public iteration retains the source Decimal coefficient and scale"
    );
}

#[test]
fn unsupported_decimal_group_keys_fail_before_rows() {
    let fields = schema(&[("KEY", DataType::Decimal128(5, -1), true)]);
    let zero = vec![batch(fields, vec![("KEY", decimal128(&[], 5, -1))])];
    let error =
        grouped_record_count_by(&zero, None, &["KEY"], vec![], &Budget::default()).unwrap_err();
    assert!(matches!(error, EvaluationError::IncompatibleTypes { .. }));
}
