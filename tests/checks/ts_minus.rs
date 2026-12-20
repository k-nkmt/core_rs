//! The `minus` operation inside a rule: a YAML `Operations` block —
//! or the code-built `RuleOperation` twin — computes a literal list
//! minus a target `distinct`, independent of declaration order.
//! Membership checks can consume the result as a collection, and
//! `Output Variables` can project it as a typed `StringList` onto
//! Record findings or a Dataset finding's scalar values.

use crate::common::*;
use arrow_array::{BooleanArray, RecordBatch};
use arrow_schema::DataType;
use core_rs::operations::StringList;
use core_rs::{
    Budget, CheckOutcome, Column, DatasetEntry, ExecutionStatus, OutputValue, Plan, Rule,
    RuleOperation, Sensitivity, evaluate_rule_on_submission,
};
use std::cell::RefCell;
use std::sync::Arc;

const OPS: &str = "  - id: $distinct\n    name: TSPARMCD\n    operator: distinct\n  - id: $missing\n    name:\n      - EGBLIND\n      - EGCTMON\n    operator: minus\n    subtract: $distinct\n";

const RECORD_CHECK: &str = "  all:\n    - name: TSPARMCD\n      operator: equal_to\n      value: CTAUG\n      value_is_literal: true\n    - name: TSVAL\n      operator: starts_with\n      value: QT Studies\n      value_is_literal: true\n    - name: TSPARMCD\n      operator: not_contains_all\n      value:\n        - EGBLIND\n        - EGCTMON\n      value_is_literal: true\n";

fn rule_with_ops(sensitivity: &str, check: &str, operations: &str, outputs: &str) -> String {
    format!(
        "Core:\n  Id: TESTRULE-T8\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: {sensitivity}\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         Outcome:\n  Message: missing TSPARMCD\n  Output Variables:\n{outputs}\
         Check:\n{check}\
         Operations:\n{operations}"
    )
}

fn record_rule() -> String {
    rule_with_ops(
        "Record",
        RECORD_CHECK,
        OPS,
        "    - TSPARMCD\n    - $missing\n    - TSVAL\n",
    )
}

fn dataset_rule() -> String {
    rule_with_ops(
        "Dataset",
        "  all:\n    - name: TSPARMCD\n      operator: not_contains_all\n      value:\n        - ADDON\n        - HLTSUBJI\n      value_is_literal: true\n    - name: TSVAL\n      operator: equal_to\n      value: X\n      value_is_literal: true\n",
        "  - id: $distinct\n    name: TSPARMCD\n    operator: distinct\n  - id: $missing\n    name:\n      - ADDON\n      - HLTSUBJI\n    operator: minus\n    subtract: $distinct\n",
        "    - $missing\n",
    )
}

fn schema2() -> Arc<arrow_schema::Schema> {
    schema(&[
        ("TSPARMCD", DataType::Utf8, true),
        ("TSVAL", DataType::Utf8, true),
    ])
}

/// TSPARMCD/TSVAL columns across the given batch value lists.
fn ts_batches(parmcd: &[&[Option<&str>]], tsval: &[&[Option<&str>]]) -> Vec<RecordBatch> {
    let schema = schema2();
    parmcd
        .iter()
        .zip(tsval)
        .map(|(parm, val)| {
            batch(
                schema.clone(),
                vec![("TSPARMCD", utf8(parm)), ("TSVAL", utf8(val))],
            )
        })
        .collect()
}

/// Rows 1 and 3 fail (`CTAUG`/`QT Studies …` leaves hold but
/// `EGBLIND`+`EGCTMON` are absent from the table), row 2 passes, and
/// an empty batch sits between the first failing batch and the rest.
fn record_batches() -> Vec<RecordBatch> {
    ts_batches(
        &[&[Some("CTAUG")], &[], &[Some("CTAUG"), Some("CTAUG")]],
        &[
            &[Some("QT Studies v1")],
            &[],
            &[Some("other"), Some("QT Studies v2")],
        ],
    )
}

