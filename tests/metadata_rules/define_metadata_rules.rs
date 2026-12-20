//! `Variable Metadata Check against Define XML`: the submitted
//! schema's variable rows left-joined to the dataset's Define-XML
//! `ItemGroupDef` — resolved by `itemGroupOID` first, then by
//! case-insensitive name — with the Boolean `is_collected` output.
//! The CORE-900001 shape pins a `variable_name`/`origin_type`
//! conjunction; resolution failures report `Incomplete` without a
//! loader touch.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::{DataType, Field, Schema};
use core_rs::{
    Budget, CheckOutcome, Column, DatasetEntry, DefineMetadata, ExecutionStatus, OutputValue, Plan,
    ReferenceData, Rule, Sensitivity, evaluate_rule_on_submission,
    evaluate_rule_on_submission_with_references,
};
use std::collections::HashMap;
use std::sync::Arc;

/// A `load_table` closure for rules that must never read a table.
fn never(_: &str) -> Result<Option<Vec<RecordBatch>>, String> {
    panic!("a metadata projection must not load a table")
}

fn rule_yaml(sensitivity: &str, outcome: &str, check: &str) -> String {
    format!(
        "Core:\n  Id: DEFTEST\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Variable Metadata Check against Define XML\n\
         Sensitivity: {sensitivity}\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         {outcome}\
         Check:\n{check}"
    )
}

/// A small 2.1 define: `DS` carries `DVTERM` (Derived) and `COLV`
/// (Collected); `ALT` is an unrelated group.
const DEFINE_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S1">
    <MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
      <ItemGroupDef OID="IG.DS" Name="DS">
        <ItemRef ItemOID="IT.DS.DVTERM" OrderNumber="1"/>
        <ItemRef ItemOID="IT.DS.COLV" OrderNumber="2"/>
      </ItemGroupDef>
      <ItemGroupDef OID="IG.ALT" Name="ALT">
        <ItemRef ItemOID="IT.ALT.DVTERM"/>
      </ItemGroupDef>
      <ItemDef OID="IT.DS.DVTERM" Name="DVTERM">
        <Description><TranslatedText>Term</TranslatedText></Description>
        <def:Origin Type="Derived"/>
      </ItemDef>
      <ItemDef OID="IT.DS.COLV" Name="COLV">
        <def:Origin Type="Collected"/>
      </ItemDef>
      <ItemDef OID="IT.ALT.DVTERM" Name="DVTERM"/>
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

/// A schema with `names` fields and optional `name`/`itemGroupOID`
/// schema metadata.
fn variable_schema(names: &[&str], name: Option<&str>, oid: Option<&str>) -> Arc<Schema> {
    let mut metadata = HashMap::new();
    if let Some(name) = name {
        metadata.insert("name".to_string(), name.to_string());
    }
    if let Some(oid) = oid {
        metadata.insert("itemGroupOID".to_string(), oid.to_string());
    }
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

/// The CORE-900001 shape: `variable_name == "DVTERM"` and
/// `define_variable_origin_type == "Derived"`, outputting the name,
/// origin, and collected flag.
const CORE_348_CHECK: &str = "  all:\n    - name: variable_name\n      operator: equal_to\n      value: 'DVTERM'\n      value_is_literal: true\n    - name: define_variable_origin_type\n      operator: equal_to\n      value: 'Derived'\n      value_is_literal: true\n";

const CORE_348_OUTCOME: &str = "Outcome:\n  Message: derived origin\n  Output Variables: [variable_name, define_variable_origin_type, define_variable_is_collected]\n";

/// CORE-900001 under `Sensitivity: Dataset`: one dataset finding
/// carries the failing variable with its schema position.
#[test]
fn derived_origin_join_reports_dataset_finding() {
    let yaml = rule_yaml("Dataset", CORE_348_OUTCOME, CORE_348_CHECK);
    let schema = variable_schema(&["DVTERM", "COLV"], Some("DS"), None);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("ds.xpt").with_schema(&schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "ds.xpt");

    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("one dataset finding");
    assert_eq!(finding.variable_findings().len(), 1);
    let variable = &finding.variable_findings()[0];
    assert_eq!(variable.variable_name(), "DVTERM");
    assert_eq!(variable.variable_order_number(), 1);
    assert_eq!(
        variable.values()[1].value(),
        &OutputValue::Text("Derived".to_string())
    );
    // Type "Derived" is not the collected marker — typed false,
    // never null.
    assert_eq!(variable.values()[2].value(), &OutputValue::Boolean(false));
}

/// The same check under `Sensitivity: Record` yields a
/// `VariableFinding` per failing variable; `Collected` maps to
/// `Boolean(true)`.
#[test]
fn collected_origin_reports_record_findings() {
    let yaml = rule_yaml(
        "Record",
        "Outcome:\n  Message: collected\n  Output Variables: [variable_name, define_variable_is_collected]\n",
        "  all:\n    - name: variable_name\n      operator: equal_to\n      value: 'COLV'\n      value_is_literal: true\n",
    );
    let schema = variable_schema(&["DVTERM", "COLV"], Some("DS"), None);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("ds.xpt").with_schema(&schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "ds.xpt");

    let findings = report.variable_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].variable_name(), "COLV");
    assert_eq!(findings[0].variable_order_number(), 2);
    assert_eq!(findings[0].values()[1].value(), &OutputValue::Boolean(true));
}

