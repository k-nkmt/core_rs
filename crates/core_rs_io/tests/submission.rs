use arrow_schema::DataType;
use core_rs::DatasetKind;
use core_rs_io::{
    SubmissionInput, SubmissionInputError, SubmissionInventory, attach_derived_schema_metadata,
    dataset_kind_str, derive_dataset_attributes, read_dataset_json_bytes,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_TEMP: AtomicUsize = AtomicUsize::new(0);

fn temp_dir(tag: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "core-rs-io-submission-{}-{tag}-{}",
        std::process::id(),
        NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn dataset_json(
    name: &str,
    columns: &[(&str, &str)],
    rows: Vec<Vec<Value>>,
    study_oid: Option<&str>,
) -> Vec<u8> {
    let columns: Vec<Value> = columns
        .iter()
        .map(|(name, data_type)| json!({"itemOID":format!("IT.{name}"),"name":name,"dataType":data_type}))
        .collect();
    let mut document = json!({
        "datasetJSONVersion":"1.1.0",
        "itemGroupOID":format!("IG.{name}"),
        "records":rows.len(),
        "name":name,
        "columns":columns,
        "rows":rows
    });
    if let Some(study_oid) = study_oid {
        document
            .as_object_mut()
            .unwrap()
            .insert("studyOID".into(), json!(study_oid));
    }
    serde_json::to_vec(&document).unwrap()
}

fn write_dataset(
    dir: &Path,
    file_name: &str,
    name: &str,
    columns: &[(&str, &str)],
    rows: Vec<Vec<Value>>,
    study_oid: Option<&str>,
) -> PathBuf {
    let path = dir.join(file_name);
    std::fs::write(&path, dataset_json(name, columns, rows, study_oid)).unwrap();
    path
}

fn derived_for(
    name: &str,
    columns: &[(&str, &str)],
    rows: Vec<Vec<Value>>,
) -> core_rs_io::DerivedDatasetAttributes {
    let bytes = dataset_json(name, columns, rows, None);
    let read = read_dataset_json_bytes(&bytes, None).unwrap();
    derive_dataset_attributes(&read)
}

#[test]
fn derives_regular_split_supplemental_ap_relationship_and_zero_row_attributes() {
    let regular = derived_for("LB", &[("DOMAIN", "string")], vec![vec![json!("LB")]]);
    assert_eq!(regular.domain.as_deref(), Some("LB"));
    assert_eq!(regular.dataset_kind, Some(DatasetKind::Regular));
    assert_eq!(regular.parent_domain, None);
    assert!(regular.diagnostics.is_empty());

    let split = derived_for("LBAE", &[("DOMAIN", "string")], vec![vec![json!("LB")]]);
    assert_eq!(split.domain.as_deref(), Some("LB"));
    assert_eq!(split.dataset_kind, Some(DatasetKind::Split));
    assert_eq!(split.parent_domain.as_deref(), Some("LB"));

    let supplemental = derived_for("SUPPLB", &[("RDOMAIN", "string")], vec![vec![json!("LB")]]);
    assert_eq!(supplemental.domain.as_deref(), Some("SUPPLB"));
    assert_eq!(supplemental.dataset_kind, Some(DatasetKind::Supplemental));
    assert_eq!(supplemental.parent_domain.as_deref(), Some("LB"));

    let sq = derived_for("SQLB", &[("RDOMAIN", "string")], vec![vec![json!("LB")]]);
    assert_eq!(sq.dataset_kind, Some(DatasetKind::Supplemental));
    assert_eq!(sq.parent_domain.as_deref(), Some("LB"));

    let ap = derived_for(
        "APMH1",
        &[("APID", "string"), ("DOMAIN", "string")],
        vec![vec![json!("1"), json!("MH")]],
    );
    assert_eq!(ap.domain.as_deref(), Some("APMH"));
    assert_eq!(ap.dataset_kind, Some(DatasetKind::AssociatedPersonsSplit));
    assert_eq!(ap.parent_domain.as_deref(), Some("MH"));

    let relrec = derived_for("RELREC", &[], Vec::new());
    assert_eq!(relrec.domain.as_deref(), Some("RELREC"));
    assert_eq!(relrec.dataset_kind, Some(DatasetKind::Regular));

    let aprelsub = derived_for("APRELSUB", &[], Vec::new());
    assert_eq!(aprelsub.dataset_kind, Some(DatasetKind::AssociatedPersons));
    assert_eq!(aprelsub.parent_domain.as_deref(), Some("RELSUB"));

    let zero_dm = derived_for("DM", &[], Vec::new());
    assert_eq!(zero_dm.domain.as_deref(), Some("DM"));
    assert_eq!(zero_dm.dataset_kind, Some(DatasetKind::Regular));
    assert!(zero_dm.diagnostics.is_empty());

    let zero_supp = derived_for("SUPPLB", &[("RDOMAIN", "string")], Vec::new());
    assert_eq!(zero_supp.parent_domain.as_deref(), Some("LB"));
}

#[test]
fn non_ascii_associated_persons_name_falls_through_without_panic() {
    let derived = derived_for("APあ", &[("APID", "string")], vec![vec![json!("A1")]]);
    assert_eq!(derived.domain, None);
    assert_eq!(derived.dataset_kind, None);
    assert!(
        derived
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.attribute == "DOMAIN")
    );
}

#[test]
fn contradictory_and_ambiguous_file_attributes_become_diagnostics() {
    let multiple = derived_for(
        "LB",
        &[("DOMAIN", "string")],
        vec![vec![json!("LB")], vec![json!("AE")]],
    );
    assert_eq!(multiple.domain, None);
    assert_eq!(multiple.dataset_kind, None);
    assert_eq!(multiple.diagnostics.len(), 1);
    assert!(multiple.diagnostics[0].message.contains("multiple DOMAIN"));

    let contradiction = derived_for("SUPPAE", &[("RDOMAIN", "string")], vec![vec![json!("LB")]]);
    assert_eq!(contradiction.domain.as_deref(), Some("SUPPAE"));
    assert_eq!(contradiction.dataset_kind, Some(DatasetKind::Supplemental));
    assert_eq!(contradiction.parent_domain, None);
    assert_eq!(contradiction.diagnostics.len(), 1);
    assert!(
        contradiction.diagnostics[0]
            .message
            .contains("conflicts with RDOMAIN")
    );

    let name_domain_conflict = derived_for("LB", &[("DOMAIN", "string")], vec![vec![json!("AE")]]);
    assert_eq!(name_domain_conflict.domain, None);
    assert_eq!(name_domain_conflict.diagnostics.len(), 1);

    let unknown_zero = derived_for("LBAE", &[], Vec::new());
    assert_eq!(unknown_zero.domain, None);
    assert_eq!(unknown_zero.diagnostics.len(), 1);
}

#[test]
fn attach_derived_schema_metadata_only_fills_absent_keys() {
    let bytes = dataset_json(
        "LBAE",
        &[("DOMAIN", "string")],
        vec![vec![json!("LB")]],
        None,
    );
    let read = read_dataset_json_bytes(&bytes, None).unwrap();
    let derived = derive_dataset_attributes(&read);
    let attached = attach_derived_schema_metadata(&read.schema, &derived);
    assert_eq!(attached.metadata().get("domain").unwrap(), "LB");
    assert_eq!(attached.metadata().get("dataset_kind").unwrap(), "split");
    assert_eq!(attached.metadata().get("parent_domain").unwrap(), "LB");
    assert_eq!(
        dataset_kind_str(DatasetKind::AssociatedPersonsSplit),
        "associated_persons_split"
    );
}

fn inventory_for(
    dir: &Path,
    filetypes: &[&str],
) -> Result<SubmissionInventory, SubmissionInputError> {
    SubmissionInventory::load(&SubmissionInput::DataDir {
        dir: dir.to_path_buf(),
        filetypes: filetypes.iter().map(|value| value.to_string()).collect(),
    })
}

#[test]
fn directory_discovery_is_recursive_sorted_filtered_and_excludes_report_json() {
    let dir = temp_dir("discovery");
    let nested = dir.join("nested");
    std::fs::create_dir_all(&nested).unwrap();
    write_dataset(&nested, "bb.json", "BB", &[], Vec::new(), None);
    write_dataset(&dir, "aa.json", "AA", &[], Vec::new(), None);
    std::fs::write(
        dir.join("cc.ndjson"),
        r#"{"datasetJSONVersion":"1.1","records":0,"name":"CC","columns":[]}"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("not-a-dataset-report.json"),
        r#"{"report_paths":{},"summary":{},"warnings":[],"payload":{}}"#,
    )
    .unwrap();
    std::fs::write(dir.join("ignored.txt"), "text").unwrap();

    let inventory = inventory_for(&dir, &[".json"]).unwrap();
    assert_eq!(inventory.datasets().len(), 2);
    assert_eq!(inventory.datasets()[0].file_name, "aa.json");
    assert_eq!(inventory.datasets()[1].file_name, "bb.json");

    let all = inventory_for(&dir, &[]).unwrap();
    assert_eq!(all.datasets().len(), 3);
    let error = inventory_for(&dir, &["csv"]).unwrap_err();
    assert!(matches!(
        error,
        SubmissionInputError::UnknownFiletype { .. }
    ));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn dataset_paths_preserve_order_and_input_shape_errors_are_explicit() {
    let dir = temp_dir("paths");
    let bb = write_dataset(&dir, "bb.json", "BB", &[], Vec::new(), None);
    let aa = write_dataset(&dir, "aa.json", "AA", &[], Vec::new(), None);
    let inventory =
        SubmissionInventory::load(&SubmissionInput::DatasetPaths(vec![bb.clone(), aa.clone()]))
            .unwrap();
    assert_eq!(inventory.datasets()[0].path, bb);
    assert_eq!(inventory.datasets()[1].path, aa);

    assert!(matches!(
        SubmissionInput::from_cli(Some(dir.clone()), vec![aa.clone()], Vec::new()),
        Err(SubmissionInputError::ConflictingInputOptions)
    ));
    assert!(matches!(
        SubmissionInput::from_cli(None, Vec::new(), Vec::new()),
        Err(SubmissionInputError::MissingInput)
    ));
    assert!(matches!(
        SubmissionInventory::load(&SubmissionInput::DatasetPaths(vec![bb.clone(), bb]))
            .unwrap_err(),
        SubmissionInputError::DuplicatePath { .. }
    ));
    let bad = dir.join("bad.txt");
    std::fs::write(&bad, "x").unwrap();
    assert!(matches!(
        SubmissionInventory::load(&SubmissionInput::DatasetPaths(vec![bad])).unwrap_err(),
        SubmissionInputError::UnknownExtension { .. }
    ));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn empty_directory_non_report_json_and_duplicate_names_are_rejected() {
    let dir = temp_dir("errors");
    assert!(matches!(
        inventory_for(&dir, &[]).unwrap_err(),
        SubmissionInputError::EmptyDiscovery { .. }
    ));
    std::fs::write(dir.join("bad.json"), "not json").unwrap();
    let error = inventory_for(&dir, &[]).unwrap_err();
    match error {
        SubmissionInputError::Read { error } => {
            assert!(error.path.as_ref().unwrap().ends_with("bad.json"));
        }
        other => panic!("expected read error, got {other:?}"),
    }
    std::fs::remove_file(dir.join("bad.json")).unwrap();

    write_dataset(&dir, "upper.json", "LB", &[], Vec::new(), None);
    write_dataset(&dir, "lower.json", "lb", &[], Vec::new(), None);
    let error = inventory_for(&dir, &[]).unwrap_err();
    assert!(matches!(
        error,
        SubmissionInputError::DuplicateDatasetName { .. }
    ));
    std::fs::remove_dir_all(&dir).unwrap();
}

fn split_rows(study_id: Option<&str>, domain: &str) -> Vec<Vec<Value>> {
    vec![vec![
        study_id.map(Value::from).unwrap_or(Value::Null),
        json!(domain),
        json!("x"),
    ]]
}

fn split_columns() -> &'static [(&'static str, &'static str)] {
    &[
        ("STUDYID", "string"),
        ("DOMAIN", "string"),
        ("LBTEST", "string"),
    ]
}

#[test]
fn split_studyid_and_studyoid_conflicts_are_rejected_and_missing_values_tolerated() {
    let dir = temp_dir("studyids");
    write_dataset(
        &dir,
        "lbae.json",
        "LBAE",
        split_columns(),
        split_rows(Some("STUDY.A"), "LB"),
        Some("OID.A"),
    );
    write_dataset(
        &dir,
        "lbds.json",
        "LBDS",
        split_columns(),
        split_rows(Some("STUDY.B"), "LB"),
        Some("OID.A"),
    );
    let error = inventory_for(&dir, &[]).unwrap_err();
    match error {
        SubmissionInputError::ConflictingStudyIds { attribute, .. } => {
            assert_eq!(attribute, "STUDYID")
        }
        other => panic!("expected STUDYID conflict, got {other:?}"),
    }
    std::fs::remove_dir_all(&dir).unwrap();

    let dir = temp_dir("studyoids");
    write_dataset(
        &dir,
        "lbae.json",
        "LBAE",
        split_columns(),
        split_rows(Some("STUDY.A"), "LB"),
        Some("OID.A"),
    );
    write_dataset(
        &dir,
        "lbds.json",
        "LBDS",
        split_columns(),
        split_rows(Some("STUDY.A"), "LB"),
        Some("OID.B"),
    );
    let error = inventory_for(&dir, &[]).unwrap_err();
    match error {
        SubmissionInputError::ConflictingStudyIds { attribute, .. } => {
            assert_eq!(attribute, "studyOID")
        }
        other => panic!("expected studyOID conflict, got {other:?}"),
    }
    std::fs::remove_dir_all(&dir).unwrap();

    let dir = temp_dir("missing-ids");
    write_dataset(
        &dir,
        "lbae.json",
        "LBAE",
        split_columns(),
        split_rows(None, "LB"),
        None,
    );
    write_dataset(
        &dir,
        "lbds.json",
        "LBDS",
        split_columns(),
        split_rows(Some("STUDY.A"), "LB"),
        Some("OID.A"),
    );
    assert!(inventory_for(&dir, &[]).is_ok());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn inventory_exposes_entries_schemas_batches_and_attribute_diagnostics() {
    let dir = temp_dir("entries");
    write_dataset(
        &dir,
        "lbae.json",
        "LBAE",
        split_columns(),
        split_rows(Some("STUDY.A"), "LB"),
        Some("OID.A"),
    );
    let inventory = inventory_for(&dir, &[]).unwrap();
    let entries = inventory.dataset_entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].id(), "LBAE");
    assert_eq!(entries[0].name(), Some("LBAE"));
    assert_eq!(entries[0].domain(), Some("LB"));
    assert_eq!(entries[0].kind(), Some(DatasetKind::Split));
    assert_eq!(entries[0].parent_domain(), Some("LB"));
    assert_eq!(entries[0].item_group_oid(), Some("IG.LBAE"));
    assert_eq!(entries[0].file_name(), Some("lbae.json"));
    assert!(entries[0].schema().is_some());
    assert!(inventory.batches_for("LBAE").is_some());
    assert!(inventory.dataset_by_id("LBAE").is_some());
    assert!(inventory.diagnostics().is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn report_json_detection_recognizes_file_and_stdout_envelopes_only() {
    assert!(SubmissionInventory::is_validation_report_json(
        br#"{"Conformance_Details":{},"Dataset_Details":[],"Issue_Summary":[],"Issue_Details":[],"Rules_Report":[]}"#
    ));
    assert!(SubmissionInventory::is_validation_report_json(
        br#"{"report_paths":{},"summary":{},"warnings":[],"payload":{}}"#
    ));
    assert!(!SubmissionInventory::is_validation_report_json(
        br#"{"datasetJSONVersion":"1.1","records":0,"name":"DM","columns":[],"rows":[]}"#
    ));
}

fn split_eval_rule() -> &'static str {
    r#"Authorities:
  - Organization: CDISC
    Standards: []
Core: {Id: CORE-900001, Status: Published, Version: '1'}
Description: Split-domain evaluation
Executability: Fully Executable
Rule Type: Record Data
Sensitivity: Record
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [LB]}
Check:
  all:
    - name: LBSEQ
      operator: is_not_unique_set
      value: [USUBJID]
Outcome:
  Message: Validation failed.
  Output Variables: [USUBJID, LBSEQ]
"#
}

fn split_eval_columns() -> &'static [(&'static str, &'static str)] {
    &[
        ("STUDYID", "string"),
        ("DOMAIN", "string"),
        ("USUBJID", "string"),
        ("LBSEQ", "integer"),
    ]
}