fn eval_ts(yaml: &str, batches: &[RecordBatch], budget: &Budget) -> TestReport {
    evaluate_yaml(yaml, "ts.xpt", batches, "TS", "TRIAL DESIGN", budget)
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

fn list_output<'a>(finding: &'a core_rs::RecordFinding, index: usize) -> &'a Arc<StringList> {
    let OutputValue::StringList(list) = finding.values()[index].value() else {
        panic!("output {index} is not a StringList")
    };
    list
}

#[test]
fn record_findings_carry_one_shared_list() {
    let budget = Budget::default();
    let report = eval_ts(&record_rule(), &record_batches(), &budget);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    let rows: Vec<usize> = findings
        .iter()
        .map(|finding| finding.origin().global_row + 1)
        .collect();
    assert_eq!(rows, [1, 3]);
    let batch_ordinals: Vec<usize> = findings
        .iter()
        .map(|finding| finding.origin().batch_ordinal)
        .collect();
    assert_eq!(batch_ordinals, [0, 2]);
    for finding in findings {
        let names: Vec<&str> = finding.values().iter().map(|value| value.name()).collect();
        assert_eq!(names, ["TSPARMCD", "$missing", "TSVAL"]);
        let OutputValue::Text(cell) = finding.values()[0].value() else {
            panic!("TSPARMCD cell")
        };
        assert_eq!(cell, "CTAUG");
        assert_eq!(list_output(finding, 1).values(), &["EGBLIND", "EGCTMON"]);
    }
    // Both findings share the one Arc; cloning it keeps the list's
    // result reservation alive past the report.
    assert!(Arc::ptr_eq(
        list_output(&findings[0], 1),
        list_output(&findings[1], 1)
    ));
    let held = list_output(&findings[0], 1).clone();
    drop(report);
    assert!(budget.usage().1 > 0);
    drop(held);
    assert_eq!(budget.usage(), (0, 0));
}

