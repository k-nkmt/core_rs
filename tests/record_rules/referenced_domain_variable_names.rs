//! Public `evaluate_rule_on_submission` acceptance tests for the
//! `referenced_domain_variable_names` `Child`-match pairing
//! (CORE-900001/000916/000953): the row's `RDOMAIN` cell names the
//! submitted domain whose declared variable names — uppercased,
//! deduplicated, minus the internal columns — form that row's
//! `is_not_contained_by` membership list. The read touches schemas
//! only: referenced tables never load, a matching entry without a
//! schema is skipped for a later usable one, and a domain no
//! schema-backed entry declares resolves an empty list.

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

const SUPP_IDVAR_REFERENCE_CHECK_RULE: &str =
    include_str!("../fixtures/composed/supp_idvar_reference_check.yaml");
const RELREC_IDVAR_REFERENCE_CHECK_RULE: &str =
    include_str!("../fixtures/composed/relrec_idvar_reference_check.yaml");
const CO_IDVAR_REFERENCE_CHECK_RULE: &str =
    include_str!("../fixtures/composed/co_idvar_reference_check.yaml");

/// The SUPP-- child — applies by declared Supplemental kind.
fn supplb() -> DatasetEntry<'static> {
    DatasetEntry::new("supplb-id")
        .with_name("SUPPLB")
        .with_domain("SUPPLB")
        .with_kind(DatasetKind::Supplemental)
        .with_parent_domain("LB")
        .with_class("RELATIONSHIP")
}

fn relrec() -> DatasetEntry<'static> {
    DatasetEntry::new("relrec-id")
        .with_name("RELREC")
        .with_domain("RELREC")
        .with_class("RELATIONSHIP")
}

fn co() -> DatasetEntry<'static> {
    DatasetEntry::new("co-id")
        .with_name("CO")
        .with_domain("CO")
        .with_class("SPECIAL PURPOSE")
}

/// A schema-only referenced domain — `with_schema` declares the
/// names `referenced_domain_variable_names` returns; the table
/// body never exists.
fn parent<'a>(
    id: &'a str,
    name: &'a str,
    domain: &'a str,
    class: &'a str,
    schema: &'a arrow_schema::Schema,
) -> DatasetEntry<'a> {
    DatasetEntry::new(id)
        .with_name(name)
        .with_domain(domain)
        .with_class(class)
        .with_schema(schema)
}

/// A matching domain entry with no schema declared.
fn bare<'a>(id: &'a str, name: &'a str, domain: &'a str, class: &'a str) -> DatasetEntry<'a> {
    DatasetEntry::new(id)
        .with_name(name)
        .with_domain(domain)
        .with_class(class)
}

/// The AE schema: `AESEQ`/`AETERM`/`AESTDTC` plus a lowercase
/// duplicate of `AESEQ`, an ordinary mixed-case `AeeDecod`, and the
/// internal names the read must drop — `id`, `source_filename`,
/// `source_row_number`, `source_ds`, and a `__`-alias.
fn ae_schema() -> Arc<arrow_schema::Schema> {
    schema(&[
        ("id", DataType::Utf8, true),
        ("AESEQ", DataType::Int64, true),
        ("aeseq", DataType::Int64, true),
        ("AETERM", DataType::Utf8, true),
        ("AeeDecod", DataType::Utf8, true),
        ("source_filename", DataType::Utf8, true),
        ("source_row_number", DataType::Int64, true),
        ("source_ds", DataType::Utf8, true),
        ("__internal", DataType::Utf8, true),
        ("AESTDTC", DataType::Utf8, true),
    ])
}

fn lb_schema() -> Arc<arrow_schema::Schema> {
    schema(&[
        ("STUDYID", DataType::Utf8, true),
        ("USUBJID", DataType::Utf8, true),
        ("LBSEQ", DataType::Int64, true),
    ])
}

fn child_schema() -> Arc<arrow_schema::Schema> {
    schema(&[
        ("STUDYID", DataType::Utf8, true),
        ("USUBJID", DataType::Utf8, true),
        ("RDOMAIN", DataType::Utf8, true),
        ("IDVAR", DataType::Utf8, true),
        ("IDVARVAL", DataType::Utf8, true),
    ])
}

/// One child batch from `(USUBJID, RDOMAIN, IDVAR)` tuples.
fn child_batch(rows: &[(Option<&str>, Option<&str>, Option<&str>)]) -> RecordBatch {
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
                utf8(&rows.iter().map(|_| Some("v")).collect::<Vec<_>>()),
            ),
        ],
    )
}

