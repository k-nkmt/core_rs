use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::common::*;
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, Column, DatasetEntry, DefineMetadata, EvaluationError, ExecutionStatus,
    ExternalDictionary, ExternalDictionaryType, Operand, OutputValue, Plan, ReferenceData, Rule,
    RuleOperation, RuleReport, Sensitivity, SubmissionReport,
    evaluate_rule_on_submission_with_references,
};

fn yaml(check: &str, operations: &str, outputs: &str) -> String {
    format!(
        "Core:\n  Id: EXTVER\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\nSensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         Outcome:\n  Message: bad loinc\n{outputs}\
         Check:\n{check}Operations:\n{operations}"
    )
}

const OPERATIONS: &str = "  - id: $define_v\n    operator: get_define_external_dictionary_version\n    external_dictionary_type: loinc\n  - id: $dict_v\n    operator: get_external_dictionary_version\n    external_dictionary_type: loinc\n";

const CORE_2120_CHECK: &str = "  any:\n    - name: $define_v\n      operator: greater_than\n      value: $dict_v\n    - name: \"--LOINC\"\n      operator: is_valid_loinc_code_reference\n      filter_attribute: status\n      filter_value: DEPRECATED\n    - name: \"--LOINC\"\n      operator: is_not_valid_loinc_code_reference\n      filter_attribute: version\n      filter_value: $define_v\n";

fn rule_yaml(outputs: &str) -> String {
    yaml(CORE_2120_CHECK, OPERATIONS, outputs)
}

fn version_comparison_rule(operator: &str, value: &str, value_is_literal: bool) -> String {
    let literal = if value_is_literal {
        "\n      value_is_literal: true"
    } else {
        ""
    };
    yaml(
        &format!(
            "  all:\n    - name: $define_v\n      operator: {operator}\n      value: {value}{literal}\n"
        ),
        OPERATIONS,
        "",
    )
}

fn references_with_define_version(version: &str) -> ReferenceData {
    references(&XML_21.replace("2.74", version))
}

const XML_21: &str = r#"<?xml version="1.0"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S"><MetaDataVersion OID="M" def:DefineVersion="2.1.0">
    <ItemGroupDef OID="IG.LB" Name="LB"/>
    <CodeList OID="C"><ExternalCodeList Dictionary="LOINC" Version="2.74"/></CodeList>
  </MetaDataVersion></Study>
</ODM>"#;

const XML_20: &str = r#"<?xml version="1.0"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.0">
  <Study OID="S"><MetaDataVersion OID="M" def:DefineVersion="2.0.0">
    <ItemGroupDef OID="IG.LB" Name="LB"/>
    <CodeList OID="C"><ExternalCodeList Dictionary="Loinc" Version="2.60"/></CodeList>
  </MetaDataVersion></Study>
</ODM>"#;

fn define(xml: &str) -> DefineMetadata {
    DefineMetadata::from_xml(xml, None, None, &Budget::default())
        .expect("the fixture define parses")
}

fn loinc_distribution() -> ExternalDictionary {
    ExternalDictionary::from_files(
        ExternalDictionaryType::Loinc,
        [(
            "Loinc.csv",
            "LOINC_NUM,COMPONENT,STATUS,VersionLastChanged\n\
             \"100-1\",\"ACTIVE OLD\",\"ACTIVE\",\"2.9\"\n\
             \"100-2\",\"DEPRECATED ROW\",\"DEPRECATED\",\"2.9\"\n\
             \"100-3\",\"INTRODUCED LATE\",\"ACTIVE\",\"2.80\"\n\
             \"100-4\",\"VERSION TEN\",\"ACTIVE\",\"2.10\"\n",
        )],
        Some("2.82"),
        &Budget::default(),
    )
    .expect("the LOINC fixture loads")
}

fn references(xml: &str) -> ReferenceData {
    ReferenceData::new()
        .with_define(Arc::new(define(xml)))
        .with_external_dictionary(Arc::new(loinc_distribution()))
        .expect("one dictionary per family")
}

