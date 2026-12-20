//! Public simplified-YAML entry-point tests.

use crate::common::*;
use arrow_schema::DataType;
use core_rs::{
    CheckOutcome, CtPackageId, DatasetEntry, ExecutionStatus, ReferenceData,
    evaluate_custom_rule_on_submission, evaluate_rule_on_submission_with_references,
};
use std::convert::Infallible;

const CHECK_BODY: &str = r#"Check:
  all:
    - any:
        - name: TSVCDREF
          operator: equal_to
          value: CDISC
          value_is_literal: true
        - name: TSVCDREF
          operator: equal_to
          value: CDISC CT
          value_is_literal: true
    - name: TSVCDVER
      operator: is_not_contained_by
      value: $valid_dates
Operations:
  - ct_package_types: [SDTM]
    id: $valid_dates
    operator: valid_codelist_dates
Outcome:
  Message: not a published date
  Output Variables: [TSVCDVER, TSVCDREF]
"#;

fn custom_dates_rule() -> String {
    format!("Core: {{Id: CT-761, Version: \"1\", Status: Draft}}\n{CHECK_BODY}")
}

fn cdisc_dates_rule() -> String {
    format!(
        "Core: {{Id: CT-761, Version: \"1\", Status: Draft}}\nDescription: a test rule\nExecutability: Fully Executable\nAuthorities:\n  - Organization: CDISC\n{CHECK_BODY}Rule Type: Record Data\nScope:\n  Classes: {{Include: [TRIAL DESIGN]}}\n  Domains: {{Include: [TS]}}\nSensitivity: Record\n"
    )
}

fn ts_batches() -> Vec<arrow_array::RecordBatch> {
    table(
        schema(&[
            ("TSVCDREF", DataType::Utf8, true),
            ("TSVCDVER", DataType::Utf8, true),
        ]),
        vec![
            ("TSVCDREF", utf8(&[Some("CDISC"), Some("CDISC")])),
            ("TSVCDVER", utf8(&[Some("2025-03-28"), Some("1999-01-01")])),
        ],
    )
}

fn ts_entry<'a>() -> DatasetEntry<'a> {
    DatasetEntry::new("ts")
        .with_domain("TS")
        .with_class("TRIAL DESIGN")
}

fn ct_references() -> ReferenceData {
    ReferenceData::new().with_ct_catalog(vec![
        CtPackageId::parse("sdtmct-2025-03-28").expect("valid CT package id"),
    ])
}

fn evaluate_custom(yaml: &str, references: &ReferenceData) -> core_rs::SubmissionReport {
    let entries = [ts_entry()];
    let batches = ts_batches();
    evaluate_custom_rule_on_submission(
        yaml,
        &entries,
        references,
        &core_rs::Budget::default(),
        |_| Ok::<_, Infallible>(Some(batches.clone())),
    )
    .unwrap_or_else(|never| match never {})
}

#[test]
fn custom_rule_defaults_execute_user_outcomes() {
    let yaml = r#"Check:
  all:
    - {name: LOCAL_OUTCOME, operator: from_outcome}
Outcome:
  Message: Custom check failed
"#;
    let entries = [DatasetEntry::new("target")];
    let batches = table(
        schema(&[("LOCAL_OUTCOME", DataType::Utf8, true)]),
        vec![("LOCAL_OUTCOME", utf8(&[Some("pass"), Some("fail")]))],
    );
    let submission = evaluate_custom_rule_on_submission(
        yaml,
        &entries,
        &ReferenceData::new(),
        &core_rs::Budget::default(),
        |_| Ok::<_, Infallible>(Some(batches.clone())),
    )
    .unwrap_or_else(|never| match never {});
    let report = &submission.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(report.record_findings()[0].origin().global_row, 1);
}

#[test]
fn custom_and_cdisc_rules_share_reference_evaluation() {
    let references = ct_references();
    let custom = evaluate_custom(&custom_dates_rule(), &references);
    let entries = [ts_entry()];
    let batches = ts_batches();
    let cdisc = evaluate_rule_on_submission_with_references(
        &cdisc_dates_rule(),
        &entries,
        &references,
        &core_rs::Budget::default(),
        |_| Ok::<_, Infallible>(Some(batches.clone())),
    )
    .unwrap_or_else(|never| match never {});
    for report in [&custom.reports()[0], &cdisc.reports()[0]] {
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
        assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
        assert_eq!(report.record_findings()[0].origin().global_row, 1);
    }

    let missing = evaluate_custom(&custom_dates_rule(), &ReferenceData::new());
    let report = &missing.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().map(|diagnostic| diagnostic.code),
        Some("missing_reference")
    );
}
