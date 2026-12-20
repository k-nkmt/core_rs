//! `evaluate_rule_on_submission`: scope on every submitted dataset,
//! a shared table cache across targets, and batch-level rejection
//! reporting — without a designated target.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, DatasetEntry, DatasetKind, ExecutionStatus, evaluate_rule_on_submission,
};
use std::cell::RefCell;
use std::collections::HashMap;

/// `AGE > 18` over `Scope.Classes: [FINDINGS]`.
const FINDINGS_AGE: &str = "Core:\n  Id: SUBAGE\n  Version: \"1\"\n  Status: Draft\n\
     Description: a test rule\n\
     Executability: Fully Executable\n\
     Authorities:\n  - Organization: CDISC\n\
     Rule Type: Record Data\n\
     Sensitivity: Record\n\
     Scope:\n  Classes:\n    Include: [FINDINGS]\n  Domains:\n    Include: [ALL]\n\
     Outcome:\n  Message: value mismatch\n\
     Check:\n  all:\n    - name: AGE\n      operator: greater_than\n      value: 18\n";

/// A scalar count Check whose only input is the shared `TS` source.
const TS_COUNT: &str = "Core:\n  Id: SUBCOUNT\n  Version: \"1\"\n  Status: Draft\n\
     Description: a test rule\n\
     Executability: Fully Executable\n\
     Authorities:\n  - Organization: CDISC\n\
     Rule Type: Record Data\n\
     Sensitivity: Dataset\n\
     Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
     Operations:\n  - id: $ts_count\n    operator: record_count\n    domain: TS\n\
     Check:\n  all:\n    - name: $ts_count\n      operator: equal_to\n      value: 2\n\
     Outcome:\n  Message: count mismatch\n  Output Variables: [$ts_count]\n";

type Tables = HashMap<String, Vec<RecordBatch>>;

fn loader<'a>(
    calls: &'a RefCell<Vec<String>>,
    tables: &'a Tables,
) -> impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, String> + 'a {
    move |id| {
        calls.borrow_mut().push(id.to_string());
        Ok(tables.get(id).cloned())
    }
}

fn age_table(values: &[Option<i64>]) -> Vec<RecordBatch> {
    vec![batch(
        schema(&[("AGE", DataType::Int64, true)]),
        vec![("AGE", int64(values))],
    )]
}

/// Two in-scope targets evaluate in order, the excluded entries —
/// a definite class mismatch and a class-less entry no named class
/// ever matches — report without loading, and each dataset ID is
/// fetched once.
#[test]
fn scope_on_every_entry_before_loading() {
    let entries = [
        DatasetEntry::new("lb.xpt").with_class("FINDINGS"),
        DatasetEntry::new("vs.xpt").with_class("FINDINGS"),
        DatasetEntry::new("dm.xpt").with_class("SPECIAL PURPOSE"),
        DatasetEntry::new("unknown.xpt"),
    ];
    let tables: Tables = HashMap::from([
        ("lb.xpt".to_string(), age_table(&[Some(18)])),
        ("vs.xpt".to_string(), age_table(&[Some(19)])),
    ]);
    let calls = RefCell::new(Vec::new());
    let report = evaluate_rule_on_submission(
        FINDINGS_AGE,
        &entries,
        &Budget::default(),
        loader(&calls, &tables),
    )
    .unwrap();

    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert!(report.diagnostic().is_none());
    let reports = report.reports();
    let summary: Vec<_> = reports
        .iter()
        .map(|report| (report.dataset_id(), report.status(), report.outcome()))
        .collect();
    assert_eq!(
        summary,
        [
            (
                "lb.xpt",
                ExecutionStatus::Succeeded,
                Some(CheckOutcome::Pass)
            ),
            (
                "vs.xpt",
                ExecutionStatus::Succeeded,
                Some(CheckOutcome::Fail)
            ),
            (
                "dm.xpt",
                ExecutionStatus::Succeeded,
                Some(CheckOutcome::Skip)
            ),
            (
                "unknown.xpt",
                ExecutionStatus::Succeeded,
                Some(CheckOutcome::Skip)
            ),
        ]
    );
    // The class-less entry is a definite class exclusion, diagnosed
    // like the mismatch.
    let diagnostic = reports[3].diagnostic().expect("out-of-scope diagnostic");
    assert_eq!(diagnostic.code, "out_of_scope");
    assert_eq!(diagnostic.path.as_deref(), Some("Scope.Classes"));
    assert_eq!(reports[1].record_findings().len(), 1);
    assert_eq!(reports[1].record_findings()[0].origin().global_row, 0);
    assert_eq!(calls.borrow().as_slice(), ["lb.xpt", "vs.xpt"]);
}

