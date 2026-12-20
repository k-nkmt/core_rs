use crate::common::*;
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, DatasetEntry, ExecutionStatus, ExternalDictionary,
    ExternalDictionaryType, LookupOptions, Plan, ReferenceData, Rule, Sensitivity,
    evaluate_rule_on_submission_with_references,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const UNII_CONTENTS: &str = concat!(
    "UNII\tDisplay Name\tRN\n",
    "0001H6R5H1\tCEROUS SALICYLATE\t526-17-0\n",
    "0002\tALPHA, BETA;  GAMMA\t\n",
    "0003\tLEADING   AND TRAILING  \t\n",
);

fn unii() -> Arc<ExternalDictionary> {
    Arc::new(
        ExternalDictionary::from_files(
            ExternalDictionaryType::Unii,
            [("UNII_Records_10Apr2026.txt".to_string(), UNII_CONTENTS)],
            None,
            &Budget::default(),
        )
        .expect("the UNII fixture loads"),
    )
}

fn references() -> ReferenceData {
    ReferenceData::new()
        .with_external_dictionary(unii())
        .expect("one UNII dictionary")
}

fn yaml(check: &str) -> String {
    format!(
        "Core:\n  Id: EXT01\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         Outcome:\n  Message: dictionary miss\n\
         Check:\n{check}"
    )
}

fn batches(values: &[Option<&str>]) -> Vec<arrow_array::RecordBatch> {
    table(
        schema(&[("USUBJID", DataType::Utf8, true)]),
        vec![("USUBJID", utf8(values))],
    )
}

fn report(
    yaml: &str,
    batches: &[arrow_array::RecordBatch],
    references: &ReferenceData,
    loaded: &AtomicBool,
) -> core_rs::SubmissionReport {
    evaluate_rule_on_submission_with_references(
        yaml,
        &[DatasetEntry::new("ds.xpt")],
        references,
        &Budget::default(),
        |id| {
            loaded.store(true, Ordering::SeqCst);
            assert_eq!(id, "ds.xpt");
            Ok::<_, std::convert::Infallible>(Some(batches.to_vec()))
        },
    )
    .unwrap()
}

#[test]
fn unii_code_lookup_across_batches() {
    let batches = batches(&[Some("0002"), Some("MISSING"), None, Some("0001H6R5H1")]);
    let loaded = AtomicBool::new(false);
    let report = report(
        &yaml("  all:\n    - name: USUBJID\n      operator: is_not_valid_unii_code_reference\n"),
        &batches,
        &references(),
        &loaded,
    );
    assert!(loaded.load(Ordering::SeqCst));
    let report = &report.reports()[0];
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    // `is_not_valid_*` fails rows whose value does NOT match: rows
    // 1 and 3 carry a miss and a null.
    assert_eq!(rows, [1, 2]);
}

#[test]
fn unii_term_lookup_splits_candidates() {
    let batches = batches(&[Some("ALPHA"), Some("beta"), Some("OTHER")]);
    let loaded = AtomicBool::new(false);
    let report = report(
        &yaml("  all:\n    - name: USUBJID\n      operator: is_not_valid_unii_term_reference\n"),
        &batches,
        &references(),
        &loaded,
    );
    let report = &report.reports()[0];
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    // "beta" misses the case-sensitive "BETA" term while "ALPHA"
    // matches; "OTHER" fails outright.
    assert_eq!(rows, [1, 2]);
}

#[test]
fn dictionary_lookup_on_zero_rows_never_loads_or_fails() {
    let batches = table(
        schema(&[("USUBJID", DataType::Utf8, true)]),
        vec![("USUBJID", utf8(&[]))],
    );
    let loaded = AtomicBool::new(false);
    let report = report(
        &yaml("  all:\n    - name: USUBJID\n      operator: is_not_valid_unii_code_reference\n"),
        &batches,
        &references(),
        &loaded,
    );
    assert_eq!(report.reports()[0].outcome(), Some(CheckOutcome::Skip));
}

#[test]
fn missing_reference_is_incomplete_before_the_loader() {
    let loaded = AtomicBool::new(false);
    let report = report(
        &yaml("  all:\n    - name: USUBJID\n      operator: is_not_valid_unii_code_reference\n"),
        &batches(&[Some("0002")]),
        &ReferenceData::new(),
        &loaded,
    );
    let report = &report.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "missing_reference");
    assert!(!loaded.load(Ordering::SeqCst));
}

