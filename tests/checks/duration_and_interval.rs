use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{Budget, CheckOutcome, ExecutionStatus, OutputValue};

const POSITIVE_DURATION_FORMAT_RULE: &str =
    include_str!("../fixtures/duration_and_interval/positive_duration_format.yaml");
const EVALUATION_INTERVAL_FORMAT_RULE: &str =
    include_str!("../fixtures/duration_and_interval/evaluation_interval_format.yaml");

fn scope_all() -> String {
    "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n".to_string()
}

fn rule(check: &str, outputs: &[&str]) -> String {
    let outputs_yaml = if outputs.is_empty() {
        String::new()
    } else {
        format!("  Output Variables: [{}]\n", outputs.join(", "))
    };
    format!(
        "Core:\n  Id: TESTRULE09\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         {scope}\
         Outcome:\n  Message: value mismatch\n{outputs_yaml}\
         Check:\n{check}",
        scope = scope_all(),
    )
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

fn leaf_rule(leaf_yaml: &str) -> String {
    rule(&format!("  all:\n    - {leaf_yaml}"), &[])
}

fn one_column(name: &str, values: &[Option<&str>]) -> Vec<RecordBatch> {
    table(
        schema(&[(name, DataType::Utf8, true)]),
        vec![(name, utf8(values))],
    )
}

fn failing(leaf_yaml: &str, values: &[Option<&str>]) -> Vec<usize> {
    let report = eval(&leaf_rule(leaf_yaml), &one_column("DTC", values));
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    origins(&report)
}

#[test]
fn invalid_duration_matrix() {
    let leaf = "name: DTC\n      operator: invalid_duration\n      negative: false";
    let values: &[Option<&str>] = &[
        Some("P40Y"),
        Some("P2W"),
        Some("P1DT2H"),
        Some("PT1.5H"),
        Some("PT0,1S"),
        Some("P1Y,5M"),
        Some("P0D"),
        Some("P,2D"),
        Some("P,"),
        None,
        Some("-P18Y"),
        Some("P"),
        Some("P1DT"),
        Some("P1Y2W"),
        Some("P1.5Y2,3M"),
        Some("P 1Y"),
        Some(""),
        Some("PT"),
        Some("-P"),
        Some("P1M2Y"),
        Some("PT1S1H"),
        Some("P1D1H"),
        Some("P1Y\n"),
    ];
    assert_eq!(
        failing(leaf, values),
        [10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22]
    );

    let leaf = "name: DTC\n      operator: invalid_duration\n      negative: true";
    let values: &[Option<&str>] = &[
        Some("-P2M"),
        Some("-PT1H"),
        Some("-P1.5D"),
        Some("P2W"),
        None,
        Some("-P2"),
        Some("P-1D"),
        Some("-2W"),
        Some("--P1D"),
        Some("-PT"),
        Some("-P 1Y"),
    ];
    assert_eq!(failing(leaf, values), [5, 6, 7, 8, 9, 10]);
}

#[test]
fn invalid_date_interval_matrix() {
    let leaf = "name: DTC\n      operator: invalid_date_interval";
    let values: &[Option<&str>] = &[
        Some("2013-12-15T10:00/2013-12-15T20:00"),
        Some("2013-12-15T10:00/P2D"),
        Some("P2W/2013-12-15T10:00"),
        Some("2023-01/2023-02"),
        Some("2023-01-02/2023-01-01"),
        Some("P2D/P1D"),
        Some("2023-01-01/-P1D"),
        Some("2023-01-01/"),
        Some("/2023-01-01"),
        Some("2023-01-01/2023-02-30"),
        Some("2003---15/P1D"),
        Some("2003-12-15T-:15/P1D"),
        Some("2023-01-01 /2023-01-02"),
        None,
        Some(""),
        Some("2013-12-15T10:00/P2D/2013-12-15T12:00"),
        Some("2013-12-15T10:00/P 1D"),
        Some("2013-12-15T10:00 /P2D"),
        Some("2013-12-15T10:00/P2D "),
        Some("2013-12-15/2013-12-16\n"),
        Some("2013-12-15T10:00/P"),
    ];
    assert_eq!(
        failing(leaf, values),
        [5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20]
    );
}

#[test]
fn interval_endpoint_date_grammar() {
    let leaf = "name: DTC\n      operator: invalid_date_interval";
    let values: &[Option<&str>] = &[
        Some("2023--/P1D"),
        Some("2023-01--/P1D"),
        Some("-1234/P1D"),
        Some("-1234-05/P1D"),
        Some("2023/P1D"),
        Some("2024-02-29/P1D"),
        Some("2013-12-15T10:00+0900/P2D"),
        Some("2013-12-15T10:00:30.5Z/P2D"),
        Some("2013-12-15T10:00.5/P2D"),
        Some("2023-02-29/P1D"),
        Some("-1234-05-15/P1D"),
        Some("2023-01-01T24:00/P1D"),
        Some("2023-01-01T10:60/P1D"),
        Some("2023-01-01T10:30:60/P1D"),
        Some("2023-13-01/P1D"),
        Some("2023-01-32/P1D"),
        Some("2023-01-/P1D"),
        Some("2023-/P1D"),
        Some("P1D/2023-01-01T10:00+09:60"),
        Some("2013-12-15T10:00+9:00/P2D"),
    ];
    assert_eq!(
        failing(leaf, values),
        [9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19]
    );
}

#[test]
fn large_utf8_inputs() {
    let leaf = "name: DTC\n      operator: invalid_date_interval";
    let report = eval(
        &leaf_rule(leaf),
        &table(
            schema(&[("DTC", DataType::LargeUtf8, true)]),
            vec![(
                "DTC",
                large_utf8(&[Some("2013-12-15T10:00/P2D"), Some("P1D/P2D"), None]),
            )],
        ),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [1, 2]);

    let leaf = "name: DTC\n      operator: invalid_duration\n      negative: false";
    let report = eval(
        &leaf_rule(leaf),
        &table(
            schema(&[("DTC", DataType::LargeUtf8, true)]),
            vec![("DTC", large_utf8(&[Some("P40Y"), Some("-P18Y"), None]))],
        ),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [1]);
}

#[test]
fn preflight_typed_inputs() {
    let empty = one_column("DTC", &[]);
    for leaf in [
        "name: DTC\n      operator: invalid_date_interval",
        "name: DTC\n      operator: invalid_duration\n      negative: false",
    ] {
        let report = eval(&leaf_rule(leaf), &empty);
        assert_eq!(report.status(), ExecutionStatus::Succeeded, "{leaf}");
        assert_eq!(report.outcome(), Some(CheckOutcome::Skip), "{leaf}");
    }

    // An absent target column is not an error: the rows skip.
    let report = eval(
        &leaf_rule("name: MISSING\n      operator: invalid_date_interval"),
        &empty,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert!(report.record_findings().is_empty());

    let report = eval(
        &leaf_rule("name: DTC\n      operator: invalid_duration\n      negative: false"),
        &table(
            schema(&[("DTC", DataType::Int64, true)]),
            vec![("DTC", int64(&[]))],
        ),
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert!(report.diagnostic().unwrap().message.contains("DTC"));
}

#[test]
fn value_true_equivalent_to_omitted() {
    let values: &[Option<&str>] = &[Some("P1D/2023-01-01"), Some("2023-01-01"), None];
    let cases: &[(&str, &[usize])] = &[
        ("name: DTC\n      operator: invalid_date_interval", &[1, 2]),
        (
            "name: DTC\n      operator: invalid_date_interval\n      value: true",
            &[1, 2],
        ),
        (
            "name: DTC\n      operator: invalid_duration\n      negative: false",
            &[0, 1],
        ),
        (
            "name: DTC\n      operator: invalid_duration\n      negative: false\n      value: true",
            &[0, 1],
        ),
    ];
    for (leaf, expected) in cases {
        let report = eval(&leaf_rule(leaf), &one_column("DTC", values));
        assert_eq!(report.status(), ExecutionStatus::Succeeded, "{leaf}");
        assert_eq!(origins(&report), *expected, "{leaf}");
    }
}

#[test]
fn malformed_leaves_reject_before_loading() {
    let calls = std::cell::Cell::new(0);
    let batches: Vec<RecordBatch> = Vec::new();
    let run = |leaf: &str| -> (ExecutionStatus, Option<String>, Option<String>) {
        let report = evaluate_yaml_loader(
            &leaf_rule(leaf),
            "ds",
            None,
            None,
            &Budget::default(),
            || {
                calls.set(calls.get() + 1);
                Ok::<_, std::convert::Infallible>(batches.as_slice())
            },
        )
        .unwrap();
        let diagnostic = report.diagnostic();
        (
            report.status(),
            diagnostic.map(|d| d.code.to_string()),
            diagnostic.and_then(|d| d.path.clone()),
        )
    };
    let run_position = |leaf: &str| -> (usize, usize) {
        let report = evaluate_yaml_loader(
            &leaf_rule(leaf),
            "ds",
            None,
            None,
            &Budget::default(),
            || {
                calls.set(calls.get() + 1);
                Ok::<_, std::convert::Infallible>(batches.as_slice())
            },
        )
        .unwrap();
        let diagnostic = report.diagnostic().expect("a diagnostic");
        (
            diagnostic.line.expect("a line"),
            diagnostic.column.expect("a column"),
        )
    };

    for (leaf, path) in [
        (
            "operator: invalid_duration\n      negative: false",
            "Check.all[0]",
        ),
        ("operator: invalid_date_interval", "Check.all[0]"),
        (
            "name: DTC\n      operator: invalid_duration",
            "Check.all[0]",
        ),
        (
            "name: DTC\n      operator: invalid_duration\n      negative: 5",
            "Check.all[0].negative",
        ),
        (
            "name: DTC\n      operator: invalid_duration\n      negative: 'false'",
            "Check.all[0].negative",
        ),
        (
            "name: DTC\n      operator: invalid_duration\n      negative: $negative",
            "Check.all[0].negative",
        ),
        // Undefined operation references in `name` are malformed for
        // these column-only leaves: they are invalid at `.name`, not
        // unsupported reference forms.
        (
            "name: $dtc\n      operator: invalid_duration\n      negative: false",
            "Check.all[0].name",
        ),
        (
            "name: $dtc\n      operator: invalid_date_interval",
            "Check.all[0].name",
        ),
        (
            "name: $\n      operator: invalid_duration\n      negative: false",
            "Check.all[0].name",
        ),
        (
            "name: $\n      operator: invalid_date_interval",
            "Check.all[0].name",
        ),
        (
            "name: DTC\n      operator: invalid_date_interval\n      value: 'true'",
            "Check.all[0].value",
        ),
        (
            "name: DTC\n      operator: invalid_date_interval\n      value: 5",
            "Check.all[0].value",
        ),
        (
            "name: DTC\n      operator: invalid_date_interval\n      value: [A]",
            "Check.all[0].value",
        ),
        (
            "name: lowercase\n      operator: invalid_duration\n      negative: false",
            "Check.all[0].name",
        ),
        (
            "name: DM.X\n      operator: invalid_date_interval",
            "Check.all[0].name",
        ),
    ] {
        let (status, code, actual_path) = run(leaf);
        assert_eq!(status, ExecutionStatus::Error, "{leaf}");
        assert_eq!(code.as_deref(), Some("invalid_definition"), "{leaf}");
        assert_eq!(actual_path.as_deref(), Some(path), "{leaf}");
    }

    let (line, column) =
        run_position("name: DTC\n      operator: invalid_date_interval\n      value: 'true'");
    assert!(line >= 1 && column >= 1);

    let (line, column) =
        run_position("name: DTC\n      operator: invalid_duration\n      negative: 'x'");
    assert!(line >= 1 && column >= 1);

    assert_eq!(calls.get(), 0, "no malformed leaf loads a table");
}

/// Recognized-but-unadopted operand forms stay unsupported rather
/// than malformed. These are the legacy unsupported cases retained
/// for the typed-entry contract; the current decoder gaps are
/// reported separately when this test fails.
#[test]
fn unadopted_operand_forms_are_unsupported() {
    let calls = std::cell::Cell::new(0);
    let batches: Vec<RecordBatch> = Vec::new();
    let run = |yaml: &str| -> (ExecutionStatus, Option<String>, Option<String>) {
        let report = evaluate_yaml_loader(yaml, "ds", None, None, &Budget::default(), || {
            calls.set(calls.get() + 1);
            Ok::<_, std::convert::Infallible>(batches.as_slice())
        })
        .unwrap();
        let diagnostic = report.diagnostic();
        (
            report.status(),
            diagnostic.map(|d| d.code.to_string()),
            diagnostic.and_then(|d| d.path.clone()),
        )
    };
    let with_dtc_operation = |leaf: &str| {
        leaf_rule(leaf).replacen(
            "Check:\n",
            "Operations:\n  - id: $dtc\n    operator: min_date\n    name: DTC\nCheck:\n",
            1,
        )
    };

    for (yaml, path) in [
        // A defined, valid text-scalar reference is well formed, but
        // duration/interval leaves do not yet consume operation names.
        (
            with_dtc_operation(
                "name: $dtc\n      operator: invalid_duration\n      negative: false",
            ),
            "Check.all[0].name",
        ),
        (
            with_dtc_operation("name: $dtc\n      operator: invalid_date_interval"),
            "Check.all[0].name",
        ),
        (
            leaf_rule("name: DTC\n      operator: invalid_date_interval\n      value: false"),
            "Check.all[0].value",
        ),
        (
            leaf_rule("name: DTC\n      operator: invalid_date_interval\n      negative: false"),
            "Check.all[0].negative",
        ),
        (
            leaf_rule(
                "name: DTC\n      operator: invalid_date_interval\n      value_is_literal: true",
            ),
            "Check.all[0].value_is_literal",
        ),
        (
            leaf_rule(
                "name: DTC\n      operator: invalid_date_interval\n      date_component: year",
            ),
            "Check.all[0].date_component",
        ),
    ] {
        let (status, code, actual_path) = run(&yaml);
        assert_eq!(status, ExecutionStatus::Unsupported, "{yaml}");
        assert_eq!(code.as_deref(), Some("unsupported_definition"), "{yaml}");
        assert_eq!(actual_path.as_deref(), Some(path), "{yaml}");
    }

    assert_eq!(calls.get(), 0, "no unsupported leaf loads a table");
}

#[test]
fn qualified_right_leaf_binds_to_match() {
    use core_rs::{DatasetEntry, evaluate_rule_on_submission};
    use std::collections::HashMap;

    let leaf = "name: DM.DUR\n      operator: invalid_date_interval";
    let yaml = leaf_rule(leaf).replacen(
        "Sensitivity: Record\n",
        "Sensitivity: Record\nMatch Datasets:\n  - Keys:\n      - USUBJID\n    Name: DM\n",
        1,
    );
    let ds_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("DTC", DataType::Utf8, true),
    ]);
    let dm_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("DUR", DataType::Utf8, true),
    ]);
    let mut tables = HashMap::new();
    tables.insert(
        "ds".to_string(),
        table(
            ds_schema,
            vec![
                ("USUBJID", utf8(&[Some("S1"), Some("S2"), Some("S3")])),
                (
                    "DTC",
                    utf8(&[Some("2024-01-16"), Some("2024-01-14"), Some("2024-01-15")]),
                ),
            ],
        ),
    );
    tables.insert(
        "dm".to_string(),
        table(
            dm_schema,
            vec![
                ("USUBJID", utf8(&[Some("S1"), Some("S2"), Some("S3")])),
                (
                    "DUR",
                    utf8(&[Some("2023-01-01/P2D"), Some("P1D"), Some("P2W/2023-01-01")]),
                ),
            ],
        ),
    );
    let entries = [
        DatasetEntry::new("ds").with_domain("DS"),
        DatasetEntry::new("dm").with_name("DM").with_domain("DM"),
    ];
    let submission = evaluate_rule_on_submission(&yaml, &entries, &Budget::default(), |id| {
        Ok::<_, String>(tables.get(id).cloned())
    })
    .unwrap();
    let report = select(submission, "ds");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let pairs: Vec<(usize, Option<usize>)> = report
        .record_findings()
        .iter()
        .map(|finding| {
            (
                finding.origin().global_row,
                finding
                    .matched_origin()
                    .map(|(_, origin)| origin.global_row),
            )
        })
        .collect();
    assert_eq!(pairs, [(1, Some(1))]);
}