#[test]
fn required_arriving_in_a_later_batch_passes() {
    let mut batches = record_batches();
    batches.extend(ts_batches(
        &[&[Some("EGBLIND"), Some("EGCTMON")]],
        &[&[Some("x"), Some("x")]],
    ));
    let report = eval_ts(&record_rule(), &batches, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert_eq!(report.record_findings().len(), 0);
}

#[test]
fn dataset_finding_scalar_value_carries_the_list() {
    let batches = ts_batches(
        &[&[Some("ADDON"), Some("OTHER")], &[Some("X2"), Some("X3")]],
        &[&[Some("Y"), Some("Y")], &[Some("X"), Some("X")]],
    );
    let report = eval_ts(&dataset_rule(), &batches, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("dataset finding");
    let rows: Vec<usize> = finding
        .failing_rows()
        .iter()
        .map(|row| row.global_row + 1)
        .collect();
    assert_eq!(rows, [3, 4]);
    assert_eq!(finding.scalar_values().len(), 1);
    let scalar = &finding.scalar_values()[0];
    assert_eq!(scalar.name(), "$missing");
    assert_eq!(scalar.source_dataset_id(), Some("ts.xpt"));
    let OutputValue::StringList(list) = scalar.value() else {
        panic!("scalar value is not a StringList")
    };
    assert_eq!(list.values(), &["HLTSUBJI"]);
}

#[test]
fn typed_empty_table_skips() {
    // The third rule's check references the `distinct` id, so the
    // skip binds empty symbolic-set placeholders on the way out.
    for yaml in [
        record_rule(),
        dataset_rule(),
        rule_with_ops(
            "Record",
            &RECORD_CHECK.replace(
                "operator: starts_with\n      value: QT Studies\n      value_is_literal: true",
                "operator: is_contained_by_case_insensitive\n      value: $distinct",
            ),
            OPS,
            "    - $missing\n",
        ),
    ] {
        let budget = Budget::new(None, Some(0));
        let report = eval_ts(&yaml, &ts_batches(&[&[]], &[&[]]), &budget);
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "{:?}",
            report.diagnostic()
        );
        assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
        assert_eq!(report.diagnostic().unwrap().code, "empty_input");
        assert!(report.record_findings().is_empty());
        assert!(report.dataset_finding().is_none());
        assert_eq!(budget.usage(), (0, 0));
    }
}

#[test]
fn typed_empty_table_still_evaluates_scalar_list_checks() {
    let yaml = rule_with_ops(
        "Dataset",
        "  all:\n    - name: $missing\n      operator: non_empty\n",
        OPS,
        "    - $missing\n",
    );
    let report = eval_ts(&yaml, &ts_batches(&[&[]], &[&[]]), &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().unwrap();
    assert!(finding.failing_rows().is_empty());
    let values = finding.scalar_values();
    assert_eq!(values.len(), 1);
    assert_eq!(values[0].name(), "$missing");
    let OutputValue::StringList(list) = values[0].value() else {
        panic!("expected a list")
    };
    assert_eq!(list.values(), &["EGBLIND", "EGCTMON"]);
}

#[test]
fn unsupported_output_type_reports_before_operations() {
    // An existing output column with an unsupported type is
    // `incomplete` before the `distinct`/`minus` pair computes — on
    // populated and empty inputs alike, and before any result reservation.
    let yaml = record_rule().replace("    - TSVAL\n", "    - FLAG\n");
    let with_flag = |parmcd: &[&[Option<&str>]], tsval: &[&[Option<&str>]]| {
        let schema = schema(&[
            ("TSPARMCD", DataType::Utf8, true),
            ("TSVAL", DataType::Utf8, true),
            ("FLAG", DataType::Boolean, true),
        ]);
        parmcd
            .iter()
            .zip(tsval)
            .map(|(parm, val)| {
                batch(
                    schema.clone(),
                    vec![
                        ("TSPARMCD", utf8(parm)),
                        ("TSVAL", utf8(val)),
                        (
                            "FLAG",
                            Arc::new(BooleanArray::from(vec![None::<bool>; parm.len()])),
                        ),
                    ],
                )
            })
            .collect::<Vec<_>>()
    };
    for batches in [
        with_flag(
            &[&[Some("CTAUG")], &[], &[Some("CTAUG"), Some("CTAUG")]],
            &[
                &[Some("QT Studies v1")],
                &[],
                &[Some("other"), Some("QT Studies v2")],
            ],
        ),
        with_flag(&[&[]], &[&[]]),
    ] {
        let budget = Budget::new(None, Some(0));
        let report = eval_ts(&yaml, &batches, &budget);
        assert_eq!(
            report.status(),
            ExecutionStatus::Incomplete,
            "{:?}",
            report.diagnostic()
        );
        assert_eq!(report.diagnostic().unwrap().code, "invalid_output");
        assert_eq!(budget.usage(), (0, 0));
    }
}

#[test]
fn typed_empty_still_binds_operation_columns() {
    // An undeclared `distinct` name is an absent scan input: the
    // operation is indeterminate and the rows skip.
    let yaml = rule_with_ops(
        "Record",
        RECORD_CHECK,
        &OPS.replace("name: TSPARMCD", "name: NOPARMCD"),
        "    - TSPARMCD\n    - $missing\n    - TSVAL\n",
    );
    let budget = Budget::new(None, Some(0));
    let report = eval_ts(&yaml, &ts_batches(&[&[]], &[&[]]), &budget);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(budget.usage(), (0, 0));

    // The code-built twin reaches the same binding order.
    let rule = Rule::record_data(
        Plan::all([
            Plan::equal_to(Column::Name("TSPARMCD".into()), scalar_utf8(Some("CTAUG"))),
            Plan::starts_with("TSVAL", "QT Studies"),
            Plan::not_contains_all("TSPARMCD", strings(&["EGBLIND", "EGCTMON"])),
        ]),
        "missing TSPARMCD",
        Sensitivity::Record,
    )
    .with_output_variables(vec!["TSPARMCD".into(), "$missing".into(), "TSVAL".into()])
    .with_operations(vec![
        RuleOperation::distinct("$distinct", "NOPARMCD", None),
        RuleOperation::minus("$missing", strings(&["EGBLIND", "EGCTMON"]), "$distinct"),
    ]);
    let submission = rule
        .evaluate_on_submission(
            &[DatasetEntry::new("ts.xpt")
                .with_domain("TS")
                .with_class("TRIAL DESIGN")],
            &Budget::new(None, Some(0)),
            |_| Ok::<_, String>(Some(ts_batches(&[&[]], &[&[]]))),
        )
        .unwrap();
    assert_eq!(submission.reports()[0].status(), ExecutionStatus::Succeeded);
}

#[test]
fn missing_check_column_rows_skip() {
    // Only TSVAL present: the check reads an absent column, so the
    // rows skip rather than erroring.
    let schema = schema(&[("TSVAL", DataType::Utf8, true)]);
    let report = eval_ts(
        &record_rule(),
        &[batch(schema, vec![("TSVAL", utf8(&[Some("a")]))])],
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
}

#[test]
fn mistyped_check_column_is_incomplete() {
    let schema = schema(&[
        ("TSPARMCD", DataType::Int64, true),
        ("TSVAL", DataType::Utf8, true),
    ]);
    let report = eval_ts(
        &record_rule(),
        &[batch(
            schema,
            vec![
                ("TSPARMCD", int64(&[Some(1)])),
                ("TSVAL", utf8(&[Some("x")])),
            ],
        )],
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
}

#[test]
fn capacity_failure_releases_everything() {
    let budget = Budget::new(None, Some(4));
    let report = eval_ts(&record_rule(), &record_batches(), &budget);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(budget.usage(), (0, 0));
}

#[test]
fn built_rule_matches_yaml() {
    let rule = Rule::record_data(
        Plan::all([
            Plan::equal_to(Column::Name("TSPARMCD".into()), scalar_utf8(Some("CTAUG"))),
            Plan::starts_with("TSVAL", "QT Studies"),
            Plan::not_contains_all("TSPARMCD", strings(&["EGBLIND", "EGCTMON"])),
        ]),
        "missing TSPARMCD",
        Sensitivity::Record,
    )
    .with_output_variables(vec!["TSPARMCD".into(), "$missing".into(), "TSVAL".into()])
    .with_operations(vec![
        RuleOperation::distinct("$distinct", "TSPARMCD", None),
        RuleOperation::minus("$missing", strings(&["EGBLIND", "EGCTMON"]), "$distinct"),
    ]);
    let submission = rule
        .evaluate_on_submission(
            &[DatasetEntry::new("ts.xpt")
                .with_domain("TS")
                .with_class("TRIAL DESIGN")],
            &Budget::default(),
            |_| Ok::<_, String>(Some(record_batches())),
        )
        .unwrap();
    let report = &submission.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row + 1)
        .collect();
    assert_eq!(rows, [1, 3]);
    assert_eq!(
        list_output(&report.record_findings()[0], 1).values(),
        &["EGBLIND", "EGCTMON"]
    );
}

#[test]
fn subtract_rejects_a_scalar_operation_before_loading() {
    // A record_count id is not a list result.
    let report = evaluate_yaml_loader(
        &rule_with_ops(
            "Record",
            RECORD_CHECK,
            "  - id: $count\n    operator: record_count\n  - id: $missing\n    name: [EGBLIND]\n    operator: minus\n    subtract: $count\n",
            "    - $missing\n",
        ),
        "ts.xpt",
        Some("TS"),
        Some("TRIAL DESIGN"),
        &Budget::default(),
        panic_batches,
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Error);
    let diagnostic = report.diagnostic().unwrap();
    assert_eq!(diagnostic.code, "invalid_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[1].subtract"));

    let rule = Rule::record_data(
        Plan::all([Plan::not_contains_all("TSPARMCD", strings(&["EGBLIND"]))]),
        "m",
        Sensitivity::Record,
    )
    .with_output_variables(vec!["$missing".into()])
    .with_operations(vec![
        RuleOperation::record_count("$count", None, None),
        RuleOperation::minus("$missing", strings(&["EGBLIND"]), "$count"),
    ]);
    let submission = rule
        .evaluate_on_submission(
            &[DatasetEntry::new("ts.xpt")],
            &Budget::default(),
            |_| -> Result<Option<Vec<RecordBatch>>, String> {
                panic!("a rejected definition must not load data")
            },
        )
        .unwrap();
    assert_eq!(submission.status(), ExecutionStatus::Error);
    let diagnostic = submission.diagnostic().unwrap();
    assert_eq!(diagnostic.code, "invalid_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[1].subtract"));
}

#[test]
fn subtract_resolves_distinct_independent_of_declaration_order() {
    let distinct = "  - id: $distinct\n    name: TSPARMCD\n    operator: distinct\n";
    let minus =
        "  - id: $missing\n    name: [EGBLIND]\n    operator: minus\n    subtract: $distinct\n";
    let batches = record_batches();
    for operations in [format!("{minus}{distinct}"), format!("{distinct}{minus}")] {
        let report = eval_ts(
            &rule_with_ops("Record", RECORD_CHECK, &operations, "    - $missing\n"),
            &batches,
            &Budget::default(),
        );
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
        assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
        let findings = report.record_findings();
        let rows: Vec<usize> = findings
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect();
        assert_eq!(rows, [0, 2]);
        for finding in findings {
            assert_eq!(finding.values().len(), 1);
            assert_eq!(finding.values()[0].name(), "$missing");
            assert_eq!(list_output(finding, 0).values(), &["EGBLIND"]);
        }
    }
}

#[test]
fn scalar_comparison_name_rejects_a_list_operation_before_loading() {
    let report = evaluate_yaml_loader(
        &rule_with_ops(
            "Record",
            "  all:\n    - name: $missing\n      operator: equal_to\n      value: EGBLIND\n      value_is_literal: true\n",
            OPS,
            "    - TSPARMCD\n",
        ),
        "ts.xpt",
        Some("TS"),
        Some("TRIAL DESIGN"),
        &Budget::default(),
        panic_batches,
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Check.all[0].name")
    );
}

#[test]
fn plain_membership_consumes_a_list_operation() {
    // Neither candidate occurs in TSPARMCD, so the list contains both.
    // Only OTHER is outside that list in TSVAL.
    let batches = ts_batches(
        &[&[Some("CTAUG"), Some("A"), Some("B")]],
        &[&[Some("EGBLIND"), Some("EGCTMON"), Some("OTHER")]],
    );
    let yaml = eval_ts(
        &rule_with_ops(
            "Record",
            "  all:\n    - name: TSVAL\n      operator: is_not_contained_by\n      value: $missing\n",
            OPS,
            "    - TSVAL\n",
        ),
        &batches,
        &Budget::default(),
    );

    let rule = Rule::record_data(
        Plan::all([Plan::is_not_contained_by_operation(
            "TSVAL", "$missing", false,
        )]),
        "missing TSPARMCD",
        Sensitivity::Record,
    )
    .with_output_variables(vec!["TSVAL".into()])
    .with_operations(vec![
        RuleOperation::distinct("$distinct", "TSPARMCD", None),
        RuleOperation::minus("$missing", strings(&["EGBLIND", "EGCTMON"]), "$distinct"),
    ]);
    let submission = rule
        .evaluate_on_submission(
            &[DatasetEntry::new("ts.xpt")
                .with_domain("TS")
                .with_class("TRIAL DESIGN")],
            &Budget::default(),
            |_| Ok::<_, String>(Some(batches.clone())),
        )
        .unwrap();
    assert_eq!(submission.status(), ExecutionStatus::Succeeded);
    assert_eq!(submission.reports().len(), 1);
    for report in [&yaml, &submission.reports()[0]] {
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
        assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
        let findings = report.record_findings();
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].origin().global_row, 2);
        assert_eq!(findings[0].values().len(), 1);
        assert_eq!(findings[0].values()[0].name(), "TSVAL");
        let OutputValue::Text(cell) = findings[0].values()[0].value() else {
            panic!("TSVAL cell is not text");
        };
        assert_eq!(cell, "OTHER");
    }
}

