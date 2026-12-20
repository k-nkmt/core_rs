//! `Variable Metadata Check against Define XML and Library
//! Metadata`: the three-way projection over the
//! submitted-or-expected variable union — reduced CORE-900001 /
//! 002030 / 002077 / 002107 shapes. Define-only rows keep
//! `variable_name`/`variable_order_number`/`variable_is_empty` null,
//! `variable_name empty` reaches them through the null while
//! `not_exists` binds the internal `__submitted_variable` flag, and
//! `variable_is_empty` loads the dataset table only when a Check or
//! Output names it.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::{DataType, Field, Schema};
use core_rs::{
    Budget, CheckOutcome, DatasetEntry, DefineMetadata, ExecutionStatus, LibraryMetadata,
    OutputValue, ReferenceData, evaluate_rule_on_submission_with_references,
};
use std::collections::HashMap;
use std::sync::Arc;

fn never(_: &str) -> Result<Option<Vec<RecordBatch>>, String> {
    panic!("the three-way check must not load a table here")
}

fn rule_yaml(sensitivity: &str, scope_domain: &str, outcome: &str, check: &str) -> String {
    format!(
        "Core:\n  Id: TRITEST\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Variable Metadata Check against Define XML and Library Metadata\n\
         Sensitivity: {sensitivity}\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [{scope_domain}]\n\
         {outcome}\
         Check:\n{check}"
    )
}

/// A 2.1 define: `LB` expects the five submitted names plus
/// `LBTIM` (Timing), `LBABS`, `LBNO` (`HasNoData="Yes"`, origin not
/// collected), `LBTEXT` (explicit empty `HasNoData`), and `LBMIS`.
const DEFINE_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S1">
    <MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
      <ItemGroupDef OID="IG.LB" Name="LB">
        <ItemRef ItemOID="IT.LB.VISITNUM" OrderNumber="1"/>
        <ItemRef ItemOID="IT.LB.LBEMP" OrderNumber="2"/>
        <ItemRef ItemOID="IT.LB.LBVAL" OrderNumber="3"/>
        <ItemRef ItemOID="IT.LB.LBZERO" OrderNumber="4"/>
        <ItemRef ItemOID="IT.LB.LBNUL" OrderNumber="5"/>
        <ItemRef ItemOID="IT.LB.LBTIM" OrderNumber="6" Role="Timing"/>
        <ItemRef ItemOID="IT.LB.LBABS" OrderNumber="7" Role="Result Qualifier"/>
        <ItemRef ItemOID="IT.LB.LBNO" OrderNumber="8" def:HasNoData="Yes"/>
        <ItemRef ItemOID="IT.LB.LBTEXT" OrderNumber="9" def:HasNoData=""/>
        <ItemRef ItemOID="IT.LB.LBMIS" OrderNumber="10"/>
        <ItemRef ItemOID="IT.LB.LBUNK" OrderNumber="11"/>
      </ItemGroupDef>
      <ItemDef OID="IT.LB.VISITNUM" Name="VISITNUM">
        <Description><TranslatedText>Visit Number</TranslatedText></Description>
        <def:Origin Type="Collected"/>
      </ItemDef>
      <ItemDef OID="IT.LB.LBEMP" Name="LBEMP"><def:Origin Type="Collected"/></ItemDef>
      <ItemDef OID="IT.LB.LBVAL" Name="LBVAL"><def:Origin Type="Collected"/></ItemDef>
      <ItemDef OID="IT.LB.LBZERO" Name="LBZERO"><def:Origin Type="Collected"/></ItemDef>
      <ItemDef OID="IT.LB.LBNUL" Name="LBNUL"><def:Origin Type="Collected"/></ItemDef>
      <ItemDef OID="IT.LB.LBTIM" Name="LBTIM">
        <Description><TranslatedText>Timing</TranslatedText></Description>
        <def:Origin Type="Collected"/>
      </ItemDef>
      <ItemDef OID="IT.LB.LBABS" Name="LBABS"><def:Origin Type="Collected"/></ItemDef>
      <ItemDef OID="IT.LB.LBNO" Name="LBNO"><def:Origin Type="PreAssigned"/></ItemDef>
      <ItemDef OID="IT.LB.LBTEXT" Name="LBTEXT"><def:Origin Type="Collected"/></ItemDef>
      <ItemDef OID="IT.LB.LBMIS" Name="LBMIS"><def:Origin Type="Collected"/></ItemDef>
      <ItemDef OID="IT.LB.LBUNK" Name="LBUNK"/>
    </MetaDataVersion>
  </Study>
