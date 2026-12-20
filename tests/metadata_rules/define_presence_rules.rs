//! Integration tests for `Domain Presence Check against Define XML`
//! (CORE-900001): one rule-wide check over the validated submission
//! inventory and the Define `ItemGroupDef` list — a `define_presence`
//! report beside an empty per-dataset list. Presence is decided from
//! inventory identity alone: a missing table, a typed zero-row
//! table, and a metadata-only entry all count as submitted, and the
//! `def:HasNoData="Yes"` declaration suppresses the requirement.

use crate::common::*;
use arrow_array::RecordBatch;
use arrow_schema::DataType;

use core_rs::{
    Budget, CheckOutcome, DatasetEntry, DefineMetadata, ExecutionStatus, OutputValue,
    ReferenceData, evaluate_rule_on_submission_with_references,
};

fn rule_yaml(outcome: &str, check: &str) -> String {
    format!(
        "Core: {{Id: TEST, Version: \"1\", Status: Draft}}\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Domain Presence Check against Define XML\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include:\n      - ALL\n  Domains:\n    Include:\n      - ALL\n\
         {outcome}\n\
         Check:\n{check}"
    )
}

/// `DM` and `SE` are ordinary collected datasets; `AE` declares
/// `def:HasNoData="Yes"` — defined but not collected. `TWINS` shares
/// its name across two `ItemGroupDef`s, so name resolution is
/// ambiguous; `GHOST` has no `ItemRef`s but still counts as a
/// declaration row.
const DEFINE_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S1">
    <MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
      <ItemGroupDef OID="IG.DM" Name="DM">
        <ItemRef ItemOID="IT.DM.STUDYID" OrderNumber="1" Role="Identifier"/>
      </ItemGroupDef>
      <ItemGroupDef OID="IG.SE" Name="SE">
        <ItemRef ItemOID="IT.SE.SEQ" OrderNumber="1" Role="Identifier"/>
      </ItemGroupDef>
      <ItemGroupDef OID="IG.AE" Name="AE" def:HasNoData="Yes">
        <ItemRef ItemOID="IT.AE.AETERM" OrderNumber="1" Role="Topic"/>
      </ItemGroupDef>
      <ItemGroupDef OID="IG.TWINS.A" Name="TWINS">
        <ItemRef ItemOID="IT.TWINS.X" OrderNumber="1" Role="Topic"/>
      </ItemGroupDef>
      <ItemGroupDef OID="IG.TWINS.B" Name="TWINS">
        <ItemRef ItemOID="IT.TWINS.X" OrderNumber="1" Role="Topic"/>
      </ItemGroupDef>
      <ItemDef OID="IT.DM.STUDYID" Name="STUDYID"/>
      <ItemDef OID="IT.SE.SEQ" Name="SESEQ"/>
      <ItemDef OID="IT.AE.AETERM" Name="AETERM"/>
      <ItemDef OID="IT.TWINS.X" Name="X"/>
    </MetaDataVersion>
  </Study>
</ODM>
"#;

/// An empty `MetaDataVersion`: no `ItemGroupDef` rows at all.
const EMPTY_DEFINE_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S1">
    <MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
    </MetaDataVersion>
  </Study>
</ODM>
"#;

/// Reduced CORE-900001, verbatim check syntax: `SE` must be
/// collected (`HasNoData` false) and submitted (`filename` empty
/// binds to the submission-presence flag).
const PRESENCE_CHECK: &str = "  all:\n    - name: define_dataset_name\n      operator: equal_to\n      value: SE\n      value_is_literal: true\n    - name: define_dataset_has_no_data\n      operator: equal_to\n      value: false\n    - name: filename\n      operator: empty\n";

const PRESENCE_OUTCOME: &str = "Outcome:\n  Message: Missing SE dataset.\n  Output Variables: [define_dataset_name, define_dataset_has_no_data, filename]\n";

fn define() -> DefineMetadata {
    DefineMetadata::from_xml(DEFINE_XML, None, None, &Budget::default()).unwrap()
}

fn never(_: &str) -> Result<Option<Vec<RecordBatch>>, String> {
    panic!("the presence check never reads a table body")
}

