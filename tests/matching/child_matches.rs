//! Public `evaluate_rule_on_submission` acceptance tests for the
//! adopted `Child: true` `Match Datasets` shape (CORE-900001):
//! several `Child` specs apply in authored order, each populated
//! `RDOMAIN`/`IDVAR`/`IDVARVAL` reference compares against the cell
//! `IDVAR` names in the first declared `RDOMAIN` parent for the
//! same study and subject, and a value with no equal parent cell —
//! including no parent row at all — is the finding. A missing
//! referenced column or an undeclared `RDOMAIN` never fails, and
//! findings keep only the child row's own coordinates.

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

/// The pinned CORE-900001 rule, reduced to its checked shape: every
/// `IDVARVAL` must equal a value of the `IDVAR`-referenced column in
/// the `RDOMAIN`-referenced domain.
const CHILD_LINK_RULE: &str = r#"Check:
  all:
    - name: IDVAR
      operator: non_empty
    - name: IDVARVAL
      operator: non_empty
    - name: IDVARVAL
      operator: not_equal_to
      type_insensitive: true
      value: IDVAR
      value_is_reference: true
Core:
  Id: CORE-900001
  Status: Published
  Version: '1'
Description: IDVARVAL equals a value of the IDVAR-referenced variable in RDOMAIN.
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Match Datasets:
  - Name: SUPP--
    Child: true
    Keys:
      - USUBJID
  - Name: CO
    Child: true
    Keys:
      - USUBJID
  - Name: RELREC
    Child: true
    Keys:
      - USUBJID
Outcome:
  Message: IDVARVAL does not equal a value of the variable referenced by IDVAR
    where domain is equal to RDOMAIN.
  Output Variables:
    - RDOMAIN
    - IDVAR
    - IDVARVAL
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - SPECIAL PURPOSE
      - RELATIONSHIP
  Domains:
    Include:
      - CO
      - SUPP--
      - RELREC
  Use Case: NONCLIN, INDH, PROD
Sensitivity: Record
"#;

/// The SUPPLB child — the `SUPP--` spec applies by declared kind.
fn supplb() -> DatasetEntry<'static> {
    DatasetEntry::new("supplb-id")
        .with_name("SUPPLB")
        .with_domain("SUPPLB")
        .with_kind(DatasetKind::Supplemental)
        .with_parent_domain("LB")
        .with_class("SPECIAL PURPOSE")
}

/// The CO child — the `CO` spec applies by declared domain.
fn co() -> DatasetEntry<'static> {
    DatasetEntry::new("co-id")
        .with_name("CO")
        .with_domain("CO")
        .with_class("RELATIONSHIP")
}

/// The RELREC child — the `RELREC` spec applies by declared domain.
fn relrec() -> DatasetEntry<'static> {
    DatasetEntry::new("relrec-id")
        .with_name("RELREC")
        .with_domain("RELREC")
        .with_class("RELATIONSHIP")
}

/// One `RDOMAIN` parent candidate — `id` and `name` vary so tests
/// can duplicate a domain in inventory order.
fn parent_entry<'a>(
    id: &'a str,
    name: &'a str,
    domain: &'a str,
    class: &'a str,
) -> DatasetEntry<'a> {
    DatasetEntry::new(id)
        .with_name(name)
        .with_domain(domain)
        .with_class(class)
}

fn lb() -> DatasetEntry<'static> {
    parent_entry("lb-id", "LB", "LB", "FINDINGS")
}

fn ae() -> DatasetEntry<'static> {
    parent_entry("ae-id", "AE", "AE", "EVENTS")
}

/// A declared but unrelated dataset — never loaded.
fn dm() -> DatasetEntry<'static> {
    parent_entry("dm-id", "DM", "DM", "SPECIAL PURPOSE")
}

/// The child column layout — every relational column is text.
fn child_schema() -> Arc<arrow_schema::Schema> {
    schema(&[
        ("STUDYID", DataType::Utf8, true),
        ("USUBJID", DataType::Utf8, true),
        ("RDOMAIN", DataType::Utf8, true),
        ("IDVAR", DataType::Utf8, true),
        ("IDVARVAL", DataType::Utf8, true),
    ])
}

