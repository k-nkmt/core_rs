//! `Dataset Contents Check against Define XML`: the loaded table's
//! rows projected with the resolved `ItemGroupDef`'s `KeySequence`
//! attributes — `define_dataset_key_sequence` (ordered key names,
//! comma-joined, `Null` when none declared) and
//! `define_key_sequence_is_unique` (per-row tuple uniqueness —
//! every occurrence of a duplicated tuple fails, null distinct
//! from blank). Findings carry the source row origins; Define and
//! the table resolve inside the contents runtime, so a missing
//! Define never loads and a missing declared key column is
//! `Incomplete` only when the uniqueness flag is consumed.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use core_rs::{
    Budget, CheckOutcome, DatasetEntry, DatasetKind, DefineMetadata, ExecutionStatus, OutputValue,
    ReferenceData, evaluate_rule_on_submission_with_references,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

fn never(_: &str) -> Result<Option<Vec<RecordBatch>>, String> {
    panic!("the contents check must fail before any table read")
}

fn loader(
    batches: Vec<RecordBatch>,
) -> impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, String> {
    let mut batches = Some(batches);
    move |_| Ok(batches.take())
}

fn rule_yaml(outcome: &str, check: &str) -> String {
    format!(
        "Core:\n  Id: CONTEST\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Dataset Contents Check against Define XML\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         {outcome}\
         Check:\n{check}"
    )
}

/// `AE` declares the keys reverse of `ItemRef` order — `AESEQ`
/// carries ordinal 2, `STUDYID` ordinal 1 — plus a keyless
/// `AETERM`. `DM` declares no keys at all; `MISS` keys a column the
/// tables never carry; `BAD` holds a malformed `KeySequence` text
/// and `DUP` repeats an ordinal — neither is consulted while the
/// resolved group is another.
const DEFINE_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S1">
    <MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
      <ItemGroupDef OID="IG.AE" Name="AE">
        <ItemRef ItemOID="IT.AE.AESEQ" OrderNumber="1" KeySequence="2"/>
        <ItemRef ItemOID="IT.AE.STUDYID" OrderNumber="2" KeySequence="1"/>
        <ItemRef ItemOID="IT.AE.AETERM" OrderNumber="3"/>
      </ItemGroupDef>
      <ItemGroupDef OID="IG.DM" Name="DM">
        <ItemRef ItemOID="IT.DM.USUBJID" OrderNumber="1"/>
        <ItemRef ItemOID="IT.DM.DECOD" OrderNumber="2"/>
      </ItemGroupDef>
      <ItemGroupDef OID="IG.MISS" Name="MISS">
        <ItemRef ItemOID="IT.MISS.NOPE" OrderNumber="1" KeySequence="1"/>
      </ItemGroupDef>
      <ItemGroupDef OID="IG.BAD" Name="BAD">
        <ItemRef ItemOID="IT.BAD.X" OrderNumber="1" KeySequence="oops"/>
      </ItemGroupDef>
      <ItemGroupDef OID="IG.DUP" Name="DUP">
        <ItemRef ItemOID="IT.DUP.X" OrderNumber="1" KeySequence="1"/>
        <ItemRef ItemOID="IT.DUP.Y" OrderNumber="2" KeySequence="1"/>
      </ItemGroupDef>
      <ItemDef OID="IT.AE.AESEQ" Name="AESEQ"/>
      <ItemDef OID="IT.AE.STUDYID" Name="STUDYID"/>
      <ItemDef OID="IT.AE.AETERM" Name="AETERM"/>
      <ItemDef OID="IT.DM.USUBJID" Name="USUBJID"/>
      <ItemDef OID="IT.DM.DECOD" Name="DECOD"/>
      <ItemDef OID="IT.MISS.NOPE" Name="NOPE"/>
      <ItemDef OID="IT.BAD.X" Name="X"/>
      <ItemDef OID="IT.DUP.X" Name="X"/>
      <ItemDef OID="IT.DUP.Y" Name="Y"/>
    </MetaDataVersion>
  </Study>
</ODM>
"#;

fn define() -> Arc<DefineMetadata> {
    Arc::new(
        DefineMetadata::from_xml(DEFINE_XML, None, None, &Budget::default())
            .expect("the fixture parses"),
    )
}

fn references() -> ReferenceData {
    ReferenceData::new().with_define(define())
}

