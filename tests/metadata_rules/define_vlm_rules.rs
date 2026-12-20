//! `Value Check against Define XML VLM`: the selected variable's
//! first `def:ValueListRef` binds `ItemRef` rows — each an item
//! `ItemDef`, its first `def:WhereClauseRef`, and its first
//! `CodeListRef` NCI C-code — and every `RangeCheck` of the where
//! clause decides a row's applicability. The reduced
//! CORE-900001/002127 shapes pin `EQ`/`IN` comparators, the
//! conjunct RangeCheck `all`, per-item findings in `ItemRef`
//! order, and the `define_vlm_ccode` projection. Reference
//! failures on the selected variable report before any row scan;
//! unrelated definitions are never diagnosed.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::{DataType, Field, Schema};
use core_rs::{
    Budget, CheckOutcome, DatasetEntry, DefineMetadata, ExecutionStatus, OutputValue,
    ReferenceData, evaluate_rule_on_submission_with_references,
};
use std::collections::HashMap;
use std::sync::Arc;

/// A `load_table` closure for rules that must never read a table.
fn never(_: &str) -> Result<Option<Vec<RecordBatch>>, String> {
    panic!("the check must fail before any table read")
}

fn loader(
    batches: Vec<RecordBatch>,
) -> impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, String> {
    let mut batches = Some(batches);
    move |_| Ok(batches.take())
}

fn missing(_: &str) -> Result<Option<Vec<RecordBatch>>, String> {
    Ok(None)
}

fn rule_yaml(outcome: &str, check: &str) -> String {
    format!(
        "Core:\n  Id: VLMTEST\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Value Check against Define XML VLM\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         {outcome}\
         Check:\n{check}"
    )
}

/// The reduced CORE-900001/002127 define: `RS` selects `RSCAT`,
/// whose `def:ValueListRef` names `VL.RSCAT` — two `ItemRef`s:
/// `CC` (codelist C118971) gated by `EQ`/`EQ` conjuncts and `OT`
/// (C999999) gated by `IN` over two tokens. A decoy alias, a
/// second `def:WhereClauseRef`, and a dangling unrelated value
/// list prove what the resolution ignores.
const DEFINE_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S1">
    <MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
      <ItemGroupDef OID="IG.RS" Name="RS">
        <ItemRef ItemOID="IT.RS.RSCAT"/>
        <ItemRef ItemOID="IT.RS.RSTESTCD"/>
        <ItemRef ItemOID="IT.RS.RSEVAL"/>
        <ItemRef ItemOID="IT.RS.RSEVALID"/>
      </ItemGroupDef>
      <ItemDef OID="IT.RS.RSCAT" Name="RSCAT">
        <def:ValueListRef ValueListOID="VL.RSCAT"/>
      </ItemDef>
      <ItemDef OID="IT.RS.RSTESTCD" Name="RSTESTCD"/>
      <ItemDef OID="IT.RS.RSEVAL" Name="RSEVAL"/>
      <ItemDef OID="IT.RS.RSEVALID" Name="RSEVALID"/>
      <ItemDef OID="IT.RS.RSCAT.CC" Name="RSCAT">
        <CodeListRef CodeListOID="CL.CCAT"/>
      </ItemDef>
      <ItemDef OID="IT.RS.RSCAT.CC2" Name="RSCAT">
        <CodeListRef CodeListOID="CL.CCAT2"/>
      </ItemDef>
      <ItemDef OID="IT.RS.RSCAT.OT" Name="RSCAT">
        <CodeListRef CodeListOID="CL.OTHER"/>
      </ItemDef>
      <ItemDef OID="IT.RS.RSORRES" Name="RSORRES">
        <def:ValueListRef ValueListOID="VL.DECOY"/>
      </ItemDef>
      <CodeList OID="CL.CCAT" Name="CC">
        <Alias Context="vendor" Name="C000000"/>
        <Alias Context="nci:ExtCodeID" Name="C118971"/>
      </CodeList>
      <CodeList OID="CL.CCAT2" Name="CC2">
        <Alias Context="nci:ExtCodeID" Name="C118972"/>
      </CodeList>
      <CodeList OID="CL.OTHER" Name="OT">
        <Alias Context="nci:ExtCodeID" Name="C999999"/>
      </CodeList>
      <def:ValueListDef OID="VL.RSCAT">
        <ItemRef ItemOID="IT.RS.RSCAT.CC">
          <def:WhereClauseRef WhereClauseOID="WC.RSCAT.CC"/>
          <def:WhereClauseRef WhereClauseOID="WC.GONE.IGNORED"/>
        </ItemRef>
        <ItemRef ItemOID="IT.RS.RSCAT.CC2">
          <def:WhereClauseRef WhereClauseOID="WC.RSCAT.CC2"/>
        </ItemRef>
        <ItemRef ItemOID="IT.RS.RSCAT.OT">
          <def:WhereClauseRef WhereClauseOID="WC.RSCAT.OT"/>
        </ItemRef>
      </def:ValueListDef>
      <def:ValueListDef OID="VL.DECOY">
        <ItemRef ItemOID="IT.RS.MISSING">
          <def:WhereClauseRef WhereClauseOID="WC.GONE"/>
        </ItemRef>
      </def:ValueListDef>
      <def:WhereClauseDef OID="WC.RSCAT.CC">
        <RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSTESTCD">
          <CheckValue>HAMD101</CheckValue>
        </RangeCheck>
        <RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSCAT">
          <CheckValue>CC-CLASS</CheckValue>
        </RangeCheck>
      </def:WhereClauseDef>
      <def:WhereClauseDef OID="WC.RSCAT.CC2">
        <RangeCheck Comparator="IN" def:ItemOID="IT.RS.RSTESTCD">
          <CheckValue>HAMD101</CheckValue>
          <CheckValue>MADRS01</CheckValue>
        </RangeCheck>
      </def:WhereClauseDef>
      <def:WhereClauseDef OID="WC.RSCAT.OT">
        <RangeCheck Comparator="IN" def:ItemOID="IT.RS.RSTESTCD">
          <CheckValue>BDI101</CheckValue>
          <CheckValue>MADRS01</CheckValue>
        </RangeCheck>
      </def:WhereClauseDef>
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

/// A schema with `names` fields and `name: RS` schema metadata.
fn rs_schema(names: &[&str]) -> Arc<Schema> {
    let mut metadata = HashMap::new();
    metadata.insert("name".to_string(), "RS".to_string());
    Arc::new(
        Schema::new(
            names
                .iter()
                .map(|name| Field::new(*name, DataType::Utf8, true))
                .collect::<Vec<_>>(),
        )
        .with_metadata(metadata),
    )
}

fn rs_entry(schema: &Schema) -> DatasetEntry<'_> {
    DatasetEntry::new("rs.xpt").with_schema(schema)
}

