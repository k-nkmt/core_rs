//! The specification's IDVAR/VISIT acceptance example, including nested
//! boolean composition, multi-batch splitting, and plan reuse against a
//! reordered table.

use crate::common::*;
use arrow_array::{Array, RecordBatch};
use arrow_schema::DataType;
use core_rs::{Budget, Column, Operand, Plan};
use std::sync::Arc;

fn idvar_visit_schema() -> Arc<arrow_schema::Schema> {
    schema(&[
        ("IDVAR", DataType::Utf8, true),
        ("VISIT", DataType::Utf8, true),
    ])
}

fn idvar() -> arrow_array::ArrayRef {
    utf8(&[Some("VISIT"), Some("VISITNUM"), None])
}

fn visit() -> arrow_array::ArrayRef {
    utf8(&[Some("SCREENING"), Some("VISITNUM"), None])
}

fn plan_a() -> Plan {
    Plan::equal_to(
        Column::Name("IDVAR".to_string()),
        scalar_utf8(Some("VISIT")),
    )
}

fn plan_b() -> Plan {
    eq_name("IDVAR", "VISIT")
}

fn plan_ne() -> Plan {
    Plan::not_equal_to(
        Column::Name("IDVAR".to_string()),
        Operand::Column(Column::Name("VISIT".to_string())),
    )
}

#[test]
fn spec_example_all_seven_outcomes() {
    let table = table(
        idvar_visit_schema(),
        vec![("IDVAR", idvar()), ("VISIT", visit())],
    );
    let budget = Budget::default();

    let cases: Vec<(Plan, Vec<&str>)> = vec![
        (plan_a(), vec!["fail", "pass", "pass"]),
        (plan_b(), vec!["pass", "fail", "pass"]),
        (plan_ne(), vec!["fail", "pass", "pass"]),
        (
            Plan::all([plan_a(), plan_b()]),
            vec!["pass", "pass", "pass"],
        ),
        (
            Plan::any([plan_a(), plan_b()]),
            vec!["fail", "fail", "pass"],
        ),
        (Plan::not(plan_a()), vec!["pass", "fail", "fail"]),
        (
            Plan::all([Plan::any([plan_a(), plan_b()]), Plan::not(plan_a())]),
            vec!["pass", "fail", "pass"],
        ),
    ];

    for (plan, expected) in cases {
        let outcome = plan.collect(Some(&table), &budget).unwrap();
        assert_eq!(tags(&outcome), expected);
    }
}

#[test]
fn spec_example_matches_across_multiple_batches() {
    // Same logical rows split into two batches; per-batch outcome chunks
    // must concatenate to the same sequence.
    let schema = idvar_visit_schema();
    let batch0 = batch(
        schema.clone(),
        vec![
            ("IDVAR", utf8(&[Some("VISIT"), Some("VISITNUM")])),
            ("VISIT", utf8(&[Some("SCREENING"), Some("VISITNUM")])),
        ],
    );
    let batch1 = batch(
        schema,
        vec![("IDVAR", utf8(&[None])), ("VISIT", utf8(&[None]))],
    );
    let table = vec![batch0, batch1];

    let plan = Plan::all([Plan::any([plan_a(), plan_b()]), Plan::not(plan_a())]);
    let outcome = plan.collect(Some(&table), &Budget::default()).unwrap();
    assert_eq!(tags(&outcome), ["pass", "fail", "pass"]);
    // One chunk per non-empty batch.
    assert_eq!(outcome.chunks().len(), 2);
    assert_eq!(outcome.chunks()[0].len(), 2);
    assert_eq!(outcome.chunks()[1].len(), 1);
}

#[test]
fn plan_resolves_names_against_reordered_table() {
    // The same plan must bind VISIT/IDVAR by name on each collect, so a
    // table with swapped column order produces identical outcomes.
    let forward = table(
        idvar_visit_schema(),
        vec![("IDVAR", idvar()), ("VISIT", visit())],
    );
    let reordered_schema = schema(&[
        ("VISIT", DataType::Utf8, true),
        ("IDVAR", DataType::Utf8, true),
    ]);
    let reordered = table(
        reordered_schema,
        vec![("VISIT", visit()), ("IDVAR", idvar())],
    );

    let plan = Plan::all([Plan::any([plan_a(), plan_b()]), Plan::not(plan_a())]);
    let budget = Budget::default();
    let first = plan.collect(Some(&forward), &budget).unwrap();
    let second = plan.collect(Some(&reordered), &budget).unwrap();
    assert_eq!(tags(&first), tags(&second));
    assert_eq!(tags(&second), ["pass", "fail", "pass"]);
}

#[test]
fn empty_batches_contribute_no_chunks() {
    let schema = idvar_visit_schema();
    let empty: RecordBatch = RecordBatch::new_empty(schema.clone());
    let full = batch(schema, vec![("IDVAR", idvar()), ("VISIT", visit())]);
    let table = vec![empty, full];
    let outcome = plan_b().collect(Some(&table), &Budget::default()).unwrap();
    assert_eq!(tags(&outcome), ["pass", "fail", "pass"]);
    assert_eq!(outcome.chunks().len(), 1);
}