fn lb_table(values: &[&str]) -> Vec<arrow_array::RecordBatch> {
    table(
        schema(&[
            ("LBLOINC", DataType::Utf8, true),
            ("LBTESTCD", DataType::Utf8, true),
        ]),
        vec![
            (
                "LBLOINC",
                utf8(&values.iter().map(|v| Some(*v)).collect::<Vec<_>>()),
            ),
            ("LBTESTCD", utf8(&vec![Some("TESTA"); values.len()])),
        ],
    )
}

fn evaluate(
    yaml: &str,
    batches: &[arrow_array::RecordBatch],
    references: &ReferenceData,
    loaded: &AtomicBool,
) -> SubmissionReport {
    evaluate_rule_on_submission_with_references(
        yaml,
        &[DatasetEntry::new("lb.xpt").with_domain("LB")],
        references,
        &Budget::default(),
        |id| {
            loaded.store(true, Ordering::SeqCst);
            assert_eq!(id, "lb.xpt");
            Ok::<_, std::convert::Infallible>(Some(batches.to_vec()))
        },
    )
    .unwrap()
}

fn only_report(result: &SubmissionReport) -> &RuleReport {
    if result.reports().is_empty() {
        panic!(
            "definition rejected: {:?} {:?}",
            result.status(),
            result.diagnostic()
        );
    }
    &result.reports()[0]
}

#[test]
fn define_declares_versions_across_namespaces_and_case() {
    assert_eq!(
        define(XML_21).external_dictionary_version(ExternalDictionaryType::Loinc),
        Some("2.74")
    );
    // Define 2.0 parses the same element; the `Dictionary` value
    // matches case-insensitively.
    assert_eq!(
        define(XML_20).external_dictionary_version(ExternalDictionaryType::Loinc),
        Some("2.60")
    );
    assert_eq!(
        define(XML_21).external_dictionary_version(ExternalDictionaryType::Unii),
        None
    );
}

#[test]
fn first_recognized_declaration_wins_even_when_empty() {
    let xml = r#"<?xml version="1.0"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S"><MetaDataVersion OID="M" def:DefineVersion="2.1.0">
    <ItemGroupDef OID="IG.LB" Name="LB"/>
    <CodeList OID="C"><ExternalCodeList Dictionary="LOINC"/></CodeList>
    <CodeList OID="D"><ExternalCodeList Dictionary="LOINC" Version="2.74"/></CodeList>
    <CodeList OID="E"><ExternalCodeList Dictionary="UNII" Version="10Apr2026"/></CodeList>
  </MetaDataVersion></Study>
</ODM>"#;
    let define = define(xml);
    // The empty first declaration wins — no version surfaces.
    assert_eq!(
        define.external_dictionary_version(ExternalDictionaryType::Loinc),
        None
    );
    assert!(matches!(
        core_rs::operations::get_define_external_dictionary_version(
            &define,
            ExternalDictionaryType::Loinc,
        ),
        Err(EvaluationError::MissingReference { .. })
    ));
    assert_eq!(
        define.external_dictionary_version(ExternalDictionaryType::Unii),
        Some("10Apr2026")
    );
}

#[test]
fn only_the_selected_metadata_version_declares() {
    let xml = r#"<?xml version="1.0"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S">
    <MetaDataVersion OID="OLD" def:DefineVersion="2.1.0">
      <ItemGroupDef OID="IG.LB" Name="LB"/>
      <CodeList OID="C"><ExternalCodeList Dictionary="LOINC" Version="1.0"/></CodeList>
    </MetaDataVersion>
    <MetaDataVersion OID="NEW" def:DefineVersion="2.1.0">
      <ItemGroupDef OID="IG.LB" Name="LB"/>
      <CodeList OID="C"><ExternalCodeList Dictionary="LOINC" Version="2.74"/></CodeList>
    </MetaDataVersion>
  </Study>
</ODM>"#;
    let define = DefineMetadata::from_xml(xml, None, Some("NEW"), &Budget::default()).unwrap();
    assert_eq!(
        define.external_dictionary_version(ExternalDictionaryType::Loinc),
        Some("2.74")
    );
}

