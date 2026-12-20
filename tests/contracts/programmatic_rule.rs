//! `Rule`/`Scope`: code-built Record Data rules evaluated through
//! the same engine and report shape as the YAML document path.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, Column, DatasetEntry, ExecutionStatus, OutputValue, Plan, Rule, Scope,
    Sensitivity, evaluate_rule_on_submission,
};
use std::cell::RefCell;
use std::collections::HashMap;

const FINDINGS_AGE: &str = "Core:\n  Id: SUBAGE\n  Version: \"1\"\n  Status: Draft\n\
     Description: a test rule\n\
     Executability: Fully Executable\n\
     Authorities:\n  - Organization: CDISC\n\
     Rule Type: Record Data\n\
     Sensitivity: Record\n\
     Scope:\n  Classes:\n    Include: [FINDINGS]\n  Domains:\n    Include: [ALL]\n\
     Outcome:\n  Message: value mismatch\n\
     Check:\n  all:\n    - name: AGE\n      operator: greater_than\n      value: 18\n";

fn age_rule() -> Rule {
    Rule::record_data(
        Plan::all([Plan::greater_than(
            Column::Name("AGE".to_string()),
            scalar_int64(Some(18)),
        )]),
        "value mismatch",
        Sensitivity::Record,
    )
    .with_id("SUBAGE")
    .with_scope(
        Scope::default()
            .with_classes_include(vec!["FINDINGS".to_string()])
            .with_domains_include(vec!["ALL".to_string()]),
    )
}

fn flag_rule(sensitivity: Sensitivity) -> Rule {
    Rule::record_data(
        Plan::all([Plan::equal_to(
            Column::Name("FLAG".to_string()),
            scalar_int64(Some(1)),
        )]),
        "matched",
        sensitivity,
    )
}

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
    table(
        schema(&[("AGE", DataType::Int64, true)]),
        vec![("AGE", int64(values))],
    )
}

fn flag_table() -> Vec<RecordBatch> {
    table(
        schema(&[
            ("FLAG", DataType::Int64, true),
            ("TEXT", DataType::Utf8, true),
        ]),
        vec![
            ("FLAG", int64(&[Some(0), Some(1)])),
            ("TEXT", utf8(&[Some("a"), Some("b")])),
        ],
    )
}

fn never(_: &str) -> Result<Option<Vec<RecordBatch>>, String> {
    panic!("a rejected definition never loads a table")
}

#[test]
fn built_report_matches_yaml() {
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
    let yaml_calls = RefCell::new(Vec::new());
    let yaml = evaluate_rule_on_submission(
        FINDINGS_AGE,
        &entries,
        &Budget::default(),
        loader(&yaml_calls, &tables),
    )
    .unwrap();
    let built_calls = RefCell::new(Vec::new());
    let built = age_rule()
        .evaluate_on_submission(&entries, &Budget::default(), loader(&built_calls, &tables))
        .unwrap();

    assert_eq!(built.status(), yaml.status());
    assert_eq!(built.rule_id(), yaml.rule_id());
    assert_eq!(built.sensitivity(), yaml.sensitivity());
    assert_eq!(built.message(), yaml.message());
    let built_reports = built.reports();
    let yaml_reports = yaml.reports();
    assert_eq!(built_reports.len(), yaml_reports.len());
    for (built_report, yaml_report) in built_reports.iter().zip(yaml_reports) {
        assert_eq!(built_report.dataset_id(), yaml_report.dataset_id());
        assert_eq!(built_report.status(), yaml_report.status());
        assert_eq!(built_report.outcome(), yaml_report.outcome());
        assert_eq!(
            built_report.record_findings().len(),
            yaml_report.record_findings().len()
        );
        assert_eq!(
            built_report.diagnostic().is_some(),
            yaml_report.diagnostic().is_some()
        );
    }
    let finding = &built_reports[1].record_findings()[0];
    let yaml_finding = &yaml_reports[1].record_findings()[0];
    assert_eq!(finding.message(), "value mismatch");
    assert_eq!(
        finding.origin().global_row,
        yaml_finding.origin().global_row
    );
    assert_eq!(finding.values().len(), yaml_finding.values().len());
    assert_eq!(built_calls.borrow().as_slice(), ["lb.xpt", "vs.xpt"]);
    assert_eq!(
        yaml_calls.borrow().as_slice(),
        built_calls.borrow().as_slice()
    );
}

