//! Boolean equality: the generic comparison domain, null-absence
//! semantics, BooleanText literal coercion, and scalar-operation
//! composition through the public rule API.

use crate::common::*;
use arrow_array::{ArrayRef, BooleanArray, RecordBatch, Scalar};
use arrow_schema::{DataType, Schema};
use core_rs::{
    Budget, CheckOutcome, Column, DatasetEntry, DefineMetadata, EvaluationError, ExecutionStatus,
    Operand, Plan, ReferenceData, Rule, Sensitivity, evaluate_rule_on_submission_with_references,
};
use std::sync::Arc;

fn booleans(values: &[Option<bool>]) -> ArrayRef {
    Arc::new(BooleanArray::from(values.to_vec()))
}

fn scalar_boolean(value: Option<bool>) -> Operand {
    Operand::Scalar(Scalar::new(booleans(&[value])))
}

fn collect(plan: &Plan) -> Vec<String> {
    tags(&plan.collect(None, &Budget::default()).unwrap())
}

fn eq(left: ArrayRef, right: Operand) -> Plan {
    Plan::equal_to(Column::Chunks(vec![left]), right)
}

fn ne(left: ArrayRef, right: Operand) -> Plan {
    Plan::not_equal_to(Column::Chunks(vec![left]), right)
}

#[test]
fn boolean_scalar_equality_uses_null_as_the_only_absent_value() {
    let column = booleans(&[Some(true), Some(false), None]);

    assert_eq!(
        collect(&eq(column.clone(), scalar_boolean(Some(true)))),
        ["fail", "pass", "pass"]
    );
    assert_eq!(
        collect(&ne(column.clone(), scalar_boolean(Some(true)))),
        ["pass", "fail", "fail"]
    );

    assert_eq!(
        collect(&eq(column.clone(), scalar_boolean(None))),
        ["pass", "pass", "pass"]
    );
    assert_eq!(
        collect(&ne(column, scalar_boolean(None))),
        ["fail", "fail", "pass"]
    );
}

#[test]
fn boolean_column_against_column() {
    let left = booleans(&[Some(true), Some(true), Some(false), Some(false), None, None]);
    let right = Operand::Column(Column::Chunks(vec![booleans(&[
        Some(true),
        Some(false),
        Some(true),
        Some(false),
        None,
        Some(true),
    ])]));

    assert_eq!(
        collect(&eq(left.clone(), right.clone())),
        ["fail", "pass", "pass", "fail", "pass", "pass"]
    );
    assert_eq!(
        collect(&ne(left, right)),
        ["pass", "fail", "fail", "pass", "pass", "fail"]
    );
}

#[test]
fn boolean_ordering_and_converted_equality_remain_unsupported() {
    let column = booleans(&[Some(true)]);
    let plan = Plan::less_than(
        Column::Chunks(vec![column.clone()]),
        scalar_boolean(Some(false)),
    );
    assert!(matches!(
        plan.collect(None, &Budget::default()),
        Err(EvaluationError::UnsupportedType { .. })
    ));

    let plan = Plan::equal_to_with_conversion(
        Column::Chunks(vec![column]),
        scalar_boolean(Some(true)),
        core_rs::EqualityConversion::Text,
    );
    assert!(matches!(
        plan.collect(None, &Budget::default()),
        Err(EvaluationError::UnsupportedType { .. })
    ));
}

// ---------------------------------------------------------------------------
// Public rule-composition seam
// ---------------------------------------------------------------------------

fn boolean_table(
    values: &[Option<bool>],
    extra_text_columns: &[&str],
) -> (Arc<Schema>, Vec<RecordBatch>) {
    let mut fields = vec![("B", DataType::Boolean, true)];
    fields.extend(
        extra_text_columns
            .iter()
            .map(|name| (*name, DataType::Utf8, true)),
    );
    let schema = schema(&fields);
    let mut columns = vec![("B", booleans(values))];
    for name in extra_text_columns {
        let cells = vec![Some("x"); values.len()];
        columns.push((name, utf8(&cells)));
    }
    let batches = vec![batch(schema.clone(), columns)];
    (schema, batches)
}

