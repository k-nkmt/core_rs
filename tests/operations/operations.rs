//! Public `evaluate_rule_on_submission` acceptance tests for the
//! adopted `Operations` subset: `record_count` results compared by a
//! scalar Dataset Check (CORE-900004) and a `distinct` result feeding
//! a set-membership leaf over a second dataset (CORE-900003).

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{
    BasicMatch, Budget, CheckOutcome, Column, DatasetEntry, DomainCondition, ExecutionStatus,
    ExternalDictionaryType, JoinType, OutputValue, Plan, Rule, RuleOperation, Scope, Sensitivity,
    evaluate_rule_on_submission,
};
use std::cell::RefCell;
use std::collections::HashMap;

/// The pinned synthetic record-count fixture.
const RANDQT_COUNT_RULE: &str = r#"Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: $trt_count
      operator: equal_to
      value: 1
    - name: $randqt_count
      operator: less_than
      value: 1
Core:
  Id: SYNTH-SPEC-003
  Status: Draft
  Version: '1'
Description: "Synthetic fixture: flag TS when exactly one treatment is present but the randomization ratio record is missing."
Executability: Fully Executable
Operations:
  - filter:
      TSPARMCD: TRT
    id: $trt_count
    name: TSPARMCD
    operator: record_count
  - filter:
      TSPARMCD: RANDQT
    id: $randqt_count
    name: TSPARMCD
    operator: record_count
Outcome:
  Message: "A RANDQT record is missing although exactly one investigational treatment is present."
  Output Variables:
    - $trt_count
    - $randqt_count
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - TRIAL DESIGN
  Domains:
    Include:
      - TS
Sensitivity: Dataset
"#;

/// The pinned synthetic distinct fixture.
const ACTARMCD_ARMCD_RULE: &str = r#"Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: ACTARMCD
      operator: is_not_contained_by
      value:
        - SCRNFAIL
        - NOTASSGN
        - NOTTRT
        - UNPLAN
      value_is_literal: true
    - name: ACTARMCD
      operator: is_not_contained_by
      value: $armcd_list
Core:
  Id: SYNTH-SPEC-004
  Status: Draft
  Version: '1'
Description: "Synthetic fixture: flag actual arm values outside the trial arm definitions and the permitted unplanned values."
Executability: Fully Executable
Operations:
  - domain: TA
    id: $armcd_list
    name: ARMCD
    operator: distinct
Outcome:
  Message: "ACTARMCD is neither an ARMCD value in the TA dataset nor one of the permitted unplanned values."
  Output Variables:
    - ACTARMCD
    - ACTARM
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - SPECIAL PURPOSE
  Domains:
    Include:
      - DM
Sensitivity: Record
"#;

/// A TS target in scope for CORE-900004.
fn ts_target() -> DatasetEntry<'static> {
    DatasetEntry::new("ts-id")
        .with_domain("TS")
        .with_class("TRIAL DESIGN")
}

/// A DM target in scope for CORE-900003.
fn dm_target() -> DatasetEntry<'static> {
    DatasetEntry::new("dm-id")
        .with_domain("DM")
        .with_class("SPECIAL PURPOSE")
}

/// A TA source dataset for CORE-900003.
fn ta_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("ta-id").with_domain("TA")
}

/// A one-column `Utf8` table for `TSPARMCD`/`ARMCD`-style values.
fn text_table(column: &str, values: &[Option<&str>]) -> Vec<RecordBatch> {
    table(
        schema(&[(column, DataType::Utf8, true)]),
        vec![(column, utf8(values))],
    )
}

/// A DM table with `ACTARMCD` and `ACTARM`.
fn dm_table(actarmcd: &[Option<&str>], actarm: &[Option<&str>]) -> Vec<RecordBatch> {
    let schema = schema(&[
        ("ACTARMCD", DataType::Utf8, true),
        ("ACTARM", DataType::Utf8, true),
    ]);
    table(
        schema,
        vec![("ACTARMCD", utf8(actarmcd)), ("ACTARM", utf8(actarm))],
    )
}

/// A loader that serves a fixed map and records every requested ID.
fn map_loader<'a>(
    tables: &'a HashMap<String, Vec<RecordBatch>>,
    calls: &'a RefCell<Vec<String>>,
) -> impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, String> + 'a {
    move |id| {
        calls.borrow_mut().push(id.to_string());
        Ok(tables.get(id).cloned())
    }
}

/// Runs the submission API over `entries` and selects `selected`'s
/// own report.
fn eval<'a>(
    yaml: &str,
    selected: DatasetEntry<'_>,
    entries: &'a [DatasetEntry<'a>],
    tables: &'a HashMap<String, Vec<RecordBatch>>,
    calls: &'a RefCell<Vec<String>>,
) -> TestReport {
    TestReport::Selected(select(
        evaluate_rule_on_submission(yaml, entries, &Budget::default(), map_loader(tables, calls))
            .unwrap(),
        selected.id(),
    ))
}

/// `(name, Int64 value, source_dataset_id)` tuples of a Dataset
/// finding's scalar values.
fn scalar_tuples(report: &core_rs::RuleReport) -> Vec<(String, i64, String)> {
    report
        .dataset_finding()
        .expect("a dataset finding")
        .scalar_values()
        .iter()
        .map(|value| {
            (
                value.name().to_string(),
                match value.value() {
                    OutputValue::Int64(count) => *count,
                    other => panic!("expected Int64, got {other:?}"),
                },
                value.source_dataset_id().unwrap().to_string(),
            )
        })
        .collect()
}

// ---------------------------------------------------------------------------
// CORE-900004: scalar record_count Check
// ---------------------------------------------------------------------------

/// `[TRT]` yields `$trt_count = 1` and `$randqt_count = 0` — the check
/// fails and the Dataset finding carries typed Int64 scalar values
/// sourced from the target ID, with no row origins. The shared source
/// table is loaded exactly once.
#[test]
fn trt_only_fails() {
    let mut tables = HashMap::new();
    tables.insert("ts-id".to_string(), text_table("TSPARMCD", &[Some("TRT")]));
    let calls = RefCell::new(Vec::new());
    let report = eval(
        RANDQT_COUNT_RULE,
        ts_target(),
        &[ts_target()],
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a dataset finding");
    assert!(finding.failing_rows().is_empty());
    assert!(finding.values().is_empty());
    assert_eq!(
        scalar_tuples(&report),
        vec![
            ("$trt_count".to_string(), 1, "ts-id".to_string()),
            ("$randqt_count".to_string(), 0, "ts-id".to_string()),
        ]
    );
    assert_eq!(*calls.borrow(), vec!["ts-id".to_string()]);
}

/// A multi-batch table — `[TRT]`, an empty batch, and
/// `[OTHER, null, trt]` (the lowercase `trt` never matches the
/// case-sensitive filter) — counts once across all batches: one
/// finding, `$trt_count=1`, `$randqt_count=0`.
#[test]
fn multi_batch_finding() {
    let schema = schema(&[("TSPARMCD", DataType::Utf8, true)]);
    let batches = vec![
        batch(schema.clone(), vec![("TSPARMCD", utf8(&[Some("TRT")]))]),
        batch(schema.clone(), vec![("TSPARMCD", utf8(&[]))]),
        batch(
            schema,
            vec![("TSPARMCD", utf8(&[Some("OTHER"), None, Some("trt")]))],
        ),
    ];
    let mut tables = HashMap::new();
    tables.insert("ts-id".to_string(), batches);
    let calls = RefCell::new(Vec::new());
    let report = eval(
        RANDQT_COUNT_RULE,
        ts_target(),
        &[ts_target()],
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        scalar_tuples(&report),
        vec![
            ("$trt_count".to_string(), 1, "ts-id".to_string()),
            ("$randqt_count".to_string(), 0, "ts-id".to_string()),
        ]
    );
    assert_eq!(*calls.borrow(), vec!["ts-id".to_string()]);
}

/// `[TRT, RANDQT]` and `[TRT, TRT]` both satisfy the check.
#[test]
fn passing_tables() {
    for values in [
        vec![Some("TRT"), Some("RANDQT")],
        vec![Some("TRT"), Some("TRT")],
    ] {
        let mut tables = HashMap::new();
        tables.insert("ts-id".to_string(), text_table("TSPARMCD", &values));
        let calls = RefCell::new(Vec::new());
        let report = eval(
            RANDQT_COUNT_RULE,
            ts_target(),
            &[ts_target()],
            &tables,
            &calls,
        );
        assert_eq!(report.status(), ExecutionStatus::Succeeded, "{values:?}");
        assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
        assert!(report.dataset_finding().is_none());
        assert_eq!(*calls.borrow(), vec!["ts-id".to_string()]);
    }
}

/// A typed zero-row table counts zero rows for both operations and
/// passes; a synthetic `$trt_count == 0` variant fails with Int64 0.
#[test]
fn zero_rows() {
    let mut tables = HashMap::new();
    tables.insert("ts-id".to_string(), text_table("TSPARMCD", &[]));
    let calls = RefCell::new(Vec::new());
    let report = eval(
        RANDQT_COUNT_RULE,
        ts_target(),
        &[ts_target()],
        &tables,
        &calls,
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));

    let zero_rule = RANDQT_COUNT_RULE
        .replace(
            "    - name: $randqt_count\n      operator: less_than\n      value: 1\n",
            "",
        )
        .replace(
            "    - name: $trt_count\n      operator: equal_to\n      value: 1\n",
            "    - name: $trt_count\n      operator: equal_to\n      value: 0\n",
        )
        .replace("    - $randqt_count\n", "");
    let calls = RefCell::new(Vec::new());
    let report = eval(&zero_rule, ts_target(), &[ts_target()], &tables, &calls);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        scalar_tuples(&report),
        vec![("$trt_count".to_string(), 0, "ts-id".to_string())]
    );
}

