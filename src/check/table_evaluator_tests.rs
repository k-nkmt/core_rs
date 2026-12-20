//! Internal tests for the reusable [`crate::check::engine::TableEvaluator`]:
//! evaluating several batches through one evaluator must produce the
//! same outcomes and span contexts as one [`crate::check::engine::evaluate_table`]
//! call over the same batches, while preflight and compilation run once.

use crate::check::engine::{self, EvaluationFailure, TableEvaluator};
use crate::check::plan::{Column, Operand, Plan};
use crate::check::table_checks::{
    TableCheck, TableLeafOutcomes, TableOperator, WholeTableCheck, WholeTableOutcomes,
};
use crate::core::budget::Budget;
use crate::core::error::EvaluationError;
use crate::core::outcome::RowOutcome;
use arrow_array::{Array, ArrayRef, RecordBatch, Scalar, StringArray};
use arrow_schema::{DataType, Field, Schema};
use std::sync::Arc;

fn scalar(text: &str) -> Operand {
    Operand::Scalar(Scalar::new(
        Arc::new(StringArray::from(vec![Some(text)])) as ArrayRef
    ))
}

fn batch(values: &[Option<&str>]) -> RecordBatch {
    RecordBatch::try_new(
        Arc::new(Schema::new(vec![Field::new("K", DataType::Utf8, true)])),
        vec![Arc::new(StringArray::from(values.to_vec())) as ArrayRef],
    )
    .unwrap()
}

/// `(batch_ordinal, global_base, row outcome)` tuples captured from the
/// sink in evaluation order.
fn collect(plan: &Plan, batches: &[RecordBatch]) -> Vec<(usize, usize, RowOutcome)> {
    let metadata = engine::validate_table(batches).unwrap();
    let mut seen = Vec::new();
    engine::evaluate_table(
        plan,
        batches,
        &metadata,
        &Budget::default(),
        &mut |context, tags| {
            for tag in tags {
                seen.push((context.batch_ordinal, context.global_base, tag?));
            }
            Ok(())
        },
    )
    .map_err(EvaluationFailure::into_error)
    .unwrap();
    seen
}

/// One `TableEvaluator` over two batches produces the same contexts
/// and outcomes as `evaluate_table` over both, including the empty
/// middle batch's ordinal and the later base offset.
#[test]
fn evaluator_matches_evaluate_table_across_batches() {
    let batches = vec![
        batch(&[Some("a"), Some("x")]),
        batch(&[]),
        batch(&[Some("y"), Some("b")]),
    ];
    let plan = Plan::equal_to(Column::Name("K".to_string()), scalar("x"));
    let expected = collect(&plan, &batches);
    assert_eq!(
        expected,
        vec![
            (0, 0, RowOutcome::Pass),
            (0, 0, RowOutcome::Fail),
            (2, 2, RowOutcome::Pass),
            (2, 2, RowOutcome::Pass),
        ]
    );

    let metadata = engine::validate_table(&batches).unwrap();
    let mut evaluator = TableEvaluator::new(&plan, &metadata, &Budget::default())
        .map_err(EvaluationFailure::into_error)
        .unwrap();
    let mut seen = Vec::new();
    let mut global_base = 0usize;
    for (ordinal, one) in batches.iter().enumerate() {
        evaluator
            .evaluate_batch(
                one,
                ordinal,
                global_base,
                &Budget::default(),
                &mut |context, tags| {
                    for tag in tags {
                        seen.push((context.batch_ordinal, context.global_base, tag?));
                    }
                    Ok(())
                },
            )
            .map_err(EvaluationFailure::into_error)
            .unwrap();
        global_base += one.num_rows();
    }
    assert_eq!(seen, expected);
}

/// A comparison reading an absent column is not a preflight error:
/// the evaluator constructs and every row skips.
#[test]
fn evaluator_binds_missing_column_as_row_skip() {
    let batches = vec![batch(&[Some("a")])];
    let metadata = engine::validate_table(&batches).unwrap();
    let plan = Plan::equal_to(Column::Name("MISSING".to_string()), scalar("x"));
    let mut evaluator = TableEvaluator::new(&plan, &metadata, &Budget::default())
        .map_err(EvaluationFailure::into_error)
        .unwrap();
    let mut seen = Vec::new();
    evaluator
        .evaluate_batch(
            &batches[0],
            0,
            0,
            &Budget::default(),
            &mut |_context, tags| {
                for tag in tags {
                    seen.push(tag?);
                }
                Ok(())
            },
        )
        .map_err(EvaluationFailure::into_error)
        .unwrap();
    assert_eq!(seen, vec![RowOutcome::Skip]);
}

