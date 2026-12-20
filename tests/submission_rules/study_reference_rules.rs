//! `Sensitivity: Study` `Record Data` reference checks — the
//! synthetic fixtures for the `define.xml` `not_exists` presence check,
//! the Trial Design `standard_domains` − `dataset_names` `minus` check, and
//! the `define_extended_terms_in_ct` check:
//! one rule-wide decision per submission reported on
//! `result.study` beside an empty per-dataset report list, never a
//! table read.

use arrow_array::RecordBatch;
use core_rs::{
    Budget, CheckOutcome, CtMetadata, CtPackageId, DatasetEntry, DefineMetadata, ExecutionStatus,
    LibraryMetadata, OutputValue, ReferenceData, StudyReason, SubmissionReport,
    evaluate_rule_on_submission, evaluate_rule_on_submission_with_references,
};
use std::cell::Cell;
use std::sync::Arc;

/// The pinned synthetic fixtures.
const DEFINE_DOCUMENT_PRESENCE_RULE: &str =
    include_str!("../fixtures/composed/define_document_presence.yaml");
const TRIAL_DESIGN_PRESENCE_RULE: &str =
    include_str!("../fixtures/composed/trial_design_presence.yaml");
const DEFINE_EXTENDED_TERM_DUPLICATES_RULE: &str =
    include_str!("../fixtures/composed/define_extended_term_duplicates.yaml");

/// A loader that counts calls; a Study reference check never
/// fetches tables.
fn forbidden_loader(
    calls: &Cell<usize>,
) -> impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, String> + '_ {
    move |id| {
        calls.set(calls.get() + 1);
        panic!("a Study reference check must not fetch tables (called for {id})")
    }
}