#[test]
fn invalid_duration() {
    let schema = schema(&[
        ("TSPARMCD", DataType::Utf8, true),
        ("TSVAL", DataType::Utf8, true),
    ]);
    let batches = vec![
        batch(
            schema.clone(),
            vec![
                (
                    "TSPARMCD",
                    utf8(&[
                        Some("AGEMIN"),
                        Some("AGEMIN"),
                        Some("AGEMIN"),
                        Some("AGEMIN"),
                    ]),
                ),
                (
                    "TSVAL",
                    utf8(&[
                        Some("04/01/2015"),
                        Some("100"),
                        Some("string"),
                        Some("-P18Y"),
                    ]),
                ),
            ],
        ),
        batch(
            schema,
            vec![
                (
                    "TSPARMCD",
                    utf8(&[
                        Some("AGEMIN"),
                        Some("AGEMIN"),
                        Some("AGEMAX"),
                        Some("DCUTDTC"),
                    ]),
                ),
                (
                    "TSVAL",
                    utf8(&[Some("P40Y"), None, Some("-P1D"), Some("44532")]),
                ),
            ],
        ),
    ];
    let report = evaluate_yaml(
        POSITIVE_DURATION_FORMAT_RULE,
        "ts.xpt",
        &batches,
        "TS",
        "TRIAL DESIGN",
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    let rows: Vec<(usize, usize, usize)> = findings
        .iter()
        .map(|f| {
            let origin = f.origin();
            (
                origin.batch_ordinal,
                origin.row_in_batch,
                origin.global_row + 1,
            )
        })
        .collect();
    assert_eq!(rows, [(0, 0, 1), (0, 1, 2), (0, 2, 3), (0, 3, 4)]);
    let pairs: Vec<(&OutputValue, &OutputValue)> = findings
        .iter()
        .map(|f| {
            let tsval = f
                .values()
                .iter()
                .find(|v| v.name() == "TSVAL")
                .map(|v| v.value())
                .expect("TSVAL output");
            let tsparmcd = f
                .values()
                .iter()
                .find(|v| v.name() == "TSPARMCD")
                .map(|v| v.value())
                .expect("TSPARMCD output");
            (tsval, tsparmcd)
        })
        .collect();
    assert_eq!(
        pairs,
        [
            (
                &OutputValue::Text("04/01/2015".to_string()),
                &OutputValue::Text("AGEMIN".to_string()),
            ),
            (
                &OutputValue::Text("100".to_string()),
                &OutputValue::Text("AGEMIN".to_string()),
            ),
            (
                &OutputValue::Text("string".to_string()),
                &OutputValue::Text("AGEMIN".to_string()),
            ),
            (
                &OutputValue::Text("-P18Y".to_string()),
                &OutputValue::Text("AGEMIN".to_string()),
            ),
        ]
    );

    let report = evaluate_yaml(
        POSITIVE_DURATION_FORMAT_RULE,
        "ts.xpt",
        &batches[1..],
        "TS",
        "TRIAL DESIGN",
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.record_findings().is_empty());
}

#[test]
fn negative_sheet() {
    let values: &[Option<&str>] = &[
        Some("-P2"),
        Some("-2W"),
        Some("2013-12-15T10:00"),
        Some("2013-12-15T10:00/-P2"),
        Some("2W/2013-12-15T10:00"),
        Some("-P2/4W"),
    ];
    let report = evaluate_yaml(
        EVALUATION_INTERVAL_FORMAT_RULE,
        "qs.xpt",
        &one_column("QSEVLINT", values),
        "QS",
        None,
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    let rows: Vec<usize> = findings.iter().map(|f| f.origin().global_row + 1).collect();
    assert_eq!(rows, [1, 2, 3, 4, 5, 6]);
    let evlint: Vec<&OutputValue> = findings
        .iter()
        .map(|f| {
            f.values()
                .iter()
                .find(|v| v.name() == "QSEVLINT")
                .map(|v| v.value())
                .expect("QSEVLINT output")
        })
        .collect();
    assert_eq!(
        evlint,
        [
            &OutputValue::Text("-P2".to_string()),
            &OutputValue::Text("-2W".to_string()),
            &OutputValue::Text("2013-12-15T10:00".to_string()),
            &OutputValue::Text("2013-12-15T10:00/-P2".to_string()),
            &OutputValue::Text("2W/2013-12-15T10:00".to_string()),
            &OutputValue::Text("-P2/4W".to_string()),
        ]
    );
}

#[test]
fn positive_sheet() {
    let values: &[Option<&str>] = &[
        Some("-P2M"),
        Some("P2W"),
        Some("2013-12-15T10:00/2013-12-15T20:00"),
        Some("2013-12-15T10:00/P2D"),
        Some("P2W/2013-12-15T10:00"),
        None,
    ];
    let report = evaluate_yaml(
        EVALUATION_INTERVAL_FORMAT_RULE,
        "qs.xpt",
        &one_column("QSEVLINT", values),
        "QS",
        None,
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.record_findings().is_empty());
}