fn loader(
    batches: Vec<RecordBatch>,
) -> impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, String> {
    let mut batches = Some(batches);
    move |_| Ok(batches.take())
}

fn references() -> ReferenceData {
    ReferenceData::default().with_define(define())
}

fn presence_yaml() -> String {
    rule_yaml(PRESENCE_OUTCOME, PRESENCE_CHECK)
}

/// `SE` is absent: the check flags the `IG.SE` row once — the whole
/// submission carries a rule-wide `define_presence` report and an
/// empty per-dataset list. An empty submission fails identically.
#[test]
fn missing_se_flags_once_even_with_empty_submission() {
    let yaml = presence_yaml();
    for entries in [vec![], vec![DatasetEntry::new("dm.xpt").with_name("DM")]] {
        let report = evaluate_rule_on_submission_with_references(
            &yaml,
            &entries,
            &references(),
            &Budget::default(),
            never,
        )
        .unwrap();
        assert_eq!(report.status(), ExecutionStatus::Succeeded);
        assert!(report.reports().is_empty());
        let presence = report.define_presence().expect("the rule-wide report");
        assert_eq!(presence.status(), ExecutionStatus::Succeeded);
        assert_eq!(presence.outcome(), Some(CheckOutcome::Fail));
        let findings = presence.findings();
        assert_eq!(findings.len(), 1);
        let finding = &findings[0];
        assert_eq!(finding.item_group_oid(), "IG.SE");
        assert_eq!(finding.dataset_name(), "SE");
        assert_eq!(finding.submitted_dataset_id(), None);
        assert_eq!(
            finding.values()[0].value(),
            &OutputValue::Text("SE".to_string())
        );
        assert_eq!(
            finding.values()[1].value(),
            &OutputValue::Boolean(false),
            "a missing def:HasNoData declaration reads false",
        );
        assert_eq!(
            finding.values()[2].value(),
            &OutputValue::Null,
            "no submitted dataset means no filename",
        );
    }
}

/// A submitted `SE` satisfies presence whether its table is a typed
/// zero-row batch or never loaded at all — presence reads inventory
/// identity, not data. A metadata-only entry without even a file
/// name still counts: the `filename empty` leaf binds to the
/// submission flag, not the file-name cell.
#[test]
fn submitted_se_passes_without_rows_or_filename() {
    let yaml = presence_yaml();
    let entries = [
        DatasetEntry::new("dm.xpt")
            .with_name("DM")
            .with_file_name("dm.xpt"),
        // Named only — no schema, no file name, and the loader is
        // never asked for its table.
        DatasetEntry::new("se.xpt").with_name("SE"),
    ];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &entries,
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert!(report.reports().is_empty());
    let presence = report.define_presence().expect("the rule-wide report");
    assert_eq!(presence.outcome(), Some(CheckOutcome::Pass));
    assert!(presence.findings().is_empty());

    // A typed zero-row table is just as submitted; the loader still
    // never runs.
    let zero_row = DatasetEntry::new("se.xpt").with_name("SE");
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[zero_row],
        &references(),
        &Budget::default(),
        |_: &str| Ok::<Option<Vec<RecordBatch>>, String>(Some(vec![])),
    )
    .unwrap();
    assert_eq!(
        report.define_presence().unwrap().outcome(),
        Some(CheckOutcome::Pass)
    );
}

/// `def:HasNoData="Yes"` marks `AE` as defined-but-not-collected:
/// the `define_dataset_has_no_data equal_to false` conjunct fails
/// for that row, so its absence raises nothing.
#[test]
fn has_no_data_suppresses_the_requirement() {
    let check = PRESENCE_CHECK.replace("value: SE", "value: AE");
    let yaml = rule_yaml(PRESENCE_OUTCOME, &check);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("dm.xpt").with_name("DM")],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let presence = report.define_presence().unwrap();
    assert_eq!(presence.outcome(), Some(CheckOutcome::Pass));
    assert!(presence.findings().is_empty());
}