/// A submitted variable with no `ItemDef` keeps typed nulls in the
/// four Define columns.
#[test]
fn orphan_variable_projects_null_define_columns() {
    let yaml = rule_yaml(
        "Record",
        "Outcome:\n  Message: orphan\n  Output Variables: [variable_name, define_variable_name, define_variable_origin_type, define_variable_is_collected]\n",
        "  all:\n    - name: variable_name\n      operator: equal_to\n      value: 'EXTRA'\n      value_is_literal: true\n",
    );
    let schema = variable_schema(&["DVTERM", "EXTRA"], Some("DS"), None);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("ds.xpt").with_schema(&schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "ds.xpt");

    let findings = report.variable_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].variable_name(), "EXTRA");
    for value in &findings[0].values()[1..] {
        assert_eq!(value.value(), &OutputValue::Null);
    }
}

/// Native Boolean literals compare directly against the joined
/// `define_variable_is_collected` column under both equality operators.
#[test]
fn collected_boolean_literals_compare_directly() {
    for (operator, value, expected) in [
        ("equal_to", "true", vec!["COLV"]),
        ("equal_to", "false", vec!["DVTERM"]),
        ("not_equal_to", "true", vec!["DVTERM"]),
        ("not_equal_to", "false", vec!["COLV"]),
    ] {
        let outcome = "Outcome:
  Message: collected mismatch
  Output Variables: [variable_name, define_variable_is_collected]
";
        let check = format!(
            "  all:\n    - name: define_variable_is_collected\n      operator: {operator}\n      value: {value}\n"
        );
        let yaml = rule_yaml("Record", outcome, &check);
        let schema = variable_schema(&["DVTERM", "COLV"], Some("DS"), None);
        let report = evaluate_rule_on_submission_with_references(
            &yaml,
            &[DatasetEntry::new("ds.xpt").with_schema(&schema)],
            &references(),
            &Budget::default(),
            never,
        )
        .unwrap();
        let report = select(report, "ds.xpt");
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "{operator} {value}"
        );
        let names = report
            .variable_findings()
            .iter()
            .map(|finding| finding.variable_name())
            .collect::<Vec<_>>();
        assert_eq!(names, expected, "{operator} {value}");
    }
}

/// Without a `ReferenceData` the rule reports `missing_define`.
#[test]
fn missing_reference_is_incomplete() {
    let yaml = rule_yaml("Dataset", CORE_348_OUTCOME, CORE_348_CHECK);
    let schema = variable_schema(&["DVTERM"], Some("DS"), None);
    let report = evaluate_rule_on_submission(
        &yaml,
        &[DatasetEntry::new("ds.xpt").with_schema(&schema)],
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "ds.xpt");

    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "missing_define");
}

/// A name with no `ItemGroupDef` reports `define_dataset_not_found`.
#[test]
fn absent_group_is_incomplete() {
    let yaml = rule_yaml("Dataset", CORE_348_OUTCOME, CORE_348_CHECK);
    let schema = variable_schema(&["DVTERM"], Some("LB"), None);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("lb.xpt").with_schema(&schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "lb.xpt");

    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().unwrap().code,
        "define_dataset_not_found"
    );
}