/// Three in-scope targets share the explicit `domain: TS` operation
/// source through one cache: one loader call total.
#[test]
fn shared_operation_source_loads_once_across_targets() {
    let entries = [
        DatasetEntry::new("lb.xpt"),
        DatasetEntry::new("vs.xpt"),
        DatasetEntry::new("ts.xpt").with_domain("TS"),
    ];
    let ts = vec![batch(
        schema(&[("TSPARMCD", DataType::Utf8, true)]),
        vec![("TSPARMCD", utf8(&[Some("TRT"), Some("RANDQT")]))],
    )];
    let tables: Tables = HashMap::from([("ts.xpt".to_string(), ts)]);
    let calls = RefCell::new(Vec::new());
    let report = evaluate_rule_on_submission(
        TS_COUNT,
        &entries,
        &Budget::default(),
        loader(&calls, &tables),
    )
    .unwrap();

    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    for entry_report in report.reports() {
        assert_eq!(entry_report.status(), ExecutionStatus::Succeeded);
        assert_eq!(entry_report.outcome(), Some(CheckOutcome::Fail));
        let values = entry_report
            .dataset_finding()
            .expect("a dataset finding")
            .scalar_values();
        assert_eq!(values[0].source_dataset_id(), Some("ts.xpt"));
    }
    assert_eq!(calls.borrow().as_slice(), ["ts.xpt"]);
}

#[test]
fn physical_match_and_logical_domain_share_the_same_loader() {
    let rule = FINDINGS_AGE.replace(
        "Outcome:",
        "Match Datasets: [{Name: LB, Keys: [AGE]}]\nOutcome:",
    );
    let entries = [
        DatasetEntry::new("vs")
            .with_name("VS")
            .with_domain("VS")
            .with_class("FINDINGS"),
        DatasetEntry::new("lb1")
            .with_name("LB1")
            .with_domain("LB")
            .with_kind(DatasetKind::Split),
        DatasetEntry::new("lb2")
            .with_name("LB2")
            .with_domain("LB")
            .with_kind(DatasetKind::Split),
        DatasetEntry::new("lb")
            .with_name("LB")
            .with_domain("LB")
            .with_class("FINDINGS"),
    ];
    let mut tables: Tables = HashMap::from([
        ("vs".into(), age_table(&[Some(19)])),
        ("lb".into(), age_table(&[Some(19)])),
    ]);
    let report = evaluate_rule_on_submission(&rule, &entries, &Budget::default(), |id| {
        tables
            .remove(id)
            .map(Some)
            .ok_or_else(|| format!("unexpected loader call for {id}"))
    })
    .unwrap();
    assert!(tables.is_empty());
    assert_eq!(report.reports()[0].outcome(), Some(CheckOutcome::Fail));
    assert_eq!(report.reports()[3].outcome(), Some(CheckOutcome::Fail));
}

/// A duplicate dataset ID rejects the batch: no reports, no loads.
#[test]
fn duplicate_id_is_an_outer_error() {
    let entries = [DatasetEntry::new("lb.xpt"), DatasetEntry::new("lb.xpt")];
    let tables = Tables::new();
    let calls = RefCell::new(Vec::new());
    let report = evaluate_rule_on_submission(
        FINDINGS_AGE,
        &entries,
        &Budget::default(),
        loader(&calls, &tables),
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(report.diagnostic().is_some());
    assert!(report.reports().is_empty());
    assert!(calls.borrow().is_empty());
}

/// A malformed definition rejects the batch before any load — even
/// with no entries at all.
#[test]
fn invalid_yaml_is_an_outer_error() {
    let tables = Tables::new();
    let calls = RefCell::new(Vec::new());
    let report =
        evaluate_rule_on_submission("Check: [", &[], &Budget::default(), loader(&calls, &tables))
            .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(report.diagnostic().is_some());
    assert!(report.reports().is_empty());
    assert!(calls.borrow().is_empty());
}