/// An explicit `itemGroupOID` decides alone: the entry named `SE`
/// but declaring `IG.DM` maps to `DM` — `SE` stays missing — while
/// an entry named anything else declaring `IG.SE` satisfies `SE`.
/// Names resolve ASCII case-insensitively.
#[test]
fn item_group_oid_decides_over_the_name() {
    let yaml = presence_yaml();
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("se.xpt")
            .with_name("SE")
            .with_item_group_oid("IG.DM")],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let presence = report.define_presence().unwrap();
    assert_eq!(presence.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(presence.findings()[0].item_group_oid(), "IG.SE");

    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("other.xpt")
            .with_name("OTHER")
            .with_item_group_oid("IG.SE")],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    assert_eq!(
        report.define_presence().unwrap().outcome(),
        Some(CheckOutcome::Pass)
    );

    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("se.xpt").with_name("se")],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    assert_eq!(
        report.define_presence().unwrap().outcome(),
        Some(CheckOutcome::Pass),
        "name matching folds ASCII case",
    );
}

/// `filename non_empty` flags the submitted `ItemGroupDef` — the
/// finding reports the entry's display file name and the submitted
/// dataset's identity.
#[test]
fn filename_non_empty_reports_the_submitted_file() {
    let check = "  all:\n    - name: define_dataset_name\n      operator: equal_to\n      value: DM\n      value_is_literal: true\n    - name: filename\n      operator: non_empty\n";
    let yaml = rule_yaml(PRESENCE_OUTCOME, check);
    let entries = [DatasetEntry::new("dm.xpt")
        .with_name("DM")
        .with_file_name("dm.xpt")];
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &entries,
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let presence = report.define_presence().unwrap();
    assert_eq!(presence.outcome(), Some(CheckOutcome::Fail));
    let finding = &presence.findings()[0];
    assert_eq!(finding.item_group_oid(), "IG.DM");
    assert_eq!(finding.submitted_dataset_id(), Some("dm.xpt"));
    assert_eq!(
        finding.values()[2].value(),
        &OutputValue::Text("dm.xpt".to_string())
    );
}

/// A one-entry submission is a real inventory: DM is present and SE
/// is absent, so the rule-wide presence check fails rather than
/// reporting missing inventory.
#[test]
fn single_dataset_submission_decides_presence() {
    let report = evaluate_rule_on_submission_with_references(
        &presence_yaml(),
        &[DatasetEntry::new("dm.xpt").with_name("DM")],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    assert!(report.reports().is_empty());
    let presence = report.define_presence().unwrap();
    assert_eq!(presence.status(), ExecutionStatus::Succeeded);
    assert_eq!(presence.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(presence.findings()[0].item_group_oid(), "IG.SE");
}

/// Missing or undecidable inputs report on the rule-wide result: no
/// Define reference, a submission entry carrying no resolvable
/// identity, a name matching two `ItemGroupDef`s, and a Define
/// declaring no datasets at all.
#[test]
fn missing_and_undecidable_inputs_report_on_presence() {
    let yaml = presence_yaml();
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("dm.xpt").with_name("DM")],
        &ReferenceData::default(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let presence = report.define_presence().unwrap();
    assert_eq!(presence.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        presence.diagnostic().map(|d| d.code),
        Some("missing_define")
    );

    // No name and no ItemGroup OID — presence is undecidable for
    // this entry, so the whole check is incomplete.
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("unknown.xpt")],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let presence = report.define_presence().unwrap();
    assert_eq!(presence.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        presence.diagnostic().map(|d| d.code),
        Some("missing_attribute")
    );

    // `TWINS` names two ItemGroupDefs — a `TWINS` submission cannot
    // settle which one it satisfies.
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("twins.xpt").with_name("TWINS")],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let presence = report.define_presence().unwrap();
    assert_eq!(presence.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        presence.diagnostic().map(|d| d.code),
        Some("ambiguous_define_dataset")
    );

    // A Define with no ItemGroupDef rows skips the check.
    let references = ReferenceData::default().with_define(
        DefineMetadata::from_xml(EMPTY_DEFINE_XML, None, None, &Budget::default()).unwrap(),
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("dm.xpt").with_name("DM")],
        &references,
        &Budget::default(),
        never,
    )
    .unwrap();
    let presence = report.define_presence().unwrap();
    assert_eq!(presence.status(), ExecutionStatus::Succeeded);
    assert_eq!(presence.outcome(), Some(CheckOutcome::Skip));
}