fn record_rule(operations: &str, check: &str) -> String {
    format!(
        "Core:\n  Id: BOOLTEST\n  Version: \"1\"\n  Status: Draft\n\
         Description: boolean equality\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         {operations}\
         Outcome:\n  Message: boolean mismatch\n  Output Variables: []\n\
         Check:\n{check}"
    )
}

fn evaluate(
    yaml: &str,
    schema: &Schema,
    batches: Vec<RecordBatch>,
    references: &ReferenceData,
) -> core_rs::SubmissionReport {
    let entry = DatasetEntry::new("bool.xpt")
        .with_name("AE")
        .with_schema(schema);
    evaluate_rule_on_submission_with_references(
        yaml,
        &[entry],
        references,
        &Budget::default(),
        move |_: &str| Ok::<Option<Vec<RecordBatch>>, String>(Some(batches.clone())),
    )
    .unwrap()
}

fn run(
    yaml: &str,
    schema: &Schema,
    batches: Vec<RecordBatch>,
    references: &ReferenceData,
) -> TestReport {
    let submission = evaluate(yaml, schema, batches, references);
    assert!(
        !submission.reports().is_empty(),
        "submission diagnostic: {:?}",
        submission.diagnostic()
    );
    TestReport::Selected(select(submission, "bool.xpt"))
}

fn failing_rows(report: &core_rs::RuleReport) -> Vec<usize> {
    report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect()
}

fn variable_exists_operations() -> &'static str {
    "Operations:\n  - id: $x\n    operator: variable_exists\n    name: X\n"
}

#[test]
fn boolean_text_literals_coerce_against_boolean_columns() {
    let (schema, batches) = boolean_table(&[Some(true), Some(false), None], &[]);
    let references = ReferenceData::default();
    for (operator, rows) in [
        ("equal_to", vec![0usize]),
        ("not_equal_to", vec![1usize, 2]),
    ] {
        let check = format!(
            "  all:\n    - name: B\n      operator: {operator}\n      value: 'True'\n      value_is_literal: true\n"
        );
        let yaml = record_rule("", &check);
        let report = run(&yaml, &schema, batches.clone(), &references);
        assert_eq!(
            report.status(),
            core_rs::ExecutionStatus::Succeeded,
            "diagnostic: {:?}",
            report.diagnostic()
        );
        assert_eq!(failing_rows(&report), rows, "{operator}");
    }
}

#[test]
fn boolean_literals_compare_directly_against_boolean_columns() {
    let (schema, batches) = boolean_table(&[Some(true), Some(false), None], &[]);
    let references = ReferenceData::default();
    for (operator, value, rows) in [
        ("equal_to", "true", vec![0usize]),
        ("equal_to", "false", vec![1usize]),
        ("not_equal_to", "true", vec![1usize, 2]),
        ("not_equal_to", "false", vec![0usize, 2]),
    ] {
        let check =
            format!("  all:\n    - name: B\n      operator: {operator}\n      value: {value}\n");
        let yaml = record_rule("", &check);
        let report = run(&yaml, &schema, batches.clone(), &references);
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "diagnostic: {:?}",
            report.diagnostic()
        );
        assert_eq!(failing_rows(&report), rows, "{operator} {value}");

        let expected = value == "true";
        let leaf = if operator == "equal_to" {
            Plan::equal_to(Column::Name("B".to_string()), boolean_operand(expected))
        } else {
            Plan::not_equal_to(Column::Name("B".to_string()), boolean_operand(expected))
        };
        let built = Rule::record_data(Plan::all([leaf]), "boolean mismatch", Sensitivity::Record);
        let built_submission = built
            .evaluate_on_submission_with_references(
                &[DatasetEntry::new("bool.xpt")
                    .with_name("AE")
                    .with_schema(&schema)],
                &references,
                &Budget::default(),
                {
                    let batches = batches.clone();
                    move |_: &str| Ok::<Option<Vec<RecordBatch>>, String>(Some(batches.clone()))
                },
            )
            .unwrap();
        assert!(
            !built_submission.reports().is_empty(),
            "built submission diagnostic: {:?}",
            built_submission.diagnostic()
        );
        let built_report = &built_submission.reports()[0];
        assert_eq!(built_report.status(), report.status());
        assert_eq!(failing_rows(built_report), rows, "built {operator} {value}");
    }
}

