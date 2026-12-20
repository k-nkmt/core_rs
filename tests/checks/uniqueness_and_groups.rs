use crate::common::*;
use arrow_array::{ArrayRef, Int32Array, RecordBatch};
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, DatasetEntry, ExecutionStatus, OutputValue, Plan,
    evaluate_rule_on_submission,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;

const UNIQUE_WITHIN_GROUP_RULE: &str =
    include_str!("../fixtures/uniqueness_and_groups/unique_within_group.yaml");
const ONE_TO_ONE_RELATIONSHIP_RULE: &str =
    include_str!("../fixtures/uniqueness_and_groups/one_to_one_relationship.yaml");
const CONSTANT_COLUMN_VALUE_RULE: &str =
    include_str!("../fixtures/uniqueness_and_groups/constant_column_value.yaml");
const CONSISTENT_CODING_RULE: &str =
    include_str!("../fixtures/uniqueness_and_groups/consistent_coding.yaml");
const MULTIROW_UNIQUENESS_RULE: &str =
    include_str!("../fixtures/uniqueness_and_groups/multirow_uniqueness.yaml");

fn rule(check: &str, outputs: &[&str]) -> String {
    rule_with_sections(check, outputs, "")
}

fn rule_with_sections(check: &str, outputs: &[&str], sections: &str) -> String {
    let outputs_yaml = if outputs.is_empty() {
        String::new()
    } else {
        format!("  Output Variables: [{}]\n", outputs.join(", "))
    };
    format!(
        "Core:\n  Id: TESTRULE21\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         Outcome:\n  Message: value mismatch\n{outputs_yaml}{sections}\
         Check:\n{check}",
    )
}

fn origins(report: &core_rs::RuleReport) -> Vec<usize> {
    report
        .record_findings()
        .iter()
        .map(|f| f.origin().global_row)
        .collect()
}

fn values<'a>(finding: &'a core_rs::RecordFinding) -> Vec<(&'a str, &'a OutputValue)> {
    finding
        .values()
        .iter()
        .map(|v| (v.name(), v.value()))
        .collect()
}

fn strings(rows: &[(Option<&str>, Option<&str>)]) -> (ArrayRef, ArrayRef) {
    (
        utf8(&rows.iter().map(|r| r.0).collect::<Vec<_>>()),
        utf8(&rows.iter().map(|r| r.1).collect::<Vec<_>>()),
    )
}

fn ti_table(rows: &[(Option<&str>, Option<&str>)]) -> Vec<RecordBatch> {
    let schema = schema(&[
        ("IETESTCD", DataType::Utf8, true),
        ("TIVERS", DataType::Utf8, true),
    ]);
    let (testcd, tivers) = strings(rows);
    table(schema, vec![("IETESTCD", testcd), ("TIVERS", tivers)])
}

fn unique_within_group_rows() -> Vec<(Option<&'static str>, Option<&'static str>)> {
    vec![
        (Some("EXCL09"), Some("ORIGINAL")),
        (Some("INCL01"), Some("ORIGINAL")),
        (Some("EXCL05"), Some("AMENDMENT 1")),
        (Some("EXCL09"), Some("ORIGINAL")),
        (Some("INCL02"), Some("AMENDMENT 1")),
        (Some("EXCL10"), Some("AMENDMENT 1")),
        (Some("EXCL10"), Some("AMENDMENT 1")),
    ]
}

fn eval_ti(yaml: &str, batches: &[RecordBatch]) -> TestReport {
    evaluate_yaml(
        yaml,
        "ti.xpt",
        batches,
        "TI",
        "TRIAL DESIGN",
        &Budget::default(),
    )
}

#[test]
fn unique_within_group_negative() {
    let report = eval_ti(
        UNIQUE_WITHIN_GROUP_RULE,
        &ti_table(&unique_within_group_rows()),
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
    assert_eq!(rows, [(0, 0, 1), (0, 3, 4), (0, 5, 6), (0, 6, 7)]);
    assert_eq!(
        values(&findings[0]),
        [
            ("IETESTCD", &OutputValue::Text("EXCL09".to_string())),
            ("TIVERS", &OutputValue::Text("ORIGINAL".to_string())),
        ]
    );
    assert_eq!(
        values(&findings[3]),
        [
            ("IETESTCD", &OutputValue::Text("EXCL10".to_string())),
            ("TIVERS", &OutputValue::Text("AMENDMENT 1".to_string())),
        ]
    );
}

#[test]
fn unique_within_group_positive() {
    let mut rows = unique_within_group_rows();
    rows[3].1 = Some("AMENDMENT 1");
    rows[6].0 = Some("EXCL11");
    let report = eval_ti(UNIQUE_WITHIN_GROUP_RULE, &ti_table(&rows));
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.record_findings().is_empty());
}

#[test]
fn missing_value_column() {
    // `exists TIVERS` guards the unique-set leaf: with TIVERS absent
    // the violation predicate cannot hold — the rule passes and the
    // guarded `TIVERS` output never materializes.
    let schema = schema(&[("IETESTCD", DataType::Utf8, true)]);
    let rows = unique_within_group_rows();
    let batches = table(
        schema,
        vec![(
            "IETESTCD",
            utf8(&rows.iter().map(|r| r.0).collect::<Vec<_>>()),
        )],
    );
    let report = eval_ti(UNIQUE_WITHIN_GROUP_RULE, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.record_findings().is_empty());
}

#[test]
fn unique_set_spec_example() {
    let rows = [
        (Some("INCL01"), Some("1")),
        (Some("EXCL01"), Some("1")),
        (Some("INCL01"), Some("1")),
        (Some("INCL01"), Some("2")),
        (Some("INCL01"), None),
        (Some("INCL01"), Some("")),
    ];
    let report = eval_ti(
        &rule(
            "  all:\n    - name: IETESTCD\n      operator: is_not_unique_set\n      value: TIVERS",
            &["IETESTCD", "TIVERS"],
        ),
        &ti_table(&rows),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let findings = report.record_findings();
    let rows: Vec<usize> = findings.iter().map(|f| f.origin().global_row + 1).collect();
    assert_eq!(rows, [1, 3, 5, 6]);
    assert_eq!(
        values(&findings[2]),
        [
            ("IETESTCD", &OutputValue::Text("INCL01".to_string())),
            ("TIVERS", &OutputValue::Null),
        ]
    );
    assert_eq!(
        values(&findings[3]),
        [
            ("IETESTCD", &OutputValue::Text("INCL01".to_string())),
            ("TIVERS", &OutputValue::Text(String::new())),
        ]
    );
}

#[test]
fn unique_set_value_forms() {
    let pairs = schema(&[("A", DataType::Utf8, true), ("B", DataType::Utf8, true)]);
    let one = batch(
        pairs,
        vec![
            ("A", utf8(&[Some("x"), Some("y"), Some("x")])),
            ("B", utf8(&[Some("1"), Some("1"), Some("2")])),
        ],
    );
    let report = evaluate_yaml(
        &rule(
            "  all:\n    - name: A\n      operator: is_not_unique_set",
            &["A", "B"],
        ),
        "ds",
        &[one.clone()],
        None,
        None,
        &Budget::default(),
    );
    assert_eq!(origins(&report), [0, 2]);

    let report = evaluate_yaml(
        &rule(
            "  all:\n    - name: A\n      operator: is_not_unique_set\n      value: B",
            &["A", "B"],
        ),
        "ds",
        &[one],
        None,
        None,
        &Budget::default(),
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));

    let triple = schema(&[
        ("A", DataType::Utf8, true),
        ("B", DataType::Utf8, true),
        ("C", DataType::Utf8, true),
    ]);
    let wide = batch(
        triple,
        vec![
            ("A", utf8(&[Some("x"), Some("x"), Some("x"), Some("y")])),
            ("B", utf8(&[Some("1"), Some("1"), Some("2"), Some("1")])),
            ("C", utf8(&[Some("u"), Some("u"), Some("u"), Some("u")])),
        ],
    );
    let report = evaluate_yaml(
        &rule(
            "  all:\n    - name: A\n      operator: is_not_unique_set\n      value: [B, C]",
            &["A", "B", "C"],
        ),
        "ds",
        &[wide],
        None,
        None,
        &Budget::default(),
    );
    assert_eq!(origins(&report), [0, 1]);
}

