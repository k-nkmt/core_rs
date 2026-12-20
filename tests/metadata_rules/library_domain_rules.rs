//! YAML `domain_label` / `domain_is_custom` rules — the Library
//! domain scalars bound into Record Data shapes.
//!
//! The `Check`/`Operations`/`Outcome` sections mirror CORE-900001
//! (a `domain_label` result as a case-insensitive equality operand
//! and text output, `Sensitivity: Record`) and CORE-900002
//! (`$domain_is_custom equal_to true` inside an `all`,
//! `Sensitivity: Dataset`), over minimal fixtures.
//!
//! Both scalars resolve before the loader: a `domain_label` leaves
//! a `Some`/`None` text scalar that binds the symbolic operand and
//! projects as the text output; a `domain_is_custom` rewrites its
//! leaf to a constant row outcome before the plan binds.

use crate::common::*;
use arrow_array::{ArrayRef, RecordBatch};
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, DatasetEntry, ExecutionStatus, LibraryMetadata, OutputValue,
    ReferenceData, SubmissionReport, evaluate_rule_on_submission_with_references,
};
use std::cell::Cell;
use std::sync::Arc;

fn never(_: &str) -> Result<Option<Vec<RecordBatch>>, String> {
    panic!("a domain scalar resolves before any table read")
}

/// A small IG: EC carries a label, LB's is an explicit empty
/// string, DM's is absent, and XY — the custom domain — is no IG
/// domain at all.
const IG_JSON: &str = r#"{
    "version": "3.4",
    "_links": {"self": {"href": "/mdr/sdtmig/3-4"}},
    "classes": [
        {
            "name": "Events",
            "ordinal": "1",
            "datasets": [
                {
                    "name": "EC",
                    "ordinal": "1",
                    "label": "EC as collected",
                    "datasetVariables": [
                        {"name": "STUDYID", "ordinal": "1", "core": "Req"}
                    ]
                },
                {
                    "name": "LB",
                    "ordinal": "2",
                    "label": "",
                    "datasetVariables": [
                        {"name": "STUDYID", "ordinal": "1", "core": "Req"}
                    ]
                }
            ]
        },
        {
            "name": "Special Purpose",
            "ordinal": "2",
            "datasets": [
                {
                    "name": "DM",
                    "ordinal": "1",
                    "datasetVariables": [
                        {"name": "STUDYID", "ordinal": "1", "core": "Req"}
                    ]
                }
            ]
        }
    ]
}"#;

fn library() -> Arc<LibraryMetadata> {
    Arc::new(
        LibraryMetadata::from_json("sdtmig", "3.4", IG_JSON, None, &Budget::default())
            .expect("the fixture parses"),
    )
}

fn references() -> ReferenceData {
    ReferenceData::new().with_library(library())
}

/// Runs `yaml` for one domain entry — the
/// [`SubmissionReport`] itself carries a definition rejection with
/// no per-dataset reports; accepted rules give
/// [`select`]`(submission, "domain.xpt")`.
fn evaluate(
    yaml: &str,
    domain: Option<&str>,
    batches: Vec<RecordBatch>,
    references: &ReferenceData,
) -> SubmissionReport {
    let entry = match domain {
        Some(domain) => DatasetEntry::new("domain.xpt").with_domain(domain),
        None => DatasetEntry::new("domain.xpt"),
    };
    evaluate_rule_on_submission_with_references(
        yaml,
        &[entry],
        references,
        &Budget::default(),
        move |_: &str| Ok::<Option<Vec<RecordBatch>>, String>(Some(batches.clone())),
    )
    .unwrap()
}

/// Runs `yaml` through the `never` loader — every branch asserted
/// here must precede any table read.
fn evaluate_never(
    yaml: &str,
    domain: Option<&str>,
    references: &ReferenceData,
) -> SubmissionReport {
    let entry = match domain {
        Some(domain) => DatasetEntry::new("domain.xpt").with_domain(domain),
        None => DatasetEntry::new("domain.xpt"),
    };
    evaluate_rule_on_submission_with_references(
        yaml,
        &[entry],
        references,
        &Budget::default(),
        never,
    )
    .unwrap()
}

/// The CORE-900001-shaped `domain_label` rule: the scalar binds
/// the case-insensitive operand and projects as `$label`.
fn label_rule(operator: &str, check: &str, scope_domains: &str, outputs: &str) -> String {
    format!(
        "Core:\n  Id: LIBTEST\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include:\n      - ALL\n  Domains:\n    Include:\n{scope_domains}\
         Operations:\n  - id: $label\n    operator: domain_label\n\
         Outcome:\n  Message: wrong label\n  Output Variables: [{outputs}]\n\
         Check:\n  all:\n    - name: ECSCAT\n      operator: {operator}\n      value: $label\n{check}"
    )
}

fn eccat_batch(values: &[Option<&str>]) -> Vec<RecordBatch> {
    let schema = schema(&[("ECSCAT", DataType::Utf8, true)]);
    vec![batch(schema, vec![("ECSCAT", utf8(values))])]
}