#[test]
fn exact_false_boolean_text_coerces_against_boolean_columns() {
    let (schema, batches) = boolean_table(&[Some(true), Some(false), None], &[]);
    let references = ReferenceData::default();
    for (operator, rows) in [
        ("equal_to", vec![1usize]),
        ("not_equal_to", vec![0usize, 2]),
    ] {
        let check = format!(
            "  all:\n    - name: B\n      operator: {operator}\n      value: 'False'\n      value_is_literal: true\n"
        );
        let yaml = record_rule("", &check);
        let report = run(&yaml, &schema, batches.clone(), &references);
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "diagnostic: {:?}",
            report.diagnostic()
        );
        assert_eq!(failing_rows(&report), rows, "{operator}");
    }
}

#[test]
fn missing_boolean_column_skips_rows() {
    let (schema, batches) = boolean_table(&[Some(true), Some(false), None], &[]);
    for operator in ["equal_to", "not_equal_to"] {
        let yaml = record_rule(
            "",
            &format!("  all:\n    - name: ABSENT\n      operator: {operator}\n      value: true\n"),
        );
        let report = run(&yaml, &schema, batches.clone(), &ReferenceData::default());
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
        assert_eq!(report.outcome(), Some(CheckOutcome::Skip), "{operator}");
    }
}

fn typed_table(data_type: DataType, values: ArrayRef) -> (Arc<Schema>, Vec<RecordBatch>) {
    let schema = schema(&[("X", data_type, true)]);
    let batches = vec![batch(schema.clone(), vec![("X", values)])];
    (schema, batches)
}

fn boolean_operand(value: bool) -> Operand {
    Operand::Scalar(Scalar::new(booleans(&[Some(value)])))
}

#[test]
fn non_boolean_columns_reject_boolean_literals_at_schema_resolution() {
    let references = ReferenceData::default();
    for (data_type, values) in [
        (DataType::Utf8, utf8(&[Some("true")])),
        (DataType::Int64, int64(&[Some(1)])),
    ] {
        let (schema, batches) = typed_table(data_type.clone(), values);
        let yaml = record_rule(
            "",
            "  all:\n    - name: X\n      operator: equal_to\n      value: true\n",
        );
        let yaml_report = run(&yaml, &schema, batches.clone(), &references);
        assert_eq!(yaml_report.status(), ExecutionStatus::Incomplete);
        let diagnostic = yaml_report.diagnostic().expect("an execution diagnostic");
        assert_eq!(diagnostic.code, "evaluation_error");
        assert!(
            diagnostic.message.contains("different comparison domains"),
            "unexpected diagnostic: {diagnostic:?}"
        );

        let built = Rule::record_data(
            Plan::all([Plan::equal_to(
                Column::Name("X".to_string()),
                boolean_operand(true),
            )]),
            "boolean mismatch",
            Sensitivity::Record,
        );
        let built_submission = built
            .evaluate_on_submission_with_references(
                &[DatasetEntry::new("bool.xpt")
                    .with_name("AE")
                    .with_schema(&schema)],
                &references,
                &Budget::default(),
                {
                    let batches = batches.clone();
                    move |_: &str| Ok::<Option<Vec<RecordBatch>>, String>(Some(batches.clone()))
                },
            )
            .unwrap();
        assert!(
            !built_submission.reports().is_empty(),
            "built submission status {:?}, diagnostic {:?}",
            built_submission.status(),
            built_submission.diagnostic()
        );
        let built_report = &built_submission.reports()[0];
        assert_eq!(built_report.status(), yaml_report.status());
        assert_eq!(
            built_report.diagnostic().map(|diagnostic| diagnostic.code),
            Some("evaluation_error")
        );
    }
}