#[test]
fn minus_rejects_undeclared_input_slots_before_loading() {
    for (label, operations, expected_path) in [
        (
            "domain on minus",
            "  - id: $distinct\n    name: TSPARMCD\n    operator: distinct\n  - id: $missing\n    name: [EGBLIND]\n    operator: minus\n    subtract: $distinct\n    domain: TA\n",
            "Operations[1].domain",
        ),
        (
            "filter on minus",
            "  - id: $distinct\n    name: TSPARMCD\n    operator: distinct\n  - id: $missing\n    name: [EGBLIND]\n    operator: minus\n    subtract: $distinct\n    filter:\n      TSVAL: x\n",
            "Operations[1].filter",
        ),
        (
            "group on minus",
            "  - id: $distinct\n    name: TSPARMCD\n    operator: distinct\n  - id: $missing\n    name: [EGBLIND]\n    operator: minus\n    subtract: $distinct\n    group: [TSVAL]\n",
            "Operations[1].group",
        ),
        (
            "subtract key on a table operation",
            "  - id: $distinct\n    name: TSPARMCD\n    operator: distinct\n    subtract: $distinct\n",
            "Operations[0].subtract",
        ),
    ] {
        let report = evaluate_yaml_loader(
            &rule_with_ops(
                "Record",
                "  all:\n    - name: TSVAL\n      operator: equal_to\n      value: x\n      value_is_literal: true\n",
                operations,
                "    - TSVAL\n",
            ),
            "ts.xpt",
            Some("TS"),
            Some("TRIAL DESIGN"),
            &Budget::default(),
            panic_batches,
        )
        .unwrap();
        assert_eq!(report.status(), ExecutionStatus::Error, "{label}");
        let diagnostic = report.diagnostic().unwrap();
        assert_eq!(diagnostic.code, "invalid_definition", "{label}");
        assert_eq!(diagnostic.path.as_deref(), Some(expected_path), "{label}");
    }
}

