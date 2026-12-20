//! Rule metadata capture: `Core`/`Executability`/`Authorities` content
//! and the dual source/definition digests on evaluation reports.

use crate::common::*;
use arrow_schema::DataType;
use core_rs::{
    Budget, DatasetEntry, ExecutionStatus, ReferenceData, Rule, Sensitivity,
    evaluate_rule_on_submission,
};

fn cdisc_yaml() -> String {
    "Core:\n  Id: TESTRULE01\n  Version: \"1\"\n  Status: Draft\n\
     Description: a test rule\n\
     Executability: Fully Executable\n\
     Authorities:\n  - Organization: CDISC\n    Standards:\n      - Name: SDTMIG\n        Version: \"3-4\"\n        References:\n          - Rule Identifier:\n              Id: CG0001\n              Version: \"1\"\n  - Organization: FDA\n    Standards:\n      - Name: SDTMIG\n        Version: \"3-4\"\n        Substandard: SEND\n        References:\n          - Rule Identifier:\n              Id: FD0001\n              Version: \"2\"\n  - Organization: PMDA\n    Standards:\n      - Name: SDTMIG\n        Version: \"3-4\"\n\
     Rule Type: Record Data\n\
     Sensitivity: Record\n\
     Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
     Outcome:\n  Message: value mismatch\n\
     Check:\n  all:\n    - name: A\n      operator: equal_to\n      value: '1'\n      value_is_literal: true\n"
        .to_string()
}

fn eval_empty(yaml: &str) -> core_rs::SubmissionReport {
    evaluate_rule_on_submission(yaml, &[], &Budget::default(), |_| {
        Ok::<_, std::convert::Infallible>(None)
    })
    .unwrap_or_else(|never| match never {})
}

#[test]
fn cdisc_yaml_populates_metadata_on_submission_and_dataset_reports() {
    let yaml = cdisc_yaml();
    let report = eval_empty(&yaml);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let metadata = report.rule_metadata();
    assert_eq!(metadata.core_version.as_deref(), Some("1"));
    assert_eq!(metadata.core_status.as_deref(), Some("Draft"));
    assert_eq!(metadata.executability.as_deref(), Some("Fully Executable"));
    assert_eq!(metadata.authorities.len(), 3);
    let cdisc = &metadata.authorities[0];
    assert_eq!(cdisc.organization, "CDISC");
    assert_eq!(cdisc.standard, "SDTMIG");
    assert_eq!(cdisc.standard_version, "3-4");
    assert_eq!(cdisc.substandard, None);
    assert_eq!(cdisc.rule_identifier_id.as_deref(), Some("CG0001"));
    assert_eq!(cdisc.rule_identifier_version.as_deref(), Some("1"));
    let fda = &metadata.authorities[1];
    assert_eq!(fda.organization, "FDA");
    assert_eq!(fda.substandard.as_deref(), Some("SEND"));
    assert_eq!(fda.rule_identifier_id.as_deref(), Some("FD0001"));
    let pmda = &metadata.authorities[2];
    assert_eq!(pmda.organization, "PMDA");
    assert_eq!(pmda.rule_identifier_id, None);
    assert_eq!(pmda.rule_identifier_version, None);

    let expected_source = core_rs::digest::sha256_hex(yaml.as_bytes());
    assert_eq!(
        metadata.source_sha256.as_deref(),
        Some(expected_source.as_str())
    );
    let definition = metadata
        .definition_sha256
        .as_ref()
        .expect("definition digest");
    assert_eq!(definition.len(), 64);

    // The per-dataset report carries the same metadata — use a rule
    // scoped to a missing dataset so a report exists without tables.
    let scoped = yaml.replace(
        "Check:",
        "Operations:\n  - id: $count\n    operator: record_count\n    name: A\n\nCheck:",
    );
    let submission = eval_empty(&scoped);
    assert!(submission.reports().is_empty());
    // Evaluate against one real entry for per-dataset coverage.
    let batches = vec![batch(
        schema(&[("A", DataType::Utf8, true)]),
        vec![("A", utf8(&[Some("1")]))],
    )];
    let entry = DatasetEntry::new("ds")
        .with_domain("DM")
        .with_schema(batches[0].schema_ref().as_ref());
    let submission = evaluate_rule_on_submission(&yaml, &[entry], &Budget::default(), |_| {
        Ok::<_, std::convert::Infallible>(Some(batches.clone()))
    })
    .unwrap_or_else(|never| match never {});
    let dataset_report = &submission.reports()[0];
    assert_eq!(dataset_report.rule_metadata(), submission.rule_metadata());
}