#[test]
fn missing_meddra_filter_file_is_missing_reference_before_load() {
    // A MedDRA dictionary whose `hlgt.asc` is absent: a term lookup
    // filtering on HLGT needs the missing file — reported before the
    // target table is ever read.
    let meddra = Arc::new(
        ExternalDictionary::from_files(
            ExternalDictionaryType::Meddra,
            [
                (
                    "meddra_release.asc".to_string(),
                    "29.0$ENG$Test\n".to_string(),
                ),
                (
                    "llt.asc".to_string(),
                    "10000001$LLT TERM$20000001$$$$$$$N$$\n".to_string(),
                ),
                (
                    "pt.asc".to_string(),
                    "20000001$PT ONLY TERM$$30000001$$$$$$$$\n".to_string(),
                ),
                (
                    "hlt.asc".to_string(),
                    "30000001$OVERLAPPING TERM$$$$$$$$$\n".to_string(),
                ),
            ],
            None,
            &Budget::default(),
        )
        .expect("the MedDRA fixture loads without hlgt/soc"),
    );
    let references = ReferenceData::new()
        .with_external_dictionary(meddra)
        .unwrap();
    let loaded = AtomicBool::new(false);
    let report = report(
        &yaml(
            "  all:\n    - name: USUBJID\n      operator: is_not_valid_meddra_term_reference\n      filter_attribute: term_type\n      filter_value: HLGT\n",
        ),
        &batches(&[Some("LLT TERM")]),
        &references,
        &loaded,
    );
    let report = &report.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "missing_reference");
    assert!(!loaded.load(Ordering::SeqCst));
}

#[test]
fn wrong_column_type_fails_before_the_scan() {
    let batches = table(
        schema(&[("USUBJID", DataType::Int64, true)]),
        vec![("USUBJID", int64(&[Some(1), Some(2)]))],
    );
    let loaded = AtomicBool::new(false);
    let report = report(
        &yaml("  all:\n    - name: USUBJID\n      operator: is_not_valid_unii_code_reference\n"),
        &batches,
        &references(),
        &loaded,
    );
    assert_eq!(report.reports()[0].status(), ExecutionStatus::Incomplete);
}

#[test]
fn scope_excluded_entry_needs_no_references_or_loader() {
    let yaml =
        yaml("  all:\n    - name: USUBJID\n      operator: is_not_valid_unii_code_reference\n")
            .replace(
                "Domains:\n    Include: [ALL]",
                "Domains:\n    Include: [XX]",
            );
    // Domain metadata on the entry excludes it from scope.
    let loaded = AtomicBool::new(false);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("ds.xpt").with_domain("AE")],
        &ReferenceData::new(),
        &Budget::default(),
        |_| {
            loaded.store(true, Ordering::SeqCst);
            Ok::<_, std::convert::Infallible>(Some(batches(&[Some("X")])))
        },
    )
    .unwrap();
    let report = &report.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert!(!loaded.load(Ordering::SeqCst));
}

#[test]
fn code_built_lookup_matches_yaml_report() {
    let batches = batches(&[Some("0002"), Some("MISSING"), None]);
    let yaml_report = report(
        &yaml("  all:\n    - name: USUBJID\n      operator: is_not_valid_unii_code_reference\n"),
        &batches,
        &references(),
        &AtomicBool::new(false),
    );
    let check = Plan::all([Plan::external_dictionary(
        "USUBJID",
        "is_not_valid_unii_code_reference",
        LookupOptions::default(),
    )
    .unwrap()]);
    let rule = Rule::record_data(check, "dictionary miss", Sensitivity::Record);
    let built_report = rule
        .evaluate_on_submission_with_references(
            &[DatasetEntry::new("ds.xpt")],
            &references(),
            &Budget::default(),
            |id| {
                assert_eq!(id, "ds.xpt");
                Ok::<_, std::convert::Infallible>(Some(batches.clone()))
            },
        )
        .unwrap();
    let built_report = &built_report.reports()[0];
    let yaml_report = &yaml_report.reports()[0];
    assert_eq!(built_report.outcome(), yaml_report.outcome());
    assert_eq!(
        built_report
            .record_findings()
            .iter()
            .map(|f| f.origin().global_row)
            .collect::<Vec<_>>(),
        yaml_report
            .record_findings()
            .iter()
            .map(|f| f.origin().global_row)
            .collect::<Vec<_>>()
    );
}