#[test]
fn unique_set_tuples_do_not_alias() {
    let schema = schema(&[("A", DataType::Utf8, true), ("B", DataType::Utf8, true)]);
    let batches = table(
        schema,
        vec![
            ("A", utf8(&[Some("A|B"), Some("A")])),
            ("B", utf8(&[Some("C"), Some("B|C")])),
        ],
    );
    let report = evaluate_yaml(
        &rule(
            "  all:\n    - name: A\n      operator: is_not_unique_set\n      value: B",
            &["A", "B"],
        ),
        "ds",
        &batches,
        None,
        None,
        &Budget::default(),
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
}

#[test]
fn unique_set_typed_cells() {
    let schema = schema(&[
        ("K", DataType::LargeUtf8, true),
        ("N", DataType::Int64, true),
        ("F", DataType::Float64, true),
    ]);
    let batches = table(
        schema,
        vec![
            (
                "K",
                large_utf8(&[Some("a"), Some("a"), Some("a"), Some("a"), Some("b")]),
            ),
            ("N", int64(&[Some(1), Some(1), Some(2), Some(2), Some(1)])),
            (
                "F",
                float64(&[Some(0.0), Some(-0.0), Some(f64::NAN), None, Some(0.0)]),
            ),
        ],
    );
    let report = evaluate_yaml(
        &rule(
            "  all:\n    - name: K\n      operator: is_not_unique_set\n      value: [N, F]",
            &["K", "N", "F"],
        ),
        "ds",
        &batches,
        None,
        None,
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 1, 2, 3]);
    let findings = report.record_findings();
    assert_eq!(
        values(&findings[1]),
        [
            ("K", &OutputValue::Text("a".to_string())),
            ("N", &OutputValue::Int64(1)),
            ("F", &OutputValue::Float64(-0.0)),
        ]
    );
    let nan_row = values(&findings[2]);
    assert_eq!(nan_row[0], ("K", &OutputValue::Text("a".to_string())));
    assert_eq!(nan_row[1], ("N", &OutputValue::Int64(2)));
    assert!(matches!(nan_row[2].1, OutputValue::Float64(f) if f.is_nan()));
}

#[test]
fn unique_relationship_spec_example() {
    let rows = [
        (Some("PLACEBO"), Some("PBO")),
        (Some("PLACEBO"), Some("PBO")),
        (Some("ACTIVE"), Some("ACT")),
        (Some("ACTIVE"), Some("ACT2")),
        (Some("OPEN LABEL"), Some("ACT2")),
        (Some("SCREEN FAILURE"), Some("SCR")),
    ];
    let schema = schema(&[
        ("ARM", DataType::Utf8, true),
        ("ARMCD", DataType::Utf8, true),
    ]);
    let (arm, armcd) = strings(&rows);
    let report = evaluate_yaml(
        &rule(
            "  all:\n    - name: ARM\n      operator: is_not_unique_relationship\n      value: ARMCD",
            &["ARM", "ARMCD"],
        ),
        "dm",
        &table(schema, vec![("ARM", arm), ("ARMCD", armcd)]),
        None,
        None,
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|f| f.origin().global_row + 1)
        .collect();
    assert_eq!(rows, [3, 4, 5]);
}

#[test]
fn double_dash_expansion() {
    let schema = schema(&[
        ("TISEQ", DataType::Utf8, true),
        ("TITESTCD", DataType::Utf8, true),
    ]);
    let batches = table(
        schema,
        vec![
            ("TISEQ", utf8(&[Some("1"), Some("2"), Some("1")])),
            ("TITESTCD", utf8(&[Some("A"), Some("B"), Some("A")])),
        ],
    );
    let report = evaluate_yaml(
        &rule(
            "  all:\n    - name: --SEQ\n      operator: is_not_unique_set\n      value: --TESTCD",
            &["--SEQ", "--TESTCD"],
        ),
        "ti.xpt",
        &batches,
        "TI",
        None,
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 2]);
    let names: Vec<&str> = report.record_findings()[0]
        .values()
        .iter()
        .map(|v| v.name())
        .collect();
    assert_eq!(names, ["TISEQ", "TITESTCD"]);
}

fn dm_table(rows: &[(Option<&str>, Option<&str>)]) -> Vec<RecordBatch> {
    let schema = schema(&[
        ("ARM", DataType::Utf8, true),
        ("ARMCD", DataType::Utf8, true),
    ]);
    let (arm, armcd) = strings(rows);
    table(schema, vec![("ARM", arm), ("ARMCD", armcd)])
}

#[test]
fn both_directions_and_repeated_pairs() {
    let rows = [
        (Some("ZANLOW54"), Some("ZAN_LOW")),
        (Some("ZANHIGH81"), Some("ZAN_LOW")),
        (Some("PLACEBO"), Some("PBO")),
        (Some("PLACEBO"), Some("PBO")),
        (Some("ACTIVEARM"), Some("ACT")),
        (Some("ACTIVEARM"), Some("ACT2")),
    ];
    let report = evaluate_yaml(
        ONE_TO_ONE_RELATIONSHIP_RULE,
        "dm.xpt",
        &dm_table(&rows),
        "DM",
        "SPECIAL PURPOSE",
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 1, 4, 5]);
    assert_eq!(
        values(&report.record_findings()[0]),
        [
            ("ARMCD", &OutputValue::Text("ZAN_LOW".to_string())),
            ("ARM", &OutputValue::Text("ZANLOW54".to_string())),
        ]
    );
}

#[test]
fn submission_state_is_per_target() {
    let entries = [
        DatasetEntry::new("dm")
            .with_domain("DM")
            .with_class("SPECIAL PURPOSE"),
        DatasetEntry::new("ta")
            .with_domain("TA")
            .with_class("TRIAL DESIGN"),
    ];
    let mut tables = HashMap::new();
    tables.insert(
        "dm".to_string(),
        dm_table(&[
            (Some("PLACEBO"), Some("PBO")),
            (Some("PLACEBO"), Some("PBO")),
            (Some("ACTIVE"), Some("ACT")),
        ]),
    );
    tables.insert(
        "ta".to_string(),
        dm_table(&[
            (Some("PLACEBO"), Some("OTHER")),
            (Some("ACTIVE"), Some("ACT")),
        ]),
    );
    let submission = evaluate_rule_on_submission(
        ONE_TO_ONE_RELATIONSHIP_RULE,
        &entries,
        &Budget::default(),
        |id| Ok::<_, String>(tables.get(id).cloned()),
    )
    .unwrap();
    let dm = submission
        .reports()
        .iter()
        .find(|r| r.dataset_id() == "dm")
        .unwrap();
    let ta = submission
        .reports()
        .iter()
        .find(|r| r.dataset_id() == "ta")
        .unwrap();
    assert_eq!(dm.outcome(), Some(CheckOutcome::Pass));
    assert_eq!(ta.outcome(), Some(CheckOutcome::Pass));
}

