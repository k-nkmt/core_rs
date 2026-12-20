use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, DatasetEntry, ExecutionStatus, OutputValue, RowOrigin,
    evaluate_rule_on_submission,
};
use std::cell::Cell;
use std::collections::HashMap;

fn rule(check: &str, scope: &str, sensitivity: &str, outputs: &[&str]) -> String {
    let outputs_yaml = if outputs.is_empty() {
        String::new()
    } else {
        format!("  Output Variables: [{}]\n", outputs.join(", "))
    };
    format!(
        "Core:\n  Id: TESTRULE04\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: {sensitivity}\n\
         {scope}\
         Outcome:\n  Message: value mismatch\n{outputs_yaml}\
         Check:\n{check}"
    )
}

fn scope_all() -> String {
    "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n".to_string()
}

fn string_check(name: &str, operator: &str, value: &str) -> String {
    format!("  all:\n    - name: {name}\n      operator: {operator}\n      value: {value}\n")
}

fn eval(yaml: &str, batches: &[RecordBatch]) -> TestReport {
    evaluate_yaml(yaml, "ds-test", batches, None, None, &Budget::default())
}

fn origins(report: &core_rs::RuleReport) -> Vec<usize> {
    report
        .record_findings()
        .iter()
        .map(|f| f.origin().global_row)
        .collect()
}

fn fail_report(yaml: &str, name: &str, values: &[Option<&str>], large: bool) -> TestReport {
    let data_type = if large {
        DataType::LargeUtf8
    } else {
        DataType::Utf8
    };
    let column = if large {
        large_utf8(values)
    } else {
        utf8(values)
    };
    let batches = table(schema(&[(name, data_type, true)]), vec![(name, column)]);
    eval(yaml, &batches)
}

#[test]
fn five_operator_acceptance() {
    let names: &[Option<&str>] = &[
        Some("AE"),
        Some("AE1"),
        Some("APDM"),
        Some("SUPPDM"),
        Some(""),
        None,
    ];
    let cases: &[(&str, &str, &str, &[Option<&str>], &[usize])] = &[
        (
            "DOMAIN",
            "starts_with",
            "AP",
            &[Some("APDM"), Some("AE"), Some("apdm"), Some(""), None],
            &[0],
        ),
        (
            "IDVAR",
            "ends_with",
            "SEQ",
            &[
                Some("AESEQ"),
                Some("VISIT"),
                Some("AEseq"),
                Some("AESEQ "),
                Some(""),
                None,
            ],
            &[0],
        ),
        (
            "ARMCD",
            "longer_than",
            "20",
            &[
                Some("PLACEBO"),
                Some("ZAN_LOW_LOW_LOW_LOW_"),
                Some("ZANOMALINE_DOSE_54_mg"),
                Some(""),
                None,
            ],
            &[2],
        ),
        ("NAME", "shorter_than", "3", names, &[0, 4]),
        (
            "NAME",
            "shorter_than_or_equal_to",
            "4",
            names,
            &[0, 1, 2, 4],
        ),
    ];
    for large in [false, true] {
        for (name, operator, value, cells, expected) in cases {
            let yaml = rule(
                &string_check(name, operator, value),
                &scope_all(),
                "Record",
                &[],
            );
            let report = fail_report(&yaml, name, cells, large);
            assert_eq!(report.status(), ExecutionStatus::Succeeded, "{operator}");
            assert_eq!(report.outcome(), Some(CheckOutcome::Fail), "{operator}");
            assert_eq!(&origins(&report), expected, "{operator} large={large}");
        }
    }
}

#[test]
fn length_counts_unicode_scalars() {
    for (value, expected) in [("2", vec![]), ("1", vec![0])] {
        let yaml = rule(
            &string_check("IDVAR", "longer_than", value),
            &scope_all(),
            "Record",
            &[],
        );
        let report = fail_report(&yaml, "IDVAR", &[Some("東京")], false);
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
        assert_eq!(origins(&report), expected, "longer_than: {value}");
        if expected.is_empty() {
            assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
        }
    }
}

