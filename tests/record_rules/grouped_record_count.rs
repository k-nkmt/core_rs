use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, Column, DatasetEntry, ExecutionStatus, OutputValue, Plan, Rule,
    RuleOperation, Scope, Sensitivity, evaluate_rule_on_submission,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

const GROUPED_COUNT_CHECK_RULE: &str =
    include_str!("../fixtures/grouped_record_count/grouped_count_check.yaml");
const DEATH_RECORD_PRESENCE_RULE: &str =
    include_str!("../fixtures/grouped_record_count/death_record_presence.yaml");
const CONDITIONAL_PARAMETER_PRESENCE_RULE: &str =
    include_str!("../fixtures/grouped_record_count/conditional_parameter_presence.yaml");

fn rule(check: &str, operations: &str, outputs: &[&str], sensitivity: &str) -> String {
    let outputs_yaml = if outputs.is_empty() {
        String::new()
    } else {
        format!("  Output Variables: [{}]\n", outputs.join(", "))
    };
    format!(
        "Core:\n  Id: TESTRULE10\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: {sensitivity}\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         Outcome:\n  Message: value mismatch\n{outputs_yaml}\
         Operations:\n{operations}\n\
         Check:\n{check}",
    )
}

fn ts_table(rows: &[(Option<&str>, &str, Option<&str>)]) -> Vec<RecordBatch> {
    let schema = schema(&[
        ("TSGRPID", DataType::Utf8, true),
        ("TSPARMCD", DataType::Utf8, true),
        ("TSVAL", DataType::Utf8, true),
    ]);
    table(
        schema,
        vec![
            (
                "TSGRPID",
                utf8(&rows.iter().map(|r| r.0).collect::<Vec<_>>()),
            ),
            (
                "TSPARMCD",
                utf8(&rows.iter().map(|r| Some(r.1)).collect::<Vec<_>>()),
            ),
            ("TSVAL", utf8(&rows.iter().map(|r| r.2).collect::<Vec<_>>())),
        ],
    )
}

fn ts_batches(
    first: &[(Option<&str>, &str, Option<&str>)],
    second: &[(Option<&str>, &str, Option<&str>)],
) -> Vec<RecordBatch> {
    let schema = schema(&[
        ("TSGRPID", DataType::Utf8, true),
        ("TSPARMCD", DataType::Utf8, true),
        ("TSVAL", DataType::Utf8, true),
    ]);
    [first, second]
        .iter()
        .map(|rows| {
            batch(
                schema.clone(),
                vec![
                    (
                        "TSGRPID",
                        utf8(&rows.iter().map(|r| r.0).collect::<Vec<_>>()),
                    ),
                    (
                        "TSPARMCD",
                        utf8(&rows.iter().map(|r| Some(r.1)).collect::<Vec<_>>()),
                    ),
                    ("TSVAL", utf8(&rows.iter().map(|r| r.2).collect::<Vec<_>>())),
                ],
            )
        })
        .collect()
}

fn grouped_ts_rows() -> Vec<(Option<&'static str>, &'static str, Option<&'static str>)> {
    vec![
        (None, "STYPE", Some("INTERVENTIONAL")),
        (None, "INTTYPE", None),
        (Some("G"), "STYPE", Some("INTERVENTIONAL")),
        (Some("G"), "STYPE", Some("OBSERVATIONAL")),
        (Some("G"), "INTTYPE", Some("DRUG")),
        (Some(""), "INTTYPE", None),
    ]
}

fn eval_ts(yaml: &str, batches: &[RecordBatch]) -> TestReport {
    evaluate_yaml(
        yaml,
        "ts.xpt",
        batches,
        "TS",
        "TRIAL DESIGN",
        &Budget::default(),
    )
}

fn origins(report: &core_rs::RuleReport) -> Vec<usize> {
    report
        .record_findings()
        .iter()
        .map(|f| f.origin().global_row)
        .collect()
}

fn values<'a>(finding: &'a core_rs::RecordFinding) -> Vec<(&'a str, &'a OutputValue)> {
    finding
        .values()
        .iter()
        .map(|v| (v.name(), v.value()))
        .collect()
}

#[test]
fn same_table() {
    let rows = grouped_ts_rows();
    let report = eval_ts(GROUPED_COUNT_CHECK_RULE, &ts_table(&rows));
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].origin().global_row, 1);
    assert_eq!(
        values(&findings[0]),
        vec![
            ("TSGRPID", &OutputValue::Null),
            ("TSPARMCD", &OutputValue::Text("INTTYPE".to_string())),
            ("TSVAL", &OutputValue::Null),
            ("$STYPE_INTERVENTIONAL", &OutputValue::Int64(1)),
        ]
    );
}

#[test]
fn split_batches() {
    let rows = grouped_ts_rows();
    let batches = ts_batches(&rows[..1], &rows[1..]);
    let report = eval_ts(GROUPED_COUNT_CHECK_RULE, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [1]);
    let finding = &report.record_findings()[0];
    assert_eq!(finding.origin().batch_ordinal, 1);
    assert_eq!(finding.origin().row_in_batch, 0);
}

#[test]
fn grouped_ts_positive() {
    let mut rows = grouped_ts_rows();
    rows[1].2 = Some("DRUG");
    let report = eval_ts(GROUPED_COUNT_CHECK_RULE, &ts_table(&rows));
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.record_findings().is_empty());
}

#[test]
fn shared_grouped_id() {
    let yaml = rule(
        "  all:\n    - name: $c\n      operator: greater_than_or_equal_to\n      value: 1\n    - name: $c\n      operator: less_than\n      value: 2",
        "  - id: $c\n    operator: record_count\n    group: [G]",
        &["$c"],
        "Record",
    );
    let schema = schema(&[("G", DataType::Utf8, true), ("V", DataType::Utf8, true)]);
    let batches = table(
        schema,
        vec![
            ("G", utf8(&[Some("A"), Some("A"), Some("B")])),
            ("V", utf8(&[Some("x"), Some("x"), Some("x")])),
        ],
    );
    let report = evaluate_yaml(&yaml, "ds", &batches, None, None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [2]);
    assert_eq!(
        values(&report.record_findings()[0]),
        vec![("$c", &OutputValue::Int64(1))]
    );
}

#[test]
fn physical_dollar_field_does_not_shadow() {
    let yaml = rule(
        "  all:\n    - name: $c\n      operator: equal_to\n      value: 2",
        "  - id: $c\n    operator: record_count\n    group: [G]",
        &["$c"],
        "Record",
    );
    let batches = table(
        schema(&[("G", DataType::Utf8, true), ("$c", DataType::Int64, true)]),
        vec![
            ("G", utf8(&[Some("A"), Some("A"), Some("B")])),
            ("$c", int64(&[Some(9), Some(9), Some(9)])),
        ],
    );
    let report = evaluate_yaml(&yaml, "ds", &batches, None, None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 1]);
    assert_eq!(
        values(&report.record_findings()[0]),
        vec![("$c", &OutputValue::Int64(2))]
    );
}