#[test]
fn collect_with_references_runs_the_direct_path() {
    let batches = batches(&[Some("0002"), Some("MISSING")]);
    let plan = Plan::external_dictionary(
        "USUBJID",
        "is_not_valid_unii_code_reference",
        LookupOptions::default(),
    )
    .unwrap();
    let outcome = plan
        .collect_with_references(Some(&batches), &references(), &Budget::default())
        .unwrap();
    assert_eq!(tags(&outcome), ["pass", "fail"]);
    // Without references the direct path reports the missing input.
    let error = plan
        .collect_with_references(Some(&batches), &ReferenceData::new(), &Budget::default())
        .err()
        .expect("the missing dictionary fails");
    assert!(matches!(
        error,
        core_rs::EvaluationError::MissingReference { .. }
    ));
}

#[test]
fn duplicate_dictionary_family_is_a_definition_error() {
    let error = ReferenceData::new()
        .with_external_dictionary(unii())
        .unwrap()
        .with_external_dictionary(unii())
        .unwrap_err();
    assert!(matches!(
        error,
        core_rs::EvaluationError::InvalidDefinition { .. }
    ));
}

#[test]
fn loinc_version_filter_compares_dotted_integers() {
    let loinc = Arc::new(
        ExternalDictionary::from_files(
            ExternalDictionaryType::Loinc,
            [(
                "Loinc.csv".to_string(),
                "LOINC_NUM,COMPONENT,STATUS,VersionLastChanged\n\
                 \"100-1\",\"TEST A\",\"ACTIVE\",\"2.9\"\n\
                 \"100-2\",\"TEST B\",\"ACTIVE\",\"2.10\"\n",
            )],
            Some("2.80"),
            &Budget::default(),
        )
        .expect("the LOINC fixture loads"),
    );
    let references = ReferenceData::new()
        .with_external_dictionary(loinc)
        .unwrap();
    // `version` keeps rows whose VersionLastChanged is at or below
    // the bound compared as dotted integers: "2.10" is AFTER "2.9",
    // so a 2.9 bound keeps only 100-1 while 2.10 keeps both.
    let options = |bound: &str| LookupOptions {
        filter_attribute: Some("version".to_string()),
        filter_value: Some(bound.to_string()),
        ..LookupOptions::default()
    };
    let batches = batches(&[Some("100-1"), Some("100-2")]);
    let plan = |bound: &str| {
        Plan::external_dictionary("USUBJID", "is_valid_loinc_code_reference", options(bound))
            .unwrap()
    };
    // `is_valid_*` fails rows whose value MATCHES.
    let outcome = plan("2.9")
        .collect_with_references(Some(&batches), &references, &Budget::default())
        .unwrap();
    assert_eq!(tags(&outcome), ["fail", "pass"]);
    // 2.9 bound: 100-2's 2.10 exceeds it and does not match.
    let outcome = plan("2.10")
        .collect_with_references(Some(&batches), &references, &Budget::default())
        .unwrap();
    assert_eq!(tags(&outcome), ["fail", "fail"]);
}

#[test]
fn lookup_rejects_a_wrong_column_type_directly() {
    let batches = table(
        schema(&[("USUBJID", DataType::Int64, true)]),
        vec![("USUBJID", int64(&[Some(1)]))],
    );
    let plan = Plan::external_dictionary(
        "USUBJID",
        "is_not_valid_unii_code_reference",
        LookupOptions::default(),
    )
    .unwrap();
    let references = references();
    let error = plan
        .collect_with_references(Some(&batches), &references, &Budget::default())
        .err()
        .expect("the Int64 column is rejected");
    assert!(matches!(
        error,
        core_rs::EvaluationError::IncompatibleTypes { .. }
    ));
}

// ---------------------------------------------------------------------------
// Guarded absent columns (#4) and numeric record outputs (#5)
// ---------------------------------------------------------------------------