fn eval(
    yaml: &str,
    references: &ReferenceData,
    entries: &[DatasetEntry<'_>],
    calls: &Cell<usize>,
) -> SubmissionReport {
    evaluate_rule_on_submission_with_references(
        yaml,
        entries,
        references,
        &Budget::default(),
        forbidden_loader(calls),
    )
    .unwrap()
}

/// A minimal Define-XML 2.1 document: one `ItemGroupDef`, one
/// `ItemDef` bound to an extensible `CodeList`.
const DEFINE_XML: &str = r#"<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
<Study OID="S1"><MetaDataVersion OID="MDV.1" def:DefineVersion="2.1">
<ItemGroupDef OID="IG.AE" Name="AE">
  <ItemRef ItemOID="IT.AETERM" Mandatory="No" OrderNumber="1" Role="Result Qualifier"/>
</ItemGroupDef>
<ItemDef OID="IT.AETERM" Name="AETERM" DataType="text">
  <CodeListRef CodeListOID="CL.NVTESTCD"/>
</ItemDef>
<CodeList OID="CL.NVTESTCD" Name="Nervous System Test Code" DataType="text">
  <CodeListItem CodedValue="INTP" OrderNumber="1" def:ExtendedValue="Yes">
    <Alias Context="nci:ExtCodeID" Name="C22222"/>
  </CodeListItem>
  <CodeListItem CodedValue="ORD" OrderNumber="2"/>
  <Alias Context="nci:ExtCodeID" Name="C22222"/>
</CodeList>
</MetaDataVersion></Study></ODM>"#;

fn define() -> Arc<DefineMetadata> {
    Arc::new(
        DefineMetadata::from_xml(DEFINE_XML, None, None, &Budget::default())
            .expect("the fixture parses"),
    )
}

/// A minimal CDISC Library IG: a `Trial Design` class declaring
/// `TA` then `TI`, plus a `Findings` `AE`.
const IG_JSON: &str = r#"{
    "version": "3.4",
    "_links": {"self": {"href": "/mdr/sdtmig/3-4"}},
    "classes": [
        {
            "name": "Trial Design",
            "ordinal": "1",
            "datasets": [
                {"name": "TA", "ordinal": "1",
                 "datasetVariables": [{"name": "STUDYID", "ordinal": "1", "core": "Req"}]},
                {"name": "TI", "ordinal": "2",
                 "datasetVariables": [{"name": "STUDYID", "ordinal": "1", "core": "Req"}]}
            ]
        },
        {
            "name": "Findings",
            "ordinal": "2",
            "datasets": [
                {"name": "AE", "ordinal": "1",
                 "datasetVariables": [{"name": "STUDYID", "ordinal": "1", "core": "Req"}]}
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

/// CT package `sdtmct-a`: `C22222` carries the `INTP` term the
/// Define extension duplicates.
const CT_A: &str = r#"{
    "version": "2024-09-27",
    "codelists": [
        {
            "conceptId": "C22222",
            "submissionValue": "NVTESTCD",
            "extensible": "true",
            "terms": [{"conceptId": "C1", "submissionValue": "INTP"}]
        }
    ]
}"#;

/// CT package `sdtmct-b`: `C22222` carries no `INTP` term.
const CT_B: &str = r#"{
    "version": "2025-03-28",
    "codelists": [
        {
            "conceptId": "C22222",
            "submissionValue": "NVTESTCD",
            "extensible": "true",
            "terms": [{"conceptId": "C2", "submissionValue": "OTHER"}]
        }
    ]
}"#;

fn package(package_id: &str, json: &str) -> Arc<CtMetadata> {
    Arc::new(
        CtMetadata::from_json(package_id, json, &Budget::default()).expect("the fixture parses"),
    )
}

fn package_id(text: &str) -> CtPackageId {
    CtPackageId::parse(text).expect("the literal id parses")
}

// -- CORE-900002: `define.xml` `not_exists` ------------------------

/// No supplied Define-XML — the `not_exists` leaf fires one finding
/// with the `missing_define_xml` reason, even on an empty
/// submission.
#[test]
fn missing_define_fails() {
    let calls = Cell::new(0);
    let report = eval(
        DEFINE_DOCUMENT_PRESENCE_RULE,
        &ReferenceData::new(),
        &[],
        &calls,
    );
    assert_eq!(calls.get(), 0);
    assert!(report.reports().is_empty());
    let study = report.study().unwrap();
    assert_eq!(study.outcome(), Some(CheckOutcome::Fail));
    let finding = report.study_finding().unwrap();
    assert_eq!(
        finding.message(),
        "The Define-XML document is not present in the submission."
    );
    assert!(matches!(finding.reason(), StudyReason::MissingDefineXml));
    assert!(finding.values().is_empty());
}

/// A supplied Define-XML — even a minimal one — passes.
#[test]
fn supplied_define_passes() {
    let refs = ReferenceData::new().with_define(define());
    let report = eval(
        DEFINE_DOCUMENT_PRESENCE_RULE,
        &refs,
        &[DatasetEntry::new("ae-id").with_domain("AE")],
        &Cell::new(0),
    );
    assert_eq!(report.study().unwrap().outcome(), Some(CheckOutcome::Pass));
    assert!(report.study_finding().is_none());
}

// -- CORE-900001: Trial Design datasets ----------------------------

/// `standard_domains(TRIAL DESIGN)` yields `[TA, TI]`; the submitted
/// `TS`/`tv` names (uppercased, deduplicated) leave both missing —
/// the finding's reason and `$id` output carry the typed ordered
/// list.
#[test]
fn missing_trial_design_datasets() {
    let refs = ReferenceData::new().with_library(library());
    let entries = [
        DatasetEntry::new("ts-id").with_name("TS"),
        DatasetEntry::new("tv-id").with_name("tv"),
    ];
    let calls = Cell::new(0);
    let report = eval(TRIAL_DESIGN_PRESENCE_RULE, &refs, &entries, &calls);
    assert_eq!(calls.get(), 0);
    let study = report.study().unwrap();
    assert_eq!(study.outcome(), Some(CheckOutcome::Fail));
    let finding = report.study_finding().unwrap();
    let expected = ["TA".to_string(), "TI".to_string()];
    let StudyReason::MissingTrialDesignDatasets(domains) = finding.reason() else {
        panic!(
            "expected MissingTrialDesignDatasets, got {:?}",
            finding.reason()
        )
    };
    assert_eq!(domains.values(), &expected);
    let values = finding.values();
    assert_eq!(values.len(), 1);
    assert_eq!(values[0].name(), "$missing_trial_design_domains");
    let OutputValue::StringList(list) = values[0].value() else {
        panic!("expected a StringList output, got {:?}", values[0].value())
    };
    assert_eq!(list.values(), &expected);
    assert!(values[0].source_dataset_id().is_none());
}

/// Every declared Trial Design dataset submitted — `pass`, no
/// finding.
#[test]
fn full_submission_passes() {
    let refs = ReferenceData::new().with_library(library());
    let entries = [
        DatasetEntry::new("ta-id").with_name("ta"),
        DatasetEntry::new("ti-id").with_name("TI"),
    ];
    let report = eval(TRIAL_DESIGN_PRESENCE_RULE, &refs, &entries, &Cell::new(0));
    assert_eq!(report.study().unwrap().outcome(), Some(CheckOutcome::Pass));
}

/// An empty submission still evaluates — every declared Trial
/// Design dataset is missing.
#[test]
fn empty_submission_lists_all() {
    let refs = ReferenceData::new().with_library(library());
    let report = eval(TRIAL_DESIGN_PRESENCE_RULE, &refs, &[], &Cell::new(0));
    let StudyReason::MissingTrialDesignDatasets(domains) = report.study_finding().unwrap().reason()
    else {
        panic!("expected MissingTrialDesignDatasets")
    };
    assert_eq!(domains.values(), &["TA".to_string(), "TI".to_string()]);
}

/// No Library reference — `missing_library` at the
/// `standard_domains` operation's path.
#[test]
fn missing_library() {
    let report = eval(
        TRIAL_DESIGN_PRESENCE_RULE,
        &ReferenceData::new(),
        &[],
        &Cell::new(0),
    );
    let study = report.study().unwrap();
    assert_eq!(study.status(), ExecutionStatus::Incomplete);
    let diagnostic = study.diagnostic().unwrap();
    assert_eq!(diagnostic.code, "missing_library");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));
}

