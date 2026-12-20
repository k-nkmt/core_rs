//! CT list rules — `get_codelist_attributes` (the CORE-900003
//! shape) and `valid_codelist_dates` (the CORE-900001 shape)
//! bound into `Record Data` rules against `ReferenceData` CT
//! inputs.
//!
//! The rules reduce the published YAML to its checked leaves:
//! `PPTEST not_matches_regex (?i)norm|by` AND `PPORRESU
//! is_not_contained_by $PKUNIT` over the conditioned `Term
//! Signification` read, and `any(TSVCDREF == "CDISC" | "CDISC
//! CT")` AND `TSVCDVER is_not_contained_by $valid_dates` over the
//! catalog date list. YAML declarations and code-built
//! `RuleOperation`s evaluate to identical findings on the same
//! fixture, and every reference failure resolves before the table
//! loader.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::operations::{CtAttribute, CtCondition};
use core_rs::{
    Budget, CheckOutcome, CtMetadata, CtPackageId, DatasetEntry, ExecutionStatus, OutputValue,
    Plan, ReferenceData, Rule, RuleOperation, Sensitivity, SubmissionReport,
    evaluate_rule_on_submission_with_references,
};
use std::sync::Arc;

/// SDTM 2024-09-27: `C85494` PKUNIT carries `"mg"` and `"g"`.
const SDTM_2024: &str = r#"{
    "version": "2024-09-27",
    "codelists": [
        {
            "conceptId": "C85494",
            "submissionValue": "PKUNIT",
            "extensible": "true",
            "terms": [
                {"conceptId": "C28253", "submissionValue": "mg"},
                {"conceptId": "C48155", "submissionValue": "g"}
            ]
        },
        {
            "conceptId": "C99999",
            "submissionValue": "OTHER",
            "terms": [
                {"conceptId": "C90001", "submissionValue": "furlong"}
            ]
        }
    ]
}"#;

/// SDTM 2025-03-28: the same `C85494` PKUNIT plus `"kg"`.
const SDTM_2025: &str = r#"{
    "version": "2025-03-28",
    "codelists": [
        {
            "conceptId": "C85494",
            "submissionValue": "PKUNIT",
            "extensible": "true",
            "terms": [
                {"conceptId": "C28253", "submissionValue": "mg"},
                {"conceptId": "C48155", "submissionValue": "g"},
                {"conceptId": "C48570", "submissionValue": "kg"}
            ]
        }
    ]
}"#;

fn package(package_id: &str, json: &str) -> Arc<CtMetadata> {
    Arc::new(
        CtMetadata::from_json(package_id, json, &Budget::default()).expect("the fixture parses"),
    )
}

fn sdtm_2024() -> Arc<CtMetadata> {
    package("sdtmct-2024-09-27", SDTM_2024)
}

fn sdtm_2025() -> Arc<CtMetadata> {
    package("sdtmct-2025-03-28", SDTM_2025)
}

fn package_id(text: &str) -> CtPackageId {
    CtPackageId::parse(text).expect("the literal id parses")
}

fn never(_: &str) -> Result<Option<Vec<RecordBatch>>, String> {
    panic!("a CT list resolves before any table read")
}

fn entry<'a>(domain: &'a str) -> DatasetEntry<'a> {
    DatasetEntry::new("domain.xpt")
        .with_domain(domain)
        .with_class(match domain {
            "PP" => "FINDINGS",
            _ => "TRIAL DESIGN",
        })
}

fn evaluate(
    yaml: &str,
    domain: &str,
    batches: Vec<RecordBatch>,
    references: &ReferenceData,
) -> SubmissionReport {
    evaluate_rule_on_submission_with_references(
        yaml,
        &[entry(domain)],
        references,
        &Budget::default(),
        move |_: &str| Ok::<Option<Vec<RecordBatch>>, String>(Some(batches.clone())),
    )
    .unwrap()
}

fn evaluate_never(yaml: &str, domain: &str, references: &ReferenceData) -> SubmissionReport {
    evaluate_rule_on_submission_with_references(
        yaml,
        &[entry(domain)],
        references,
        &Budget::default(),
        never,
    )
    .unwrap()
}

fn values<'a>(finding: &'a core_rs::RecordFinding) -> Vec<(&'a str, &'a OutputValue)> {
    finding
        .values()
        .iter()
        .map(|v| (v.name(), v.value()))
        .collect()
}

/// The reduced CORE-900003 shape — a `get_codelist_attributes`
/// read conditioned on `Codelist Code: C85494`, bound as the
/// `is_not_contained_by` operand. `extra` injects alternate
/// `Operations` keys.
fn pkunit_rule(extra: &str) -> String {
    format!(
        "Core:\n  Id: CT-2042\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Check:\n  all:\n\
         \x20   - name: PPTEST\n      operator: not_matches_regex\n      value: (?i)norm|by\n\
         \x20   - name: PPORRESU\n      operator: is_not_contained_by\n      value: $PKUNIT\n\
         Operations:\n  - ct_attribute: Term Signification\n    id: $PKUNIT\n\
         \x20   operator: get_codelist_attributes\n    name: PKUNIT\n\
         \x20   ct_conditions:\n      - Codelist Code: C85494\n{extra}\
         Outcome:\n  Message: not a PKUNIT\n\
         \x20 Output Variables: [PPORRESU, PPTEST, PPTESTCD]\n\
         Rule Type: Record Data\n\
         Scope:\n  Classes:\n    Include:\n      - FINDINGS\n  Domains:\n    Include:\n      - PP\n\
         Sensitivity: Record\n"
    )
}

/// The reduced CORE-900001 shape — `valid_codelist_dates` over
/// the declared catalog, bound as the `is_not_contained_by`
/// operand.
fn dates_rule() -> String {
    "Core:\n  Id: CT-761\n  Version: \"1\"\n  Status: Draft\n\
     Description: a test rule\n\
     Executability: Fully Executable\n\
     Authorities:\n  - Organization: CDISC\n\
     Check:\n  all:\n\
     \x20   - any:\n        - name: TSVCDREF\n          operator: equal_to\n\
     \x20         value: CDISC\n          value_is_literal: true\n\
     \x20       - name: TSVCDREF\n          operator: equal_to\n\
     \x20         value: CDISC CT\n          value_is_literal: true\n\
     \x20   - name: TSVCDVER\n      operator: is_not_contained_by\n      value: $valid_dates\n\
     Operations:\n  - ct_package_types:\n      - SDTM\n    id: $valid_dates\n\
     \x20   operator: valid_codelist_dates\n\
     Outcome:\n  Message: not a published date\n\
     \x20 Output Variables: [TSVCDVER, TSVCDREF]\n\
     Rule Type: Record Data\n\
     Scope:\n  Classes:\n    Include:\n      - TRIAL DESIGN\n  Domains:\n    Include:\n      - TS\n\
     Sensitivity: Record\n"
        .to_string()
}