/// Missing column, wrong declared type, and an absent table are all
/// `incomplete` — no finding.
#[test]
fn incomplete_inputs() {
    let calls = RefCell::new(Vec::new());

    // Missing TSPARMCD column: the scan input is absent, so the
    // operation is indeterminate and the rows skip.
    let mut tables = HashMap::new();
    tables.insert("ts-id".to_string(), text_table("OTHER", &[Some("TRT")]));
    let report = eval(
        RANDQT_COUNT_RULE,
        ts_target(),
        &[ts_target()],
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert!(report.dataset_finding().is_none());

    // Wrong declared type for the named column.
    let mut tables = HashMap::new();
    tables.insert(
        "ts-id".to_string(),
        table(
            schema(&[("TSPARMCD", DataType::Int64, true)]),
            vec![("TSPARMCD", int64(&[Some(1)]))],
        ),
    );
    let report = eval(
        RANDQT_COUNT_RULE,
        ts_target(),
        &[ts_target()],
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);

    // Table not provided.
    let tables = HashMap::new();
    let report = eval(
        RANDQT_COUNT_RULE,
        ts_target(),
        &[ts_target()],
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
}

// ---------------------------------------------------------------------------
// record_count filters
// ---------------------------------------------------------------------------

/// A two-column `filter` requires every condition to match: a row
/// matching only one column is not counted.
#[test]
fn two_column_filter_requires_all_matches() {
    let yaml = r#"
Check:
  all:
    - name: $both
      operator: equal_to
      value: 1
Core:
  Id: CORE-900001
  Status: Published
  Version: '1'
Description: test
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Operations:
  - filter:
      A: x
      B: y
    id: $both
    operator: record_count
Outcome:
  Message: msg
  Output Variables:
    - $both
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - TS
Sensitivity: Dataset
"#;
    let schema = schema(&[("A", DataType::Utf8, true), ("B", DataType::Utf8, true)]);
    // Row (x, z) matches A only — the count stays 0 and the check
    // does not hold.
    let mut tables = HashMap::new();
    tables.insert(
        "ts-id".to_string(),
        table(
            schema.clone(),
            vec![("A", utf8(&[Some("x")])), ("B", utf8(&[Some("z")]))],
        ),
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(yaml, ts_target(), &[ts_target()], &tables, &calls);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));

    // Row (x, y) matches both — the count is 1 and the check holds.
    let mut tables = HashMap::new();
    tables.insert(
        "ts-id".to_string(),
        table(
            schema,
            vec![("A", utf8(&[Some("x")])), ("B", utf8(&[Some("y")]))],
        ),
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(yaml, ts_target(), &[ts_target()], &tables, &calls);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        scalar_tuples(&report),
        vec![("$both".to_string(), 1, "ts-id".to_string())]
    );
}

/// A `record_count` without `filter` counts every row, including rows
/// whose `name` column is null.
#[test]
fn unfiltered_count_includes_null_names() {
    let yaml = r#"
Check:
  all:
    - name: $rows
      operator: equal_to
      value: 2
Core:
  Id: CORE-900001
  Status: Published
  Version: '1'
Description: test
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Operations:
  - id: $rows
    name: A
    operator: record_count
Outcome:
  Message: msg
  Output Variables:
    - $rows
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - TS
Sensitivity: Dataset
"#;
    let mut tables = HashMap::new();
    tables.insert("ts-id".to_string(), text_table("A", &[Some("v"), None]));
    let calls = RefCell::new(Vec::new());
    let report = eval(yaml, ts_target(), &[ts_target()], &tables, &calls);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        scalar_tuples(&report),
        vec![("$rows".to_string(), 2, "ts-id".to_string())]
    );
    assert_eq!(*calls.borrow(), vec!["ts-id".to_string()]);
}

// ---------------------------------------------------------------------------
// CORE-900003: distinct feeding a set-membership leaf
// ---------------------------------------------------------------------------

