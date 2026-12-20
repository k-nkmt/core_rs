//! `Define Item Metadata Check`: the schema-only projection over an
//! `ItemGroupDef`'s `ItemRef` list — reduced CORE-900001 / CORE-900002
//! shapes. Rows come in ItemRef declaration order; each finding
//! carries `define_origin` naming the `ItemGroupDef`/`ItemDef` pair.
//! `define_variable_codelist_coded_values` joins the codelist's
//! declared `CodedValue`s with commas and no spaces; a missing
//! `CodeListRef` projects null while a `CodeListRef` to a missing
//! target reports `missing_reference` only when a codelist column is
//! actually named by the Check or Output. No Arrow schema or table
//! body is ever needed — every test uses a panicking loader.

use crate::common::*;
use arrow_array::RecordBatch;
use core_rs::{
    Budget, CheckOutcome, DatasetEntry, DefineMetadata, ExecutionStatus, OutputValue,
    ReferenceData, evaluate_rule_on_submission_with_references,
};
use std::sync::Arc;

fn never(_: &str) -> Result<Option<Vec<RecordBatch>>, String> {
    panic!("the Define Item check must not load a table here")
}

fn rule_yaml(sensitivity: &str, outcome: &str, check: &str) -> String {
    rule_yaml_with_scope(
        sensitivity,
        "Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n",
        outcome,
        check,
    )
}

fn rule_yaml_with_scope(sensitivity: &str, scope: &str, outcome: &str, check: &str) -> String {
    format!(
        "Core:\n  Id: TRITEST\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Define Item Metadata Check\n\
         Sensitivity: {sensitivity}\n\
         {scope}\
         {outcome}\
         Check:\n{check}"
    )
}