/// Serves the target batches only — a load request for any other
/// dataset id is a failure, proving the schema read never touches
/// referenced tables.
fn target_loader<'a>(
    target_id: &'a str,
    batches: &'a [RecordBatch],
    calls: &'a RefCell<Vec<String>>,
) -> impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, String> + 'a {
    move |id| {
        calls.borrow_mut().push(id.to_string());
        assert_eq!(id, target_id, "a referenced table must never load");
        Ok(Some(batches.to_vec()))
    }
}

fn value<'a>(finding: &'a core_rs::RecordFinding, name: &str) -> &'a OutputValue {
    finding
        .values()
        .iter()
        .find(|output| output.name() == name)
        .unwrap_or_else(|| panic!("no output named {name}"))
        .value()
}

fn text(output: &OutputValue) -> Option<&str> {
    match output {
        OutputValue::Text(text) => Some(text.as_str()),
        _ => panic!("expected a text output, got {output:?}"),
    }
}

// ---------------------------------------------------------------------------
// CORE-900001 — SUPP-- with Keys: [USUBJID, IDVAR, IDVARVAL]
// ---------------------------------------------------------------------------

#[test]
fn referenced_variable_membership() {
    let ae = ae_schema();
    let lb = lb_schema();
    let target = child_batch(&[
        // AESEQ is an AE variable — contained, passes.
        (Some("U1"), Some("AE"), Some("AESEQ")),
        // NOPE is not — the row fails the membership leaf.
        (Some("U1"), Some("AE"), Some("NOPE")),
        // The declared `AeeDecod` uppercases to AEEDECOD.
        (Some("U1"), Some("AE"), Some("AEEDECOD")),
        // Membership is exact — a lowercase cell never matches the
        // uppercased names.
        (Some("U1"), Some("AE"), Some("aeseq")),
        // LBSEQ is an LB variable for the RDOMAIN=LB row.
        (Some("U2"), Some("LB"), Some("LBSEQ")),
        // No submitted domain is ZZ — the empty list fails any
        // non-empty IDVAR.
        (Some("U2"), Some("ZZ"), Some("X")),
        // A null RDOMAIN resolves the shared empty list.
        (Some("U2"), None, Some("X")),
        // A null IDVAR fails the `non_empty` guard — the whole
        // conjunction no longer fires, so the row reports nothing.
        (Some("U2"), Some("AE"), None),
    ]);
    let entries = [
        supplb(),
        parent("ae-id", "AE", "AE", "EVENTS", &ae),
        parent("lb-id", "LB", "LB", "FINDINGS", &lb),
    ];
    let _tables: HashMap<String, Vec<RecordBatch>> = HashMap::new();
    let calls = RefCell::new(Vec::new());
    let batches = vec![target];
    let submission = evaluate_rule_on_submission(
        SUPP_IDVAR_REFERENCE_CHECK_RULE,
        &entries,
        &Budget::default(),
        target_loader("supplb-id", &batches, &calls),
    )
    .unwrap();
    let report = select(submission, "supplb-id");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    // The membership leaf flags rows 2, 4, 6, 7 — the null-IDVAR
    // row 8 only trips the `non_empty` guard, which is a conjunct,
    // not an independent violation.
    let findings = report.record_findings();
    assert_eq!(findings.len(), 4);
    assert_eq!(
        findings
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect::<Vec<_>>(),
        [1, 3, 5, 6]
    );
    assert_eq!(text(value(&findings[0], "IDVAR")), Some("NOPE"));
    assert_eq!(text(value(&findings[0], "RDOMAIN")), Some("AE"));
    assert_eq!(text(value(&findings[2], "RDOMAIN")), Some("ZZ"));
    assert_eq!(value(&findings[3], "RDOMAIN"), &OutputValue::Null);
    // Only the target table ever loads.
    assert_eq!(*calls.borrow(), vec!["supplb-id".to_string()]);
}

