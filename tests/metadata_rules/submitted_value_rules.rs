//! `Value Check with Dataset Metadata` and `Value Check with
//! Variable Metadata`: a field selector — the `variable_name`/
//! `variable_data_type` sibling under the root `all` — picks the
//! raw columns the `variable_value` leaves scan, and each selected
//! column projects per batch into `(variable_name, variable_value,
//! row_number)` plus the consumed typed extras (`dataset_name`,
//! `variable_data_type`, `variable_length`,
//! `variable_value_length`). Non-selected columns are never
//! type-checked; findings keep the original row coordinates.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::{DataType, Field, Schema};
use core_rs::{
    Budget, CheckOutcome, DatasetEntry, DatasetKind, ExecutionStatus, LibraryMetadata, OutputValue,
    RecordFinding, ReferenceData, RuleReport, SubmissionReport, evaluate_rule_on_submission,
    evaluate_rule_on_submission_with_references,
};
use std::collections::HashMap;
use std::sync::Arc;

fn never(_: &str) -> Result<Option<Vec<RecordBatch>>, String> {
    panic!("the submitted value check must fail before any table read")
}

fn loader(
    batches: Vec<RecordBatch>,
) -> impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, String> {
    let mut batches = Some(batches);
    move |_| Ok(batches.take())
}

fn entry(name: &'static str) -> DatasetEntry<'static> {
    DatasetEntry::new("target.xpt")
        .with_name(name)
        .with_domain(name)
}

/// `Value Check with Dataset Metadata`, Record sensitivity.
fn dataset_rule_yaml(ops: &str, outputs: &str, check: &str) -> String {
    format!(
        "Core:\n  Id: SUBVAL\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Value Check with Dataset Metadata\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         {ops}\
         Outcome:\n  Message: a message\n  Output Variables:\n{outputs}\
         Check:\n{check}"
    )
}

/// `Value Check with Variable Metadata`, Record sensitivity.
fn variable_rule_yaml(outputs: &str, check: &str) -> String {
    format!(
        "Core:\n  Id: SUBVAL\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Value Check with Variable Metadata\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         Outcome:\n  Message: a message\n  Output Variables:\n{outputs}\
         Check:\n{check}"
    )
}

/// `Value Check with Dataset Metadata`, Dataset sensitivity
/// (CORE-900002).
fn dataset_sensitivity_yaml(outputs: &str, check: &str) -> String {
    format!(
        "Core:\n  Id: SUBVAL\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Value Check with Dataset Metadata\n\
         Sensitivity: Dataset\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         Outcome:\n  Message: a message\n  Output Variables:\n{outputs}\
         Check:\n{check}"
    )
}

fn outputs(names: &[&str]) -> String {
    names.iter().map(|name| format!("    - {name}\n")).collect()
}

/// One report selected by dataset id.
fn report<'a>(submission: &'a SubmissionReport, id: &str) -> &'a RuleReport {
    submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == id)
        .expect("a report for the selected dataset")
}

/// A failing row's `(batch_ordinal, global_row, variable_name)`.
fn rows(findings: &[RecordFinding]) -> Vec<(usize, usize, String)> {
    findings
        .iter()
        .map(|finding| {
            (
                finding.origin().batch_ordinal,
                finding.origin().global_row,
                finding.variable_name().unwrap().to_string(),
            )
        })
        .collect()
}