/// `DM` declares `ETHNIC` bound to a codelist missing the `NOT
/// HISPANIC OR LATINO` token, `CETHNIC` whose codelist carries both
/// tokens plus a flanking `x`, a `CodeList`-free `BRTHDTC`, `RACE`
/// missing `BLACK OR AFRICAN AMERICAN` with one non-C-coded term,
/// and `CRACE` whose codelist spreads all five race terms. `SUPPDM`
/// reuses `IT.DM.ETHNIC` and collects `CETHNIC` against a codelist
/// holding only the `NOT` token. `XY` dangles a `CodeListRef` onto
/// the undeclared `CL.MISSING`; `EMPTY` has no `ItemRef`s at all.
///
/// `not_matches_regex` whole-cell patterns search anywhere in the
/// joined `define_variable_codelist_coded_values` text, so the
/// published `(^|,)token(,|$)` anchors keep their delimited-search
/// meaning: a `NOT`-prefixed term cannot satisfy the
/// `HISPANIC OR LATINO` anchor, and a mid-string term still counts.
const DEFINE_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S1">
    <MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
      <ItemGroupDef OID="IG.DM" Name="DM">
        <ItemRef ItemOID="IT.DM.ETHNIC" OrderNumber="1" Role="Identifier"/>
        <ItemRef ItemOID="IT.DM.CETHNIC" OrderNumber="2" Role="Identifier"/>
        <ItemRef ItemOID="IT.DM.BRTHDTC" OrderNumber="3" Role="Timing"/>
        <ItemRef ItemOID="IT.DM.RACE" OrderNumber="4" Role="Topic"/>
        <ItemRef ItemOID="IT.DM.CRACE" OrderNumber="5" Role="Identifier"/>
      </ItemGroupDef>
      <ItemGroupDef OID="IG.SUPPDM" Name="SUPPDM">
        <ItemRef ItemOID="IT.DM.ETHNIC" OrderNumber="1" Role="Identifier"/>
        <ItemRef ItemOID="IT.SUPPDM.CETHNIC" OrderNumber="2" Role="Identifier"/>
      </ItemGroupDef>
      <ItemGroupDef OID="IG.XY" Name="XY">
        <ItemRef ItemOID="IT.XY.DANGLE" OrderNumber="1" Role="Identifier"/>
      </ItemGroupDef>
      <ItemGroupDef OID="IG.EMPTY" Name="EMPTY"/>
      <ItemDef OID="IT.DM.ETHNIC" Name="ETHNIC">
        <Description><TranslatedText>Ethnicity</TranslatedText></Description>
        <def:Origin Type="Collected"/>
        <CodeListRef CodeListOID="CL.ETHNIC"/>
      </ItemDef>
      <ItemDef OID="IT.DM.CETHNIC" Name="CETHNIC">
        <def:Origin Type="Collected"/>
        <CodeListRef CodeListOID="CL.CETHNIC"/>
      </ItemDef>
      <ItemDef OID="IT.DM.BRTHDTC" Name="BRTHDTC">
        <def:Origin Type="PreAssigned"/>
      </ItemDef>
      <ItemDef OID="IT.DM.RACE" Name="RACE">
        <def:Origin Type="Collected"/>
        <CodeListRef CodeListOID="CL.RACE"/>
      </ItemDef>
      <ItemDef OID="IT.DM.CRACE" Name="CRACE">
        <def:Origin Type="Collected"/>
        <CodeListRef CodeListOID="CL.CRACE"/>
      </ItemDef>
      <ItemDef OID="IT.SUPPDM.CETHNIC" Name="CETHNIC">
        <def:Origin Type="Collected"/>
        <CodeListRef CodeListOID="CL.CETHNIC2"/>
      </ItemDef>
      <ItemDef OID="IT.XY.DANGLE" Name="DANGLE">
        <def:Origin Type="Collected"/>
        <CodeListRef CodeListOID="CL.MISSING"/>
      </ItemDef>
      <CodeList OID="CL.ETHNIC" Name="Ethnic" DataType="text">
        <CodeListItem CodedValue="HISPANIC OR LATINO" OrderNumber="1">
          <Alias Context="nci:ExtCodeID" Name="C49560"/>
        </CodeListItem>
        <CodeListItem CodedValue="x" OrderNumber="2"/>
        <Alias Context="nci:ExtCodeID" Name="C66790"/>
      </CodeList>
      <CodeList OID="CL.CETHNIC" Name="Collected Ethnic" DataType="text">
        <EnumeratedItem CodedValue="HISPANIC OR LATINO" OrderNumber="1">
          <Alias Context="nci:ExtCodeID" Name="C49560"/>
        </EnumeratedItem>
        <EnumeratedItem CodedValue="NOT HISPANIC OR LATINO" OrderNumber="2">
          <Alias Context="nci:ExtCodeID" Name="C53222"/>
        </EnumeratedItem>
        <CodeListItem CodedValue="x" OrderNumber="3"/>
      </CodeList>
      <CodeList OID="CL.CETHNIC2" Name="Supplemental Ethnic" DataType="text">
        <CodeListItem CodedValue="NOT HISPANIC OR LATINO" OrderNumber="1">
          <Alias Context="nci:ExtCodeID" Name="C53222"/>
        </CodeListItem>
      </CodeList>
      <CodeList OID="CL.RACE" Name="Race" DataType="text">
        <EnumeratedItem CodedValue="AMERICAN INDIAN OR ALASKA NATIVE" OrderNumber="1">
          <Alias Context="nci:ExtCodeID" Name="C41259"/>
        </EnumeratedItem>
        <EnumeratedItem CodedValue="ASIAN" OrderNumber="2">
          <Alias Context="nci:ExtCodeID" Name="C41260"/>
        </EnumeratedItem>
        <EnumeratedItem CodedValue="NATIVE HAWAIIAN OR OTHER PACIFIC ISLANDER" OrderNumber="3"/>
        <EnumeratedItem CodedValue="WHITE" OrderNumber="4">
          <Alias Context="nci:ExtCodeID" Name="C41261"/>
        </EnumeratedItem>
        <CodeListItem CodedValue="OTHER" OrderNumber="5"/>
        <Alias Context="nci:ExtCodeID" Name="C66732"/>
      </CodeList>
      <CodeList OID="CL.CRACE" Name="Collected Race" DataType="text">
        <CodeListItem CodedValue="x" OrderNumber="1"/>
        <EnumeratedItem CodedValue="AMERICAN INDIAN OR ALASKA NATIVE" OrderNumber="2"/>
        <EnumeratedItem CodedValue="ASIAN" OrderNumber="3"/>
        <EnumeratedItem CodedValue="BLACK OR AFRICAN AMERICAN" OrderNumber="4"/>
        <EnumeratedItem CodedValue="NATIVE HAWAIIAN OR OTHER PACIFIC ISLANDER" OrderNumber="5"/>
        <EnumeratedItem CodedValue="WHITE" OrderNumber="6"/>
        <CodeListItem CodedValue="x" OrderNumber="7"/>
      </CodeList>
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

