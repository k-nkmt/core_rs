//! Capability-based `Sensitivity: Study` submission composition tests.
//!
//! These rules deliberately leave the four formerly hard-coded Study
//! shapes. Admission follows type, grain, and dependency: STF file-tag
//! leaves compose under any Boolean structure, operation results feed
//! leaves once per submission, explicitly bound cross-dataset sources
//! load through the inventory, and target-relative table reads remain
//! undefined in the target-free submission context.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, CtPackageId, DatasetEntry, ExecutionStatus, OutputValue, ReferenceData,
    StfMetadata, StudyReason, SubmissionReport, evaluate_rule_on_submission_with_references,
};
use std::cell::Cell;
use std::sync::Arc;

fn study_yaml(rule_type: &str, operations: &str, outputs: &str, check: &str) -> String {
    format!(
        "Core:\n  Id: STUDYCOMP\n  Version: \"1\"\n  Status: Draft\n\
         Description: a study composition test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: {rule_type}\n\
         Sensitivity: Study\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         {operations}\
         Outcome:\n  Message: study violation\n{outputs}\
         Check:\n{check}"
    )
}

fn record_yaml(operations: &str, outputs: &str, check: &str) -> String {
    study_yaml("Record Data", operations, outputs, check)
}

fn stf_rule_yaml(operations: &str, outputs: &str, check: &str) -> String {
    study_yaml("STF Metadata Check", operations, outputs, check)
}

fn evaluate<E>(
    yaml: &str,
    entries: &[DatasetEntry<'_>],
    references: &ReferenceData,
    budget: &Budget,
    load_table: impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, E>,
) -> Result<SubmissionReport, E> {
    evaluate_rule_on_submission_with_references(yaml, entries, references, budget, load_table)
}

fn no_tables(id: &str) -> Result<Option<Vec<RecordBatch>>, String> {
    panic!("this Study composition must not load a table for {id}")
}

fn stf_xml(study_id: &str, tags: &[&str]) -> String {
    let doc_content = tags
        .iter()
        .map(|tag| format!("<doc-content><file-tag name=\"{tag}\"/></doc-content>"))
        .collect::<String>();
    format!(
        "<ectd:study xmlns:ectd=\"http://www.ich.org/ectd\">\
         <study-identifier><study-id>{study_id}</study-id></study-identifier>\
         <study-document>{doc_content}</study-document></ectd:study>"
    )
}

fn stf_reference(study_id: &str, tags: &[&str]) -> ReferenceData {
    ReferenceData::new().with_stf(Arc::new(
        StfMetadata::from_xml(&stf_xml(study_id, tags), &Budget::default()).unwrap(),
    ))
}

fn tag_leaf(tag: &str) -> String {
    format!(
        "    - name: file_tag_name\n      operator: not_contains_all\n      value: [{tag}]\n      value_is_literal: true\n"
    )
}

fn tag_check(group: &str, tags: &[&str]) -> String {
    let leaves = tags.iter().map(|tag| tag_leaf(tag)).collect::<String>();
    format!("  {group}:\n{leaves}")
}

fn study_id_output() -> &'static str {
    "  Output Variables: [study_id]\n"
}

fn tag_values(report: &SubmissionReport) -> Vec<String> {
    match report.study_finding().expect("a study finding").reason() {
        StudyReason::MissingStfFileTags(tags) => tags.clone(),
        other => panic!("expected MissingStfFileTags, got {other:?}"),
    }
}

/// Three independent required-tag leaves compose under `any`: one
/// present tag does not rescue the other two, and the legacy reason
/// adaptation still carries every absent tag in leaf order.
#[test]
fn stf_any_over_three_file_tags_evaluates() {
    let yaml = stf_rule_yaml(
        "",
        study_id_output(),
        &tag_check("any", &["alpha", "beta", "gamma"]),
    );
    let report = evaluate(
        &yaml,
        &[],
        &stf_reference("S-3", &["alpha"]),
        &Budget::default(),
        no_tables,
    )
    .unwrap();
    assert_eq!(report.study().unwrap().outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        tag_values(&report),
        ["beta".to_string(), "gamma".to_string()]
    );
    let finding = report.study_finding().unwrap();
    assert_eq!(finding.values()[0].name(), "study_id");
    assert_eq!(
        finding.values()[0].value(),
        &OutputValue::Text("S-3".to_string())
    );

    let report = evaluate(
        &yaml,
        &[],
        &stf_reference("S-3", &["alpha", "beta", "gamma"]),
        &Budget::default(),
        no_tables,
    )
    .unwrap();
    assert_eq!(report.study().unwrap().outcome(), Some(CheckOutcome::Pass));
}