#[test]
fn declared_newer_than_distribution_fails_every_row() {
    let loaded = AtomicBool::new(false);
    // Declared 2.83 exceeds the distribution's 2.82 — the version
    // comparison alone fails each row even when every code is valid.
    let xml = XML_21.replace("2.74", "2.83");
    let result = evaluate(
        &rule_yaml(""),
        &lb_table(&["100-1"]),
        &references(&xml),
        &loaded,
    );
    assert!(loaded.load(Ordering::SeqCst));
    let report = only_report(&result);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(report.record_findings().len(), 1);
}

#[test]
fn deprecated_and_late_codes_fail_independently() {
    let loaded = AtomicBool::new(false);
    let result = evaluate(
        &rule_yaml(""),
        &lb_table(&["100-1", "100-2", "100-3"]),
        &references(XML_21),
        &loaded,
    );
    let report = only_report(&result);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    // `100-1` (ACTIVE, 2.9 ≤ 2.74) is the true positive; the
    // DEPRECATED code and the 2.80 code each fail their own leaf.
    assert_eq!(rows, [1, 2]);
}

#[test]
fn numeric_version_compare_is_not_dotted() {
    let loaded = AtomicBool::new(false);
    // Declared 2.10 vs distribution 2.9: numerically 2.10 is not
    // greater than 2.9 — the version-pair leaf must not fire — while
    // the dotted row filter still admits versions through 2.10, so a
    // 2.10-versioned code is valid and a 2.82-versioned dictionary
    // does not exceed the declaration.
    let xml = XML_21.replace("2.74", "2.10");
    let result = evaluate(
        &rule_yaml(""),
        &lb_table(&["100-4"]),
        &references(&xml),
        &loaded,
    );
    let report = only_report(&result);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.record_findings().is_empty());
}

#[test]
fn version_outputs_carry_the_operation_text() {
    let loaded = AtomicBool::new(false);
    let outputs = "  Output Variables: [LBLOINC, LBTESTCD, $define_v]\n";
    let result = evaluate(
        &rule_yaml(outputs),
        &lb_table(&["100-2"]),
        &references(XML_21),
        &loaded,
    );
    let report = only_report(&result);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].origin().global_row, 0);
    let values = findings[0].values();
    assert_eq!(values[0].value(), &OutputValue::Text("100-2".to_string()));
    assert_eq!(values[1].value(), &OutputValue::Text("TESTA".to_string()));
    assert_eq!(values[2].value(), &OutputValue::Text("2.74".to_string()));
}

#[test]
fn missing_dictionary_or_declaration_is_incomplete_before_the_loader() {
    let loaded = AtomicBool::new(false);
    let no_dictionary = ReferenceData::new().with_define(Arc::new(define(XML_21)));
    let result = evaluate(
        &rule_yaml(""),
        &lb_table(&["100-1"]),
        &no_dictionary,
        &loaded,
    );
    let report = only_report(&result);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "missing_reference");
    assert!(!loaded.load(Ordering::SeqCst));

    // A dictionary without a declared version reports the same way.
    let xml = r#"<?xml version="1.0"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S"><MetaDataVersion OID="M" def:DefineVersion="2.1.0">
    <ItemGroupDef OID="IG.LB" Name="LB"/>
  </MetaDataVersion></Study>
</ODM>"#;
    let references = ReferenceData::new()
        .with_define(Arc::new(define(xml)))
        .with_external_dictionary(Arc::new(loinc_distribution()))
        .unwrap();
    let loaded = AtomicBool::new(false);
    let result = evaluate(&rule_yaml(""), &lb_table(&["100-1"]), &references, &loaded);
    let one = only_report(&result);
    assert_eq!(one.status(), ExecutionStatus::Incomplete);
    assert_eq!(one.diagnostic().unwrap().code, "missing_reference");
    assert!(!loaded.load(Ordering::SeqCst));
}