#[test]
fn definition_digest_ignores_metadata_comments_and_key_order() {
    let base = cdisc_yaml();
    let base_report = eval_empty(&base);
    let base_definition = base_report
        .rule_metadata()
        .definition_sha256
        .clone()
        .unwrap();

    // Description, Executability, and Authorities edits leave the
    // definition digest unchanged but alter the source digest.
    let edited = base
        .replace("a test rule", "an entirely different description")
        .replace("Fully Executable", "Partially Executable")
        .replace("Organization: PMDA", "Organization: EMA");
    let edited_report = eval_empty(&edited);
    assert_eq!(
        edited_report.rule_metadata().definition_sha256.as_deref(),
        Some(base_definition.as_str())
    );
    assert_ne!(
        edited_report.rule_metadata().source_sha256,
        base_report.rule_metadata().source_sha256
    );
    assert_eq!(
        edited_report.rule_metadata().executability.as_deref(),
        Some("Partially Executable")
    );

    // Comments and whitespace-only edits keep both the parse and the
    // canonical definition identical.
    let commented = format!("# leading comment\n{base}# trailing comment\n");
    let commented_report = eval_empty(&commented);
    assert_eq!(
        commented_report
            .rule_metadata()
            .definition_sha256
            .as_deref(),
        Some(base_definition.as_str())
    );
    assert_ne!(
        commented_report.rule_metadata().source_sha256,
        base_report.rule_metadata().source_sha256
    );

    // Root and nested key reordering canonicalizes away.
    let reordered = "Check:\n  all:\n    - name: A\n      operator: equal_to\n      value: '1'\n      value_is_literal: true\n\
        Outcome:\n  Message: value mismatch\n\
        Scope:\n  Domains:\n    Include: [ALL]\n  Classes:\n    Include: [ALL]\n\
        Sensitivity: Record\n\
        Rule Type: Record Data\n\
        Authorities:\n  - Organization: CDISC\n    Standards:\n      - Name: SDTMIG\n        Version: \"3-4\"\n        References:\n          - Rule Identifier:\n              Id: CG0001\n              Version: \"1\"\n  - Organization: FDA\n    Standards:\n      - Name: SDTMIG\n        Version: \"3-4\"\n        Substandard: SEND\n        References:\n          - Rule Identifier:\n              Id: FD0001\n              Version: \"2\"\n  - Organization: PMDA\n    Standards:\n      - Name: SDTMIG\n        Version: \"3-4\"\n\
        Executability: Fully Executable\n\
        Description: a test rule\n\
        Core:\n  Status: Draft\n  Version: \"1\"\n  Id: TESTRULE01\n";
    let reordered_report = eval_empty(reordered);
    assert_eq!(
        reordered_report
            .rule_metadata()
            .definition_sha256
            .as_deref(),
        Some(base_definition.as_str()),
        "root/nested key order must canonicalize away"
    );
    // Leaf key order inside Check normalizes as well: `name` first in
    // the base, reordered leaf keys above — the value spelling is
    // identical YAML typing in both.
}