#[test]
fn multiple_group_ids() {
    let yaml = rule(
        "  any:\n    - all:\n        - name: TSPARMCD\n          operator: equal_to\n          value: ADDON\n          value_is_literal: true\n        - name: TSVAL\n          operator: equal_to\n          value: 'Y'\n          value_is_literal: true\n        - name: $curtrt_count\n          operator: less_than\n          value: 1\n    - all:\n        - name: TSPARMCD\n          operator: equal_to\n          value: CURTRT\n          value_is_literal: true\n        - name: $ADDON_Y\n          operator: greater_than_or_equal_to\n          value: 1\n        - name: TSVAL\n          operator: empty",
        "  - id: $curtrt_count\n    operator: record_count\n    filter:\n      TSPARMCD: CURTRT\n    group: [TSGRPID]\n  - id: $ADDON_Y\n    operator: record_count\n    filter:\n      TSPARMCD: ADDON\n      TSVAL: 'Y'\n    group: [TSGRPID]",
        &["$curtrt_count", "$ADDON_Y", "TSPARMCD"],
        "Record",
    );
    let rows = [
        (Some("A"), "ADDON", Some("Y")),
        (Some("B"), "ADDON", Some("Y")),
        (Some("B"), "CURTRT", Some("X")),
    ];
    let report = eval_ts(&yaml, &ts_table(&rows));
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0]);
    assert_eq!(
        values(&report.record_findings()[0]),
        vec![
            ("$curtrt_count", &OutputValue::Int64(0)),
            ("$ADDON_Y", &OutputValue::Int64(1)),
            ("TSPARMCD", &OutputValue::Text("ADDON".to_string()))
        ]
    );
}

#[test]
fn boolean_composition() {
    let yaml = rule(
        "  not:\n    any:\n      - name: $c\n        operator: less_than\n        value: 1\n      - name: V\n        operator: equal_to\n        value: keep\n        value_is_literal: true",
        "  - id: $c\n    operator: record_count\n    group: [G]",
        &[],
        "Record",
    );
    let schema = schema(&[("G", DataType::Utf8, true), ("V", DataType::Utf8, true)]);
    let batches = table(
        schema,
        vec![
            ("G", utf8(&[Some("A"), Some("A"), Some("B"), Some("C")])),
            (
                "V",
                utf8(&[Some("x"), Some("keep"), Some("x"), Some("keep")]),
            ),
        ],
    );
    let report = evaluate_yaml(&yaml, "ds", &batches, None, None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 2]);
}

#[test]
fn mixed_string_types() {
    let yaml = rule(
        "  all:\n    - name: $c\n      operator: equal_to\n      value: 1",
        "  - id: $c\n    operator: record_count\n    domain: DS\n    group: [G]",
        &["$c"],
        "Record",
    );
    let mut tables = HashMap::new();
    tables.insert(
        "dm".to_string(),
        table(
            schema(&[("G", DataType::Utf8, true)]),
            vec![("G", utf8(&[Some("A"), Some("A"), Some("B")]))],
        ),
    );
    tables.insert(
        "ds".to_string(),
        table(
            schema(&[("G", DataType::LargeUtf8, true)]),
            vec![("G", large_utf8(&[Some("A"), Some("A"), Some("B")]))],
        ),
    );
    let entries = [
        DatasetEntry::new("dm").with_domain("DM"),
        DatasetEntry::new("ds").with_domain("DS"),
    ];
    let calls = RefCell::new(Vec::new());
    let submission = eval_submission(&yaml, &entries, &tables, &calls);
    let t = select(submission, "dm");
    assert_eq!(t.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&t), [2]);
    assert_eq!(
        values(&t.record_findings()[0]),
        vec![("$c", &OutputValue::Int64(1))]
    );
}

#[test]
fn two_targets_share_one_source() {
    let yaml = rule(
        "  all:\n    - name: $c\n      operator: equal_to\n      value: 0",
        "  - id: $c\n    operator: record_count\n    domain: DS\n    group: [G]",
        &[],
        "Record",
    );
    let mut tables = HashMap::new();
    for (id, rows) in [("t1", vec![Some("A"), Some("B")]), ("t2", vec![Some("A")])] {
        tables.insert(
            id.to_string(),
            table(
                schema(&[("G", DataType::Utf8, true)]),
                vec![("G", utf8(&rows))],
            ),
        );
    }
    tables.insert(
        "s".to_string(),
        table(
            schema(&[("G", DataType::Utf8, true)]),
            vec![("G", utf8(&[Some("A")]))],
        ),
    );
    let entries = [
        DatasetEntry::new("t1").with_domain("DM"),
        DatasetEntry::new("s").with_domain("DS"),
        DatasetEntry::new("t2").with_domain("DM"),
    ];
    let calls = RefCell::new(Vec::new());
    let submission = eval_submission(&yaml, &entries, &tables, &calls);
    assert_eq!(
        submission
            .reports()
            .iter()
            .map(|r| r.dataset_id())
            .collect::<Vec<_>>(),
        vec!["t1", "s", "t2"]
    );
    let mut loaded = calls.borrow().clone();
    loaded.sort();
    assert_eq!(
        loaded,
        vec!["s".to_string(), "t1".to_string(), "t2".to_string()]
    );
    let t1 = &submission.reports()[0];
    assert_eq!(origins(t1), [1]);
    let t2 = &submission.reports()[2];
    assert_eq!(t2.outcome(), Some(CheckOutcome::Pass));
}

fn dm_ds_tables(
    dm_rows: &[(Option<&str>, &str)],
    ds_rows: &[(Option<&str>, &str)],
) -> HashMap<String, Vec<RecordBatch>> {
    let dm_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("DTHFL", DataType::Utf8, true),
    ]);
    let ds_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("DSDECOD", DataType::Utf8, true),
    ]);
    let mut tables = HashMap::new();
    tables.insert(
        "dm".to_string(),
        table(
            dm_schema,
            vec![
                (
                    "USUBJID",
                    utf8(&dm_rows.iter().map(|r| r.0).collect::<Vec<_>>()),
                ),
                (
                    "DTHFL",
                    utf8(&dm_rows.iter().map(|r| Some(r.1)).collect::<Vec<_>>()),
                ),
            ],
        ),
    );
    tables.insert(
        "ds".to_string(),
        table(
            ds_schema,
            vec![
                (
                    "USUBJID",
                    utf8(&ds_rows.iter().map(|r| r.0).collect::<Vec<_>>()),
                ),
                (
                    "DSDECOD",
                    utf8(&ds_rows.iter().map(|r| Some(r.1)).collect::<Vec<_>>()),
                ),
            ],
        ),
    );
    tables
}