/// PP rows: `(PPTEST, PPORRESU)` — PPTESTCD carries the row's
/// index so each finding pins its record.
fn pp_batch(rows: &[(&str, &str)]) -> Vec<RecordBatch> {
    let schema = schema(&[
        ("PPTEST", DataType::Utf8, false),
        ("PPORRESU", DataType::Utf8, false),
        ("PPTESTCD", DataType::Utf8, false),
    ]);
    vec![batch(
        schema,
        vec![
            (
                "PPTEST",
                utf8(&rows.iter().map(|r| Some(r.0)).collect::<Vec<_>>()),
            ),
            (
                "PPORRESU",
                utf8(&rows.iter().map(|r| Some(r.1)).collect::<Vec<_>>()),
            ),
            (
                "PPTESTCD",
                utf8(
                    &(0..rows.len())
                        .map(|i| Some(Box::leak(i.to_string().into_boxed_str()) as &str))
                        .collect::<Vec<_>>(),
                ),
            ),
        ],
    )]
}

/// TS rows: `(TSVCDREF, TSVCDVER)`.
fn ts_batch(rows: &[(&str, &str)]) -> Vec<RecordBatch> {
    let schema = schema(&[
        ("TSVCDREF", DataType::Utf8, false),
        ("TSVCDVER", DataType::Utf8, false),
    ]);
    vec![batch(
        schema,
        vec![
            (
                "TSVCDREF",
                utf8(&rows.iter().map(|r| Some(r.0)).collect::<Vec<_>>()),
            ),
            (
                "TSVCDVER",
                utf8(&rows.iter().map(|r| Some(r.1)).collect::<Vec<_>>()),
            ),
        ],
    )]
}

fn pp_fixture() -> Vec<RecordBatch> {
    pp_batch(&[
        ("Clearance", "furlong"),  // non-normalized + unlisted unit: Fail
        ("normalized", "furlong"), // normalized parameter: Pass
        ("CL by weight", "mg"),    // "by" matches the regex: Pass
        ("Clearance", "mg"),       // listed unit: Pass
        ("Clearance", "kg"),       // only in the 2025 package
    ])
}

/// Failing rows are the non-normalized parameters whose unit is
/// not in the selected PKUNIT list — the first row always, the
/// fifth only when the 2025 package is not selected.
fn pkunit_fails(units_include_kg: bool, report: &core_rs::RuleReport) {
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    let expected = if units_include_kg { 1 } else { 2 };
    assert_eq!(findings.len(), expected);
    assert_eq!(findings[0].origin().global_row, 0);
    assert_eq!(
        values(&findings[0]),
        [
            ("PPORRESU", &OutputValue::Text("furlong".to_owned())),
            ("PPTEST", &OutputValue::Text("Clearance".to_owned())),
            ("PPTESTCD", &OutputValue::Text("0".to_owned())),
        ]
    );
    if !units_include_kg {
        assert_eq!(findings[1].origin().global_row, 4);
    }
}

#[test]
fn pkunit_yaml_rule_fails_unlisted_units() {
    let references = ReferenceData::new()
        .with_ct_package(sdtm_2024())
        .unwrap()
        .with_ct_package(sdtm_2025())
        .unwrap();
    let report = select(
        evaluate(&pkunit_rule(""), "PP", pp_fixture(), &references),
        "domain.xpt",
    );
    // No selector: every loaded body contributes — both versions
    // merge into `[mg, g, kg]`, so only "furlong" fails.
    pkunit_fails(true, &report);
}

#[test]
fn pkunit_code_built_rule_matches_yaml() {
    let references = ReferenceData::new()
        .with_ct_package(sdtm_2024())
        .unwrap()
        .with_ct_package(sdtm_2025())
        .unwrap();
    let yaml_report = select(
        evaluate(&pkunit_rule(""), "PP", pp_fixture(), &references),
        "domain.xpt",
    );
    let built_report = select(
        Rule::record_data(
            Plan::all([
                Plan::not_matches_regex("PPTEST", "(?i)norm|by").unwrap(),
                Plan::is_not_contained_by_operation("PPORRESU", "$PKUNIT", false),
            ]),
            "not a PKUNIT",
            Sensitivity::Record,
        )
        .with_operations(vec![RuleOperation::get_codelist_attributes(
            "$PKUNIT",
            CtAttribute::TermSignification,
            vec![CtCondition::CodelistCode(Some("C85494".to_owned()))],
        )])
        .with_output_variables(vec![
            "PPORRESU".to_string(),
            "PPTEST".to_string(),
            "PPTESTCD".to_string(),
        ])
        .evaluate_on_submission_with_references(
            &[DatasetEntry::new("pp.xpt").with_domain("PP")],
            &references,
            &Budget::default(),
            move |_: &str| Ok::<Option<Vec<RecordBatch>>, String>(Some(pp_fixture())),
        )
        .unwrap(),
        "pp.xpt",
    );
    pkunit_fails(true, &built_report);
    for (built, yaml) in built_report
        .record_findings()
        .iter()
        .zip(yaml_report.record_findings())
    {
        assert_eq!(values(built), values(yaml));
    }
}

#[test]
fn pkunit_version_selects_the_fixed_date() {
    // `version` pins the read to the packages published on that
    // date — the 2025 body alone, so "kg" is a listed unit.
    let references = ReferenceData::new()
        .with_ct_package(sdtm_2024())
        .unwrap()
        .with_ct_package(sdtm_2025())
        .unwrap();
    let report = select(
        evaluate(
            &pkunit_rule("    version: 2025-03-28\n"),
            "PP",
            pp_fixture(),
            &references,
        ),
        "domain.xpt",
    );
    pkunit_fails(true, &report);

    // A fixed package id selects that one body — `ct_version` is
    // the same key.
    let report = select(
        evaluate(
            &pkunit_rule("    ct_version: sdtmct-2024-09-27\n"),
            "PP",
            pp_fixture(),
            &references,
        ),
        "domain.xpt",
    );
    pkunit_fails(false, &report);
}

#[test]
fn pkunit_ct_packages_and_selected_ids_choose_bodies() {
    // `ct_packages` resolves each declared id in order — the old
    // package alone drops "kg" from the list.
    let references = ReferenceData::new()
        .with_ct_package(sdtm_2024())
        .unwrap()
        .with_ct_package(sdtm_2025())
        .unwrap();
    let report = select(
        evaluate(
            &pkunit_rule("    ct_packages: [sdtmct-2024-09-27]\n"),
            "PP",
            pp_fixture(),
            &references,
        ),
        "domain.xpt",
    );
    pkunit_fails(false, &report);

    // The runtime's selected ids override the declared fixed
    // version: selecting the old package keeps "kg" unlisted even
    // though `version` names the new date.
    let references = ReferenceData::new()
        .with_ct_package(sdtm_2024())
        .unwrap()
        .with_ct_package(sdtm_2025())
        .unwrap()
        .with_selected_ct_packages(vec![package_id("sdtmct-2024-09-27")]);
    let report = select(
        evaluate(
            &pkunit_rule("    version: 2025-03-28\n"),
            "PP",
            pp_fixture(),
            &references,
        ),
        "domain.xpt",
    );
    pkunit_fails(false, &report);
}

#[test]
fn pkunit_missing_selection_is_incomplete_before_the_loader() {
    // A requested id with no loaded body reports
    // `missing_reference` at the operation's path — the declared
    // catalog does not rescue it — ahead of any table read.
    let references = ReferenceData::new()
        .with_ct_package(sdtm_2025())
        .unwrap()
        .with_ct_catalog(vec![package_id("sdtmct-2024-09-27")]);
    let report = evaluate_never(
        &pkunit_rule("    ct_packages: [sdtmct-2024-09-27]\n"),
        "PP",
        &references,
    );
    assert_eq!(report.reports().len(), 1);
    let report = &report.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "missing_reference");
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Operations[0]")
    );

    // No loaded bodies at all is `missing_reference` too.
    let report = evaluate_never(&pkunit_rule(""), "PP", &ReferenceData::new());
    let report = &report.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "missing_reference");
}