/// A small MedDRA fixture: LLT code `10000001`, term `LLT TERM`.
fn meddra() -> Arc<ExternalDictionary> {
    Arc::new(
        ExternalDictionary::from_files(
            ExternalDictionaryType::Meddra,
            [
                (
                    "meddra_release.asc".to_string(),
                    "29.0$ENG$Test\n".to_string(),
                ),
                (
                    "llt.asc".to_string(),
                    "10000001$LLT TERM$20000001$$$$$$$N$$\n".to_string(),
                ),
                (
                    "pt.asc".to_string(),
                    "20000001$PT ONLY TERM$$30000001$$$$$$$$\n".to_string(),
                ),
                (
                    "hlt.asc".to_string(),
                    "30000001$OVERLAPPING TERM$$$$$$$$$\n".to_string(),
                ),
            ],
            None,
            &Budget::default(),
        )
        .expect("the MedDRA fixture loads"),
    )
}

fn meddra_references() -> ReferenceData {
    ReferenceData::new()
        .with_external_dictionary(meddra())
        .expect("one MedDRA dictionary")
}

/// A small WHODrug C3 fixture: ATC code `A01AA` at level 4.
fn whodrug() -> Arc<ExternalDictionary> {
    Arc::new(
        ExternalDictionary::from_files(
            ExternalDictionaryType::WhoDrug,
            [
                (
                    "Version.csv".to_string(),
                    "\"WHODRUG GLOBAL C3 March 1, 2022\",GLOBALC3Mar22\n".to_string(),
                ),
                ("ATC.csv".to_string(), "A01AA,4,EXAMPLE\n".to_string()),
            ],
            None,
            &Budget::default(),
        )
        .expect("the WHODrug fixture loads"),
    )
}

fn whodrug_references() -> ReferenceData {
    ReferenceData::new()
        .with_external_dictionary(whodrug())
        .expect("one WHODrug dictionary")
}

/// The CORE-900002 shape: `exists` + `non_empty` + a WHODrug code
/// lookup on `CMCLASCD` under `all`, CM/INTERVENTIONS scope, and the
/// rule's output list including the guarded column.
fn cm_yaml(check: &str, outputs: &str) -> String {
    format!(
        "Core:\n  Id: EXT03\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [INTERVENTIONS]\n  Domains:\n    Include: [CM]\n\
         Outcome:\n  Message: dictionary miss\n{outputs}\
         Check:\n{check}"
    )
}

const CM_OUTPUTS: &str =
    "  Output Variables:\n    - CMTRT\n    - CMDECOD\n    - CMCLAS\n    - CMCLASCD\n";

const CM_GUARD: &str = "  all:\n    - name: CMCLASCD\n      operator: exists\n    - name: CMCLASCD\n      operator: non_empty\n    - name: CMCLASCD\n      operator: is_not_valid_whodrug_code_reference\n";

fn cm_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("cm.xpt")
        .with_name("CM")
        .with_domain("CM")
        .with_class("INTERVENTIONS")
}

/// CM columns present except `CMCLASCD`, whose `exists` guard covers
/// the dictionary and `non_empty` siblings.
fn cm_batches(rows: usize) -> Vec<arrow_array::RecordBatch> {
    table(
        schema(&[
            ("CMTRT", DataType::Utf8, true),
            ("CMDECOD", DataType::Utf8, true),
            ("CMCLAS", DataType::Utf8, true),
        ]),
        vec![
            ("CMTRT", utf8(&vec![Some("DRUG"); rows])),
            ("CMDECOD", utf8(&vec![Some("TERM"); rows])),
            ("CMCLAS", utf8(&vec![Some("CLASS"); rows])),
        ],
    )
}

fn cm_report(yaml: &str, batches: &[arrow_array::RecordBatch]) -> core_rs::SubmissionReport {
    evaluate_rule_on_submission_with_references(
        yaml,
        &[cm_entry()],
        &whodrug_references(),
        &Budget::default(),
        |_| Ok::<_, std::convert::Infallible>(Some(batches.to_vec())),
    )
    .unwrap()
}

/// The guarded absent column: `exists` passes every row, the
/// dictionary and `non_empty` siblings reduce to constants, and the
/// missing `CMCLASCD` output resolves lazily — the rule passes with
/// no findings.
#[test]
fn guarded_missing_column_passes_with_no_findings() {
    let report = cm_report(&cm_yaml(CM_GUARD, CM_OUTPUTS), &cm_batches(2));
    let report = &report.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.record_findings().is_empty());
}