</ODM>
"#;

/// The matching library: every expected variable under LB's
/// Findings domain — `Perm` core on the 002006/002107 targets,
/// `Exp` on the 002030 ones, `Timing` role on LBTIM.
const IG_JSON: &str = r#"{
    "version": "3.4",
    "_links": {
        "self": {"href": "/mdr/sdtmig/3-4"},
        "model": {"href": "/mdr/sdtm/2-0"}
    },
    "classes": [
        {
            "name": "Findings",
            "ordinal": "1",
            "datasets": [
                {
                    "name": "LB",
                    "ordinal": "1",
                    "datasetVariables": [
                        {"name": "VISITNUM", "ordinal": "1", "simpleDatatype": "Num", "core": "Req", "role": "Topic"},
                        {"name": "LBEMP", "ordinal": "2", "simpleDatatype": "Char", "core": "Perm"},
                        {"name": "LBVAL", "ordinal": "3", "simpleDatatype": "Char", "core": "Perm"},
                        {"name": "LBZERO", "ordinal": "4", "simpleDatatype": "Num", "core": "Perm"},
                        {"name": "LBNUL", "ordinal": "5", "simpleDatatype": "Char", "core": "Exp"},
                        {"name": "LBTIM", "ordinal": "6", "simpleDatatype": "Char", "core": "Exp", "role": "Timing"},
                        {"name": "LBABS", "ordinal": "7", "simpleDatatype": "Num", "core": "Perm"},
                        {"name": "LBNO", "ordinal": "8", "simpleDatatype": "Char", "core": "Perm"},
                        {"name": "LBTEXT", "ordinal": "9", "simpleDatatype": "Char", "core": "Perm"},
                        {"name": "LBMIS", "ordinal": "10", "simpleDatatype": "Char", "core": "Exp"},
                        {"name": "LBUNK", "ordinal": "11", "simpleDatatype": "Char", "core": "Perm"}
                    ]
                }
            ]
        }
    ]
}"#;

fn define() -> Arc<DefineMetadata> {
    Arc::new(
        DefineMetadata::from_xml(DEFINE_XML, None, None, &Budget::default())
            .expect("the fixture parses"),
    )
}

fn library() -> Arc<LibraryMetadata> {
    Arc::new(
        LibraryMetadata::from_json("sdtmig", "3.4", IG_JSON, None, &Budget::default()).unwrap(),
    )
}

fn references() -> ReferenceData {
    ReferenceData::new()
        .with_define(define())
        .with_library(library())
}

/// The submitted LB schema: five fields, `domain` schema metadata.
fn lb_schema() -> Arc<Schema> {
    Arc::new(
        Schema::new(vec![
            Field::new("VISITNUM", DataType::Utf8, true),
            Field::new("LBEMP", DataType::Utf8, true),
            Field::new("LBVAL", DataType::Utf8, true),
            Field::new("LBZERO", DataType::Int64, true),
            Field::new("LBNUL", DataType::Utf8, true),
        ])
        .with_metadata(HashMap::from([("domain".to_string(), "LB".to_string())])),
    )
}

/// The dataset body in two batches: `LBEMP` and `LBNUL` are empty
/// across both (nulls then empty strings), `LBVAL` only partially
/// (null then populated), `LBZERO` carries `0` — data, not empty.
fn lb_table() -> Vec<RecordBatch> {
    let schema = lb_schema();
    let batch = |columns: Vec<arrow_array::ArrayRef>| {
        RecordBatch::try_new(schema.clone(), columns).unwrap()
    };
    vec![
        batch(vec![
            utf8(&[Some("1")]),
            utf8(&[None]),
            utf8(&[None]),
            int64(&[Some(0)]),
            utf8(&[None]),
        ]),
        batch(vec![
            utf8(&[Some("2")]),
            utf8(&[Some("")]),
            utf8(&[Some("x")]),
            int64(&[Some(0)]),
            utf8(&[Some("")]),
        ]),
    ]
}

