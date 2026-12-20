//! Standalone variable-length aggregation tests:
//! `global_max_variable_length`/`global_min_variable_length` over
//! `variable_length` and `max_variable_value_length` over
//! `variable_max_value_length`, each grouped by `variable_name` on
//! the evaluated length-summary table shape — multi-batch folds,
//! all-null vs `0` preservation, skip rules, dtype/binding errors
//! on typed-empty tables, and budget release.

use crate::common::{batch, int64, schema, utf8};
use arrow_schema::DataType;
use core_rs::{Budget, EvaluationError, operations};

/// The `(variable_name, variable_length, variable_max_value_length)`
/// summary schema.
fn length_schema() -> std::sync::Arc<arrow_schema::Schema> {
    schema(&[
        ("variable_name", DataType::Utf8, true),
        ("variable_length", DataType::Int64, true),
        ("variable_max_value_length", DataType::Int64, true),
    ])
}

/// Two summary batches: `AEDECOD` declared 3 then 9 (measured 0 then
/// 2), `AESEQ` null lengths everywhere, `AETERM` declared 1 then
/// null (measured 0 then null), plus a null and an empty name row
/// that must never register.
fn length_batches() -> Vec<arrow_array::RecordBatch> {
    let shared = length_schema();
    vec![
        batch(
            shared.clone(),
            vec![
                (
                    "variable_name",
                    utf8(&[Some("AEDECOD"), Some("AESEQ"), Some("AETERM"), None]),
                ),
                ("variable_length", int64(&[Some(3), None, Some(1), Some(7)])),
                (
                    "variable_max_value_length",
                    int64(&[Some(0), None, Some(0), Some(9)]),
                ),
            ],
        ),
        batch(
            shared,
            vec![
                (
                    "variable_name",
                    utf8(&[Some("AEDECOD"), Some("AETERM"), Some("")]),
                ),
                ("variable_length", int64(&[Some(9), None, Some(99)])),
                (
                    "variable_max_value_length",
                    int64(&[Some(2), None, Some(8)]),
                ),
            ],
        ),
    ]
}

#[test]
fn global_max_variable_length_folds_across_batches() {
    let values =
        operations::global_max_variable_length(&length_batches(), &Budget::default()).unwrap();
    let values = values.values();
    // Lexical key order; `AESEQ` present-but-all-null is `None`,
    // distinct from an absent name; the null/`""` name rows left no
    // key.
    let keys: Vec<&str> = values.keys().map(String::as_str).collect();
    assert_eq!(keys, ["AEDECOD", "AESEQ", "AETERM"]);
    assert_eq!(values["AEDECOD"], Some(9));
    assert_eq!(values["AESEQ"], None);
    assert_eq!(values["AETERM"], Some(1));
    assert_eq!(values.get("AEBODSYS"), None);
}

#[test]
fn global_min_variable_length_keeps_the_smallest() {
    let values =
        operations::global_min_variable_length(&length_batches(), &Budget::default()).unwrap();
    let values = values.values();
    assert_eq!(values["AEDECOD"], Some(3));
    assert_eq!(values["AESEQ"], None);
    assert_eq!(values["AETERM"], Some(1));
}

#[test]
fn max_variable_value_length_preserves_zero() {
    let values =
        operations::max_variable_value_length(&length_batches(), &Budget::default()).unwrap();
    let values = values.values();
    // `AEDECOD` measured 0 then 2 -> 2; `AETERM` measured 0 then
    // null -> `0` survives as an ordinary value, not `None`.
    assert_eq!(values["AEDECOD"], Some(2));
    assert_eq!(values["AETERM"], Some(0));
    assert_eq!(values["AESEQ"], None);
}