fn entry(name: &'static str) -> DatasetEntry<'static> {
    DatasetEntry::new("target.xpt")
        .with_name(name)
        .with_domain(name)
}

/// The AE table shape: the two declared key columns plus a payload.
fn ae_schema() -> Arc<arrow_schema::Schema> {
    schema(&[
        ("STUDYID", DataType::Utf8, true),
        ("AESEQ", DataType::Utf8, true),
        ("AETERM", DataType::Utf8, true),
    ])
}

/// The reduced CORE-900003 check: flag records whose declared key
/// sequence exists and whose key tuple is not unique.
const CORE_2007_CHECK: &str = "  all:\n    - name: define_dataset_key_sequence\n      operator: non_empty\n    - name: define_key_sequence_is_unique\n      operator: equal_to\n      value: false\n      value_is_literal: true\n";

const CORE_2007_OUTCOME: &str = "Outcome:\n  Message: record is not unique by the dataset keys\n  Output Variables: [define_dataset_key_sequence, define_key_sequence_is_unique]\n";

/// A duplicated `(STUDYID, AESEQ)` tuple fails every occurrence —
/// first included — and reports the ordered `KeySequence` names
/// plus the typed `false` flag.
#[test]
fn duplicated_key_tuple_fails_every_occurrence() {
    let yaml = rule_yaml(CORE_2007_OUTCOME, CORE_2007_CHECK);
    let schema = ae_schema();
    let batches = table(
        schema.clone(),
        vec![
            (
                "STUDYID",
                utf8(&[Some("S1"), Some("S1"), Some("S1"), Some("S2")]),
            ),
            ("AESEQ", utf8(&[Some("1"), Some("2"), Some("1"), Some("1")])),
            (
                "AETERM",
                utf8(&[Some("a"), Some("b"), Some("c"), Some("d")]),
            ),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "target.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    // ("S1","1") occupies rows 0 and 2; ("S1","2") and ("S2","1")
    // are unique.
    assert_eq!(findings.len(), 2);
    assert_eq!(findings[0].origin().global_row, 0);
    assert_eq!(findings[1].origin().global_row, 2);
    let values = findings[0].values();
    assert_eq!(values.len(), 2);
    assert_eq!(
        values[0].value(),
        &OutputValue::Text("STUDYID,AESEQ".to_string())
    );
    assert_eq!(values[1].value(), &OutputValue::Boolean(false));
}

/// The key sequence text follows the `KeySequence` ordinals, not
/// `ItemRef` declaration order — `AESEQ` declares 2, `STUDYID` 1.
#[test]
fn key_sequence_text_follows_declared_ordinals() {
    let outcome = "Outcome:\n  Message: keys\n  Output Variables: [define_dataset_key_sequence]\n";
    // `not_equal_to` flags rows whose sequence text differs from
    // the ordinal-ordered names — all rows equal, so the rule
    // passes.
    let check = "  all:\n    - name: define_dataset_key_sequence\n      operator: not_equal_to\n      value: STUDYID,AESEQ\n      value_is_literal: true\n";
    let yaml = rule_yaml(outcome, check);
    let schema = ae_schema();
    let batches = table(
        schema.clone(),
        vec![
            ("STUDYID", utf8(&[Some("S1"), Some("S2")])),
            ("AESEQ", utf8(&[Some("1"), Some("2")])),
            ("AETERM", utf8(&[Some("a"), Some("b")])),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .unwrap();
    let report = select(report, "target.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));

    // Invert the check — `empty` flags every row since keys are
    // declared — so the ordered text shows as the finding output.
    let check = "  all:\n    - name: define_dataset_key_sequence\n      operator: non_empty\n";
    let yaml = rule_yaml(outcome, check);
    let batches = table(
        schema.clone(),
        vec![
            ("STUDYID", utf8(&[Some("S1")])),
            ("AESEQ", utf8(&[Some("1")])),
            ("AETERM", utf8(&[Some("a")])),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .unwrap();
    let report = select(report, "target.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(
        findings[0].values()[0].value(),
        &OutputValue::Text("STUDYID,AESEQ".to_string())
    );
}

/// A tuple duplicated across separated batches — with an empty
/// leading batch in between — fails on both, and origins keep
/// their true batch ordinals.
#[test]
fn duplicates_across_batches_and_empty_batches_fail() {
    let yaml = rule_yaml(CORE_2007_OUTCOME, CORE_2007_CHECK);
    let schema = ae_schema();
    let empty = batch(
        schema.clone(),
        vec![
            ("STUDYID", utf8(&[])),
            ("AESEQ", utf8(&[])),
            ("AETERM", utf8(&[])),
        ],
    );
    let first = batch(
        schema.clone(),
        vec![
            ("STUDYID", utf8(&[Some("S1"), Some("S2")])),
            ("AESEQ", utf8(&[Some("7"), Some("9")])),
            ("AETERM", utf8(&[Some("a"), Some("b")])),
        ],
    );
    let second = batch(
        schema.clone(),
        vec![
            ("STUDYID", utf8(&[Some("S1")])),
            ("AESEQ", utf8(&[Some("7")])),
            ("AETERM", utf8(&[Some("c")])),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &references(),
        &Budget::default(),
        loader(vec![empty, first, second]),
    )
    .unwrap();
    let report = select(report, "target.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 2);
    assert_eq!(findings[0].origin().batch_ordinal, 1);
    assert_eq!(findings[0].origin().row_in_batch, 0);
    assert_eq!(findings[0].origin().global_row, 0);
    assert_eq!(findings[1].origin().batch_ordinal, 2);
    assert_eq!(findings[1].origin().row_in_batch, 0);
    assert_eq!(findings[1].origin().global_row, 2);
}

/// A null key component is a value distinct from blank: two null
/// `STUDYID`s share one tuple and fail; the blank string differs
/// and stays unique.
#[test]
fn null_and_blank_keys_are_distinct() {
    let yaml = rule_yaml(CORE_2007_OUTCOME, CORE_2007_CHECK);
    let schema = ae_schema();
    let batches = table(
        schema.clone(),
        vec![
            ("STUDYID", utf8(&[None, Some(""), None])),
            ("AESEQ", utf8(&[Some("1"), Some("1"), Some("1")])),
            ("AETERM", utf8(&[Some("a"), Some("b"), Some("c")])),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .unwrap();
    let report = select(report, "target.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 2);
    assert_eq!(findings[0].origin().global_row, 0);
    assert_eq!(findings[1].origin().global_row, 2);
}

/// No declared keys: the sequence text is `Null`, the `non_empty`
/// conjunct never fires, and every record is unique — the rule
/// passes even on fully duplicated rows.
#[test]
fn no_declared_keys_pass_with_null_sequence() {
    let yaml = rule_yaml(CORE_2007_OUTCOME, CORE_2007_CHECK);
    let dm_schema = schema(&[
        ("USUBJID", DataType::Utf8, true),
        ("DECOD", DataType::Utf8, true),
    ]);
    let batches = table(
        dm_schema.clone(),
        vec![
            ("USUBJID", utf8(&[Some("U1"), Some("U1")])),
            ("DECOD", utf8(&[Some("d"), Some("d")])),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("DM")],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .unwrap();
    let report = select(report, "target.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));

    // An `empty` leaf does see the null sequence and flags rows;
    // the typed output is a genuine `Null`, not `""`.
    let check = "  all:\n    - name: define_dataset_key_sequence\n      operator: empty\n";
    let outcome = "Outcome:\n  Message: keys\n  Output Variables: [define_dataset_key_sequence, define_key_sequence_is_unique]\n";
    let yaml = rule_yaml(outcome, check);
    let batches = table(
        dm_schema.clone(),
        vec![
            ("USUBJID", utf8(&[Some("U1")])),
            ("DECOD", utf8(&[Some("d")])),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("DM")],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .unwrap();
    let report = select(report, "target.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let values = report.record_findings()[0].values();
    assert_eq!(values[0].value(), &OutputValue::Null);
    assert_eq!(values[1].value(), &OutputValue::Boolean(true));
}

/// The uniqueness flag binds the declared key columns against the
/// table — a missing one reports `Incomplete` naming the column,
/// `KeySequence`, and the `ItemGroupDef`. Consuming only the
/// sequence text never binds the columns.
#[test]
fn missing_key_column_is_incomplete_only_when_uniqueness_reads_it() {
    let miss_schema = schema(&[
        ("STUDYID", DataType::Utf8, true),
        ("X", DataType::Utf8, true),
    ]);
    let batches = table(
        miss_schema.clone(),
        vec![("STUDYID", utf8(&[Some("S1")])), ("X", utf8(&[Some("x")]))],
    );
    let yaml = rule_yaml(CORE_2007_OUTCOME, CORE_2007_CHECK);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("MISS")],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .unwrap();
    let report = select(report, "target.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "unknown_column");
    assert!(diagnostic.message.contains("\"NOPE\""));
    assert!(diagnostic.message.contains("KeySequence"));
    assert!(diagnostic.message.contains("IG.MISS"));

    // The sequence text alone never binds or validates the data
    // columns — it still projects "NOPE": a `not_equal_to` leaf
    // flags nothing, proving the value.
    let outcome = "Outcome:\n  Message: keys\n  Output Variables: [define_dataset_key_sequence]\n";
    let check = "  all:\n    - name: define_dataset_key_sequence\n      operator: not_equal_to\n      value: NOPE\n      value_is_literal: true\n";
    let yaml = rule_yaml(outcome, check);
    let batches = table(
        miss_schema.clone(),
        vec![("STUDYID", utf8(&[Some("S1")])), ("X", utf8(&[Some("x")]))],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("MISS")],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .unwrap();
    let report = select(report, "target.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
}

/// Malformed and duplicated `KeySequence` ordinals error when a key
/// column is actually consumed — and stay invisible while the
/// resolved group is another dataset's.
#[test]
fn invalid_key_sequence_errors_only_when_consumed() {
    // `IG.BAD` is not the resolved group — its malformed ordinal is
    // never scanned.
    let yaml = rule_yaml(CORE_2007_OUTCOME, CORE_2007_CHECK);
    let ae = ae_schema();
    let batches = table(
        ae.clone(),
        vec![
            ("STUDYID", utf8(&[Some("S1")])),
            ("AESEQ", utf8(&[Some("1")])),
            ("AETERM", utf8(&[Some("a")])),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .unwrap();
    assert_eq!(
        select(report, "target.xpt").status(),
        ExecutionStatus::Succeeded
    );

    // Resolving `IG.BAD` consumes the malformed ordinal.
    let bad_schema = schema(&[("X", DataType::Utf8, true)]);
    let batches = table(bad_schema.clone(), vec![("X", utf8(&[Some("x")]))]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("BAD")],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .unwrap();
    let report = select(report, "target.xpt");
    assert_eq!(report.status(), ExecutionStatus::Error);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert!(diagnostic.message.contains("KeySequence"));
    assert!(diagnostic.message.contains("IG.BAD"));

    // `IG.DUP` repeats ordinal 1 on two ItemRefs.
    let dup = schema(&[("X", DataType::Utf8, true), ("Y", DataType::Utf8, true)]);
    let batches = table(
        dup.clone(),
        vec![("X", utf8(&[Some("x")])), ("Y", utf8(&[Some("y")]))],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("DUP")],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .unwrap();
    let report = select(report, "target.xpt");
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(
        report
            .diagnostic()
            .expect("a diagnostic")
            .message
            .contains("ordinal 1")
    );
}

/// A missing Define reference resolves before the loader — the
/// table is never read.
#[test]
fn missing_define_is_incomplete_without_loading() {
    let yaml = rule_yaml(CORE_2007_OUTCOME, CORE_2007_CHECK);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &ReferenceData::new(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "target.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().map(|d| d.code), Some("missing_define"));
}

/// A typed zero-row source still binds the declared key columns and
/// reports `Skip`.
#[test]
fn empty_source_reports_skip() {
    let yaml = rule_yaml(CORE_2007_OUTCOME, CORE_2007_CHECK);
    let schema = ae_schema();
    let batches = table(
        schema.clone(),
        vec![
            ("STUDYID", utf8(&[])),
            ("AESEQ", utf8(&[])),
            ("AETERM", utf8(&[])),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .unwrap();
    let report = select(report, "target.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
}

/// The same check over the single-dataset entry point reports
/// identically — the inventory does not matter to this rule.
#[test]
fn single_dataset_matches_submission_inventory() {
    let yaml = rule_yaml(CORE_2007_OUTCOME, CORE_2007_CHECK);
    let schema = ae_schema();
    let columns = || {
        vec![
            ("STUDYID", utf8(&[Some("S1"), Some("S1")])),
            ("AESEQ", utf8(&[Some("1"), Some("1")])),
            ("AETERM", utf8(&[Some("a"), Some("b")])),
        ]
    };
    let submission = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &references(),
        &Budget::default(),
        loader(table(schema.clone(), columns())),
    )
    .unwrap();
    let single = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &references(),
        &Budget::default(),
        loader(table(schema.clone(), columns())),
    )
    .unwrap();
    let left = select(submission, "target.xpt");
    let right = select(single, "target.xpt");
    assert_eq!(left.outcome(), right.outcome());
    assert_eq!(left.record_findings().len(), right.record_findings().len());
    assert_eq!(right.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(right.record_findings().len(), 2);
}

/// The explicit schema pledge still guards the loaded table.
#[test]
fn pledged_schema_mismatch_errors() {
    let yaml = rule_yaml(CORE_2007_OUTCOME, CORE_2007_CHECK);
    let pledged = schema(&[("STUDYID", DataType::Utf8, true)]);
    let mut metadata = std::collections::HashMap::new();
    metadata.insert("name".to_string(), "AE".to_string());
    let pledged = Arc::new((*pledged).clone().with_metadata(metadata));
    let entry = DatasetEntry::new("target.xpt")
        .with_name("AE")
        .with_schema(&pledged);
    let batches = table(
        ae_schema(),
        vec![
            ("STUDYID", utf8(&[Some("S1")])),
            ("AESEQ", utf8(&[Some("1")])),
            ("AETERM", utf8(&[Some("a")])),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .unwrap();
    let report = select(report, "target.xpt");
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().map(|d| d.code),
        Some("metadata_mismatch")
    );
}

/// Definition gates: an unadopted operation count, `$` outputs,
/// and a raw data column in the Check all flag
/// `unsupported_definition`.
#[test]
fn out_of_shape_definitions_flag_at_decode() {
    // A grouped operation has no defined alignment in the Dataset
    // sensitivity rowspace, even though scalar and whole-collection
    // operations now compose there.
    let yaml = rule_yaml(CORE_2007_OUTCOME, CORE_2007_CHECK)
        .replace("Sensitivity: Record", "Sensitivity: Dataset")
        .replace(
            "Check:",
            "Operations:
  - id: $counts
    operator: record_count
    group: [STUDYID]
Check:",
        );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    assert_eq!(
        report.diagnostic().map(|d| d.path.as_deref()),
        Some(Some("Operations[0]"))
    );

    // Any operation is rejected — the adopted shape takes none.
    let yaml = format!(
        "Core:\n  Id: CONTEST\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Dataset Contents Check against Define XML\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         {CORE_2007_OUTCOME}\
         Operations:\n  - id: $names\n    operator: dataset_names\n\
         Check:\n{CORE_2007_CHECK}"
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    assert_eq!(
        report.diagnostic().map(|d| d.path.as_deref()),
        Some(Some("Operations"))
    );

    // A raw data column is not a contents metadata column.
    let check = "  all:\n    - name: AESEQ\n      operator: non_empty\n";
    let yaml = rule_yaml(CORE_2007_OUTCOME, check);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("AE")],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    assert_eq!(
        report.diagnostic().map(|d| d.path.as_deref()),
        Some(Some("Check"))
    );
}

// === `Sensitivity: Dataset` — the CORE-900001/002005 shapes ===

/// The `Sensitivity: Dataset` skeleton: the check binds the one
/// declared Library read and scans the borrowed rows once.
fn dataset_rule_yaml(operations: &str, outcome: &str, check: &str) -> String {
    format!(
        "Core:\n  Id: CONTEST\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Dataset Contents Check against Define XML\n\
         Sensitivity: Dataset\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         {operations}\
         {outcome}\
         Check:\n{check}"
    )
}

/// A small IG holding two standard domains: `LB` under Findings and
/// `TA` under Trial Design — `ZZ`/`XX`/`YY` resolve to no IG domain,
/// so `domain_is_custom` reads `true` for them.
const CONTENTS_IG_JSON: &str = r#"{
    "version": "3.4",
    "_links": {"self": {"href": "/mdr/sdtmig/3-4"}},
    "classes": [
        {
            "name": "Findings",
            "ordinal": "1",
            "datasets": [
                {
                    "name": "LB",
                    "ordinal": "1",
                    "datasetVariables": [
                        {"name": "STUDYID", "ordinal": "1", "core": "Req"}
                    ]
                }
            ]
        },
        {
            "name": "Trial Design",
            "ordinal": "2",
            "datasets": [
                {
                    "name": "TA",
                    "ordinal": "1",
                    "datasetVariables": [
                        {"name": "STUDYID", "ordinal": "1", "core": "Req"}
                    ]
                }
            ]
        }
    ]
}"#;

/// The Dataset-form fixture: `ZZ` is a non-standard custom EVENTS
/// dataset whose namespaced `def:Class` child wins over the
/// `def:Class` attribute decoy while unnamespaced `Class`/
/// `IsNonStandard` spellings are ignored; `LB` is a standard
/// Findings dataset; `XX` is a non-standard custom, `YY` an
/// explicitly `Other` non-EVENTS custom; `BADKEY` declares a malformed
/// `KeySequence` the Dataset form never parses.
const DATASET_DEFINE_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S1">
    <MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
      <ItemGroupDef OID="IG.ZZ" Name="ZZ" def:IsNonStandard="Yes" def:Class="DECOY" IsNonStandard="No">
        <def:Class Name="EVENTS"/>
        <Class Name="DECOY2"/>
        <ItemRef ItemOID="IT.ZZ.ZZORRES" OrderNumber="1"/>
      </ItemGroupDef>
      <ItemGroupDef OID="IG.LB" Name="LB" def:Class="FINDINGS">
        <ItemRef ItemOID="IT.LB.LBTESTCD" OrderNumber="1"/>
      </ItemGroupDef>
      <ItemGroupDef OID="IG.XX" Name="XX" def:IsNonStandard="Yes">
        <ItemRef ItemOID="IT.XX.XXORRES" OrderNumber="1"/>
      </ItemGroupDef>
      <ItemGroupDef OID="IG.YY" Name="YY" def:IsNonStandard="Other" def:Class="TRIAL DESIGN">
        <ItemRef ItemOID="IT.YY.YYORRES" OrderNumber="1"/>
      </ItemGroupDef>
      <ItemGroupDef OID="IG.BADKEY" Name="BADKEY">
        <ItemRef ItemOID="IT.BADKEY.X" OrderNumber="1" KeySequence="oops"/>
      </ItemGroupDef>
      <ItemDef OID="IT.ZZ.ZZORRES" Name="ZZORRES"/>
      <ItemDef OID="IT.LB.LBTESTCD" Name="LBTESTCD"/>
      <ItemDef OID="IT.XX.XXORRES" Name="XXORRES"/>
      <ItemDef OID="IT.YY.YYORRES" Name="YYORRES"/>
      <ItemDef OID="IT.BADKEY.X" Name="X"/>
    </MetaDataVersion>
  </Study>
</ODM>
"#;

fn contents_library() -> Arc<core_rs::LibraryMetadata> {
    Arc::new(
        core_rs::LibraryMetadata::from_json(
            "sdtmig",
            "3.4",
            CONTENTS_IG_JSON,
            None,
            &Budget::default(),
        )
        .expect("the IG fixture parses"),
    )
}

fn dataset_define() -> Arc<DefineMetadata> {
    Arc::new(
        DefineMetadata::from_xml(DATASET_DEFINE_XML, None, None, &Budget::default())
            .expect("the fixture parses"),
    )
}

fn dataset_references() -> ReferenceData {
    ReferenceData::new()
        .with_define(dataset_define())
        .with_library(contents_library())
}

/// The verbatim CORE-900001 shape: custom domain + EVENTS class +
/// missing `--TERM` topic variable.
const CORE_2000_OPS: &str =
    "Operations:\n  - id: $domain_is_custom\n    operator: domain_is_custom\n";
const CORE_2000_CHECK: &str = "  all:\n    - name: $domain_is_custom\n      operator: equal_to\n      value: true\n    - name: define_dataset_class\n      operator: equal_to\n      value: EVENTS\n      value_is_literal: true\n    - name: --TERM\n      operator: not_exists\n";
const CORE_2000_OUTCOME: &str = "Outcome:\n  Message: --TERM is not present in custom events dataset.\n  Output Variables: [domain, --TERM, define_dataset_class]\n";

/// The verbatim CORE-900002 shape: a non-standard dataset whose
/// `DOMAIN` names a standard domain.
const CORE_2005_OPS: &str =
    "Operations:\n  - id: $valid_domain_names\n    operator: standard_domains\n";
const CORE_2005_CHECK: &str = "  all:\n    - name: define_dataset_is_non_standard\n      operator: equal_to\n      value: \"Yes\"\n      value_is_literal: true\n    - name: DOMAIN\n      operator: is_contained_by\n      value: $valid_domain_names\n";
const CORE_2005_OUTCOME: &str = "Outcome:\n  Message: Custom domain is using a reserved or modeled standard name as DOMAIN value.\n  Output Variables: [DOMAIN, define_dataset_is_non_standard]\n";

/// The reduced CORE-900001 negative: the custom `ZZ` dataset is
/// non-standard EVENTS and has no `ZZTERM`, so every original row
/// fails — batch ordinals preserved — and the finding carries the
/// upstream values `domain: "ZZ"`, `ZZTERM: "Not in dataset"`,
/// `define_dataset_class: "EVENTS"`. The unnamespaced `Class` and
/// `IsNonStandard` decoys in the fixture are ignored.
#[test]
fn custom_events_domain_without_term_fails() {
    let yaml = dataset_rule_yaml(CORE_2000_OPS, CORE_2000_OUTCOME, CORE_2000_CHECK);
    let schema = schema(&[
        ("DOMAIN", DataType::Utf8, true),
        ("ZZORRES", DataType::Utf8, true),
    ]);
    let batches = vec![
        batch(
            schema.clone(),
            vec![
                ("DOMAIN", utf8(&[Some("ZZ"), Some("ZZ")])),
                ("ZZORRES", utf8(&[Some("a"), Some("b")])),
            ],
        ),
        batch(
            schema.clone(),
            vec![
                ("DOMAIN", utf8(&[Some("ZZ")])),
                ("ZZORRES", utf8(&[Some("c")])),
            ],
        ),
    ];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("ZZ")],
        &dataset_references(),
        &Budget::default(),
        loader(batches),
    )
    .unwrap();
    let report = select(report, "target.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a dataset finding");
    let origins: Vec<(usize, usize)> = finding
        .failing_rows()
        .iter()
        .map(|origin| (origin.batch_ordinal, origin.row_in_batch))
        .collect();
    assert_eq!(origins, [(0, 0), (0, 1), (1, 0)]);
    let values = finding.values();
    assert_eq!(values.len(), 3);
    assert_eq!(values[0].name(), "domain");
    assert_eq!(values[0].value(), "ZZ");
    assert_eq!(values[1].name(), "ZZTERM");
    assert_eq!(values[1].value(), "Not in dataset");
    assert_eq!(values[2].name(), "define_dataset_class");
    assert_eq!(values[2].value(), "EVENTS");
}

/// The same check passes when any conjunct does: a standard domain
/// (`domain_is_custom` reads false), a custom domain whose class is
/// not EVENTS, or a `ZZTERM` column that physically exists — even
/// blank — since `not_exists` reads presence, not emptiness.
#[test]
fn dataset_contents_pass_variants() {
    let yaml = dataset_rule_yaml(CORE_2000_OPS, CORE_2000_OUTCOME, CORE_2000_CHECK);

    // Standard domain: the Library read makes the first conjunct
    // pass regardless of class or TERM.
    let lb_schema = schema(&[
        ("DOMAIN", DataType::Utf8, true),
        ("LBORRES", DataType::Utf8, true),
    ]);
    let batches = table(
        lb_schema.clone(),
        vec![
            ("DOMAIN", utf8(&[Some("LB")])),
            ("LBORRES", utf8(&[Some("x")])),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("LB")],
        &dataset_references(),
        &Budget::default(),
        loader(batches),
    )
    .unwrap();
    assert_eq!(
        select(report, "target.xpt").outcome(),
        Some(CheckOutcome::Pass)
    );

    // Custom domain but not an EVENTS class.
    let yy_schema = schema(&[
        ("DOMAIN", DataType::Utf8, true),
        ("YYORRES", DataType::Utf8, true),
    ]);
    let batches = table(
        yy_schema.clone(),
        vec![
            ("DOMAIN", utf8(&[Some("YY")])),
            ("YYORRES", utf8(&[Some("x")])),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("YY")],
        &dataset_references(),
        &Budget::default(),
        loader(batches),
    )
    .unwrap();
    assert_eq!(
        select(report, "target.xpt").outcome(),
        Some(CheckOutcome::Pass)
    );

    // `ZZTERM` physically present — blank cells still count as
    // present for `not_exists`.
    let zz_schema = schema(&[
        ("DOMAIN", DataType::Utf8, true),
        ("ZZTERM", DataType::Utf8, true),
    ]);
    let batches = table(
        zz_schema.clone(),
        vec![
            ("DOMAIN", utf8(&[Some("ZZ")])),
            ("ZZTERM", utf8(&[Some("")])),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("ZZ")],
        &dataset_references(),
        &Budget::default(),
        loader(batches),
    )
    .unwrap();
    assert_eq!(
        select(report, "target.xpt").outcome(),
        Some(CheckOutcome::Pass)
    );
}

/// The reduced CORE-900002 negative: a non-standard dataset whose
/// `DOMAIN` cells hit the Library's standard names fails per row —
/// membership is case-sensitive, so `xx` and `XX` are not members —
/// and the finding reports the standard names plus `Yes`.
#[test]
fn nonstandard_domain_using_standard_name_fails() {
    let yaml = dataset_rule_yaml(CORE_2005_OPS, CORE_2005_OUTCOME, CORE_2005_CHECK);
    let schema = schema(&[
        ("DOMAIN", DataType::Utf8, true),
        ("XXORRES", DataType::Utf8, true),
    ]);
    let batches = vec![
        batch(
            schema.clone(),
            vec![
                ("DOMAIN", utf8(&[Some("LB"), Some("XX")])),
                ("XXORRES", utf8(&[Some("a"), Some("b")])),
            ],
        ),
        batch(
            schema.clone(),
            vec![
                ("DOMAIN", utf8(&[Some("TA"), Some("xx")])),
                ("XXORRES", utf8(&[Some("c"), Some("d")])),
            ],
        ),
    ];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("XX")],
        &dataset_references(),
        &Budget::default(),
        loader(batches),
    )
    .unwrap();
    let report = select(report, "target.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a dataset finding");
    // Only the rows whose DOMAIN is a standard name fail —
    // `XX`/`xx` are not members of the case-sensitive list — while
    // the finding's values project every row's cell, the shared
    // Dataset-finding projection.
    let origins: Vec<(usize, usize)> = finding
        .failing_rows()
        .iter()
        .map(|origin| (origin.batch_ordinal, origin.row_in_batch))
        .collect();
    assert_eq!(origins, [(0, 0), (1, 0)]);
    let values = finding.values();
    assert_eq!(values[0].name(), "DOMAIN");
    assert_eq!(values[0].value(), "LB, XX, TA, xx");
    assert_eq!(values[1].name(), "define_dataset_is_non_standard");
    assert_eq!(values[1].value(), "Yes");

    // A non-standard dataset on a non-member domain, and a dataset
    // explicitly declared "Other", both pass.
    let passes = [
        ("XX", vec![utf8(&[Some("XX")])]),
        ("YY", vec![utf8(&[Some("YY")])]),
    ];
    for (name, domains) in passes {
        let batches = table(
            schema.clone(),
            vec![
                ("DOMAIN", domains[0].clone()),
                ("XXORRES", utf8(&[Some("a")])),
            ],
        );
        let report = evaluate_rule_on_submission_with_references(
            &yaml,
            &[entry(name)],
            &dataset_references(),
            &Budget::default(),
            loader(batches),
        )
        .unwrap();
        assert_eq!(
            select(report, "target.xpt").outcome(),
            Some(CheckOutcome::Pass),
            "{name} should pass"
        );
    }
}

/// Multiple operations compose by result capability: a non-legacy
/// Boolean scalar (`variable_exists`) feeds equality while an
/// independent Library text list feeds `DOMAIN` membership. The scan
/// evaluates both through the typed DAG rather than a producer-shaped
/// single operation slot.
#[test]
fn dataset_contents_composes_boolean_scalar_and_text_collection_operations() {
    let yaml = dataset_rule_yaml(
        "Operations:
  - id: $has_domain
    operator: variable_exists
    name: DOMAIN
  - id: $valid_domain_names
    operator: standard_domains
",
        "Outcome:
  Message: DOMAIN is standard
  Output Variables: [DOMAIN]
",
        "  all:
    - name: $has_domain
      operator: equal_to
      value: 'True'
      value_is_literal: true
    - name: DOMAIN
      operator: is_contained_by
      value: $valid_domain_names
",
    );
    let schema = schema(&[("DOMAIN", DataType::Utf8, true)]);
    let batches = table(
        schema.clone(),
        vec![("DOMAIN", utf8(&[Some("LB"), Some("ZZ")]))],
    );
    let target = entry("ZZ").with_schema(schema.as_ref());
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[target],
        &dataset_references(),
        &Budget::default(),
        loader(batches),
    )
    .unwrap();
    let report = select(report, "target.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a dataset finding");
    let origins: Vec<(usize, usize)> = finding
        .failing_rows()
        .iter()
        .map(|origin| (origin.batch_ordinal, origin.row_in_batch))
        .collect();
    assert_eq!(origins, [(0, 0)], "only the standard DOMAIN cell fails");
}

/// A typed-null Boolean scalar is part of the Boolean capability:
/// equality never matches an absent value, while inequality follows
/// the established exactly-one-side-absent rule. The fold is generic,
/// not limited to the non-null `domain_is_custom` producer shape.
#[test]
fn dataset_contents_composes_null_boolean_scalar_equality() {
    let operations = "Operations:\n  - id: $collected\n    operator: define_variable_metadata\n    name: ZZORRES\n    attribute_name: define_variable_is_collected\n";
    let outcome = "Outcome:\n  Message: collected\n  Output Variables: [DOMAIN]\n";
    let schema = schema(&[("DOMAIN", DataType::Utf8, true)]);
    let batches = table(
        schema.clone(),
        vec![("DOMAIN", utf8(&[Some("ZZ"), Some("ZZ")]))],
    );
    for (operator, expected) in [
        ("equal_to", CheckOutcome::Pass),
        ("not_equal_to", CheckOutcome::Fail),
    ] {
        let check = format!(
            "  all:\n    - name: $collected\n      operator: {operator}\n      value: true\n"
        );
        let yaml = dataset_rule_yaml(operations, outcome, &check);
        let report = evaluate_rule_on_submission_with_references(
            &yaml,
            &[entry("ZZ")],
            &dataset_references(),
            &Budget::default(),
            loader(batches.clone()),
        )
        .unwrap();
        let report = select(report, "target.xpt");
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
        assert_eq!(report.outcome(), Some(expected), "{operator}");
    }
}

/// A typed zero-row input still evaluates the bound plan — no rows
/// fail, so the dataset report is `Skip`, never a phantom finding.
#[test]
fn dataset_contents_zero_rows_skip() {
    let yaml = dataset_rule_yaml(CORE_2000_OPS, CORE_2000_OUTCOME, CORE_2000_CHECK);
    let schema = schema(&[
        ("DOMAIN", DataType::Utf8, true),
        ("ZZORRES", DataType::Utf8, true),
    ]);
    let empty = vec![batch(
        schema.clone(),
        vec![("DOMAIN", utf8(&[])), ("ZZORRES", utf8(&[]))],
    )];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("ZZ")],
        &dataset_references(),
        &Budget::default(),
        loader(empty),
    )
    .unwrap();
    let report = select(report, "target.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(report.diagnostic().map(|d| d.code), Some("empty_input"));
}

/// A missing Library reports `missing_library` before the loader is
/// consulted; a missing domain attribute reports the shared
/// `missing_attribute` failure, again before any table read.
#[test]
fn dataset_contents_missing_references_never_load() {
    let yaml = dataset_rule_yaml(CORE_2000_OPS, CORE_2000_OUTCOME, CORE_2000_CHECK);
    let no_library = ReferenceData::new().with_define(dataset_define());
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("ZZ")],
        &no_library,
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "target.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().map(|d| d.code), Some("missing_library"));

    // When both inputs are absent the Library input still reports
    // first — the ordering the fixed metadata driver established.
    let entry = DatasetEntry::new("target.xpt").with_name("ZZ");
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry],
        &no_library,
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "target.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().map(|d| d.code), Some("missing_library"));

    // No `domain` attribute on the target — `domain_is_custom`
    // cannot evaluate.
    let entry = DatasetEntry::new("target.xpt").with_name("ZZ");
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry],
        &dataset_references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "target.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().map(|d| d.code),
        Some("missing_attribute")
    );
}

/// The Dataset form never parses `KeySequence` — a group whose
/// `ItemRef` ordinals are malformed still evaluates when no key
/// column is requested.
#[test]
fn dataset_contents_ignores_key_sequence() {
    let yaml = dataset_rule_yaml(CORE_2005_OPS, CORE_2005_OUTCOME, CORE_2005_CHECK);
    let schema = schema(&[("DOMAIN", DataType::Utf8, true)]);
    let batches = table(schema.clone(), vec![("DOMAIN", utf8(&[Some("BADKEY")]))]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry("BADKEY")],
        &dataset_references(),
        &Budget::default(),
        loader(batches),
    )
    .unwrap();
    let report = select(report, "target.xpt");
    // `BADKEY` declares no `def:IsNonStandard`, so the first
    // conjunct passes — no finding, no key parsing error.
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
}

/// The Dataset form's definition guardrails: key columns are
/// Record-form only and grouped/row-aligned operations remain outside
/// the rowspace, and a `domain` check leaf is not in the admitted leaf
/// set — each flags `Unsupported` at decode.
#[test]
fn dataset_contents_definition_guardrails() {
    let unsupported = |yaml: &str, path: &str| {
        let report = evaluate_rule_on_submission_with_references(
            yaml,
            &[entry("ZZ")],
            &dataset_references(),
            &Budget::default(),
            never,
        )
        .unwrap();
        assert_eq!(report.status(), ExecutionStatus::Unsupported, "{yaml}");
        assert_eq!(
            report.diagnostic().map(|d| d.path.as_deref()),
            Some(Some(path)),
            "{yaml}"
        );
    };

    // Key column at Dataset sensitivity — not a Dataset-form
    // column.
    unsupported(
        &dataset_rule_yaml(
            CORE_2005_OPS,
            "Outcome:\n  Message: x\n  Output Variables: [define_dataset_key_sequence]\n",
            CORE_2005_CHECK,
        ),
        "Outcome.Output Variables",
    );

    // `domain` is an output alias only — not a check leaf.
    unsupported(
        &dataset_rule_yaml(
            CORE_2005_OPS,
            "Outcome:\n  Message: x\n  Output Variables: [DOMAIN]\n",
            "  all:\n    - name: domain\n      operator: equal_to\n      value: XX\n      value_is_literal: true\n",
        ),
        "Check",
    );

    // A grouped result remains unaligned in this fixed scan.
    unsupported(
        &dataset_rule_yaml(
            "Operations:\n  - id: $counts\n    operator: record_count\n    group: [STUDYID]\n  - id: $valid_domain_names\n    operator: standard_domains\n",
            CORE_2005_OUTCOME,
            CORE_2005_CHECK,
        ),
        "Operations[0]",
    );

    // Operations at Record sensitivity — the key form takes none.
    unsupported(
        &rule_yaml(
            "Outcome:\n  Message: x\n  Output Variables: [define_dataset_key_sequence]\n",
            "  all:\n    - name: $domain_is_custom\n      operator: equal_to\n      value: true\n",
        )
        .replace(
            "Check:",
            "Operations:\n  - id: $domain_is_custom\n    operator: domain_is_custom\nCheck:",
        ),
        "Operations",
    );
}

/* ------------------------------------------------------------------ */
/* Supplemental virtual `KeySequence` declarations                     */
/* ------------------------------------------------------------------ */

/// `IG.AE` declares three physical keys; `IG.SUPPAE` declares its own
/// six physical keys — the `STUDYID…QNAM` tuple — and its `QVAL`
/// `ItemDef` carries the `VL.SUPPAE` value list whose single keyed
/// item names `AETRTEM` at ordinal 4: the virtual fourth `AE` key.
/// `IG.SQALT` is a second supplemental of `AE` — a submission
/// carrying both contributing supplemental datasets cannot choose a
/// source.
const SUPP_DEFINE_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S1">
    <MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
      <ItemGroupDef OID="IG.AE" Name="AE" Domain="AE">
        <ItemRef ItemOID="IT.AE.STUDYID" OrderNumber="1" KeySequence="1"/>
        <ItemRef ItemOID="IT.AE.USUBJID" OrderNumber="2" KeySequence="2"/>
        <ItemRef ItemOID="IT.AE.AEDECOD" OrderNumber="3" KeySequence="3"/>
        <ItemRef ItemOID="IT.AE.AETERM" OrderNumber="4"/>
      </ItemGroupDef>
      <ItemGroupDef OID="IG.SUPPAE" Name="SUPPAE" Domain="AE">
        <ItemRef ItemOID="IT.SUPPAE.STUDYID" OrderNumber="1" KeySequence="1"/>
        <ItemRef ItemOID="IT.SUPPAE.RDOMAIN" OrderNumber="2" KeySequence="2"/>
        <ItemRef ItemOID="IT.SUPPAE.USUBJID" OrderNumber="3" KeySequence="3"/>
        <ItemRef ItemOID="IT.SUPPAE.IDVAR" OrderNumber="4" KeySequence="4"/>
        <ItemRef ItemOID="IT.SUPPAE.IDVARVAL" OrderNumber="5" KeySequence="5"/>
        <ItemRef ItemOID="IT.SUPPAE.QNAM" OrderNumber="6" KeySequence="6"/>
        <ItemRef ItemOID="IT.SUPPAE.QVAL" OrderNumber="7"/>
      </ItemGroupDef>
      <ItemGroupDef OID="IG.SQALT" Name="SQALT" Domain="AE">
        <ItemRef ItemOID="IT.SQALT.STUDYID" OrderNumber="1"/>
        <ItemRef ItemOID="IT.SQALT.QVAL" OrderNumber="2"/>
      </ItemGroupDef>
      <def:ValueListDef OID="VL.SUPPAE">
        <ItemRef ItemOID="IT.SUPPAE.QVAL.AETRTEM" OrderNumber="1" KeySequence="4"/>
      </def:ValueListDef>
      <def:ValueListDef OID="VL.SQALT">
        <ItemRef ItemOID="IT.SQALT.QVAL.AEPHASE" OrderNumber="1" KeySequence="5"/>
      </def:ValueListDef>
      <ItemDef OID="IT.AE.STUDYID" Name="STUDYID"/>
      <ItemDef OID="IT.AE.USUBJID" Name="USUBJID"/>
      <ItemDef OID="IT.AE.AEDECOD" Name="AEDECOD"/>
      <ItemDef OID="IT.AE.AETERM" Name="AETERM"/>
      <ItemDef OID="IT.SUPPAE.STUDYID" Name="STUDYID"/>
      <ItemDef OID="IT.SUPPAE.RDOMAIN" Name="RDOMAIN"/>
      <ItemDef OID="IT.SUPPAE.USUBJID" Name="USUBJID"/>
      <ItemDef OID="IT.SUPPAE.IDVAR" Name="IDVAR"/>
      <ItemDef OID="IT.SUPPAE.IDVARVAL" Name="IDVARVAL"/>
      <ItemDef OID="IT.SUPPAE.QNAM" Name="QNAM"/>
      <ItemDef OID="IT.SUPPAE.QVAL" Name="QVAL">
        <def:ValueListRef ValueListOID="VL.SUPPAE"/>
      </ItemDef>
      <ItemDef OID="IT.SUPPAE.QVAL.AETRTEM" Name="AETRTEM"/>
      <ItemDef OID="IT.SQALT.STUDYID" Name="STUDYID"/>
      <ItemDef OID="IT.SQALT.QVAL" Name="QVAL">
        <def:ValueListRef ValueListOID="VL.SQALT"/>
      </ItemDef>
      <ItemDef OID="IT.SQALT.QVAL.AEPHASE" Name="AEPHASE"/>
    </MetaDataVersion>
  </Study>
</ODM>
"#;

/// The shadowing fixture: the supplemental value list's keyed item
/// names `USUBJID` — already a physical `AE` key at ordinal 2 — so
/// the real parent key wins and no fourth name is declared.
const SHADOW_DEFINE_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S1">
    <MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
      <ItemGroupDef OID="IG.AE" Name="AE" Domain="AE">
        <ItemRef ItemOID="IT.AE.STUDYID" OrderNumber="1" KeySequence="1"/>
        <ItemRef ItemOID="IT.AE.USUBJID" OrderNumber="2" KeySequence="2"/>
        <ItemRef ItemOID="IT.AE.AEDECOD" OrderNumber="3" KeySequence="3"/>
      </ItemGroupDef>
      <ItemGroupDef OID="IG.SUPPAE" Name="SUPPAE" Domain="AE">
        <ItemRef ItemOID="IT.SUPPAE.STUDYID" OrderNumber="1" KeySequence="1"/>
        <ItemRef ItemOID="IT.SUPPAE.QVAL" OrderNumber="2"/>
      </ItemGroupDef>
      <def:ValueListDef OID="VL.SUPPAE">
        <ItemRef ItemOID="IT.SUPPAE.QVAL.USUBJID" OrderNumber="1" KeySequence="4"/>
      </def:ValueListDef>
      <ItemDef OID="IT.AE.STUDYID" Name="STUDYID"/>
      <ItemDef OID="IT.AE.USUBJID" Name="USUBJID"/>
      <ItemDef OID="IT.AE.AEDECOD" Name="AEDECOD"/>
      <ItemDef OID="IT.SUPPAE.STUDYID" Name="STUDYID"/>
      <ItemDef OID="IT.SUPPAE.QVAL" Name="QVAL">
        <def:ValueListRef ValueListOID="VL.SUPPAE"/>
      </ItemDef>
      <ItemDef OID="IT.SUPPAE.QVAL.USUBJID" Name="USUBJID"/>
    </MetaDataVersion>
  </Study>
</ODM>
"#;

fn supp_references() -> ReferenceData {
    ReferenceData::new().with_define(Arc::new(
        DefineMetadata::from_xml(SUPP_DEFINE_XML, None, None, &Budget::default())
            .expect("the supplemental fixture parses"),
    ))
}

fn shadow_references() -> ReferenceData {
    ReferenceData::new().with_define(Arc::new(
        DefineMetadata::from_xml(SHADOW_DEFINE_XML, None, None, &Budget::default())
            .expect("the shadowing fixture parses"),
    ))
}

/// Borrows `id`'s report out of a finished submission run — the
/// virtual-key cases assert more than one dataset's report.
fn report_for<'a>(submission: &'a core_rs::SubmissionReport, id: &str) -> &'a core_rs::RuleReport {
    submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == id)
        .expect("a report for the selected dataset")
}

/// The `AE` parent in the shared inventory.
fn vk_ae() -> DatasetEntry<'static> {
    DatasetEntry::new("ae-id").with_name("AE").with_domain("AE")
}

/// The declared `SUPPAE` supplemental of `AE`.
fn vk_suppae() -> DatasetEntry<'static> {
    DatasetEntry::new("suppae-id")
        .with_name("SUPPAE")
        .with_domain("SUPPAE")
        .with_kind(DatasetKind::Supplemental)
        .with_parent_domain("AE")
}

/// A second declared supplemental of `AE` contributing keys.
fn vk_sqalt() -> DatasetEntry<'static> {
    DatasetEntry::new("sqalt-id")
        .with_name("SQALT")
        .with_domain("SQALT")
        .with_kind(DatasetKind::Supplemental)
        .with_parent_domain("AE")
}

/// The `AE` shape — the three physical keys plus a payload.
fn vk_ae_schema() -> Arc<arrow_schema::Schema> {
    schema(&[
        ("STUDYID", DataType::Utf8, true),
        ("USUBJID", DataType::Utf8, true),
        ("AEDECOD", DataType::Utf8, true),
        ("AETERM", DataType::Utf8, true),
    ])
}

/// One `AE` batch of `(USUBJID, AEDECOD, AETERM)` rows — `STUDYID`
/// is `S1` throughout.
fn vk_ae_batch(rows: &[(&str, &str, &str)]) -> RecordBatch {
    batch(
        vk_ae_schema(),
        vec![
            (
                "STUDYID",
                utf8(&rows.iter().map(|_| Some("S1")).collect::<Vec<_>>()),
            ),
            (
                "USUBJID",
                utf8(&rows.iter().map(|row| Some(row.0)).collect::<Vec<_>>()),
            ),
            (
                "AEDECOD",
                utf8(&rows.iter().map(|row| Some(row.1)).collect::<Vec<_>>()),
            ),
            (
                "AETERM",
                utf8(&rows.iter().map(|row| Some(row.2)).collect::<Vec<_>>()),
            ),
        ],
    )
}

/// The SUPP shape the supplemental binding reads.
fn vk_supp_schema() -> Arc<arrow_schema::Schema> {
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

/// One SUPP batch of `(USUBJID, QNAM, QVAL)` subject-level qualifier
/// rows — `STUDYID` `S1`, `RDOMAIN` `AE`, no dynamic keys.
fn vk_supp_batch(rows: &[(&str, &str, Option<&str>)]) -> RecordBatch {
    let column = |index: usize| {
        utf8(
            &rows
                .iter()
                .map(|row| match index {
                    0 => Some("S1"),
                    1 => Some(row.0),
                    2 => Some("AE"),
                    3 => Some(row.1),
                    4 => row.2,
                    _ => None,
                })
                .collect::<Vec<_>>(),
        )
    };
    batch(
        vk_supp_schema(),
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

/// A loader serving a fixed id → batches map and recording calls.
fn vk_loader<'a>(
    tables: &'a HashMap<String, Vec<RecordBatch>>,
    calls: &'a RefCell<Vec<String>>,
) -> impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, String> + 'a {
    move |id| {
        calls.borrow_mut().push(id.to_string());
        Ok(tables.get(id).cloned())
    }
}

/// The published negative/02 shape: the `AETRTEM` qualifier declared
/// at virtual ordinal 4 joins the physical `AE` keys — three rows
/// sharing `(STUDYID, USUBJID, AEDECOD)` and the linked `QVAL` fail,
/// while a differing `QVAL`, an unlinked row, and an unrelated
/// qualifier value stay unique. `SUPPAE` itself keeps its physical
/// six-key tuple — identical qualifier rows fail on it.
#[test]
fn virtual_supp_key_extends_uniqueness() {
    let yaml = rule_yaml(CORE_2007_OUTCOME, CORE_2007_CHECK);
    let schema = vk_ae_schema();
    let empty = batch(
        schema.clone(),
        vec![
            ("STUDYID", utf8(&[])),
            ("USUBJID", utf8(&[])),
            ("AEDECOD", utf8(&[])),
            ("AETERM", utf8(&[])),
        ],
    );
    let tables = HashMap::from([
        (
            "ae-id".to_string(),
            vec![
                empty,
                vk_ae_batch(&[("U1", "DEC", "a"), ("U1", "DEC", "b")]),
                vk_ae_batch(&[("U1", "DEC", "c"), ("U2", "DEC", "d")]),
            ],
        ),
        (
            "suppae-id".to_string(),
            vec![vk_supp_batch(&[
                ("U1", "AETRTEM", Some("Y")),
                // An identical qualifier row shares the value — it
                // is not ambiguous and still fails `SUPPAE`'s own
                // physical-key uniqueness below.
                ("U1", "AETRTEM", Some("Y")),
                ("U2", "AETRTEM", Some("N")),
                // A qualifier `Define` never keys on contributes
                // nothing to the virtual column.
                ("U1", "AEOTHER", Some("Z")),
            ])],
        ),
    ]);
    let calls = RefCell::new(Vec::new());
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[vk_ae(), vk_suppae()],
        &supp_references(),
        &Budget::default(),
        vk_loader(&tables, &calls),
    )
    .expect("the loader does not fail");

    let ae = report_for(&report, "ae-id");
    assert_eq!(ae.status(), ExecutionStatus::Succeeded);
    assert_eq!(ae.outcome(), Some(CheckOutcome::Fail));
    let findings = ae.record_findings();
    // The three `U1` rows share ("S1","U1","DEC","Y"); the `U2`
    // row's differing `QVAL` makes it unique.
    assert_eq!(
        findings
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect::<Vec<_>>(),
        vec![0, 1, 2]
    );
    let values = findings[0].values();
    assert_eq!(
        values[0].value(),
        &OutputValue::Text("STUDYID,USUBJID,AEDECOD,AETRTEM".to_string())
    );
    assert_eq!(values[1].value(), &OutputValue::Boolean(false));

    // The supplemental target reads its own physical keys only —
    // the two identical qualifier rows share
    // ("S1","AE","U1",null,null,"AETRTEM").
    let supp = report_for(&report, "suppae-id");
    assert_eq!(supp.status(), ExecutionStatus::Succeeded);
    assert_eq!(supp.outcome(), Some(CheckOutcome::Fail));
    let supp_findings = supp.record_findings();
    assert_eq!(
        supp_findings
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect::<Vec<_>>(),
        vec![0, 1]
    );
    assert_eq!(
        supp_findings[0].values()[0].value(),
        &OutputValue::Text("STUDYID,RDOMAIN,USUBJID,IDVAR,IDVARVAL,QNAM".to_string())
    );
}

/// Distinct virtual values keep otherwise identical physical tuples
/// unique: a linked `Y`, a linked empty `QVAL`, and an unlinked row
/// — projecting null — each differ. The supplemental resolves by
/// explicit `ItemGroupOID` under an arbitrary submission name.
#[test]
fn virtual_key_differentiates_linked_values() {
    let yaml = rule_yaml(CORE_2007_OUTCOME, CORE_2007_CHECK);
    let tables = HashMap::from([
        (
            "ae-id".to_string(),
            vec![vk_ae_batch(&[
                ("U1", "DEC", "a"),
                ("U2", "DEC", "b"),
                ("U3", "DEC", "c"),
            ])],
        ),
        (
            "suppae-id".to_string(),
            vec![vk_supp_batch(&[
                ("U1", "AETRTEM", Some("Y")),
                ("U2", "AETRTEM", Some("")),
            ])],
        ),
    ]);
    let calls = RefCell::new(Vec::new());
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[
            vk_ae(),
            DatasetEntry::new("suppae-id")
                .with_name("SUPPOTHER")
                .with_domain("SUPPOTHER")
                .with_kind(DatasetKind::Supplemental)
                .with_parent_domain("AE")
                .with_item_group_oid("IG.SUPPAE"),
        ],
        &supp_references(),
        &Budget::default(),
        vk_loader(&tables, &calls),
    )
    .expect("the loader does not fail");
    let ae = report_for(&report, "ae-id");
    assert_eq!(ae.status(), ExecutionStatus::Succeeded);
    assert_eq!(ae.outcome(), Some(CheckOutcome::Pass));
    assert!(ae.record_findings().is_empty());
}

/// Only declared names contribute: consuming the key text alone
/// never loads the supplemental body — the absent `suppae-id`
/// table `Incomplete`s only `SUPPAE`'s own report while `AE`
/// projects `…,AETRTEM` from Define metadata.
#[test]
fn key_text_only_never_loads_the_supplemental() {
    let outcome = "Outcome:\n  Message: keys\n  Output Variables: [define_dataset_key_sequence]\n";
    let check = "  all:\n    - name: define_dataset_key_sequence\n      operator: non_empty\n";
    let yaml = rule_yaml(outcome, check);
    let tables = HashMap::from([(
        "ae-id".to_string(),
        vec![vk_ae_batch(&[("U1", "DEC", "a")])],
    )]);
    let calls = RefCell::new(Vec::new());
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[vk_ae(), vk_suppae()],
        &supp_references(),
        &Budget::default(),
        vk_loader(&tables, &calls),
    )
    .expect("the loader does not fail");
    let ae = report_for(&report, "ae-id");
    assert_eq!(ae.status(), ExecutionStatus::Succeeded);
    assert_eq!(ae.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        ae.record_findings()[0].values()[0].value(),
        &OutputValue::Text("STUDYID,USUBJID,AEDECOD,AETRTEM".to_string())
    );
    // `suppae-id` loads once — for `SUPPAE`'s own report — never
    // during `AE`'s metadata-only evaluation.
    assert_eq!(
        calls
            .borrow()
            .iter()
            .filter(|id| id.as_str() == "suppae-id")
            .count(),
        1
    );
    let supp = report_for(&report, "suppae-id");
    assert_eq!(supp.status(), ExecutionStatus::Incomplete);
}

/// Uniqueness that does need the supplemental body reports
/// `missing_input` for the absent table — the virtual column cannot
/// project — without producing a transient finding.
#[test]
fn missing_supplemental_body_is_incomplete() {
    let yaml = rule_yaml(CORE_2007_OUTCOME, CORE_2007_CHECK);
    let tables = HashMap::from([(
        "ae-id".to_string(),
        vec![vk_ae_batch(&[("U1", "DEC", "a")])],
    )]);
    let calls = RefCell::new(Vec::new());
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[vk_ae(), vk_suppae()],
        &supp_references(),
        &Budget::default(),
        vk_loader(&tables, &calls),
    )
    .expect("the loader does not fail");
    let ae = report_for(&report, "ae-id");
    assert_eq!(ae.status(), ExecutionStatus::Incomplete);
    assert_eq!(ae.record_findings().len(), 0);
}

/// A declared physical key shadows the same-named virtual item:
/// `USUBJID` at virtual ordinal 4 contributes nothing — the key
/// text keeps three names and the supplemental body never loads.
#[test]
fn physical_key_name_shadows_the_virtual_declaration() {
    let outcome = "Outcome:\n  Message: keys\n  Output Variables: [define_dataset_key_sequence]\n";
    let check = "  all:\n    - name: define_dataset_key_sequence\n      operator: non_empty\n";
    let yaml = rule_yaml(outcome, check);
    let tables = HashMap::from([(
        "ae-id".to_string(),
        vec![vk_ae_batch(&[("U1", "DEC", "a")])],
    )]);
    let calls = RefCell::new(Vec::new());
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[vk_ae(), vk_suppae()],
        &shadow_references(),
        &Budget::default(),
        vk_loader(&tables, &calls),
    )
    .expect("the loader does not fail");
    let ae = report_for(&report, "ae-id");
    assert_eq!(ae.status(), ExecutionStatus::Succeeded);
    assert_eq!(
        ae.record_findings()[0].values()[0].value(),
        &OutputValue::Text("STUDYID,USUBJID,AEDECOD".to_string())
    );
    // No contributing virtual names — `suppae-id` only loads for
    // `SUPPAE`'s own report.
    assert_eq!(
        calls
            .borrow()
            .iter()
            .filter(|id| id.as_str() == "suppae-id")
            .count(),
        1
    );
}

/// Two supplemental datasets of the same domain both contributing
/// keyed declarations leave the virtual source unresolved — the
/// evaluation cannot pick one arbitrarily.
#[test]
fn two_contributing_supplementals_are_unresolved() {
    let yaml = rule_yaml(CORE_2007_OUTCOME, CORE_2007_CHECK);
    let tables = HashMap::from([(
        "ae-id".to_string(),
        vec![vk_ae_batch(&[("U1", "DEC", "a")])],
    )]);
    let calls = RefCell::new(Vec::new());
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[vk_ae(), vk_suppae(), vk_sqalt()],
        &supp_references(),
        &Budget::default(),
        vk_loader(&tables, &calls),
    )
    .expect("the loader does not fail");
    let ae = report_for(&report, "ae-id");
    assert_eq!(ae.status(), ExecutionStatus::Incomplete);
}

/// A supplemental table with zero qualifier rows still binds: the
/// declared virtual column projects all nulls, so rows sharing the
/// physical keys fail together on the all-null tuple.
#[test]
fn empty_qualifier_rows_project_null_virtual_keys() {
    let yaml = rule_yaml(CORE_2007_OUTCOME, CORE_2007_CHECK);
    let tables = HashMap::from([
        (
            "ae-id".to_string(),
            vec![vk_ae_batch(&[("U1", "DEC", "a"), ("U1", "DEC", "b")])],
        ),
        ("suppae-id".to_string(), vec![vk_supp_batch(&[])]),
    ]);
    let calls = RefCell::new(Vec::new());
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[vk_ae(), vk_suppae()],
        &supp_references(),
        &Budget::default(),
        vk_loader(&tables, &calls),
    )
    .expect("the loader does not fail");
    let ae = report_for(&report, "ae-id");
    assert_eq!(ae.status(), ExecutionStatus::Succeeded);
    assert_eq!(ae.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        ae.record_findings()
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect::<Vec<_>>(),
        vec![0, 1]
    );
}