/// A submitted entry carrying no dataset `name` — `dataset_names`
/// reports `missing_attribute` at its own path.
#[test]
fn missing_dataset_name() {
    let refs = ReferenceData::new().with_library(library());
    let report = eval(
        TRIAL_DESIGN_PRESENCE_RULE,
        &refs,
        &[DatasetEntry::new("unnamed")],
        &Cell::new(0),
    );
    let diagnostic = report.study().unwrap().diagnostic().unwrap();
    assert_eq!(diagnostic.code, "missing_attribute");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[1]"));
}

// -- CORE-900003: extended CT terms --------------------------------

/// Define extension `INTP` matches a term in the default selected
/// (all loaded) packages — one finding with the sorted term list
/// projected as the `$id` output.
#[test]
fn duplicate_term_found() {
    let refs = ReferenceData::new()
        .with_define(define())
        .with_ct_package(package("sdtmct-2024-09-27", CT_A))
        .unwrap()
        .with_ct_package(package("sdtmct-2025-03-28", CT_B))
        .unwrap();
    let calls = Cell::new(0);
    let report = eval(
        DEFINE_EXTENDED_TERM_DUPLICATES_RULE,
        &refs,
        &[DatasetEntry::new("ae-id").with_domain("AE")],
        &calls,
    );
    assert_eq!(calls.get(), 0);
    let finding = report.study_finding().unwrap();
    let StudyReason::DuplicateExtendedTerms(terms) = finding.reason() else {
        panic!(
            "expected DuplicateExtendedTerms, got {:?}",
            finding.reason()
        )
    };
    let expected = ["Nervous System Test Code (C22222): INTP".to_string()];
    assert_eq!(terms.values(), &expected);
    let OutputValue::StringList(list) = finding.values()[0].value() else {
        panic!("expected a StringList output")
    };
    assert_eq!(list.values(), &expected);
}

/// Runtime selection of the package without the term — `pass`.
#[test]
fn selected_package_passes() {
    let refs = ReferenceData::new()
        .with_define(define())
        .with_ct_package(package("sdtmct-2024-09-27", CT_A))
        .unwrap()
        .with_ct_package(package("sdtmct-2025-03-28", CT_B))
        .unwrap()
        .with_selected_ct_packages(vec![package_id("sdtmct-2025-03-28")]);
    let report = eval(
        DEFINE_EXTENDED_TERM_DUPLICATES_RULE,
        &refs,
        &[],
        &Cell::new(0),
    );
    assert_eq!(report.study().unwrap().outcome(), Some(CheckOutcome::Pass));
}

