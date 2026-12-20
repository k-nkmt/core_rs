use crate::common::*;
use arrow_array::{ArrayRef, Int32Array, RecordBatch};
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, DatasetEntry, ExecutionStatus, OutputValue, evaluate_rule_on_submission,
};
use std::collections::HashMap;
use std::sync::Arc;

const ENUMERATED_COLUMN_CONSISTENCY_RULE: &str =
    include_str!("../fixtures/enumerated_columns/enumerated_column_consistency.yaml");

fn named_batch(columns: &[(&str, ArrayRef)]) -> RecordBatch {
    let fields: Vec<(&str, DataType, bool)> = columns
        .iter()
        .map(|(name, array)| (*name, array.data_type().clone(), true))
        .collect();
    batch(schema(&fields), columns.to_vec())
}

fn scope_all() -> String {
    "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n".to_string()
}

fn rule_with(check: &str, sensitivity: &str, outputs: &[&str], extra: &str) -> String {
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
         Sensitivity: {sensitivity}\n\
         {extra}\
         {scope}\
         Outcome:\n  Message: enumerated mismatch\n{outputs_yaml}\
         Check:\n{check}",
        scope = scope_all(),
    )
}

fn rule(check: &str, sensitivity: &str) -> String {
    rule_with(check, sensitivity, &[], "")
}

fn leaf_rule(leaf: &str) -> String {
    rule(&format!("  all:\n    - {leaf}"), "Record")
}

fn inconsistent_leaf() -> &'static str {
    "name: TSVAL\n      operator: inconsistent_enumerated_columns"
}

fn race_leaf() -> &'static str {
    "name: RACE\n      operator: not_in_enumerated_columns\n      \
     value: BLACK OR AFRICAN AMERICAN\n      value_is_literal: true"
}

fn eval(yaml: &str, batches: &[RecordBatch]) -> TestReport {
    evaluate_yaml(yaml, "ds", batches, None, None, &Budget::default())
}

fn origins(report: &core_rs::RuleReport) -> Vec<usize> {
    report
        .record_findings()
        .iter()
        .map(|f| f.origin().global_row)
        .collect()
}

fn i32_column(values: &[Option<i32>]) -> ArrayRef {
    Arc::new(Int32Array::from(values.to_vec()))
}

#[test]
fn spec_acceptance_rows_in_physical_order() {
    let batch = named_batch(&[
        (
            "TSVAL10",
            utf8(&[Some("DETAIL B"), Some("DETAIL C"), None, None, None]),
        ),
        (
            "TSVAL2",
            utf8(&[Some("DETAIL A"), None, Some("DETAIL D"), None, Some("")]),
        ),
        ("TSVALNF", utf8(&[None, None, None, Some("PINF"), None])),
        (
            "TSVAL",
            utf8(&[
                Some("OBJECTIVE A"),
                Some("OBJECTIVE B"),
                None,
                None,
                Some("OBJECTIVE E"),
            ]),
        ),
    ]);
    let report = eval(&leaf_rule(inconsistent_leaf()), &[batch]);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [1, 2]);
}

