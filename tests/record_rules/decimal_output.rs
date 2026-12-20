//! Decimal128 output values across finding sensitivities.

use crate::common::*;
use arrow_schema::DataType;
use core_rs::{Budget, CheckOutcome, ExecutionStatus, OutputValue};

fn decimal_table() -> Vec<arrow_array::RecordBatch> {
    let schema = schema(&[
        ("GRP", DataType::Utf8, true),
        ("DOSE", DataType::Decimal128(38, 2), true),
    ]);
    table(
        schema,
        vec![
            ("GRP", utf8(&[Some("A"), Some("A"), Some("B")])),
            ("DOSE", decimal128(&[None, Some(0), Some(120)], 38, 2)),
        ],
    )
}

fn rule(sensitivity: &str, grouping: &str, operations: &str, outputs: &str) -> String {
    format!(
        "Core:\n  Id: TESTDECIMALOUTPUT\n  Version: \"1\"\n  Status: Draft\n\
         Description: decimal output test\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: {sensitivity}\n\
         {grouping}\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         Outcome:\n  Message: populated dose\n  Output Variables: {outputs}\n\
         {operations}\
         Check:\n  all:\n    - name: DOSE\n      operator: non_empty\n"
    )
}

fn eval_decimal(yaml: &str) -> TestReport {
    evaluate_yaml(
        yaml,
        "ex.xpt",
        &decimal_table(),
        "EX",
        "EVENTS",
        &Budget::default(),
    )
}

#[test]
fn record_output_preserves_decimal_coefficient_and_scale() {
    let report = eval_decimal(&rule("Record", "", "", "[DOSE]"));
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(report.record_findings().len(), 2);
    assert_eq!(
        report.record_findings()[0].values()[0].value(),
        &OutputValue::Decimal128(0, 2)
    );
    assert_eq!(
        report.record_findings()[1].values()[0].value(),
        &OutputValue::Decimal128(120, 2)
    );
    // Representation equality is intentional: numerically equal
    // decimal values with different scales do not collapse.
    assert_ne!(
        OutputValue::Decimal128(120, 2),
        OutputValue::Decimal128(12, 1)
    );
}

#[test]
fn group_output_preserves_decimal_values_under_a_string_key() {
    let report = eval_decimal(&rule("Group", "Grouping_Variables: [GRP]\n", "", "[DOSE]"));
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    let groups = report.group_findings();
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].key()[0].value(), &OutputValue::Text("A".into()));
    assert_eq!(
        groups[0].contributors()[0].values()[0].value(),
        &OutputValue::Decimal128(0, 2)
    );
    assert_eq!(groups[1].key()[0].value(), &OutputValue::Text("B".into()));
    assert_eq!(
        groups[1].contributors()[0].values()[0].value(),
        &OutputValue::Decimal128(120, 2)
    );
}

#[test]
fn dataset_output_formats_decimal_without_losing_rows() {
    let report = eval_decimal(&rule("Dataset", "", "", "[DOSE]"));
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    let finding = report.dataset_finding().expect("dataset finding");
    assert_eq!(
        finding
            .failing_rows()
            .iter()
            .map(|row| row.global_row)
            .collect::<Vec<_>>(),
        [1, 2]
    );
    let output = finding
        .values()
        .iter()
        .find(|output| output.name() == "DOSE")
        .expect("DOSE output");
    assert_eq!(output.value(), "0, 1.2");
    assert_eq!(
        output
            .contributions()
            .iter()
            .map(|contribution| contribution.value())
            .collect::<Vec<_>>(),
        ["0", "1.2"]
    );
}

#[test]
fn dataset_scalar_output_preserves_decimal_max() {
    let report = eval_decimal(&rule(
        "Dataset",
        "",
        "Operations:\n  - id: $max_dose\n    operator: max\n    name: DOSE\n",
        "[$max_dose]",
    ));
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    let finding = report.dataset_finding().expect("dataset finding");
    let scalar = finding
        .scalar_values()
        .iter()
        .find(|output| output.name() == "$max_dose")
        .expect("scalar max output");
    assert_eq!(scalar.value(), &OutputValue::Decimal128(120, 2));
}

#[test]
fn record_projection_compares_and_outputs_decimal_max() {
    let yaml = rule(
        "Record",
        "",
        "Operations:
  - id: $max_dose
    operator: max
    name: DOSE
",
        "[DOSE, $max_dose]",
    )
    .replace(
        "operator: non_empty",
        "operator: not_equal_to
      value: $max_dose",
    );
    let report = eval_decimal(&yaml);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.record_findings().len(), 2);
    let values = report.record_findings()[1].values();
    assert_eq!(values[0].value(), &OutputValue::Decimal128(0, 2));
    assert_eq!(values[1].value(), &OutputValue::Decimal128(120, 2));
}
