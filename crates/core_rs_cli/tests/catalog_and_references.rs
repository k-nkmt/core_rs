use core_rs::{CheckOutcome, ExecutionStatus};
use core_rs_cli::{
    CatalogError, CatalogIndex, ExternalDictionaryPaths, ReferenceError, ReferenceRequest,
    RuleFormat, RuleSelectionRequest, extract_rule_metadata_from_yaml, load_references,
    normalize_standard, normalize_substandard, normalize_version, select_rules,
};
use core_rs_io::{SubmissionInput, SubmissionInventory, read_dataset_json_bytes};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_TEMP: AtomicUsize = AtomicUsize::new(0);

struct TestDir(PathBuf);
impl TestDir {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "core-rs-cli-t04-{}-{tag}-{}",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn path(&self) -> &Path {
        &self.0
    }
    fn write(&self, relative: &str, contents: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, contents).unwrap();
        path
    }
}
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn rule_yaml(id: &str, organizations: &[&str]) -> String {
    let standards: String = organizations
        .iter()
        .map(|organization| format!(
            "  - Organization: {organization}\n    Standards:\n      - Name: SDTMIG\n        Version: '3.4'\n"
        ))
        .collect();
    format!(
        "Authorities:\n{standards}Core:\n  Id: {id}\n  Status: Published\n  Version: '1'\nDescription: selection fixture\n"
    )
}

fn write_rule_catalog(dir: &TestDir) {
    dir.write("rules/001.yml", rule_yaml("CORE-900001", &["CDISC"]));
    dir.write("rules/303.yml", rule_yaml("CORE-900004", &["FDA"]));
    dir.write("rules/007.yml", rule_yaml("CORE-900002", &["CDISC", "FDA"]));
    dir.write(
        "index.json",
        serde_json::to_string_pretty(&json!({
            "schema_version": 1,
            "rules": {
                "CORE-900001": {"path": "rules/001.yml", "authorities": [{"organization":"CDISC","standard":"SDTMIG","version":"3.4"}]},
                "CORE-900004": {"path": "rules/303.yml", "authorities": [{"organization":"FDA","standard":"SDTMIG","version":"3.4"}]},
                "CORE-900002": {"path": "rules/007.yml", "authorities": [
                    {"organization":"CDISC","standard":"SDTMIG","version":"3.4"},
                    {"organization":"FDA","standard":"SDTMIG","version":"3.4"}
                ]}
            }
        }))
        .unwrap(),
    );
}

fn selection(dir: &Path, version: &str) -> RuleSelectionRequest {
    RuleSelectionRequest {
        catalog_dir: Some(dir.to_path_buf()),
        standard: Some("SDTMIG".into()),
        version: Some(version.into()),
        ..RuleSelectionRequest::default()
    }
}

#[test]
fn catalog_selection_normalizes_versions_and_deduplicates_cdisc_fda_rules() {
    let dir = TestDir::new("select");
    write_rule_catalog(&dir);

    for version in ["3-4", "3.4"] {
        let selected = select_rules(&selection(dir.path(), version)).unwrap();
        let ids: Vec<_> = selected.iter().map(|rule| rule.id.as_str()).collect();
        assert_eq!(ids, ["CORE-900001", "CORE-900002", "CORE-900004"]);
        assert!(selected.iter().all(|rule| !rule.local));
    }

    let yaml = rule_yaml("CORE-900002", &["CDISC", "FDA"]);
    let metadata = extract_rule_metadata_from_yaml(&yaml).unwrap();
    assert_eq!(metadata.id.as_deref(), Some("CORE-900002"));
    assert_eq!(metadata.status.as_deref(), Some("Published"));
    assert_eq!(metadata.version.as_deref(), Some("1"));
    assert_eq!(metadata.authorities.len(), 2);
    assert_eq!(normalize_standard(" STDTMIG "), "sdtmig");
    assert_eq!(normalize_version("3-4"), "3.4");
    assert_eq!(normalize_version("3.4"), "3.4");
    assert_eq!(normalize_substandard(" SDTM "), "sdtm");
}