#[test]
fn variable_names_compare_case_exactly() {
    let shared = length_schema();
    let batches = vec![batch(
        shared,
        vec![
            ("variable_name", utf8(&[Some("AETERM"), Some("aeterm")])),
            ("variable_length", int64(&[Some(1), Some(20)])),
            ("variable_max_value_length", int64(&[Some(0), Some(0)])),
        ],
    )];
    let values = operations::global_max_variable_length(&batches, &Budget::default()).unwrap();
    let values = values.values();
    let keys: Vec<&str> = values.keys().map(String::as_str).collect();
    assert_eq!(keys, ["AETERM", "aeterm"]);
    assert_eq!(values["AETERM"], Some(1));
    assert_eq!(values["aeterm"], Some(20));
}

#[test]
fn typed_empty_table_yields_an_empty_map() {
    let empty = vec![batch(
        length_schema(),
        vec![
            ("variable_name", utf8(&[])),
            ("variable_length", int64(&[])),
            ("variable_max_value_length", int64(&[])),
        ],
    )];
    for result in [
        operations::global_max_variable_length(&empty, &Budget::default()),
        operations::global_min_variable_length(&empty, &Budget::default()),
        operations::max_variable_value_length(&empty, &Budget::default()),
    ] {
        assert!(result.unwrap().values().is_empty());
    }
}

#[test]
fn missing_or_mistyped_columns_fail_before_any_scan() {
    // A typed zero-row table still validates the required columns.
    let no_length = vec![batch(
        schema(&[("variable_name", DataType::Utf8, true)]),
        vec![("variable_name", utf8(&[]))],
    )];
    assert!(matches!(
        operations::global_max_variable_length(&no_length, &Budget::default()),
        Err(EvaluationError::UnknownColumn { .. })
    ));
    let wrong_dtype = vec![batch(
        schema(&[
            ("variable_name", DataType::Utf8, true),
            ("variable_length", DataType::Utf8, true),
        ]),
        vec![("variable_name", utf8(&[])), ("variable_length", utf8(&[]))],
    )];
    assert!(matches!(
        operations::global_min_variable_length(&wrong_dtype, &Budget::default()),
        Err(EvaluationError::IncompatibleTypes { .. })
    ));
    let wrong_name_dtype = vec![batch(
        schema(&[
            ("variable_name", DataType::Int64, true),
            ("variable_length", DataType::Int64, true),
        ]),
        vec![
            ("variable_name", int64(&[])),
            ("variable_length", int64(&[])),
        ],
    )];
    assert!(matches!(
        operations::max_variable_value_length(&wrong_name_dtype, &Budget::default()),
        Err(EvaluationError::IncompatibleTypes { .. })
    ));
    // An empty batch list is a definition error, like every direct
    // table operation.
    assert!(operations::global_max_variable_length(&[], &Budget::default()).is_err());
}

#[test]
fn a_small_budget_fails_without_a_partial_result() {
    let budget = Budget::new(Some(8), None);
    assert!(matches!(
        operations::global_max_variable_length(&length_batches(), &budget),
        Err(EvaluationError::CapacityExceeded { .. })
    ));
    // The failed reservation released fully.
    assert_eq!(budget.usage(), (0, 0));
    // Even a one-byte result budget rejects a non-empty keyed map and
    // releases fully, while an empty map still allocates no B-tree nodes.
    let tiny_result = Budget::new(None, Some(1));
    assert!(matches!(
        operations::global_max_variable_length(&length_batches(), &tiny_result),
        Err(EvaluationError::CapacityExceeded { .. })
    ));
    assert_eq!(tiny_result.usage(), (0, 0));
    let empty = vec![batch(
        length_schema(),
        vec![
            ("variable_name", utf8(&[])),
            ("variable_length", int64(&[])),
            ("variable_max_value_length", int64(&[])),
        ],
    )];
    assert!(operations::global_max_variable_length(&empty, &Budget::new(None, Some(0))).is_ok());

    // A held result keeps its reservation; dropping releases it.
    let budget = Budget::new(Some(1 << 20), Some(1 << 20));
    let result = operations::global_max_variable_length(&length_batches(), &budget).unwrap();
    assert!(budget.usage().1 > 0);
    drop(result);
    assert_eq!(budget.usage(), (0, 0));
}