#[test]
fn multiple_compare_columns() {
    let schema = schema(&[
        ("ETCD", DataType::Utf8, true),
        ("ELEMENT", DataType::Utf8, true),
        ("TESTRL", DataType::Utf8, true),
        ("TEENRL", DataType::Utf8, true),
        ("TEDUR", DataType::Utf8, true),
    ]);
    let rows: Vec<(Option<&str>, [Option<&str>; 4])> = vec![
        (Some("E1"), [Some("A|B"), Some("C"), Some("D"), Some("E")]),
        (Some("E2"), [Some("A"), Some("B|C"), Some("D"), Some("E")]),
        (Some("E3"), [Some("A|B"), Some("C"), Some("D"), Some("E")]),
        (Some("E4"), [Some("W"), Some("X"), Some("Y"), Some("Z")]),
        (Some("E4"), [Some("W"), Some("X"), Some("Y"), Some("Z")]),
    ];
    let columns = ["ELEMENT", "TESTRL", "TEENRL", "TEDUR"];
    let mut arrays = vec![("ETCD", utf8(&rows.iter().map(|r| r.0).collect::<Vec<_>>()))];
    for (index, name) in columns.iter().enumerate() {
        arrays.push((
            *name,
            utf8(&rows.iter().map(|r| r.1[index]).collect::<Vec<_>>()),
        ));
    }
    let rule = rule(
        "  all:\n    - name: ETCD\n      operator: is_not_unique_relationship\n      value: [ELEMENT, TESTRL, TEENRL, TEDUR]",
        &["ETCD", "ELEMENT", "TESTRL", "TEENRL", "TEDUR"],
    );
    let complete = table(schema, arrays);
    let report = evaluate_yaml(
        &rule,
        "te.xpt",
        &complete,
        "TE",
        "TRIAL DESIGN",
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 2]);

    let missing_duration = [complete[0].project(&[0, 1, 2, 3]).unwrap()];
    let report = evaluate_yaml(
        &rule,
        "te.xpt",
        &missing_duration,
        "TE",
        "TRIAL DESIGN",
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 2]);
    assert_eq!(
        report.record_findings()[0].values()[4].value(),
        &OutputValue::Text("Not in dataset".into())
    );
}

#[test]
fn split_and_unsplit_batches() {
    let rows = [
        (Some("A"), Some("1")),
        (Some("B"), Some("2")),
        (Some("A"), Some("1")),
        (Some("C"), Some("3")),
        (Some("B"), Some("2")),
        (Some("D"), Some("4")),
    ];
    let schema = schema(&[
        ("IETESTCD", DataType::Utf8, true),
        ("TIVERS", DataType::Utf8, true),
    ]);
    let make = |slice: &[(Option<&str>, Option<&str>)]| {
        let (testcd, tivers) = strings(slice);
        batch(
            schema.clone(),
            vec![("IETESTCD", testcd), ("TIVERS", tivers)],
        )
    };
    let yaml = rule(
        "  all:\n    - name: IETESTCD\n      operator: is_not_unique_set\n      value: TIVERS",
        &["IETESTCD", "TIVERS"],
    );

    let whole = eval_ti(&yaml, &[make(&rows)]);
    let split = eval_ti(&yaml, &[make(&rows[..2]), make(&[]), make(&rows[2..])]);
    assert_eq!(split.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&split), origins(&whole));
    let origins_: Vec<(usize, usize, usize)> = split
        .record_findings()
        .iter()
        .map(|f| {
            let o = f.origin();
            (o.batch_ordinal, o.row_in_batch, o.global_row)
        })
        .collect();
    assert_eq!(origins_, [(0, 0, 0), (0, 1, 1), (2, 0, 2), (2, 2, 4)]);
    assert_eq!(
        values(&split.record_findings()[3]),
        [
            ("IETESTCD", &OutputValue::Text("B".to_string())),
            ("TIVERS", &OutputValue::Text("2".to_string())),
        ]
    );
}

#[test]
fn nested_composition_two_table_leaves_and_row_leaf() {
    let check = "  any:\n    - name: A\n      operator: is_not_unique_set\n      value: B\n    - name: C\n      operator: is_not_unique_relationship\n      value: D\n    - name: E\n      operator: empty";
    let yaml = rule(check, &["A", "B", "C", "D", "E"]);
    let full = schema(&[
        ("A", DataType::Utf8, true),
        ("B", DataType::Utf8, true),
        ("C", DataType::Utf8, true),
        ("D", DataType::Utf8, true),
        ("E", DataType::Utf8, true),
    ]);
    let batches = table(
        full,
        vec![
            (
                "A",
                utf8(&[
                    Some("a"),
                    Some("a"),
                    Some("p"),
                    Some("p"),
                    Some("q"),
                    Some("r"),
                ]),
            ),
            (
                "B",
                utf8(&[
                    Some("1"),
                    Some("1"),
                    Some("2"),
                    Some("3"),
                    Some("4"),
                    Some("5"),
                ]),
            ),
            (
                "C",
                utf8(&[
                    Some("m"),
                    Some("m"),
                    Some("x"),
                    Some("x"),
                    Some("y"),
                    Some("z"),
                ]),
            ),
            (
                "D",
                utf8(&[
                    Some("s"),
                    Some("t"),
                    Some("u"),
                    Some("v"),
                    Some("w"),
                    Some("q"),
                ]),
            ),
            (
                "E",
                utf8(&[
                    Some("k"),
                    Some("k"),
                    Some("k"),
                    Some("k"),
                    Some(""),
                    Some("k"),
                ]),
            ),
        ],
    );
    let report = evaluate_yaml(&yaml, "ds", &batches, None, None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 1, 2, 3, 4]);

    let missing = schema(&[
        ("A", DataType::Utf8, true),
        ("B", DataType::Utf8, true),
        ("C", DataType::Utf8, true),
        ("D", DataType::Utf8, true),
    ]);
    let (a, _) = strings(&[(Some("a"), Some("1")), (Some("a"), Some("1"))]);
    let (c, d) = strings(&[(Some("x"), Some("u")), (Some("x"), Some("v"))]);
    let batches = table(
        missing,
        vec![
            ("A", a),
            ("B", utf8(&[Some("1"), Some("1")])),
            ("C", c),
            ("D", d),
        ],
    );
    let report = evaluate_yaml(
        &rule(check, &["A", "B", "C", "D"]),
        "ds",
        &batches,
        None,
        None,
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [0, 1]);
}

/// An independent table-wide operation composes with a uniqueness
/// leaf. The duplicate `(A, B)` tuples fail once per source row, and
/// each finding carries the typed scalar count.
#[test]
fn unique_set_composes_with_independent_operation() {
    let yaml = rule_with_sections(
        "  all:\n    - name: A\n      operator: is_not_unique_set\n      value: B",
        &["A", "B", "$rows"],
        "Operations:\n  - id: $rows\n    operator: record_count\n",
    );
    let entry = DatasetEntry::new("ds").with_domain("DS");
    let batches = table(
        schema(&[("A", DataType::Utf8, true), ("B", DataType::Utf8, true)]),
        vec![
            ("A", utf8(&[Some("x"), Some("x"), Some("z")])),
            ("B", utf8(&[Some("u"), Some("u"), Some("v")])),
        ],
    );
    let tables = HashMap::from([("ds".to_string(), batches)]);
    let calls = RefCell::new(Vec::new());
    let report = select(
        evaluate_rule_on_submission(&yaml, &[entry], &Budget::default(), |id: &str| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, String>(tables.get(id).cloned())
        })
        .unwrap(),
        "ds",
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [0, 1]);
    for finding in report.record_findings() {
        assert_eq!(
            values(finding),
            [
                ("A", &OutputValue::Text("x".to_string())),
                ("B", &OutputValue::Text("u".to_string())),
                ("$rows", &OutputValue::Int64(3)),
            ]
        );
    }
    assert_eq!(calls.borrow().as_slice(), ["ds"]);
}