#[test]
fn domain_label_binds_operand_and_output() {
    let yaml = label_rule(
        "equal_to_case_insensitive",
        "",
        "      - EC\n",
        "ECSCAT, $label",
    );
    // The positive condition: only the cell matching the bound
    // label case-insensitively fails — the other row passes.
    let report = select(
        evaluate(
            &yaml,
            Some("EC"),
            eccat_batch(&[Some("ec AS COLLECTED"), Some("Wrong")]),
            &references(),
        ),
        "domain.xpt",
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(report.record_findings().len(), 1);
    let values: Vec<&OutputValue> = report.record_findings()[0]
        .values()
        .iter()
        .map(|value| value.value())
        .collect();
    assert_eq!(
        values,
        [
            &OutputValue::Text("ec AS COLLECTED".to_string()),
            &OutputValue::Text("EC as collected".to_string())
        ]
    );

    // A batch carrying only the non-matching cell passes.
    let report = select(
        evaluate(
            &yaml,
            Some("EC"),
            eccat_batch(&[Some("Wrong")]),
            &references(),
        ),
        "domain.xpt",
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
}

#[test]
fn domain_label_absent_label_projects_null() {
    // The custom XY has no Library label: `equal_to` against the
    // null operand never fails, the `non_empty` leaf produces the
    // finding, and `$label` projects `Null`.
    let yaml = "Core:\n  Id: LIBTEST\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include:\n      - ALL\n  Domains:\n    Include:\n      - XY\n\
         Operations:\n  - id: $label\n    operator: domain_label\n\
         Outcome:\n  Message: wrong label\n  Output Variables: [$label]\n\
         Check:\n  any:\n    - name: ECSCAT\n      operator: equal_to_case_insensitive\n      value: $label\n    - name: ECSCAT\n      operator: non_empty\n";
    let report = select(
        evaluate(yaml, Some("XY"), eccat_batch(&[Some("X")]), &references()),
        "domain.xpt",
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        report.record_findings()[0].values()[0].value(),
        &OutputValue::Null
    );
}

#[test]
fn domain_label_empty_label_projects_empty_text() {
    // LB declares an explicit empty label — `Some("")`, not null.
    let yaml = "Core:\n  Id: LIBTEST\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include:\n      - ALL\n  Domains:\n    Include:\n      - LB\n\
         Operations:\n  - id: $label\n    operator: domain_label\n\
         Outcome:\n  Message: wrong label\n  Output Variables: [$label]\n\
         Check:\n  any:\n    - name: ECSCAT\n      operator: equal_to_case_insensitive\n      value: $label\n    - name: ECSCAT\n      operator: non_empty\n";
    let report = select(
        evaluate(yaml, Some("LB"), eccat_batch(&[Some("X")]), &references()),
        "domain.xpt",
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        report.record_findings()[0].values()[0].value(),
        &OutputValue::Text(String::new())
    );
}

#[test]
fn domain_label_missing_library_and_domain_precede_loader() {
    let yaml = label_rule(
        "not_equal_to_case_insensitive",
        "",
        "      - ALL\n",
        "ECSCAT",
    );
    let report = evaluate_never(&yaml, Some("EC"), &ReferenceData::default());
    assert_eq!(report.reports()[0].status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.reports()[0].diagnostic().map(|d| d.code),
        Some("missing_library")
    );

    // A domain-less in-scope entry reports the missing attribute.
    let report = evaluate_never(&yaml, None, &references());
    assert_eq!(report.reports()[0].status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.reports()[0].diagnostic().map(|d| d.code),
        Some("missing_attribute")
    );

    // When the Library and target domain are both absent, the shared
    // preflight contract reports the input-independent reference first.
    let report = evaluate_never(&yaml, None, &ReferenceData::default());
    assert_eq!(report.reports()[0].status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.reports()[0].diagnostic().map(|d| d.code),
        Some("missing_library")
    );
}

#[test]
fn domain_label_out_of_scope_never_reads_references() {
    let yaml = label_rule(
        "not_equal_to_case_insensitive",
        "",
        "      - DM\n",
        "ECSCAT",
    );
    let report = select(
        evaluate_never(&yaml, Some("EC"), &ReferenceData::default()),
        "domain.xpt",
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
}

#[test]
fn domain_label_wrong_kind_rejects_before_data() {
    // A `domain_label` result is a metadata text — a
    // set-membership operand is a definition error before any read.
    let yaml = "Core:\n  Id: LIBTEST\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include:\n      - ALL\n  Domains:\n    Include:\n      - EC\n\
         Operations:\n  - id: $label\n    operator: domain_label\n\
         Outcome:\n  Message: wrong\n  Output Variables: [ECSCAT]\n\
         Check:\n  all:\n    - name: ECSCAT\n      operator: is_not_contained_by\n      value: $label\n";
    let report = evaluate_never(yaml, Some("EC"), &references());
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().map(|d| d.code),
        Some("invalid_definition")
    );
}

/// The CORE-900002-shaped `domain_is_custom` rule: the leaf
/// rewrites to a constant once the Library read resolves — a
/// custom domain missing the variable is a finding.
fn custom_rule(check: &str) -> String {
    format!(
        "Core:\n  Id: LIBTEST\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Dataset\n\
         Scope:\n  Classes:\n    Include:\n      - ALL\n  Domains:\n    Include:\n      - ALL\n\
         Operations:\n  - id: $custom\n    operator: domain_is_custom\n\
         Outcome:\n  Message: custom domain\n  Output Variables: [DOMAIN]\n\
         Check:\n{check}"
    )
}

const CUSTOM_CHECK: &str = "  all:\n    - name: $custom\n      operator: equal_to\n      value: true\n    - name: XYSEQ\n      operator: not_exists\n";

fn domain_table(columns: &[(&str, DataType)], domain: &str) -> Vec<RecordBatch> {
    let schema = schema(
        &columns
            .iter()
            .map(|(name, ty)| (*name, ty.clone(), true))
            .collect::<Vec<_>>(),
    );
    let mut arrays: Vec<(&str, ArrayRef)> = vec![("DOMAIN", utf8(&[Some(domain)]))];
    for (name, _) in columns.iter().skip(1) {
        arrays.push((name, utf8(&[Some("1")])));
    }
    vec![batch(schema, arrays)]
}

#[test]
fn domain_is_custom_rewrites_leaf_per_domain() {
    let yaml = custom_rule(CUSTOM_CHECK);
    let columns = [("DOMAIN", DataType::Utf8)];

    // XY is no IG domain — a missing XYSEQ is a finding.
    let report = select(
        evaluate(
            &yaml,
            Some("XY"),
            domain_table(&columns, "XY"),
            &references(),
        ),
        "domain.xpt",
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));

    // EC is an IG domain — the constant leaf passes regardless of
    // the same missing column.
    let report = select(
        evaluate(
            &yaml,
            Some("EC"),
            domain_table(&columns, "EC"),
            &references(),
        ),
        "domain.xpt",
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));

    // A custom domain carrying XYSEQ passes the `not_exists` leaf.
    let columns = [("DOMAIN", DataType::Utf8), ("XYSEQ", DataType::Utf8)];
    let report = select(
        evaluate(
            &yaml,
            Some("XY"),
            domain_table(&columns, "XY"),
            &references(),
        ),
        "domain.xpt",
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
}

#[test]
fn domain_is_custom_missing_library_precedes_loader() {
    let yaml = custom_rule(CUSTOM_CHECK);
    let report = evaluate_never(&yaml, Some("XY"), &ReferenceData::default());
    assert_eq!(report.reports()[0].status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.reports()[0].diagnostic().map(|d| d.code),
        Some("missing_library")
    );
}

#[test]
fn domain_is_custom_non_equal_comparison_rewrites_leaf_per_domain() {
    // `not_equal_to true` is the inverse row condition: it is false
    // for custom XY and true for standard EC. The scalar still
    // resolves from Library metadata before the one table load.
    let yaml = custom_rule(
        "  all:\n    - name: $custom\n      operator: not_equal_to\n      value: true\n    - name: XYSEQ\n      operator: not_exists\n",
    );
    let columns = [("DOMAIN", DataType::Utf8)];
    let run = |domain: &str| {
        let calls = Cell::new(0);
        let batches = domain_table(&columns, domain);
        let submission = evaluate_rule_on_submission_with_references(
            &yaml,
            &[DatasetEntry::new("domain.xpt").with_domain(domain)],
            &references(),
            &Budget::default(),
            |_: &str| {
                calls.set(calls.get() + 1);
                Ok::<Option<Vec<RecordBatch>>, String>(Some(batches.clone()))
            },
        )
        .unwrap();
        (select(submission, "domain.xpt"), calls.get())
    };

    let (report, calls) = run("XY");
    assert_eq!(calls, 1);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.dataset_finding().is_none());

    let (report, calls) = run("EC");
    assert_eq!(calls, 1);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a dataset finding");
    // Column absence is a schema-level violation, so it owns no
    // failing row origin; the output still projects the whole DOMAIN
    // column, here one distinct cell and one contribution.
    assert!(finding.failing_rows().is_empty());
    assert_eq!(finding.values().len(), 1);
    assert_eq!(finding.values()[0].name(), "DOMAIN");
    assert_eq!(finding.values()[0].value(), "EC");
    assert_eq!(finding.values()[0].contributions().len(), 1);

    // The same Boolean read reports a missing Library before the
    // loader would run.
    let report = evaluate_never(&yaml, Some("XY"), &ReferenceData::default());
    assert_eq!(report.reports()[0].status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.reports()[0].diagnostic().map(|d| d.code),
        Some("missing_library")
    );
}
