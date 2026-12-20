//! `Define Item Metadata Check against Library Metadata`: the
//! schema-only projection over the `ItemGroupDef`'s `ItemRef` list —
//! reduced CORE-900002 / CORE-900001 shapes. Rows come in ItemRef
//! declaration order with `define_variable_name` the non-null
//! identity; a missing `CodeListRef` or unknown target projects a
//! null `define_variable_ccode`/`define_variable_codelist_coded_codes`,
//! while a codelist without C-coded terms projects an empty list.
//! `is_not_contained_by` on the code-list column reads the bound
//! `get_codelist_attributes` result member-wise, and
//! `domain_is_custom` binds the declared target domain. No Arrow
//! schema or table body is ever needed — every test uses a panicking
//! loader.

use crate::common::*;
use arrow_array::RecordBatch;
use core_rs::{
    Budget, CheckOutcome, CtMetadata, CtPackageId, DatasetEntry, DefineMetadata, ExecutionStatus,
    LibraryMetadata, OutputValue, ReferenceData, evaluate_rule_on_submission_with_references,
};
use std::sync::Arc;

fn never(_: &str) -> Result<Option<Vec<RecordBatch>>, String> {
    panic!("the Define Item check must not load a table here")
}

fn rule_yaml(sensitivity: &str, outcome: &str, operations: &str, check: &str) -> String {
    format!(
        "Core:\n  Id: TRITEST\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Define Item Metadata Check against Library Metadata\n\
         Sensitivity: {sensitivity}\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         {operations}\
         {outcome}\
         Check:\n{check}"
    )
}

const NO_OPERATIONS: &str = "";
const NO_OUTCOME: &str = "Outcome:\n  Message: matched\n  Output Variables: []\n";

/// A 2.1 define: `LB` declares five `ItemRef`s — `DOMAIN` bound to
/// the C-coded `CL.DOMAIN`, `LBTESTCD` to `CL.TERM`, `LBTIM` with no
/// `CodeListRef`, `LBMISS` to an unknown target, and `LBEMPTY` to a
/// codelist whose terms carry no C-code.
const DEFINE_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S1">
    <MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
      <ItemGroupDef OID="IG.LB" Name="LB">
        <ItemRef ItemOID="IT.LB.DOMAIN" OrderNumber="1" Role="Identifier"/>
        <ItemRef ItemOID="IT.LB.LBTESTCD" OrderNumber="2" Role="Topic"/>
        <ItemRef ItemOID="IT.LB.LBTIM" OrderNumber="3" Role="Timing"/>
        <ItemRef ItemOID="IT.LB.LBMISS" OrderNumber="4" Role="Identifier"/>
        <ItemRef ItemOID="IT.LB.LBEMPTY" OrderNumber="5" Role="Identifier"/>
      </ItemGroupDef>
      <ItemGroupDef OID="IG.E" Name="E"/>
      <ItemDef OID="IT.LB.DOMAIN" Name="DOMAIN">
        <Description><TranslatedText>Domain Abbreviation</TranslatedText></Description>
        <def:Origin Type="Collected"/>
        <CodeListRef CodeListOID="CL.DOMAIN"/>
      </ItemDef>
      <ItemDef OID="IT.LB.LBTESTCD" Name="LBTESTCD">
        <def:Origin Type="Collected"/>
        <CodeListRef CodeListOID="CL.TERM"/>
      </ItemDef>
      <ItemDef OID="IT.LB.LBTIM" Name="LBTIM">
        <def:Origin Type="PreAssigned"/>
      </ItemDef>
      <ItemDef OID="IT.LB.LBMISS" Name="LBMISS">
        <def:Origin Type="Collected"/>
        <CodeListRef CodeListOID="CL.MISSING"/>
      </ItemDef>
      <ItemDef OID="IT.LB.LBEMPTY" Name="LBEMPTY">
        <def:Origin Type="Collected"/>
        <CodeListRef CodeListOID="CL.EMPTY"/>
      </ItemDef>
      <CodeList OID="CL.DOMAIN" Name="Domain" DataType="text">
        <CodeListItem CodedValue="AE" OrderNumber="1">
          <Alias Context="nci:ExtCodeID" Name="C16576"/>
        </CodeListItem>
        <CodeListItem CodedValue="LB" OrderNumber="2">
          <Alias Context="nci:ExtCodeID" Name="C99999"/>
        </CodeListItem>
        <Alias Context="nci:ExtCodeID" Name="C66734"/>
      </CodeList>
      <CodeList OID="CL.TERM" Name="Term" DataType="text">
        <CodeListItem CodedValue="Y" OrderNumber="1">
          <Alias Context="nci:ExtCodeID" Name="C49488"/>
        </CodeListItem>
        <Alias Context="nci:ExtCodeID" Name="C90000"/>
      </CodeList>
      <CodeList OID="CL.EMPTY" Name="Empty" DataType="text">
        <CodeListItem CodedValue="N" OrderNumber="1"/>
      </CodeList>
    </MetaDataVersion>
  </Study>