fn lb_entry<'a>(schema: &'a Arc<Schema>) -> DatasetEntry<'a> {
    DatasetEntry::new("lb.xpt")
        .with_schema(schema)
        .with_name("LB")
        .with_domain("LB")
}

fn table_loader(
    batches: Vec<RecordBatch>,
) -> impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, String> {
    let mut cached = Some(batches);
    move |_| Ok(cached.take())
}

fn names(report: &core_rs::RuleReport) -> Vec<String> {
    report
        .variable_findings()
        .iter()
        .map(|finding| finding.variable_name().to_string())
        .collect()
}

fn orders(report: &core_rs::RuleReport) -> Vec<usize> {
    report
        .variable_findings()
        .iter()
        .map(|finding| finding.variable_order_number())
        .collect()
}

const PERM_CHECK: &str = "  all:\n    - name: define_variable_name\n      operator: non_empty\n    - name: library_variable_core\n      operator: equal_to\n      value: 'Perm'\n      value_is_literal: true\n    - name: define_variable_has_no_data\n      operator: empty\n    - any:\n        - name: variable_name\n          operator: empty\n        - name: variable_is_empty\n          operator: equal_to\n          value: true\n";

const PERM_OUTCOME: &str = "Outcome:\n  Message: missing or empty\n  Output Variables: [variable_name, variable_is_empty, define_variable_name, define_variable_has_no_data, library_variable_core]\n";

/// The CORE-900001 shape: a submitted all-empty column, a Define-only
/// expected name, and an explicit empty `HasNoData` flag — while
/// `HasNoData="Yes"`, `Exp` core, partial data, and numeric `0` all
/// pass.
#[test]
fn perm_missing_or_empty_variables_flag() {
    let yaml = rule_yaml("Record", "ALL", PERM_OUTCOME, PERM_CHECK);
    let schema = lb_schema();
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[lb_entry(&schema).with_file_size(1)],
        &references(),
        &Budget::default(),
        table_loader(lb_table()),
    )
    .unwrap();
    let report = select(report, "lb.xpt");

    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(names(&report), ["LBEMP", "LBABS", "LBTEXT", "LBUNK"]);
    // Projection-row ordering: submitted fields first, then the
    // Define-only ItemRef names.
    assert_eq!(orders(&report), [2, 7, 9, 11]);

    let findings = report.variable_findings();
    // The submitted all-empty column reports its name, `Boolean`
    // emptiness, and a null `HasNoData`.
    let lbemp = &findings[0];
    assert_eq!(
        lbemp.values()[0].value(),
        &OutputValue::Text("LBEMP".into())
    );
    assert_eq!(lbemp.values()[1].value(), &OutputValue::Boolean(true));
    assert_eq!(lbemp.values()[3].value(), &OutputValue::Null);
    // The Define-only name: `variable_name`/`variable_is_empty`
    // project typed nulls, the Define attributes stay populated.
    let lbabs = &findings[1];
    assert_eq!(lbabs.values()[0].value(), &OutputValue::Null);
    assert_eq!(lbabs.values()[1].value(), &OutputValue::Null);
    assert_eq!(
        lbabs.values()[2].value(),
        &OutputValue::Text("LBABS".into())
    );
    assert_eq!(lbabs.values()[3].value(), &OutputValue::Null);
    // An explicit empty `HasNoData` does not suppress — it projects
    // as the empty string.
    let lbtext = &findings[2];
    assert_eq!(lbtext.values()[3].value(), &OutputValue::Text("".into()));
}

const EXP_CHECK: &str = "  all:\n    - name: define_variable_name\n      operator: non_empty\n    - name: library_variable_core\n      operator: equal_to\n      value: 'Exp'\n      value_is_literal: true\n    - name: define_variable_has_no_data\n      operator: empty\n    - any:\n        - name: variable_name\n          operator: not_exists\n        - name: variable_is_empty\n          operator: equal_to\n          value: true\n";