#[test]
fn empty_affix_matches_every_nonnull() {
    for operator in ["starts_with", "ends_with"] {
        let yaml = rule(
            &string_check("IDVAR", operator, "''"),
            &scope_all(),
            "Record",
            &[],
        );
        let report = fail_report(
            &yaml,
            "IDVAR",
            &[Some(""), Some("x"), Some("xy"), None],
            false,
        );
        assert_eq!(origins(&report), [0, 1, 2], "{operator}");
    }
}

#[test]
fn threshold_boundaries() {
    let cells = &[Some(""), Some("x"), None];
    let cases: &[(&str, &str, &[usize])] = &[
        ("longer_than", "0", &[1]),
        ("shorter_than", "0", &[]),
        ("shorter_than", "1", &[0]),
        ("longer_than", "9223372036854775807", &[]),
        ("shorter_than_or_equal_to", "9223372036854775807", &[0, 1]),
    ];
    for (operator, value, expected) in cases {
        let yaml = rule(
            &string_check("IDVAR", operator, value),
            &scope_all(),
            "Record",
            &[],
        );
        let report = fail_report(&yaml, "IDVAR", cells, false);
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
        assert_eq!(origins(&report), *expected, "{operator}: {value}");
        if expected.is_empty() {
            assert_eq!(report.outcome(), Some(CheckOutcome::Pass), "{operator}");
        }
    }
}

#[test]
fn published_rule_literals() {
    let check = "  all:\n    - name: TSVAL\n      operator: starts_with\n      value: 'QT Studies'\n      value_is_literal: true\n";
    let yaml = rule(check, &scope_all(), "Record", &[]);
    let report = fail_report(
        &yaml,
        "TSVAL",
        &[
            Some("QT Studies planned"),
            Some("qt Studies"),
            Some("QT Studies"),
        ],
        false,
    );
    assert_eq!(origins(&report), [0, 2]);

    let check = "  all:\n    - name: IDVAR\n      operator: ends_with\n      value: 'SEQ'\n      value_is_literal: true\n";
    let yaml = rule(check, &scope_all(), "Record", &[]);
    let report = fail_report(
        &yaml,
        "IDVAR",
        &[Some("PTSEQ"), Some("PTSEQ "), Some("AEseq")],
        false,
    );
    assert_eq!(origins(&report), [0]);

    let check = "  all:\n    - name: IDVAR\n      operator: starts_with\n      value: '$x'\n      value_is_literal: true\n";
    let yaml = rule(check, &scope_all(), "Record", &[]);
    let report = fail_report(&yaml, "IDVAR", &[Some("$x1"), Some("x1")], false);
    assert_eq!(origins(&report), [0]);
}

#[test]
fn reference_operands_are_unsupported() {
    let table = table(
        schema(&[
            ("IDVAR", DataType::Utf8, true),
            ("OTHER", DataType::Utf8, true),
        ]),
        vec![
            ("IDVAR", utf8(&[Some("AB")])),
            ("OTHER", utf8(&[Some("AB")])),
        ],
    );

    for value in ["$x", "$set1"] {
        for operator in ["starts_with", "longer_than"] {
            let yaml = rule(
                &string_check("IDVAR", operator, value),
                &scope_all(),
                "Record",
                &[],
            );
            let report = eval(&yaml, &table);
            assert_eq!(report.status(), ExecutionStatus::Unsupported, "{operator}");
            assert_eq!(
                report.diagnostic().unwrap().path.as_deref(),
                Some("Check.all[0].value"),
                "{operator} {value}"
            );
        }
    }

    let check = "  all:\n    - name: IDVAR\n      operator: starts_with\n      value: 'AB'\n      type_insensitive: true\n";
    let yaml = rule(check, &scope_all(), "Record", &[]);
    let report = eval(&yaml, &table);
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Check.all[0].type_insensitive")
    );
}

const USE_CASE_SCOPE: &str =
    "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n  Use Case: INDH\n";