fn dm_entry<'a>() -> DatasetEntry<'a> {
    DatasetEntry::new("dm.xpt")
        .with_name("DM")
        .with_domain("DM")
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

/// Reduced CORE-900001, verbatim check syntax: `ETHNIC`'s codelist
/// lacks `NOT HISPANIC OR LATINO` so it flags with the joined coded
/// values; `CETHNIC`'s codelist carries both tokens plus a trailing
/// `x` and does not fail — the delimited substring search reaches
/// mid-string terms. The unrelated rows stay quiet.
const ETHNIC_CHECK: &str = "  all:\n    - any:\n      - name: define_variable_name\n        operator: equal_to\n        value: ETHNIC\n        value_is_literal: true\n      - name: define_variable_name\n        operator: equal_to\n        value: CETHNIC\n        value_is_literal: true\n    - any:\n      - name: define_variable_codelist_coded_values\n        operator: not_matches_regex\n        value: '(^|,)HISPANIC OR LATINO(,|$)'\n      - name: define_variable_codelist_coded_values\n        operator: not_matches_regex\n        value: '(^|,)NOT HISPANIC OR LATINO(,|$)'\n";

const ETHNIC_OUTCOME: &str = "Outcome:\n  Message: missing ethnicity option\n  Output Variables: [define_variable_name, define_variable_codelist_coded_values]\n";

#[test]
fn missing_ethnicity_option_flags_with_joined_values() {
    let yaml = rule_yaml("Record", ETHNIC_OUTCOME, ETHNIC_CHECK);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[dm_entry()],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "dm.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(names(&report), vec!["ETHNIC".to_string()]);
    assert_eq!(orders(&report), vec![1]);
    let finding = &report.variable_findings()[0];
    let origin = finding
        .define_origin()
        .expect("an ItemRef finding carries its Define origin");
    assert_eq!(origin.item_group_oid(), "IG.DM");
    assert_eq!(origin.item_oid(), "IT.DM.ETHNIC");
    assert_eq!(
        finding.values()[0].value(),
        &OutputValue::Text("ETHNIC".to_string())
    );
    assert_eq!(
        finding.values()[1].value(),
        &OutputValue::Text("HISPANIC OR LATINO,x".to_string()),
        "joined coded values keep declaration order with no spaces",
    );
}

/// A `NOT HISPANIC OR LATINO` token must not implicitly satisfy the
/// `(^|,)HISPANIC OR LATINO(,|$)` anchor: `SUPPDM`'s collected
/// `CETHNIC` flags with exactly that joined value, and the shared
/// `IT.DM.ETHNIC` row flags too — with `IG.SUPPDM` provenance.
#[test]
fn anchored_token_ignores_prefixed_terms() {
    let yaml = rule_yaml("Record", ETHNIC_OUTCOME, ETHNIC_CHECK);
    let entry = DatasetEntry::new("suppdm.xpt")
        .with_name("SUPPDM")
        .with_domain("SUPPDM");
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "suppdm.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(
        names(&report),
        vec!["ETHNIC".to_string(), "CETHNIC".to_string()]
    );
    assert_eq!(orders(&report), vec![1, 2]);
    let findings = report.variable_findings();
    let origin = findings[0].define_origin().expect("shared ItemDef");
    assert_eq!(origin.item_group_oid(), "IG.SUPPDM");
    assert_eq!(origin.item_oid(), "IT.DM.ETHNIC");
    assert_eq!(
        findings[1].values()[1].value(),
        &OutputValue::Text("NOT HISPANIC OR LATINO".to_string()),
    );
}

/// The same `ItemDef` is referenced by `DM` and `SUPPDM`; an
/// explicit `itemGroupOID` resolves the group alone and reports
/// `IG.DM` provenance even when the dataset name says `SUPPDM`.
#[test]
fn item_group_oid_resolution_overrides_the_name() {
    let yaml = rule_yaml("Record", ETHNIC_OUTCOME, ETHNIC_CHECK);
    let entry = DatasetEntry::new("suppdm.xpt")
        .with_name("SUPPDM")
        .with_item_group_oid("IG.DM");
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "suppdm.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(names(&report), vec!["ETHNIC".to_string()]);
    let origin = report.variable_findings()[0]
        .define_origin()
        .expect("an ItemRef finding carries its Define origin");
    assert_eq!(origin.item_group_oid(), "IG.DM");
    assert_eq!(origin.item_oid(), "IT.DM.ETHNIC");
}