#[test]
fn catalog_selection_excludes_draft_rules() {
    let dir = TestDir::new("draft-selection");
    write_rule_catalog(&dir);
    let draft = rule_yaml("CORE-900003", &["CDISC"]).replace("Status: Published", "Status: Draft");
    dir.write("rules/draft.yml", &draft);
    let index_path = dir.path().join("index.json");
    let mut index: Value =
        serde_json::from_str(&std::fs::read_to_string(&index_path).unwrap()).unwrap();
    index["rules"]["CORE-900003"] = json!({
        "path": "rules/draft.yml",
        "status": "Draft",
        "authorities": [{"organization":"CDISC","standard":"SDTMIG","version":"3.4"}]
    });
    std::fs::write(&index_path, serde_json::to_string_pretty(&index).unwrap()).unwrap();

    let selected = select_rules(&selection(dir.path(), "3.4")).unwrap();
    let ids: Vec<_> = selected.iter().map(|rule| rule.id.as_str()).collect();
    assert!(!ids.contains(&"CORE-900003"));
    assert!(ids.contains(&"CORE-900001"));

    index["rules"]["CORE-900003"]["status"] = Value::Null;
    std::fs::write(&index_path, serde_json::to_string_pretty(&index).unwrap()).unwrap();
    let selected = select_rules(&selection(dir.path(), "3.4")).unwrap();
    assert!(
        !selected.iter().any(|rule| rule.id == "CORE-900003"),
        "YAML Draft status must exclude the rule even when catalog status is absent"
    );
}

#[test]
fn rule_selection_reports_version_unknown_include_exclude_zero_and_duplicate_ids() {
    let dir = TestDir::new("select-errors");
    write_rule_catalog(&dir);

    let mismatch = select_rules(&selection(dir.path(), "3.3")).unwrap_err();
    assert!(matches!(mismatch, CatalogError::NoRulesSelected));

    let mut request = selection(dir.path(), "3.4");
    request.include_rules = vec!["CORE-999999".into()];
    assert!(matches!(
        select_rules(&request),
        Err(CatalogError::UnknownRuleId { .. })
    ));

    let mut request = selection(dir.path(), "3.4");
    request.include_rules = vec!["CORE-900001".into(), "CORE-900002".into()];
    request.exclude_rules = vec!["CORE-900002".into()];
    let selected = select_rules(&request).unwrap();
    assert_eq!(
        selected
            .iter()
            .map(|rule| rule.id.as_str())
            .collect::<Vec<_>>(),
        ["CORE-900001"]
    );

    let mut request = selection(dir.path(), "3.4");
    request.exclude_rules = vec![
        "CORE-900001".into(),
        "CORE-900002".into(),
        "CORE-900004".into(),
    ];
    assert!(matches!(
        select_rules(&request),
        Err(CatalogError::NoRulesSelected)
    ));

    let local = TestDir::new("duplicates");
    let first = local.write("a.yml", rule_yaml("CORE-999001", &["CDISC"]));
    let second = local.write(
        "b.yml",
        rule_yaml("CORE-999001", &["CDISC"]).replace("selection fixture", "different definition"),
    );
    let request = RuleSelectionRequest {
        local_rules: vec![first, second],
        ..RuleSelectionRequest::default()
    };
    assert!(matches!(
        select_rules(&request),
        Err(CatalogError::DuplicateRuleId { .. })
    ));
}

