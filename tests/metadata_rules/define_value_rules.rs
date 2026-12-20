//! `Value Check against Define XML Variable`: per-cell evaluation —
//! each raw column projects `(variable_name, variable_value,
//! row_number)` while typed operation results bind through the
//! generic DAG. The CORE-900001 shape pins suffix + presence + the
//! collected flag; resolution failures report `Incomplete` before the
//! loader runs.

use crate::common::*;
use arrow_array::{ArrayRef, BooleanArray, Int32Array, RecordBatch};
use arrow_schema::{DataType, Field, Schema};
use core_rs::{
    Budget, CheckOutcome, Column, DatasetEntry, DefineMetadata, ExecutionStatus, OutputValue, Plan,
    ReferenceData, Rule, RuleOperation, StringOperand, evaluate_rule_on_submission_with_references,
};
use std::collections::HashMap;
use std::sync::Arc;

/// A `load_table` closure for rules that must never read a table.
fn never(_: &str) -> Result<Option<Vec<RecordBatch>>, String> {
    panic!("the check must fail before any table read")
}

fn loader(
    batches: Vec<RecordBatch>,
) -> impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, String> {
    let mut batches = Some(batches);
    move |_| Ok(batches.take())
}

fn rule_yaml(outcome: &str, check: &str, operations: &str) -> String {
    format!(
        "Core:\n  Id: DEFTEST\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Value Check against Define XML Variable\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         {outcome}\
         {operations}\
         Check:\n{check}"
    )
}

/// A small 2.1 define: `AE` carries `AEDUR` (Derived — `is_collected`
/// false), `AESEQ` (Collected), and `AENUL` (no `Origin` — null
/// attributes).
const DEFINE_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S1">
    <MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
      <ItemGroupDef OID="IG.AE" Name="AE">
        <ItemRef ItemOID="IT.AE.AEDUR"/>
        <ItemRef ItemOID="IT.AE.AESEQ"/>
        <ItemRef ItemOID="IT.AE.AENUL"/>
      </ItemGroupDef>
      <ItemDef OID="IT.AE.AEDUR" Name="AEDUR">
        <def:Origin Type="Derived"/>
      </ItemDef>
      <ItemDef OID="IT.AE.AESEQ" Name="AESEQ">
        <def:Origin Type="Collected"/>
      </ItemDef>
      <ItemDef OID="IT.AE.AENUL" Name="AENUL"/>
    </MetaDataVersion>
  </Study>
</ODM>
"#;

fn define() -> Arc<DefineMetadata> {
    Arc::new(
        DefineMetadata::from_xml(DEFINE_XML, None, None, &Budget::default())
            .expect("the fixture parses"),
    )
}

fn references() -> ReferenceData {
    ReferenceData::new().with_define(define())
}

/// A schema with `names` fields and `name: AE` schema metadata.
fn ae_schema(names: &[&str]) -> Arc<Schema> {
    let mut metadata = HashMap::new();
    metadata.insert("name".to_string(), "AE".to_string());
    Arc::new(
        Schema::new(
            names
                .iter()
                .map(|name| Field::new(*name, DataType::Utf8, true))
                .collect::<Vec<_>>(),
        )
        .with_metadata(metadata),
    )
}

/// The CORE-900001 shape: a DUR-suffixed, non-empty value declared
/// non-collected violates the rule — findings fire on
/// `all(suffix, non_empty, flag == "False")`.
const CORE_2001_CHECK: &str = "  all:\n    - name: variable_name\n      operator: suffix_equal_to\n      suffix: 3\n      value: DUR\n      value_is_literal: true\n    - name: variable_value\n      operator: non_empty\n    - name: $dur_collected\n      operator: equal_to\n      value: 'False'\n      value_is_literal: true\n";

const COLLECTED_OP: &str = "Operations:\n  - id: $dur_collected\n    operator: define_variable_metadata\n    name: AEDUR\n    attribute_name: define_variable_is_collected\n";

const OUTCOME: &str = "Outcome:\n  Message: not collected\n  Output Variables: [variable_name, variable_value, row_number]\n";

fn cell_entry(schema: &Schema) -> DatasetEntry<'_> {
    DatasetEntry::new("ae.xpt").with_schema(schema)
}