#[test]
fn undeclared_or_wrong_kind_filter_id_is_a_definition_failure() {
    // `$id` never declared — a definition error, not unsupported.
    let yaml_absent = yaml(
        "  all:\n    - name: LBLOINC\n      operator: is_not_valid_loinc_code_reference\n      filter_attribute: version\n      filter_value: $absent\n",
        OPERATIONS,
        "",
    );
    let loaded = AtomicBool::new(false);
    let result = evaluate(
        &yaml_absent,
        &lb_table(&["100-1"]),
        &references(XML_21),
        &loaded,
    );

    assert_eq!(result.status(), ExecutionStatus::Error);
    let diagnostic = result.diagnostic().expect("undefined filter id diagnostic");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Check.all[0]"));
    assert!(!loaded.load(Ordering::SeqCst));

    // A declared scalar-count id is defined but has neither the type
    // nor grain a dictionary-version filter can consume; this is the
    // same invalid-definition class, diagnosed at the consuming leaf.
    let yaml_text = yaml(
        "  all:\n    - name: LBLOINC\n      operator: is_not_valid_loinc_code_reference\n      filter_attribute: version\n      filter_value: $count\n",
        "  - id: $count\n    operator: record_count\n",
        "",
    );
    let result = evaluate(
        &yaml_text,
        &lb_table(&["100-1"]),
        &references(XML_21),
        &loaded,
    );
    assert_eq!(result.status(), ExecutionStatus::Error);
    let diagnostic = result
        .diagnostic()
        .expect("wrong-kind filter id diagnostic");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Check.all[0]"));
    assert!(!loaded.load(Ordering::SeqCst));
}

#[test]
fn code_built_rule_matches_yaml() {
    let yaml_result = evaluate(
        &rule_yaml("  Output Variables: [LBLOINC, LBTESTCD, $define_v]\n"),
        &lb_table(&["100-1", "100-2"]),
        &references(XML_21),
        &AtomicBool::new(false),
    );
    let check = Plan::any(vec![
        Plan::greater_than(
            Column::Name("$define_v".to_string()),
            Operand::Column(Column::Name("$dict_v".to_string())),
        ),
        Plan::external_dictionary(
            "--LOINC",
            "is_valid_loinc_code_reference",
            core_rs::LookupOptions {
                case_insensitive: false,
                filter_attribute: Some("status".to_string()),
                filter_value: Some("DEPRECATED".to_string()),
            },
        )
        .unwrap(),
        Plan::external_dictionary_with_version_filter(
            "--LOINC",
            "is_not_valid_loinc_code_reference",
            "$define_v",
        )
        .unwrap(),
    ]);
    let rule = Rule::record_data(check, "bad loinc", Sensitivity::Record)
        .with_output_variables(vec![
            "LBLOINC".to_string(),
            "LBTESTCD".to_string(),
            "$define_v".to_string(),
        ])
        .with_operations(vec![
            RuleOperation::get_define_external_dictionary_version(
                "$define_v",
                ExternalDictionaryType::Loinc,
            ),
            RuleOperation::get_external_dictionary_version(
                "$dict_v",
                ExternalDictionaryType::Loinc,
            ),
        ]);
    let built_result = rule
        .evaluate_on_submission_with_references(
            &[DatasetEntry::new("lb.xpt").with_domain("LB")],
            &references(XML_21),
            &Budget::default(),
            |_| Ok::<_, std::convert::Infallible>(Some(lb_table(&["100-1", "100-2"]))),
        )
        .unwrap();
    let yaml_report = only_report(&yaml_result);
    let built_report = only_report(&built_result);
    assert_eq!(built_report.status(), yaml_report.status());
    assert_eq!(built_report.outcome(), yaml_report.outcome());
    let rows: Vec<usize> = built_report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(
        rows,
        yaml_report
            .record_findings()
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect::<Vec<_>>()
    );
}