/// With `CMCLASCD` declared, the guard no longer applies: an invalid
/// code is a real finding carrying the cell.
#[test]
fn declared_invalid_code_yields_a_real_finding() {
    let batches = table(
        schema(&[
            ("CMTRT", DataType::Utf8, true),
            ("CMDECOD", DataType::Utf8, true),
            ("CMCLAS", DataType::Utf8, true),
            ("CMCLASCD", DataType::Utf8, true),
        ]),
        vec![
            ("CMTRT", utf8(&[Some("DRUG"), Some("DRUG")])),
            ("CMDECOD", utf8(&[Some("TERM"), Some("TERM")])),
            ("CMCLAS", utf8(&[Some("CLASS"), Some("CLASS")])),
            ("CMCLASCD", utf8(&[Some("A01AA"), Some("NOTACODE")])),
        ],
    );
    let report = cm_report(&cm_yaml(CM_GUARD, CM_OUTPUTS), &batches);
    let report = &report.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].origin().global_row, 1);
    assert_eq!(
        findings[0].values()[3].value(),
        &core_rs::OutputValue::Text("NOTACODE".to_string())
    );
}

/// Without the `exists` sibling the dictionary leaf reads an absent
/// column: every row skips instead of reporting `incomplete`.
#[test]
fn unguarded_missing_dictionary_column_rows_skip() {
    let check = "  all:\n    - name: CMCLASCD\n      operator: non_empty\n    - name: CMCLASCD\n      operator: is_not_valid_whodrug_code_reference\n";
    let report = cm_report(&cm_yaml(check, CM_OUTPUTS), &cm_batches(1));
    let report = &report.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
}

/// An `any` group never guards: the dictionary leaf under it skips
/// its rows as an ordinary absent-column read.
#[test]
fn any_group_does_not_guard_the_missing_column() {
    let check = "  any:\n    - name: CMCLASCD\n      operator: exists\n    - name: CMCLASCD\n      operator: is_not_valid_whodrug_code_reference\n";
    let report = cm_report(&cm_yaml(check, CM_OUTPUTS), &cm_batches(1));
    let report = &report.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
}

/// The code-built guard binds identically: absent `CMCLASCD` under
/// `all` passes every row instead of reporting `UnknownColumn`.
#[test]
fn code_built_guarded_plan_passes_for_the_missing_column() {
    let plan = Plan::all([
        Plan::exists("CMCLASCD"),
        Plan::non_empty("CMCLASCD"),
        Plan::external_dictionary(
            "CMCLASCD",
            "is_not_valid_whodrug_code_reference",
            LookupOptions::default(),
        )
        .unwrap(),
    ]);
    let outcome = plan
        .collect_with_references(
            Some(&cm_batches(2)),
            &whodrug_references(),
            &Budget::default(),
        )
        .expect("the guarded missing column passes");
    assert_eq!(tags(&outcome), ["pass", "pass"]);
}

/// A dictionary leaf shared between a guarded `all` and an
/// unguarded sibling keeps its original binding outside the guard:
/// the shared occurrence skips its rows as an ordinary absent-column
/// read rather than folding to the guard outcome.
#[test]
fn shared_dictionary_leaf_outside_its_guard_rows_skip() {
    let leaf = Plan::external_dictionary(
        "CMCLASCD",
        "is_not_valid_whodrug_code_reference",
        LookupOptions::default(),
    )
    .unwrap();
    let plan = Plan::all([Plan::all([Plan::exists("CMCLASCD"), leaf.clone()]), leaf]);
    let outcome = plan
        .collect_with_references(
            Some(&cm_batches(1)),
            &whodrug_references(),
            &Budget::default(),
        )
        .expect("the unguarded shared leaf skips rather than erroring");
    assert_eq!(tags(&outcome), ["skip"]);
}

/// A guarded output reports the schema absence as text: when the
/// other `any` branch genuinely fails a row, the missing `CMCLASCD`
/// output carries `Not in dataset` — the finding is a record, not a
/// fabricated cell.
#[test]
fn guarded_output_on_a_real_failure_reports_absence() {
    let check = "  any:\n    - all:\n        - name: CMCLASCD\n          operator: exists\n        - name: CMCLASCD\n          operator: non_empty\n        - name: CMCLASCD\n          operator: is_not_valid_whodrug_code_reference\n    - name: CMTRT\n      operator: non_empty\n";
    let report = cm_report(&cm_yaml(check, CM_OUTPUTS), &cm_batches(1));
    let report = &report.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].values()[3].name(), "CMCLASCD");
    assert_eq!(
        findings[0].values()[3].value(),
        &core_rs::OutputValue::Text("Not in dataset".to_string())
    );

    // A missing Record output renders the same sentinel even when no
    // guard confirms the absence.
    let yaml =
        cm_yaml(check, CM_OUTPUTS).replace("    - CMCLASCD\n", "    - CMCLASCD\n    - CMUNREL\n");
    let report = cm_report(&yaml, &cm_batches(1));
    let report = &report.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].values()[4].name(), "CMUNREL");
    assert_eq!(
        findings[0].values()[4].value(),
        &core_rs::OutputValue::Text("Not in dataset".to_string())
    );
}