/// The same composition is valid below a logical `not`: inversion is
/// applied after the source-table uniqueness outcome, so the unique
/// row is the failing row while both duplicate rows pass.
#[test]
fn negated_unique_set_composes_with_independent_operation() {
    let yaml = rule_with_sections(
        "  all:\n    - not:\n        all:\n          - name: A\n            operator: is_not_unique_set\n            value: B",
        &["A", "$rows"],
        "Operations:\n  - id: $rows\n    operator: record_count\n",
    );
    let entry = DatasetEntry::new("ds").with_domain("DS");
    let batches = table(
        schema(&[("A", DataType::Utf8, true), ("B", DataType::Utf8, true)]),
        vec![
            ("A", utf8(&[Some("x"), Some("x"), Some("z")])),
            ("B", utf8(&[Some("u"), Some("u"), Some("v")])),
        ],
    );
    let tables = HashMap::from([("ds".to_string(), batches)]);
    let report = select(
        evaluate_rule_on_submission(&yaml, &[entry], &Budget::default(), |id: &str| {
            Ok::<_, String>(tables.get(id).cloned())
        })
        .unwrap(),
        "ds",
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [2]);
    assert_eq!(
        values(&report.record_findings()[0]),
        [
            ("A", &OutputValue::Text("z".to_string())),
            ("$rows", &OutputValue::Int64(3)),
        ]
    );
}

/// A Basic match does not turn join fan-out into extra uniqueness
/// evidence: the source-table outcome is evaluated before the join and
/// then addressed through each matched row's source `RowOrigin`.
#[test]
fn unique_set_match_uses_source_row_outcomes() {
    let yaml = rule_with_sections(
        "  all:\n    - name: A\n      operator: is_not_unique_set\n      value: B",
        &["A", "B", "DM.C"],
        "Match Datasets:\n  - Name: DM\n    Keys: [USUBJID]\n",
    );
    let target = DatasetEntry::new("ds").with_domain("DS");
    let dm = DatasetEntry::new("dm").with_domain("DM").with_name("DM");
    let ds_batches = table(
        schema(&[
            ("USUBJID", DataType::Utf8, true),
            ("A", DataType::Utf8, true),
            ("B", DataType::Utf8, true),
        ]),
        vec![
            ("USUBJID", utf8(&[Some("S1"), Some("S1"), Some("S2")])),
            ("A", utf8(&[Some("x"), Some("x"), Some("z")])),
            ("B", utf8(&[Some("u"), Some("u"), Some("v")])),
        ],
    );
    let dm_batches = table(
        schema(&[
            ("USUBJID", DataType::Utf8, true),
            ("C", DataType::Utf8, true),
        ]),
        vec![
            ("USUBJID", utf8(&[Some("S1"), Some("S1"), Some("S2")])),
            ("C", utf8(&[Some("m1"), Some("m2"), Some("m3")])),
        ],
    );
    let tables = HashMap::from([
        ("ds".to_string(), ds_batches),
        ("dm".to_string(), dm_batches),
    ]);
    let calls = RefCell::new(Vec::new());
    let report = select(
        evaluate_rule_on_submission(&yaml, &[target, dm], &Budget::default(), |id: &str| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, String>(tables.get(id).cloned())
        })
        .unwrap(),
        "ds",
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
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
    assert_eq!(
        pairs,
        [(0, Some(0)), (0, Some(1)), (1, Some(0)), (1, Some(1)),]
    );
    for (finding, c) in report
        .record_findings()
        .iter()
        .zip(["m1", "m2", "m1", "m2"])
    {
        assert_eq!(
            values(finding),
            [
                ("A", &OutputValue::Text("x".to_string())),
                ("B", &OutputValue::Text("u".to_string())),
                ("DM.C", &OutputValue::Text(c.to_string())),
            ]
        );
    }
    assert_eq!(calls.borrow().as_slice(), ["ds", "dm"]);
}

#[test]
fn definition_rejects_do_not_load() {
    let calls = Cell::new(0);
    let define = |yaml: &str| -> TestReport {
        evaluate_yaml_loader(yaml, "ds", None, None, &Budget::default(), || {
            calls.set(calls.get() + 1);
            panic_batches()
        })
        .unwrap()
    };

    let yaml = rule(
        "  all:\n    - name: A\n      operator: is_not_unique_set\n      value: $vars",
        &[],
    );
    let report = define(&yaml);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(&*report.diagnostic().unwrap().code, "invalid_definition");

    let yaml = rule(
        "  all:\n    - name: A\n      operator: is_not_unique_relationship\n      value: [B, $vars]",
        &[],
    );
    let report = define(&yaml);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(&*report.diagnostic().unwrap().code, "invalid_definition");

    let yaml = rule(
        "  all:\n    - name: A\n      operator: is_not_unique_set\n      value: B\n      regex: '^.'",
        &[],
    );
    let report = define(&yaml);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(&*report.diagnostic().unwrap().code, "invalid_definition");

    let yaml = rule(
        "  all:\n    - name: A\n      operator: is_not_unique_relationship\n      value: [$vars, 4]",
        &[],
    );
    assert_eq!(define(&yaml).status(), ExecutionStatus::Error);

    let yaml = rule(
        "  all:\n    - name: $vars\n      operator: is_not_unique_set\n      value: 4",
        &[],
    );
    assert_eq!(define(&yaml).status(), ExecutionStatus::Error);

    let yaml = rule(
        "  all:\n    - name: $vars\n      operator: is_not_unique_set\n      value: bad-name",
        &[],
    );
    assert_eq!(define(&yaml).status(), ExecutionStatus::Error);

    let yaml = rule(
        "  all:\n    - name: A\n      operator: is_not_unique_relationship\n      value: 4",
        &[],
    );
    assert_eq!(define(&yaml).status(), ExecutionStatus::Error);

    assert_eq!(calls.get(), 0, "no table loads after a definition reject");
}

/// Uniqueness keys are a typed tuple only: a literal-comparison
/// modifier has no input field on the operator, and an empty tuple is
/// malformed. Both must reject before loading.
#[test]
fn unique_set_key_shape_is_validated() {
    let calls = Cell::new(0);
    for (label, tail) in [
        ("literal modifier", "\n      value_is_literal: true"),
        ("empty key tuple", ""),
    ] {
        let value = if label == "empty key tuple" {
            "[]"
        } else {
            "B"
        };
        let yaml = rule(
            &format!(
                "  all:\n    - name: A\n      operator: is_not_unique_set\n      value: {value}{tail}"
            ),
            &[],
        );
        let report = evaluate_yaml_loader(&yaml, "ds", None, None, &Budget::default(), || {
            calls.set(calls.get() + 1);
            panic_batches()
        })
        .unwrap();
        assert_eq!(report.status(), ExecutionStatus::Error, "{label}");
        assert_eq!(&*report.diagnostic().unwrap().code, "invalid_definition");
    }
    let yaml = rule(
        "  all:\n    - name: A\n      operator: is_not_unique_relationship",
        &[],
    );
    let report = evaluate_yaml_loader(&yaml, "ds", None, None, &Budget::default(), || {
        calls.set(calls.get() + 1);
        panic_batches()
    })
    .unwrap();
    assert_eq!(
        report.status(),
        ExecutionStatus::Error,
        "missing relationship key"
    );
    assert_eq!(&*report.diagnostic().unwrap().code, "invalid_definition");
    assert_eq!(calls.get(), 0);
}

#[test]
fn typed_empty_preflight() {
    let yaml = rule(
        "  all:\n    - name: A\n      operator: is_not_unique_set\n      value: B",
        &[],
    );

    let both = schema(&[("A", DataType::Utf8, true), ("B", DataType::Utf8, true)]);
    let empty = vec![batch(both, vec![("A", utf8(&[])), ("B", utf8(&[]))])];
    let report = evaluate_yaml(&yaml, "ds", &empty, None, None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    let report = evaluate_yaml(&yaml, "ds", &empty, None, None, &Budget::new(Some(0), None));
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));

    let one = schema(&[("A", DataType::Utf8, true)]);
    let missing = vec![batch(one, vec![("A", utf8(&[]))])];
    let report = evaluate_yaml(&yaml, "ds", &missing, None, None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));

    let typed = schema(&[("A", DataType::Int32, true), ("B", DataType::Utf8, true)]);
    let mistyped = vec![batch(
        typed,
        vec![
            ("A", Arc::new(Int32Array::from(Vec::<i32>::new()))),
            ("B", utf8(&[])),
        ],
    )];
    let report = evaluate_yaml(&yaml, "ds", &mistyped, None, None, &Budget::default());
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
}

