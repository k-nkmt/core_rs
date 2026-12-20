//! Public `evaluate_rule_on_submission` acceptance tests for the
//! adopted `SUPP<domain>` `Match Datasets` pivot (CORE-900001/
//! FB0101): `RDOMAIN`-matching qualifier rows link on study, subject,
//! and an optional dynamic `IDVAR`/`IDVARVAL` pair; consumed `QNAM`s
//! project as virtual nullable columns over the parent's own
//! coordinates, and a `not_exists`-guarded absence reports
//! `Not in dataset`.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, DatasetEntry, DatasetKind, ExecutionStatus, OutputValue,
    evaluate_rule_on_submission,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

/// The pinned CORE-900001 rule, reduced to its checked shape.
const SUPP_QNAM_LINK_RULE: &str = r#"Check:
  all:
    - name: AETERM
      operator: non_empty
    - any:
      - name: AETRTEM
        operator: not_exists
      - name: AETRTEM
        operator: empty
Core:
  Id: CORE-900001
  Status: Published
  Version: '1'
Description: Raise an error when treatment-emergent flag is not present in SUPPAE.
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Match Datasets:
  - Keys:
      - USUBJID
    Name: SUPPAE
Outcome:
  Message: Missing treatment-emergent flag (AETRTEM) for the Adverse Event.
  Output Variables:
    - AETERM
    - AESTDTC
    - AETRTEM
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - EVENTS
  Domains:
    Include:
      - AE
Sensitivity: Record
"#;

/// The AE target in scope.
fn ae_target() -> DatasetEntry<'static> {
    DatasetEntry::new("ae-id")
        .with_domain("AE")
        .with_class("EVENTS")
}

/// The declared SUPPAE supplemental of `AE`.
fn suppae_entry() -> DatasetEntry<'static> {
    DatasetEntry::new("suppae-id")
        .with_name("SUPPAE")
        .with_kind(DatasetKind::Supplemental)
        .with_parent_domain("AE")
}

/// The SUPP qualifier column layout.
fn supp_schema() -> Arc<arrow_schema::Schema> {
    schema(&[
        ("STUDYID", DataType::Utf8, true),
        ("USUBJID", DataType::Utf8, true),
        ("RDOMAIN", DataType::Utf8, true),
        ("QNAM", DataType::Utf8, true),
        ("QVAL", DataType::Utf8, true),
        ("IDVAR", DataType::Utf8, true),
        ("IDVARVAL", DataType::Utf8, true),
    ])
}

/// One SUPPAE batch from row tuples
/// `(STUDYID, USUBJID, RDOMAIN, QNAM, QVAL, IDVAR, IDVARVAL)`.
fn supp_batch(
    rows: &[(
        Option<&str>,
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
                    5 => row.5,
                    _ => row.6,
                })
                .collect::<Vec<_>>(),
        )
    };
    batch(
        supp_schema(),
        vec![
            ("STUDYID", column(0)),
            ("USUBJID", column(1)),
            ("RDOMAIN", column(2)),
            ("QNAM", column(3)),
            ("QVAL", column(4)),
            ("IDVAR", column(5)),
            ("IDVARVAL", column(6)),
        ],
    )
}

fn supp_table(
    rows: &[(
        Option<&str>,
        Option<&str>,
        Option<&str>,
        Option<&str>,
        Option<&str>,
        Option<&str>,
        Option<&str>,
    )],
) -> Vec<RecordBatch> {
    vec![supp_batch(rows)]
}

/// The AE schema shared by every parent batch.
fn ae_schema() -> Arc<arrow_schema::Schema> {
    schema(&[
        ("STUDYID", DataType::Utf8, true),
        ("USUBJID", DataType::Utf8, true),
        ("DOMAIN", DataType::Utf8, true),
        ("AETERM", DataType::Utf8, true),
        ("AESEQ", DataType::Int64, true),
        ("AESTDTC", DataType::Utf8, true),
    ])
}

