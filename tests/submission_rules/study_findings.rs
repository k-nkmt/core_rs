//! `Sensitivity: Study` `Domain Presence Check` acceptance tests —
//! the synthetic TS-domain presence and study findings fixtures:
//! one rule-wide `not_exists` decision over the submission
//! inventory, at most one finding beside an empty per-dataset report
//! list, and the legacy single-dataset fallback.

use crate::common::*;
use arrow_array::RecordBatch;
use core_rs::{
    Budget, CheckOutcome, DatasetEntry, DomainCondition, ExecutionStatus, OutputValue,
    ReferenceData, Rule, ScopeContext, StudyReason, SubmissionReport, TigSubstandard,
    evaluate_rule_on_submission, evaluate_rule_on_submission_with_references,
};
use std::cell::Cell;

/// The pinned synthetic TS-domain presence fixture.
const TS_DOMAIN_PRESENCE_RULE: &str = include_str!("../fixtures/composed/ts_domain_presence.yaml");

/// The pinned CORE-900001 rule — the SDTM TIG `Use Case: INDH`
/// variant, verbatim.
const DM_DOMAIN_PRESENCE_RULE: &str = include_str!("../fixtures/composed/dm_domain_presence.yaml");

/// A loader that counts calls; a Study check never fetches tables.
fn forbidden_loader(
    calls: &Cell<usize>,
) -> impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, String> + '_ {
    move |id| {
        calls.set(calls.get() + 1);
        panic!("a Study presence check must not fetch tables (called for {id})")
    }
}