/// A Derived Define variable flags `False` — a non-empty `AEDUR`
/// cell fails the check and reports the scanned variable.
#[test]
fn derived_variable_fails_on_false_flag() {
    let yaml = rule_yaml(OUTCOME, CORE_2001_CHECK, COLLECTED_OP);
    let schema = ae_schema(&["STUDYID", "AEDUR"]);
    let batches = vec![batch(
        schema.clone(),
        vec![
            ("STUDYID", utf8(&[Some("1"), Some("1"), Some("1")])),
            ("AEDUR", utf8(&[Some("P8"), None, Some("P12")])),
        ],
    )];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[cell_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "ae.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    // Rows 1 and 3 hold non-empty values; the null cell passes.
    assert_eq!(findings.len(), 2);
    assert_eq!(findings[0].variable_name(), Some("AEDUR"));
    assert_eq!(findings[0].origin().global_row, 0);
    assert_eq!(findings[1].origin().global_row, 2);
    let values = findings[0].values();
    assert_eq!(values[0].value(), &OutputValue::Text("AEDUR".to_string()));
    assert_eq!(values[1].value(), &OutputValue::Text("P8".to_string()));
    assert_eq!(values[2].value(), &OutputValue::Int64(1));
    assert_eq!(findings[1].values()[2].value(), &OutputValue::Int64(3));
}

/// `variable_value` keeps each raw field's dtype, but the adopted
/// output types are validated per finding: an `Int32` column the
/// check never flags no longer rejects the whole rule — the failing
/// `AEDUR` cells report exactly as before.
#[test]
fn unrelated_unsupported_dtype_column_keeps_findings() {
    let yaml = rule_yaml(OUTCOME, CORE_2001_CHECK, COLLECTED_OP);
    let mut metadata = HashMap::new();
    metadata.insert("name".to_string(), "AE".to_string());
    let schema = Arc::new(
        Schema::new(vec![
            Field::new("AEDUR", DataType::Utf8, true),
            Field::new("AESEQ", DataType::Int32, true),
        ])
        .with_metadata(metadata),
    );
    let batches = vec![batch(
        schema.clone(),
        vec![
            ("AEDUR", utf8(&[Some("P8"), None, Some("P12")])),
            (
                "AESEQ",
                Arc::new(Int32Array::from(vec![Some(1), None, Some(3)])) as ArrayRef,
            ),
        ],
    )];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[cell_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "ae.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 2);
    assert_eq!(findings[0].variable_name(), Some("AEDUR"));
    assert_eq!(findings[1].variable_name(), Some("AEDUR"));
    assert_eq!(
        findings[0].values()[1].value(),
        &OutputValue::Text("P8".to_string())
    );
}

/// A `Boolean` is not an adopted `variable_value` output type — the
/// failing cell reports `Incomplete` at the finding rather than a
/// projected value.
#[test]
fn unsupported_variable_value_dtype_is_incomplete_on_a_finding() {
    let yaml = rule_yaml(OUTCOME, CORE_2001_CHECK, COLLECTED_OP);
    let mut metadata = HashMap::new();
    metadata.insert("name".to_string(), "AE".to_string());
    let schema = Arc::new(
        Schema::new(vec![Field::new("AEDUR", DataType::Boolean, true)]).with_metadata(metadata),
    );
    let batches = vec![batch(
        schema.clone(),
        vec![(
            "AEDUR",
            Arc::new(BooleanArray::from(vec![Some(true)])) as ArrayRef,
        )],
    )];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[cell_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "ae.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert!(report.record_findings().is_empty());
}

/// A Collected Define variable flags `True` — the check passes and
/// no finding is produced.
#[test]
fn collected_variable_passes() {
    let check = CORE_2001_CHECK
        .replace("AEDUR", "AESEQ")
        .replace("value: DUR", "value: SEQ");
    let operations = COLLECTED_OP.replace("name: AEDUR", "name: AESEQ");
    let yaml = rule_yaml(OUTCOME, &check, &operations);
    let schema = ae_schema(&["AESEQ"]);
    let batches = vec![batch(
        schema.clone(),
        vec![("AESEQ", utf8(&[Some("1"), Some("2")]))],
    )];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[cell_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "ae.xpt");
    assert!(report.record_findings().is_empty());
    assert_ne!(report.outcome(), Some(CheckOutcome::Fail));
}

/// A variable with no `Origin` yields a null flag — the comparison
/// cannot confirm `False`, so the cell passes; empty and null raw
/// values fail `non_empty` inside the negated conjunction, so they
/// pass too.
#[test]
fn null_attribute_and_empty_values_pass() {
    let check = CORE_2001_CHECK
        .replace("AEDUR", "AENUL")
        .replace("value: DUR", "value: NUL");
    let operations = COLLECTED_OP.replace("name: AEDUR", "name: AENUL");
    let yaml = rule_yaml(OUTCOME, &check, &operations);
    let schema = ae_schema(&["AENUL"]);
    let batches = vec![batch(
        schema.clone(),
        vec![("AENUL", utf8(&[Some("x"), Some(""), None]))],
    )];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[cell_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "ae.xpt");
    assert!(report.record_findings().is_empty());
    assert_ne!(report.outcome(), Some(CheckOutcome::Fail));
}

/// The Define variable stays declared even when the submitted table
/// carries no matching column — no cell, no finding.
#[test]
fn absent_input_passes_with_define_variable_present() {
    let yaml = rule_yaml(OUTCOME, CORE_2001_CHECK, COLLECTED_OP);
    let schema = ae_schema(&["STUDYID", "AESEQ"]);
    let batches = vec![batch(
        schema.clone(),
        vec![
            ("STUDYID", utf8(&[Some("1")])),
            ("AESEQ", utf8(&[Some("4")])),
        ],
    )];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[cell_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "ae.xpt");
    assert!(report.record_findings().is_empty());
}

/// An operation naming a variable absent from the resolved
/// `ItemGroupDef` reports `Incomplete` before any loader call.
#[test]
fn missing_define_variable_is_incomplete_before_load() {
    let operations = COLLECTED_OP.replace("name: AEDUR", "name: NOSUCH");
    let yaml = rule_yaml(OUTCOME, CORE_2001_CHECK, &operations);
    let schema = ae_schema(&["AEDUR"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[cell_entry(&schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .expect("the loader never runs");
    let report = select(report, "ae.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().unwrap().code,
        "define_variable_not_found"
    );
}

/// A missing `ReferenceData` reports `Incomplete` `missing_define`
/// before the loader runs.
#[test]
fn missing_references_is_incomplete() {
    let yaml = rule_yaml(OUTCOME, CORE_2001_CHECK, COLLECTED_OP);
    let schema = ae_schema(&["AEDUR"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[cell_entry(&schema)],
        &ReferenceData::new(),
        &Budget::default(),
        never,
    )
    .expect("the loader never runs");
    let report = select(report, "ae.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "missing_define");
}

/// An undefined `$id` and an integer operation consumed where the
/// `"True"`/`"False"` flag text is compared both reject the
/// definition before any load — the type mismatch is
/// `invalid_definition`, never a runtime `Unsupported`.
#[test]
fn bad_operation_references_fail_definition() {
    let schema = ae_schema(&["AEDUR"]);

    // Undefined `$id`: the leaf name path reports it.
    let yaml = rule_yaml(OUTCOME, CORE_2001_CHECK, COLLECTED_OP)
        .replace("- name: $dur_collected", "- name: $other");
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[cell_entry(&schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .expect("no loader runs");
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(report.reports().is_empty());
    let diagnostic = report.diagnostic().expect("a rejected definition");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Check.all[2].name"));
    assert!(
        diagnostic.message.contains("$other"),
        "the message names the undefined id: {}",
        diagnostic.message
    );

    // A `record_count` id bound at the Boolean equality position:
    // the integer result cannot compare equal to the `"False"` text
    // literal — a static type mismatch on the comparison leaf.
    let operations = COLLECTED_OP.replace(
        "operator: define_variable_metadata\n    name: AEDUR\n    attribute_name: define_variable_is_collected",
        "operator: record_count\n    name: AEDUR",
    );
    let yaml = rule_yaml(OUTCOME, CORE_2001_CHECK, &operations);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[cell_entry(&schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .expect("no loader runs");
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(report.reports().is_empty());
    let diagnostic = report.diagnostic().expect("a rejected definition");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Check.all[2]"));
    assert!(
        diagnostic.message.contains("type-fit") || diagnostic.message.contains("type"),
        "the message explains the type mismatch: {}",
        diagnostic.message
    );
}

/// Boolean scalar composition is producer-independent: an inventory
/// `variable_exists` result feeds the same equality position as a
/// Define metadata flag, with both the native Boolean literal and the
/// exact legacy BooleanText spelling.
#[test]
fn variable_exists_boolean_composes_without_a_define_producer() {
    let operations = "Operations:\n  - id: $x\n    operator: variable_exists\n    name: X\n";
    for (value, literal_marker) in [("true", ""), ("'True'", "\n      value_is_literal: true")] {
        let check = format!(
            "  all:\n    - name: $x\n      operator: equal_to\n      value: {value}{literal_marker}\n"
        );
        let yaml = rule_yaml(OUTCOME, &check, operations);

        // `X` is present, so the true comparison is the violation.
        let schema = ae_schema(&["X"]);
        let batches = vec![batch(schema.clone(), vec![("X", utf8(&[Some("x")]))])];
        let report = evaluate_rule_on_submission_with_references(
            &yaml,
            &[cell_entry(&schema)],
            &references(),
            &Budget::default(),
            loader(batches),
        )
        .expect("the loader does not fail");
        let report = select(report, "ae.xpt");
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "diagnostic: {:?}",
            report.diagnostic()
        );
        assert_eq!(report.record_findings().len(), 1, "value {value}");
        assert_eq!(report.record_findings()[0].variable_name(), Some("X"));

        // `X` is absent, so the same true comparison never confirms.
        let schema = ae_schema(&["AEDUR"]);
        let batches = vec![batch(schema.clone(), vec![("AEDUR", utf8(&[Some("x")]))])];
        let report = evaluate_rule_on_submission_with_references(
            &yaml,
            &[cell_entry(&schema)],
            &references(),
            &Budget::default(),
            loader(batches),
        )
        .expect("the loader does not fail");
        let report = select(report, "ae.xpt");
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "diagnostic: {:?}",
            report.diagnostic()
        );
        assert!(
            report.record_findings().is_empty(),
            "absent Boolean false must not equal true for value {value}"
        );
    }
}

/// BooleanText coercion is exact and case-sensitive: lowercase text
/// remains a text literal and is a static type mismatch against the
/// Boolean scalar operation.
#[test]
fn nonexact_boolean_text_remains_a_definition_type_error() {
    let operations = "Operations:\n  - id: $x\n    operator: variable_exists\n    name: X\n";
    let yaml = rule_yaml(
        OUTCOME,
        "  all:\n    - name: $x\n      operator: equal_to\n      value: 'true'\n      value_is_literal: true\n",
        operations,
    );
    let schema = ae_schema(&["X"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[cell_entry(&schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .expect("no loader runs");
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(report.reports().is_empty());
    let diagnostic = report.diagnostic().expect("a rejected definition");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert!(
        diagnostic.message.contains("type-fit"),
        "unexpected diagnostic: {}",
        diagnostic.message
    );
}

/// A symbolic string operand is still outside this fixed cell check
/// vocabulary even when it statically is a text scalar: operation
/// results compose here only through the Boolean equality position.
#[test]
fn symbolic_string_operands_remain_outside_the_cell_check_shape() {
    let operations = "Operations:\n  - id: $vn\n    operator: define_variable_metadata\n    name: AEDUR\n    attribute_name: define_variable_name\n";
    let yaml = rule_yaml(
        OUTCOME,
        "  all:\n    - name: variable_name\n      operator: equal_to_case_insensitive\n      value: $vn\n",
        operations,
    );
    let schema = ae_schema(&["AEDUR"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[cell_entry(&schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .expect("no loader runs");
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    assert!(report.reports().is_empty());
    let diagnostic = report.diagnostic().expect("a shape diagnostic");
    assert_eq!(diagnostic.code, "unsupported_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Check"));
}

/// An operation whose source column is absent is indeterminate, not
/// a numeric zero or an invalid output: when the check does not
/// consume it, the scan still runs and the output carries the shared
/// absence sentinel.
#[test]
fn indeterminate_operation_output_uses_the_absence_sentinel() {
    let operations =
        "Operations:\n  - id: $missing_count\n    operator: record_count\n    name: MISSING\n";
    let outcome = "Outcome:\n  Message: absent\n  Output Variables: [$missing_count]\n";
    let check = "  all:\n    - name: variable_value\n      operator: non_empty\n";
    let yaml = rule_yaml(outcome, check, operations);
    let schema = ae_schema(&["AEDUR"]);
    let batches = vec![batch(schema.clone(), vec![("AEDUR", utf8(&[Some("x")]))])];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[cell_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "ae.xpt");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(
        findings[0].values()[0].value(),
        &OutputValue::Text("Not in dataset".to_string())
    );
}

/// A Define-XML document with a second origin-less variable, used to
/// exercise null/null operation equality without aliasing one `$id`
/// to both sides.
fn two_null_define_references() -> ReferenceData {
    let xml = DEFINE_XML
        .replace(
            "        <ItemRef ItemOID=\"IT.AE.AENUL\"/>",
            "        <ItemRef ItemOID=\"IT.AE.AENUL\"/>\n        <ItemRef ItemOID=\"IT.AE.OTHERNUL\"/>",
        )
        .replace(
            "      <ItemDef OID=\"IT.AE.AENUL\" Name=\"AENUL\"/>",
            "      <ItemDef OID=\"IT.AE.AENUL\" Name=\"AENUL\"/>\n      <ItemDef OID=\"IT.AE.OTHERNUL\" Name=\"OTHERNUL\"/>",
        );
    ReferenceData::new().with_define(Arc::new(
        DefineMetadata::from_xml(&xml, None, None, &Budget::default()).expect("the fixture parses"),
    ))
}

/// Operation-operation Boolean equality and inequality compose in
/// the cell rowspace and keep the typed-null absence contract: null
/// never confirms equality, exactly one absent side confirms
/// inequality, and null/null confirms neither.
#[test]
fn boolean_operation_operation_equality_uses_null_absence_semantics() {
    let operations = "Operations:\n  - id: $null_flag\n    operator: define_variable_metadata\n    name: AENUL\n    attribute_name: define_variable_is_collected\n  - id: $false_flag\n    operator: define_variable_metadata\n    name: AEDUR\n    attribute_name: define_variable_is_collected\n  - id: $other_null\n    operator: define_variable_metadata\n    name: OTHERNUL\n    attribute_name: define_variable_is_collected\n";
    let schema = ae_schema(&["AEDUR"]);
    let batches = vec![batch(schema.clone(), vec![("AEDUR", utf8(&[Some("x")]))])];
    for (left, operator, right, fails) in [
        ("$null_flag", "equal_to", "$false_flag", false),
        ("$null_flag", "not_equal_to", "$false_flag", true),
        ("$null_flag", "equal_to", "$other_null", false),
        ("$null_flag", "not_equal_to", "$other_null", false),
    ] {
        let check = format!(
            "  all:\n    - name: {left}\n      operator: {operator}\n      value: {right}\n"
        );
        let yaml = rule_yaml(OUTCOME, &check, operations);
        let report = evaluate_rule_on_submission_with_references(
            &yaml,
            &[cell_entry(&schema)],
            &two_null_define_references(),
            &Budget::default(),
            loader(batches.clone()),
        )
        .expect("the loader does not fail");
        let report = select(report, "ae.xpt");
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "diagnostic: {:?}",
            report.diagnostic()
        );
        assert_eq!(
            !report.record_findings().is_empty(),
            fails,
            "{left} {operator} {right}"
        );
    }
}

/// `$id` outputs read typed operation results while bare
/// `define_variable_*` outputs still describe the scanned field. The
/// operation target is Collected (`true`), the scanned `AEDUR` field
/// is Derived (`false`), an origin-less operation result is typed
/// null, and a non-Define scalar producer reports its integer count.
#[test]
fn operation_outputs_are_typed_and_distinct_from_scanned_field_outputs() {
    let operations = "Operations:\n  - id: $seq_collected\n    operator: define_variable_metadata\n    name: AESEQ\n    attribute_name: define_variable_is_collected\n  - id: $null_collected\n    operator: define_variable_metadata\n    name: AENUL\n    attribute_name: define_variable_is_collected\n  - id: $rows\n    operator: record_count\n";
    let outcome = "Outcome:\n  Message: outputs\n  Output Variables: [variable_name, define_variable_is_collected, $seq_collected, $null_collected, $rows]\n";
    let check = "  all:\n    - name: variable_value\n      operator: non_empty\n    - name: $seq_collected\n      operator: equal_to\n      value: true\n";
    let yaml = rule_yaml(outcome, check, operations);
    let schema = ae_schema(&["AEDUR"]);
    let batches = vec![batch(
        schema.clone(),
        vec![("AEDUR", utf8(&[Some("x"), None]))],
    )];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[cell_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "ae.xpt");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    let values: Vec<&OutputValue> = findings[0]
        .values()
        .iter()
        .map(|value| value.value())
        .collect();
    assert_eq!(
        values,
        [
            &OutputValue::Text("AEDUR".to_string()),
            &OutputValue::Boolean(false),
            &OutputValue::Boolean(true),
            &OutputValue::Null,
            &OutputValue::Int64(2),
        ]
    );
}

/// A whole-table text-list operation output projects beside cell
/// findings as one shared typed list, like the other fixed metadata
/// rowspaces.
#[test]
fn text_list_operation_output_is_shared_across_cell_findings() {
    let operations = "Operations:\n  - id: $names\n    operator: dataset_names\n";
    let outcome = "Outcome:\n  Message: names\n  Output Variables: [$names]\n";
    let check = "  all:\n    - name: variable_value\n      operator: non_empty\n";
    let yaml = rule_yaml(outcome, check, operations);
    let schema = ae_schema(&["AEDUR"]);
    let batches = vec![batch(
        schema.clone(),
        vec![("AEDUR", utf8(&[Some("x"), Some("y")]))],
    )];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[cell_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "ae.xpt");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    let findings = report.record_findings();
    assert_eq!(findings.len(), 2);
    let mut lists = findings.iter().map(|finding| {
        let OutputValue::StringList(list) = finding.values()[0].value() else {
            panic!("expected a string-list output");
        };
        Arc::clone(list)
    });
    let first = lists.next().expect("the first finding");
    let second = lists.next().expect("the second finding");
    assert!(Arc::ptr_eq(&first, &second));
    assert_eq!(first.values(), ["AE"]);
}

/// An ungrouped numeric distinct result projects in its source numeric
/// type even from the fixed cell rowspace.
#[test]
fn numeric_distinct_operation_output_projects_typed_members() {
    let operations = "Operations:\n  - id: $ints\n    operator: distinct\n    name: AESEQ\n";
    let outcome = "Outcome:\n  Message: numeric\n  Output Variables: [$ints]\n";
    let check = "  all:\n    - name: variable_value\n      operator: non_empty\n";
    let yaml = rule_yaml(outcome, check, operations);
    let mut metadata = HashMap::new();
    metadata.insert("name".to_string(), "AE".to_string());
    let schema = Arc::new(
        Schema::new(vec![
            Field::new("AEDUR", DataType::Utf8, true),
            Field::new("AESEQ", DataType::Int64, true),
        ])
        .with_metadata(metadata),
    );
    let batches = vec![batch(
        schema.clone(),
        vec![("AEDUR", utf8(&[Some("x")])), ("AESEQ", int64(&[Some(1)]))],
    )];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[cell_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "ae.xpt");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    let findings = report.record_findings();
    assert_eq!(findings.len(), 2);
    for finding in findings {
        assert_eq!(
            finding.values()[0].value(),
            &core_rs::OutputValue::Int64List(vec![1])
        );
    }
}

/// Grouped and row-aligned results have no key/row alignment in the
/// fixed `(variable_name, variable_value, row_number)` cell rowspace,
/// independent of the producer or whether the check consumes them.
#[test]
fn grouped_and_row_aligned_operations_are_unsupported_by_grain() {
    let check = "  all:\n    - name: variable_value\n      operator: non_empty\n";
    for operations in [
        "Operations:\n  - id: $by_variable\n    operator: record_count\n    group: [AEDUR]\n",
        "Operations:\n  - id: $length\n    operator: max_variable_value_length\n    name: variable_name\n",
    ] {
        let yaml = rule_yaml(OUTCOME, check, operations);
        let schema = ae_schema(&["AEDUR"]);
        let batches = vec![batch(schema.clone(), vec![("AEDUR", utf8(&[Some("x")]))])];
        let report = evaluate_rule_on_submission_with_references(
            &yaml,
            &[cell_entry(&schema)],
            &references(),
            &Budget::default(),
            loader(batches),
        )
        .expect("the loader does not fail");
        assert_eq!(report.status(), ExecutionStatus::Unsupported);
        assert!(report.reports().is_empty());
        let diagnostic = report.diagnostic().expect("a grain diagnostic");
        assert_eq!(diagnostic.code, "unsupported_definition");
        assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));
        assert!(
            diagnostic.message.contains("aligned"),
            "unexpected diagnostic: {}",
            diagnostic.message
        );
    }
}

/// A dangling `CodeListRef` read by a `define_variable_metadata`
/// operation remains a distinct pre-load `missing_reference` at the
/// operation path, separate from an absent variable.
#[test]
fn dangling_define_codelist_is_missing_reference_before_load() {
    let xml = DEFINE_XML.replace(
        "<def:Origin Type=\"Derived\"/>",
        "<def:Origin Type=\"Derived\"/>\n        <CodeListRef CodeListOID=\"CL.MISSING\"/>",
    );
    let references = ReferenceData::new().with_define(Arc::new(
        DefineMetadata::from_xml(&xml, None, None, &Budget::default()).expect("the fixture parses"),
    ));
    let operations = "Operations:\n  - id: $ccode\n    operator: define_variable_metadata\n    name: AEDUR\n    attribute_name: define_variable_ccode\n";
    let check = "  all:\n    - name: variable_value\n      operator: non_empty\n";
    let yaml = rule_yaml(OUTCOME, check, operations);
    let schema = ae_schema(&["AEDUR"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[cell_entry(&schema)],
        &references,
        &Budget::default(),
        never,
    )
    .expect("no loader runs");
    let report = select(report, "ae.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_reference");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));
}

/// Findings order by (row, schema field index) within one original
/// batch — two DUR-suffixed fields failing the same row come back
/// in schema order, and empty batches count toward the ordinal.
#[test]
fn ordering_across_fields_and_batches() {
    let yaml = rule_yaml(
        "Outcome:\n  Message: not collected\n  Output Variables: [variable_name, row_number]\n",
        CORE_2001_CHECK,
        COLLECTED_OP,
    );
    let schema = ae_schema(&["XDUR", "STUDYID", "AEDUR"]);
    let batches = vec![
        // A leading empty batch — ordinal 0, no rows.
        RecordBatch::new_empty(schema.clone()),
        batch(
            schema.clone(),
            vec![
                ("XDUR", utf8(&[Some("x"), Some("y"), Some("w")])),
                ("STUDYID", utf8(&[Some("1"), Some("1"), Some("1")])),
                ("AEDUR", utf8(&[Some("P1"), Some("P2"), Some("P9")])),
            ],
        ),
        RecordBatch::new_empty(schema.clone()),
        batch(
            schema.clone(),
            vec![
                ("XDUR", utf8(&[Some("z")])),
                ("STUDYID", utf8(&[Some("1")])),
                ("AEDUR", utf8(&[Some("P3")])),
            ],
        ),
    ];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[cell_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "ae.xpt");
    let findings = report.record_findings();
    // Batch 1: rows 0–2 fail on both XDUR (index 0) and AEDUR
    // (index 2) — a 2×3 transposition — restored to (row, field)
    // order; batch 3 adds row 3.
    assert_eq!(findings.len(), 8);
    let pairs: Vec<(usize, Option<&str>)> = findings
        .iter()
        .map(|finding| (finding.origin().global_row, finding.variable_name()))
        .collect();
    assert_eq!(
        pairs,
        vec![
            (0, Some("XDUR")),
            (0, Some("AEDUR")),
            (1, Some("XDUR")),
            (1, Some("AEDUR")),
            (2, Some("XDUR")),
            (2, Some("AEDUR")),
            (3, Some("XDUR")),
            (3, Some("AEDUR")),
        ]
    );
    assert_eq!(findings[0].origin().batch_ordinal, 1);
    assert_eq!(findings[0].origin().row_in_batch, 0);
    assert_eq!(findings[6].origin().batch_ordinal, 3);
    assert_eq!(findings[6].origin().row_in_batch, 0);
    assert_eq!(findings[6].values()[1].value(), &OutputValue::Int64(4));
}

/// An explicit schema pledge that disagrees with the loaded table's
/// field list reports `Error`.
#[test]
fn explicit_schema_mismatch_is_error() {
    let yaml = rule_yaml(OUTCOME, CORE_2001_CHECK, COLLECTED_OP);
    // The pledge declares STUDYID where the table carries AEDUR.
    let pledged = ae_schema(&["STUDYID"]);
    let table_schema = ae_schema(&["AEDUR"]);
    let batches = vec![batch(table_schema, vec![("AEDUR", utf8(&[Some("P1")]))])];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("ae.xpt").with_schema(&pledged)],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "ae.xpt");
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(report.diagnostic().unwrap().code, "metadata_mismatch");
}

/// The code-built equivalent: `Rule::value_against_define_variable`
/// plus `RuleOperation::define_variable_metadata` produce the same
/// findings as the YAML shape.
#[test]
fn code_built_equivalent() {
    let check = Plan::all([
        Plan::suffix_equal_to("variable_name", 3, StringOperand::Literal("DUR".into()))
            .expect("the suffix shape is valid"),
        Plan::non_empty("variable_value"),
        Plan::equal_to(
            Column::Name("$dur_collected".to_string()),
            scalar_utf8(Some("False")),
        ),
    ]);
    let rule = Rule::value_against_define_variable(check, "not collected")
        .with_operations(vec![RuleOperation::define_variable_metadata(
            "$dur_collected",
            "AEDUR",
            "define_variable_is_collected",
        )])
        .with_output_variables(vec!["variable_name".to_string()]);
    let schema = ae_schema(&["AEDUR"]);
    let batches = vec![batch(schema.clone(), vec![("AEDUR", utf8(&[Some("P8")]))])];
    let report = rule
        .evaluate_on_submission_with_references(
            &[cell_entry(&schema)],
            &references(),
            &Budget::default(),
            loader(batches),
        )
        .expect("the loader does not fail");
    let report = select(report, "ae.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].variable_name(), Some("AEDUR"));
}

/// The direct lookup API: text, boolean, typed null, and the
/// distinct failure kinds.
#[test]
fn direct_lookup_api() {
    let define = define();
    let name = core_rs::define_variable_metadata(&define, "ae", "AEDUR", "define_variable_name")
        .expect("the variable resolves");
    assert_eq!(name, OutputValue::Text("AEDUR".to_string()));
    let collected =
        core_rs::define_variable_metadata(&define, "AE", "AESEQ", "define_variable_is_collected")
            .expect("the variable resolves");
    assert_eq!(collected, OutputValue::Boolean(true));
    let origin =
        core_rs::define_variable_metadata(&define, "AE", "AENUL", "define_variable_origin_type")
            .expect("the variable resolves");
    assert_eq!(origin, OutputValue::Null);
    assert_eq!(
        core_rs::define_variable_metadata(&define, "AE", "NOSUCH", "define_variable_name"),
        Err(core_rs::DefineLookupError::VariableNotFound)
    );
    assert_eq!(
        core_rs::define_variable_metadata(&define, "NOSUCH", "AEDUR", "define_variable_name"),
        Err(core_rs::DefineLookupError::DatasetNotFound)
    );
    assert_eq!(
        core_rs::define_variable_metadata(&define, "AE", "AEDUR", "define_variable_bogus"),
        Err(core_rs::DefineLookupError::UnknownAttribute(
            "define_variable_bogus".to_string()
        ))
    );
}

/// A tiny working budget fails during projection and leaves no
/// partial findings.
#[test]
fn budget_failure_leaves_no_partials() {
    let yaml = rule_yaml(OUTCOME, CORE_2001_CHECK, COLLECTED_OP);
    let schema = ae_schema(&["AEDUR"]);
    let batches = vec![batch(
        schema.clone(),
        vec![("AEDUR", utf8(&[Some("P8"), Some("P12")]))],
    )];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[cell_entry(&schema)],
        &references(),
        &Budget::new(Some(1), None),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "ae.xpt");
    assert_ne!(report.status(), ExecutionStatus::Succeeded);
    assert!(report.record_findings().is_empty());
}

/// A pass-only run allocates no result bytes — the shared variable
/// name reserves only on the first failing cell.
#[test]
fn pass_only_needs_no_result_budget() {
    let check = CORE_2001_CHECK.replace("value: DUR", "value: SEQ");
    let operations = COLLECTED_OP.replace("name: AEDUR", "name: AESEQ");
    let yaml = rule_yaml(OUTCOME, &check, &operations);
    let schema = ae_schema(&["AESEQ"]);
    let batches = vec![batch(
        schema.clone(),
        vec![("AESEQ", utf8(&[Some("1"), Some("2")]))],
    )];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[cell_entry(&schema)],
        &references(),
        &Budget::new(None, Some(0)),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "ae.xpt");
    assert!(report.record_findings().is_empty());
    assert_ne!(report.outcome(), Some(CheckOutcome::Fail));
}

/// `exists(variable_value)` is a projection-schema existence check,
/// not a cell-content test: every projected cell row carries the
/// leaf, so null and empty cells violate exactly like populated
/// ones — the direct contrast with `non_empty`, which the same rows
/// pass. On a zero-row table the schema-level existence still
/// evaluates once — a `Fail` outcome without row findings, never a
/// virtual row.
#[test]
fn exists_variable_value_is_schema_existence() {
    let schema = ae_schema(&["AEDUR"]);
    let rows = vec![batch(
        schema.clone(),
        vec![("AEDUR", utf8(&[Some("x"), None, Some("")]))],
    )];
    let exists_check = "  all:\n    - name: variable_value\n      operator: exists\n";
    let yaml = rule_yaml(OUTCOME, exists_check, "");
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[cell_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(rows.clone()),
    )
    .expect("the loader does not fail");
    let report = select(report, "ae.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 3);
    assert_eq!(findings[0].origin().global_row, 0);
    assert_eq!(findings[1].origin().global_row, 1);
    assert_eq!(findings[2].origin().global_row, 2);
    for finding in findings {
        assert_eq!(finding.variable_name(), Some("AEDUR"));
    }
    assert_eq!(
        findings[0].values()[1].value(),
        &OutputValue::Text("x".to_string())
    );
    assert_eq!(findings[1].values()[1].value(), &OutputValue::Null);
    assert_eq!(
        findings[2].values()[1].value(),
        &OutputValue::Text("".to_string())
    );

    // The `non_empty` contrast: the null and empty cells pass — only
    // the populated row flags.
    let non_empty_check = "  all:\n    - name: variable_value\n      operator: non_empty\n";
    let yaml = rule_yaml(OUTCOME, non_empty_check, "");
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[cell_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(rows),
    )
    .expect("the loader does not fail");
    let report = select(report, "ae.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].origin().global_row, 0);

    // Zero-row input: the schema-level existence evaluates once, so
    // the outcome is `Fail` with no row findings — no virtual row.
    let zero = vec![RecordBatch::new_empty(schema.clone())];
    let yaml = rule_yaml(OUTCOME, exists_check, "");
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[cell_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(zero),
    )
    .expect("the loader does not fail");
    let report = select(report, "ae.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert!(report.record_findings().is_empty());
}

/// A column operand naming `variable_value` misses the adopted
/// operand shapes of the cell projection — the leaf is unsupported
/// before any load.
#[test]
fn cell_operand_column_is_unsupported() {
    let yaml = rule_yaml(
        OUTCOME,
        "  all:\n    - name: variable_name\n      operator: suffix_equal_to\n      suffix: 3\n      value: variable_value\n",
        COLLECTED_OP,
    );
    let schema = ae_schema(&["AEDUR"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[cell_entry(&schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .expect("no loader runs");
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    assert!(report.reports().is_empty());
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "unsupported_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Check"));
}

/// A loaded `itemGroupOID` declared only in a later batch's schema
/// metadata mismatches the resolved identity — `Error`.
#[test]
fn later_batch_attr_mismatch_is_error() {
    let yaml = rule_yaml(OUTCOME, CORE_2001_CHECK, COLLECTED_OP);
    // The pledge resolves by `itemGroupOID` — the name check does
    // not run.
    let mut metadata = HashMap::new();
    metadata.insert("itemGroupOID".to_string(), "IG.AE".to_string());
    let schema =
        Arc::new(Schema::new(ae_schema(&["AEDUR"]).fields().clone()).with_metadata(metadata));
    let mut wrong = HashMap::new();
    wrong.insert("name".to_string(), "AE".to_string());
    wrong.insert("itemGroupOID".to_string(), "IG.OTHER".to_string());
    let wrong_schema = Arc::new(Schema::new(schema.fields().clone()).with_metadata(wrong));
    let batches = vec![
        batch(schema.clone(), vec![("AEDUR", utf8(&[Some("P8")]))]),
        RecordBatch::new_empty(wrong_schema),
    ];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[cell_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "ae.xpt");
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(report.diagnostic().unwrap().code, "metadata_mismatch");
}