/// One child batch from `(USUBJID, RDOMAIN, IDVAR, IDVARVAL)`
/// tuples — `STUDYID` is `S1` throughout.
fn child_batch(rows: &[(Option<&str>, Option<&str>, Option<&str>, Option<&str>)]) -> RecordBatch {
    batch(
        child_schema(),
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
                "RDOMAIN",
                utf8(&rows.iter().map(|row| row.1).collect::<Vec<_>>()),
            ),
            (
                "IDVAR",
                utf8(&rows.iter().map(|row| row.2).collect::<Vec<_>>()),
            ),
            (
                "IDVARVAL",
                utf8(&rows.iter().map(|row| row.3).collect::<Vec<_>>()),
            ),
        ],
    )
}

/// The LB parent — an integer `LBSEQ` and a text `LBGRPID` share
/// the same batch.
fn lb_schema() -> Arc<arrow_schema::Schema> {
    schema(&[
        ("STUDYID", DataType::Utf8, true),
        ("USUBJID", DataType::Utf8, true),
        ("LBSEQ", DataType::Int64, true),
        ("LBGRPID", DataType::Utf8, true),
    ])
}

/// One LB batch from `(USUBJID, LBSEQ, LBGRPID)` tuples.
fn lb_batch(rows: &[(Option<&str>, Option<i64>, Option<&str>)]) -> RecordBatch {
    batch(
        lb_schema(),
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
                "LBSEQ",
                int64(&rows.iter().map(|row| row.1).collect::<Vec<_>>()),
            ),
            (
                "LBGRPID",
                utf8(&rows.iter().map(|row| row.2).collect::<Vec<_>>()),
            ),
        ],
    )
}

/// The AE parent — an integer `AESEQ`.
fn ae_schema() -> Arc<arrow_schema::Schema> {
    schema(&[
        ("STUDYID", DataType::Utf8, true),
        ("USUBJID", DataType::Utf8, true),
        ("AESEQ", DataType::Int64, true),
    ])
}

/// One AE batch from `(USUBJID, AESEQ)` tuples.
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
// The reduced verbatim three-spec child match
// ---------------------------------------------------------------------------