fn eval(yaml: &str, entries: &[DatasetEntry<'_>], calls: &Cell<usize>) -> SubmissionReport {
    evaluate_rule_on_submission(yaml, entries, &Budget::default(), forbidden_loader(calls)).unwrap()
}

/// Scalar output pairs `(name, value, source_dataset_id)` of the
/// single study finding.
fn scalars(report: &SubmissionReport) -> Vec<(String, OutputValue, Option<String>)> {
    report
        .study_finding()
        .expect("a study finding")
        .values()
        .iter()
        .map(|value| {
            (
                value.name().to_string(),
                match value.value() {
                    OutputValue::Text(text) => OutputValue::Text(text.clone()),
                    OutputValue::Int64(number) => OutputValue::Int64(*number),
                    OutputValue::UInt64(number) => OutputValue::UInt64(*number),
                    OutputValue::Float64(number) => OutputValue::Float64(*number),
                    OutputValue::Decimal128(coefficient, scale) => {
                        OutputValue::Decimal128(*coefficient, *scale)
                    }
                    OutputValue::Boolean(value) => OutputValue::Boolean(*value),
                    OutputValue::Null => OutputValue::Null,
                    OutputValue::StringList(list) => OutputValue::StringList(list.clone()),
                    OutputValue::Int64List(values) => OutputValue::Int64List(values.clone()),
                    OutputValue::Float64List(values) => OutputValue::Float64List(values.clone()),
                    OutputValue::Decimal128List(values) => {
                        OutputValue::Decimal128List(values.clone())
                    }
                },
                value.source_dataset_id().map(str::to_string),
            )
        })
        .collect()
}

// TS absent with two unrelated datasets submitted: one study
// finding, no per-dataset reports, no table reads.
#[test]
fn missing_ts_reports_one_study_finding() {
    let entries = [
        DatasetEntry::new("ae-id")
            .with_domain("AE")
            .with_file_name("ae.xpt"),
        DatasetEntry::new("lb-id")
            .with_domain("LB")
            .with_file_name("lb.xpt"),
    ];
    let calls = Cell::new(0);
    let submission = eval(TS_DOMAIN_PRESENCE_RULE, &entries, &calls);
    assert_eq!(submission.status(), ExecutionStatus::Succeeded);
    assert_eq!(submission.rule_id(), Some("SYNTH-COMP-013"));
    assert!(submission.reports().is_empty());
    let study = submission.study().expect("a study report");
    assert_eq!(study.status(), ExecutionStatus::Succeeded);
    assert_eq!(study.outcome(), Some(CheckOutcome::Fail));
    assert!(study.diagnostic().is_none());
    let finding = study.finding().expect("a study finding");
    assert_eq!(
        finding.message(),
        "The required TS dataset is not present in the submission."
    );
    match finding.reason() {
        StudyReason::MissingDomain(domain) => assert_eq!(domain, "TS"),
        other => panic!("expected MissingDomain, got {other:?}"),
    }
    assert_eq!(
        scalars(&submission),
        vec![("TS".to_string(), OutputValue::Null, None)]
    );
    assert_eq!(calls.get(), 0);
}

// An empty submission still reports the missing domain — the check
// is decided once over the inventory, never per table.
#[test]
fn empty_submission_still_fails() {
    let calls = Cell::new(0);
    let submission = eval(TS_DOMAIN_PRESENCE_RULE, &[], &calls);
    assert_eq!(submission.status(), ExecutionStatus::Succeeded);
    assert!(submission.reports().is_empty());
    let study = submission.study().expect("a study report");
    assert_eq!(study.outcome(), Some(CheckOutcome::Fail));
    match submission.study_finding().unwrap().reason() {
        StudyReason::MissingDomain(domain) => assert_eq!(domain, "TS"),
        other => panic!("expected MissingDomain, got {other:?}"),
    }
    assert_eq!(calls.get(), 0);
}

// A submitted TS entry — even with no rows behind it — satisfies the
// check; the panic loader proves no table is ever fetched.
#[test]
fn present_ts_passes() {
    let entries = [
        DatasetEntry::new("ts-id")
            .with_domain("TS")
            .with_file_name("ts.xpt"),
        DatasetEntry::new("ae-id").with_domain("AE"),
    ];
    let calls = Cell::new(0);
    let submission = eval(TS_DOMAIN_PRESENCE_RULE, &entries, &calls);
    assert_eq!(submission.status(), ExecutionStatus::Succeeded);
    assert!(submission.reports().is_empty());
    let study = submission.study().expect("a study report");
    assert_eq!(study.outcome(), Some(CheckOutcome::Pass));
    assert!(study.finding().is_none());
    assert_eq!(calls.get(), 0);
}

// An entry that does not declare its domain leaves the `not_exists`
// leaf undecidable: one study-level incomplete, still no reports.
#[test]
fn undeclared_domain_is_incomplete() {
    let entries = [
        DatasetEntry::new("ae-id").with_domain("AE"),
        DatasetEntry::new("unnamed").with_name("ms.xpt"),
    ];
    let calls = Cell::new(0);
    let submission = eval(TS_DOMAIN_PRESENCE_RULE, &entries, &calls);
    assert_eq!(submission.status(), ExecutionStatus::Succeeded);
    assert!(submission.reports().is_empty());
    let study = submission.study().expect("a study report");
    assert_eq!(study.status(), ExecutionStatus::Incomplete);
    assert_eq!(study.outcome(), None);
    assert!(study.finding().is_none());
    assert_eq!(study.diagnostic().unwrap().code, "unknown_domain");
    assert_eq!(calls.get(), 0);
}

// A present output domain projects its file name and source input;
// the absent checked domain stays `Null`.
#[test]
fn output_variables_project_inventory_provenance() {
    let yaml = TS_DOMAIN_PRESENCE_RULE.replace("    - TS\n", "    - TS\n    - DM\n");
    let entries = [
        DatasetEntry::new("dm-id")
            .with_domain("DM")
            .with_file_name("dm.xpt"),
        DatasetEntry::new("ae-id")
            .with_domain("AE")
            .with_file_name("ae.xpt"),
    ];
    let calls = Cell::new(0);
    let submission = eval(&yaml, &entries, &calls);
    assert_eq!(
        submission.study().unwrap().outcome(),
        Some(CheckOutcome::Fail)
    );
    assert_eq!(
        scalars(&submission),
        vec![
            ("TS".to_string(), OutputValue::Null, None),
            (
                "DM".to_string(),
                OutputValue::Text("dm.xpt".to_string()),
                Some("dm-id".to_string())
            ),
        ]
    );
    assert_eq!(calls.get(), 0);
}

// Two entries claiming the checked domain make its `exists`/`Null`
// projection ambiguous — the same incomplete vocabulary the Dataset
// shape uses.
#[test]
fn ambiguous_output_domain_is_incomplete() {
    let yaml = TS_DOMAIN_PRESENCE_RULE.replace("    - TS\n", "    - AE\n");
    let entries = [
        DatasetEntry::new("ae-1")
            .with_domain("AE")
            .with_file_name("ae1.xpt"),
        DatasetEntry::new("ae-2")
            .with_domain("AE")
            .with_file_name("ae2.xpt"),
    ];
    let calls = Cell::new(0);
    let submission = eval(&yaml, &entries, &calls);
    let study = submission.study().expect("a study report");
    assert_eq!(study.status(), ExecutionStatus::Incomplete);
    assert_eq!(study.diagnostic().unwrap().code, "unresolved_reference");
    assert_eq!(calls.get(), 0);
}

// A one-entry submission is itself the inventory: TS is present,
// so the rule-wide Study verdict passes without a per-entry report.
#[test]
fn single_dataset_submission_decides_the_study_presence_check() {
    let report = evaluate_yaml_loader(
        TS_DOMAIN_PRESENCE_RULE,
        "ts-id",
        Some("TS"),
        Some("TRIAL DESIGN"),
        &Budget::default(),
        panic_batches,
    )
    .unwrap();
    let study = report.study().expect("a study report");
    assert_eq!(study.status(), ExecutionStatus::Succeeded);
    assert_eq!(study.outcome(), Some(CheckOutcome::Pass));

    let schema = schema(&[("TSSEQ", arrow_schema::DataType::Utf8, true)]);
    let table = [batch(schema, vec![("TSSEQ", utf8(&[Some("x")]))])];
    let report = evaluate_yaml(
        TS_DOMAIN_PRESENCE_RULE,
        "ts-id",
        &table,
        "TS",
        None,
        &Budget::default(),
    );
    let study = report.study().expect("a study report");
    assert_eq!(study.status(), ExecutionStatus::Succeeded);
    assert_eq!(study.outcome(), Some(CheckOutcome::Pass));
}

// The study finding's owned bytes live on the study report: a tiny
// result budget fails the reservation, a normal one releases them
// when the report drops.
#[test]
fn finding_reservation_is_accounted() {
    let entries = [DatasetEntry::new("ae-id").with_domain("AE")];
    let calls = Cell::new(0);
    let submission = evaluate_rule_on_submission(
        TS_DOMAIN_PRESENCE_RULE,
        &entries,
        &Budget::new(None, Some(1)),
        forbidden_loader(&calls),
    )
    .unwrap();
    assert_eq!(submission.study().unwrap().status(), ExecutionStatus::Error);
    drop(submission);

    let budget = Budget::new(None, None);
    let submission = evaluate_rule_on_submission(
        TS_DOMAIN_PRESENCE_RULE,
        &entries,
        &budget,
        forbidden_loader(&calls),
    )
    .unwrap();
    assert_eq!(
        submission.study().unwrap().outcome(),
        Some(CheckOutcome::Fail)
    );
    assert!(budget.usage().1 > 0);
    drop(submission);
    assert_eq!(budget.usage().1, 0);
}

// `Rule::domain_presence_study` builds the same definition the YAML
// decoder produces — identical study outcome and scalars.
#[test]
fn code_built_matches_yaml() {
    let entries = [
        DatasetEntry::new("ae-id")
            .with_domain("AE")
            .with_file_name("ae.xpt"),
        DatasetEntry::new("lb-id").with_domain("LB"),
    ];
    let calls = Cell::new(0);
    let yaml_report = eval(TS_DOMAIN_PRESENCE_RULE, &entries, &calls);
    let built_report = Rule::domain_presence_study(
        DomainCondition::all([DomainCondition::not_exists("TS")]),
        "The required TS dataset is not present in the submission.",
    )
    .with_id("SYNTH-COMP-013")
    .with_output_variables(vec!["TS".to_string()])
    .evaluate_on_submission_with_references(
        &entries,
        &ReferenceData::new(),
        &Budget::default(),
        forbidden_loader(&calls),
    )
    .unwrap();
    assert_eq!(
        yaml_report.study().unwrap().outcome(),
        built_report.study().unwrap().outcome()
    );
    assert_eq!(scalars(&yaml_report), scalars(&built_report));
    assert_eq!(calls.get(), 0);
}

// CORE-900001 under an SDTM TIG context: INDH lists DM, so a missing
// DM fails and a present DM passes.
#[test]
fn sdtm_tig_use_case_applies() {
    let calls = Cell::new(0);
    let references =
        ReferenceData::new().with_scope_context(ScopeContext::tig(Some(TigSubstandard::Sdtm)));

    // Missing DM — including on an empty submission.
    for entries in [vec![], vec![DatasetEntry::new("ae-id").with_domain("AE")]] {
        let submission = evaluate_rule_on_submission_with_references(
            DM_DOMAIN_PRESENCE_RULE,
            &entries,
            &references,
            &Budget::default(),
            forbidden_loader(&calls),
        )
        .unwrap();
        assert!(submission.reports().is_empty());
        assert_eq!(
            submission.study().unwrap().outcome(),
            Some(CheckOutcome::Fail)
        );
        match submission.study_finding().unwrap().reason() {
            StudyReason::MissingDomain(domain) => assert_eq!(domain, "DM"),
            other => panic!("expected MissingDomain, got {other:?}"),
        }
    }

    let entries = [DatasetEntry::new("dm-id")
        .with_domain("DM")
        .with_file_name("dm.xpt")];
    let submission = evaluate_rule_on_submission_with_references(
        DM_DOMAIN_PRESENCE_RULE,
        &entries,
        &references,
        &Budget::default(),
        forbidden_loader(&calls),
    )
    .unwrap();
    assert_eq!(
        submission.study().unwrap().outcome(),
        Some(CheckOutcome::Pass)
    );
    assert!(submission.study_finding().is_none());
    assert_eq!(calls.get(), 0);
}

// A SEND TIG context excludes the INDH use case: the check skips
// once, rule-wide, before examining the inventory.
#[test]
fn mismatched_tig_skips() {
    let calls = Cell::new(0);
    let references =
        ReferenceData::new().with_scope_context(ScopeContext::tig(Some(TigSubstandard::Send)));
    let submission = evaluate_rule_on_submission_with_references(
        DM_DOMAIN_PRESENCE_RULE,
        &[],
        &references,
        &Budget::default(),
        forbidden_loader(&calls),
    )
    .unwrap();
    let study = submission.study().expect("a study report");
    assert_eq!(study.status(), ExecutionStatus::Succeeded);
    assert_eq!(study.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(study.diagnostic().unwrap().code, "out_of_scope");
    assert!(study.finding().is_none());
    assert_eq!(calls.get(), 0);
}

// A TIG context without a declared substandard cannot decide the use
// case: incomplete, not a skip — and without one, the INDH use case
// does not gate at all.
#[test]
fn unknown_tig_substandard_is_incomplete() {
    let calls = Cell::new(0);
    let references = ReferenceData::new().with_scope_context(ScopeContext::tig(None));
    let submission = evaluate_rule_on_submission_with_references(
        DM_DOMAIN_PRESENCE_RULE,
        &[],
        &references,
        &Budget::default(),
        forbidden_loader(&calls),
    )
    .unwrap();
    let study = submission.study().expect("a study report");
    assert_eq!(study.status(), ExecutionStatus::Incomplete);
    assert_eq!(study.diagnostic().unwrap().code, "missing_scope_attribute");
    assert!(study.finding().is_none());

    // No TIG context at all: the use case does not gate.
    let submission = evaluate_rule_on_submission_with_references(
        DM_DOMAIN_PRESENCE_RULE,
        &[],
        &ReferenceData::new(),
        &Budget::default(),
        forbidden_loader(&calls),
    )
    .unwrap();
    assert_eq!(
        submission.study().unwrap().outcome(),
        Some(CheckOutcome::Fail)
    );
    assert_eq!(calls.get(), 0);
}

// Recognized-but-unadopted Study shapes stay unsupported; malformed
// ones error. `Sensitivity: Dataset` keeps the ordinary per-entry
// reports over the same check.
#[test]
fn unadopted_and_dataset_shapes() {
    let calls = Cell::new(0);
    for yaml in [
        // A second leaf under `all`.
        TS_DOMAIN_PRESENCE_RULE.replace(
            "    - name: TS\n      operator: not_exists",
            "    - name: TS\n      operator: not_exists\n    - name: DM\n      operator: not_exists",
        ),
        // A domain exclusion outside the adopted scope.
        TS_DOMAIN_PRESENCE_RULE.replace(
            "  Domains:\n    Include:\n      - ALL",
            "  Domains:\n    Exclude:\n      - AE",
        ),
        // Grouping variables outside Record Data.
        format!("{TS_DOMAIN_PRESENCE_RULE}\nGrouping_Variables: [TS]\n"),
        // A single exists leaf is outside the adopted Study report shape.
        TS_DOMAIN_PRESENCE_RULE.replace("operator: not_exists", "operator: exists"),
    ] {
        let report = evaluate_yaml_loader(
            &yaml,
            "ts-id",
            Some("TS"),
            None,
            &Budget::default(),
            panic_batches,
        )
        .unwrap();
        let study = report.study().expect("a study report");
        assert_eq!(
            study.status(),
            ExecutionStatus::Unsupported,
            "expected Unsupported:\n{yaml}"
        );
    }

    let empty_operations = format!("{TS_DOMAIN_PRESENCE_RULE}\nOperations: []\n");
    let report = evaluate_yaml_loader(
        &empty_operations,
        "ts-id",
        Some("TS"),
        None,
        &Budget::default(),
        panic_batches,
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Error);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations"));

    // The same check at Dataset sensitivity keeps per-entry reports.
    let yaml = TS_DOMAIN_PRESENCE_RULE.replace("Sensitivity: Study", "Sensitivity: Dataset");
    let entries = [
        DatasetEntry::new("ae-id")
            .with_domain("AE")
            .with_file_name("ae.xpt"),
        DatasetEntry::new("lb-id").with_domain("LB"),
    ];
    let submission = eval(&yaml, &entries, &calls);
    assert_eq!(submission.reports().len(), 2);
    assert!(submission.study().is_none());
    assert!(
        submission
            .reports()
            .iter()
            .all(|report| report.outcome() == Some(CheckOutcome::Fail))
    );
    assert_eq!(calls.get(), 0);
}