fn dm_ds_entries() -> [DatasetEntry<'static>; 2] {
    [
        DatasetEntry::new("ds")
            .with_domain("DS")
            .with_class("EVENTS"),
        DatasetEntry::new("dm")
            .with_domain("DM")
            .with_class("SPECIAL PURPOSE"),
    ]
}

fn eval_submission(
    yaml: &str,
    entries: &[DatasetEntry<'_>],
    tables: &HashMap<String, Vec<RecordBatch>>,
    calls: &RefCell<Vec<String>>,
) -> core_rs::SubmissionReport {
    evaluate_rule_on_submission(yaml, entries, &Budget::default(), |id| {
        calls.borrow_mut().push(id.to_string());
        Ok::<_, String>(tables.get(id).cloned())
    })
    .unwrap()
}

#[test]
fn cross_table() {
    let tables = dm_ds_tables(
        &[
            (Some("A"), "Y"),
            (Some("B"), "Y"),
            (Some("C"), "Y"),
            (None, "Y"),
            (Some(""), "Y"),
        ],
        &[
            (Some("A"), "DEATH"),
            (Some("A"), "DEATH"),
            (Some("B"), "OTHER"),
            (None, "DEATH"),
            (Some(""), "DEATH"),
        ],
    );
    let calls = RefCell::new(Vec::new());
    let submission = eval_submission(
        DEATH_RECORD_PRESENCE_RULE,
        &dm_ds_entries(),
        &tables,
        &calls,
    );
    assert_eq!(submission.status(), ExecutionStatus::Succeeded);
    let reports = submission.reports();
    assert_eq!(reports.len(), 2);
    assert_eq!(reports[0].dataset_id(), "ds");
    assert_eq!(reports[0].outcome(), Some(CheckOutcome::Skip));
    let dm = &reports[1];
    assert_eq!(dm.dataset_id(), "dm");
    assert_eq!(dm.status(), ExecutionStatus::Succeeded);
    assert_eq!(dm.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(dm), [1, 2, 3]);
    let finding = &dm.record_findings()[0];
    assert_eq!(
        values(finding),
        vec![
            ("USUBJID", &OutputValue::Text("B".to_string())),
            ("DTHFL", &OutputValue::Text("Y".to_string())),
            ("$ds_death_count", &OutputValue::Int64(0)),
        ]
    );
    let mut loaded = calls.borrow().clone();
    loaded.sort();
    assert_eq!(loaded, vec!["dm".to_string(), "ds".to_string()]);
}

#[test]
fn grouped_dm_ds_positive() {
    let tables = dm_ds_tables(
        &[(Some("A"), "Y"), (Some("B"), "Y"), (Some("C"), "N")],
        &[
            (Some("A"), "DEATH"),
            (Some("B"), "DEATH"),
            (Some("C"), "OTHER"),
        ],
    );
    let calls = RefCell::new(Vec::new());
    let submission = eval_submission(
        DEATH_RECORD_PRESENCE_RULE,
        &dm_ds_entries(),
        &tables,
        &calls,
    );
    let dm = select(submission, "dm");
    assert_eq!(dm.status(), ExecutionStatus::Succeeded);
    assert_eq!(dm.outcome(), Some(CheckOutcome::Pass));
    assert!(dm.record_findings().is_empty());
}

#[test]
fn empty_source() {
    let mut tables = dm_ds_tables(&[(Some("A"), "Y"), (Some("B"), "Y"), (Some("C"), "Y")], &[]);
    tables.insert("ds".to_string(), {
        let ds_schema = schema(&[
            ("USUBJID", DataType::Utf8, true),
            ("DSDECOD", DataType::Utf8, true),
        ]);
        vec![batch(
            ds_schema.clone(),
            vec![("USUBJID", utf8(&[])), ("DSDECOD", utf8(&[]))],
        )]
    });
    let calls = RefCell::new(Vec::new());
    let submission = eval_submission(
        DEATH_RECORD_PRESENCE_RULE,
        &dm_ds_entries(),
        &tables,
        &calls,
    );
    let dm = select(submission, "dm");
    assert_eq!(dm.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&dm), [0, 1, 2]);
    for finding in dm.record_findings() {
        assert_eq!(finding.values()[2].value(), &OutputValue::Int64(0));
    }
}

#[test]
fn empty_target() {
    let mut tables = dm_ds_tables(&[], &[(Some("A"), "DEATH")]);
    tables.insert("dm".to_string(), {
        let dm_schema = schema(&[
            ("USUBJID", DataType::Utf8, true),
            ("DTHFL", DataType::Utf8, true),
        ]);
        vec![batch(
            dm_schema.clone(),
            vec![("USUBJID", utf8(&[])), ("DTHFL", utf8(&[]))],
        )]
    });
    let calls = RefCell::new(Vec::new());
    let submission = eval_submission(
        DEATH_RECORD_PRESENCE_RULE,
        &dm_ds_entries(),
        &tables,
        &calls,
    );
    let dm = select(submission, "dm");
    assert_eq!(dm.status(), ExecutionStatus::Succeeded);
    assert_eq!(dm.outcome(), Some(CheckOutcome::Skip));
}

#[test]
fn source_resolution() {
    let tables = dm_ds_tables(&[(Some("A"), "Y")], &[(Some("A"), "DEATH")]);

    let entries = [DatasetEntry::new("dm")
        .with_domain("DM")
        .with_class("SPECIAL PURPOSE")];
    let calls = RefCell::new(Vec::new());
    let submission = eval_submission(DEATH_RECORD_PRESENCE_RULE, &entries, &tables, &calls);
    let dm = select(submission, "dm");
    assert_eq!(dm.status(), ExecutionStatus::Succeeded);
    assert_eq!(dm.outcome(), Some(CheckOutcome::Skip));
    assert!(dm.diagnostic().is_some());

    let mut missing = HashMap::new();
    missing.insert("dm".to_string(), tables["dm"].clone());
    let calls = RefCell::new(Vec::new());
    let submission = eval_submission(
        DEATH_RECORD_PRESENCE_RULE,
        &dm_ds_entries(),
        &missing,
        &calls,
    );
    let dm = select(submission, "dm");
    assert_eq!(dm.status(), ExecutionStatus::Incomplete);
    assert_eq!(dm.diagnostic().unwrap().code, "missing_input");

    let mut empty = missing.clone();
    empty.insert("ds".to_string(), Vec::new());
    let calls = RefCell::new(Vec::new());
    let submission = eval_submission(DEATH_RECORD_PRESENCE_RULE, &dm_ds_entries(), &empty, &calls);
    let dm = select(submission, "dm");
    assert_eq!(dm.status(), ExecutionStatus::Error);

    let entries = dm_ds_entries();
    let result = evaluate_rule_on_submission(
        DEATH_RECORD_PRESENCE_RULE,
        &entries,
        &Budget::default(),
        |id| {
            if id == "dm" {
                Ok::<_, String>(Some(tables["dm"].clone()))
            } else {
                Err("loader failed".to_string())
            }
        },
    );
    match result {
        Err(error) => assert_eq!(error, "loader failed"),
        Ok(_) => panic!("a loader error must propagate"),
    }
}

