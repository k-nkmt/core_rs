//! Internal tests for the aggregation operations: `record_count` and
//! `distinct` evaluated directly against small record batches.
//!
//! Bind errors are exercised on zero-row tables to show they fire
//! before any row is scanned, and the budget cases observe the working
//! reservation held by a live `DistinctValues` result.

use crate::check::engine::validate_table;
use crate::check::plan::Plan;
use crate::core::budget::Budget;
use crate::core::error::{CapacityResource, EvaluationError};
use crate::operations::{
    BoundGroupedRecordCount, DISTINCT_ENTRY_OVERHEAD_BYTES, DistinctValues, NumericDistinctMembers,
    Operation, OperationValue, TypedDistinctValues, increment_count,
};
use arrow_array::{
    ArrayRef, BooleanArray, Decimal128Array, Float32Array, Int64Array, LargeStringArray,
    RecordBatch, StringArray,
};
use arrow_schema::{DataType, Field, Schema};
use std::sync::Arc;

fn string_array(data_type: &DataType, values: &[Option<&str>]) -> ArrayRef {
    match data_type {
        DataType::Utf8 => Arc::new(StringArray::from(values.to_vec())),
        DataType::LargeUtf8 => Arc::new(LargeStringArray::from(values.to_vec())),
        other => panic!("unsupported test column type {other}"),
    }
}

/// A batch of one or two string columns: `("NAME", values)` pairs.
fn string_batch(columns: &[(&str, &[Option<&str>])]) -> RecordBatch {
    batch(
        columns
            .iter()
            .map(|(name, values)| {
                (
                    Field::new(*name, DataType::Utf8, true),
                    string_array(&DataType::Utf8, values),
                )
            })
            .collect(),
    )
}

fn large_string_batch(name: &str, values: &[Option<&str>]) -> RecordBatch {
    batch(vec![(
        Field::new(name, DataType::LargeUtf8, true),
        string_array(&DataType::LargeUtf8, values),
    )])
}

fn int_batch(name: &str, values: &[i64]) -> RecordBatch {
    batch(vec![(
        Field::new(name, DataType::Int64, true),
        Arc::new(Int64Array::from(values.to_vec())),
    )])
}

fn batch(columns: Vec<(Field, ArrayRef)>) -> RecordBatch {
    let (fields, arrays): (Vec<Field>, Vec<ArrayRef>) = columns.into_iter().unzip();
    RecordBatch::try_new(Arc::new(Schema::new(fields)), arrays).unwrap()
}

fn filter(column: &str, value: &str) -> Vec<(String, String)> {
    vec![(column.to_string(), value.to_string())]
}

fn count(operation: &Operation, batches: &[RecordBatch]) -> i64 {
    match operation.evaluate(batches, &Budget::default()).unwrap() {
        OperationValue::Count(count) => count,
        _ => panic!("expected Count"),
    }
}

fn distinct(operation: &Operation, batches: &[RecordBatch]) -> Vec<String> {
    match operation.evaluate(batches, &Budget::default()).unwrap() {
        OperationValue::Distinct(TypedDistinctValues::Text(values)) => values.values().to_vec(),
        _ => panic!("expected Distinct"),
    }
}

// ---------------------------------------------------------------------------
// record_count
// ---------------------------------------------------------------------------

/// CORE-900002-style `TSPARMCD` batches: one populated, one empty, one
/// mixing matches, a null, and a case-different value.
fn tsparmcd_batches() -> Vec<RecordBatch> {
    vec![
        string_batch(&[("TSPARMCD", &[Some("TRT")])]),
        string_batch(&[("TSPARMCD", &[])]),
        string_batch(&[("TSPARMCD", &[Some("OTHER"), None, Some("trt")])]),
    ]
}

#[test]
fn record_count_no_filter_counts_all_rows_including_nulls() {
    let batches = tsparmcd_batches();
    let operation = Operation::record_count(Some("TSPARMCD".to_string()), Vec::new());
    assert_eq!(count(&operation, &batches), 4);
}

#[test]
fn record_count_matches_byte_exact_filter() {
    let batches = tsparmcd_batches();
    let operation = Operation::record_count(None, filter("TSPARMCD", "TRT"));
    assert_eq!(count(&operation, &batches), 1);
    match operation
        .evaluate(&batches, &Budget::new(Some(0), None))
        .unwrap()
    {
        OperationValue::Count(count) => assert_eq!(count, 1),
        _ => panic!("expected Count"),
    }
}