#[test]
fn built_report_matches_yaml_on_one_table() {
    let tables = age_table(&[Some(19)]);
    let target = DatasetEntry::new("vs.xpt").with_class("FINDINGS");
    let yaml = evaluate_rule_on_submission(FINDINGS_AGE, &[target], &Budget::default(), |_| {
        Ok::<_, String>(Some(tables.clone()))
    })
    .unwrap();
    let built = age_rule()
        .evaluate_on_submission(&[target], &Budget::default(), |_| {
            Ok::<_, String>(Some(tables.clone()))
        })
        .unwrap();

    assert_eq!(built.status(), yaml.status());
    assert_eq!(built.reports().len(), 1);
    let built_report = &built.reports()[0];
    let yaml_report = &yaml.reports()[0];
    assert_eq!(built_report.dataset_id(), yaml_report.dataset_id());
    assert_eq!(built_report.status(), yaml_report.status());
    assert_eq!(built_report.outcome(), yaml_report.outcome());
    assert_eq!(
        built_report.record_findings().len(),
        yaml_report.record_findings().len()
    );
    assert_eq!(
        built_report.record_findings()[0].message(),
        "value mismatch"
    );
}

#[test]
fn record_finding_carries_ordered_outputs_and_origin() {
    let rule = flag_rule(Sensitivity::Record)
        .with_output_variables(vec!["TEXT".to_string(), "FLAG".to_string()]);
    let report = rule
        .evaluate_on_submission(&[DatasetEntry::new("lb")], &Budget::default(), move |_| {
            Ok::<_, String>(Some(flag_table()))
        })
        .unwrap();
    let report = &report.reports()[0];
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    let finding = &findings[0];
    assert_eq!(finding.message(), "matched");
    assert_eq!(finding.origin().global_row, 1);
    let values: Vec<(&str, &OutputValue)> = finding
        .values()
        .iter()
        .map(|value| (value.name(), value.value()))
        .collect();
    assert_eq!(
        values,
        [
            ("TEXT", &OutputValue::Text("b".to_string())),
            ("FLAG", &OutputValue::Int64(1)),
        ]
    );
}

#[test]
fn dataset_finding_collects_failing_rows() {
    let rule = flag_rule(Sensitivity::Dataset).with_output_variables(vec!["TEXT".to_string()]);
    let tables = vec![
        batch(
            schema(&[
                ("FLAG", DataType::Int64, true),
                ("TEXT", DataType::Utf8, true),
            ]),
            vec![
                ("FLAG", int64(&[Some(0), Some(1)])),
                ("TEXT", utf8(&[Some("A,B"), Some("C\\D")])),
            ],
        ),
        batch(
            schema(&[
                ("FLAG", DataType::Int64, true),
                ("TEXT", DataType::Utf8, true),
            ]),
            vec![
                ("FLAG", int64(&[Some(0), Some(1), Some(0)])),
                ("TEXT", utf8(&[Some("A,B"), Some("Z"), Some("Z")])),
            ],
        ),
    ];
    let report = rule
        .evaluate_on_submission(
            &[DatasetEntry::new("example")],
            &Budget::default(),
            move |_| Ok::<_, String>(Some(tables.clone())),
        )
        .unwrap();
    let report = &report.reports()[0];
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a dataset finding");
    assert_eq!(finding.message(), "matched");
    let rows: Vec<usize> = finding
        .failing_rows()
        .iter()
        .map(|row| row.global_row)
        .collect();
    assert_eq!(rows, [1, 3]);
    let values: Vec<(&str, &str)> = finding
        .values()
        .iter()
        .map(|value| (value.name(), value.value()))
        .collect();
    assert_eq!(values, [("TEXT", r"A\,B, C\\D, Z")]);
}