/// A selected id that was never loaded, and a catalog-only
/// reference (no package bodies), are both `incomplete`.
#[test]
fn selection_without_bodies() {
    let base = ReferenceData::new()
        .with_define(define())
        .with_ct_package(package("sdtmct-2024-09-27", CT_A))
        .unwrap();
    let report = eval(
        DEFINE_EXTENDED_TERM_DUPLICATES_RULE,
        &base
            .clone()
            .with_selected_ct_packages(vec![package_id("sdtmct-2025-03-28")]),
        &[],
        &Cell::new(0),
    );
    let diagnostic = report.study().unwrap().diagnostic().unwrap();
    assert_eq!(diagnostic.code, "missing_reference");

    let catalog_only = ReferenceData::new()
        .with_define(define())
        .with_ct_catalog(vec![package_id("sdtmct-2024-09-27")]);
    let report = eval(
        DEFINE_EXTENDED_TERM_DUPLICATES_RULE,
        &catalog_only,
        &[],
        &Cell::new(0),
    );
    assert_eq!(
        report.study().unwrap().diagnostic().unwrap().code,
        "missing_reference"
    );
}

/// No Define-XML reference — `incomplete` before any package read.
#[test]
fn missing_define() {
    let refs = ReferenceData::new()
        .with_ct_package(package("sdtmct-2024-09-27", CT_A))
        .unwrap();
    let report = eval(
        DEFINE_EXTENDED_TERM_DUPLICATES_RULE,
        &refs,
        &[],
        &Cell::new(0),
    );
    assert_eq!(
        report.study().unwrap().diagnostic().unwrap().code,
        "missing_reference"
    );
}

/// The `minus` producers may appear in either relative order —
/// `dataset_names` ahead of `standard_domains` evaluates the same
/// typed `missing_trial_design_datasets` list.
#[test]
fn producer_order_is_free() {
    let swapped = TRIAL_DESIGN_PRESENCE_RULE.replacen(
        "  - operator: standard_domains\n    id: $trial_design_domains\n    domain_class: 'TRIAL DESIGN'\n  - operator: dataset_names\n    id: $dataset_names\n",
        "  - operator: dataset_names\n    id: $dataset_names\n  - operator: standard_domains\n    id: $trial_design_domains\n    domain_class: 'TRIAL DESIGN'\n",
        1,
    );
    let refs = ReferenceData::new().with_library(library());
    let entries = [
        DatasetEntry::new("ts-id").with_name("TS"),
        DatasetEntry::new("tv-id").with_name("tv"),
    ];
    let report = eval(&swapped, &refs, &entries, &Cell::new(0));
    let expected = ["TA".to_string(), "TI".to_string()];
    let StudyReason::MissingTrialDesignDatasets(domains) = report.study_finding().unwrap().reason()
    else {
        panic!("expected MissingTrialDesignDatasets")
    };
    assert_eq!(domains.values(), &expected);
}

/// Operation declaration order is free across the DAG: `minus` may
/// be declared before both producers and evaluates to the same
/// missing-domain list, in the same Library order, without fetching
/// a table.
#[test]
fn minus_before_producers_evaluates() {
    let forward = TRIAL_DESIGN_PRESENCE_RULE.replacen(
        "  - operator: standard_domains\n    id: $trial_design_domains\n    domain_class: 'TRIAL DESIGN'\n  - operator: dataset_names\n    id: $dataset_names\n  - operator: minus\n    id: $missing_trial_design_domains\n    name: $trial_design_domains\n    subtract: $dataset_names\n    case_sensitive: False\n",
        "  - operator: minus\n    id: $missing_trial_design_domains\n    name: $trial_design_domains\n    subtract: $dataset_names\n    case_sensitive: False\n  - operator: standard_domains\n    id: $trial_design_domains\n    domain_class: 'TRIAL DESIGN'\n  - operator: dataset_names\n    id: $dataset_names\n",
        1,
    );
    let refs = ReferenceData::new().with_library(library());
    let entries = [
        DatasetEntry::new("ts-id").with_name("TS"),
        DatasetEntry::new("tv-id").with_name("tv"),
    ];
    let report = eval(&forward, &refs, &entries, &Cell::new(0));
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(
        report.study().unwrap().outcome(),
        Some(CheckOutcome::Fail),
        "study status: {:?}, diagnostic: {:?}",
        report.study().unwrap().status(),
        report.study().unwrap().diagnostic()
    );
    let finding = report.study_finding().expect("a study finding");
    let expected = ["TA".to_string(), "TI".to_string()];
    let StudyReason::MissingTrialDesignDatasets(domains) = finding.reason() else {
        panic!("expected MissingTrialDesignDatasets")
    };
    assert_eq!(domains.values(), &expected);
    assert_eq!(finding.values().len(), 1);
    assert_eq!(finding.values()[0].name(), "$missing_trial_design_domains");
    let OutputValue::StringList(list) = finding.values()[0].value() else {
        panic!("$missing_trial_design_domains projects a list")
    };
    assert_eq!(list.values(), &expected);

    let complete = [
        DatasetEntry::new("ta-id").with_name("ta"),
        DatasetEntry::new("ti-id").with_name("TI"),
    ];
    let report = eval(&forward, &refs, &complete, &Cell::new(0));
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.study().unwrap().outcome(), Some(CheckOutcome::Pass));
    assert!(report.study_finding().is_none());
}

