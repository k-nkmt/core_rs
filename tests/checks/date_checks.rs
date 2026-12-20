use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{Budget, CheckOutcome, ExecutionStatus, OutputValue};

const ISO_DATE_FORMAT_RULE: &str = include_str!("../fixtures/date/iso_date_format.yaml");
const DATE_ORDERING_CHECK_RULE: &str = include_str!("../fixtures/date/date_ordering_check.yaml");
const DEATH_DATE_CONSISTENCY_RULE: &str =
    include_str!("../fixtures/date/death_date_consistency.yaml");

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

fn ts_table(batches: &[(&[Option<&str>], &[Option<&str>])]) -> Vec<RecordBatch> {
    let schema = schema(&[
        ("TSPARMCD", DataType::Utf8, true),
        ("TSVAL", DataType::Utf8, true),
    ]);
    batches
        .iter()
        .map(|(parm, val)| {
            batch(
                schema.clone(),
                vec![("TSPARMCD", utf8(parm)), ("TSVAL", utf8(val))],
            )
        })
        .collect()
}

#[test]
fn invalid_date() {
    let batches = ts_table(&[
        (
            &[Some("DCUTDTC"), Some("DCUTDTC"), Some("AGEMAX")],
            &[Some("2023-02-30"), Some("2023-02-25"), Some("99")],
        ),
        (
            &[Some("DCUTDTC"), Some("DCUTDTC"), Some("DCUTDTC")],
            &[
                Some("2023-01-32"),
                Some("2023-04-31"),
                Some("2023-02-28T09:11"),
            ],
        ),
        (
            &[Some("DCUTDTC"), Some("DCUTDTC"), Some("DCUTDTC")],
            &[Some("2023-00-00"), Some("DATE"), None],
        ),
        (
            &[Some("DCUTDTC"), Some("DCUTDTC")],
            &[Some(""), Some("2003-12/2004-01")],
        ),
    ]);
    let report = evaluate_yaml(
        ISO_DATE_FORMAT_RULE,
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
    assert_eq!(
        rows,
        [
            (0, 0, 1),
            (1, 0, 4),
            (1, 1, 5),
            (2, 0, 7),
            (2, 1, 8),
            (2, 2, 9),
            (3, 0, 10),
        ]
    );
    let tsval: Vec<&OutputValue> = findings
        .iter()
        .map(|f| {
            f.values()
                .iter()
                .find(|v| v.name() == "TSVAL")
                .map(|v| v.value())
                .expect("TSVAL output")
        })
        .collect();
    assert_eq!(
        tsval,
        [
            &OutputValue::Text("2023-02-30".to_string()),
            &OutputValue::Text("2023-01-32".to_string()),
            &OutputValue::Text("2023-04-31".to_string()),
            &OutputValue::Text("2023-00-00".to_string()),
            &OutputValue::Text("DATE".to_string()),
            &OutputValue::Null,
            &OutputValue::Text(String::new()),
        ]
    );
}

#[test]
fn date_greater_than() {
    let schema = schema(&[
        ("RFICDTC", DataType::Utf8, true),
        ("RFXSTDTC", DataType::Utf8, true),
    ]);
    let batches = vec![
        batch(
            schema.clone(),
            vec![
                (
                    "RFICDTC",
                    utf8(&[Some("2019-03-20"), Some("2018-02-20T09:41")]),
                ),
                (
                    "RFXSTDTC",
                    utf8(&[Some("2018-02-20T09:40"), Some("2018-02-20T09:40")]),
                ),
            ],
        ),
        batch(
            schema,
            vec![
                (
                    "RFICDTC",
                    utf8(&[Some("2018-02-21T09:50"), Some("2018-02-20T8:00")]),
                ),
                ("RFXSTDTC", utf8(&[Some("2018-02-20"), Some("2018-02-20")])),
            ],
        ),
    ];
    let report = evaluate_yaml(
        DATE_ORDERING_CHECK_RULE,
        "dm.xpt",
        &batches,
        "DM",
        "SPECIAL PURPOSE",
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
    assert_eq!(rows, [(0, 0, 1), (0, 1, 2), (1, 0, 3)]);
    let pairs: Vec<(&OutputValue, &OutputValue)> = findings
        .iter()
        .map(|f| {
            let left = f
                .values()
                .iter()
                .find(|v| v.name() == "RFICDTC")
                .map(|v| v.value())
                .expect("RFICDTC output");
            let right = f
                .values()
                .iter()
                .find(|v| v.name() == "RFXSTDTC")
                .map(|v| v.value())
                .expect("RFXSTDTC output");
            (left, right)
        })
        .collect();
    assert_eq!(
        pairs,
        [
            (
                &OutputValue::Text("2019-03-20".to_string()),
                &OutputValue::Text("2018-02-20T09:40".to_string()),
            ),
            (
                &OutputValue::Text("2018-02-20T09:41".to_string()),
                &OutputValue::Text("2018-02-20T09:40".to_string()),
            ),
            (
                &OutputValue::Text("2018-02-21T09:50".to_string()),
                &OutputValue::Text("2018-02-20".to_string()),
            ),
        ]
    );
}

#[test]
fn match_date_not_equal_to() {
    use core_rs::{DatasetEntry, evaluate_rule_on_submission};
    use std::collections::HashMap;

    let ds_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("DSDECOD", DataType::Utf8, true),
        ("DSSTDTC", DataType::Utf8, true),
    ]);
    let ds_batches = table(
        ds_schema,
        vec![
            (
                "USUBJID",
                utf8(&[Some("S1"), Some("S2"), Some("S3"), Some("S4")]),
            ),
            (
                "DSDECOD",
                utf8(&[Some("DEATH"), Some("DEATH"), Some("ALIVE"), Some("DEATH")]),
            ),
            (
                "DSSTDTC",
                utf8(&[
                    Some("2019-03-04"),
                    Some("2019-03-04"),
                    Some("2019-03-04"),
                    Some("2019-03-04"),
                ]),
            ),
        ],
    );
    let dm_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("DTHDTC", DataType::Utf8, true),
    ]);
    let dm_batches = table(
        dm_schema,
        vec![
            (
                "USUBJID",
                utf8(&[Some("S1"), Some("S2"), Some("S3"), Some("S4")]),
            ),
            (
                "DTHDTC",
                utf8(&[
                    Some("2019-03-04T10:30"),
                    Some("2019-03-05T10:30"),
                    Some("2019-03-04T10:30"),
                    Some("2019-03-04T10:30"),
                ]),
            ),
        ],
    );

    let entries = [
        DatasetEntry::new("ds.xpt")
            .with_domain("DS")
            .with_class("EVENTS"),
        DatasetEntry::new("dm.xpt")
            .with_name("DM")
            .with_domain("DM"),
    ];
    let mut tables = HashMap::new();
    tables.insert("ds.xpt".to_string(), ds_batches);
    tables.insert("dm.xpt".to_string(), dm_batches);
    let submission = evaluate_rule_on_submission(
        DEATH_DATE_CONSISTENCY_RULE,
        &entries,
        &Budget::default(),
        |id| Ok::<_, String>(tables.get(id).cloned()),
    )
    .unwrap();
    let report = select(submission, "ds.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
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

fn leaf_rule(leaf_yaml: &str) -> String {
    rule(&format!("  all:\n    - {leaf_yaml}"), &[])
}

fn one_column(name: &str, values: &[Option<&str>]) -> Vec<RecordBatch> {
    table(
        schema(&[(name, DataType::Utf8, true)]),
        vec![(name, utf8(values))],
    )
}

fn pair_table(
    left: (&str, DataType, arrow_array::ArrayRef),
    right: (&str, DataType, arrow_array::ArrayRef),
) -> Vec<RecordBatch> {
    let schema = schema(&[(left.0, left.1, true), (right.0, right.1, true)]);
    table(schema, vec![(left.0, left.2), (right.0, right.2)])
}

fn failing(leaf_yaml: &str, values: &[Option<&str>]) -> Vec<usize> {
    let report = eval(&leaf_rule(leaf_yaml), &one_column("DTC", values));
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    origins(&report)
}

#[test]
fn validity_operators() {
    let values: &[Option<&str>] = &[
        Some("2024-02-29"),
        Some("2023-02-29"),
        Some("20240101"),
        Some("2003---15"),
        Some("2003-12-15T-:15"),
        Some("--12-15"),
        Some("2003-12/2004-01"),
        Some("2023-02-28T-:60"),
        None,
        Some(""),
        Some("2024"),
        Some("2024-02"),
        Some("2013----14"),
        Some("2021"),
    ];
    assert_eq!(
        failing("name: DTC\n      operator: invalid_date", values),
        [1, 2, 7, 8, 9]
    );
    assert_eq!(
        failing("name: DTC\n      operator: is_complete_date", values),
        [0, 2]
    );
    assert_eq!(
        failing("name: DTC\n      operator: is_incomplete_date", values),
        [1, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13]
    );
}

#[test]
fn comparison_boundaries_against_a_literal() {
    let left_values = [
        Some("2024-01-15"),
        Some("2024-01-16"),
        Some("2024-01-14"),
        Some("2024-01"),
        Some("invalid"),
        None,
    ];
    let cases: &[(&str, &[usize])] = &[
        ("date_equal_to", &[0, 3]),
        ("date_not_equal_to", &[1, 2, 4, 5]),
        ("date_less_than", &[2]),
        ("date_less_than_or_equal_to", &[0, 2, 3]),
        ("date_greater_than", &[1]),
        ("date_greater_than_or_equal_to", &[0, 1, 3]),
    ];
    for (operator, expected) in cases {
        let leaf = format!("name: DTC\n      operator: {operator}\n      value: '2024-01-15'");
        assert_eq!(failing(&leaf, &left_values), *expected, "{operator}");
    }
}

#[test]
fn missing_and_invalid_operands() {
    let left_values = [
        None,
        Some(""),
        Some("invalid"),
        None,
        Some(""),
        Some("invalid"),
    ];
    let right_values = [
        Some("2024-01-15"),
        Some("2024-01-15"),
        Some("2024-01-15"),
        None,
        Some(""),
        Some("invalid"),
    ];
    let cases: &[(&str, &[usize])] = &[
        ("date_equal_to", &[]),
        ("date_not_equal_to", &[0, 1, 2, 5]),
        ("date_less_than", &[]),
        ("date_less_than_or_equal_to", &[]),
        ("date_greater_than", &[]),
        ("date_greater_than_or_equal_to", &[]),
    ];
    for (operator, expected) in cases {
        let leaf = format!("name: LEFT\n      operator: {operator}\n      value: RIGHT");
        let report = eval(
            &leaf_rule(&leaf),
            &pair_table(
                ("LEFT", DataType::Utf8, utf8(&left_values)),
                ("RIGHT", DataType::Utf8, utf8(&right_values)),
            ),
        );
        assert_eq!(report.status(), ExecutionStatus::Succeeded, "{operator}");
        assert_eq!(origins(&report), *expected, "{operator}");
    }
}

#[test]
fn auto_common_precision() {
    for extra in ["", "      date_component: auto\n"] {
        let leaf =
            format!("name: LEFT\n      operator: date_equal_to\n      value: RIGHT\n{extra}");
        let report = eval(
            &leaf_rule(&leaf),
            &pair_table(
                (
                    "LEFT",
                    DataType::Utf8,
                    utf8(&[
                        Some("2024-02-15"),
                        Some("2024-02"),
                        Some("2024-02-15T10:30"),
                        Some("2018-09-04"),
                    ]),
                ),
                (
                    "RIGHT",
                    DataType::Utf8,
                    utf8(&[
                        Some("2024-02-15T10:30:01"),
                        Some("2024-02-20"),
                        Some("2024-02-15"),
                        Some("2018-09"),
                    ]),
                ),
            ),
        );
        assert_eq!(report.status(), ExecutionStatus::Succeeded, "{extra:?}");
        assert_eq!(origins(&report), [0, 1, 2, 3], "{extra:?}");
    }
    let leaf = "name: LEFT\n      operator: date_not_equal_to\n      value: RIGHT";
    let report = eval(
        &leaf_rule(leaf),
        &pair_table(
            ("LEFT", DataType::Utf8, utf8(&[Some("2018-09-04")])),
            ("RIGHT", DataType::Utf8, utf8(&[Some("2018-09")])),
        ),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [] as [usize; 0]);
}

#[test]
fn explicit_components() {
    let cases: &[(&str, &[Option<&str>], &[Option<&str>], &[usize])] = &[
        (
            "date_component: year\n      value: RIGHT\n      operator: date_greater_than",
            &[Some("2025-01-01"), Some("2024-12-31")],
            &[Some("2024-06-30"), Some("2024-01-01")],
            &[0],
        ),
        (
            "date_component: microsecond\n      value: RIGHT\n      operator: date_less_than",
            &[Some("2024-01-01T00:00:00.5"), Some("2024-01-01T00:00:00.6")],
            &[Some("2024-01-01T00:00:00.6"), Some("2024-01-01T00:00:00.5")],
            &[0],
        ),
        (
            "date_component: day\n      value: RIGHT\n      operator: date_less_than",
            &[Some("2024-02"), Some("2024-02-16")],
            &[Some("2024-02-15"), Some("2024-02-15")],
            &[0],
        ),
        (
            "date_component: hour\n      value: RIGHT\n      operator: date_equal_to",
            &[Some("2024-02-15"), Some("2024-02-15T08")],
            &[Some("2024-02-15T00:30"), Some("2024-02-15T08:59")],
            &[0, 1],
        ),
    ];
    for (tail, left_values, right_values, expected) in cases {
        let leaf = format!("name: LEFT\n      {tail}");
        let report = eval(
            &leaf_rule(&leaf),
            &pair_table(
                ("LEFT", DataType::Utf8, utf8(left_values)),
                ("RIGHT", DataType::Utf8, utf8(right_values)),
            ),
        );
        assert_eq!(report.status(), ExecutionStatus::Succeeded, "{tail}");
        assert_eq!(origins(&report), *expected, "{tail}");
    }
}

#[test]
fn utc_normalization() {
    let left_values = [
        Some("2024-02-01T00:00+09:00"),
        Some("2024-02-01T00:00+09:00"),
        Some("2024-02-01T00:00+09:00"),
    ];
    let right_values = [
        Some("2024-01-31T15:00Z"),
        Some("2024-01-31T15:00"),
        Some("2024-01-31T15:01"),
    ];
    let leaf = "name: LEFT\n      operator: date_equal_to\n      value: RIGHT";
    let report = eval(
        &leaf_rule(leaf),
        &pair_table(
            ("LEFT", DataType::Utf8, utf8(&left_values)),
            ("RIGHT", DataType::Utf8, utf8(&right_values)),
        ),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 1]);
}