#[test]
fn local_rules_use_sorted_paths_and_custom_rules_get_file_derived_ids() {
    let dir = TestDir::new("local-rules");
    dir.write("nested/z.yml", "Core:\n  Id: CORE-999010\n");
    dir.write("a.yml", "Core:\n  Id: CORE-999009\n");
    dir.write("nested/deeper/m.yaml", "Core:\n  Id: CORE-999011\n");
    let request = RuleSelectionRequest {
        local_rules: vec![dir.path().to_path_buf()],
        ..RuleSelectionRequest::default()
    };
    let selected = select_rules(&request).unwrap();
    assert_eq!(
        selected
            .iter()
            .map(|rule| rule.id.as_str())
            .collect::<Vec<_>>(),
        ["CORE-999009", "CORE-999011", "CORE-999010"]
    );
    assert!(selected.iter().all(|rule| rule.local));

    let custom_dir = TestDir::new("custom-rules");
    custom_dir.write("one.yml", "Description: first custom rule\n");
    custom_dir.write("two.yml", "Description: second custom rule\n");
    let request = RuleSelectionRequest {
        local_rules: vec![custom_dir.path().to_path_buf()],
        format: RuleFormat::Custom,
        ..RuleSelectionRequest::default()
    };
    let selected = select_rules(&request).unwrap();
    assert_eq!(selected.len(), 2);
    assert_ne!(selected[0].id, selected[1].id);
    assert!(selected.iter().all(|rule| rule.id.starts_with("local:")));

    let request = RuleSelectionRequest {
        local_rules: vec![custom_dir.path().join("one.yml")],
        ..RuleSelectionRequest::default()
    };
    assert!(matches!(
        select_rules(&request),
        Err(CatalogError::MissingRuleId { .. })
    ));
}

#[test]
fn catalog_paths_must_be_safe_relative_paths() {
    let dir = TestDir::new("traversal");
    for bad_path in ["../secret.yml", "/absolute.yml"] {
        dir.write(
            "index.json",
            serde_json::to_string(&json!({
                "schema_version": 1,
                "rules": {"CORE-1": {"path": bad_path}}
            }))
            .unwrap(),
        );
        assert!(
            matches!(
                CatalogIndex::load(dir.path()),
                Err(CatalogError::UnsafeCatalogPath { .. })
            ),
            "{bad_path}"
        );
    }
}

const IG_JSON: &str = r#"{
  "version": "3.4",
  "_links": {"self": {"href": "/mdr/sdtmig/3-4"}, "model": {"href": "/mdr/sdtm/2-0"}},
  "classes": [{
    "name": "Trial Design",
    "ordinal": "1",
    "datasets": [{
      "name": "TS", "ordinal": "1", "label": "Trial Summary",
      "datasetVariables": [
        {"name": "STUDYID", "ordinal": "1"},
        {"name": "DOMAIN", "ordinal": "2"},
        {"name": "TSPARMCD", "ordinal": "3"},
        {"name": "TSVAL", "ordinal": "4"},
        {"name": "TSVCDREF", "ordinal": "5"},
        {"name": "TSVCDVER", "ordinal": "6"}
      ]
    }]
  },{
    "name": "Special-Purpose",
    "ordinal": "2",
    "datasets": [{
      "name": "DM", "ordinal": "1", "label": "Demographics",
      "datasetVariables": [{"name": "STUDYID", "ordinal": "1"}]
    }]
  }]
}"#;

const MODEL_JSON: &str = r#"{
  "version": "2.0",
  "_links": {"self": {"href": "/mdr/sdtm/2-0"}},
  "classes": [{"name": "Trial Design", "ordinal": "1"}],
  "datasets": []
}"#;

const MD_IG_JSON: &str = r#"{
  "version": "1.0",
  "_links": {"self": {"href": "/mdr/sdtmig-md/1-0"}},
  "classes": [{
    "name": "Findings",
    "ordinal": "1",
    "datasets": [{
      "name": "MD", "ordinal": "1", "label": "Device Measurements",
      "datasetVariables": [{"name": "MDTEST", "ordinal": "1"}]
    }]
  }]
}"#;

const CT_2024: &str = r#"{"version":"2024-09-27","codelists":[{"conceptId":"C1","submissionValue":"TEST","terms":[{"conceptId":"T1","submissionValue":"A"}]}]}"#;
const CT_2025: &str = r#"{"version":"2025-03-28","codelists":[{"conceptId":"C1","submissionValue":"TEST","terms":[{"conceptId":"T1","submissionValue":"A"},{"conceptId":"T2","submissionValue":"B"}]}]}"#;

