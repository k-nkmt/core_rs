//! `is_not_latest_available_external_dictionary_version` — the
//! MedDRA coding version in force at study start — acceptance tests:
//! direct plans over literal and column version operands, the
//! inferred `TSPARMCD` applicability guard, and the
//! CORE-900001-shaped `Sensitivity: Dataset` `Match Datasets` rule
//! in YAML and code-built forms.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{
    BasicMatch, Budget, CheckOutcome, Column, DatasetEntry, DefineMetadata, EvaluationError,
    ExecutionStatus, ExternalDictionaryType, JoinType, MeddraVersionOperand, OutputValue, Plan,
    ReferenceData, Rule, RuleOperation, Scope, Sensitivity, SubmissionReport,
    evaluate_rule_on_submission_with_references,
};

/// Define-XML declaring MedDRA `28.1` through an `ExternalCodeList`.
const XML_MEDDRA: &str = r#"<?xml version="1.0"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S"><MetaDataVersion OID="M" def:DefineVersion="2.1.0">
    <ItemGroupDef OID="IG.AE" Name="AE"/>
    <ItemGroupDef OID="IG.TS" Name="TS"/>
    <CodeList OID="C"><ExternalCodeList Dictionary="MedDRA" Version="28.1"/></CodeList>
  </MetaDataVersion></Study>
</ODM>"#;

/// The same document with no dictionary declaration at all.
const XML_NO_MEDDRA: &str = r#"<?xml version="1.0"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S"><MetaDataVersion OID="M" def:DefineVersion="2.1.0">
    <ItemGroupDef OID="IG.AE" Name="AE"/>
    <ItemGroupDef OID="IG.TS" Name="TS"/>
    <CodeList OID="C"/>
  </MetaDataVersion></Study>
</ODM>"#;

/// The CORE-900001 check: `TSPARMCD` pinned to `SSTDTC` guards the
/// `TSVAL` start-date leaf bound to `$define_meddra_version`.
const CHECK: &str = "  all:\n    - name: TSPARMCD\n      operator: equal_to\n      value: SSTDTC\n      value_is_literal: true\n    - name: TSVAL\n      operator: is_not_latest_available_external_dictionary_version\n      external_dictionary_type: meddra\n      version: $define_meddra_version\n";

const OPERATIONS: &str = "  - id: $define_meddra_version\n    operator: get_define_external_dictionary_version\n    external_dictionary_type: meddra\n";

const OUTPUTS: &str = "  Output Variables:\n    - STUDYID\n    - TSPARMCD\n    - TSVAL\n    - $define_meddra_version\n";

/// The minimal CORE-900001 shape: `Record Data` under
/// `Sensitivity: Dataset`, matched against `TS` on `STUDYID`.
fn rule_yaml(outputs: &str, domains: &str) -> String {
    format!(
        "Core:\n  Id: MEDVER\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Dataset\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: {domains}\n\
         Outcome:\n  Message: stale meddra\n{outputs}\
         Check:\n{CHECK}\
         Match Datasets:\n  - Name: TS\n    Keys:\n      - STUDYID\n\
         Operations:\n{OPERATIONS}"
    )
}

fn define(xml: &str) -> DefineMetadata {
    DefineMetadata::from_xml(xml, None, None, &Budget::default())
        .expect("the fixture define parses")
}

fn references(xml: &str) -> ReferenceData {
    ReferenceData::new().with_define(Arc::new(define(xml)))
}

fn ae_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("ae.xpt")
        .with_name("AE")
        .with_domain("AE")
}

fn ts_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("ts.xpt")
        .with_name("TS")
        .with_domain("TS")
}

fn ae_table(study_ids: &[&str]) -> Vec<RecordBatch> {
    table(
        schema(&[
            ("STUDYID", DataType::Utf8, true),
            ("AETERM", DataType::Utf8, true),
        ]),
        vec![
            (
                "STUDYID",
                utf8(&study_ids.iter().map(|id| Some(*id)).collect::<Vec<_>>()),
            ),
            (
                "AETERM",
                utf8(&study_ids.iter().map(|_| Some("TERM")).collect::<Vec<_>>()),
            ),
        ],
    )
}

