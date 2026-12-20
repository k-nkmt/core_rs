//! Public `evaluate_rule_on_submission` acceptance tests for the
//! adopted basic `Match Datasets`: a `Record Data` + `Sensitivity:
//! Record` rule joining the target to one right dataset by keys
//! (CORE-900002 and the spec's pair-expansion cases).

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::RowOrigin;
use core_rs::{
    BasicMatch, Budget, CheckOutcome, Column, DatasetEntry, DomainCondition, ExecutionStatus,
    JoinType, Operand, OutputValue, Plan, Rule, RuleOperation, Scope, Sensitivity,
    evaluate_rule_on_submission,
};
use std::cell::RefCell;
use std::collections::HashMap;

/// The pinned synthetic death-flag match fixture.
const MS_MB_PRESENCE_RULE: &str = r#"Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: SSSTRESC
      operator: equal_to
      value: DEAD
      value_is_literal: true
    - name: DTHFL
      operator: not_equal_to
      value: Y
      value_is_literal: true
Core:
  Id: SYNTH-SPEC-002
  Status: Draft
  Version: '1'
Description: "Synthetic fixture: flag subjects whose survival status is dead without a death flag in DM."
Executability: Fully Executable
Match Datasets:
  - Keys:
      - USUBJID
    Name: SS
Outcome:
  Message: "DTHFL in the DM dataset is not 'Y' although SSSTRESC in the SS dataset is 'DEAD'."
  Output Variables:
    - DTHFL
    - SSTESTCD
    - SSSTRESC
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

/// A DM target in scope for CORE-900002.
fn dm_target() -> DatasetEntry<'static> {
    DatasetEntry::new("dm-id")
        .with_domain("DM")
        .with_class("SPECIAL PURPOSE")
}

/// The SS match source for CORE-900002.
fn ss_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("ss-id").with_name("SS").with_domain("SS")
}

/// A TV match source for qualified-name cases.
fn tv_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("tv-id").with_name("TV").with_domain("TV")
}

/// A single-column `Utf8` table.
fn text_table(column: &str, values: &[Option<&str>]) -> Vec<RecordBatch> {
    table(
        schema(&[(column, DataType::Utf8, true)]),
        vec![(column, utf8(values))],
    )
}