#[test]
fn published_yaml() {
    let make = |rows: &[(
        &str,
        &str,
        Option<&str>,
        Option<&str>,
        Option<&str>,
        Option<&str>,
    )]| {
        named_batch(&[
            (
                "TSGRPID",
                utf8(&rows.iter().map(|r| Some(r.0)).collect::<Vec<_>>()),
            ),
            (
                "TSPARMCD",
                utf8(&rows.iter().map(|r| Some(r.1)).collect::<Vec<_>>()),
            ),
            ("TSVAL", utf8(&rows.iter().map(|r| r.2).collect::<Vec<_>>())),
            (
                "TSVAL1",
                utf8(&rows.iter().map(|r| r.3).collect::<Vec<_>>()),
            ),
            (
                "TSVAL2",
                utf8(&rows.iter().map(|r| r.4).collect::<Vec<_>>()),
            ),
            (
                "TSVALNF",
                utf8(&rows.iter().map(|r| r.5).collect::<Vec<_>>()),
            ),
        ])
    };
    let batches = vec![
        make(&[
            ("G1", "P1", Some(""), Some("LONG"), None, None),
            ("G2", "P2", Some("A"), Some("B"), Some("C"), Some("NF")),
        ]),
        make(&[]),
        make(&[
            ("G3", "P3", Some("A"), Some(""), Some("L2"), None),
            ("G4", "P4", None, None, None, Some("PINF")),
            ("G5", "P5", None, Some("X"), None, None),
        ]),
    ];
    let report = evaluate_yaml(
        ENUMERATED_COLUMN_CONSISTENCY_RULE,
        "ts.xpt",
        &batches,
        "TS",
        "TRIAL DESIGN",
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    let places: Vec<(usize, usize, usize)> = findings
        .iter()
        .map(|f| {
            let origin = f.origin();
            (origin.batch_ordinal, origin.row_in_batch, origin.global_row)
        })
        .collect();
    assert_eq!(places, [(0, 0, 0), (2, 0, 2), (2, 2, 4)]);
    let projected: Vec<(&OutputValue, &OutputValue, &OutputValue)> = findings
        .iter()
        .map(|f| {
            let pick = |name: &str| {
                f.values()
                    .iter()
                    .find(|v| v.name() == name)
                    .map(|v| v.value())
                    .expect("output value")
            };
            (pick("TSGRPID"), pick("TSPARMCD"), pick("TSVAL"))
        })
        .collect();
    assert_eq!(
        projected,
        [
            (
                &OutputValue::Text("G1".to_string()),
                &OutputValue::Text("P1".to_string()),
                &OutputValue::Text(String::new()),
            ),
            (
                &OutputValue::Text("G3".to_string()),
                &OutputValue::Text("P3".to_string()),
                &OutputValue::Text("A".to_string()),
            ),
            (
                &OutputValue::Text("G5".to_string()),
                &OutputValue::Text("P5".to_string()),
                &OutputValue::Null,
            ),
        ]
    );
}

#[test]
fn membership() {
    let batch = named_batch(&[
        (
            "RACE",
            utf8(&[
                Some("MULTIPLE"),
                Some("MULTIPLE"),
                Some("BLACK OR AFRICAN AMERICAN"),
                None,
            ]),
        ),
        (
            "RACE1",
            utf8(&[
                Some("BLACK OR AFRICAN AMERICAN"),
                Some("WHITE"),
                None,
                Some(""),
            ]),
        ),
        ("RACE2", utf8(&[Some("WHITE"), None, None, None])),
    ]);
    let report = eval(&leaf_rule(race_leaf()), &[batch]);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [1, 3]);

    let batch = named_batch(&[(
        "RACE1",
        utf8(&[Some("BLACK OR AFRICAN AMERICAN"), Some("OTHER")]),
    )]);
    let report = eval(&leaf_rule(race_leaf()), &[batch]);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [1]);

    let batch = named_batch(&[(
        "OTHER",
        utf8(&[Some("BLACK OR AFRICAN AMERICAN"), Some("X")]),
    )]);
    let report = eval(&leaf_rule(race_leaf()), &[batch]);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 1]);
}

#[test]
fn not_in_literal_matching() {
    let leaf = |value: &str| {
        format!(
            "name: RACE\n      operator: not_in_enumerated_columns\n      \
             value: {value}\n      value_is_literal: true"
        )
    };
    let batch = named_batch(&[(
        "RACE",
        utf8(&[
            Some("ab"),
            Some(" AB"),
            Some("AB "),
            Some("AB"),
            Some(""),
            None,
        ]),
    )]);
    let report = eval(&leaf_rule(&leaf("AB")), &[batch.clone()]);
    assert_eq!(origins(&report), [0, 1, 2, 4, 5]);

    let report = eval(&leaf_rule(&leaf("''")), &[batch]);
    assert_eq!(origins(&report), [0, 1, 2, 3, 4, 5]);

    let batch = named_batch(&[("RACE", utf8(&[Some("RACECOL"), Some("x")]))]);
    let report = eval(&leaf_rule(&leaf("RACECOL")), &[batch]);
    assert_eq!(origins(&report), [1]);

    let batch = named_batch(&[("RACE", utf8(&[Some("$foo"), Some("x")]))]);
    let report = eval(&leaf_rule(&leaf("'$foo'")), &[batch]);
    assert_eq!(origins(&report), [1]);

    let batch = named_batch(&[("RACE", large_utf8(&[Some("HIT"), Some("MISS")]))]);
    let report = eval(
        &leaf_rule(
            "name: RACE\n      operator: not_in_enumerated_columns\n      \
             value: HIT\n      value_is_literal: true",
        ),
        &[batch],
    );
    assert_eq!(origins(&report), [1]);
}