#[test]
fn record_count_absent_filter_value_counts_zero() {
    let batches = tsparmcd_batches();
    let operation = Operation::record_count(None, filter("TSPARMCD", "RANDQT"));
    assert_eq!(count(&operation, &batches), 0);
}

#[test]
fn record_count_requires_every_filter_condition() {
    // Only the first row satisfies both conditions.
    let batches = vec![string_batch(&[
        ("ARM", &[Some("A"), Some("A"), Some("B")]),
        ("ARMCD", &[Some("1"), Some("2"), Some("1")]),
    ])];
    let operation = Operation::record_count(
        None,
        vec![
            ("ARM".to_string(), "A".to_string()),
            ("ARMCD".to_string(), "1".to_string()),
        ],
    );
    assert_eq!(count(&operation, &batches), 1);
}

#[test]
fn record_count_filter_is_case_and_whitespace_sensitive() {
    let batches = vec![string_batch(&[("TSPARMCD", &[Some("TRT")])])];
    for value in ["trt", "TRT ", " TRT"] {
        let operation = Operation::record_count(None, filter("TSPARMCD", value));
        assert_eq!(count(&operation, &batches), 0, "value {value:?}");
    }
}

#[test]
fn record_count_typed_zero_row_table_counts_zero() {
    let batches = vec![string_batch(&[("TSPARMCD", &[])])];
    let operation = Operation::record_count(Some("TSPARMCD".to_string()), Vec::new());
    assert_eq!(count(&operation, &batches), 0);
}

// ---------------------------------------------------------------------------
// distinct
// ---------------------------------------------------------------------------

#[test]
fn distinct_deduplicates_and_skips_nulls() {
    // CORE-900001 TA-style ARMCD values.
    let batches = vec![string_batch(&[("ARMCD", &[Some("A"), Some("A"), None])])];
    let operation = Operation::distinct("ARMCD".to_string(), Vec::new());
    assert_eq!(distinct(&operation, &batches), ["A"]);
}

#[test]
fn distinct_keeps_empty_and_is_byte_exact() {
    let batches = vec![string_batch(&[(
        "ARMCD",
        &[Some("a"), Some(""), Some("A "), Some("A"), None],
    )])];
    let operation = Operation::distinct("ARMCD".to_string(), Vec::new());
    // Sorted byte-wise: uppercase sorts before lowercase.
    assert_eq!(distinct(&operation, &batches), ["", "A", "A ", "a"]);
}

#[test]
fn distinct_deduplicates_across_batches() {
    let batches = vec![
        string_batch(&[("ARMCD", &[Some("A"), Some("B")])]),
        string_batch(&[("ARMCD", &[])]),
        string_batch(&[("ARMCD", &[Some("B"), None, Some("C")])]),
    ];
    let operation = Operation::distinct("ARMCD".to_string(), Vec::new());
    assert_eq!(distinct(&operation, &batches), ["A", "B", "C"]);
}

#[test]
fn distinct_applies_the_filter_before_collecting() {
    let batches = vec![string_batch(&[
        ("ARM", &[Some("A"), Some("B"), Some("A")]),
        ("ARMCD", &[Some("X"), Some("Y"), None]),
    ])];
    let operation = Operation::distinct("ARMCD".to_string(), filter("ARM", "A"));
    assert_eq!(distinct(&operation, &batches), ["X"]);
}

#[test]
fn distinct_zero_row_table_is_empty() {
    let batches = vec![string_batch(&[("ARMCD", &[])])];
    let operation = Operation::distinct("ARMCD".to_string(), Vec::new());
    assert!(distinct(&operation, &batches).is_empty());
}

#[test]
fn distinct_large_utf8_column_scans_the_same() {
    let batches = vec![large_string_batch("ARMCD", &[Some("A"), Some("A"), None])];
    let operation = Operation::distinct("ARMCD".to_string(), Vec::new());
    assert_eq!(distinct(&operation, &batches), ["A"]);
}

// ---------------------------------------------------------------------------
// Binding errors, all raised before scanning on zero-row tables
// ---------------------------------------------------------------------------

fn zero_row_string_table() -> Vec<RecordBatch> {
    vec![string_batch(&[("ARMCD", &[])])]
}

