//! `Dataset Metadata Check` and `Variable Metadata Check`: typed
//! projections of the submitted Arrow schema — `name`, `file_size`,
//! and field `label`s — evaluated like a table without touching the
//! batch loader, plus `record_count` feeding a scalar Dataset
//! Metadata Check (CORE-900003) and a `variable_label` length rule
//! (CORE-900001).

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::{DataType, Field, Schema};
use core_rs::{
    Budget, CheckOutcome, Column, DatasetEntry, ExecutionStatus, OutputValue, Plan, ReferenceData,
    Rule, Sensitivity, StringOperand, evaluate_rule_on_submission,
    evaluate_rule_on_submission_with_references,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

/// A `load_table` closure for rules that must never read a table.
fn never(_: &str) -> Result<Option<Vec<RecordBatch>>, String> {
    panic!("a metadata projection must not load a table")
}

fn rule_yaml(
    rule_type: &str,
    sensitivity: &str,
    operations: &str,
    outcome: &str,
    check: &str,
) -> String {
    format!(
        "Core:\n  Id: METATEST\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: {rule_type}\n\
         Sensitivity: {sensitivity}\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         {operations}\
         {outcome}\
         Check:\n{check}"
    )
}

/// One `VAR{i}` `Utf8` field per label; `None` leaves `label`
/// metadata absent, `Some("")` keeps it explicitly empty.
fn variable_schema(labels: &[Option<&str>]) -> Arc<Schema> {
    Arc::new(Schema::new(
        labels
            .iter()
            .enumerate()
            .map(|(index, label)| {
                let field = Field::new(format!("VAR{index}"), DataType::Utf8, true);
                match label {
                    Some(label) => field.with_metadata(HashMap::from([(
                        "label".to_string(),
                        (*label).to_string(),
                    )])),
                    None => field,
                }
            })
            .collect::<Vec<_>>(),
    ))
}

/// A one-field schema carrying `name`/`file_size` schema metadata.
fn dataset_schema(name: Option<&str>, file_size: Option<&str>) -> Arc<Schema> {
    let mut metadata = HashMap::new();
    if let Some(name) = name {
        metadata.insert("name".to_string(), name.to_string());
    }
    if let Some(size) = file_size {
        metadata.insert("file_size".to_string(), size.to_string());
    }
    Arc::new(Schema::new(vec![Field::new("COL", DataType::Utf8, true)]).with_metadata(metadata))
}

const LABEL_CHECK: &str =
    "  all:\n    - name: variable_label\n      operator: longer_than\n      value: 40\n";

const LABEL_YAML_OUTCOME: &str =
    "Outcome:\n  Message: label too long\n  Output Variables: [variable_name, variable_label]\n";

/// CORE-900001: labels of 40, 41, and 42 characters against a
/// `longer_than 40` rule — positions 2 and 3 fail with the verbatim
/// output values.
#[test]
fn label_length_boundary_reports_schema_positions() {
    let yaml = rule_yaml(
        "Variable Metadata Check",
        "Record",
        "",
        LABEL_YAML_OUTCOME,
        LABEL_CHECK,
    );
    let short = "l".repeat(40);
    let over = "l".repeat(41);
    let longest = "l".repeat(42);
    let schema = variable_schema(&[Some(&short), Some(&over), Some(&longest)]);
    let report = evaluate_rule_on_submission(
        &yaml,
        &[DatasetEntry::new("ae.xpt").with_schema(&schema)],
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "ae.xpt");

    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.variable_findings();
    assert_eq!(findings.len(), 2);
    let first = &findings[0];
    assert_eq!(first.dataset_id(), "ae.xpt");
    assert_eq!(first.message(), "label too long");
    assert_eq!(first.variable_name(), "VAR1");
    assert_eq!(first.variable_order_number(), 2);
    assert_eq!(first.values()[0].name(), "variable_name");
    assert_eq!(
        first.values()[0].value(),
        &OutputValue::Text("VAR1".to_string())
    );
    assert_eq!(first.values()[1].name(), "variable_label");
    assert_eq!(first.values()[1].value(), &OutputValue::Text(over));
    assert_eq!(findings[1].variable_name(), "VAR2");
    assert_eq!(findings[1].variable_order_number(), 3);
    assert_eq!(findings[1].values()[1].value(), &OutputValue::Text(longest));
}

/// An absent `label` reports `Null`; an explicitly empty one keeps
/// `Text("")` — the two never collapse.
#[test]
fn missing_label_is_null_and_empty_label_is_text() {
    let yaml = rule_yaml(
        "Variable Metadata Check",
        "Record",
        "",
        "Outcome:\n  Message: bad name\n  Output Variables: [variable_name, variable_label]\n",
        "  all:\n    - name: variable_name\n      operator: is_contained_by\n      value: [VAR1, VAR2]\n",
    );
    let schema = variable_schema(&[Some("first"), None, Some("")]);
    let report = evaluate_rule_on_submission(
        &yaml,
        &[DatasetEntry::new("ae.xpt").with_schema(&schema)],
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "ae.xpt");

    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.variable_findings();
    assert_eq!(findings.len(), 2);
    assert_eq!(findings[0].variable_name(), "VAR1");
    assert_eq!(findings[0].variable_order_number(), 2);
    assert_eq!(findings[0].values()[1].value(), &OutputValue::Null);
    assert_eq!(findings[1].variable_name(), "VAR2");
    assert_eq!(findings[1].variable_order_number(), 3);
    assert_eq!(
        findings[1].values()[1].value(),
        &OutputValue::Text(String::new())
    );
}

/// `Sensitivity: Dataset` packs every failing variable into one
/// dataset finding; `Sensitivity: Record` reports each separately.
#[test]
fn both_sensitivities_and_built_yaml_agree() {
    let check =
        "  all:\n    - name: variable_label\n      operator: longer_than\n      value: 40\n";
    let over = "l".repeat(41);
    let longest = "l".repeat(42);
    let schema = variable_schema(&[Some(&over), Some(&longest)]);
    for sensitivity in ["Record", "Dataset"] {
        let yaml = rule_yaml(
            "Variable Metadata Check",
            sensitivity,
            "",
            LABEL_YAML_OUTCOME,
            check,
        );
        let report = evaluate_rule_on_submission(
            &yaml,
            &[DatasetEntry::new("ae.xpt").with_schema(&schema)],
            &Budget::default(),
            never,
        )
        .unwrap();
        let report = select(report, "ae.xpt");
        assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
        let (names, orders): (Vec<_>, Vec<_>) = match sensitivity {
            "Record" => report
                .variable_findings()
                .iter()
                .map(|finding| (finding.variable_name(), finding.variable_order_number()))
                .collect(),
            _ => report
                .dataset_finding()
                .expect("a Dataset finding carries the variables")
                .variable_findings()
                .iter()
                .map(|finding| (finding.variable_name(), finding.variable_order_number()))
                .collect(),
        };
        assert_eq!(names, ["VAR0", "VAR1"]);
        assert_eq!(orders, [1, 2]);
    }

    // The code-built rule produces the same variables and values.
    let rule = Rule::variable_metadata(
        Plan::all([Plan::longer_than("variable_label", 40).unwrap()]),
        "label too long",
        Sensitivity::Record,
    )
    .with_output_variables(vec![
        "variable_name".to_string(),
        "variable_label".to_string(),
    ]);
    let report = rule
        .evaluate_on_submission(
            &[DatasetEntry::new("ae.xpt").with_schema(&schema)],
            &Budget::default(),
            never,
        )
        .unwrap();
    let report = select(report, "ae.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.variable_findings();
    assert_eq!(findings.len(), 2);
    assert_eq!(findings[0].variable_name(), "VAR0");
    assert_eq!(findings[0].variable_order_number(), 1);
    assert_eq!(findings[0].values()[1].value(), &OutputValue::Text(over));
}

/// A schema-only entry evaluates with a loader that panics; a
/// fieldless schema reports `Skip`/`empty_input` and a missing
/// schema reports `Incomplete`/`missing_schema`.
#[test]
fn schema_only_entry_never_loads_and_missing_schema_is_incomplete() {
    let yaml = rule_yaml(
        "Variable Metadata Check",
        "Record",
        "",
        "Outcome:\n  Message: label too long\n",
        LABEL_CHECK,
    );
    // `never` panics if the loader runs — the whole projection comes
    // from the entry's borrowed schema.
    let empty = variable_schema(&[]);
    let report = evaluate_rule_on_submission(
        &yaml,
        &[DatasetEntry::new("ae.xpt").with_schema(&empty)],
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "ae.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(report.diagnostic().map(|d| d.code), Some("empty_input"));

    let report = evaluate_rule_on_submission(
        &yaml,
        &[DatasetEntry::new("ae.xpt")],
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "ae.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().map(|d| d.code), Some("missing_schema"));
}

/// `dataset_size` against the 5368709120 boundary: at the bound the
/// rule passes, one byte over fails with the typed `Int64` output.
#[test]
fn dataset_size_boundary_reports_typed_scalar() {
    let yaml = rule_yaml(
        "Dataset Metadata Check",
        "Dataset",
        "",
        "Outcome:\n  Message: too large\n  Output Variables: [dataset_size]\n",
        "  all:\n    - name: dataset_size\n      operator: greater_than\n      value: 5368709120\n",
    );
    let at = evaluate_rule_on_submission(
        &yaml,
        &[DatasetEntry::new("ae.xpt").with_file_size(5368709120)],
        &Budget::default(),
        never,
    )
    .unwrap();
    let at = select(at, "ae.xpt");
    assert_eq!(at.status(), ExecutionStatus::Succeeded);
    assert_eq!(at.outcome(), Some(CheckOutcome::Pass));
    assert!(at.dataset_finding().is_none());

    let over = evaluate_rule_on_submission(
        &yaml,
        &[DatasetEntry::new("ae.xpt").with_file_size(5368709121)],
        &Budget::default(),
        never,
    )
    .unwrap();
    let over = select(over, "ae.xpt");
    assert_eq!(over.outcome(), Some(CheckOutcome::Fail));
    let finding = over.dataset_finding().expect("a Dataset finding");
    assert_eq!(finding.message(), "too large");
    assert!(finding.failing_rows().is_empty());
    let values = finding.scalar_values();
    assert_eq!(values.len(), 1);
    assert_eq!(values[0].name(), "dataset_size");
    assert_eq!(values[0].value(), &OutputValue::Int64(5368709121));
    assert_eq!(values[0].source_dataset_id(), Some("ae.xpt"));

    // The code-built rule agrees at the boundary.
    let rule = Rule::dataset_metadata(
        Plan::all([Plan::greater_than(
            Column::Name("dataset_size".to_string()),
            scalar_int64(Some(5368709120)),
        )]),
        "too large",
    )
    .with_output_variables(vec!["dataset_size".to_string()]);
    let built = rule
        .evaluate_on_submission(
            &[DatasetEntry::new("ae.xpt").with_file_size(5368709121)],
            &Budget::default(),
            never,
        )
        .unwrap();
    let built = select(built, "ae.xpt");
    assert_eq!(built.outcome(), Some(CheckOutcome::Fail));
    let values = built.dataset_finding().unwrap().scalar_values();
    assert_eq!(values[0].value(), &OutputValue::Int64(5368709121));
}

/// No `file_size` input at all is `missing_attribute`; a malformed
/// schema `file_size` is `invalid_file_size`; an explicit value
/// disagreeing with the schema is `metadata_mismatch`.
#[test]
fn missing_invalid_and_conflicting_size_distinguish() {
    let yaml = rule_yaml(
        "Dataset Metadata Check",
        "Dataset",
        "",
        "Outcome:\n  Message: too large\n",
        "  all:\n    - name: dataset_size\n      operator: greater_than\n      value: 5368709120\n",
    );
    let missing = evaluate_rule_on_submission(
        &yaml,
        &[DatasetEntry::new("ae.xpt")],
        &Budget::default(),
        never,
    )
    .unwrap();
    let missing = select(missing, "ae.xpt");
    assert_eq!(missing.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        missing.diagnostic().map(|d| d.code),
        Some("missing_attribute")
    );

    let invalid_schema = dataset_schema(None, Some("5GB"));
    let invalid = evaluate_rule_on_submission(
        &yaml,
        &[DatasetEntry::new("ae.xpt").with_schema(&invalid_schema)],
        &Budget::default(),
        never,
    )
    .unwrap();
    let invalid = select(invalid, "ae.xpt");
    assert_eq!(invalid.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        invalid.diagnostic().map(|d| d.code),
        Some("invalid_file_size")
    );

    let schema = dataset_schema(None, Some("10"));
    let conflicting = evaluate_rule_on_submission(
        &yaml,
        &[DatasetEntry::new("ae.xpt")
            .with_schema(&schema)
            .with_file_size(11)],
        &Budget::default(),
        never,
    )
    .unwrap();
    let conflicting = select(conflicting, "ae.xpt");
    assert_eq!(conflicting.status(), ExecutionStatus::Error);
    assert_eq!(
        conflicting.diagnostic().map(|d| d.code),
        Some("metadata_mismatch")
    );
}

/// `dataset_name` resolves from schema metadata ASCII-uppercased;
/// the unreferenced `file_size` is never read, so even a malformed
/// one cannot fail the check.
#[test]
fn dataset_name_uppercases_and_unread_size_is_ignored() {
    let yaml = rule_yaml(
        "Dataset Metadata Check",
        "Dataset",
        "",
        "Outcome:\n  Message: wrong name\n  Output Variables: [dataset_name]\n",
        "  all:\n    - name: dataset_name\n      operator: not_equal_to\n      value: 'DM'\n      value_is_literal: true\n",
    );
    let schema = dataset_schema(Some("ae"), Some("bogus"));
    let report = evaluate_yaml(
        &yaml,
        "ae.xpt",
        &table(schema.clone(), vec![("COL", utf8(&[]))]),
        None,
        None,
        &Budget::default(),
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let values = report.dataset_finding().unwrap().scalar_values();
    assert_eq!(values[0].value(), &OutputValue::Text("AE".to_string()));
}

/// CORE-900003: a `record_count` feeding a scalar `Dataset Metadata
/// Check` — a zero-row target fails with `$records_in_dataset`
/// `Int64(0)` as the default output; three rows pass. The loader
/// runs exactly once per target.
#[test]
fn record_count_feeds_dataset_metadata_check() {
    let yaml = rule_yaml(
        "Dataset Metadata Check",
        "Dataset",
        "Operations:\n  - id: $records_in_dataset\n    operator: record_count\n",
        "Outcome:\n  Message: dataset is not empty\n",
        "  all:\n    - name: $records_in_dataset\n      operator: equal_to\n      value: 0\n",
    );
    let schema = schema(&[("AETERM", DataType::Utf8, true)]);
    let empty = vec![batch(schema.clone(), vec![("AETERM", utf8(&[]))])];
    let calls = RefCell::new(Vec::new());
    let report = evaluate_rule_on_submission(
        &yaml,
        &[DatasetEntry::new("ae.xpt").with_schema(&schema)],
        &Budget::default(),
        |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, String>(Some(empty.clone()))
        },
    )
    .unwrap();
    let report = select(report, "ae.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let values = report.dataset_finding().unwrap().scalar_values();
    assert_eq!(values.len(), 1);
    assert_eq!(values[0].name(), "$records_in_dataset");
    assert_eq!(values[0].value(), &OutputValue::Int64(0));
    assert_eq!(values[0].source_dataset_id(), Some("ae.xpt"));
    assert_eq!(*calls.borrow(), vec!["ae.xpt".to_string()]);

    let three = vec![batch(
        schema.clone(),
        vec![("AETERM", utf8(&[Some("a"), Some("b"), Some("c")]))],
    )];
    let calls = RefCell::new(Vec::new());
    let report = evaluate_rule_on_submission(
        &yaml,
        &[DatasetEntry::new("ae.xpt").with_schema(&schema)],
        &Budget::default(),
        |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, String>(Some(three.clone()))
        },
    )
    .unwrap();
    let report = select(report, "ae.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert_eq!(*calls.borrow(), vec!["ae.xpt".to_string()]);

    // The code-built rule produces the same scalar output.
    let rule = Rule::dataset_metadata(
        Plan::all([Plan::equal_to(
            Column::Name("$records_in_dataset".to_string()),
            scalar_int64(Some(0)),
        )]),
        "dataset is not empty",
    )
    .with_operations(vec![core_rs::RuleOperation::record_count(
        "$records_in_dataset",
        None,
        None,
    )]);
    let loaded = vec![batch(schema.clone(), vec![("AETERM", utf8(&[]))])];
    let calls = RefCell::new(Vec::new());
    let built = rule
        .evaluate_on_submission(
            &[DatasetEntry::new("ae.xpt").with_schema(&schema)],
            &Budget::default(),
            |id| {
                calls.borrow_mut().push(id.to_string());
                Ok::<_, String>(Some(loaded.clone()))
            },
        )
        .unwrap();
    let built = select(built, "ae.xpt");
    assert_eq!(built.outcome(), Some(CheckOutcome::Fail));
    let values = built.dataset_finding().unwrap().scalar_values();
    assert_eq!(values[0].name(), "$records_in_dataset");
    assert_eq!(values[0].value(), &OutputValue::Int64(0));
    assert_eq!(*calls.borrow(), vec!["ae.xpt".to_string()]);
}

/// Reference-backed operation inputs preflight before the target table
/// input. Here the CT package is absent and the same rule also reads
/// `record_count`; the CT diagnostic wins and the loader is never
/// consulted.
#[test]
fn dataset_metadata_reference_preflight_precedes_table_input() {
    let yaml = rule_yaml(
        "Dataset Metadata Check",
        "Dataset",
        "Operations:\n  - id: $units\n    operator: get_codelist_attributes\n    ct_attribute: Term Signification\n    name: PKUNIT\n    ct_conditions:\n      - Codelist Code: C85494\n  - id: $records_in_dataset\n    operator: record_count\n",
        "Outcome:\n  Message: dataset input\n",
        "  all:\n    - name: $records_in_dataset\n      operator: equal_to\n      value: 0\n    - name: dataset_name\n      operator: is_contained_by\n      value: $units\n",
    );
    let schema = schema(&[("AETERM", DataType::Utf8, true)]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("ae.xpt").with_schema(&schema)],
        &ReferenceData::default(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "ae.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_reference");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));
}

/// Inventory-, target-metadata-, and schema-backed operation inputs use
/// the shared preflight in Dataset Metadata before any table access.
/// The scope-excluded member still contributes whole-submission inputs.
#[test]
fn dataset_metadata_inventory_schema_inputs_preflight_before_load() {
    let variable_exists = rule_yaml(
        "Dataset Metadata Check",
        "Dataset",
        "Operations:
  - id: $present
    operator: variable_exists
    name: COL
",
        "Outcome:
  Message: msg
  Output Variables: [$present]
",
        "  all:
    - name: $present
      operator: equal_to
      value: true
",
    );
    let report = evaluate_rule_on_submission(
        &variable_exists,
        &[DatasetEntry::new("dm.xpt")
            .with_name("DM")
            .with_domain("DM")],
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "dm.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().map(|d| d.code), Some("missing_schema"));
    assert_eq!(
        report.diagnostic().and_then(|d| d.path.as_deref()),
        Some("Operations[0]")
    );

    let scoped = |operations: &str, check: &str| {
        rule_yaml(
            "Dataset Metadata Check",
            "Dataset",
            operations,
            "Outcome:
  Message: msg
",
            check,
        )
        .replace(
            "  Domains:
    Include: [ALL]",
            "  Domains:
    Include: [DM]",
        )
    };
    let target_schema = dataset_schema(Some("DM"), None);
    let target = DatasetEntry::new("dm.xpt")
        .with_name("DM")
        .with_domain("DM")
        .with_schema(&target_schema);
    let incomplete = DatasetEntry::new("xx.xpt");

    let variable_count = scoped(
        "Operations:
  - id: $count
    operator: variable_count
    name: STUDYID
",
        "  all:
    - name: $count
      operator: equal_to
      value: 0
",
    );
    let report = evaluate_rule_on_submission(
        &variable_count,
        &[target, incomplete],
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "dm.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().map(|d| d.code), Some("missing_schema"));
    assert_eq!(
        report.diagnostic().and_then(|d| d.path.as_deref()),
        Some("Operations[0]")
    );

    let study_domains = scoped(
        "Operations:
  - id: $domains
    operator: study_domains
",
        "  all:
    - name: dataset_name
      operator: exists
",
    );
    let report = evaluate_rule_on_submission(
        &study_domains,
        &[target, incomplete],
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "dm.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().map(|d| d.code),
        Some("missing_attribute")
    );
    assert_eq!(
        report.diagnostic().and_then(|d| d.path.as_deref()),
        Some("Operations[0]")
    );

    let extract_name = rule_yaml(
        "Dataset Metadata Check",
        "Dataset",
        "Operations:
  - id: $name
    operator: extract_metadata
    name: dataset_name
",
        "Outcome:
  Message: msg
  Output Variables: [$name]
",
        "  all:
    - name: $name
      operator: non_empty
",
    );
    let report = evaluate_rule_on_submission(
        &extract_name,
        &[DatasetEntry::new("dm.xpt").with_domain("DM")],
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "dm.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().map(|d| d.code),
        Some("missing_attribute")
    );
    assert_eq!(
        report.diagnostic().and_then(|d| d.path.as_deref()),
        Some("Operations[0]")
    );
}

/// A scalar `record_count` can feed a row-shaped Variable Metadata
/// Check. The zero physical data rows are distinct from the single
/// metadata projection row produced for the one schema field.
#[test]
fn variable_metadata_count_can_feed_a_record_check() {
    let yaml = rule_yaml(
        "Variable Metadata Check",
        "Record",
        "Operations:\n  - id: $records_in_dataset\n    operator: record_count\n",
        "Outcome:\n  Message: dataset is empty\n  Output Variables: [variable_name]\n",
        "  all:\n    - name: $records_in_dataset\n      operator: equal_to\n      value: 0\n    - name: variable_name\n      operator: exists\n",
    );
    let schema = variable_schema(&[None]);
    let data = vec![RecordBatch::new_empty(schema.clone())];
    let calls = RefCell::new(Vec::new());
    let report = evaluate_rule_on_submission(
        &yaml,
        &[DatasetEntry::new("ae.xpt").with_schema(&schema)],
        &Budget::default(),
        |id| {
            calls.borrow_mut().push(id.to_string());
            assert_eq!(id, "ae.xpt");
            Ok::<_, String>(Some(data.clone()))
        },
    )
    .unwrap();
    assert_eq!(*calls.borrow(), vec!["ae.xpt".to_string()]);
    let report = select(report, "ae.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.variable_findings();
    assert_eq!(findings.len(), 1);
    let first = &findings[0];
    assert_eq!(first.variable_name(), "VAR0");
    assert_eq!(first.variable_order_number(), 1);
    assert_eq!(first.values().len(), 1);
    assert_eq!(first.values()[0].name(), "variable_name");
    assert_eq!(
        first.values()[0].value(),
        &OutputValue::Text("VAR0".to_string())
    );
}

/// The same preflight order applies to the Variable Metadata rowspace:
/// a missing CT input reports before the table-reading count input is
/// resolved or the loader is consulted.
#[test]
fn variable_metadata_reference_preflight_precedes_table_input() {
    let yaml = rule_yaml(
        "Variable Metadata Check",
        "Record",
        "Operations:\n  - id: $units\n    operator: get_codelist_attributes\n    ct_attribute: Term Signification\n    name: PKUNIT\n    ct_conditions:\n      - Codelist Code: C85494\n  - id: $records_in_dataset\n    operator: record_count\n",
        "Outcome:\n  Message: variable input\n  Output Variables: [variable_name]\n",
        "  all:\n    - name: $records_in_dataset\n      operator: equal_to\n      value: 0\n    - name: variable_name\n      operator: is_contained_by\n      value: $units\n",
    );
    let schema = variable_schema(&[None]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("ae.xpt").with_schema(&schema)],
        &ReferenceData::default(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "ae.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_reference");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));
}

/// A Dataset Metadata Check without operations is fully satisfied by
/// the fixed submission projection and never loads the table.
#[test]
fn record_dataset_metadata_without_operations_never_loads() {
    let yaml = rule_yaml(
        "Dataset Metadata Check",
        "Record",
        "",
        "Outcome:\n  Message: dataset exists\n  Output Variables: [dataset_name]\n",
        "  all:\n    - name: dataset_name\n      operator: exists\n",
    );
    let report = evaluate_rule_on_submission(
        &yaml,
        &[DatasetEntry::new("ae.xpt").with_name("AE")],
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "ae.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().unwrap();
    assert!(finding.failing_rows().is_empty());
    let values = finding.scalar_values();
    assert_eq!(values.len(), 1);
    assert_eq!(values[0].name(), "dataset_name");
    assert_eq!(values[0].value(), &OutputValue::Text("AE".to_string()));
}

/// An explicitly pledged field list that disagrees with the loaded
/// table reports `metadata_mismatch` after the table is fetched.
#[test]
fn conflicting_field_layout_reports_metadata_mismatch() {
    let yaml = rule_yaml(
        "Dataset Metadata Check",
        "Dataset",
        "Operations:\n  - id: $records_in_dataset\n    operator: record_count\n",
        "Outcome:\n  Message: dataset is not empty\n",
        "  all:\n    - name: $records_in_dataset\n      operator: equal_to\n      value: 0\n",
    );
    let pledged = schema(&[("OTHER", DataType::Utf8, true)]);
    let loaded_schema = schema(&[("AETERM", DataType::Utf8, true)]);
    let loaded = vec![batch(loaded_schema, vec![("AETERM", utf8(&[Some("x")]))])];
    let report = evaluate_rule_on_submission(
        &yaml,
        &[DatasetEntry::new("ae.xpt").with_schema(&pledged)],
        &Budget::default(),
        |_| Ok::<_, String>(Some(loaded.clone())),
    )
    .unwrap();
    let report = select(report, "ae.xpt");
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().map(|d| d.code),
        Some("metadata_mismatch")
    );
}

/// Check leaves outside the fixed projection are `Unsupported`, while
/// an unknown output is an invalid definition, both before any load. A
/// metadata `Match Datasets` block remains an
/// unimplemented runtime capability even when the inventory is
/// complete.
#[test]
fn unadopted_forms_flag_unsupported_before_loading() {
    for (rule_type, sensitivity, outcome, check, status, code, path) in [
        (
            "Variable Metadata Check",
            "Record",
            "Outcome:\n  Message: msg\n",
            "  all:\n    - name: STUDYID\n      operator: exists\n",
            ExecutionStatus::Unsupported,
            "unsupported_definition",
            "Check",
        ),
        (
            "Dataset Metadata Check",
            "Dataset",
            "Outcome:\n  Message: msg\n",
            "  all:\n    - name: AETERM\n      operator: exists\n",
            ExecutionStatus::Unsupported,
            "unsupported_definition",
            "Check",
        ),
        (
            "Variable Metadata Check",
            "Record",
            "Outcome:\n  Message: msg\n  Output Variables: [STUDYID]\n",
            "  all:\n    - name: variable_name\n      operator: exists\n",
            ExecutionStatus::Error,
            "invalid_definition",
            "Outcome.Output Variables[0]",
        ),
    ] {
        let yaml = rule_yaml(rule_type, sensitivity, "", outcome, check);
        let report = evaluate_rule_on_submission(
            &yaml,
            &[DatasetEntry::new("ae.xpt")],
            &Budget::default(),
            never,
        )
        .unwrap();
        assert_eq!(report.status(), status);
        assert_eq!(report.diagnostic().map(|d| d.code), Some(code));
        assert_eq!(
            report.diagnostic().and_then(|d| d.path.as_deref()),
            Some(path)
        );
        assert!(report.reports().is_empty());
    }

    // A `Match Datasets` block is never adopted by a metadata rule.
    let yaml = rule_yaml(
        "Variable Metadata Check",
        "Record",
        "Match Datasets:\n  - Name: SS\n    Keys:\n      - USUBJID\n",
        "Outcome:\n  Message: msg\n",
        "  all:\n    - name: variable_name\n      operator: exists\n",
    );
    let report = evaluate_rule_on_submission(
        &yaml,
        &[
            DatasetEntry::new("ae.xpt").with_domain("AE"),
            DatasetEntry::new("ss.xpt")
                .with_name("SS")
                .with_domain("SS"),
        ],
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "ae.xpt");
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    assert_eq!(report.diagnostic().map(|d| d.code), Some("unsupported"));
    assert_eq!(
        report.diagnostic().and_then(|d| d.path.as_deref()),
        Some("Match Datasets")
    );
}

/// A string operator on the fixed Int64 dataset_size projection is invalid before reading any file size or loading any table.
#[test]
fn typed_incompatible_leaf_is_invalid_before_input() {
    let yaml = rule_yaml(
        "Dataset Metadata Check",
        "Dataset",
        "",
        "Outcome:\n  Message: msg\n",
        "  all:\n    - name: dataset_size\n      operator: longer_than\n      value: 10\n",
    );
    let built = Rule::dataset_metadata(
        Plan::all([Plan::longer_than("dataset_size", 10).unwrap()]),
        "msg",
    );
    for entry in [
        DatasetEntry::new("ae.xpt"),
        DatasetEntry::new("ae.xpt").with_name("AE"),
        DatasetEntry::new("ae.xpt").with_file_size(12),
    ] {
        for submission in [
            evaluate_rule_on_submission(
                &yaml,
                std::slice::from_ref(&entry),
                &Budget::default(),
                never,
            )
            .unwrap(),
            built
                .evaluate_on_submission(std::slice::from_ref(&entry), &Budget::default(), never)
                .unwrap(),
        ] {
            assert_eq!(submission.status(), ExecutionStatus::Error);
            assert!(submission.reports().is_empty());
            let diagnostic = submission.diagnostic().unwrap();
            assert_eq!(diagnostic.code, "invalid_definition");
            assert_eq!(diagnostic.path.as_deref(), Some("Check"));
        }
    }
}

/// Row-shaped metadata leaves and scalar operation inputs compose:
/// the physical projection supplies `dataset_name`, while
/// `record_count` and `dataset_names` feed typed scalar outputs.
#[test]
fn dataset_metadata_composes_row_and_scalar_check_inputs() {
    let row_check = rule_yaml(
        "Dataset Metadata Check",
        "Dataset",
        "Operations:\n  - id: $records_in_dataset\n    operator: record_count\n",
        "Outcome:\n  Message: msg\n  Output Variables: [dataset_name, $records_in_dataset]\n",
        "  all:\n    - name: dataset_name\n      operator: not_equal_to\n      value: 'DM'\n      value_is_literal: true\n",
    );
    let scalar_check = rule_yaml(
        "Dataset Metadata Check",
        "Dataset",
        "Operations:\n  - id: $records_in_dataset\n    operator: record_count\n  - id: $names\n    operator: dataset_names\n",
        "Outcome:\n  Message: msg\n  Output Variables: [$records_in_dataset, $names]\n",
        "  all:\n    - name: $records_in_dataset\n      operator: equal_to\n      value: 0\n",
    );
    let data = vec![RecordBatch::new_empty(variable_schema(&[None]))];
    for (index, yaml) in [row_check, scalar_check].into_iter().enumerate() {
        let calls = RefCell::new(Vec::new());
        let submission = evaluate_rule_on_submission(
            &yaml,
            &[DatasetEntry::new("ae.xpt").with_name("AE")],
            &Budget::default(),
            |id| {
                calls.borrow_mut().push(id.to_string());
                assert_eq!(id, "ae.xpt");
                Ok::<_, String>(Some(data.clone()))
            },
        )
        .unwrap();
        assert_eq!(*calls.borrow(), vec!["ae.xpt".to_string()]);
        let report = select(submission, "ae.xpt");
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
        assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
        let finding = report.dataset_finding().unwrap();
        assert!(finding.failing_rows().is_empty());
        let values = finding.scalar_values();
        if index == 0 {
            assert_eq!(values.len(), 2);
            assert_eq!(values[0].name(), "dataset_name");
            assert_eq!(values[0].value(), &OutputValue::Text("AE".to_string()));
            assert_eq!(values[1].name(), "$records_in_dataset");
            assert_eq!(values[1].value(), &OutputValue::Int64(0));
        } else {
            assert_eq!(values.len(), 2);
            assert_eq!(values[0].name(), "$records_in_dataset");
            assert_eq!(values[0].value(), &OutputValue::Int64(0));
            assert_eq!(values[1].name(), "$names");
            let OutputValue::StringList(list) = values[1].value() else {
                panic!("$names is not a StringList output")
            };
            assert_eq!(list.values(), &["AE"]);
        }
    }
}

/// A Record Data rule carrying an `extract_metadata` result pledges
/// the submitted field list like a metadata count: an explicitly
/// supplied schema that disagrees with the loaded table reports
/// `metadata_mismatch` after the table is fetched.
#[test]
fn record_data_extract_text_pledges_field_layout() {
    let yaml = rule_yaml(
        "Record Data",
        "Record",
        "Operations:\n  - id: $dataset_name\n    operator: extract_metadata\n    name: dataset_name\n",
        "Outcome:\n  Message: RDOMAIN mismatch\n",
        "  all:\n    - name: RDOMAIN\n      operator: does_not_equal_string_part\n      regex: SUPP(..)\n      value: $dataset_name\n",
    );
    let pledged = schema(&[("OTHER", DataType::Utf8, true)]);
    let loaded = vec![batch(
        schema(&[("RDOMAIN", DataType::Utf8, true)]),
        vec![("RDOMAIN", utf8(&[Some("AE")]))],
    )];
    let report = evaluate_rule_on_submission(
        &yaml,
        &[DatasetEntry::new("suppae.xpt")
            .with_name("SUPPAE")
            .with_schema(&pledged)],
        &Budget::default(),
        |_| Ok::<_, String>(Some(loaded.clone())),
    )
    .unwrap();
    let report = select(report, "suppae.xpt");
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().map(|d| d.code),
        Some("metadata_mismatch")
    );
}

/// A failing variable check under a one-byte result budget reports
/// `Error` with no findings, and both reservations are released.
#[test]
fn result_budget_failure_leaves_no_partial_findings() {
    let yaml = rule_yaml(
        "Variable Metadata Check",
        "Record",
        "",
        LABEL_YAML_OUTCOME,
        LABEL_CHECK,
    );
    let schema = variable_schema(&[Some(&"l".repeat(41))]);
    let budget = Budget::new(None, Some(1));
    let report = evaluate_rule_on_submission(
        &yaml,
        &[DatasetEntry::new("ae.xpt").with_schema(&schema)],
        &budget,
        never,
    )
    .unwrap();
    let report = select(report, "ae.xpt");
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(report.variable_findings().is_empty());
    assert_eq!(budget.usage(), (0, 0));
}

/// `extract_metadata` `dataset_size` as the scalar Check's count
/// input — the pinned `>5368709120` shape with the `$id` output.
/// The attribute read needs no table: the loader must never run.
#[test]
fn extract_metadata_size_feeds_scalar_check() {
    let yaml = rule_yaml(
        "Dataset Metadata Check",
        "Dataset",
        "Operations:\n  - id: $dataset_size\n    operator: extract_metadata\n    name: dataset_size\n",
        "Outcome:\n  Message: too large\n  Output Variables: [$dataset_size]\n",
        "  all:\n    - name: $dataset_size\n      operator: greater_than\n      value: 5368709120\n",
    );
    let at = evaluate_rule_on_submission(
        &yaml,
        &[DatasetEntry::new("ae.xpt").with_file_size(5368709120)],
        &Budget::default(),
        never,
    )
    .unwrap();
    let at = select(at, "ae.xpt");
    assert_eq!(at.outcome(), Some(CheckOutcome::Pass));
    assert!(at.dataset_finding().is_none());

    let over = evaluate_rule_on_submission(
        &yaml,
        &[DatasetEntry::new("ae.xpt").with_file_size(5368709121)],
        &Budget::default(),
        never,
    )
    .unwrap();
    let over = select(over, "ae.xpt");
    assert_eq!(over.outcome(), Some(CheckOutcome::Fail));
    let values = over.dataset_finding().unwrap().scalar_values();
    assert_eq!(values.len(), 1);
    assert_eq!(values[0].name(), "$dataset_size");
    assert_eq!(values[0].value(), &OutputValue::Int64(5368709121));
    assert_eq!(values[0].source_dataset_id(), Some("ae.xpt"));

    // The code-built rule agrees.
    let rule = Rule::dataset_metadata(
        Plan::all([Plan::greater_than(
            Column::Name("$dataset_size".to_string()),
            scalar_int64(Some(5368709120)),
        )]),
        "too large",
    )
    .with_operations(vec![core_rs::RuleOperation::extract_metadata(
        "$dataset_size",
        "dataset_size",
    )])
    .with_output_variables(vec!["$dataset_size".to_string()]);
    let built = rule
        .evaluate_on_submission(
            &[DatasetEntry::new("ae.xpt").with_file_size(5368709121)],
            &Budget::default(),
            never,
        )
        .unwrap();
    let built = select(built, "ae.xpt");
    assert_eq!(built.outcome(), Some(CheckOutcome::Fail));
    let values = built.dataset_finding().unwrap().scalar_values();
    assert_eq!(values[0].value(), &OutputValue::Int64(5368709121));

    // A missing attribute and a malformed one are distinct
    // Incomplete causes, both before any table access.
    let missing = evaluate_rule_on_submission(
        &yaml,
        &[DatasetEntry::new("ae.xpt")],
        &Budget::default(),
        never,
    )
    .unwrap();
    let missing = select(missing, "ae.xpt");
    assert_eq!(missing.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        missing.diagnostic().map(|d| d.code),
        Some("missing_attribute")
    );
    let invalid_schema = dataset_schema(None, Some("5GB"));
    let invalid = evaluate_rule_on_submission(
        &yaml,
        &[DatasetEntry::new("ae.xpt").with_schema(&invalid_schema)],
        &Budget::default(),
        never,
    )
    .unwrap();
    let invalid = select(invalid, "ae.xpt");
    assert_eq!(invalid.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        invalid.diagnostic().map(|d| d.code),
        Some("invalid_file_size")
    );
}

/// `dataset_names` binds a case-insensitive affix membership leaf —
/// the SUPP-- parent-domain shape — and carries its ordered list
/// onto the finding. A scope-excluded entry still contributes its
/// name; a submitted entry with no name is `Incomplete`; the loader
/// never runs.
#[test]
fn dataset_names_affix_membership_and_list_output() {
    let yaml = rule_yaml(
        "Dataset Metadata Check",
        "Dataset",
        "Operations:\n  - id: $names\n    operator: dataset_names\n",
        "Outcome:\n  Message: parent domain not submitted\n  Output Variables: [$names]\n",
        "  all:\n    - name: dataset_name\n      operator: suffix_is_not_contained_by_case_insensitive\n      value: $names\n      suffix: 3\n",
    );
    // REL is excluded by scope yet still contributes its name:
    // SUPPREL's three-character suffix resolves to a submitted name.
    let scoped = rule_yaml(
        "Dataset Metadata Check",
        "Dataset",
        "Operations:\n  - id: $names\n    operator: dataset_names\n",
        "Outcome:\n  Message: parent domain not submitted\n  Output Variables: [$names]\n",
        "  all:\n    - name: dataset_name\n      operator: suffix_is_not_contained_by_case_insensitive\n      value: $names\n      suffix: 3\n",
    )
    .replace(
        "  Domains:\n    Include: [ALL]",
        "  Domains:\n    Include: [SUPP]",
    );
    let rel = DatasetEntry::new("rel.xpt")
        .with_name("REL")
        .with_domain("REL");
    let supprel = DatasetEntry::new("supprel.xpt")
        .with_name("SUPPREL")
        .with_domain("SUPP");
    let report =
        evaluate_rule_on_submission(&scoped, &[rel, supprel], &Budget::default(), never).unwrap();
    let excluded = report
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "rel.xpt")
        .expect("a report for the scoped-out entry");
    assert_eq!(excluded.outcome(), Some(CheckOutcome::Skip));
    let report = select(report, "supprel.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));

    // Without the parent the leaf fails and the finding carries the
    // submission's ordered name list as a typed output.
    let ts = DatasetEntry::new("ts.xpt")
        .with_name("TS")
        .with_domain("TS");
    let supprel = DatasetEntry::new("supprel.xpt")
        .with_name("SUPPREL")
        .with_domain("SUPP");
    let report =
        evaluate_rule_on_submission(&yaml, &[ts, supprel], &Budget::default(), never).unwrap();
    let report = select(report, "supprel.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let values = report.dataset_finding().unwrap().scalar_values();
    assert_eq!(values.len(), 1);
    assert_eq!(values[0].name(), "$names");
    let OutputValue::StringList(list) = values[0].value() else {
        panic!("$names is not a StringList output")
    };
    assert_eq!(list.values(), &["TS", "SUPPREL"]);

    // A submitted entry without a name makes the extraction fail —
    // `Incomplete` on the evaluating target, no loader access.
    let unnamed = DatasetEntry::new("rel.xpt").with_domain("REL");
    let supprel = DatasetEntry::new("supprel.xpt")
        .with_name("SUPPREL")
        .with_domain("SUPP");
    let report =
        evaluate_rule_on_submission(&yaml, &[unnamed, supprel], &Budget::default(), never).unwrap();
    let report = select(report, "supprel.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().map(|d| d.code),
        Some("missing_attribute")
    );

    // The code-built rule produces the same shape: the symbolic set
    // leaf binds the evaluated list.
    let rule = Rule::dataset_metadata(
        Plan::all([
            Plan::suffix_is_not_contained_by_operation("dataset_name", 3, "$names", true).unwrap(),
        ]),
        "parent domain not submitted",
    )
    .with_operations(vec![core_rs::RuleOperation::dataset_names("$names")])
    .with_output_variables(vec!["$names".to_string()]);
    let ts = DatasetEntry::new("ts.xpt")
        .with_name("TS")
        .with_domain("TS");
    let supprel = DatasetEntry::new("supprel.xpt")
        .with_name("SUPPREL")
        .with_domain("SUPP");
    let built = rule
        .evaluate_on_submission(&[ts, supprel], &Budget::default(), never)
        .unwrap();
    let built = select(built, "supprel.xpt");
    assert_eq!(built.outcome(), Some(CheckOutcome::Fail));
    let values = built.dataset_finding().unwrap().scalar_values();
    let OutputValue::StringList(list) = values[0].value() else {
        panic!("$names is not a StringList output")
    };
    assert_eq!(list.values(), &["TS", "SUPPREL"]);
}

/// `extract_metadata` `dataset_name` binds the symbolic
/// `does_not_equal_string_part` operand on a Record Data check — a
/// SUPP-- row whose `RDOMAIN` is not the name-derived parent domain
/// fails, with the `$id` text and the column mixing in one output.
#[test]
fn extract_metadata_text_binds_string_part_operand() {
    let yaml = rule_yaml(
        "Record Data",
        "Record",
        "Operations:\n  - id: $dataset_name\n    operator: extract_metadata\n    name: dataset_name\n",
        "Outcome:\n  Message: RDOMAIN mismatch\n  Output Variables: [$dataset_name, RDOMAIN]\n",
        "  all:\n    - name: RDOMAIN\n      operator: does_not_equal_string_part\n      regex: SUPP(..)\n      value: $dataset_name\n",
    );
    let table = table(
        schema(&[("RDOMAIN", DataType::Utf8, true)]),
        vec![("RDOMAIN", utf8(&[Some("AE"), Some("DM"), None, Some("")]))],
    );
    let report = evaluate_rule_on_submission(
        &yaml,
        &[DatasetEntry::new("suppae.xpt").with_name("suppae")],
        &Budget::default(),
        |_| Ok::<_, String>(Some(table.clone())),
    )
    .unwrap();
    let report = select(report, "suppae.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    let finding = &findings[0];
    assert_eq!(finding.origin().global_row + 1, 2);
    let values = finding.values();
    assert_eq!(values.len(), 2);
    assert_eq!(values[0].name(), "$dataset_name");
    // `dataset_name` extracts ASCII-uppercased, like the projection.
    assert_eq!(values[0].value(), &OutputValue::Text("SUPPAE".to_string()));
    assert_eq!(values[1].name(), "RDOMAIN");
    assert_eq!(values[1].value(), &OutputValue::Text("DM".to_string()));

    // The code-built rule produces the same finding.
    let rule = Rule::record_data(
        Plan::all([Plan::does_not_equal_string_part(
            "RDOMAIN",
            "SUPP(..)",
            StringOperand::Metadata("$dataset_name".to_string()),
        )
        .unwrap()]),
        "RDOMAIN mismatch",
        Sensitivity::Record,
    )
    .with_operations(vec![core_rs::RuleOperation::extract_metadata(
        "$dataset_name",
        "dataset_name",
    )])
    .with_output_variables(vec!["$dataset_name".to_string(), "RDOMAIN".to_string()]);
    let built = rule
        .evaluate_on_submission(
            &[DatasetEntry::new("suppae.xpt").with_name("suppae")],
            &Budget::default(),
            |_| Ok::<_, String>(Some(table.clone())),
        )
        .unwrap();
    let built = select(built, "suppae.xpt");
    assert_eq!(built.outcome(), Some(CheckOutcome::Fail));
    let findings = built.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(
        findings[0].values()[0].value(),
        &OutputValue::Text("SUPPAE".to_string())
    );

    // The symbolic operand is rule-bound only: a standalone collect
    // rejects it, and a `dataset_name` id bound to the wrong kind or
    // left undefined is a definition error.
    let symbolic = Plan::does_not_equal_string_part(
        "RDOMAIN",
        "SUPP(..)",
        StringOperand::Metadata("$dataset_name".to_string()),
    )
    .unwrap();
    let error = symbolic.collect(Some(&table), &Budget::default());
    assert!(matches!(
        error,
        Err(core_rs::EvaluationError::InvalidDefinition { .. })
    ));

    let wrong_kind = Rule::record_data(
        Plan::all([Plan::does_not_equal_string_part(
            "RDOMAIN",
            "SUPP(..)",
            StringOperand::Metadata("$records".to_string()),
        )
        .unwrap()]),
        "RDOMAIN mismatch",
        Sensitivity::Record,
    )
    .with_operations(vec![core_rs::RuleOperation::record_count(
        "$records", None, None,
    )]);
    let report = wrong_kind
        .evaluate_on_submission(
            &[DatasetEntry::new("suppae.xpt").with_name("suppae")],
            &Budget::default(),
            never,
        )
        .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Error);

    let undefined = Rule::record_data(
        Plan::all([Plan::does_not_equal_string_part(
            "RDOMAIN",
            "SUPP(..)",
            StringOperand::Metadata("$other".to_string()),
        )
        .unwrap()]),
        "RDOMAIN mismatch",
        Sensitivity::Record,
    );
    let report = undefined
        .evaluate_on_submission(
            &[DatasetEntry::new("suppae.xpt").with_name("suppae")],
            &Budget::default(),
            never,
        )
        .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Error);
}

/// CORE-900002's reduced shape: the submitted-name list is metadata-only, even at Record sensitivity.
/// A 3-4 character name whose two-letter
/// prefix is absent from the submission's name list flags the
/// shared dataset finding; two-letter names and `AP`/`FA` prefixes
/// pass, the membership fold is case-insensitive, and a
/// scope-excluded entry still contributes its name. The loader
/// never runs and the finding carries no physical rows.
#[test]
fn dataset_names_at_record_sensitivity_flags_orphaned_splits() {
    let yaml = rule_yaml(
        "Dataset Metadata Check",
        "Record",
        "Operations:\n  - id: $list_dataset_names\n    operator: dataset_names\n",
        "Outcome:\n  Message: split dataset without its domain\n  Output Variables: [dataset_name, $list_dataset_names]\n",
        "  all:\n    - name: dataset_name\n      operator: matches_regex\n      value: ^[A-Za-z]{2}[A-Za-z0-9]{1,2}$\n    - name: dataset_name\n      operator: not_prefix_matches_regex_case_insensitive\n      prefix: 2\n      value: (AP|FA)\n    - name: dataset_name\n      operator: prefix_is_not_contained_by_case_insensitive\n      prefix: 2\n      value: $list_dataset_names\n",
    )
    .replace(
        "  Domains:\n    Include: [ALL]",
        "  Domains:\n    Exclude:\n      - SUPPDM\n  Use Case: INDH, PROD",
    );
    let report = evaluate_rule_on_submission(
        &yaml,
        &[
            DatasetEntry::new("dm.xpt")
                .with_name("DM")
                .with_domain("DM"),
            DatasetEntry::new("dm1.xpt")
                .with_name("DM1")
                .with_domain("DM1"),
            DatasetEntry::new("se1.xpt")
                .with_name("SE1")
                .with_domain("SE1"),
            DatasetEntry::new("apcm.xpt")
                .with_name("APCM")
                .with_domain("APCM"),
            DatasetEntry::new("qs.xpt")
                .with_name("QS")
                .with_domain("QS"),
            DatasetEntry::new("qs9.xpt")
                .with_name("qs9")
                .with_domain("qs9"),
            DatasetEntry::new("suppdm.xpt")
                .with_name("SUPPDM")
                .with_domain("SUPPDM"),
        ],
        &Budget::default(),
        never,
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Succeeded);

    // Two-letter `DM`, base-present `DM1`, `AP`/`FA` prefixes, and
    // the case-folded `qs9`/`QS` pair pass; `SUPPDM` is
    // domain-excluded yet still contributes its name.
    for (id, outcome) in [
        ("dm.xpt", CheckOutcome::Pass),
        ("dm1.xpt", CheckOutcome::Pass),
        ("apcm.xpt", CheckOutcome::Pass),
        ("qs.xpt", CheckOutcome::Pass),
        ("qs9.xpt", CheckOutcome::Pass),
        ("suppdm.xpt", CheckOutcome::Skip),
    ] {
        let entry = report
            .reports()
            .iter()
            .find(|entry| entry.dataset_id() == id)
            .unwrap_or_else(|| panic!("a report for {id}"));
        assert_eq!(entry.outcome(), Some(outcome), "{id}");
    }

    // `SE1` is a split whose base `SE` was never submitted: the
    // finding projects the failing name plus the submission's
    // ordered, uppercased name list — scope-excluded names included.
    let report = select(report, "se1.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a dataset finding");
    assert!(finding.failing_rows().is_empty());
    assert_eq!(finding.scalar_values()[0].name(), "dataset_name");
    assert_eq!(
        finding.scalar_values()[0].value(),
        &OutputValue::Text("SE1".to_string())
    );
    assert_eq!(finding.scalar_values()[1].name(), "$list_dataset_names");
    let OutputValue::StringList(list) = finding.scalar_values()[1].value() else {
        panic!("$list_dataset_names is not a StringList output")
    };
    assert_eq!(
        list.values(),
        &["DM", "DM1", "SE1", "APCM", "QS", "QS9", "SUPPDM"]
    );

    // A submitted entry without a name makes the extraction fail on
    // the evaluating target — still no loader access.
    let report = evaluate_rule_on_submission(
        &yaml,
        &[
            DatasetEntry::new("unnamed.xpt"),
            DatasetEntry::new("se1.xpt")
                .with_name("SE1")
                .with_domain("SE1"),
        ],
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "se1.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().map(|d| d.code),
        Some("missing_attribute")
    );
}

/// Record-sensitivity dataset metadata can project submission names
/// alongside a count read from the target table.
#[test]
fn record_dataset_metadata_can_combine_names_and_count() {
    let yaml = rule_yaml(
        "Dataset Metadata Check",
        "Record",
        "Operations:\n  - id: $list_dataset_names\n    operator: dataset_names\n  - id: $n\n    operator: record_count\n",
        "Outcome:\n  Message: msg\n  Output Variables: [dataset_name, $list_dataset_names, $n]\n",
        "  all:\n    - name: dataset_name\n      operator: exists\n",
    )
    .replace(
        "  Domains:\n    Include: [ALL]",
        "  Domains:\n    Include: [DM]",
    );
    let data = vec![batch(
        schema(&[("K", DataType::Utf8, true)]),
        vec![("K", utf8(&[Some("a"), Some("b")]))],
    )];
    let calls = RefCell::new(Vec::new());
    let submission = evaluate_rule_on_submission(
        &yaml,
        &[
            DatasetEntry::new("dm.xpt")
                .with_name("DM")
                .with_domain("DM"),
            DatasetEntry::new("ae.xpt")
                .with_name("AE")
                .with_domain("AE"),
        ],
        &Budget::default(),
        |id| {
            assert_eq!(id, "dm.xpt");
            calls.borrow_mut().push(id.to_string());
            Ok::<_, String>(Some(data.clone()))
        },
    )
    .unwrap();
    assert_eq!(*calls.borrow(), vec!["dm.xpt".to_string()]);
    let report = select(submission, "dm.xpt");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a dataset finding");
    assert!(finding.failing_rows().is_empty());
    let values = finding.scalar_values();
    assert_eq!(values.len(), 3);
    assert_eq!(values[0].name(), "dataset_name");
    assert_eq!(values[0].value(), &OutputValue::Text("DM".to_string()));
    assert_eq!(values[1].name(), "$list_dataset_names");
    let OutputValue::StringList(list) = values[1].value() else {
        panic!("$list_dataset_names is not a StringList output")
    };
    assert_eq!(list.values(), &["DM", "AE"]);
    assert_eq!(values[2].name(), "$n");
    assert_eq!(values[2].value(), &OutputValue::Int64(2));
}