/// An output no guard covers does not block a passing check: the
/// unresolvable `CMUNREL` binds only to materialize a finding, and
/// the guarded `exists` check passes every row.
#[test]
fn unguarded_missing_output_does_not_block_a_passing_check() {
    let yaml = cm_yaml(CM_GUARD, CM_OUTPUTS)
        .replace("    - CMCLASCD\n", "    - CMCLASCD\n    - CMUNREL\n");
    let report = cm_report(&yaml, &cm_batches(1));
    let report = &report.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.record_findings().is_empty());
}

/// The CORE-900001 shape: an `llt` code lookup on `--LLTCD` with
/// outputs `--LLTCD`/`--TERM`. Record outputs across the Arrow
/// numeric family carry losslessly — `Int32` as `Int64`, `Float32`
/// as `Float64`, and `UInt64` to `u64::MAX`. The code column itself
/// is numeric: row 0 holds the valid LLT code `10000001` and row 1
/// the failing value.
#[test]
fn record_outputs_carry_the_full_arrow_numeric_family() {
    let yaml = "Core:\n  Id: EXT04\n  Version: \"1\"\n  Status: Draft\n\
        Description: a test rule\n\
        Executability: Fully Executable\n\
        Authorities:\n  - Organization: CDISC\n\
        Rule Type: Record Data\n\
        Sensitivity: Record\n\
        Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [AE]\n\
        Outcome:\n  Message: dictionary miss\n  Output Variables:\n    - --LLTCD\n    - --TERM\n\
        Check:\n  all:\n    - name: --LLTCD\n      operator: is_not_valid_meddra_code_reference\n      filter_attribute: term_type\n      filter_value: LLT\n";
    let cases: [(DataType, arrow_array::ArrayRef, core_rs::OutputValue); 3] = [
        (
            DataType::Int32,
            Arc::new(arrow_array::Int32Array::from(vec![Some(10000001), Some(7)])),
            core_rs::OutputValue::Int64(7),
        ),
        (
            DataType::Float32,
            Arc::new(arrow_array::Float32Array::from(vec![
                Some(10000001.0),
                Some(2.25),
            ])),
            core_rs::OutputValue::Float64(2.25),
        ),
        (
            DataType::UInt64,
            Arc::new(arrow_array::UInt64Array::from(vec![
                Some(10000001),
                Some(u64::MAX),
            ])),
            core_rs::OutputValue::UInt64(u64::MAX),
        ),
    ];
    for (data_type, codes, expected) in cases {
        let batches = table(
            schema(&[
                ("AELLTCD", data_type.clone(), true),
                ("AETERM", DataType::Utf8, true),
            ]),
            vec![
                ("AELLTCD", codes),
                ("AETERM", utf8(&[Some("TERM A"), Some("TERM B")])),
            ],
        );
        let report = evaluate_rule_on_submission_with_references(
            yaml,
            &[DatasetEntry::new("ae.xpt")
                .with_name("AE")
                .with_domain("AE")],
            &meddra_references(),
            &Budget::default(),
            |_| Ok::<_, std::convert::Infallible>(Some(batches.clone())),
        )
        .unwrap();
        let report = &report.reports()[0];
        assert_eq!(report.status(), ExecutionStatus::Succeeded, "{data_type}");
        let findings = report.record_findings();
        assert_eq!(findings.len(), 1, "{data_type}");
        assert_eq!(findings[0].origin().global_row, 1, "{data_type}");
        let values = findings[0].values();
        assert_eq!(values[0].name(), "AELLTCD");
        assert_eq!(values[0].value(), &expected, "{data_type}");
        assert_eq!(values[1].name(), "AETERM");
        assert_eq!(
            values[1].value(),
            &core_rs::OutputValue::Text("TERM B".to_string())
        );
    }
}