#[test]
fn missing_name_is_unknown_column_at_zero_rows() {
    let batches = zero_row_string_table();
    let operation = Operation::record_count(Some("OTHER".to_string()), Vec::new());
    let error = operation
        .evaluate(&batches, &Budget::default())
        .err()
        .unwrap();
    assert!(matches!(
        error,
        EvaluationError::UnknownColumn { ref name } if name == "OTHER"
    ));
}

#[test]
fn missing_filter_column_is_unknown_column_at_zero_rows() {
    let batches = zero_row_string_table();
    let operation = Operation::record_count(None, filter("OTHER", "X"));
    let error = operation
        .evaluate(&batches, &Budget::default())
        .err()
        .unwrap();
    assert!(matches!(
        error,
        EvaluationError::UnknownColumn { ref name } if name == "OTHER"
    ));
}

#[test]
fn distinct_on_boolean_column_is_incompatible_at_zero_rows() {
    let batches = vec![batch(vec![(
        Field::new("ARMCD", DataType::Boolean, true),
        Arc::new(BooleanArray::from(Vec::<bool>::new())) as ArrayRef,
    )])];
    let operation = Operation::distinct("ARMCD".to_string(), Vec::new());
    let error = operation
        .evaluate(&batches, &Budget::default())
        .err()
        .unwrap();
    match error {
        EvaluationError::IncompatibleTypes { reason } => {
            assert!(
                reason.contains("\"ARMCD\""),
                "reason names the column: {reason}"
            );
        }
        other => panic!("expected IncompatibleTypes, got {other:?}"),
    }
}

#[test]
fn distinct_on_int64_column_yields_an_empty_numeric_set_at_zero_rows() {
    let batches = vec![int_batch("ARMCD", &[])];
    let operation = Operation::distinct("ARMCD".to_string(), Vec::new());
    match operation.evaluate(&batches, &Budget::default()).unwrap() {
        OperationValue::Distinct(TypedDistinctValues::Numeric(values)) => {
            assert!(matches!(
                values.values(),
                NumericDistinctMembers::Int64(values) if values.is_empty()
            ));
        }
        _ => panic!("expected a numeric distinct result"),
    }
}

#[test]
fn distinct_float32_and_decimal_keep_their_source_types() {
    let floats = batch(vec![(
        Field::new("N", DataType::Float32, true),
        Arc::new(Float32Array::from(vec![
            Some(1.01),
            Some(-0.0),
            Some(0.0),
            None,
        ])) as ArrayRef,
    )]);
    let operation = Operation::distinct("N".to_string(), Vec::new());
    let OperationValue::Distinct(TypedDistinctValues::Numeric(values)) =
        operation.evaluate(&[floats], &Budget::default()).unwrap()
    else {
        panic!("expected numeric distinct")
    };
    let NumericDistinctMembers::Float32(values) = values.values() else {
        panic!("Float32 input keeps a Float32 set")
    };
    assert_eq!(values, &vec![0.0, 1.01]);

    let decimals = batch(vec![(
        Field::new("N", DataType::Decimal128(10, 2), true),
        Arc::new(
            Decimal128Array::from(vec![Some(120), Some(120), Some(-100), None])
                .with_precision_and_scale(10, 2)
                .unwrap(),
        ) as ArrayRef,
    )]);
    let operation = Operation::distinct("N".to_string(), Vec::new());
    let OperationValue::Distinct(TypedDistinctValues::Numeric(values)) =
        operation.evaluate(&[decimals], &Budget::default()).unwrap()
    else {
        panic!("expected numeric distinct")
    };
    let NumericDistinctMembers::Decimal128(values, scale) = values.values() else {
        panic!("Decimal input keeps a Decimal set")
    };
    assert_eq!(*scale, 2);
    assert_eq!(values, &vec![-100, 120]);
}

#[test]
fn numeric_membership_compares_float_widths_and_decimal_exactly() {
    let float32_set = batch(vec![(
        Field::new("N", DataType::Float32, true),
        Arc::new(Float32Array::from(vec![Some(1.01)])) as ArrayRef,
    )]);
    let set = match Operation::distinct("N".to_string(), Vec::new())
        .evaluate(&[float32_set], &Budget::default())
        .unwrap()
    {
        OperationValue::Distinct(TypedDistinctValues::Numeric(set)) => set,
        _ => unreachable!(),
    };
    assert!(set.contains(crate::check::table_checks::Cell::Float32(1.01f32.to_bits())));
    assert!(!set.contains(crate::check::table_checks::Cell::Float(1.01f64.to_bits())));

    let decimal_set = batch(vec![(
        Field::new("N", DataType::Decimal128(10, 2), true),
        Arc::new(
            Decimal128Array::from(vec![Some(100), Some(120)])
                .with_precision_and_scale(10, 2)
                .unwrap(),
        ) as ArrayRef,
    )]);
    let set = match Operation::distinct("N".to_string(), Vec::new())
        .evaluate(&[decimal_set], &Budget::default())
        .unwrap()
    {
        OperationValue::Distinct(TypedDistinctValues::Numeric(set)) => set,
        _ => unreachable!(),
    };
    assert!(set.contains(crate::check::table_checks::Cell::Decimal(12, 1)));
    assert!(set.contains(crate::check::table_checks::Cell::Int(1)));
    assert!(!set.contains(crate::check::table_checks::Cell::Decimal(121, 2)));
}