/// One AE batch from `(USUBJID, DOMAIN, AETERM, AESEQ)` tuples —
/// `STUDYID` is `S1` throughout, `AESTDTC` a fixed date.
fn ae_batch(rows: &[(Option<&str>, Option<&str>, Option<&str>, Option<i64>)]) -> RecordBatch {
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
                "DOMAIN",
                utf8(&rows.iter().map(|row| row.1).collect::<Vec<_>>()),
            ),
            (
                "AETERM",
                utf8(&rows.iter().map(|row| row.2).collect::<Vec<_>>()),
            ),
            (
                "AESEQ",
                int64(&rows.iter().map(|row| row.3).collect::<Vec<_>>()),
            ),
            (
                "AESTDTC",
                utf8(&rows.iter().map(|_| Some("2020-01-01")).collect::<Vec<_>>()),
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
// The reduced verbatim pivot
// ---------------------------------------------------------------------------

/// SUPPAE `AETRTEM` rows link subject `01` through `IDVARVAL "01.0"`
/// against the `Int64` `AESEQ = 1`, subject `02` subject-level on
/// blank `IDVAR`/`IDVARVAL`, and subject `03` to a null `QVAL`.
/// `LB`/`99`/`SPONSORVAR` rows never link. Subjects `01`/`02` link a
/// populated flag and pass; `03`/`04`/`06` read a null flag — an
/// absent or empty flag is the violation — and `05`'s missing
/// `AETERM` is no violation. Findings carry only the parent origins.
#[test]
fn supp_pivot() {
    let inventory = [ae_target(), suppae_entry()];
    let mut tables = HashMap::new();
    tables.insert(
        "ae-id".to_string(),
        vec![
            ae_batch(&[
                (Some("01"), Some("AE"), Some("HEADACHE"), Some(1)),
                (Some("02"), Some("AE"), Some("NAUSEA"), Some(2)),
                (Some("03"), Some("AE"), Some("FATIGUE"), Some(3)),
            ]),
            // A zero-row batch keeps ordinals intact downstream.
            ae_batch(&[]),
            ae_batch(&[
                (Some("04"), Some("AE"), Some("RASH"), Some(4)),
                (Some("05"), Some("AE"), None, Some(5)),
                (Some("06"), Some("LB"), Some("DIZZY"), Some(6)),
            ]),
        ],
    );
    tables.insert(
        "suppae-id".to_string(),
        supp_table(&[
            (
                Some("S1"),
                Some("01"),
                Some("AE"),
                Some("AETRTEM"),
                Some("Y"),
                Some("AESEQ"),
                Some("01.0"),
            ),
            (
                Some("S1"),
                Some("02"),
                Some("AE"),
                Some("AETRTEM"),
                Some("Y"),
                None,
                None,
            ),
            (
                Some("S1"),
                Some("03"),
                Some("AE"),
                Some("AETRTEM"),
                None,
                None,
                None,
            ),
            (
                Some("S1"),
                Some("99"),
                Some("AE"),
                Some("AETRTEM"),
                Some("Y"),
                None,
                None,
            ),
            (
                Some("S1"),
                Some("01"),
                Some("LB"),
                Some("LBCAT"),
                Some("HEM"),
                None,
                None,
            ),
            (
                Some("S1"),
                Some("01"),
                Some("AE"),
                Some("SPONSORVAR"),
                Some("V"),
                None,
                None,
            ),
        ]),
    );
    for yaml in [
        SUPP_QNAM_LINK_RULE.to_string(),
        SUPP_QNAM_LINK_RULE.replace(
            "    Name: SUPPAE",
            "    Join Type: INNER
    Name: SUPPAE",
        ),
    ] {
        let calls = RefCell::new(Vec::new());
        let report = eval(&yaml, ae_target(), &inventory, &tables, &calls);
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
        assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
        assert_eq!(report.matched_dataset_id(), Some("suppae-id"));
        let findings = report.record_findings();
        let origins: Vec<usize> = findings
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect();
        assert_eq!(origins, vec![2, 3, 5]);
        assert!(findings.iter().all(|f| f.matched_origin().is_none()));
        // Subject `03` linked a null `QVAL`; `04` and `06` never linked —
        // all read a typed null flag.
        assert_eq!(
            value(&findings[0], "AETERM"),
            &OutputValue::Text("FATIGUE".to_string())
        );
        assert_eq!(value(&findings[0], "AETRTEM"), &OutputValue::Null);
        assert_eq!(value(&findings[1], "AETRTEM"), &OutputValue::Null);
        assert_eq!(value(&findings[2], "AETRTEM"), &OutputValue::Null);
    }
}

#[test]
fn enumerated_columns_see_linked_supp_qualifiers() {
    let inventory = [ae_target(), suppae_entry()];
    let yaml = SUPP_QNAM_LINK_RULE
        .replace(
            SUPP_QNAM_LINK_RULE.split_once("Core:").unwrap().0,
            "Check:\n  all:\n    - name: --TERM\n      operator: not_in_enumerated_columns\n      value: RASH\n      value_is_literal: true\n",
        )
        .replace("    - AETRTEM\n", "");
    let tables = HashMap::from([
        (
            "ae-id".to_string(),
            vec![ae_batch(&[
                (Some("01"), Some("AE"), Some("OTHER"), Some(1)),
                (Some("02"), Some("AE"), Some("OTHER"), Some(2)),
                (Some("03"), Some("AE"), Some("RASH"), Some(3)),
            ])],
        ),
        (
            "suppae-id".to_string(),
            supp_table(&[
                (
                    Some("S1"),
                    Some("01"),
                    Some("AE"),
                    Some("AETERM1"),
                    Some("RASH"),
                    None,
                    None,
                ),
                (
                    Some("S1"),
                    Some("02"),
                    Some("AE"),
                    Some("AETERMX"),
                    Some("RASH"),
                    None,
                    None,
                ),
                (
                    Some("S1"),
                    Some("03"),
                    Some("AE"),
                    Some("AETERM1"),
                    Some("OTHER"),
                    None,
                    None,
                ),
            ]),
        ),
    ]);
    let report = eval(
        &yaml,
        ae_target(),
        &inventory,
        &tables,
        &RefCell::new(Vec::new()),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(report.matched_dataset_id(), Some("suppae-id"));
    let [finding] = report.record_findings() else {
        panic!("expected one failing parent row");
    };
    assert_eq!(finding.origin().global_row, 1);
    assert_eq!(
        value(finding, "AETERM"),
        &OutputValue::Text("OTHER".to_string())
    );
}

// ---------------------------------------------------------------------------
// Absent vs linked-empty qualifier names
// ---------------------------------------------------------------------------

/// An empty SUPPAE schema declares no `AETRTEM` at all: the
/// qualifier is absent — the `not_exists`/`empty` conditions hold —
/// and the finding reports the pinned `Not in dataset` sentinel.
#[test]
fn empty_supp_table_reports_not_in_dataset() {
    let inventory = [ae_target(), suppae_entry()];
    let mut tables = HashMap::new();
    tables.insert(
        "ae-id".to_string(),
        vec![ae_batch(&[(Some("01"), Some("AE"), Some("RASH"), Some(1))])],
    );
    tables.insert("suppae-id".to_string(), vec![supp_batch(&[])]);
    let calls = RefCell::new(Vec::new());
    let report = eval(
        SUPP_QNAM_LINK_RULE,
        ae_target(),
        &inventory,
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        value(&report.record_findings()[0], "AETRTEM"),
        &OutputValue::Text("Not in dataset".to_string())
    );
}

/// A populated SUPPAE whose `QNAM`s never include `AETRTEM` reports
/// the same sentinel — presence is about the qualifier name, not the
/// table.
#[test]
fn unrelated_qnam_reports_not_in_dataset() {
    let inventory = [ae_target(), suppae_entry()];
    let mut tables = HashMap::new();
    tables.insert(
        "ae-id".to_string(),
        vec![ae_batch(&[(Some("01"), Some("AE"), Some("RASH"), Some(1))])],
    );
    tables.insert(
        "suppae-id".to_string(),
        supp_table(&[(
            Some("S1"),
            Some("01"),
            Some("AE"),
            Some("SPONSORVAR"),
            Some("V"),
            None,
            None,
        )]),
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(
        SUPP_QNAM_LINK_RULE,
        ae_target(),
        &inventory,
        &tables,
        &calls,
    );
    assert_eq!(
        value(&report.record_findings()[0], "AETRTEM"),
        &OutputValue::Text("Not in dataset".to_string())
    );
}

/// `QNAM = AETRTEM` declared but linking no parent row projects a
/// real column of nulls — the output is a typed `Null`, not the
/// sentinel, and populated rows pass on `empty`.
#[test]
fn declared_qnam_without_link_is_null() {
    let inventory = [ae_target(), suppae_entry()];
    let mut tables = HashMap::new();
    tables.insert(
        "ae-id".to_string(),
        vec![ae_batch(&[
            (Some("01"), Some("AE"), Some("RASH"), Some(1)),
            (Some("02"), Some("AE"), None, Some(2)),
        ])],
    );
    tables.insert(
        "suppae-id".to_string(),
        supp_table(&[(
            Some("S1"),
            Some("99"),
            Some("AE"),
            Some("AETRTEM"),
            Some("Y"),
            None,
            None,
        )]),
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(
        SUPP_QNAM_LINK_RULE,
        ae_target(),
        &inventory,
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    // The populated row's flag is a typed null, not the sentinel.
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].origin().global_row, 0);
    assert_eq!(value(&findings[0], "AETRTEM"), &OutputValue::Null);
}

// ---------------------------------------------------------------------------
// Link edge cases
// ---------------------------------------------------------------------------

/// A qualifier row carrying `IDVAR` but a blank `IDVARVAL` never
/// links — subject `01` reads a null flag (a linked `"Y"` would
/// read `"Y"`), which is the violation.
#[test]
fn one_sided_idvar_never_links() {
    let inventory = [ae_target(), suppae_entry()];
    let mut tables = HashMap::new();
    tables.insert(
        "ae-id".to_string(),
        vec![ae_batch(&[(Some("01"), Some("AE"), Some("RASH"), Some(1))])],
    );
    tables.insert(
        "suppae-id".to_string(),
        supp_table(&[(
            Some("S1"),
            Some("01"),
            Some("AE"),
            Some("AETRTEM"),
            Some("Y"),
            Some("AESEQ"),
            None,
        )]),
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(
        SUPP_QNAM_LINK_RULE,
        ae_target(),
        &inventory,
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        value(&report.record_findings()[0], "AETRTEM"),
        &OutputValue::Null
    );
}

/// Two qualifier rows linking the same parent row with different
/// `QVAL`s have no agreed representative — `ambiguous_supp_value`.
#[test]
fn conflicting_qvals_are_ambiguous() {
    let inventory = [ae_target(), suppae_entry()];
    let mut tables = HashMap::new();
    tables.insert(
        "ae-id".to_string(),
        vec![ae_batch(&[(Some("01"), Some("AE"), Some("RASH"), Some(1))])],
    );
    tables.insert(
        "suppae-id".to_string(),
        supp_table(&[
            (
                Some("S1"),
                Some("01"),
                Some("AE"),
                Some("AETRTEM"),
                Some("Y"),
                None,
                None,
            ),
            (
                Some("S1"),
                Some("01"),
                Some("AE"),
                Some("AETRTEM"),
                Some("N"),
                None,
                None,
            ),
        ]),
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(
        SUPP_QNAM_LINK_RULE,
        ae_target(),
        &inventory,
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().expect("a diagnostic").code,
        "ambiguous_supp_value"
    );
    // Identical duplicates still choose one representative.
    let mut tables = HashMap::new();
    tables.insert(
        "ae-id".to_string(),
        vec![ae_batch(&[(Some("01"), Some("AE"), Some("RASH"), Some(1))])],
    );
    tables.insert(
        "suppae-id".to_string(),
        supp_table(&[
            (
                Some("S1"),
                Some("01"),
                Some("AE"),
                Some("AETRTEM"),
                Some("Y"),
                None,
                None,
            ),
            (
                Some("S1"),
                Some("01"),
                Some("AE"),
                Some("AETRTEM"),
                Some("Y"),
                None,
                None,
            ),
        ]),
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(
        SUPP_QNAM_LINK_RULE,
        ae_target(),
        &inventory,
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
}

/// A `QNAM` colliding with a real parent column errors before the
/// scan instead of silently preferring either source.
#[test]
fn qnam_colliding_with_parent_column_errors() {
    let inventory = [ae_target(), suppae_entry()];
    // AE carries a real `AETRTEM` column — the qualifier name
    // collides.
    let schema = schema(&[
        ("STUDYID", DataType::Utf8, true),
        ("USUBJID", DataType::Utf8, true),
        ("AETERM", DataType::Utf8, true),
        ("AESTDTC", DataType::Utf8, true),
        ("AETRTEM", DataType::Utf8, true),
    ]);
    let mut tables = HashMap::new();
    tables.insert(
        "ae-id".to_string(),
        table(
            schema,
            vec![
                ("STUDYID", utf8(&[Some("S1")])),
                ("USUBJID", utf8(&[Some("01")])),
                ("AETERM", utf8(&[Some("RASH")])),
                ("AESTDTC", utf8(&[Some("2020-01-01")])),
                ("AETRTEM", utf8(&[None])),
            ],
        ),
    );
    tables.insert(
        "suppae-id".to_string(),
        supp_table(&[(
            Some("S1"),
            Some("01"),
            Some("AE"),
            Some("AETRTEM"),
            Some("Y"),
            None,
            None,
        )]),
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(
        SUPP_QNAM_LINK_RULE,
        ae_target(),
        &inventory,
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(
        report
            .diagnostic()
            .expect("a diagnostic")
            .message
            .contains("AETRTEM")
    );
}

/// An injected `""` `QVAL` is populated, not a null: the projected
/// flag reads `Text("")`, `empty` holds — the violation — and the
/// output is the empty text, not `Null`.
#[test]
fn empty_qval_projects_empty_text() {
    let inventory = [ae_target(), suppae_entry()];
    let mut tables = HashMap::new();
    tables.insert(
        "ae-id".to_string(),
        vec![ae_batch(&[(Some("01"), Some("AE"), Some("RASH"), Some(1))])],
    );
    tables.insert(
        "suppae-id".to_string(),
        supp_table(&[(
            Some("S1"),
            Some("01"),
            Some("AE"),
            Some("AETRTEM"),
            Some(""),
            None,
            None,
        )]),
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(
        SUPP_QNAM_LINK_RULE,
        ae_target(),
        &inventory,
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        value(&report.record_findings()[0], "AETRTEM"),
        &OutputValue::Text("".to_string())
    );
}

/// `IDVARVAL` link equality parses decimals exactly: `"9007199254740993"`
/// is not the `Int64` `9007199254740992` an `f64` comparison would
/// collapse both to `2^53`. Subject `01` never links — the null flag
/// is the violation — while `02` links its exact value and passes.
#[test]
fn linking_comparison_keeps_large_integers_distinct() {
    let inventory = [ae_target(), suppae_entry()];
    let mut tables = HashMap::new();
    tables.insert(
        "ae-id".to_string(),
        vec![ae_batch(&[
            (Some("01"), Some("AE"), Some("RASH"), Some(9007199254740992)),
            (
                Some("02"),
                Some("AE"),
                Some("FATIGUE"),
                Some(9007199254740993),
            ),
        ])],
    );
    tables.insert(
        "suppae-id".to_string(),
        supp_table(&[
            (
                Some("S1"),
                Some("01"),
                Some("AE"),
                Some("AETRTEM"),
                Some("Y"),
                Some("AESEQ"),
                Some("9007199254740993"),
            ),
            (
                Some("S1"),
                Some("02"),
                Some("AE"),
                Some("AETRTEM"),
                Some("Y"),
                Some("AESEQ"),
                Some("9007199254740993"),
            ),
        ]),
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(
        SUPP_QNAM_LINK_RULE,
        ae_target(),
        &inventory,
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].origin().global_row, 0);
    assert_eq!(value(&findings[0], "AETRTEM"), &OutputValue::Null);
}

// ---------------------------------------------------------------------------
// Identity preflights
// ---------------------------------------------------------------------------

/// `SUPPAE` absent from the inventory, or declared with a
/// non-supplemental kind or a different parent domain, resolves
/// `unresolved_reference` before any load; a listed-but-unloaded
/// table is `missing_input`.
#[test]
fn supp_identity_preflights() {
    // Absent from the inventory.
    let mut tables = HashMap::new();
    tables.insert(
        "ae-id".to_string(),
        vec![ae_batch(&[(Some("01"), Some("AE"), Some("RASH"), Some(1))])],
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(
        SUPP_QNAM_LINK_RULE,
        ae_target(),
        &[ae_target()],
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(report.matched_dataset_id(), None);
    let [finding] = report.record_findings() else {
        panic!("expected one failing parent row");
    };
    assert_eq!(finding.origin().global_row, 0);
    assert_eq!(
        value(finding, "AETRTEM"),
        &OutputValue::Text("Not in dataset".to_string())
    );

    // Declared `Regular` — the match name resolves but the kind
    // does not.
    let regular = DatasetEntry::new("suppae-id")
        .with_name("SUPPAE")
        .with_kind(DatasetKind::Regular);
    let inventory = [ae_target(), regular];
    let calls = RefCell::new(Vec::new());
    let report = eval(
        SUPP_QNAM_LINK_RULE,
        ae_target(),
        &inventory,
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().expect("a diagnostic").code,
        "unresolved_reference"
    );

    // The wrong parent domain.
    let wrong_parent = DatasetEntry::new("suppae-id")
        .with_name("SUPPAE")
        .with_kind(DatasetKind::Supplemental)
        .with_parent_domain("LB");
    let inventory = [ae_target(), wrong_parent];
    let calls = RefCell::new(Vec::new());
    let report = eval(
        SUPP_QNAM_LINK_RULE,
        ae_target(),
        &inventory,
        &tables,
        &calls,
    );
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().expect("a diagnostic").code,
        "unresolved_reference"
    );

    // Listed but not provided.
    let inventory = [ae_target(), suppae_entry()];
    let calls = RefCell::new(Vec::new());
    let report = eval(
        SUPP_QNAM_LINK_RULE,
        ae_target(),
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

/// A SUPP name admits only `Keys: [USUBJID]` with the default/inner join —
/// other key lists, a left join, and relationship/wildcard
/// forms stay `unsupported`.
#[test]
fn noncanonical_supp_shape_is_unsupported() {
    let cases = [
        SUPP_QNAM_LINK_RULE.replace("      - USUBJID", "      - AESEQ"),
        SUPP_QNAM_LINK_RULE.replace("    Name: SUPPAE", "    Join Type: LEFT\n    Name: SUPPAE"),
        SUPP_QNAM_LINK_RULE.replace("      - USUBJID", "      - USUBJID\n      - AESEQ"),
        SUPP_QNAM_LINK_RULE.replace("  - Keys:", "  - Child: true\n    Keys:"),
    ];
    for (index, yaml) in cases.iter().enumerate() {
        // The single-dataset lazy path never loads a flagged rule.
        let report = evaluate_yaml_loader(
            yaml,
            "ae-id",
            Some("AE"),
            Some("EVENTS"),
            &Budget::default(),
            panic_batches,
        )
        .unwrap();
        assert_eq!(
            report.status(),
            ExecutionStatus::Unsupported,
            "case {index}"
        );
    }
}