/// The same leaves under `all` are ordinary Boolean composition: the
/// violation holds only when every required tag is absent. A tagless
/// STF still scans one surrogate submission row rather than folding
/// to an empty-input skip.
#[test]
fn stf_all_composition_and_tagless_surrogate_row() {
    let yaml = stf_rule_yaml(
        "",
        study_id_output(),
        &tag_check("all", &["alpha", "beta", "gamma"]),
    );
    for (tags, expected) in [
        (vec![], Some(CheckOutcome::Fail)),
        (vec!["alpha"], Some(CheckOutcome::Pass)),
    ] {
        let report = evaluate(
            &yaml,
            &[],
            &stf_reference("S-ALL", &tags),
            &Budget::default(),
            no_tables,
        )
        .unwrap();
        assert_eq!(report.study().unwrap().outcome(), expected, "{tags:?}");
    }
    let report = evaluate(
        &yaml,
        &[],
        &stf_reference("S-ALL", &[]),
        &Budget::default(),
        no_tables,
    )
    .unwrap();
    assert_eq!(
        tag_values(&report),
        ["alpha".to_string(), "beta".to_string(), "gamma".to_string()]
    );
}

/// Fixed lists, `dataset_names`, and `study_domains` are all
/// `(Set, TextList)` values. A producer swap does not change leaf
/// binding: the missing list feeds one constant collection-membership
// test and projects beside the generic `check_failed` reason.
#[test]
fn type_compatible_producers_feed_the_same_collection_leaf() {
    let operations = |producer: &str| {
        format!(
            "Operations:\n  - id: $submitted\n    operator: {producer}\n  - id: $missing\n    operator: minus\n    name: [DM, AE]\n    subtract: $submitted\n    case_sensitive: false\n"
        )
    };
    let check = "  all:\n    - name: $missing\n      operator: contains\n      value: DM\n      value_is_literal: true\n";
    let yaml = record_yaml(
        &operations("dataset_names"),
        "  Output Variables: [$missing]\n",
        check,
    );
    let entries = [DatasetEntry::new("ae-id").with_name("AE")];
    let report = evaluate(
        &yaml,
        &entries,
        &ReferenceData::new(),
        &Budget::default(),
        no_tables,
    )
    .unwrap();
    assert_eq!(report.study().unwrap().outcome(), Some(CheckOutcome::Fail));
    let finding = report.study_finding().unwrap();
    assert!(matches!(finding.reason(), StudyReason::CheckFailed));
    let OutputValue::StringList(list) = finding.values()[0].value() else {
        panic!("$missing projects a string list")
    };
    assert_eq!(list.values(), &["DM".to_string()]);

    let complete = [
        DatasetEntry::new("dm-id").with_name("dm"),
        DatasetEntry::new("ae-id").with_name("AE"),
    ];
    let report = evaluate(
        &yaml,
        &complete,
        &ReferenceData::new(),
        &Budget::default(),
        no_tables,
    )
    .unwrap();
    assert_eq!(report.study().unwrap().outcome(), Some(CheckOutcome::Pass));

    let yaml = record_yaml(
        &operations("study_domains"),
        "  Output Variables: [$missing]\n",
        check,
    );
    let entries = [DatasetEntry::new("ae-id").with_domain("AE")];
    let report = evaluate(
        &yaml,
        &entries,
        &ReferenceData::new(),
        &Budget::default(),
        no_tables,
    )
    .unwrap();
    assert_eq!(report.study().unwrap().outcome(), Some(CheckOutcome::Fail));
    assert!(matches!(
        report.study_finding().unwrap().reason(),
        StudyReason::CheckFailed
    ));
}