/// `case_sensitive` defaults to `true` on the adopted item: a
/// lowercase `intp` CT term does not duplicate the Define
/// extension's `INTP` — the standalone operation and the rule both
/// report no duplicate, and both list the Define term when
/// `case_sensitive: false` folds the sides.
#[test]
fn case_sensitive_by_default() {
    let lower = CT_A.replace("\"INTP\"", "\"intp\"");
    let ct = package("sdtmct-2024-09-27", &lower);
    let budget = Budget::default();
    let terms =
        core_rs::operations::define_extended_terms_in_ct(&define(), &[ct.as_ref()], true, &budget)
            .unwrap();
    assert!(terms.values().is_empty());
    let expected = ["Nervous System Test Code (C22222): INTP".to_string()];
    let terms =
        core_rs::operations::define_extended_terms_in_ct(&define(), &[ct.as_ref()], false, &budget)
            .unwrap();
    assert_eq!(terms.values(), &expected);

    let refs = ReferenceData::new()
        .with_define(define())
        .with_ct_package(package("sdtmct-2024-09-27", &lower))
        .unwrap();
    let report = eval(
        DEFINE_EXTENDED_TERM_DUPLICATES_RULE,
        &refs,
        &[],
        &Cell::new(0),
    );
    assert_eq!(report.study().unwrap().outcome(), Some(CheckOutcome::Pass));
    assert!(report.study_finding().is_none());

    let explicit_true = DEFINE_EXTENDED_TERM_DUPLICATES_RULE.replacen(
        "    operator: define_extended_terms_in_ct\n",
        "    operator: define_extended_terms_in_ct\n    case_sensitive: true\n",
        1,
    );
    let report = eval(&explicit_true, &refs, &[], &Cell::new(0));
    assert_eq!(report.study().unwrap().outcome(), Some(CheckOutcome::Pass));
    assert!(report.study_finding().is_none());

    let explicit_false = DEFINE_EXTENDED_TERM_DUPLICATES_RULE.replacen(
        "    operator: define_extended_terms_in_ct\n",
        "    operator: define_extended_terms_in_ct\n    case_sensitive: false\n",
        1,
    );
    let report = eval(&explicit_false, &refs, &[], &Cell::new(0));
    let StudyReason::DuplicateExtendedTerms(terms) = report.study_finding().unwrap().reason()
    else {
        panic!("expected DuplicateExtendedTerms")
    };
    assert_eq!(terms.values(), &expected);
}

/// A non-Boolean `case_sensitive` on the item is a definition
/// `error`, not a default.
#[test]
fn case_sensitive_rejects_non_boolean() {
    let yaml = DEFINE_EXTENDED_TERM_DUPLICATES_RULE.replacen(
        "    operator: define_extended_terms_in_ct\n",
        "    operator: define_extended_terms_in_ct\n    case_sensitive: maybe\n",
        1,
    );
    let report = eval(&yaml, &ReferenceData::new(), &[], &Cell::new(0));
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().map(|d| d.code.as_ref()),
        Some("invalid_definition")
    );
}