fn write_reference_catalog(dir: &TestDir, include_md_ig: bool) {
    dir.write("standards/sdtmig/ig.json", IG_JSON);
    dir.write("standards/sdtmig/model.json", MODEL_JSON);
    if include_md_ig {
        dir.write("standards/sdtmig-md/ig.json", MD_IG_JSON);
    }
    dir.write("ct/2024.json", CT_2024);
    dir.write("ct/2025.json", CT_2025);
    dir.write(
        "ct/catalog.json",
        json!(["sdtmct-2024-09-27", "sdtmct-2025-03-28"]).to_string(),
    );
    dir.write(
        "tables/cg_taugs.json",
        json!([{"fda_guides":"Oncology"}]).to_string(),
    );
    dir.write(
        "tables/fda.json",
        json!([{"use":"submission","standard":"SDTM","fda_centers":"CDER","exchange_format":"XPT","sdo":"CDISC","property":"SDTM","property_version":"3.4"}]).to_string(),
    );
    let mut standards = vec![json!({
        "standard":"sdtmig","version":"3.4","ig_path":"standards/sdtmig/ig.json","model_path":"standards/sdtmig/model.json"
    })];
    if include_md_ig {
        standards.push(
            json!({"standard":"sdtmig-md","version":"1.0","ig_path":"standards/sdtmig-md/ig.json"}),
        );
    }
    dir.write(
        "index.json",
        serde_json::to_string_pretty(&json!({
            "schema_version": 1,
            "standards": standards,
            "ct_packages": {
                "sdtmct-2024-09-27": {"path":"ct/2024.json"},
                "sdtmct-2025-03-28": {"path":"ct/2025.json"}
            },
            "ct_catalog": {"path":"ct/catalog.json"},
            "reference_tables": {
                "cg_taugs": {"path":"tables/cg_taugs.json"},
                "fda_submission_standards": {"path":"tables/fda.json"}
            }
        }))
        .unwrap(),
    );
}

fn dataset_json(name: &str, columns: &[(&str, &str)], rows: Vec<Vec<Value>>) -> Vec<u8> {
    let columns: Vec<Value> = columns
        .iter()
        .map(|(name, data_type)| json!({"itemOID":format!("IT.{name}"),"name":name,"dataType":data_type}))
        .collect();
    serde_json::to_vec(&json!({
        "datasetJSONVersion":"1.1.0",
        "itemGroupOID":format!("IG.{name}"),
        "records":rows.len(),
        "name":name,
        "columns":columns,
        "rows":rows
    }))
    .unwrap()
}

fn write_ts_dataset(dir: &TestDir, tsval: &str, version: &str) -> PathBuf {
    dir.write(
        "submission/ts.json",
        dataset_json(
            "TS",
            &[
                ("STUDYID", "string"),
                ("DOMAIN", "string"),
                ("TSPARMCD", "string"),
                ("TSVAL", "string"),
                ("TSVCDREF", "string"),
                ("TSVCDVER", "string"),
            ],
            vec![vec![
                json!("S1"),
                json!("TS"),
                json!("CTAUG"),
                json!(tsval),
                json!("CDISC"),
                json!(version),
            ]],
        ),
    )
}

fn inventory_for(path: &Path) -> SubmissionInventory {
    SubmissionInventory::load(&SubmissionInput::DatasetPaths(vec![path.to_path_buf()])).unwrap()
}

fn evaluate_inventory(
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
        |id| Ok::<_, std::convert::Infallible>(inventory.batches_for(id).map(<[_]>::to_vec)),
    )
    .unwrap()
}

fn dates_rule() -> String {
    "Core:\n  Id: CT-761\n  Version: \"1\"\n  Status: Draft\n\
     Description: a test rule\n\
     Executability: Fully Executable\n\
     Authorities:\n  - Organization: CDISC\n\
     Check:\n  all:\n\
     \x20   - name: TSVCDREF\n      operator: equal_to\n      value: CDISC\n      value_is_literal: true\n\
     \x20   - name: TSVCDVER\n      operator: is_not_contained_by\n      value: $valid_dates\n\
     Operations:\n  - ct_package_types: [SDTM]\n    id: $valid_dates\n    operator: valid_codelist_dates\n\
     Outcome:\n  Message: not a published date\n  Output Variables: [TSVCDVER, TSVCDREF]\n\
     Rule Type: Record Data\n\
     Scope:\n  Classes:\n    Include: [TRIAL DESIGN]\n  Domains:\n    Include: [TS]\n\
     Sensitivity: Record\n".to_string()
}