/// `AE` matches both `IG.AE` and `IG.AE2` (`ae`) case-insensitively
/// in the checked-in v21 fixture — an ambiguous name reports
/// `ambiguous_define_dataset`.
#[test]
fn ambiguous_name_is_incomplete() {
    let yaml = rule_yaml("Dataset", CORE_348_OUTCOME, CORE_348_CHECK);
    let fixture = DefineMetadata::from_xml(
        include_str!("../fixtures/define_xml/v21.xml"),
        None,
        None,
        &Budget::default(),
    )
    .expect("the fixture parses");
    let schema = variable_schema(&["DVTERM"], Some("AE"), None);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("ae.xpt").with_schema(&schema)],
        &ReferenceData::new().with_define(Arc::new(fixture)),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "ae.xpt");

    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().unwrap().code,
        "ambiguous_define_dataset"
    );
}

/// An explicit `item_group_oid` resolves alone — the dataset's name
/// is never read, so a missing name is not `missing_attribute` and a
/// name that would be ambiguous does not matter.
#[test]
fn explicit_oid_resolves_without_name() {
    let yaml = rule_yaml("Dataset", CORE_348_OUTCOME, CORE_348_CHECK);
    let schema = variable_schema(&["DVTERM"], None, None);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("ds.xpt")
            .with_schema(&schema)
            .with_item_group_oid("IG.DS")],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "ds.xpt");

    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
}

/// A wrong OID reports `define_dataset_not_found` — no silent
/// fallback to the (otherwise ambiguous) name.
#[test]
fn bad_oid_does_not_fall_back_to_name() {
    let yaml = rule_yaml("Dataset", CORE_348_OUTCOME, CORE_348_CHECK);
    let schema = variable_schema(&["DVTERM"], Some("DS"), None);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("ds.xpt")
            .with_schema(&schema)
            .with_item_group_oid("IG.MISSING")],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "ds.xpt");

    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().unwrap().code,
        "define_dataset_not_found"
    );
}

/// Conflicting explicit and schema `itemGroupOID` values report the
/// `metadata_mismatch` error.
#[test]
fn conflicting_item_group_oid_is_error() {
    let yaml = rule_yaml("Dataset", CORE_348_OUTCOME, CORE_348_CHECK);
    let schema = variable_schema(&["DVTERM"], Some("DS"), Some("IG.DS"));
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("ds.xpt")
            .with_schema(&schema)
            .with_item_group_oid("IG.ALT")],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "ds.xpt");

    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(report.diagnostic().unwrap().code, "metadata_mismatch");
}

/// A scope-excluded entry skips before any reference resolution — no
/// `ReferenceData` is needed and the loader stays untouched.
#[test]
fn scope_exclusion_needs_no_references() {
    let yaml = format!(
        "Core:\n  Id: DEFTEST\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Variable Metadata Check against Define XML\n\
         Sensitivity: Dataset\n\
         Scope:\n  Classes:\n    Exclude: [ALL]\n  Domains:\n    Include: [ALL]\n\
         {CORE_348_OUTCOME}\
         Check:\n{CORE_348_CHECK}"
    );
    let schema = variable_schema(&["DVTERM"], None, None);
    let report = evaluate_rule_on_submission(
        &yaml,
        &[DatasetEntry::new("ds.xpt").with_schema(&schema)],
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "ds.xpt");

    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
}

/// A schema with no fields is a typed zero-row projection — the
/// rule passes with no findings.
#[test]
fn empty_schema_projects_zero_rows() {
    let yaml = rule_yaml("Dataset", CORE_348_OUTCOME, CORE_348_CHECK);
    let schema = variable_schema(&[], None, Some("IG.DS"));
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("ds.xpt").with_schema(&schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "ds.xpt");

    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(report.diagnostic().map(|d| d.code), Some("empty_input"));
}