/// Reduced CORE-900002: `RACE` is missing `BLACK OR AFRICAN
/// AMERICAN` — the finding's joined coded values match the mixed
/// `EnumeratedItem`/`CodeListItem` declaration order verbatim, and
/// the code-list output drops the terms without C-codes. `CRACE`
/// spreads all five terms across its codelist and does not fail.
const RACE_CHECK: &str = "  all:\n    - any:\n      - name: define_variable_name\n        operator: equal_to\n        value: RACE\n        value_is_literal: true\n      - name: define_variable_name\n        operator: equal_to\n        value: CRACE\n        value_is_literal: true\n    - any:\n      - name: define_variable_codelist_coded_values\n        operator: not_matches_regex\n        value: AMERICAN INDIAN OR ALASKA NATIVE\n      - name: define_variable_codelist_coded_values\n        operator: not_matches_regex\n        value: ASIAN\n      - name: define_variable_codelist_coded_values\n        operator: not_matches_regex\n        value: BLACK OR AFRICAN AMERICAN\n      - name: define_variable_codelist_coded_values\n        operator: not_matches_regex\n        value: NATIVE HAWAIIAN OR OTHER PACIFIC ISLANDER\n      - name: define_variable_codelist_coded_values\n        operator: not_matches_regex\n        value: WHITE\n";

#[test]
fn missing_race_option_flags_002093() {
    let outcome = "Outcome:\n  Message: missing race option\n  Output Variables: [define_variable_name, define_variable_codelist_coded_values, define_variable_codelist_coded_codes]\n";
    let yaml = rule_yaml("Record", outcome, RACE_CHECK);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[dm_entry()],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "dm.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(names(&report), vec!["RACE".to_string()]);
    assert_eq!(orders(&report), vec![4]);
    let finding = &report.variable_findings()[0];
    let origin = finding.define_origin().expect("define origin");
    assert_eq!(origin.item_group_oid(), "IG.DM");
    assert_eq!(origin.item_oid(), "IT.DM.RACE");
    assert_eq!(
        finding.values()[1].value(),
        &OutputValue::Text(
            "AMERICAN INDIAN OR ALASKA NATIVE,ASIAN,NATIVE HAWAIIAN OR OTHER PACIFIC ISLANDER,WHITE,OTHER"
                .to_string()
        ),
        "the joined values keep the mixed item declaration order",
    );
    let OutputValue::StringList(codes) = finding.values()[2].value() else {
        panic!("the code-list output is a string list");
    };
    assert_eq!(
        codes.values(),
        &[
            "C41259".to_string(),
            "C41260".to_string(),
            "C41261".to_string()
        ],
        "terms without a C-code contribute no list element",
    );
}

/// Native Boolean literals compare directly against the schema-only
/// `define_variable_is_collected` projection in both polarities.
#[test]
fn collected_boolean_literals_compare_directly() {
    for (operator, value, expected) in [
        (
            "equal_to",
            "true",
            vec![
                "ETHNIC".to_string(),
                "CETHNIC".to_string(),
                "RACE".to_string(),
                "CRACE".to_string(),
            ],
        ),
        ("not_equal_to", "true", vec!["BRTHDTC".to_string()]),
    ] {
        let outcome = "Outcome:
  Message: collected mismatch
  Output Variables: [define_variable_name, define_variable_is_collected]
";
        let check = format!(
            "  all:\n    - name: define_variable_is_collected\n      operator: {operator}\n      value: {value}\n"
        );
        let yaml = rule_yaml("Record", outcome, &check);
        let report = evaluate_rule_on_submission_with_references(
            &yaml,
            &[dm_entry()],
            &references(),
            &Budget::default(),
            never,
        )
        .unwrap();
        let report = select(report, "dm.xpt");
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "{operator} {value}"
        );
        assert_eq!(names(&report), expected, "{operator} {value}");
    }
}