fn ts_table(rows: &[(&str, &str, Option<&str>)]) -> Vec<RecordBatch> {
    table(
        schema(&[
            ("STUDYID", DataType::Utf8, true),
            ("TSPARMCD", DataType::Utf8, true),
            ("TSVAL", DataType::Utf8, true),
        ]),
        vec![
            (
                "STUDYID",
                utf8(&rows.iter().map(|row| Some(row.0)).collect::<Vec<_>>()),
            ),
            (
                "TSPARMCD",
                utf8(&rows.iter().map(|row| Some(row.1)).collect::<Vec<_>>()),
            ),
            (
                "TSVAL",
                utf8(&rows.iter().map(|row| row.2).collect::<Vec<_>>()),
            ),
        ],
    )
}

fn submission(
    yaml: &str,
    tables: &HashMap<String, Vec<RecordBatch>>,
    calls: &RefCell<Vec<String>>,
    references: &ReferenceData,
) -> SubmissionReport {
    let inventory = [ae_entry(), ts_entry()];
    evaluate_rule_on_submission_with_references(
        yaml,
        &inventory,
        references,
        &Budget::default(),
        |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, String>(tables.get(id).cloned())
        },
    )
    .unwrap()
}

fn ae_report(
    yaml: &str,
    tables: &HashMap<String, Vec<RecordBatch>>,
    calls: &RefCell<Vec<String>>,
    references: &ReferenceData,
) -> TestReport {
    TestReport::Selected(select(
        submission(yaml, tables, calls, references),
        "ae.xpt",
    ))
}

fn literal_plan(version: &str) -> Plan {
    Plan::is_not_latest_available_external_dictionary_version(
        "TSVAL",
        MeddraVersionOperand::Literal(version.to_string()),
    )
    .unwrap()
}

fn tsval_table(values: &[Option<&str>]) -> Vec<RecordBatch> {
    table(
        schema(&[("TSVAL", DataType::Utf8, true)]),
        vec![("TSVAL", utf8(values))],
    )
}

// ---------------------------------------------------------------------------
// Direct plans
// ---------------------------------------------------------------------------

/// MedDRA 28.1 released 2025-09-01 and stayed latest until 29.0 on
/// 2026-03-01: a start inside that window passes, on the release
/// boundary passes, before it fails against 28.1 and after it fails
/// against 29.0.
#[test]
fn literal_version_matches_the_release_in_force_at_start() {
    let plan = literal_plan("28.1");
    let batches = tsval_table(&[
        Some("2025-10-01"),
        Some("2025-09-01"),
        Some("2025-08-31"),
        Some("2026-04-01"),
    ]);
    let outcome = plan
        .collect(Some(&batches), &Budget::default())
        .expect("the leaf evaluates");
    assert_eq!(tags(&outcome), ["pass", "pass", "fail", "fail"]);

    let older = literal_plan("28.0");
    let outcome = older
        .collect(Some(&batches), &Budget::default())
        .expect("the leaf evaluates");
    assert_eq!(tags(&outcome), ["fail", "fail", "pass", "fail"]);
}

/// A null start and a start before the first adopted release
/// (23.1, 2020-09-01) match no release, so the leaf fails.
#[test]
fn null_and_pre_release_starts_fail() {
    let plan = literal_plan("23.1");
    let batches = tsval_table(&[None, Some("2020-08-31"), Some("2020-10-01")]);
    let outcome = plan
        .collect(Some(&batches), &Budget::default())
        .expect("the leaf evaluates");
    assert_eq!(tags(&outcome), ["fail", "fail", "pass"]);
}

/// The strict ISO contract rejects a malformed start date instead of
/// silently passing it.
#[test]
fn malformed_start_date_is_a_type_error() {
    let plan = literal_plan("28.1");
    let batches = tsval_table(&[Some("not-a-date")]);
    let error = plan
        .collect(Some(&batches), &Budget::default())
        .err()
        .expect("a malformed date is rejected");
    assert!(matches!(error, EvaluationError::IncompatibleTypes { .. }));
}

/// A non-text start column is rejected the same way other typed
/// leaves are.
#[test]
fn non_text_start_column_is_a_type_error() {
    let plan = literal_plan("28.1");
    let batches = table(
        schema(&[("TSVAL", DataType::Int64, true)]),
        vec![("TSVAL", int64(&[Some(20251001)]))],
    );
    let error = plan
        .collect(Some(&batches), &Budget::default())
        .err()
        .expect("an Int64 start column is rejected");
    assert!(matches!(error, EvaluationError::IncompatibleTypes { .. }));
}