/// One parsed `DefineMetadata` serves the YAML submission path, the
/// code-built path, and the eager single-dataset path identically.
#[test]
fn shared_reference_across_entry_points() {
    let yaml = rule_yaml("Record", CORE_348_OUTCOME, CORE_348_CHECK);
    let schema = variable_schema(&["DVTERM", "COLV"], None, Some("IG.DS"));
    let references = references();

    let yaml_report = select(
        evaluate_rule_on_submission_with_references(
            &yaml,
            &[DatasetEntry::new("ds.xpt").with_schema(&schema)],
            &references,
            &Budget::default(),
            never,
        )
        .unwrap(),
        "ds.xpt",
    );

    let built = Rule::variable_metadata_against_define(
        Plan::all([
            Plan::equal_to(
                Column::Name("variable_name".to_string()),
                scalar_utf8(Some("DVTERM")),
            ),
            Plan::equal_to(
                Column::Name("define_variable_origin_type".to_string()),
                scalar_utf8(Some("Derived")),
            ),
        ]),
        "derived origin",
        Sensitivity::Record,
    )
    .with_output_variables(vec![
        "variable_name".to_string(),
        "define_variable_origin_type".to_string(),
        "define_variable_is_collected".to_string(),
    ]);
    let built_report = select(
        built
            .evaluate_on_submission_with_references(
                &[DatasetEntry::new("ds.xpt").with_schema(&schema)],
                &references,
                &Budget::default(),
                never,
            )
            .unwrap(),
        "ds.xpt",
    );

    let eager_report = {
        let batch = RecordBatch::try_new(
            Arc::clone(&schema),
            vec![Arc::new(utf8(&[Some("x")])), Arc::new(utf8(&[Some("y")]))],
        )
        .unwrap();
        let batches = [batch];
        evaluate_yaml_with_references(
            &yaml,
            "ds.xpt",
            &batches,
            None,
            None,
            &references,
            &Budget::default(),
        )
    };

    for report in [&*yaml_report, &*built_report] {
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
        assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
        let findings = report.variable_findings();
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].variable_name(), "DVTERM");
    }
    assert_eq!(eager_report.status(), ExecutionStatus::Succeeded);
    assert_eq!(eager_report.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(
        eager_report.variable_findings()[0].variable_name(),
        "DVTERM"
    );
}

/// CORE-900002's reduced shape: `CMTRT` flags when its first
/// `def:Origin` is absent, has an unexpected `Type`, or pairs
/// `Assigned`/`Collected` with a `Source` other than
/// `Sponsor`/`Investigator`. The typed outputs carry the declared
/// text — an omitted first `Source` stays `null` even when a second
/// `Origin` declares one, and an explicit `Source=""` stays `""`.
const CORE_2004_CHECK: &str = "  any:\n    - all:\n      - name: variable_name\n        operator: equal_to\n        value: CMTRT\n        value_is_literal: true\n      - name: define_variable_origin_type\n        operator: not_equal_to\n        value: 'CRF'\n        value_is_literal: true\n      - name: define_variable_origin_type\n        operator: not_equal_to\n        value: 'Collected'\n        value_is_literal: true\n      - name: define_variable_origin_type\n        operator: not_equal_to\n        value: 'Assigned'\n        value_is_literal: true\n    - all:\n      - name: variable_name\n        operator: equal_to\n        value: CMTRT\n        value_is_literal: true\n      - name: define_variable_origin_type\n        operator: empty\n    - all:\n      - name: variable_name\n        operator: equal_to\n        value: CMTRT\n        value_is_literal: true\n      - name: define_variable_origin_type\n        operator: equal_to\n        value: 'Assigned'\n        value_is_literal: true\n      - name: define_variable_source_type\n        operator: not_equal_to\n        value: 'Sponsor'\n        value_is_literal: true\n    - all:\n      - name: variable_name\n        operator: equal_to\n        value: CMTRT\n        value_is_literal: true\n      - name: define_variable_origin_type\n        operator: equal_to\n        value: 'Collected'\n        value_is_literal: true\n      - name: define_variable_source_type\n        operator: not_equal_to\n        value: 'Investigator'\n        value_is_literal: true\n";

const CORE_2004_OUTCOME: &str = "Outcome:\n  Message: cmtrt origin\n  Output Variables: [variable_name, define_variable_origin_type, define_variable_source_type]\n";

/// A 2.1 define with a single `CM`/`CMTRT` variable whose `ItemDef`
/// body is the supplied `def:Origin` elements.
fn cm_define(origins: &str) -> ReferenceData {
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <ODM xmlns=\"http://www.cdisc.org/ns/odm/v1.3\" xmlns:def=\"http://www.cdisc.org/ns/def/v2.1\">\n\
         \x20 <Study OID=\"S1\">\n\
         \x20   <MetaDataVersion OID=\"M1\" def:DefineVersion=\"2.1.0\">\n\
         \x20     <ItemGroupDef OID=\"IG.CM\" Name=\"CM\">\n\
         \x20       <ItemRef ItemOID=\"IT.CM.CMTRT\" OrderNumber=\"1\"/>\n\
         \x20     </ItemGroupDef>\n\
         \x20     <ItemDef OID=\"IT.CM.CMTRT\" Name=\"CMTRT\">\n\
         \x20       {origins}\n\
         \x20     </ItemDef>\n\
         \x20   </MetaDataVersion>\n\
         \x20 </Study>\n\
         </ODM>\n"
    );
    ReferenceData::new().with_define(Arc::new(
        DefineMetadata::from_xml(&xml, None, None, &Budget::default())
            .expect("the CM fixture parses"),
    ))
}