#[test]
fn loader_error_propagates() {
    let error = age_rule()
        .evaluate_on_submission(
            &[DatasetEntry::new("lb.xpt").with_class("FINDINGS")],
            &Budget::default(),
            |_| Err("backend offline".to_string()),
        )
        .err()
        .expect("the loader error propagates");
    assert_eq!(error, "backend offline");
}

#[test]
fn leaf_root_is_a_definition_error() {
    let rule = Rule::record_data(Plan::exists("AGE"), "m", Sensitivity::Record);
    let report = rule
        .evaluate_on_submission(&[DatasetEntry::new("lb")], &Budget::default(), never)
        .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(report.reports().is_empty());
    let diagnostic = report
        .diagnostic()
        .expect("a rejection carries a diagnostic");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Check"));
    assert!(diagnostic.line.is_none());
    assert!(diagnostic.column.is_none());
}

#[test]
fn empty_boolean_group_is_a_definition_error() {
    let rule = Rule::record_data(Plan::all([Plan::any([])]), "m", Sensitivity::Record);
    let report = rule
        .evaluate_on_submission(&[DatasetEntry::new("lb")], &Budget::default(), never)
        .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(report.reports().is_empty());
    let diagnostic = report
        .diagnostic()
        .expect("a rejection carries a diagnostic");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Check"));
    assert!(diagnostic.line.is_none());
    assert!(diagnostic.column.is_none());
}

#[test]
fn deep_plan_is_a_definition_error() {
    let mut check = Plan::exists("AGE");
    for _ in 0..33 {
        check = Plan::all([check]);
    }
    let rule = Rule::record_data(check, "m", Sensitivity::Record);
    let report = rule
        .evaluate_on_submission(&[DatasetEntry::new("lb")], &Budget::default(), never)
        .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(report.reports().is_empty());
    let diagnostic = report
        .diagnostic()
        .expect("a rejection carries a diagnostic");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert!(diagnostic.line.is_none());
    assert!(diagnostic.column.is_none());
}

#[test]
fn duplicate_output_is_a_definition_error() {
    let rule = flag_rule(Sensitivity::Record)
        .with_output_variables(vec!["TEXT".to_string(), "TEXT".to_string()]);
    let report = rule
        .evaluate_on_submission(&[DatasetEntry::new("lb")], &Budget::default(), never)
        .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Error);
    let diagnostic = report
        .diagnostic()
        .expect("a rejection carries a diagnostic");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert_eq!(
        diagnostic.path.as_deref(),
        Some("Outcome.Output Variables[1]")
    );
    assert!(diagnostic.message.contains("duplicate output variable"));
}

#[test]
fn t07_code_built_empty_rule_id_rejects_before_loading() {
    let rule = flag_rule(Sensitivity::Record).with_id("");
    let report = rule
        .evaluate_on_submission(&[DatasetEntry::new("lb")], &Budget::default(), never)
        .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Error);
    let diagnostic = report.diagnostic().unwrap();
    assert_eq!(diagnostic.code, "invalid_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Core.Id"));
}

#[test]
fn dollar_references_are_undefined_operations() {
    let output = flag_rule(Sensitivity::Record).with_output_variables(vec!["$count".to_string()]);
    let report = output
        .evaluate_on_submission(&[DatasetEntry::new("lb")], &Budget::default(), never)
        .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Error);
    let diagnostic = report
        .diagnostic()
        .expect("a rejection carries a diagnostic");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert!(diagnostic.message.contains("undefined operation id"));

    let leaf = Rule::record_data(
        Plan::all([Plan::equal_to(
            Column::Name("$count".to_string()),
            scalar_int64(Some(1)),
        )]),
        "m",
        Sensitivity::Record,
    );
    let report = leaf
        .evaluate_on_submission(&[DatasetEntry::new("lb")], &Budget::default(), never)
        .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Error);
    let diagnostic = report
        .diagnostic()
        .expect("a rejection carries a diagnostic");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Check.all[0].name"));
    assert!(diagnostic.message.contains("undefined operation id"));
}