/// TA `ARMCD = [A, A, null]` over DM
/// `ACTARMCD = [A, SCRNFAIL, B, null, ""]`: global row 2 (`B`) and
/// both blank values fail, with DM origins and the ACTARM output columns.
#[test]
fn distinct_set_finding() {
    let inventory = [dm_target(), ta_entry()];
    let mut tables = HashMap::new();
    tables.insert(
        "ta-id".to_string(),
        text_table("ARMCD", &[Some("A"), Some("A"), None]),
    );
    tables.insert(
        "dm-id".to_string(),
        dm_table(
            &[Some("A"), Some("SCRNFAIL"), Some("B"), None, Some("")],
            &[
                Some("Arm A"),
                Some("Screen"),
                Some("Arm B"),
                None,
                Some("Empty"),
            ],
        ),
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(
        ACTARMCD_ARMCD_RULE,
        dm_target(),
        &inventory,
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(
        findings
            .iter()
            .map(|f| f.origin().global_row)
            .collect::<Vec<_>>(),
        [2, 3, 4]
    );
    assert_eq!(findings[0].dataset_id(), "dm-id");
    let values: Vec<(&str, &OutputValue)> = findings[0]
        .values()
        .iter()
        .map(|value| (value.name(), value.value()))
        .collect();
    assert_eq!(
        values,
        vec![
            ("ACTARMCD", &OutputValue::Text("B".to_string())),
            ("ACTARM", &OutputValue::Text("Arm B".to_string())),
        ]
    );
    let mut loaded = calls.borrow().clone();
    loaded.sort();
    assert_eq!(loaded, vec!["dm-id".to_string(), "ta-id".to_string()]);
}

/// A typed zero-row TA table leaves `A` out of the set: rows 0 (`A`)
/// and 2 (`B`) fail. Null and `""` are not members and fail too.
#[test]
fn empty_source_table() {
    let inventory = [dm_target(), ta_entry()];
    let mut tables = HashMap::new();
    tables.insert("ta-id".to_string(), text_table("ARMCD", &[]));
    tables.insert(
        "dm-id".to_string(),
        dm_table(
            &[Some("A"), Some("SCRNFAIL"), Some("B"), None, Some("")],
            &[
                Some("Arm A"),
                Some("Screen"),
                Some("Arm B"),
                None,
                Some("Empty"),
            ],
        ),
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(
        ACTARMCD_ARMCD_RULE,
        dm_target(),
        &inventory,
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, vec![0, 2, 3, 4]);
}

/// A TA source missing from the inventory makes the distinct result
/// indeterminate, so dependent leaves skip. A TA entry whose table is
/// not provided remains `incomplete`.
#[test]
fn unresolvable_source_is_incomplete() {
    let mut tables = HashMap::new();
    tables.insert(
        "dm-id".to_string(),
        dm_table(&[Some("B")], &[Some("Arm B")]),
    );

    // No TA entry in the inventory.
    let inventory = [dm_target()];
    let calls = RefCell::new(Vec::new());
    let report = eval(
        ACTARMCD_ARMCD_RULE,
        dm_target(),
        &inventory,
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));

    // The one-entry submission is itself the inventory: TA is
    // definitively unsubmitted, so the dependent leaves skip. The
    // in-scope DM target still loads.
    let report = evaluate_yaml_loader(
        ACTARMCD_ARMCD_RULE,
        "dm-id",
        Some("DM"),
        Some("SPECIAL PURPOSE"),
        &Budget::default(),
        || -> Result<&[RecordBatch], String> { Ok(tables["dm-id"].as_slice()) },
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));

    // TA listed but its table not provided.
    let inventory = [dm_target(), ta_entry()];
    let calls = RefCell::new(Vec::new());
    let report = eval(
        ACTARMCD_ARMCD_RULE,
        dm_target(),
        &inventory,
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Operations[0]")
    );
}

/// CORE-900002 shape: a `distinct` over `DM.V` feeds the
/// `is_not_contained_by` leaf and renders in `Output Variables` as a
/// typed list beside the row column — Record sensitivity only. The
/// built Dataset counterpart keeps the same check with no outputs.
#[test]
fn distinct_result_can_feed_check_and_record_output() {
    let mut tables = HashMap::new();
    tables.insert(
        "ts-id".to_string(),
        text_table("V", &[Some("A"), Some("C"), Some("D")]),
    );
    tables.insert(
        "dm-id".to_string(),
        text_table("V", &[Some("B"), Some("A"), Some("A")]),
    );
    let entries = [ts_target(), dm_target()];
    let yaml = rule_with(
        "Operations:\n  - id: $values\n    name: V\n    domain: DM\n    operator: distinct\n",
    )
    .replace(
        "    - name: A\n      operator: equal_to\n      value: x\n      value_is_literal: true\n",
        "    - name: V\n      operator: is_not_contained_by\n      value: $values\n",
    )
    .replace(
        "  Message: msg\n",
        "  Message: msg\n  Output Variables: [V, $values]\n",
    );
    let built = Rule::record_data(
        Plan::all([Plan::is_not_contained_by_operation("V", "$values", false)]),
        "msg",
        Sensitivity::Record,
    )
    .with_operations(vec![
        RuleOperation::distinct("$values", "V", None).with_domain("DM"),
    ])
    .with_output_variables(vec!["V".into(), "$values".into()])
    .with_scope(Scope::default().with_domains_include(vec!["TS".into()]));
    for (label, submission) in [
        (
            "yaml",
            evaluate_rule_on_submission(
                &yaml,
                &entries,
                &Budget::default(),
                map_loader(&tables, &RefCell::new(Vec::new())),
            )
            .unwrap(),
        ),
        (
            "built",
            built
                .evaluate_on_submission(
                    &entries,
                    &Budget::default(),
                    map_loader(&tables, &RefCell::new(Vec::new())),
                )
                .unwrap(),
        ),
    ] {
        assert_eq!(
            submission.status(),
            ExecutionStatus::Succeeded,
            "{label}: {:?}",
            submission.diagnostic()
        );
        let report = select(submission, "ts-id");
        assert_eq!(report.status(), ExecutionStatus::Succeeded, "{label}");
        assert_eq!(report.outcome(), Some(CheckOutcome::Fail), "{label}");
        let findings = report.record_findings();
        let origins: Vec<usize> = findings
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect();
        assert_eq!(origins, [1, 2], "{label}");
        for (finding, cell) in findings.iter().zip(["C", "D"]) {
            assert_eq!(
                finding.values()[0].value(),
                &OutputValue::Text(cell.to_string()),
                "{label}"
            );
            let OutputValue::StringList(list) = finding.values()[1].value() else {
                panic!(
                    "{label}: expected a list, got {:?}",
                    finding.values()[1].value()
                )
            };
            assert_eq!(list.values(), ["A", "B"], "{label}");
        }
    }

    // Dataset sensitivity folds the same failing rows into one
    // finding — the check is unchanged, the grain is reporting.
    let dataset = Rule::record_data(
        Plan::all([Plan::is_not_contained_by_operation("V", "$values", false)]),
        "msg",
        Sensitivity::Dataset,
    )
    .with_operations(vec![
        RuleOperation::distinct("$values", "V", None).with_domain("DM"),
    ])
    .with_scope(Scope::default().with_domains_include(vec!["TS".into()]));
    let submission = dataset
        .evaluate_on_submission(
            &entries,
            &Budget::default(),
            map_loader(&tables, &RefCell::new(Vec::new())),
        )
        .unwrap();
    assert_eq!(
        submission.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        submission.diagnostic()
    );
    let report = select(submission, "ts-id");
    let rows: Vec<usize> = report
        .dataset_finding()
        .expect("a dataset finding")
        .failing_rows()
        .iter()
        .map(|row| row.global_row)
        .collect();
    assert_eq!(rows, [1, 2]);
}

/// An ungrouped `distinct` over an `Int64`/`Float64` column produces
/// a numeric set; a whole-cell case-sensitive membership leaf tests
/// each cell exactly across the two numeric types — an `Int64` with
/// no exact `Float64` representation never matches a `Float64`
/// member.
#[test]
fn numeric_distinct_set_supports_exact_cross_type_membership() {
    let mut tables = HashMap::new();
    tables.insert(
        "ts-id".to_string(),
        table(
            schema(&[("V", DataType::Int64, true)]),
            vec![(
                "V",
                int64(&[
                    Some(9007199254740992),
                    Some(9007199254740993),
                    Some(0),
                    None,
                ]),
            )],
        ),
    );
    tables.insert(
        "dm-id".to_string(),
        table(
            schema(&[("V", DataType::Float64, true)]),
            vec![(
                "V",
                float64(&[Some(9007199254740992.0), Some(-0.0), Some(f64::NAN), None]),
            )],
        ),
    );
    // The set is {0.0, 2^53.0}: NaN and null drop out and -0.0
    // normalizes to 0.0. Only row 1 fails — 2^53+1 has no exact
    // Float64 representation, so it is not the 2^53 member. The
    // direct-entry form takes the computed result itself: the same
    // membership leaf, no operation id.
    let direct = Plan::is_not_contained_by_distinct(
        "V",
        core_rs::operations::distinct_typed(&tables["dm-id"], "V", Vec::new(), &Budget::default())
            .unwrap(),
    );
    assert_eq!(
        tags(
            &direct
                .collect(Some(&tables["ts-id"]), &Budget::default())
                .unwrap()
        ),
        ["pass", "fail", "pass", "fail"]
    );
    let entries = [ts_target(), dm_target()];
    let yaml = rule_with(
        "Operations:\n  - id: $values\n    name: V\n    domain: DM\n    operator: distinct\n",
    )
    .replace(
        "    - name: A\n      operator: equal_to\n      value: x\n      value_is_literal: true\n",
        "    - name: V\n      operator: is_not_contained_by\n      value: $values\n",
    )
    .replace(
        "  Message: msg\n",
        "  Message: msg\n  Output Variables: [V]\n",
    );
    let built = Rule::record_data(
        Plan::all([Plan::is_not_contained_by_operation("V", "$values", false)]),
        "msg",
        Sensitivity::Record,
    )
    .with_operations(vec![
        RuleOperation::distinct("$values", "V", None).with_domain("DM"),
    ])
    .with_output_variables(vec!["V".into()])
    .with_scope(Scope::default().with_domains_include(vec!["TS".into()]));
    for (label, submission) in [
        (
            "yaml",
            evaluate_rule_on_submission(
                &yaml,
                &entries,
                &Budget::default(),
                map_loader(&tables, &RefCell::new(Vec::new())),
            )
            .unwrap(),
        ),
        (
            "built",
            built
                .evaluate_on_submission(
                    &entries,
                    &Budget::default(),
                    map_loader(&tables, &RefCell::new(Vec::new())),
                )
                .unwrap(),
        ),
    ] {
        assert_eq!(
            submission.status(),
            ExecutionStatus::Succeeded,
            "{label}: {:?}",
            submission.diagnostic()
        );
        let report = select(submission, "ts-id");
        assert_eq!(report.status(), ExecutionStatus::Succeeded, "{label}");
        assert_eq!(report.outcome(), Some(CheckOutcome::Fail), "{label}");
        let findings = report.record_findings();
        let origins: Vec<usize> = findings
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect();
        assert_eq!(origins, [1, 3], "{label}");
        assert_eq!(
            findings[0].values()[0].value(),
            &OutputValue::Int64(9007199254740993),
            "{label}"
        );
    }

    // The membership column still binds before any row scan: a typed
    // empty target whose `V` declares text is an incomplete, not a
    // vacuous pass.
    let mut empty = HashMap::new();
    empty.insert(
        "ts-id".to_string(),
        table(
            schema(&[("V", DataType::Utf8, true)]),
            vec![("V", utf8(&[]))],
        ),
    );
    empty.insert("dm-id".to_string(), tables["dm-id"].clone());
    for (label, submission) in [
        (
            "yaml",
            evaluate_rule_on_submission(
                &yaml,
                &entries,
                &Budget::default(),
                map_loader(&empty, &RefCell::new(Vec::new())),
            )
            .unwrap(),
        ),
        (
            "built",
            built
                .evaluate_on_submission(
                    &entries,
                    &Budget::default(),
                    map_loader(&empty, &RefCell::new(Vec::new())),
                )
                .unwrap(),
        ),
    ] {
        let report = select(submission, "ts-id");
        assert_eq!(
            report.status(),
            ExecutionStatus::Incomplete,
            "{label}: {:?}",
            report.diagnostic()
        );
    }
}

/// The direct `*_distinct` membership entry: a computed empty set
/// keeps its edges (`is_contained_by` passes every row,
/// `is_not_contained_by` fails every cell), a numeric set
/// against a text column diagnoses on bind — even for a zero-row
/// table — and a code-built rule admits a computed empty set where a
/// fixed empty list is rejected.
#[test]
fn direct_distinct_membership_edges() {
    let source = table(
        schema(&[("V", DataType::Int64, true)]),
        vec![("V", int64(&[]))],
    );
    let target = table(
        schema(&[("V", DataType::Int64, true)]),
        vec![("V", int64(&[Some(0), None]))],
    );
    let empty_set = || {
        core_rs::operations::distinct_typed(&source, "V", Vec::new(), &Budget::default()).unwrap()
    };
    // A computed empty numeric set: positive containment passes,
    // negative fails every cell.
    let plan = Plan::is_contained_by_distinct("V", empty_set());
    assert_eq!(
        tags(&plan.collect(Some(&target), &Budget::default()).unwrap()),
        ["pass", "pass"]
    );
    let plan = Plan::is_not_contained_by_distinct("V", empty_set());
    assert_eq!(
        tags(&plan.collect(Some(&target), &Budget::default()).unwrap()),
        ["fail", "fail"]
    );

    // A numeric set never binds a text column — the bind runs before
    // any row scan, so a zero-row target diagnoses the same way.
    let text_target = table(
        schema(&[("V", DataType::Utf8, true)]),
        vec![("V", utf8(&[]))],
    );
    let plan = Plan::is_not_contained_by_distinct("V", empty_set());
    assert!(matches!(
        plan.collect(Some(&text_target), &Budget::default()),
        Err(core_rs::EvaluationError::IncompatibleTypes { .. })
    ));

    // A computed empty set is valid inside a code-built rule where a
    // fixed empty list is an invalid definition.
    let rule = Rule::record_data(
        Plan::all(vec![Plan::is_not_contained_by_distinct("V", empty_set())]),
        "m",
        Sensitivity::Record,
    );
    let submission = rule
        .evaluate_on_submission(
            &[DatasetEntry::new("ts")],
            &Budget::default(),
            |_| -> Result<Option<Vec<RecordBatch>>, String> { Ok(Some(target.clone())) },
        )
        .unwrap();
    let report = &submission.reports()[0];
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        submission.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
}

// ---------------------------------------------------------------------------
// Definition diagnostics
// ---------------------------------------------------------------------------

/// Wraps a body in the minimal adopted rule envelope.
fn rule_with(body: &str) -> String {
    format!(
        "Check:\n  all:\n    - name: A\n      operator: equal_to\n      value: x\n      value_is_literal: true\nCore:\n  Id: CORE-900001\n  Status: Published\n  Version: '1'\nDescription: test\nExecutability: Fully Executable\nAuthorities:\n  - Organization: CDISC\n{body}\nOutcome:\n  Message: msg\nRule Type: Record Data\nScope:\n  Classes:\n    Include:\n      - ALL\n  Domains:\n    Include:\n      - TS\nSensitivity: Record\n"
    )
}

/// The lazy single-dataset path with no inventory — the loader must
/// not run for definition-level rejections.
fn eval_no_inventory(yaml: &str) -> TestReport {
    evaluate_yaml_loader(
        yaml,
        "ts-id",
        Some("TS"),
        Some("TRIAL DESIGN"),
        &Budget::default(),
        panic_batches,
    )
    .unwrap()
}

/// A duplicate `id` is an error at the second item's path.
#[test]
fn duplicate_operation_id_is_error() {
    let yaml = rule_with(
        "Operations:\n  - id: $x\n    operator: record_count\n  - id: $x\n    operator: record_count\n",
    );
    let report = eval_no_inventory(&yaml);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Operations[1].id")
    );
}