#[test]
fn ordering_and_type_insensitive_boolean_literals_remain_unsupported() {
    let (schema, batches) = boolean_table(&[Some(true)], &[]);
    for (fragment, path) in [
        (
            "  all:\n    - name: B\n      operator: greater_than\n      value: true\n",
            "Check.all[0].operator",
        ),
        (
            "  all:\n    - name: B\n      operator: equal_to\n      value: true\n      type_insensitive: true\n",
            "Check.all[0].type_insensitive",
        ),
    ] {
        let yaml = record_rule("", fragment);
        let submission = evaluate(&yaml, &schema, batches.clone(), &ReferenceData::default());
        assert_eq!(
            submission.status(),
            ExecutionStatus::Unsupported,
            "{fragment}"
        );
        let diagnostic = submission.diagnostic().expect("a definition diagnostic");
        assert_eq!(diagnostic.code, "unsupported_definition");
        assert_eq!(diagnostic.path.as_deref(), Some(path));
    }
}

#[test]
fn lowercase_boolean_text_does_not_coerce() {
    let (schema, batches) = boolean_table(&[Some(false)], &[]);
    let yaml = record_rule(
        "",
        "  all:\n    - name: B\n      operator: equal_to\n      value: 'false'\n      value_is_literal: true\n",
    );
    let report = run(&yaml, &schema, batches, &ReferenceData::default());
    assert_eq!(report.status(), core_rs::ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("an incompatibility diagnostic");
    assert!(
        diagnostic.message.contains("different comparison domains"),
        "unexpected diagnostic: {diagnostic:?}"
    );
}

#[test]
fn boolean_scalar_operation_compares_with_native_booleans() {
    let (schema, batches) = boolean_table(&[Some(true)], &["X"]);
    let references = ReferenceData::default();
    for (operator, value, outcome) in [
        ("equal_to", "true", CheckOutcome::Fail),
        ("equal_to", "false", CheckOutcome::Pass),
        ("not_equal_to", "false", CheckOutcome::Fail),
        ("not_equal_to", "true", CheckOutcome::Pass),
    ] {
        let check =
            format!("  all:\n    - name: $x\n      operator: {operator}\n      value: {value}\n");
        let yaml = record_rule(variable_exists_operations(), &check);
        let report = run(&yaml, &schema, batches.clone(), &references);
        assert_eq!(
            report.status(),
            core_rs::ExecutionStatus::Succeeded,
            "diagnostic: {:?}",
            report.diagnostic()
        );
        assert_eq!(report.outcome(), Some(outcome), "{operator} {value}");
    }
}

#[test]
fn boolean_scalar_operation_compares_with_exact_boolean_text() {
    let (schema, batches) = boolean_table(&[Some(true)], &["X"]);
    let references = ReferenceData::default();
    for (text, outcome) in [("True", CheckOutcome::Fail), ("False", CheckOutcome::Pass)] {
        let check = format!(
            "  all:\n    - name: $x\n      operator: equal_to\n      value: '{text}'\n      value_is_literal: true\n"
        );
        let yaml = record_rule(variable_exists_operations(), &check);
        let report = run(&yaml, &schema, batches.clone(), &references);
        assert_eq!(
            report.status(),
            core_rs::ExecutionStatus::Succeeded,
            "diagnostic: {:?}",
            report.diagnostic()
        );
        assert_eq!(report.outcome(), Some(outcome), "{text}");
    }
}

#[test]
fn boolean_scalar_operations_compare_with_each_other() {
    let operations = "Operations:\n  - id: $x\n    operator: variable_exists\n    name: X\n  - id: $y\n    operator: variable_exists\n    name: Y\n";
    let references = ReferenceData::default();
    for (extra, operator, outcome) in [
        (vec!["X", "Y"], "equal_to", CheckOutcome::Fail),
        (vec!["X"], "equal_to", CheckOutcome::Pass),
        (vec!["X"], "not_equal_to", CheckOutcome::Fail),
        (vec![], "not_equal_to", CheckOutcome::Pass),
    ] {
        let (schema, batches) = boolean_table(&[Some(true)], &extra);
        let check =
            format!("  all:\n    - name: $x\n      operator: {operator}\n      value: $y\n");
        let yaml = record_rule(operations, &check);
        let report = run(&yaml, &schema, batches, &references);
        assert_eq!(
            report.status(),
            core_rs::ExecutionStatus::Succeeded,
            "diagnostic: {:?}",
            report.diagnostic()
        );
        assert_eq!(report.outcome(), Some(outcome), "{extra:?} {operator}");
    }
}

#[test]
fn boolean_scalar_operation_compares_against_a_boolean_column() {
    let (schema, batches) = boolean_table(&[Some(true), Some(false), None], &["X"]);
    let references = ReferenceData::default();
    for (operator, rows) in [
        ("equal_to", vec![0usize]),
        ("not_equal_to", vec![1usize, 2]),
    ] {
        let check = format!("  all:\n    - name: $x\n      operator: {operator}\n      value: B\n");
        let yaml = record_rule(variable_exists_operations(), &check);
        let report = run(&yaml, &schema, batches.clone(), &references);
        assert_eq!(
            report.status(),
            core_rs::ExecutionStatus::Succeeded,
            "diagnostic: {:?}",
            report.diagnostic()
        );
        assert_eq!(failing_rows(&report), rows, "{operator}");
    }
}

// ---------------------------------------------------------------------------
// Nullable Boolean scalar operation results
// ---------------------------------------------------------------------------

const DEFINE_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S1">
    <MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
      <ItemGroupDef OID="IG.AE" Name="AE">
        <ItemRef ItemOID="IT.AE.NULLFLAG"/>
        <ItemRef ItemOID="IT.AE.OTHERNUL"/>
      </ItemGroupDef>
      <ItemDef OID="IT.AE.NULLFLAG" Name="NULLFLAG"/>
      <ItemDef OID="IT.AE.OTHERNUL" Name="OTHERNUL"/>
    </MetaDataVersion>
  </Study>
</ODM>
"#;

fn define_references() -> ReferenceData {
    ReferenceData::new().with_define(Arc::new(
        DefineMetadata::from_xml(DEFINE_XML, None, None, &Budget::default())
            .expect("the fixture parses"),
    ))
}

fn null_flag_operations() -> &'static str {
    "Operations:\n  - id: $flag\n    operator: define_variable_metadata\n    name: NULLFLAG\n    attribute_name: define_variable_is_collected\n  - id: $other\n    operator: define_variable_metadata\n    name: OTHERNUL\n    attribute_name: define_variable_is_collected\n"
}