#[test]
fn ordering_operators_compare_dictionary_versions_numerically() {
    for (operator, define_version, expected) in [
        ("greater_than", "10.0", CheckOutcome::Fail),
        ("greater_than_or_equal_to", "10.0", CheckOutcome::Fail),
        ("less_than", "10.0", CheckOutcome::Pass),
        ("less_than_or_equal_to", "10.0", CheckOutcome::Pass),
        ("greater_than", "2.82", CheckOutcome::Pass),
        ("greater_than_or_equal_to", "2.82", CheckOutcome::Fail),
        ("less_than", "2.82", CheckOutcome::Pass),
        ("less_than_or_equal_to", "2.82", CheckOutcome::Fail),
    ] {
        let loaded = AtomicBool::new(false);
        let result = evaluate(
            &version_comparison_rule(operator, "$dict_v", false),
            &lb_table(&["100-1"]),
            &references_with_define_version(define_version),
            &loaded,
        );
        let report = only_report(&result);
        assert_eq!(report.status(), ExecutionStatus::Succeeded, "{operator}");
        assert_eq!(
            report.outcome(),
            Some(expected),
            "{operator} {define_version}"
        );
        assert_eq!(
            report.record_findings().len(),
            usize::from(expected == CheckOutcome::Fail),
            "{operator} {define_version}"
        );
    }
}

#[test]
fn ordering_operators_compare_dictionary_versions_against_literals() {
    for (operator, value, value_is_literal, define_version, expected) in [
        // Numeric ordering sees 100.0 above 25/26 even though text
        // ordering would place the leading `1` before `2`.
        (
            "greater_than_or_equal_to",
            "\"25.0\"",
            true,
            "100.0",
            CheckOutcome::Fail,
        ),
        ("less_than", "\"26.0\"", true, "100.0", CheckOutcome::Pass),
        (
            "less_than_or_equal_to",
            "26.0",
            false,
            "100.0",
            CheckOutcome::Pass,
        ),
        (
            "greater_than_or_equal_to",
            "25",
            false,
            "100.0",
            CheckOutcome::Fail,
        ),
        // Equal boundaries violate the inclusive forms but not the
        // strict forms.
        (
            "greater_than_or_equal_to",
            "\"25.0\"",
            true,
            "25.0",
            CheckOutcome::Fail,
        ),
        ("less_than", "\"26.0\"", true, "26.0", CheckOutcome::Pass),
        (
            "less_than_or_equal_to",
            "26.0",
            false,
            "26.0",
            CheckOutcome::Fail,
        ),
        (
            "greater_than_or_equal_to",
            "25",
            false,
            "25.0",
            CheckOutcome::Fail,
        ),
    ] {
        let loaded = AtomicBool::new(false);
        let result = evaluate(
            &version_comparison_rule(operator, value, value_is_literal),
            &lb_table(&["100-1"]),
            &references_with_define_version(define_version),
            &loaded,
        );
        let report = only_report(&result);
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "{operator} {value}"
        );
        assert_eq!(
            report.outcome(),
            Some(expected),
            "{operator} {value} with Define {define_version}"
        );
    }
}