/// All three specs apply by authored order — `SUPP--` by kind, `CO`
/// and `RELREC` by domain. Each populated reference compares the
/// `IDVAR`-named column (integer `LBSEQ`, text `LBGRPID`, or `AESEQ`
/// on the other parent); a matching cell passes while an absent
/// value — and a reference whose subject owns no parent rows —
/// reports the child row at its own global coordinates. Undeclared
/// `RDOMAIN`s, unknown `IDVAR` columns, and blank references never
/// fail, and the unrelated declared `DM` table is never loaded.
#[test]
fn child_match() {
    let inventory = [supplb(), co(), relrec(), lb(), ae(), dm()];
    let mut tables = HashMap::new();
    tables.insert(
        "supplb-id".to_string(),
        vec![
            child_batch(&[
                // LB holds LBSEQ 1 and 2 — `320` matches nothing.
                (Some("01"), Some("LB"), Some("LBSEQ"), Some("320")),
                // A matching integer cell passes.
                (Some("01"), Some("LB"), Some("LBSEQ"), Some("1")),
                // An undeclared `RDOMAIN` never compares.
                (Some("01"), Some("ZZ"), Some("ANYCOL"), Some("x")),
                // A blank reference never compares.
                (Some("01"), Some("LB"), None, None),
                // A subject with no parent rows is a dangling value.
                (Some("99"), Some("LB"), Some("LBSEQ"), Some("1")),
            ]),
            // A zero-row batch keeps ordinals intact downstream.
            child_batch(&[]),
            // The text `LBGRPID` column matches `B`.
            child_batch(&[(Some("01"), Some("LB"), Some("LBGRPID"), Some("B"))]),
        ],
    );
    tables.insert(
        "co-id".to_string(),
        vec![child_batch(&[
            // `LBGRPID` holds `A`/`B` — `20` matches nothing.
            (Some("01"), Some("LB"), Some("LBGRPID"), Some("20")),
            // `AE` declares and loads for the second reference.
            (Some("01"), Some("AE"), Some("AESEQ"), Some("1")),
        ])],
    );
    tables.insert(
        "relrec-id".to_string(),
        vec![child_batch(&[
            (Some("01"), Some("LB"), Some("LBSEQ"), Some("320")),
            (Some("01"), Some("AE"), Some("AESEQ"), Some("2")),
            // `IDVAR` resolves case-insensitively.
            (Some("01"), Some("LB"), Some("lbseq"), Some("1")),
            // An unknown referenced column never compares.
            (Some("01"), Some("LB"), Some("LBMISSING"), Some("5")),
        ])],
    );
    tables.insert(
        "lb-id".to_string(),
        vec![lb_batch(&[
            (Some("01"), Some(1), Some("A")),
            (Some("01"), Some(2), Some("B")),
        ])],
    );
    tables.insert(
        "ae-id".to_string(),
        vec![ae_batch(&[(Some("01"), Some(1))])],
    );
    tables.insert(
        "dm-id".to_string(),
        table(
            schema(&[("STUDYID", DataType::Utf8, true)]),
            vec![("STUDYID", utf8(&[Some("S1")]))],
        ),
    );

    let calls = RefCell::new(Vec::new());
    let submission =
        evaluate_rule_on_submission(CHILD_LINK_RULE, &inventory, &Budget::default(), |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, String>(tables.get(id).cloned())
        })
        .unwrap();
    // Only the in-scope children and the referenced parents load —
    // the declared `DM` table is never touched. `CO` references
    // `AE`, so `ae-id` loads before `RELREC`'s own evaluation.
    assert_eq!(
        calls.borrow().as_slice(),
        &["supplb-id", "lb-id", "co-id", "ae-id", "relrec-id"]
    );
    let report_for = |id: &str| {
        submission
            .reports()
            .iter()
            .find(|report| report.dataset_id() == id)
            .expect("a report for the dataset")
    };

    let supplb_report = report_for("supplb-id");
    assert_eq!(supplb_report.status(), ExecutionStatus::Succeeded);
    assert_eq!(supplb_report.outcome(), Some(CheckOutcome::Fail));
    let findings = supplb_report.record_findings();
    let rows: Vec<usize> = findings
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    // The absent `320` and the subject-less row — the matching, the
    // undeclared-domain, the blank, and the `LBGRPID` rows pass.
    assert_eq!(rows, vec![0, 4]);
    assert!(
        findings
            .iter()
            .all(|finding| finding.matched_origin().is_none())
    );
    assert_eq!(
        value(&findings[0], "RDOMAIN"),
        &OutputValue::Text("LB".to_string())
    );
    assert_eq!(
        value(&findings[0], "IDVAR"),
        &OutputValue::Text("LBSEQ".to_string())
    );
    assert_eq!(
        value(&findings[0], "IDVARVAL"),
        &OutputValue::Text("320".to_string())
    );

    let co_report = report_for("co-id");
    assert_eq!(co_report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(co_report.record_findings().len(), 1);

    let relrec_report = report_for("relrec-id");
    assert_eq!(relrec_report.outcome(), Some(CheckOutcome::Fail));
    let rows: Vec<usize> = relrec_report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    // `AESEQ` `2` matches nothing; the case-insensitive `lbseq`
    // resolves and the unknown `LBMISSING` never compares.
    assert_eq!(rows, vec![0, 1]);

    let yaml = CHILD_LINK_RULE.replace("Sensitivity: Record", "Sensitivity: Dataset");
    let report = eval(
        &yaml,
        supplb(),
        &inventory,
        &tables,
        &RefCell::new(Vec::new()),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().unwrap();
    let rows: Vec<usize> = finding
        .failing_rows()
        .iter()
        .map(|origin| origin.global_row)
        .collect();
    assert_eq!(rows, [0, 4]);
    assert!(finding.matched_rows().is_empty());
}

/// A spec list none of which applies skips before any load —
/// `SUPP--` decides `false` against a declared non-supplemental
/// kind. Undecidable applicability — a `SUPP--` spec over a dataset
/// whose kind was never declared — reports `missing_attribute`
/// instead of guessing.
#[test]
fn no_applicable_spec_skips_without_loading() {
    // Only the `SUPP--` spec remains.
    let supp_only = CHILD_LINK_RULE.replace(
        "  - Name: CO\n    Child: true\n    Keys:\n      - USUBJID\n  - Name: RELREC\n    Child: true\n    Keys:\n      - USUBJID\n",
        "",
    );
    let tables = HashMap::new();

    // A declared `Regular` kind decides `SUPP--` inapplicable.
    let regular_co = DatasetEntry::new("co-id")
        .with_name("CO")
        .with_domain("CO")
        .with_kind(DatasetKind::Regular)
        .with_class("RELATIONSHIP");
    let calls = RefCell::new(Vec::new());
    let report = eval(&supp_only, regular_co, &[regular_co], &tables, &calls);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(
        report.diagnostic().expect("a skip diagnostic").code,
        "no_matching_child_spec"
    );
    assert!(calls.borrow().is_empty());

    // No declared kind leaves `SUPP--` undecidable — the scope
    // still passes on the literal `CO` domain, so the incomplete is
    // the match's, not the scope's.
    let kindless_co = DatasetEntry::new("co-id")
        .with_name("CO")
        .with_domain("CO")
        .with_class("RELATIONSHIP");
    let calls = RefCell::new(Vec::new());
    let report = eval(&supp_only, kindless_co, &[kindless_co], &tables, &calls);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().expect("an incomplete diagnostic").code,
        "missing_attribute"
    );
    assert!(calls.borrow().is_empty());
}