const EXP_OUTCOME: &str = "Outcome:\n  Message: expected and missing or empty\n  Output Variables: [define_variable_name, define_variable_has_no_data, library_variable_core, variable_name, variable_is_empty]\n";

/// The CORE-900002 shape: `variable_name not_exists` flags only the
/// Define-only rows — every submitted row declares the column — and
/// `variable_is_empty` still flags the submitted all-empty `LBNUL`.
#[test]
fn exp_not_exists_flags_define_only_and_empty() {
    let yaml = rule_yaml("Record", "ALL", EXP_OUTCOME, EXP_CHECK);
    let schema = lb_schema();
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[lb_entry(&schema)],
        &references(),
        &Budget::default(),
        table_loader(lb_table()),
    )
    .unwrap();
    let report = select(report, "lb.xpt");

    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    // LBNUL (submitted, all-empty, Exp), LBTIM and LBMIS (Define-only,
    // Exp): the two submitted Exp rows that carry data pass.
    assert_eq!(names(&report), ["LBNUL", "LBTIM", "LBMIS"]);
    assert_eq!(orders(&report), [5, 6, 10]);

    let lbmis = &report.variable_findings()[2];
    assert_eq!(lbmis.values()[3].value(), &OutputValue::Null);
    assert_eq!(lbmis.values()[4].value(), &OutputValue::Null);
}

const COLLECTED_CHECK: &str = "  all:\n    - name: define_variable_name\n      operator: non_empty\n    - name: library_variable_core\n      operator: equal_to\n      value: 'Perm'\n      value_is_literal: true\n    - name: define_variable_is_collected\n      operator: equal_to\n      value: true\n    - name: variable_name\n      operator: empty\n";

const COLLECTED_OUTCOME: &str = "Outcome:\n  Message: permissible and collected but absent\n  Output Variables: [define_variable_name, library_variable_core, define_variable_is_collected, variable_name]\n";