fn eval_with_loader(yaml: &str, batches: &[RecordBatch], called: &Cell<bool>) -> TestReport {
    evaluate_yaml_loader(yaml, "ds-test", None, None, &Budget::default(), || {
        called.set(true);
        Ok::<_, std::convert::Infallible>(batches)
    })
    .unwrap_or_else(|never| match never {})
}

#[test]
fn explicit_false_value_is_literal_is_an_error() {
    let batches = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[Some("AB")]))],
    );

    for (operator, value) in [("starts_with", "'AB'"), ("longer_than", "3")] {
        let check = format!(
            "  all:\n    - name: IDVAR\n      operator: {operator}\n      value: {value}\n      value_is_literal: false\n"
        );
        let yaml = rule(&check, &scope_all(), "Record", &[]);
        let called = Cell::new(false);
        let report = eval_with_loader(&yaml, &batches, &called);
        assert_eq!(report.status(), ExecutionStatus::Error, "{operator}");
        assert_eq!(
            report.diagnostic().unwrap().path.as_deref(),
            Some("Check.all[0].value_is_literal"),
            "{operator}"
        );
        assert!(!called.get(), "{operator}");
    }
}

#[test]
fn malformed_value_beats_options_scope_and_loader() {
    let batches = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[Some("AB")]))],
    );

    let called = Cell::new(false);
    let check = "  all:\n    - name: IDVAR\n      operator: longer_than\n      value: -1\n      type_insensitive: true\n";
    let yaml = rule(check, USE_CASE_SCOPE, "Record", &[]);
    let report = eval_with_loader(&yaml, &batches, &called);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Check.all[0].value")
    );
    assert!(!called.get());
}

fn definition_error(check: &str) -> TestReport {
    let yaml = rule(check, &scope_all(), "Record", &[]);
    let batches = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[Some("AB")]))],
    );
    eval(&yaml, &batches)
}

#[test]
fn required_key_errors() {
    let report = definition_error("  all:\n    - operator: starts_with\n      value: 'AB'\n");
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Check.all[0].name")
    );

    let report = definition_error("  all:\n    - name: IDVAR\n      operator: starts_with\n");
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Check.all[0].value")
    );

    let report = definition_error(
        "  all:\n    - name: 'foo bar'\n      operator: starts_with\n      value: 'AB'\n",
    );
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Check.all[0].name")
    );
}

#[test]
fn affix_value_errors() {
    for value in ["1", "true", "~", "[A, B]"] {
        let report = definition_error(&string_check("IDVAR", "starts_with", value));
        assert_eq!(report.status(), ExecutionStatus::Error, "{value}");
        assert_eq!(
            report.diagnostic().unwrap().path.as_deref(),
            Some("Check.all[0].value"),
            "{value}"
        );
    }
}

#[test]
fn length_value_errors() {
    for value in ["-1", "1.5", "'3'", "9223372036854775808", "~", "[3]"] {
        let report = definition_error(&string_check("IDVAR", "longer_than", value));
        assert_eq!(report.status(), ExecutionStatus::Error, "{value}");
        assert_eq!(
            report.diagnostic().unwrap().path.as_deref(),
            Some("Check.all[0].value"),
            "{value}"
        );
    }
}

#[test]
fn malformed_literal_flag() {
    for flag in ["'yes'", "1", "~"] {
        let check = format!(
            "  all:\n    - name: IDVAR\n      operator: starts_with\n      value: 'AB'\n      value_is_literal: {flag}\n"
        );
        let report = definition_error(&check);
        assert_eq!(report.status(), ExecutionStatus::Error, "{flag}");
        assert_eq!(
            report.diagnostic().unwrap().path.as_deref(),
            Some("Check.all[0].value_is_literal"),
            "{flag}"
        );
    }
}

#[test]
fn malformed_value_beats_flags() {
    let check = "  all:\n    - name: IDVAR\n      operator: longer_than\n      value: -1\n      value_is_literal: true\n";
    let report = definition_error(check);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Check.all[0].value")
    );

    let check = "  all:\n    - name: dataset_label\n      operator: starts_with\n      value: 1\n";
    let report = definition_error(check);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Check.all[0].value")
    );
}

