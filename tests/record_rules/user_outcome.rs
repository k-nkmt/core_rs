//! Public code-built rule tests for user-computed outcome columns.

use crate::common::*;
use arrow_schema::DataType;
use core_rs::{CheckOutcome, DatasetEntry, ExecutionStatus, Plan, Rule, Scope, Sensitivity};
use std::convert::Infallible;

fn outcome_rule(scope: Option<Scope>) -> Rule {
    let rule = Rule::record_data(
        Plan::all([Plan::from_outcome("LOCAL_OUTCOME")]),
        "user outcome failed",
        Sensitivity::Record,
    );
    match scope {
        Some(scope) => rule.with_scope(scope),
        None => rule,
    }
}

fn outcome_table(values: &[Option<&str>]) -> Vec<arrow_array::RecordBatch> {
    table(
        schema(&[("LOCAL_OUTCOME", DataType::Utf8, true)]),
        vec![("LOCAL_OUTCOME", utf8(values))],
    )
}

#[test]
fn per_table_errors_continue_and_excluded_tables_do_not_load() {
    let scope = Scope::default()
        .with_classes_include(vec!["FINDINGS".to_string()])
        .with_domains_exclude(vec!["QS".to_string()]);
    let rule = outcome_rule(Some(scope));
    let entries = [
        DatasetEntry::new("bad")
            .with_domain("LB")
            .with_class("FINDINGS"),
        DatasetEntry::new("missing")
            .with_domain("LB")
            .with_class("FINDINGS"),
        DatasetEntry::new("good")
            .with_domain("LB")
            .with_class("FINDINGS"),
        DatasetEntry::new("excluded")
            .with_domain("QS")
            .with_class("FINDINGS"),
    ];
    let bad = outcome_table(&[Some("pass"), Some("bad")]);
    let missing = table(
        schema(&[("OTHER", DataType::Utf8, true)]),
        vec![("OTHER", utf8(&[Some("x")]))],
    );
    let good = outcome_table(&[Some("pass")]);
    let mut excluded_loads = 0;
    let submission = rule
        .evaluate_on_submission(&entries, &core_rs::Budget::default(), |id| {
            if id == "excluded" {
                excluded_loads += 1;
            }
            Ok::<_, Infallible>(match id {
                "bad" => Some(bad.clone()),
                "missing" => Some(missing.clone()),
                "good" => Some(good.clone()),
                "excluded" => Some(outcome_table(&[Some("bad")])),
                _ => None,
            })
        })
        .unwrap_or_else(|never| match never {});

    assert_eq!(excluded_loads, 0);
    let statuses: Vec<_> = submission
        .reports()
        .iter()
        .map(|report| (report.status(), report.outcome()))
        .collect();
    assert_eq!(
        statuses,
        [
            (ExecutionStatus::Error, None),
            (ExecutionStatus::Incomplete, None),
            (ExecutionStatus::Succeeded, Some(CheckOutcome::Pass)),
            (ExecutionStatus::Succeeded, Some(CheckOutcome::Skip)),
        ]
    );
    assert!(submission.reports()[0].record_findings().is_empty());
    assert_eq!(
        submission.reports()[3].diagnostic().map(|d| d.code),
        Some("out_of_scope")
    );
}

#[test]
fn multi_batch_outcomes_preserve_original_rows() {
    let first = batch(
        schema(&[("LOCAL_OUTCOME", DataType::Utf8, true)]),
        vec![("LOCAL_OUTCOME", utf8(&[Some("fail")]))],
    );
    let second = batch(
        schema(&[("LOCAL_OUTCOME", DataType::Utf8, true)]),
        vec![("LOCAL_OUTCOME", utf8(&[Some("skip"), Some("pass")]))],
    );
    let entries = [DatasetEntry::new("target")];
    let batches = vec![first, second];
    let submission = outcome_rule(None)
        .evaluate_on_submission(&entries, &core_rs::Budget::default(), |_| {
            Ok::<_, Infallible>(Some(batches.clone()))
        })
        .unwrap_or_else(|never| match never {});
    let report = &submission.reports()[0];
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(report.record_findings()[0].origin().global_row, 0);
}
