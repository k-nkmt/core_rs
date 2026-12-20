use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{Budget, CheckOutcome, DatasetEntry, ExecutionStatus, evaluate_rule_on_submission};
use std::cell::Cell;
use std::collections::HashMap;

const CASE_INSENSITIVE_COMPARISON_RULE: &str =
    include_str!("../fixtures/string_comparisons/case_insensitive_comparison.yaml");

fn rule(check: &str) -> String {
    format!(
        "Core:\n  Id: TESTRULE10\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         Outcome:\n  Message: value mismatch\n\
         Check:\n{check}"
    )
}

fn leaf(name: &str, operator: &str, value: &str, flag: &str) -> String {
    format!("  all:\n    - name: {name}\n      operator: {operator}\n      value: {value}\n{flag}")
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

fn pair_table(
    left: (&str, DataType, arrow_array::ArrayRef),
    right: (&str, DataType, arrow_array::ArrayRef),
) -> Vec<RecordBatch> {
    let schema = schema(&[(left.0, left.1, true), (right.0, right.1, true)]);
    table(schema, vec![(left.0, left.2), (right.0, right.2)])
}

#[test]
fn case_insensitive_column_pairs() {
    let left_values: &[Option<&str>] = &[
        Some("INFECTIONS"),
        Some("OTHER"),
        None,
        Some("OTHER"),
        Some("OTHER "),
    ];
    let right_values: &[Option<&str>] = &[
        Some("infections"),
        Some("INFECTIONS"),
        Some(""),
        None,
        Some("other"),
    ];
    let cases: &[(&str, &[usize])] = &[
        ("equal_to_case_insensitive", &[0]),
        ("not_equal_to_case_insensitive", &[1, 3, 4]),
    ];
    for (operator, expected) in cases {
        for left_large in [false, true] {
            let yaml = rule(&leaf("--SCAT", operator, "--DECOD", ""));
            let left = if left_large {
                large_utf8(left_values)
            } else {
                utf8(left_values)
            };
            let right = if left_large {
                utf8(right_values)
            } else {
                large_utf8(right_values)
            };
            let left_type = if left_large {
                DataType::LargeUtf8
            } else {
                DataType::Utf8
            };
            let right_type = if left_large {
                DataType::Utf8
            } else {
                DataType::LargeUtf8
            };
            let batches = pair_table(("LBSCAT", left_type, left), ("LBDECOD", right_type, right));
            let report = evaluate_yaml(&yaml, "ds-test", &batches, "LB", None, &Budget::default());
            assert_eq!(report.status(), ExecutionStatus::Succeeded, "{operator}");
            assert_eq!(
                origins(&report),
                *expected,
                "{operator} left_large={left_large}"
            );
        }
    }
}

#[test]
fn case_insensitive_literal_flag() {
    let cells: &[Option<&str>] = &[
        Some("NO GROWTH"),
        Some("no growth"),
        Some("GROWTH"),
        None,
        Some(""),
    ];
    let cases: &[(&str, &[usize])] = &[
        ("equal_to_case_insensitive", &[0, 1]),
        ("not_equal_to_case_insensitive", &[2, 3, 4]),
    ];
    for (operator, expected) in cases {
        let yaml = rule(&leaf(
            "MBSTRESC",
            operator,
            "'NO GROWTH'",
            "      value_is_literal: true\n",
        ));
        let report = eval(
            &yaml,
            &table(
                schema(&[("MBSTRESC", DataType::Utf8, true)]),
                vec![("MBSTRESC", utf8(cells))],
            ),
        );
        assert_eq!(report.status(), ExecutionStatus::Succeeded, "{operator}");
        assert_eq!(origins(&report), *expected, "{operator}");
    }

    let yaml = rule(&leaf(
        "IDVAR",
        "equal_to_case_insensitive",
        "'$x'",
        "      value_is_literal: true\n",
    ));
    let report = eval(
        &yaml,
        &table(
            schema(&[("IDVAR", DataType::Utf8, true)]),
            vec![("IDVAR", utf8(&[Some("$X"), Some("$x1"), Some("x"), None]))],
        ),
    );
    assert_eq!(origins(&report), [0]);
}

#[test]
fn case_insensitive_unicode_lowercase() {
    let left_values: &[Option<&str>] = &[
        Some("ΟΣ"),
        Some("İ"),
        Some("Straße"),
        Some("\u{00E9}"),
        Some("ABC"),
    ];
    let right_values: &[Option<&str>] = &[
        Some("ος"),
        Some("i\u{307}"),
        Some("STRASSE"),
        Some("e\u{301}"),
        Some("abc"),
    ];
    let cases: &[(&str, &[usize])] = &[
        ("equal_to_case_insensitive", &[0, 1, 4]),
        ("not_equal_to_case_insensitive", &[2, 3]),
    ];
    for (operator, expected) in cases {
        let yaml = rule(&leaf("LEFT", operator, "RIGHT", ""));
        let report = eval(
            &yaml,
            &pair_table(
                ("LEFT", DataType::Utf8, utf8(left_values)),
                ("RIGHT", DataType::LargeUtf8, large_utf8(right_values)),
            ),
        );
        assert_eq!(report.status(), ExecutionStatus::Succeeded, "{operator}");
        assert_eq!(origins(&report), *expected, "{operator}");
    }
}

#[test]
fn not_equal_length_threshold() {
    let yaml = rule(&leaf(
        "DOMAIN",
        "has_not_equal_length",
        "2",
        "      value_is_literal: true\n",
    ));
    let report = eval(
        &yaml,
        &table(
            schema(&[("DOMAIN", DataType::Utf8, true)]),
            vec![(
                "DOMAIN",
                utf8(&[Some("DM"), Some("AE1"), Some(""), None, Some("APDM")]),
            )],
        ),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [1, 4]);

    let yaml = rule(&leaf("DOMAIN", "has_not_equal_length", "4", ""));
    let report = eval(
        &yaml,
        &table(
            schema(&[("DOMAIN", DataType::Utf8, true)]),
            vec![("DOMAIN", utf8(&[Some("APDM"), Some("DM")]))],
        ),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [1]);
}

#[test]
fn not_equal_length_column() {
    let left_values: &[Option<&str>] = &[
        Some("2012-11-30"),
        Some("2012-11"),
        Some("2012-11-30"),
        Some("2012-11-30"),
        Some(""),
        Some("Straße"),
        None,
    ];
    let right_values: &[Option<&str>] = &[
        Some("2012-11-23"),
        Some("2012-11-23"),
        None,
        Some(""),
        Some("2012-11-23"),
        Some("STRASSE"),
        Some("x"),
    ];
    let yaml = rule(&leaf("SEENDTC", "has_not_equal_length", "SESTDTC", ""));
    let report = eval(
        &yaml,
        &pair_table(
            ("SEENDTC", DataType::Utf8, utf8(left_values)),
            ("SESTDTC", DataType::LargeUtf8, large_utf8(right_values)),
        ),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [1, 3, 5]);
}

#[test]
fn qualified_operand_names() {
    let entries = [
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
                ("QNAM", utf8(&[Some("ONE"), Some("TWO")])),
            ],
        ),
    );
    tables.insert(
        "tv-id".to_string(),
        table(
            schema(&[("K", DataType::Utf8, true), ("QNAM", DataType::Utf8, true)]),
            vec![
                ("K", utf8(&[Some("A"), Some("B")])),
                ("QNAM", utf8(&[Some("one"), Some("XX")])),
            ],
        ),
    );
    let eval_match = |check: &str| {
        let yaml = format!(
            "Core:\n  Id: TESTRULE11\n  Version: \"1\"\n  Status: Draft\n\
             Description: a test rule\n\
             Executability: Fully Executable\n\
             Authorities:\n  - Organization: CDISC\n\
             Rule Type: Record Data\n\
             Sensitivity: Record\n\
             Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [DM]\n\
             Outcome:\n  Message: value mismatch\n\
             Match Datasets:\n  - Name: TV\n    Keys: [K]\n\
             Check:\n{check}"
        );
        select(
            evaluate_rule_on_submission(&yaml, &entries, &Budget::default(), |id| {
                Ok::<_, String>(tables.get(id).cloned())
            })
            .unwrap(),
            "dm-id",
        )
    };

    let report = eval_match(&leaf(
        "QNAM",
        "not_equal_to_case_insensitive",
        "TV.QNAM",
        "",
    ));
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].origin().global_row, 1);
    assert_eq!(
        findings[0].matched_origin().map(|(_, o)| o.global_row),
        Some(1)
    );

    let report = eval_match(&leaf("TV.QNAM", "equal_to_case_insensitive", "QNAM", ""));
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].origin().global_row, 0);
    assert_eq!(
        findings[0].matched_origin().map(|(_, o)| o.global_row),
        Some(0)
    );
}