#[test]
fn float_scalar_literal_evaluates_like_yaml() {
    let yaml_text = "Core:\n  Id: FLOAT\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         Outcome:\n  Message: matched\n\
         Check:\n  all:\n    - name: FLAG\n      operator: equal_to\n      value: 1.5\n";
    let tables: Tables = HashMap::from([(
        "lb".to_string(),
        table(
            schema(&[("FLAG", DataType::Float64, true)]),
            vec![("FLAG", float64(&[Some(1.5), Some(1.0)]))],
        ),
    )]);
    let yaml = evaluate_rule_on_submission(
        yaml_text,
        &[DatasetEntry::new("lb")],
        &Budget::default(),
        |_| Ok::<_, String>(tables.get("lb").cloned()),
    )
    .unwrap();
    let built = Rule::record_data(
        Plan::all([Plan::equal_to(
            Column::Name("FLAG".to_string()),
            scalar_float64(Some(1.5)),
        )]),
        "matched",
        Sensitivity::Record,
    )
    .evaluate_on_submission(&[DatasetEntry::new("lb")], &Budget::default(), |_| {
        Ok::<_, String>(tables.get("lb").cloned())
    })
    .unwrap();

    assert_eq!(built.status(), yaml.status());
    assert_eq!(built.status(), ExecutionStatus::Succeeded);
    assert_eq!(built.reports().len(), yaml.reports().len());
    assert_eq!(
        built.reports()[0]
            .record_findings()
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect::<Vec<_>>(),
        yaml.reports()[0]
            .record_findings()
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect::<Vec<_>>()
    );
}

#[test]
fn structural_error_wins_over_unsupported() {
    let rule = flag_rule(Sensitivity::Record).with_scope(
        Scope::default()
            .with_domains_include(vec!["AP--".to_string()])
            .with_domains_exclude(vec!["bad".to_string()]),
    );
    let report = rule
        .evaluate_on_submission(&[DatasetEntry::new("lb")], &Budget::default(), never)
        .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(report.reports().is_empty());
    let diagnostic = report
        .diagnostic()
        .expect("a rejection carries a diagnostic");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Scope.Domains.Exclude[0]"));
    assert!(diagnostic.line.is_none());
    assert!(diagnostic.column.is_none());
}

fn shared_dag(name: &str) -> Plan {
    let mut node = Plan::equal_to(Column::Name(name.to_string()), scalar_int64(Some(1)));
    for _ in 0..26 {
        node = Plan::all([node.clone(), node]);
    }
    node
}

#[test]
fn shared_dag_evaluates_named_columns() {
    let rule = Rule::record_data(shared_dag("FLAG"), "m", Sensitivity::Record);
    let report = rule
        .evaluate_on_submission(&[DatasetEntry::new("lb")], &Budget::default(), move |_| {
            Ok::<_, String>(Some(flag_table()))
        })
        .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let report = &report.reports()[0];
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(report.record_findings().len(), 1);
    assert_eq!(report.record_findings()[0].origin().global_row, 1);
}

#[test]
fn shared_dag_expands_prefixed_names() {
    let rule = Rule::record_data(shared_dag("--FLAG"), "m", Sensitivity::Record);
    let tables = table(
        schema(&[("LBFLAG", DataType::Int64, true)]),
        vec![("LBFLAG", int64(&[Some(0), Some(1)]))],
    );
    let report = rule
        .evaluate_on_submission(
            &[DatasetEntry::new("lb").with_domain("LB")],
            &Budget::default(),
            move |_| Ok::<_, String>(Some(tables.clone())),
        )
        .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let report = &report.reports()[0];
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(report.record_findings().len(), 1);
    assert_eq!(report.record_findings()[0].origin().global_row, 1);
}