#[test]
fn valid_dates_rule_reads_the_catalog() {
    // The catalog alone supplies the date list — the loaded body
    // has no side effect and no selected package is consulted.
    let references = ReferenceData::new()
        .with_ct_package(sdtm_2024())
        .unwrap()
        .with_ct_catalog(vec![
            package_id("sdtmct-2024-09-27"),
            package_id("sdtmct-2025-03-28"),
            package_id("adamct-2024-06-14"),
        ])
        .with_selected_ct_packages(vec![package_id("sendct-2020-01-01")]);
    let report = select(
        evaluate(
            &dates_rule(),
            "TS",
            ts_batch(&[
                ("CDISC", "2025-03-28"),    // published SDTM date: Pass
                ("CDISC", "2024-06-14"),    // an ADaM-only date: Fail
                ("CDISC CT", "2024-09-27"), // the other CDISC ref: Pass
                ("OTHER", "1999-01-01"),    // non-CDISC ref: Pass
            ]),
            &references,
        ),
        "domain.xpt",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].origin().global_row, 1);
    assert_eq!(
        values(&findings[0]),
        [
            ("TSVCDVER", &OutputValue::Text("2024-06-14".to_owned())),
            ("TSVCDREF", &OutputValue::Text("CDISC".to_owned())),
        ]
    );
}

#[test]
fn valid_dates_requires_the_catalog_not_bodies() {
    // A loaded package body never substitutes for the catalog.
    let references = ReferenceData::new().with_ct_package(sdtm_2024()).unwrap();
    let report = evaluate_never(&dates_rule(), "TS", &references);
    let report = &report.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "missing_reference");

    // The code-built shape resolves the same catalog.
    let references = ReferenceData::new().with_ct_catalog(vec![
        package_id("sdtmct-2024-09-27"),
        package_id("sdtmct-2025-03-28"),
    ]);
    let report = select(
        Rule::record_data(
            Plan::all([
                Plan::any([
                    Plan::equal_to(
                        core_rs::Column::Name("TSVCDREF".to_string()),
                        scalar_utf8(Some("CDISC")),
                    ),
                    Plan::equal_to(
                        core_rs::Column::Name("TSVCDREF".to_string()),
                        scalar_utf8(Some("CDISC CT")),
                    ),
                ]),
                Plan::is_not_contained_by_operation("TSVCDVER", "$valid_dates", false),
            ]),
            "not a published date",
            Sensitivity::Record,
        )
        .with_operations(vec![RuleOperation::valid_codelist_dates(
            "$valid_dates",
            Some(vec!["SDTM".to_owned()]),
        )])
        .evaluate_on_submission_with_references(
            &[DatasetEntry::new("ts.xpt").with_domain("TS")],
            &references,
            &Budget::default(),
            move |_: &str| {
                Ok::<Option<Vec<RecordBatch>>, String>(Some(ts_batch(&[
                    ("CDISC", "2025-03-28"),
                    ("CDISC", "1999-01-01"),
                ])))
            },
        )
        .unwrap(),
        "ts.xpt",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(report.record_findings().len(), 1);
    assert_eq!(report.record_findings()[0].origin().global_row, 1);
}

#[test]
fn ct_operation_decode_rejects_bad_shapes() {
    let references = ReferenceData::new().with_ct_package(sdtm_2024()).unwrap();

    // An unknown `ct_attribute` is a hard definition error.
    let yaml = pkunit_rule("").replace("Term Signification", "Term Vibes");
    let report = evaluate_never(&yaml, "PP", &references);
    assert_eq!(report.diagnostic().unwrap().code, "invalid_definition");
    assert!(report.reports().is_empty());

    // `version` + `ct_version` together cannot pick one fixed
    // version.
    let report = evaluate_never(
        &pkunit_rule("    version: 2025-03-28\n    ct_version: sdtmct-2025-03-28\n"),
        "PP",
        &references,
    );
    assert_eq!(report.diagnostic().unwrap().code, "invalid_definition");

    // `ct_packages` with a fixed version is ambiguous too.
    let report = evaluate_never(
        &pkunit_rule("    version: 2025-03-28\n    ct_packages: [sdtmct-2024-09-27]\n"),
        "PP",
        &references,
    );
    assert_eq!(report.diagnostic().unwrap().code, "invalid_definition");

    // A malformed package id in `ct_packages` is a definition
    // error.
    let report = evaluate_never(
        &pkunit_rule("    ct_packages: [not-a-package]\n"),
        "PP",
        &references,
    );
    assert_eq!(report.diagnostic().unwrap().code, "invalid_definition");

    // An unknown condition key is a definition error.
    let yaml = pkunit_rule("").replace("Codelist Code: C85494", "Bogus Key: C85494");
    let report = evaluate_never(&yaml, "PP", &references);
    assert_eq!(report.diagnostic().unwrap().code, "invalid_definition");

    // A dataset-variable token under `ct_version` is neither a
    // fixed version nor a `version` column reference — a hard
    // definition error.
    let report = evaluate_never(
        &pkunit_rule("    ct_version: TSVCDVER\n"),
        "PP",
        &references,
    );
    assert_eq!(report.diagnostic().unwrap().code, "invalid_definition");

    // A malformed `version` — neither a fixed version nor a column
    // name — is a definition error too.
    let report = evaluate_never(&pkunit_rule("    version: 2025-13-99\n"), "PP", &references);
    assert_eq!(report.diagnostic().unwrap().code, "invalid_definition");

    // `name` is accepted and ignored — including a `$`-form value;
    // this test's references load only the 2024 package, so "kg"
    // stays unlisted.
    let report = select(
        evaluate(
            &pkunit_rule("").replacen("    name: PKUNIT\n", "    name: $other\n", 1),
            "PP",
            pp_fixture(),
            &references,
        ),
        "domain.xpt",
    );
    pkunit_fails(false, &report);
}

/// SDTM 2024-09-27 term codes for the row-version fixture: `C85494`
/// carries `"C24A"` and the shared `"CSHARED"`.
const SDTM_2024_CODES: &str = r#"{
    "version": "2024-09-27",
    "codelists": [
        {
            "conceptId": "C85494",
            "submissionValue": "TERM",
            "extensible": "true",
            "terms": [
                {"conceptId": "C24A", "submissionValue": "old"},
                {"conceptId": "CSHARED", "submissionValue": "shared"}
            ]
        }
    ]
}"#;

/// SDTM 2025-03-28: the same codelist carries `"C25A"` and
/// `"CSHARED"` — `"C24A"` dropped, `"C25A"` added.
const SDTM_2025_CODES: &str = r#"{
    "version": "2025-03-28",
    "codelists": [
        {
            "conceptId": "C85494",
            "submissionValue": "TERM",
            "extensible": "true",
            "terms": [
                {"conceptId": "C25A", "submissionValue": "new"},
                {"conceptId": "CSHARED", "submissionValue": "shared"}
            ]
        }
    ]
}"#;