/// A scalar cross-dataset operation evaluates once for the
/// submission. Its explicit domain resolves through the inventory,
/// only that source table loads, and the scalar output keeps its
/// source-dataset provenance in the single finding.
#[test]
fn scalar_cross_dataset_operation_evaluates_in_submission_context() {
    let yaml = record_yaml(
        "Operations:\n  - id: $ae_count\n    operator: record_count\n    domain: AE\n",
        "  Output Variables: [$ae_count]\n",
        "  all:\n    - name: $ae_count\n      operator: equal_to\n      value: 2\n",
    );
    let entries = [
        DatasetEntry::new("ae.xpt").with_domain("AE"),
        DatasetEntry::new("dm.xpt").with_domain("DM"),
    ];
    let schema = schema(&[("A", DataType::Utf8, true)]);
    let two_rows = vec![batch(
        schema.clone(),
        vec![("A", utf8(&[Some("x"), Some("y")]))],
    )];
    let calls = Cell::new(0);
    let report = evaluate(
        &yaml,
        &entries,
        &ReferenceData::new(),
        &Budget::default(),
        |id| {
            calls.set(calls.get() + 1);
            assert_eq!(id, "ae.xpt");
            Ok::<_, String>(Some(two_rows.clone()))
        },
    )
    .unwrap();
    assert_eq!(calls.get(), 1);
    assert_eq!(report.study().unwrap().outcome(), Some(CheckOutcome::Fail));
    let finding = report.study_finding().unwrap();
    assert!(matches!(finding.reason(), StudyReason::CheckFailed));
    assert_eq!(finding.values()[0].name(), "$ae_count");
    assert_eq!(finding.values()[0].value(), &OutputValue::Int64(2));
    assert_eq!(finding.values()[0].source_dataset_id(), Some("ae.xpt"));

    let one_row = vec![batch(schema, vec![("A", utf8(&[Some("x")]))])];
    let report = evaluate(
        &yaml,
        &entries,
        &ReferenceData::new(),
        &Budget::default(),
        |id| {
            assert_eq!(id, "ae.xpt");
            Ok::<_, String>(Some(one_row.clone()))
        },
    )
    .unwrap();
    assert_eq!(report.study().unwrap().outcome(), Some(CheckOutcome::Pass));
}

/// `define.xml` availability is a schema-level constant. The inverse
/// existence leaf is as type-correct as the pinned absence leaf: it
/// passes when the reference is absent and fails when it is present,
/// with the generic reason because it is not the pinned shape.
#[test]
fn define_xml_exists_composition_evaluates_from_schema() {
    let yaml = record_yaml(
        "",
        "",
        "  all:\n    - name: define.xml\n      operator: exists\n",
    );
    let report = evaluate(
        &yaml,
        &[],
        &ReferenceData::new(),
        &Budget::default(),
        no_tables,
    )
    .unwrap();
    assert_eq!(report.study().unwrap().outcome(), Some(CheckOutcome::Pass));

    let define = Arc::new(
        core_rs::DefineMetadata::from_xml(
            r#"<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1"><Study OID="S1"><MetaDataVersion OID="MDV.1" def:DefineVersion="2.1"/></Study></ODM>"#,
            None,
            None,
            &Budget::default(),
        )
        .unwrap(),
    );
    let refs = ReferenceData::new().with_define(define);
    let report = evaluate(&yaml, &[], &refs, &Budget::default(), no_tables).unwrap();
    assert_eq!(report.study().unwrap().outcome(), Some(CheckOutcome::Fail));
    assert!(matches!(
        report.study_finding().unwrap().reason(),
        StudyReason::CheckFailed
    ));
}