fn table_rule(id: &str, operation_domain: &str, operation_name: &str, output: &str) -> String {
    format!(
        "Core:\n  Id: {id}\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: FDA\n\
         Check:\n  all:\n    - name: TSVAL\n      operator: is_not_contained_by\n      value: ${output}\n\
         Operations:\n  - id: ${output}\n    operator: distinct\n    domain: {operation_domain}\n    name: {operation_name}\n\
         Outcome:\n  Message: table miss\n  Output Variables: [TSVAL]\n\
         Rule Type: Record Data\n\
         Scope:\n  Classes:\n    Include: [TRIAL DESIGN]\n  Domains:\n    Include: [TS]\n\
         Sensitivity: Record\n"
    )
}

fn reference_request(catalog_dir: &Path) -> ReferenceRequest {
    ReferenceRequest {
        catalog_dir: Some(catalog_dir.to_path_buf()),
        standard: Some("sdtmig".into()),
        version: Some("3-4".into()),
        ..ReferenceRequest::default()
    }
}

#[test]
fn loads_library_ct_catalog_selected_and_tsvcdver_ct_for_evaluation() {
    let catalog = TestDir::new("reference-catalog");
    write_reference_catalog(&catalog, true);
    let files = TestDir::new("reference-files");
    let ts = write_ts_dataset(&files, "Oncology", "2024-09-27");
    let inventory = inventory_for(&ts);

    let mut request = reference_request(catalog.path());
    request.ct_packages = vec!["2025-03-28".into()];
    let loaded = load_references(&request, Some(&inventory)).unwrap();
    assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
    assert!(
        loaded
            .provenance
            .entries
            .iter()
            .any(|entry| entry.kind == "library")
    );
    assert_eq!(
        loaded
            .provenance
            .entries
            .iter()
            .filter(|entry| entry.kind == "ct_package")
            .count(),
        2
    );
    assert!(
        loaded
            .provenance
            .entries
            .iter()
            .any(|entry| entry.kind == "ct_catalog")
    );
    let loaded_ids: Vec<_> = loaded
        .reference_data
        .ct_packages()
        .iter()
        .map(|package| package.package_id())
        .collect();
    assert_eq!(loaded_ids, ["sdtmct-2025-03-28", "sdtmct-2024-09-27"]);
    let selected_ids: Vec<_> = loaded
        .reference_data
        .selected_ct_packages()
        .unwrap()
        .iter()
        .map(|id| format!("{}ct-{}", id.standard_type(), id.date()))
        .collect();
    assert_eq!(selected_ids, ["sdtmct-2025-03-28"]);
    assert_eq!(loaded.reference_data.ct_catalog().unwrap().len(), 2);

    let report = evaluate_inventory(&inventory, &dates_rule(), &loaded.reference_data);
    assert_eq!(report.reports()[0].status(), ExecutionStatus::Succeeded);
    assert_eq!(report.reports()[0].outcome(), Some(CheckOutcome::Pass));
}

#[test]
fn ct_missing_and_corrupt_packages_are_distinguished() {
    let catalog = TestDir::new("ct-errors");
    write_reference_catalog(&catalog, true);
    let files = TestDir::new("ct-error-files");
    let ts = write_ts_dataset(&files, "Oncology", "2024-09-27");
    let inventory = inventory_for(&ts);

    let mut request = reference_request(catalog.path());
    request.ct_packages = vec!["sdtmct-2030-01-01".into()];
    let loaded = load_references(&request, Some(&inventory)).unwrap();
    assert!(
        loaded
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "missing_ct_package")
    );

    let mut request = reference_request(catalog.path());
    request.ct_packages = vec!["not-a-ct-package".into()];
    assert!(matches!(
        load_references(&request, Some(&inventory)),
        Err(ReferenceError::InvalidConfig { .. })
    ));

    catalog.write("ct/2024.json", "{not json");
    let request = reference_request(catalog.path());
    let error = load_references(&request, Some(&inventory)).unwrap_err();
    assert!(matches!(error, ReferenceError::Parse { .. }), "{error}");
}