/// A zero-row or absent submitted table changes nothing — the
/// projection only needs the Define reference.
#[test]
fn unloaded_data_table_changes_nothing() {
    let yaml = rule_yaml("Record", ETHNIC_OUTCOME, ETHNIC_CHECK);
    let no_table = evaluate_rule_on_submission_with_references(
        &yaml,
        &[dm_entry()],
        &references(),
        &Budget::default(),
        |_: &str| Ok::<Option<Vec<RecordBatch>>, String>(None),
    )
    .unwrap();
    let empty_table = evaluate_rule_on_submission_with_references(
        &yaml,
        &[dm_entry()],
        &references(),
        &Budget::default(),
        |_: &str| Ok::<Option<Vec<RecordBatch>>, String>(Some(vec![])),
    )
    .unwrap();
    let report = select(no_table, "dm.xpt");
    assert_eq!(names(&report), vec!["ETHNIC".to_string()]);
    let report = select(empty_table, "dm.xpt");
    assert_eq!(names(&report), vec!["ETHNIC".to_string()]);
}

/// `XY`'s `CodeListRef` targets an undeclared `CL.MISSING`. When no
/// codelist column is read, evaluation succeeds and the row flags or
/// passes normally.
#[test]
fn dangling_codelist_ref_is_fine_when_unread() {
    let check = "  all:\n    - name: define_variable_name\n      operator: equal_to\n      value: DANGLE\n      value_is_literal: true\n";
    let outcome = "Outcome:\n  Message: picked\n  Output Variables: [define_variable_name]\n";
    let yaml = rule_yaml("Record", outcome, check);
    let entry = DatasetEntry::new("xy.xpt")
        .with_name("XY")
        .with_domain("XY");
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "xy.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(names(&report), vec!["DANGLE".to_string()]);
}

/// Reading any codelist column — in the Check or the Outputs — turns
/// the dangling `CodeListRef` into `missing_reference` naming the
/// ItemGroup, ItemDef, and missing `CodeListOID`.
#[test]
fn dangling_codelist_ref_named_reports_missing_reference() {
    let entry = DatasetEntry::new("xy.xpt")
        .with_name("XY")
        .with_domain("XY");
    for (check, outcome) in [
        (
            "  all:\n    - name: define_variable_codelist_coded_values\n      operator: non_empty\n",
            "Outcome:\n  Message: picked\n  Output Variables: [define_variable_name]\n",
        ),
        (
            "  all:\n    - name: define_variable_name\n      operator: non_empty\n",
            "Outcome:\n  Message: picked\n  Output Variables: [define_variable_ccode]\n",
        ),
        (
            "  all:\n    - name: define_variable_name\n      operator: non_empty\n",
            "Outcome:\n  Message: picked\n  Output Variables: [define_variable_codelist_coded_codes]\n",
        ),
    ] {
        let yaml = rule_yaml("Record", outcome, check);
        let report = evaluate_rule_on_submission_with_references(
            &yaml,
            &[entry],
            &references(),
            &Budget::default(),
            never,
        )
        .unwrap();
        let report = select(report, "xy.xpt");
        assert_eq!(report.status(), ExecutionStatus::Incomplete);
        let diagnostic = report.diagnostic().expect("a diagnostic");
        assert_eq!(diagnostic.code, "missing_reference");
        for token in ["IG.XY", "IT.XY.DANGLE", "CL.MISSING"] {
            assert!(
                diagnostic.message.contains(token),
                "the message must name {token}: {}",
                diagnostic.message
            );
        }
    }
}

/// An `ItemGroupDef` with no `ItemRef` projects zero rows — a Skip
/// outcome, not a failure.
#[test]
fn empty_itemref_list_skips() {
    let yaml = rule_yaml("Record", ETHNIC_OUTCOME, ETHNIC_CHECK);
    let entry = DatasetEntry::new("e.xpt")
        .with_name("EMPTY")
        .with_domain("EMPTY");
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "e.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
}

/// Without a `ReferenceData` the rule reports `missing_define`; a
/// name with no matching `ItemGroupDef` reports
/// `define_dataset_not_found`.
#[test]
fn missing_define_and_dataset_report_incomplete() {
    let yaml = rule_yaml("Record", ETHNIC_OUTCOME, ETHNIC_CHECK);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[dm_entry()],
        &ReferenceData::new(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "dm.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().map(|d| d.code), Some("missing_define"));

    let entry = DatasetEntry::new("zz.xpt")
        .with_name("ZZ")
        .with_domain("ZZ");
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "zz.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().map(|d| d.code),
        Some("define_dataset_not_found")
    );
}