#[test]
fn filter_on_int64_column_is_incompatible_at_zero_rows() {
    let batches = vec![int_batch("ARMCD", &[])];
    let operation = Operation::record_count(None, filter("ARMCD", "1"));
    let error = operation
        .evaluate(&batches, &Budget::default())
        .err()
        .unwrap();
    assert!(matches!(error, EvaluationError::IncompatibleTypes { .. }));
}

#[test]
fn record_count_accepts_any_name_type() {
    let batches = vec![int_batch("ARMCD", &[1, 2, 3])];
    let operation = Operation::record_count(Some("ARMCD".to_string()), Vec::new());
    assert_eq!(count(&operation, &batches), 3);
}

#[test]
fn empty_filter_value_is_invalid_before_binding() {
    let batches = zero_row_string_table();
    let operation = Operation::record_count(None, filter("ARMCD", ""));
    let error = operation
        .evaluate(&batches, &Budget::default())
        .err()
        .unwrap();
    assert!(matches!(error, EvaluationError::InvalidDefinition { .. }));
}

#[test]
fn empty_batch_slice_is_invalid() {
    let operation = Operation::record_count(None, Vec::new());
    let error = operation.evaluate(&[], &Budget::default()).err().unwrap();
    assert!(matches!(error, EvaluationError::InvalidDefinition { .. }));
}

// ---------------------------------------------------------------------------
// Working-set budget
// ---------------------------------------------------------------------------

#[test]
fn distinct_rejects_when_working_limit_is_too_small() {
    // Two distinct two-byte values reserve 2 * (2 + 32) = 68 bytes.
    let batches = vec![string_batch(&[("ARMCD", &[Some("AA"), Some("BB")])])];
    let budget = Budget::new(Some(40), None);
    let operation = Operation::distinct("ARMCD".to_string(), Vec::new());
    let error = operation.evaluate(&batches, &budget).err().unwrap();
    assert!(matches!(
        error,
        EvaluationError::CapacityExceeded {
            resource: CapacityResource::WorkingSet,
            ..
        }
    ));
    // The failed evaluation released its partial reservation.
    assert_eq!(budget.usage(), (0, 0));

    // The same budget succeeds on an input whose distinct set fits.
    let smaller = vec![string_batch(&[("ARMCD", &[Some("AA"), Some("AA")])])];
    match operation.evaluate(&smaller, &budget).unwrap() {
        OperationValue::Distinct(TypedDistinctValues::Text(values)) => {
            assert_eq!(values.values(), ["AA"])
        }
        _ => panic!("expected Distinct"),
    }
}

#[test]
fn distinct_succeeds_with_a_larger_working_limit() {
    let batches = vec![string_batch(&[("ARMCD", &[Some("AA"), Some("BB")])])];
    let budget = Budget::new(Some(68), None);
    let operation = Operation::distinct("ARMCD".to_string(), Vec::new());
    match operation.evaluate(&batches, &budget).unwrap() {
        OperationValue::Distinct(TypedDistinctValues::Text(values)) => {
            assert_eq!(values.values(), ["AA", "BB"])
        }
        _ => panic!("expected Distinct"),
    }
}

#[test]
fn live_distinct_values_hold_the_working_reservation() {
    let batches = vec![string_batch(&[("ARMCD", &[Some("AA")])])];
    let budget = Budget::default();
    let operation = Operation::distinct("ARMCD".to_string(), Vec::new());
    let result = operation.evaluate(&batches, &budget).unwrap();
    match result {
        OperationValue::Distinct(TypedDistinctValues::Text(values)) => {
            assert!(budget.usage().0 > 0);
            drop(values);
            assert_eq!(budget.usage(), (0, 0));
        }
        _ => panic!("expected Distinct"),
    }
}