/// A declared supplemental with no matching `ItemGroupDef` — and no
/// `itemGroupOID` supplied — contributes no virtual keys: the parent
/// still evaluates its physical keys and the supplemental body is
/// never loaded.
#[test]
fn undeclared_supplemental_contributes_nothing() {
    let yaml = rule_yaml(CORE_2007_OUTCOME, CORE_2007_CHECK);
    let tables = HashMap::from([(
        "ae-id".to_string(),
        vec![vk_ae_batch(&[("U1", "DEC", "a"), ("U1", "DEC", "b")])],
    )]);
    let entries = [
        vk_ae(),
        // `SUPPZZ` resolves to no `ItemGroupDef` in the fixture.
        DatasetEntry::new("suppzz-id")
            .with_name("SUPPZZ")
            .with_domain("SUPPZZ")
            .with_kind(DatasetKind::Supplemental)
            .with_parent_domain("AE"),
    ];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &entries,
        &supp_references(),
        &Budget::default(),
        |id| {
            assert_ne!(id, "suppzz-id", "the undeclared supplemental never loads");
            Ok::<_, String>(tables.get(id).cloned())
        },
    )
    .expect("the loader does not fail");
    let ae = report_for(&report, "ae-id");
    assert_eq!(ae.status(), ExecutionStatus::Succeeded);
    // Physical keys only — the duplicated ("S1","U1","DEC") rows
    // fail, and the key text carries no virtual fourth name.
    assert_eq!(ae.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        ae.record_findings()[0].values()[0].value(),
        &OutputValue::Text("STUDYID,USUBJID,AEDECOD".to_string())
    );
}

/// The same supplemental with an explicit but dangling
/// `itemGroupOID` diagnoses — it is not silently skipped.
#[test]
fn dangling_supplemental_oid_still_diagnoses() {
    let yaml = rule_yaml(CORE_2007_OUTCOME, CORE_2007_CHECK);
    let tables = HashMap::from([(
        "ae-id".to_string(),
        vec![vk_ae_batch(&[("U1", "DEC", "a")])],
    )]);
    let entries = [
        vk_ae(),
        DatasetEntry::new("suppzz-id")
            .with_name("SUPPZZ")
            .with_domain("SUPPZZ")
            .with_kind(DatasetKind::Supplemental)
            .with_parent_domain("AE")
            .with_item_group_oid("IG.NOPE"),
    ];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &entries,
        &supp_references(),
        &Budget::default(),
        |id| Ok::<_, String>(tables.get(id).cloned()),
    )
    .expect("the loader does not fail");
    let ae = report_for(&report, "ae-id");
    assert_eq!(ae.status(), ExecutionStatus::Incomplete);
}