/// An explicit-source table aggregate is meaningful in the no-target
/// submission rowspace: its scalar broadcasts beside the `ItemGroupDef`
/// rows through the ordinary typed projection. The zero-row count makes
/// the conjunct true and the scalar `$id` output reports beside the
/// flagged `SE` row; a one-row count suppresses that row.
#[test]
fn define_presence_projects_explicit_source_scalar_operations() {
    let operations = "Operations:\n  - id: $dm_rows\n    operator: record_count\n    domain: DM\n";
    let outcome = "Outcome:\n  Message: missing empty SE\n  Output Variables: [define_dataset_name, $dm_rows]\n";
    let check = "  all:\n    - name: define_dataset_name\n      operator: equal_to\n      value: SE\n      value_is_literal: true\n    - name: $dm_rows\n      operator: equal_to\n      value: 0\n      value_is_literal: true\n";
    let yaml = rule_yaml(outcome, check).replace("Check:", &format!("{operations}Check:"));
    let dm_schema = schema(&[("STUDYID", DataType::Utf8, true)]);
    let entry = DatasetEntry::new("dm.xpt")
        .with_name("DM")
        .with_domain("DM")
        .with_schema(dm_schema.as_ref());
    let make_loader = |rows: usize| {
        let batches = table(
            dm_schema.clone(),
            vec![("STUDYID", utf8(&vec![Some("S1"); rows]))],
        );
        loader(batches)
    };

    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        std::slice::from_ref(&entry),
        &references(),
        &Budget::default(),
        make_loader(0),
    )
    .unwrap();
    let presence = report.define_presence().unwrap();
    assert_eq!(presence.status(), ExecutionStatus::Succeeded);
    assert_eq!(presence.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(presence.findings().len(), 1);
    assert_eq!(presence.findings()[0].item_group_oid(), "IG.SE");
    assert_eq!(
        presence.findings()[0].values()[1].value(),
        &OutputValue::Int64(0)
    );

    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        std::slice::from_ref(&entry),
        &references(),
        &Budget::default(),
        make_loader(1),
    )
    .unwrap();
    assert_eq!(
        report.define_presence().unwrap().outcome(),
        Some(CheckOutcome::Pass)
    );
}

/// Inventory list operations compose through dependency operations.
/// `dataset_names` subtracts from the required fixed list, the derived
/// `(Set, TextList)` feeds row-wise membership, and the same list is a
/// coherent row-invariant `$id` output.
#[test]
fn define_presence_composes_collection_membership_and_list_output() {
    let operations = "Operations:\n  - id: $submitted\n    operator: dataset_names\n  - id: $missing_required\n    operator: minus\n    name: [DM, SE]\n    subtract: $submitted\n";
    let outcome = "Outcome:\n  Message: required define dataset missing\n  Output Variables: [define_dataset_name, $missing_required]\n";
    let check = "  all:\n    - name: define_dataset_has_no_data\n      operator: equal_to\n      value: false\n    - name: define_dataset_name\n      operator: is_contained_by\n      value: $missing_required\n";
    let yaml = rule_yaml(outcome, check).replace("Check:", &format!("{operations}Check:"));
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("dm.xpt").with_name("DM")],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let presence = report.define_presence().unwrap();
    assert_eq!(presence.status(), ExecutionStatus::Succeeded);
    assert_eq!(presence.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(presence.findings().len(), 1);
    let finding = &presence.findings()[0];
    assert_eq!(finding.dataset_name(), "SE");
    let OutputValue::StringList(list) = finding.values()[1].value() else {
        panic!("the minus output is a string list");
    };
    assert_eq!(list.values(), ["SE"]);
}