// ---------------------------------------------------------------------------
// Parent selection and availability
// ---------------------------------------------------------------------------

/// The first declared inventory entry whose domain matches binds —
/// the later duplicate is never loaded, so a value present only in
/// the second table still reports a mismatch.
#[test]
fn first_declared_parent_wins() {
    let first = parent_entry("lb-first-id", "LB", "LB", "FINDINGS");
    let second = parent_entry("lb-second-id", "LB", "LB", "FINDINGS");
    let inventory = [supplb(), first, second];
    let mut tables = HashMap::new();
    tables.insert(
        "supplb-id".to_string(),
        vec![child_batch(&[
            // Present in the first table only — passes.
            (Some("01"), Some("LB"), Some("LBSEQ"), Some("7")),
            // Present in the second table only — still mismatches.
            (Some("01"), Some("LB"), Some("LBSEQ"), Some("9")),
        ])],
    );
    tables.insert(
        "lb-first-id".to_string(),
        vec![lb_batch(&[(Some("01"), Some(7), Some("A"))])],
    );
    tables.insert(
        "lb-second-id".to_string(),
        vec![lb_batch(&[(Some("01"), Some(9), Some("B"))])],
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(CHILD_LINK_RULE, supplb(), &inventory, &tables, &calls);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let rows: Vec<usize> = report
        .record_findings()
        .iter()
        .map(|finding| finding.origin().global_row)
        .collect();
    assert_eq!(rows, vec![1]);
    assert_eq!(calls.borrow().as_slice(), &["supplb-id", "lb-first-id"]);
}

/// A declared parent domain the loader cannot serve is a missing
/// input — an `Incomplete` report, never a silent pass.
#[test]
fn unavailable_parent_is_incomplete() {
    let inventory = [supplb(), lb()];
    let mut tables = HashMap::new();
    tables.insert(
        "supplb-id".to_string(),
        vec![child_batch(&[(
            Some("01"),
            Some("LB"),
            Some("LBSEQ"),
            Some("1"),
        )])],
    );
    // No `lb-id` table.
    let calls = RefCell::new(Vec::new());
    let report = eval(CHILD_LINK_RULE, supplb(), &inventory, &tables, &calls);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().expect("an incomplete diagnostic").code,
        "missing_input"
    );
}

// ---------------------------------------------------------------------------
// Unadopted shapes
// ---------------------------------------------------------------------------