#[test]
fn file_loaded_split_dataset_json_evaluates_as_logical_domain_with_physical_provenance() {
    let dir = temp_dir("split-eval");
    write_dataset(
        &dir,
        "lbae.json",
        "LBAE",
        split_eval_columns(),
        vec![
            vec![json!("STUDY.A"), json!("LB"), json!("U0"), json!(1)],
            vec![json!("STUDY.A"), json!("LB"), json!("U1"), json!(2)],
        ],
        Some("OID.A"),
    );
    write_dataset(
        &dir,
        "lbds.json",
        "LBDS",
        split_eval_columns(),
        vec![
            vec![json!("STUDY.A"), json!("LB"), json!("U1"), json!(2)],
            vec![json!("STUDY.A"), json!("LB"), json!("U2"), json!(2)],
        ],
        Some("OID.A"),
    );
    let inventory = inventory_for(&dir, &[]).unwrap();
    let entries = inventory.dataset_entries();
    let report = core_rs::evaluate_rule_on_submission(
        split_eval_rule(),
        &entries,
        &core_rs::Budget::default(),
        |id| Ok::<_, std::convert::Infallible>(inventory.batches_for(id).map(<[_]>::to_vec)),
    )
    .unwrap();
    assert_eq!(report.reports().len(), 2);
    let first = &report.reports()[0];
    let second = &report.reports()[1];
    assert_eq!(first.dataset_id(), "LBAE");
    assert_eq!(second.dataset_id(), "LBDS");
    assert_eq!(first.record_findings().len(), 1);
    assert_eq!(second.record_findings().len(), 1);
    assert_eq!(first.record_findings()[0].origin().row_in_batch, 1);
    assert_eq!(second.record_findings()[0].origin().row_in_batch, 0);
    assert_eq!(
        inventory
            .dataset_by_id(first.dataset_id())
            .unwrap()
            .file_name,
        "lbae.json"
    );
    assert_eq!(
        inventory
            .dataset_by_id(second.dataset_id())
            .unwrap()
            .file_name,
        "lbds.json"
    );
    let domain = report
        .domain_result("domain:LBAE")
        .expect("logical LB domain result");
    assert_eq!(domain.source_input_indices(), &[0, 1]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn dataset_json_decimal_scales_align_losslessly_across_split_sources() {
    let dir = temp_dir("decimal-split");
    write_dataset(
        &dir,
        "lbzero.json",
        "LBZERO",
        &[
            ("DOMAIN", "string"),
            ("USUBJID", "string"),
            ("AVAL", "decimal"),
        ],
        Vec::new(),
        Some("OID.A"),
    );
    write_dataset(
        &dir,
        "lbae.json",
        "LBAE",
        &[
            ("DOMAIN", "string"),
            ("USUBJID", "string"),
            ("AVAL", "decimal"),
        ],
        vec![vec![json!("LB"), json!("U0"), json!("1.2")]],
        Some("OID.A"),
    );
    write_dataset(
        &dir,
        "lbds.json",
        "LBDS",
        &[
            ("DOMAIN", "string"),
            ("USUBJID", "string"),
            ("AVAL", "decimal"),
        ],
        vec![vec![json!("LB"), json!("U1"), json!("1.234")]],
        Some("OID.A"),
    );
    let inventory = inventory_for(&dir, &[]).unwrap();
    let entries = inventory.dataset_entries();
    let zero = inventory.dataset_by_id("LBZERO").unwrap();
    let zero_entry = core_rs::DatasetEntry::new("LBZERO").with_schema(zero.schema.as_ref());
    let mut sources: Vec<_> = entries
        .iter()
        .filter(|entry| ["LBAE", "LBDS"].contains(&entry.id()))
        .map(|entry| (entry, inventory.batches_for(entry.id()).unwrap()))
        .collect();
    sources.push((&zero_entry, zero.batches.as_deref().unwrap()));
    let table =
        core_rs::domain_table(&sources, Some("LB"), None, &core_rs::Budget::default()).unwrap();
    let schema = table.batches()[0].schema();
    assert_eq!(schema.field(2).data_type(), &DataType::Decimal128(38, 3));
    let first = table.batches()[0]
        .column(2)
        .as_any()
        .downcast_ref::<arrow_array::Decimal128Array>()
        .unwrap();
    let second = table.batches()[1]
        .column(2)
        .as_any()
        .downcast_ref::<arrow_array::Decimal128Array>()
        .unwrap();
    assert_eq!(first.value(0), 1200);
    assert_eq!(second.value(0), 1234);
    assert_eq!(table.batches()[2].num_rows(), 0);
    assert_eq!(
        table.batches()[2].schema().field(2).data_type(),
        &DataType::Decimal128(38, 3)
    );

    assert_eq!(
        zero.schema.field(2).data_type(),
        &DataType::Decimal128(38, 0)
    );
    assert_eq!(zero.batches.as_ref().unwrap()[0].num_rows(), 0);

    let mut eval_entries: Vec<_> = inventory
        .dataset_entries()
        .into_iter()
        .filter(|entry| ["LBAE", "LBDS"].contains(&entry.id()))
        .collect();
    // A zero-row fragment cannot prove DOMAIN from row evidence, so the
    // caller retains its explicit split declaration while the file supplies
    // its typed zero-row Decimal128(38, 0) batch.
    eval_entries.push(
        core_rs::DatasetEntry::new("LBZERO")
            .with_name("LBZERO")
            .with_domain("LB")
            .with_kind(DatasetKind::Split)
            .with_parent_domain("LB")
            .with_schema(zero.schema.as_ref()),
    );
    let report = core_rs::evaluate_rule_on_submission(
        r#"Authorities:
  - Organization: CDISC
    Standards: []
Core: {Id: CORE-999997, Status: Published, Version: '1'}
Description: decimal output probe
Executability: Fully Executable
Rule Type: Record Data
Sensitivity: Record
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [LB]}
Check:
  all:
    - name: AVAL
      operator: exists
Outcome:
  Message: decimal row
  Output Variables: [AVAL]
"#,
        &eval_entries,
        &core_rs::Budget::default(),
        |id| Ok::<_, std::convert::Infallible>(inventory.batches_for(id).map(<[_]>::to_vec)),
    )
    .unwrap();
    assert_eq!(report.reports().len(), 3);
    let zero_report = report
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "LBZERO")
        .unwrap();
    assert_eq!(zero_report.outcome(), Some(core_rs::CheckOutcome::Skip));
    let first = report
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "LBAE")
        .unwrap();
    let second = report
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "LBDS")
        .unwrap();
    assert_eq!(
        first.record_findings()[0].values()[0].value(),
        &core_rs::OutputValue::Decimal128(1200, 3)
    );
    assert_eq!(
        second.record_findings()[0].values()[0].value(),
        &core_rs::OutputValue::Decimal128(1234, 3)
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

fn class_probe_rule(scoped_class: &str) -> String {
    format!(
        r#"Authorities:
  - Organization: CDISC
    Standards: []
Core: {{Id: CORE-999998, Status: Published, Version: '1'}}
Description: class inference probe
Executability: Fully Executable
Check:
  all:
    - name: LB
      operator: exists
Outcome:
  Message: probe
  Output Variables: [LB]
Rule Type: Domain Presence Check
Scope:
  Classes: {{Include: [{scoped_class}]}}
  Domains: {{Include: [ALL]}}
Sensitivity: Dataset
"#
    )
}

fn evaluate_inventory_metadata_rule(
    inventory: &SubmissionInventory,
    yaml: &str,
    references: &core_rs::ReferenceData,
) -> core_rs::SubmissionReport {
    let entries = inventory.dataset_entries();
    core_rs::evaluate_rule_on_submission_with_references(
        yaml,
        &entries,
        references,
        &core_rs::Budget::default(),
        |_| Ok::<_, std::convert::Infallible>(None),
    )
    .unwrap()
}

fn write_simple_dataset(dir: &Path, file_name: &str, name: &str) {
    write_dataset(
        dir,
        file_name,
        name,
        &[("STUDYID", "string"), ("DOMAIN", "string")],
        vec![vec![json!("STUDY.A"), json!(name)]],
        Some("OID.A"),
    );
}

fn lb_library() -> core_rs::LibraryMetadata {
    core_rs::LibraryMetadata::from_json(
        "sdtmig",
        "3.4",
        r#"{
          "version": "3.4",
          "_links": {"self": {"href": "/mdr/sdtmig/3-4"}},
          "classes": [{
            "name": "Findings",
            "ordinal": "1",
            "datasets": [{
              "name": "LB",
              "ordinal": "1",
              "label": "Laboratory",
              "datasetVariables": [{"name": "STUDYID", "ordinal": "1", "core": "Req"}]
            }]
          }]
        }"#,
        None,
        &core_rs::Budget::default(),
    )
    .unwrap()
}

