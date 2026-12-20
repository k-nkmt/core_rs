//! Standalone `operations` acceptance tests: `record_count`,
//! `distinct`, `grouped_record_count`, and `grouped_distinct`
//! evaluated directly against caller-supplied record batches —
//! including typed zero-row tables, filter conjunctions, null-group
//! counting, and `Budget` reservation release on both success and
//! failure.

use crate::common::{batch, schema};
use arrow_array::{ArrayRef, Float64Array, Int64Array, LargeStringArray, RecordBatch, StringArray};
use arrow_schema::DataType;
use core_rs::{Budget, CapacityResource, EvaluationError, operations};
use std::sync::Arc;

fn strings(values: &[Option<&str>]) -> ArrayRef {
    Arc::new(StringArray::from(values.to_vec()))
}

fn large_strings(values: &[Option<&str>]) -> ArrayRef {
    Arc::new(LargeStringArray::from(values.to_vec()))
}

/// One batch of `Utf8` columns from `(name, values)` pairs.
fn text_batch(columns: &[(&str, &[Option<&str>])]) -> Vec<RecordBatch> {
    let schema = schema(
        &columns
            .iter()
            .map(|(name, _)| (*name, DataType::Utf8, true))
            .collect::<Vec<_>>(),
    );
    vec![batch(
        schema,
        columns
            .iter()
            .map(|(name, values)| (*name, strings(values)))
            .collect(),
    )]
}

fn filter(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect()
}