#[test]
fn preflight_column_checks() {
    let yaml = rule(&leaf("LEFT", "equal_to_case_insensitive", "RIGHT", ""));
    let zero_rows = pair_table(
        ("LEFT", DataType::Utf8, utf8(&[])),
        ("RIGHT", DataType::LargeUtf8, large_utf8(&[])),
    );
    let report = eval(&yaml, &zero_rows);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));

    let build = |left: Option<DataType>, right: Option<DataType>| {
        let mut fields = Vec::new();
        let mut columns = Vec::new();
        if let Some(ref data_type) = left {
            fields.push(("LEFT", data_type.clone(), true));
            let array = if *data_type == DataType::Int64 {
                int64(&[])
            } else {
                utf8(&[])
            };
            columns.push(("LEFT", array));
        }
        if let Some(ref data_type) = right {
            fields.push(("RIGHT", data_type.clone(), true));
            let array = if *data_type == DataType::Int64 {
                int64(&[])
            } else {
                utf8(&[])
            };
            columns.push(("RIGHT", array));
        }
        table(schema(&fields), columns)
    };

    // An absent operand column is not an error: the rows skip.
    for (left, right) in [(None, Some(DataType::Utf8)), (Some(DataType::Utf8), None)] {
        let report = eval(&yaml, &build(left.clone(), right.clone()));
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "left={left:?} right={right:?}"
        );
        assert_eq!(
            report.outcome(),
            Some(CheckOutcome::Skip),
            "left={left:?} right={right:?}"
        );
        assert!(report.record_findings().is_empty());
    }

    // A present operand column with a wrong declared type stays incomplete.
    for (left, right) in [
        (Some(DataType::Utf8), Some(DataType::Int64)),
        (Some(DataType::Int64), Some(DataType::Utf8)),
    ] {
        let report = eval(&yaml, &build(left.clone(), right.clone()));
        assert_eq!(
            report.status(),
            ExecutionStatus::Incomplete,
            "left={left:?} right={right:?}"
        );
    }

    let yaml = rule(&leaf("LEFT", "has_not_equal_length", "RIGHT", ""));
    let missing_right = table(
        schema(&[("LEFT", DataType::Utf8, true)]),
        vec![("LEFT", utf8(&[]))],
    );
    let report = eval(&yaml, &missing_right);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert!(report.record_findings().is_empty());
}

