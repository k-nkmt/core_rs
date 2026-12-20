//! Tests for user-authored outcome columns.

use crate::check::plan::Plan;
use crate::core::budget::Budget;
use crate::core::error::EvaluationError;
use arrow_array::{ArrayRef, Float64Array, Int64Array, LargeStringArray, RecordBatch, StringArray};
use arrow_schema::{DataType, Field, Schema};
use std::sync::Arc;

fn batch(fields: Vec<Field>, columns: Vec<ArrayRef>) -> RecordBatch {
    RecordBatch::try_new(Arc::new(Schema::new(fields)), columns)
        .expect("test columns share one row count")
}

fn collect(plan: Plan, batch: RecordBatch) -> Result<Vec<String>, EvaluationError> {
    let outcome = plan.collect(Some(&[batch]), &Budget::default())?;
    Ok(outcome
        .chunks()
        .iter()
        .flat_map(|chunk| chunk.iter())
        .map(|value| value.unwrap().to_string())
        .collect())
}

#[test]
fn utf8_and_large_utf8_tags_feed_boolean_composition() {
    for large in [false, true] {
        let values: ArrayRef = if large {
            Arc::new(LargeStringArray::from(vec![
                Some("pass"),
                Some("fail"),
                Some("skip"),
            ]))
        } else {
            Arc::new(StringArray::from(vec![
                Some("pass"),
                Some("fail"),
                Some("skip"),
            ]))
        };
        let batch = batch(
            vec![Field::new(
                "LOCAL_OUTCOME",
                if large {
                    DataType::LargeUtf8
                } else {
                    DataType::Utf8
                },
                true,
            )],
            vec![values],
        );
        let result = collect(Plan::from_outcome("LOCAL_OUTCOME"), batch).unwrap();
        assert_eq!(result, ["pass", "fail", "skip"], "large={large}");
    }
}

#[test]
fn int64_values_decode_as_row_outcomes() {
    let batch = batch(
        vec![Field::new("LOCAL_OUTCOME", DataType::Int64, true)],
        vec![Arc::new(Int64Array::from(vec![Some(0), Some(1), None]))],
    );
    let result = collect(Plan::from_outcome("LOCAL_OUTCOME"), batch).unwrap();
    assert_eq!(result, ["pass", "fail", "skip"]);
}

#[test]
fn missing_column_is_unknown_instead_of_skip() {
    let batch = batch(
        vec![Field::new("OTHER", DataType::Utf8, true)],
        vec![Arc::new(StringArray::from(vec![Some("pass")]))],
    );
    let result = collect(Plan::from_outcome("LOCAL_OUTCOME"), batch);
    assert!(
        matches!(
            result,
            Err(EvaluationError::UnknownColumn { ref name }) if name == "LOCAL_OUTCOME"
        ),
        "expected UnknownColumn, got {result:?}"
    );
}

#[test]
fn wrong_type_is_rejected_on_a_zero_row_table() {
    let batch = batch(
        vec![Field::new("LOCAL_OUTCOME", DataType::Float64, true)],
        vec![Arc::new(Float64Array::from(Vec::<Option<f64>>::new()))],
    );
    let result = collect(Plan::from_outcome("LOCAL_OUTCOME"), batch);
    assert!(
        matches!(result, Err(EvaluationError::IncompatibleTypes { .. })),
        "expected IncompatibleTypes, got {result:?}"
    );
}

#[test]
fn invalid_values_are_errors_even_when_boolean_siblings_dominate() {
    for value in [None, Some(""), Some("PASS"), Some("unknown")] {
        let outcome: ArrayRef = Arc::new(StringArray::from(vec![value]));
        let dominant: ArrayRef = Arc::new(StringArray::from(vec![Some("x")]));
        let batch = batch(
            vec![
                Field::new("LOCAL_OUTCOME", DataType::Utf8, true),
                Field::new("TEXT", DataType::Utf8, true),
            ],
            vec![outcome, dominant],
        );
        // `any` already fails on `equal_to(TEXT, x)`, but the invalid
        // user outcome must still surface rather than being hidden.
        let plan = Plan::any(vec![
            Plan::equal_to(
                crate::check::plan::Column::Name("TEXT".to_string()),
                crate::check::plan::Operand::Scalar(arrow_array::Scalar::new(Arc::new(
                    StringArray::from(vec!["x"]),
                ))),
            ),
            Plan::from_outcome("LOCAL_OUTCOME"),
        ]);
        let result = collect(plan, batch);
        assert!(
            matches!(result, Err(EvaluationError::InvalidOutcome { .. })),
            "expected InvalidOutcome for {value:?}, got {result:?}"
        );
    }
}

#[test]
fn invalid_tag_identifies_the_logical_row_across_batches() {
    let schema = Arc::new(Schema::new(vec![Field::new(
        "LOCAL_OUTCOME",
        DataType::Utf8,
        true,
    )]));
    let batches = vec![
        RecordBatch::try_new(
            schema.clone(),
            vec![Arc::new(StringArray::from(vec![Some("pass")])) as ArrayRef],
        )
        .unwrap(),
        RecordBatch::try_new(
            schema,
            vec![Arc::new(StringArray::from(vec![Some("bad")])) as ArrayRef],
        )
        .unwrap(),
    ];
    let result = Plan::from_outcome("LOCAL_OUTCOME").collect(Some(&batches), &Budget::default());
    let Err(EvaluationError::InvalidOutcome { reason }) = result else {
        panic!("expected InvalidOutcome");
    };
    assert!(reason.contains("row 2"), "unexpected message: {reason}");
}

#[test]
fn operation_references_and_qualified_columns_are_invalid_definitions() {
    for name in ["$outcome", "DM.LOCAL_OUTCOME", ""] {
        let batch = batch(
            vec![Field::new("LOCAL_OUTCOME", DataType::Utf8, true)],
            vec![Arc::new(StringArray::from(vec![Some("pass")]))],
        );
        let result = collect(Plan::from_outcome(name), batch);
        assert!(
            matches!(result, Err(EvaluationError::InvalidDefinition { .. })),
            "expected InvalidDefinition for {name:?}, got {result:?}"
        );
    }
}