/// Undefined `$id` references are errors — in a comparison `name` and
/// in a membership `value` alike.
#[test]
fn undefined_id_is_error() {
    let yaml = r#"
Check:
  all:
    - name: $missing
      operator: equal_to
      value: 1
Core:
  Id: CORE-900001
  Status: Published
  Version: '1'
Description: test
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Outcome:
  Message: msg
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - TS
Sensitivity: Dataset
"#;
    let report = eval_no_inventory(yaml);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Check.all[0].name")
    );
}

/// A `$id` of the wrong operation kind is an error: a set id used as
/// a count leaf, and a count id used as a set.
#[test]
fn wrong_kind_id_is_error() {
    // `distinct` id in a comparison `name`.
    let yaml = r#"
Check:
  all:
    - name: $s
      operator: equal_to
      value: 1
Core:
  Id: CORE-900001
  Status: Published
  Version: '1'
Description: test
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Operations:
  - id: $s
    name: A
    operator: distinct
Outcome:
  Message: msg
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - TS
Sensitivity: Dataset
"#;
    let report = eval_no_inventory(yaml);
    assert_eq!(report.status(), ExecutionStatus::Error);

    // `record_count` id as a membership `value`.
    let yaml = r#"
Check:
  all:
    - name: A
      operator: is_contained_by
      value: $c
Core:
  Id: CORE-900001
  Status: Published
  Version: '1'
Description: test
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Operations:
  - id: $c
    operator: record_count
Outcome:
  Message: msg
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - TS
Sensitivity: Record
"#;
    let report = eval_no_inventory(yaml);
    assert_eq!(report.status(), ExecutionStatus::Error);
}

// ---------------------------------------------------------------------------
// Recognized-but-unsupported forms and formerly rejected compositions
// ---------------------------------------------------------------------------

/// Runs the lazy single-dataset path while counting loader invocations.
/// Definition-level rejection must leave the count at zero.
fn eval_no_inventory_counting(yaml: &str, calls: &std::cell::Cell<usize>) -> TestReport {
    let batches: Vec<RecordBatch> = Vec::new();
    evaluate_yaml_loader(
        yaml,
        "ts-id",
        Some("TS"),
        Some("TRIAL DESIGN"),
        &Budget::default(),
        || {
            calls.set(calls.get() + 1);
            Ok::<_, std::convert::Infallible>(batches.as_slice())
        },
    )
    .unwrap()
}

/// Wildcard suffixes are recognized-but-unadopted and empty filter
/// strings are outside the adopted exact-match contract. Both are
/// definition-time `unsupported_definition` rejections with the filter
/// member as their logical path; neither may reach the loader.
#[test]
fn unadopted_filter_values_reject_before_loading() {
    for (value, label) in [("B%", "wildcard"), ("", "empty")] {
        let operations = format!(
            "Operations:\n  - id: $x\n    operator: record_count\n    filter:\n      A: '{value}'\n"
        );
        let calls = std::cell::Cell::new(0);
        let report = eval_no_inventory_counting(&rule_with(&operations), &calls);
        assert_eq!(report.status(), ExecutionStatus::Unsupported, "{label}");
        let diagnostic = report.diagnostic().expect("a definition diagnostic");
        assert_eq!(diagnostic.code, "unsupported_definition", "{label}");
        assert_eq!(
            diagnostic.path.as_deref(),
            Some("Operations[0].filter.A"),
            "{label}"
        );
        assert_eq!(calls.get(), 0, "{label} reached the loader");
    }
}

/// The exact `name: column` / `value: $set` operand order is valid
/// YAML but not the adopted collection-containment form (which puts
/// the set id in `name`). It remains valid-but-unsupported; undefined
/// and wrong-kind ids are covered as invalid references elsewhere.
#[test]
fn does_not_contain_set_id_operand_is_valid_but_unsupported() {
    let yaml = r#"
Check:
  all:
    - name: A
      operator: does_not_contain
      value: $s
Core:
  Id: CORE-900001
  Status: Published
  Version: '1'
Description: test
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Operations:
  - id: $s
    name: A
    operator: distinct
Outcome:
  Message: msg
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - TS
Sensitivity: Record
"#;
    let calls = std::cell::Cell::new(0);
    let report = eval_no_inventory_counting(yaml, &calls);
    assert_eq!(
        (calls.get(), report.status()),
        (0, ExecutionStatus::Unsupported),
        "diagnostic {:?}",
        report.diagnostic()
    );
    let diagnostic = report.diagnostic().expect("a definition diagnostic");
    assert_eq!(diagnostic.code, "unsupported_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Check.all[0].value"));
    assert_eq!(calls.get(), 0);
}

/// Record sensitivity is only a reporting fold. A count-only check
/// broadcasts the scalar verdict across the real rows, and a mixed
/// count+row-leaf check evaluates both inputs row by row.
#[test]
fn record_count_only_and_row_leaf_mixtures_are_positive() {
    let count_only = r#"
Check:
  all:
    - name: $c
      operator: equal_to
      value: 2
Core:
  Id: CORE-900001
  Status: Published
  Version: '1'
Description: test
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Operations:
  - id: $c
    operator: record_count
Outcome:
  Message: msg
  Output Variables: [$c]
Rule Type: Record Data
Scope:
  Classes:
    Include: [ALL]
  Domains:
    Include: [TS]
Sensitivity: Record
"#;
    let mut tables = HashMap::new();
    tables.insert(
        "ts-id".to_string(),
        text_table("A", &[Some("x"), Some("y")]),
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(count_only, ts_target(), &[ts_target()], &tables, &calls);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, vec![0, 1]);
    for finding in report.record_findings() {
        assert_eq!(finding.values().len(), 1);
        assert_eq!(finding.values()[0].name(), "$c");
        assert_eq!(finding.values()[0].value(), &OutputValue::Int64(2));
    }
    assert_eq!(*calls.borrow(), vec!["ts-id".to_string()]);

    // The CORE-900005 composition in miniature: the same scalar count
    // gates an ordinary row comparison. Only the `x` row violates;
    // both the row cell and typed count are projected.
    let mixed = count_only.replace(
        "    - name: $c\n      operator: equal_to\n      value: 2\n",
        "    - name: $c\n      operator: equal_to\n      value: 2\n    - name: A\n      operator: equal_to\n      value: x\n      value_is_literal: true\n",
    );
    let mixed = mixed.replace(
        "  Output Variables: [$c]\n",
        "  Output Variables: [A, $c]\n",
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(&mixed, ts_target(), &[ts_target()], &tables, &calls);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].origin().global_row, 0);
    let values: Vec<(&str, &OutputValue)> = findings[0]
        .values()
        .iter()
        .map(|value| (value.name(), value.value()))
        .collect();
    assert_eq!(
        values,
        vec![
            ("A", &OutputValue::Text("x".to_string())),
            ("$c", &OutputValue::Int64(2)),
        ]
    );
    assert_eq!(*calls.borrow(), vec!["ts-id".to_string()]);
}

/// Definition errors and an out-of-scope target never call the
/// loader — the panic loader proves it.
#[test]
fn definition_error_and_out_of_scope_skip_loading() {
    // Out of scope: the target is domain XX, the rule wants TS.
    let report = evaluate_yaml_loader(
        RANDQT_COUNT_RULE,
        "xx-id",
        Some("XX"),
        Some("TRIAL DESIGN"),
        &Budget::default(),
        panic_batches,
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));

    // A definition error (duplicate id) fails before scope or loads.
    let yaml = rule_with(
        "Operations:\n  - id: $x\n    operator: record_count\n  - id: $x\n    operator: record_count\n",
    );
    let report = evaluate_yaml_loader(
        &yaml,
        "ts-id",
        Some("TS"),
        Some("TRIAL DESIGN"),
        &Budget::default(),
        panic_batches,
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Error);
}

// ---------------------------------------------------------------------------
// Shared distinct sets across leaves
// ---------------------------------------------------------------------------