/// The CORE-900004 shape: no `variable_is_empty` leaf or output —
/// the check runs entirely off the projection, so the loader is
/// never consulted. `PreAssigned` `LBNO` is not collected and passes.
#[test]
fn perm_collected_absent_flags_without_table() {
    let yaml = rule_yaml("Record", "ALL", COLLECTED_OUTCOME, COLLECTED_CHECK);
    let schema = lb_schema();
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[lb_entry(&schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");

    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(names(&report), ["LBABS", "LBTEXT"]);
    let lbabs = &report.variable_findings()[0];
    assert_eq!(lbabs.values()[2].value(), &OutputValue::Boolean(true));
    assert_eq!(lbabs.values()[3].value(), &OutputValue::Null);
}

const TIMING_CHECK: &str = "  all:\n    - name: define_variable_is_collected\n      operator: equal_to\n      value: true\n    - name: define_variable_name\n      operator: non_empty\n    - name: library_variable_role\n      operator: equal_to\n      value: 'Timing'\n      value_is_literal: true\n    - name: define_variable_has_no_data\n      operator: empty\n    - any:\n        - name: variable_name\n          operator: empty\n        - name: variable_is_empty\n          operator: equal_to\n          value: true\n";

const TIMING_OUTCOME: &str = "Outcome:\n  Message: timing missing or empty\n  Output Variables: [define_variable_name, define_variable_is_collected, define_variable_role, define_variable_has_no_data, library_variable_role, variable_name, variable_is_empty]\n";

/// The CORE-900003 shape: the ItemRef `Role="Timing"` projects
/// through `define_variable_role`, and the Boolean `is_collected`
/// output types as `Boolean(true)` — the absence of `HasNoData`
/// projects `Null`.
#[test]
fn timing_collected_absent_flags() {
    let yaml = rule_yaml("Record", "ALL", TIMING_OUTCOME, TIMING_CHECK);
    let schema = lb_schema();
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[lb_entry(&schema)],
        &references(),
        &Budget::default(),
        table_loader(lb_table()),
    )
    .unwrap();
    let report = select(report, "lb.xpt");

    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(names(&report), ["LBTIM"]);
    let lbtim = &report.variable_findings()[0];
    assert_eq!(lbtim.values()[1].value(), &OutputValue::Boolean(true));
    assert_eq!(
        lbtim.values()[2].value(),
        &OutputValue::Text("Timing".into())
    );
    assert_eq!(lbtim.values()[3].value(), &OutputValue::Null);
    assert_eq!(
        lbtim.values()[4].value(),
        &OutputValue::Text("Timing".into())
    );
}

/// A `HasNoData="Yes"` Define-only variable still surfaces when the
/// check does not suppress on the flag — its raw text output is
/// `Text("Yes")`.
#[test]
fn has_no_data_yes_outputs_raw_text() {
    let yaml = rule_yaml(
        "Record",
        "ALL",
        "Outcome:\n  Message: absent\n  Output Variables: [variable_name, define_variable_has_no_data, define_variable_is_collected]\n",
        "  all:\n    - name: library_variable_core\n      operator: equal_to\n      value: 'Perm'\n      value_is_literal: true\n    - name: variable_name\n      operator: empty\n",
    );
    let schema = lb_schema();
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[lb_entry(&schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");

    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(names(&report), ["LBABS", "LBNO", "LBTEXT", "LBUNK"]);
    let lbno = &report.variable_findings()[1];
    assert_eq!(lbno.values()[1].value(), &OutputValue::Text("Yes".into()));
    assert_eq!(lbno.values()[2].value(), &OutputValue::Boolean(false));
}

/// `Sensitivity: Dataset` packs the failing variables into one
/// dataset finding — the same projection and row ordering apply.
#[test]
fn dataset_sensitivity_packs_findings() {
    let yaml = rule_yaml("Dataset", "ALL", COLLECTED_OUTCOME, COLLECTED_CHECK);
    let schema = lb_schema();
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[lb_entry(&schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");

    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a dataset finding");
    let names: Vec<_> = finding
        .variable_findings()
        .iter()
        .map(|finding| finding.variable_name())
        .collect();
    assert_eq!(names, ["LBABS", "LBTEXT"]);
}

/// `variable_is_empty` needed but no table supplied reports
/// `missing_input` — never an empty-column default.
#[test]
fn empty_check_without_table_is_missing_input() {
    let yaml = rule_yaml("Record", "ALL", PERM_OUTCOME, PERM_CHECK);
    let schema = lb_schema();
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[lb_entry(&schema)],
        &references(),
        &Budget::default(),
        |_| -> Result<Option<Vec<RecordBatch>>, String> { Ok(None) },
    )
    .unwrap();
    let report = select(report, "lb.xpt");

    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().map(|d| d.code), Some("missing_input"));
}

/// `variable_is_empty` named only by an Output still loads the
/// table — the flag's emptiness must be known to project it.
#[test]
fn empty_output_alone_needs_table() {
    let yaml = rule_yaml(
        "Record",
        "ALL",
        "Outcome:\n  Message: absent\n  Output Variables: [variable_name, variable_is_empty]\n",
        "  all:\n    - name: library_variable_core\n      operator: equal_to\n      value: 'Perm'\n      value_is_literal: true\n    - name: variable_name\n      operator: empty\n",
    );
    let schema = lb_schema();
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[lb_entry(&schema)],
        &references(),
        &Budget::default(),
        |_| -> Result<Option<Vec<RecordBatch>>, String> { Ok(None) },
    )
    .unwrap();
    let report = select(report, "lb.xpt");

    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().map(|d| d.code), Some("missing_input"));
}

/// A zero-row typed table reports every submitted column empty —
/// the all-empty flag holds vacuously.
#[test]
fn zero_row_table_counts_all_empty() {
    let yaml = rule_yaml("Record", "ALL", PERM_OUTCOME, PERM_CHECK);
    let schema = lb_schema();
    let empty_batch = RecordBatch::try_new(
        schema.clone(),
        schema
            .fields()
            .iter()
            .map(|f| match f.data_type() {
                DataType::Int64 => int64(&[]),
                _ => utf8(&[]),
            })
            .collect::<Vec<_>>(),
    )
    .unwrap();
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[lb_entry(&schema)],
        &references(),
        &Budget::default(),
        table_loader(vec![empty_batch]),
    )
    .unwrap();
    let report = select(report, "lb.xpt");

    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    // Every submitted Perm column reads empty vacuously — LBEMP,
    // LBVAL, and LBZERO join the Define-only Perm names.
    assert_eq!(
        names(&report),
        ["LBEMP", "LBVAL", "LBZERO", "LBABS", "LBTEXT", "LBUNK"]
    );
}