// ---------------------------------------------------------------------------
// Operation results driving plan evaluation
// ---------------------------------------------------------------------------

fn tags(plan: &Plan, batches: Option<&[RecordBatch]>) -> Vec<String> {
    let outcome = plan.collect(batches, &Budget::default()).unwrap();
    outcome
        .chunks()
        .iter()
        .flat_map(|chunk| chunk.iter().map(|value| value.unwrap().to_string()))
        .collect()
}

fn evaluate_distinct(
    operation: &Operation,
    batches: &[RecordBatch],
    budget: &Budget,
) -> DistinctValues {
    match operation.evaluate(batches, budget).unwrap() {
        OperationValue::Distinct(TypedDistinctValues::Text(values)) => values,
        _ => panic!("expected Distinct"),
    }
}

/// The CORE-900001 TA side: `ARMCD` distinct over [A, A, null].
fn ta_armcd_batches() -> Vec<RecordBatch> {
    vec![string_batch(&[("ARMCD", &[Some("A"), Some("A"), None])])]
}

/// The CORE-900001 DM side under test.
const DM_ACTARMCD: [Option<&str>; 5] = [Some("A"), Some("SCRNFAIL"), Some("B"), None, Some("")];

fn actarmcd_armcd_plan(ta_batches: &[RecordBatch]) -> Plan {
    let set = evaluate_distinct(
        &Operation::distinct("ARMCD".to_string(), Vec::new()),
        ta_batches,
        &Budget::default(),
    );
    Plan::all([
        Plan::membership(
            "ACTARMCD".to_string(),
            vec![
                "SCRNFAIL".to_string(),
                "NOTASSGN".to_string(),
                "NOTTRT".to_string(),
                "UNPLAN".to_string(),
            ],
            crate::check::membership::MembershipMode::Whole {
                negated: true,
                case_insensitive: false,
            },
        ),
        Plan::is_not_contained_by_distinct("ACTARMCD", TypedDistinctValues::Text(set)),
    ])
}

#[test]
fn distinct_set_drives_membership() {
    let dm = vec![string_batch(&[("ACTARMCD", &DM_ACTARMCD)])];
    // Row 2 ("B") is on neither list nor in the distinct set; blank
    // values are not members either.
    assert_eq!(
        tags(&actarmcd_armcd_plan(&ta_armcd_batches()), Some(&dm)),
        ["pass", "pass", "fail", "fail", "fail"]
    );

    // The aggregated set applies identically across split DM batches.
    let dm = vec![
        string_batch(&[("ACTARMCD", &DM_ACTARMCD[..2])]),
        string_batch(&[("ACTARMCD", &DM_ACTARMCD[2..])]),
    ];
    assert_eq!(
        tags(&actarmcd_armcd_plan(&ta_armcd_batches()), Some(&dm)),
        ["pass", "pass", "fail", "fail", "fail"]
    );
}

#[test]
fn empty_set_fails_unlisted_cells() {
    let dm = vec![string_batch(&[("ACTARMCD", &DM_ACTARMCD)])];
    let zero_row_ta = vec![string_batch(&[("ARMCD", &[])])];
    // Empty distinct set: rows 0 and 2 fail the aggregated leaf while
    // row 1 is rescued by the fixed list; blank values are not members.
    assert_eq!(
        tags(&actarmcd_armcd_plan(&zero_row_ta), Some(&dm)),
        ["fail", "pass", "fail", "fail", "fail"]
    );
}

#[test]
fn empty_set_membership_edges() {
    let cells: &[Option<&str>] = &[Some("A"), None, Some("")];
    let dm = vec![string_batch(&[("ACTARMCD", cells)])];
    let set = evaluate_distinct(
        &Operation::distinct("ARMCD".to_string(), Vec::new()),
        &[string_batch(&[("ARMCD", &[])])],
        &Budget::default(),
    );
    // is_contained_by over an empty set contains nothing -> all pass.
    let plan = Plan::is_contained_by_distinct("ACTARMCD", TypedDistinctValues::Text(set));
    assert_eq!(tags(&plan, Some(&dm)), ["pass", "pass", "pass"]);

    let set = evaluate_distinct(
        &Operation::distinct("ARMCD".to_string(), Vec::new()),
        &[string_batch(&[("ARMCD", &[])])],
        &Budget::default(),
    );
    // is_not_contained_by fails every cell.
    let plan = Plan::is_not_contained_by_distinct("ACTARMCD", TypedDistinctValues::Text(set));
    assert_eq!(tags(&plan, Some(&dm)), ["fail", "fail", "fail"]);
}