/// A mixture of `Child` and ordinary match specs, a duplicated child
/// name, an explicit `Join Type`, or unimplemented `Child` keys stay
/// `unsupported` before any table load.
#[test]
fn child_shape_guards() {
    let spec = "Match Datasets:\n  - Name: SUPP--\n    Child: true\n    Keys:\n      - USUBJID\n  - Name: CO\n    Child: true\n    Keys:\n      - USUBJID\n  - Name: RELREC\n    Child: true\n    Keys:\n      - USUBJID\n";
    let cases = [
        ("", "Check.all[2].value_is_reference"),
        (
            "Match Datasets:\n  - Name: LB\n    Keys:\n      - USUBJID\n",
            "Check.all[2].value_is_reference",
        ),
        // A child spec mixed with an ordinary match.
        (
            "Match Datasets:\n  - Name: SUPP--\n    Child: true\n    Keys:\n      - USUBJID\n  - Name: LB\n    Keys:\n      - USUBJID\n",
            "Match Datasets",
        ),
        // A duplicated child name.
        (
            "Match Datasets:\n  - Name: SUPP--\n    Child: true\n    Keys:\n      - USUBJID\n  - Name: SUPP--\n    Child: true\n    Keys:\n      - USUBJID\n",
            "Match Datasets[1].Name",
        ),
        // An explicit join type.
        (
            "Match Datasets:\n  - Name: SUPP--\n    Child: true\n    Keys:\n      - USUBJID\n    Join Type: inner\n",
            "Match Datasets[0].Join Type",
        ),
        // Child keys beyond `USUBJID`.
        (
            "Match Datasets:\n  - Name: SUPP--\n    Child: true\n    Keys:\n      - STUDYID\n      - USUBJID\n",
            "Match Datasets[0].Keys",
        ),
        // `Child` on an inadmissible name.
        (
            "Match Datasets:\n  - Name: LB\n    Child: true\n    Keys:\n      - USUBJID\n",
            "Match Datasets.Name",
        ),
    ];
    for (index, (match_yaml, expected_path)) in cases.iter().enumerate() {
        let yaml = CHILD_LINK_RULE.replace(spec, match_yaml);
        let report = evaluate_yaml_loader(
            &yaml,
            "co-id",
            Some("CO"),
            Some("RELATIONSHIP"),
            &Budget::default(),
            panic_batches,
        )
        .unwrap();
        assert_eq!(
            report.status(),
            ExecutionStatus::Unsupported,
            "case {index}"
        );
        let diagnostic = report.diagnostic().unwrap();
        assert_eq!(diagnostic.code, "unsupported_definition", "case {index}");
        assert_eq!(
            diagnostic.path.as_deref(),
            Some(*expected_path),
            "case {index}"
        );
    }
}

/// A raw source field already carrying the synthetic
/// `__child_idvar_mismatch` name collides with the projected
/// Boolean — the evaluation errors rather than shadowing it.
#[test]
fn raw_synthetic_field_collision_errors() {
    let colliding_schema = schema(&[
        ("STUDYID", DataType::Utf8, true),
        ("USUBJID", DataType::Utf8, true),
        ("RDOMAIN", DataType::Utf8, true),
        ("IDVAR", DataType::Utf8, true),
        ("IDVARVAL", DataType::Utf8, true),
        ("__child_idvar_mismatch", DataType::Utf8, true),
    ]);
    let inventory = [supplb()];
    let mut tables = HashMap::new();
    tables.insert(
        "supplb-id".to_string(),
        vec![batch(
            colliding_schema,
            vec![
                ("STUDYID", utf8(&[Some("S1")])),
                ("USUBJID", utf8(&[Some("01")])),
                ("RDOMAIN", utf8(&[Some("LB")])),
                ("IDVAR", utf8(&[Some("LBSEQ")])),
                ("IDVARVAL", utf8(&[Some("1")])),
                ("__child_idvar_mismatch", utf8(&[Some("x")])),
            ],
        )],
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(CHILD_LINK_RULE, supplb(), &inventory, &tables, &calls);
    assert_eq!(report.status(), ExecutionStatus::Error);
}

/// An explicitly pledged parent schema must match the loaded
/// parent's ordered field list — a mismatch is `metadata_mismatch`,
/// not a silent bind.
#[test]
fn pledged_parent_schema_mismatch_errors() {
    let pledged_schema = lb_schema();
    let pledged = parent_entry("lb-id", "LB", "LB", "FINDINGS").with_schema(&pledged_schema);
    let inventory = [supplb(), pledged];
    let mut tables = HashMap::new();
    tables.insert(
        "supplb-id".to_string(),
        vec![child_batch(&[(
            Some("01"),
            Some("LB"),
            Some("LBSEQ"),
            Some("1"),
        )])],
    );
    // The loaded parent drops the pledged `LBGRPID` column.
    tables.insert(
        "lb-id".to_string(),
        vec![ae_batch(&[(Some("01"), Some(1))])],
    );
    let calls = RefCell::new(Vec::new());
    let report = eval(CHILD_LINK_RULE, supplb(), &inventory, &tables, &calls);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().expect("an error diagnostic").code,
        "metadata_mismatch"
    );
}