#[test]
fn file_loaded_inventory_class_resolution_uses_library_only_when_references_exist() {
    let dir = temp_dir("class-inference");
    write_simple_dataset(&dir, "lb.json", "LB");
    let inventory = inventory_for(&dir, &[]).unwrap();
    let yaml = class_probe_rule("FINDINGS");
    let without_refs =
        evaluate_inventory_metadata_rule(&inventory, &yaml, &core_rs::ReferenceData::new());
    assert_eq!(
        without_refs.reports()[0].outcome(),
        Some(core_rs::CheckOutcome::Skip)
    );
    let references = core_rs::ReferenceData::new().with_library(lb_library());
    let with_refs = evaluate_inventory_metadata_rule(&inventory, &yaml, &references);
    assert_ne!(
        with_refs.reports()[0].outcome(),
        Some(core_rs::CheckOutcome::Skip)
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

const MULTI_IG_DEFINE_XML: &str = r#"<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
<Study OID="S1"><MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
<def:Standards>
  <def:Standard OID="STD.1" Name="STDTMIG" Type="IG" Version="3.4"/>
  <def:Standard OID="STD.2" Name="SDTMIG-MD" Type="IG" Version="1.0"/>
</def:Standards>
<ItemGroupDef OID="IG.DM" Name="DM" def:StandardOID="STD.1"/>
<ItemGroupDef OID="IG.MD" Name="MD" def:StandardOID="STD.2"/>
</MetaDataVersion></Study></ODM>"#;

fn multi_ig_references() -> core_rs::ReferenceData {
    let define = core_rs::DefineMetadata::from_xml(
        MULTI_IG_DEFINE_XML,
        None,
        None,
        &core_rs::Budget::default(),
    )
    .unwrap();
    let sdtm = core_rs::LibraryMetadata::from_json(
        "sdtmig",
        "3.4",
        r#"{
          "version": "3.4",
          "_links": {"self": {"href": "/mdr/sdtmig/3-4"}},
          "classes": [{
            "name": "Special-Purpose",
            "ordinal": "1",
            "datasets": [{
              "name": "DM", "ordinal": "1", "label": "Demographics",
              "datasetVariables": [{"name": "STUDYID", "ordinal": "1", "core": "Req"}]
            }]
          }]
        }"#,
        None,
        &core_rs::Budget::default(),
    )
    .unwrap();
    let md = core_rs::LibraryMetadata::from_json(
        "sdtmig-md",
        "1.0",
        r#"{
          "version": "1.0",
          "_links": {"self": {"href": "/mdr/sdtmig-md/1-0"}},
          "classes": [{
            "name": "Findings",
            "ordinal": "1",
            "datasets": [{
              "name": "MD", "ordinal": "1", "label": "Device Measurements",
              "datasetVariables": [{"name": "MDTEST", "ordinal": "1", "core": "Req"}]
            }]
          }]
        }"#,
        None,
        &core_rs::Budget::default(),
    )
    .unwrap();
    core_rs::ReferenceData::new()
        .with_define(define)
        .with_library(sdtm)
        .with_additional_library(md)
        .unwrap()
}