#[test]
fn invalid_dictionary_version_operands_report_invalid_version_for_ordering() {
    for operator in [
        "greater_than",
        "greater_than_or_equal_to",
        "less_than",
        "less_than_or_equal_to",
    ] {
        for (value, value_is_literal, define_version, invalid_text) in [
            ("\"v25\"", true, "2.82", "v25"),
            ("$dict_v", false, "v25", "v25"),
        ] {
            let loaded = AtomicBool::new(false);
            let result = evaluate(
                &version_comparison_rule(operator, value, value_is_literal),
                &lb_table(&["100-1"]),
                &references_with_define_version(define_version),
                &loaded,
            );
            let report = only_report(&result);
            assert_eq!(
                report.status(),
                ExecutionStatus::Error,
                "{operator} {value}"
            );
            let diagnostic = report.diagnostic().expect("invalid-version diagnostic");
            assert_eq!(diagnostic.code, "invalid_version");
            assert_eq!(diagnostic.path.as_deref(), Some("Check"));
            assert!(
                diagnostic.message.contains(&format!("{invalid_text:?}")),
                "{}",
                diagnostic.message
            );
        }
    }
}

#[test]
fn non_dictionary_text_operations_keep_standard_text_ordering() {
    let rule = yaml(
        "  all:\n    - name: $dataset_name\n      operator: greater_than\n      value: \"25.0\"\n      value_is_literal: true\n",
        "  - id: $dataset_name\n    operator: extract_metadata\n    name: dataset_name\n",
        "",
    );
    let loaded = AtomicBool::new(false);
    let result = evaluate_rule_on_submission_with_references(
        &rule,
        &[DatasetEntry::new("lb.xpt")
            .with_name("lb")
            .with_domain("LB")],
        &references(XML_21),
        &Budget::default(),
        |id| {
            loaded.store(true, Ordering::SeqCst);
            assert_eq!(id, "lb.xpt");
            Ok::<_, std::convert::Infallible>(Some(lb_table(&["100-1"])))
        },
    )
    .unwrap();
    let report = only_report(&result);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    // Ordinary ordering treats the non-numeric dataset name as an
    // undecided row and passes it. The dictionary-version branch would
    // instead reject it as an invalid version.
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
}

#[test]
fn equality_operators_keep_dictionary_versions_byte_exact() {
    for (operator, expected) in [
        ("equal_to", CheckOutcome::Pass),
        ("not_equal_to", CheckOutcome::Fail),
    ] {
        let loaded = AtomicBool::new(false);
        let result = evaluate(
            &version_comparison_rule(operator, "\"25.0\"", true),
            &lb_table(&["100-1"]),
            &references_with_define_version("25"),
            &loaded,
        );
        let report = only_report(&result);
        assert_eq!(report.status(), ExecutionStatus::Succeeded, "{operator}");
        assert_eq!(report.outcome(), Some(expected), "{operator}");
    }
}

#[test]
fn standalone_version_operations() {
    let dictionary = loinc_distribution();
    assert_eq!(
        core_rs::operations::get_external_dictionary_version(&dictionary).unwrap(),
        "2.82"
    );
    let no_version = ExternalDictionary::from_files(
        ExternalDictionaryType::Loinc,
        [(
            "Loinc.csv",
            "LOINC_NUM,COMPONENT,STATUS,VersionLastChanged\n\"100-1\",\"A\",\"ACTIVE\",\"2.9\"\n",
        )],
        None,
        &Budget::default(),
    )
    .unwrap();
    assert!(matches!(
        core_rs::operations::get_external_dictionary_version(&no_version),
        Err(EvaluationError::MissingReference { .. })
    ));
    assert_eq!(
        core_rs::operations::get_define_external_dictionary_version(
            &define(XML_21),
            ExternalDictionaryType::Loinc,
        )
        .unwrap(),
        "2.74"
    );
}

fn valid_version_rule() -> String {
    yaml(
        "  all:\n    - name: $valid_version\n      operator: equal_to\n      value: false\n",
        "  - id: $valid_version\n    operator: valid_define_external_dictionary_version\n    external_dictionary_type: loinc\n",
        "  Output Variables: [LBLOINC, $valid_version]\n",
    )
}