#[test]
fn working_budget_rejection_and_release() {
    let yaml = rule(
        "  all:\n    - name: IETESTCD\n      operator: is_not_unique_set\n      value: TIVERS",
        &[],
    );
    let batches = ti_table(&unique_within_group_rows());

    let budget = Budget::new(Some(1), None);
    let report = evaluate_yaml(&yaml, "ti.xpt", &batches, None, None, &budget);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(budget.usage(), (0, 0));

    let budget = Budget::default();
    let report = evaluate_yaml(&yaml, "ti.xpt", &batches, None, None, &budget);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    drop(report);
    assert_eq!(budget.usage(), (0, 0));
}

#[test]
fn result_limit_discards_partial_findings() {
    let yaml = rule(
        "  all:\n    - name: IETESTCD\n      operator: is_not_unique_set\n      value: TIVERS",
        &[],
    );
    let schema = schema(&[
        ("IETESTCD", DataType::Utf8, true),
        ("TIVERS", DataType::Utf8, true),
    ]);
    let make = |slice: &[(Option<&str>, Option<&str>)]| {
        let (testcd, tivers) = strings(slice);
        batch(
            schema.clone(),
            vec![("IETESTCD", testcd), ("TIVERS", tivers)],
        )
    };
    let pair = [(Some("A"), Some("1")), (Some("A"), Some("1"))];
    let probe = Budget::default();
    let report = evaluate_yaml(&yaml, "ti.xpt", &vec![make(&pair)], None, None, &probe);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 1]);
    let pair_findings = probe.usage().1;
    assert!(pair_findings > 0);
    drop(report);

    let second = vec![(Some("A"), Some("1")); 8];
    let batches = vec![make(&pair), make(&second)];
    let budget = Budget::new(None, Some(pair_findings));
    let report = evaluate_yaml(&yaml, "ti.xpt", &batches, None, None, &budget);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(report.record_findings().is_empty());
    assert_eq!(budget.usage(), (0, 0));
}

fn mh_table(slices: &[Vec<Option<&str>>]) -> Vec<RecordBatch> {
    let schema = schema(&[("MHCAT", DataType::Utf8, true)]);
    slices
        .iter()
        .map(|rows| batch(schema.clone(), vec![("MHCAT", utf8(rows))]))
        .collect()
}

#[test]
fn dataset_finding() {
    let entries = [
        DatasetEntry::new("mh")
            .with_domain("MH")
            .with_class("EVENTS"),
        DatasetEntry::new("mhmix")
            .with_domain("MH")
            .with_class("EVENTS"),
        DatasetEntry::new("mhnull")
            .with_domain("MH")
            .with_class("EVENTS"),
    ];
    let mut tables = HashMap::new();
    tables.insert(
        "mh".to_string(),
        mh_table(&[vec![Some("GENERAL")], vec![Some("GENERAL")]]),
    );
    tables.insert(
        "mhmix".to_string(),
        mh_table(&[vec![Some("GENERAL"), None]]),
    );
    tables.insert("mhnull".to_string(), mh_table(&[vec![None, None]]));
    let submission = evaluate_rule_on_submission(
        CONSTANT_COLUMN_VALUE_RULE,
        &entries,
        &Budget::default(),
        |id| Ok::<_, String>(tables.get(id).cloned()),
    )
    .unwrap();
    let mh = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "mh")
        .unwrap();
    assert_eq!(mh.status(), ExecutionStatus::Succeeded);
    assert_eq!(mh.outcome(), Some(CheckOutcome::Fail));
    let finding = mh.dataset_finding().expect("a dataset finding");
    assert_eq!(
        finding
            .failing_rows()
            .iter()
            .map(|origin| (origin.batch_ordinal, origin.row_in_batch, origin.global_row))
            .collect::<Vec<_>>(),
        [(0, 0, 0), (1, 0, 1)]
    );
    assert_eq!(finding.values().len(), 1);
    let mhcat = &finding.values()[0];
    assert_eq!(mhcat.name(), "MHCAT");
    assert_eq!(mhcat.value(), "GENERAL");
    assert_eq!(mhcat.contributions().len(), 1);
    assert_eq!(mhcat.contributions()[0].value(), "GENERAL");
    assert_eq!(
        mhcat.contributions()[0]
            .rows()
            .iter()
            .map(|origin| origin.global_row)
            .collect::<Vec<_>>(),
        [0, 1]
    );
    for id in ["mhmix", "mhnull"] {
        let report = submission
            .reports()
            .iter()
            .find(|report| report.dataset_id() == id)
            .unwrap();
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
        assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
        assert!(report.dataset_finding().is_none());
    }
}

#[test]
fn has_same_values_null_empty_and_all_equal() {
    let yaml = rule(
        "  all:\n    - name: MHCAT\n      operator: has_same_values",
        &["MHCAT"],
    );
    let eval = |slices: &[Vec<Option<&str>>]| {
        evaluate_yaml(
            &yaml,
            "mh.xpt",
            &mh_table(slices),
            "MH",
            None,
            &Budget::default(),
        )
    };
    assert_eq!(
        origins(&eval(&[vec![Some("GENERAL")], vec![Some("GENERAL")]])),
        [0, 1]
    );
    assert_eq!(origins(&eval(&[vec![None, None]])), [0, 1]);
    assert_eq!(origins(&eval(&[vec![Some(""), Some("")]])), [0, 1]);
    for slices in [
        vec![vec![Some(""), None]],
        vec![vec![Some("GENERAL"), Some("OTHER")]],
    ] {
        let report = eval(&slices);
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
        assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
        assert!(report.record_findings().is_empty());
    }
}

#[test]
fn has_same_values_broadcasts_with_a_bounded_working_set() {
    let yaml = rule(
        "  all:\n    - name: MHCAT\n      operator: has_same_values",
        &[],
    );
    let full = mh_table(&[vec![Some("GENERAL"); 100]]).remove(0);
    let mut batches = vec![full; 1_000];
    let budget = Budget::new(Some(64 * 1024), None);
    for (first, expected) in [
        ("DISEASE UNDER STUDY", CheckOutcome::Pass),
        ("GENERAL", CheckOutcome::Fail),
    ] {
        batches[0] = mh_table(&[vec![Some(first); 100]]).remove(0);
        let report = evaluate_yaml(&yaml, "mh.xpt", &batches, None, None, &budget);
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
        assert_eq!(report.outcome(), Some(expected));
        drop(report);
        assert_eq!(budget.usage(), (0, 0));
    }
}

#[test]
fn ae_decod_consistency() {
    let schema = schema(&[
        ("AEDECOD", DataType::Utf8, true),
        ("AETERM", DataType::Utf8, true),
    ]);
    let rows: [(Option<&str>, Option<&str>); 7] = [
        (Some("NAUSEA"), Some("Nausea")),
        (Some("VOMITING"), Some("Nausea")),
        (None, Some("Nausea")),
        (Some("HEADACHE"), Some("Headache")),
        (Some("MIGRAINE"), Some("Headache")),
        (Some("FEVER"), Some("Fever")),
        (Some("FEVER"), Some("Fever")),
    ];
    let make = |slice: &[(Option<&str>, Option<&str>)]| {
        let (decod, term) = strings(slice);
        batch(schema.clone(), vec![("AEDECOD", decod), ("AETERM", term)])
    };
    let report = evaluate_yaml(
        CONSISTENT_CODING_RULE,
        "ae.xpt",
        &[make(&rows[..2]), make(&rows[2..5]), make(&rows[5..])],
        "AE",
        "EVENTS",
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 1, 2, 3, 4]);
    assert_eq!(
        values(&report.record_findings()[2]),
        [
            ("AEDECOD", &OutputValue::Null),
            ("AETERM", &OutputValue::Text("Nausea".to_string())),
        ]
    );
    assert_eq!(
        values(&report.record_findings()[4]),
        [
            ("AEDECOD", &OutputValue::Text("MIGRAINE".to_string())),
            ("AETERM", &OutputValue::Text("Headache".to_string())),
        ]
    );
}