/// Three leaves share one `distinct` result: two case-sensitive
/// members bind the sorted set itself and one case-insensitive
/// member binds the single folded copy built per id. Under `any`
/// semantics each comparator proves its own list: row 0 (`trt` on
/// `ACTARMCD`) passes only through the folded list, row 1 (`TRT` on
/// `ARMCD`) through a case-sensitive member, and row 2 fails every
/// member. TA loads exactly once.
#[test]
fn shared_set_id_binds_multiple_leaves() {
    let yaml = r#"Check:
  any:
    - name: ACTARMCD
      operator: is_contained_by
      value: $armcd_list
    - name: ACTARM
      operator: is_contained_by
      value: $armcd_list
    - name: ACTARMCD
      operator: is_contained_by_case_insensitive
      value: $armcd_list
Core:
  Id: CORE-900001
  Status: Published
  Version: '1'
Description: test
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Operations:
  - domain: TA
    id: $armcd_list
    name: ARMCD
    operator: distinct
Outcome:
  Message: msg
  Output Variables:
    - ACTARMCD
    - ACTARM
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
    let inventory = [dm_target(), ta_entry()];
    let mut tables = HashMap::new();
    tables.insert(
        "ta-id".to_string(),
        text_table("ARMCD", &[Some("TRT"), Some("TRT"), None]),
    );
    tables.insert(
        "dm-id".to_string(),
        dm_table(
            &[Some("trt"), Some("TRT"), Some("NOPE"), Some("a")],
            &[Some("A"), Some("A"), Some("A"), Some("TRT")],
        ),
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(yaml, dm_target(), &inventory, &tables, &calls);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, vec![0, 1, 3]);
    assert_eq!(
        calls
            .borrow()
            .iter()
            .filter(|id| id.as_str() == "ta-id")
            .count(),
        1,
        "the distinct source loads once"
    );
}

/// The case-insensitive folded copy adds a real reservation on top of
/// the case-sensitive set: the minimum working budget that admits the
/// three-leaf rule is strictly larger than the one admitting the
/// same rule without the case-insensitive leaf, and every reservation
/// is released when the report drops.
#[test]
fn folded_set_copy_is_reserved_and_released() {
    let build = |ci: bool| {
        // Same leaf count either way — only the comparator differs,
        // so the peak delta isolates the folded copy's reservation.
        let third_leaf = if ci {
            "is_contained_by_case_insensitive"
        } else {
            "is_contained_by"
        };
        let ci_leaf = format!(
            "    - name: ACTARMCD\n      operator: {third_leaf}\n      value: $armcd_list\n"
        );
        format!(
            "Check:\n  any:\n    - name: ACTARMCD\n      operator: is_contained_by\n      value: $armcd_list\n{ci_leaf}Core:\n  Id: CORE-900001\n  Status: Published\n  Version: '1'\nDescription: test\nExecutability: Fully Executable\nAuthorities:\n  - Organization: CDISC\nOperations:\n  - domain: TA\n    id: $armcd_list\n    name: ARMCD\n    operator: distinct\nOutcome:\n  Message: msg\nRule Type: Record Data\nScope:\n  Classes:\n    Include:\n      - ALL\n  Domains:\n    Include:\n      - DM\nSensitivity: Record\n"
        )
    };
    let inventory = [dm_target(), ta_entry()];
    let mut tables = HashMap::new();
    tables.insert("ta-id".to_string(), text_table("ARMCD", &[Some("TRT")]));
    tables.insert(
        "dm-id".to_string(),
        dm_table(&[Some("trt")], &[Some("trt")]),
    );

    // The exact smallest working limit that admits a rule — the peak
    // outstanding reservation during its evaluation. The folded copy
    // is held alongside the case-sensitive set from binding through
    // plan drop, so the CI rule's peak exceeds the CS rule's peak by
    // the folded entries' bytes.
    let admits = |yaml: &str, limit: usize| {
        let budget = Budget::new(Some(limit), None);
        let calls = RefCell::new(Vec::new());
        let report = select(
            evaluate_rule_on_submission(yaml, &inventory, &budget, map_loader(&tables, &calls))
                .unwrap(),
            "dm-id",
        );
        let succeeded = report.status() == ExecutionStatus::Succeeded;
        drop(report);
        assert_eq!(
            budget.usage(),
            (0, 0),
            "working and result reservations release at limit {limit}"
        );
        succeeded
    };
    let minimum = |yaml: &str| {
        let mut low = 0usize;
        let mut high = 1usize;
        while !admits(yaml, high) {
            high *= 2;
        }
        while high - low > 1 {
            let mid = low + (high - low) / 2;
            if admits(yaml, mid) {
                high = mid;
            } else {
                low = mid;
            }
        }
        high
    };

    let cs_only = minimum(&build(false));
    let with_ci = minimum(&build(true));
    // TA {TRT} reserves the same accounting as `distinct` over the
    // source values before the folded copy is built — an upper bound:
    // one entry, len 3 plus the per-entry overhead.
    assert_eq!(
        with_ci - cs_only,
        3 + 32,
        "the folded copy is reserved: peak {with_ci} vs {cs_only}"
    );
}

// ---------------------------------------------------------------------------
// Code-built rules
// ---------------------------------------------------------------------------

/// The code-built CORE-900004: the same two filtered `record_count`
/// operations, the scalar `$id` check, the outputs, and the scope as
/// the pinned document.
fn built_000733() -> core_rs::Rule {
    Rule::record_data(
        Plan::all([
            Plan::equal_to(
                Column::Name("$trt_count".to_string()),
                scalar_int64(Some(1)),
            ),
            Plan::less_than(
                Column::Name("$randqt_count".to_string()),
                scalar_int64(Some(1)),
            ),
        ]),
        "A RANDQT record is missing although exactly one investigational treatment is present.",
        Sensitivity::Dataset,
    )
    .with_id("SYNTH-SPEC-003")
    .with_operations(vec![
        RuleOperation::record_count("$trt_count", Some("TSPARMCD".to_string()), None)
            .with_filter(vec![("TSPARMCD".to_string(), "TRT".to_string())]),
        RuleOperation::record_count("$randqt_count", Some("TSPARMCD".to_string()), None)
            .with_filter(vec![("TSPARMCD".to_string(), "RANDQT".to_string())]),
    ])
    .with_output_variables(vec!["$trt_count".to_string(), "$randqt_count".to_string()])
    .with_scope(
        Scope::default()
            .with_classes_include(vec!["TRIAL DESIGN".to_string()])
            .with_domains_include(vec!["TS".to_string()]),
    )
}

/// The code-built CORE-900003: a `distinct` set over `TA.ARMCD`
/// feeds a symbolic set leaf beside the fixed-list leaf.
fn built_000331() -> core_rs::Rule {
    Rule::record_data(
        Plan::all([
            Plan::is_not_contained_by(
                "ACTARMCD",
                vec![
                    "SCRNFAIL".to_string(),
                    "NOTASSGN".to_string(),
                    "NOTTRT".to_string(),
                    "UNPLAN".to_string(),
                ],
            ),
            Plan::is_not_contained_by_operation("ACTARMCD", "$armcd_list", false),
        ]),
        "ACTARMCD is neither an ARMCD value in the TA dataset nor one of the permitted unplanned values.",
        Sensitivity::Record,
    )
    .with_id("SYNTH-SPEC-004")
    .with_operations(vec![
        RuleOperation::distinct("$armcd_list", "ARMCD", None).with_domain("TA"),
    ])
    .with_output_variables(vec!["ACTARMCD".to_string(), "ACTARM".to_string()])
    .with_scope(
        Scope::default()
            .with_classes_include(vec!["SPECIAL PURPOSE".to_string()])
            .with_domains_include(vec!["DM".to_string()]),
    )
}

/// The code-built CORE-900004 produces the YAML report — same
/// status, outcome, and typed scalar values sourced from the target
/// — and loads the source table once.
#[test]
fn code_built_000733_matches_yaml() {
    let mut tables = HashMap::new();
    tables.insert("ts-id".to_string(), text_table("TSPARMCD", &[Some("TRT")]));
    let entries = [ts_target()];
    let calls = RefCell::new(Vec::new());
    let yaml = eval(RANDQT_COUNT_RULE, ts_target(), &entries, &tables, &calls);
    let yaml_loads = calls.borrow().clone();
    calls.borrow_mut().clear();
    let built = select(
        built_000733()
            .evaluate_on_submission(&entries, &Budget::default(), map_loader(&tables, &calls))
            .unwrap(),
        "ts-id",
    );
    assert_eq!(calls.borrow().as_slice(), yaml_loads.as_slice());
    assert_eq!(built.status(), yaml.status());
    assert_eq!(built.outcome(), yaml.outcome());
    assert_eq!(built.rule_id(), yaml.rule_id());
    assert_eq!(scalar_tuples(&built), scalar_tuples(&yaml));
}