/// The declared MedDRA version can also come from a column: each row
/// compares its own version against the release in force at its
/// start; a null version cell is a missing-reference error.
#[test]
fn column_version_operand_compares_per_row() {
    let plan = Plan::is_not_latest_available_external_dictionary_version(
        "TSVAL",
        MeddraVersionOperand::Column("AEVER".to_string()),
    )
    .unwrap();
    let batches = table(
        schema(&[
            ("TSVAL", DataType::Utf8, true),
            ("AEVER", DataType::Utf8, true),
        ]),
        vec![
            ("TSVAL", utf8(&[Some("2025-10-01"), Some("2025-10-01")])),
            ("AEVER", utf8(&[Some("28.1"), Some("28.0")])),
        ],
    );
    let outcome = plan
        .collect(Some(&batches), &Budget::default())
        .expect("the leaf evaluates");
    assert_eq!(tags(&outcome), ["pass", "fail"]);

    let null_version = table(
        schema(&[
            ("TSVAL", DataType::Utf8, true),
            ("AEVER", DataType::Utf8, true),
        ]),
        vec![
            ("TSVAL", utf8(&[Some("2025-10-01")])),
            ("AEVER", utf8(&[None])),
        ],
    );
    let error = plan
        .collect(Some(&null_version), &Budget::default())
        .err()
        .expect("a null declared version is rejected");
    assert!(matches!(error, EvaluationError::MissingReference { .. }));
}

/// Constructor and direct-collect validation: a blank literal and a
/// malformed operation id are rejected up front, and an unbound
/// symbolic operand cannot evaluate outside a rule.
#[test]
fn invalid_operands_are_rejected() {
    assert!(matches!(
        Plan::is_not_latest_available_external_dictionary_version(
            "TSVAL",
            MeddraVersionOperand::Literal(" ".to_string()),
        ),
        Err(EvaluationError::InvalidDefinition { .. })
    ));
    assert!(matches!(
        Plan::is_not_latest_available_external_dictionary_version(
            "TSVAL",
            MeddraVersionOperand::Operation("version".to_string()),
        ),
        Err(EvaluationError::InvalidDefinition { .. })
    ));

    let symbolic = Plan::is_not_latest_available_external_dictionary_version(
        "TSVAL",
        MeddraVersionOperand::Operation("$version".to_string()),
    )
    .unwrap();
    let batches = tsval_table(&[Some("2025-10-01")]);
    let error = symbolic
        .collect(Some(&batches), &Budget::default())
        .err()
        .expect("a symbolic operand binds only within a rule");
    assert!(matches!(error, EvaluationError::InvalidDefinition { .. }));
}

// ---------------------------------------------------------------------------
// The matched CORE-900001 shape
// ---------------------------------------------------------------------------

/// Two AE rows share one `SSTDTC` TS row whose start (2026-04-01)
/// postdates the declared 28.1 — the latest release then is 29.0, so
/// the leaf fails both pairs into exactly one `Dataset` finding:
/// distinct left origins in `failing_rows`, the full pair list in
/// `matched_rows`, deduplicated right-side contributions, and the
/// declared version as a scalar output.
#[test]
fn matched_dataset_finding_pairs_and_deduplicates() {
    let yaml = rule_yaml(OUTPUTS, "[AE]");
    let mut tables = HashMap::new();
    tables.insert("ae.xpt".to_string(), ae_table(&["01", "01"]));
    tables.insert(
        "ts.xpt".to_string(),
        ts_table(&[("01", "SSTDTC", Some("2026-04-01"))]),
    );
    let calls = RefCell::new(Vec::new());
    let report = ae_report(&yaml, &tables, &calls, &references(XML_MEDDRA));

    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(report.matched_dataset_id(), Some("ts.xpt"));
    let finding = report
        .dataset_finding()
        .expect("a matched Dataset finding is emitted");

    assert_eq!(finding.failing_rows().len(), 2);
    assert_eq!(finding.failing_rows()[0].global_row, 0);
    assert_eq!(finding.failing_rows()[1].global_row, 1);

    assert_eq!(finding.matched_rows().len(), 2);
    for (index, pair) in finding.matched_rows().iter().enumerate() {
        assert_eq!(pair.left().global_row, index);
        assert_eq!(pair.right().map(|row| row.global_row), Some(0));
    }

    // Each right output reads its unique origins once: one TS row
    // contributes one cell even though two pairs named it.
    let values: Vec<(&str, &str, Option<&str>)> = finding
        .values()
        .iter()
        .map(|value| (value.name(), value.value(), value.source_dataset_id()))
        .collect();
    assert_eq!(
        values,
        [
            ("STUDYID", "01", Some("ae.xpt")),
            ("TSPARMCD", "SSTDTC", Some("ts.xpt")),
            ("TSVAL", "2026-04-01", Some("ts.xpt")),
        ]
    );

    let scalars: Vec<(&str, &OutputValue)> = finding
        .scalar_values()
        .iter()
        .map(|scalar| (scalar.name(), scalar.value()))
        .collect();
    assert_eq!(
        scalars,
        [(
            "$define_meddra_version",
            &OutputValue::Text("28.1".to_string())
        )]
    );
}