fn sdtm_2024_codes() -> Arc<CtMetadata> {
    package("sdtmct-2024-09-27", SDTM_2024_CODES)
}

fn sdtm_2025_codes() -> Arc<CtMetadata> {
    package("sdtmct-2025-03-28", SDTM_2025_CODES)
}

/// The reduced CORE-900002 shape — `version: TSVCDVER` makes the
/// `get_codelist_attributes` read row-keyed: each row's version cell
/// selects its `Term CCODE` list, `non_empty($VALID_TERM_CODES)`
/// keeps unresolvable versions from flagging, and `name: TSVCDREF`
/// is accepted and ignored. `version_output` includes `TSVCDVER` in
/// the output variables.
fn versioned_terms_rule(version_output: bool) -> String {
    let outputs = if version_output {
        "[TSVCDREF, TSVCDVER, TSVALCD]"
    } else {
        "[TSVCDREF, TSVALCD]"
    };
    format!(
        "Core:\n  Id: CT-1080\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Check:\n  all:\n\
         \x20   - any:\n        - name: TSVCDREF\n          operator: equal_to\n\
         \x20         value: CDISC\n          value_is_literal: true\n\
         \x20       - name: TSVCDREF\n          operator: equal_to\n\
         \x20         value: CDISC CT\n          value_is_literal: true\n\
         \x20   - name: $VALID_TERM_CODES\n      operator: non_empty\n\
         \x20   - name: TSVALCD\n      operator: is_not_contained_by\n      value: $VALID_TERM_CODES\n\
         Operations:\n  - ct_attribute: Term CCODE\n    id: $VALID_TERM_CODES\n\
         \x20   name: TSVCDREF\n    operator: get_codelist_attributes\n    version: TSVCDVER\n\
         \x20   ct_conditions:\n      - Codelist Code: C85494\n\
         Outcome:\n  Message: not a published term\n\
         \x20 Output Variables: {outputs}\n\
         Rule Type: Record Data\n\
         Scope:\n  Classes:\n    Include:\n      - TRIAL DESIGN\n  Domains:\n    Include:\n      - TS\n\
         Sensitivity: Record\n"
    )
}

/// TS rows: `(TSVCDREF, TSVCDVER, TSVALCD)` across two batches —
/// `TSVCDVER` is nullable and keys repeat noncontiguously.
fn ts_code_batches(
    first: &[(&str, Option<&str>, &str)],
    second: &[(&str, Option<&str>, &str)],
) -> Vec<RecordBatch> {
    let make = |rows: &[(&str, Option<&str>, &str)]| {
        let schema = schema(&[
            ("TSVCDREF", DataType::Utf8, false),
            ("TSVCDVER", DataType::Utf8, true),
            ("TSVALCD", DataType::Utf8, false),
        ]);
        batch(
            schema,
            vec![
                (
                    "TSVCDREF",
                    utf8(&rows.iter().map(|r| Some(r.0)).collect::<Vec<_>>()),
                ),
                (
                    "TSVCDVER",
                    utf8(&rows.iter().map(|r| r.1).collect::<Vec<_>>()),
                ),
                (
                    "TSVALCD",
                    utf8(&rows.iter().map(|r| Some(r.2)).collect::<Vec<_>>()),
                ),
            ],
        )
    };
    vec![make(first), make(second)]
}

/// The shared seven-row fixture: a new-version hit, the same code
/// under the old date, an unregistered version guarded by
/// `non_empty`, a null and an empty version (fallback rows), a
/// `CDISC CT` reference, and a non-CDISC guard pass.
fn ts_code_fixture() -> Vec<RecordBatch> {
    ts_code_batches(
        &[
            ("CDISC", Some("2025-03-28"), "C25A"),
            ("CDISC", Some("2024-09-27"), "C25A"),
            ("CDISC", Some("1999-01-01"), "C24A"),
        ],
        &[
            ("CDISC", None, "C25A"),
            ("CDISC", Some(""), "C24A"),
            ("CDISC CT", Some("2025-03-28"), "C24A"),
            ("Sponsor", Some("2024-09-27"), "C99X"),
        ],
    )
}

#[test]
fn versioned_terms_code_built_rule_matches_yaml() {
    let references = ReferenceData::new()
        .with_ct_package(sdtm_2024_codes())
        .unwrap()
        .with_ct_package(sdtm_2025_codes())
        .unwrap();
    let yaml = versioned_terms_rule(true);
    let yaml_report = select(
        evaluate(&yaml, "TS", ts_code_fixture(), &references),
        "domain.xpt",
    );
    let built_report = select(
        Rule::record_data(
            Plan::all([
                Plan::any([
                    Plan::equal_to(
                        core_rs::Column::Name("TSVCDREF".to_string()),
                        scalar_utf8(Some("CDISC")),
                    ),
                    Plan::equal_to(
                        core_rs::Column::Name("TSVCDREF".to_string()),
                        scalar_utf8(Some("CDISC CT")),
                    ),
                ]),
                Plan::non_empty("$VALID_TERM_CODES"),
                Plan::is_not_contained_by_operation("TSVALCD", "$VALID_TERM_CODES", false),
            ]),
            "not a published term",
            Sensitivity::Record,
        )
        .with_operations(vec![RuleOperation::row_codelist_attributes(
            "$VALID_TERM_CODES",
            CtAttribute::TermCcode,
            vec![CtCondition::CodelistCode(Some("C85494".to_owned()))],
            "TSVCDVER",
            None,
        )])
        .with_output_variables(vec![
            "TSVCDREF".to_string(),
            "TSVCDVER".to_string(),
            "TSVALCD".to_string(),
        ])
        .evaluate_on_submission_with_references(
            &[DatasetEntry::new("ts.xpt").with_domain("TS")],
            &references,
            &Budget::default(),
            move |_: &str| Ok::<Option<Vec<RecordBatch>>, String>(Some(ts_code_fixture())),
        )
        .unwrap(),
        "ts.xpt",
    );

    assert_eq!(built_report.status(), yaml_report.status());
    assert_eq!(built_report.outcome(), yaml_report.outcome());
    assert_eq!(
        built_report.record_findings().len(),
        yaml_report.record_findings().len()
    );
    for (built, yaml) in built_report
        .record_findings()
        .iter()
        .zip(yaml_report.record_findings())
    {
        assert_eq!(built.origin().global_row, yaml.origin().global_row);
        assert_eq!(values(built), values(yaml));
    }
}

#[test]
fn versioned_terms_resolve_per_row_without_fallback() {
    // No explicit selection: registered versions resolve their own
    // package; the unregistered `1999-01-01` and the null/empty
    // cells get empty lists — the `non_empty` guard keeps them
    // passing even though `is_not_contained_by` fires.
    let references = ReferenceData::new()
        .with_ct_package(sdtm_2024_codes())
        .unwrap()
        .with_ct_package(sdtm_2025_codes())
        .unwrap();
    let yaml = versioned_terms_rule(true);
    let report = select(
        evaluate(&yaml, "TS", ts_code_fixture(), &references),
        "domain.xpt",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 2);
    // Row 1: `C25A` is not a 2024 term.
    assert_eq!(findings[0].origin().global_row, 1);
    assert_eq!(
        values(&findings[0]),
        [
            ("TSVCDREF", &OutputValue::Text("CDISC".to_owned())),
            ("TSVCDVER", &OutputValue::Text("2024-09-27".to_owned())),
            ("TSVALCD", &OutputValue::Text("C25A".to_owned())),
        ]
    );
    // Row 5: `CDISC CT` fires the guard too — `C24A` is not a 2025
    // term.
    assert_eq!(findings[1].origin().global_row, 5);
    assert_eq!(
        values(&findings[1]),
        [
            ("TSVCDREF", &OutputValue::Text("CDISC CT".to_owned())),
            ("TSVCDVER", &OutputValue::Text("2025-03-28".to_owned())),
            ("TSVALCD", &OutputValue::Text("C24A".to_owned())),
        ]
    );

    // The single-dataset API reports the same findings.
    let batches = ts_code_fixture();
    let report = evaluate_yaml_with_references(
        &yaml,
        "ts.xpt",
        &batches,
        "TS",
        "TRIAL DESIGN",
        &references,
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, [1, 5]);
}