#[test]
fn domain_prefix_expansion() {
    let yaml = rule(
        &string_check("--TESTCD", "starts_with", "AB"),
        &scope_all(),
        "Record",
        &[],
    );
    let batches = table(
        schema(&[("LBTESTCD", DataType::Utf8, true)]),
        vec![("LBTESTCD", utf8(&[Some("AB"), Some("ZZ")]))],
    );
    let report = evaluate_yaml(&yaml, "ds-test", &batches, "LB", None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0]);
}

#[test]
fn boolean_composition_across_batches() {
    let table_schema = schema(&[
        ("IDVAR", DataType::Utf8, true),
        ("FLAG", DataType::Int64, true),
    ]);
    let batches = vec![
        batch(
            table_schema.clone(),
            vec![
                ("IDVAR", utf8(&[Some("ABx"), Some("ZZ")])),
                ("FLAG", int64(&[Some(1), Some(1)])),
            ],
        ),
        batch(
            table_schema.clone(),
            vec![("IDVAR", utf8(&[])), ("FLAG", int64(&[]))],
        ),
        batch(
            table_schema.clone(),
            vec![
                ("IDVAR", utf8(&[Some("ABy"), Some("ABz")])),
                ("FLAG", int64(&[Some(0), Some(1)])),
            ],
        ),
    ];

    let check = "  not:\n    name: IDVAR\n    operator: starts_with\n    value: AB\n";
    let yaml = rule(check, &scope_all(), "Record", &[]);
    let report = eval(&yaml, &batches);
    assert_eq!(origins(&report), [1]);

    let check = "  all:\n    - name: IDVAR\n      operator: starts_with\n      value: AB\n    - name: FLAG\n      operator: equal_to\n      value: 1\n";
    let yaml = rule(check, &scope_all(), "Record", &["IDVAR"]);
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let findings = report.record_findings();
    assert_eq!(
        findings
            .iter()
            .map(|f| f.origin())
            .collect::<Vec<RowOrigin>>(),
        [
            RowOrigin {
                batch_ordinal: 0,
                row_in_batch: 0,
                global_row: 0,
            },
            RowOrigin {
                batch_ordinal: 2,
                row_in_batch: 1,
                global_row: 3,
            },
        ]
    );
    let values: Vec<&OutputValue> = findings.iter().map(|f| f.values()[0].value()).collect();
    assert_eq!(
        values,
        [
            &OutputValue::Text("ABx".to_string()),
            &OutputValue::Text("ABz".to_string()),
        ]
    );
}

