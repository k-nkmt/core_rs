//! Internal tests for boolean composition semantics that the public API
//! cannot produce directly: `skip` propagation and rejection of null or
//! undefined outcome codes.
//!
//! These tests feed precomputed `Int64` outcome-code columns through the
//! same `OutcomeColumn` decoding and direct Boolean composition path used
//! by rule evaluation.

use crate::check::boolean::BooleanKind;
use crate::check::plan::Plan;
use crate::core::budget::Budget;
use crate::core::error::EvaluationError;
use crate::core::outcome::RowOutcome;
use arrow_array::{ArrayRef, Int64Array, RecordBatch};
use arrow_schema::{DataType, Field, Schema};
use std::sync::Arc;

fn code_column(values: &[Option<i64>]) -> ArrayRef {
    Arc::new(Int64Array::from(values.to_vec()))
}

fn code(outcome: RowOutcome) -> Option<i64> {
    Some(outcome.code())
}

/// Runs one boolean plan over named outcome-code columns and returns the
/// outcome tags, or the evaluation error.
fn run_boolean(
    kind: BooleanKind,
    children: &[&str],
    columns: &[(&str, ArrayRef)],
) -> Result<Vec<String>, EvaluationError> {
    let leaves: Vec<Plan> = children
        .iter()
        .map(|name| Plan::outcome_column(*name))
        .collect();
    let plan = match kind {
        BooleanKind::All => Plan::all(leaves),
        BooleanKind::Any => Plan::any(leaves),
        BooleanKind::Not => Plan::not(
            leaves
                .into_iter()
                .next()
                .expect("not tests provide one child"),
        ),
    };
    let schema = Arc::new(Schema::new(
        columns
            .iter()
            .map(|(name, _)| Field::new(*name, DataType::Int64, true))
            .collect::<Vec<_>>(),
    ));
    let batch = RecordBatch::try_new(
        schema,
        columns
            .iter()
            .map(|(_, array)| array.clone())
            .collect::<Vec<_>>(),
    )
    .expect("test columns share one row count");
    let array = plan.collect(Some(&[batch]), &Budget::default())?;
    Ok(array
        .chunks()
        .iter()
        .flat_map(|chunk| chunk.iter())
        .map(|value| value.unwrap().to_string())
        .collect())
}

#[test]
fn all_with_skip_child_yields_skip() {
    let columns = [
        (
            "t0",
            code_column(&[code(RowOutcome::Pass), code(RowOutcome::Pass)]),
        ),
        (
            "t1",
            code_column(&[code(RowOutcome::Skip), code(RowOutcome::Pass)]),
        ),
    ];
    let result = run_boolean(BooleanKind::All, &["t0", "t1"], &columns).unwrap();
    assert_eq!(result, ["skip", "pass"]);
}

#[test]
fn any_short_circuits_to_a_decided_failure_but_preserves_unresolved_skip() {
    let columns = [
        (
            "t0",
            code_column(&[
                code(RowOutcome::Fail),
                code(RowOutcome::Pass),
                code(RowOutcome::Pass),
                code(RowOutcome::Skip),
            ]),
        ),
        (
            "t1",
            code_column(&[
                code(RowOutcome::Skip),
                code(RowOutcome::Pass),
                code(RowOutcome::Skip),
                code(RowOutcome::Fail),
            ]),
        ),
    ];
    let result = run_boolean(BooleanKind::Any, &["t0", "t1"], &columns).unwrap();
    assert_eq!(result, ["fail", "pass", "skip", "fail"]);
}

#[test]
fn not_preserves_skip() {
    let columns = [(
        "t0",
        code_column(&[
            code(RowOutcome::Skip),
            code(RowOutcome::Pass),
            code(RowOutcome::Fail),
        ]),
    )];
    let result = run_boolean(BooleanKind::Not, &["t0"], &columns).unwrap();
    assert_eq!(result, ["skip", "fail", "pass"]);
}

#[test]
fn null_child_outcome_is_an_error() {
    // `all` would report `skip` from the valid sibling; a null child
    // must still surface as an error rather than be hidden by it.
    let columns = [
        ("t0", code_column(&[code(RowOutcome::Skip)])),
        ("t1", code_column(&[None])),
    ];
    let result = run_boolean(BooleanKind::All, &["t0", "t1"], &columns);
    assert!(
        matches!(result, Err(EvaluationError::InvalidOutcome { .. })),
        "expected InvalidOutcome, got {result:?}"
    );
}

#[test]
fn undefined_child_outcome_is_an_error_even_when_dominated() {
    // `any` would fail on the valid child anyway; the invalid sibling
    // must still surface as an error rather than a pass/fail/skip.
    let columns = [
        ("t0", code_column(&[code(RowOutcome::Fail)])),
        ("t1", code_column(&[Some(7)])),
    ];
    let result = run_boolean(BooleanKind::Any, &["t0", "t1"], &columns);
    assert!(
        matches!(result, Err(EvaluationError::InvalidOutcome { .. })),
        "expected InvalidOutcome, got {result:?}"
    );
}