#[test]
fn no_year_precision_passes() {
    let left_values = [
        Some("--12-15"),
        Some("--12-15"),
        Some("2023-02-31/2023-03-01"),
    ];
    let right_values = [Some("--12-15"), Some("2024-12-15"), Some("--12-15")];
    for operator in ["date_equal_to", "date_not_equal_to", "date_less_than"] {
        let leaf = format!("name: LEFT\n      operator: {operator}\n      value: RIGHT");
        let report = eval(
            &leaf_rule(&leaf),
            &pair_table(
                ("LEFT", DataType::Utf8, utf8(&left_values)),
                ("RIGHT", DataType::Utf8, utf8(&right_values)),
            ),
        );
        assert_eq!(report.status(), ExecutionStatus::Succeeded, "{operator}");
        assert_eq!(origins(&report), [] as [usize; 0], "{operator}");
    }
}

#[test]
fn uncertain_dates_convert_with_defaults() {
    let left_values = [
        Some("2003---15"),
        Some("2003-12-15T-:15"),
        Some("2003---15"),
    ];
    let right_values = [
        Some("2003-01-15"),
        Some("2003-12-15T00:15"),
        Some("2004-01-01"),
    ];
    let leaf = "name: LEFT\n      operator: date_equal_to\n      value: RIGHT";
    let report = eval(
        &leaf_rule(leaf),
        &pair_table(
            ("LEFT", DataType::Utf8, utf8(&left_values)),
            ("RIGHT", DataType::Utf8, utf8(&right_values)),
        ),
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic().map(|d| (&d.code, &d.message))
    );
    assert_eq!(origins(&report), [0, 1]);
}