#[test]
fn file_loaded_inventory_resolves_multi_ig_classes_per_define_standard() {
    let dir = temp_dir("multi-ig");
    write_simple_dataset(&dir, "dm.json", "DM");
    write_simple_dataset(&dir, "md.json", "MD");
    let inventory = inventory_for(&dir, &[]).unwrap();
    let references = multi_ig_references();
    let report = evaluate_inventory_metadata_rule(
        &inventory,
        &class_probe_rule("SPECIAL PURPOSE"),
        &references,
    );
    let dm = report
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "DM")
        .unwrap();
    let md = report
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "MD")
        .unwrap();
    assert_ne!(dm.outcome(), Some(core_rs::CheckOutcome::Skip));
    assert_eq!(md.outcome(), Some(core_rs::CheckOutcome::Skip));
    let report =
        evaluate_inventory_metadata_rule(&inventory, &class_probe_rule("FINDINGS"), &references);
    let dm = report
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "DM")
        .unwrap();
    let md = report
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "MD")
        .unwrap();
    assert_eq!(dm.outcome(), Some(core_rs::CheckOutcome::Skip));
    assert_ne!(md.outcome(), Some(core_rs::CheckOutcome::Skip));
    std::fs::remove_dir_all(&dir).unwrap();
}

fn define_variable_rule() -> String {
    "Core:\n  Id: DEFTEST\n  Version: \"1\"\n  Status: Draft\n\
     Description: a test rule\n\
     Executability: Fully Executable\n\
     Authorities:\n  - Organization: CDISC\n\
     Rule Type: Variable Metadata Check against Define XML\n\
     Sensitivity: Dataset\n\
     Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
     Outcome:\n  Message: metadata mismatch\n  Output Variables: [variable_name, variable_order_number, variable_label]\n\
     Check:\n  all:\n    - name: variable_name\n      operator: exists\n"
        .to_string()
}