/// The code-built CORE-900003 binds the symbolic set leaf to the
/// `distinct` result — same finding row, values, and provenance as
/// the YAML report — and each table loads once.
#[test]
fn code_built_000331_matches_yaml() {
    let inventory = [dm_target(), ta_entry()];
    let mut tables = HashMap::new();
    tables.insert(
        "ta-id".to_string(),
        text_table("ARMCD", &[Some("A"), Some("A"), None]),
    );
    tables.insert(
        "dm-id".to_string(),
        dm_table(
            &[Some("A"), Some("SCRNFAIL"), Some("B"), None, Some("")],
            &[
                Some("Arm A"),
                Some("Screen"),
                Some("Arm B"),
                None,
                Some("Empty"),
            ],
        ),
    );
    let calls = RefCell::new(Vec::new());
    let yaml = eval(
        ACTARMCD_ARMCD_RULE,
        dm_target(),
        &inventory,
        &tables,
        &calls,
    );
    let yaml_loads = calls.borrow().clone();
    calls.borrow_mut().clear();
    let built = select(
        built_000331()
            .evaluate_on_submission(&inventory, &Budget::default(), map_loader(&tables, &calls))
            .unwrap(),
        "dm-id",
    );
    let mut built_loads = calls.borrow().clone();
    let mut yaml_loads = yaml_loads;
    built_loads.sort();
    yaml_loads.sort();
    assert_eq!(built_loads, yaml_loads);
    assert_eq!(built.status(), yaml.status());
    assert_eq!(built.outcome(), yaml.outcome());
    let built_findings = built.record_findings();
    let yaml_findings = yaml.record_findings();
    assert_eq!(built_findings.len(), yaml_findings.len());
    for (built_finding, yaml_finding) in built_findings.iter().zip(yaml_findings) {
        assert_eq!(built_finding.dataset_id(), yaml_finding.dataset_id());
        assert_eq!(built_finding.origin(), yaml_finding.origin());
        let built_values: Vec<(&str, &OutputValue)> = built_finding
            .values()
            .iter()
            .map(|value| (value.name(), value.value()))
            .collect();
        let yaml_values: Vec<(&str, &OutputValue)> = yaml_finding
            .values()
            .iter()
            .map(|value| (value.name(), value.value()))
            .collect();
        assert_eq!(built_values, yaml_values);
    }
}

/// A typed zero-row `distinct` source yields the same two failing
/// rows as the YAML rule; a source whose dataset is never provided
/// is `incomplete` — distinct from the zero-row case.
#[test]
fn code_built_000331_empty_and_missing_source() {
    let inventory = [dm_target(), ta_entry()];
    let mut tables = HashMap::new();
    tables.insert("ta-id".to_string(), text_table("ARMCD", &[]));
    tables.insert(
        "dm-id".to_string(),
        dm_table(
            &[Some("A"), Some("SCRNFAIL"), Some("B"), None, Some("")],
            &[
                Some("Arm A"),
                Some("Screen"),
                Some("Arm B"),
                None,
                Some("Empty"),
            ],
        ),
    );
    let calls = RefCell::new(Vec::new());
    let built = select(
        built_000331()
            .evaluate_on_submission(&inventory, &Budget::default(), map_loader(&tables, &calls))
            .unwrap(),
        "dm-id",
    );
    let rows: Vec<usize> = built
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, vec![0, 2, 3, 4]);

    let mut tables = HashMap::new();
    tables.insert(
        "dm-id".to_string(),
        dm_table(&[Some("B")], &[Some("Arm B")]),
    );
    let calls = RefCell::new(Vec::new());
    let built = select(
        built_000331()
            .evaluate_on_submission(&inventory, &Budget::default(), map_loader(&tables, &calls))
            .unwrap(),
        "dm-id",
    );
    assert_eq!(built.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        built.diagnostic().unwrap().path.as_deref(),
        Some("Operations[0]")
    );
}

/// A symbolic-set leaf shared across 24 `all`/`any` group levels —
/// the DAG binding memoizes on node identity — resolves the
/// `distinct` source through exactly one loader call, expands the
/// `--`-prefixed check name against the target domain, and folds the
/// case-insensitive comparison (`a` source matches `A` cell).
#[test]
fn code_built_shared_set_subtree() {
    let mut check = Plan::is_contained_by_operation("--ARMCD", "$armcd_list", true);
    for level in 0..24 {
        let pair = [check.clone(), check];
        check = if level % 2 == 0 {
            Plan::all(pair)
        } else {
            Plan::any(pair)
        };
    }
    let rule = Rule::record_data(check, "msg", Sensitivity::Record)
        .with_operations(vec![
            RuleOperation::distinct("$armcd_list", "ARMCD", None).with_domain("TA"),
        ])
        .with_scope(
            Scope::default()
                .with_classes_include(vec!["SPECIAL PURPOSE".to_string()])
                .with_domains_include(vec!["DM".to_string()]),
        );
    let inventory = [dm_target(), ta_entry()];
    let mut tables = HashMap::new();
    tables.insert("ta-id".to_string(), text_table("ARMCD", &[Some("a")]));
    tables.insert(
        "dm-id".to_string(),
        text_table("DMARMCD", &[Some("B"), Some("A")]),
    );
    let calls = RefCell::new(Vec::new());
    let built = select(
        rule.evaluate_on_submission(&inventory, &Budget::default(), map_loader(&tables, &calls))
            .unwrap(),
        "dm-id",
    );
    assert_eq!(built.status(), ExecutionStatus::Succeeded);
    assert_eq!(built.outcome(), Some(CheckOutcome::Fail));
    let rows: Vec<usize> = built
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, vec![1]);
    let loads = calls.borrow();
    assert_eq!(
        loads.iter().filter(|id| id.as_str() == "ta-id").count(),
        1,
        "the shared set binds once: {loads:?}"
    );
}

/// A `--`-prefixed `name`/`filter` expands against the operation
/// source domain — here the target itself — at bind time. The one
/// `TRT` row makes `$trt_count = 1`: `equal_to 1` fails and the
/// Dataset finding carries the projected count.
#[test]
fn code_built_prefixed_operation_columns() {
    let rule = Rule::record_data(
        Plan::all([Plan::equal_to(
            Column::Name("$trt_count".to_string()),
            scalar_int64(Some(1)),
        )]),
        "msg",
        Sensitivity::Dataset,
    )
    .with_operations(vec![
        RuleOperation::record_count("$trt_count", Some("--PARMCD".to_string()), None)
            .with_filter(vec![("--PARMCD".to_string(), "TRT".to_string())]),
    ])
    .with_output_variables(vec!["$trt_count".to_string()])
    .with_scope(
        Scope::default()
            .with_classes_include(vec!["TRIAL DESIGN".to_string()])
            .with_domains_include(vec!["TS".to_string()]),
    );
    let mut tables = HashMap::new();
    tables.insert("ts-id".to_string(), text_table("TSPARMCD", &[Some("TRT")]));
    let entries = [ts_target()];
    let calls = RefCell::new(Vec::new());
    let built = select(
        rule.evaluate_on_submission(&entries, &Budget::default(), map_loader(&tables, &calls))
            .unwrap(),
        "ts-id",
    );
    assert_eq!(built.status(), ExecutionStatus::Succeeded);
    assert_eq!(built.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        scalar_tuples(&built),
        vec![("$trt_count".to_string(), 1, "ts-id".to_string())]
    );
}

/// A symbolic set leaf evaluated through `Plan::collect` — with no
/// rule to bind it — is `InvalidDefinition` before any input.
#[test]
fn code_built_symbolic_set_rejects_direct_collect() {
    use core_rs::EvaluationError;
    let plan = Plan::all([Plan::is_contained_by_operation("V", "$s", false)]);
    assert!(matches!(
        plan.collect(None, &Budget::default()),
        Err(EvaluationError::InvalidDefinition { .. })
    ));
}

/// Code-built operation definitions reject the same shapes the YAML
/// decoder does. Structural errors win over recognized-but-unadopted
/// wildcard text in the same filter, and every rejection occurs before
/// inventory resolution or table loading.
#[test]
fn code_built_operation_rejections() {
    let target = ts_target();
    let check = |name: &str| {
        Plan::all([Plan::equal_to(
            Column::Name(name.to_string()),
            scalar_int64(Some(1)),
        )])
    };
    let errors = [
        (
            Rule::record_data(check("$c"), "m", Sensitivity::Dataset)
                .with_operations(vec![RuleOperation::record_count("c", None, None)]),
            "Operations[0].id",
        ),
        (
            Rule::record_data(check("$c"), "m", Sensitivity::Dataset).with_operations(vec![
                RuleOperation::record_count("$c", None, None),
                RuleOperation::record_count("$c", None, None),
            ]),
            "Operations[1].id",
        ),
        (
            Rule::record_data(check("$missing"), "m", Sensitivity::Dataset)
                .with_operations(vec![RuleOperation::record_count("$c", None, None)]),
            "Check.all[0].name",
        ),
        (
            Rule::record_data(check("$c"), "m", Sensitivity::Dataset)
                .with_operations(vec![RuleOperation::distinct("$c", "V", None)]),
            "Check.all[0].name",
        ),
        (
            Rule::record_data(
                Plan::all([Plan::is_contained_by_operation("V", "s", false)]),
                "m",
                Sensitivity::Record,
            )
            .with_operations(vec![RuleOperation::distinct("$s", "V", None)]),
            "Check.all[0].value",
        ),
        (
            Rule::record_data(
                Plan::all([Plan::is_contained_by_operation("V", "$s", false)]),
                "m",
                Sensitivity::Record,
            )
            .with_operations(vec![RuleOperation::record_count("$s", None, None)]),
            "Check.all[0]",
        ),
        (
            Rule::record_data(check("$c"), "m", Sensitivity::Dataset)
                .with_operations(vec![RuleOperation::record_count("$c", None, None)])
                .with_output_variables(vec!["$other".to_string()]),
            "Outcome.Output Variables[0]",
        ),
        (
            Rule::record_data(check("$c"), "m", Sensitivity::Dataset).with_operations(vec![
                RuleOperation::record_count("$c", None, None).with_filter(vec![
                    ("V".to_string(), "x%".to_string()),
                    ("V".to_string(), "y".to_string()),
                ]),
            ]),
            "Operations[0].filter.V",
        ),
        (
            Rule::record_data(check("$c"), "m", Sensitivity::Dataset).with_operations(vec![
                RuleOperation::record_count("$c", Some("$other".to_string()), None),
            ]),
            "Operations[0].name",
        ),
    ];
    for (index, (rule, path)) in errors.iter().enumerate() {
        let calls = RefCell::new(Vec::new());
        let report = rule
            .evaluate_on_submission(&[target], &Budget::default(), |id| {
                calls.borrow_mut().push(id.to_string());
                Ok::<_, String>(Some(text_table("V", &[Some("x")])))
            })
            .unwrap();
        assert_eq!(
            report.status(),
            ExecutionStatus::Error,
            "case {index}: diagnostic {:?}, loader calls {:?}",
            report.diagnostic(),
            calls.borrow()
        );
        let diagnostic = report
            .diagnostic()
            .expect("a rejected definition carries a diagnostic");
        assert_eq!(diagnostic.code, "invalid_definition", "case {index}");
        assert_eq!(
            diagnostic.path.as_deref(),
            Some(*path),
            "case {index}: {:?}",
            diagnostic
        );
        assert!(report.reports().is_empty(), "case {index}");
        assert!(calls.borrow().is_empty(), "case {index} loaded input");
    }
}