#[test]
fn collect_evaluates_table_check() {
    let batches = vec![
        batch(&[Some("a"), Some("x")]),
        batch(&[]),
        batch(&[Some("a")]),
    ];
    let plan = Plan::table_check(TableCheck::new(
        TableOperator::UniqueSet { negated: true },
        "K".to_string(),
        Vec::new(),
    ));
    let outcome = plan.collect(Some(&batches), &Budget::default()).unwrap();
    let tags: Vec<&str> = outcome
        .chunks()
        .iter()
        .flat_map(|chunk| (0..chunk.len()).map(|row| chunk.value(row)))
        .collect();
    assert_eq!(tags, ["fail", "pass", "fail"]);
}

#[test]
fn wrong_size_table_outcome_is_rejected() {
    let batches = vec![batch(&[Some("a"), Some("a")])];
    let metadata = engine::validate_table(&batches).unwrap();
    let plan = Plan::table_check(TableCheck::new(
        TableOperator::UniqueSet { negated: true },
        "K".to_string(),
        Vec::new(),
    ));
    let mut evaluator = TableEvaluator::new(&plan, &metadata, &Budget::default())
        .map_err(EvaluationFailure::into_error)
        .unwrap();
    evaluator
        .prepared
        .table_checks
        .get_mut(&plan.id())
        .unwrap()
        .1 = Some(WholeTableOutcomes::Columns(TableLeafOutcomes::unchecked(
        vec![vec![RowOutcome::Pass]],
    )));
    let mut calls = 0usize;
    let error = evaluator
        .evaluate_batch(&batches[0], 0, 0, &Budget::default(), &mut |_, tags| {
            calls += 1;
            for tag in tags {
                tag.unwrap();
            }
            Ok(())
        })
        .err()
        .map(EvaluationFailure::into_error)
        .unwrap();
    assert_eq!(calls, 0);
    assert!(matches!(error, EvaluationError::InvalidOutcome { .. }));
}

#[test]
fn wrong_size_empty_batch_outcome_is_rejected() {
    let batches = vec![batch(&[])];
    let metadata = engine::validate_table(&batches).unwrap();
    let plan = Plan::table_check(TableCheck::new(
        TableOperator::UniqueSet { negated: true },
        "K".to_string(),
        Vec::new(),
    ));
    let mut evaluator = TableEvaluator::new(&plan, &metadata, &Budget::default())
        .map_err(EvaluationFailure::into_error)
        .unwrap();
    evaluator
        .prepared
        .table_checks
        .get_mut(&plan.id())
        .unwrap()
        .1 = Some(WholeTableOutcomes::Columns(TableLeafOutcomes::unchecked(
        vec![vec![RowOutcome::Pass]],
    )));
    let mut calls = 0usize;
    let error = evaluator
        .evaluate_batch(&batches[0], 0, 0, &Budget::default(), &mut |_, tags| {
            calls += 1;
            for tag in tags {
                tag.unwrap();
            }
            Ok(())
        })
        .err()
        .map(EvaluationFailure::into_error)
        .unwrap();
    assert_eq!(calls, 0);
    assert!(matches!(error, EvaluationError::InvalidOutcome { .. }));
}

#[test]
fn adjacent_outcomes_slice_across_empty_batches() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("G", DataType::Utf8, true),
        Field::new("O", DataType::Utf8, true),
        Field::new("N", DataType::Utf8, true),
        Field::new("V", DataType::Utf8, true),
    ]));
    let se_batch = |groups: &[Option<&str>],
                    ordering: &[Option<&str>],
                    name: &[Option<&str>],
                    value: &[Option<&str>]|
     -> RecordBatch {
        RecordBatch::try_new(
            schema.clone(),
            vec![
                Arc::new(StringArray::from(groups.to_vec())) as ArrayRef,
                Arc::new(StringArray::from(ordering.to_vec())) as ArrayRef,
                Arc::new(StringArray::from(name.to_vec())) as ArrayRef,
                Arc::new(StringArray::from(value.to_vec())) as ArrayRef,
            ],
        )
        .unwrap()
    };
    let batches = vec![
        se_batch(
            &[Some("x"), Some("x")],
            &[Some("1"), Some("2")],
            &[Some("a"), Some("b")],
            &[Some("b"), Some("a")],
        ),
        se_batch(&[], &[], &[], &[]),
        se_batch(
            &[Some("x"), Some("x"), Some("x")],
            &[Some("3"), Some("4"), Some("5")],
            &[Some("c"), Some("d"), Some("e")],
            &[Some("d"), Some("e"), Some("f")],
        ),
    ];
    let plan = Plan::table_check(WholeTableCheck::Adjacent(
        crate::check::adjacent_rows::AdjacentRows::NextCorrespondingRecord {
            name: "N".to_string(),
            value: "V".to_string(),
            within: "G".to_string(),
            ordering: "O".to_string(),
            negated: true,
        },
    ));
    let seen = collect(&plan, &batches);
    assert_eq!(
        seen,
        vec![
            (0, 0, RowOutcome::Pass),
            (0, 0, RowOutcome::Fail),
            (2, 2, RowOutcome::Fail),
            (2, 2, RowOutcome::Fail),
            (2, 2, RowOutcome::Pass),
        ]
    );
}