#[test]
fn lowercase_reservation_discards_partial_findings() {
    let text = "東京".repeat(300);
    let yaml = rule(&leaf(
        "IDVAR",
        "equal_to_case_insensitive",
        "'x'",
        "      value_is_literal: true\n",
    ));
    let table_schema = schema(&[("IDVAR", DataType::Utf8, true)]);
    let batches = vec![
        batch(table_schema.clone(), vec![("IDVAR", utf8(&[Some("X")]))]),
        batch(table_schema, vec![("IDVAR", utf8(&[Some(text.as_str())]))]),
    ];
    let budget = Budget::new(Some(2048), None);
    let report = evaluate_yaml(&yaml, "ds-test", &batches, None, None, &budget);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(
        report
            .diagnostic()
            .unwrap()
            .message
            .contains("working set capacity exceeded")
    );
    assert!(report.record_findings().is_empty());
    assert_eq!(budget.usage(), (0, 0));
}

#[test]
fn published_rule() {
    let mb_schema = schema(&[
        ("MBTESTCD", DataType::Utf8, true),
        ("MBSTRESC", DataType::Utf8, true),
        ("MBMETHOD", DataType::Utf8, true),
        ("MBRESCAT", DataType::Utf8, true),
    ]);
    let batches = table(
        mb_schema,
        vec![
            (
                "MBTESTCD",
                utf8(&[
                    Some("ORGANISM"),
                    Some("ORGANISM"),
                    Some("ORGANISM"),
                    Some("ORGANISM"),
                    Some("OTHER"),
                    Some("ORGANISM"),
                ]),
            ),
            (
                "MBSTRESC",
                utf8(&[
                    Some("no growth"),
                    Some("ESCHERICHIA COLI"),
                    Some("ESCHERICHIA COLI"),
                    Some("ESCHERICHIA COLI"),
                    Some("ESCHERICHIA COLI"),
                    Some("ESCHERICHIA COLI"),
                ]),
            ),
            (
                "MBMETHOD",
                utf8(&[
                    Some("CULTURE"),
                    Some("gram stain"),
                    Some("CULTURE"),
                    Some("CULTURE"),
                    Some("CULTURE"),
                    Some("CULTURE"),
                ]),
            ),
            (
                "MBRESCAT",
                utf8(&[None, None, Some("COLONIZER"), None, None, None]),
            ),
        ],
    );
    let report = evaluate_yaml(
        CASE_INSENSITIVE_COMPARISON_RULE,
        "mb.xpt",
        &batches,
        "MB",
        "FINDINGS",
        &Budget::default(),
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic().map(|d| (&d.code, &d.message))
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [3, 5]);
}