fn owned(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

#[test]
fn record_count_filters_with_and_semantics_across_batches() {
    let first = text_batch(&[
        (
            "TSPARMCD",
            &[Some("TRT"), Some("RANDQT"), Some("TRT"), None],
        ),
        ("TSPARM", &[Some("t"), Some("r"), Some("t"), Some("x")]),
    ]);
    let second = text_batch(&[
        ("TSPARMCD", &[Some("TRT"), Some("trt")]),
        ("TSPARM", &[Some("x"), Some("t")]),
    ]);
    let mut batches = first;
    batches.extend(second);

    assert_eq!(
        operations::record_count(&batches, None, vec![], &Budget::default()).unwrap(),
        6
    );
    assert_eq!(
        operations::record_count(
            &batches,
            None,
            filter(&[("TSPARMCD", "TRT"), ("TSPARM", "t")]),
            &Budget::default(),
        )
        .unwrap(),
        2
    );
    assert_eq!(
        operations::record_count(
            &batches,
            Some("TSPARM"),
            filter(&[("TSPARMCD", "TRT")]),
            &Budget::default(),
        )
        .unwrap(),
        3
    );
}

#[test]
fn record_count_validates_definition_and_binding_before_scan() {
    let batches = text_batch(&[("A", &[Some("x")])]);
    let budget = Budget::default();

    let error =
        operations::record_count(&[], None, vec![("A".to_string(), String::new())], &budget)
            .unwrap_err();
    assert!(matches!(error, EvaluationError::InvalidDefinition { .. }));

    let error =
        operations::record_count(&batches, None, filter(&[("A", "")]), &budget).unwrap_err();
    assert!(matches!(error, EvaluationError::InvalidDefinition { .. }));

    let error = operations::record_count(&batches, Some("MISSING"), vec![], &budget).unwrap_err();
    assert!(matches!(error, EvaluationError::UnknownColumn { .. }));

    let error =
        operations::record_count(&batches, None, filter(&[("MISSING", "x")]), &budget).unwrap_err();
    assert!(matches!(error, EvaluationError::UnknownColumn { .. }));

    let int_batch = vec![batch(
        schema(&[("N", DataType::Int64, true)]),
        vec![("N", Arc::new(Int64Array::from(vec![1])) as ArrayRef)],
    )];
    let error =
        operations::record_count(&int_batch, None, filter(&[("N", "1")]), &budget).unwrap_err();
    assert!(matches!(error, EvaluationError::IncompatibleTypes { .. }));
    assert_eq!(
        operations::record_count(&int_batch, Some("N"), vec![], &budget).unwrap(),
        1
    );
}

#[test]
fn record_count_on_typed_zero_rows_is_zero() {
    let schema = schema(&[("A", DataType::Utf8, true)]);
    let empty = vec![RecordBatch::new_empty(schema)];
    assert_eq!(
        operations::record_count(&empty, Some("A"), filter(&[("A", "x")]), &Budget::default())
            .unwrap(),
        0
    );
}

#[test]
fn distinct_deduplicates_and_preserves_values() {
    let batches = text_batch(&[(
        "ARMCD",
        &[Some("b"), Some("A"), Some("b"), None, Some(""), Some(" a ")],
    )]);
    let values = operations::distinct(&batches, "ARMCD", vec![], &Budget::default()).unwrap();
    assert_eq!(values.values(), &["", " a ", "A", "b"]);

    let filtered = operations::distinct(
        &text_batch(&[
            ("ARMCD", &[Some("A"), Some("B"), Some("C")]),
            ("KIND", &[Some("x"), Some("y"), Some("x")]),
        ]),
        "ARMCD",
        filter(&[("KIND", "x")]),
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(filtered.values(), &["A", "C"]);
}

#[test]
fn distinct_result_holds_and_releases_its_working_reservation() {
    let budget = Budget::new(Some(1 << 20), None);
    let batches = text_batch(&[("V", &[Some("alpha"), Some("beta"), Some("alpha")])]);

    let values = operations::distinct(&batches, "V", vec![], &budget).unwrap();
    assert_eq!(values.values(), &["alpha", "beta"]);
    assert!(
        budget.usage().0 > 0,
        "a live result holds a working reservation"
    );
    drop(values);
    assert_eq!(budget.usage().0, 0);
}

#[test]
fn distinct_error_releases_the_partial_reservation() {
    let budget = Budget::new(Some(128), None);
    let long = "x".repeat(4096);
    let batches = text_batch(&[("V", &[Some("a"), Some(long.as_str())])]);

    let error = operations::distinct(&batches, "V", vec![], &budget).unwrap_err();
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
fn minus_removes_exact_matches_and_keeps_left_first_occurrence() {
    let result = operations::minus(
        &owned(&["B", "A", "B", "C"]),
        &owned(&["A"]),
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(result.values(), &["B", "C"]);
}

#[test]
fn minus_empty_subtract_dedups_and_preserves_verbatim_strings() {
    // Empty strings, case, and whitespace are ordinary values —
    // nothing folds or trims, and an empty right just deduplicates.
    let result = operations::minus(
        &owned(&["", "a", "A", "a ", "a", ""]),
        &[],
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(result.values(), &["", "a", "A", "a "]);
}

#[test]
fn minus_matching_is_exact_and_removes_every_occurrence() {
    let result = operations::minus(
        &owned(&["a", "A", "a ", "b"]),
        &owned(&["a", "b"]),
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(result.values(), &["A", "a "]);
}

#[test]
fn minus_empty_left_needs_no_working_reservation() {
    let result =
        operations::minus(&owned(&[]), &owned(&["x"]), &Budget::new(Some(0), Some(0))).unwrap();
    assert!(result.values().is_empty());
}

#[test]
fn minus_result_holds_result_reservation_until_dropped() {
    let budget = Budget::new(Some(1 << 20), Some(1 << 20));

    let result = operations::minus(&owned(&["alpha", "beta"]), &[], &budget).unwrap();
    assert_eq!(result.values(), &["alpha", "beta"]);
    assert_eq!(budget.usage().0, 0, "no working reservation survives");
    assert!(
        budget.usage().1 > 0,
        "a live result holds a result reservation"
    );
    drop(result);
    assert_eq!(budget.usage(), (0, 0));
}

#[test]
fn minus_capacity_failure_releases_both_pools() {
    // Result limit: the first "B" slot block plus its payload fits —
    // the second payload grow exceeds it.
    let budget = Budget::new(Some(1 << 20), Some(4 * std::mem::size_of::<String>() + 1));
    let error = operations::minus(&owned(&["B", "long"]), &[], &budget).unwrap_err();
    assert!(matches!(
        error,
        EvaluationError::CapacityExceeded {
            resource: CapacityResource::ResultSet,
            ..
        }
    ));
    assert_eq!(budget.usage(), (0, 0));

    // Working limit: one 32-byte seen-entry reservation fits, the
    // second subtract value does not.
    let budget = Budget::new(Some(32), None);
    let error = operations::minus(&owned(&["z"]), &owned(&["a", "b"]), &budget).unwrap_err();
    assert!(matches!(
        error,
        EvaluationError::CapacityExceeded {
            resource: CapacityResource::WorkingSet,
            ..
        }
    ));
    assert_eq!(budget.usage(), (0, 0));
}

#[test]
fn distinct_rejects_missing_and_non_string_columns() {
    let batches = text_batch(&[("A", &[Some("x")])]);
    let error = operations::distinct(&batches, "MISSING", vec![], &Budget::default()).unwrap_err();
    assert!(matches!(error, EvaluationError::UnknownColumn { .. }));

    let int_batch = vec![batch(
        schema(&[("N", DataType::Int64, true)]),
        vec![("N", Arc::new(Int64Array::from(vec![1])) as ArrayRef)],
    )];
    let error = operations::distinct(&int_batch, "N", vec![], &Budget::default()).unwrap_err();
    assert!(matches!(error, EvaluationError::IncompatibleTypes { .. }));
}

/// `distinct_typed` over an `Int64` column returns members in numeric
/// order without a lossy `f64` round-trip: 2^53 and 2^53+1 stay
/// distinct members.
#[test]
fn distinct_typed_collects_int64_values_in_numeric_order() {
    let batches = vec![batch(
        schema(&[("N", DataType::Int64, true)]),
        vec![(
            "N",
            Arc::new(Int64Array::from(vec![
                Some(9007199254740993),
                Some(9007199254740992),
                Some(9007199254740993),
                None,
            ])) as ArrayRef,
        )],
    )];
    let operations::TypedDistinctValues::Numeric(result) =
        operations::distinct_typed(&batches, "N", vec![], &Budget::default()).unwrap()
    else {
        panic!("expected a numeric result");
    };
    let operations::NumericDistinctMembers::Int64(values) = result.values() else {
        panic!("expected Int64 members");
    };
    assert_eq!(values, &[9007199254740992, 9007199254740993]);
}

/// `distinct_typed` over a `Float64` column drops `NaN` and nulls and
/// normalizes `-0.0` to `+0.0`.
#[test]
fn distinct_typed_collects_float64_values_in_numeric_order() {
    let batches = vec![batch(
        schema(&[("N", DataType::Float64, true)]),
        vec![(
            "N",
            Arc::new(Float64Array::from(vec![
                Some(1.5),
                Some(-0.0),
                Some(f64::NAN),
                None,
                Some(0.0),
            ])) as ArrayRef,
        )],
    )];
    let operations::TypedDistinctValues::Numeric(result) =
        operations::distinct_typed(&batches, "N", vec![], &Budget::default()).unwrap()
    else {
        panic!("expected a numeric result");
    };
    let operations::NumericDistinctMembers::Float64(values) = result.values() else {
        panic!("expected Float64 members");
    };
    assert_eq!(values, &[0.0, 1.5]);
    assert_eq!(values[0].to_bits(), 0.0f64.to_bits());
}

#[test]
fn grouped_count_keys_filters_and_nulls() {
    let batches = text_batch(&[
        (
            "TSGRPID",
            &[Some("A"), Some("A"), Some("B"), None, Some("")],
        ),
        (
            "KIND",
            &[Some("x"), Some("x"), Some("y"), Some("x"), Some("x")],
        ),
    ]);
    let budget = Budget::default();

    let counts =
        operations::grouped_record_count(&batches, None, "TSGRPID", vec![], &budget).unwrap();
    assert_eq!(counts.get(Some("A")), 2);
    assert_eq!(counts.get(Some("B")), 1);
    assert_eq!(counts.get(Some("")), 1);
    assert_eq!(counts.get(None), 1);
    assert_eq!(counts.get(Some("ABSENT")), 0);
    let observed: std::collections::HashMap<_, _> = counts.iter().collect();
    assert_eq!(
        observed,
        std::collections::HashMap::from(
            [(Some("A"), 2), (Some("B"), 1), (Some(""), 1), (None, 1),]
        )
    );

    let filtered = operations::grouped_record_count(
        &batches,
        None,
        "TSGRPID",
        filter(&[("KIND", "x")]),
        &budget,
    )
    .unwrap();
    assert_eq!(filtered.get(Some("A")), 2);
    assert_eq!(filtered.get(Some("B")), 0);
    assert_eq!(filtered.get(Some("")), 1);
    assert_eq!(filtered.get(None), 1);

    let named =
        operations::grouped_record_count(&batches, Some("KIND"), "TSGRPID", vec![], &budget)
            .unwrap();
    assert_eq!(named.get(Some("A")), 2);
    let error =
        operations::grouped_record_count(&batches, Some("MISSING"), "TSGRPID", vec![], &budget)
            .unwrap_err();
    assert!(matches!(error, EvaluationError::UnknownColumn { .. }));
}

#[test]
fn grouped_count_holds_and_releases_its_working_reservation() {
    let budget = Budget::new(Some(1 << 20), None);
    let batches = text_batch(&[("G", &[Some("a"), Some("b"), Some("a")])]);

    let counts = operations::grouped_record_count(&batches, None, "G", vec![], &budget).unwrap();
    assert!(
        budget.usage().0 > 0,
        "a live result holds a working reservation"
    );
    drop(counts);
    assert_eq!(budget.usage().0, 0);

    let capped = Budget::new(Some(128), None);
    let long = "x".repeat(4096);
    let long_batches = text_batch(&[("G", &[Some("a"), Some(long.as_str())])]);
    let error =
        operations::grouped_record_count(&long_batches, None, "G", vec![], &capped).unwrap_err();
    assert!(matches!(
        error,
        EvaluationError::CapacityExceeded {
            resource: CapacityResource::WorkingSet,
            ..
        }
    ));
    assert_eq!(capped.usage().0, 0);
}

#[test]
fn grouped_count_validates_before_scan_and_accepts_typed_empty() {
    let batches = text_batch(&[("G", &[Some("x")])]);
    let budget = Budget::default();

    let error = operations::grouped_record_count(
        &[],
        None,
        "G",
        vec![("G".to_string(), String::new())],
        &budget,
    )
    .unwrap_err();
    assert!(matches!(error, EvaluationError::InvalidDefinition { .. }));

    let error =
        operations::grouped_record_count(&batches, None, "MISSING", vec![], &budget).unwrap_err();
    assert!(matches!(error, EvaluationError::UnknownColumn { .. }));

    let int_batch = vec![batch(
        schema(&[("N", DataType::Int64, true)]),
        vec![("N", Arc::new(Int64Array::from(vec![1])) as ArrayRef)],
    )];
    let error =
        operations::grouped_record_count(&int_batch, None, "N", vec![], &budget).unwrap_err();
    assert!(matches!(error, EvaluationError::IncompatibleTypes { .. }));

    let schema = schema(&[("G", DataType::Utf8, true)]);
    let empty = vec![RecordBatch::new_empty(schema)];
    let counts = operations::grouped_record_count(&empty, None, "G", vec![], &budget).unwrap();
    assert_eq!(counts.get(Some("anything")), 0);
    assert_eq!(counts.get(None), 0);
    assert_eq!(counts.iter().count(), 0);
}

/// `USUBJID` groups `DSDECOD` across two batches — a `Utf8` key and a
/// `LargeUtf8` value column — exercising repeated keys, whitespace and
/// `""` values, a null key, a null value, and a later-batch group
/// addition.
fn grouped_distinct_batches() -> Vec<RecordBatch> {
    let schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("DSDECOD", DataType::LargeUtf8, true),
    ]);
    vec![
        batch(
            schema.clone(),
            vec![
                (
                    "USUBJID",
                    strings(&[Some("A"), Some("A"), Some("A"), Some("B"), None, Some("")]),
                ),
                (
                    "DSDECOD",
                    large_strings(&[
                        Some("DEATH"),
                        Some(" S "),
                        Some(""),
                        None,
                        Some("DEATH"),
                        Some("OTHER"),
                    ]),
                ),
            ],
        ),
        batch(
            schema,
            vec![
                ("USUBJID", strings(&[Some("A")])),
                ("DSDECOD", large_strings(&[Some("NON-DEATH")])),
            ],
        ),
    ]
}

#[test]
fn grouped_distinct_collects_sorted_sets_per_key() {
    let groups = operations::grouped_distinct(
        &grouped_distinct_batches(),
        "DSDECOD",
        "USUBJID",
        &Budget::default(),
    )
    .unwrap();

    assert_eq!(groups.get(Some("A")), &["", " S ", "DEATH", "NON-DEATH"]);
    assert_eq!(groups.get(Some("")), &["OTHER"]);
    // A key seen only with a null value, an absent key, and the null
    // group all read as the empty set.
    assert!(groups.get(Some("B")).is_empty());
    assert!(groups.get(Some("ABSENT")).is_empty());
    assert!(groups.get(None).is_empty());

    let observed: std::collections::HashMap<_, _> = groups.iter().collect();
    assert_eq!(observed.len(), 2, "only keys with a non-null value appear");
    assert_eq!(observed["A"], &["", " S ", "DEATH", "NON-DEATH"]);
    assert_eq!(observed[""], &["OTHER"]);
}

#[test]
fn grouped_distinct_validates_before_scan_and_accepts_typed_empty() {
    let empty_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("DSDECOD", DataType::LargeUtf8, true),
    ]);
    let empty = vec![RecordBatch::new_empty(empty_schema)];
    let budget = Budget::default();

    let groups = operations::grouped_distinct(&empty, "DSDECOD", "USUBJID", &budget).unwrap();
    assert_eq!(groups.iter().count(), 0);
    assert!(groups.get(Some("A")).is_empty());
    assert!(groups.get(None).is_empty());

    for (name, group) in [("MISSING", "USUBJID"), ("DSDECOD", "MISSING")] {
        let error = operations::grouped_distinct(&empty, name, group, &budget).unwrap_err();
        assert!(matches!(error, EvaluationError::UnknownColumn { .. }));
    }

    let int_schema = schema(&[
        ("USUBJID", DataType::Int64, true),
        ("DSDECOD", DataType::Int64, true),
    ]);
    let int_batch = vec![batch(
        int_schema,
        vec![
            ("USUBJID", Arc::new(Int64Array::from(vec![1])) as ArrayRef),
            ("DSDECOD", Arc::new(Int64Array::from(vec![1])) as ArrayRef),
        ],
    )];
    for (name, group) in [("DSDECOD", "USUBJID"), ("USUBJID", "DSDECOD")] {
        let error = operations::grouped_distinct(&int_batch, name, group, &budget).unwrap_err();
        assert!(matches!(error, EvaluationError::IncompatibleTypes { .. }));
    }
}

#[test]
fn grouped_distinct_result_holds_and_releases_its_working_reservation() {
    let budget = Budget::new(Some(1 << 20), None);
    let groups =
        operations::grouped_distinct(&grouped_distinct_batches(), "DSDECOD", "USUBJID", &budget)
            .unwrap();
    assert!(
        budget.usage().0 > 0,
        "a live result holds a working reservation"
    );
    drop(groups);
    assert_eq!(budget.usage().0, 0);
}

#[test]
fn grouped_distinct_error_releases_the_partial_reservation() {
    let budget = Budget::new(Some(128), None);
    let long = "x".repeat(4096);
    let batches = text_batch(&[
        ("USUBJID", &[Some("a"), Some(long.as_str())]),
        ("DSDECOD", &[Some("v1"), Some("v2")]),
    ]);

    let error = operations::grouped_distinct(&batches, "DSDECOD", "USUBJID", &budget).unwrap_err();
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
fn distinct_accepts_empty_string_filter_but_never_matches_null() {
    // TAG rows a/b/c pair with filter cells ""/null/"x": only the
    // empty cell matches an "" filter value.
    let batches = text_batch(&[
        ("TAG", &[Some("a"), Some("b"), Some("c")]),
        ("F", &[Some(""), None, Some("x")]),
    ]);
    let values =
        operations::distinct(&batches, "TAG", filter(&[("F", "")]), &Budget::default()).unwrap();
    assert_eq!(values.values(), &["a"]);
}

#[test]
fn record_count_still_rejects_empty_filter_values() {
    let batches = text_batch(&[("F", &[Some("")])]);
    let error = operations::record_count(&batches, None, filter(&[("F", "")]), &Budget::default())
        .unwrap_err();
    assert!(matches!(error, EvaluationError::InvalidDefinition { .. }));
}

/// `intersect` left inputs carrying a `None` gap and a repeated
/// folded match, against a right list with its own `None` and `""`.
const INTERSECT_LEFT: [Option<&str>; 5] =
    [Some("beta"), None, Some("ALPHA"), Some("alpha"), Some("")];
const INTERSECT_RIGHT: [Option<&str>; 4] = [Some("ALPHA"), Some("BETA"), None, Some("")];

#[test]
fn intersect_is_case_sensitive_by_default() {
    let result =
        operations::intersect(&INTERSECT_LEFT, &INTERSECT_RIGHT, true, &Budget::default()).unwrap();
    // "beta" and "alpha" miss byte-exactly; "ALPHA" and "" match and
    // keep the right value's verbatim text.
    assert_eq!(result.values(), &["ALPHA", ""]);
}

#[test]
fn intersect_case_insensitive_folds_to_uppercase() {
    let result =
        operations::intersect(&INTERSECT_LEFT, &INTERSECT_RIGHT, false, &Budget::default())
            .unwrap();
    // The surviving text is the matched right value's fold: "beta"
    // survives as "BETA", and "alpha"'s match is already consumed.
    assert_eq!(result.values(), &["BETA", "ALPHA", ""]);
}

#[test]
fn intersect_empty_right_yields_empty_and_first_match_wins() {
    let result =
        operations::intersect(&[Some("a"), Some("a"), None], &[], true, &Budget::default())
            .unwrap();
    assert!(result.values().is_empty());

    // A right value is consumed on first match — a repeated left
    // value does not repeat it.
    let result = operations::intersect(
        &[Some("a"), Some("a"), None],
        &[Some("a")],
        true,
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(result.values(), &["a"]);
}

#[test]
fn intersect_capacity_failure_releases_both_pools() {
    // Working limit: the first right entry's 32+1-byte reservation
    // fits exactly, the second does not.
    let budget = Budget::new(Some(32 + 1), None);
    let error =
        operations::intersect(&[Some("z")], &[Some("a"), Some("b")], true, &budget).unwrap_err();
    assert!(matches!(
        error,
        EvaluationError::CapacityExceeded {
            resource: CapacityResource::WorkingSet,
            ..
        }
    ));
    assert_eq!(budget.usage(), (0, 0));
}

#[test]
fn get_countries_selects_the_named_list() {
    let iso = operations::get_countries(Some("ISO 3166"), &Budget::default()).unwrap();
    assert!(iso.values().iter().any(|code| code == "KOR"));
    assert!(iso.values().iter().any(|code| code == "USA"));
    assert!(!iso.values().iter().any(|code| code == "AX2"));
    assert!(
        iso.values().windows(2).all(|pair| pair[0] <= pair[1]),
        "codes are sorted"
    );

    let genc = operations::get_countries(Some("GENC"), &Budget::default()).unwrap();
    assert!(genc.values().iter().any(|code| code == "AX2"));
    assert!(genc.values().iter().any(|code| code == "USA"));
    assert!(!genc.values().iter().any(|code| code == "KOR"));
}

#[test]
fn get_countries_defaults_to_the_combined_list() {
    for codelist in [None, Some("anything else")] {
        let combined = operations::get_countries(codelist, &Budget::default()).unwrap();
        for code in ["AX2", "KOR", "USA"] {
            assert!(
                combined.values().iter().any(|item| item == code),
                "combined list lacks {code}"
            );
        }
    }
}