#[test]
fn literal_inference_and_flag() {
    let leaf = "name: DTC\n      operator: date_greater_than\n      value: 2003-12-15";
    let report = eval(
        &leaf_rule(leaf),
        &one_column(
            "DTC",
            &[Some("2003-12-16"), Some("2003-12-15"), Some("2003-12-14")],
        ),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0]);

    let leaf = "name: DTC\n      operator: date_greater_than\n      value: RIGHT";
    let report = eval(
        &leaf_rule(leaf),
        &pair_table(
            (
                "DTC",
                DataType::Utf8,
                utf8(&[Some("2003-12-16"), Some("2003-12-14")]),
            ),
            (
                "RIGHT",
                DataType::Utf8,
                utf8(&[Some("2003-12-15"), Some("2003-12-15")]),
            ),
        ),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0]);

    let leaf = "name: DTC\n      operator: date_greater_than\n      value: 2003-12-15\n      value_is_literal: true";
    let report = eval(
        &leaf_rule(leaf),
        &one_column(
            "DTC",
            &[Some("2003-12-16"), Some("2003-12-15"), Some("2003-12-14")],
        ),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0]);

    let leaf = "name: DTC\n      operator: date_greater_than\n      value: RIGHT\n      value_is_literal: true";
    let report = eval(&leaf_rule(leaf), &one_column("DTC", &[Some("2003-12-16")]));
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Check.all[0].value")
    );
}