#[test]
fn child_keys_are_not_ordered() {
    let ae = ae_schema();
    let entries = [supplb(), parent("ae-id", "AE", "AE", "EVENTS", &ae)];
    let batches = vec![child_batch(&[(Some("U1"), Some("AE"), Some("NOPE"))])];
    let yaml = SUPP_IDVAR_REFERENCE_CHECK_RULE.replace(
        "      - USUBJID\n      - IDVAR\n      - IDVARVAL",
        "      - IDVARVAL\n      - USUBJID\n      - IDVAR",
    );
    assert_ne!(yaml, SUPP_IDVAR_REFERENCE_CHECK_RULE);
    let calls = RefCell::new(Vec::new());
    let submission = evaluate_rule_on_submission(
        &yaml,
        &entries,
        &Budget::default(),
        target_loader("supplb-id", &batches, &calls),
    )
    .unwrap();
    let report = select(submission, "supplb-id");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(report.record_findings().len(), 1);
    assert_eq!(
        text(value(&report.record_findings()[0], "IDVAR")),
        Some("NOPE")
    );
}

#[test]
fn skips_schema_less_match_for_the_next() {
    let ae = ae_schema();
    let target = child_batch(&[
        (Some("U1"), Some("AE"), Some("AESEQ")),
        (Some("U1"), Some("AE"), Some("NOPE")),
    ]);
    let entries = [
        supplb(),
        // A matching domain with no schema — skipped for the later
        // schema-backed AE entry, not an error.
        bare("ae-bare", "AE", "AE", "EVENTS"),
        parent("ae-id", "AE", "AE", "EVENTS", &ae),
    ];
    let _tables: HashMap<String, Vec<RecordBatch>> = HashMap::new();
    let calls = RefCell::new(Vec::new());
    let batches = vec![target];
    let submission = evaluate_rule_on_submission(
        SUPP_IDVAR_REFERENCE_CHECK_RULE,
        &entries,
        &Budget::default(),
        target_loader("supplb-id", &batches, &calls),
    )
    .unwrap();
    let report = select(submission, "supplb-id");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.record_findings().len(), 1);
}

#[test]
fn matching_domain_without_any_schema_is_incomplete() {
    let target = child_batch(&[(Some("U1"), Some("AE"), Some("AESEQ"))]);
    let entries = [supplb(), bare("ae-id", "AE", "AE", "EVENTS")];
    let _tables: HashMap<String, Vec<RecordBatch>> = HashMap::new();
    let calls = RefCell::new(Vec::new());
    let batches = vec![target];
    let submission = evaluate_rule_on_submission(
        SUPP_IDVAR_REFERENCE_CHECK_RULE,
        &entries,
        &Budget::default(),
        target_loader("supplb-id", &batches, &calls),
    )
    .unwrap();
    let report = select(submission, "supplb-id");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().map(|d| &*d.code),
        Some("missing_reference")
    );
    assert_eq!(
        report.diagnostic().and_then(|d| d.path.as_deref()),
        Some("Operations[0]")
    );
}

#[test]
fn multi_batch_and_missing_rdomain_column() {
    let ae = ae_schema();
    let first = child_batch(&[(Some("U1"), Some("AE"), Some("AESEQ"))]);
    let second = child_batch(&[(Some("U1"), Some("AE"), Some("NOPE"))]);
    let entries = [supplb(), parent("ae-id", "AE", "AE", "EVENTS", &ae)];
    let _tables: HashMap<String, Vec<RecordBatch>> = HashMap::new();
    let calls = RefCell::new(Vec::new());
    let batches = vec![first, second];
    let submission = evaluate_rule_on_submission(
        SUPP_IDVAR_REFERENCE_CHECK_RULE,
        &entries,
        &Budget::default(),
        target_loader("supplb-id", &batches, &calls),
    )
    .unwrap();
    let report = select(submission, "supplb-id");
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].origin().global_row, 1);

    // A target without an RDOMAIN column leaves the row-keyed scan
    // indeterminate: the rows skip rather than erroring.
    let bare_schema = schema(&[
        ("STUDYID", DataType::Utf8, true),
        ("USUBJID", DataType::Utf8, true),
        ("IDVAR", DataType::Utf8, true),
    ]);
    let no_rdomain = batch(
        bare_schema,
        vec![
            ("STUDYID", utf8(&[Some("S1")])),
            ("USUBJID", utf8(&[Some("U1")])),
            ("IDVAR", utf8(&[Some("AESEQ")])),
        ],
    );
    let calls2 = RefCell::new(Vec::new());
    let batches2 = vec![no_rdomain];
    let submission = evaluate_rule_on_submission(
        SUPP_IDVAR_REFERENCE_CHECK_RULE,
        &entries,
        &Budget::default(),
        target_loader("supplb-id", &batches2, &calls2),
    )
    .unwrap();
    let report = select(submission, "supplb-id");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
}