/// The reduced CORE-900007 shape: `any` of `ends_with`/
/// `is_contained_by` literal selectors plus `non_empty` and
/// `invalid_date` — a cell fails when non-empty and invalid.
#[test]
fn dataset_metadata_date_columns() {
    let schema = schema(&[
        ("AESTDTC", DataType::Utf8, true),
        ("AEENDTC", DataType::Utf8, true),
        ("MIDSDTC", DataType::Utf8, true),
        ("AESEQN", DataType::Int64, true),
    ]);
    let batches = vec![
        batch(
            schema.clone(),
            vec![
                ("AESTDTC", utf8(&[Some("2024-01-05"), Some("oops")])),
                ("AEENDTC", utf8(&[Some("2024-02-30"), Some("2024-03-01")])),
                ("MIDSDTC", utf8(&[None, Some("2024-04-04")])),
                ("AESEQN", int64(&[Some(1), Some(2)])),
            ],
        ),
        batch(
            schema.clone(),
            vec![
                ("AESTDTC", utf8(&[])),
                ("AEENDTC", utf8(&[])),
                ("MIDSDTC", utf8(&[])),
                ("AESEQN", int64(&[])),
            ],
        ),
        batch(
            schema.clone(),
            vec![
                ("AESTDTC", utf8(&[Some("2024-05-05"), Some("bad date")])),
                ("AEENDTC", utf8(&[Some("2024-06-06"), None])),
                ("MIDSDTC", utf8(&[Some("not a date"), Some("2024-07-07")])),
                ("AESEQN", int64(&[Some(3), Some(4)])),
            ],
        ),
    ];
    let yaml = dataset_rule_yaml(
        "",
        &outputs(&["variable_name", "variable_value"]),
        "  all:\n    - any:\n      - name: variable_name\n        operator: ends_with\n        value: STDTC\n        value_is_literal: true\n      - name: variable_name\n        operator: ends_with\n        value: ENDTC\n        value_is_literal: true\n      - name: variable_name\n        operator: is_contained_by\n        value: [MIDSDTC]\n        value_is_literal: true\n    - name: variable_value\n      operator: non_empty\n    - name: variable_value\n      operator: invalid_date\n",
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &ReferenceData::new(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "target.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    // Non-empty invalid cells only — the null `MIDSDTC`/`AEENDTC`
    // cells pass `non_empty`, and the numeric `AESEQN` column is
    // never selected. Row-major within each batch, original
    // coordinates across the empty middle batch.
    assert_eq!(
        rows(findings),
        [
            (0, 0, "AEENDTC".to_string()),
            (0, 1, "AESTDTC".to_string()),
            (2, 2, "MIDSDTC".to_string()),
            (2, 3, "AESTDTC".to_string()),
        ]
    );
    let first = findings[0].values();
    assert_eq!(first[0].name(), "variable_name");
    assert_eq!(first[0].value(), &OutputValue::Text("AEENDTC".to_string()));
    assert_eq!(
        first[1].value(),
        &OutputValue::Text("2024-02-30".to_string())
    );
}

/// CORE-900006 reduced: `invalid_duration` with `negative: true`
/// accepts `-P2D`; malformed text fails.
#[test]
fn dataset_metadata_duration() {
    let schema = schema(&[("AEDUR", DataType::Utf8, true)]);
    let batches = table(
        schema.clone(),
        vec![(
            "AEDUR",
            utf8(&[Some("P1D"), Some("-P2D"), Some("oops"), None]),
        )],
    );
    let yaml = dataset_rule_yaml(
        "",
        &outputs(&["variable_name", "variable_value"]),
        "  all:\n    - name: variable_name\n      operator: ends_with\n      value: DUR\n      value_is_literal: true\n    - name: variable_value\n      operator: invalid_duration\n      negative: true\n",
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &ReferenceData::new(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    eprintln!("=== YAML ===\n{yaml}\n===");
    eprintln!(
        "submission status={:?} diag={:?} reports={}",
        report.status(),
        report.diagnostic(),
        report.reports().len()
    );
    let report = select(report, "target.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(rows(findings), [(0, 2, "AEDUR".to_string())]);
}

/// The IG fixture: `AE` requires `AETERM` and permits `AESEQQ`.
const IG_JSON: &str = r#"{
    "version": "3.4",
    "_links": {"self": {"href": "/mdr/sdtmig/3-4"}},
    "classes": [
        {
            "name": "Findings",
            "ordinal": "1",
            "datasets": [
                {
                    "name": "AE",
                    "ordinal": "1",
                    "datasetVariables": [
                        {"name": "AETERM", "ordinal": "1", "core": "Req"},
                        {"name": "AESEQQ", "ordinal": "2", "core": "Perm"}
                    ]
                }
            ]
        }
    ]
}"#;

fn library() -> Arc<LibraryMetadata> {
    Arc::new(
        LibraryMetadata::from_json("sdtmig", "3.4", IG_JSON, None, &Budget::default())
            .expect("the IG fixture parses"),
    )
}

/// CORE-900001 reduced: the `required_variables` `$id` membership
/// selects IG-required columns; `empty` cells report.
#[test]
fn dataset_metadata_required_variables() {
    let schema = schema(&[
        ("AETERM", DataType::Utf8, true),
        ("AESEQQ", DataType::Utf8, true),
    ]);
    let batches = table(
        schema.clone(),
        vec![
            ("AETERM", utf8(&[Some("x"), Some(""), None])),
            ("AESEQQ", utf8(&[None, None, Some("ok")])),
        ],
    );
    let yaml = dataset_rule_yaml(
        "Operations:\n  - id: $required_variables\n    operator: required_variables\n",
        &outputs(&["variable_name", "variable_value"]),
        "  all:\n    - name: variable_name\n      operator: is_contained_by\n      value: $required_variables\n    - name: variable_value\n      operator: empty\n",
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &ReferenceData::new().with_library(library()),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "target.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    // Empty string and null cells of the required column only —
    // `AESEQQ` is permissible, never selected.
    assert_eq!(
        rows(findings),
        [(0, 1, "AETERM".to_string()), (0, 2, "AETERM".to_string())]
    );
}

/// Row-invariant operation results are adopted outputs in the
/// Record-sensitivity cell rowspace: the scalar value repeats beside
/// every selected-cell finding.
#[test]
fn dataset_metadata_record_projects_scalar_operation_output() {
    let schema = schema(&[("AETERM", DataType::Utf8, true)]);
    let batches = table(schema, vec![("AETERM", utf8(&[Some(""), Some("x"), None]))]);
    let yaml = dataset_rule_yaml(
        "Operations:
  - id: $row_count
    operator: record_count
",
        &outputs(&["variable_name", "$row_count"]),
        "  all:
    - name: variable_name
      operator: equal_to
      value: AETERM
      value_is_literal: true
    - name: variable_value
      operator: empty
",
    );
    let submission = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &ReferenceData::new(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(submission, "target.xpt");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    let findings = report.record_findings();
    assert_eq!(findings.len(), 2);
    for finding in findings {
        assert_eq!(finding.values()[1].name(), "$row_count");
        assert_eq!(finding.values()[1].value(), &OutputValue::Int64(3));
    }
}

/// The Dataset-sensitivity form carries the same row-invariant
/// operation result as a typed scalar output on the whole-field
/// finding, including numeric distinct members in numeric order.
#[test]
fn dataset_metadata_dataset_projects_numeric_distinct_output() {
    let schema = schema(&[
        ("DOMAIN", DataType::Utf8, true),
        ("AESEQ", DataType::Int64, true),
    ]);
    let batches = table(
        schema,
        vec![
            ("DOMAIN", utf8(&[Some("AE"), Some("XZ")])),
            ("AESEQ", int64(&[Some(2), Some(1)])),
        ],
    );
    let yaml = dataset_rule_yaml(
        "Operations:
  - id: $seqs
    operator: distinct
    name: AESEQ
",
        &outputs(&["variable_name", "$seqs"]),
        "  all:
    - name: variable_name
      operator: equal_to
      value: DOMAIN
      value_is_literal: true
    - name: dataset_name
      operator: prefix_not_equal_to
      prefix: 2
      value: variable_value
",
    )
    .replace("Sensitivity: Record", "Sensitivity: Dataset");
    let submission = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("ae")],
        &ReferenceData::new(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(submission, "target.xpt");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    let finding = report.dataset_finding().expect("a dataset finding");
    assert_eq!(finding.scalar_values().len(), 1);
    assert_eq!(finding.scalar_values()[0].name(), "$seqs");
    assert_eq!(
        finding.scalar_values()[0].value(),
        &OutputValue::Int64List(vec![1, 2])
    );
}

/// A selector consumes the `(Set, TextList)` capability, not the
/// `required_variables` producer: a Library column-order list feeds a
/// dependent `minus`, and the resulting list alone selects fields.
/// Multiple operations therefore execute as one typed DAG.
#[test]
fn dataset_metadata_selector_composes_text_list_operations() {
    let schema = schema(&[
        ("AETERM", DataType::Utf8, true),
        ("AESEQQ", DataType::Utf8, true),
    ]);
    let batches = table(
        schema.clone(),
        vec![
            ("AETERM", utf8(&[Some("x"), Some("")])),
            ("AESEQQ", utf8(&[None, None])),
        ],
    );
    let yaml = dataset_rule_yaml(
        "Operations:
  - id: $library_order
    operator: get_column_order_from_library
  - id: $selected
    operator: minus
    name: $library_order
    subtract: [AESEQQ]
",
        &outputs(&["variable_name", "variable_value"]),
        "  all:
    - name: variable_name
      operator: is_contained_by
      value: $selected
    - name: variable_value
      operator: empty
",
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &ReferenceData::new().with_library(library()),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "target.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        rows(report.record_findings()),
        [(0, 1, "AETERM".to_string())],
        "AESEQQ is subtracted before selection and its nulls never scan"
    );
}

/// An indeterminate selector list cannot narrow the schema honestly:
/// the dependent `intersect` reads a `distinct` whose source column is
/// absent, so every row skips rather than the selector silently
/// behaving like an empty list.
#[test]
fn dataset_metadata_indeterminate_selector_skips_rows() {
    let schema = schema(&[("AETERM", DataType::Utf8, true)]);
    let batches = table(schema.clone(), vec![("AETERM", utf8(&[Some("x")]))]);
    let yaml = dataset_rule_yaml(
        "Operations:
  - id: $seen
    operator: distinct
    name: AESEQ
  - id: $selected
    operator: intersect
    name: [AETERM]
    subtract: $seen
",
        &outputs(&["variable_name", "variable_value"]),
        "  all:
    - name: variable_name
      operator: is_contained_by
      value: $selected
    - name: variable_value
      operator: empty
",
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &ReferenceData::new(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "target.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(report.diagnostic().unwrap().code, "row_skipped");
    assert!(report.record_findings().is_empty());
}

/// A `required_variables` operation without the Library reference
/// reports `missing_library` before any table read.
#[test]
fn dataset_metadata_required_variables_needs_library() {
    let yaml = dataset_rule_yaml(
        "Operations:\n  - id: $required_variables\n    operator: required_variables\n",
        &outputs(&["variable_name"]),
        "  all:\n    - name: variable_name\n      operator: is_contained_by\n      value: $required_variables\n    - name: variable_value\n      operator: empty\n",
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &ReferenceData::new(),
        &Budget::default(),
        never,
    )
    .expect("the loader does not fail");
    let report = select(report, "target.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "missing_library");

    // The Library input also precedes target metadata when both are
    // absent, matching the fixed driver's established ordering.
    let entry = DatasetEntry::new("target.xpt").with_name("AE");
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry],
        &ReferenceData::new(),
        &Budget::default(),
        never,
    )
    .expect("the loader does not fail");
    let report = select(report, "target.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "missing_library");
}

/// CORE-900002 verbatim shape: `dataset_name`'s first two
/// characters must equal the `DOMAIN` cell — dataset sensitivity.
#[test]
fn dataset_metadata_name_prefix() {
    let schema = schema(&[
        ("DOMAIN", DataType::Utf8, true),
        ("AESEQ", DataType::Int64, true),
    ]);
    let batches = vec![
        batch(
            schema.clone(),
            vec![
                ("DOMAIN", utf8(&[Some("AE"), Some("XZ")])),
                ("AESEQ", int64(&[Some(1), Some(2)])),
            ],
        ),
        batch(
            schema.clone(),
            vec![
                ("DOMAIN", utf8(&[Some("ae"), Some("AE")])),
                ("AESEQ", int64(&[Some(3), Some(4)])),
            ],
        ),
    ];
    let yaml = dataset_sensitivity_yaml(
        &outputs(&["variable_name", "variable_value", "dataset_name"]),
        "  all:\n    - name: variable_name\n      operator: equal_to\n      value: DOMAIN\n      value_is_literal: true\n    - name: dataset_name\n      operator: prefix_not_equal_to\n      prefix: 2\n      value: variable_value\n",
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("ae")],
        &ReferenceData::new(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "target.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a dataset finding");
    // The submission names the dataset `ae` → `AE` uppercased:
    // the prefix comparison is case-insensitive, so the lowercase
    // `ae` cell still matches and only `XZ` reports.
    let origins: Vec<(usize, usize)> = finding
        .failing_rows()
        .iter()
        .map(|origin| (origin.batch_ordinal, origin.row_in_batch))
        .collect();
    assert_eq!(origins, [(0, 1)]);
    let values = finding.values();
    assert_eq!(values.len(), 3);
    assert_eq!(values[0].name(), "variable_name");
    // Distinct cell text, joined in first-occurrence order.
    assert_eq!(values[0].value(), "DOMAIN");
    assert_eq!(values[1].name(), "variable_value");
    assert_eq!(values[1].value(), "AE, XZ, ae");
    assert_eq!(values[2].name(), "dataset_name");
    assert_eq!(values[2].value(), "AE");
}

/// The `dataset_name` prefix leaf reports Incomplete when the
/// dataset declares no name — before any table read.
#[test]
fn dataset_metadata_name_prefix_needs_name() {
    let yaml = dataset_sensitivity_yaml(
        &outputs(&["variable_value"]),
        "  all:\n    - name: variable_name\n      operator: equal_to\n      value: DOMAIN\n      value_is_literal: true\n    - name: dataset_name\n      operator: prefix_not_equal_to\n      prefix: 2\n      value: variable_value\n",
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("target.xpt").with_domain("AE")],
        &ReferenceData::new(),
        &Budget::default(),
        never,
    )
    .expect("the loader does not fail");
    let report = select(report, "target.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
}

/// CORE-900003 verbatim reduced: `Char` fields scan the
/// leading-whitespace regex; numeric fields are never selected.
#[test]
fn variable_metadata_regex() {
    let schema = schema(&[
        ("AETERM", DataType::Utf8, true),
        ("AESEQN", DataType::Int64, true),
    ]);
    let batches = table(
        schema.clone(),
        vec![
            (
                "AETERM",
                utf8(&[Some("ok"), Some(" leading"), Some("  two")]),
            ),
            ("AESEQN", int64(&[Some(1), Some(2), Some(3)])),
        ],
    );
    let yaml = variable_rule_yaml(
        &outputs(&["variable_name", "variable_value"]),
        "  all:\n    - name: variable_data_type\n      operator: equal_to\n      value: Char\n      value_is_literal: true\n    - name: variable_value\n      operator: matches_regex\n      value: ^\\s\n",
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &ReferenceData::new(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "target.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(
        rows(findings),
        [(0, 1, "AETERM".to_string()), (0, 2, "AETERM".to_string())]
    );
    assert_eq!(
        findings[0].values()[1].value(),
        &OutputValue::Text(" leading".to_string())
    );
}

/// CORE-900004 verbatim reduced: a cell fails when non-empty AND
/// equal to `.` — only the bare dot reports.
#[test]
fn variable_metadata_dot() {
    let schema = schema(&[("AETERM", DataType::Utf8, true)]);
    let batches = table(
        schema.clone(),
        vec![(
            "AETERM",
            utf8(&[Some("ok"), Some("."), Some(""), None, Some(". x")]),
        )],
    );
    let yaml = variable_rule_yaml(
        &outputs(&["variable_name", "variable_value"]),
        "  all:\n    - name: variable_data_type\n      operator: equal_to\n      value: Char\n      value_is_literal: true\n    - name: variable_value\n      operator: non_empty\n    - name: variable_value\n      operator: equal_to\n      value: '.'\n      value_is_literal: true\n",
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &ReferenceData::new(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "target.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(rows(findings), [(0, 1, "AETERM".to_string())]);
}

/// The typed extras report per selected field: `variable_data_type`
/// reads `Char`/`Num` off the Arrow type, `variable_length` the
/// Arrow `length` field metadata, `variable_value_length` the
/// cell's Unicode scalar count — `0` for empty text, `null` for
/// null cells and undeclared length.
#[test]
fn variable_metadata_typed_extras() {
    let mut length_metadata = HashMap::new();
    length_metadata.insert("length".to_string(), "8".to_string());
    let schema = Arc::new(Schema::new(vec![
        Field::new("AETERM", DataType::Utf8, true).with_metadata(length_metadata),
        Field::new("AESEQQ", DataType::Utf8, true),
        Field::new("AESEQN", DataType::Int64, true),
    ]));
    let batches = table(
        schema,
        vec![
            ("AETERM", utf8(&[Some("é"), Some("abcd"), None])),
            ("AESEQQ", utf8(&[Some(""), None, Some("x y")])),
            ("AESEQN", int64(&[Some(1), Some(2), Some(3)])),
        ],
    );
    let yaml = variable_rule_yaml(
        &outputs(&[
            "variable_name",
            "variable_value",
            "variable_data_type",
            "variable_length",
            "variable_value_length",
        ]),
        "  all:\n    - name: variable_data_type\n      operator: equal_to\n      value: Char\n      value_is_literal: true\n    - name: variable_value\n      operator: empty\n",
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &ReferenceData::new(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "target.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    // `empty` cells: `AESEQQ` "" row 0 and null row 1, `AETERM`
    // null row 2 — row-major order.
    assert_eq!(
        rows(findings),
        [
            (0, 0, "AESEQQ".to_string()),
            (0, 1, "AESEQQ".to_string()),
            (0, 2, "AETERM".to_string()),
        ]
    );
    let first = findings[0].values();
    assert_eq!(first[2].value(), &OutputValue::Text("Char".to_string()));
    // `AESEQQ` declares no `length` metadata — typed null; the
    // empty cell's character count is 0.
    assert_eq!(first[3].value(), &OutputValue::Null);
    assert_eq!(first[4].value(), &OutputValue::Int64(0));
    // `AETERM` declares `length: 8`; the null cell's count is null.
    let last = findings[2].values();
    assert_eq!(last[3].value(), &OutputValue::Int64(8));
    assert_eq!(last[4].value(), &OutputValue::Null);
}

/// `variable_value_length` counts Unicode scalars — the multibyte
/// `é` cell reports 1.
#[test]
fn variable_metadata_value_length_unicode() {
    let schema = schema(&[("AETERM", DataType::Utf8, true)]);
    let batches = table(
        schema.clone(),
        vec![("AETERM", utf8(&[Some("é"), Some("ab")]))],
    );
    let yaml = variable_rule_yaml(
        &outputs(&["variable_name", "variable_value_length"]),
        "  all:\n    - name: variable_data_type\n      operator: equal_to\n      value: Char\n      value_is_literal: true\n    - name: variable_value\n      operator: equal_to\n      value: é\n      value_is_literal: true\n",
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &ReferenceData::new(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "target.xpt");
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].values()[1].value(), &OutputValue::Int64(1));
}

/// A malformed `length` field metadata reports
/// `invalid_variable_length` only when the column is consumed.
#[test]
fn variable_metadata_malformed_length() {
    let mut bad = HashMap::new();
    bad.insert("length".to_string(), "oops".to_string());
    let schema = Arc::new(Schema::new(vec![
        Field::new("AETERM", DataType::Utf8, true).with_metadata(bad.clone()),
        Field::new("AESEQQ", DataType::Utf8, true).with_metadata(bad),
    ]));
    // The `empty` check consumes no `variable_length` — the
    // malformed metadata is never parsed.
    let yaml = variable_rule_yaml(
        &outputs(&["variable_name"]),
        "  all:\n    - name: variable_data_type\n      operator: equal_to\n      value: Char\n      value_is_literal: true\n    - name: variable_value\n      operator: empty\n",
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &ReferenceData::new(),
        &Budget::default(),
        loader(table(
            schema.clone(),
            vec![
                ("AETERM", utf8(&[Some("x")])),
                ("AESEQQ", utf8(&[Some("y")])),
            ],
        )),
    )
    .expect("the loader does not fail");
    let report = select(report, "target.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    // Outputting `variable_length` consumes it — the malformed
    // declaration reports Incomplete.
    let yaml = variable_rule_yaml(
        &outputs(&["variable_length"]),
        "  all:\n    - name: variable_data_type\n      operator: equal_to\n      value: Char\n      value_is_literal: true\n    - name: variable_value\n      operator: non_empty\n",
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &ReferenceData::new(),
        &Budget::default(),
        loader(table(
            schema,
            vec![
                ("AETERM", utf8(&[Some("x")])),
                ("AESEQQ", utf8(&[Some("y")])),
            ],
        )),
    )
    .expect("the loader does not fail");
    let report = select(report, "target.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "invalid_variable_length");
}

/// A selector matching no submitted column `Skip`s —
/// `no_matching_columns` on a non-empty source, `empty_input` on a
/// zero-row one.
#[test]
fn no_matching_columns_skips() {
    let schema = schema(&[("AETERM", DataType::Utf8, true)]);
    let yaml = dataset_rule_yaml(
        "",
        &outputs(&["variable_name"]),
        "  all:\n    - name: variable_name\n      operator: equal_to\n      value: NOPE\n      value_is_literal: true\n    - name: variable_value\n      operator: non_empty\n",
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &ReferenceData::new(),
        &Budget::default(),
        loader(table(schema.clone(), vec![("AETERM", utf8(&[Some("x")]))])),
    )
    .expect("the loader does not fail");
    let report = select(report, "target.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(report.diagnostic().unwrap().code, "no_matching_columns");
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &ReferenceData::new(),
        &Budget::default(),
        loader(table(schema.clone(), vec![("AETERM", utf8(&[]))])),
    )
    .expect("the loader does not fail");
    let report = select(report, "target.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(report.diagnostic().unwrap().code, "empty_input");
}

/// A selected field whose Arrow type the value leaf cannot
/// consume reports the shared incompatible-type diagnostic. Numeric
/// fields format before regex matching, so this uses a binary field
/// with the Record form's omitted selector.
#[test]
fn selected_column_type_incompatible() {
    let schema = schema(&[("AEBIN", DataType::Binary, true)]);
    let yaml = variable_rule_yaml(
        &outputs(&["variable_name"]),
        "  all:\n    - name: variable_value\n      operator: matches_regex\n      value: ^a\n",
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &ReferenceData::new(),
        &Budget::default(),
        loader(table(
            schema.clone(),
            vec![(
                "AEBIN",
                Arc::new(arrow_array::BinaryArray::from(vec![Some(&b"x"[..])])),
            )],
        )),
    )
    .expect("the loader does not fail");
    let report = select(report, "target.xpt");
    assert_ne!(report.status(), ExecutionStatus::Succeeded);
}

/// Every root-`all` selector must match — the root's children
/// are conjuncts. `equal_to AETERM` alone selects `AETERM` and
/// `ends_with TERM` alone selects `{AETERM, BINTERM}`; only the
/// intersection scans, so `BINTERM` — a binary column the
/// `non_empty` leaf could never consume — never reaches
/// preflight and `AEOTHER`'s empty cell is ignored.
#[test]
fn root_selectors_intersect() {
    let schema = schema(&[
        ("AETERM", DataType::Utf8, true),
        ("BINTERM", DataType::Binary, true),
        ("AEOTHER", DataType::Utf8, true),
    ]);
    let yaml = dataset_rule_yaml(
        "",
        &outputs(&["variable_name"]),
        "  all:\n    - name: variable_name\n      operator: equal_to\n      value: AETERM\n      value_is_literal: true\n    - name: variable_name\n      operator: ends_with\n      value: TERM\n      value_is_literal: true\n    - name: variable_value\n      operator: non_empty\n",
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &ReferenceData::new(),
        &Budget::default(),
        loader(table(
            schema.clone(),
            vec![
                ("AETERM", utf8(&[Some(""), Some("x")])),
                (
                    "BINTERM",
                    Arc::new(arrow_array::BinaryArray::from(vec![
                        Some(&b"xy"[..]),
                        Some(&b"z"[..]),
                    ])),
                ),
                ("AEOTHER", utf8(&[Some("y"), Some("")])),
            ],
        )),
    )
    .expect("the loader does not fail");
    let report = select(report, "target.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(rows(findings), [(0, 1, "AETERM".to_string())]);
}

/// The remaining submitted-cell guardrails: typed operation misuse,
/// row-number Dataset outputs, and wrong sensitivities still reject
/// before any table read.
#[test]
fn submitted_value_guardrails() {
    let unsupported = |outputs: &str, check: &str| {
        let yaml = dataset_rule_yaml("", outputs, check);
        evaluate_rule_on_submission_with_references(
            &yaml,
            &[entry("AE")],
            &ReferenceData::new().with_library(library()),
            &Budget::default(),
            never,
        )
        .expect("the loader does not fail")
    };
    let outs = outputs(&["variable_name"]);
    // A scalar result cannot feed the field-selector membership edge.
    let report = evaluate_rule_on_submission_with_references(
        &dataset_rule_yaml(
            "Operations:\n  - id: $count\n    operator: record_count\n",
            &outs,
            "  all:\n    - name: variable_name\n      operator: is_contained_by\n      value: $count\n    - name: variable_value\n      operator: non_empty\n",
        ),
        &[entry("AE")],
        &ReferenceData::new().with_library(library()),
        &Budget::default(),
        never,
    )
    .expect("the loader does not fail");
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Check.all[0]")
    );

    // An undeclared set id is a definition error — the `$id` has
    // no declared operation to read.
    let submission = unsupported(
        &outs,
        "  all:\n    - name: variable_name\n      operator: is_contained_by\n      value: $required_variables\n    - name: variable_value\n      operator: empty\n",
    );
    assert_eq!(submission.status(), ExecutionStatus::Error);
    assert_eq!(
        submission.diagnostic().unwrap().path.as_deref(),
        Some("Check.all[0].value")
    );

    // A per-row index is not a Dataset-finding output.
    let report = evaluate_rule_on_submission_with_references(
        &dataset_sensitivity_yaml(
            &outputs(&["variable_name", "row_number"]),
            "  all:\n    - name: variable_name\n      operator: equal_to\n      value: DOMAIN\n      value_is_literal: true\n    - name: dataset_name\n      operator: prefix_not_equal_to\n      prefix: 2\n      value: variable_value\n",
        ),
        &[entry("AE")],
        &ReferenceData::new(),
        &Budget::default(),
        never,
    )
    .expect("the loader does not fail");
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Outcome.Output Variables")
    );

    // The variable kind is Record-only.
    let yaml = format!(
        "Core:\n  Id: SUBVAL\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Value Check with Variable Metadata\n\
         Sensitivity: Dataset\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         Outcome:\n  Message: a message\n  Output Variables:\n{outs}\
         Check:\n  all:\n    - name: variable_data_type\n      operator: equal_to\n      value: Char\n      value_is_literal: true\n    - name: variable_value\n      operator: non_empty\n"
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &ReferenceData::new(),
        &Budget::default(),
        never,
    )
    .expect("the loader does not fail");
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Sensitivity")
    );
}

/// Record cell checks admit an omitted selector or value leaf. With
/// no selector every schema field scans; with only a datatype selector
/// every physical cell of the selected fields replays that projected
/// condition. Zero is populated; the null Char cell is covered only by
/// the selector-only scan.
#[test]
fn record_checks_admit_an_omitted_selector_or_value_leaf() {
    let schema = schema(&[
        ("AETERM", DataType::Utf8, true),
        ("AESEQ", DataType::Int64, true),
    ]);
    let make_batch = || {
        batch(
            schema.clone(),
            vec![
                ("AETERM", utf8(&[Some("x"), None])),
                ("AESEQ", int64(&[Some(0), Some(2)])),
            ],
        )
    };
    let outs = outputs(&["variable_name"]);
    let non_empty = "  all:\n    - name: variable_value\n      operator: non_empty\n";
    let datatype = "  all:\n    - name: variable_data_type\n      operator: equal_to\n      value: Char\n      value_is_literal: true\n";
    let value_rows = vec![
        (0, 0, "AETERM".to_string()),
        (0, 0, "AESEQ".to_string()),
        (0, 1, "AESEQ".to_string()),
    ];
    for (yaml, expected) in [
        (dataset_rule_yaml("", &outs, non_empty), value_rows.clone()),
        (variable_rule_yaml(&outs, non_empty), value_rows),
        (
            variable_rule_yaml(&outs, datatype),
            vec![(0, 0, "AETERM".to_string()), (0, 1, "AETERM".to_string())],
        ),
    ] {
        let report = evaluate_rule_on_submission_with_references(
            &yaml,
            &[entry("AE")],
            &ReferenceData::new(),
            &Budget::default(),
            loader(vec![make_batch()]),
        )
        .expect("the loader does not fail");
        let report = select(report, "target.xpt");
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
        assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
        assert_eq!(rows(report.record_findings()), expected);
    }
}

#[test]
fn numeric_cell_output_preserves_float32_and_decimal_values() {
    let schema = schema(&[
        ("F32", DataType::Float32, true),
        ("DEC", DataType::Decimal128(38, 2), true),
    ]);
    let batches = vec![batch(
        schema.clone(),
        vec![
            ("F32", float32(&[Some(0.5), None])),
            ("DEC", decimal128(&[Some(120), Some(0)], 38, 2)),
        ],
    )];
    let report = evaluate_rule_on_submission(
        &dataset_rule_yaml(
            "",
            &outputs(&["variable_name", "variable_value"]),
            "  all:
    - name: variable_value
      operator: non_empty
",
        ),
        &[entry("EX")],
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "target.xpt");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.record_findings().len(), 3);
    assert_eq!(
        report.record_findings()[0].values()[1].value(),
        &OutputValue::Float64(0.5)
    );
    assert_eq!(
        report.record_findings()[1].values()[1].value(),
        &OutputValue::Decimal128(120, 2)
    );
    assert_eq!(
        report.record_findings()[2].values()[1].value(),
        &OutputValue::Decimal128(0, 2)
    );
}

// -----------------------------------------------------------------
// CORE-900005 — `Value Check with Variable Metadata` at
// `Sensitivity: Group`: the `use_rule_type_table` `max` over
// `variable_value_length` grouped by `variable_name` projects each
// selected field's own measured text maximum (UTF8 scalar count,
// null-preserving) as a nullable `Int64` column beside every
// scanned cell row. Findings regroup one `GroupFinding` per failed
// variable keyed by `variable_name`; contributors are the real
// failing cells with their original row coordinates.

/// The verbatim CORE-900005 YAML.
const SUBMITTED_VALUE_LENGTH_RULE: &str =
    include_str!("../fixtures/submitted_value/submitted_value_length.yaml");

/// A nullable `Utf8` field declaring `length` metadata.
fn length_field(name: &str, length: &str) -> Field {
    Field::new(name, DataType::Utf8, true)
        .with_metadata(HashMap::from([("length".to_string(), length.to_string())]))
}

/// A `RELATIONSHIP`-class entry the CORE-900005 scope admits —
/// `Supplemental` for the `SUPP--` domain selector, `Regular` for
/// the exact `RELREC` domain.
fn rel_entry<'a>(id: &'a str, name: &'a str, kind: DatasetKind) -> DatasetEntry<'a> {
    DatasetEntry::new(id)
        .with_name(name)
        .with_domain(name)
        .with_kind(kind)
        .with_class("RELATIONSHIP")
}

/// `(batch_ordinal, global_row)` origins of one group's row
/// contributors.
fn origins(group: &core_rs::GroupFinding) -> Vec<(usize, usize)> {
    group
        .contributors()
        .iter()
        .map(|finding| (finding.origin().batch_ordinal, finding.origin().global_row))
        .collect()
}

/// A named output's `Int64` cell — `None` for a null.
fn int_output(outputs: &[core_rs::NamedOutputValue], name: &str) -> Option<i64> {
    match outputs.iter().find(|output| output.name() == name) {
        Some(output) => match output.value() {
            OutputValue::Int64(value) => Some(*value),
            OutputValue::Null => None,
            other => panic!("expected an Int64 cell for {name}, found {other:?}"),
        },
        None => panic!("no output named {name}"),
    }
}

/// CORE-900005 verbatim over a `SUPPQS` supplemental and a `RELREC`
/// regular dataset — plus an `AE` entry the scope excludes whose
/// loader must never run.
///
/// `QVAL` declares length 9 and measures 3 scalars (`a日b` counts 3
/// UTF8 scalars, not 5 bytes) → `variable_length > $id` fails on
/// every cell. `QEMPTY` holds only empty text → measured `0`, a
/// real `Int64(0)` distinct from null, failing the
/// `variable_length > 1` arm. `QNULL` is all-null → `$id` stays
/// `Null`, still failing `variable_length > 1`. `QOK` declares
/// exactly its measured 3 → passes. The raw `variable_value_length`
/// column is `Num`: the `Char` selector never picks it, so its
/// declared `999` cannot leak into the projected maximum.
#[test]
fn submitted_value_length_evaluation() {
    let schema = Arc::new(Schema::new(vec![
        length_field("QVAL", "9"),
        length_field("QEMPTY", "4"),
        length_field("QNULL", "2"),
        length_field("QOK", "3"),
        Field::new("variable_value_length", DataType::Int64, true)
            .with_metadata(HashMap::from([("length".to_string(), "999".to_string())])),
    ]));
    let suppqs_batches = vec![
        batch(
            schema.clone(),
            vec![
                ("QVAL", utf8(&[Some("x"), Some("yz")])),
                ("QEMPTY", utf8(&[Some(""), Some("")])),
                ("QNULL", utf8(&[None, None])),
                ("QOK", utf8(&[Some("ab"), Some("abc")])),
                (
                    "variable_value_length",
                    int64(&[Some(1_000_000), Some(2_000_000)]),
                ),
            ],
        ),
        batch(
            schema.clone(),
            vec![
                ("QVAL", utf8(&[])),
                ("QEMPTY", utf8(&[])),
                ("QNULL", utf8(&[])),
                ("QOK", utf8(&[])),
                ("variable_value_length", int64(&[])),
            ],
        ),
        batch(
            schema.clone(),
            vec![
                ("QVAL", utf8(&[Some("a日b")])),
                ("QEMPTY", utf8(&[Some("")])),
                ("QNULL", utf8(&[None])),
                ("QOK", utf8(&[Some("c")])),
                ("variable_value_length", int64(&[Some(9_999_999)])),
            ],
        ),
    ];
    let relrec_schema = Arc::new(Schema::new(vec![length_field("RDOMAIN", "8")]));
    let relrec_batches = table(
        relrec_schema,
        vec![("RDOMAIN", utf8(&[Some("AE"), Some("LB")]))],
    );

    let submission = evaluate_rule_on_submission(
        SUBMITTED_VALUE_LENGTH_RULE,
        &[
            rel_entry("suppqs-id", "SUPPQS", DatasetKind::Supplemental),
            rel_entry("relrec-id", "RELREC", DatasetKind::Regular),
            DatasetEntry::new("ae-id")
                .with_name("AE")
                .with_domain("AE")
                .with_kind(DatasetKind::Regular)
                .with_class("FINDINGS"),
        ],
        &Budget::default(),
        |id: &str| -> Result<Option<Vec<RecordBatch>>, String> {
            match id {
                "suppqs-id" => Ok(Some(suppqs_batches.clone())),
                "relrec-id" => Ok(Some(relrec_batches.clone())),
                _ => panic!("a scope-excluded dataset is never loaded"),
            }
        },
    )
    .expect("evaluation");
    assert_eq!(submission.reports().len(), 3);

    let suppqs = report(&submission, "suppqs-id");
    assert_eq!(suppqs.outcome(), Some(CheckOutcome::Fail));
    assert!(suppqs.diagnostic().is_none());
    let groups = suppqs.group_findings();
    assert_eq!(groups.len(), 3);

    // First failing row, then within-batch schema order: every
    // failing field owns row 0, so schema order decides.
    let qval = &groups[0];
    assert_eq!(qval.key().len(), 1);
    assert_eq!(qval.key()[0].name(), "variable_name");
    assert_eq!(
        qval.key()[0].value(),
        &OutputValue::Text("QVAL".to_string())
    );
    // Real row contributors only — no schema-item contributors.
    assert!(qval.variable_contributors().is_empty());
    assert_eq!(origins(qval), [(0, 0), (0, 1), (2, 2)]);
    let values = qval.contributors()[0].values();
    assert_eq!(int_output(values, "$max_variable_value_length"), Some(3));
    assert_eq!(int_output(values, "variable_length"), Some(9));

    let qempty = &groups[1];
    assert_eq!(
        qempty.key()[0].value(),
        &OutputValue::Text("QEMPTY".to_string())
    );
    assert_eq!(origins(qempty), [(0, 0), (0, 1), (2, 2)]);
    // Empty text measures a real `0`, never a null.
    assert_eq!(
        int_output(
            qempty.contributors()[0].values(),
            "$max_variable_value_length"
        ),
        Some(0)
    );

    let qnull = &groups[2];
    assert_eq!(
        qnull.key()[0].value(),
        &OutputValue::Text("QNULL".to_string())
    );
    assert_eq!(origins(qnull), [(0, 0), (0, 1), (2, 2)]);
    // An all-null column's maximum is `null`, not `0` — the
    // `$id empty` arm fired, not `equal_to 0`.
    assert_eq!(
        int_output(
            qnull.contributors()[0].values(),
            "$max_variable_value_length"
        ),
        None
    );

    let relrec = report(&submission, "relrec-id");
    assert_eq!(relrec.outcome(), Some(CheckOutcome::Fail));
    let groups = relrec.group_findings();
    assert_eq!(groups.len(), 1);
    assert_eq!(
        groups[0].key()[0].value(),
        &OutputValue::Text("RDOMAIN".to_string())
    );
    assert_eq!(origins(&groups[0]), [(0, 0), (0, 1)]);
    assert_eq!(
        int_output(
            groups[0].contributors()[0].values(),
            "$max_variable_value_length"
        ),
        Some(2)
    );

    let ae = report(&submission, "ae-id");
    assert_eq!(ae.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(ae.diagnostic().map(|d| d.code), Some("out_of_scope"));
}

/// A reduced Group-form rule carrying the exact CORE-900005 projected
/// `max` operation, with customizable outputs and value leaf.
fn group_max_rule_yaml(outputs: &str, value_leaf: &str) -> String {
    format!(
        "Core:\n  Id: SUBVAL\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Value Check with Variable Metadata\n\
         Sensitivity: Group\n\
         Grouping_Variables:\n  - variable_name\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         Operations:\n  - id: $max_variable_value_length\n    name: variable_value_length\n    operator: max\n    group:\n      - variable_name\n    use_rule_type_table: true\n\
         Outcome:\n  Message: a message\n  Output Variables:\n{outputs}\
         Check:\n  all:\n    - name: variable_data_type\n      operator: equal_to\n      value: Char\n      value_is_literal: true\n{value_leaf}"
    )
}

/// An empty physical field name is still a cell-lane key. The keyed
/// producer must not inherit the submission-global aggregate's empty-key
/// skip: rows whose repeated `variable_name` is empty resolve that
/// lane's measured maximum exactly like any other exact key.
#[test]
fn empty_field_name_remains_a_key() {
    let schema = schema(&[("", DataType::Utf8, true)]);
    let batches = table(schema, vec![("", utf8(&[Some("ab"), Some("c")]))]);
    let yaml = group_max_rule_yaml(
        &outputs(&["variable_name", "$max_variable_value_length"]),
        "    - name: $max_variable_value_length\n      operator: equal_to\n      value: 2\n",
    );
    let budget = Budget::default();
    let submission = evaluate_rule_on_submission(&yaml, &[entry("AE")], &budget, loader(batches))
        .expect("evaluation");
    let report = report(&submission, "target.xpt");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    // The composed base + binder projection permits are scan-unit
    // working memory: nothing remains reserved after evaluation.
    assert_eq!(budget.usage().0, 0);
    let groups = report.group_findings();
    assert_eq!(groups.len(), 1);
    assert_eq!(
        groups[0].key()[0].value(),
        &OutputValue::Text(String::new())
    );
    assert_eq!(
        int_output(
            groups[0].contributors()[0].values(),
            "$max_variable_value_length"
        ),
        Some(2)
    );
}

/// When the check itself never references the operation, output
/// resolution still registers the keyed `$id` projection before the
/// evaluator metadata and scan batches are built.
#[test]
fn output_only_reference_registers_projection() {
    let schema = schema(&[("A", DataType::Utf8, true)]);
    let batches = table(schema, vec![("A", utf8(&[Some("x"), Some("yz")]))]);
    let yaml = group_max_rule_yaml(
        &outputs(&["variable_name", "$max_variable_value_length"]),
        "    - name: variable_value_length\n      operator: equal_to\n      value: 1\n",
    );
    let submission =
        evaluate_rule_on_submission(&yaml, &[entry("AE")], &Budget::default(), loader(batches))
            .expect("evaluation");
    let report = report(&submission, "target.xpt");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    let groups = report.group_findings();
    assert_eq!(groups.len(), 1);
    assert_eq!(origins(&groups[0]), [(0, 0)]);
    assert_eq!(
        int_output(
            groups[0].contributors()[0].values(),
            "$max_variable_value_length"
        ),
        Some(2)
    );
}

/// A selected non-text field keeps a typed-null maximum. The value is
/// keyed like any other selected lane rather than becoming zero, while
/// unselected text cannot contaminate the measurement.
#[test]
fn non_text_field_projects_typed_null_maximum() {
    let schema = schema(&[
        ("N", DataType::Int64, true),
        ("UNSELECTED", DataType::Utf8, true),
    ]);
    let batches = table(
        schema,
        vec![
            ("N", int64(&[Some(1), None])),
            ("UNSELECTED", utf8(&[Some("very long"), Some("very long")])),
        ],
    );
    let yaml = group_max_rule_yaml(
        &outputs(&["variable_name", "$max_variable_value_length"]),
        "    - name: $max_variable_value_length\n      operator: empty\n",
    )
    .replacen("value: Char", "value: Num", 1);
    let submission =
        evaluate_rule_on_submission(&yaml, &[entry("AE")], &Budget::default(), loader(batches))
            .expect("evaluation");
    let report = report(&submission, "target.xpt");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    let groups = report.group_findings();
    assert_eq!(groups.len(), 1);
    assert_eq!(
        int_output(
            groups[0].contributors()[0].values(),
            "$max_variable_value_length"
        ),
        None
    );
}

/// A zero-row input performs the same zero-row metadata preflight but
/// never materializes or scans a synthetic cell row.
#[test]
fn zero_row_input_stays_empty_skip() {
    let schema = schema(&[("A", DataType::Utf8, true)]);
    let batches = table(schema, vec![("A", utf8(&[]))]);
    let yaml = group_max_rule_yaml(
        &outputs(&["variable_name", "$max_variable_value_length"]),
        "    - name: $max_variable_value_length\n      operator: empty\n",
    );
    let submission =
        evaluate_rule_on_submission(&yaml, &[entry("AE")], &Budget::default(), loader(batches))
            .expect("evaluation");
    let report = report(&submission, "target.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(
        report.diagnostic().map(|diagnostic| diagnostic.code),
        Some("empty_input")
    );
    assert!(report.group_findings().is_empty());
}

/// The Group shape's guardrails: the exact `[variable_name]`
/// grouping and keyed `use_rule_type_table` `max` operations.
#[test]
fn guardrails() {
    let check = "  all:\n    - name: variable_data_type\n      operator: equal_to\n      value: Char\n      value_is_literal: true\n    - any:\n        - all:\n            - name: $max_variable_value_length\n              operator: greater_than\n              value: 0\n            - name: variable_length\n              operator: greater_than\n              value: $max_variable_value_length\n        - all:\n            - any:\n                - name: $max_variable_value_length\n                  operator: equal_to\n                  value: 0\n                - name: $max_variable_value_length\n                  operator: empty\n            - name: variable_length\n              operator: greater_than\n              value: 1\n";
    let yaml = |ops: &str, grouping: &str, sensitivity: &str| {
        format!(
            "Core:\n  Id: SUBVAL\n  Version: \"1\"\n  Status: Draft\n\
             Description: a test rule\n\
             Executability: Fully Executable\n\
             Authorities:\n  - Organization: CDISC\n\
             Rule Type: Value Check with Variable Metadata\n\
             Sensitivity: {sensitivity}\n\
             {grouping}\
             Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
             {ops}\
             Outcome:\n  Message: a message\n  Output Variables:\n    - variable_name\n    - $max_variable_value_length\n    - variable_length\n\
             Check:\n{check}"
        )
    };
    let reject = |yaml: &str| {
        evaluate_rule_on_submission_with_references(
            yaml,
            &[entry("AE")],
            &ReferenceData::new(),
            &Budget::default(),
            never,
        )
        .expect("the loader does not fail")
    };

    let assert_rejection =
        |submission: SubmissionReport, status: ExecutionStatus, code: &str, path: &str| {
            let diagnostic = submission.diagnostic().expect("a diagnostic");
            assert_eq!(
                (
                    submission.status(),
                    diagnostic.code,
                    diagnostic.path.as_deref()
                ),
                (status, code, Some(path))
            );
        };

    // `dataset_name` is outside the Group form's fixed projection,
    // so this exact composite key list is an invalid definition
    // before any load — not merely an unadopted shape.
    let submission = reject(&yaml(
        "Operations:\n  - id: $max_variable_value_length\n    name: variable_value_length\n    operator: max\n    group:\n      - variable_name\n    use_rule_type_table: true\n",
        "Grouping_Variables:\n  - variable_name\n  - dataset_name\n",
        "Group",
    ));
    assert_rejection(
        submission,
        ExecutionStatus::Error,
        "invalid_definition",
        "Grouping_Variables[1]",
    );

    // `use_rule_type_table: false` is a raw max; raw metadata group names are invalid.
    let submission = reject(&yaml(
        "Operations:\n  - id: $max_variable_value_length\n    name: variable_value_length\n    operator: max\n    group:\n      - variable_name\n    use_rule_type_table: false\n",
        "Grouping_Variables:\n  - variable_name\n",
        "Group",
    ));
    assert_rejection(
        submission,
        ExecutionStatus::Error,
        "invalid_definition",
        "Operations[0].group[0]",
    );

    // A different `name` is not the projected operation, and its raw group is invalid.
    let submission = reject(&yaml(
        "Operations:\n  - id: $max_variable_value_length\n    name: variable_name\n    operator: max\n    group:\n      - variable_name\n    use_rule_type_table: true\n",
        "Grouping_Variables:\n  - variable_name\n",
        "Group",
    ));
    assert_rejection(
        submission,
        ExecutionStatus::Error,
        "invalid_definition",
        "Operations[0].group[0]",
    );

    // Without `group`, the raw metadata name is invalid for this operation shape.
    let submission = reject(&yaml(
        "Operations:\n  - id: $max_variable_value_length\n    name: variable_value_length\n    operator: max\n    use_rule_type_table: true\n",
        "Grouping_Variables:\n  - variable_name\n",
        "Group",
    ));
    assert_rejection(
        submission,
        ExecutionStatus::Error,
        "invalid_definition",
        "Operations[0].name",
    );
}

/// `Value Check with Variable Metadata`, Record sensitivity, with an
/// operation block.
fn variable_rule_ops_yaml(ops: &str, outputs: &str, check: &str) -> String {
    format!(
        "Core:\n  Id: SUBVAL\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Value Check with Variable Metadata\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         {ops}\
         Outcome:\n  Message: a message\n  Output Variables:\n{outputs}\
         Check:\n{check}"
    )
}

/// Generalized dataset-metadata selectors are ordinary typed leaves
/// over schema-invariant columns, including string operators, regex,
/// negation, membership, and Boolean composition.
#[test]
fn dataset_metadata_generalized_selectors() {
    let schema = schema(&[
        ("AETERM", DataType::Utf8, true),
        ("AEENDTC", DataType::Utf8, true),
        ("BETERM", DataType::Utf8, true),
    ]);
    let make_batches = || {
        table(
            schema.clone(),
            vec![
                ("AETERM", utf8(&[Some("")])),
                ("AEENDTC", utf8(&[Some("")])),
                ("BETERM", utf8(&[Some("")])),
            ],
        )
    };
    let cases: [(&str, Vec<String>); 6] = [
        (
            "name: variable_name\n      operator: starts_with\n      value: AE\n      value_is_literal: true",
            vec!["AETERM".into(), "AEENDTC".into()],
        ),
        (
            "name: variable_name\n      operator: matches_regex\n      value: ^AE",
            vec!["AETERM".into(), "AEENDTC".into()],
        ),
        (
            "not:\n        name: variable_name\n        operator: starts_with\n        value: AE\n        value_is_literal: true",
            vec!["BETERM".into()],
        ),
        (
            "name: variable_name\n      operator: is_not_contained_by\n      value: [AETERM]",
            vec!["AEENDTC".into(), "BETERM".into()],
        ),
        (
            "any:\n      - name: variable_name\n        operator: starts_with\n        value: AE\n        value_is_literal: true\n      - name: variable_name\n        operator: equal_to\n        value: BETERM\n        value_is_literal: true",
            vec!["AETERM".into(), "AEENDTC".into(), "BETERM".into()],
        ),
        (
            "all:\n      - name: variable_name\n        operator: starts_with\n        value: AE\n        value_is_literal: true\n      - name: variable_name\n        operator: ends_with\n        value: TERM\n        value_is_literal: true",
            vec!["AETERM".into()],
        ),
    ];
    for (selector, expected) in cases {
        let yaml = dataset_rule_yaml(
            "",
            &outputs(&["variable_name"]),
            &format!(
                "  all:\n    - {selector}\n    - name: variable_value\n      operator: empty\n"
            ),
        );
        let submission = evaluate_rule_on_submission_with_references(
            &yaml,
            &[entry("AE")],
            &ReferenceData::new(),
            &Budget::default(),
            loader(make_batches()),
        )
        .expect("the loader does not fail");
        let report = select(submission, "target.xpt");
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "selector {selector}: {:?}",
            report.diagnostic()
        );
        let mut names: Vec<String> = report
            .record_findings()
            .iter()
            .map(|finding| finding.variable_name().unwrap().to_string())
            .collect();
        names.sort();
        let mut expected = expected;
        expected.sort();
        assert_eq!(names, expected, "selector {selector}");
    }
}

/// Selector Kleene logic is not ordinary row Boolean propagation:
/// `NoMatch AND Indeterminate` stays `NoMatch`, while `Match OR
/// Indeterminate` stays `Match`.
#[test]
fn dataset_metadata_selector_kleene_logic() {
    let operations = "Operations:\n  - id: $seen\n    operator: distinct\n    name: ABSENT\n  - id: $selected\n    operator: intersect\n    name: [EXISTING_COL]\n    subtract: $seen\n";
    let schema = schema(&[("EXISTING_COL", DataType::Utf8, true)]);
    let batches = || table(schema.clone(), vec![("EXISTING_COL", utf8(&[Some("")]))]);

    let all_yaml = dataset_rule_yaml(
        operations,
        &outputs(&["variable_name"]),
        "  all:\n    - all:\n      - name: variable_name\n        operator: equal_to\n        value: NO_SUCH_COL\n        value_is_literal: true\n      - name: variable_name\n        operator: is_contained_by\n        value: $selected\n    - name: variable_value\n      operator: empty\n",
    );
    let submission = evaluate_rule_on_submission_with_references(
        &all_yaml,
        &[entry("AE")],
        &ReferenceData::new(),
        &Budget::default(),
        loader(batches()),
    )
    .expect("the loader does not fail");
    let report = select(submission, "target.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(report.diagnostic().unwrap().code, "no_matching_columns");

    let any_yaml = dataset_rule_yaml(
        operations,
        &outputs(&["variable_name"]),
        "  all:\n    - any:\n      - name: variable_name\n        operator: equal_to\n        value: EXISTING_COL\n        value_is_literal: true\n      - name: variable_name\n        operator: is_contained_by\n        value: $selected\n    - name: variable_value\n      operator: empty\n",
    );
    let submission = evaluate_rule_on_submission_with_references(
        &any_yaml,
        &[entry("AE")],
        &ReferenceData::new(),
        &Budget::default(),
        loader(batches()),
    )
    .expect("the loader does not fail");
    let report = select(submission, "target.xpt");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        rows(report.record_findings()),
        [(0, 0, "EXISTING_COL".to_string())]
    );
}

/// `variable_length` is a schema-level selector column in the Record
/// form: only fields whose declared length satisfies it scan.
#[test]
fn variable_metadata_length_selector() {
    let schema = Arc::new(Schema::new(vec![
        length_field("QLONG", "4"),
        length_field("QSHORT", "2"),
    ]));
    let batches = table(
        schema,
        vec![
            ("QLONG", utf8(&[Some("x"), None])),
            ("QSHORT", utf8(&[None, None])),
        ],
    );
    let yaml = variable_rule_yaml(
        &outputs(&["variable_name"]),
        "  all:
    - name: variable_length
      operator: greater_than
      value: 3
    - name: variable_value
      operator: empty
",
    );
    let submission = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &ReferenceData::new(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(submission, "target.xpt");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(
        rows(report.record_findings()),
        [(0, 1, "QLONG".to_string())]
    );
}

/// Row-positional operations remain outside both submitted-cell
/// rowspaces, while scalar and set operations compose in selector and
/// value subtrees.
#[test]
fn submitted_cell_rowspace_operation_admission() {
    let positional = [
        "  - id: $mapped\n    operator: map\n    map:\n      - USUBJID: s1\n        output: x\n",
        "  - id: $parts\n    operator: split_by\n    name: AETERM\n    delimiter: \";\"\n",
        "  - id: $valid\n    operator: valid_external_dictionary_code\n    name: AETERM\n    external_dictionary_type: meddra\n    dictionary_term_type: PT\n",
    ];
    for operations in positional {
        for variable in [false, true] {
            let ops = format!("Operations:\n{operations}");
            let yaml = if variable {
                variable_rule_ops_yaml(
                    &ops,
                    &outputs(&["variable_name"]),
                    "  all:\n    - name: variable_value\n      operator: non_empty\n",
                )
            } else {
                dataset_rule_yaml(
                    &ops,
                    &outputs(&["variable_name"]),
                    "  all:\n    - name: variable_value\n      operator: non_empty\n",
                )
            };
            let submission = evaluate_rule_on_submission_with_references(
                &yaml,
                &[entry("AE")],
                &ReferenceData::new(),
                &Budget::default(),
                never,
            )
            .expect("the loader does not fail");
            assert_eq!(submission.status(), ExecutionStatus::Unsupported);
            assert_eq!(
                submission.diagnostic().unwrap().code,
                "unsupported_definition"
            );
        }
    }

    let operations = "Operations:\n  - id: $dataset_name\n    operator: extract_metadata\n    name: dataset_name\n  - id: $selected\n    operator: minus\n    name: [AETERM]\n    subtract: []\n  - id: $values\n    operator: minus\n    name: [AE]\n    subtract: []\n";
    let check = "  all:\n    - name: variable_name\n      operator: is_contained_by\n      value: $selected\n    - name: variable_value\n      operator: is_contained_by\n      value: $values\n    - name: variable_value\n      operator: equal_to\n      value: $dataset_name\n";
    let schema = schema(&[("AETERM", DataType::Utf8, true)]);
    let batches = || table(schema.clone(), vec![("AETERM", utf8(&[Some("AE")]))]);
    for variable in [false, true] {
        let yaml = if variable {
            variable_rule_ops_yaml(operations, &outputs(&["variable_name"]), check)
        } else {
            dataset_rule_yaml(operations, &outputs(&["variable_name"]), check)
        };
        let submission = evaluate_rule_on_submission_with_references(
            &yaml,
            &[entry("AE")],
            &ReferenceData::new(),
            &Budget::default(),
            loader(batches()),
        )
        .expect("the loader does not fail");
        let report = select(submission, "target.xpt");
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "variable={variable}: {:?}",
            report.diagnostic()
        );
        assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    }
}

/// Dataset sensitivity merges several selected fields: failing rows
/// deduplicate in original global row order, while output value groups
/// concatenate in selected-field schema order.
#[test]
fn dataset_metadata_dataset_multi_field_aggregation() {
    let schema = schema(&[
        ("COL1", DataType::Utf8, true),
        ("COL2", DataType::Utf8, true),
    ]);
    let batches = table(
        schema,
        vec![
            (
                "COL1",
                utf8(&[Some("OK"), None, Some("OK"), None, Some("BAD")]),
            ),
            (
                "COL2",
                utf8(&[Some("OK"), Some("BAD"), None, Some("OK"), Some("BAD")]),
            ),
        ],
    );
    let yaml = dataset_sensitivity_yaml(
        &outputs(&["variable_name", "variable_value"]),
        "  all:\n    - name: variable_name\n      operator: is_contained_by\n      value: [COL1, COL2]\n    - name: variable_value\n      operator: equal_to\n      value: BAD\n      value_is_literal: true\n",
    );
    let submission = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &ReferenceData::new(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(submission, "target.xpt");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    let finding = report.dataset_finding().expect("a dataset finding");
    let origins: Vec<usize> = finding
        .failing_rows()
        .iter()
        .map(|origin| origin.global_row)
        .collect();
    assert_eq!(origins, [1, 4]);
    assert_eq!(finding.values()[0].name(), "variable_name");
    assert_eq!(finding.values()[0].value(), "COL1, COL2");
    assert_eq!(
        finding.values()[0]
            .contributions()
            .iter()
            .map(|contribution| contribution.value())
            .collect::<Vec<_>>(),
        ["COL1", "COL2"]
    );
    assert_eq!(finding.values()[1].name(), "variable_value");
    assert_eq!(finding.values()[1].value(), "OK, BAD");
    let contribution_rows: Vec<Vec<usize>> = finding.values()[1]
        .contributions()
        .iter()
        .map(|contribution| {
            contribution
                .rows()
                .iter()
                .map(|origin| origin.global_row)
                .collect()
        })
        .collect();
    assert_eq!(contribution_rows, [vec![0, 2, 3], vec![4, 1]]);
}

/// Dataset sensitivity also binds rowspace-independent operation
/// results inside arbitrary value predicates. Output projection keeps
/// the established whole-column contribution contract.
#[test]
fn dataset_metadata_dataset_sensitivity_operation_value_check() {
    let schema = schema(&[("COL1", DataType::Utf8, true)]);
    let batches = table(
        schema,
        vec![("COL1", utf8(&[Some("OK"), Some("BAD"), Some("OK")]))],
    );
    let yaml = dataset_sensitivity_yaml(
        &outputs(&["variable_name", "variable_value"]),
        "  all:
    - name: variable_name
      operator: equal_to
      value: COL1
      value_is_literal: true
    - name: variable_value
      operator: is_not_contained_by
      value: $allowed
",
    )
    .replace(
        "Outcome:",
        "Operations:
  - id: $allowed
    operator: minus
    name: [OK]
    subtract: []
Outcome:",
    );
    let submission = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &ReferenceData::new(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(submission, "target.xpt");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    let finding = report.dataset_finding().expect("a dataset finding");
    assert_eq!(
        finding
            .failing_rows()
            .iter()
            .map(|origin| origin.global_row)
            .collect::<Vec<_>>(),
        [1]
    );
    assert_eq!(finding.values()[1].name(), "variable_value");
    assert_eq!(finding.values()[1].value(), "OK, BAD");
    let contribution_rows: Vec<Vec<usize>> = finding.values()[1]
        .contributions()
        .iter()
        .map(|contribution| {
            contribution
                .rows()
                .iter()
                .map(|origin| origin.global_row)
                .collect()
        })
        .collect();
    assert_eq!(contribution_rows, [vec![0, 2], vec![1]]);
}

/// Variable metadata selectors also generalize beyond datatype
/// literals, and the value scan admits ordinary string and operation
/// membership leaves.
#[test]
fn variable_metadata_generalized_selectors_and_values() {
    let operations =
        "Operations:\n  - id: $values\n    operator: minus\n    name: [bad]\n    subtract: []\n";
    let schema = schema(&[
        ("AETERM", DataType::Utf8, true),
        ("BETERM", DataType::Utf8, true),
        ("AESEQ", DataType::Int64, true),
    ]);
    let batches = table(
        schema,
        vec![
            ("AETERM", utf8(&[Some("bad"), Some("ok")])),
            ("BETERM", utf8(&[Some("bad"), Some("bad")])),
            ("AESEQ", int64(&[Some(1), Some(2)])),
        ],
    );
    let yaml = variable_rule_ops_yaml(
        operations,
        &outputs(&["variable_name", "variable_value"]),
        "  all:\n    - all:\n      - name: variable_data_type\n        operator: equal_to\n        value: Char\n        value_is_literal: true\n      - not:\n          name: variable_name\n          operator: starts_with\n          value: BE\n          value_is_literal: true\n    - any:\n      - name: variable_value\n        operator: starts_with\n        value: bad\n        value_is_literal: true\n      - name: variable_value\n        operator: is_contained_by\n        value: $values\n",
    );
    let submission = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &ReferenceData::new(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(submission, "target.xpt");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(
        rows(report.record_findings()),
        [(0, 0, "AETERM".to_string())]
    );
}

/// The selector input is working memory sized before any Arrow builder
/// runs: even one field repeated over a large submission dataset name
/// must exceed a tight working budget cleanly and release the partial
/// reservation through the report path.
#[test]
fn selector_schema_budget_includes_repeated_dataset_name() {
    let long_name = "A".repeat(2048);
    let batches = table(
        schema(&[("COL1", DataType::Utf8, true)]),
        vec![("COL1", utf8(&[Some("x")]))],
    );
    let yaml = dataset_rule_yaml(
        "",
        &outputs(&["variable_name"]),
        "  all:\n    - name: dataset_name\n      operator: non_empty\n    - name: variable_value\n      operator: empty\n",
    );
    let budget = Budget::new(Some(512), None);
    let entry = DatasetEntry::new("target.xpt")
        .with_name(&long_name)
        .with_domain(&long_name);
    let submission = evaluate_rule_on_submission(&yaml, &[entry], &budget, loader(batches))
        .expect("the loader does not fail");
    let report = report(&submission, "target.xpt");
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().map(|diagnostic| diagnostic.code),
        Some("evaluation_error"),
        "{:?}",
        report.diagnostic()
    );
    assert!(
        report
            .diagnostic()
            .is_some_and(|diagnostic| diagnostic.message.contains("working set capacity exceeded")),
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(budget.usage().0, 0);
}

/// Multi-field Dataset aggregation charges per-field projections and
/// duplicate failing rows to working memory only. A result budget exactly
/// as large as the retained merged finding therefore fits: temporary
/// per-field outputs never consume the result pool.
#[test]
fn dataset_multi_field_budget_retains_only_the_merged_finding() {
    let make_batches = || {
        table(
            schema(&[
                ("COL1", DataType::Utf8, true),
                ("COL2", DataType::Utf8, true),
            ]),
            vec![
                (
                    "COL1",
                    utf8(&[Some("OK"), None, Some("OK"), None, Some("BAD")]),
                ),
                (
                    "COL2",
                    utf8(&[Some("OK"), Some("BAD"), None, Some("OK"), Some("BAD")]),
                ),
            ],
        )
    };
    let yaml = dataset_sensitivity_yaml(
        &outputs(&["variable_name", "variable_value"]),
        "  all:\n    - name: variable_name\n      operator: is_contained_by\n      value: [COL1, COL2]\n    - name: variable_value\n      operator: equal_to\n      value: BAD\n      value_is_literal: true\n",
    );

    let unlimited = Budget::default();
    let submission = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &ReferenceData::new(),
        &unlimited,
        loader(make_batches()),
    )
    .expect("the loader does not fail");
    let baseline = select(submission, "target.xpt");
    assert_eq!(
        baseline.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        baseline.diagnostic()
    );
    let (working, result_bytes) = unlimited.usage();
    assert_eq!(working, 0);
    assert!(result_bytes > 0);

    let tight = Budget::new(None, Some(result_bytes));
    let submission = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &ReferenceData::new(),
        &tight,
        loader(make_batches()),
    )
    .expect("the loader does not fail");
    let report = select(submission, "target.xpt");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "tight result budget must fit only the merged finding: {:?}",
        report.diagnostic()
    );
    assert_eq!(tight.usage().0, 0);
    assert!(tight.usage().1 <= result_bytes);
}

/// A multi-field scan can project only one failing field. Its merged
/// output is still result-owned, so a budget one byte below the final
/// finding rejects the evaluation instead of borrowing the dropped
/// working reservation.
#[test]
fn dataset_multi_field_single_failing_field_charges_result_budget() {
    let make_batches = || {
        table(
            schema(&[
                ("COL1", DataType::Utf8, true),
                ("COL2", DataType::Utf8, true),
            ]),
            vec![
                ("COL1", utf8(&[Some("OK"), Some("BAD"), Some("OK")])),
                ("COL2", utf8(&[Some("OK"), Some("OK"), Some("OK")])),
            ],
        )
    };
    let yaml = dataset_sensitivity_yaml(
        &outputs(&["variable_name", "variable_value"]),
        "  all:\n    - name: variable_name\n      operator: is_contained_by\n      value: [COL1, COL2]\n    - name: variable_value\n      operator: equal_to\n      value: BAD\n      value_is_literal: true\n",
    );

    let unlimited = Budget::default();
    let submission = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &ReferenceData::new(),
        &unlimited,
        loader(make_batches()),
    )
    .expect("the loader does not fail");
    let baseline = select(submission, "target.xpt");
    assert_eq!(
        baseline.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        baseline.diagnostic()
    );
    let finding = baseline.dataset_finding().expect("a dataset finding");
    assert_eq!(
        finding
            .failing_rows()
            .iter()
            .map(|origin| origin.global_row)
            .collect::<Vec<_>>(),
        [1]
    );
    assert_eq!(finding.values()[0].name(), "variable_name");
    assert_eq!(finding.values()[0].value(), "COL1");
    assert_eq!(finding.values()[1].name(), "variable_value");
    assert_eq!(finding.values()[1].value(), "OK, BAD");
    let contribution_rows: Vec<Vec<usize>> = finding.values()[1]
        .contributions()
        .iter()
        .map(|contribution| {
            contribution
                .rows()
                .iter()
                .map(|origin| origin.global_row)
                .collect()
        })
        .collect();
    assert_eq!(contribution_rows, [vec![0, 2], vec![1]]);
    let (working, result_bytes) = unlimited.usage();
    assert_eq!(working, 0);
    assert!(result_bytes > 0);

    let tight = Budget::new(None, Some(result_bytes));
    let submission = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &ReferenceData::new(),
        &tight,
        loader(make_batches()),
    )
    .expect("the loader does not fail");
    let report = select(submission, "target.xpt");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "the exact retained finding fits the result budget: {:?}",
        report.diagnostic()
    );
    assert_eq!(tight.usage().0, 0);

    let insufficient = Budget::new(None, Some(result_bytes.saturating_sub(1)));
    let submission = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &ReferenceData::new(),
        &insufficient,
        loader(make_batches()),
    )
    .expect("the loader does not fail");
    let report = select(submission, "target.xpt");
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(
        report
            .diagnostic()
            .is_some_and(|diagnostic| diagnostic.message.contains("result set capacity exceeded")),
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(insufficient.usage(), (0, 0));
}
