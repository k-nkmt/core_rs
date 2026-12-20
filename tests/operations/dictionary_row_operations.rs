//! The upstream `valid_external_dictionary_code` and
//! `valid_external_dictionary_value` operations: a per-original-row
//! typed Boolean for Match-less Record Data — the existing dictionary
//! lookup contract (input types, WHODrug `MULTIPLE`, MedDRA
//! `term_type` filter), null/empty/unmatched as `false`, and
//! batch-level Boolean projection shared by Check evaluation and
//! Output Variables.

use std::sync::Arc;

use crate::common::*;
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, ExecutionStatus, ExternalDictionary, ExternalDictionaryType,
    ReferenceData, operations,
};

fn meddra() -> ExternalDictionary {
    ExternalDictionary::from_files(
        ExternalDictionaryType::Meddra,
        [
            ("meddra_release.asc", "29.0$ENG$Test\n"),
            ("llt.asc", "10000001$LLT TERM$20000001$$$$$$$N$$\n"),
            ("pt.asc", "20000001$PT ONLY TERM$$30000001$$$$$$$$\n"),
            ("hlt.asc", "30000001$OVERLAPPING TERM$$$$$$$$$\n"),
            ("hlgt.asc", ""),
            ("soc.asc", ""),
        ],
        None,
        &Budget::default(),
    )
    .expect("the MedDRA fixture loads")
}

fn unii() -> ExternalDictionary {
    ExternalDictionary::from_files(
        ExternalDictionaryType::Unii,
        [(
            "UNII_Records_10Apr2026.txt",
            "UNII\tDisplay Name\tRN\n0001H6R5H1\tCEROUS SALICYLATE\t526-17-0\n",
        )],
        None,
        &Budget::default(),
    )
    .expect("the UNII fixture loads")
}

fn whodrug() -> ExternalDictionary {
    ExternalDictionary::from_files(
        ExternalDictionaryType::WhoDrug,
        [
            (
                "Version.csv",
                "\"WHODRUG GLOBAL B3 September 1, 2020\",GLOBALB3Sep20\n",
            ),
            ("INA.csv", "A01AA,4,LEVEL A01AA\n"),
            ("DDA.csv", "123456,01,001,0,A01AA,0,*\n"),
            ("DD.csv", "123456,,,,,,,,,,,DRUG A\n"),
        ],
        None,
        &Budget::default(),
    )
    .expect("the WHODrug fixture loads")
}

fn loinc() -> ExternalDictionary {
    ExternalDictionary::from_files(
        ExternalDictionaryType::Loinc,
        [(
            "Loinc.csv",
            "LOINC_NUM,COMPONENT,STATUS,VersionLastChanged\n\"100-1\",\"TEST A\",\"ACTIVE\",\"2.9\"\n",
        )],
        Some("2.82"),
        &Budget::default(),
    )
    .expect("the LOINC fixture loads")
}

fn references(dictionary: ExternalDictionary) -> ReferenceData {
    ReferenceData::new()
        .with_external_dictionary(Arc::new(dictionary))
        .expect("one dictionary per family")
}

fn input_batch(rows: &[Option<&str>]) -> arrow_array::RecordBatch {
    batch(
        schema(&[("AEDECOD", DataType::Utf8, true)]),
        vec![("AEDECOD", utf8(rows))],
    )
}

fn rule(operations: &str, check: &str, outputs: &str) -> String {
    format!(
        "Core:\n  Id: TESTDICT\n  Version: \"1\"\n  Status: Draft\n\
         Description: a dictionary operation test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [AE]\n\
         Outcome:\n  Message: value mismatch\n{outputs}\
         Operations:\n{operations}\
         Check:\n{check}",
    )
}

fn eval_ae(
    yaml: &str,
    batches: &[arrow_array::RecordBatch],
    references: &ReferenceData,
) -> TestReport {
    evaluate_yaml_with_references(
        yaml,
        "ae.xpt",
        batches,
        "AE",
        None,
        references,
        &Budget::default(),
    )
}

// ---------------------------------------------------------------------------
// Standalone scan
// ---------------------------------------------------------------------------

