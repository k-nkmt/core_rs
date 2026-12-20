//! Definition, resolution, and shape errors rejected before data scans.

use crate::common::*;
use arrow_array::{ArrayRef, Int64Array, Scalar, UInt8Array};
use arrow_schema::DataType;
use core_rs::{Budget, Column, EvaluationError, Operand, Plan};
use std::sync::Arc;

fn collect(plan: &Plan, table: Option<&[arrow_array::RecordBatch]>) -> Result<(), EvaluationError> {
    plan.collect(table, &Budget::default()).map(|_| ())
}

#[test]
fn missing_named_column_rows_skip() {
    let table = table(
        schema(&[("A", DataType::Utf8, true)]),
        vec![("A", utf8(&[Some("x")]))],
    );
    let plan = eq_name("A", "B");
    let outcome = plan.collect(Some(&table), &Budget::default()).unwrap();
    let tags: Vec<_> = outcome
        .chunks()
        .iter()
        .flat_map(|chunk| chunk.iter().map(|value| value.unwrap().to_string()))
        .collect();
    assert_eq!(tags, ["skip"]);
}

#[test]
fn duplicate_named_column_is_ambiguous() {
    // Two fields named "A" in one schema.
    let schema = Arc::new(arrow_schema::Schema::new(vec![
        arrow_schema::Field::new("A", DataType::Utf8, true),
        arrow_schema::Field::new("A", DataType::Utf8, true),
    ]));
    let batch = arrow_array::RecordBatch::try_new(
        schema,
        vec![
            utf8(&[Some("x")]) as ArrayRef,
            utf8(&[Some("y")]) as ArrayRef,
        ],
    )
    .unwrap();
    let table = vec![batch];
    let plan = eq_name("A", "A");
    assert_eq!(
        collect(&plan, Some(&table)),
        Err(EvaluationError::AmbiguousColumn {
            name: "A".to_string()
        })
    );
}

#[test]
fn batches_must_share_one_ordered_field_list() {
    let a = batch(
        schema(&[("A", DataType::Utf8, true)]),
        vec![("A", utf8(&[Some("x")]))],
    );
    // Same names/types but different nullability.
    let b = batch(
        schema(&[("A", DataType::Utf8, false)]),
        vec![("A", utf8(&[Some("y")]))],
    );
    let table = vec![a.clone(), b.clone()];
    let plan = Plan::equal_to(Column::Name("A".to_string()), scalar_utf8(Some("x")));
    assert!(matches!(
        collect(&plan, Some(&table)),
        Err(EvaluationError::InvalidDefinition { .. })
    ));

    // Same fields, reordered.
    let c = batch(
        schema(&[("A", DataType::Utf8, true), ("B", DataType::Utf8, true)]),
        vec![("A", utf8(&[Some("x")])), ("B", utf8(&[Some("x")]))],
    );
    let d = batch(
        schema(&[("B", DataType::Utf8, true), ("A", DataType::Utf8, true)]),
        vec![("B", utf8(&[Some("x")])), ("A", utf8(&[Some("x")]))],
    );
    let table = vec![c, d];
    assert!(matches!(
        collect(&plan, Some(&table)),
        Err(EvaluationError::InvalidDefinition { .. })
    ));

    // An empty batch slice is not a table.
    assert!(matches!(
        collect(&plan, Some(&[])),
        Err(EvaluationError::InvalidDefinition { .. })
    ));
}

#[test]
fn empty_boolean_groups_are_rejected() {
    let table = table(
        schema(&[("A", DataType::Utf8, true)]),
        vec![("A", utf8(&[Some("x")]))],
    );
    for plan in [
        Plan::all(Vec::<Plan>::new()),
        Plan::any(Vec::<Plan>::new()),
        Plan::all([Plan::any(Vec::<Plan>::new()), eq_name("A", "A")]),
    ] {
        assert!(matches!(
            collect(&plan, Some(&table)),
            Err(EvaluationError::InvalidDefinition { .. })
        ));
    }
}

#[test]
fn named_and_direct_columns_cannot_mix() {
    let direct = Column::Chunks(vec![utf8(&[Some("x")])]);
    let mixed = Plan::equal_to(direct, Operand::Column(Column::Name("A".to_string())));
    assert!(matches!(
        mixed.collect(None, &Budget::default()),
        Err(EvaluationError::InvalidDefinition { .. })
    ));

    // Named columns also cannot be evaluated without a table.
    let named = eq_name("A", "B");
    assert!(matches!(
        named.collect(None, &Budget::default()),
        Err(EvaluationError::InvalidDefinition { .. })
    ));

    // Direct chunks cannot be evaluated against a table.
    let table = table(
        schema(&[("A", DataType::Utf8, true)]),
        vec![("A", utf8(&[Some("x")]))],
    );
    let direct_plan = Plan::equal_to(
        Column::Chunks(vec![utf8(&[Some("x")])]),
        scalar_utf8(Some("x")),
    );
    assert!(matches!(
        direct_plan.collect(Some(&table), &Budget::default()),
        Err(EvaluationError::InvalidDefinition { .. })
    ));
}