#[test]
fn ambiguous_source() {
    let tables = dm_ds_tables(&[(Some("A"), "Y")], &[(Some("A"), "DEATH")]);
    let entries = [
        DatasetEntry::new("ds1").with_domain("DS"),
        DatasetEntry::new("ds2").with_domain("DS"),
        DatasetEntry::new("dm")
            .with_domain("DM")
            .with_class("SPECIAL PURPOSE"),
    ];
    let calls = RefCell::new(Vec::new());
    let submission = eval_submission(DEATH_RECORD_PRESENCE_RULE, &entries, &tables, &calls);
    let dm = select(submission, "dm");
    assert_eq!(dm.status(), ExecutionStatus::Incomplete);
    assert_eq!(dm.diagnostic().unwrap().code, "unresolved_reference");
}

#[test]
fn same_domain_self_reference() {
    let yaml = rule(
        "  all:\n    - name: $c\n      operator: equal_to\n      value: 2",
        "  - id: $c\n    operator: record_count\n    domain: DM\n    group: [USUBJID]",
        &["USUBJID", "$c"],
        "Record",
    );
    let tables = dm_ds_tables(
        &[(Some("A"), "Y"), (None, "Y"), (None, "Y"), (Some("B"), "Y")],
        &[],
    );
    let entries = [DatasetEntry::new("dm")
        .with_domain("DM")
        .with_class("SPECIAL PURPOSE")];
    let submission = evaluate_rule_on_submission(&yaml, &entries, &Budget::default(), |id| {
        Ok::<_, String>(tables.get(id).cloned())
    })
    .unwrap();
    let dm = select(submission, "dm");
    assert_eq!(dm.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&dm), [1, 2]);
    assert_eq!(
        values(&dm.record_findings()[0]),
        vec![
            ("USUBJID", &OutputValue::Null),
            ("$c", &OutputValue::Int64(2))
        ]
    );
}

#[test]
fn binding_failures_before_scan() {
    let bad = schema(&[("V", DataType::Utf8, true)]);
    let batches = table(bad, vec![("V", utf8(&[Some("x")]))]);
    let yaml = rule(
        "  all:\n    - name: $c\n      operator: equal_to\n      value: 0",
        "  - id: $c\n    operator: record_count\n    group: [G]",
        &[],
        "Record",
    );
    let report = evaluate_yaml(&yaml, "ds", &batches, None, None, &Budget::default());
    // The absent group key leaves the count indeterminate: the rows
    // skip rather than erroring.
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));

    // `Int64` and `Float64` group columns are supported.
    let bad = schema(&[("G", DataType::Float64, true), ("V", DataType::Utf8, true)]);
    let batches = table(
        bad,
        vec![("G", float64(&[Some(1.0)])), ("V", utf8(&[Some("x")]))],
    );
    let report = evaluate_yaml(&yaml, "ds", &batches, None, None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);

    let good = schema(&[("G", DataType::Int64, true), ("V", DataType::Utf8, true)]);
    let batches = table(
        good,
        vec![("G", int64(&[Some(1)])), ("V", utf8(&[Some("x")]))],
    );
    let report = evaluate_yaml(&yaml, "ds", &batches, None, None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);

    let dm_schema = schema(&[
        ("USUBJID", DataType::Int64, true),
        ("DTHFL", DataType::Utf8, true),
    ]);
    let ds_schema = schema(&[
        ("USUBJID", DataType::Int64, true),
        ("DSDECOD", DataType::Utf8, true),
    ]);
    let mut tables = HashMap::new();
    tables.insert(
        "dm".to_string(),
        vec![batch(
            dm_schema,
            vec![("USUBJID", int64(&[])), ("DTHFL", utf8(&[]))],
        )],
    );
    tables.insert(
        "ds".to_string(),
        vec![batch(
            ds_schema,
            vec![("USUBJID", int64(&[])), ("DSDECOD", utf8(&[]))],
        )],
    );
    // Both sides of the join declare `Int64` keys — compatible.
    let submission = eval_submission(
        DEATH_RECORD_PRESENCE_RULE,
        &dm_ds_entries(),
        &tables,
        &RefCell::new(vec![]),
    );
    assert_eq!(
        select(submission, "dm").status(),
        ExecutionStatus::Succeeded
    );

    let dm_schema = schema(&[
        ("USUBJID", DataType::Int64, true),
        ("DTHFL", DataType::Utf8, true),
    ]);
    let ds_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("DSDECOD", DataType::Utf8, true),
    ]);
    let mut tables = HashMap::new();
    tables.insert(
        "dm".to_string(),
        vec![batch(
            dm_schema,
            vec![("USUBJID", int64(&[])), ("DTHFL", utf8(&[]))],
        )],
    );
    tables.insert(
        "ds".to_string(),
        vec![batch(
            ds_schema,
            vec![("USUBJID", utf8(&[])), ("DSDECOD", utf8(&[]))],
        )],
    );
    let calls = RefCell::new(Vec::new());
    let submission = eval_submission(
        DEATH_RECORD_PRESENCE_RULE,
        &dm_ds_entries(),
        &tables,
        &calls,
    );
    assert_eq!(
        select(submission, "dm").status(),
        ExecutionStatus::Incomplete
    );

    let dm_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("DTHFL", DataType::Utf8, true),
    ]);
    let ds_schema = schema(&[
        ("USUBJID", DataType::Int64, true),
        ("DSDECOD", DataType::Utf8, true),
    ]);
    let mut tables = HashMap::new();
    tables.insert(
        "dm".to_string(),
        vec![batch(
            dm_schema,
            vec![("USUBJID", utf8(&[])), ("DTHFL", utf8(&[]))],
        )],
    );
    tables.insert(
        "ds".to_string(),
        vec![batch(
            ds_schema,
            vec![("USUBJID", int64(&[])), ("DSDECOD", utf8(&[]))],
        )],
    );
    let calls = RefCell::new(Vec::new());
    let submission = eval_submission(
        DEATH_RECORD_PRESENCE_RULE,
        &dm_ds_entries(),
        &tables,
        &calls,
    );
    assert_eq!(
        select(submission, "dm").status(),
        ExecutionStatus::Incomplete
    );

    let dm_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("DTHFL", DataType::Utf8, true),
    ]);
    let ds_schema = schema(&[("USUBJID", DataType::Utf8, true)]);
    let mut tables = HashMap::new();
    tables.insert(
        "dm".to_string(),
        table(
            dm_schema,
            vec![
                ("USUBJID", utf8(&[Some("A")])),
                ("DTHFL", utf8(&[Some("Y")])),
            ],
        ),
    );
    tables.insert(
        "ds".to_string(),
        vec![batch(ds_schema, vec![("USUBJID", utf8(&[]))])],
    );
    // The source lacks the `DSDECOD` filter column — the scan input
    // is absent, so the count is indeterminate and the rows skip.
    let calls = RefCell::new(Vec::new());
    let submission = eval_submission(
        DEATH_RECORD_PRESENCE_RULE,
        &dm_ds_entries(),
        &tables,
        &calls,
    );
    let dm = select(submission, "dm");
    assert_eq!(dm.status(), ExecutionStatus::Succeeded);
    assert_eq!(dm.outcome(), Some(CheckOutcome::Skip));
}