#[test]
fn valid_define_external_dictionary_version_standalone_and_rule() {
    // XML_21 declares 2.74 while the loaded distribution is 2.82:
    // exact equality is false, and the Boolean feeds the equality leaf.
    let dictionary = loinc_distribution();
    assert!(
        !core_rs::operations::valid_define_external_dictionary_version(
            &define(XML_21),
            &dictionary,
        )
        .unwrap()
    );
    let loaded = AtomicBool::new(false);
    let report = evaluate(
        &valid_version_rule(),
        &lb_table(&["100-1"]),
        &references(XML_21),
        &loaded,
    );
    assert!(loaded.load(Ordering::SeqCst));
    let report = only_report(&report);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(report.record_findings().len(), 1);
    assert!(matches!(
        report.record_findings()[0].values()[1].value(),
        OutputValue::Boolean(false)
    ));

    // A byte-exact match passes. No whitespace/case normalization is
    // applied.
    let matching = XML_21.replace("2.74", "2.82");
    assert!(
        core_rs::operations::valid_define_external_dictionary_version(
            &define(&matching),
            &dictionary,
        )
        .unwrap()
    );
    let report = evaluate(
        &valid_version_rule(),
        &lb_table(&["100-1"]),
        &references(&matching),
        &AtomicBool::new(false),
    );
    assert_eq!(only_report(&report).outcome(), Some(CheckOutcome::Pass));
}

#[test]
fn valid_define_external_dictionary_version_missing_sides_preflight() {
    let loaded = AtomicBool::new(false);
    // No Define.
    let no_define = ReferenceData::new()
        .with_external_dictionary(Arc::new(loinc_distribution()))
        .unwrap();
    let report = evaluate(
        &valid_version_rule(),
        &lb_table(&["100-1"]),
        &no_define,
        &loaded,
    );
    assert_eq!(report.reports()[0].status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.reports()[0].diagnostic().unwrap().code,
        "missing_reference"
    );
    assert!(!loaded.load(Ordering::SeqCst));
    // Define without a declaration, with the dictionary present.
    let no_declaration = XML_21.replace(r#" Version="2.74""#, "");
    let report = evaluate(
        &valid_version_rule(),
        &lb_table(&["100-1"]),
        &references(&no_declaration),
        &loaded,
    );
    assert_eq!(
        report.reports()[0].diagnostic().unwrap().code,
        "missing_reference"
    );
    // An unknown dictionary type is a definition error.
    let unknown = valid_version_rule().replace(
        "external_dictionary_type: loinc",
        "external_dictionary_type: nonsense",
    );
    let report = evaluate(
        &unknown,
        &lb_table(&["100-1"]),
        &references(XML_21),
        &loaded,
    );
    assert_eq!(report.diagnostic().unwrap().code, "invalid_definition");
}

#[test]
fn valid_define_external_dictionary_version_code_built_matches_yaml() {
    let references = references(XML_21);
    let yaml_report = evaluate(
        &valid_version_rule(),
        &lb_table(&["100-1"]),
        &references,
        &AtomicBool::new(false),
    );
    let built = Rule::record_data(
        Plan::all([Plan::equal_to(
            Column::Name("$valid_version".to_string()),
            Operand::Scalar(arrow_array::Scalar::new(std::sync::Arc::new(
                arrow_array::BooleanArray::from(vec![Some(false)]),
            ))),
        )]),
        "bad loinc",
        Sensitivity::Record,
    )
    .with_operations(vec![
        RuleOperation::valid_define_external_dictionary_version(
            "$valid_version",
            ExternalDictionaryType::Loinc,
        ),
    ])
    .with_output_variables(vec!["LBLOINC".to_string(), "$valid_version".to_string()])
    .evaluate_on_submission_with_references(
        &[DatasetEntry::new("lb.xpt").with_domain("LB")],
        &references,
        &Budget::default(),
        |_: &str| Ok::<Option<Vec<arrow_array::RecordBatch>>, String>(Some(lb_table(&["100-1"]))),
    )
    .unwrap();
    assert_eq!(
        built.reports()[0].outcome(),
        yaml_report.reports()[0].outcome()
    );
}