/// Code-built count-only and count+row-leaf rules are positive
/// compositions under Record sensitivity. The scalar count is computed
/// once and broadcast; it is not a shape violation.
#[test]
fn code_built_record_count_compositions_are_positive() {
    let entries = [ts_target()];
    let mut tables = HashMap::new();
    tables.insert(
        "ts-id".to_string(),
        text_table("V", &[Some("x"), Some("y")]),
    );
    let count_operation = || RuleOperation::record_count("$c", None, None);
    let count_leaf = || Plan::equal_to(Column::Name("$c".to_string()), scalar_int64(Some(2)));

    let count_only = Rule::record_data(Plan::all([count_leaf()]), "m", Sensitivity::Record)
        .with_operations(vec![count_operation()])
        .with_output_variables(vec!["$c".to_string()]);
    let calls = RefCell::new(Vec::new());
    let report = select(
        count_only
            .evaluate_on_submission(&entries, &Budget::default(), map_loader(&tables, &calls))
            .unwrap(),
        "ts-id",
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, vec![0, 1]);
    for finding in report.record_findings() {
        assert_eq!(finding.values()[0].name(), "$c");
        assert_eq!(finding.values()[0].value(), &OutputValue::Int64(2));
    }
    assert_eq!(*calls.borrow(), vec!["ts-id".to_string()]);

    let mixed = Rule::record_data(
        Plan::all([
            count_leaf(),
            Plan::exists("V"),
            Plan::equal_to(Column::Name("V".to_string()), scalar_utf8(Some("x"))),
        ]),
        "m",
        Sensitivity::Record,
    )
    .with_operations(vec![count_operation()])
    .with_output_variables(vec!["V".to_string(), "$c".to_string()]);
    let calls = RefCell::new(Vec::new());
    let report = select(
        mixed
            .evaluate_on_submission(&entries, &Budget::default(), map_loader(&tables, &calls))
            .unwrap(),
        "ts-id",
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].origin().global_row, 0);
    let values: Vec<(&str, &OutputValue)> = findings[0]
        .values()
        .iter()
        .map(|value| (value.name(), value.value()))
        .collect();
    assert_eq!(
        values,
        vec![
            ("V", &OutputValue::Text("x".to_string())),
            ("$c", &OutputValue::Int64(2)),
        ]
    );
    assert_eq!(*calls.borrow(), vec!["ts-id".to_string()]);
}