fn define(yaml: &str) -> TestReport {
    let calls = Cell::new(0);
    let batches: Vec<RecordBatch> = Vec::new();
    let report = evaluate_yaml_loader(yaml, "ds", None, None, &Budget::default(), || {
        calls.set(calls.get() + 1);
        Ok::<_, std::convert::Infallible>(batches.as_slice())
    })
    .unwrap();
    assert_eq!(calls.get(), 0, "no table loads after a definition reject");
    report
}

fn grouped_yaml(group: &str) -> String {
    rule(
        "  all:\n    - name: $c\n      operator: equal_to\n      value: 1",
        &format!("  - id: $c\n    operator: record_count\n    group: {group}"),
        &[],
        "Record",
    )
}

#[test]
fn malformed_group_shapes() {
    for (group, path) in [
        ("G", "Operations[0].group"),
        ("[]", "Operations[0].group"),
        ("[5]", "Operations[0].group[0]"),
        ("[A-B!]", "Operations[0].group[0]"),
        ("[A, A]", "Operations[0].group[1]"),
    ] {
        let report = define(&grouped_yaml(group));
        assert_eq!(report.status(), ExecutionStatus::Error, "{group}");
        assert_eq!(
            report.diagnostic().unwrap().path.as_deref(),
            Some(path),
            "{group}"
        );
    }

    let yaml = grouped_yaml("[A-B!]").replace("group: [A-B!]", "group: [A-B!]\n    regex: 'x'");
    let report = define(&yaml);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Operations[0].group[0]")
    );
}

/// Canonical `--` group keys expand against the source domain and
/// compose with ordinary key names. Composite `(A, TSB)` groups and
/// single `TSG` groups both bind key-wise counts to each row.
#[test]
fn prefixed_group_keys_expand_against_the_source_domain() {
    for (group, fields, columns) in [
        (
            "[A, --B]",
            vec![("A", DataType::Utf8, true), ("TSB", DataType::Utf8, true)],
            vec![
                ("A", utf8(&[Some("x"), Some("x"), Some("y")])),
                ("TSB", utf8(&[Some("u"), Some("u"), Some("u")])),
            ],
        ),
        (
            "[--G]",
            vec![("TSG", DataType::Utf8, true)],
            vec![("TSG", utf8(&[Some("x"), Some("x"), Some("y")]))],
        ),
    ] {
        let yaml = rule(
            "  all:\n    - name: $c\n      operator: equal_to\n      value: 2",
            &format!("  - id: $c\n    operator: record_count\n    group: {group}"),
            &["$c"],
            "Record",
        );
        let batches = table(schema(&fields), columns);
        let report = eval_ts(&yaml, &batches);
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "{group}: {:?}",
            report.diagnostic()
        );
        assert_eq!(report.outcome(), Some(CheckOutcome::Fail), "{group}");
        assert_eq!(origins(&report), [0, 1], "{group}");
        for finding in report.record_findings() {
            assert_eq!(values(finding), [("$c", &OutputValue::Int64(2))], "{group}");
        }
    }
}

#[test]
fn unsupported_group_forms() {
    // An undefined `$id` is invalid; a defined operation id in group
    // position is the valid-but-unsupported dynamic-name form.
    let report = define(&grouped_yaml("[$g]"));
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(&*report.diagnostic().unwrap().code, "invalid_definition");
    let yaml = rule(
        "  all:\n    - name: $c\n      operator: equal_to\n      value: 1",
        "  - id: $c\n    operator: record_count\n    group: [$g]\n  - id: $g\n    operator: record_count",
        &[],
        "Record",
    );
    let report = define(&yaml);
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    assert_eq!(
        &*report.diagnostic().unwrap().code,
        "unsupported_definition"
    );
    // A multi-key `distinct` is adopted as a composite grouped
    // set — the comparison leaf still rejects the non-count id.
    let yaml = rule(
        "  all:\n    - name: $c\n      operator: equal_to\n      value: 1",
        "  - id: $c\n    operator: distinct\n    name: V\n    group: [A, B]",
        &[],
        "Record",
    );
    let report = define(&yaml);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(report.diagnostic().unwrap().code, "invalid_definition");
    let yaml = rule(
        "  all:\n    - name: $c\n      operator: equal_to\n      value: 1",
        "  - id: $c\n    operator: distinct\n    name: V\n    group: [G]",
        &[],
        "Record",
    );
    let report = define(&yaml);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(&*report.diagnostic().unwrap().code, "invalid_definition");
    let yaml = grouped_yaml("[G]").replace("group: [G]", "group: [G]\n    group_aliases: [H]");
    assert_eq!(define(&yaml).status(), ExecutionStatus::Unsupported);
}

/// Independent grouped and ungrouped operations compose. The grouped
/// count drives the Check row-wise while the distinct set is projected
/// unchanged on the same findings.
#[test]
fn grouped_count_composes_with_independent_distinct() {
    let yaml = rule(
        "  all:\n    - name: $c\n      operator: equal_to\n      value: 2",
        "  - id: $c\n    operator: record_count\n    group: [G]\n  - id: $s\n    operator: distinct\n    name: V",
        &["$c", "$s"],
        "Record",
    );
    let batches = table(
        schema(&[("G", DataType::Utf8, true), ("V", DataType::Utf8, true)]),
        vec![
            ("G", utf8(&[Some("x"), Some("x"), Some("y")])),
            ("V", utf8(&[Some("b"), Some("a"), Some("b")])),
        ],
    );
    let report = eval_ts(&yaml, &batches);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [0, 1]);
    for finding in report.record_findings() {
        let [count, set] = finding.values() else {
            panic!("expected the count and distinct outputs");
        };
        assert_eq!(count.name(), "$c");
        assert_eq!(count.value(), &OutputValue::Int64(2));
        assert_eq!(set.name(), "$s");
        let OutputValue::StringList(list) = set.value() else {
            panic!("expected a typed string list");
        };
        assert_eq!(list.values(), ["a", "b"]);
    }
}

/// Numeric-family literals are valid for typed operation results:
/// the integral Float64 `1.0` compares exactly with the `Int64`
/// grouped count without string conversion or precision loss.
#[test]
fn grouped_count_compares_numeric_family_float_literal() {
    let yaml = rule(
        "  all:\n    - name: $c\n      operator: equal_to\n      value: 1.0",
        "  - id: $c\n    operator: record_count\n    group: [G]",
        &["$c"],
        "Record",
    );
    let batches = table(
        schema(&[("G", DataType::Utf8, true)]),
        vec![("G", utf8(&[Some("x"), Some("x"), Some("y")]))],
    );
    let report = eval_ts(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [2]);
    assert_eq!(
        values(&report.record_findings()[0]),
        [("$c", &OutputValue::Int64(1))]
    );
}