#[test]
fn large_utf8_operands() {
    let left_values = [Some("2024-01-16"), Some("2024-01-15")];
    let right_values = [Some("2024-01-15"), Some("2024-01-15")];
    let report = eval(
        &leaf_rule("name: LEFT\n      operator: date_greater_than\n      value: RIGHT"),
        &pair_table(
            ("LEFT", DataType::LargeUtf8, large_utf8(&left_values)),
            ("RIGHT", DataType::Utf8, utf8(&right_values)),
        ),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0]);
}

#[test]
fn preflight_typed_inputs() {
    let empty = one_column("DTC", &[]);
    let report = eval(
        &leaf_rule("name: DTC\n      operator: invalid_date"),
        &empty,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));

    let zero_pair = pair_table(
        ("LEFT", DataType::Utf8, utf8(&[])),
        ("RIGHT", DataType::Utf8, utf8(&[])),
    );
    let report = eval(
        &leaf_rule("name: LEFT\n      operator: date_equal_to\n      value: RIGHT"),
        &zero_pair,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));

    // An absent operand column is not an error: the rows skip.
    let report = eval(
        &leaf_rule("name: LEFT\n      operator: date_equal_to\n      value: MISSING"),
        &zero_pair,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert!(report.record_findings().is_empty());

    let schema = schema(&[
        ("LEFT", DataType::Utf8, true),
        ("RIGHT", DataType::Int64, true),
    ]);
    let report = eval(
        &leaf_rule("name: LEFT\n      operator: date_equal_to\n      value: RIGHT"),
        &table(schema, vec![("LEFT", utf8(&[])), ("RIGHT", int64(&[]))]),
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert!(report.diagnostic().unwrap().message.contains("RIGHT"));
}

#[test]
fn malformed_leaves() {
    let calls = std::cell::Cell::new(0);
    let batches: Vec<RecordBatch> = Vec::new();
    let run = |leaf: &str| -> (ExecutionStatus, Option<String>) {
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
        (
            report.status(),
            report.diagnostic().and_then(|d| d.path.clone()),
        )
    };

    let (status, path) = run("operator: invalid_date");
    assert_eq!(status, ExecutionStatus::Error);
    assert_eq!(path.as_deref(), Some("Check.all[0]"));

    let (status, path) = run("name: DTC\n      operator: date_equal_to");
    assert_eq!(status, ExecutionStatus::Error);
    assert_eq!(path.as_deref(), Some("Check.all[0]"));

    let (status, path) = run("name: DTC\n      operator: invalid_date\n      value: OTHER");
    assert_eq!(status, ExecutionStatus::Error);
    assert_eq!(path.as_deref(), Some("Check.all[0].value"));

    let (status, path) = run(
        "name: DTC\n      operator: date_equal_to\n      value: RIGHT\n      date_component: decade",
    );
    assert_eq!(status, ExecutionStatus::Error);
    assert_eq!(path.as_deref(), Some("Check.all[0].date_component"));

    let (status, path) = run("name: DTC\n      operator: date_equal_to\n      value: 2023-02-30");
    assert_eq!(status, ExecutionStatus::Error);
    assert_eq!(path.as_deref(), Some("Check.all[0].value"));

    let (status, path) = run("name: DTC\n      operator: date_equal_to\n      value: 2024");
    assert_eq!(status, ExecutionStatus::Error);
    assert_eq!(path.as_deref(), Some("Check.all[0].value"));

    let (status, path) = run("name: DTC\n      operator: date_equal_to\n      value: [A]");
    assert_eq!(status, ExecutionStatus::Error);
    assert_eq!(path.as_deref(), Some("Check.all[0].value"));

    let (status, path) = run(
        "name: DTC\n      operator: date_equal_to\n      value: RIGHT\n      value_is_literal: yes",
    );
    assert_eq!(status, ExecutionStatus::Error);
    assert_eq!(path.as_deref(), Some("Check.all[0].value_is_literal"));

    // An undefined `$id` is a definition error — the operand would
    // bind a `min_date`/`max_date` aggregate id.
    let (status, path) = run("name: DTC\n      operator: date_equal_to\n      value: $min_dtc");
    assert_eq!(status, ExecutionStatus::Error);
    assert_eq!(path.as_deref(), Some("Check.all[0].value"));

    let (status, path) = run(
        "name: DTC\n      operator: date_equal_to\n      value: $min_dtc\n      value_is_literal: true",
    );
    assert_eq!(status, ExecutionStatus::Unsupported);
    assert_eq!(path.as_deref(), Some("Check.all[0].value"));

    let (status, path) = run("name: $min_dtc\n      operator: invalid_date");
    assert_eq!(status, ExecutionStatus::Unsupported);
    assert_eq!(path.as_deref(), Some("Check.all[0].name"));

    let (status, path) =
        run("name: DTC\n      operator: is_complete_date\n      date_component: year");
    assert_eq!(status, ExecutionStatus::Error);
    assert_eq!(path.as_deref(), Some("Check.all[0].date_component"));

    let (status, path) = run(
        "name: DTC\n      operator: date_equal_to\n      value: RIGHT\n      value_is_literal: false",
    );
    assert_eq!(status, ExecutionStatus::Error);
    assert_eq!(path.as_deref(), Some("Check.all[0].value_is_literal"));

    let (status, path) = run(
        "name: DTC\n      operator: date_equal_to\n      value: 2003-12-15\n      value_is_literal: false",
    );
    assert_eq!(status, ExecutionStatus::Error);
    assert_eq!(path.as_deref(), Some("Check.all[0].value_is_literal"));

    assert_eq!(calls.get(), 0, "no leaf loads a table after rejection");
}

#[test]
fn nonconvertible_interval_is_a_runtime_error() {
    let schema = schema(&[("DTC", DataType::Utf8, true)]);
    let first = batch(schema.clone(), vec![("DTC", utf8(&[Some("2024-01-01")]))]);
    let second = batch(
        schema,
        vec![("DTC", utf8(&[Some("2023-02-31/2023-03-01")]))],
    );
    let batches = vec![first, second];
    let report = eval(
        &leaf_rule("name: DTC\n      operator: date_greater_than\n      value: 2003-12-15"),
        &batches,
    );
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(report.record_findings().is_empty());
    assert!(report.diagnostic().unwrap().message.contains("DTC"));
}

#[test]
fn double_dash_expansion() {
    let leaf = "name: --LEFT\n      operator: date_equal_to\n      value: --RIGHT";
    let report = evaluate_yaml(
        &leaf_rule(leaf).replacen(
            "Domains:\n    Include: [ALL]",
            "Domains:\n    Include: [DM]",
            1,
        ),
        "dm.xpt",
        &pair_table(
            (
                "DMLEFT",
                DataType::Utf8,
                utf8(&[Some("2024-01-15"), Some("2024-01-16")]),
            ),
            (
                "DMRIGHT",
                DataType::Utf8,
                utf8(&[Some("2024-01-15"), Some("2024-01-15")]),
            ),
        ),
        "DM",
        None,
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0]);
}