#[test]
fn distinct_set_follows_the_leaf_comparator() {
    let dm = vec![string_batch(&[(
        "ACTARMCD",
        &[Some("A"), Some("a"), Some("A ")],
    )])];
    let distinct = || {
        evaluate_distinct(
            &Operation::distinct("ARMCD".to_string(), Vec::new()),
            &[string_batch(&[("ARMCD", &[Some("a")])])],
            &Budget::default(),
        )
    };
    // Case-sensitive: only "a" itself is contained.
    let plan = Plan::is_contained_by_distinct("ACTARMCD", TypedDistinctValues::Text(distinct()));
    assert_eq!(tags(&plan, Some(&dm)), ["pass", "fail", "pass"]);
    // Case-insensitive leaves share one folded copy per set: "a" and
    // "A" collapse; "A " still never matches.
    let folded = crate::check::membership::SortedList::folded(
        distinct().values(),
        crate::check::membership::CaseFold::Ascii,
        &Budget::default(),
    )
    .unwrap();
    let plan = Plan::shared_membership(
        "ACTARMCD".to_string(),
        folded,
        crate::check::membership::MembershipMode::Whole {
            negated: false,
            case_insensitive: true,
        },
    );
    assert_eq!(tags(&plan, Some(&dm)), ["fail", "fail", "pass"]);
}

#[test]
fn distinct_set_reservation_lives_with_the_plan() {
    let ta = ta_armcd_batches();
    let dm = vec![string_batch(&[("ACTARMCD", &DM_ACTARMCD)])];
    let budget = Budget::default();
    let set = evaluate_distinct(
        &Operation::distinct("ARMCD".to_string(), Vec::new()),
        &ta,
        &budget,
    );
    let held = budget.usage().0;
    assert!(held > 0);

    let plan = Plan::is_not_contained_by_distinct("ACTARMCD", TypedDistinctValues::Text(set));
    let clone = plan.clone();
    assert_eq!(budget.usage().0, held);

    // Evaluation does not rebuild or re-reserve the set.
    assert_eq!(tags(&plan, Some(&dm)).len(), 5);
    assert_eq!(budget.usage(), (held, 0));

    drop(plan);
    drop(clone);
    assert_eq!(budget.usage(), (0, 0));
}

fn bind_grouped<'a>(
    batches: &[RecordBatch],
    name: Option<&str>,
    group: &str,
    filter: &'a [(String, String)],
    budget: &'a Budget,
) -> BoundGroupedRecordCount<'a> {
    let table = validate_table(batches).unwrap();
    BoundGroupedRecordCount::bind(&table, name, group, filter, budget).unwrap()
}

#[test]
fn grouped_counts_across_batches_and_typed_empty_batch() {
    let batches = vec![
        string_batch(&[(
            "GRP",
            &[
                Some(""),
                Some("a"),
                Some("A"),
                Some(" A"),
                Some("A "),
                Some("a"),
            ],
        )]),
        string_batch(&[("GRP", &[])]),
        string_batch(&[("GRP", &[Some("B"), Some("a"), Some("B")])]),
    ];
    let budget = Budget::default();
    let bound = bind_grouped(&batches, None, "GRP", &[], &budget);
    let counts = bound.evaluate(&batches, true).unwrap();
    assert_eq!(counts.get(Some("")), 1);
    assert_eq!(counts.get(Some("a")), 3);
    assert_eq!(counts.get(Some("A")), 1);
    assert_eq!(counts.get(Some(" A")), 1);
    assert_eq!(counts.get(Some("A ")), 1);
    assert_eq!(counts.get(Some("B")), 2);
    assert_eq!(counts.get(Some("C")), 0);
    assert_eq!(counts.get(None), 0);
}