#[test]
fn cmtrt_origin_type_and_source_combination() {
    let yaml = rule_yaml("Dataset", CORE_2004_OUTCOME, CORE_2004_CHECK);
    let schema = variable_schema(&["CMTRT"], Some("CM"), None);
    let eval = |origins: &str| {
        let report = evaluate_rule_on_submission_with_references(
            &yaml,
            &[DatasetEntry::new("cm.xpt").with_schema(&schema)],
            &cm_define(origins),
            &Budget::default(),
            never,
        )
        .unwrap();
        select(report, "cm.xpt")
    };
    // Only the admitted combinations pass.
    for origins in [
        r#"<def:Origin Type="Collected" Source="Investigator"/>"#,
        r#"<def:Origin Type="Assigned" Source="Sponsor"/>"#,
    ] {
        let report = eval(origins);
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
        assert_eq!(report.outcome(), Some(CheckOutcome::Pass), "{origins}");
    }

    // Every other combination fails — `not_equal_to` treats a
    // missing `Source` like upstream's `None != target`. The typed
    // outputs carry the declared `Type`/`Source` verbatim: `""` is
    // not flattened to null and an omitted first `Source` is
    // `OutputValue::Null` even when a second `Origin` declares one.
    for (origins, origin_type, source_type) in [
        (
            r#"<def:Origin Type="Collected" Source="CRO"/>"#,
            Some("Collected"),
            Some("CRO"),
        ),
        (
            r#"<def:Origin Type="Collected" Source=""/>"#,
            Some("Collected"),
            Some(""),
        ),
        (
            r#"<def:Origin Type="Assigned" Source="CRO"/>"#,
            Some("Assigned"),
            Some("CRO"),
        ),
        (
            r#"<def:Origin Type="Assigned"/><def:Origin Type="Collected" Source="Sponsor"/>"#,
            Some("Assigned"),
            None,
        ),
        (
            r#"<def:Origin Type="Derived"/><def:Origin Source="Sponsor"/>"#,
            Some("Derived"),
            None,
        ),
        ("", None, None),
    ] {
        let report = eval(origins);
        assert_eq!(report.status(), ExecutionStatus::Succeeded, "{origins}");
        assert_eq!(report.outcome(), Some(CheckOutcome::Fail), "{origins}");
        let variable = &report
            .dataset_finding()
            .expect("a dataset finding")
            .variable_findings()[0];
        assert_eq!(variable.variable_name(), "CMTRT");
        assert_eq!(
            variable.values()[1].value(),
            &origin_type.map_or(OutputValue::Null, |text| OutputValue::Text(
                text.to_string()
            ))
        );
        assert_eq!(
            variable.values()[2].value(),
            &source_type.map_or(OutputValue::Null, |text| OutputValue::Text(
                text.to_string()
            ))
        );
    }
}

/// Operations on Define-joined variable rows are admitted by result
/// capability rather than rejected wholesale: a Boolean
/// `variable_exists` scalar folds to one typed value, every projected
/// variable row evaluates the same comparison, and its `$id` output
/// broadcasts as a Boolean column.
#[test]
fn variable_exists_scalar_composes_in_define_joined_metadata() {
    let outcome = "Outcome:\n  Message: exists\n  Output Variables: [variable_name, $exists]\n";
    let check = "  all:\n    - name: $exists\n      operator: equal_to\n      value: true\n";
    let yaml = rule_yaml("Record", outcome, check).replace(
        "Outcome:\n",
        "Operations:\n  - id: $exists\n    operator: variable_exists\n    name: DVTERM\nOutcome:\n",
    );
    let schema = variable_schema(&["DVTERM", "COLV"], Some("DS"), None);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("ds.xpt").with_schema(&schema)],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let report = select(report, "ds.xpt");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.variable_findings().len(), 2);
    for finding in report.variable_findings() {
        assert_eq!(finding.values()[1].value(), &OutputValue::Boolean(true));
    }
}