#[test]
fn grouped_reference_positions() {
    let yaml = rule(
        "  all:\n    - name: V\n      operator: in\n      value: $c",
        "  - id: $c\n    operator: record_count\n    group: [G]",
        &[],
        "Record",
    );
    let report = define(&yaml);
    assert_eq!(report.status(), ExecutionStatus::Error);

    for (value, flag, path) in [
        ("'x'", "\n      value_is_literal: true", "Check.all[0]"),
        ("'x'", "", "Check.all[0].value"),
        ("true", "", "Check.all[0]"),
    ] {
        let yaml = rule(
            &format!(
                "  all:\n    - name: $c\n      operator: equal_to\n      value: {value}{flag}"
            ),
            "  - id: $c\n    operator: record_count\n    group: [G]",
            &[],
            "Record",
        );
        let report = define(&yaml);
        assert_eq!(report.status(), ExecutionStatus::Error, "{value}");
        assert_eq!(&*report.diagnostic().unwrap().code, "invalid_definition");
        assert_eq!(
            report.diagnostic().unwrap().path.as_deref(),
            Some(path),
            "{value}"
        );
    }

    let yaml = rule(
        "  all:\n    - name: $c\n      operator: equal_to\n      value: null",
        "  - id: $c\n    operator: record_count\n    group: [G]",
        &[],
        "Record",
    );
    let report = define(&yaml);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Check.all[0].value")
    );
}

/// A grouped count can be projected beside an ordinary row leaf.
/// Each row receives the count for its own key rather than a flattened
/// or first-group value.
#[test]
fn grouped_count_output_composes_with_row_leaf() {
    let yaml = rule(
        "  all:\n    - name: V\n      operator: exists",
        "  - id: $c\n    operator: record_count\n    group: [G]",
        &["$c"],
        "Record",
    );
    let batches = table(
        schema(&[("G", DataType::Utf8, true), ("V", DataType::Utf8, true)]),
        vec![
            ("G", utf8(&[Some("x"), Some("x"), Some("y")])),
            ("V", utf8(&[Some("a"), Some("b"), Some("c")])),
        ],
    );
    let report = eval_ts(&yaml, &batches);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [0, 1, 2]);
    for (finding, count) in report.record_findings().iter().zip([2, 2, 1]) {
        assert_eq!(values(finding), [("$c", &OutputValue::Int64(count))]);
    }
}

#[test]
fn grouped_sensitivity_and_mixtures() {
    let g_table = |groups: &[Option<&str>]| {
        table(
            schema(&[("G", DataType::Utf8, true)]),
            vec![("G", utf8(groups))],
        )
    };
    let batches = g_table(&[Some("A"), Some("A"), Some("B")]);
    let yaml = rule(
        "  all:\n    - name: $c\n      operator: equal_to\n      value: 1",
        "  - id: $c\n    operator: record_count\n    group: [G]",
        &["G"],
        "Dataset",
    );
    let report = eval_ts(&yaml, &batches);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a Dataset finding");
    assert_eq!(finding.dataset_id(), "ts.xpt");
    let [output] = finding.values() else {
        panic!("expected one projected column");
    };
    assert_eq!(output.name(), "G");
    assert_eq!(output.value(), "A, B");

    let yaml = grouped_yaml("[G]")
        .replace(
            "Domains:\n    Include: [ALL]",
            "Domains:\n    Include: [TS]",
        )
        .replace(
            "Check:\n",
            "Match Datasets:\n  - Keys: [G]\n    Name: DM\nCheck:\n",
        );
    let entries = [
        DatasetEntry::new("ts").with_domain("TS"),
        DatasetEntry::new("dm").with_domain("DM").with_name("DM"),
    ];
    let tables = HashMap::from([
        ("ts".to_string(), batches.clone()),
        ("dm".to_string(), g_table(&[Some("A"), Some("B")])),
    ]);
    let report = select(
        eval_submission(&yaml, &entries, &tables, &RefCell::new(Vec::new())),
        "ts",
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [2]);
    let (dataset, origin) = report.record_findings()[0]
        .matched_origin()
        .expect("a matched DM row");
    assert_eq!((dataset, origin.global_row), ("dm", 1));

    let yaml = rule(
        "  all:\n    - name: $c\n      operator: equal_to\n      value: 1\n    - name: $n\n      operator: equal_to\n      value: 3",
        "  - id: $c\n    operator: record_count\n    group: [G]\n  - id: $n\n    operator: record_count",
        &["$c", "$n"],
        "Record",
    );
    let report = eval_ts(&yaml, &batches);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [2]);
    assert_eq!(
        values(&report.record_findings()[0]),
        [
            ("$c", &OutputValue::Int64(1)),
            ("$n", &OutputValue::Int64(3))
        ]
    );

    for (sensitivity, status, path) in [
        ("Group", ExecutionStatus::Error, "Grouping_Variables"),
        ("Study", ExecutionStatus::Unsupported, "Operations[0]"),
    ] {
        let yaml = grouped_yaml("[G]").replace(
            "Sensitivity: Record",
            &format!("Sensitivity: {sensitivity}"),
        );
        let report = define(&yaml);
        assert_eq!(report.status(), status, "{sensitivity}");
        assert_eq!(
            report.diagnostic().unwrap().path.as_deref(),
            Some(path),
            "{sensitivity}"
        );
    }
    for (sensitivity, status) in [
        ("Group", ExecutionStatus::Error),
        ("Study", ExecutionStatus::Error),
    ] {
        let yaml = rule(
            "  all:\n    - name: V\n      operator: exists",
            "",
            &[],
            sensitivity,
        )
        .replace("Operations:\n\n", "");
        let report = define(&yaml);
        assert_eq!(report.status(), status, "{sensitivity}");
        if sensitivity == "Study" {
            let diagnostic = report.diagnostic().unwrap();
            assert_eq!(diagnostic.code, "invalid_definition");
            assert_eq!(diagnostic.path.as_deref(), Some("Check.all[0]"));
        }
    }
}

#[test]
fn grouped_id_registry() {
    let yaml = rule(
        "  all:\n    - name: $c\n      operator: equal_to\n      value: 1",
        "  - id: $c\n    operator: record_count\n    group: [G]\n  - id: $c\n    operator: record_count\n    group: [H]",
        &[],
        "Record",
    );
    assert_eq!(define(&yaml).status(), ExecutionStatus::Error);

    let yaml = rule(
        "  all:\n    - name: $missing\n      operator: equal_to\n      value: 1",
        "  - id: $c\n    operator: record_count\n    group: [G]",
        &[],
        "Record",
    );
    assert_eq!(define(&yaml).status(), ExecutionStatus::Error);

    let yaml = rule(
        "  all:\n    - name: $c\n      operator: equal_to\n      value: 1",
        "  - id: $c\n    operator: record_count\n    group: [G]",
        &["$missing"],
        "Record",
    );
    assert_eq!(define(&yaml).status(), ExecutionStatus::Error);
}