type PcRow = (
    Option<&'static str>,
    Option<i64>,
    Option<&'static str>,
    Option<i64>,
    Option<&'static str>,
    Option<&'static str>,
);

fn pc_table(rows: &[PcRow]) -> Vec<RecordBatch> {
    let schema = schema(&[
        ("DOMAIN", DataType::Utf8, true),
        ("VISITNUM", DataType::Int64, true),
        ("PCTPTREF", DataType::Utf8, true),
        ("PCTPTNUM", DataType::Int64, true),
        ("PCELTM", DataType::Utf8, true),
        ("PCTPT", DataType::Utf8, true),
    ]);
    table(
        schema,
        vec![
            (
                "DOMAIN",
                utf8(&rows.iter().map(|row| row.0).collect::<Vec<_>>()),
            ),
            (
                "VISITNUM",
                int64(&rows.iter().map(|row| row.1).collect::<Vec<_>>()),
            ),
            (
                "PCTPTREF",
                utf8(&rows.iter().map(|row| row.2).collect::<Vec<_>>()),
            ),
            (
                "PCTPTNUM",
                int64(&rows.iter().map(|row| row.3).collect::<Vec<_>>()),
            ),
            (
                "PCELTM",
                utf8(&rows.iter().map(|row| row.4).collect::<Vec<_>>()),
            ),
            (
                "PCTPT",
                utf8(&rows.iter().map(|row| row.5).collect::<Vec<_>>()),
            ),
        ],
    )
}

fn pc_rule(filters: &str) -> String {
    rule(
        &format!(
            "  all:\n    - name: --ELTM\n      operator: is_inconsistent_across_dataset\n      value: [DOMAIN, VISITNUM, --TPTREF, --TPTNUM]{filters}"
        ),
        &["--ELTM"],
    )
}

fn eval_pc(yaml: &str, rows: &[PcRow]) -> TestReport {
    evaluate_yaml(
        yaml,
        "pc.xpt",
        &pc_table(rows),
        "PC",
        None,
        &Budget::default(),
    )
}

#[test]
fn populated_columns_filter() {
    let yaml = pc_rule("\n      where_populated_columns: [--TPT, --TPTNUM, --ELTM]");
    let rows: Vec<PcRow> = vec![
        (
            Some("PC"),
            Some(1),
            Some("TRT"),
            Some(1),
            Some("4H"),
            Some("T1"),
        ),
        (
            Some("PC"),
            Some(1),
            Some("TRT"),
            Some(1),
            Some("8H"),
            Some("T1"),
        ),
        (Some("PC"), Some(1), Some("TRT"), Some(1), None, Some("T1")),
        (
            Some("PC"),
            Some(1),
            Some("TRT"),
            Some(1),
            Some("8H"),
            Some(""),
        ),
        (
            Some("PC"),
            Some(1),
            Some("TRT"),
            Some(0),
            Some("4H"),
            Some("T1"),
        ),
        (
            Some("PC"),
            Some(1),
            Some("TRT"),
            Some(0),
            Some("5H"),
            Some("T1"),
        ),
        (
            Some("PC"),
            Some(2),
            Some("TRT"),
            Some(1),
            Some("4H"),
            Some("T1"),
        ),
    ];
    let report = eval_pc(&yaml, &rows);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 1, 4, 5]);
    assert_eq!(
        values(&report.record_findings()[1]),
        [("PCELTM", &OutputValue::Text("8H".to_string()))]
    );
}

#[test]
fn partial_missing_and_flag_fallback() {
    let rows: Vec<PcRow> = vec![
        (
            Some("PC"),
            Some(1),
            Some("TRT"),
            Some(1),
            Some("4H"),
            Some("T1"),
        ),
        (
            Some("PC"),
            Some(1),
            Some("TRT"),
            Some(1),
            Some("8H"),
            Some("T1"),
        ),
        (
            Some("PC"),
            Some(1),
            Some("TRT"),
            Some(1),
            Some("8H"),
            Some(""),
        ),
    ];
    let yaml = pc_rule("\n      where_populated_columns: [--TPT, ZZABSENT]");
    assert_eq!(origins(&eval_pc(&yaml, &rows)), [0, 1]);

    let yaml = pc_rule("\n      where_populated_columns: [ZZABSENT]");
    let report = eval_pc(&yaml, &rows);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert!(
        report
            .diagnostic()
            .unwrap()
            .message
            .contains("where_populated_columns")
    );

    let yaml = pc_rule("\n      where_populated: true\n      where_populated_columns: [ZZABSENT]");
    assert_eq!(origins(&eval_pc(&yaml, &rows)), [0, 1, 2]);

    let yaml = pc_rule("\n      where_populated: false\n      where_populated_columns: [ZZABSENT]");
    assert_eq!(eval_pc(&yaml, &rows).status(), ExecutionStatus::Incomplete);

    let yaml = pc_rule("\n      where_populated: false\n      where_populated_columns: [--TPT]");
    assert_eq!(origins(&eval_pc(&yaml, &rows)), [0, 1]);
}

#[test]
fn both_filters_independently_exclude() {
    let yaml = pc_rule("\n      where_populated: true\n      where_populated_columns: [--TPT]");
    let rows: Vec<PcRow> = vec![
        (
            Some("PC"),
            Some(1),
            Some("TRT"),
            Some(1),
            Some("4H"),
            Some("T1"),
        ),
        (
            Some("PC"),
            Some(1),
            Some("TRT"),
            Some(1),
            Some("8H"),
            Some("T1"),
        ),
        (
            Some("PC"),
            Some(1),
            Some("TRT"),
            None,
            Some("8H"),
            Some("T1"),
        ),
        (
            Some("PC"),
            Some(1),
            Some("TRT"),
            None,
            Some("4H"),
            Some("T1"),
        ),
        (
            Some("PC"),
            Some(1),
            Some("TRT"),
            Some(1),
            Some("8H"),
            Some(""),
        ),
        (
            Some("PC"),
            Some(2),
            Some("TRT"),
            Some(1),
            Some("4H"),
            Some("T1"),
        ),
        (
            Some("PC"),
            Some(2),
            Some("TRT"),
            Some(1),
            Some("4H"),
            Some("T1"),
        ),
    ];
    assert_eq!(origins(&eval_pc(&yaml, &rows)), [0, 1]);
}