/// A two-column `Utf8` table.
fn two_text_table(
    left: &str,
    right: &str,
    left_values: &[Option<&str>],
    right_values: &[Option<&str>],
) -> Vec<RecordBatch> {
    let schema = schema(&[(left, DataType::Utf8, true), (right, DataType::Utf8, true)]);
    table(
        schema,
        vec![(left, utf8(left_values)), (right, utf8(right_values))],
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

/// `(left global_row, right global_row)` pairs of the findings.
fn origin_pairs(report: &core_rs::RuleReport) -> Vec<(usize, Option<usize>)> {
    report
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
        .collect()
}

/// A minimal match rule joining `K` on the named dataset, with a
/// check leaf that fails every row (`exists` on the joined key column
/// holds for all rows).
fn match_rule(join: &str, keys: &str, outputs: &[&str]) -> String {
    let outputs_yaml = if outputs.is_empty() {
        String::new()
    } else {
        format!(
            "  Output Variables:\n{}\n",
            outputs
                .iter()
                .map(|name| format!("    - {name}"))
                .collect::<Vec<_>>()
                .join("\n")
        )
    };
    let join_yaml = if join.is_empty() {
        String::new()
    } else {
        format!("    Join Type: {join}\n")
    };
    format!(
        "Check:\n  all:\n    - name: K\n      operator: exists\nCore:\n  Id: CORE-900001\n  Status: Published\n  Version: '1'\nDescription: test\nExecutability: Fully Executable\nAuthorities:\n  - Organization: CDISC\nMatch Datasets:\n  - Name: TV\n{join_yaml}    Keys:\n{keys}Outcome:\n  Message: msg\n{outputs_yaml}Rule Type: Record Data\nScope:\n  Classes:\n    Include:\n      - ALL\n  Domains:\n    Include:\n      - DM\nSensitivity: Record\n"
    )
}

/// The single-dataset lazy path with no inventory — the loader must
/// not run for definition-level rejections.
fn eval_no_inventory(yaml: &str) -> TestReport {
    evaluate_yaml_loader(
        yaml,
        "dm-id",
        Some("DM"),
        Some("SPECIAL PURPOSE"),
        &Budget::default(),
        panic_batches,
    )
    .unwrap()
}

// ---------------------------------------------------------------------------
// CORE-900002: the published inner match
// ---------------------------------------------------------------------------

/// DM `USUBJID` A/B/C/D with `DTHFL = [null, N, Y, N]`; SS A/B/C
/// `SSTESTCD=DEATH, SSSTRESC=DEAD` and D `SSSTRESC=ALIVE`. Only A and
/// B fail; each finding carries the DM origin plus the matched SS
/// origin, with `DTHFL`, `SSTESTCD`, `SSSTRESC` outputs.
#[test]
fn inner_match() {
    let inventory = [dm_target(), ss_entry()];
    let mut tables = HashMap::new();
    tables.insert(
        "dm-id".to_string(),
        two_text_table(
            "USUBJID",
            "DTHFL",
            &[Some("A"), Some("B"), Some("C"), Some("D")],
            &[None, Some("N"), Some("Y"), Some("N")],
        ),
    );
    tables.insert(
        "ss-id".to_string(),
        table(
            schema(&[
                ("USUBJID", DataType::Utf8, true),
                ("SSTESTCD", DataType::Utf8, true),
                ("SSSTRESC", DataType::Utf8, true),
            ]),
            vec![
                (
                    "USUBJID",
                    utf8(&[Some("A"), Some("B"), Some("C"), Some("D")]),
                ),
                (
                    "SSTESTCD",
                    utf8(&[Some("DEATH"), Some("DEATH"), Some("DEATH"), Some("DEATH")]),
                ),
                (
                    "SSSTRESC",
                    utf8(&[Some("DEAD"), Some("DEAD"), Some("DEAD"), Some("ALIVE")]),
                ),
            ],
        ),
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(
        MS_MB_PRESENCE_RULE,
        dm_target(),
        &inventory,
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(report.matched_dataset_id(), Some("ss-id"));

    let findings = report.record_findings();
    assert_eq!(findings.len(), 2);
    assert_eq!(findings[0].dataset_id(), "dm-id");
    assert_eq!(findings[0].origin().global_row, 0);
    assert_eq!(findings[1].origin().global_row, 1);
    assert_eq!(
        findings[0]
            .matched_origin()
            .map(|(id, o)| (id.to_string(), o.global_row)),
        Some(("ss-id".to_string(), 0))
    );
    assert_eq!(
        findings[1]
            .matched_origin()
            .map(|(id, o)| (id.to_string(), o.global_row)),
        Some(("ss-id".to_string(), 1))
    );
    let dthfl: Vec<&OutputValue> = findings
        .iter()
        .map(|f| {
            f.values()
                .iter()
                .find(|v| v.name() == "DTHFL")
                .map(|v| v.value())
                .expect("DTHFL output")
        })
        .collect();
    assert_eq!(
        dthfl,
        vec![&OutputValue::Null, &OutputValue::Text("N".to_string())]
    );
    for finding in findings {
        let values: Vec<(&str, &OutputValue)> = finding
            .values()
            .iter()
            .map(|v| (v.name(), v.value()))
            .collect();
        assert_eq!(
            values[1..],
            vec![
                ("SSTESTCD", &OutputValue::Text("DEATH".to_string())),
                ("SSSTRESC", &OutputValue::Text("DEAD".to_string())),
            ]
        );
    }

    let mut loaded = calls.borrow().clone();
    loaded.sort();
    assert_eq!(loaded, vec!["dm-id".to_string(), "ss-id".to_string()]);
}

// ---------------------------------------------------------------------------
// Pair expansion and origins
// ---------------------------------------------------------------------------

/// The spec's expansion table: left batches `[A, B]`, `[]`,
/// `[A, null, ""]` against right `[A]`, `[C, A]` on key `K`. Inner
/// yields `(0,0),(0,2),(2,0),(2,2)`; Left adds `(1,None),(3,None),(4,None)`.
#[test]
fn pair_expansion_inner_and_left() {
    let inventory = [dm_target(), tv_entry()];
    let left_schema = schema(&[("K", DataType::Utf8, true)]);
    let left = vec![
        batch(
            left_schema.clone(),
            vec![("K", utf8(&[Some("A"), Some("B")]))],
        ),
        batch(left_schema.clone(), vec![("K", utf8(&[]))]),
        batch(left_schema, vec![("K", utf8(&[Some("A"), None, Some("")]))]),
    ];
    let right_schema = schema(&[("K", DataType::Utf8, true)]);
    let right = vec![
        batch(right_schema.clone(), vec![("K", utf8(&[Some("A")]))]),
        batch(right_schema, vec![("K", utf8(&[Some("C"), Some("A")]))]),
    ];
    let mut tables = HashMap::new();
    tables.insert("dm-id".to_string(), left);
    tables.insert("tv-id".to_string(), right);

    let inner = eval(
        &match_rule(
            "inner",
            "      - K
",
            &[],
        ),
        dm_target(),
        &inventory,
        &tables,
        &RefCell::new(Vec::new()),
    );
    assert_eq!(inner.status(), ExecutionStatus::Succeeded);
    assert_eq!(inner.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        origin_pairs(&inner),
        vec![(0, Some(0)), (0, Some(2)), (2, Some(0)), (2, Some(2))]
    );
    // `(2,2)`: left batch 2 row 0 (global 2), right batch 1 row 1 (global 2).
    let last = inner.record_findings()[3].matched_origin().unwrap().1;
    assert_eq!(
        last,
        RowOrigin {
            batch_ordinal: 1,
            row_in_batch: 1,
            global_row: 2
        }
    );

    let left_report = eval(
        &match_rule(
            "left",
            "      - K
",
            &[],
        ),
        dm_target(),
        &inventory,
        &tables,
        &RefCell::new(Vec::new()),
    );
    assert_eq!(left_report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        origin_pairs(&left_report),
        vec![
            (0, Some(0)),
            (0, Some(2)),
            (1, None),
            (2, Some(0)),
            (2, Some(2)),
            (3, None),
            (4, None),
        ]
    );
    // Left `(1,None)`: right-declared output columns project null and
    // there is no matched origin.
    let unmatched = &left_report.record_findings()[2];
    assert!(unmatched.matched_origin().is_none());
}

/// A Left join reports the declared right column as null on an
/// unmatched left row.
#[test]
fn left_join_right_output_is_null_when_unmatched() {
    let inventory = [dm_target(), tv_entry()];
    let mut tables = HashMap::new();
    tables.insert("dm-id".to_string(), text_table("K", &[Some("B")]));
    tables.insert(
        "tv-id".to_string(),
        two_text_table("K", "R", &[Some("A")], &[Some("x")]),
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(
        &match_rule(
            "LEFT",
            "      - K
",
            &["K", "TV.R"],
        ),
        dm_target(),
        &inventory,
        &tables,
        &calls,
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = &report.record_findings()[0];
    assert!(finding.matched_origin().is_none());
    let r = finding
        .values()
        .iter()
        .find(|v| v.name() == "TV.R")
        .expect("TV.R output");
    assert_eq!(r.value(), &OutputValue::Null);
}

/// A composite key with differently named columns: the first key
/// matches, the second differs — no pair.
#[test]
fn composite_key_requires_every_pair() {
    let inventory = [dm_target(), tv_entry()];
    let mut tables = HashMap::new();
    tables.insert(
        "dm-id".to_string(),
        two_text_table("K1", "K2", &[Some("a")], &[Some("x")]),
    );
    tables.insert(
        "tv-id".to_string(),
        two_text_table("R1", "R2", &[Some("a")], &[Some("y")]),
    );
    let calls = RefCell::new(Vec::new());
    let yaml = r#"
Check:
  all:
    - name: K1
      operator: exists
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
      - Left: K1
        Right: R1
      - Left: K2
        Right: R2
Outcome:
  Message: msg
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
    let report = eval(yaml, dm_target(), &inventory, &tables, &calls);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert!(report.record_findings().is_empty());
}

/// `TV.VISITDY` reads the right column while the unqualified name
/// reads the left one, in both `Output Variables` and a comparison
/// `value` operand.
#[test]
fn qualified_right_names() {
    let inventory = [dm_target(), tv_entry()];
    let mut tables = HashMap::new();
    tables.insert(
        "dm-id".to_string(),
        two_text_table("K", "VISITDY", &[Some("A")], &[Some("1")]),
    );
    tables.insert(
        "tv-id".to_string(),
        two_text_table("K", "VISITDY", &[Some("A")], &[Some("9")]),
    );
    let calls = RefCell::new(Vec::new());
    // `VISITDY` (left, "1") != `TV.VISITDY` (right, "9") fails.
    let yaml = r#"
Check:
  all:
    - name: VISITDY
      operator: not_equal_to
      value: TV.VISITDY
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
    - VISITDY
    - TV.VISITDY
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
    let report = eval(yaml, dm_target(), &inventory, &tables, &calls);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let values: Vec<(&str, &OutputValue)> = report.record_findings()[0]
        .values()
        .iter()
        .map(|v| (v.name(), v.value()))
        .collect();
    assert_eq!(
        values,
        vec![
            ("VISITDY", &OutputValue::Text("1".to_string())),
            ("TV.VISITDY", &OutputValue::Text("9".to_string())),
        ]
    );
}

/// A Basic match under Dataset sensitivity reports the deduplicated
/// failing target rows plus every failing joined pair.
#[test]
fn basic_match_dataset_reports_original_pairs() {
    let yaml = match_rule(
        "inner",
        "      - K
",
        &["TV.VISITDY"],
    )
    .replace("Sensitivity: Record", "Sensitivity: Dataset");
    let built = Rule::record_data(Plan::all([Plan::exists("K")]), "msg", Sensitivity::Dataset)
        .with_basic_match(BasicMatch::new(
            "TV",
            vec![("K".into(), "K".into())],
            JoinType::Inner,
        ))
        .with_output_variables(vec!["TV.VISITDY".into()])
        .with_scope(Scope::default().with_domains_include(vec!["DM".into()]));
    let inventory = [dm_target(), tv_entry()];
    let tables = HashMap::from([
        (
            "dm-id".to_string(),
            text_table("K", &[Some("A"), Some("B")]),
        ),
        (
            "tv-id".to_string(),
            two_text_table(
                "K",
                "VISITDY",
                &[Some("A"), Some("A")],
                &[Some("9"), Some("5")],
            ),
        ),
    ]);
    let calls = RefCell::new(Vec::new());
    let yaml_report = eval(&yaml, dm_target(), &inventory, &tables, &calls);
    let built_report = TestReport::Selected(select(
        built
            .evaluate_on_submission(&inventory, &Budget::default(), map_loader(&tables, &calls))
            .unwrap(),
        "dm-id",
    ));
    for (label, report) in [("yaml", yaml_report), ("built", built_report)] {
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "{label}: {:?}",
            report.diagnostic()
        );
        assert_eq!(report.outcome(), Some(CheckOutcome::Fail), "{label}");
        assert_eq!(report.matched_dataset_id(), Some("tv-id"), "{label}");
        let finding = report.dataset_finding().expect("dataset finding");
        let failing_rows: Vec<usize> = finding
            .failing_rows()
            .iter()
            .map(|origin| origin.global_row)
            .collect();
        assert_eq!(failing_rows, [0], "{label}");
        let pairs: Vec<(usize, Option<usize>)> = finding
            .matched_rows()
            .iter()
            .map(|pair| {
                (
                    pair.left().global_row,
                    pair.right().map(|origin| origin.global_row),
                )
            })
            .collect();
        assert_eq!(pairs, [(0, Some(0)), (0, Some(1))], "{label}");
        assert_eq!(finding.values().len(), 1, "{label}");
        let value = &finding.values()[0];
        assert_eq!(value.name(), "TV.VISITDY", "{label}");
        assert_eq!(value.value(), "9, 5", "{label}");
        let contribution_rows: Vec<usize> = value
            .contributions()
            .iter()
            .flat_map(|contribution| contribution.rows().iter())
            .map(|origin| origin.global_row)
            .collect();
        assert_eq!(contribution_rows, [0, 1], "{label}");
    }
}

/// Numeric cells in a joined output use the same decimal-text Dataset
/// projection as an unmatched table: distinct values fold across the
/// matched right rows and keep their original right-side origins.
#[test]
fn basic_match_dataset_projects_numeric_cells_as_decimal_text() {
    let yaml = match_rule(
        "inner",
        "      - K
",
        &["TV.N"],
    )
    .replace("Sensitivity: Record", "Sensitivity: Dataset");
    let inventory = [dm_target(), tv_entry()];
    let tables = HashMap::from([
        (
            "dm-id".to_string(),
            text_table("K", &[Some("A"), Some("B")]),
        ),
        (
            "tv-id".to_string(),
            table(
                schema(&[("K", DataType::Utf8, true), ("N", DataType::Int64, true)]),
                vec![
                    ("K", utf8(&[Some("A"), Some("A")])),
                    ("N", int64(&[Some(2), Some(1)])),
                ],
            ),
        ),
    ]);
    let report = eval(
        &yaml,
        dm_target(),
        &inventory,
        &tables,
        &RefCell::new(Vec::new()),
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    let finding = report.dataset_finding().expect("dataset finding");
    let value = &finding.values()[0];
    assert_eq!(value.name(), "TV.N");
    assert_eq!(value.value(), "2, 1");
    assert_eq!(value.source_dataset_id(), Some("tv-id"));
    let rows: Vec<usize> = value
        .contributions()
        .iter()
        .flat_map(|contribution| contribution.rows().iter())
        .map(|origin| origin.global_row)
        .collect();
    assert_eq!(rows, [0, 1]);
}

/// An ungrouped numeric distinct result is a row-invariant Dataset
/// scalar output over a Basic match, exactly as it is without one.
#[test]
fn basic_match_dataset_projects_numeric_distinct_output() {
    let yaml = match_rule(
        "inner",
        "      - K
",
        &["$ages"],
    )
    .replace(
        "Outcome:
",
        "Operations:
  - id: $ages
    operator: distinct
    name: AGE
Outcome:
",
    )
    .replace("Sensitivity: Record", "Sensitivity: Dataset");
    let inventory = [dm_target(), tv_entry()];
    let tables = HashMap::from([
        (
            "dm-id".to_string(),
            table(
                schema(&[("K", DataType::Utf8, true), ("AGE", DataType::Int64, true)]),
                vec![
                    ("K", utf8(&[Some("A"), Some("A"), Some("B")])),
                    ("AGE", int64(&[Some(12), Some(25), Some(40)])),
                ],
            ),
        ),
        ("tv-id".to_string(), text_table("K", &[Some("A")])),
    ]);
    let report = eval(
        &yaml,
        dm_target(),
        &inventory,
        &tables,
        &RefCell::new(Vec::new()),
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("dataset finding");
    let scalars = finding.scalar_values();
    assert_eq!(scalars.len(), 1);
    assert_eq!(scalars[0].name(), "$ages");
    assert_eq!(
        scalars[0].value(),
        &OutputValue::Int64List(vec![12, 25, 40])
    );
    assert_eq!(scalars[0].source_dataset_id(), Some("dm-id"));
}

// ---------------------------------------------------------------------------
// Zero-row and missing inputs
// ---------------------------------------------------------------------------

/// A typed zero-row right table: Inner reports `skip`; Left reports
/// every left row with null right cells and no matched origin.
#[test]
fn zero_row_right_table() {
    let inventory = [dm_target(), tv_entry()];
    let mut tables = HashMap::new();
    tables.insert(
        "dm-id".to_string(),
        text_table("K", &[Some("A"), Some("B")]),
    );
    tables.insert(
        "tv-id".to_string(),
        table(
            schema(&[("K", DataType::Utf8, true), ("R", DataType::Utf8, true)]),
            vec![("K", utf8(&[])), ("R", utf8(&[]))],
        ),
    );

    let inner = eval(
        &match_rule(
            "inner",
            "      - K
",
            &[],
        ),
        dm_target(),
        &inventory,
        &tables,
        &RefCell::new(Vec::new()),
    );
    assert_eq!(inner.outcome(), Some(CheckOutcome::Skip));
    assert!(inner.record_findings().is_empty());

    let left = eval(
        &match_rule(
            "left",
            "      - K
",
            &["K", "TV.R"],
        ),
        dm_target(),
        &inventory,
        &tables,
        &RefCell::new(Vec::new()),
    );
    assert_eq!(left.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origin_pairs(&left), vec![(0, None), (1, None)]);
}

/// Right resolution failures and table problems are `incomplete`.
#[test]
fn match_incomplete_inputs() {
    let tables_with_left = {
        let mut tables = HashMap::new();
        tables.insert("dm-id".to_string(), text_table("K", &[Some("A")]));
        tables
    };
    let yaml = match_rule(
        "inner",
        "      - K
",
        &[],
    );

    // No inventory at all — the lazy single-dataset entry resolves
    // the match name before any table load.
    let report = evaluate_yaml_loader(
        &yaml,
        "dm-id",
        Some("DM"),
        Some("SPECIAL PURPOSE"),
        &Budget::default(),
        panic_batches,
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Match Datasets[0].Name")
    );

    // No TV entry in the inventory.
    let report = eval(
        &yaml,
        dm_target(),
        &[dm_target()],
        &tables_with_left,
        &RefCell::new(Vec::new()),
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);

    // Ambiguous name.
    let other_tv = DatasetEntry::new("tv2-id").with_name("TV");
    let report = eval(
        &yaml,
        dm_target(),
        &[dm_target(), tv_entry(), other_tv],
        &tables_with_left,
        &RefCell::new(Vec::new()),
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);

    // TV listed but its table not provided.
    let report = eval(
        &yaml,
        dm_target(),
        &[dm_target(), tv_entry()],
        &tables_with_left,
        &RefCell::new(Vec::new()),
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
}

/// A `Utf8`/`Int64` key pair and a referenced column missing from
/// both sides (including on zero rows) are `incomplete`.
#[test]
fn match_type_and_column_problems() {
    let inventory = [dm_target(), tv_entry()];
    let yaml = match_rule(
        "inner",
        "      - K
",
        &[],
    );

    // Int64 left key vs Utf8 right key.
    let mut tables = HashMap::new();
    tables.insert(
        "dm-id".to_string(),
        table(
            schema(&[("K", DataType::Int64, true)]),
            vec![("K", int64(&[Some(1)]))],
        ),
    );
    tables.insert("tv-id".to_string(), text_table("K", &[Some("A")]));
    let report = eval(
        &yaml,
        dm_target(),
        &inventory,
        &tables,
        &RefCell::new(Vec::new()),
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);

    // A Check column missing from both tables, on zero-row inputs:
    // not an error — the rows skip (none here) and the evaluation
    // succeeds.
    let mut tables = HashMap::new();
    tables.insert("dm-id".to_string(), text_table("K", &[]));
    tables.insert("tv-id".to_string(), text_table("K", &[]));
    let yaml_missing = yaml.replace(
        "    - name: K\n      operator: exists",
        "    - name: ZZ\n      operator: equal_to\n      value: a\n      value_is_literal: true",
    );
    let report = eval(
        &yaml_missing,
        dm_target(),
        &inventory,
        &tables,
        &RefCell::new(Vec::new()),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
}

// ---------------------------------------------------------------------------
// Unsupported forms
// ---------------------------------------------------------------------------

/// Unsupported pairing inputs are validated instead of silently
/// ignored; malformed relationship-only fields remain definition errors.
#[test]
fn unadopted_match_forms_are_unsupported() {
    let base = match_rule(
        "inner",
        "      - K
",
        &[],
    );
    let cases = [
        (
            base.replace("Name: TV", "Name: SUPPAE"),
            ExecutionStatus::Unsupported,
            "unsupported_definition",
            "Match Datasets[0].Keys",
        ),
        (
            base.replace("Name: TV", "Name: SQAPABCD"),
            ExecutionStatus::Unsupported,
            "unsupported_definition",
            "Match Datasets[0].Name",
        ),
        (
            base.replace("Name: TV", "Name: RELREC"),
            ExecutionStatus::Unsupported,
            "unsupported_definition",
            "Match Datasets[0].Keys",
        ),
        (
            base.replace(
                "    Join Type: inner
",
                "",
            )
            .replace(
                "      - K
",
                "      - USUBJID
",
            )
            .replace(
                "    Keys:",
                "    Child: true
    Keys:",
            ),
            ExecutionStatus::Unsupported,
            "unsupported_definition",
            "Match Datasets.Name",
        ),
        (
            base.replace(
                "    Keys:",
                "    Is Relationship: true
    Keys:",
            ),
            ExecutionStatus::Error,
            "invalid_definition",
            "Match Datasets[0].Is Relationship",
        ),
        (
            base.replace(
                "    Keys:",
                "    Wildcard: '%'
    Keys:",
            ),
            ExecutionStatus::Error,
            "invalid_definition",
            "Match Datasets[0].Wildcard",
        ),
        (
            base.replace(
                "    Keys:
      - K
",
                "",
            ),
            ExecutionStatus::Unsupported,
            "unsupported_definition",
            "Match Datasets[0].Keys",
        ),
        (
            base.replace(
                "      - K
",
                "      []
",
            ),
            ExecutionStatus::Unsupported,
            "unsupported_definition",
            "Match Datasets[0].Keys",
        ),
    ];
    for (index, (yaml, status, code, path)) in cases.iter().enumerate() {
        let report = eval_no_inventory(yaml);
        assert_eq!(report.status(), *status, "case {index}");
        let diagnostic = report.diagnostic().unwrap();
        assert_eq!(diagnostic.code, *code, "case {index}");
        assert_eq!(diagnostic.path.as_deref(), Some(*path), "case {index}");
    }
}

#[test]
fn multiple_basic_matches_are_unsupported_before_loading() {
    let base = match_rule(
        "inner",
        "      - K
",
        &[],
    );
    let yaml = base.replace(
        "Outcome:
",
        "  - Name: TX
    Keys:
      - K
Outcome:
",
    );
    let inventory = [
        dm_target(),
        tv_entry(),
        DatasetEntry::new("tx-id").with_name("TX").with_domain("TX"),
    ];
    let submission =
        evaluate_rule_on_submission(&yaml, &inventory, &Budget::default(), never).unwrap();
    assert_eq!(submission.status(), ExecutionStatus::Unsupported);
    assert!(submission.reports().is_empty());
    let diagnostic = submission.diagnostic().unwrap();
    assert_eq!(diagnostic.code, "unsupported_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Match Datasets"));
}

/// A matched Dataset finding has no row-aligned output position:
/// grouped and pair-aligned `$id` results reject at definition time
/// even though the same outputs remain adopted for Record and Group
/// reporting.
#[test]
fn matched_dataset_rejects_row_keyed_operation_outputs_before_loading() {
    let base = match_rule(
        "inner",
        "      - K
",
        &["$grouped"],
    )
    .replace("Sensitivity: Record", "Sensitivity: Dataset");
    let grouped = base.replace(
        "Outcome:
",
        "Operations:
  - id: $grouped
    operator: record_count
    group: [K]
Outcome:
",
    );
    let report = eval_no_inventory(&grouped);
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    let diagnostic = report.diagnostic().unwrap();
    assert_eq!(diagnostic.code, "unsupported_definition");
    assert_eq!(
        diagnostic.path.as_deref(),
        Some("Outcome.Output Variables[0]")
    );

    let row_aligned = match_rule(
        "inner",
        "      - K
",
        &["$study_day"],
    )
    .replace("Sensitivity: Record", "Sensitivity: Dataset")
    .replace(
        "Outcome:
",
        "Operations:
  - id: $study_day
    operator: dy
    name: DTC
Outcome:
",
    );
    let report = eval_no_inventory(&row_aligned);
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    let diagnostic = report.diagnostic().unwrap();
    assert_eq!(diagnostic.code, "unsupported_definition");
    assert_eq!(
        diagnostic.path.as_deref(),
        Some("Outcome.Output Variables[0]")
    );
}

// ---------------------------------------------------------------------------
// Definition errors
// ---------------------------------------------------------------------------

/// Missing `Name`, malformed key mappings, a duplicate key pair, a
/// bad `Join Type`, a non-scalar `Name`, and a dotted leaf `name`
/// are errors.
#[test]
fn match_definition_errors() {
    let base = match_rule(
        "inner",
        "      - K
",
        &[],
    );
    let cases = [
        // Missing Name.
        base.replace("  - Name: TV\n", "  -\n"),
        // Non-scalar Name.
        base.replace("  - Name: TV\n", "  - Name: [TV]\n"),
        // A key mapping without Left.
        base.replace("      - K\n", "      - Right: K\n"),
        // A key mapping with an extra field.
        base.replace(
            "      - K\n",
            "      - Left: K\n        Right: K\n        Other: K\n",
        ),
        // A non-canonical key name.
        base.replace("      - K\n", "      - bad name\n"),
        // A duplicate key pair.
        base.replace("      - K\n", "      - K\n      - K\n"),
        // A bad Join Type.
        base.replace("    Join Type: inner\n", "    Join Type: outer\n"),
        // A dotted leaf `name` outside the Match `Name` — names
        // stay VariableName.
        base.replace("    - name: K\n", "    - name: XX.K\n"),
    ];
    for (index, yaml) in cases.iter().enumerate() {
        let report = eval_no_inventory(yaml);
        assert_eq!(report.status(), ExecutionStatus::Error, "case {index}");
    }
}

/// Definition errors and scope exclusion never call the loader.
#[test]
fn match_definition_error_and_scope_skip_loading() {
    // Out of scope: the target is domain XX.
    let report = evaluate_yaml_loader(
        &match_rule(
            "inner",
            "      - K
",
            &[],
        ),
        "xx-id",
        Some("XX"),
        None,
        &Budget::default(),
        panic_batches,
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));

    // A definition error (missing Name) fails before scope or loads.
    let bad = match_rule(
        "inner",
        "      - K
",
        &[],
    )
    .replace("  - Name: TV\n", "  -\n");
    let report = evaluate_yaml_loader(
        &bad,
        "dm-id",
        Some("DM"),
        Some("SPECIAL PURPOSE"),
        &Budget::default(),
        panic_batches,
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Error);
}

// ---------------------------------------------------------------------------
// Resource accounting
// ---------------------------------------------------------------------------

/// A tiny working budget fails the join without findings or retained
/// reservations; the same input re-evaluates under a larger budget.
#[test]
fn match_budget_limit_and_retry() {
    let inventory = [dm_target(), tv_entry()];
    let mut tables = HashMap::new();
    tables.insert("dm-id".to_string(), text_table("K", &[Some("A")]));
    tables.insert(
        "tv-id".to_string(),
        text_table("K", &[Some("A"), Some("B")]),
    );
    let yaml = match_rule(
        "inner",
        "      - K
",
        &[],
    );

    let small = Budget::new(Some(1), None);
    let calls = RefCell::new(Vec::new());
    let submission =
        evaluate_rule_on_submission(&yaml, &inventory, &small, map_loader(&tables, &calls))
            .unwrap();
    let report = select(submission, "dm-id");
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(report.record_findings().is_empty());
    assert_eq!(small.usage().0, 0);

    let calls = RefCell::new(Vec::new());
    let report = eval(&yaml, dm_target(), &inventory, &tables, &calls);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(report.record_findings().len(), 1);
}

// ---------------------------------------------------------------------------
// Qualified names independent of Match adoption
// ---------------------------------------------------------------------------

/// A qualified right operand and a raw-target count can share a Basic match.
#[test]
fn qualified_names_and_count_share_basic_match() {
    let yaml = match_rule(
        "inner",
        "      - K
",
        &["TV.VISITDY", "$count"],
    )
    .replace(
        "    - name: K
      operator: exists
",
        "    - name: VISITDY
      operator: not_equal_to
      value: TV.VISITDY
",
    )
    .replace(
        "Outcome:
",
        "Operations:
  - id: $count
    operator: record_count
Outcome:
",
    );
    let inventory = [dm_target(), tv_entry()];
    let tables = HashMap::from([
        (
            "dm-id".to_string(),
            two_text_table(
                "K",
                "VISITDY",
                &[Some("A"), Some("B"), Some("C")],
                &[Some("1"), Some("2"), Some("3")],
            ),
        ),
        (
            "tv-id".to_string(),
            two_text_table(
                "K",
                "VISITDY",
                &[Some("A"), Some("A")],
                &[Some("1"), Some("9")],
            ),
        ),
    ]);
    let calls = RefCell::new(Vec::new());
    let report = eval(&yaml, dm_target(), &inventory, &tables, &calls);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origin_pairs(&report), [(0, Some(1))]);
    let values = report.record_findings()[0].values();
    assert_eq!(values.len(), 2);
    assert_eq!(values[0].name(), "TV.VISITDY");
    assert_eq!(values[0].value(), &OutputValue::Text("9".into()));
    assert_eq!(values[1].name(), "$count");
    assert_eq!(values[1].value(), &OutputValue::Int64(3));
}

#[test]
fn qualified_relrec_name_absent_from_the_submission_is_incomplete() {
    let yaml = match_rule(
        "inner",
        "      - K
",
        &[],
    )
    .replace(
        "    - name: K
      operator: exists
",
        "    - name: K
      operator: equal_to
      value: RELREC.__TERM
",
    )
    .replace(
        "  - Name: TV
",
        "  - Name: RELREC
    Wildcard: '__'
",
    )
    .replace(
        "    Keys:
      - K
",
        "",
    );
    // The one-entry submission is the real inventory: RELREC is
    // definitively absent, while the in-scope target still loads.
    let batches = table(
        schema(&[("K", DataType::Utf8, true)]),
        vec![("K", utf8(&[Some("x")]))],
    );
    let report = evaluate_yaml_loader(
        &yaml,
        "dm-id",
        Some("DM"),
        Some("SPECIAL PURPOSE"),
        &Budget::default(),
        || Ok::<_, std::convert::Infallible>(batches.as_slice()),
    )
    .unwrap_or_else(|never| match never {});
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().unwrap();
    assert_eq!(diagnostic.code, "unresolved_reference");
    assert_eq!(diagnostic.path.as_deref(), Some("Match Datasets[0].Name"));
}

/// Under an adopted Match the strict check stays: a qualified operand
/// whose prefix is not the Match `Name`, or whose suffix is not a
/// canonical variable, is still an error.
#[test]
fn qualified_names_under_adopted_match_stay_strict() {
    let base = match_rule(
        "inner",
        "      - K
",
        &[],
    );
    for value in ["XX.SSSTRESC", "TV.__TERM"] {
        let yaml = base.replace(
            "    - name: K
      operator: exists
",
            &format!(
                "    - name: K
      operator: equal_to
      value: {value}
"
            ),
        );
        let report = eval_no_inventory(&yaml);
        assert_eq!(report.status(), ExecutionStatus::Error, "value {value}");
    }
}

// ---------------------------------------------------------------------------
// Match key shape errors beat prefixed-name flags
// ---------------------------------------------------------------------------

/// A `--` name in a key mapping is an adopted domain-pattern input,
/// but malformed key mappings still report their shape errors first.
#[test]
fn match_key_shape_errors_beat_prefixed_flags() {
    let base = match_rule(
        "inner",
        "      - K
",
        &[],
    );
    // `Left: --DY` without `Right` — the missing field is an error,
    // not a prefixed-name flag.
    let missing_right = base.replace("      - K\n", "      - Left: --DY\n");
    assert_eq!(
        eval_no_inventory(&missing_right).status(),
        ExecutionStatus::Error
    );
    // A malformed later key is still an error after an earlier `--`
    // pair was flagged.
    let later_bad = base.replace(
        "      - K\n",
        "      - Left: --DY
        Right: --DY
      - Left: A
",
    );
    assert_eq!(
        eval_no_inventory(&later_bad).status(),
        ExecutionStatus::Error
    );
}

/// `--` match keys expand independently on the two sides: the left
/// key reads the target-domain spelling and the right key the matched
/// dataset's spelling.
#[test]
fn domain_prefixed_basic_match_keys_expand_on_each_side() {
    let yaml = match_rule(
        "inner",
        "      - --SEQ
",
        &[],
    );
    let inventory = [dm_target(), tv_entry()];
    let tables = HashMap::from([
        (
            "dm-id".to_string(),
            table(
                schema(&[("K", DataType::Utf8, true), ("DMSEQ", DataType::Utf8, true)]),
                vec![
                    ("K", utf8(&[Some("x"), Some("x"), Some("x")])),
                    ("DMSEQ", utf8(&[Some("1"), Some("2"), Some("3")])),
                ],
            ),
        ),
        (
            "tv-id".to_string(),
            text_table("TVSEQ", &[Some("2"), Some("1")]),
        ),
    ]);
    let report = eval(
        &yaml,
        dm_target(),
        &inventory,
        &tables,
        &RefCell::new(Vec::new()),
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(origin_pairs(&report), vec![(0, Some(1)), (1, Some(0))]);

    // The expanded left spelling is the required physical column —
    // the raw `--SEQ` pattern never becomes a column lookup itself.
    let tables = HashMap::from([
        ("dm-id".to_string(), text_table("K", &[Some("x")])),
        ("tv-id".to_string(), text_table("TVSEQ", &[Some("1")])),
    ]);
    let report = eval(
        &yaml,
        dm_target(),
        &inventory,
        &tables,
        &RefCell::new(Vec::new()),
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "evaluation_error");
}

/// A Basic match evaluates ungrouped `distinct` operations on their
/// declared source datasets — one on the matched right table, one on
/// a third inventory entry — and binds them to membership leaves and
/// list outputs exactly like the unjoined path.
#[test]
fn basic_match_uses_typed_sets_from_raw_sources() {
    let entries = [
        dm_target(),
        tv_entry(),
        DatasetEntry::new("ex-id").with_domain("EX"),
    ];
    let mut tables = HashMap::new();
    tables.insert(
        "dm-id".to_string(),
        text_table("K", &[Some("A"), Some("B"), Some("C")]),
    );
    tables.insert(
        "tv-id".to_string(),
        two_text_table(
            "K",
            "R",
            &[Some("A"), Some("A"), Some("B")],
            &[Some("X"), Some("X"), Some("Y")],
        ),
    );
    tables.insert("ex-id".to_string(), text_table("K", &[Some("B")]));
    let calls = RefCell::new(Vec::new());

    // The LEFT join pairs A twice and B once, leaving C unmatched;
    // the EX set {B} fails A and C — the right `R` distinct {X,Y}
    // projects onto every finding, the unmatched one included.
    let yaml = match_rule("LEFT", "      - K\n", &["K", "TV.R", "$rvalues"])
        .replace(
            "    - name: K\n      operator: exists\n",
            "    - name: K\n      operator: is_not_contained_by\n      value: $keys\n",
        )
        .replace(
            "Outcome:\n",
            "Operations:\n  - {id: $keys, operator: distinct, name: K, domain: EX}\n  - {id: $rvalues, operator: distinct, name: R, domain: TV}\nOutcome:\n",
        );
    let built = Rule::record_data(
        Plan::all([Plan::is_not_contained_by_operation("K", "$keys", false)]),
        "msg",
        Sensitivity::Record,
    )
    .with_basic_match(BasicMatch::new(
        "TV",
        vec![("K".into(), "K".into())],
        JoinType::Left,
    ))
    .with_operations(vec![
        RuleOperation::distinct("$rvalues", "R", None).with_domain("TV"),
        RuleOperation::distinct("$keys", "K", None).with_domain("EX"),
    ])
    .with_output_variables(vec!["K".into(), "TV.R".into(), "$rvalues".into()])
    .with_scope(Scope::default().with_domains_include(vec!["DM".into()]));

    for (label, submission) in [
        (
            "yaml",
            evaluate_rule_on_submission(
                &yaml,
                &entries,
                &Budget::default(),
                map_loader(&tables, &calls),
            )
            .unwrap(),
        ),
        (
            "built",
            built
                .evaluate_on_submission(&entries, &Budget::default(), map_loader(&tables, &calls))
                .unwrap(),
        ),
    ] {
        let report = select(submission, "dm-id");
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "{label}: {:?}",
            report.diagnostic()
        );
        assert_eq!(report.outcome(), Some(CheckOutcome::Fail), "{label}");
        assert_eq!(
            origin_pairs(&report),
            [(0, Some(0)), (0, Some(1)), (2, None)],
            "{label}"
        );
        for (finding, (k, r)) in
            report
                .record_findings()
                .iter()
                .zip([("A", Some("X")), ("A", Some("X")), ("C", None)])
        {
            assert_eq!(
                finding.values()[0].value(),
                &OutputValue::Text(k.to_string()),
                "{label}"
            );
            let expected_r = r.map_or(OutputValue::Null, |r| OutputValue::Text(r.to_string()));
            assert_eq!(finding.values()[1].value(), &expected_r, "{label}");
            let OutputValue::StringList(list) = finding.values()[2].value() else {
                panic!(
                    "{label}: expected a list, got {:?}",
                    finding.values()[2].value()
                );
            };
            // The right-source set covers the raw right table — the
            // `Y` from a right row that joined no failing left row
            // is still a member.
            assert_eq!(list.values(), ["X", "Y"], "{label}");
        }
    }
    // Every source loads once per evaluation — the right table
    // serves both the join and its `distinct`, never the projected
    // joined span.
    let mut loaded = calls.borrow().clone();
    loaded.sort();
    assert_eq!(
        loaded,
        ["dm-id", "dm-id", "ex-id", "ex-id", "tv-id", "tv-id"]
    );
}

/// `Int64`/`Float64` match keys compare exactly across the two
/// numeric types: an integer-valued float equals the equal integer
/// (`-0.0` normalizing to `0`), a float no `Int64` represents is no
/// rounded match, and a null or NaN cell never pairs.
#[test]
fn basic_match_compares_numeric_keys_without_rounding() {
    let entries = [dm_target(), tv_entry()];
    let yaml = match_rule("LEFT", "      - K\n", &["K", "TV.K"]);

    // Int64 left keys against Float64 right keys: `2^53` matches,
    // `2^53 + 1` keeps its exact identity off the float, `0` matches
    // the normalized `-0.0`, and null/NaN never pair.
    let mut tables = HashMap::new();
    tables.insert(
        "dm-id".to_string(),
        table(
            schema(&[("K", DataType::Int64, true)]),
            vec![(
                "K",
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
        "tv-id".to_string(),
        table(
            schema(&[("K", DataType::Float64, true)]),
            vec![(
                "K",
                float64(&[Some(9007199254740992.0), Some(-0.0), Some(f64::NAN), None]),
            )],
        ),
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(&yaml, dm_target(), &entries, &tables, &calls);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        origin_pairs(&report),
        [(0, Some(0)), (1, None), (2, Some(1)), (3, None)]
    );
    // An unmatched left row's right-declared output is null.
    assert_eq!(
        report.record_findings()[1].values()[1].value(),
        &OutputValue::Null
    );

    // Same-type fractional keys compare by value — `1.5` pairs with
    // the `1.5` right row, not `1.75`; NaN on either side never
    // pairs.
    let mut tables = HashMap::new();
    tables.insert(
        "dm-id".to_string(),
        table(
            schema(&[("K", DataType::Float64, true)]),
            vec![("K", float64(&[Some(1.5), Some(f64::NAN)]))],
        ),
    );
    tables.insert(
        "tv-id".to_string(),
        table(
            schema(&[("K", DataType::Float64, true)]),
            vec![("K", float64(&[Some(1.75), Some(1.5), Some(f64::NAN)]))],
        ),
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(&yaml, dm_target(), &entries, &tables, &calls);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(origin_pairs(&report), [(0, Some(1)), (1, None)]);
}

/// A `not_exists` leaf under `any` guards a missing column the same
/// way the unjoined path does: the guarded absence makes the
/// comparison branch a constant, the failing guard itself reports
/// the finding, and its missing output resolves to the shared
/// `Not in dataset` sentinel. Without the guard the same rule stays
/// `incomplete`.
#[test]
fn basic_match_respects_absent_column_guard() {
    let entries = [dm_target(), tv_entry()];
    let mut tables = HashMap::new();
    tables.insert("dm-id".to_string(), text_table("K", &[Some("A")]));
    tables.insert("tv-id".to_string(), text_table("K", &[Some("A")]));
    let calls = RefCell::new(Vec::new());

    // The `any` guard makes `equal_to` on the absent `FLAG`
    // unreachable — `not_exists` itself fails (the column is gone),
    // so the joined pair is a finding whose `FLAG` output cannot
    // name a real cell.
    let guarded = match_rule("INNER", "      - K\n", &["FLAG"]).replace(
        "    - name: K\n      operator: exists\n",
        "    - any:\n        - name: FLAG\n          operator: not_exists\n        - name: FLAG\n          operator: equal_to\n          value: Y\n          value_is_literal: true\n",
    );
    let report = eval(&guarded, dm_target(), &entries, &tables, &calls);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(origin_pairs(&report), [(0, Some(0))]);
    assert_eq!(
        report.record_findings()[0].values()[0].value(),
        &OutputValue::Text("Not in dataset".to_string())
    );

    // Without the presence guard the absent operand is an ordinary
    // missing-column read: the rows skip rather than erroring.
    let unguarded = guarded.replace("        - name: FLAG\n          operator: not_exists\n", "");
    let report = eval(&unguarded, dm_target(), &entries, &tables, &calls);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert!(report.record_findings().is_empty());
}

/// A joined output that neither side carries is still schema evidence:
/// the finding projects the shared sentinel instead of discarding the
/// otherwise valid pair as an output error.
#[test]
fn basic_match_projects_missing_output_as_absent_column_sentinel() {
    let entries = [dm_target(), tv_entry()];
    let mut tables = HashMap::new();
    tables.insert("dm-id".to_string(), text_table("K", &[Some("A")]));
    tables.insert("tv-id".to_string(), text_table("K", &[Some("A")]));
    let calls = RefCell::new(Vec::new());
    let yaml = match_rule("INNER", "      - K\n", &["MISSING"]);
    let report = eval(&yaml, dm_target(), &entries, &tables, &calls);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        report.record_findings()[0].values()[0].value(),
        &OutputValue::Text("Not in dataset".to_string())
    );
}

/// Dataset projection keeps the stricter row-output contract: the
/// same missing column is `invalid_output` once a joined violation
/// materializes rather than a scalar sentinel.
#[test]
fn basic_match_dataset_missing_output_stays_invalid() {
    let entries = [dm_target(), tv_entry()];
    let mut tables = HashMap::new();
    tables.insert("dm-id".to_string(), text_table("K", &[Some("A")]));
    tables.insert("tv-id".to_string(), text_table("K", &[Some("A")]));
    let calls = RefCell::new(Vec::new());
    let yaml = match_rule("INNER", "      - K\n", &["MISSING"])
        .replace("Sensitivity: Record", "Sensitivity: Dataset");
    let report = eval(&yaml, dm_target(), &entries, &tables, &calls);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "invalid_output");
}

// ---------------------------------------------------------------------------
// Code-built `BasicMatch` rules
// ---------------------------------------------------------------------------

/// A `Rule::evaluate_*` loader that must never run — rejected
/// definitions report before any table access.
fn never(_: &str) -> Result<Option<Vec<RecordBatch>>, String> {
    panic!("a rejected definition never loads a table")
}

#[test]
fn code_built_child_duplicate_names_are_validated_before_loading() {
    let rule = Rule::record_data(
        Plan::all([Plan::non_empty("IDVARVAL")]),
        "child reference missing",
        Sensitivity::Record,
    )
    .with_basic_match(BasicMatch::child(
        vec!["SUPP--".into(), "SUPP--".into()],
        vec![("USUBJID".into(), "USUBJID".into())],
    ));
    let submission = rule
        .evaluate_on_submission(&[dm_target()], &Budget::default(), never)
        .unwrap();
    assert_eq!(submission.status(), ExecutionStatus::Unsupported);
    assert!(submission.reports().is_empty());
    let diagnostic = submission.diagnostic().unwrap();
    assert_eq!(diagnostic.code, "unsupported_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Match Datasets[0].Name"));
}

#[test]
fn code_built_child_keys_are_validated_before_loading() {
    let rule = Rule::record_data(
        Plan::all([Plan::non_empty("IDVARVAL")]),
        "child reference missing",
        Sensitivity::Record,
    )
    .with_scope(
        Scope::default()
            .with_classes_include(vec!["SPECIAL PURPOSE".into(), "RELATIONSHIP".into()])
            .with_domains_include(vec!["CO".into(), "SUPP--".into(), "RELREC".into()]),
    )
    .with_basic_match(BasicMatch::child(
        vec!["SUPP--".into(), "CO".into(), "RELREC".into()],
        vec![("NOSUCH".into(), "NOSUCH".into())],
    ))
    .with_output_variables(vec!["RDOMAIN".into(), "IDVAR".into(), "IDVARVAL".into()]);
    let submission = rule
        .evaluate_on_submission(&[dm_target()], &Budget::default(), never)
        .unwrap();
    assert_eq!(submission.status(), ExecutionStatus::Unsupported);
    assert!(submission.reports().is_empty());
    let diagnostic = submission.diagnostic().unwrap();
    assert_eq!(diagnostic.code, "unsupported_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Match Datasets[0].Keys"));
}

fn dm_table() -> Vec<RecordBatch> {
    two_text_table(
        "USUBJID",
        "DTHFL",
        &[Some("A"), Some("B"), Some("C"), Some("D")],
        &[None, Some("N"), Some("Y"), Some("N")],
    )
}

fn ss_table() -> Vec<RecordBatch> {
    table(
        schema(&[
            ("USUBJID", DataType::Utf8, true),
            ("SSTESTCD", DataType::Utf8, true),
            ("SSSTRESC", DataType::Utf8, true),
        ]),
        vec![
            (
                "USUBJID",
                utf8(&[Some("A"), Some("B"), Some("C"), Some("D")]),
            ),
            (
                "SSTESTCD",
                utf8(&[Some("DEATH"), Some("DEATH"), Some("DEATH"), Some("DEATH")]),
            ),
            (
                "SSSTRESC",
                utf8(&[Some("DEAD"), Some("DEAD"), Some("DEAD"), Some("ALIVE")]),
            ),
        ],
    )
}

/// The code-built CORE-900002: the same check, join, outputs, and
/// scope as the pinned document.
fn built_000008() -> Rule {
    Rule::record_data(
        Plan::all([
            Plan::equal_to(
                Column::Name("SSSTRESC".to_string()),
                scalar_utf8(Some("DEAD")),
            ),
            Plan::not_equal_to(Column::Name("DTHFL".to_string()), scalar_utf8(Some("Y"))),
        ]),
        "DTHFL in the DM dataset is not 'Y' although SSSTRESC in the SS dataset is 'DEAD'.",
        Sensitivity::Record,
    )
    .with_id("SYNTH-SPEC-002")
    .with_basic_match(BasicMatch::new(
        "SS",
        vec![("USUBJID".to_string(), "USUBJID".to_string())],
        JoinType::Inner,
    ))
    .with_output_variables(vec![
        "DTHFL".to_string(),
        "SSTESTCD".to_string(),
        "SSSTRESC".to_string(),
    ])
    .with_scope(
        Scope::default()
            .with_classes_include(vec!["SPECIAL PURPOSE".to_string()])
            .with_domains_include(vec!["DM".to_string()]),
    )
}

/// The code-built CORE-900002 matches the YAML report — status,
/// matched dataset, findings with left/right provenance, ordered
/// outputs — and loads each table once through the shared cache.
#[test]
fn code_built_ms_mb_matches_yaml() {
    let inventory = [dm_target(), ss_entry()];
    let mut tables = HashMap::new();
    tables.insert("dm-id".to_string(), dm_table());
    tables.insert("ss-id".to_string(), ss_table());
    let calls = RefCell::new(Vec::new());
    let yaml = eval(
        MS_MB_PRESENCE_RULE,
        dm_target(),
        &inventory,
        &tables,
        &calls,
    );
    let yaml_loads = calls.borrow().clone();
    calls.borrow_mut().clear();
    let built = select(
        built_000008()
            .evaluate_on_submission(&inventory, &Budget::default(), map_loader(&tables, &calls))
            .unwrap(),
        "dm-id",
    );
    assert_eq!(calls.borrow().as_slice(), yaml_loads.as_slice());
    assert_eq!(built.status(), yaml.status());
    assert_eq!(built.outcome(), yaml.outcome());
    assert_eq!(built.matched_dataset_id(), yaml.matched_dataset_id());
    assert_eq!(built.rule_id(), yaml.rule_id());
    let yaml_findings = yaml.record_findings();
    let built_findings = built.record_findings();
    assert_eq!(built_findings.len(), 2);
    assert_eq!(built_findings.len(), yaml_findings.len());
    for (built_finding, yaml_finding) in built_findings.iter().zip(yaml_findings) {
        assert_eq!(built_finding.origin(), yaml_finding.origin());
        assert_eq!(
            built_finding.matched_origin(),
            yaml_finding.matched_origin()
        );
        let built_values: Vec<(&str, &OutputValue)> = built_finding
            .values()
            .iter()
            .map(|v| (v.name(), v.value()))
            .collect();
        let yaml_values: Vec<(&str, &OutputValue)> = yaml_finding
            .values()
            .iter()
            .map(|v| (v.name(), v.value()))
            .collect();
        assert_eq!(built_values, yaml_values);
    }
}

/// A Left join reports the same pairs as the YAML rule: repeated
/// right keys across batches expand, and unmatched left rows carry
/// no matched origin.
#[test]
fn code_built_left_join_parity() {
    let inventory = [dm_target(), tv_entry()];
    let left_schema = schema(&[("K", DataType::Utf8, true)]);
    let left = vec![
        batch(
            left_schema.clone(),
            vec![("K", utf8(&[Some("A"), Some("B")]))],
        ),
        batch(left_schema.clone(), vec![("K", utf8(&[]))]),
        batch(left_schema, vec![("K", utf8(&[Some("A"), None, Some("")]))]),
    ];
    let right_schema = schema(&[("K", DataType::Utf8, true), ("R", DataType::Utf8, true)]);
    let right = vec![
        batch(
            right_schema.clone(),
            vec![("K", utf8(&[Some("A")])), ("R", utf8(&[Some("v0")]))],
        ),
        batch(
            right_schema,
            vec![
                ("K", utf8(&[Some("C"), Some("A")])),
                ("R", utf8(&[Some("v1"), Some("v2")])),
            ],
        ),
    ];
    let mut tables = HashMap::new();
    tables.insert("dm-id".to_string(), left);
    tables.insert("tv-id".to_string(), right);
    let yaml = eval(
        &match_rule(
            "left",
            "      - K
",
            &["K", "TV.R"],
        ),
        dm_target(),
        &inventory,
        &tables,
        &RefCell::new(Vec::new()),
    );
    let built = select(
        Rule::record_data(Plan::all([Plan::exists("K")]), "msg", Sensitivity::Record)
            .with_basic_match(BasicMatch::new(
                "TV",
                vec![("K".to_string(), "K".to_string())],
                JoinType::Left,
            ))
            .with_output_variables(vec!["K".to_string(), "TV.R".to_string()])
            .evaluate_on_submission(
                &inventory,
                &Budget::default(),
                map_loader(&tables, &RefCell::new(Vec::new())),
            )
            .unwrap(),
        "dm-id",
    );
    assert_eq!(origin_pairs(&built), origin_pairs(&yaml));
    assert_eq!(built.record_findings().len(), 7);
    let unmatched = &built.record_findings()[2];
    assert!(unmatched.matched_origin().is_none());
    let right_value = unmatched
        .values()
        .iter()
        .find(|v| v.name() == "TV.R")
        .expect("TV.R output");
    assert_eq!(right_value.value(), &OutputValue::Null);
}

/// `{Name}.{VAR}` reads the right table in comparison operands and
/// outputs while the unqualified name reads the left one — the same
/// resolution as the YAML document.
#[test]
fn code_built_qualified_names() {
    let inventory = [dm_target(), tv_entry()];
    let mut tables = HashMap::new();
    tables.insert(
        "dm-id".to_string(),
        two_text_table("K", "VISITDY", &[Some("A")], &[Some("1")]),
    );
    tables.insert(
        "tv-id".to_string(),
        two_text_table("K", "VISITDY", &[Some("A")], &[Some("9")]),
    );
    let built = select(
        Rule::record_data(
            Plan::all([Plan::not_equal_to(
                Column::Name("VISITDY".to_string()),
                Operand::Column(Column::Name("TV.VISITDY".to_string())),
            )]),
            "msg",
            Sensitivity::Record,
        )
        .with_basic_match(BasicMatch::new(
            "TV",
            vec![("K".to_string(), "K".to_string())],
            JoinType::Inner,
        ))
        .with_output_variables(vec!["VISITDY".to_string(), "TV.VISITDY".to_string()])
        .evaluate_on_submission(
            &inventory,
            &Budget::default(),
            map_loader(&tables, &RefCell::new(Vec::new())),
        )
        .unwrap(),
        "dm-id",
    );
    assert_eq!(built.status(), ExecutionStatus::Succeeded);
    assert_eq!(built.outcome(), Some(CheckOutcome::Fail));
    let values: Vec<(&str, &OutputValue)> = built.record_findings()[0]
        .values()
        .iter()
        .map(|v| (v.name(), v.value()))
        .collect();
    assert_eq!(
        values,
        vec![
            ("VISITDY", &OutputValue::Text("1".to_string())),
            ("TV.VISITDY", &OutputValue::Text("9".to_string())),
        ]
    );
}

/// `--` column names expand against the target domain for both the
/// joined projection and the check plan, as on the YAML path.
#[test]
fn code_built_prefixed_leaf_expands() {
    let inventory = [dm_target(), tv_entry()];
    let mut tables = HashMap::new();
    tables.insert(
        "dm-id".to_string(),
        two_text_table("K", "DMFLAG", &[Some("A")], &[Some("x")]),
    );
    tables.insert("tv-id".to_string(), text_table("K", &[Some("A")]));
    let built = select(
        Rule::record_data(
            Plan::all([Plan::exists("--FLAG")]),
            "msg",
            Sensitivity::Record,
        )
        .with_basic_match(BasicMatch::new(
            "TV",
            vec![("K".to_string(), "K".to_string())],
            JoinType::Inner,
        ))
        .evaluate_on_submission(
            &inventory,
            &Budget::default(),
            map_loader(&tables, &RefCell::new(Vec::new())),
        )
        .unwrap(),
        "dm-id",
    );
    assert_eq!(built.status(), ExecutionStatus::Succeeded);
    assert_eq!(built.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(built.record_findings().len(), 1);
    assert_eq!(
        built.record_findings()[0].matched_origin(),
        Some((
            "tv-id",
            RowOrigin {
                batch_ordinal: 0,
                row_in_batch: 0,
                global_row: 0
            }
        ))
    );
}

/// Definition validation reports before any load: join/scope/sense
/// mismatches and unadopted forms flag `unsupported`, malformed or
/// duplicated keys and stray qualified names are errors — the same
/// statuses the YAML document reports for the same shapes.
#[test]
fn code_built_match_rejections() {
    let target = dm_target();
    let ok_check = || Plan::all([Plan::exists("K")]);
    let ok_match = |keys: Vec<(String, String)>| BasicMatch::new("TV", keys, JoinType::Inner);
    let unsupported = [vec![]];
    for keys in unsupported {
        let report = Rule::record_data(ok_check(), "m", Sensitivity::Record)
            .with_basic_match(ok_match(keys))
            .evaluate_on_submission(&[target], &Budget::default(), never)
            .unwrap();
        assert_eq!(report.status(), ExecutionStatus::Unsupported);
        assert_eq!(
            report.diagnostic().map(|diagnostic| diagnostic.code),
            Some("unsupported_definition")
        );
        assert!(report.reports().is_empty());
    }
    let errors = [
        Rule::record_data(ok_check(), "m", Sensitivity::Record).with_basic_match(ok_match(vec![
            ("K".to_string(), "K".to_string()),
            ("K".to_string(), "K".to_string()),
        ])),
        Rule::record_data(ok_check(), "m", Sensitivity::Record)
            .with_basic_match(ok_match(vec![("bad name".to_string(), "K".to_string())])),
        Rule::record_data(ok_check(), "m", Sensitivity::Record).with_basic_match(BasicMatch::new(
            "bad name",
            vec![("K".into(), "K".into())],
            JoinType::Inner,
        )),
        Rule::record_data(Plan::all([Plan::exists("XX.V")]), "m", Sensitivity::Record)
            .with_basic_match(ok_match(vec![("K".to_string(), "K".to_string())])),
    ];
    for (index, rule) in errors.iter().enumerate() {
        let report = rule
            .evaluate_on_submission(&[target], &Budget::default(), never)
            .unwrap();
        assert_eq!(report.status(), ExecutionStatus::Error, "case {index}");
        assert!(report.reports().is_empty());
    }
}

#[test]
fn domain_presence_match_remains_unsupported_without_loading() {
    let rule = Rule::domain_presence(DomainCondition::all([DomainCondition::exists("DM")]), "m")
        .with_basic_match(BasicMatch::new(
            "TV",
            vec![("K".to_string(), "K".to_string())],
            JoinType::Inner,
        ));
    let submission = rule
        .evaluate_on_submission(&[dm_target(), tv_entry()], &Budget::default(), never)
        .unwrap();
    let report = select(submission, "dm-id");
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    let diagnostic = report.diagnostic().unwrap();
    assert_eq!(diagnostic.code, "unsupported");
    assert_eq!(diagnostic.path.as_deref(), Some("Match Datasets"));
}

#[test]
fn code_built_reserved_match_names() {
    for name in ["SUPPAE", "ALL"] {
        let report = Rule::record_data(Plan::all([Plan::exists("K")]), "m", Sensitivity::Record)
            .with_basic_match(BasicMatch::new(
                name,
                vec![("K".to_string(), "K".to_string())],
                JoinType::Inner,
            ))
            .evaluate_on_submission(&[dm_target()], &Budget::default(), never)
            .unwrap();
        assert_eq!(report.status(), ExecutionStatus::Unsupported, "{name}");
        let diagnostic = report.diagnostic().unwrap();
        assert_eq!(diagnostic.code, "unsupported_definition", "{name}");
        assert_eq!(
            diagnostic.path.as_deref(),
            Some("Match Datasets[0].Name"),
            "{name}"
        );
        assert!(report.reports().is_empty(), "{name}");
    }
}

/// An empty `keys` list reports `unsupported` for both the code-built
/// `BasicMatch` and the YAML `Keys: []` before any table loads.
#[test]
fn empty_keys_reject_like_yaml() {
    let yaml = match_rule(
        "inner",
        "      []
",
        &[],
    );
    let target = dm_target();
    let yaml_report = evaluate_yaml_loader(
        &yaml,
        target.id(),
        target.domain(),
        target.class(),
        &Budget::default(),
        panic_batches,
    )
    .unwrap();
    let built = Rule::record_data(Plan::all([Plan::exists("K")]), "msg", Sensitivity::Record)
        .with_basic_match(BasicMatch::new("TV", vec![], JoinType::Inner))
        .evaluate_on_submission(&[target], &Budget::default(), never)
        .unwrap();
    assert_eq!(built.status(), yaml_report.status());
    assert_eq!(built.status(), ExecutionStatus::Unsupported);
    assert_eq!(
        built.diagnostic().unwrap().code,
        yaml_report.diagnostic().unwrap().code
    );
}
