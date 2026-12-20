//! Public `evaluate_rule_on_submission` acceptance tests for the
//! adopted `RELREC`/`Wildcard` `Match Datasets` pairing
//! (CORE-900001/FB6901): relation rows pair on
//! `(STUDYID, USUBJID, RELID)` from `RDOMAIN = <target>` to
//! `RDOMAIN = <wildcard>`, row selectors bind each side's dynamic
//! `IDVAR`/`IDVARVAL`, and matched findings report the actual
//! wildcard-domain row — never a `RELREC` row.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, DatasetEntry, ExecutionStatus, OutputValue, evaluate_rule_on_submission,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

/// The pinned CORE-900001 rule, reduced to its checked shape:
/// `PPCAT` mismatches the linked PC row's `PCTEST`.
const RELREC_CATEGORY_RULE: &str = r#"Check:
  all:
    - name: PPCAT
      operator: non_empty
    - name: PPCAT
      operator: not_equal_to
      value: RELREC.PCTEST
Core:
  Id: CORE-900001
  Status: Published
  Version: '1'
Description: PPCAT matches Test Name (PCTEST) for that same drug or metabolite.
Executability: Partially Executable - Possible Underreporting
Authorities:
  - Organization: FDA
Match Datasets:
  - Name: RELREC
    Wildcard: PC
Outcome:
  Message: PPCAT does not match a Test Name (PCTEST) in the PC dataset.
  Output Variables:
    - PPCAT
    - RELREC.PCRFTDTC
    - RELREC.PCTEST
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - FINDINGS
  Domains:
    Include:
      - PP
Sensitivity: Record
"#;

/// The published rule verbatim: beside the `not_equal_to` pair it
/// carries `RELREC.PCRFTDTC non_empty` — a presence leaf reading a
/// qualified column of the matched side — and `PPRFTDTC equal_to
/// RELREC.PCRFTDTC`.
const RELREC_FULL_RULE: &str = include_str!("../fixtures/composed/ppcat_relrec_consistency.yaml");

/// The PP target in scope.
fn pp_target() -> DatasetEntry<'static> {
    DatasetEntry::new("pp-id")
        .with_domain("PP")
        .with_class("FINDINGS")
}

/// The wildcard PC dataset.
fn pc_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("pc-id")
        .with_name("PC")
        .with_domain("PC")
        .with_class("FINDINGS")
}

/// The RELREC relation table.
fn relrec_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("relrec-id")
        .with_name("RELREC")
        .with_domain("RELREC")
}

/// The RELREC column layout.
fn relrec_schema() -> Arc<arrow_schema::Schema> {
    schema(&[
        ("STUDYID", DataType::Utf8, true),
        ("USUBJID", DataType::Utf8, true),
        ("RELID", DataType::Utf8, true),
        ("RDOMAIN", DataType::Utf8, true),
        ("IDVAR", DataType::Utf8, true),
        ("IDVARVAL", DataType::Utf8, true),
    ])
}

/// One RELREC batch from
/// `(STUDYID, USUBJID, RELID, RDOMAIN, IDVAR, IDVARVAL)` tuples.
fn relrec_batch(
    rows: &[(
        Option<&str>,
        Option<&str>,
        Option<&str>,
        Option<&str>,
        Option<&str>,
        Option<&str>,
    )],
) -> RecordBatch {
    let column = |index: usize| {
        utf8(
            &rows
                .iter()
                .map(|row| match index {
                    0 => row.0,
                    1 => row.1,
                    2 => row.2,
                    3 => row.3,
                    4 => row.4,
                    _ => row.5,
                })
                .collect::<Vec<_>>(),
        )
    };
    batch(
        relrec_schema(),
        vec![
            ("STUDYID", column(0)),
            ("USUBJID", column(1)),
            ("RELID", column(2)),
            ("RDOMAIN", column(3)),
            ("IDVAR", column(4)),
            ("IDVARVAL", column(5)),
        ],
    )
}

fn relrec_table(
    rows: &[(
        Option<&str>,
        Option<&str>,
        Option<&str>,
        Option<&str>,
        Option<&str>,
        Option<&str>,
    )],
) -> Vec<RecordBatch> {
    vec![relrec_batch(rows)]
}

/// The PP schema shared by every target batch.
fn pp_schema() -> Arc<arrow_schema::Schema> {
    schema(&[
        ("STUDYID", DataType::Utf8, true),
        ("USUBJID", DataType::Utf8, true),
        ("DOMAIN", DataType::Utf8, true),
        ("PPSEQ", DataType::Int64, true),
        ("PPCAT", DataType::Utf8, true),
        ("PPRFTDTC", DataType::Utf8, true),
    ])
}

/// One PP batch from `(USUBJID, PPSEQ, PPCAT)` tuples — `STUDYID` is
/// `S1` throughout.
fn pp_batch(rows: &[(Option<&str>, Option<i64>, Option<&str>)]) -> RecordBatch {
    batch(
        pp_schema(),
        vec![
            (
                "STUDYID",
                utf8(&rows.iter().map(|_| Some("S1")).collect::<Vec<_>>()),
            ),
            (
                "USUBJID",
                utf8(&rows.iter().map(|row| row.0).collect::<Vec<_>>()),
            ),
            (
                "DOMAIN",
                utf8(&rows.iter().map(|_| Some("PP")).collect::<Vec<_>>()),
            ),
            (
                "PPSEQ",
                int64(&rows.iter().map(|row| row.1).collect::<Vec<_>>()),
            ),
            (
                "PPCAT",
                utf8(&rows.iter().map(|row| row.2).collect::<Vec<_>>()),
            ),
            (
                "PPRFTDTC",
                utf8(&rows.iter().map(|_| Some("2020-01-01")).collect::<Vec<_>>()),
            ),
        ],
    )
}