/// Dataset sensitivity accepts a scalar count beside an ungrouped
/// `distinct` list. Both are first-class typed scalar outputs even
/// when the Check consumes only the count.
#[test]
fn code_built_dataset_count_and_list_outputs_compose() {
    let rule = Rule::record_data(
        Plan::all([Plan::equal_to(
            Column::Name("$c".to_string()),
            scalar_int64(Some(2)),
        )]),
        "m",
        Sensitivity::Dataset,
    )
    .with_operations(vec![
        RuleOperation::record_count("$c", None, None),
        RuleOperation::distinct("$s", "V", None),
    ])
    .with_output_variables(vec!["$c".to_string(), "$s".to_string()]);
    let entries = [ts_target()];
    let mut tables = HashMap::new();
    tables.insert(
        "ts-id".to_string(),
        text_table("V", &[Some("x"), Some("y")]),
    );
    let calls = RefCell::new(Vec::new());
    let report = select(
        rule.evaluate_on_submission(&entries, &Budget::default(), map_loader(&tables, &calls))
            .unwrap(),
        "ts-id",
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a dataset finding");
    assert!(finding.failing_rows().is_empty());
    let scalars = finding.scalar_values();
    assert_eq!(scalars.len(), 2);
    assert_eq!(scalars[0].name(), "$c");
    assert_eq!(scalars[0].value(), &OutputValue::Int64(2));
    assert_eq!(scalars[0].source_dataset_id(), Some("ts-id"));
    assert_eq!(scalars[1].name(), "$s");
    let OutputValue::StringList(list) = scalars[1].value() else {
        panic!("expected a typed string list")
    };
    assert_eq!(list.values(), ["x", "y"]);
    assert_eq!(*calls.borrow(), vec!["ts-id".to_string()]);
}

/// A grouped count, an independent ungrouped distinct set, and a
/// canonical `--` group key compose. `TSG` is the expansion of `--G`
/// in the TS target domain.
#[test]
fn code_built_grouped_count_distinct_and_prefixed_key_compose() {
    let rule = Rule::record_data(
        Plan::all([Plan::equal_to(
            Column::Name("$g".to_string()),
            scalar_int64(Some(2)),
        )]),
        "m",
        Sensitivity::Record,
    )
    .with_operations(vec![
        RuleOperation::record_count("$g", None, Some(vec!["--G".to_string()])),
        RuleOperation::distinct("$s", "V", None),
    ])
    .with_output_variables(vec!["$g".to_string(), "$s".to_string()]);
    let entries = [ts_target()];
    let mut tables = HashMap::new();
    tables.insert(
        "ts-id".to_string(),
        table(
            schema(&[("TSG", DataType::Utf8, true), ("V", DataType::Utf8, true)]),
            vec![
                ("TSG", utf8(&[Some("x"), Some("x"), Some("y")])),
                ("V", utf8(&[Some("b"), Some("a"), Some("b")])),
            ],
        ),
    );
    let calls = RefCell::new(Vec::new());
    let report = select(
        rule.evaluate_on_submission(&entries, &Budget::default(), map_loader(&tables, &calls))
            .unwrap(),
        "ts-id",
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, vec![0, 1]);
    for finding in report.record_findings() {
        assert_eq!(finding.values()[0].name(), "$g");
        assert_eq!(finding.values()[0].value(), &OutputValue::Int64(2));
        assert_eq!(finding.values()[1].name(), "$s");
        let OutputValue::StringList(list) = finding.values()[1].value() else {
            panic!("expected a typed string list")
        };
        assert_eq!(list.values(), ["a", "b"]);
    }
    assert_eq!(*calls.borrow(), vec!["ts-id".to_string()]);
}

/// Dataset sensitivity folds the same grouped-count row scan into one
/// dataset finding; the grouped operation itself is not a prohibited
/// shape.
#[test]
fn code_built_dataset_grouped_count_is_a_row_scan_composition() {
    let rule = Rule::record_data(
        Plan::all([Plan::equal_to(
            Column::Name("$g".to_string()),
            scalar_int64(Some(2)),
        )]),
        "m",
        Sensitivity::Dataset,
    )
    .with_operations(vec![RuleOperation::record_count(
        "$g",
        None,
        Some(vec!["G".to_string()]),
    )])
    .with_output_variables(vec!["G".to_string()]);
    let entries = [ts_target()];
    let mut tables = HashMap::new();
    tables.insert(
        "ts-id".to_string(),
        text_table("G", &[Some("x"), Some("x"), Some("y")]),
    );
    let calls = RefCell::new(Vec::new());
    let report = select(
        rule.evaluate_on_submission(&entries, &Budget::default(), map_loader(&tables, &calls))
            .unwrap(),
        "ts-id",
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a dataset finding");
    let rows: Vec<usize> = finding
        .failing_rows()
        .iter()
        .map(|row| row.global_row)
        .collect();
    assert_eq!(rows, vec![0, 1]);
    assert_eq!(finding.values()[0].name(), "G");
    assert_eq!(finding.values()[0].value(), "x, y");
    assert_eq!(*calls.borrow(), vec!["ts-id".to_string()]);
}

/// A scalar count composes with a Basic match. The joined row leaf
/// selects the failing pair while the count remains a typed scalar
/// output.
#[test]
fn code_built_count_composes_with_a_basic_match() {
    let rule = Rule::record_data(
        Plan::all([
            Plan::equal_to(Column::Name("$c".to_string()), scalar_int64(Some(2))),
            Plan::equal_to(Column::Name("DTHFL".to_string()), scalar_utf8(Some("Y"))),
        ]),
        "m",
        Sensitivity::Dataset,
    )
    .with_operations(vec![RuleOperation::record_count("$c", None, None)])
    .with_basic_match(BasicMatch::new(
        "DM",
        vec![("USUBJID".to_string(), "USUBJID".to_string())],
        JoinType::Inner,
    ))
    .with_output_variables(vec!["$c".to_string()]);
    let dm = DatasetEntry::new("dm-id").with_name("DM").with_domain("DM");
    let entries = [ts_target(), dm];
    let mut tables = HashMap::new();
    tables.insert(
        "ts-id".to_string(),
        table(
            schema(&[("USUBJID", DataType::Utf8, true)]),
            vec![("USUBJID", utf8(&[Some("A"), Some("B")]))],
        ),
    );
    tables.insert(
        "dm-id".to_string(),
        table(
            schema(&[
                ("USUBJID", DataType::Utf8, true),
                ("DTHFL", DataType::Utf8, true),
            ]),
            vec![
                ("USUBJID", utf8(&[Some("A"), Some("B")])),
                ("DTHFL", utf8(&[Some("Y"), Some("N")])),
            ],
        ),
    );
    let calls = RefCell::new(Vec::new());
    let report = select(
        rule.evaluate_on_submission(&entries, &Budget::default(), map_loader(&tables, &calls))
            .unwrap(),
        "ts-id",
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a dataset finding");
    assert_eq!(finding.matched_rows().len(), 1);
    assert_eq!(finding.matched_rows()[0].left().global_row, 0);
    assert_eq!(
        finding.matched_rows()[0].right().map(|row| row.global_row),
        Some(0)
    );
    assert_eq!(finding.scalar_values()[0].name(), "$c");
    assert_eq!(finding.scalar_values()[0].value(), &OutputValue::Int64(2));
    assert_eq!(
        finding.scalar_values()[0].source_dataset_id(),
        Some("ts-id")
    );
    let mut loads = calls.borrow().clone();
    loads.sort();
    assert_eq!(loads, vec!["dm-id".to_string(), "ts-id".to_string()]);
}

/// Recognized-but-unadopted operation inputs remain definition-level
/// unsupported shapes before loading.
#[test]
fn code_built_operation_unsupported_shapes_are_precise() {
    let count_check = || {
        Plan::all([Plan::equal_to(
            Column::Name("$c".to_string()),
            scalar_int64(Some(1)),
        )])
    };
    for (index, operation) in [
        RuleOperation::record_count("$c", None, None)
            .with_filter(vec![("V".to_string(), "x%".to_string())]),
        RuleOperation::record_count("$c", None, None).with_domain("ALL"),
    ]
    .into_iter()
    .enumerate()
    {
        let expected_path = if index == 0 {
            "Operations[0].filter.V"
        } else {
            "Operations[0].domain"
        };
        let calls = RefCell::new(Vec::new());
        let rule = Rule::record_data(count_check(), "m", Sensitivity::Dataset)
            .with_operations(vec![operation]);
        let report = rule
            .evaluate_on_submission(&[ts_target()], &Budget::default(), |id| {
                calls.borrow_mut().push(id.to_string());
                Ok::<_, String>(Some(text_table("V", &[Some("x")])))
            })
            .unwrap();
        assert_eq!(
            report.status(),
            ExecutionStatus::Unsupported,
            "case {index}: diagnostic {:?}, loader calls {:?}",
            report.diagnostic(),
            calls.borrow()
        );
        let diagnostic = report.diagnostic().expect("a definition diagnostic");
        assert_eq!(diagnostic.code, "unsupported_definition", "case {index}");
        assert_eq!(
            diagnostic.path.as_deref(),
            Some(expected_path),
            "case {index}"
        );
        assert!(calls.borrow().is_empty(), "case {index} loaded input");
    }
}

/// Domain Presence table-reading scalar operations are valid definitions
/// but an explicit runtime implementation gap. Row-aligned operations are
/// rejected at definition time because they have no Domain Presence
/// rowspace. Neither form touches the loader.
#[test]
fn domain_presence_table_operations_are_valid_but_unsupported() {
    let runtime_unsupported = vec![
        RuleOperation::record_count("$c", None, None),
        RuleOperation::variable_is_null("$null", "TSPARMCD"),
    ];
    for (index, operation) in runtime_unsupported.into_iter().enumerate() {
        let rule =
            Rule::domain_presence(DomainCondition::all([DomainCondition::exists("TS")]), "m")
                .with_operations(vec![operation]);
        let entries = [ts_target()];
        let calls = RefCell::new(Vec::new());
        let submission = rule
            .evaluate_on_submission(
                &entries,
                &Budget::default(),
                map_loader(&HashMap::new(), &calls),
            )
            .unwrap();
        let report = select(submission, "ts-id");
        assert_eq!(
            report.status(),
            ExecutionStatus::Unsupported,
            "runtime case {index}: {:?}",
            report.diagnostic()
        );
        let diagnostic = report.diagnostic().expect("a runtime diagnostic");
        assert_eq!(diagnostic.code, "unsupported", "runtime case {index}");
        assert_eq!(
            diagnostic.path.as_deref(),
            Some("Operations[0]"),
            "runtime case {index}"
        );
        assert!(
            calls.borrow().is_empty(),
            "runtime case {index} loaded input"
        );
    }

    let definition_unsupported = vec![
        RuleOperation::split_by("$split", "TSPARMCD", ","),
        RuleOperation::valid_external_dictionary_code(
            "$valid",
            "TSPARMCD",
            ExternalDictionaryType::Meddra,
            Some("PT".to_string()),
            true,
        ),
    ];
    for (index, operation) in definition_unsupported.into_iter().enumerate() {
        let rule =
            Rule::domain_presence(DomainCondition::all([DomainCondition::exists("TS")]), "m")
                .with_operations(vec![operation]);
        let entries = [ts_target()];
        let calls = RefCell::new(Vec::new());
        let submission = rule
            .evaluate_on_submission(
                &entries,
                &Budget::default(),
                map_loader(&HashMap::new(), &calls),
            )
            .unwrap();
        assert_eq!(
            submission.status(),
            ExecutionStatus::Unsupported,
            "definition case {index}: {:?}",
            submission.diagnostic()
        );
        let diagnostic = submission.diagnostic().expect("a definition diagnostic");
        assert_eq!(
            diagnostic.code, "unsupported_definition",
            "definition case {index}"
        );
        assert_eq!(
            diagnostic.path.as_deref(),
            Some("Operations[0]"),
            "definition case {index}"
        );
        assert!(
            calls.borrow().is_empty(),
            "definition case {index} loaded input"
        );
    }
}

fn variable_is_null_domain_rule(expected: bool) -> String {
    format!(
        "Core:\n  Id: TESTVARNULL\n  Version: \"1\"\n  Status: Draft\n\
         Description: variable null test\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Dataset\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [TS]\n\
         Operations:\n  - id: $null\n    operator: variable_is_null\n    name: A\n    domain: DM\n\
         Outcome:\n  Message: null result\n  Output Variables: [$null]\n\
         Check:\n  all:\n    - name: $null\n      operator: equal_to\n      value: {expected}\n"
    )
}

fn boolean_scalar_output(report: &core_rs::RuleReport, name: &str) -> bool {
    let value = report
        .dataset_finding()
        .expect("a dataset finding")
        .scalar_values()
        .iter()
        .find(|value| value.name() == name)
        .unwrap_or_else(|| panic!("missing scalar output {name}"));
    match value.value() {
        OutputValue::Boolean(value) => *value,
        other => panic!("{name} is not a Boolean scalar: {other:?}"),
    }
}

fn eval_variable_is_null_domain(
    expected: bool,
    dm_values: &[Option<&str>],
    include_dm: bool,
) -> TestReport {
    let yaml = variable_is_null_domain_rule(expected);
    let target = ts_target();
    let dm_entry = DatasetEntry::new("dm-id").with_domain("DM");
    let entries = if include_dm {
        vec![target, dm_entry]
    } else {
        vec![target]
    };
    let mut tables = HashMap::new();
    tables.insert("ts-id".to_string(), text_table("TSPARMCD", &[Some("TRT")]));
    if include_dm {
        tables.insert("dm-id".to_string(), text_table("A", dm_values));
    }
    let calls = RefCell::new(Vec::new());
    eval(&yaml, ts_target(), &entries, &tables, &calls)
}

#[test]
fn variable_is_null_accepts_an_explicit_yaml_domain() {
    let report = eval_variable_is_null_domain(false, &[None, Some("x")], true);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert!(!boolean_scalar_output(&report, "$null"));

    let report = eval_variable_is_null_domain(true, &[None, Some("")], true);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert!(boolean_scalar_output(&report, "$null"));
}

#[test]
fn variable_is_null_missing_column_is_null_and_missing_source_is_indeterminate() {
    let yaml = variable_is_null_domain_rule(true);
    let target = ts_target();
    let dm_entry = DatasetEntry::new("dm-id").with_domain("DM");
    let entries = [target, dm_entry];
    let mut tables = HashMap::new();
    tables.insert("ts-id".to_string(), text_table("TSPARMCD", &[Some("TRT")]));
    tables.insert("dm-id".to_string(), text_table("B", &[Some("x")]));
    let calls = RefCell::new(Vec::new());
    let report = eval(&yaml, ts_target(), &entries, &tables, &calls);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert!(boolean_scalar_output(&report, "$null"));

    let report = eval_variable_is_null_domain(true, &[None], false);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert!(report.dataset_finding().is_none());
}