#[test]
fn empty_preflight() {
    let yaml = pc_rule("\n      where_populated_columns: [--TPT]");
    assert_eq!(eval_pc(&yaml, &[]).outcome(), Some(CheckOutcome::Skip));

    let yaml = pc_rule("\n      where_populated_columns: [ZZABSENT]");
    assert_eq!(eval_pc(&yaml, &[]).status(), ExecutionStatus::Incomplete);

    let schema = schema(&[
        ("DOMAIN", DataType::Utf8, true),
        ("VISITNUM", DataType::Int64, true),
        ("PCTPTREF", DataType::Utf8, true),
        ("PCTPTNUM", DataType::Int64, true),
        ("PCELTM", DataType::Utf8, true),
        ("PCTPT", DataType::Int32, true),
    ]);
    let yaml = pc_rule("\n      where_populated_columns: [--TPT]");
    let report = evaluate_yaml(
        &yaml,
        "pc.xpt",
        &[batch(
            schema,
            vec![
                ("DOMAIN", utf8(&[])),
                ("VISITNUM", int64(&[])),
                ("PCTPTREF", utf8(&[])),
                ("PCTPTNUM", int64(&[])),
                ("PCELTM", utf8(&[])),
                (
                    "PCTPT",
                    Arc::new(Int32Array::from(Vec::<Option<i32>>::new())) as ArrayRef,
                ),
            ],
        )],
        "PC",
        None,
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
}

#[test]
fn consistency_definition_rejects_do_not_load() {
    let calls = Cell::new(0);
    let define = |yaml: &str| -> TestReport {
        evaluate_yaml_loader(yaml, "ds", None, None, &Budget::default(), || {
            calls.set(calls.get() + 1);
            panic_batches()
        })
        .unwrap()
    };
    let leaf = |tail: &str| {
        rule(
            &format!("  all:\n    - name: A\n      operator: is_inconsistent_across_dataset{tail}"),
            &[],
        )
    };
    assert_eq!(
        define(&leaf("\n      value: B\n      where_populated: yes")).status(),
        ExecutionStatus::Error
    );
    assert_eq!(
        define(&leaf("\n      value: B\n      where_populated: 1")).status(),
        ExecutionStatus::Error
    );
    assert_eq!(
        define(&leaf(
            "\n      value: B\n      where_populated_columns: [B, 4]"
        ))
        .status(),
        ExecutionStatus::Error
    );
    assert_eq!(
        define(&leaf("\n      value: B\n      where_populated_columns: []")).status(),
        ExecutionStatus::Error
    );
    assert_eq!(
        define(&leaf(
            "\n      value: B\n      where_populated_columns: [$vars]"
        ))
        .status(),
        ExecutionStatus::Error
    );
    let yaml = rule(
        "  all:\n    - name: A\n      operator: has_same_values\n      value: B",
        &[],
    );
    assert_eq!(define(&yaml).status(), ExecutionStatus::Error);
    let yaml = rule(
        "  all:\n    - name: A\n      operator: is_not_unique_set\n      value: B\n      where_populated: true",
        &[],
    );
    assert_eq!(define(&yaml).status(), ExecutionStatus::Error);
    assert_eq!(calls.get(), 0);
}

/// `is_inconsistent_across_dataset` requires the key tuple in `value`.
/// Omitting it is malformed input and must reject before loading.
#[test]
fn inconsistent_across_dataset_requires_value() {
    let calls = Cell::new(0);
    let yaml = rule(
        "  all:\n    - name: A\n      operator: is_inconsistent_across_dataset",
        &[],
    );
    let report = evaluate_yaml_loader(&yaml, "ds", None, None, &Budget::default(), || {
        calls.set(calls.get() + 1);
        panic_batches()
    })
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(&*report.diagnostic().unwrap().code, "invalid_definition");
    assert_eq!(calls.get(), 0);
}

/// `where_populated_columns` is a non-empty sequence of variable
/// columns. A scalar is malformed input and must reject before loading.
#[test]
fn inconsistent_where_populated_columns_requires_sequence() {
    let calls = Cell::new(0);
    let yaml = rule(
        "  all:\n    - name: A\n      operator: is_inconsistent_across_dataset\n      value: B\n      where_populated_columns: B",
        &[],
    );
    let report = evaluate_yaml_loader(&yaml, "ds", None, None, &Budget::default(), || {
        calls.set(calls.get() + 1);
        panic_batches()
    })
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(&*report.diagnostic().unwrap().code, "invalid_definition");
    assert_eq!(calls.get(), 0);
}

#[test]
fn inconsistent_null_and_empty_are_distinct() {
    let yaml = rule(
        "  all:\n    - name: A\n      operator: is_inconsistent_across_dataset\n      value: B",
        &["A", "B"],
    );
    let report = evaluate_yaml(
        &yaml,
        "ds",
        &table(
            schema(&[("A", DataType::Utf8, true), ("B", DataType::Utf8, true)]),
            vec![
                ("A", utf8(&[None, Some(""), Some("x"), Some("x")])),
                ("B", utf8(&[None, None, Some(""), Some("")])),
            ],
        ),
        None,
        None,
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origins(&report), [0, 1]);
}

#[test]
fn epoch_empty_within_subject() {
    let schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("DSCAT", DataType::Utf8, true),
        ("DSDECOD", DataType::Utf8, true),
        ("EPOCH", DataType::Utf8, true),
    ]);
    let rows: [(Option<&str>, Option<&str>, Option<&str>, Option<&str>); 5] = [
        (Some("S1"), Some("DISPOSITION EVENT"), Some("AE"), None),
        (
            Some("S1"),
            Some("DISPOSITION EVENT"),
            Some("AE"),
            Some("SCREENING"),
        ),
        (Some("S1"), Some("OTHER"), Some("AE"), None),
        (Some("S2"), Some("DISPOSITION EVENT"), Some("AE"), None),
        (Some("S2"), Some("OTHER"), Some("AE"), None),
    ];
    let make = |slice: &[(Option<&str>, Option<&str>, Option<&str>, Option<&str>)]| {
        batch(
            schema.clone(),
            vec![
                (
                    "USUBJID",
                    utf8(&slice.iter().map(|row| row.0).collect::<Vec<_>>()),
                ),
                (
                    "DSCAT",
                    utf8(&slice.iter().map(|row| row.1).collect::<Vec<_>>()),
                ),
                (
                    "DSDECOD",
                    utf8(&slice.iter().map(|row| row.2).collect::<Vec<_>>()),
                ),
                (
                    "EPOCH",
                    utf8(&slice.iter().map(|row| row.3).collect::<Vec<_>>()),
                ),
            ],
        )
    };
    let report = evaluate_yaml(
        MULTIROW_UNIQUENESS_RULE,
        "ds.xpt",
        &[make(&rows[..1]), make(&rows[1..])],
        "DS",
        "EVENTS",
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    let origin = findings[0].origin();
    assert_eq!(
        (origin.batch_ordinal, origin.row_in_batch, origin.global_row),
        (0, 0, 0)
    );
    assert_eq!(
        values(&findings[0]),
        [
            ("DSDECOD", &OutputValue::Text("AE".to_string())),
            ("DSCAT", &OutputValue::Text("DISPOSITION EVENT".to_string())),
            ("EPOCH", &OutputValue::Null),
        ]
    );
}

fn relrec_table(
    schema: &std::sync::Arc<arrow_schema::Schema>,
    slice: &[(Option<&str>, Option<&str>)],
) -> RecordBatch {
    let (relid, usubjid) = strings(slice);
    batch(schema.clone(), vec![("RELID", relid), ("USUBJID", usubjid)])
}

#[test]
fn relid_counts_both_polarities() {
    let schema = schema(&[
        ("RELID", DataType::Utf8, true),
        ("USUBJID", DataType::Utf8, true),
    ]);
    let rows: [(Option<&str>, Option<&str>); 6] = [
        (Some("AEDS"), None),
        (Some("AEDS"), None),
        (Some("AEDS"), Some("")),
        (Some("AECM1"), Some("CDISC001")),
        (Some("AECM1"), Some("CDISC001")),
        (Some("AECM1"), Some("CDISC001")),
    ];
    let eval = |operator: &str, extra: &str| {
        let yaml = rule(
            &format!(
                "  all:\n    - name: RELID\n      operator: {operator}\n      within: USUBJID{extra}"
            ),
            &["RELID"],
        );
        evaluate_yaml(
            &yaml,
            "relrec.xpt",
            &[
                relrec_table(&schema, &rows[..4]),
                relrec_table(&schema, &rows[4..]),
            ],
            "RELREC",
            "RELATIONSHIP",
            &Budget::default(),
        )
    };
    assert_eq!(
        origins(&eval("present_on_multiple_rows_within", "")),
        [0, 1, 3, 4, 5]
    );
    assert_eq!(
        origins(&eval("not_present_on_multiple_rows_within", "")),
        [2]
    );
    assert_eq!(
        origins(&eval("present_on_multiple_rows_within", "\n      value: 2")),
        [3, 4, 5]
    );
    assert_eq!(
        origins(&eval(
            "not_present_on_multiple_rows_within",
            "\n      value: 2"
        )),
        [0, 1, 2]
    );
    let report = eval(
        "present_on_multiple_rows_within",
        "\n      value: 9223372036854775807",
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.record_findings().is_empty());
}