#[test]
fn versioned_terms_fallback_uses_the_selected_packages() {
    // `selected_ct_packages` supplies the list for the null and
    // empty version cells: `C25A` fails against the selected 2024
    // body while `C24A` — and the registered 2025 version, which
    // outranks the selection — still resolve correctly.
    let references = ReferenceData::new()
        .with_ct_package(sdtm_2024_codes())
        .unwrap()
        .with_ct_package(sdtm_2025_codes())
        .unwrap()
        .with_selected_ct_packages(vec![package_id("sdtmct-2024-09-27")]);
    let report = select(
        evaluate(
            &versioned_terms_rule(true),
            "TS",
            ts_code_fixture(),
            &references,
        ),
        "domain.xpt",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let findings = report.record_findings();
    let rows: Vec<usize> = findings
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, [1, 3, 5]);
    // Row 3: the null version fell back to the 2024 selection.
    assert_eq!(
        values(&findings[1]),
        [
            ("TSVCDREF", &OutputValue::Text("CDISC".to_owned())),
            ("TSVCDVER", &OutputValue::Null),
            ("TSVALCD", &OutputValue::Text("C25A".to_owned())),
        ]
    );
}

#[test]
fn versioned_terms_ct_packages_fallback_and_preflight() {
    // The rule's own `ct_packages` is the fallback selection: the
    // null cell resolves the old body while the new-version row
    // still overrides it.
    let yaml = versioned_terms_rule(true).replace(
        "    version: TSVCDVER\n",
        "    version: TSVCDVER\n    ct_packages: [sdtmct-2024-09-27]\n",
    );
    let references = ReferenceData::new()
        .with_ct_package(sdtm_2024_codes())
        .unwrap()
        .with_ct_package(sdtm_2025_codes())
        .unwrap();
    let report = select(
        evaluate(&yaml, "TS", ts_code_fixture(), &references),
        "domain.xpt",
    );
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, [1, 3, 5]);

    // No CT body and no selection: the preflight reports
    // `missing_reference` at the operation's path before the table
    // loader can run.
    let report = evaluate_never(&versioned_terms_rule(false), "TS", &ReferenceData::new());
    let report = &report.reports()[0];
    let diagnostic = report.diagnostic().unwrap();
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(diagnostic.code, "missing_reference");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));

    // A missing version column is an absent scan input: the
    // operation is indeterminate and the rows skip.
    let batches = {
        let schema = schema(&[
            ("TSVCDREF", DataType::Utf8, false),
            ("TSVALCD", DataType::Utf8, false),
        ]);
        vec![batch(
            schema,
            vec![
                ("TSVCDREF", utf8(&[Some("CDISC")])),
                ("TSVALCD", utf8(&[Some("C25A")])),
            ],
        )]
    };
    let report = select(
        evaluate(&versioned_terms_rule(false), "TS", batches, &references),
        "domain.xpt",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));

    // A `value: $id` membership other than `is_not_contained_by`
    // is a hard definition error on a row-keyed result.
    let yaml = versioned_terms_rule(false).replace("is_not_contained_by", "is_contained_by");
    let report = evaluate_never(&yaml, "TS", &references);
    assert_eq!(report.diagnostic().unwrap().code, "invalid_definition");
}

#[test]
fn versioned_terms_full_id_casing_and_unused_selection() {
    // A version cell holding a full package id resolves the body
    // under ASCII case folding — `SDTMCT-2025-03-28` and
    // `SdtmCt-2024-09-27` are the canonical registrations.
    let references = ReferenceData::new()
        .with_ct_package(sdtm_2024_codes())
        .unwrap()
        .with_ct_package(sdtm_2025_codes())
        .unwrap();
    let batches = ts_code_batches(
        &[("CDISC", Some("SDTMCT-2025-03-28"), "C25A")],
        &[("CDISC", Some("SdtmCt-2024-09-27"), "C25A")],
    );
    let report = select(
        evaluate(&versioned_terms_rule(false), "TS", batches, &references),
        "domain.xpt",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, [1]);

    // A selected id that is not loaded reports only when the
    // fallback is actually used: rows keyed entirely by registered
    // versions never resolve the missing selection.
    let references = ReferenceData::new()
        .with_ct_package(sdtm_2024_codes())
        .unwrap()
        .with_ct_package(sdtm_2025_codes())
        .unwrap()
        .with_selected_ct_packages(vec![package_id("sdtmct-2099-01-01")]);
    let batches = ts_code_batches(
        &[
            ("CDISC", Some("2025-03-28"), "C25A"),
            ("CDISC", Some("2024-09-27"), "C24A"),
            ("CDISC", Some("2024-09-27"), "C25A"),
        ],
        &[],
    );
    let report = select(
        evaluate(&versioned_terms_rule(false), "TS", batches, &references),
        "domain.xpt",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, [2]);

    // Distinct unregistered keys and the null cell all share one
    // computed fallback — the same selection resolves each row.
    let references = ReferenceData::new()
        .with_ct_package(sdtm_2024_codes())
        .unwrap()
        .with_ct_package(sdtm_2025_codes())
        .unwrap()
        .with_selected_ct_packages(vec![package_id("sdtmct-2024-09-27")]);
    let batches = ts_code_batches(
        &[
            ("CDISC", Some("2000-01-01"), "C25A"),
            ("CDISC", Some("1999-12-31"), "C24A"),
            ("CDISC", None, "C25A"),
        ],
        &[],
    );
    let report = select(
        evaluate(&versioned_terms_rule(false), "TS", batches, &references),
        "domain.xpt",
    );
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, [0, 2]);

    // The missing selection fires once a row actually needs the
    // fallback — `missing_reference` at the operation's path.
    let references = ReferenceData::new()
        .with_ct_package(sdtm_2024_codes())
        .unwrap()
        .with_ct_package(sdtm_2025_codes())
        .unwrap()
        .with_selected_ct_packages(vec![package_id("sdtmct-2099-01-01")]);
    let report = select(
        evaluate(
            &versioned_terms_rule(false),
            "TS",
            ts_code_batches(&[("CDISC", None, "C25A")], &[]),
            &references,
        ),
        "domain.xpt",
    );
    let diagnostic = report.diagnostic().unwrap();
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(diagnostic.code, "missing_reference");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));
}

// ---------------------------------------------------------------------
// `codelist_terms` / `codelist_extensible` — fixed-package CT reads
// ---------------------------------------------------------------------

