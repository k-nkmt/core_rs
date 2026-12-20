//! Row-keyed Library label reads — `label_referenced_variable_metadata`
//! (the CORE-900001 shape): each row's label cell resolves the
//! IG variable `role`s and `name`s carrying that exact label, the
//! `$roles contains <literal>` leaves gate the check, and
//! `FATESTCD is_not_substring_of $names` tests the row's name list.
//!
//! The rules reduce the published YAML to the checked leaves:
//! `all` of the role-literal `any` and the substring membership.
//! Repeated labels across two IG domains merge into one list,
//! `attribute_name` defaults to `role`, and a missing Library
//! reports `missing_library` before any table read.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, DatasetEntry, ExecutionStatus, LibraryMetadata, OutputValue,
    ReferenceData, SubmissionReport, evaluate_rule_on_submission_with_references,
};
use std::sync::Arc;

/// A small IG: "Route" labels `XXROUTE`/`YYROUTE` as `Synonym
/// Qualifier` across two domains (a repeated label), "Severity"
/// labels `ADSEV`, and "Category" carries only `Topic` — a role
/// that suppresses the check's `any` group.
const IG_JSON: &str = r#"{
    "version": "3.4",
    "_links": {"self": {"href": "/mdr/sdtmig/3-4"}},
    "classes": [
        {
            "name": "Findings",
            "ordinal": "1",
            "datasets": [
                {
                    "name": "XX",
                    "ordinal": "1",
                    "datasetVariables": [
                        {"name": "XXROUTE", "ordinal": "1", "label": "Route", "role": "Synonym Qualifier"},
                        {"name": "XXCAT", "ordinal": "2", "label": "Category", "role": "Topic"}
                    ]
                },
                {
                    "name": "YY",
                    "ordinal": "2",
                    "datasetVariables": [
                        {"name": "YYROUTE", "ordinal": "1", "label": "Route", "role": "Synonym Qualifier"}
                    ]
                }
            ]
        },
        {
            "name": "Special Purpose",
            "ordinal": "2",
            "datasets": [
                {
                    "name": "AD",
                    "ordinal": "1",
                    "datasetVariables": [
                        {"name": "ADSEV", "ordinal": "1", "label": "Severity", "role": "Synonym Qualifier"}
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

fn entry<'a>(domain: &'a str) -> DatasetEntry<'a> {
    DatasetEntry::new("domain.xpt")
        .with_domain(domain)
        .with_class("FINDINGS")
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

/// The published rule verbatim: the same check plus
/// `attribute_name: role` on `$fatest_lib_roles` and both `$ids`
/// projected as `Output Variables` under `Classes Include FINDINGS
/// ABOUT`.
const TESTCD_ROLE_CONSISTENCY_RULE: &str =
    include_str!("../fixtures/composed/testcd_role_consistency.yaml");

fn never(_: &str) -> Result<Option<Vec<RecordBatch>>, String> {
    panic!("the check resolves before any table read")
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

/// The reduced CORE-900001 shape: `$roles` and `$names` are both
/// row-keyed reads over the `FATEST` label column — the role
/// `any` group keeps non-qualifying labels from flagging.
/// `roles_attribute` injects `attribute_name: role` or leaves the
/// default.
fn label_rule(roles_attribute: &str) -> String {
    let role_clause = if roles_attribute.is_empty() {
        String::new()
    } else {
        format!("    attribute_name: {roles_attribute}\n")
    };
    format!(
        "Core:\n  Id: LB-2122\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Check:\n  all:\n\
         \x20   - any:\n        - name: $roles\n          operator: contains\n\
         \x20         value: Record\n          value_is_literal: true\n\
         \x20       - name: $roles\n          operator: contains\n\
         \x20         value: Variable\n          value_is_literal: true\n\
         \x20       - name: $roles\n          operator: contains\n\
         \x20         value: Result\n          value_is_literal: true\n\
         \x20       - name: $roles\n          operator: contains\n\
         \x20         value: Grouping\n          value_is_literal: true\n\
         \x20       - name: $roles\n          operator: contains\n\
         \x20         value: Synonym Qualifier\n          value_is_literal: true\n\
         \x20   - name: FATESTCD\n      operator: is_not_substring_of\n      value: $names\n\
         Operations:\n  - name: FATEST\n{role_clause}    id: $roles\n\
         \x20   operator: label_referenced_variable_metadata\n\
         \x20 - name: FATEST\n    attribute_name: name\n    id: $names\n\
         \x20   operator: label_referenced_variable_metadata\n\
         Outcome:\n  Message: not a referenced variable\n\
         \x20 Output Variables: [FATEST, FATESTCD]\n\
         Rule Type: Record Data\n\
         Scope:\n  Classes:\n    Include:\n      - FINDINGS\n  Domains:\n    Include:\n      - FA\n\
         Sensitivity: Record\n"
    )
}

/// FA rows: `(FATEST, FATESTCD)` across two batches — `FATEST`
/// nullable, labels repeat noncontiguously.
fn fa_batches(first: &[(Option<&str>, &str)], second: &[(Option<&str>, &str)]) -> Vec<RecordBatch> {
    let make = |rows: &[(Option<&str>, &str)]| {
        let schema = schema(&[
            ("FATEST", DataType::Utf8, true),
            ("FATESTCD", DataType::Utf8, false),
        ]);
        batch(
            schema,
            vec![
                (
                    "FATEST",
                    utf8(&rows.iter().map(|r| r.0).collect::<Vec<_>>()),
                ),
                (
                    "FATESTCD",
                    utf8(&rows.iter().map(|r| Some(r.1)).collect::<Vec<_>>()),
                ),
            ],
        )
    };
    vec![make(first), make(second)]
}

/// The shared eight-row fixture: substring hits and misses across
/// labels, the `Topic`-role suppression, a `R%TE`/`XXRO_TE` wildcard
/// hit, an unknown label, an explicit empty label, and a null
/// label — every label resolves exactly.
fn fa_fixture() -> Vec<RecordBatch> {
    fa_batches(
        &[
            (Some("Route"), "ROUTE"),  // %ROUTE% in XXROUTE: pass
            (Some("Route"), "SEV"),    // no SEV member: fail
            (Some("Severity"), "SEV"), // %SEV% in ADSEV: pass
        ],
        &[
            (Some("Severity"), "ROUTE"), // no ROUTE member: fail
            (Some("Category"), "ZZZ"),   // Topic role: any suppresses
            (Some("Route"), "R%TE"),     // %R%TE% in XXROUTE: pass
            (Some("Route"), "XXRO_TE"),  // %XXRO_TE% in XXROUTE: pass
            (Some("Unknown"), "ZZZ"),    // empty lists: suppressed
            (Some(""), "ZZZ"),           // exact empty label: suppressed
            (None, "ZZZ"),               // null label: suppressed
        ],
    )
}

/// The verbatim published rule over the shared fixture: the same two
/// rows flag, and each finding projects the row's resolved lists in
/// the declared output order — `Route` carries both `Route`-labelled
/// names and one `Synonym Qualifier` role per label occurrence.
#[test]
fn verbatim_rule_projects_row_keyed_lists() {
    let batches = fa_fixture();
    let report = select(
        evaluate_rule_on_submission_with_references(
            TESTCD_ROLE_CONSISTENCY_RULE,
            &[DatasetEntry::new("domain.xpt")
                .with_domain("FA")
                .with_class("FINDINGS ABOUT")],
            &references(),
            &Budget::default(),
            move |_: &str| Ok::<Option<Vec<RecordBatch>>, String>(Some(batches.clone())),
        )
        .unwrap(),
        "domain.xpt",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 2);
    let rows: Vec<usize> = findings
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, [1, 3]);
    let names: Vec<&str> = findings[0]
        .values()
        .iter()
        .map(|output| output.name())
        .collect();
    assert_eq!(
        names,
        [
            "FATEST",
            "FATESTCD",
            "$fatest_lib_names",
            "$fatest_lib_roles"
        ]
    );
    let list = |finding: &core_rs::RecordFinding, name: &str| -> Vec<String> {
        match finding
            .values()
            .iter()
            .find(|output| output.name() == name)
            .unwrap_or_else(|| panic!("an output named {name}"))
            .value()
        {
            OutputValue::StringList(list) => list.values().to_vec(),
            other => panic!("output {name} is a list, got {other:?}"),
        }
    };
    let first = &findings[0];
    assert_eq!(
        values(first),
        [
            ("FATEST", &OutputValue::Text("Route".to_owned())),
            ("FATESTCD", &OutputValue::Text("SEV".to_owned())),
            ("$fatest_lib_names", first.values()[2].value()),
            ("$fatest_lib_roles", first.values()[3].value()),
        ]
    );
    assert_eq!(
        list(first, "$fatest_lib_names"),
        ["XXROUTE".to_string(), "YYROUTE".to_string()]
    );
    assert_eq!(
        list(first, "$fatest_lib_roles"),
        [
            "Synonym Qualifier".to_string(),
            "Synonym Qualifier".to_string()
        ]
    );
    let second = &findings[1];
    assert_eq!(
        values(second),
        [
            ("FATEST", &OutputValue::Text("Severity".to_owned())),
            ("FATESTCD", &OutputValue::Text("ROUTE".to_owned())),
            ("$fatest_lib_names", second.values()[2].value()),
            ("$fatest_lib_roles", second.values()[3].value()),
        ]
    );
    assert_eq!(list(second, "$fatest_lib_names"), ["ADSEV".to_string()]);
    assert_eq!(
        list(second, "$fatest_lib_roles"),
        ["Synonym Qualifier".to_string()]
    );
}

#[test]
fn label_rule_resolves_each_rows_list() {
    // The `Route` label resolves to both `XXROUTE` and `YYROUTE`
    // — the repeated label across two IG domains merges into one
    // name list, and its `Synonym Qualifier` roles fire the `any`
    // group. Only the substring misses flag.
    let yaml = label_rule("role");
    let report = select(
        evaluate(&yaml, "FA", fa_fixture(), &references()),
        "domain.xpt",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 2);
    assert_eq!(findings[0].origin().global_row, 1);
    assert_eq!(
        values(&findings[0]),
        [
            ("FATEST", &OutputValue::Text("Route".to_owned())),
            ("FATESTCD", &OutputValue::Text("SEV".to_owned())),
        ]
    );
    assert_eq!(findings[1].origin().global_row, 3);
    assert_eq!(
        values(&findings[1]),
        [
            ("FATEST", &OutputValue::Text("Severity".to_owned())),
            ("FATESTCD", &OutputValue::Text("ROUTE".to_owned())),
        ]
    );

    // The single-dataset API reports the same findings.
    let batches = fa_fixture();
    let report = evaluate_yaml_with_references(
        &yaml,
        "fa.xpt",
        &batches,
        "FA",
        "FINDINGS",
        &references(),
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, [1, 3]);
}

#[test]
fn label_rule_attribute_name_defaults_to_role() {
    // The `$roles` read without `attribute_name` resolves `role`
    // by default — the same findings as the explicit spelling.
    let report = select(
        evaluate(&label_rule(""), "FA", fa_fixture(), &references()),
        "domain.xpt",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, [1, 3]);
}

#[test]
fn label_rule_reference_and_definition_errors() {
    // A missing Library reports `missing_library` at the first
    // label operation's path before any table read.
    let report = evaluate_never(&label_rule("role"), "FA", &ReferenceData::new());
    let report = &report.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "missing_library");
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Operations[0]")
    );

    // An out-of-scope domain never reaches the loader.
    let report = evaluate_never(&label_rule("role"), "ZZ", &references());
    assert_eq!(
        select(report, "domain.xpt").outcome(),
        Some(CheckOutcome::Skip)
    );

    let yaml = label_rule("role").replacen("name: FATESTCD\n", "name: $FATESTCD\n", 1);
    let report = evaluate_never(&yaml, "FA", &references());
    assert_eq!(report.status(), ExecutionStatus::Error);
    let diagnostic = report.diagnostic().unwrap();
    assert_eq!(diagnostic.code, "invalid_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Check.all[1].name"));

    // A `name` that is not a dataset variable is a definition
    // error.
    let yaml = label_rule("role").replacen(
        "Operations:\n  - name: FATEST\n",
        "Operations:\n  - name: $FATEST\n",
        1,
    );
    let report = evaluate_never(&yaml, "FA", &references());
    assert_eq!(report.diagnostic().unwrap().code, "invalid_definition");
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Operations[0].name")
    );

    // An unsupported `attribute_name` is a definition error.
    let yaml = label_rule("weight");
    let report = evaluate_never(&yaml, "FA", &references());
    assert_eq!(report.diagnostic().unwrap().code, "invalid_definition");

    // An extra operand key has no typed input.
    let yaml = label_rule("role").replacen(
        "    attribute_name: name\n",
        "    attribute_name: name\n    version: X\n",
        1,
    );
    let report = evaluate_never(&yaml, "FA", &references());
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(report.diagnostic().unwrap().code, "invalid_definition");
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Operations[1].version")
    );

    // A missing label column is an absent scan input: the operation
    // is indeterminate and the rows skip.
    let schema = schema(&[("FATESTCD", DataType::Utf8, false)]);
    let batches = vec![batch(schema, vec![("FATESTCD", utf8(&[Some("ROUTE")]))])];
    let report = select(
        evaluate(&label_rule("role"), "FA", batches, &references()),
        "domain.xpt",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));

    // A typed empty input still runs schema validation and
    // reports no findings.
    let report = select(
        evaluate(
            &label_rule("role"),
            "FA",
            fa_batches(&[], &[]),
            &references(),
        ),
        "domain.xpt",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert!(report.record_findings().is_empty());
}