/// A domain-less table read is not merely outside a pinned shape: in
/// a submission context it has no target to read, so admission rejects
/// it with the semantic capability diagnostic before any loader call.
#[test]
fn target_relative_table_operations_are_rejected_semantically() {
    let yaml = record_yaml(
        "Operations:\n  - id: $count\n    operator: record_count\n",
        "",
        "  all:\n    - name: $count\n      operator: greater_than\n      value: 0\n",
    );
    let calls = Cell::new(0);
    let report = evaluate(
        &yaml,
        &[DatasetEntry::new("ae.xpt").with_domain("AE")],
        &ReferenceData::new(),
        &Budget::default(),
        |id| -> Result<Option<Vec<RecordBatch>>, String> {
            calls.set(calls.get() + 1);
            panic!("rejected operations must not load {id}")
        },
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    let diagnostic = report.diagnostic().unwrap();
    assert_eq!(diagnostic.code, "unsupported_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));
    assert!(diagnostic.message.contains("no target"), "{diagnostic:?}");
    assert!(
        diagnostic.message.contains("explicit source domain"),
        "{diagnostic:?}"
    );
    assert_eq!(calls.get(), 0);
}

fn trial_design_yaml() -> String {
    record_yaml(
        "Operations:\n  - id: $dataset_names\n    operator: dataset_names\n  - id: $trial_design_domains\n    operator: standard_domains\n    domain_class: 'TRIAL DESIGN'\n  - id: $missing_trial_design_domains\n    operator: minus\n    name: $trial_design_domains\n    subtract: $dataset_names\n    case_sensitive: false\n",
        "  Output Variables: [$missing_trial_design_domains]\n",
        "  all:\n    - name: $missing_trial_design_domains\n      operator: non_empty\n",
    )
}

const TRIAL_DESIGN_IG: &str = r#"{
  "version": "3.4",
  "_links": {"self": {"href": "/mdr/sdtmig/3-4"}},
  "classes": [{
    "name": "Trial Design",
    "ordinal": "1",
    "datasets": [
      {"name": "TA", "ordinal": "1", "datasetVariables": [{"name": "STUDYID", "ordinal": "1", "core": "Req"}]},
      {"name": "TI", "ordinal": "2", "datasetVariables": [{"name": "STUDYID", "ordinal": "1", "core": "Req"}]}
    ]
  }]
}"#;

fn trial_design_library() -> Arc<core_rs::LibraryMetadata> {
    Arc::new(
        core_rs::LibraryMetadata::from_json(
            "sdtmig",
            "3.4",
            TRIAL_DESIGN_IG,
            None,
            &Budget::default(),
        )
        .unwrap(),
    )
}

/// Reference-resolution ordering stays logical rather than lexical:
/// the Library input reports before inventory metadata even when
/// `dataset_names` is declared first, and each diagnostic keeps the
/// declaring `Operations[i]` path.
#[test]
fn trial_design_diagnostic_order_is_library_then_inventory() {
    let yaml = trial_design_yaml();
    let entries = [DatasetEntry::new("unnamed")];
    let report = evaluate(
        &yaml,
        &entries,
        &ReferenceData::new(),
        &Budget::default(),
        no_tables,
    )
    .unwrap();
    let diagnostic = report.study().unwrap().diagnostic().unwrap();
    assert_eq!(diagnostic.code, "missing_library");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[1]"));

    let refs = ReferenceData::new().with_library(trial_design_library());
    let report = evaluate(&yaml, &entries, &refs, &Budget::default(), no_tables).unwrap();
    let diagnostic = report.study().unwrap().diagnostic().unwrap();
    assert_eq!(diagnostic.code, "missing_attribute");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));
}

/// The pinned Trial Design adaptation and the output projection clone
/// one shared list allocation rather than merely equal copies.
#[test]
fn trial_design_reason_and_output_share_one_arc() {
    let refs = ReferenceData::new().with_library(trial_design_library());
    let entries = [DatasetEntry::new("ts-id").with_name("TS")];
    let report = evaluate(
        &trial_design_yaml(),
        &entries,
        &refs,
        &Budget::default(),
        no_tables,
    )
    .unwrap();
    let finding = report.study_finding().unwrap();
    let StudyReason::MissingTrialDesignDatasets(reason) = finding.reason() else {
        panic!("expected MissingTrialDesignDatasets")
    };
    let OutputValue::StringList(output) = finding.values()[0].value() else {
        panic!("expected a StringList output")
    };
    assert!(Arc::ptr_eq(reason, output));
    assert_eq!(reason.values(), &["TA".to_string(), "TI".to_string()]);
}

