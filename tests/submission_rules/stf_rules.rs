//! `STF Metadata Check` (`Sensitivity: Study`) acceptance tests —
//! the synthetic STF file-tag presence fixture: one rule-wide
//! decision over the parsed STF document's declared `file-tag`
//! names, at most one finding beside an empty per-dataset report
//! list, and the STF parser's own shape tests.

use crate::common::*;
use arrow_array::RecordBatch;
use core_rs::{
    Budget, CheckOutcome, DatasetEntry, ExecutionStatus, OutputValue, ReferenceData, StfMetadata,
    StudyReason, SubmissionReport, evaluate_rule_on_submission,
    evaluate_rule_on_submission_with_references,
};
use std::cell::Cell;
use std::sync::Arc;

/// The pinned synthetic STF file-tag presence fixture.
const STF_FILE_TAG_PRESENCE_RULE: &str =
    include_str!("../fixtures/composed/stf_file_tag_presence.yaml");

/// Both file tags the rule requires.
const BOTH_TAGS: &[&str] = &[
    "data-tabulation-dataset-sdtm",
    "data-tabulation-data-definition",
];

/// A minimal eCTD STF document with one `study-identifier` and each
/// tag as a `file-tag` child of its own `doc-content`.
fn stf_xml(study_id: &str, tags: &[&str]) -> String {
    let doc_content = tags
        .iter()
        .map(|tag| format!("<doc-content><file-tag name=\"{tag}\"/></doc-content>"))
        .collect::<String>();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE ectd:study SYSTEM \"../../../util/dtd/ich-stf-v2-2.dtd\">\n\
         <ectd:study xmlns:ectd=\"http://www.ich.org/ectd\">\
         <study-identifier><study-id>{study_id}</study-id></study-identifier>\
         <study-document>{doc_content}</study-document>\
         </ectd:study>"
    )
}

fn references(xml: &str) -> ReferenceData {
    ReferenceData::new().with_stf(Arc::new(
        StfMetadata::from_xml(xml, &Budget::default()).unwrap(),
    ))
}

/// A loader that counts calls; a Study check never fetches tables.
fn forbidden_loader(
    calls: &Cell<usize>,
) -> impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, String> + '_ {
    move |id| {
        calls.set(calls.get() + 1);
        panic!("an STF Metadata Check must not fetch tables (called for {id})")
    }
}