/// Missing references resolve before any schema or table work.
#[test]
fn missing_references_report_incomplete() {
    let yaml = rule_yaml("Record", "ALL", PERM_OUTCOME, PERM_CHECK);
    let schema = lb_schema();

    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[lb_entry(&schema)],
        &ReferenceData::new(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().map(|d| d.code), Some("missing_define"));

    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[lb_entry(&schema)],
        &ReferenceData::new().with_define(define()),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().map(|d| d.code), Some("missing_library"));
}

/// Rowspace-defining Define and Library inputs resolve before
/// schema-backed operation inputs, even when the operation is declared
/// on the rule and a later inventory member lacks its schema.
#[test]
fn rowspace_references_precede_schema_operation_preflight() {
    let yaml = rule_yaml("Record", "LB", PERM_OUTCOME, PERM_CHECK).replace(
        "Outcome:",
        "Operations:
  - id: $count
    operator: variable_count
    name: STUDYID
Outcome:",
    );
    let schema = lb_schema();
    let entries = [
        lb_entry(&schema),
        DatasetEntry::new("xx.xpt").with_domain("XX"),
    ];
    for (references, expected) in [
        (ReferenceData::new(), "missing_define"),
        (
            ReferenceData::new().with_define(define()),
            "missing_library",
        ),
    ] {
        let report = evaluate_rule_on_submission_with_references(
            &yaml,
            &entries,
            &references,
            &Budget::default(),
            never,
        )
        .unwrap();
        let report = select(report, "lb.xpt");
        assert_eq!(report.status(), ExecutionStatus::Incomplete);
        assert_eq!(report.diagnostic().map(|d| d.code), Some(expected));
    }
}

/// A Define document without the dataset's ItemGroupDef reports
/// `define_dataset_not_found`; no schema at all reports
/// `missing_schema` after both references resolve.
#[test]
fn missing_group_and_schema_report_incomplete() {
    let yaml = rule_yaml("Record", "ALL", PERM_OUTCOME, PERM_CHECK);
    let schema = lb_schema();
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("xx.xpt")
            .with_schema(&schema)
            .with_name("XX")
            .with_domain("XX")],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "xx.xpt");
    assert_eq!(
        report.diagnostic().map(|d| d.code),
        Some("define_dataset_not_found")
    );

    let bare: Arc<Schema> = Arc::new(Schema::new(vec![Field::new("A", DataType::Utf8, true)]));
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("lb.xpt")
            .with_schema(&bare)
            .with_name("LB")
            .with_item_group_oid("IG.LB")],
        &references(),
        &Budget::default(),
        table_loader(lb_table()),
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    // The schema declares no `domain` and the entry carries none:
    // the Library join's mandatory domain reports first.
    assert_eq!(
        report.diagnostic().map(|d| d.code),
        Some("missing_attribute")
    );
}