#[test]
fn grouped_requires_every_filter_condition() {
    let batches = vec![string_batch(&[
        (
            "GRP",
            &[
                Some("A"),
                Some("A"),
                Some("A"),
                Some("B"),
                Some("B"),
                Some("B"),
            ],
        ),
        (
            "F1",
            &[Some("x"), Some("x"), Some("y"), Some("x"), Some("y"), None],
        ),
        (
            "F2",
            &[
                Some("y"),
                Some("z"),
                Some("y"),
                Some("y"),
                Some("y"),
                Some("y"),
            ],
        ),
    ])];
    let conditions = vec![
        ("F1".to_string(), "x".to_string()),
        ("F2".to_string(), "y".to_string()),
    ];
    let budget = Budget::default();
    let bound = bind_grouped(&batches, None, "GRP", &conditions, &budget);
    let counts = bound.evaluate(&batches, true).unwrap();
    assert_eq!(counts.get(Some("A")), 1);
    assert_eq!(counts.get(Some("B")), 1);
}

#[test]
fn grouped_null_keys_same_dataset_vs_cross_dataset() {
    let batches = vec![string_batch(&[(
        "GRP",
        &[None, Some("A"), None, Some("A")],
    )])];
    let budget = Budget::default();
    let bound = bind_grouped(&batches, None, "GRP", &[], &budget);

    let counts = bound.evaluate(&batches, true).unwrap();
    assert_eq!(counts.get(None), 2);
    assert_eq!(counts.get(Some("A")), 2);

    let counts = bound.evaluate(&batches, false).unwrap();
    assert_eq!(counts.get(None), 0);
    assert_eq!(counts.get(Some("A")), 2);
}

#[test]
fn grouped_large_utf8_column_scans_the_same() {
    let batches = vec![large_string_batch(
        "GRP",
        &[Some("A"), None, Some("A"), Some("B")],
    )];
    let budget = Budget::default();
    let bound = bind_grouped(&batches, None, "GRP", &[], &budget);
    let counts = bound.evaluate(&batches, true).unwrap();
    assert_eq!(counts.get(Some("A")), 2);
    assert_eq!(counts.get(Some("B")), 1);
    assert_eq!(counts.get(None), 1);
}

#[test]
fn grouped_name_accepts_any_type_and_counts_physical_rows() {
    let batches = vec![batch(vec![
        (
            Field::new("N", DataType::Int64, true),
            Arc::new(Int64Array::from(vec![Some(1), None])) as ArrayRef,
        ),
        (
            Field::new("GRP", DataType::Utf8, true),
            string_array(&DataType::Utf8, &[Some("A"), Some("A")]),
        ),
    ])];
    let budget = Budget::default();
    let bound = bind_grouped(&batches, Some("N"), "GRP", &[], &budget);
    let counts = bound.evaluate(&batches, true).unwrap();
    assert_eq!(counts.get(Some("A")), 2);
}

#[test]
fn grouped_typed_zero_row_source_counts_zero() {
    let batches = vec![string_batch(&[("GRP", &[]), ("F1", &[])])];
    let conditions = filter("F1", "x");
    let budget = Budget::default();
    let bound = bind_grouped(&batches, Some("GRP"), "GRP", &conditions, &budget);
    let counts = bound.evaluate(&batches, true).unwrap();
    assert_eq!(counts.get(Some("A")), 0);
    assert_eq!(counts.get(None), 0);
}

#[test]
fn grouped_bind_errors_on_typed_empty_table() {
    let budget = Budget::default();
    let empty_filter: Vec<(String, String)> = Vec::new();

    let batches = vec![string_batch(&[("GRP", &[])])];
    let table = validate_table(&batches).unwrap();
    let error = BoundGroupedRecordCount::bind(&table, None, "OTHER", &empty_filter, &budget)
        .err()
        .unwrap();
    assert!(matches!(
        error,
        EvaluationError::UnknownColumn { ref name } if name == "OTHER"
    ));
    let error = BoundGroupedRecordCount::bind(&table, Some("N"), "GRP", &empty_filter, &budget)
        .err()
        .unwrap();
    assert!(matches!(
        error,
        EvaluationError::UnknownColumn { ref name } if name == "N"
    ));
    let conditions = filter("F1", "x");
    let error = BoundGroupedRecordCount::bind(&table, None, "GRP", &conditions, &budget)
        .err()
        .unwrap();
    assert!(matches!(
        error,
        EvaluationError::UnknownColumn { ref name } if name == "F1"
    ));

    let batches = vec![int_batch("GRP", &[])];
    let table = validate_table(&batches).unwrap();
    let error = BoundGroupedRecordCount::bind(&table, None, "GRP", &empty_filter, &budget)
        .err()
        .unwrap();
    assert!(matches!(error, EvaluationError::IncompatibleTypes { .. }));

    let batches = vec![batch(vec![
        (
            Field::new("GRP", DataType::Utf8, true),
            string_array(&DataType::Utf8, &[]),
        ),
        (
            Field::new("F1", DataType::Int64, true),
            Arc::new(Int64Array::from(Vec::<i64>::new())) as ArrayRef,
        ),
    ])];
    let table = validate_table(&batches).unwrap();
    let error = BoundGroupedRecordCount::bind(&table, None, "GRP", &conditions, &budget)
        .err()
        .unwrap();
    assert!(matches!(error, EvaluationError::IncompatibleTypes { .. }));
}