fn eval_with_loader(yaml: &str, batches: &[RecordBatch], called: &Cell<bool>) -> TestReport {
    evaluate_yaml_loader(yaml, "ds-test", None, None, &Budget::default(), || {
        called.set(true);
        Ok::<_, std::convert::Infallible>(batches)
    })
    .unwrap_or_else(|never| match never {})
}

#[test]
fn definition_rejects_precede_the_loader() {
    let batches = table(
        schema(&[("IDVAR", DataType::Utf8, true)]),
        vec![("IDVAR", utf8(&[Some("AB")]))],
    );
    let cases: &[(&str, ExecutionStatus, &str)] = &[
        (
            "    - {operator: equal_to_case_insensitive, value: IDVAR}",
            ExecutionStatus::Error,
            "Check.all[0].name",
        ),
        (
            "    - {name: IDVAR, operator: equal_to_case_insensitive}",
            ExecutionStatus::Error,
            "Check.all[0].value",
        ),
        (
            "    - {name: IDVAR, operator: has_not_equal_length}",
            ExecutionStatus::Error,
            "Check.all[0].value",
        ),
        (
            "    - {name: 123, operator: equal_to_case_insensitive, value: IDVAR}",
            ExecutionStatus::Error,
            "Check.all[0].name",
        ),
        (
            "    - {name: 'foo bar', operator: equal_to_case_insensitive, value: IDVAR}",
            ExecutionStatus::Error,
            "Check.all[0].name",
        ),
        (
            "    - {name: $x, operator: equal_to_case_insensitive, value: IDVAR}",
            ExecutionStatus::Error,
            "Check.all[0].name",
        ),
        (
            "    - {name: IDVAR, operator: equal_to_case_insensitive, value: 'foo bar'}",
            ExecutionStatus::Error,
            "Check.all[0].value",
        ),
        (
            "    - {name: IDVAR, operator: not_equal_to_case_insensitive, value: 1}",
            ExecutionStatus::Error,
            "Check.all[0].value",
        ),
        (
            "    - {name: IDVAR, operator: equal_to_case_insensitive, value: $x}",
            ExecutionStatus::Error,
            "Check.all[0].value",
        ),
        (
            "    - {name: IDVAR, operator: equal_to_case_insensitive, value: dataset_label}",
            ExecutionStatus::Unsupported,
            "Check.all[0].value",
        ),
        (
            "    - {name: IDVAR, operator: equal_to_case_insensitive, value: [A, B]}",
            ExecutionStatus::Error,
            "Check.all[0].value",
        ),
        (
            "    - {name: IDVAR, operator: equal_to_case_insensitive, value: ~}",
            ExecutionStatus::Error,
            "Check.all[0].value",
        ),
        (
            "    - {name: IDVAR, operator: has_not_equal_length, value: -1}",
            ExecutionStatus::Error,
            "Check.all[0].value",
        ),
        (
            "    - {name: IDVAR, operator: has_not_equal_length, value: 9223372036854775808}",
            ExecutionStatus::Error,
            "Check.all[0].value",
        ),
        (
            "    - {name: IDVAR, operator: has_not_equal_length, value: '4'}",
            ExecutionStatus::Error,
            "Check.all[0].value",
        ),
        (
            "    - {name: IDVAR, operator: has_not_equal_length, value: 4.0}",
            ExecutionStatus::Error,
            "Check.all[0].value",
        ),
        (
            "    - {name: IDVAR, operator: has_not_equal_length, value: '4', value_is_literal: true}",
            ExecutionStatus::Error,
            "Check.all[0].value",
        ),
        (
            "    - {name: IDVAR, operator: has_not_equal_length, value: 'ABC', value_is_literal: true}",
            ExecutionStatus::Unsupported,
            "Check.all[0].value",
        ),
        (
            "    - {name: IDVAR, operator: has_not_equal_length, value: $x}",
            ExecutionStatus::Unsupported,
            "Check.all[0].value",
        ),
        (
            "    - {name: IDVAR, operator: has_not_equal_length, value: true}",
            ExecutionStatus::Error,
            "Check.all[0].value",
        ),
        (
            "    - {name: IDVAR, operator: equal_to_case_insensitive, value: IDVAR, value_is_literal: false}",
            ExecutionStatus::Error,
            "Check.all[0].value_is_literal",
        ),
        (
            "    - {name: IDVAR, operator: equal_to_case_insensitive, value: IDVAR, value_is_literal: 'yes'}",
            ExecutionStatus::Error,
            "Check.all[0].value_is_literal",
        ),
        (
            "    - {name: IDVAR, operator: equal_to_case_insensitive, value: IDVAR, value_is_reference: true}",
            ExecutionStatus::Unsupported,
            "Check.all[0].value_is_reference",
        ),
        (
            "    - {name: IDVAR, operator: has_not_equal_length, value: 2, type_insensitive: true}",
            ExecutionStatus::Unsupported,
            "Check.all[0].type_insensitive",
        ),
    ];
    for (leaf_yaml, status, path) in cases {
        let yaml = rule(&format!("  all:\n{leaf_yaml}\n"));
        let called = Cell::new(false);
        let report = eval_with_loader(&yaml, &batches, &called);
        assert_eq!(report.status(), *status, "{leaf_yaml}");
        assert_eq!(
            report.diagnostic().unwrap().path.as_deref(),
            Some(*path),
            "{leaf_yaml}"
        );
        if leaf_yaml.contains("equal_to_case_insensitive") && leaf_yaml.contains("$x") {
            assert_eq!(report.diagnostic().unwrap().code, "invalid_definition");
        }
        assert!(!called.get(), "{leaf_yaml}");
    }
}