#[test]
fn pinned_reports_missing_curtrt() {
    let rows = [(Some("A"), "ADDON", Some("Y"))];
    let report = eval_ts(CONDITIONAL_PARAMETER_PRESENCE_RULE, &ts_table(&rows));
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [0]);
    assert_eq!(
        values(&report.record_findings()[0]),
        [
            ("TSPARMCD", &OutputValue::Text("ADDON".to_owned())),
            ("TSVAL", &OutputValue::Text("Y".to_owned())),
        ]
    );

    let mut rows = rows.to_vec();
    rows.push((Some("A"), "CURTRT", Some("A")));
    let report = eval_ts(CONDITIONAL_PARAMETER_PRESENCE_RULE, &ts_table(&rows));
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.record_findings().is_empty());
}

#[test]
fn working_budget_failure_and_rerun() {
    let yaml = rule(
        "  all:\n    - name: $c\n      operator: greater_than\n      value: 0",
        "  - id: $c\n    operator: record_count\n    group: [G]",
        &[],
        "Record",
    );
    let schema = schema(&[("G", DataType::Utf8, true)]);
    let small = batch(schema.clone(), vec![("G", utf8(&[Some("A")]))]);
    let large_rows = vec![Some("A"); 1_000];
    let large = batch(schema.clone(), vec![("G", utf8(&large_rows))]);
    let budget = Budget::new(Some(4_096), None);
    let report = evaluate_yaml(&yaml, "ds", &[small, large], None, None, &budget);
    assert_ne!(report.status(), ExecutionStatus::Succeeded);
    assert!(report.record_findings().is_empty());
    assert_eq!(budget.usage(), (0, 0));

    let empty = vec![batch(schema, vec![("G", utf8(&[]))])];
    let report = evaluate_yaml(&yaml, "ds", &empty, None, None, &budget);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
}

#[test]
fn result_budget_failure() {
    let yaml = rule(
        "  all:\n    - name: $c\n      operator: greater_than\n      value: 0",
        "  - id: $c\n    operator: record_count\n    group: [G]",
        &["G"],
        "Record",
    );
    let schema = schema(&[("G", DataType::Utf8, true)]);
    let one = vec![batch(schema.clone(), vec![("G", utf8(&[Some("A")]))])];
    let budget = Budget::default();
    let report = evaluate_yaml(&yaml, "ds", &one, None, None, &budget);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0]);
    let one_finding = budget.usage().1;
    assert!(one_finding > 0);
    drop(report);
    assert_eq!(budget.usage(), (0, 0));

    let two = vec![
        batch(schema.clone(), vec![("G", utf8(&[Some("A")]))]),
        batch(schema, vec![("G", utf8(&[Some("B")]))]),
    ];
    let budget = Budget::new(None, Some(one_finding));
    let report = evaluate_yaml(&yaml, "ds", &two, None, None, &budget);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(report.record_findings().is_empty());
    assert_eq!(budget.usage(), (0, 0));

    let report = evaluate_yaml(&yaml, "ds", &one, None, None, &budget);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0]);
}

#[test]
fn zero_target_skips_source_scans() {
    let yaml = rule(
        "  all:\n    - name: $c\n      operator: equal_to\n      value: 0",
        "  - id: $c\n    operator: record_count\n    domain: DS\n    group: [USUBJID]\n    filter:\n      DSDECOD: DEATH",
        &["$c"],
        "Record",
    );
    let dm_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("DTHFL", DataType::Utf8, true),
    ]);
    let ds_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("DSDECOD", DataType::Utf8, true),
    ]);
    let mut tables = HashMap::new();
    tables.insert(
        "dm".to_string(),
        vec![batch(
            dm_schema,
            vec![("USUBJID", utf8(&[])), ("DTHFL", utf8(&[]))],
        )],
    );
    let keys: Vec<String> = (0..1_000).map(|i| format!("S{i:04}")).collect();
    let ds_keys = utf8(&keys.iter().map(|k| Some(k.as_str())).collect::<Vec<_>>());
    tables.insert(
        "ds".to_string(),
        vec![batch(
            ds_schema,
            vec![
                ("USUBJID", ds_keys),
                ("DSDECOD", utf8(&vec![Some("DEATH"); 1_000])),
            ],
        )],
    );
    let entries = dm_ds_entries();
    let calls = RefCell::new(Vec::new());
    let budget = Budget::new(Some(4_096), None);
    let submission = evaluate_rule_on_submission(&yaml, &entries, &budget, |id| {
        calls.borrow_mut().push(id.to_string());
        Ok::<_, String>(tables.get(id).cloned())
    })
    .unwrap();
    let dm = select(submission, "dm");
    assert_eq!(dm.status(), ExecutionStatus::Succeeded);
    assert_eq!(dm.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(budget.usage(), (0, 0));
}

// ---------------------------------------------------------------------------
// Code-built rules
// ---------------------------------------------------------------------------

/// A loader that must never run — rejected definitions never touch
/// it.
fn never(_: &str) -> Result<Option<Vec<RecordBatch>>, String> {
    panic!("the loader must not run on this path")
}

/// The code-built death-record rule: the same `DTHFL = 'Y'` + grouped
/// `record_count` check, `DS`-sourced filtered operation, outputs,
/// and scope as the pinned document.
fn built_000679() -> core_rs::Rule {
    Rule::record_data(
        Plan::all([
            Plan::equal_to(Column::Name("DTHFL".to_string()), scalar_utf8(Some("Y"))),
            Plan::equal_to(
                Column::Name("$ds_death_count".to_string()),
                scalar_int64(Some(0)),
            ),
        ]),
        "DTHFL is 'Y' in DM but no DS record with DSDECOD = 'DEATH' exists for the subject.",
        Sensitivity::Record,
    )
    .with_id("SYNTH-GRC-002")
    .with_operations(vec![
        RuleOperation::record_count(
            "$ds_death_count",
            Some("DSDECOD".to_string()),
            Some(vec!["USUBJID".to_string()]),
        )
        .with_domain("DS")
        .with_filter(vec![("DSDECOD".to_string(), "DEATH".to_string())]),
    ])
    .with_output_variables(vec![
        "USUBJID".to_string(),
        "DTHFL".to_string(),
        "$ds_death_count".to_string(),
    ])
    .with_scope(
        Scope::default()
            .with_classes_include(vec!["SPECIAL PURPOSE".to_string()])
            .with_domains_include(vec!["DM".to_string()]),
    )
}