</ODM>
"#;

/// The matching library: `LB` under Findings — `LBTIM`'s role is
/// `Identifier`, deliberately mismatched with the Define `Timing`
/// ItemRef role for the reduced CORE-900002 shape.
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
                        {"name": "DOMAIN", "ordinal": "1", "simpleDatatype": "Char", "core": "Req", "role": "Identifier"},
                        {"name": "LBTESTCD", "ordinal": "2", "simpleDatatype": "Char", "core": "Req", "role": "Topic"},
                        {"name": "LBTIM", "ordinal": "3", "simpleDatatype": "Char", "core": "Perm", "role": "Identifier"},
                        {"name": "LBMISS", "ordinal": "4", "simpleDatatype": "Char", "core": "Perm", "role": "Identifier"},
                        {"name": "LBEMPTY", "ordinal": "5", "simpleDatatype": "Char", "core": "Perm", "role": "Identifier"}
                    ]
                }
            ]
        }
    ]
}"#;

/// SDTM CT 2024-09-27: `C66734` DOMAIN carries one coded term —
/// `C16576` — so the Define `LB` term `C99999` is outside the
/// published codes.
const SDTM_2024: &str = r#"{
    "version": "2024-09-27",
    "codelists": [
        {
            "conceptId": "C66734",
            "submissionValue": "DOMAIN",
            "extensible": "false",
            "terms": [
                {"conceptId": "C16576", "submissionValue": "AE"}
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

fn ct() -> Arc<CtMetadata> {
    Arc::new(
        CtMetadata::from_json("sdtmct-2024-09-27", SDTM_2024, &Budget::default())
            .expect("the fixture parses"),
    )
}

fn references() -> ReferenceData {
    ReferenceData::new()
        .with_define(define())
        .with_library(library())
        .with_ct_package(ct())
        .expect("the package registers")
}

fn lb_entry<'a>() -> DatasetEntry<'a> {
    DatasetEntry::new("lb.xpt")
        .with_name("LB")
        .with_domain("LB")
}

/// The reduced CORE-900002 shape: name/role non-empty and the Define
/// `ItemRef` role must equal the Library variable role.
const ROLE_CHECK: &str = "  all:\n    - name: define_variable_name\n      operator: non_empty\n    - name: define_variable_role\n      operator: non_empty\n    - name: define_variable_role\n      operator: not_equal_to\n      value: library_variable_role\n";

const ROLE_OUTCOME: &str = "Outcome:\n  Message: role mismatch\n  Output Variables: [define_variable_name, define_variable_role, library_variable_role]\n";

/// The reduced CORE-900001 shape: standard domain, the Define
/// codelist C-code pinned to `C66734`, every coded term inside the
/// published CT list.
const CT_OPERATIONS: &str = "Operations:\n  - id: $domain_is_custom\n    operator: domain_is_custom\n  - ct_attribute: Term CCODE\n    id: $domain_lib_ccode\n    operator: get_codelist_attributes\n    name: DOMAIN\n    ct_conditions:\n      - Codelist Code: C66734\n";

const CODELIST_CHECK: &str = "  all:\n    - name: $domain_is_custom\n      operator: equal_to\n      value: false\n    - name: define_variable_ccode\n      operator: equal_to\n      value: C66734\n      value_is_literal: true\n    - name: define_variable_codelist_coded_codes\n      operator: is_not_contained_by\n      value: $domain_lib_ccode\n";

const CODELIST_OUTCOME: &str = "Outcome:\n  Message: unpublished domain code\n  Output Variables: [define_variable_name, define_variable_is_collected, define_variable_codelist_coded_codes]\n";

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

/// Reduced CORE-900002: only `LBTIM` — Define `Timing` vs Library
/// `Identifier` — fails, at its ItemRef position.
#[test]
fn role_mismatch_flags_in_itemref_order() {
    let yaml = rule_yaml("Record", ROLE_OUTCOME, NO_OPERATIONS, ROLE_CHECK);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[lb_entry()],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(names(&report), vec!["LBTIM".to_string()]);
    assert_eq!(orders(&report), vec![3]);
    let finding = &report.variable_findings()[0];
    assert_eq!(
        finding
            .values()
            .iter()
            .map(|value| value.name())
            .collect::<Vec<_>>(),
        vec![
            "define_variable_name",
            "define_variable_role",
            "library_variable_role"
        ]
    );
    assert_eq!(
        finding.values()[0].value(),
        &OutputValue::Text("LBTIM".to_string())
    );
    assert_eq!(
        finding.values()[1].value(),
        &OutputValue::Text("Timing".to_string())
    );
    assert_eq!(
        finding.values()[2].value(),
        &OutputValue::Text("Identifier".to_string())
    );
}

/// Reduced CORE-900001: `DOMAIN`'s codelist is `C66734` and its
/// `C99999` term is outside the published codes — the list output
/// keeps normalized order and duplicates.
#[test]
fn codelist_codes_membership_flags_unknown_term() {
    let yaml = rule_yaml("Record", CODELIST_OUTCOME, CT_OPERATIONS, CODELIST_CHECK);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[lb_entry()],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(names(&report), vec!["DOMAIN".to_string()]);
    assert_eq!(orders(&report), vec![1]);
    let values = &report.variable_findings()[0].values();
    assert_eq!(
        values[1].value(),
        &OutputValue::Boolean(true),
        "DOMAIN's origin is Collected"
    );
    let OutputValue::StringList(codes) = values[2].value() else {
        panic!("the code-list output is a string list");
    };
    assert_eq!(
        codes.values(),
        &["C16576".to_string(), "C99999".to_string()]
    );
}

/// A custom domain flips `domain_is_custom` true — the pinned
/// `equal_to false` precondition passes and suppresses the whole
/// check even though the same Define codes would flag.
#[test]
fn custom_domain_suppresses_the_check() {
    let yaml = rule_yaml("Record", CODELIST_OUTCOME, CT_OPERATIONS, CODELIST_CHECK);
    let entry = DatasetEntry::new("xy.xpt")
        .with_name("LB")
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
    assert!(report.variable_findings().is_empty());
}

/// An unrelated Define codelist carrying the same unknown codes is
/// not flagged — `define_variable_ccode` pins the check to `C66734`.
#[test]
fn unrelated_codelist_same_codes_passes() {
    let yaml = rule_yaml("Record", CODELIST_OUTCOME, CT_OPERATIONS, CODELIST_CHECK);
    // `LBTESTCD`'s `CL.TERM` holds `C49488`, not in the published
    // `C66734` list either, but its codelist C-code `C90000` skips
    // the membership leaf.
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[lb_entry()],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(names(&report), vec!["DOMAIN".to_string()]);
}

/// A missing `CodeListRef` target projects a null list; a codelist
/// without C-coded terms projects an empty list — both pass
/// membership but differ in the output.
#[test]
fn null_and_empty_code_lists_differ() {
    let check = "  any:\n        - name: define_variable_name\n          operator: equal_to\n          value: 'LBMISS'\n          value_is_literal: true\n        - name: define_variable_name\n          operator: equal_to\n          value: 'LBEMPTY'\n          value_is_literal: true\n";
    let outcome = "Outcome:\n  Message: picked\n  Output Variables: [define_variable_name, define_variable_ccode, define_variable_codelist_coded_codes]\n";
    let yaml = rule_yaml("Record", outcome, NO_OPERATIONS, check);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[lb_entry()],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(
        names(&report),
        vec!["LBMISS".to_string(), "LBEMPTY".to_string()]
    );
    let findings = report.variable_findings();
    assert_eq!(findings[0].values()[1].value(), &OutputValue::Null);
    assert_eq!(findings[0].values()[2].value(), &OutputValue::Null);
    assert_eq!(findings[1].values()[1].value(), &OutputValue::Null);
    let OutputValue::StringList(codes) = findings[1].values()[2].value() else {
        panic!("a codelist without C-coded terms projects an empty list");
    };
    assert!(codes.values().is_empty());
}

/// A missing CT body reports `missing_reference` at the operation's
/// path — before any projection work.
#[test]
fn missing_ct_reports_missing_reference() {
    let yaml = rule_yaml("Record", CODELIST_OUTCOME, CT_OPERATIONS, CODELIST_CHECK);
    let references = ReferenceData::new()
        .with_define(define())
        .with_library(library());
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[lb_entry()],
        &references,
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().map(|diagnostic| diagnostic.code),
        Some("missing_reference")
    );
}

/// References and the domain resolve before any projection:
/// `missing_define`, `missing_library`, and a missing or empty
/// `domain` each report `Incomplete`.
#[test]
fn missing_references_and_domain_report_incomplete() {
    let yaml = rule_yaml("Record", ROLE_OUTCOME, NO_OPERATIONS, ROLE_CHECK);

    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[lb_entry()],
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
        &[lb_entry()],
        &ReferenceData::new().with_define(define()),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().map(|d| d.code), Some("missing_library"));

    for domain in [None, Some("")] {
        let mut entry = DatasetEntry::new("lb.xpt").with_name("LB");
        if let Some(domain) = domain {
            entry = entry.with_domain(domain);
        }
        let report = evaluate_rule_on_submission_with_references(
            &yaml,
            &[entry],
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
}

/// An `ItemGroupDef` with no `ItemRef` projects zero rows — a Skip
/// outcome, not a failure.
#[test]
fn empty_itemref_list_skips() {
    let yaml = rule_yaml("Record", NO_OUTCOME, NO_OPERATIONS, ROLE_CHECK);
    let entry = DatasetEntry::new("e.xpt").with_name("E").with_domain("E");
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

/// `Sensitivity: Dataset` evaluates the same ItemRef projection and
/// collapses the failing rows into one dataset finding — variable
/// findings keep their ItemRef order, order numbers, Define origins,
/// and typed output values. The projection is schema-only, so the
/// panicking loader proves no table is ever read.
#[test]
fn dataset_sensitivity_packs_findings() {
    let yaml = rule_yaml("Dataset", ROLE_OUTCOME, NO_OPERATIONS, ROLE_CHECK);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[lb_entry()],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert!(report.variable_findings().is_empty());
    let finding = report.dataset_finding().expect("a dataset finding");
    assert_eq!(finding.dataset_id(), "lb.xpt");
    assert_eq!(finding.message(), "role mismatch");
    let collapsed = finding.variable_findings();
    assert_eq!(collapsed.len(), 1);
    assert_eq!(collapsed[0].variable_name(), "LBTIM");
    assert_eq!(collapsed[0].variable_order_number(), 3);
    let origin = collapsed[0]
        .define_origin()
        .expect("the collapse preserves the Define origin");
    assert_eq!(origin.item_group_oid(), "IG.LB");
    assert_eq!(origin.item_oid(), "IT.LB.LBTIM");
    assert_eq!(
        collapsed[0].values()[0].value(),
        &OutputValue::Text("LBTIM".to_string())
    );
    assert_eq!(
        collapsed[0].values()[1].value(),
        &OutputValue::Text("Timing".to_string())
    );
    assert_eq!(
        collapsed[0].values()[2].value(),
        &OutputValue::Text("Identifier".to_string())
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
             Rule Type: Define Item Metadata Check against Library Metadata\n\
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
        &[lb_entry()],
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
        vec![
            "DOMAIN".to_string(),
            "LBTESTCD".to_string(),
            "LBTIM".to_string(),
            "LBMISS".to_string(),
            "LBEMPTY".to_string()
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
        &[lb_entry()],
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

/// A whole-table text-list result is an output capability of the
/// joined metadata rowspace, independent of its producer: the CT list
/// shares one ordered `StringList` with the finding rather than being
/// mistaken for a projection column.
#[test]
fn text_list_operation_output_projects_in_joined_metadata() {
    let outcome = "Outcome:\n  Message: x\n  Output Variables: [$domain_lib_ccode]\n";
    let yaml = rule_yaml("Record", outcome, CT_OPERATIONS, CODELIST_CHECK);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[lb_entry()],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(names(&report), vec!["DOMAIN".to_string()]);
    let OutputValue::StringList(list) = report.variable_findings()[0].values()[0].value() else {
        panic!("the operation output is a shared string list");
    };
    assert_eq!(list.values(), &["C16576".to_string()]);
}

/// `is_contained_by` on the list-valued code-list column uses the
/// same Arrow-type-driven element-wise membership binding as any other
/// list column. The ordinary scalar membership position is generic too:
/// the same text-list producer fits `define_variable_name`, and no
/// ItemDef name occurs in the CT code list, so the negative scalar
/// leaf reports every row.
#[test]
fn membership_binds_by_column_type_for_list_and_scalar_columns() {
    let list_check = "  all:
    - name: define_variable_codelist_coded_codes
      operator: is_contained_by
      value: $domain_lib_ccode
";
    let yaml = rule_yaml("Record", ROLE_OUTCOME, CT_OPERATIONS, list_check);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[lb_entry()],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );

    let scalar_check = "  all:
    - name: define_variable_name
      operator: is_not_contained_by
      value: $domain_lib_ccode
";
    let yaml = rule_yaml("Record", ROLE_OUTCOME, CT_OPERATIONS, scalar_check);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[lb_entry()],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(report.variable_findings().len(), 5);
}

/// A submitted-schema column name is not a Define Item projection
/// column — the leaf is unsupported before any load.
#[test]
fn submitted_column_name_is_not_a_projection_column() {
    let check = "  all:\n    - name: variable_name\n      operator: non_empty\n";
    let yaml = rule_yaml("Record", ROLE_OUTCOME, NO_OPERATIONS, check);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[lb_entry()],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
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

/// An explicit `selected_ct_packages` id that was never loaded
/// reports `missing_reference` at the operation's path rather than
/// falling back to the loaded body.
#[test]
fn selected_ct_package_gates_the_query() {
    let yaml = rule_yaml("Record", CODELIST_OUTCOME, CT_OPERATIONS, CODELIST_CHECK);
    // An explicit selection naming an unprovided package reports
    // `missing_reference` rather than falling back.
    let references = references().with_selected_ct_packages(vec![
        CtPackageId::parse("sdtmct-2025-03-28").expect("the id parses"),
    ]);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[lb_entry()],
        &references,
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().map(|diagnostic| diagnostic.code),
        Some("missing_reference")
    );
}

/// Boolean and integer scalar operations compose by result type, not
/// by producer name: `variable_exists` and `extract_metadata` both fold
/// to row-invariant typed values, so every ItemRef row fails the true
/// conditions and the `$id` outputs broadcast those scalars beside the
/// metadata rows.
#[test]
fn boolean_and_integer_scalars_compose_by_capability() {
    let operations = "Operations:\n  - id: $exists\n    operator: variable_exists\n    name: LBTESTCD\n  - id: $size\n    operator: extract_metadata\n    name: dataset_size\n";
    let outcome = "Outcome:\n  Message: scalar composition\n  Output Variables: [define_variable_name, $exists, $size]\n";
    let check = "  all:\n    - name: $exists\n      operator: equal_to\n      value: true\n    - name: $size\n      operator: equal_to\n      value: 1\n";
    let schema = schema(&[("LBTESTCD", arrow_schema::DataType::Utf8, true)]);
    let report = evaluate_rule_on_submission_with_references(
        &rule_yaml("Record", outcome, operations, check),
        &[lb_entry().with_schema(&schema).with_file_size(1)],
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
    assert_eq!(orders(&report), vec![1, 2, 3, 4, 5]);
    for finding in report.variable_findings() {
        assert_eq!(finding.values()[1].value(), &OutputValue::Boolean(true));
        assert_eq!(finding.values()[2].value(), &OutputValue::Int64(1));
    }
}

/// Presence over an operation result is a generic collection
/// observation, and the list column's fixed membership shape consumes
/// any text-list producer. Here `minus` derives the CT list used both
/// by `non_empty` and by `is_not_contained_by`; the unpublished
/// `C99999` term still flags only `DOMAIN`.
#[test]
fn operation_presence_and_minus_membership_compose_by_capability() {
    let operations = "Operations:\n  - id: $ct_codes\n    operator: get_codelist_attributes\n    ct_attribute: Term CCODE\n    name: DOMAIN\n    ct_conditions:\n      - Codelist Code: C66734\n  - id: $filtered\n    operator: minus\n    name: $ct_codes\n    subtract: [C99999]\n";
    let outcome = "Outcome:\n  Message: unpublished domain code\n  Output Variables: [define_variable_name, $filtered]\n";
    let check = "  all:\n    - name: $filtered\n      operator: non_empty\n    - name: define_variable_ccode\n      operator: equal_to\n      value: C66734\n      value_is_literal: true\n    - name: define_variable_codelist_coded_codes\n      operator: is_not_contained_by\n      value: $filtered\n";
    let report = evaluate_rule_on_submission_with_references(
        &rule_yaml("Record", outcome, operations, check),
        &[lb_entry()],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(names(&report), vec!["DOMAIN".to_string()]);
    let OutputValue::StringList(list) = report.variable_findings()[0].values()[1].value() else {
        panic!("the minus output is a shared string list");
    };
    assert_eq!(list.values(), &["C16576".to_string()]);
}

/// A statically type-mismatched scalar comparison remains a definition
/// error: Boolean operation results do not fit integer literals.
#[test]
fn boolean_integer_comparison_is_invalid_at_definition() {
    let operations =
        "Operations:\n  - id: $exists\n    operator: variable_exists\n    name: LBTESTCD\n";
    let check = "  all:\n    - name: $exists\n      operator: equal_to\n      value: 1\n";
    let schema = schema(&[("LBTESTCD", arrow_schema::DataType::Utf8, true)]);
    let report = evaluate_rule_on_submission_with_references(
        &rule_yaml("Record", NO_OUTCOME, operations, check),
        &[lb_entry().with_schema(&schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(report.reports().is_empty());
    let diagnostic = report.diagnostic().expect("a rejected definition");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Check.all[0]"));
}

/// Grouped results stay outside the metadata rowspace: their values
/// key on data rows, so this is an alignment rejection at the operation
/// path rather than a producer-name gate.
#[test]
fn grouped_operation_remains_alignment_unsupported() {
    let operations =
        "Operations:\n  - id: $counts\n    operator: record_count\n    group: [LBTESTCD]\n";
    let check = "  all:\n    - name: $counts\n      operator: equal_to\n      value: 1\n";
    let schema = schema(&[("LBTESTCD", arrow_schema::DataType::Utf8, true)]);
    let report = evaluate_rule_on_submission_with_references(
        &rule_yaml("Record", NO_OUTCOME, operations, check),
        &[lb_entry().with_schema(&schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    assert!(report.reports().is_empty());
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "unsupported_definition");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));
}