/// The PC schema shared by every right batch.
fn pc_schema() -> Arc<arrow_schema::Schema> {
    schema(&[
        ("STUDYID", DataType::Utf8, true),
        ("USUBJID", DataType::Utf8, true),
        ("PCSEQ", DataType::Int64, true),
        ("PCTEST", DataType::Utf8, true),
        ("PCRFTDTC", DataType::Utf8, true),
    ])
}

/// One PC batch from `(USUBJID, PCSEQ, PCTEST, PCRFTDTC)` tuples.
fn pc_batch(rows: &[(Option<&str>, Option<i64>, Option<&str>, Option<&str>)]) -> RecordBatch {
    batch(
        pc_schema(),
        vec![
            (
                "STUDYID",
                utf8(&rows.iter().map(|_| Some("S1")).collect::<Vec<_>>()),
            ),
            (
                "USUBJID",
                utf8(&rows.iter().map(|row| row.0).collect::<Vec<_>>()),
            ),
            (
                "PCSEQ",
                int64(&rows.iter().map(|row| row.1).collect::<Vec<_>>()),
            ),
            (
                "PCTEST",
                utf8(&rows.iter().map(|row| row.2).collect::<Vec<_>>()),
            ),
            (
                "PCRFTDTC",
                utf8(&rows.iter().map(|row| row.3).collect::<Vec<_>>()),
            ),
        ],
    )
}

/// A loader that serves a fixed map and records requested IDs.
fn map_loader<'a>(
    tables: &'a HashMap<String, Vec<RecordBatch>>,
    calls: &'a RefCell<Vec<String>>,
) -> impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, String> + 'a {
    move |id| {
        calls.borrow_mut().push(id.to_string());
        Ok(tables.get(id).cloned())
    }
}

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

fn value<'a>(finding: &'a core_rs::RecordFinding, name: &str) -> &'a OutputValue {
    finding
        .values()
        .iter()
        .find(|output| output.name() == name)
        .unwrap_or_else(|| panic!("no output named {name}"))
        .value()
}

// ---------------------------------------------------------------------------
// The reduced verbatim pairing
// ---------------------------------------------------------------------------