#[test]
fn inconsistent_numeric_and_large_utf8() {
    let batch = named_batch(&[
        ("TSVAL", int64(&[None, Some(0)])),
        ("TSVAL1", int64(&[Some(0), None])),
    ]);
    let report = eval(&leaf_rule(inconsistent_leaf()), &[batch]);
    assert_eq!(origins(&report), [0]);

    let batch = named_batch(&[
        ("TSVAL", float64(&[Some(f64::NAN), Some(0.0), None])),
        ("TSVAL1", float64(&[Some(1.5), Some(f64::NAN), Some(2.0)])),
    ]);
    let report = eval(&leaf_rule(inconsistent_leaf()), &[batch]);
    assert_eq!(origins(&report), [0, 2]);

    let batch = named_batch(&[
        ("TSVAL", large_utf8(&[None, Some("x"), Some(" ")])),
        ("TSVAL1", utf8(&[Some("y"), Some("z"), Some("w")])),
    ]);
    let report = eval(&leaf_rule(inconsistent_leaf()), &[batch]);
    assert_eq!(origins(&report), [0]);
}

#[test]
fn series_resolution() {
    let batch = named_batch(&[
        ("tsval", utf8(&[None, Some("a")])),
        ("TsVal1", utf8(&[Some("b"), Some("c")])),
    ]);
    let report = eval(&leaf_rule(inconsistent_leaf()), &[batch]);
    assert_eq!(origins(&report), [0]);

    let batch = named_batch(&[("OTHER", utf8(&[Some("x"), None]))]);
    let report = eval(&leaf_rule(inconsistent_leaf()), &[batch]);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert!(report.record_findings().is_empty());

    let batch = named_batch(&[("TSVAL", utf8(&[None, Some("x")]))]);
    let report = eval(&leaf_rule(inconsistent_leaf()), &[batch]);
    assert_eq!(origins(&report), [] as [usize; 0]);

    let batch = named_batch(&[("TSVALA", utf8(&[Some("x")])), ("TSVAL1", utf8(&[None]))]);
    let report = eval(&leaf_rule(inconsistent_leaf()), &[batch]);
    assert_eq!(origins(&report), [] as [usize; 0]);
}

#[test]
fn no_series_in_typed_empty_table_needs_no_working_memory() {
    let batches = [named_batch(&[("OTHER", utf8(&[]))])];
    let budget = Budget::new(Some(0), None);
    for leaf in [inconsistent_leaf(), race_leaf()] {
        let report = evaluate_yaml(&leaf_rule(leaf), "ds", &batches, None, None, &budget);
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
        assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    }
    assert_eq!(budget.usage(), (0, 0));
}

#[test]
fn numeric_series_order() {
    let batch = named_batch(&[
        ("TSVAL2", utf8(&[Some("b"), Some("b")])),
        ("TSVAL1", utf8(&[None, Some("a")])),
    ]);
    let report = eval(&leaf_rule(inconsistent_leaf()), &[batch]);
    assert_eq!(origins(&report), [0]);

    let batch = named_batch(&[
        ("TSVAL01", utf8(&[None, Some("a")])),
        ("TSVAL1", utf8(&[Some("b"), None])),
        ("TSVAL2", utf8(&[None, None])),
    ]);
    let report = eval(&leaf_rule(inconsistent_leaf()), &[batch]);
    assert_eq!(origins(&report), [0]);

    let big = format!("TSVAL{}", "9".repeat(25));
    let batch = named_batch(&[
        ("TSVAL", utf8(&[Some("a")])),
        ("TSVAL2", utf8(&[None])),
        (big.as_str(), utf8(&[Some("b")])),
    ]);
    let report = eval(&leaf_rule(inconsistent_leaf()), &[batch]);
    assert_eq!(origins(&report), [0]);
}