#[test]
fn grouped_empty_filter_value_is_invalid_before_binding() {
    let batches = vec![string_batch(&[("GRP", &[])])];
    let table = validate_table(&batches).unwrap();
    let conditions = filter("MISSING", "");
    let error = BoundGroupedRecordCount::bind(&table, None, "GRP", &conditions, &Budget::default())
        .err()
        .unwrap();
    assert!(matches!(error, EvaluationError::InvalidDefinition { .. }));
}

#[test]
fn increment_count_overflows_at_i64_max() {
    let mut count = i64::MAX;
    let error = increment_count(&mut count).err().unwrap();
    assert!(matches!(error, EvaluationError::InvalidOutcome { .. }));
    assert_eq!(count, i64::MAX);
}

const GROUPED_KEY_BYTES: usize = DISTINCT_ENTRY_OVERHEAD_BYTES + std::mem::size_of::<i64>() + 2;

#[test]
fn grouped_reserves_per_new_key_and_releases_on_drop() {
    let batches = vec![string_batch(&[(
        "GRP",
        &[Some("AA"), Some("BB"), Some("AA")],
    )])];
    let budget = Budget::new(Some(2 * GROUPED_KEY_BYTES), None);
    let bound = bind_grouped(&batches, None, "GRP", &[], &budget);
    assert_eq!(budget.usage(), (0, 0));
    let counts = bound.evaluate(&batches, true).unwrap();
    assert_eq!(budget.usage(), (2 * GROUPED_KEY_BYTES, 0));
    assert_eq!(counts.get(Some("AA")), 2);
    drop(counts);
    assert_eq!(budget.usage(), (0, 0));
}

#[test]
fn grouped_rejects_when_working_limit_is_too_small() {
    let batches = vec![string_batch(&[("GRP", &[Some("AA"), Some("BB")])])];
    let budget = Budget::new(Some(GROUPED_KEY_BYTES), None);
    let bound = bind_grouped(&batches, None, "GRP", &[], &budget);
    let error = bound.evaluate(&batches, true).err().unwrap();
    assert!(matches!(
        error,
        EvaluationError::CapacityExceeded {
            resource: CapacityResource::WorkingSet,
            ..
        }
    ));
    assert_eq!(budget.usage(), (0, 0));

    let smaller = vec![string_batch(&[("GRP", &[Some("AA"), Some("AA")])])];
    let bound = bind_grouped(&smaller, None, "GRP", &[], &budget);
    let counts = bound.evaluate(&smaller, true).unwrap();
    assert_eq!(counts.get(Some("AA")), 2);
}

#[test]
fn grouped_conditions_temporary_is_reserved_and_released() {
    let batches = vec![string_batch(&[
        ("GRP", &[Some("AA")]),
        ("F1", &[Some("x")]),
    ])];
    let conditions = filter("F1", "x");
    let bound_usage = std::mem::size_of::<usize>();

    let budget = Budget::new(Some(bound_usage), None);
    let bound = bind_grouped(&batches, None, "GRP", &conditions, &budget);
    assert_eq!(budget.usage(), (bound_usage, 0));
    let error = bound
        .evaluate(&[batches[0].slice(0, 0)], true)
        .err()
        .unwrap();
    assert!(matches!(
        error,
        EvaluationError::CapacityExceeded {
            resource: CapacityResource::WorkingSet,
            ..
        }
    ));
    assert_eq!(budget.usage(), (bound_usage, 0));
    drop(bound);
    assert_eq!(budget.usage(), (0, 0));

    let budget = Budget::default();
    let bound = bind_grouped(&batches, None, "GRP", &conditions, &budget);
    let counts = bound.evaluate(&batches, true).unwrap();
    assert_eq!(budget.usage(), (bound_usage + GROUPED_KEY_BYTES, 0));
    drop(counts);
    assert_eq!(budget.usage(), (bound_usage, 0));
    drop(bound);
    assert_eq!(budget.usage(), (0, 0));
}