/// The reduced CORE-900001 check: the RSCAT records whose VLM item
/// resolves codelist C118971 must not populate RSEVAL.
const CHECK_2126: &str = "  all:\n    - name: variable_name\n      operator: equal_to\n      value: RSCAT\n      value_is_literal: true\n    - name: define_vlm_ccode\n      operator: equal_to\n      value: C118971\n      value_is_literal: true\n    - name: RSEVAL\n      operator: non_empty\n";

const OUTCOME_RSEVAL: &str =
    "Outcome:\n  Message: RSEVAL must not be populated\n  Output Variables: [RSEVAL]\n";

/// The upstream negative fixture: rows 1 and 4 violate — row 3 is
/// suppressed by the where clause despite a populated RSEVAL, and
/// row 5 applies only under the second-codelist item, whose C-code
/// fails the check's `equal_to`.
#[test]
fn ccode_item_flags_populated_sibling() {
    let yaml = rule_yaml(OUTCOME_RSEVAL, CHECK_2126);
    let schema = rs_schema(&["STUDYID", "RSCAT", "RSTESTCD", "RSEVAL"]);
    let batches = vec![
        batch(
            schema.clone(),
            vec![
                ("STUDYID", utf8(&[Some("1"), Some("1")])),
                ("RSCAT", utf8(&[Some("CC-CLASS"), Some("CC-CLASS")])),
                ("RSTESTCD", utf8(&[Some("HAMD101"), Some("HAMD101")])),
                ("RSEVAL", utf8(&[Some("PERSON A"), Some("")])),
            ],
        ),
        // An empty batch carries no rows and shifts no coordinates.
        RecordBatch::new_empty(schema.clone()),
        batch(
            schema.clone(),
            vec![
                ("STUDYID", utf8(&[Some("1"), Some("1"), Some("1")])),
                (
                    "RSCAT",
                    utf8(&[Some("OTHER"), Some("CC-CLASS"), Some("CC-CLASS")]),
                ),
                (
                    "RSTESTCD",
                    utf8(&[Some("HAMD101"), Some("HAMD101"), Some("MADRS01")]),
                ),
                (
                    "RSEVAL",
                    utf8(&[Some("PERSON X"), Some("PERSON B"), Some("POP")]),
                ),
            ],
        ),
    ];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[rs_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "rs.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 2);
    // Original row positions across the empty batch: rows 1 and 4.
    assert_eq!(findings[0].origin().global_row, 0);
    assert_eq!(findings[1].origin().global_row, 3);
    assert_eq!(findings[0].variable_name(), Some("RSCAT"));
    assert_eq!(
        findings[0].values()[0].value(),
        &OutputValue::Text("PERSON A".to_string())
    );
    assert_eq!(
        findings[1].values()[0].value(),
        &OutputValue::Text("PERSON B".to_string())
    );
}

/// The reduced CORE-900002 check reads `RSEVALID`; a sibling
/// `empty` leaf flips the violation to unpopulated cells.
#[test]
fn eval_id_and_empty_sibling_shapes() {
    let check = "  all:\n    - name: variable_name\n      operator: equal_to\n      value: RSCAT\n      value_is_literal: true\n    - name: define_vlm_ccode\n      operator: equal_to\n      value: C118971\n      value_is_literal: true\n    - name: RSEVALID\n      operator: empty\n";
    let outcome = "Outcome:\n  Message: RSEVALID must be populated\n  Output Variables: [RSEVALID, row_number]\n";
    let yaml = rule_yaml(outcome, check);
    let schema = rs_schema(&["STUDYID", "RSCAT", "RSTESTCD", "RSEVALID"]);
    let batches = table(
        schema.clone(),
        vec![
            ("STUDYID", utf8(&[Some("1"), Some("1"), Some("1")])),
            (
                "RSCAT",
                utf8(&[Some("CC-CLASS"), Some("CC-CLASS"), Some("OTHER")]),
            ),
            (
                "RSTESTCD",
                utf8(&[Some("HAMD101"), Some("OTHER"), Some("HAMD101")]),
            ),
            ("RSEVALID", utf8(&[None, Some("9"), Some("7")])),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[rs_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "rs.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    // Only row 1 applies and is empty; row 3's RSCAT keeps it out
    // of the CC where clause even though RSEVALID is populated.
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].values()[0].value(), &OutputValue::Null);
    assert_eq!(findings[0].values()[1].value(), &OutputValue::Int64(1));
}

/// One row applicable under two `ItemRef`s produces one finding
/// per item — the `not_equal_to` ccode leaf passes both, and the
/// `ItemRef` order keeps the `C118971` finding before `C118972`.
#[test]
fn matching_items_emit_one_finding_each() {
    let check = "  all:\n    - name: variable_name\n      operator: equal_to\n      value: RSCAT\n      value_is_literal: true\n    - name: define_vlm_ccode\n      operator: not_equal_to\n      value: C999999\n      value_is_literal: true\n    - name: RSEVAL\n      operator: non_empty\n";
    let outcome = "Outcome:\n  Message: populated under two items\n  Output Variables: [define_vlm_ccode, RSEVAL]\n";
    let yaml = rule_yaml(outcome, check);
    let schema = rs_schema(&["STUDYID", "RSCAT", "RSTESTCD", "RSEVAL"]);
    let batches = table(
        schema.clone(),
        vec![
            ("STUDYID", utf8(&[Some("1"), Some("1")])),
            ("RSCAT", utf8(&[Some("CC-CLASS"), Some("OTHER")])),
            ("RSTESTCD", utf8(&[Some("HAMD101"), Some("BDI101")])),
            ("RSEVAL", utf8(&[Some("PERSON A"), Some("POP")])),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[rs_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "rs.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    // Row 1 matches CC and CC2 — same row, `ItemRef` order kept.
    // Row 2 applies only under OT, whose C999999 the `not_equal_to`
    // leaf rejects — no finding.
    assert_eq!(findings.len(), 2);
    assert_eq!(findings[0].origin().global_row, 0);
    assert_eq!(findings[1].origin().global_row, 0);
    assert_eq!(
        findings[0].values()[0].value(),
        &OutputValue::Text("C118971".to_string())
    );
    assert_eq!(
        findings[1].values()[0].value(),
        &OutputValue::Text("C118972".to_string())
    );
}

/// A clean pass: applicable rows exist but the checked leaf holds
/// for each — an applicable row whose ccode fails the check leaf
/// is not a finding either.
#[test]
fn applicable_rows_pass_when_check_holds() {
    let yaml = rule_yaml(OUTCOME_RSEVAL, CHECK_2126);
    let schema = rs_schema(&["STUDYID", "RSCAT", "RSTESTCD", "RSEVAL"]);
    let batches = table(
        schema.clone(),
        vec![
            ("STUDYID", utf8(&[Some("1"), Some("1")])),
            ("RSCAT", utf8(&[Some("CC-CLASS"), Some("CC-CLASS")])),
            ("RSTESTCD", utf8(&[Some("HAMD101"), Some("MADRS01")])),
            ("RSEVAL", utf8(&[Some(""), Some("POP")])),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[rs_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "rs.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.record_findings().is_empty());
}

/// No applicable row anywhere in the table `Skip`s — distinct from
/// a trivial pass and from the zero-row `empty_input`.
#[test]
fn no_applicable_rows_skip() {
    let yaml = rule_yaml(OUTCOME_RSEVAL, CHECK_2126);
    let schema = rs_schema(&["STUDYID", "RSCAT", "RSTESTCD", "RSEVAL"]);
    let batches = table(
        schema.clone(),
        vec![
            ("STUDYID", utf8(&[Some("1")])),
            ("RSCAT", utf8(&[Some("OTHER")])),
            ("RSTESTCD", utf8(&[Some("OTHER")])),
            ("RSEVAL", utf8(&[Some("POP")])),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[rs_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "rs.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(report.diagnostic().unwrap().code, "no_matching_rows");
}

/// A zero-row source `Skip`s `empty_input`; a variable without a
/// `def:ValueListRef` `Skip`s — neither is a pass.
#[test]
fn empty_input_and_no_value_list_skip() {
    let yaml = rule_yaml(OUTCOME_RSEVAL, CHECK_2126);
    let schema = rs_schema(&["STUDYID", "RSCAT", "RSTESTCD", "RSEVAL"]);
    let batches = vec![RecordBatch::new_empty(schema.clone())];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[rs_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "rs.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(report.diagnostic().unwrap().code, "empty_input");

    // RSTESTCD has no ValueListRef — no applicable projection.
    let check = "  all:\n    - name: variable_name\n      operator: equal_to\n      value: RSTESTCD\n      value_is_literal: true\n    - name: define_vlm_ccode\n      operator: equal_to\n      value: C118971\n      value_is_literal: true\n    - name: RSEVAL\n      operator: non_empty\n";
    let yaml = rule_yaml(OUTCOME_RSEVAL, check);
    let batches = table(
        schema.clone(),
        vec![
            ("STUDYID", utf8(&[Some("1")])),
            ("RSCAT", utf8(&[Some("CC-CLASS")])),
            ("RSTESTCD", utf8(&[Some("HAMD101")])),
            ("RSEVAL", utf8(&[Some("POP")])),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[rs_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "rs.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(report.diagnostic().unwrap().code, "vlm_no_value_list");
}

/// A selected variable absent from the ItemGroupDef or absent from
/// the submitted schema `Skip`s — no where-clause column is
/// diagnosed before the field check resolves.
#[test]
fn undeclared_or_absent_variable_skips() {
    // The group's variables know no XXCAT.
    let check = "  all:\n    - name: variable_name\n      operator: equal_to\n      value: XXCAT\n      value_is_literal: true\n    - name: define_vlm_ccode\n      operator: equal_to\n      value: C118971\n      value_is_literal: true\n    - name: RSEVAL\n      operator: non_empty\n";
    let yaml = rule_yaml(OUTCOME_RSEVAL, check);
    let schema = rs_schema(&["STUDYID", "RSCAT", "RSTESTCD", "RSEVAL"]);
    let batches = table(
        schema.clone(),
        vec![
            ("STUDYID", utf8(&[Some("1")])),
            ("RSCAT", utf8(&[Some("CC-CLASS")])),
            ("RSTESTCD", utf8(&[Some("HAMD101")])),
            ("RSEVAL", utf8(&[Some("POP")])),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[rs_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(batches.clone()),
    )
    .expect("the loader does not fail");
    let report = select(report, "rs.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(
        report.diagnostic().unwrap().code,
        "vlm_variable_not_declared"
    );

    // Declared in Define but absent from the Arrow schema — a Skip
    // even though the where clause reads fine.
    let check = "  all:\n    - name: variable_name\n      operator: equal_to\n      value: RSCAT\n      value_is_literal: true\n    - name: define_vlm_ccode\n      operator: equal_to\n      value: C118971\n      value_is_literal: true\n    - name: RSEVAL\n      operator: non_empty\n";
    let yaml = rule_yaml(OUTCOME_RSEVAL, check);
    let schema = rs_schema(&["STUDYID", "RSTESTCD", "RSEVAL"]);
    let batches = table(
        schema.clone(),
        vec![
            ("STUDYID", utf8(&[Some("1")])),
            ("RSTESTCD", utf8(&[Some("HAMD101")])),
            ("RSEVAL", utf8(&[Some("POP")])),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[rs_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "rs.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(report.diagnostic().unwrap().code, "no_matching_columns");
}

/// A where-clause column absent from the schema is `unknown_column`
/// once the selected field exists — even on a zero-row table.
#[test]
fn missing_where_column_is_incomplete() {
    let yaml = rule_yaml(OUTCOME_RSEVAL, CHECK_2126);
    // RSCAT exists; the RangeCheck column RSTESTCD does not.
    let schema = rs_schema(&["STUDYID", "RSCAT", "RSEVAL"]);
    let batches = vec![RecordBatch::new_empty(schema.clone())];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[rs_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "rs.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "unknown_column");
}

/// A sibling column the check reads is a row input, not a required
/// projection: absent from the schema its leaf is indeterminate, so
/// rows otherwise selected by the VLM item skip instead of making the
/// dataset `unknown_column`. The same missing column may still be
/// named as an output; no finding can materialize through the missing
/// conjunct, so its output slot never reads a cell.
#[test]
fn missing_sibling_column_skips_applicable_rows() {
    let yaml = rule_yaml(OUTCOME_RSEVAL, CHECK_2126);
    let schema = rs_schema(&["STUDYID", "RSCAT", "RSTESTCD"]);
    let batches = table(
        schema.clone(),
        vec![
            ("STUDYID", utf8(&[Some("1")])),
            ("RSCAT", utf8(&[Some("CC-CLASS")])),
            ("RSTESTCD", utf8(&[Some("HAMD101")])),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[rs_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "rs.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(report.diagnostic().unwrap().code, "row_skipped");
    assert!(report.record_findings().is_empty());
}

/// The missing input participates in the typed three-valued
/// composition: `all` propagates a child skip even when another child
/// passes, so rows applicable only to an item whose ccode does not
/// satisfy the check still report the row-level indeterminacy.
#[test]
fn missing_sibling_column_propagates_skip_through_all() {
    let yaml = rule_yaml(OUTCOME_RSEVAL, CHECK_2126);
    let schema = rs_schema(&["STUDYID", "RSCAT", "RSTESTCD"]);
    let batches = table(
        schema.clone(),
        vec![
            ("STUDYID", utf8(&[Some("1")])),
            ("RSCAT", utf8(&[Some("OTHER")])),
            // MADRS01 applies to the second-codelist item (C118972),
            // so the `equal_to C118971` leaf is a definite pass.
            ("RSTESTCD", utf8(&[Some("MADRS01")])),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[rs_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "rs.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(report.diagnostic().unwrap().code, "row_skipped");
    assert!(report.record_findings().is_empty());
}

/// The same row-input contract holds when the missing sibling is not
/// an output at all: output resolution is not part of the correction.
#[test]
fn missing_sibling_not_output_still_skips_applicable_rows() {
    let outcome = "Outcome:
  Message: missing input
  Output Variables: [row_number]
";
    let yaml = rule_yaml(outcome, CHECK_2126);
    let schema = rs_schema(&["STUDYID", "RSCAT", "RSTESTCD"]);
    let batches = table(
        schema.clone(),
        vec![
            ("STUDYID", utf8(&[Some("1")])),
            ("RSCAT", utf8(&[Some("CC-CLASS")])),
            ("RSTESTCD", utf8(&[Some("HAMD101")])),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[rs_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "rs.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(report.diagnostic().unwrap().code, "row_skipped");
}

/// Missing-input indeterminacy does not manufacture applicability:
/// rows outside every where clause still yield `no_matching_rows`,
/// and a zero-row source still yields `empty_input`.
#[test]
fn missing_sibling_preserves_applicability_skip_reasons() {
    let yaml = rule_yaml(OUTCOME_RSEVAL, CHECK_2126);
    let schema = rs_schema(&["STUDYID", "RSCAT", "RSTESTCD"]);
    let batches = table(
        schema.clone(),
        vec![
            ("STUDYID", utf8(&[Some("1")])),
            ("RSCAT", utf8(&[Some("CC-CLASS")])),
            ("RSTESTCD", utf8(&[Some("OTHER")])),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[rs_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "rs.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(report.diagnostic().unwrap().code, "no_matching_rows");

    let batches = vec![RecordBatch::new_empty(schema.clone())];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[rs_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "rs.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(report.diagnostic().unwrap().code, "empty_input");
}

/// A column shared by the check and the where clause remains a
/// required row-reading where input: the conservative missing-where
/// diagnostic wins over check-input indeterminacy.
#[test]
fn missing_check_and_where_overlap_remains_unknown_column() {
    let outcome = "Outcome:
  Message: overlap
  Output Variables: [row_number]
";
    let check = CHECK_2126.replace("name: RSEVAL", "name: RSTESTCD");
    let yaml = rule_yaml(outcome, &check);
    let schema = rs_schema(&["STUDYID", "RSCAT", "RSEVAL"]);
    let batches = vec![RecordBatch::new_empty(schema.clone())];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[rs_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "rs.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().unwrap();
    assert_eq!(diagnostic.code, "unknown_column");
    assert!(
        diagnostic.message.contains("where clause column RSTESTCD"),
        "unexpected diagnostic: {}",
        diagnostic.message
    );
}

/// A domain-prefixed check input expands before classification: a
/// missing expanded sibling skips applicable rows and its plain output
/// spelling still resolves as the same dual-use column.
#[test]
fn missing_prefixed_sibling_column_skips_applicable_rows() {
    let check = CHECK_2126.replace("name: RSEVAL", "name: --EVAL");
    let yaml = rule_yaml(OUTCOME_RSEVAL, &check);
    let schema = rs_schema(&["STUDYID", "RSCAT", "RSTESTCD"]);
    let entry = rs_entry(&schema).with_domain("RS");
    let batches = table(
        schema.clone(),
        vec![
            ("STUDYID", utf8(&[Some("1")])),
            ("RSCAT", utf8(&[Some("CC-CLASS")])),
            ("RSTESTCD", utf8(&[Some("HAMD101")])),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "rs.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(report.diagnostic().unwrap().code, "row_skipped");
}

/// Missing dual-use outputs still resolve duplicates by expanded
/// name before any row scan.
#[test]
fn missing_dual_use_duplicate_output_rejects_before_row_scanning() {
    let outcome = "Outcome:
  Message: duplicate output
  Output Variables: [RSEVAL, --EVAL]
";
    let check = CHECK_2126.replace("name: RSEVAL", "name: --EVAL");
    let yaml = rule_yaml(outcome, &check);
    let schema = rs_schema(&["STUDYID", "RSCAT", "RSTESTCD"]);
    let entry = rs_entry(&schema).with_domain("RS");
    let batches = vec![RecordBatch::new_empty(schema.clone())];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "rs.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("an output diagnostic");
    assert_eq!(diagnostic.code, "invalid_output");
    assert!(
        diagnostic.message.contains("duplicate column"),
        "unexpected diagnostic: {}",
        diagnostic.message
    );
}

/// An output-only column is not a row input of the check. It remains
/// a required borrowed projection column and reports `unknown_column`
/// before any row scan.
#[test]
fn missing_output_only_column_is_incomplete() {
    let outcome = "Outcome:
  Message: missing output
  Output Variables: [RSNOPE]
";
    let yaml = rule_yaml(outcome, CHECK_2126);
    let schema = rs_schema(&["STUDYID", "RSCAT", "RSTESTCD", "RSEVAL"]);
    let batches = vec![RecordBatch::new_empty(schema.clone())];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[rs_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "rs.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "unknown_column");
}

/// Selected-variable reference failures — a dangling `ValueListOID`,
/// a missing `WhereClauseOID`, a dangling `CodeListOID` — are
/// `missing_reference` `Incomplete`s reported before any row scan.
#[test]
fn missing_references_report() {
    let yaml = rule_yaml(OUTCOME_RSEVAL, CHECK_2126);
    let schema = rs_schema(&["STUDYID", "RSCAT", "RSTESTCD", "RSEVAL"]);
    for (from, to) in [
        (r#"ValueListOID="VL.RSCAT""#, r#"ValueListOID="VL.GONE""#),
        (
            r#"WhereClauseOID="WC.RSCAT.CC""#,
            r#"WhereClauseOID="WC.GONE""#,
        ),
        (r#"CodeListOID="CL.CCAT""#, r#"CodeListOID="CL.GONE""#),
    ] {
        let xml = DEFINE_XML.replace(from, to);
        // Each replacement must not cascade into a sibling name.
        let references = ReferenceData::new().with_define(Arc::new(
            DefineMetadata::from_xml(&xml, None, None, &Budget::default())
                .expect("the replaced fixture parses"),
        ));
        let report = evaluate_rule_on_submission_with_references(
            &yaml,
            &[rs_entry(&schema)],
            &references,
            &Budget::default(),
            never,
        )
        .expect("the loader never runs");
        let report = select(report, "rs.xpt");
        assert_eq!(report.status(), ExecutionStatus::Incomplete, "{from}");
        assert_eq!(report.diagnostic().unwrap().code, "missing_reference");
    }
}

/// An unsupported `Comparator` on the selected variable's where
/// clause is `unsupported_vlm_comparator` before any row scan.
#[test]
fn unsupported_comparator_reports() {
    let yaml = rule_yaml(OUTCOME_RSEVAL, CHECK_2126);
    let schema = rs_schema(&["STUDYID", "RSCAT", "RSTESTCD", "RSEVAL"]);
    let xml = DEFINE_XML.replace(r#"Comparator="EQ""#, r#"Comparator="NE""#);
    let references = ReferenceData::new().with_define(Arc::new(
        DefineMetadata::from_xml(&xml, None, None, &Budget::default())
            .expect("the replaced fixture parses"),
    ));
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[rs_entry(&schema)],
        &references,
        &Budget::default(),
        never,
    )
    .expect("the loader never runs");
    let report = select(report, "rs.xpt");
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    assert_eq!(
        report.diagnostic().unwrap().code,
        "unsupported_vlm_comparator"
    );
}

/// A numeric where-clause column parses `CheckValue`s against its
/// declared type — a non-numeric token is `invalid_vlm_range_value`.
#[test]
fn invalid_numeric_range_value_reports() {
    let mut metadata = HashMap::new();
    metadata.insert("name".to_string(), "RS".to_string());
    let schema = Arc::new(
        Schema::new(vec![
            Field::new("RSCAT", DataType::Utf8, true),
            Field::new("RSTESTCD", DataType::Utf8, true),
            Field::new("RSSEQ", DataType::Int64, true),
            Field::new("RSEVAL", DataType::Utf8, true),
        ])
        .with_metadata(metadata),
    );
    let xml = DEFINE_XML.replace(
        r#"<RangeCheck Comparator="IN" def:ItemOID="IT.RS.RSTESTCD">
          <CheckValue>HAMD101</CheckValue>
          <CheckValue>MADRS01</CheckValue>
        </RangeCheck>"#,
        r#"<RangeCheck Comparator="IN" def:ItemOID="IT.RS.RSSEQ">
          <CheckValue>1</CheckValue>
          <CheckValue>NaN</CheckValue>
        </RangeCheck>"#,
    );
    // RSSEQ needs an ItemDef and a group ItemRef for the column
    // name to resolve.
    let xml = xml
        .replace(
            r#"<ItemRef ItemOID="IT.RS.RSEVALID"/>"#,
            r#"<ItemRef ItemOID="IT.RS.RSEVALID"/>
        <ItemRef ItemOID="IT.RS.RSSEQ"/>"#,
        )
        .replace(
            r#"<ItemDef OID="IT.RS.RSEVALID" Name="RSEVALID"/>"#,
            r#"<ItemDef OID="IT.RS.RSEVALID" Name="RSEVALID"/>
      <ItemDef OID="IT.RS.RSSEQ" Name="RSSEQ"/>"#,
        );
    let references = ReferenceData::new().with_define(Arc::new(
        DefineMetadata::from_xml(&xml, None, None, &Budget::default())
            .expect("the replaced fixture parses"),
    ));
    let check = "  all:\n    - name: variable_name\n      operator: equal_to\n      value: RSCAT\n      value_is_literal: true\n    - name: define_vlm_ccode\n      operator: equal_to\n      value: C118972\n      value_is_literal: true\n    - name: RSEVAL\n      operator: non_empty\n";
    let yaml = rule_yaml(OUTCOME_RSEVAL, check);
    let batches = table(
        schema.clone(),
        vec![
            ("RSCAT", utf8(&[Some("CC-CLASS")])),
            ("RSTESTCD", utf8(&[Some("HAMD101")])),
            ("RSSEQ", int64(&[Some(1)])),
            ("RSEVAL", utf8(&[Some("POP")])),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[rs_entry(&schema)],
        &references,
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "rs.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "invalid_vlm_range_value");
}

/// A sibling value comparison evaluates row-aligned with the VLM
/// item's applicability — the published CORE-900001/002127 sibling
/// access is not limited to presence leaves. Rows 0 and 1 apply
/// under the `C118971` item; row 0's `RSEVAL` equals the literal and
/// violates, row 1's differs and passes. Row 2 carries the same
/// literal but falls outside the where clause, proving the
/// comparison never evaluates on non-applicable rows.
#[test]
fn sibling_value_comparison_is_row_aligned() {
    let check = "  all:\n    - name: variable_name\n      operator: equal_to\n      value: RSCAT\n      value_is_literal: true\n    - name: define_vlm_ccode\n      operator: equal_to\n      value: C118971\n      value_is_literal: true\n    - name: RSEVAL\n      operator: equal_to\n      value: INVEST\n      value_is_literal: true\n";
    let yaml = rule_yaml(OUTCOME_RSEVAL, check);
    let schema = rs_schema(&["STUDYID", "RSCAT", "RSTESTCD", "RSEVAL"]);
    let batches = table(
        schema.clone(),
        vec![
            ("STUDYID", utf8(&[Some("1"), Some("1"), Some("1")])),
            (
                "RSCAT",
                utf8(&[Some("CC-CLASS"), Some("CC-CLASS"), Some("OTHER")]),
            ),
            (
                "RSTESTCD",
                utf8(&[Some("HAMD101"), Some("HAMD101"), Some("HAMD101")]),
            ),
            ("RSEVAL", utf8(&[Some("INVEST"), Some("x"), Some("INVEST")])),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[rs_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "rs.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].origin().global_row, 0);
    assert_eq!(findings[0].variable_name(), Some("RSCAT"));
    assert_eq!(
        findings[0].values()[0].value(),
        &OutputValue::Text("INVEST".to_string())
    );
}

/// A selector-less check, a reserved projection name as a sibling
/// leaf, a non-`Record` sensitivity, declared operations — all
/// unsupported before any reference or table read. An undeclared
/// `$id` output is a malformed definition instead.
#[test]
fn vlm_shape_guardrails() {
    let unsupported = |yaml: &str| {
        evaluate_rule_on_submission_with_references(
            yaml,
            &[rs_entry(&rs_schema(&["STUDYID"]))],
            &references(),
            &Budget::default(),
            never,
        )
        .expect("the loader does not fail")
    };
    let selector = "    - name: variable_name\n      operator: equal_to\n      value: RSCAT\n      value_is_literal: true\n";
    let ccode = "    - name: define_vlm_ccode\n      operator: equal_to\n      value: C118971\n      value_is_literal: true\n";

    // A selector-less check is not adopted: without the pinned
    // `variable_name` equality the value-list variable cannot be
    // identified.
    let submission = unsupported(&rule_yaml(
        OUTCOME_RSEVAL,
        &format!("  all:\n{ccode}    - name: RSEVAL\n      operator: non_empty\n"),
    ));
    assert_eq!(submission.status(), ExecutionStatus::Unsupported);
    assert!(submission.reports().is_empty());
    let diagnostic = submission.diagnostic().expect("a rejected definition");
    assert_eq!(diagnostic.code, "unsupported_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Check"));

    // `variable_value` is a fixed projection column of this rule
    // type but not an adopted sibling leaf.
    let submission = unsupported(&rule_yaml(
        OUTCOME_RSEVAL,
        &format!(
            "  all:\n{selector}{ccode}    - name: variable_value\n      operator: non_empty\n"
        ),
    ));
    assert_eq!(submission.status(), ExecutionStatus::Unsupported);
    assert!(submission.reports().is_empty());
    let diagnostic = submission.diagnostic().expect("a rejected definition");
    assert_eq!(diagnostic.code, "unsupported_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Check"));

    // `Sensitivity: Dataset` is not adopted.
    let yaml = rule_yaml(OUTCOME_RSEVAL, CHECK_2126)
        .replace("Sensitivity: Record", "Sensitivity: Dataset");
    let submission = unsupported(&yaml);
    assert_eq!(submission.status(), ExecutionStatus::Unsupported);
    assert!(submission.reports().is_empty());
    let diagnostic = submission.diagnostic().expect("a rejected definition");
    assert_eq!(diagnostic.code, "unsupported_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Sensitivity"));

    // Operations are not adopted.
    let yaml = rule_yaml(OUTCOME_RSEVAL, CHECK_2126).replace(
        "Check:\n",
        "Operations:\n  - id: $n\n    operator: record_count\nCheck:\n",
    );
    let submission = unsupported(&yaml);
    assert_eq!(submission.status(), ExecutionStatus::Unsupported);
    assert!(submission.reports().is_empty());
    let diagnostic = submission.diagnostic().expect("a rejected definition");
    assert_eq!(diagnostic.code, "unsupported_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations"));

    // An undeclared `$id` output fails the definition outright.
    let submission = unsupported(&rule_yaml(
        "Outcome:\n  Message: m\n  Output Variables: [$n]\n",
        CHECK_2126,
    ));
    assert_eq!(submission.status(), ExecutionStatus::Error);
    assert!(submission.reports().is_empty());
    let diagnostic = submission.diagnostic().expect("a rejected definition");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert_eq!(
        diagnostic.path.as_deref(),
        Some("Outcome.Output Variables[0]")
    );
}

/// A missing Define-XML reference reports `missing_define` without
/// a table read; a missing table reports `missing_input` after the
/// references bind.
#[test]
fn missing_inputs_report() {
    let yaml = rule_yaml(OUTCOME_RSEVAL, CHECK_2126);
    let schema = rs_schema(&["STUDYID", "RSCAT", "RSTESTCD", "RSEVAL"]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[rs_entry(&schema)],
        &ReferenceData::new(),
        &Budget::default(),
        never,
    )
    .expect("the loader never runs");
    let report = select(report, "rs.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "missing_define");

    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[rs_entry(&schema)],
        &references(),
        &Budget::default(),
        missing,
    )
    .expect("the loader does not fail");
    let report = select(report, "rs.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "missing_input");
}

/// A row outside the where clause never reaches the collector —
/// its cell's `Fail` outcome maps to `Pass` before any finding
/// allocates, so a non-applicable row's large `RSEVAL` value does
/// not charge the result budget. The Define parses under its own
/// budget; the evaluation budget fits only the one real finding.
#[test]
fn vlm_budget_charges_only_applicable_findings() {
    let yaml = rule_yaml(OUTCOME_RSEVAL, CHECK_2126);
    let schema = rs_schema(&["RSCAT", "RSTESTCD", "RSEVAL"]);
    let oversized = "x".repeat(1024 * 1024);
    let batches = vec![batch(
        schema.clone(),
        vec![
            // Row 2 fails the `RSCAT == "CC-CLASS"` RangeCheck — it
            // is not applicable despite a populated `RSEVAL`.
            ("RSCAT", utf8(&[Some("CC-CLASS"), Some("OTHER")])),
            ("RSTESTCD", utf8(&[Some("HAMD101"), Some("HAMD101")])),
            ("RSEVAL", utf8(&[Some("POP"), Some(oversized.as_str())])),
        ],
    )];
    let define = Arc::new(
        DefineMetadata::from_xml(DEFINE_XML, None, None, &Budget::new(None, None))
            .expect("the fixture parses"),
    );
    let references = ReferenceData::new().with_define(define);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[rs_entry(&schema)],
        &references,
        &Budget::new(None, Some(64 * 1024)),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "rs.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].origin().global_row, 0);
    assert_eq!(
        findings[0].values()[0].value(),
        &OutputValue::Text("POP".to_string())
    );
}

/// The value list's `ItemRef` rows are never deduplicated: the same
/// `ItemOID` declared twice binds one scan lane per declaration, so
/// one applicable row emits one finding per duplicate — identical
/// row coordinates, identical values, declaration order kept.
#[test]
fn duplicate_item_refs_emit_one_finding_per_declaration() {
    let item = r#"<ItemRef ItemOID="IT.RS.RSCAT.CC">
          <def:WhereClauseRef WhereClauseOID="WC.RSCAT.CC"/>
          <def:WhereClauseRef WhereClauseOID="WC.GONE.IGNORED"/>
        </ItemRef>"#;
    let xml = DEFINE_XML.replace(item, &format!("{item}\n        {item}"));
    assert_ne!(xml, DEFINE_XML, "the mutation must apply");
    let references = ReferenceData::new().with_define(Arc::new(
        DefineMetadata::from_xml(&xml, None, None, &Budget::default())
            .expect("the duplicated fixture parses"),
    ));
    let yaml = rule_yaml(OUTCOME_RSEVAL, CHECK_2126);
    let schema = rs_schema(&["STUDYID", "RSCAT", "RSTESTCD", "RSEVAL"]);
    let batches = table(
        schema.clone(),
        vec![
            ("STUDYID", utf8(&[Some("1")])),
            ("RSCAT", utf8(&[Some("CC-CLASS")])),
            ("RSTESTCD", utf8(&[Some("HAMD101")])),
            ("RSEVAL", utf8(&[Some("POP")])),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[rs_entry(&schema)],
        &references,
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "rs.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 2);
    assert_eq!(findings[0].origin().global_row, 0);
    assert_eq!(findings[1].origin().global_row, 0);
    assert_eq!(
        findings[0].values()[0].value(),
        &OutputValue::Text("POP".to_string())
    );
    assert_eq!(
        findings[1].values()[0].value(),
        &OutputValue::Text("POP".to_string())
    );
}

/// `EQ` consumes the first `CheckValue` only: a row equal to the
/// second token is outside the where clause even though the token
/// parses against the same column. Row 0 matches the first token and
/// violates; row 1 carries the second token and is never applicable.
#[test]
fn eq_comparator_reads_only_the_first_check_value() {
    let xml = DEFINE_XML.replace(
        r#"<RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSTESTCD">
          <CheckValue>HAMD101</CheckValue>
        </RangeCheck>"#,
        r#"<RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSTESTCD">
          <CheckValue>HAMD101</CheckValue>
          <CheckValue>ONLYSECOND</CheckValue>
        </RangeCheck>"#,
    );
    assert_ne!(xml, DEFINE_XML, "the mutation must apply");
    let references = ReferenceData::new().with_define(Arc::new(
        DefineMetadata::from_xml(&xml, None, None, &Budget::default())
            .expect("the mutated fixture parses"),
    ));
    let yaml = rule_yaml(OUTCOME_RSEVAL, CHECK_2126);
    let schema = rs_schema(&["STUDYID", "RSCAT", "RSTESTCD", "RSEVAL"]);
    let batches = table(
        schema.clone(),
        vec![
            ("STUDYID", utf8(&[Some("1"), Some("1")])),
            ("RSCAT", utf8(&[Some("CC-CLASS"), Some("CC-CLASS")])),
            ("RSTESTCD", utf8(&[Some("HAMD101"), Some("ONLYSECOND")])),
            ("RSEVAL", utf8(&[Some("POP"), Some("POP")])),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[rs_entry(&schema)],
        &references,
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "rs.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].origin().global_row, 0);
}

/// A where-clause column whose declared type a `RangeCheck` cannot
/// compare is `invalid_vlm_range_value` before any row is read — the
/// schema binding runs unconditionally, so even a zero-row table
/// reports the type failure instead of the `empty_input` skip.
#[test]
fn unsupported_type_range_reports_before_any_row_read() {
    let mut metadata = HashMap::new();
    metadata.insert("name".to_string(), "RS".to_string());
    let schema = Arc::new(
        Schema::new(vec![
            Field::new("RSCAT", DataType::Utf8, true),
            Field::new("RSTESTCD", DataType::Utf8, true),
            Field::new("RSSEQ", DataType::Boolean, true),
            Field::new("RSEVAL", DataType::Utf8, true),
        ])
        .with_metadata(metadata),
    );
    let xml = DEFINE_XML.replace(
        r#"<RangeCheck Comparator="IN" def:ItemOID="IT.RS.RSTESTCD">
          <CheckValue>HAMD101</CheckValue>
          <CheckValue>MADRS01</CheckValue>
        </RangeCheck>"#,
        r#"<RangeCheck Comparator="IN" def:ItemOID="IT.RS.RSSEQ">
          <CheckValue>1</CheckValue>
        </RangeCheck>"#,
    );
    let xml = xml
        .replace(
            r#"<ItemRef ItemOID="IT.RS.RSEVALID"/>"#,
            r#"<ItemRef ItemOID="IT.RS.RSEVALID"/>
        <ItemRef ItemOID="IT.RS.RSSEQ"/>"#,
        )
        .replace(
            r#"<ItemDef OID="IT.RS.RSEVALID" Name="RSEVALID"/>"#,
            r#"<ItemDef OID="IT.RS.RSEVALID" Name="RSEVALID"/>
      <ItemDef OID="IT.RS.RSSEQ" Name="RSSEQ"/>"#,
        );
    let references = ReferenceData::new().with_define(Arc::new(
        DefineMetadata::from_xml(&xml, None, None, &Budget::default())
            .expect("the replaced fixture parses"),
    ));
    let check = "  all:\n    - name: variable_name\n      operator: equal_to\n      value: RSCAT\n      value_is_literal: true\n    - name: define_vlm_ccode\n      operator: equal_to\n      value: C118972\n      value_is_literal: true\n    - name: RSEVAL\n      operator: non_empty\n";
    let yaml = rule_yaml(OUTCOME_RSEVAL, check);
    // Zero rows: the type failure must surface before the scan —
    // a row-driven read would report the `empty_input` skip instead.
    let batches = vec![RecordBatch::new_empty(schema.clone())];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[rs_entry(&schema)],
        &references,
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "rs.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "invalid_vlm_range_value");
}

/// Overlapping `ItemRef` lanes stay row-major within every source
/// batch even though the scan itself is lane-major. Batch ordinals and
/// global row coordinates still come only from source rows: the empty
/// batch scans nothing, a non-finding middle batch still advances the
/// base, and equal rows in each batch keep `ItemRef` order.
#[test]
fn overlapping_items_order_row_major_across_batches() {
    let check = "  all:\n    - name: variable_name\n      operator: equal_to\n      value: RSCAT\n      value_is_literal: true\n    - name: define_vlm_ccode\n      operator: not_equal_to\n      value: C999999\n      value_is_literal: true\n    - name: RSEVAL\n      operator: non_empty\n";
    let outcome =
        "Outcome:\n  Message: overlapping items\n  Output Variables: [define_vlm_ccode, RSEVAL]\n";
    let yaml = rule_yaml(outcome, check);
    let schema = rs_schema(&["STUDYID", "RSCAT", "RSTESTCD", "RSEVAL"]);
    let applicable = |evaluator: &str| {
        vec![
            ("STUDYID", utf8(&[Some("1")])),
            ("RSCAT", utf8(&[Some("CC-CLASS")])),
            ("RSTESTCD", utf8(&[Some("HAMD101")])),
            ("RSEVAL", utf8(&[Some(evaluator)])),
        ]
    };
    let batch0 = batch(
        schema.clone(),
        vec![
            ("STUDYID", utf8(&[Some("1"), Some("1")])),
            ("RSCAT", utf8(&[Some("CC-CLASS"), Some("CC-CLASS")])),
            ("RSTESTCD", utf8(&[Some("HAMD101"), Some("HAMD101")])),
            ("RSEVAL", utf8(&[Some("POP0"), Some("POP1")])),
        ],
    );
    let empty = RecordBatch::new_empty(schema.clone());
    // This middle row is applicable only under the C999999 item,
    // whose ccode leaf rejects it. It contributes no finding but its
    // source row still advances the following batch's global base.
    let middle = batch(
        schema.clone(),
        vec![
            ("STUDYID", utf8(&[Some("1")])),
            ("RSCAT", utf8(&[Some("OTHER")])),
            ("RSTESTCD", utf8(&[Some("BDI101")])),
            ("RSEVAL", utf8(&[Some("POP-MIDDLE")])),
        ],
    );
    let batch2 = batch(schema.clone(), applicable("POP3"));
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[rs_entry(&schema)],
        &references(),
        &Budget::default(),
        loader(vec![batch0, empty, middle, batch2]),
    )
    .expect("the loader does not fail");
    let report = select(report, "rs.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    let expected = [
        (0, 0, 0, OutputValue::Text("C118971".to_string())),
        (0, 0, 0, OutputValue::Text("C118972".to_string())),
        (0, 1, 1, OutputValue::Text("C118971".to_string())),
        (0, 1, 1, OutputValue::Text("C118972".to_string())),
        (3, 0, 3, OutputValue::Text("C118971".to_string())),
        (3, 0, 3, OutputValue::Text("C118972".to_string())),
    ];
    assert_eq!(findings.len(), expected.len());
    for (finding, (batch_ordinal, row_in_batch, global_row, value)) in
        findings.iter().zip(expected.iter())
    {
        assert_eq!(finding.origin().batch_ordinal, *batch_ordinal);
        assert_eq!(finding.origin().row_in_batch, *row_in_batch);
        assert_eq!(finding.origin().global_row, *global_row);
        assert_eq!(finding.values()[0].value(), value);
    }
}

/// Null-ccode lanes are ordinary fan-out lanes: repeated references
/// to one codelistless item are never deduplicated, and the null
/// findings keep their exact `ItemRef` positions among the non-null
/// ccode findings. A null text value is absent for `not_equal_to`,
/// so those lanes violate just like the differing non-null ccodes.
#[test]
fn duplicate_null_ccode_lanes_keep_itemref_order() {
    let cc_item = r#"<ItemRef ItemOID="IT.RS.RSCAT.CC">
          <def:WhereClauseRef WhereClauseOID="WC.RSCAT.CC"/>
          <def:WhereClauseRef WhereClauseOID="WC.GONE.IGNORED"/>
        </ItemRef>"#;
    let nocl_item = r#"<ItemRef ItemOID="IT.RS.RSCAT.NOCL">
          <def:WhereClauseRef WhereClauseOID="WC.RSCAT.CC"/>
        </ItemRef>"#;
    let xml = DEFINE_XML.replace(
        cc_item,
        &format!("{nocl_item}\n        {cc_item}\n        {nocl_item}"),
    );
    assert_ne!(xml, DEFINE_XML, "the item mutation must apply");
    let cc_def = r#"<ItemDef OID="IT.RS.RSCAT.CC" Name="RSCAT">
        <CodeListRef CodeListOID="CL.CCAT"/>
      </ItemDef>"#;
    let xml = xml.replace(
        cc_def,
        &format!("{cc_def}\n      <ItemDef OID=\"IT.RS.RSCAT.NOCL\" Name=\"RSCAT\"/>"),
    );
    let references = ReferenceData::new().with_define(Arc::new(
        DefineMetadata::from_xml(&xml, None, None, &Budget::default())
            .expect("the null-ccode fixture parses"),
    ));
    let check = "  all:\n    - name: variable_name\n      operator: equal_to\n      value: RSCAT\n      value_is_literal: true\n    - name: define_vlm_ccode\n      operator: not_equal_to\n      value: C999999\n      value_is_literal: true\n    - name: RSEVAL\n      operator: non_empty\n";
    let outcome = "Outcome:\n  Message: null ccodes\n  Output Variables: [define_vlm_ccode]\n";
    let yaml = rule_yaml(outcome, check);
    let schema = rs_schema(&["STUDYID", "RSCAT", "RSTESTCD", "RSEVAL"]);
    let batches = table(
        schema.clone(),
        vec![
            ("STUDYID", utf8(&[Some("1")])),
            ("RSCAT", utf8(&[Some("CC-CLASS")])),
            ("RSTESTCD", utf8(&[Some("HAMD101")])),
            ("RSEVAL", utf8(&[Some("POP")])),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[rs_entry(&schema)],
        &references,
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "rs.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let expected = [
        OutputValue::Null,
        OutputValue::Text("C118971".to_string()),
        OutputValue::Null,
        OutputValue::Text("C118972".to_string()),
    ];
    let findings = report.record_findings();
    assert_eq!(findings.len(), expected.len());
    for (finding, value) in findings.iter().zip(expected.iter()) {
        assert_eq!(finding.values()[0].value(), value);
    }
}

/// Applicability is per lane, not per scan: an earlier `ItemRef` whose
/// where clause matches no row must not suppress a later lane's
/// applicable row or its finding.
#[test]
fn one_all_inapplicable_lane_does_not_suppress_another_lane() {
    let xml = DEFINE_XML.replace(
        r#"<RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSTESTCD">
          <CheckValue>HAMD101</CheckValue>
        </RangeCheck>"#,
        r#"<RangeCheck Comparator="EQ" def:ItemOID="IT.RS.RSTESTCD">
          <CheckValue>NEVER-MATCHES</CheckValue>
        </RangeCheck>"#,
    );
    assert_ne!(xml, DEFINE_XML, "the mutation must apply");
    let references = ReferenceData::new().with_define(Arc::new(
        DefineMetadata::from_xml(&xml, None, None, &Budget::default())
            .expect("the mutated fixture parses"),
    ));
    let check = "  all:\n    - name: variable_name\n      operator: equal_to\n      value: RSCAT\n      value_is_literal: true\n    - name: define_vlm_ccode\n      operator: equal_to\n      value: C118972\n      value_is_literal: true\n    - name: RSEVAL\n      operator: non_empty\n";
    let outcome =
        "Outcome:\n  Message: second lane applies\n  Output Variables: [define_vlm_ccode]\n";
    let yaml = rule_yaml(outcome, check);
    let schema = rs_schema(&["STUDYID", "RSCAT", "RSTESTCD", "RSEVAL"]);
    let batches = table(
        schema.clone(),
        vec![
            ("STUDYID", utf8(&[Some("1")])),
            ("RSCAT", utf8(&[Some("CC-CLASS")])),
            ("RSTESTCD", utf8(&[Some("HAMD101")])),
            ("RSEVAL", utf8(&[Some("POP")])),
        ],
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[rs_entry(&schema)],
        &references,
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "rs.xpt");
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(
        findings[0].values()[0].value(),
        &OutputValue::Text("C118972".to_string())
    );
}

/// Output resolution is still the legacy pre-scan resolution: names
/// that differ textually but expand to one submitted sibling duplicate
/// by resolved index and reject even when the source has no rows to
/// scan. Literal duplicate output names are rejected earlier by the
/// shared definition validator, so expansion is the reachable runtime
/// duplicate shape.
#[test]
fn expanded_duplicate_output_rejects_before_row_scanning() {
    let outcome = "Outcome:\n  Message: duplicate output\n  Output Variables: [RSEVAL, --EVAL]\n";
    let yaml = rule_yaml(outcome, CHECK_2126);
    let schema = rs_schema(&["STUDYID", "RSCAT", "RSTESTCD", "RSEVAL"]);
    let entry = rs_entry(&schema).with_domain("RS");
    let batches = vec![RecordBatch::new_empty(schema.clone())];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry],
        &references(),
        &Budget::default(),
        loader(batches),
    )
    .expect("the loader does not fail");
    let report = select(report, "rs.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("an output diagnostic");
    assert_eq!(diagnostic.code, "invalid_output");
    assert!(
        diagnostic.message.contains("duplicate column"),
        "unexpected diagnostic: {}",
        diagnostic.message
    );
}