#[test]
fn standalone_meddra_code_and_term_lookup() {
    let dictionary = meddra();
    // PT codes and terms: 20000001 / PT ONLY TERM come from pt.asc;
    // the LLT row's code is not in the PT filter.
    let batches = vec![input_batch(&[
        Some("20000001"),
        Some("10000001"),
        Some("99999999"),
        Some(""),
        None,
    ])];
    let codes = operations::valid_external_dictionary_code(
        &batches,
        "AEDECOD",
        &dictionary,
        Some("PT"),
        true,
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(codes.values(), &[true, false, false, false, false]);
    let terms = operations::valid_external_dictionary_value(
        &batches,
        "AEDECOD",
        &dictionary,
        Some("PT"),
        true,
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(terms.values(), &[false, false, false, false, false]);
    let batches = vec![input_batch(&[
        Some("PT ONLY TERM"),
        Some("LLT TERM"),
        Some("pt only term"),
    ])];
    let terms = operations::valid_external_dictionary_value(
        &batches,
        "AEDECOD",
        &dictionary,
        Some("PT"),
        true,
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(terms.values(), &[true, false, false]);
    // case_sensitive: false folds Unicode case on both sides.
    let folded = operations::valid_external_dictionary_value(
        &batches,
        "AEDECOD",
        &dictionary,
        Some("PT"),
        false,
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(folded.values(), &[true, false, true]);
    // The LLT level reads the LLT row instead.
    let batches = vec![input_batch(&[Some("10000001"), Some("LLT TERM")])];
    let codes = operations::valid_external_dictionary_code(
        &batches,
        "AEDECOD",
        &dictionary,
        Some("LLT"),
        true,
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(codes.values(), &[true, false]);
    let terms = operations::valid_external_dictionary_value(
        &batches,
        "AEDECOD",
        &dictionary,
        Some("LLT"),
        true,
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(terms.values(), &[false, true]);
}

#[test]
fn standalone_meddra_code_accepts_numeric_columns() {
    let dictionary = meddra();
    // Integer cells compare as decimal text — the existing MedDRA
    // code input contract.
    let batches = table(
        schema(&[("AEDECOD", DataType::Int64, true)]),
        vec![("AEDECOD", int64(&[Some(20000001), Some(99999999), None]))],
    );
    let codes = operations::valid_external_dictionary_code(
        &batches,
        "AEDECOD",
        &dictionary,
        Some("PT"),
        true,
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(codes.values(), &[true, false, false]);
    // A numeric term lookup column is outside the input contract.
    assert!(
        operations::valid_external_dictionary_value(
            &batches,
            "AEDECOD",
            &dictionary,
            Some("PT"),
            true,
            &Budget::default(),
        )
        .is_err()
    );
    // A numeric non-MedDRA code column is outside the input contract.
    assert!(
        operations::valid_external_dictionary_code(
            &batches,
            "AEDECOD",
            &unii(),
            None,
            true,
            &Budget::default(),
        )
        .is_err()
    );
}

#[test]
fn standalone_whodrug_multiple_and_term_files() {
    let dictionary = whodrug();
    let batches = vec![input_batch(&[
        Some("A01AA"),
        Some("MULTIPLE"),
        Some("123456"),
    ])];
    let codes = operations::valid_external_dictionary_code(
        &batches,
        "AEDECOD",
        &dictionary,
        None,
        true,
        &Budget::default(),
    )
    .unwrap();
    // ATC codes and MULTIPLE match by the preserved WHODrug
    // contract; drug record numbers do not.
    assert_eq!(codes.values(), &[true, true, false]);
    let batches = vec![input_batch(&[
        Some("DRUG A"),
        Some("MULTIPLE"),
        Some("NOSUCH"),
    ])];
    let terms = operations::valid_external_dictionary_value(
        &batches,
        "AEDECOD",
        &dictionary,
        None,
        true,
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(terms.values(), &[true, true, false]);
}

#[test]
fn standalone_shape_validation_and_missing_references() {
    let batches = vec![input_batch(&[Some("x")])];
    // MedDRA without dictionary_term_type is invalid.
    assert!(
        operations::valid_external_dictionary_code(
            &batches,
            "AEDECOD",
            &meddra(),
            None,
            true,
            &Budget::default(),
        )
        .is_err()
    );
    // An unknown MedDRA level is invalid.
    assert!(
        operations::valid_external_dictionary_code(
            &batches,
            "AEDECOD",
            &meddra(),
            Some("llt"),
            true,
            &Budget::default(),
        )
        .is_err()
    );
    // dictionary_term_type on a non-MedDRA family errors.
    assert!(
        operations::valid_external_dictionary_code(
            &batches,
            "AEDECOD",
            &unii(),
            Some("PT"),
            true,
            &Budget::default(),
        )
        .is_err()
    );
    // LOINC has no term lookup.
    assert!(
        operations::valid_external_dictionary_value(
            &batches,
            "AEDECOD",
            &loinc(),
            None,
            true,
            &Budget::default(),
        )
        .is_err()
    );
    // A MedDRA level whose hierarchy file is absent is a missing
    // reference — even with zero rows.
    let partial = ExternalDictionary::from_files(
        ExternalDictionaryType::Meddra,
        [
            ("meddra_release.asc", "29.0$ENG$Test\n"),
            ("llt.asc", "10000001$LLT TERM$20000001$$$$$$$N$$\n"),
        ],
        None,
        &Budget::default(),
    )
    .expect("a partial MedDRA loads");
    let empty = vec![input_batch(&[])];
    assert!(matches!(
        operations::valid_external_dictionary_code(
            &empty,
            "AEDECOD",
            &partial,
            Some("PT"),
            true,
            &Budget::default(),
        ),
        Err(core_rs::EvaluationError::MissingReference { .. })
    ));
    // A missing input column is an error standalone.
    assert!(
        operations::valid_external_dictionary_code(
            &batches,
            "NOSUCH",
            &meddra(),
            Some("PT"),
            true,
            &Budget::default(),
        )
        .is_err()
    );
}

#[test]
fn standalone_batches_preserve_row_order() {
    let dictionary = meddra();
    let batches = vec![
        input_batch(&[Some("20000001"), None]),
        input_batch(&[Some("x"), Some("PT ONLY TERM")]),
    ];
    let codes = operations::valid_external_dictionary_code(
        &batches,
        "AEDECOD",
        &dictionary,
        Some("PT"),
        true,
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(codes.values(), &[true, false, false, false]);
    let terms = operations::valid_external_dictionary_value(
        &batches,
        "AEDECOD",
        &dictionary,
        Some("PT"),
        true,
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(terms.values(), &[false, false, false, true]);
}

#[test]
fn standalone_loinc_and_unii_code_lookup() {
    let batches = vec![input_batch(&[Some("100-1"), Some("100-9"), None, Some("")])];
    let codes = operations::valid_external_dictionary_code(
        &batches,
        "AEDECOD",
        &loinc(),
        None,
        true,
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(codes.values(), &[true, false, false, false]);
    let batches = vec![input_batch(&[Some("0001H6R5H1"), Some("0001h6r5h1")])];
    let exact = operations::valid_external_dictionary_code(
        &batches,
        "AEDECOD",
        &unii(),
        None,
        true,
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(exact.values(), &[true, false]);
    let folded = operations::valid_external_dictionary_code(
        &batches,
        "AEDECOD",
        &unii(),
        None,
        false,
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(folded.values(), &[true, true]);
    // UNII terms split on commas/semicolons like the leaf contract.
    let batches = vec![input_batch(&[Some("CEROUS SALICYLATE"), Some("CEROUS")])];
    let terms = operations::valid_external_dictionary_value(
        &batches,
        "AEDECOD",
        &unii(),
        None,
        true,
        &Budget::default(),
    )
    .unwrap();
    assert_eq!(terms.values(), &[true, false]);
}

// ---------------------------------------------------------------------------
// Rule consumption
// ---------------------------------------------------------------------------

const CODE_OPS: &str = concat!(
    "  - id: $valid_code\n",
    "    operator: valid_external_dictionary_code\n",
    "    name: AEDECOD\n",
    "    external_dictionary_type: meddra\n",
    "    dictionary_term_type: PT\n",
);
const TERM_OPS: &str = concat!(
    "  - id: $valid_value\n",
    "    operator: valid_external_dictionary_value\n",
    "    name: AEDECOD\n",
    "    external_dictionary_type: meddra\n",
    "    dictionary_term_type: PT\n",
);
const EQUAL_FALSE_CHECK: &str =
    "  all:\n    - name: $valid_code\n      operator: equal_to\n      value: false\n";

fn finding_booleans(report: &TestReport) -> Vec<bool> {
    report
        .record_findings()
        .iter()
        .map(
            |finding| match finding.values().last().expect("an output").value() {
                core_rs::OutputValue::Boolean(value) => *value,
                other => panic!("expected a Boolean output, got {other:?}"),
            },
        )
        .collect()
}

#[test]
fn rule_equality_consumption_and_row_positions_across_batches() {
    // `$valid_code equal_to false` is the violation condition: rows
    // whose code does not match fail; positions never shift across
    // batch boundaries.
    let yaml = rule(
        CODE_OPS,
        EQUAL_FALSE_CHECK,
        "  Output Variables: [AEDECOD, $valid_code]\n",
    );
    let batches = vec![
        input_batch(&[Some("20000001"), Some("99999999")]),
        input_batch(&[None, Some(""), Some("10000001")]),
    ];
    let report = eval_ae(&yaml, &batches, &references(meddra()));
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, [1, 2, 3, 4]);
    assert_eq!(finding_booleans(&report), [false, false, false, false]);
    // Negated consumption: `not_equal_to false` fails the matching rows.
    let yaml = rule(
        CODE_OPS,
        "  all:\n    - name: $valid_code\n      operator: not_equal_to\n      value: false\n",
        "  Output Variables: [$valid_code]\n",
    );
    let report = eval_ae(&yaml, &batches, &references(meddra()));
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, [0]);
    assert_eq!(finding_booleans(&report), [true]);
}

#[test]
fn dataset_sensitivity_projects_dictionary_booleans_with_their_rows() {
    let yaml = rule(
        CODE_OPS,
        EQUAL_FALSE_CHECK,
        "  Output Variables: [$valid_code]\n",
    )
    .replace("Sensitivity: Record", "Sensitivity: Dataset");
    let batches = vec![input_batch(&[Some("20000001"), Some("99999999")])];
    let report = eval_ae(&yaml, &batches, &references(meddra()));
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a dataset finding");
    let valid = finding
        .values()
        .iter()
        .find(|value| value.name() == "$valid_code")
        .expect("the $valid_code output");
    assert_eq!(valid.value(), "true, false");
    assert_eq!(valid.contributions().len(), 2);
    assert_eq!(valid.contributions()[0].rows()[0].global_row, 0);
    assert_eq!(valid.contributions()[1].rows()[0].global_row, 1);
}

#[test]
fn rule_term_lookup_and_boolean_text_coercion() {
    // The exact legacy `"True"`/`"False"` spelling coerces because the
    // operation carries Boolean values.
    let yaml = rule(
        TERM_OPS,
        "  all:\n    - name: $valid_value\n      operator: equal_to\n      value: \"True\"\n      value_is_literal: true\n",
        "  Output Variables: [$valid_value]\n",
    );
    let batches = vec![input_batch(&[Some("PT ONLY TERM"), Some("NOPE")])];
    let report = eval_ae(&yaml, &batches, &references(meddra()));
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, [0]);
}

#[test]
fn rule_missing_column_skips_and_missing_reference_preflights() {
    // The input column is absent: the operation result is
    // indeterminate and the consuming leaf skips rather than failing
    // on a fabricated `false`.
    let yaml = rule(CODE_OPS, EQUAL_FALSE_CHECK, "");
    let missing = table(
        schema(&[("OTHER", DataType::Utf8, true)]),
        vec![("OTHER", utf8(&[Some("x")]))],
    );
    let report = eval_ae(&yaml, &missing, &references(meddra()));
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    // No dictionary supplied: preflight reports the missing reference
    // with the Operations path.
    let batches = vec![input_batch(&[Some("20000001")])];
    let report = eval_ae(&yaml, &batches, &ReferenceData::default());
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().expect("a diagnostic").code,
        "missing_reference"
    );
}

#[test]
fn rule_shape_diagnostics() {
    let batches = vec![input_batch(&[Some("x")])];
    let check = EQUAL_FALSE_CHECK;
    // MedDRA without dictionary_term_type is invalid.
    let yaml = rule(
        "  - id: $valid_code\n    operator: valid_external_dictionary_code\n    name: AEDECOD\n    external_dictionary_type: meddra\n",
        check,
        "",
    );
    let report = eval_ae(&yaml, &batches, &references(meddra()));
    assert_eq!(
        report.diagnostic().expect("a diagnostic").code,
        "invalid_definition"
    );
    // dictionary_term_type on UNII is unsupported.
    let yaml = rule(
        "  - id: $valid_code\n    operator: valid_external_dictionary_code\n    name: AEDECOD\n    external_dictionary_type: unii\n    dictionary_term_type: PT\n",
        check,
        "",
    );
    let report = eval_ae(&yaml, &batches, &references(unii()));
    assert_eq!(
        report.diagnostic().expect("a diagnostic").code,
        "unsupported_definition"
    );
    // LOINC value lookup is unsupported.
    let yaml = rule(
        "  - id: $valid_value\n    operator: valid_external_dictionary_value\n    name: AEDECOD\n    external_dictionary_type: loinc\n",
        "  all:\n    - name: $valid_value\n      operator: equal_to\n      value: false\n",
        "",
    );
    let report = eval_ae(&yaml, &batches, &references(loinc()));
    assert_eq!(
        report.diagnostic().expect("a diagnostic").code,
        "unsupported_definition"
    );
    // An unknown MedDRA level is invalid.
    let yaml = rule(
        "  - id: $valid_code\n    operator: valid_external_dictionary_code\n    name: AEDECOD\n    external_dictionary_type: meddra\n    dictionary_term_type: XYZ\n",
        check,
        "",
    );
    let report = eval_ae(&yaml, &batches, &references(meddra()));
    assert_eq!(
        report.diagnostic().expect("a diagnostic").code,
        "invalid_definition"
    );
    // A Match datasets pairing is outside the rowspace contract.
    let yaml = rule(CODE_OPS, check, "").replace(
        "Outcome:",
        "Match Datasets:\n  - Name: DM\n    Keys: [USUBJID]\nOutcome:",
    );
    let report = eval_ae(&yaml, &batches, &references(meddra()));
    assert_eq!(
        report.diagnostic().expect("a diagnostic").code,
        "unsupported_definition"
    );
}

#[test]
fn rule_case_sensitive_false_and_canonical_names() {
    let yaml = rule(
        "  - id: $valid_value\n    operator: valid_external_dictionary_value\n    name: --DECOD\n    external_dictionary_type: meddra\n    dictionary_term_type: PT\n    case_sensitive: false\n",
        "  all:\n    - name: $valid_value\n      operator: equal_to\n      value: true\n",
        "",
    );
    // `--DECOD` expands against the AE domain; case folding matches.
    let batches = table(
        schema(&[("AEDECOD", DataType::Utf8, true)]),
        vec![("AEDECOD", utf8(&[Some("pt only term"), Some("NOPE")]))],
    );
    let report = eval_ae(&yaml, &batches, &references(meddra()));
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, [0]);
}

#[test]
fn rule_code_built_matches_yaml() {
    use core_rs::{Column, Operand, Plan, Rule, RuleOperation, Sensitivity};
    let yaml = rule(
        CODE_OPS,
        EQUAL_FALSE_CHECK,
        "  Output Variables: [AEDECOD, $valid_code]\n",
    );
    let batches = vec![input_batch(&[Some("20000001"), Some("99999999")])];
    let references = references(meddra());
    let yaml_report = eval_ae(&yaml, &batches, &references);
    let built = Rule::record_data(
        Plan::all([Plan::equal_to(
            Column::Name("$valid_code".to_string()),
            Operand::Scalar(arrow_array::Scalar::new(Arc::new(
                arrow_array::BooleanArray::from(vec![Some(false)]),
            ))),
        )]),
        "value mismatch",
        Sensitivity::Record,
    )
    .with_operations(vec![RuleOperation::valid_external_dictionary_code(
        "$valid_code",
        "AEDECOD",
        ExternalDictionaryType::Meddra,
        Some("PT".to_string()),
        true,
    )])
    .with_output_variables(vec!["AEDECOD".to_string(), "$valid_code".to_string()])
    .evaluate_on_submission_with_references(
        &[core_rs::DatasetEntry::new("ae.xpt").with_domain("AE")],
        &references,
        &Budget::default(),
        |_: &str| Ok::<Option<Vec<arrow_array::RecordBatch>>, String>(Some(batches.clone())),
    )
    .unwrap();
    assert_eq!(built.reports()[0].outcome(), yaml_report.outcome());
    assert_eq!(built.reports()[0].record_findings().len(), 1);
}

#[test]
fn presence_consumes_dictionary_booleans_per_row() {
    let batches = vec![input_batch(&[Some("20000001"), Some("99999999"), None])];
    for (operator, expected) in [("empty", Vec::new()), ("non_empty", vec![0, 1, 2])] {
        let yaml = rule(
            CODE_OPS,
            &format!("  all:\n    - name: $valid_code\n      operator: {operator}\n"),
            "",
        );
        let report = eval_ae(&yaml, &batches, &references(meddra()));
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "{operator}: {:?}",
            report.diagnostic()
        );
        let rows: Vec<usize> = report
            .record_findings()
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect();
        assert_eq!(rows, expected, "{operator}");
    }
}