#[test]
fn minus_accepts_a_set_from_another_dataset() {
    let yaml = rule_with_ops(
        "Record",
        RECORD_CHECK,
        "  - id: $distinct\n    name: TSPARMCD\n    operator: distinct\n    domain: TA\n  - id: $missing\n    name: [EGBLIND]\n    operator: minus\n    subtract: $distinct\n",
        "    - $missing\n",
    )
    .replace(
        "  Domains:\n    Include: [ALL]",
        "  Domains:\n    Include: [TS]",
    );
    let entries = [
        DatasetEntry::new("ts.xpt").with_domain("TS"),
        DatasetEntry::new("ta.xpt").with_domain("TA"),
    ];
    let ts = record_batches();
    let ta = ts_batches(&[&[Some("EGCTMON")]], &[&[None]]);
    let calls = RefCell::new(Vec::new());
    let submission = evaluate_rule_on_submission(&yaml, &entries, &Budget::default(), |id| {
        calls.borrow_mut().push(id.to_string());
        match id {
            "ts.xpt" => Ok::<_, String>(Some(ts.clone())),
            "ta.xpt" => Ok::<_, String>(Some(ta.clone())),
            _ => panic!("unexpected table {id}"),
        }
    })
    .unwrap();
    assert_eq!(submission.status(), ExecutionStatus::Succeeded);
    let report = select(submission, "ts.xpt");
    assert_eq!(report.dataset_id(), "ts.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    let rows: Vec<usize> = findings
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, [0, 2]);
    for finding in findings {
        assert_eq!(finding.values().len(), 1);
        assert_eq!(finding.values()[0].name(), "$missing");
        assert_eq!(list_output(finding, 0).values(), &["EGBLIND"]);
    }
    let calls = calls.borrow();
    assert_eq!(calls.iter().filter(|id| id.as_str() == "ts.xpt").count(), 1);
    assert_eq!(calls.iter().filter(|id| id.as_str() == "ta.xpt").count(), 1);
}