#[test]
fn null_boolean_scalar_operation_binds_as_a_typed_scalar_operand() {
    let (schema, batches) = boolean_table(&[Some(true), Some(false), None], &[]);
    let references = define_references();
    for (operator, rows) in [
        ("equal_to", Vec::<usize>::new()),
        ("not_equal_to", vec![0usize, 1]),
    ] {
        let check =
            format!("  all:\n    - name: B\n      operator: {operator}\n      value: $flag\n");
        let yaml = record_rule(null_flag_operations(), &check);
        let report = run(&yaml, &schema, batches.clone(), &references);
        assert_eq!(
            report.status(),
            core_rs::ExecutionStatus::Succeeded,
            "diagnostic: {:?}",
            report.diagnostic()
        );
        assert_eq!(failing_rows(&report), rows, "{operator}");
    }
}

#[test]
fn null_boolean_scalar_uses_equality_absence_semantics() {
    let (schema, batches) = boolean_table(&[Some(true)], &[]);
    let references = define_references();
    for (check, outcome) in [
        (
            "  all:\n    - name: $flag\n      operator: equal_to\n      value: true\n",
            CheckOutcome::Pass,
        ),
        (
            "  all:\n    - name: $flag\n      operator: not_equal_to\n      value: true\n",
            CheckOutcome::Fail,
        ),
        (
            "  all:\n    - name: $flag\n      operator: equal_to\n      value: $other\n",
            CheckOutcome::Pass,
        ),
        (
            "  all:\n    - name: $flag\n      operator: not_equal_to\n      value: $other\n",
            CheckOutcome::Pass,
        ),
    ] {
        let yaml = record_rule(null_flag_operations(), check);
        let report = run(&yaml, &schema, batches.clone(), &references);
        assert_eq!(
            report.status(),
            core_rs::ExecutionStatus::Succeeded,
            "diagnostic: {:?}",
            report.diagnostic()
        );
        assert_eq!(report.outcome(), Some(outcome), "{check}");
    }
}