/// One SDTM 2024-09-27 package: `C85494` PKUNIT is extensible with
/// terms `"mg"`/`"g"`, `C77777` NONEXT is explicitly non-extensible
/// with terms `"aa"`/`"bb"`, and `C11111` NOEXT carries no
/// `extensible` attribute at all.
const T09_2024: &str = r#"{
    "version": "2024-09-27",
    "codelists": [
        {
            "conceptId": "C85494",
            "submissionValue": "PKUNIT",
            "extensible": "true",
            "terms": [
                {"conceptId": "C28253", "submissionValue": "mg"},
                {"conceptId": "C48155", "submissionValue": "g"}
            ]
        },
        {
            "conceptId": "C77777",
            "submissionValue": "NONEXT",
            "extensible": "false",
            "terms": [
                {"conceptId": "C70001", "submissionValue": "aa"},
                {"conceptId": "C70002", "submissionValue": "bb"}
            ]
        },
        {
            "conceptId": "C11111",
            "submissionValue": "NOEXT",
            "terms": [
                {"conceptId": "C90001", "submissionValue": "zz"}
            ]
        }
    ]
}"#;

/// SDTM 2025-03-28: the same PKUNIT plus `"kg"`.
const T09_2025: &str = r#"{
    "version": "2025-03-28",
    "codelists": [
        {
            "conceptId": "C85494",
            "submissionValue": "PKUNIT",
            "extensible": "true",
            "terms": [
                {"conceptId": "C28253", "submissionValue": "mg"},
                {"conceptId": "C48155", "submissionValue": "g"},
                {"conceptId": "C48570", "submissionValue": "kg"}
            ]
        }
    ]
}"#;

fn t09_2024() -> Arc<CtMetadata> {
    package("sdtmct-2024-09-27", T09_2024)
}

fn t09_2025() -> Arc<CtMetadata> {
    package("sdtmct-2025-03-28", T09_2025)
}

/// The upstream-shaped pair: `$units` is the `codelist_terms` read
/// and `$ext` the `codelist_extensible` flag of the same list. The
/// violation is a unit outside the list while the list is not
/// extensible. `operations_extra` injects selection keys onto the
/// `codelist_terms` item.
fn t09_rule(codelist: &str, level: &str, returntype: &str, operations_extra: &str) -> String {
    format!(
        "Core:\n  Id: CT-T09\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Check:\n  all:\n\
         \x20   - name: PPORRESU\n      operator: is_not_contained_by\n      value: $units\n\
         \x20   - name: $ext\n      operator: equal_to\n      value: false\n\
         Operations:\n  - id: $units\n    operator: codelist_terms\n\
         \x20   codelists: [{codelist}]\n    level: {level}\n    returntype: {returntype}\n{operations_extra}\
         \x20 - id: $ext\n    operator: codelist_extensible\n    codelist: {codelist}\n\
         Outcome:\n  Message: not a listed unit\n\
         \x20 Output Variables: [PPORRESU, $ext]\n\
         Rule Type: Record Data\n\
         Scope:\n  Classes:\n    Include:\n      - FINDINGS\n  Domains:\n    Include:\n      - PP\n\
         Sensitivity: Record\n"
    )
}

/// PP rows: `PPORRESU` only.
fn t09_batch(units: &[&str]) -> Vec<RecordBatch> {
    let schema = schema(&[("PPORRESU", DataType::Utf8, false)]);
    vec![batch(
        schema,
        vec![(
            "PPORRESU",
            utf8(&units.iter().map(|u| Some(*u)).collect::<Vec<_>>()),
        )],
    )]
}

#[test]
fn codelist_terms_rule_consumes_membership_and_boolean() {
    // NONEXT is explicitly non-extensible: the Boolean leaf holds,
    // so rows outside the `aa`/`bb` list violate.
    let references = ReferenceData::new().with_ct_package(t09_2024()).unwrap();
    let report = select(
        evaluate(
            &t09_rule("NONEXT", "term", "value", ""),
            "PP",
            t09_batch(&["aa", "furlong", "bb", "mg"]),
            &references,
        ),
        "domain.xpt",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 2);
    assert_eq!(findings[0].origin().global_row, 1);
    assert_eq!(findings[1].origin().global_row, 3);
    // The `$ext` output is the declared `false` — a typed Boolean.
    assert_eq!(
        values(&findings[0]),
        [
            ("PPORRESU", &OutputValue::Text("furlong".to_owned())),
            ("$ext", &OutputValue::Boolean(false)),
        ]
    );

    // PKUNIT is extensible: the Boolean leaf never holds, so even
    // unlisted units pass.
    let report = select(
        evaluate(
            &t09_rule("PKUNIT", "term", "value", ""),
            "PP",
            t09_batch(&["furlong"]),
            &references,
        ),
        "domain.xpt",
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
}

#[test]
fn codelist_terms_rule_covers_level_returntype_combinations() {
    let references = ReferenceData::new().with_ct_package(t09_2024()).unwrap();
    // `(level, returntype, member, nonmember)` — one row inside the
    // projected values, one outside. NONEXT keeps the Boolean leaf
    // true so membership alone decides.
    for (level, returntype, member, nonmember) in [
        ("term", "value", "aa", "zz"),
        ("term", "code", "C70001", "C90001"),
        ("codelist", "value", "NONEXT", "PKUNIT"),
        ("codelist", "code", "C77777", "C85494"),
    ] {
        let report = select(
            evaluate(
                &t09_rule("NONEXT", level, returntype, ""),
                "PP",
                t09_batch(&[member, nonmember]),
                &references,
            ),
            "domain.xpt",
        );
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "{level}/{returntype}"
        );
        assert_eq!(
            report.outcome(),
            Some(CheckOutcome::Fail),
            "{level}/{returntype}"
        );
        let findings = report.record_findings();
        assert_eq!(findings.len(), 1, "{level}/{returntype}");
        assert_eq!(findings[0].origin().global_row, 1, "{level}/{returntype}");
    }
    // The case-insensitive name lookup reaches the same list —
    // codelist_extensible keeps its exact spelling.
    let folded = t09_rule("NONEXT", "term", "value", "")
        .replace("codelists: [NONEXT]", "codelists: [nonext]");
    let report = select(
        evaluate(&folded, "PP", t09_batch(&["aa", "zz"]), &references),
        "domain.xpt",
    );
    assert_eq!(report.record_findings().len(), 1);
}

#[test]
fn codelist_extensible_output_distinguishes_absent_from_false() {
    // NOEXT declares no `extensible`: the scalar is a typed null —
    // distinct from NONEXT's `false` — and `equal_to false` does
    // not hold, so no row violates even outside the list.
    let references = ReferenceData::new().with_ct_package(t09_2024()).unwrap();
    let report = select(
        evaluate(
            &t09_rule("NOEXT", "term", "value", ""),
            "PP",
            t09_batch(&["furlong"]),
            &references,
        ),
        "domain.xpt",
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));

    // Project the null scalar through a failing leaf instead: the
    // output is Null, not `false`.
    let probe = "Core:\n  Id: CT-T09N\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Check:\n  all:\n    - name: PPORRESU\n      operator: equal_to\n      value: unlisted\n      value_is_literal: true\n\
         Operations:\n  - id: $ext\n    operator: codelist_extensible\n    codelist: NOEXT\n\
         Outcome:\n  Message: probe\n  Output Variables: [PPORRESU, $ext]\n\
         Rule Type: Record Data\n\
         Scope:\n  Classes:\n    Include:\n      - FINDINGS\n  Domains:\n    Include:\n      - PP\n\
         Sensitivity: Record\n";
    let report = select(
        evaluate(probe, "PP", t09_batch(&["unlisted"]), &references),
        "domain.xpt",
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(
        values(&findings[0]),
        [
            ("PPORRESU", &OutputValue::Text("unlisted".to_owned())),
            ("$ext", &OutputValue::Null),
        ]
    );

    // The exact-match lookup is case-sensitive: `noext` names no
    // list.
    let report = evaluate_never(
        &probe.replace("codelist: NOEXT", "codelist: noext"),
        "PP",
        &references,
    );
    assert_eq!(
        report.reports()[0].diagnostic().unwrap().code,
        "missing_reference"
    );
}