// ---------------------------------------------------------------------------
// CORE-900002 / CORE-900003 — RELREC and CO, Keys: [USUBJID]
// ---------------------------------------------------------------------------

#[test]
fn relrec_membership() {
    let ae = ae_schema();
    let target = child_batch(&[
        (Some("U1"), Some("AE"), Some("AESEQ")),
        (Some("U1"), Some("AE"), Some("AEEPOCH")),
        (Some("U1"), Some("ae"), Some("AETERM")),
    ]);
    let entries = [relrec(), parent("ae-id", "AE", "AE", "EVENTS", &ae)];
    let _tables: HashMap<String, Vec<RecordBatch>> = HashMap::new();
    let calls = RefCell::new(Vec::new());
    let batches = vec![target];
    let submission = evaluate_rule_on_submission(
        RELREC_IDVAR_REFERENCE_CHECK_RULE,
        &entries,
        &Budget::default(),
        target_loader("relrec-id", &batches, &calls),
    )
    .unwrap();
    let report = select(submission, "relrec-id");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let findings = report.record_findings();
    // AEEPOCH is not an AE variable; `ae` matches ASCII-insensitively.
    assert_eq!(
        findings
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect::<Vec<_>>(),
        [1]
    );
    assert_eq!(*calls.borrow(), vec!["relrec-id".to_string()]);
}

#[test]
fn co_membership() {
    let ae = ae_schema();
    let target = child_batch(&[
        (Some("U1"), Some("AE"), Some("AETERM")),
        (Some("U1"), Some("AE"), Some("LBCAT")),
    ]);
    let entries = [co(), parent("ae-id", "AE", "AE", "EVENTS", &ae)];
    let _tables: HashMap<String, Vec<RecordBatch>> = HashMap::new();
    let calls = RefCell::new(Vec::new());
    let batches = vec![target];
    let submission = evaluate_rule_on_submission(
        CO_IDVAR_REFERENCE_CHECK_RULE,
        &entries,
        &Budget::default(),
        target_loader("co-id", &batches, &calls),
    )
    .unwrap();
    let report = select(submission, "co-id");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(text(value(&findings[0], "IDVAR")), Some("LBCAT"));
    assert_eq!(*calls.borrow(), vec!["co-id".to_string()]);
}

#[test]
fn singleton_submission_without_referenced_domain_reports_missing_membership() {
    let batches = [child_batch(&[(Some("U1"), Some("AE"), Some("AESEQ"))])];
    let calls = RefCell::new(Vec::new());
    let submission = evaluate_rule_on_submission(
        RELREC_IDVAR_REFERENCE_CHECK_RULE,
        &[relrec()],
        &Budget::default(),
        target_loader("relrec-id", &batches, &calls),
    )
    .unwrap();
    let report = select(submission, "relrec-id");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let [finding] = report.record_findings() else {
        panic!("expected one finding for the absent referenced domain");
    };
    assert_eq!(text(value(finding, "IDVAR")), Some("AESEQ"));
    assert_eq!(*calls.borrow(), vec!["relrec-id".to_string()]);
}