#[test]
fn dataset_sensitivity_collects_string_rows() {
    let table_schema = schema(&[("IDVAR", DataType::Utf8, true)]);
    let batches = vec![
        batch(
            table_schema.clone(),
            vec![("IDVAR", utf8(&[Some("AP1"), Some("ZZ")]))],
        ),
        batch(
            table_schema.clone(),
            vec![("IDVAR", utf8(&[Some("QQ"), Some("AP2")]))],
        ),
    ];
    let yaml = rule(
        &string_check("IDVAR", "starts_with", "AP"),
        &scope_all(),
        "Dataset",
        &["IDVAR"],
    );
    let report = eval(&yaml, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let finding = report.dataset_finding().expect("a dataset finding");
    assert_eq!(
        finding
            .failing_rows()
            .iter()
            .map(|origin| origin.global_row)
            .collect::<Vec<_>>(),
        [0, 3]
    );
}

#[test]
fn qualified_right_column_name() {
    let inventory = [
        DatasetEntry::new("dm-id")
            .with_domain("DM")
            .with_class("SPECIAL PURPOSE"),
        DatasetEntry::new("tv-id").with_name("TV").with_domain("TV"),
    ];
    let mut tables = HashMap::new();
    tables.insert(
        "dm-id".to_string(),
        table(
            schema(&[("K", DataType::Utf8, true), ("QNAM", DataType::Utf8, true)]),
            vec![
                ("K", utf8(&[Some("A"), Some("B")])),
                ("QNAM", utf8(&[Some("ZZ"), Some("ZZ")])),
            ],
        ),
    );
    tables.insert(
        "tv-id".to_string(),
        table(
            schema(&[("K", DataType::Utf8, true), ("QNAM", DataType::Utf8, true)]),
            vec![
                ("K", utf8(&[Some("A"), Some("B")])),
                ("QNAM", utf8(&[Some("APDM"), Some("AESI")])),
            ],
        ),
    );
    let yaml = r#"
Check:
  all:
    - name: TV.QNAM
      operator: starts_with
      value: AP
Core:
  Id: CORE-900001
  Status: Published
  Version: '1'
Description: test
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Match Datasets:
  - Name: TV
    Keys:
      - K
Outcome:
  Message: msg
  Output Variables:
    - QNAM
    - TV.QNAM
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - DM
Sensitivity: Record
"#;
    let report = select(
        evaluate_rule_on_submission(yaml, &inventory, &Budget::default(), |id| {
            Ok::<_, String>(tables.get(id).cloned())
        })
        .unwrap(),
        "dm-id",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].origin().global_row, 0);
    assert_eq!(
        findings[0]
            .matched_origin()
            .map(|(_, origin)| origin.global_row),
        Some(0)
    );
    let values: Vec<(&str, &OutputValue)> = findings[0]
        .values()
        .iter()
        .map(|v| (v.name(), v.value()))
        .collect();
    assert_eq!(
        values,
        vec![
            ("QNAM", &OutputValue::Text("ZZ".to_string())),
            ("TV.QNAM", &OutputValue::Text("APDM".to_string())),
        ]
    );
}

#[test]
fn preflight_column_checks() {
    let yaml = rule(
        &string_check("IDVAR", "starts_with", "AB"),
        &scope_all(),
        "Record",
        &[],
    );

    // An absent target column is not an error: the rows skip.
    let missing = table(
        schema(&[("OTHER", DataType::Utf8, true)]),
        vec![("OTHER", utf8(&[]))],
    );
    let report = eval(&yaml, &missing);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert!(report.record_findings().is_empty());

    let typed = table(
        schema(&[("IDVAR", DataType::Int64, true)]),
        vec![("IDVAR", int64(&[]))],
    );
    let report = eval(&yaml, &typed);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert!(
        report.diagnostic().unwrap().message.contains("IDVAR"),
        "{}",
        report.diagnostic().unwrap().message
    );

    let empty = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[]))],
    );
    let report = eval(&yaml, &empty);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
}

#[test]
fn execution_errors_discard_partial_findings() {
    let yaml = rule(
        &string_check("IDVAR", "starts_with", "AB"),
        &scope_all(),
        "Record",
        &["IDVAR"],
    );

    let mismatch = vec![
        batch(
            schema(&[("IDVAR", DataType::Utf8, true)]),
            vec![("IDVAR", utf8(&[Some("AB")]))],
        ),
        batch(
            schema(&[("IDVAR", DataType::LargeUtf8, true)]),
            vec![("IDVAR", large_utf8(&[Some("AB")]))],
        ),
    ];
    let report = eval(&yaml, &mismatch);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(report.record_findings().is_empty());

    let table_schema = schema(&[("IDVAR", DataType::Utf8, true)]);
    let batches = vec![
        batch(table_schema.clone(), vec![("IDVAR", utf8(&[Some("AB")]))]),
        batch(
            table_schema,
            vec![("IDVAR", utf8(&[Some("ABCDEF".repeat(16).as_str())]))],
        ),
    ];
    let result_cap = {
        let budget = Budget::default();
        let report = evaluate_yaml(&yaml, "ds-test", &batches[..1], None, None, &budget);
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
        assert_eq!(origins(&report), [0]);
        budget.usage().1
    };
    let budget = Budget::new(None, Some(result_cap));
    let report = evaluate_yaml(&yaml, "ds-test", &batches, None, None, &budget);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(report.record_findings().is_empty());
    assert_eq!(budget.usage(), (0, 0));
}