fn oid_mismatch_dataset_json() -> Vec<u8> {
    let mut value: Value = serde_json::from_slice(&dataset_json(
        "LB",
        &[("LBTERM", "string")],
        vec![vec![json!("headache")]],
        Some("OID.A"),
    ))
    .unwrap();
    value
        .as_object_mut()
        .unwrap()
        .insert("itemGroupOID".into(), json!("IG.MISSING"));
    serde_json::to_vec(&value).unwrap()
}

#[test]
fn file_loaded_inventory_bad_define_item_group_oid_does_not_fall_back_to_name() {
    let dir = temp_dir("define-oid");
    std::fs::write(dir.join("lb.json"), oid_mismatch_dataset_json()).unwrap();
    let inventory = inventory_for(&dir, &[]).unwrap();
    let define = core_rs::DefineMetadata::from_xml(
        r#"<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
<Study OID="S1"><MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
<ItemGroupDef OID="IG.LB" Name="LB"><ItemRef ItemOID="IT.LBTERM" OrderNumber="1"/></ItemGroupDef>
<ItemDef OID="IT.LBTERM" Name="LBTERM"><Description><TranslatedText>Term</TranslatedText></Description></ItemDef>
</MetaDataVersion></Study></ODM>"#,
        None,
        None,
        &core_rs::Budget::default(),
    )
    .unwrap();
    let references = core_rs::ReferenceData::new().with_define(define);
    let report = evaluate_inventory_metadata_rule(&inventory, &define_variable_rule(), &references);
    assert_eq!(
        report.reports()[0].status(),
        core_rs::ExecutionStatus::Incomplete
    );
    assert_eq!(
        report.reports()[0].diagnostic().unwrap().code,
        "define_dataset_not_found"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[derive(Clone)]
struct XptColumn {
    name: &'static str,
    label: &'static str,
    numeric: bool,
    length: usize,
}

fn xpt_fixed(text: &str, len: usize) -> Vec<u8> {
    assert!(text.len() <= len);
    let mut bytes = text.as_bytes().to_vec();
    bytes.resize(len, b' ');
    bytes
}

fn xpt_exact(out: &mut Vec<u8>, bytes: &[u8]) {
    assert_eq!(bytes.len(), 80);
    out.extend_from_slice(bytes);
}

fn xpt_library_record() -> Vec<u8> {
    let mut record = Vec::new();
    record.extend(xpt_fixed("SAS", 8));
    record.extend(xpt_fixed("SAS", 8));
    record.extend(xpt_fixed("SASLIB", 8));
    record.extend(xpt_fixed("9.4", 8));
    record.extend(xpt_fixed("LINUX", 8));
    record.extend(xpt_fixed("", 24));
    record.extend(xpt_fixed("01JAN24:00:00:00", 16));
    record
}

fn xpt_member_records(name: &str) -> [Vec<u8>; 2] {
    let mut first = Vec::new();
    first.extend(xpt_fixed("SAS", 8));
    first.extend(xpt_fixed(name, 8));
    first.extend(xpt_fixed("SASDATA", 8));
    first.extend(xpt_fixed("9.4", 8));
    first.extend(xpt_fixed("LINUX", 8));
    first.extend(xpt_fixed("", 24));
    first.extend(xpt_fixed("01JAN24:00:00:00", 16));
    let mut second = Vec::new();
    second.extend(xpt_fixed("01JAN24:00:00:00", 16));
    second.extend(xpt_fixed("", 16));
    second.extend(xpt_fixed("", 40));
    second.extend(xpt_fixed("    DATA", 8));
    [first, second]
}

enum XptCell {
    Ibm(u64),
    Char(&'static str),
}

fn write_xpt_columns(name: &str, columns: &[XptColumn], rows: &[Vec<XptCell>]) -> Vec<u8> {
    let mut out = Vec::new();
    xpt_exact(
        &mut out,
        b"HEADER RECORD*******LIBRARY HEADER RECORD!!!!!!!000000000000000000000000000000  ",
    );
    xpt_exact(&mut out, &xpt_library_record());
    let mut library_second = xpt_fixed("01JAN24:00:00:00", 16);
    library_second.extend(xpt_fixed("", 64));
    xpt_exact(&mut out, &library_second);
    xpt_exact(
        &mut out,
        b"HEADER RECORD*******MEMBER  HEADER RECORD!!!!!!!000000000000000001600000000140  ",
    );
    xpt_exact(
        &mut out,
        b"HEADER RECORD*******DSCRPTR HEADER RECORD!!!!!!!000000000000000000000000000000  ",
    );
    for record in xpt_member_records(name) {
        xpt_exact(&mut out, &record);
    }
    let mut namestr_header = Vec::new();
    namestr_header.extend(b"HEADER RECORD*******NAMESTR HEADER RECORD!!!!!!!000000");
    namestr_header.extend(format!("{:04}", columns.len()).as_bytes());
    namestr_header.extend(b"00000000000000000000  ");
    xpt_exact(&mut out, &namestr_header);
    let mut position = 0usize;
    let mut namestrs = Vec::new();
    for (index, column) in columns.iter().enumerate() {
        let mut record = vec![0u8; 140];
        record[0..2].copy_from_slice(&if column.numeric { 1i16 } else { 2i16 }.to_be_bytes());
        record[4..6].copy_from_slice(&(column.length as i16).to_be_bytes());
        record[6..8].copy_from_slice(&((index + 1) as i16).to_be_bytes());
        record[8..16].copy_from_slice(&xpt_fixed(column.name, 8));
        record[16..56].copy_from_slice(&xpt_fixed(column.label, 40));
        record[84..88].copy_from_slice(&(position as i32).to_be_bytes());
        position += column.length;
        namestrs.extend(record);
    }
    while namestrs.len() % 80 != 0 {
        namestrs.push(b' ');
    }
    out.extend(namestrs);
    xpt_exact(
        &mut out,
        b"HEADER RECORD*******OBS     HEADER RECORD!!!!!!!000000000000000000000000000000  ",
    );
    for row in rows {
        for (column, cell) in columns.iter().zip(row) {
            match (column.numeric, cell) {
                (true, XptCell::Ibm(value)) => out.extend(&value.to_be_bytes()[..8]),
                (false, XptCell::Char(value)) => out.extend(xpt_fixed(value, column.length)),
                _ => panic!("cell type does not match column type"),
            }
        }
    }
    while out.len() % 80 != 0 {
        out.push(b' ');
    }
    out
}

fn write_split_xpt(name: &str, rows: &[Vec<XptCell>]) -> Vec<u8> {
    write_xpt_columns(
        name,
        &[
            XptColumn {
                name: "STUDYID",
                label: "",
                numeric: false,
                length: 8,
            },
            XptColumn {
                name: "DOMAIN",
                label: "",
                numeric: false,
                length: 2,
            },
            XptColumn {
                name: "USUBJID",
                label: "",
                numeric: false,
                length: 8,
            },
            XptColumn {
                name: "LBSEQ",
                label: "",
                numeric: true,
                length: 8,
            },
        ],
        rows,
    )
}

fn split_xpt_row(subject: &'static str, seq: u64) -> Vec<XptCell> {
    vec![
        XptCell::Char("STUDY.A"),
        XptCell::Char("LB"),
        XptCell::Char(subject),
        XptCell::Ibm(seq),
    ]
}

#[test]
fn file_loaded_split_xpt_evaluates_as_logical_domain_with_physical_provenance() {
    let dir = temp_dir("split-xpt-eval");
    std::fs::write(
        dir.join("lbae.xpt"),
        write_split_xpt(
            "LBAE",
            &[
                split_xpt_row("U0", 0x4110_0000_0000_0000),
                split_xpt_row("U1", 0x4120_0000_0000_0000),
            ],
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("lbds.xpt"),
        write_split_xpt(
            "LBDS",
            &[
                split_xpt_row("U1", 0x4120_0000_0000_0000),
                split_xpt_row("U2", 0x4120_0000_0000_0000),
            ],
        ),
    )
    .unwrap();
    let inventory = inventory_for(&dir, &[]).unwrap();
    let entries = inventory.dataset_entries();
    let report = core_rs::evaluate_rule_on_submission(
        split_eval_rule(),
        &entries,
        &core_rs::Budget::default(),
        |id| Ok::<_, std::convert::Infallible>(inventory.batches_for(id).map(<[_]>::to_vec)),
    )
    .unwrap();
    assert_eq!(report.reports().len(), 2);
    let first = &report.reports()[0];
    let second = &report.reports()[1];
    assert_eq!(first.dataset_id(), "LBAE");
    assert_eq!(second.dataset_id(), "LBDS");
    assert_eq!(first.record_findings()[0].origin().row_in_batch, 1);
    assert_eq!(second.record_findings()[0].origin().row_in_batch, 0);
    assert_eq!(
        inventory
            .dataset_by_id(first.dataset_id())
            .unwrap()
            .file_name,
        "lbae.xpt"
    );
    assert_eq!(
        inventory
            .dataset_by_id(second.dataset_id())
            .unwrap()
            .file_name,
        "lbds.xpt"
    );
    assert!(report.domain_result("domain:LBAE").is_some());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn file_loaded_dataset_json_preserves_column_order_and_labels_in_define_metadata_checks() {
    let dir = temp_dir("define-order-labels");
    let document = json!({
        "datasetJSONVersion":"1.1.0",
        "itemGroupOID":"IG.LB",
        "records":1,
        "name":"LB",
        "columns":[
            {"itemOID":"IT.SECOND","name":"SECOND","label":"second submitted label","dataType":"string"},
            {"itemOID":"IT.FIRST","name":"FIRST","label":"first submitted label","dataType":"string"}
        ],
        "rows":[["b","a"]]
    });
    std::fs::write(dir.join("lb.json"), serde_json::to_vec(&document).unwrap()).unwrap();
    let inventory = inventory_for(&dir, &[]).unwrap();
    let define = core_rs::DefineMetadata::from_xml(
        r#"<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
<Study OID="S1"><MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
<ItemGroupDef OID="IG.LB" Name="LB"><ItemRef ItemOID="IT.SECOND" OrderNumber="1"/><ItemRef ItemOID="IT.FIRST" OrderNumber="2"/></ItemGroupDef>
<ItemDef OID="IT.SECOND" Name="SECOND"><Description><TranslatedText>define second</TranslatedText></Description></ItemDef>
<ItemDef OID="IT.FIRST" Name="FIRST"><Description><TranslatedText>define first</TranslatedText></Description></ItemDef>
</MetaDataVersion></Study></ODM>"#,
        None,
        None,
        &core_rs::Budget::default(),
    )
    .unwrap();
    let references = core_rs::ReferenceData::new().with_define(define);
    let report = evaluate_inventory_metadata_rule(&inventory, &define_variable_rule(), &references);
    assert_eq!(
        report.reports()[0].status(),
        core_rs::ExecutionStatus::Succeeded
    );
    let findings = report.reports()[0]
        .dataset_finding()
        .unwrap()
        .variable_findings();
    assert_eq!(findings.len(), 2);
    assert_eq!(findings[0].variable_name(), "SECOND");
    assert_eq!(findings[0].variable_order_number(), 1);
    assert_eq!(findings[1].variable_name(), "FIRST");
    assert_eq!(findings[1].variable_order_number(), 2);
    assert_eq!(
        findings[0].values()[2].value(),
        &core_rs::OutputValue::Text("second submitted label".to_string())
    );
    assert_eq!(
        findings[1].values()[2].value(),
        &core_rs::OutputValue::Text("first submitted label".to_string())
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn zero_row_standard_dataset_satisfies_study_domain_presence_without_unknown_domain() {
    let dir = temp_dir("study-presence");
    write_dataset(
        &dir,
        "ts.json",
        "TS",
        &[("STUDYID", "string"), ("DOMAIN", "string")],
        Vec::new(),
        Some("OID.A"),
    );
    let inventory = inventory_for(&dir, &[]).unwrap();
    assert_eq!(
        inventory.datasets()[0].derived.domain.as_deref(),
        Some("TS")
    );
    assert_eq!(
        inventory.datasets()[0].derived.dataset_kind,
        Some(DatasetKind::Regular)
    );
    let entries = inventory.dataset_entries();
    let report = core_rs::evaluate_rule_on_submission(
        include_str!("../../../tests/fixtures/composed/ts_domain_presence.yaml"),
        &entries,
        &core_rs::Budget::default(),
        |_| Ok::<_, std::convert::Infallible>(None),
    )
    .unwrap();
    let study = report.study().expect("study report");
    assert_eq!(study.status(), core_rs::ExecutionStatus::Succeeded);
    assert_eq!(study.outcome(), Some(core_rs::CheckOutcome::Pass));
    assert!(study.diagnostic().is_none());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn file_loaded_xpt_preserves_column_order_and_labels_in_define_metadata_checks() {
    let dir = temp_dir("define-xpt-order-labels");
    std::fs::write(
        dir.join("lb.xpt"),
        write_xpt_columns(
            "LB",
            &[
                XptColumn {
                    name: "SECOND",
                    label: "second XPT label",
                    numeric: false,
                    length: 8,
                },
                XptColumn {
                    name: "FIRST",
                    label: "first XPT label",
                    numeric: false,
                    length: 8,
                },
            ],
            &[],
        ),
    )
    .unwrap();
    let inventory = inventory_for(&dir, &[]).unwrap();
    let define = core_rs::DefineMetadata::from_xml(
        r#"<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
<Study OID="S1"><MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
<ItemGroupDef OID="IG.LB" Name="LB"><ItemRef ItemOID="IT.SECOND" OrderNumber="1"/><ItemRef ItemOID="IT.FIRST" OrderNumber="2"/></ItemGroupDef>
<ItemDef OID="IT.SECOND" Name="SECOND"><Description><TranslatedText>define second</TranslatedText></Description></ItemDef>
<ItemDef OID="IT.FIRST" Name="FIRST"><Description><TranslatedText>define first</TranslatedText></Description></ItemDef>
</MetaDataVersion></Study></ODM>"#,
        None,
        None,
        &core_rs::Budget::default(),
    )
    .unwrap();
    let references = core_rs::ReferenceData::new().with_define(define);
    let report = evaluate_inventory_metadata_rule(&inventory, &define_variable_rule(), &references);
    assert_eq!(
        report.reports()[0].status(),
        core_rs::ExecutionStatus::Succeeded
    );
    let findings = report.reports()[0]
        .dataset_finding()
        .unwrap()
        .variable_findings();
    assert_eq!(findings.len(), 2);
    assert_eq!(findings[0].variable_name(), "SECOND");
    assert_eq!(findings[0].variable_order_number(), 1);
    assert_eq!(findings[1].variable_name(), "FIRST");
    assert_eq!(findings[1].variable_order_number(), 2);
    assert_eq!(
        findings[0].values()[2].value(),
        &core_rs::OutputValue::Text("second XPT label".to_string())
    );
    assert_eq!(
        findings[1].values()[2].value(),
        &core_rs::OutputValue::Text("first XPT label".to_string())
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn decimal_scale_alignment_overflow_is_a_physical_split_evaluation_diagnostic() {
    let dir = temp_dir("decimal-overflow-eval");
    let scale38_value = format!("0.{}1", "0".repeat(37));
    write_dataset(
        &dir,
        "lbae.json",
        "LBAE",
        &[("DOMAIN", "string"), ("AVAL", "decimal")],
        vec![vec![json!("LB"), json!("99")]],
        Some("OID.A"),
    );
    write_dataset(
        &dir,
        "lbds.json",
        "LBDS",
        &[("DOMAIN", "string"), ("AVAL", "decimal")],
        vec![vec![json!("LB"), json!(scale38_value)]],
        Some("OID.A"),
    );
    let inventory = inventory_for(&dir, &[]).unwrap();
    let entries = inventory.dataset_entries();
    let report = core_rs::evaluate_rule_on_submission(
        split_eval_rule(),
        &entries,
        &core_rs::Budget::default(),
        |id| Ok::<_, std::convert::Infallible>(inventory.batches_for(id).map(<[_]>::to_vec)),
    )
    .unwrap();
    assert_eq!(report.reports().len(), 2);
    for physical in report.reports() {
        assert_eq!(physical.status(), core_rs::ExecutionStatus::Incomplete);
        let diagnostic = physical.diagnostic().unwrap();
        assert_eq!(diagnostic.code, "evaluation_error");
        assert!(diagnostic.message.contains("AVAL"));
        assert!(diagnostic.message.contains("overflows Decimal128(38, 38)"));
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn metadata_inventory_derives_split_and_ts_evidence_without_eager_batches() {
    let dir = temp_dir("metadata-light");
    let columns = [
        ("STUDYID", "string"),
        ("DOMAIN", "string"),
        ("TSVCDVER", "string"),
    ];
    let first = write_dataset(
        &dir,
        "lbae.json",
        "LBAE",
        &columns,
        vec![vec![json!("S1"), json!("LB"), json!("2024-09-27")]],
        None,
    );
    let second = write_dataset(
        &dir,
        "lbds.json",
        "LBDS",
        &columns,
        vec![vec![json!("S1"), json!("LB"), json!("2024-09-27")]],
        None,
    );
    let ts = write_dataset(
        &dir,
        "ts.json",
        "TS",
        &columns,
        vec![vec![json!("S1"), json!("TS"), json!("2025-03-28")]],
        None,
    );
    let inventory = SubmissionInventory::load_metadata_with_options(
        &SubmissionInput::DatasetPaths(vec![first, second, ts]),
        &core_rs_io::DatasetReadOptions::default(),
    )
    .unwrap();
    assert!(
        inventory
            .datasets()
            .iter()
            .all(|dataset| dataset.batches.is_none())
    );
    assert_eq!(inventory.datasets()[0].row_count, 1);
    assert_eq!(
        inventory.datasets()[0].derived.domain.as_deref(),
        Some("LB")
    );
    assert_eq!(
        inventory.datasets()[0].derived.dataset_kind,
        Some(DatasetKind::Split)
    );
    assert_eq!(inventory.datasets()[0].study_ids, ["S1"]);
    let ts = inventory.dataset_by_id("TS").unwrap();
    assert_eq!(ts.ts_ct_versions, ["2025-03-28"]);
    let _ = std::fs::remove_dir_all(dir);
}

fn load_metadata(paths: Vec<PathBuf>) -> Result<SubmissionInventory, SubmissionInputError> {
    SubmissionInventory::load_metadata_with_options(
        &SubmissionInput::DatasetPaths(paths),
        &core_rs_io::DatasetReadOptions::default(),
    )
}

fn ndjson_document(name: &str, records: usize, rows: &[&str]) -> String {
    let metadata = json!({
        "datasetJSONVersion":"1.1.0",
        "itemGroupOID":format!("IG.{name}"),
        "records":records,
        "name":name,
        "columns":[
            {"itemOID":"IT.STUDYID","name":"STUDYID","dataType":"string"},
            {"itemOID":"IT.DOMAIN","name":"DOMAIN","dataType":"string"}
        ]
    });
    let mut text = metadata.to_string();
    text.push('\n');
    for row in rows {
        text.push_str(row);
        text.push('\n');
    }
    text
}

#[test]
fn metadata_inventory_rejects_dataset_json_table_integrity_errors_without_row_decode() {
    let dir = temp_dir("metadata-integrity-json");
    let mut document: Value = serde_json::from_slice(&dataset_json(
        "DM",
        &[("DOMAIN", "string")],
        vec![vec![json!("DM")]],
        None,
    ))
    .unwrap();
    document["records"] = json!(0);
    let path = dir.join("dm.json");
    std::fs::write(&path, document.to_string()).unwrap();
    let error = load_metadata(vec![path]).unwrap_err();
    assert!(
        error.to_string().contains("records is 0 but 1 data rows"),
        "{error}"
    );
    std::fs::remove_dir_all(&dir).unwrap();

    let dir = temp_dir("metadata-integrity-broken-ndjson");
    let path = dir.join("dm.ndjson");
    std::fs::write(&path, ndjson_document("DM", 1, &["{broken"])).unwrap();
    let error = load_metadata(vec![path]).unwrap_err();
    assert!(
        error.to_string().contains("invalid NDJSON data row JSON"),
        "{error}"
    );
    std::fs::remove_dir_all(&dir).unwrap();

    let dir = temp_dir("metadata-integrity-width-ndjson");
    let path = dir.join("dm.ndjson");
    std::fs::write(&path, ndjson_document("DM", 1, &[r#"["S1","DM","extra"]"#])).unwrap();
    let error = load_metadata(vec![path]).unwrap_err();
    assert!(
        error.to_string().contains("has width 3 but 2 columns"),
        "{error}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn metadata_inventory_single_pass_extracts_studyid_and_rejects_split_conflicts() {
    let dir = temp_dir("metadata-study-conflict");
    let first = write_dataset(
        &dir,
        "lbae.json",
        "LBAE",
        split_columns(),
        split_rows(Some("STUDY.A"), "LB"),
        None,
    );
    let second = write_dataset(
        &dir,
        "lbds.json",
        "LBDS",
        split_columns(),
        split_rows(Some("STUDY.B"), "LB"),
        None,
    );
    let error = load_metadata(vec![first.clone(), second]).unwrap_err();
    assert!(
        matches!(
            error,
            SubmissionInputError::ConflictingStudyIds { ref attribute, .. } if *attribute == "STUDYID"
        ),
        "{error:?}"
    );

    let consistent = dir.join("lbds.json");
    std::fs::write(
        &consistent,
        dataset_json(
            "LBDS",
            split_columns(),
            split_rows(Some("STUDY.A"), "LB"),
            None,
        ),
    )
    .unwrap();
    let inventory = load_metadata(vec![first, consistent]).unwrap();
    assert!(
        inventory
            .datasets()
            .iter()
            .all(|dataset| dataset.batches.is_none())
    );
    assert!(
        inventory
            .datasets()
            .iter()
            .all(|dataset| dataset.study_ids == ["STUDY.A"])
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn inventory_populates_sha256_matching_the_file_on_disk() {
    let dir = temp_dir("sha256");
    let columns: &[(&str, &str)] = &[("STUDYID", "string"), ("DOMAIN", "string")];
    let rows = vec![vec![json!("S1"), json!("DM")]];
    let path = write_dataset(&dir, "dm.json", "DM", columns, rows.clone(), None);

    for inventory in [
        inventory_for(&dir, &["json"]).unwrap(),
        SubmissionInventory::load_metadata_with_options(
            &SubmissionInput::DataDir {
                dir: dir.to_path_buf(),
                filetypes: vec!["json".to_string()],
            },
            &core_rs_io::DatasetReadOptions::default(),
        )
        .unwrap(),
    ] {
        let dataset = inventory
            .datasets()
            .iter()
            .find(|dataset| dataset.id == "DM")
            .unwrap();
        let expected = core_rs::digest::sha256_file(&path).unwrap();
        assert_eq!(dataset.metadata.sha256.as_deref(), Some(expected.as_str()));
    }

    // Rewriting the file with different contents changes the digest.
    std::fs::write(
        &path,
        dataset_json("DM", columns, vec![vec![json!("S2"), json!("DM")]], None),
    )
    .unwrap();
    let inventory = inventory_for(&dir, &["json"]).unwrap();
    let dataset = inventory
        .datasets()
        .iter()
        .find(|dataset| dataset.id == "DM")
        .unwrap();
    assert_eq!(
        dataset.metadata.sha256.as_deref(),
        Some(core_rs::digest::sha256_file(&path).unwrap().as_str())
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn metadata_inventory_rejects_invalid_utf8_in_non_evidence_xpt_columns() {
    let dir = temp_dir("metadata-xpt-utf8");
    let columns = [
        XptColumn {
            name: "STUDYID",
            label: "",
            numeric: false,
            length: 8,
        },
        XptColumn {
            name: "COMMENTS",
            label: "",
            numeric: false,
            length: 8,
        },
    ];
    let rows = [vec![XptCell::Char("S1"), XptCell::Char("good")]];
    let mut bytes = write_xpt_columns("DM", &columns, &rows);
    // Corrupt the character cell of the non-evidence COMMENTS column.
    let position = bytes
        .windows(4)
        .position(|window| window == b"good")
        .expect("cell bytes present");
    bytes[position] = 0xff;
    let path = dir.join("dm.xpt");
    std::fs::write(&path, &bytes).unwrap();
    let error = load_metadata(vec![path]).unwrap_err();
    assert!(
        error.to_string().contains("invalid UTF-8"),
        "unexpected error: {error}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn strict_inventory_collects_all_per_file_failures() {
    let dir = temp_dir("metadata-multi-error");
    let first = dir.join("cm.json");
    std::fs::write(&first, b"{broken json").unwrap();
    let second = dir.join("mh.json");
    std::fs::write(&second, b"{also broken").unwrap();
    let error = load_metadata(vec![first, second]).unwrap_err();
    let text = error.to_string();
    assert!(text.contains("2 dataset files failed to load"), "{text}");
    assert!(text.contains("cm.json"), "{text}");
    assert!(text.contains("mh.json"), "{text}");
    std::fs::remove_dir_all(&dir).unwrap();
}