/// The CORE-900001 Scope gates the evaluation identically in
/// single-dataset and submission runs — an out-of-scope entry is
/// skipped before the Define is consulted.
#[test]
fn scope_gates_single_and_submission_runs() {
    let scope = "Scope:\n  Classes:\n    Include: [SPECIAL PURPOSE, RELATIONSHIP]\n  Domains:\n    Include: [DM, SUPPDM]\n";
    let yaml = rule_yaml_with_scope("Record", scope, ETHNIC_OUTCOME, ETHNIC_CHECK);
    let dm = DatasetEntry::new("dm.xpt")
        .with_name("DM")
        .with_domain("DM")
        .with_class("SPECIAL PURPOSE");
    let lb = DatasetEntry::new("lb.xpt")
        .with_name("LB")
        .with_domain("LB")
        .with_class("FINDINGS");

    let submission = evaluate_rule_on_submission_with_references(
        &yaml,
        &[dm, lb],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = &submission.reports()[0];
    assert_eq!(report.dataset_id(), "dm.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(names(report), vec!["ETHNIC".to_string()]);
    let report = &submission.reports()[1];
    assert_eq!(report.dataset_id(), "lb.xpt");
    assert_eq!(report.diagnostic().map(|d| d.code), Some("out_of_scope"));

    let single = evaluate_rule_on_submission_with_references(
        &yaml,
        &[dm],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(single, "dm.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(names(&report), vec!["ETHNIC".to_string()]);
}

/// `Sensitivity: Dataset` evaluates the same ItemRef projection and
/// collapses the failing rows into one dataset finding — the
/// variable findings keep their ItemRef order, order numbers, Define
/// origins, and typed output values. The projection is schema-only,
/// so the panicking loader proves no table is ever read.
#[test]
fn dataset_sensitivity_packs_findings() {
    let yaml = rule_yaml("Dataset", ETHNIC_OUTCOME, ETHNIC_CHECK);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[dm_entry()],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "dm.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert!(report.variable_findings().is_empty());
    let finding = report.dataset_finding().expect("a dataset finding");
    assert_eq!(finding.dataset_id(), "dm.xpt");
    assert_eq!(finding.message(), "missing ethnicity option");
    let collapsed = finding.variable_findings();
    assert_eq!(collapsed.len(), 1);
    assert_eq!(collapsed[0].variable_name(), "ETHNIC");
    assert_eq!(collapsed[0].variable_order_number(), 1);
    let origin = collapsed[0]
        .define_origin()
        .expect("the collapse preserves the Define origin");
    assert_eq!(origin.item_group_oid(), "IG.DM");
    assert_eq!(origin.item_oid(), "IT.DM.ETHNIC");
    assert_eq!(
        collapsed[0].values()[0].value(),
        &OutputValue::Text("ETHNIC".to_string())
    );
    assert_eq!(
        collapsed[0].values()[1].value(),
        &OutputValue::Text("HISPANIC OR LATINO,x".to_string())
    );
}

/// A `record_count` operation reads the target table like any other
/// rule type — the producer rule type does not gate it. A three-row
/// table counts `3`: the `not_equal_to 2` leaf holds on every ItemRef
/// row, so all five rows flag in declaration order with the typed
/// count beside the variable name; `not_equal_to 3` passes. The count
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
             Rule Type: Define Item Metadata Check\n\
             Sensitivity: Record\n\
             Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
             Operations:\n  - id: $count\n    operator: record_count\n\
             Outcome:\n  Message: counted\n  Output Variables: [define_variable_name, $count]\n\
             Check:\n  all:\n    - name: $count\n      operator: not_equal_to\n      value: {operator_value}\n"
        )
    };
    let rows = || {
        vec![batch(
            schema(&[("STUDYID", arrow_schema::DataType::Utf8, true)]),
            vec![("STUDYID", utf8(&[Some("1"), Some("1"), Some("1")]))],
        )]
    };
    let calls = std::cell::Cell::new(0);
    let counting_loader = |_: &str| -> Result<Option<Vec<RecordBatch>>, String> {
        calls.set(calls.get() + 1);
        Ok(Some(rows()))
    };

    let report = evaluate_rule_on_submission_with_references(
        &count_yaml("2"),
        &[dm_entry()],
        &references(),
        &Budget::default(),
        counting_loader,
    )
    .unwrap();
    let report = select(report, "dm.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(calls.get(), 1);
    assert_eq!(
        names(&report),
        vec![
            "ETHNIC".to_string(),
            "CETHNIC".to_string(),
            "BRTHDTC".to_string(),
            "RACE".to_string(),
            "CRACE".to_string()
        ]
    );
    assert_eq!(orders(&report), vec![1, 2, 3, 4, 5]);
    for finding in report.variable_findings() {
        assert_eq!(finding.values()[0].name(), "define_variable_name");
        assert_eq!(finding.values()[1].name(), "$count");
        assert_eq!(finding.values()[1].value(), &OutputValue::Int64(3));
    }

    let report = evaluate_rule_on_submission_with_references(
        &count_yaml("3"),
        &[dm_entry()],
        &references(),
        &Budget::default(),
        counting_loader,
    )
    .unwrap();
    let report = select(report, "dm.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.variable_findings().is_empty());
    assert_eq!(calls.get(), 2);
}

/// An output naming an undeclared `$` operation id is a malformed
/// definition — the batch rejects before any entry evaluation.
#[test]
fn undeclared_output_id_rejects_the_definition() {
    let outcome = "Outcome:\n  Message: x\n  Output Variables: [$some_id]\n";
    let yaml = rule_yaml("Record", outcome, ETHNIC_CHECK);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[dm_entry()],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(report.reports().is_empty());
    let diagnostic = report.diagnostic().expect("a rejected definition");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert_eq!(
        diagnostic.path.as_deref(),
        Some("Outcome.Output Variables[0]")
    );
    assert!(
        diagnostic.message.contains("$some_id"),
        "the message names the undefined id: {}",
        diagnostic.message
    );
}

/// A submitted-schema column name is not a Define Item projection
/// column — the leaf is unsupported before any load.
#[test]
fn submitted_column_name_is_not_a_projection_column() {
    let check = "  all:\n    - name: variable_name\n      operator: non_empty\n";
    let yaml = rule_yaml("Record", ETHNIC_OUTCOME, check);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[dm_entry()],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "dm.xpt");
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "unsupported");
    assert_eq!(diagnostic.path.as_deref(), Some("Check"));
    assert!(
        diagnostic.message.contains("variable_name"),
        "the message names the rejected column: {}",
        diagnostic.message
    );
}

/// A text `distinct` result is collection capability, independent of
/// its producer: the Define Item list column consumes it member-wise,
/// and the `$id` output projects the shared distinct list. The physical
/// table supplies the operation while the ItemRef projection supplies
/// the checked rows.
#[test]
fn text_distinct_feeds_define_item_membership_by_capability() {
    let outcome = "Outcome:\n  Message: unpublished code\n  Output Variables: [define_variable_name, $codes]\n";
    let check = "  all:\n    - name: define_variable_codelist_coded_codes\n      operator: is_not_contained_by\n      value: $codes\n";
    let yaml = rule_yaml("Record", outcome, check).replace(
        "Outcome:\n",
        "Operations:\n  - id: $codes\n    operator: distinct\n    name: CODE\nOutcome:\n",
    );
    let schema = schema(&[("CODE", arrow_schema::DataType::Utf8, true)]);
    let rows = vec![batch(
        schema.clone(),
        vec![("CODE", utf8(&[Some("OTHER")]))],
    )];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[dm_entry().with_schema(&schema)],
        &references(),
        &Budget::default(),
        move |_| Ok::<Option<Vec<RecordBatch>>, String>(Some(rows.clone())),
    )
    .unwrap();
    let report = select(report, "dm.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(
        names(&report),
        vec![
            "ETHNIC".to_string(),
            "CETHNIC".to_string(),
            "RACE".to_string()
        ]
    );
    for finding in report.variable_findings() {
        let OutputValue::StringList(list) = finding.values()[1].value() else {
            panic!("the distinct output is a shared string list");
        };
        assert_eq!(list.values(), &["OTHER".to_string()]);
    }
}