/// STF input availability still precedes every operation reference:
/// even a rule whose first operation needs a missing Library reports
/// the absent STF document first.
#[test]
fn stf_document_diagnostic_precedes_operation_references() {
    let yaml = stf_rule_yaml(
        "Operations:\n  - id: $trial_design_domains\n    operator: standard_domains\n    domain_class: 'TRIAL DESIGN'\n",
        "",
        "  all:\n    - name: $trial_design_domains\n      operator: non_empty\n",
    );
    let report = evaluate(
        &yaml,
        &[],
        &ReferenceData::new(),
        &Budget::default(),
        no_tables,
    )
    .unwrap();
    let diagnostic = report.study().unwrap().diagnostic().unwrap();
    assert_eq!(diagnostic.code, "missing_reference");
    assert!(diagnostic.message.contains("with_stf"));
    assert!(diagnostic.path.is_none());
}

fn define_metadata() -> Arc<core_rs::DefineMetadata> {
    Arc::new(
        core_rs::DefineMetadata::from_xml(
            r#"<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1"><Study OID="S1"><MetaDataVersion OID="MDV.1" def:DefineVersion="2.1"/></Study></ODM>"#,
            None,
            None,
            &Budget::default(),
        )
        .unwrap(),
    )
}

/// Extended-term preflight keeps the legacy Define-then-CT ordering:
/// a missing Define document masks even an invalid CT selection, and
/// the CT selection reports only once Define is available.
#[test]
fn extended_terms_diagnostic_order_is_define_then_ct_selection() {
    let yaml = record_yaml(
        "Operations:\n  - id: $duplicates\n    operator: define_extended_terms_in_ct\n",
        "",
        "  all:\n    - name: $duplicates\n      operator: non_empty\n",
    );
    let selected = ReferenceData::new()
        .with_selected_ct_packages(vec![CtPackageId::parse("sdtmct-2025-03-28").unwrap()]);
    let report = evaluate(&yaml, &[], &selected, &Budget::default(), no_tables).unwrap();
    let diagnostic = report.study().unwrap().diagnostic().unwrap();
    assert_eq!(diagnostic.code, "missing_reference");
    assert!(diagnostic.message.contains("Define-XML"), "{diagnostic:?}");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));

    let refs = ReferenceData::new()
        .with_define(define_metadata())
        .with_selected_ct_packages(vec![CtPackageId::parse("sdtmct-2025-03-28").unwrap()]);
    let report = evaluate(&yaml, &[], &refs, &Budget::default(), no_tables).unwrap();
    let diagnostic = report.study().unwrap().diagnostic().unwrap();
    assert_eq!(diagnostic.code, "missing_reference");
    assert!(!diagnostic.message.contains("Define-XML"), "{diagnostic:?}");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));
}

/// A one-entry submission is a real inventory. Record Data Study
/// evaluation remains rule-wide: the absent Define reference satisfies
/// the `not_exists` violation leaf, so the study verdict fails.
#[test]
fn record_data_study_single_dataset_submission_evaluates_rule_wide() {
    let yaml = record_yaml(
        "",
        "",
        "  all:\n    - name: define.xml\n      operator: not_exists\n",
    );
    let table = vec![batch(
        schema(&[("A", DataType::Utf8, true)]),
        vec![("A", utf8(&[Some("x")]))],
    )];
    let report = evaluate_yaml(&yaml, "ae.xpt", &table, "AE", None, &Budget::default());
    let study = report.study().expect("a study report");
    assert_eq!(study.status(), ExecutionStatus::Succeeded);
    assert_eq!(study.outcome(), Some(CheckOutcome::Fail));
}

/// The copied list shared by the legacy reason and the output remains
/// charged only while the single study report lives.
#[test]
fn trial_design_result_budget_releases_with_the_report() {
    let budget = Budget::default();
    let refs = ReferenceData::new().with_library(trial_design_library());
    let report = evaluate(
        &trial_design_yaml(),
        &[DatasetEntry::new("ts-id").with_name("TS")],
        &refs,
        &budget,
        no_tables,
    )
    .unwrap();
    assert!(report.study_finding().is_some());
    assert_ne!(budget.usage().1, 0);
    drop(report);
    drop(refs);
    assert_eq!(budget.usage(), (0, 0));
}