#[test]
fn codelist_fixed_package_selection() {
    let both = || {
        ReferenceData::new()
            .with_ct_package(t09_2024())
            .unwrap()
            .with_ct_package(t09_2025())
            .unwrap()
    };
    // `ct_packages` pins the one body: the 2024 read has no `kg`,
    // so `kg` violates under the NONEXT-free boolean-true shape —
    // probe membership directly with a terms-only rule.
    let terms_only = |extra: &str| {
        format!(
            "Core:\n  Id: CT-T09S\n  Version: \"1\"\n  Status: Draft\n\
             Description: a test rule\n\
             Executability: Fully Executable\n\
             Authorities:\n  - Organization: CDISC\n\
             Check:\n  all:\n    - name: PPORRESU\n      operator: is_not_contained_by\n      value: $units\n\
             Operations:\n  - id: $units\n    operator: codelist_terms\n\
             \x20   codelists: [PKUNIT]\n    level: term\n    returntype: value\n{extra}\
             Outcome:\n  Message: not a listed unit\n  Output Variables: [PPORRESU]\n\
             Rule Type: Record Data\n\
             Scope:\n  Classes:\n    Include:\n      - FINDINGS\n  Domains:\n    Include:\n      - PP\n\
             Sensitivity: Record\n"
        )
    };
    // The 2024 selection drops `kg` — row 1 violates.
    let report = select(
        evaluate(
            &terms_only("    ct_packages: [sdtmct-2024-09-27]\n"),
            "PP",
            t09_batch(&["mg", "kg"]),
            &both(),
        ),
        "domain.xpt",
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(report.record_findings()[0].origin().global_row, 1);
    // The 2025 selection lists `kg` — everything passes.
    let report = select(
        evaluate(
            &terms_only("    ct_packages: [sdtmct-2025-03-28]\n"),
            "PP",
            t09_batch(&["mg", "kg"]),
            &both(),
        ),
        "domain.xpt",
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    // No selection with two provided packages is ambiguous — an
    // unresolved reference before any table read.
    let report = evaluate_never(&terms_only(""), "PP", &both());
    let report = &report.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "unresolved_reference");
    // One provided package needs no selection.
    let single = ReferenceData::new().with_ct_package(t09_2025()).unwrap();
    let report = select(
        evaluate(&terms_only(""), "PP", t09_batch(&["kg"]), &single),
        "domain.xpt",
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    // A selected id with no loaded body is a missing reference.
    let report = evaluate_never(
        &terms_only("    ct_packages: [sdtmct-2020-01-01]\n"),
        "PP",
        &both(),
    );
    assert_eq!(
        report.reports()[0].diagnostic().unwrap().code,
        "missing_reference"
    );
    // No CT package at all is a missing reference too.
    let report = evaluate_never(&terms_only(""), "PP", &ReferenceData::new());
    assert_eq!(
        report.reports()[0].diagnostic().unwrap().code,
        "missing_reference"
    );
}

#[test]
fn codelist_rule_decode_and_reference_failures() {
    let references = ReferenceData::new().with_ct_package(t09_2024()).unwrap();
    // An unknown codelist name reports `missing_reference` at the
    // operation's path — for both operators.
    let report = evaluate_never(&t09_rule("NOSUCH", "term", "value", ""), "PP", &references);
    let report = &report.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "missing_reference");
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Operations[0]")
    );

    // More than one `ct_packages` id cannot pick the single fixed
    // package.
    let report = evaluate_never(
        &t09_rule(
            "PKUNIT",
            "term",
            "value",
            "    ct_packages: [sdtmct-2024-09-27, sdtmct-2025-03-28]\n",
        ),
        "PP",
        &references,
    );
    assert_eq!(report.diagnostic().unwrap().code, "invalid_definition");
    // An empty `codelists` sequence is a definition error.
    let report = evaluate_never(
        &t09_rule("PKUNIT", "term", "value", "").replace("codelists: [PKUNIT]", "codelists: []"),
        "PP",
        &references,
    );
    assert_eq!(report.diagnostic().unwrap().code, "invalid_definition");
    // A level outside the adopted pair is a definition error.
    let report = evaluate_never(&t09_rule("PKUNIT", "Term", "value", ""), "PP", &references);
    assert_eq!(report.diagnostic().unwrap().code, "invalid_definition");
    // A missing `level`/`returntype`/`codelist` is a definition error.
    let missing_level = t09_rule("PKUNIT", "term", "value", "").replace("    level: term\n", "");
    let report = evaluate_never(&missing_level, "PP", &references);
    assert_eq!(report.diagnostic().unwrap().code, "invalid_definition");
    let missing_returntype =
        t09_rule("PKUNIT", "term", "value", "").replace("    returntype: value\n", "");
    let report = evaluate_never(&missing_returntype, "PP", &references);
    assert_eq!(report.diagnostic().unwrap().code, "invalid_definition");
    let missing_codelist =
        t09_rule("PKUNIT", "term", "value", "").replace("    codelist: PKUNIT\n", "");
    let report = evaluate_never(&missing_codelist, "PP", &references);
    assert_eq!(report.diagnostic().unwrap().code, "invalid_definition");
    // The row-keyed upstream shape keys are not typed inputs of the
    // fixed form.
    let report = evaluate_never(
        &t09_rule("PKUNIT", "term", "value", "    term_code: PPORRESU\n"),
        "PP",
        &references,
    );
    assert_eq!(report.diagnostic().unwrap().code, "unsupported_definition");
    // `pref_term` is an upstream row-shaped result type outside the
    // fixed-package subset.
    let report = evaluate_never(
        &t09_rule("PKUNIT", "term", "pref_term", ""),
        "PP",
        &references,
    );
    assert_eq!(report.diagnostic().unwrap().code, "unsupported_definition");
}