#[test]
fn declared_types_checked_at_bind() {
    let empty = named_batch(&[("TSVAL", utf8(&[])), ("TSVAL1", utf8(&[]))]);
    let report = eval(&leaf_rule(inconsistent_leaf()), &[empty]);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));

    let empty = named_batch(&[("TSVAL", utf8(&[])), ("TSVAL1", i32_column(&[]))]);
    let report = eval(&leaf_rule(inconsistent_leaf()), &[empty]);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert!(report.diagnostic().unwrap().message.contains("TSVAL1"));

    let empty = named_batch(&[("RACE", utf8(&[])), ("RACE1", int64(&[]))]);
    let report = eval(&leaf_rule(race_leaf()), &[empty]);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert!(report.diagnostic().unwrap().message.contains("RACE1"));

    let batch = named_batch(&[
        ("OTHER", i32_column(&[Some(1)])),
        ("TSVAL", utf8(&[Some("x")])),
    ]);
    let report = eval(&leaf_rule(inconsistent_leaf()), &[batch]);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert!(report.record_findings().is_empty());
}

#[test]
fn case_only_duplicate_is_incomplete() {
    let empty = named_batch(&[("TSVAL1", utf8(&[])), ("tsval1", utf8(&[]))]);
    let report = eval(&leaf_rule(inconsistent_leaf()), &[empty]);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert!(report.diagnostic().unwrap().message.contains("ambigu"));
}

#[test]
fn boolean_composition_and_dataset_sensitivity() {
    let batch = named_batch(&[
        ("FLAG", utf8(&[Some(""), Some("x")])),
        ("TSVAL", utf8(&[None, Some("a")])),
        ("TSVAL1", utf8(&[Some("b"), Some("c")])),
    ]);
    let report = eval(
        &rule(
            "  not:\n    name: TSVAL\n    operator: inconsistent_enumerated_columns",
            "Record",
        ),
        std::slice::from_ref(&batch),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [1]);

    let report = eval(
        &rule(
            "  all:\n    - name: FLAG\n      operator: empty\n    - name: TSVAL\n      operator: inconsistent_enumerated_columns",
            "Record",
        ),
        std::slice::from_ref(&batch),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0]);

    let report = eval(
        &rule(
            "  all:\n    - name: TSVAL\n      operator: inconsistent_enumerated_columns",
            "Dataset",
        ),
        &[batch],
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let finding = report.dataset_finding().expect("a dataset finding");
    let rows: Vec<usize> = finding
        .failing_rows()
        .iter()
        .map(|origin| origin.global_row)
        .collect();
    assert_eq!(rows, [0]);
}

#[test]
fn domain_prefix_expansion_and_entry_path() {
    let batches = vec![named_batch(&[
        ("TSVAL", utf8(&[None])),
        ("TSVAL1", utf8(&[Some("x")])),
    ])];
    for (domain, expected) in [
        (Some("TS"), ExecutionStatus::Succeeded),
        (None, ExecutionStatus::Incomplete),
    ] {
        let mut entry = DatasetEntry::new("ts.xpt");
        if let Some(domain) = domain {
            entry = entry.with_domain(domain);
        }
        let submission = evaluate_rule_on_submission(
            &leaf_rule("name: --VAL\n      operator: inconsistent_enumerated_columns"),
            &[entry],
            &Budget::default(),
            |_| Ok::<_, String>(Some(batches.clone())),
        )
        .unwrap();
        let report = select(submission, "ts.xpt");
        assert_eq!(report.status(), expected);
        if domain.is_some() {
            assert_eq!(origins(&report), [0]);
        }
    }
}