#[test]
fn operations_combine_with_multiple_whole_table_leaves() {
    // Both leaves hold across the table: EGBLIND and OTHER are absent.
    // EGCTMON is absent too, so minus retains the entire left list.
    let batches = ts_batches(
        &[&[Some("CTAUG"), Some("OTHER1")]],
        &[&[Some("x"), Some("y")]],
    );
    let yaml = eval_ts(
        &rule_with_ops(
            "Record",
            "  all:\n    - name: TSPARMCD\n      operator: not_contains_all\n      value: [EGBLIND]\n      value_is_literal: true\n    - name: TSPARMCD\n      operator: shares_no_elements_with\n      value: [OTHER]\n      value_is_literal: true\n",
            OPS,
            "    - $missing\n",
        ),
        &batches,
        &Budget::default(),
    );

    let rule = Rule::record_data(
        Plan::all([
            Plan::not_contains_all("TSPARMCD", strings(&["EGBLIND"])),
            Plan::shares_no_elements_with("TSPARMCD", strings(&["OTHER"])),
        ]),
        "missing TSPARMCD",
        Sensitivity::Record,
    )
    .with_output_variables(vec!["$missing".into()])
    .with_operations(vec![
        RuleOperation::distinct("$distinct", "TSPARMCD", None),
        RuleOperation::minus("$missing", strings(&["EGBLIND", "EGCTMON"]), "$distinct"),
    ]);
    let submission = rule
        .evaluate_on_submission(
            &[DatasetEntry::new("ts.xpt")
                .with_domain("TS")
                .with_class("TRIAL DESIGN")],
            &Budget::default(),
            |_| Ok::<_, String>(Some(batches.clone())),
        )
        .unwrap();
    assert_eq!(submission.status(), ExecutionStatus::Succeeded);
    assert_eq!(submission.reports().len(), 1);
    for report in [&yaml, &submission.reports()[0]] {
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
        assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
        let findings = report.record_findings();
        let rows: Vec<usize> = findings
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect();
        assert_eq!(rows, [0, 1]);
        for finding in findings {
            assert_eq!(finding.values().len(), 1);
            assert_eq!(finding.values()[0].name(), "$missing");
            assert_eq!(list_output(finding, 0).values(), &["EGBLIND", "EGCTMON"]);
        }
    }
}