#[test]
fn qualified_right_operand_binds_to_match() {
    use core_rs::{DatasetEntry, evaluate_rule_on_submission};
    use std::collections::HashMap;

    let leaf = "name: DTC\n      operator: date_greater_than\n      value: DM.DTHDTC";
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
        ("DTHDTC", DataType::Utf8, true),
    ]);
    let mut tables = HashMap::new();
    tables.insert(
        "ds".to_string(),
        table(
            ds_schema,
            vec![
                ("USUBJID", utf8(&[Some("S1"), Some("S2")])),
                ("DTC", utf8(&[Some("2024-01-16"), Some("2024-01-14")])),
            ],
        ),
    );
    tables.insert(
        "dm".to_string(),
        table(
            dm_schema,
            vec![
                ("USUBJID", utf8(&[Some("S1"), Some("S2")])),
                ("DTHDTC", utf8(&[Some("2024-01-15"), Some("2024-01-15")])),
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
    assert_eq!(origins(&report), [0]);

    let qualified_leaf = "name: DM.DTHDTC\n      operator: date_less_than\n      value: DTC";
    let qualified_yaml = leaf_rule(qualified_leaf).replacen(
        "Sensitivity: Record\n",
        "Sensitivity: Record\nMatch Datasets:\n  - Keys:\n      - USUBJID\n    Name: DM\n",
        1,
    );
    let submission =
        evaluate_rule_on_submission(&qualified_yaml, &entries, &Budget::default(), |id| {
            Ok::<_, String>(tables.get(id).cloned())
        })
        .unwrap();
    let report = select(submission, "ds");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0]);
}

#[test]
fn all_group_dispatches_string_and_date_scans() {
    let report = eval(
        &rule(
            "  all:\n    - name: TAG\n      operator: starts_with\n      value: FLAG\n    - name: DTC\n      operator: date_greater_than\n      value: 2024-01-15",
            &[],
        ),
        &pair_table(
            (
                "TAG",
                DataType::Utf8,
                utf8(&[Some("FLAG-X"), Some("FLAG-Y"), Some("OTHER")]),
            ),
            (
                "DTC",
                DataType::Utf8,
                utf8(&[Some("2024-01-16"), Some("2024-01-14"), Some("2024-01-16")]),
            ),
        ),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0]);
}