/// Each PP subject links its PC row through `RELID = 1` edges whose
/// `IDVAR`/`IDVARVAL` select `PPSEQ`/`PCSEQ`. Every `PPCAT` mismatches
/// the linked `PCTEST`, so each PP row finds at its own coordinates
/// with the actual PC row as the matched origin — RELREC rows never
/// appear. A duplicated edge and `LB`/`99` rows add nothing; the `LB`
/// table is never loaded.
#[test]
fn relrec_match() {
    let inventory = [pp_target(), pc_entry(), relrec_entry()];
    let mut tables = HashMap::new();
    tables.insert(
        "pp-id".to_string(),
        vec![
            pp_batch(&[
                (Some("01"), Some(1), Some("DRUGX1")),
                (Some("02"), Some(2), Some("DRUGX2")),
            ]),
            // A zero-row batch keeps ordinals intact downstream.
            pp_batch(&[]),
            pp_batch(&[(Some("03"), Some(3), Some("DRUGX3"))]),
        ],
    );
    tables.insert(
        "pc-id".to_string(),
        vec![
            pc_batch(&[(Some("01"), Some(9), Some("StudyDrug"), Some("D1"))]),
            pc_batch(&[
                (Some("02"), Some(10), Some("StudyDrug"), Some("D2")),
                (Some("03"), Some(11), Some("StudyDrug"), Some("D3")),
            ]),
        ],
    );
    tables.insert(
        "relrec-id".to_string(),
        relrec_table(&[
            (
                Some("S1"),
                Some("01"),
                Some("1"),
                Some("PP"),
                Some("PPSEQ"),
                Some("1"),
            ),
            (
                Some("S1"),
                Some("01"),
                Some("1"),
                Some("PC"),
                Some("PCSEQ"),
                Some("9"),
            ),
            // A repeated identical relation tuple adds no pair.
            (
                Some("S1"),
                Some("01"),
                Some("1"),
                Some("PP"),
                Some("PPSEQ"),
                Some("1"),
            ),
            (
                Some("S1"),
                Some("02"),
                Some("1"),
                Some("PP"),
                Some("PPSEQ"),
                Some("2"),
            ),
            (
                Some("S1"),
                Some("02"),
                Some("1"),
                Some("PC"),
                Some("PCSEQ"),
                Some("10"),
            ),
            (
                Some("S1"),
                Some("03"),
                Some("1"),
                Some("PP"),
                Some("PPSEQ"),
                Some("3"),
            ),
            (
                Some("S1"),
                Some("03"),
                Some("1"),
                Some("PC"),
                Some("PCSEQ"),
                Some("11"),
            ),
            // An edge to an unavailable LB table is ignored.
            (
                Some("S1"),
                Some("03"),
                Some("2"),
                Some("LB"),
                Some("LBSEQ"),
                Some("4"),
            ),
            // A subject with no records never participates.
            (
                Some("S1"),
                Some("99"),
                Some("1"),
                Some("PP"),
                Some("PPSEQ"),
                Some("9"),
            ),
        ]),
    );
    for yaml in [
        RELREC_CATEGORY_RULE.to_string(),
        RELREC_CATEGORY_RULE.replace(
            "    Wildcard: PC
",
            "    Wildcard: PC
    Join Type: inner
",
        ),
    ] {
        let calls = RefCell::new(Vec::new());
        let report = eval(&yaml, pp_target(), &inventory, &tables, &calls);
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
        assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
        // The matched dataset is PC — the relation table is not reported.
        assert_eq!(report.matched_dataset_id(), Some("pc-id"));
        // Only the target, the wildcard table, and RELREC load.
        assert_eq!(calls.borrow().as_slice(), &["pp-id", "pc-id", "relrec-id"]);

        let findings = report.record_findings();
        let pairs: Vec<(usize, &str, usize)> = findings
            .iter()
            .map(|finding| {
                let (id, origin) = finding.matched_origin().expect("a matched right row");
                (finding.origin().global_row, id, origin.global_row)
            })
            .collect();
        assert_eq!(
            pairs,
            vec![
                (0, "pc-id", 0),
                (1, "pc-id", 1),
                // The empty batch shifted no ordinals.
                (2, "pc-id", 2),
            ]
        );
        assert_eq!(
            value(&findings[0], "RELREC.PCTEST"),
            &OutputValue::Text("StudyDrug".to_string())
        );
        assert_eq!(
            value(&findings[2], "RELREC.PCRFTDTC"),
            &OutputValue::Text("D3".to_string())
        );
    }

    let dataset = RELREC_CATEGORY_RULE.replace("Sensitivity: Record", "Sensitivity: Dataset");
    let report = eval(
        &dataset,
        pp_target(),
        &inventory,
        &tables,
        &RefCell::new(Vec::new()),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(report.matched_dataset_id(), Some("pc-id"));
    let finding = report.dataset_finding().expect("a dataset finding");
    let left_rows: Vec<usize> = finding
        .failing_rows()
        .iter()
        .map(|origin| origin.global_row)
        .collect();
    assert_eq!(left_rows, [0, 1, 2]);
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
    assert_eq!(pairs, [(0, Some(0)), (1, Some(1)), (2, Some(2))]);
}

// ---------------------------------------------------------------------------
// Link selectors
// ---------------------------------------------------------------------------

/// Two subject-level edges — both `IDVAR`/`IDVARVAL` blank — link the
/// PP row to every same-subject PC row in physical order.
#[test]
fn subject_level_edges_emit_all_candidates_in_order() {
    let inventory = [pp_target(), pc_entry(), relrec_entry()];
    let mut tables = HashMap::new();
    tables.insert(
        "pp-id".to_string(),
        vec![pp_batch(&[(Some("01"), Some(1), Some("X"))])],
    );
    tables.insert(
        "pc-id".to_string(),
        vec![pc_batch(&[
            (Some("01"), Some(1), Some("A"), Some("D1")),
            (Some("01"), Some(2), Some("B"), Some("D2")),
        ])],
    );
    tables.insert(
        "relrec-id".to_string(),
        relrec_table(&[
            (Some("S1"), Some("01"), Some("1"), Some("PP"), None, None),
            (Some("S1"), Some("01"), Some("1"), Some("PC"), None, None),
        ]),
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(
        RELREC_CATEGORY_RULE,
        pp_target(),
        &inventory,
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let findings = report.record_findings();
    let matched: Vec<usize> = findings
        .iter()
        .map(|finding| finding.matched_origin().expect("a match").1.global_row)
        .collect();
    assert_eq!(matched, vec![0, 1]);
    assert_eq!(
        value(&findings[0], "RELREC.PCTEST"),
        &OutputValue::Text("A".to_string())
    );
    assert_eq!(
        value(&findings[1], "RELREC.PCTEST"),
        &OutputValue::Text("B".to_string())
    );
}

/// The verbatim published rule: subject-level edges offer every PC
/// row in order to the four `all` leaves, and only the row sharing
/// the PP row's date under a different `PCTEST` flags — each earlier
/// candidate fails one leaf (`equal_to`, `non_empty`, `not_equal_to`
/// in turn). The finding carries the actual matched row's date and
/// name.
#[test]
fn verbatim_qualified_presence() {
    let inventory = [pp_target(), pc_entry(), relrec_entry()];
    let mut tables = HashMap::new();
    tables.insert(
        "pp-id".to_string(),
        vec![pp_batch(&[(Some("01"), Some(1), Some("WRONG"))])],
    );
    tables.insert(
        "pc-id".to_string(),
        vec![pc_batch(&[
            // A different date fails the `equal_to` leaf.
            (Some("01"), Some(1), Some("RIGHT-A"), Some("2019-12-31")),
            // A null date fails the `non_empty` leaf.
            (Some("01"), Some(2), Some("RIGHT-B"), None),
            // The same name fails the `not_equal_to` leaf.
            (Some("01"), Some(3), Some("WRONG"), Some("2020-01-01")),
            // The same date under a different name fails the Check.
            (Some("01"), Some(4), Some("RIGHT-D"), Some("2020-01-01")),
        ])],
    );
    tables.insert(
        "relrec-id".to_string(),
        relrec_table(&[
            (Some("S1"), Some("01"), Some("1"), Some("PP"), None, None),
            (Some("S1"), Some("01"), Some("1"), Some("PC"), None, None),
        ]),
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(RELREC_FULL_RULE, pp_target(), &inventory, &tables, &calls);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    let (id, origin) = findings[0].matched_origin().expect("a matched right row");
    assert_eq!(id, "pc-id");
    assert_eq!(origin.global_row, 3);
    assert_eq!(
        value(&findings[0], "PPRFTDTC"),
        &OutputValue::Text("2020-01-01".to_string())
    );
    assert_eq!(
        value(&findings[0], "RELREC.PCRFTDTC"),
        &OutputValue::Text("2020-01-01".to_string())
    );
    assert_eq!(
        value(&findings[0], "RELREC.PCTEST"),
        &OutputValue::Text("RIGHT-D".to_string())
    );
}

/// Both `IDVAR`s populated with both `IDVARVAL`s blank compares the
/// two named record cells — the group-style link — so the PP row
/// pairs only with the PC row whose named cell equals its own.
#[test]
fn group_style_edges_compare_named_cells() {
    let pp_schema = schema(&[
        ("STUDYID", DataType::Utf8, true),
        ("USUBJID", DataType::Utf8, true),
        ("PPGRPID", DataType::Utf8, true),
        ("PPCAT", DataType::Utf8, true),
    ]);
    let pc_schema = schema(&[
        ("STUDYID", DataType::Utf8, true),
        ("USUBJID", DataType::Utf8, true),
        ("PCGRPID", DataType::Utf8, true),
        ("PCSEQ", DataType::Int64, true),
        ("PCTEST", DataType::Utf8, true),
        ("PCRFTDTC", DataType::Utf8, true),
    ]);
    let inventory = [pp_target(), pc_entry(), relrec_entry()];
    let mut tables = HashMap::new();
    tables.insert(
        "pp-id".to_string(),
        table(
            pp_schema,
            vec![
                ("STUDYID", utf8(&[Some("S1")])),
                ("USUBJID", utf8(&[Some("01")])),
                ("PPGRPID", utf8(&[Some("A")])),
                ("PPCAT", utf8(&[Some("X")])),
            ],
        ),
    );
    tables.insert(
        "pc-id".to_string(),
        table(
            pc_schema,
            vec![
                ("STUDYID", utf8(&[Some("S1"), Some("S1")])),
                ("USUBJID", utf8(&[Some("01"), Some("01")])),
                ("PCGRPID", utf8(&[Some("B"), Some("A")])),
                ("PCSEQ", int64(&[Some(1), Some(2)])),
                ("PCTEST", utf8(&[Some("T1"), Some("T2")])),
                ("PCRFTDTC", utf8(&[Some("D1"), Some("D2")])),
            ],
        ),
    );
    tables.insert(
        "relrec-id".to_string(),
        relrec_table(&[
            (
                Some("S1"),
                Some("01"),
                Some("1"),
                Some("PP"),
                Some("PPGRPID"),
                None,
            ),
            (
                Some("S1"),
                Some("01"),
                Some("1"),
                Some("PC"),
                Some("PCGRPID"),
                None,
            ),
        ]),
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(
        RELREC_CATEGORY_RULE,
        pp_target(),
        &inventory,
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(
        findings[0].matched_origin().expect("a match").1.global_row,
        1
    );
    assert_eq!(
        value(&findings[0], "RELREC.PCTEST"),
        &OutputValue::Text("T2".to_string())
    );
}

#[test]
fn dataset_relations_link_named_cells_within_the_same_subject() {
    let inventory = [pp_target(), pc_entry(), relrec_entry()];
    let mut tables = HashMap::from([
        (
            "pp-id".into(),
            vec![pp_batch(&[(Some("01"), Some(7), Some("X"))])],
        ),
        (
            "pc-id".into(),
            vec![pc_batch(&[
                (Some("01"), Some(8), Some("NOT LINKED"), None),
                (Some("02"), Some(7), Some("OTHER SUBJECT"), None),
                (Some("01"), Some(7), Some("MATCHED"), None),
            ])],
        ),
    ]);
    for (right_type, expected) in [
        (Some("MANY"), CheckOutcome::Fail),
        (None, CheckOutcome::Skip),
    ] {
        let base = relrec_batch(&[
            (
                Some("S1"),
                None,
                Some("R1"),
                Some("PP"),
                Some("PPSEQ"),
                None,
            ),
            (
                Some("S1"),
                Some(""),
                Some("R1"),
                Some("PC"),
                Some("PCSEQ"),
                None,
            ),
        ]);
        let mut fields = base.schema().fields().to_vec();
        fields.push(Arc::new(arrow_schema::Field::new(
            "RELTYPE",
            DataType::Utf8,
            true,
        )));
        let mut columns = base.columns().to_vec();
        columns.push(utf8(&[Some("ONE"), right_type]));
        tables.insert(
            "relrec-id".into(),
            vec![
                RecordBatch::try_new(Arc::new(arrow_schema::Schema::new(fields)), columns).unwrap(),
            ],
        );
        for yaml in [
            RELREC_CATEGORY_RULE.to_owned(),
            RELREC_CATEGORY_RULE
                .replace("Wildcard: PC", "Wildcard: '**'")
                .replace("RELREC.PCTEST", "RELREC.**TEST")
                .replace("RELREC.PCRFTDTC", "RELREC.**RFTDTC"),
        ] {
            let report = eval(
                &yaml,
                pp_target(),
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
            assert_eq!(
                report.outcome(),
                Some(expected),
                "{:?}",
                report.diagnostic()
            );
            if expected == CheckOutcome::Fail {
                let [finding] = report.record_findings() else {
                    panic!("expected exactly one finding");
                };
                let (id, origin) = finding.matched_origin().expect("the named-cell match");
                assert_eq!(id, "pc-id");
                assert_eq!(origin.global_row, 2);
            }
        }
    }
}

/// Blank-subject rows carrying exact `IDVARVAL` selectors are record
/// references even when `RELTYPE` is absent: the selector itself identifies
/// the record.  The relaxed shape does not weaken the group-style rule —
/// that still requires `RELTYPE` when both selector values are blank.
#[test]
fn blank_subject_exact_record_selectors_do_not_require_reltype() {
    let inventory = [pp_target(), pc_entry(), relrec_entry()];
    let mut tables = HashMap::new();
    tables.insert(
        "pp-id".to_string(),
        vec![pp_batch(&[(Some("01"), Some(7), Some("X"))])],
    );
    tables.insert(
        "pc-id".to_string(),
        vec![pc_batch(&[(Some("01"), Some(7), Some("MATCHED"), None)])],
    );
    tables.insert(
        "relrec-id".to_string(),
        relrec_table(&[
            (
                Some("S1"),
                None,
                Some("R1"),
                Some("PP"),
                Some("PPSEQ"),
                Some("7"),
            ),
            (
                Some("S1"),
                Some(""),
                Some("R1"),
                Some("PC"),
                Some("PCSEQ"),
                Some("7"),
            ),
        ]),
    );
    let report = eval(
        RELREC_CATEGORY_RULE,
        pp_target(),
        &inventory,
        &tables,
        &RefCell::new(Vec::new()),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let [finding] = report.record_findings() else {
        panic!("expected exactly one finding");
    };
    assert_eq!(
        finding
            .matched_origin()
            .expect("the exact-record match")
            .1
            .global_row,
        0
    );
}

/// An edge whose `IDVARVAL` names no real record — a wrong `PCSEQ` —
/// and a left row with no relations at all produce no pairs: the
/// report skips with `no_matched_rows`.
#[test]
fn unlinked_records_skip_no_matched_rows() {
    let inventory = [pp_target(), pc_entry(), relrec_entry()];
    let mut tables = HashMap::new();
    tables.insert(
        "pp-id".to_string(),
        vec![pp_batch(&[(Some("01"), Some(1), Some("X"))])],
    );
    tables.insert(
        "pc-id".to_string(),
        vec![pc_batch(&[(Some("01"), Some(1), Some("T"), Some("D"))])],
    );
    tables.insert(
        "relrec-id".to_string(),
        relrec_table(&[
            (
                Some("S1"),
                Some("01"),
                Some("1"),
                Some("PP"),
                Some("PPSEQ"),
                Some("1"),
            ),
            // `PCSEQ = 99` selects nothing.
            (
                Some("S1"),
                Some("01"),
                Some("1"),
                Some("PC"),
                Some("PCSEQ"),
                Some("99"),
            ),
        ]),
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(
        RELREC_CATEGORY_RULE,
        pp_target(),
        &inventory,
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(
        report.diagnostic().expect("a diagnostic").code,
        "no_matched_rows"
    );

    // A provided RELREC with no applicable edges skips the same way.
    let mut tables = HashMap::new();
    tables.insert(
        "pp-id".to_string(),
        vec![pp_batch(&[(Some("01"), Some(1), Some("X"))])],
    );
    tables.insert(
        "pc-id".to_string(),
        vec![pc_batch(&[(Some("01"), Some(1), Some("T"), Some("D"))])],
    );
    tables.insert(
        "relrec-id".to_string(),
        relrec_table(&[(
            Some("S1"),
            Some("01"),
            Some("1"),
            Some("LB"),
            Some("LBSEQ"),
            Some("1"),
        )]),
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(
        RELREC_CATEGORY_RULE,
        pp_target(),
        &inventory,
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(
        report.diagnostic().expect("a diagnostic").code,
        "no_matched_rows"
    );
}

// ---------------------------------------------------------------------------
// Identity and schema preflights
// ---------------------------------------------------------------------------

/// RELREC or the wildcard domain absent from the inventory resolves
/// `unresolved_reference` before any load; a listed-but-unloaded
/// table is `missing_input`. Both diagnostics precede the loader.
#[test]
fn relrec_identity_preflights() {
    let mut tables = HashMap::new();
    tables.insert(
        "pp-id".to_string(),
        vec![pp_batch(&[(Some("01"), Some(1), Some("X"))])],
    );
    tables.insert(
        "pc-id".to_string(),
        vec![pc_batch(&[(Some("01"), Some(1), Some("T"), Some("D"))])],
    );
    tables.insert("relrec-id".to_string(), relrec_table(&[]));

    // No RELREC entry — the relation table never resolves.
    let calls = RefCell::new(Vec::new());
    let report = eval(
        RELREC_CATEGORY_RULE,
        pp_target(),
        &[pp_target(), pc_entry()],
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().expect("a diagnostic").code,
        "unresolved_reference"
    );
    assert!(calls.borrow().is_empty());

    // No PC domain and no PP↔PC relation row — the pairing is
    // definitively empty even though the wildcard table is unsubmitted.
    let calls = RefCell::new(Vec::new());
    let report = eval(
        RELREC_CATEGORY_RULE,
        pp_target(),
        &[pp_target(), relrec_entry()],
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(
        report.diagnostic().expect("a diagnostic").code,
        "no_matched_rows"
    );

    // No PC domain, but RELREC proves a PP↔PC relation exists — the
    // missing wildcard table remains an unresolved reference.
    let mut tables = HashMap::new();
    tables.insert(
        "pp-id".to_string(),
        vec![pp_batch(&[(Some("01"), Some(1), Some("X"))])],
    );
    tables.insert(
        "relrec-id".to_string(),
        relrec_table(&[
            (Some("S1"), Some("01"), Some("1"), Some("PP"), None, None),
            (Some("S1"), Some("01"), Some("1"), Some("PC"), None, None),
        ]),
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(
        RELREC_CATEGORY_RULE,
        pp_target(),
        &[pp_target(), relrec_entry()],
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().expect("a diagnostic").code,
        "unresolved_reference"
    );

    // The wildcard table missing from the loader.
    let inventory = [pp_target(), pc_entry(), relrec_entry()];
    let mut tables = HashMap::new();
    tables.insert(
        "pp-id".to_string(),
        vec![pp_batch(&[(Some("01"), Some(1), Some("X"))])],
    );
    tables.insert("relrec-id".to_string(), relrec_table(&[]));
    let calls = RefCell::new(Vec::new());
    let report = eval(
        RELREC_CATEGORY_RULE,
        pp_target(),
        &inventory,
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().expect("a diagnostic").code,
        "missing_input"
    );
    // The relation table missing from the loader.
    let mut tables = HashMap::new();
    tables.insert(
        "pp-id".to_string(),
        vec![pp_batch(&[(Some("01"), Some(1), Some("X"))])],
    );
    tables.insert(
        "pc-id".to_string(),
        vec![pc_batch(&[(Some("01"), Some(1), Some("T"), Some("D"))])],
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(
        RELREC_CATEGORY_RULE,
        pp_target(),
        &inventory,
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().expect("a diagnostic").code,
        "missing_input"
    );
}

/// A non-text mandatory RELREC column and an `IDVAR` naming no right
/// column are `Incomplete`, not a silently broad join.
#[test]
fn relrec_schema_guards() {
    let inventory = [pp_target(), pc_entry(), relrec_entry()];
    // `RELID` declared `Int64` — the mandatory text typing fails even
    // with rows present.
    let typed = schema(&[
        ("STUDYID", DataType::Utf8, true),
        ("USUBJID", DataType::Utf8, true),
        ("RELID", DataType::Int64, true),
        ("RDOMAIN", DataType::Utf8, true),
        ("IDVAR", DataType::Utf8, true),
        ("IDVARVAL", DataType::Utf8, true),
    ]);
    let mut tables = HashMap::new();
    tables.insert(
        "pp-id".to_string(),
        vec![pp_batch(&[(Some("01"), Some(1), Some("X"))])],
    );
    tables.insert(
        "pc-id".to_string(),
        vec![pc_batch(&[(Some("01"), Some(1), Some("T"), Some("D"))])],
    );
    tables.insert(
        "relrec-id".to_string(),
        table(
            typed,
            vec![
                ("STUDYID", utf8(&[Some("S1")])),
                ("USUBJID", utf8(&[Some("01")])),
                ("RELID", int64(&[Some(1)])),
                ("RDOMAIN", utf8(&[Some("PP")])),
                ("IDVAR", utf8(&[Some("PPSEQ")])),
                ("IDVARVAL", utf8(&[Some("1")])),
            ],
        ),
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(
        RELREC_CATEGORY_RULE,
        pp_target(),
        &inventory,
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);

    // A wildcard-side `IDVAR` naming no PC column is `UnknownColumn`.
    let mut tables = HashMap::new();
    tables.insert(
        "pp-id".to_string(),
        vec![pp_batch(&[(Some("01"), Some(1), Some("X"))])],
    );
    tables.insert(
        "pc-id".to_string(),
        vec![pc_batch(&[(Some("01"), Some(1), Some("T"), Some("D"))])],
    );
    tables.insert(
        "relrec-id".to_string(),
        relrec_table(&[
            (
                Some("S1"),
                Some("01"),
                Some("1"),
                Some("PP"),
                Some("PPSEQ"),
                Some("1"),
            ),
            (
                Some("S1"),
                Some("01"),
                Some("1"),
                Some("PC"),
                Some("NOSUCH"),
                Some("1"),
            ),
        ]),
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(
        RELREC_CATEGORY_RULE,
        pp_target(),
        &inventory,
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert!(
        report
            .diagnostic()
            .expect("a diagnostic")
            .message
            .contains("NOSUCH")
    );
}

/// A dynamic RELREC match can consolidate counterparts in several
/// domains while a row-invariant numeric distinct operation is an
/// output. The merged finding copies the typed list once instead of
/// treating every `$id` scalar as optional text.
#[test]
fn dynamic_relrec_merges_numeric_distinct_output_across_counterparts() {
    let yaml = r#"Check:
  all:
    - name: PPCAT
      operator: non_empty
Core:
  Id: CORE-999998
  Status: Published
  Version: '1'
Description: dynamic RELREC numeric output test
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Match Datasets:
  - Name: RELREC
Operations:
  - id: $seqs
    operator: distinct
    name: PPSEQ
Outcome:
  Message: matched row violates the check
  Output Variables:
    - $seqs
Rule Type: Record Data
Scope:
  Classes:
    Include: [ALL]
  Domains:
    Include: [PP]
Sensitivity: Dataset
"#;
    let ex_entry = DatasetEntry::new("ex-id")
        .with_name("EX")
        .with_domain("EX")
        .with_class("FINDINGS");
    let inventory = [pp_target(), pc_entry(), ex_entry, relrec_entry()];
    let ex_schema = schema(&[
        ("STUDYID", DataType::Utf8, true),
        ("USUBJID", DataType::Utf8, true),
        ("EXSEQ", DataType::Int64, true),
    ]);
    let ex_batch = batch(
        ex_schema,
        vec![
            ("STUDYID", utf8(&[Some("S1"), Some("S1")])),
            ("USUBJID", utf8(&[Some("01"), Some("01")])),
            ("EXSEQ", int64(&[Some(7), Some(8)])),
        ],
    );
    let mut tables = HashMap::new();
    tables.insert(
        "pp-id".to_string(),
        vec![pp_batch(&[
            (Some("01"), Some(1), Some("DRUGX1")),
            (Some("01"), Some(2), Some("DRUGX2")),
        ])],
    );
    tables.insert(
        "pc-id".to_string(),
        vec![pc_batch(&[
            (Some("01"), Some(9), Some("StudyDrug"), Some("D1")),
            (Some("01"), Some(10), Some("StudyDrug"), Some("D2")),
        ])],
    );
    tables.insert("ex-id".to_string(), vec![ex_batch]);
    tables.insert(
        "relrec-id".to_string(),
        relrec_table(&[
            (
                Some("S1"),
                Some("01"),
                Some("R1"),
                Some("PP"),
                Some("PPSEQ"),
                Some("1"),
            ),
            (
                Some("S1"),
                Some("01"),
                Some("R1"),
                Some("PC"),
                Some("PCSEQ"),
                Some("9"),
            ),
            (
                Some("S1"),
                Some("01"),
                Some("R1"),
                Some("EX"),
                Some("EXSEQ"),
                Some("7"),
            ),
            (
                Some("S1"),
                Some("01"),
                Some("R2"),
                Some("PP"),
                Some("PPSEQ"),
                Some("2"),
            ),
            (
                Some("S1"),
                Some("01"),
                Some("R2"),
                Some("PC"),
                Some("PCSEQ"),
                Some("10"),
            ),
            (
                Some("S1"),
                Some("01"),
                Some("R2"),
                Some("EX"),
                Some("EXSEQ"),
                Some("8"),
            ),
        ]),
    );
    let report = eval(
        yaml,
        pp_target(),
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
    let finding = report
        .dataset_finding()
        .expect("one merged Dataset finding");
    assert_eq!(finding.scalar_values().len(), 1);
    let scalar = finding
        .scalar_values()
        .iter()
        .find(|scalar| scalar.name() == "$seqs")
        .expect("the numeric distinct output");
    assert_eq!(scalar.value(), &OutputValue::Int64List(vec![1, 2]));
    assert_eq!(scalar.source_dataset_id(), Some("pp-id"));
}

// ---------------------------------------------------------------------------
// Same-domain and unrelated relation filtering
// ---------------------------------------------------------------------------

fn presence_relrec_rule(domain: &str, column: &str, wildcard: &str) -> String {
    format!(
        "Check:\n  all:\n    - name: {column}\n      operator: non_empty\n\
         Core:\n  Id: CORE-999999\n  Status: Published\n  Version: '1'\n\
         Description: RELREC test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Match Datasets:\n  - Name: RELREC\n    Wildcard: {wildcard}\n\
         Outcome:\n  Message: matched row is populated\n\
         Rule Type: Record Data\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [{domain}]\n\
         Sensitivity: Record\n"
    )
}

fn named_entry<'a>(id: &'a str, domain: &'a str) -> DatasetEntry<'a> {
    DatasetEntry::new(id)
        .with_name(domain)
        .with_domain(domain)
        .with_class("FINDINGS")
}

fn fa_schema() -> Arc<arrow_schema::Schema> {
    schema(&[
        ("STUDYID", DataType::Utf8, true),
        ("USUBJID", DataType::Utf8, true),
        ("FASEQ", DataType::Int64, true),
    ])
}

fn fa_batch(rows: &[(Option<&str>, Option<i64>)]) -> RecordBatch {
    batch(
        fa_schema(),
        vec![
            (
                "STUDYID",
                utf8(&rows.iter().map(|_| Some("S1")).collect::<Vec<_>>()),
            ),
            (
                "USUBJID",
                utf8(&rows.iter().map(|row| row.0).collect::<Vec<_>>()),
            ),
            (
                "FASEQ",
                int64(&rows.iter().map(|row| row.1).collect::<Vec<_>>()),
            ),
        ],
    )
}

fn ae_schema() -> Arc<arrow_schema::Schema> {
    schema(&[
        ("STUDYID", DataType::Utf8, true),
        ("USUBJID", DataType::Utf8, true),
        ("AESEQ", DataType::Int64, true),
    ])
}

fn ae_batch(rows: &[(Option<&str>, Option<i64>)]) -> RecordBatch {
    batch(
        ae_schema(),
        vec![
            (
                "STUDYID",
                utf8(&rows.iter().map(|_| Some("S1")).collect::<Vec<_>>()),
            ),
            (
                "USUBJID",
                utf8(&rows.iter().map(|row| row.0).collect::<Vec<_>>()),
            ),
            (
                "AESEQ",
                int64(&rows.iter().map(|row| row.1).collect::<Vec<_>>()),
            ),
        ],
    )
}

/// With only one `RDOMAIN=FA` RELREC row for a same-domain wildcard,
/// there is no distinct counterpart relation row: the row must not
/// pair with itself, so the match is empty.
#[test]
fn same_domain_single_relrec_row_does_not_self_pair() {
    let inventory = [named_entry("fa-id", "FA"), relrec_entry()];
    let mut tables = HashMap::new();
    tables.insert(
        "fa-id".to_string(),
        vec![fa_batch(&[(Some("01"), Some(1))])],
    );
    tables.insert(
        "relrec-id".to_string(),
        relrec_table(&[(
            Some("S1"),
            Some("01"),
            Some("1"),
            Some("FA"),
            Some("FASEQ"),
            Some("1"),
        )]),
    );
    let report = eval(
        &presence_relrec_rule("FA", "FASEQ", "FA"),
        named_entry("fa-id", "FA"),
        &inventory,
        &tables,
        &RefCell::new(Vec::new()),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(
        report.diagnostic().expect("a diagnostic").code,
        "no_matched_rows"
    );
}

/// Two distinct same-domain RELREC rows sharing a RELID link the two
/// records in both directions, while each relation row itself is
/// excluded as its own counterpart.
#[test]
fn same_domain_distinct_relrec_rows_pair_without_self_edges() {
    let inventory = [named_entry("fa-id", "FA"), relrec_entry()];
    let mut tables = HashMap::new();
    tables.insert(
        "fa-id".to_string(),
        vec![fa_batch(&[(Some("01"), Some(1)), (Some("01"), Some(2))])],
    );
    tables.insert(
        "relrec-id".to_string(),
        relrec_table(&[
            (
                Some("S1"),
                Some("01"),
                Some("1"),
                Some("FA"),
                Some("FASEQ"),
                Some("1"),
            ),
            (
                Some("S1"),
                Some("01"),
                Some("1"),
                Some("FA"),
                Some("FASEQ"),
                Some("2"),
            ),
        ]),
    );
    let report = eval(
        &presence_relrec_rule("FA", "FASEQ", "FA"),
        named_entry("fa-id", "FA"),
        &inventory,
        &tables,
        &RefCell::new(Vec::new()),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let pairs: Vec<(usize, usize)> = report
        .record_findings()
        .iter()
        .map(|finding| {
            (
                finding.origin().global_row,
                finding
                    .matched_origin()
                    .expect("a matched FA row")
                    .1
                    .global_row,
            )
        })
        .collect();
    assert_eq!(pairs, [(0, 1), (1, 0)]);
}

/// An unrelated RELID's wildcard-side `IDVAR` is outside the active
/// AE↔FA relation and does not resolve against FA, so its missing
/// `FALNKID` column cannot stop the AE evaluation.
#[test]
fn unrelated_relid_idvar_is_not_resolved() {
    let inventory = [
        named_entry("ae-id", "AE"),
        named_entry("fa-id", "FA"),
        relrec_entry(),
    ];
    let mut tables = HashMap::new();
    tables.insert(
        "ae-id".to_string(),
        vec![ae_batch(&[(Some("01"), Some(1))])],
    );
    tables.insert(
        "fa-id".to_string(),
        vec![fa_batch(&[(Some("01"), Some(1))])],
    );
    tables.insert(
        "relrec-id".to_string(),
        relrec_table(&[
            (
                Some("S1"),
                Some("01"),
                Some("AEFA"),
                Some("AE"),
                Some("AESEQ"),
                Some("1"),
            ),
            (
                Some("S1"),
                Some("01"),
                Some("AEFA"),
                Some("FA"),
                Some("FASEQ"),
                Some("1"),
            ),
            // No AE row participates in EXFA; FALNKID does not exist
            // on FA and therefore must never resolve.
            (
                Some("S1"),
                Some("01"),
                Some("EXFA"),
                Some("FA"),
                Some("FALNKID"),
                Some("1"),
            ),
        ]),
    );
    let report = eval(
        &presence_relrec_rule("AE", "AESEQ", "FA"),
        named_entry("ae-id", "AE"),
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
    let [finding] = report.record_findings() else {
        panic!("expected exactly one finding");
    };
    assert_eq!(
        finding
            .matched_origin()
            .expect("a matched FA row")
            .1
            .global_row,
        0
    );
}

// ---------------------------------------------------------------------------
// Unadopted shapes
// ---------------------------------------------------------------------------

/// `RELREC` with `Keys`, an explicit left join, or a non-domain
/// wildcard selector stays `unsupported`; a wildcard that is not a
/// valid domain name is a definition error.
#[test]
fn relrec_shape_guards() {
    let cases = [
        // Keys supplied.
        (
            "Match Datasets:\n  - Name: RELREC\n    Wildcard: PC\n    Keys:\n      - USUBJID\n",
            ExecutionStatus::Unsupported,
        ),
        // An explicit left join.
        (
            "Match Datasets:\n  - Name: RELREC\n    Wildcard: PC\n    Join Type: left\n",
            ExecutionStatus::Unsupported,
        ),
        // Selectors are not explicit domains.
        (
            "Match Datasets:\n  - Name: RELREC\n    Wildcard: ALL\n",
            ExecutionStatus::Unsupported,
        ),
        (
            "Match Datasets:\n  - Name: RELREC\n    Wildcard: SUPP--\n",
            ExecutionStatus::Unsupported,
        ),
        // A malformed wildcard is a definition error.
        (
            "Match Datasets:\n  - Name: RELREC\n    Wildcard: pc\n",
            ExecutionStatus::Error,
        ),
    ];
    for (index, (match_yaml, status)) in cases.iter().enumerate() {
        let yaml = RELREC_CATEGORY_RULE.replace(
            "Match Datasets:\n  - Name: RELREC\n    Wildcard: PC\n",
            match_yaml,
        );
        let report = evaluate_yaml_loader(
            &yaml,
            "pp-id",
            Some("PP"),
            Some("FINDINGS"),
            &Budget::default(),
            panic_batches,
        )
        .unwrap();
        assert_eq!(report.status(), *status, "case {index}");
    }
}