#[test]
fn codelist_terms_code_built_rule_matches_yaml() {
    use arrow_array::BooleanArray;
    let references = ReferenceData::new().with_ct_package(t09_2024()).unwrap();
    let yaml_report = select(
        evaluate(
            &t09_rule("NONEXT", "term", "value", ""),
            "PP",
            t09_batch(&["aa", "furlong", "bb", "mg"]),
            &references,
        ),
        "domain.xpt",
    );
    let boolean = |value: bool| {
        core_rs::Operand::Scalar(arrow_array::Scalar::new(std::sync::Arc::new(
            BooleanArray::from(vec![Some(value)]),
        )))
    };
    let built_report = select(
        Rule::record_data(
            Plan::all([
                Plan::is_not_contained_by_operation("PPORRESU", "$units", false),
                Plan::equal_to(core_rs::Column::Name("$ext".to_string()), boolean(false)),
            ]),
            "not a listed unit",
            Sensitivity::Record,
        )
        .with_operations(vec![
            RuleOperation::codelist_terms(
                "$units",
                vec!["NONEXT".to_owned()],
                core_rs::operations::CodelistLevel::Term,
                core_rs::operations::CodelistReturnType::Value,
                None,
            ),
            RuleOperation::codelist_extensible("$ext", "NONEXT", None),
        ])
        .with_output_variables(vec!["PPORRESU".to_string(), "$ext".to_string()])
        .evaluate_on_submission_with_references(
            &[DatasetEntry::new("pp.xpt").with_domain("PP")],
            &references,
            &Budget::default(),
            move |_: &str| {
                Ok::<Option<Vec<RecordBatch>>, String>(Some(t09_batch(&[
                    "aa", "furlong", "bb", "mg",
                ])))
            },
        )
        .unwrap(),
        "pp.xpt",
    );
    assert_eq!(built_report.status(), ExecutionStatus::Succeeded);
    assert_eq!(built_report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(built_report.record_findings().len(), 2);
    for (built, yaml) in built_report
        .record_findings()
        .iter()
        .zip(yaml_report.record_findings())
    {
        assert_eq!(values(built), values(yaml));
    }
}

const T10_DEFINE: &str = r#"<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
<Study OID="S1"><MetaDataVersion OID="MDV.1" def:DefineVersion="2.1">
<ItemGroupDef OID="IG.PP" Name="PP"/>
<CodeList OID="CL.UNIT" Name="Unit" DataType="text">
  <EnumeratedItem CodedValue="mg" def:ExtendedValue="Yes"/>
  <EnumeratedItem CodedValue="g" def:ExtendedValue="Yes"/>
  <EnumeratedItem CodedValue="plain"/>
  <Alias Context="nci:ExtCodeID" Name="C71620"/>
</CodeList>
<CodeList OID="CL.OTHER" Name="Other" DataType="text">
  <EnumeratedItem CodedValue="OTHERX" def:ExtendedValue="Yes"/>
  <Alias Context="nci:ExtCodeID" Name="C99999"/>
</CodeList>
</MetaDataVersion></Study></ODM>"#;

fn t10_references() -> ReferenceData {
    let define =
        core_rs::DefineMetadata::from_xml(T10_DEFINE, None, None, &Budget::default()).unwrap();
    ReferenceData::new().with_define(define)
}

fn t10_rule(codelists: &str) -> String {
    format!(
        "Core:\n  Id: CT-T10\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Check:\n  all:\n\
         \x20   - name: PPORRESU\n      operator: is_not_contained_by\n      value: $ext_values\n\
         Operations:\n  - id: $ext_values\n    operator: define_extensible_codelists\n\
         \x20   codelists: {codelists}\n\
         Outcome:\n  Message: not an extensible term\n\
         \x20 Output Variables: [PPORRESU, $ext_values]\n\
         Rule Type: Record Data\n\
         Scope:\n  Classes:\n    Include:\n      - FINDINGS\n  Domains:\n    Include:\n      - PP\n\
         Sensitivity: Record\n"
    )
}

#[test]
fn define_extensible_codelists_rule_needs_no_ct_package() {
    // Only Define is supplied: ALL keeps declaration order across
    // the eligible NCI-coded lists and no CT body is consulted.
    let report = select(
        evaluate(
            &t10_rule("[ALL]"),
            "PP",
            t09_batch(&["mg", "furlong", "OTHERX"]),
            &t10_references(),
        ),
        "domain.xpt",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(report.record_findings().len(), 1);
    assert_eq!(report.record_findings()[0].origin().global_row, 1);
    let finding = &report.record_findings()[0];
    assert_eq!(finding.values()[0].name(), "PPORRESU");
    assert_eq!(
        finding.values()[0].value(),
        &OutputValue::Text("furlong".to_owned())
    );
    let OutputValue::StringList(ext_values) = finding.values()[1].value() else {
        panic!("expected the projected extensible values list");
    };
    assert_eq!(ext_values.values(), ["mg", "g", "OTHERX"]);

    // A named lookup is ASCII case-insensitive and request-ordered.
    let report = select(
        evaluate(
            &t10_rule("[other, UNIT]"),
            "PP",
            t09_batch(&["OTHERX", "g"]),
            &t10_references(),
        ),
        "domain.xpt",
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
}

#[test]
fn define_extensible_codelists_code_built_rule_matches_yaml() {
    let yaml_report = select(
        evaluate(
            &t10_rule("[unit]"),
            "PP",
            t09_batch(&["mg", "furlong"]),
            &t10_references(),
        ),
        "domain.xpt",
    );
    let built_report = select(
        Rule::record_data(
            Plan::all([Plan::is_not_contained_by_operation(
                "PPORRESU",
                "$ext_values",
                false,
            )]),
            "not an extensible term",
            Sensitivity::Record,
        )
        .with_operations(vec![RuleOperation::define_extensible_codelists(
            "$ext_values",
            vec!["unit".to_owned()],
        )])
        .with_output_variables(vec!["PPORRESU".to_string(), "$ext_values".to_string()])
        .evaluate_on_submission_with_references(
            &[DatasetEntry::new("pp.xpt").with_domain("PP")],
            &t10_references(),
            &Budget::default(),
            move |_: &str| {
                Ok::<Option<Vec<RecordBatch>>, String>(Some(t09_batch(&["mg", "furlong"])))
            },
        )
        .unwrap(),
        "pp.xpt",
    );
    assert_eq!(built_report.status(), ExecutionStatus::Succeeded);
    assert_eq!(built_report.outcome(), yaml_report.outcome());
    for (built, yaml) in built_report
        .record_findings()
        .iter()
        .zip(yaml_report.record_findings())
    {
        assert_eq!(values(built), values(yaml));
    }
}

#[test]
fn define_extensible_codelists_reference_and_decode_failures_preflight() {
    // A missing Define is a missing reference before the table loader.
    let report = evaluate_never(&t10_rule("[unit]"), "PP", &ReferenceData::new());
    assert_eq!(report.reports()[0].status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.reports()[0].diagnostic().unwrap().code,
        "missing_reference"
    );
    assert_eq!(
        report.reports()[0].diagnostic().unwrap().path.as_deref(),
        Some("Operations[0]")
    );
    // A named list absent from the supplied Define is likewise
    // preflighted.
    let report = evaluate_never(&t10_rule("[nosuch]"), "PP", &t10_references());
    assert_eq!(
        report.reports()[0].diagnostic().unwrap().code,
        "missing_reference"
    );
    // ALL mixed with names and an empty list are definition errors.
    for codelists in ["[ALL, unit]", "[]"] {
        let report = evaluate_never(&t10_rule(codelists), "PP", &t10_references());
        assert_eq!(report.diagnostic().unwrap().code, "invalid_definition");
    }
    // The singular key from the upstream guide example is not the
    // adopted input spelling.
    let singular = t10_rule("[unit]").replace("codelists: [unit]", "codelist: [unit]");
    let report = evaluate_never(&singular, "PP", &t10_references());
    assert_eq!(report.diagnostic().unwrap().code, "invalid_definition");
}