/// The Define rowspace is the input contract of the rule itself: when
/// it is absent or empty, operation sources are never loaded first.
#[test]
fn define_presence_input_failure_precedes_operation_sources() {
    let operations = "Operations:\n  - id: $dm_rows\n    operator: record_count\n    domain: DM\n";
    let yaml = rule_yaml(PRESENCE_OUTCOME, PRESENCE_CHECK)
        .replace("Check:", &format!("{operations}Check:"));
    let entries = [DatasetEntry::new("dm.xpt").with_name("DM")];

    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &entries,
        &ReferenceData::new(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let presence = report.define_presence().unwrap();
    assert_eq!(presence.status(), ExecutionStatus::Incomplete);
    assert_eq!(presence.diagnostic().unwrap().code, "missing_define");

    let empty = DefineMetadata::from_xml(EMPTY_DEFINE_XML, None, None, &Budget::default()).unwrap();
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &entries,
        &ReferenceData::default().with_define(empty),
        &Budget::default(),
        never,
    )
    .unwrap();
    let presence = report.define_presence().unwrap();
    assert_eq!(presence.status(), ExecutionStatus::Succeeded);
    assert_eq!(presence.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(presence.diagnostic().unwrap().code, "empty_input");
}

/// Inventory-backed operation inputs keep their metadata diagnostics
/// and declaration-order precedence instead of collapsing into the
/// DAG evaluator's generic missing-reference failure.
#[test]
fn define_presence_preflights_inventory_operation_inputs() {
    let yaml = rule_yaml(PRESENCE_OUTCOME, PRESENCE_CHECK).replace(
        "Check:",
        "Operations:\n  - id: $has_aeterm\n    operator: variable_exists\n    name: AETERM\n    domain: DM\nCheck:",
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("dm.xpt")
            .with_name("DM")
            .with_domain("DM")],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let presence = report.define_presence().unwrap();
    assert_eq!(presence.status(), ExecutionStatus::Incomplete);
    assert_eq!(presence.diagnostic().unwrap().code, "missing_schema");
    assert_eq!(
        presence.diagnostic().unwrap().path.as_deref(),
        Some("Operations[0]")
    );

    let yaml = rule_yaml(PRESENCE_OUTCOME, PRESENCE_CHECK).replace(
        "Check:",
        "Operations:\n  - id: $names\n    operator: dataset_names\nCheck:",
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("dm.xpt")],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let presence = report.define_presence().unwrap();
    assert_eq!(presence.status(), ExecutionStatus::Incomplete);
    assert_eq!(presence.diagnostic().unwrap().code, "missing_attribute");
}

/// Exact BooleanText is a Boolean operand when the other side is a
/// Boolean scalar result: `"True"` composes through the same typed
/// equality as native `true` rather than a producer-specific text flag.
#[test]
fn define_presence_composes_boolean_text_equality() {
    let schema = schema(&[("AETERM", DataType::Utf8, true)]);
    let entry = DatasetEntry::new("dm.xpt")
        .with_name("DM")
        .with_domain("DM")
        .with_schema(schema.as_ref());
    let check = "  all:\n    - name: define_dataset_name\n      operator: equal_to\n      value: SE\n      value_is_literal: true\n    - name: $has_aeterm\n      operator: equal_to\n      value: \"True\"\n      value_is_literal: true\n";
    let yaml = rule_yaml(PRESENCE_OUTCOME, check).replace(
        "Check:",
        "Operations:\n  - id: $has_aeterm\n    operator: variable_exists\n    name: AETERM\n    domain: DM\nCheck:",
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[entry],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let presence = report.define_presence().unwrap();
    assert_eq!(presence.status(), ExecutionStatus::Succeeded);
    assert_eq!(presence.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(presence.findings().len(), 1);
    assert_eq!(presence.findings()[0].dataset_name(), "SE");
}

/// Target-relative table reads remain undefined in a no-target
/// rowspace; the rejection names that context capability rather than
/// an operation producer.
#[test]
fn define_presence_rejects_target_relative_table_reads() {
    let yaml = rule_yaml(PRESENCE_OUTCOME, PRESENCE_CHECK).replace(
        "Check:",
        "Operations:\n  - id: $rows\n    operator: record_count\nCheck:",
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    assert_eq!(
        report.diagnostic().unwrap().path.as_deref(),
        Some("Operations")
    );
}

/// The fixed ItemGroup rowspace knows its column types at definition
/// time: an integer scalar cannot compare against the text dataset
/// name, and Boolean results admit equality rather than ordering.
#[test]
fn define_presence_rejects_statically_type_incorrect_comparisons() {
    let integer_vs_text = rule_yaml(PRESENCE_OUTCOME, "  all:\n    - name: define_dataset_name\n      operator: equal_to\n      value: $dm_rows\n").replace(
        "Check:",
        "Operations:\n  - id: $dm_rows\n    operator: record_count\n    domain: DM\nCheck:",
    );
    let report = evaluate_rule_on_submission_with_references(
        &integer_vs_text,
        &[],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    assert_eq!(report.diagnostic().unwrap().path.as_deref(), Some("Check"));

    let boolean_ordering = rule_yaml(PRESENCE_OUTCOME, "  all:\n    - name: $has_aeterm\n      operator: greater_than\n      value: true\n").replace(
        "Check:",
        "Operations:\n  - id: $has_aeterm\n    operator: variable_exists\n    name: AETERM\n    domain: DM\nCheck:",
    );
    let report = evaluate_rule_on_submission_with_references(
        &boolean_ordering,
        &[],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    assert_eq!(report.diagnostic().unwrap().code, "unsupported_definition");

    let text_ordering = rule_yaml(PRESENCE_OUTCOME, "  all:\n    - name: define_dataset_name\n      operator: greater_than\n      value: $maxdate\n").replace(
        "Check:",
        "Operations:\n  - id: $maxdate\n    operator: max_date\n    name: RFICDTC\n    domain: DM\nCheck:",
    );
    let report = evaluate_rule_on_submission_with_references(
        &text_ordering,
        &[],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    assert_eq!(report.diagnostic().unwrap().code, "unsupported_definition");
}

/// Only the published all-scope shape is adopted: narrowing
/// `Domains` (or selecting classes, use cases, or excludes) is
/// `unsupported` at definition rather than silently widened to the
/// whole submission.
#[test]
fn narrowed_scope_is_unsupported() {
    let yaml = presence_yaml().replace(
        "  Domains:\n    Include:\n      - ALL",
        "  Domains:\n    Include:\n      - DM",
    );
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("dm.xpt").with_name("DM")],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    assert_eq!(
        report.diagnostic().map(|d| d.code),
        Some("unsupported_definition")
    );
    assert_eq!(
        report.diagnostic().map(|d| d.path.as_deref()),
        Some(Some("Scope"))
    );
}

/// Check shapes outside the adopted set flag at definition: a
/// `contains` leaf on `define_dataset_name` is not a literal
/// equality, and a `not` group alone is fine but a stray column
/// leaf is not.
#[test]
fn unadopted_check_leaves_flag_at_definition() {
    let check = "  all:\n    - name: define_dataset_name\n      operator: contains\n      value: SE\n      value_is_literal: true\n";
    let yaml = rule_yaml(PRESENCE_OUTCOME, check);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("dm.xpt").with_name("DM")],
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

    // A `not` over an adopted leaf is in shape: `DM` submitted and
    // `not (SE missing)` — SE missing makes the inner leaf fail, so
    // `not` inverts it to pass.
    let check = "  not:\n    name: define_dataset_name\n    operator: equal_to\n    value: DM\n    value_is_literal: true\n";
    let yaml = rule_yaml(PRESENCE_OUTCOME, check);
    let report = evaluate_rule_on_submission_with_references(
        &yaml,
        &[DatasetEntry::new("dm.xpt").with_name("DM")],
        &references(),
        &Budget::default(),
        never,
    )
    .unwrap();
    let presence = report.define_presence().unwrap();
    assert_eq!(presence.status(), ExecutionStatus::Succeeded);
}

#[test]
fn result_reservation_releases_with_the_report() {
    // The presence findings' permit is a budget reservation held by
    // the report — it frees when the report drops.
    let budget = Budget::default();
    let report = evaluate_rule_on_submission_with_references(
        &presence_yaml(),
        &[],
        &references(),
        &budget,
        never,
    )
    .unwrap();
    assert!(budget.usage().1 > 0);
    drop(report);
    assert_eq!(budget.usage().1, 0);
}