#[test]
fn fda_helper_tables_are_registered_and_evaluated() {
    let catalog = TestDir::new("tables-catalog");
    write_reference_catalog(&catalog, true);
    let files = TestDir::new("tables-files");
    let ts = write_ts_dataset(&files, "Oncology", "2024-09-27");
    let inventory = inventory_for(&ts);
    let loaded = load_references(&reference_request(catalog.path()), Some(&inventory)).unwrap();

    let report = evaluate_inventory(
        &inventory,
        &table_rule("CORE-900005-style", "cg_taugs", "fda_guides", "fda_guides"),
        &loaded.reference_data,
    );
    assert_eq!(report.reports()[0].outcome(), Some(CheckOutcome::Pass));

    let report = evaluate_inventory(
        &inventory,
        &table_rule(
            "CORE-900006-style",
            "fda_submission_standards",
            "property_version",
            "fda_versions",
        ),
        &loaded.reference_data,
    );
    assert_eq!(report.reports()[0].outcome(), Some(CheckOutcome::Fail));
}

#[test]
fn tig_scope_context_is_wired_and_substandard_is_rejected_for_non_tig() {
    let catalog = TestDir::new("tig-catalog");
    write_reference_catalog(&catalog, true);
    let mut request = reference_request(catalog.path());
    request.standard = Some("tig".into());
    request.version = Some("1.0".into());
    request.substandard = Some("sdtm".into());
    let loaded = load_references(&request, None).unwrap();
    assert!(
        loaded
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "missing_library")
    );

    let mut request = reference_request(catalog.path());
    request.substandard = Some("sdtm".into());
    let error = load_references(&request, None).unwrap_err();
    assert!(matches!(error, ReferenceError::InvalidConfig { .. }));
    assert!(error.to_string().contains("TIG"));

    // The assembled context really drives `Scope.Use Case`: IE is in
    // the SDTM INDH list and evaluates, while ES is skipped before data access.
    let files = TestDir::new("tig-files");
    files.write(
        "submission/ie.json",
        dataset_json(
            "IE",
            &[("DOMAIN", "string"), ("FLAG", "integer")],
            vec![vec![json!("IE"), json!(1)]],
        ),
    );
    files.write(
        "submission/es.json",
        dataset_json(
            "ES",
            &[("DOMAIN", "string"), ("FLAG", "integer")],
            vec![vec![json!("ES"), json!(0)]],
        ),
    );
    let inventory = SubmissionInventory::load(&SubmissionInput::DataDir {
        dir: files.path().join("submission"),
        filetypes: vec![],
    })
    .unwrap();
    let mut request = reference_request(catalog.path());
    request.standard = Some("tig".into());
    request.version = Some("1.0".into());
    request.substandard = Some("sdtm".into());
    let loaded = load_references(&request, Some(&inventory)).unwrap();
    let yaml = "Core:\n  Id: USECASE01\n  Version: \"1\"\n  Status: Draft\n\
        Description: use-case probe\n\
        Executability: Fully Executable\n\
        Authorities:\n  - Organization: CDISC\n\
        Rule Type: Record Data\n\
        Sensitivity: Record\n\
        Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n  Use Case: INDH\n\
        Outcome:\n  Message: flag set\n\
        Check:\n  all:\n    - name: FLAG\n      operator: equal_to\n      value: 1\n";
    let report = evaluate_inventory(&inventory, yaml, &loaded.reference_data);
    let ie = report
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "IE")
        .unwrap();
    let es = report
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "ES")
        .unwrap();
    assert_eq!(ie.outcome(), Some(CheckOutcome::Fail));
    assert_eq!(es.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(
        es.diagnostic().unwrap().path.as_deref(),
        Some("Scope.Use Case")
    );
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

fn class_probe_rule(domain: &str) -> String {
    format!(
        "Core:\n  Id: CLASS-PROBE\n  Version: \"1\"\n  Status: Draft\n\
         Description: a test rule\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Check:\n  all:\n    - name: {domain}\n      operator: exists\n\
         Outcome:\n  Message: missing\n  Output Variables: [{domain}]\n\
         Rule Type: Domain Presence Check\n\
         Scope:\n  Classes:\n    Include: [FINDINGS]\n  Domains:\n    Include: [{domain}]\n\
         Sensitivity: Dataset\n"
    )
}

fn write_dm_md_inventory(dir: &TestDir) -> PathBuf {
    dir.write(
        "submission/dm.json",
        dataset_json(
            "DM",
            &[("STUDYID", "string"), ("DOMAIN", "string")],
            vec![vec![json!("S1"), json!("DM")]],
        ),
    );
    dir.write(
        "submission/md.json",
        dataset_json(
            "MD",
            &[
                ("STUDYID", "string"),
                ("DOMAIN", "string"),
                ("MDTEST", "string"),
            ],
            vec![vec![json!("S1"), json!("MD"), json!("X")]],
        ),
    );
    dir.path().join("submission")
}

#[test]
fn define_multi_ig_loads_additional_library_and_missing_ig_diagnostic() {
    let catalog = TestDir::new("multi-ig-catalog");
    write_reference_catalog(&catalog, true);
    let files = TestDir::new("multi-ig-files");
    let define = files.write("define/define.xml", MULTI_IG_DEFINE_XML);
    let submission_dir = write_dm_md_inventory(&files);
    let inventory = SubmissionInventory::load(&SubmissionInput::DataDir {
        dir: submission_dir,
        filetypes: vec![],
    })
    .unwrap();
    let mut request = reference_request(catalog.path());
    request.define_xml = Some(define.clone());
    let loaded = load_references(&request, Some(&inventory)).unwrap();
    assert!(loaded.diagnostics.is_empty(), "{:?}", loaded.diagnostics);
    assert!(
        loaded
            .provenance
            .entries
            .iter()
            .any(|entry| entry.kind == "additional_library" && entry.key == "sdtmig-md/1.0")
    );
    assert!(
        loaded
            .reference_data
            .library_for_standard("sdtmig-md", "1.0")
            .is_some()
    );

    let report = evaluate_inventory(&inventory, &class_probe_rule("MD"), &loaded.reference_data);
    let md_report = report
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "MD")
        .unwrap();
    assert_eq!(md_report.status(), ExecutionStatus::Succeeded);
    assert_ne!(md_report.outcome(), Some(CheckOutcome::Skip));

    let missing_catalog = TestDir::new("missing-ig-catalog");
    write_reference_catalog(&missing_catalog, false);
    let mut request = reference_request(missing_catalog.path());
    request.define_xml = Some(define);
    let loaded = load_references(&request, Some(&inventory)).unwrap();
    assert!(
        loaded.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == "missing_referenced_ig"
                && diagnostic.message.contains("sdtmig-md/1.0")
        }),
        "{:?}",
        loaded.diagnostics
    );
}