/// Capability guardrails — narrowed scope and Study grouping remain
/// undefined for a single whole-submission verdict.
#[test]
fn study_reference_shape_guardrails() {
    let unsupported_cases: Vec<String> = vec![
        TRIAL_DESIGN_PRESENCE_RULE.replace(
            "  Domains:\n    Include:\n      - ALL",
            "  Domains:\n    Include:\n      - TS",
        ),
        format!("{DEFINE_DOCUMENT_PRESENCE_RULE}\nGrouping_Variables: [STUDYID]"),
    ];
    for yaml in unsupported_cases {
        let report = evaluate_rule_on_submission(
            &yaml,
            &[DatasetEntry::new("ae-id")],
            &Budget::default(),
            forbidden_loader(&Cell::new(0)),
        )
        .unwrap();
        assert_eq!(report.status(), ExecutionStatus::Unsupported, "{yaml}");
    }

    // `Sensitivity: Dataset` never enters the Study decode — the
    // `define.xml` leaf is a shape error under ordinary Record Data
    // rules, so the report is a hard error rather than Unsupported.
    let report = evaluate_rule_on_submission(
        &DEFINE_DOCUMENT_PRESENCE_RULE.replace("Sensitivity: Study", "Sensitivity: Dataset"),
        &[DatasetEntry::new("ae-id")],
        &Budget::default(),
        forbidden_loader(&Cell::new(0)),
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Error);
}

/// Inputs that were rejected only because they differed from the
/// pinned producer decomposition now evaluate by type. A different
/// Library class changes the produced list, and a case-sensitive
/// `minus` controls only the comparison semantics; neither is a shape
/// error.
#[test]
fn study_reference_producer_deviations_evaluate() {
    let findings = TRIAL_DESIGN_PRESENCE_RULE
        .replace("domain_class: 'TRIAL DESIGN'", "domain_class: 'FINDINGS'");
    let refs = ReferenceData::new().with_library(library());
    let report = eval(
        &findings,
        &refs,
        &[DatasetEntry::new("ts-id").with_name("TS")],
        &Cell::new(0),
    );
    assert_eq!(report.study().unwrap().outcome(), Some(CheckOutcome::Fail));
    assert!(matches!(
        report.study_finding().unwrap().reason(),
        StudyReason::CheckFailed
    ));
    let OutputValue::StringList(list) = report.study_finding().unwrap().values()[0].value() else {
        panic!("the minus result projects a list")
    };
    assert_eq!(list.values(), &["AE".to_string()]);
    let report = eval(
        &findings,
        &refs,
        &[DatasetEntry::new("ae-id").with_name("AE")],
        &Cell::new(0),
    );
    assert_eq!(report.study().unwrap().outcome(), Some(CheckOutcome::Pass));

    let sensitive =
        TRIAL_DESIGN_PRESENCE_RULE.replace("case_sensitive: False", "case_sensitive: true");
    let lower = [
        DatasetEntry::new("ta-id").with_name("ta"),
        DatasetEntry::new("ti-id").with_name("ti"),
    ];
    // `dataset_names` normalizes submitted names to uppercase, so the
    // case-sensitive `minus` still matches the Library's uppercase
    // Trial Design names. The point of admission is that the flag is
    // evaluated as input semantics rather than rejected as a shape.
    let report = eval(&sensitive, &refs, &lower, &Cell::new(0));
    assert_eq!(report.study().unwrap().outcome(), Some(CheckOutcome::Pass));
    let upper = [
        DatasetEntry::new("ta-id").with_name("TA"),
        DatasetEntry::new("ti-id").with_name("TI"),
    ];
    let report = eval(&sensitive, &refs, &upper, &Cell::new(0));
    assert_eq!(report.study().unwrap().outcome(), Some(CheckOutcome::Pass));
}

/// References to undeclared operation ids are invalid definitions,
/// whether they occur in the check or in the output projection.
#[test]
fn study_reference_undefined_ids_are_invalid() {
    let undefined_cases: Vec<String> = vec![
        TRIAL_DESIGN_PRESENCE_RULE.replacen(
            "- name: $missing_trial_design_domains",
            "- name: $other",
            1,
        ),
        DEFINE_EXTENDED_TERM_DUPLICATES_RULE.replacen(
            "id: $duplicate_extended_terms",
            "id: $other",
            1,
        ),
        DEFINE_EXTENDED_TERM_DUPLICATES_RULE.replace("  - $duplicate_extended_terms", "  - $other"),
    ];
    for yaml in undefined_cases {
        let report = evaluate_rule_on_submission(
            &yaml,
            &[DatasetEntry::new("ae-id")],
            &Budget::default(),
            forbidden_loader(&Cell::new(0)),
        )
        .unwrap();
        assert_eq!(report.status(), ExecutionStatus::Error, "{yaml}");
        assert_eq!(
            report.diagnostic().map(|d| d.code.as_ref()),
            Some("invalid_definition"),
            "{yaml}"
        );
    }
}