#[test]
fn single_table_submission_resolves_every_row_against_no_inventory() {
    // `evaluate_rule` (one table, no inventory) — every RDOMAIN cell
    // resolves the empty list, so any non-empty IDVAR fails.
    let batch = child_batch(&[(Some("U1"), Some("AE"), Some("AESEQ"))]);
    let report = evaluate_yaml(
        RELREC_IDVAR_REFERENCE_CHECK_RULE,
        "relrec-id",
        &[batch],
        "RELREC",
        "RELATIONSHIP",
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(report.record_findings().len(), 1);
}

// ---------------------------------------------------------------------------
// The direct operation
// ---------------------------------------------------------------------------

#[test]
fn direct_operation_order_dedup_and_internals() {
    let ae = ae_schema();
    let lb = lb_schema();
    let entries = [
        parent("lb-id", "LB", "LB", "FINDINGS", &lb),
        parent("ae-id", "AE", "AE", "EVENTS", &ae),
    ];
    let budget = Budget::default();
    let list = core_rs::operations::referenced_domain_variable_names(&entries, Some("AE"), &budget)
        .unwrap();
    assert_eq!(list.values(), ["AESEQ", "AETERM", "AEEDECOD", "AESTDTC"]);
    // Case-insensitive domain; first declared order elsewhere.
    let lb_names =
        core_rs::operations::referenced_domain_variable_names(&entries, Some("lb"), &budget)
            .unwrap();
    assert_eq!(lb_names.values(), ["STUDYID", "USUBJID", "LBSEQ"]);
    // No domain / empty domain / unmatched domain — empty list.
    for domain in [None, Some(""), Some("ZZ")] {
        let empty =
            core_rs::operations::referenced_domain_variable_names(&entries, domain, &budget)
                .unwrap();
        assert_eq!(empty.values(), &[] as &[String]);
    }
    // Every matching entry without a schema — MissingSchema.
    let entries = [bare("ae-id", "AE", "AE", "EVENTS")];
    let error =
        core_rs::operations::referenced_domain_variable_names(&entries, Some("AE"), &budget)
            .unwrap_err();
    assert!(matches!(error, core_rs::MetadataInputError::MissingSchema));
    // A schema-less match yields to a later usable one.
    let entries = [
        bare("ae-bare", "AE", "AE", "EVENTS"),
        parent("ae-id", "AE", "AE", "EVENTS", &ae),
    ];
    let list = core_rs::operations::referenced_domain_variable_names(&entries, Some("AE"), &budget)
        .unwrap();
    assert_eq!(list.values()[0], "AESEQ");
}

// ---------------------------------------------------------------------------
// Definition rejections
// ---------------------------------------------------------------------------

fn unsupported(yaml: String) -> Option<String> {
    let entries = [co()];
    let _tables: HashMap<String, Vec<RecordBatch>> = HashMap::new();
    let calls = RefCell::new(Vec::new());
    let batches = vec![child_batch(&[(Some("U1"), Some("AE"), Some("AESEQ"))])];
    let submission = evaluate_rule_on_submission(
        &yaml,
        &entries,
        &Budget::default(),
        target_loader("co-id", &batches, &calls),
    )
    .unwrap();
    submission.diagnostic().map(|d| d.code.to_string())
}

fn core_953_with(check: &str, match_: &str, ops: &str) -> String {
    format!(
        "Check:\n{check}Core:\n  Id: X\n  Status: Published\n  Version: '1'\nDescription: t\n\
         Executability: Fully Executable\nAuthorities:\n  - Organization: CDISC\n\
         {match_}{ops}Outcome:\n  Message: m\nRule Type: Record Data\nScope:\n  Classes:\n    \
         Include:\n      - SPECIAL PURPOSE\n  Domains:\n    Include:\n      - CO\n\
         Sensitivity: Record\n"
    )
}

const RDNV_CHECK: &str = "  all:\n    - name: RDOMAIN\n      operator: exists\n    - name: IDVAR\n      operator: non_empty\n    - name: IDVAR\n      operator: is_not_contained_by\n      value: $rdomain_variables\n";
const CO_MATCH: &str =
    "Match Datasets:\n  - Child: true\n    Keys:\n      - USUBJID\n    Name: CO\n";
const RDNV_OPS: &str = "Operations:\n  - domain: CO\n    id: $rdomain_variables\n    name: RDOMAIN\n    operator: referenced_domain_variable_names\n";

#[test]
fn unadopted_operation_forms_flag() {
    for ops in [
        // A non-RDOMAIN name.
        "Operations:\n  - domain: CO\n    id: $rdomain_variables\n    name: VISIT\n    operator: referenced_domain_variable_names\n",
        // A domain outside the child selectors.
        "Operations:\n  - domain: AE\n    id: $rdomain_variables\n    name: RDOMAIN\n    operator: referenced_domain_variable_names\n",
        // An extra operand key.
        "Operations:\n  - domain: CO\n    id: $rdomain_variables\n    name: RDOMAIN\n    filter: {AESEQ: x}\n    operator: referenced_domain_variable_names\n",
    ] {
        assert!(
            matches!(
                unsupported(core_953_with(RDNV_CHECK, CO_MATCH, ops)).as_deref(),
                Some("unsupported_definition" | "invalid_definition")
            ),
            "{ops}"
        );
    }
    // The operation beside a Basic match — not a Child spec.
    let basic = "Match Datasets:\n  - Keys:\n      - USUBJID\n    Name: CO\n";
    assert!(matches!(
        unsupported(core_953_with(RDNV_CHECK, basic, RDNV_OPS)).as_deref(),
        Some("unsupported_definition" | "invalid_definition")
    ));
    // The operation with no match at all.
    assert!(matches!(
        unsupported(core_953_with(RDNV_CHECK, "", RDNV_OPS)).as_deref(),
        Some("unsupported_definition" | "invalid_definition")
    ));
    // A Child spec whose name does not match the declared selector.
    let supp_match =
        "Match Datasets:\n  - Child: true\n    Keys:\n      - USUBJID\n    Name: RELREC\n";
    assert!(matches!(
        unsupported(core_953_with(RDNV_CHECK, supp_match, RDNV_OPS)).as_deref(),
        Some("unsupported_definition" | "invalid_definition")
    ));
    // A second operation beside it.
    let two_ops = "Operations:\n  - domain: CO\n    id: $rdomain_variables\n    name: RDOMAIN\n    operator: referenced_domain_variable_names\n  - id: $extra\n    operator: record_count\n";
    assert!(matches!(
        unsupported(core_953_with(RDNV_CHECK, CO_MATCH, two_ops)).as_deref(),
        Some("unsupported_definition" | "invalid_definition")
    ));
    // The ordinary IDVARVAL child check beside the operation.
    let child_check = "  all:\n    - name: IDVAR\n      operator: non_empty\n    - name: IDVARVAL\n      operator: non_empty\n    - name: IDVARVAL\n      operator: not_equal_to\n      type_insensitive: true\n      value: IDVAR\n      value_is_reference: true\n";
    assert!(matches!(
        unsupported(core_953_with(child_check, CO_MATCH, RDNV_OPS)).as_deref(),
        Some("unsupported_definition" | "invalid_definition")
    ));
    // The SUPP-- three-key shape without the matching operation.
    let supp_keys = "Match Datasets:\n  - Child: true\n    Keys:\n      - USUBJID\n      - IDVAR\n      - IDVARVAL\n    Name: SUPP--\n";
    assert!(matches!(
        unsupported(core_953_with(child_check, supp_keys, "")).as_deref(),
        Some("unsupported_definition" | "invalid_definition")
    ));
}

/// The `referenced_domain_variable_names` `$id` is a valid `Output
/// Variables` entry: each finding copies the row's `RDOMAIN`-
/// selected list — the first schema-backed match's declared names
/// in order, uppercased/deduped/internals-dropped; an unmatched
/// domain resolves the empty list.
#[test]
fn dollar_id_output() {
    let yaml = SUPP_IDVAR_REFERENCE_CHECK_RULE.replacen(
        "    - IDVAR\n    - RDOMAIN",
        "    - IDVAR\n    - RDOMAIN\n    - $rdomain_variables",
        1,
    );
    let ae = ae_schema();
    let lb = lb_schema();
    let second = schema(&[("ONLY", DataType::Utf8, true)]);
    let target = child_batch(&[
        (Some("U1"), Some("AE"), Some("NOPE")),
        (Some("U2"), Some("ZZ"), Some("X")),
        (Some("U2"), None, Some("X")),
    ]);
    let entries = [
        supplb(),
        parent("ae-id", "AE", "AE", "EVENTS", &ae),
        // A second schema-backed AE entry never reaches the read —
        // the first match's declared names win.
        parent("ae-2", "AE2", "AE", "EVENTS", &second),
        parent("lb-id", "LB", "LB", "FINDINGS", &lb),
    ];
    let _tables: HashMap<String, Vec<RecordBatch>> = HashMap::new();
    let calls = RefCell::new(Vec::new());
    let batches = vec![target];
    let submission = evaluate_rule_on_submission(
        &yaml,
        &entries,
        &Budget::default(),
        target_loader("supplb-id", &batches, &calls),
    )
    .unwrap();
    let report = select(submission, "supplb-id");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let findings = report.record_findings();
    assert_eq!(findings.len(), 3);
    let list = |finding: &core_rs::RecordFinding| -> Vec<String> {
        match value(finding, "$rdomain_variables") {
            OutputValue::StringList(list) => list.values().to_vec(),
            other => panic!("expected a string list output, got {other:?}"),
        }
    };
    // The first AE schema's declared variables — uppercased, the
    // `aeseq` duplicate folded into `AESEQ`, internal names dropped.
    assert_eq!(
        list(&findings[0]),
        vec![
            "AESEQ".to_string(),
            "AETERM".to_string(),
            "AEEDECOD".to_string(),
            "AESTDTC".to_string(),
        ]
    );
    // Unmatched domain and null key both resolve the empty list.
    assert_eq!(list(&findings[1]), Vec::<String>::new());
    assert_eq!(list(&findings[2]), Vec::<String>::new());
}