#[test]
fn submission_path_scopes_each_dataset() {
    let batches = || {
        vec![named_batch(&[
            ("TSGRPID", utf8(&[Some("1")])),
            ("TSPARMCD", utf8(&[Some("IND")])),
            ("TSVAL", utf8(&[None])),
            ("TSVAL1", utf8(&[Some("x")])),
        ])]
    };
    let mut tables = HashMap::new();
    tables.insert("ts.xpt".to_string(), batches());
    tables.insert("dm.xpt".to_string(), batches());
    let entries = [
        DatasetEntry::new("ts.xpt")
            .with_domain("TS")
            .with_class("TRIAL DESIGN"),
        DatasetEntry::new("dm.xpt")
            .with_domain("DM")
            .with_class("SPECIAL PURPOSE"),
    ];
    let submission = evaluate_rule_on_submission(
        ENUMERATED_COLUMN_CONSISTENCY_RULE,
        &entries,
        &Budget::default(),
        |id| Ok::<_, String>(tables.get(id).cloned()),
    )
    .unwrap();
    let ts = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "ts.xpt")
        .expect("ts report");
    assert_eq!(
        ts.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        ts.diagnostic()
    );
    assert_eq!(ts.record_findings().len(), 1);
    let dm = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "dm.xpt")
        .expect("dm report");
    assert_eq!(dm.status(), ExecutionStatus::Succeeded);
    assert_eq!(dm.outcome(), Some(CheckOutcome::Skip));
}

#[test]
fn definition_diagnostics() {
    let calls = std::cell::Cell::new(0);
    let batches: Vec<RecordBatch> = Vec::new();
    let run = |yaml: &str| -> (ExecutionStatus, Option<String>) {
        let report = evaluate_yaml_loader(yaml, "ds", None, None, &Budget::default(), || {
            calls.set(calls.get() + 1);
            Ok::<_, std::convert::Infallible>(batches.as_slice())
        })
        .unwrap();
        (
            report.status(),
            report.diagnostic().and_then(|d| d.path.clone()),
        )
    };
    let leaf = |inner: &str| leaf_rule(inner);

    for (yaml, path) in [
        ("operator: inconsistent_enumerated_columns", "Check.all[0]"),
        (
            "name: RACE\n      operator: not_in_enumerated_columns\n      value_is_literal: true",
            "Check.all[0]",
        ),
    ] {
        let (status, got) = run(&leaf(yaml));
        assert_eq!(status, ExecutionStatus::Error);
        assert_eq!(got.as_deref(), Some(path));
    }

    for bad_name in ["tsval", "TSVAL 1", "dataset_label", "$cnt"] {
        let (status, path) = run(&leaf(&format!(
            "name: {bad_name}\n      operator: inconsistent_enumerated_columns"
        )));
        assert_eq!(status, ExecutionStatus::Error, "{bad_name}");
        assert_eq!(path.as_deref(), Some("Check.all[0].name"), "{bad_name}");
    }

    for bad_value in ["5", "[A, B]"] {
        let (status, path) = run(&leaf(&format!(
            "name: RACE\n      operator: not_in_enumerated_columns\n      \
             value: {bad_value}\n      value_is_literal: true"
        )));
        assert_eq!(status, ExecutionStatus::Error, "{bad_value}");
        assert_eq!(path.as_deref(), Some("Check.all[0].value"), "{bad_value}");
    }

    for bad_flag in ["yes", "false"] {
        let (status, path) = run(&leaf(&format!(
            "name: RACE\n      operator: not_in_enumerated_columns\n      \
             value: X\n      value_is_literal: {bad_flag}"
        )));
        assert_eq!(status, ExecutionStatus::Error, "{bad_flag}");
        assert_eq!(
            path.as_deref(),
            Some("Check.all[0].value_is_literal"),
            "{bad_flag}"
        );
    }

    for unflagged in ["RACECOL", "$cnt"] {
        let (status, path) = run(&leaf(&format!(
            "name: RACE\n      operator: not_in_enumerated_columns\n      value: {unflagged}"
        )));
        assert_eq!(status, ExecutionStatus::Unsupported, "{unflagged}");
        assert_eq!(path.as_deref(), Some("Check.all[0].value"), "{unflagged}");
    }

    let (status, path) = run(&leaf(
        "name: TSVAL\n      operator: inconsistent_enumerated_columns\n      regex: x",
    ));
    assert_eq!(status, ExecutionStatus::Unsupported);
    assert_eq!(path.as_deref(), Some("Check.all[0].regex"));

    for (flag, expected) in [
        ("true", ExecutionStatus::Unsupported),
        ("1", ExecutionStatus::Error),
    ] {
        let (status, path) = run(&leaf(&format!(
            "name: RACE\n      operator: not_in_enumerated_columns\n      \
             value: X\n      value_is_literal: true\n      case_insensitive: {flag}"
        )));
        assert_eq!(status, expected, "{flag}");
        assert_eq!(path.as_deref(), Some("Check.all[0].case_insensitive"));
    }

    for operand_key in ["value: X", "value_is_literal: true"] {
        let (status, path) = run(&leaf(&format!(
            "name: TSVAL\n      operator: inconsistent_enumerated_columns\n      {operand_key}"
        )));
        assert_eq!(status, ExecutionStatus::Error, "{operand_key}");
        let expected = if operand_key.starts_with("value:") {
            "Check.all[0].value"
        } else {
            "Check.all[0].value_is_literal"
        };
        assert_eq!(path.as_deref(), Some(expected), "{operand_key}");
    }

    let (status, _) = run(&leaf(
        "case_insensitive: true\n      name: tsval\n      \
         operator: not_in_enumerated_columns\n      value: X\n      value_is_literal: true",
    ));
    assert_eq!(status, ExecutionStatus::Error);

    for extra in ["Match Datasets:\n  - Keys: [USUBJID]\n    Name: DM\n"] {
        let yaml = rule_with(
            "  all:\n    - name: TSVAL\n      operator: inconsistent_enumerated_columns",
            "Record",
            &[],
            extra,
        );
        let (status, _) = run(&yaml);
        assert_eq!(status, ExecutionStatus::Unsupported, "{extra}");
    }

    assert_eq!(calls.get(), 0, "no leaf loads a table after rejection");
}