#[test]
fn unsupported_types_fail_even_without_rows() {
    // Zero rows, all null, and null-free variants all reject: the
    // declared type is unsupported, not the data.
    let uint8_zero: ArrayRef = Arc::new(UInt8Array::from(Vec::<u8>::new()));
    let uint8_null: ArrayRef = Arc::new(UInt8Array::from(vec![None, None]));
    let int_zero: ArrayRef = Arc::new(Int64Array::from(Vec::<i64>::new()));

    let plan = Plan::equal_to(Column::Chunks(vec![uint8_zero]), scalar_int64(Some(0)));
    assert!(matches!(
        plan.collect(None, &Budget::default()),
        Err(EvaluationError::UnsupportedType { .. })
    ));

    let plan = Plan::equal_to(Column::Chunks(vec![uint8_null]), scalar_int64(Some(0)));
    assert!(matches!(
        plan.collect(None, &Budget::default()),
        Err(EvaluationError::UnsupportedType { .. })
    ));

    // An empty-but-typed column still evaluates empty (Int64 works).
    let plan = Plan::equal_to(Column::Chunks(vec![int_zero]), scalar_int64(Some(0)));
    assert!(plan.collect(None, &Budget::default()).is_ok());

    // A named table column with an unsupported type fails too.
    let table = table(
        schema(&[("F", DataType::UInt8, true)]),
        vec![("F", Arc::new(UInt8Array::from(vec![1])) as ArrayRef)],
    );
    let plan = Plan::equal_to(
        Column::Name("F".to_string()),
        Operand::Scalar(Scalar::new(Arc::new(UInt8Array::from(vec![1])) as ArrayRef)),
    );
    assert!(matches!(
        plan.collect(Some(&table), &Budget::default()),
        Err(EvaluationError::UnsupportedType { .. })
    ));
}

#[test]
fn operand_type_mismatch_is_rejected() {
    // Utf8 column against an Int64 scalar.
    let plan = Plan::equal_to(
        Column::Chunks(vec![utf8(&[Some("1")])]),
        scalar_int64(Some(1)),
    );
    assert!(matches!(
        plan.collect(None, &Budget::default()),
        Err(EvaluationError::IncompatibleTypes { .. })
    ));

    // Int64 column against a string scalar.
    let plan = Plan::equal_to(
        Column::Chunks(vec![int64(&[Some(1)])]),
        scalar_utf8(Some("1")),
    );
    assert!(matches!(
        plan.collect(None, &Budget::default()),
        Err(EvaluationError::IncompatibleTypes { .. })
    ));
}

#[test]
fn chunks_in_one_column_must_share_one_declared_type() {
    let mixed: Vec<ArrayRef> = vec![
        utf8(&[Some("a")]),
        Arc::new(Int64Array::from(vec![1])) as ArrayRef,
    ];
    let plan = Plan::equal_to(Column::Chunks(mixed), scalar_utf8(Some("a")));
    assert!(matches!(
        plan.collect(None, &Budget::default()),
        Err(EvaluationError::IncompatibleTypes { .. })
    ));
}

#[test]
fn direct_columns_must_align_in_total_rows() {
    // One row on the left, three on the right.
    let plan = Plan::equal_to(
        Column::Chunks(vec![utf8(&[Some("a")])]),
        Operand::Column(Column::Chunks(vec![utf8(&[
            Some("a"),
            Some("b"),
            Some("c"),
        ])])),
    );
    assert!(matches!(
        plan.collect(None, &Budget::default()),
        Err(EvaluationError::RowAlignment { .. })
    ));

    // A column with no chunks at all is a definition error.
    let plan = Plan::equal_to(Column::Chunks(vec![]), scalar_utf8(Some("a")));
    assert!(matches!(
        plan.collect(None, &Budget::default()),
        Err(EvaluationError::InvalidDefinition { .. })
    ));
}

#[test]
fn standalone_plan_identity_rules() {
    let left = utf8(&[Some("a"), Some("b")]);
    let right = utf8(&[Some("a"), Some("c")]);

    // Two independently created comparisons are rejected even when they
    // share the same Arrow arrays.
    let first = Plan::equal_to(
        Column::Chunks(vec![left.clone()]),
        Operand::Column(Column::Chunks(vec![right.clone()])),
    );
    let second = Plan::equal_to(
        Column::Chunks(vec![left.clone()]),
        Operand::Column(Column::Chunks(vec![right.clone()])),
    );
    let composed = Plan::all([first, second]);
    assert!(matches!(
        composed.collect(None, &Budget::default()),
        Err(EvaluationError::RowAlignment { .. })
    ));

    // Cloned plans share one row domain and compose.
    let base = Plan::equal_to(
        Column::Chunks(vec![left]),
        Operand::Column(Column::Chunks(vec![right])),
    );
    let composed = Plan::all([base.clone(), Plan::not(base.clone()), base]);
    let outcome = composed.collect(None, &Budget::default()).unwrap();
    // equal_to: [fail, pass]; not: [pass, fail]; all fails only where
    // every child fails → [pass, pass].
    assert_eq!(tags(&outcome), ["pass", "pass"]);
}

#[test]
fn named_column_plans_compose_freely() {
    // Named-column plans are always free to compose: they share the
    // table's row domain.
    let table = table(
        schema(&[
            ("A", DataType::Utf8, true),
            ("B", DataType::Utf8, true),
            ("C", DataType::Utf8, true),
        ]),
        vec![
            ("A", utf8(&[Some("x"), Some("x")])),
            ("B", utf8(&[Some("x"), Some("y")])),
            ("C", utf8(&[Some("z"), Some("z")])),
        ],
    );
    let ab = eq_name("A", "B");
    let ac = eq_name("A", "C");
    let outcome = Plan::any([ab, ac])
        .collect(Some(&table), &Budget::default())
        .unwrap();
    // A==B fails on row 0 (x vs z for C), A==C never equal → pass;
    // row 1: A vs B differs and A vs C differs → pass.
    assert_eq!(tags(&outcome), ["fail", "pass"]);
}