fn eval(references: &ReferenceData, entries: &[DatasetEntry<'_>]) -> SubmissionReport {
    evaluate_rule_on_submission_with_references(
        STF_FILE_TAG_PRESENCE_RULE,
        entries,
        references,
        &Budget::default(),
        forbidden_loader(&Cell::new(0)),
    )
    .unwrap()
}

fn tags_of(report: &SubmissionReport) -> &[String] {
    match report.study_finding().expect("a study finding").reason() {
        StudyReason::MissingStfFileTags(tags) => tags,
        other => panic!("expected MissingStfFileTags, got {other:?}"),
    }
}

// -- STF parser ---------------------------------------------------

/// `file-tag` elements gather through nested `content-block`
/// structure — like the published `positive/02` document — while a
/// stray `file-tag` attached directly to a `content-block` is not a
/// `doc-content` child and does not count.
#[test]
fn stf_xml_gathers_only_doc_content_file_tags() {
    let xml = concat!(
        "<?xml version=\"1.0\"?>",
        "<study xmlns=\"http://www.ich.org/ectd\">",
        "<study-identifier><study-id> ABC-301 </study-id></study-identifier>",
        "<study-document><content-block>",
        "<file-tag name=\"study-data-reviewers-guide\"/>",
        "<doc-content><file-tag name=\"data-tabulation-data-definition\"/></doc-content>",
        "<content-block><doc-content>",
        "<file-tag name=\"data-tabulation-dataset-sdtm\"/>",
        "</doc-content></content-block>",
        "</content-block></study-document>",
        "</study>",
    );
    let stf = StfMetadata::from_xml(xml, &Budget::default()).unwrap();
    assert_eq!(stf.study_id(), "ABC-301");
    assert_eq!(
        stf.file_tags(),
        &[
            "data-tabulation-data-definition".to_string(),
            "data-tabulation-dataset-sdtm".to_string(),
        ]
    );
}

/// The published `positive/01` prologue shape — an external SYSTEM
/// DOCTYPE and a stylesheet PI — parses.
#[test]
fn stf_xml_external_doctype_and_pi_parse() {
    let stf =
        StfMetadata::from_xml(&stf_xml("AA-S107t", &["synopsis"]), &Budget::default()).unwrap();
    assert_eq!(stf.study_id(), "AA-S107t");
    assert_eq!(stf.file_tags(), &["synopsis".to_string()]);
}

/// A comment mentioning DOCTYPE is a comment, not a declaration.
#[test]
fn stf_xml_comment_fake_doctype_is_a_comment() {
    let xml = concat!(
        "<!-- <!DOCTYPE fake [ -->",
        "<study xmlns=\"http://www.ich.org/ectd\">",
        "<study-identifier><study-id>S-1</study-id></study-identifier>",
        "<study-document/></study>",
    );
    let stf = StfMetadata::from_xml(xml, &Budget::default());
    assert!(
        stf.is_ok(),
        "a comment must not be read as DOCTYPE: {stf:?}"
    );
}

/// Quoted `[` and `>` inside the SYSTEM literal do not open a subset
/// or close the declaration early.
#[test]
fn stf_xml_doctype_quoted_brackets_and_close() {
    let xml = concat!(
        "<!DOCTYPE study SYSTEM \"util/dtd/ich-stf-[v2]>2.dtd\">",
        "<study xmlns=\"http://www.ich.org/ectd\">",
        "<study-identifier><study-id>S-1</study-id></study-identifier>",
        "<study-document/>",
        "</study>",
    );
    let stf = StfMetadata::from_xml(xml, &Budget::default()).unwrap();
    assert_eq!(stf.study_id(), "S-1");
}

/// Any internal subset — including an external-parameter `<!ENTITY>`
/// declaration — is rejected before the tokenizer runs.
#[test]
fn stf_xml_internal_subset_is_rejected() {
    for subset in [
        "<!ENTITY x SYSTEM \"ext.ent\">",
        "<!ENTITY x \"value\">",
        "<!ATTLIST study a CDATA #IMPLIED>",
    ] {
        let xml = format!(
            "<!DOCTYPE study [{subset}]><study xmlns=\"http://www.ich.org/ectd\">\
             <study-identifier><study-id>S-1</study-id></study-identifier>\
             <study-document/></study>"
        );
        let error = StfMetadata::from_xml(&xml, &Budget::default()).unwrap_err();
        assert!(
            error.to_string().contains("internal subsets"),
            "{subset}: {error}"
        );
    }
}

/// Structural shape errors: missing or duplicated `study-id`, a
/// wrong root, an unclosed root element, an unresolved entity, a
/// second DOCTYPE, and an empty `file-tag` name.
#[test]
fn stf_xml_shape_errors() {
    let good = stf_xml("S-1", &["synopsis"]);
    let cases: Vec<(String, &str)> = vec![
        (
            good.replace("<study-id>S-1</study-id>", ""),
            "exactly one study-id",
        ),
        (
            good.replace(
                "<study-id>S-1</study-id>",
                "<study-id>S-1</study-id><study-id>S-2</study-id>",
            ),
            "exactly one study-id",
        ),
        (
            good.replace("<study-id>S-1</study-id>", "<study-id> </study-id>"),
            "empty",
        ),
        (
            "<stf xmlns=\"http://www.ich.org/ectd\"></stf>".to_string(),
            "root element",
        ),
        (good.replacen("</ectd:study>", "", 1), "syntax error"),
        (
            good.replace(
                "<study-id>S-1</study-id>",
                "<study-id>&unresolved;</study-id>",
            ),
            "syntax error",
        ),
        (
            format!("<!DOCTYPE study SYSTEM \"a.dtd\">{good}"),
            "second DOCTYPE",
        ),
        (good.replace("name=\"synopsis\"", ""), "no `name` attribute"),
    ];
    for (xml, expected) in cases {
        let error = StfMetadata::from_xml(&xml, &Budget::default())
            .err()
            .unwrap_or_else(|| panic!("expected an error containing {expected:?}"));
        assert!(
            error.to_string().contains(expected),
            "expected {expected:?} in {error}"
        );
    }
}

/// Duplicate `file-tag` names deduplicate in first-declaration
/// order; ordinary XML entities in text are fine.
#[test]
fn stf_xml_duplicate_tags_dedup() {
    let xml = stf_xml("S-1", &["synopsis", "synopsis", "legacy"]);
    let stf = StfMetadata::from_xml(
        &xml.replace("<study-id>S-1</study-id>", "<study-id>S-&amp;1</study-id>"),
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(stf.study_id(), "S-&1");
    assert_eq!(
        stf.file_tags(),
        &["synopsis".to_string(), "legacy".to_string()]
    );
}

// -- CORE-900001 evaluation ----------------------------------------

/// Both required tags present — `Pass` with no finding.
#[test]
fn all_tags_present_passes() {
    let refs = references(&stf_xml("AA-S107t", BOTH_TAGS));
    let report = eval(&refs, &[DatasetEntry::new("ae-id").with_domain("AE")]);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.study().unwrap().outcome(), Some(CheckOutcome::Pass));
    assert!(report.study_finding().is_none());
    assert!(report.reports().is_empty());
}

/// Both tags missing — `Fail`, both names in declaration order, and
/// `study_id` projected from the STF document.
#[test]
fn both_tags_missing() {
    let refs = references(&stf_xml("AA-S107t", &["synopsis"]));
    let report = eval(&refs, &[DatasetEntry::new("ae-id").with_domain("AE")]);
    assert_eq!(report.study().unwrap().outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        tags_of(&report),
        &[
            "data-tabulation-dataset-sdtm".to_string(),
            "data-tabulation-data-definition".to_string(),
        ]
    );
    let finding = report.study_finding().unwrap();
    assert_eq!(
        finding.message(),
        "The required STF file tags are not present."
    );
    let values = finding.values();
    assert_eq!(values.len(), 1);
    assert_eq!(values[0].name(), "study_id");
    assert_eq!(
        values[0].value(),
        &OutputValue::Text("AA-S107t".to_string())
    );
    assert!(values[0].source_dataset_id().is_none());
}

/// Each missing tag alone reports just that name.
#[test]
fn one_tag_missing() {
    for (present, missing) in [
        (
            "data-tabulation-data-definition",
            "data-tabulation-dataset-sdtm",
        ),
        (
            "data-tabulation-dataset-sdtm",
            "data-tabulation-data-definition",
        ),
    ] {
        let refs = references(&stf_xml("ABC-301", &[present]));
        let report = eval(&refs, &[]);
        assert_eq!(tags_of(&report), &[missing.to_string()], "{missing}");
    }
}

/// An empty submission still evaluates — the check reads the STF
/// document, not the inventory.
#[test]
fn empty_submission() {
    let refs = references(&stf_xml("ABC-301", &["synopsis"]));
    let calls = Cell::new(0);
    let report = evaluate_rule_on_submission_with_references(
        STF_FILE_TAG_PRESENCE_RULE,
        &[],
        &refs,
        &Budget::default(),
        forbidden_loader(&calls),
    )
    .unwrap();
    assert_eq!(calls.get(), 0);
    assert_eq!(report.study().unwrap().outcome(), Some(CheckOutcome::Fail));
    assert_eq!(tags_of(&report).len(), 2);
}

/// No STF document supplied — `Incomplete` with `missing_reference`,
/// never a silent pass.
#[test]
fn missing_stf_reference() {
    let report = eval(&ReferenceData::new(), &[DatasetEntry::new("ae-id")]);
    let study = report.study().unwrap();
    assert_eq!(study.status(), ExecutionStatus::Incomplete);
    let diagnostic = study.diagnostic().unwrap();
    assert_eq!(diagnostic.code, "missing_reference");
    assert!(diagnostic.message.contains("with_stf"));
}

/// A one-entry submission is a real inventory. The STF check remains
/// rule-wide; without the STF reference it reports `missing_reference`
/// on the study report rather than a per-entry missing inventory.
#[test]
fn single_dataset_submission_uses_the_study_report() {
    let schema = schema(&[("AESEQ", arrow_schema::DataType::Utf8, true)]);
    let table = [batch(schema, vec![("AESEQ", utf8(&[Some("x")]))])];
    let report = evaluate_yaml(
        STF_FILE_TAG_PRESENCE_RULE,
        "ae-id",
        &table,
        "AE",
        None,
        &Budget::default(),
    );
    let study = report.study().expect("a study report");
    assert_eq!(study.status(), ExecutionStatus::Incomplete);
    assert_eq!(study.diagnostic().unwrap().code, "missing_reference");
}

#[test]
fn non_study_stf_reporting_is_unsupported_without_loading() {
    let calls = Cell::new(0);
    let yaml = STF_FILE_TAG_PRESENCE_RULE.replacen("Sensitivity: Study", "Sensitivity: Dataset", 1);
    let report = evaluate_rule_on_submission(
        &yaml,
        &[DatasetEntry::new("ae-id")],
        &Budget::default(),
        forbidden_loader(&calls),
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    assert!(report.reports().is_empty());
    assert!(report.study().is_none());
    assert_eq!(calls.get(), 0);
}

/// Guardrails that remain definition-level rejections: non-Study STF
/// reporting, recognized-but-unadopted operators, and names outside
/// the static `file_tag_name`/`study_id` projection.
#[test]
fn shape_guardrails() {
    let replacements: Vec<(&str, &str, ExecutionStatus)> = vec![
        // STF metadata is Study-only at runtime; the rejection must
        // precede any table load.
        (
            "Sensitivity: Study",
            "Sensitivity: Dataset",
            ExecutionStatus::Unsupported,
        ),
        // `file_tag` and `USUBJID` are outside the fixed STF
        // projection (`file_tag_name` plus `study_id`), so they are
        // invalid references rather than merely unadopted shapes.
        (
            "name: file_tag_name",
            "name: file_tag",
            ExecutionStatus::Error,
        ),
        ("  - study_id", "  - USUBJID", ExecutionStatus::Error),
        // `conformant_value_data_type` is a recognized rule-language
        // operator but remains outside the adopted typed operator
        // vocabulary.
        (
            "operator: not_contains_all",
            "operator: conformant_value_data_type",
            ExecutionStatus::Unsupported,
        ),
    ];
    for (from, to, expected) in replacements {
        let yaml = STF_FILE_TAG_PRESENCE_RULE.replacen(from, to, 1);
        let report = evaluate_rule_on_submission(
            &yaml,
            &[DatasetEntry::new("ae-id")],
            &Budget::default(),
            forbidden_loader(&Cell::new(0)),
        )
        .unwrap();
        assert_eq!(report.status(), expected, "{from:?} -> {to:?}");
        if expected == ExecutionStatus::Error {
            assert_eq!(
                report.diagnostic().map(|d| d.code.as_ref()),
                Some("invalid_definition"),
                "{from:?} -> {to:?}"
            );
        }
    }
}

/// Deviations from the former exact two-leaf `any` shape are now
/// ordinary Boolean compositions. `all` fires only when both tags are
/// absent; a one-leaf tree and duplicate leaves are meaningful and no
/// longer rejected for their shape.
#[test]
fn boolean_shape_deviations_evaluate() {
    let all = STF_FILE_TAG_PRESENCE_RULE.replacen("any:", "all:", 1);
    let one_present = references(&stf_xml("AA-S107t", &["data-tabulation-dataset-sdtm"]));
    let report = evaluate_rule_on_submission(
        &all,
        &[DatasetEntry::new("ae-id")],
        &Budget::default(),
        forbidden_loader(&Cell::new(0)),
    )
    .unwrap();
    // Without an STF document even the admitted shape is incomplete;
    // the semantic cases below supply one.
    assert_eq!(
        report.study().unwrap().status(),
        ExecutionStatus::Incomplete
    );
    let report = evaluate_rule_on_submission_with_references(
        &all,
        &[DatasetEntry::new("ae-id")],
        &one_present,
        &Budget::default(),
        forbidden_loader(&Cell::new(0)),
    )
    .unwrap();
    assert_eq!(report.study().unwrap().outcome(), Some(CheckOutcome::Pass));
    let none_present = references(&stf_xml("AA-S107t", &["synopsis"]));
    let report = evaluate_rule_on_submission_with_references(
        &all,
        &[],
        &none_present,
        &Budget::default(),
        forbidden_loader(&Cell::new(0)),
    )
    .unwrap();
    assert_eq!(report.study().unwrap().outcome(), Some(CheckOutcome::Fail));
    assert_eq!(tags_of(&report).len(), 2);

    let one_leaf = STF_FILE_TAG_PRESENCE_RULE.replace(
        "    - name: file_tag_name\n      operator: not_contains_all\n      value:\n        - \"data-tabulation-data-definition\"\n      value_is_literal: true\n",
        "",
    );
    let report = evaluate_rule_on_submission_with_references(
        &one_leaf,
        &[],
        &none_present,
        &Budget::default(),
        forbidden_loader(&Cell::new(0)),
    )
    .unwrap();
    assert_eq!(report.study().unwrap().outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        tags_of(&report),
        &["data-tabulation-dataset-sdtm".to_string()]
    );

    let duplicate = STF_FILE_TAG_PRESENCE_RULE.replace(
        "data-tabulation-data-definition",
        "data-tabulation-dataset-sdtm",
    );
    let report = evaluate_rule_on_submission_with_references(
        &duplicate,
        &[],
        &none_present,
        &Budget::default(),
        forbidden_loader(&Cell::new(0)),
    )
    .unwrap();
    assert_eq!(report.study().unwrap().outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        tags_of(&report),
        &["data-tabulation-dataset-sdtm".to_string()],
        "duplicate leaves report the absent tag once"
    );
}

/// The retained finding's owned bytes stay charged for the report's
/// lifetime and release on drop.
#[test]
fn stf_finding_result_budget_lifetime() {
    let budget = Budget::default();
    let refs = references(&stf_xml("AA-S107t", &["synopsis"]));
    let report = evaluate_rule_on_submission_with_references(
        STF_FILE_TAG_PRESENCE_RULE,
        &[DatasetEntry::new("ae-id")],
        &refs,
        &budget,
        forbidden_loader(&Cell::new(0)),
    )
    .unwrap();
    assert!(report.study_finding().is_some());
    assert_ne!(budget.usage().1, 0);
    drop(report);
    drop(refs);
    assert_eq!(budget.usage(), (0, 0));
}