/// The inferred `TSPARMCD = SSTDTC` guard scopes `TSVAL` parsing:
/// a joined TS row for another parameter carries an unparseable
/// value that must not become a definition error or a finding.
#[test]
fn guard_ignores_unrelated_ts_parameter_rows() {
    let yaml = rule_yaml(OUTPUTS, "[AE]");
    let mut tables = HashMap::new();
    tables.insert("ae.xpt".to_string(), ae_table(&["01", "02"]));
    tables.insert(
        "ts.xpt".to_string(),
        ts_table(&[
            ("01", "SSTDTC", Some("2025-10-01")),
            ("02", "RFSTDTC", Some("not-a-date")),
        ]),
    );
    let calls = RefCell::new(Vec::new());
    let report = ae_report(&yaml, &tables, &calls, &references(XML_MEDDRA));

    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.dataset_finding().is_none());
}

/// The same garbage in an applicable (`SSTDTC`) row is a real error —
/// the guard narrows, it does not silence, the strict date contract.
#[test]
fn applicable_malformed_ts_date_is_an_error() {
    let yaml = rule_yaml(OUTPUTS, "[AE]");
    let mut tables = HashMap::new();
    tables.insert("ae.xpt".to_string(), ae_table(&["01"]));
    tables.insert(
        "ts.xpt".to_string(),
        ts_table(&[("01", "SSTDTC", Some("not-a-date"))]),
    );
    let calls = RefCell::new(Vec::new());
    let report = ae_report(&yaml, &tables, &calls, &references(XML_MEDDRA));

    // The strict ISO contract is undecidable for the row, not a
    // definition fault — the report is `Incomplete` like other
    // per-cell type errors.
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert!(report.dataset_finding().is_none());
}

/// A matching, current MedDRA version produces no finding at all.
#[test]
fn current_version_reports_no_finding() {
    let yaml = rule_yaml(OUTPUTS, "[AE]");
    let mut tables = HashMap::new();
    tables.insert("ae.xpt".to_string(), ae_table(&["01"]));
    tables.insert(
        "ts.xpt".to_string(),
        ts_table(&[("01", "SSTDTC", Some("2025-10-01"))]),
    );
    let calls = RefCell::new(Vec::new());
    let report = ae_report(&yaml, &tables, &calls, &references(XML_MEDDRA));

    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.dataset_finding().is_none());
}

// ---------------------------------------------------------------------------
// Pre-loader diagnostics
// ---------------------------------------------------------------------------

/// A define without a MedDRA `ExternalCodeList` declaration reports
/// `missing_reference` before any table is fetched.
#[test]
fn missing_meddra_declaration_is_incomplete_before_loading() {
    let yaml = rule_yaml(OUTPUTS, "[AE]");
    let tables = HashMap::new();
    let calls = RefCell::new(Vec::new());
    let report = ae_report(&yaml, &tables, &calls, &references(XML_NO_MEDDRA));

    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert!(
        report
            .diagnostic()
            .is_some_and(|diagnostic| diagnostic.code == "missing_reference")
    );
    assert!(calls.borrow().is_empty());
}