/// The code-built death-record rule produces the YAML submission — the
/// out-of-scope `ds` report skips, `dm` fails with the same ordered
/// findings, values, and the `$ds_death_count` scalar — and each
/// table loads once through the shared cache.
#[test]
fn code_built_000679_matches_yaml() {
    let tables = dm_ds_tables(
        &[
            (Some("A"), "Y"),
            (Some("B"), "Y"),
            (Some("C"), "Y"),
            (None, "Y"),
            (Some(""), "Y"),
        ],
        &[
            (Some("A"), "DEATH"),
            (Some("A"), "DEATH"),
            (Some("B"), "OTHER"),
            (None, "DEATH"),
            (Some(""), "DEATH"),
        ],
    );
    let entries = dm_ds_entries();
    let calls = RefCell::new(Vec::new());
    let yaml_submission = eval_submission(DEATH_RECORD_PRESENCE_RULE, &entries, &tables, &calls);
    let mut yaml_loads = calls.borrow().clone();
    calls.borrow_mut().clear();
    let built_submission = built_000679()
        .evaluate_on_submission(&entries, &Budget::default(), |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, String>(tables.get(id).cloned())
        })
        .unwrap();
    let mut built_loads = calls.borrow().clone();
    built_loads.sort();
    yaml_loads.sort();
    assert_eq!(built_loads, yaml_loads);
    assert_eq!(built_submission.status(), yaml_submission.status());
    let yaml = select(yaml_submission, "dm");
    let built = select(built_submission, "dm");
    assert_eq!(built.status(), yaml.status());
    assert_eq!(built.outcome(), yaml.outcome());
    let built_findings = built.record_findings();
    let yaml_findings = yaml.record_findings();
    assert_eq!(built_findings.len(), yaml_findings.len());
    for (built_finding, yaml_finding) in built_findings.iter().zip(yaml_findings) {
        assert_eq!(built_finding.origin(), yaml_finding.origin());
        assert_eq!(values(built_finding), values(yaml_finding));
    }
}

/// A grouped count can be used only in Record output, independently
/// of the grouped count used by the Check. Dataset sensitivity can
/// summarize that same Check and project a dataset column.
#[test]
fn code_built_grouped_output_rules() {
    let target = DatasetEntry::new("dm")
        .with_domain("DM")
        .with_class("SPECIAL PURPOSE");
    let tables = dm_ds_tables(
        &[
            (Some("A"), "Y"),
            (Some("B"), "Y"),
            (Some("A"), "Y"),
            (Some("C"), "N"),
        ],
        &[],
    );
    let batch = &tables["dm"][0];
    let load = |id: &str| {
        assert_eq!(id, "dm");
        Ok::<_, String>(Some(vec![batch.slice(0, 2), batch.slice(2, 2)]))
    };
    let check = || {
        Plan::all([Plan::equal_to(
            Column::Name("$g".to_string()),
            scalar_int64(Some(0)),
        )])
    };
    let grouped_check_count = || {
        RuleOperation::record_count("$g", None, Some(vec!["USUBJID".to_string()]))
            .with_filter(vec![("DTHFL".to_string(), "N".to_string())])
    };
    let unreferenced_output = Rule::record_data(check(), "m", Sensitivity::Record)
        .with_operations(vec![
            grouped_check_count(),
            RuleOperation::record_count("$other", None, Some(vec!["USUBJID".to_string()])),
        ])
        .with_output_variables(vec!["$other".to_string()]);
    let report = select(
        unreferenced_output
            .evaluate_on_submission(&[target], &Budget::default(), load)
            .unwrap(),
        "dm",
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [0, 1, 2]);
    for (finding, (batch_ordinal, row_in_batch, count)) in
        report
            .record_findings()
            .iter()
            .zip([(0, 0, 2), (0, 1, 1), (1, 0, 2)])
    {
        assert_eq!(finding.origin().batch_ordinal, batch_ordinal);
        assert_eq!(finding.origin().row_in_batch, row_in_batch);
        assert_eq!(values(finding), [("$other", &OutputValue::Int64(count))]);
    }

    let dataset_sensitivity = Rule::record_data(check(), "m", Sensitivity::Dataset)
        .with_operations(vec![grouped_check_count()])
        .with_output_variables(vec!["USUBJID".to_string()]);
    let report = select(
        dataset_sensitivity
            .evaluate_on_submission(&[target], &Budget::default(), load)
            .unwrap(),
        "dm",
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a Dataset finding");
    assert_eq!(finding.dataset_id(), "dm");
    let [output] = finding.values() else {
        panic!("expected one projected column");
    };
    assert_eq!(output.name(), "USUBJID");
    assert_eq!(output.value(), "A, B, C");
}

/// A grouped `$id` comparison with a non-integer operand flags
/// `unsupported`; a grouped declaration listing a `distinct`
/// sibling flags before the loader can panic on the bad pair.
#[test]
fn code_built_grouped_bad_combinations() {
    let target = DatasetEntry::new("dm")
        .with_domain("DM")
        .with_class("SPECIAL PURPOSE");
    let non_integer_operand = Rule::record_data(
        Plan::all([Plan::equal_to(
            Column::Name("$g".to_string()),
            scalar_utf8(Some("x")),
        )]),
        "m",
        Sensitivity::Record,
    )
    .with_operations(vec![RuleOperation::record_count(
        "$g",
        None,
        Some(vec!["USUBJID".to_string()]),
    )]);
    let with_distinct = Rule::record_data(
        Plan::all([Plan::equal_to(
            Column::Name("$g".to_string()),
            scalar_int64(Some(2)),
        )]),
        "m",
        Sensitivity::Record,
    )
    .with_operations(vec![
        RuleOperation::record_count("$g", None, Some(vec!["USUBJID".to_string()])),
        RuleOperation::distinct("$s", "USUBJID", None),
    ]);
    let report = non_integer_operand
        .evaluate_on_submission(&[target], &Budget::default(), never)
        .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(&*report.diagnostic().unwrap().code, "invalid_definition");
    assert!(report.reports().is_empty());

    let tables = dm_ds_tables(&[(Some("A"), "Y"), (Some("A"), "Y"), (Some("B"), "Y")], &[]);
    let batch = &tables["dm"][0];
    let report = select(
        with_distinct
            .with_output_variables(vec!["$g".to_string(), "$s".to_string()])
            .evaluate_on_submission(&[target], &Budget::default(), |id: &str| {
                assert_eq!(id, "dm");
                Ok::<_, String>(Some(vec![batch.clone()]))
            })
            .unwrap(),
        "dm",
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [0, 1]);
    for finding in report.record_findings() {
        let [count, set] = finding.values() else {
            panic!("expected the count and distinct outputs");
        };
        assert_eq!(count.value(), &OutputValue::Int64(2));
        let OutputValue::StringList(list) = set.value() else {
            panic!("expected a typed string list");
        };
        assert_eq!(list.values(), ["A", "B"]);
    }
}