#[test]
fn multiple_rows_within_double_dash_and_numeric() {
    let yaml = rule(
        "  all:\n    - name: --TESTCD\n      operator: present_on_multiple_rows_within\n      within: --SEQ",
        &["--TESTCD"],
    );
    let report = evaluate_yaml(
        &yaml,
        "dm.xpt",
        &table(
            schema(&[
                ("DMTESTCD", DataType::Int64, true),
                ("DMSEQ", DataType::Utf8, true),
            ]),
            vec![
                ("DMTESTCD", int64(&[Some(1), Some(1), Some(2)])),
                ("DMSEQ", utf8(&[Some("A"), Some("A"), Some("A")])),
            ],
        ),
        "DM",
        None,
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(origins(&report), [0, 1]);
}

#[test]
fn multiple_rows_definition_rejects_do_not_load() {
    let calls = Cell::new(0);
    let define = |yaml: &str| -> TestReport {
        evaluate_yaml_loader(yaml, "ds", None, None, &Budget::default(), || {
            calls.set(calls.get() + 1);
            panic_batches()
        })
        .unwrap()
    };
    let leaf = |tail: &str| {
        rule(
            &format!(
                "  all:\n    - name: A\n      operator: present_on_multiple_rows_within{tail}"
            ),
            &[],
        )
    };
    assert_eq!(define(&leaf("")).status(), ExecutionStatus::Error);
    for tail in [
        "\n      within: [A, B]",
        "\n      within: USUBJID\n      value: 0",
        "\n      within: USUBJID\n      value: -1",
        "\n      within: USUBJID\n      value: '4'",
        "\n      within: USUBJID\n      value: 4.0",
        "\n      within: USUBJID\n      value: true",
        "\n      within: USUBJID\n      value: [4]",
        "\n      within: USUBJID\n      value: 99999999999999999999",
    ] {
        assert_eq!(
            define(&leaf(tail)).status(),
            ExecutionStatus::Error,
            "{tail}"
        );
    }
    let report = define(&leaf("\n      within: $vars"));
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(&*report.diagnostic().unwrap().code, "invalid_definition");
    let yaml = rule(
        "  all:\n    - name: [A, B]\n      operator: not_present_on_multiple_rows_within\n      within: USUBJID",
        &[],
    );
    assert_eq!(define(&yaml).status(), ExecutionStatus::Error);
    assert_eq!(calls.get(), 0);
}

#[test]
fn multiple_rows_within_empty_preflight() {
    let yaml = rule(
        "  all:\n    - name: RELID\n      operator: present_on_multiple_rows_within\n      within: USUBJID",
        &["RELID"],
    );
    let missing = table(
        schema(&[("RELID", DataType::Utf8, true)]),
        vec![("RELID", utf8(&[]))],
    );
    let missing_report = evaluate_yaml(&yaml, "ds", &missing, None, None, &Budget::default());
    assert_eq!(missing_report.status(), ExecutionStatus::Succeeded);
    assert_eq!(missing_report.outcome(), Some(CheckOutcome::Skip));
    let wrong_type = table(
        schema(&[
            ("RELID", DataType::Utf8, true),
            ("USUBJID", DataType::Int32, true),
        ]),
        vec![
            ("RELID", utf8(&[])),
            (
                "USUBJID",
                Arc::new(Int32Array::from(Vec::<Option<i32>>::new())) as ArrayRef,
            ),
        ],
    );
    assert_eq!(
        evaluate_yaml(&yaml, "ds", &wrong_type, None, None, &Budget::default()).status(),
        ExecutionStatus::Incomplete
    );
    let correct = table(
        schema(&[
            ("RELID", DataType::Utf8, true),
            ("USUBJID", DataType::Utf8, true),
        ]),
        vec![("RELID", utf8(&[])), ("USUBJID", utf8(&[]))],
    );
    assert_eq!(
        evaluate_yaml(&yaml, "ds", &correct, None, None, &Budget::default()).outcome(),
        Some(CheckOutcome::Skip)
    );
}

#[test]
fn unique_set_float32_decimal_across_batches() {
    let schema = schema(&[
        ("F", DataType::Float32, true),
        ("D", DataType::Decimal128(38, 2), true),
    ]);
    let make = |floats: &[Option<f32>], decimals: &[Option<i128>]| {
        batch(
            schema.clone(),
            vec![("F", float32(floats)), ("D", decimal128(decimals, 38, 2))],
        )
    };
    let batches = vec![
        make(&[Some(0.1), Some(f32::NAN)], &[Some(120), None]),
        make(&[], &[]),
        make(
            &[Some(0.1), Some(0.0), Some(-0.0)],
            &[Some(120), Some(0), Some(0)],
        ),
    ];
    let plan = Plan::is_not_unique_set("F", vec!["D".to_string()]);
    assert_eq!(
        tags(&plan.collect(Some(&batches), &Budget::default()).unwrap()),
        ["fail", "pass", "fail", "fail", "fail"]
    );
}

#[test]
fn inconsistent_where_populated_float32_decimal_zero() {
    let schema = schema(&[
        ("K", DataType::Utf8, true),
        ("N", DataType::Decimal128(38, 18), true),
        ("P", DataType::Float32, true),
    ]);
    let batch = batch(
        schema,
        vec![
            ("K", utf8(&[Some("A"), Some("A"), Some("A"), Some("A")])),
            (
                "N",
                decimal128(
                    &[
                        Some(0),
                        None,
                        Some(1_000_000_000_000_000_000),
                        Some(1_000_000_000_000_000_000),
                    ],
                    38,
                    18,
                ),
            ),
            ("P", float32(&[Some(0.0), Some(0.0), None, Some(1.0)])),
        ],
    );
    let plan = Plan::is_inconsistent_across_dataset(
        "N",
        vec!["K".to_string()],
        true,
        Some(vec!["P".to_string()]),
    )
    .unwrap();
    // Rows 0 and 3 participate (numeric zero is populated; null and NaN
    // filters are not). Their Decimal values differ inside key A.
    assert_eq!(
        tags(&plan.collect(Some(&[batch]), &Budget::default()).unwrap()),
        ["fail", "pass", "pass", "fail"]
    );
}

#[test]
fn multiple_rows_and_same_values_accept_numeric_widths() {
    let schema = schema(&[
        ("G", DataType::Decimal128(10, 2), true),
        ("N", DataType::Float32, true),
    ]);
    let batch = batch(
        schema,
        vec![
            ("G", decimal128(&[Some(100), Some(100), Some(200)], 10, 2)),
            ("N", float32(&[Some(0.0), Some(-0.0), Some(0.0)])),
        ],
    );
    let multiple = Plan::present_on_multiple_rows_within("N", "G", 1).unwrap();
    assert_eq!(
        tags(
            &multiple
                .collect(Some(&[batch.clone()]), &Budget::default())
                .unwrap()
        ),
        ["fail", "fail", "pass"]
    );
    let same = Plan::has_same_values("N");
    assert_eq!(
        tags(&same.collect(Some(&[batch]), &Budget::default()).unwrap()),
        ["fail", "fail", "fail"]
    );
}