#[test]
fn definition_digest_tracks_executable_content() {
    let base = cdisc_yaml();
    let base_definition = eval_empty(&base)
        .rule_metadata()
        .definition_sha256
        .clone()
        .unwrap();
    for (label, edit) in [
        ("check", base.replace("value: '1'", "value: '2'")),
        ("outcome", base.replace("value mismatch", "other message")),
        (
            "scope",
            base.replace(
                "Domains:\n    Include: [ALL]",
                "Domains:\n    Include: [DM]",
            ),
        ),
        (
            "operations",
            base.replace(
                "Check:",
                "Operations:\n  - id: $count\n    operator: record_count\n    name: A\n\nCheck:",
            ),
        ),
    ] {
        let report = eval_empty(&edit);
        let metadata = report.rule_metadata();
        assert_ne!(
            metadata.definition_sha256.as_deref(),
            Some(base_definition.as_str()),
            "{label} edit must change the definition digest"
        );
        assert!(metadata.definition_sha256.is_some(), "{label}");
        assert_ne!(
            metadata.source_sha256,
            eval_empty(&base).rule_metadata().source_sha256,
            "{label} edit must change the source digest"
        );
    }
}

#[test]
fn syntax_error_retains_only_the_source_digest() {
    let yaml = "Core: [unclosed\n";
    let report = eval_empty(yaml);
    assert_eq!(report.status(), ExecutionStatus::Error);
    let metadata = report.rule_metadata();
    assert_eq!(
        metadata.source_sha256.as_deref(),
        Some(core_rs::digest::sha256_hex(yaml.as_bytes()).as_str())
    );
    assert_eq!(metadata.definition_sha256, None);
    assert_eq!(metadata.core_version, None);
    assert!(metadata.authorities.is_empty());
}

#[test]
fn rejections_retain_captured_metadata() {
    // Unsupported operator: definition digests and decoded metadata
    // survive on the batch report.
    let unsupported = cdisc_yaml().replace("equal_to", "conformant_value_data_type");
    let report = eval_empty(&unsupported);
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    let metadata = report.rule_metadata();
    assert!(metadata.source_sha256.is_some());
    assert!(metadata.definition_sha256.is_some());
    assert_eq!(metadata.core_version.as_deref(), Some("1"));
    assert_eq!(metadata.core_status.as_deref(), Some("Draft"));
    assert_eq!(metadata.executability.as_deref(), Some("Fully Executable"));
    assert_eq!(metadata.authorities.len(), 3);

    // Unknown Rule Type: rejection after the root mapping parses.
    let unknown_type = cdisc_yaml().replace("Rule Type: Record Data", "Rule Type: Mystery");
    let report = eval_empty(&unknown_type);
    assert_eq!(report.status(), ExecutionStatus::Error);
    let metadata = report.rule_metadata();
    assert!(metadata.definition_sha256.is_some());
    assert_eq!(metadata.core_status.as_deref(), Some("Draft"));
    assert_eq!(metadata.authorities.len(), 3);
}

#[test]
fn custom_yaml_without_core_still_digests() {
    let yaml = "Check:\n  all:\n    - name: A\n      operator: equal_to\n      value: '1'\n      value_is_literal: true\nOutcome:\n  Message: custom failed\n";
    let report = evaluate_custom_rule(yaml);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let metadata = report.rule_metadata();
    assert!(metadata.source_sha256.is_some());
    assert!(metadata.definition_sha256.is_some());
    assert_eq!(metadata.core_version, None);
    assert_eq!(metadata.core_status, None);
    assert_eq!(metadata.executability, None);
    assert!(metadata.authorities.is_empty());
}

fn evaluate_custom_rule(yaml: &str) -> core_rs::SubmissionReport {
    core_rs::evaluate_custom_rule_on_submission(
        yaml,
        &[],
        &ReferenceData::default(),
        &Budget::default(),
        |_| Ok::<_, std::convert::Infallible>(None),
    )
    .unwrap_or_else(|never| match never {})
}

#[test]
fn code_built_rules_carry_default_metadata() {
    let rule = Rule::record_data(
        core_rs::Plan::non_empty("A"),
        "custom failed",
        Sensitivity::Record,
    );
    let report = rule
        .evaluate_on_submission(&[], &Budget::default(), |_| {
            Ok::<_, std::convert::Infallible>(None)
        })
        .unwrap_or_else(|never| match never {});
    assert_eq!(report.rule_metadata(), &core_rs::RuleMetadata::default());
    assert_eq!(report.rule_metadata().source_sha256, None);
    assert_eq!(report.rule_metadata().definition_sha256, None);
}