/// A scope-excluded entry skips before any reference resolution —
/// the panicking loader and missing references never matter.
#[test]
fn scope_excluded_entry_skips() {
    let yaml = rule_yaml("Record", "XX", PERM_OUTCOME, PERM_CHECK);
    let schema = lb_schema();
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[lb_entry(&schema)],
        &ReferenceData::new(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(report.diagnostic().map(|d| d.code), Some("out_of_scope"));
}

/// An output column outside the fixed three-way projection is a
/// malformed definition — rejected before any load, whether the
/// check produces findings or passes cleanly. A valid operation id
/// the Check never references is not.
#[test]
fn output_outside_projection_rejects_before_load() {
    let schema = lb_schema();
    // The empty check flags the Define-only rows; the non-empty
    // check passes every row. Neither outcome may defer the invalid
    // output — the definition is rejected before either runs.
    for check in [
        "  all:\n    - name: variable_name\n      operator: empty\n",
        "  all:\n    - name: variable_name\n      operator: non_empty\n",
    ] {
        let yaml = rule_yaml(
            "Record",
            "ALL",
            "Outcome:\n  Message: m\n  Output Variables: [not_a_column]\n",
            check,
        );
        let report = evaluate_rule_on_submission_with_references(
            &yaml,
            &[lb_entry(&schema)],
            &references(),
            &Budget::default(),
            never,
        )
        .unwrap();
        assert_eq!(
            report.status(),
            ExecutionStatus::Error,
            "check {check:?} must not defer the invalid output"
        );
        assert!(report.reports().is_empty());
        let diagnostic = report.diagnostic().expect("a rejected definition");
        assert_eq!(diagnostic.code, "invalid_definition");
    }
}

/// A `record_count` operation reads the target table like any other
/// rule type — the producer rule type does not gate it. The two-row
/// table counts `2`: the `not_equal_to 3` leaf holds on every
/// projection row, so all eleven union rows flag with the typed
/// count beside the variable name; `not_equal_to 2` passes. The count
/// needs the physical table, so the loader runs exactly once per
/// evaluation.
#[test]
fn record_count_composes_over_the_target_table() {
    let count_yaml = |operator_value: &str| {
        format!(
            "Core:\n  Id: TRITEST\n  Version: \"1\"\n  Status: Draft\n\
             Description: a test rule\n\
             Executability: Fully Executable\n\
             Authorities:\n  - Organization: CDISC\n\
             Rule Type: Variable Metadata Check against Define XML and Library Metadata\n\
             Sensitivity: Record\n\
             Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
             Operations:\n  - id: $count\n    operator: record_count\n\
             Outcome:\n  Message: counted\n  Output Variables: [define_variable_name, $count]\n\
             Check:\n  all:\n    - name: $count\n      operator: not_equal_to\n      value: {operator_value}\n"
        )
    };
    let schema = lb_schema();
    let calls = std::cell::Cell::new(0);
    let counting_loader = |_: &str| -> Result<Option<Vec<RecordBatch>>, String> {
        calls.set(calls.get() + 1);
        Ok(Some(lb_table()))
    };

    let report = evaluate_rule_on_submission_with_references(
        &count_yaml("3"),
        &[lb_entry(&schema)],
        &references(),
        &Budget::default(),
        counting_loader,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(calls.get(), 1);
    assert_eq!(
        names(&report),
        [
            "VISITNUM", "LBEMP", "LBVAL", "LBZERO", "LBNUL", "LBTIM", "LBABS", "LBNO", "LBTEXT",
            "LBMIS", "LBUNK"
        ]
    );
    for finding in report.variable_findings() {
        assert_eq!(finding.values()[0].name(), "define_variable_name");
        assert_eq!(finding.values()[1].name(), "$count");
        assert_eq!(finding.values()[1].value(), &OutputValue::Int64(2));
    }

    let report = evaluate_rule_on_submission_with_references(
        &count_yaml("2"),
        &[lb_entry(&schema)],
        &references(),
        &Budget::default(),
        counting_loader,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.variable_findings().is_empty());
    assert_eq!(calls.get(), 2);
}

/// A duplicate submitted Arrow field name is an ambiguous column —
/// the projection rejects rather than first-wins the identity join.
#[test]
fn duplicate_submitted_field_rejects() {
    let yaml = rule_yaml("Record", "ALL", COLLECTED_OUTCOME, COLLECTED_CHECK);
    let schema = Arc::new(
        Schema::new(vec![
            Field::new("VISITNUM", DataType::Utf8, true),
            Field::new("VISITNUM", DataType::Utf8, true),
        ])
        .with_metadata(HashMap::from([("domain".to_string(), "LB".to_string())])),
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[lb_entry(&schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().map(|d| d.code),
        Some("evaluation_error")
    );
}

/// A dataset table whose field list disagrees with the submitted
/// schema reports a definition error rather than indexing blindly.
#[test]
fn mismatched_table_fields_reject() {
    let yaml = rule_yaml("Record", "ALL", PERM_OUTCOME, PERM_CHECK);
    let schema = lb_schema();
    let other = Arc::new(Schema::new(vec![Field::new("OTHER", DataType::Utf8, true)]));
    let wrong = RecordBatch::try_new(other, vec![utf8(&[Some("x")])]).unwrap();
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[lb_entry(&schema)],
        &references(),
        &Budget::default(),
        table_loader(vec![wrong]),
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().map(|d| d.code),
        Some("evaluation_error")
    );
}

/// `equal_to false` on `define_variable_is_collected` is an exact
/// match — `PreAssigned` `LBNO` (Boolean `false`) fails while
/// `LBUNK` (no `def:Origin`, `null`) never equals `false`.
#[test]
fn collected_equal_false_ignores_null() {
    let yaml = rule_yaml(
        "Record",
        "ALL",
        "Outcome:\n  Message: not collected\n  Output Variables: [variable_name, define_variable_is_collected]\n",
        "  all:\n    - name: define_variable_name\n      operator: non_empty\n    - name: define_variable_is_collected\n      operator: equal_to\n      value: false\n",
    );
    let schema = lb_schema();
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[lb_entry(&schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");

    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(names(&report), ["LBNO"]);
    let lbno = &report.variable_findings()[0];
    assert_eq!(lbno.values()[1].value(), &OutputValue::Boolean(false));
}

/// `not_equal_to false` uses the equality absence contract directly:
/// collected rows and the no-`Origin` null row violate; the exact
/// `false` `PreAssigned` row passes.
#[test]
fn collected_not_equal_false_uses_null_absence_semantics() {
    let yaml = rule_yaml(
        "Record",
        "ALL",
        "Outcome:
  Message: collected or unknown
  Output Variables: [variable_name, define_variable_is_collected]
",
        "  all:
    - name: define_variable_is_collected
      operator: not_equal_to
      value: false
",
    );
    let schema = lb_schema();
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[lb_entry(&schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");

    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        names(&report),
        [
            "VISITNUM", "LBEMP", "LBVAL", "LBZERO", "LBNUL", "LBTIM", "LBABS", "LBTEXT", "LBMIS",
            "LBUNK"
        ]
    );
    assert!(!names(&report).iter().any(|name| name == "LBNO"));
}

/// Missing schema or domain reports before the loader is touched
/// even when `variable_is_empty` is consumed.
#[test]
fn missing_metadata_never_loads() {
    let yaml = rule_yaml("Record", "ALL", PERM_OUTCOME, PERM_CHECK);

    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("lb.xpt")
            .with_name("LB")
            .with_domain("LB")],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().map(|d| d.code), Some("missing_schema"));

    let schema = lb_schema();
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("lb.xpt")
            .with_schema(&schema)
            .with_name("LB")
            .with_item_group_oid("IG.LB")],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().map(|d| d.code),
        Some("missing_attribute")
    );
}

/// The three-way projection admits scalar operations by type, not by
/// the `record_count` producer name: `extract_metadata` evaluates from
/// submission metadata without touching the table, folds into the
/// row-invariant comparison, and broadcasts as an integer `$id` output.
#[test]
fn extracted_size_composes_in_three_way_metadata_by_capability() {
    let outcome = "Outcome:\n  Message: count\n  Output Variables: [define_variable_name, $size]\n";
    let check = "  all:\n    - name: $size\n      operator: equal_to\n      value: 1\n";
    let yaml = rule_yaml("Record", "ALL", outcome, check).replace(
        "Outcome:\n",
        "Operations:\n  - id: $size\n    operator: extract_metadata\n    name: dataset_size\nOutcome:\n",
    );
    let schema = lb_schema();
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[lb_entry(&schema).with_file_size(1)],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.variable_findings().len(), 11);
    for finding in report.variable_findings() {
        assert_eq!(finding.values()[1].value(), &OutputValue::Int64(1));
    }
}