#[test]
fn distinct_only_preserves_whole_table_check_rows() {
    let report = eval_ts(
        &rule_with_ops(
            "Record",
            RECORD_CHECK,
            "  - id: $distinct\n    name: TSPARMCD\n    operator: distinct\n",
            "    - TSPARMCD\n",
        ),
        &record_batches(),
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, [0, 2]);
}

#[test]
fn dataset_finding_projects_a_list_and_a_column() {
    let batches = ts_batches(&[&[Some("CTAUG"), Some("OTH")]], &[&[Some("x"), Some("y")]]);
    let yaml = eval_ts(
        &rule_with_ops(
            "Dataset",
            "  all:\n    - name: TSPARMCD\n      operator: not_contains_all\n      value: [EGBLIND]\n      value_is_literal: true\n    - name: TSVAL\n      operator: equal_to\n      value: x\n      value_is_literal: true\n",
            "  - id: $distinct\n    name: TSPARMCD\n    operator: distinct\n  - id: $missing\n    name: [EGBLIND]\n    operator: minus\n    subtract: $distinct\n",
            "    - $missing\n    - TSPARMCD\n",
        ),
        &batches,
        &Budget::default(),
    );

    let rule = Rule::record_data(
        Plan::all([
            Plan::not_contains_all("TSPARMCD", strings(&["EGBLIND"])),
            Plan::equal_to(Column::Name("TSVAL".into()), scalar_utf8(Some("x"))),
        ]),
        "missing TSPARMCD",
        Sensitivity::Dataset,
    )
    .with_output_variables(vec!["$missing".into(), "TSPARMCD".into()])
    .with_operations(vec![
        RuleOperation::distinct("$distinct", "TSPARMCD", None),
        RuleOperation::minus("$missing", strings(&["EGBLIND"]), "$distinct"),
    ]);
    let submission = rule
        .evaluate_on_submission(
            &[DatasetEntry::new("ts.xpt")
                .with_domain("TS")
                .with_class("TRIAL DESIGN")],
            &Budget::default(),
            |_| Ok::<_, String>(Some(batches.clone())),
        )
        .unwrap();
    assert_eq!(submission.status(), ExecutionStatus::Succeeded);
    assert_eq!(submission.reports().len(), 1);
    for report in [&yaml, &submission.reports()[0]] {
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
        assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
        let finding = report.dataset_finding().expect("dataset finding");
        assert_eq!(finding.failing_rows().len(), 1);
        assert_eq!(finding.failing_rows()[0].global_row, 0);
        assert_eq!(finding.scalar_values().len(), 1);
        let scalar = &finding.scalar_values()[0];
        assert_eq!(scalar.name(), "$missing");
        assert_eq!(scalar.source_dataset_id(), Some("ts.xpt"));
        let OutputValue::StringList(list) = scalar.value() else {
            panic!("scalar value is not a StringList");
        };
        assert_eq!(list.values(), &["EGBLIND"]);
        // The column shows the entire dataset, not just the failed row.
        assert_eq!(finding.values().len(), 1);
        assert_eq!(finding.values()[0].name(), "TSPARMCD");
        assert_eq!(finding.values()[0].value(), "CTAUG, OTH");
    }
}