/// An out-of-scope target is skipped without touching the loader —
/// the match source is never requested either.
#[test]
fn out_of_scope_target_skips_before_loading() {
    let yaml = rule_yaml(OUTPUTS, "[XX]");
    let tables = HashMap::new();
    let calls = RefCell::new(Vec::new());
    let report = ae_report(&yaml, &tables, &calls, &references(XML_MEDDRA));

    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert!(calls.borrow().is_empty());
}

// ---------------------------------------------------------------------------
// Code-built parity
// ---------------------------------------------------------------------------

/// The code-built equivalent of the YAML rule — the same check,
/// guard inference, join, outputs, and define operation.
fn built_rule() -> Rule {
    Rule::record_data(
        Plan::all([
            Plan::equal_to(
                Column::Name("TSPARMCD".to_string()),
                scalar_utf8(Some("SSTDTC")),
            ),
            Plan::is_not_latest_available_external_dictionary_version(
                "TSVAL",
                MeddraVersionOperand::Operation("$define_meddra_version".to_string()),
            )
            .unwrap(),
        ]),
        "stale meddra",
        Sensitivity::Dataset,
    )
    .with_id("MEDVER")
    .with_basic_match(BasicMatch::new(
        "TS",
        vec![("STUDYID".to_string(), "STUDYID".to_string())],
        JoinType::Inner,
    ))
    .with_operations(vec![RuleOperation::get_define_external_dictionary_version(
        "$define_meddra_version",
        ExternalDictionaryType::Meddra,
    )])
    .with_output_variables(vec![
        "STUDYID".to_string(),
        "TSPARMCD".to_string(),
        "TSVAL".to_string(),
        "$define_meddra_version".to_string(),
    ])
    .with_scope(
        Scope::default()
            .with_classes_include(vec!["ALL".to_string()])
            .with_domains_include(vec!["AE".to_string()]),
    )
}

/// The built rule produces the same report as the YAML definition:
/// status, outcome, and the finding's pairs, rows, outputs, and
/// scalar version.
#[test]
fn code_built_rule_matches_yaml() {
    let mut tables = HashMap::new();
    tables.insert("ae.xpt".to_string(), ae_table(&["01", "01"]));
    tables.insert(
        "ts.xpt".to_string(),
        ts_table(&[("01", "SSTDTC", Some("2026-04-01"))]),
    );
    let inventory = [ae_entry(), ts_entry()];
    let references = references(XML_MEDDRA);
    let calls = RefCell::new(Vec::new());
    let loader = |id: &str| {
        calls.borrow_mut().push(id.to_string());
        Ok::<_, String>(tables.get(id).cloned())
    };

    let yaml_report = select(
        evaluate_rule_on_submission_with_references(
            &rule_yaml(OUTPUTS, "[AE]"),
            &inventory,
            &references,
            &Budget::default(),
            loader,
        )
        .unwrap(),
        "ae.xpt",
    );
    let built = select(
        built_rule()
            .evaluate_on_submission_with_references(
                &inventory,
                &references,
                &Budget::default(),
                loader,
            )
            .unwrap(),
        "ae.xpt",
    );

    assert_eq!(built.status(), yaml_report.status());
    assert_eq!(built.outcome(), yaml_report.outcome());
    let built_finding = built.dataset_finding().expect("built finding");
    let yaml_finding = yaml_report.dataset_finding().expect("yaml finding");
    assert_eq!(built_finding.failing_rows(), yaml_finding.failing_rows());
    assert_eq!(built_finding.matched_rows().len(), 2);
    for (built_pair, yaml_pair) in built_finding
        .matched_rows()
        .iter()
        .zip(yaml_finding.matched_rows())
    {
        assert_eq!(built_pair.left(), yaml_pair.left());
        assert_eq!(built_pair.right(), yaml_pair.right());
    }
    let built_values: Vec<(&str, &str)> = built_finding
        .values()
        .iter()
        .map(|value| (value.name(), value.value()))
        .collect();
    let yaml_values: Vec<(&str, &str)> = yaml_finding
        .values()
        .iter()
        .map(|value| (value.name(), value.value()))
        .collect();
    assert_eq!(built_values, yaml_values);
    assert_eq!(
        built_finding.scalar_values()[0].value(),
        yaml_finding.scalar_values()[0].value()
    );
}

// ---------------------------------------------------------------------------
// YAML `version` operand forms
// ---------------------------------------------------------------------------