#[test]
fn independent_dictionary_define_stf_extra_table_and_submission_paths_load_together() {
    let catalog = TestDir::new("independent-catalog");
    write_reference_catalog(&catalog, true);
    let files = TestDir::new("independent-files");
    let unii_dir = files.path().join("dictionaries/unii");
    std::fs::create_dir_all(&unii_dir).unwrap();
    std::fs::write(
        unii_dir.join("UNII_Records_10Apr2026.txt"),
        "UNII\tDisplay Name\tRN\n0001H6R5H1\tCEROUS SALICYLATE\t526-17-0\n",
    )
    .unwrap();
    let define = files.write("define/define.xml", MULTI_IG_DEFINE_XML);
    let stf = files.write(
        "stf/stf.xml",
        "<study xmlns=\"http://www.ich.org/ectd\"><study-identifier><study-id>S1</study-id></study-identifier><study-document><content-block><doc-content><file-tag name=\"data-tabulation-dataset-sdtm\"/></doc-content></content-block></study-document></study>",
    );
    let extra = files.write(
        "extra/extra_table.json",
        json!([{"key":"0001H6R5H1","value":1,"flag":true}]).to_string(),
    );
    let dm = files.write(
        "submission/dm.json",
        dataset_json(
            "DM",
            &[
                ("STUDYID", "string"),
                ("DOMAIN", "string"),
                ("USUBJID", "string"),
            ],
            vec![vec![json!("S1"), json!("DM"), json!("0001H6R5H1")]],
        ),
    );
    let inventory = inventory_for(&dm);

    let mut request = reference_request(catalog.path());
    request.define_xml = Some(define);
    request.stf_xml = Some(stf);
    request.extra_tables = vec![("study_extra".into(), extra)];
    request.dictionaries = ExternalDictionaryPaths {
        unii: Some(unii_dir),
        ..ExternalDictionaryPaths::default()
    };
    let loaded = load_references(&request, Some(&inventory)).unwrap();
    assert!(
        loaded
            .provenance
            .entries
            .iter()
            .any(|entry| entry.kind == "define_xml")
    );
    assert!(
        loaded
            .provenance
            .entries
            .iter()
            .any(|entry| entry.kind == "stf_xml")
    );
    assert!(
        loaded
            .provenance
            .entries
            .iter()
            .any(|entry| entry.kind == "external_dictionary")
    );
    assert!(
        loaded
            .provenance
            .entries
            .iter()
            .any(|entry| entry.kind == "reference_table" && entry.key == "study_extra")
    );

    let yaml = "Core:\n  Id: EXT01\n  Version: \"1\"\n  Status: Draft\n\
        Description: dictionary probe\n\
        Executability: Fully Executable\n\
        Authorities:\n  - Organization: CDISC\n\
        Rule Type: Record Data\n\
        Sensitivity: Record\n\
        Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
        Outcome:\n  Message: dictionary miss\n\
        Check:\n  all:\n    - name: USUBJID\n      operator: is_not_valid_unii_code_reference\n";
    let report = evaluate_inventory(&inventory, yaml, &loaded.reference_data);
    assert_eq!(report.reports()[0].status(), ExecutionStatus::Succeeded);
    assert_eq!(report.reports()[0].outcome(), Some(CheckOutcome::Pass));

    let extra_rule = "Core:\n  Id: EXTRA01\n  Version: \"1\"\n  Status: Draft\n\
        Description: extra table probe\n\
        Executability: Fully Executable\n\
        Authorities:\n  - Organization: CDISC\n\
        Rule Type: Record Data\n\
        Sensitivity: Record\n\
        Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
        Outcome:\n  Message: extra table miss\n\
        Operations:\n  - id: $keys\n    operator: distinct\n    domain: study_extra\n    name: key\n\
        Check:\n  all:\n    - name: USUBJID\n      operator: is_not_contained_by\n      value: $keys\n";
    let report = evaluate_inventory(&inventory, extra_rule, &loaded.reference_data);
    assert_eq!(report.reports()[0].status(), ExecutionStatus::Succeeded);
    assert_eq!(report.reports()[0].outcome(), Some(CheckOutcome::Pass));

    // The dataset reader itself remains independent of the catalog directory.
    let read = read_dataset_json_bytes(&std::fs::read(&dm).unwrap(), None).unwrap();
    assert_eq!(read.metadata.dataset_name, "DM");
}

#[test]
fn duplicate_normalized_additional_library_key_is_rejected() {
    let library = core_rs::LibraryMetadata::from_json(
        "sdtmig-md",
        "1.0",
        MD_IG_JSON,
        None,
        &core_rs::Budget::default(),
    )
    .unwrap();
    let error = core_rs::ReferenceData::new()
        .with_additional_library(library)
        .unwrap()
        .with_additional_library(
            core_rs::LibraryMetadata::from_json(
                "sdtmig-md",
                "1.0",
                MD_IG_JSON,
                None,
                &core_rs::Budget::default(),
            )
            .unwrap(),
        )
        .unwrap_err();
    assert!(error.to_string().contains("supplied twice"));
}

#[test]
fn ct_request_without_catalog_is_an_explicit_diagnostic() {
    let mut request = ReferenceRequest::default();
    request.ct_packages = vec!["sdtmct-2025-03-28".into()];
    let loaded = load_references(&request, None).unwrap();
    assert!(
        loaded
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "missing_catalog")
    );
}