/// The pinned published rules, trimmed copies under
/// `tests/fixtures/ts_minus` (only trailing spaces/tabs normalized):
/// CORE-900002's Record report keeps the typed `$missing_tsparmcds`
/// list on the one violating row, and CORE-900001's Dataset finding
/// keeps every failing row with the scalar list.
#[test]
fn published_ts_rule_definitions_keep_typed_findings() {
    let record = eval_ts(
        include_str!("../fixtures/ts_minus/qt_parameters_minus.yaml"),
        &ts_batches(
            &[
                &[Some("CTAUG")],
                &[
                    Some("EGCTMON"),
                    Some("EGLEADPR"),
                    Some("EGLEADSM"),
                    Some("EGRDMETH"),
                    Some("EGREPLBL"),
                    Some("EGREPLTR"),
                    Some("EGTWVALG"),
                ],
            ],
            &[&[Some("QT Studies")], &[None; 7]],
        ),
        &Budget::default(),
    );
    assert_eq!(record.status(), ExecutionStatus::Succeeded);
    assert_eq!(record.outcome(), Some(CheckOutcome::Fail));
    let findings = record.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].origin().global_row, 0);
    assert_eq!(list_output(&findings[0], 2).values(), &["EGBLIND"]);

    // 26 of the 27 required TSPARMCD values observed; only HLTSUBJI is
    // missing, and the whole-table leaf fails every row.
    let dataset = eval_ts(
        include_str!("../fixtures/ts_minus/required_parameters_minus.yaml"),
        &ts_batches(
            &[&[
                Some("ADDON"),
                Some("AGEMAX"),
                Some("AGEMIN"),
                Some("LENGTH"),
                Some("PLANSUB"),
                Some("RANDOM"),
                Some("SEXPOP"),
                Some("STOPRULE"),
                Some("TBLIND"),
                Some("TCNTRL"),
                Some("TITLE"),
                Some("TPHASE"),
                Some("TTYPE"),
                Some("OBJPRIM"),
                Some("SPONSOR"),
                Some("REGID"),
                Some("OUTMSPRI"),
                Some("FCNTRY"),
                Some("ADAPT"),
                Some("DCUTDTC"),
                Some("DCUTDESC"),
                Some("NARMS"),
                Some("STYPE"),
                Some("SSTDTC"),
                Some("SENDTC"),
                Some("ACTSUB"),
            ]],
            &[&[None; 26]],
        ),
        &Budget::default(),
    );
    assert_eq!(dataset.status(), ExecutionStatus::Succeeded);
    assert_eq!(dataset.outcome(), Some(CheckOutcome::Fail));
    let finding = dataset.dataset_finding().expect("dataset finding");
    assert_eq!(finding.failing_rows().len(), 26);
    assert!(finding.values().is_empty());
    assert_eq!(finding.scalar_values().len(), 1);
    assert_eq!(finding.scalar_values()[0].name(), "$missing_tsparmcds");
    let OutputValue::StringList(list) = finding.scalar_values()[0].value() else {
        panic!("scalar value is not a StringList")
    };
    assert_eq!(list.values(), &["HLTSUBJI"]);
}