/// A minimal `Sensitivity: Record` rule for version-operand tests.
fn record_yaml(check: &str, outputs: &str) -> String {
    format!(
        "Core:\n  Id: MEDVER\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         Outcome:\n  Message: stale meddra\n{outputs}\
         Check:\n{check}"
    )
}

fn record_report(yaml: &str, batches: &[RecordBatch]) -> core_rs::SubmissionReport {
    evaluate_rule_on_submission_with_references(
        yaml,
        &[DatasetEntry::new("ts.xpt")],
        &ReferenceData::new(),
        &Budget::default(),
        |_| Ok::<_, std::convert::Infallible>(Some(batches.to_vec())),
    )
    .unwrap()
}

const COLUMN_VERSION_CHECK: &str = "  all:\n    - name: TSVAL\n      operator: is_not_latest_available_external_dictionary_version\n      external_dictionary_type: meddra\n      version: TSVCDVER\n";

/// In YAML a non-literal, non-`$id` `version` decodes as a column
/// operand: each row compares its own declared version against the
/// release in force at its start.
#[test]
fn yaml_version_column_evaluates_per_row() {
    let yaml = record_yaml(
        COLUMN_VERSION_CHECK,
        "  Output Variables:\n    - TSVAL\n    - TSVCDVER\n",
    );
    let batches = table(
        schema(&[
            ("TSVAL", DataType::Utf8, true),
            ("TSVCDVER", DataType::Utf8, true),
        ]),
        vec![
            ("TSVAL", utf8(&[Some("2025-10-01"), Some("2025-10-01")])),
            ("TSVCDVER", utf8(&[Some("28.1"), Some("28.0")])),
        ],
    );
    let report = record_report(&yaml, &batches);
    let report = &report.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].origin().global_row, 1);
    assert_eq!(
        findings[0].values()[1].value(),
        &OutputValue::Text("28.0".to_string())
    );
}

/// `value_is_literal: true` pins `version` as text — even a quoted
/// version-shaped scalar or a `$`-prefixed string — so neither is a
/// column reference nor an operation id.
#[test]
fn yaml_version_literal_flag_takes_precedence() {
    let yaml = record_yaml(
        "  all:\n    - name: TSVAL\n      operator: is_not_latest_available_external_dictionary_version\n      external_dictionary_type: meddra\n      version: '29.0'\n      value_is_literal: true\n",
        "",
    );
    // 29.0 is the release in force at 2026-04-01 — the row passes.
    let report = record_report(&yaml, &tsval_table(&[Some("2026-04-01")]));
    let report = &report.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));

    // A `$`-prefixed literal is not treated as an operation id: an
    // undeclared id would be a definition error, while a literal
    // evaluates (and fails, naming no real version).
    let literal_dollar = record_yaml(
        "  all:\n    - name: TSVAL\n      operator: is_not_latest_available_external_dictionary_version\n      external_dictionary_type: meddra\n      version: $undeclared\n      value_is_literal: true\n",
        "",
    );
    let report = record_report(&literal_dollar, &tsval_table(&[Some("2025-10-01")]));
    let report = &report.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.record_findings().len(), 1);
}

/// An unmarked non-column `version` — a quoted version string with no
/// `value_is_literal` — and an unknown `$id` are definition errors.
#[test]
fn yaml_version_bad_operands_are_definition_errors() {
    for version in ["'29.0'", "$undeclared"] {
        let yaml = record_yaml(
            &format!(
                "  all:\n    - name: TSVAL\n      operator: is_not_latest_available_external_dictionary_version\n      external_dictionary_type: meddra\n      version: {version}\n"
            ),
            "",
        );
        // A definition reject surfaces on the batch report — the
        // entry never gets a per-dataset report.
        let report = record_report(&yaml, &tsval_table(&[Some("2025-10-01")]));
        assert_eq!(report.status(), ExecutionStatus::Error, "version {version}");
    }
}

/// A missing version column is an ordinary absent-column read: the
/// rows skip rather than failing preflight.
#[test]
fn yaml_missing_version_column_rows_skip() {
    let yaml = record_yaml(COLUMN_VERSION_CHECK, "");
    let report = record_report(&yaml, &tsval_table(&[Some("2025-10-01")]));
    let report = &report.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
}