/// Operations compose with an enumerated whole-schema leaf: the leaf
/// keeps its row semantics while a scalar operation output broadcasts
/// beside each finding.
#[test]
fn enumerated_columns_adopt_operation_outputs() {
    let batch = named_batch(&[
        ("TSVAL", utf8(&[Some(""), Some("base")])),
        ("TSVAL1", utf8(&[Some("x"), None])),
    ]);
    let yaml = rule_with(
        "  all:
    - name: TSVAL
      operator: inconsistent_enumerated_columns",
        "Record",
        &["$cnt"],
        "Operations:
  - id: $cnt
    operator: record_count
",
    );
    let report = eval(&yaml, &[batch]);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert!(!findings.is_empty());
    for finding in findings {
        assert_eq!(finding.values()[0].name(), "$cnt");
        assert_eq!(finding.values()[0].value(), &OutputValue::Int64(2));
    }
}

#[test]
fn working_budget_failure_discards_findings() {
    let small = named_batch(&[("TSVAL", utf8(&[None])), ("TSVAL1", utf8(&[Some("x")]))]);
    let large_rows = vec![Some("x"); 1_000];
    let large = named_batch(&[("TSVAL", utf8(&large_rows)), ("TSVAL1", utf8(&large_rows))]);
    let budget = Budget::new(Some(512), None);
    let report = evaluate_yaml(
        &leaf_rule(inconsistent_leaf()),
        "ds",
        &[small.clone(), large],
        None,
        None,
        &budget,
    );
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

    let report = evaluate_yaml(
        &leaf_rule(inconsistent_leaf()),
        "ds",
        &[small],
        None,
        None,
        &budget,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0]);
}

#[test]
fn inconsistent_numeric_widths_zero_and_nan() {
    let batch = named_batch(&[
        ("TSVAL", decimal128(&[Some(0), None], 38, 18)),
        ("TSVAL1", float32(&[Some(f32::NAN), Some(0.0)])),
        ("TSVAL2", utf8(&[Some("x"), Some("x")])),
    ]);
    let report = eval(&leaf_rule(inconsistent_leaf()), &[batch]);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 1]);

    let empty = named_batch(&[("TSVAL", decimal128(&[], 38, -1)), ("TSVAL1", utf8(&[]))]);
    let report = eval(&leaf_rule(inconsistent_leaf()), &[empty]);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
}
