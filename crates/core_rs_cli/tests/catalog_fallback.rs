//! Catalog auto-discovery without `index.json`, CT catalog forms, and
//! non-fatal Define-XML 1.0 exclusion.

use core_rs_cli::{
    CatalogError, CatalogIndex, ReferenceRequest, RuleSelectionRequest, load_references,
    normalize_version, select_rules,
};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_TEMP: AtomicUsize = AtomicUsize::new(0);

struct TestDir(PathBuf);
impl TestDir {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "core-rs-cli-fallback-{}-{tag}-{}",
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

fn model_json() -> String {
    json!({
        "version": "2.0",
        "_links": {"self": {"href": "/mdr/sdtm/2-0"}},
        "classes": [], "datasets": [], "variables": [], "codelists": []
    })
    .to_string()
}

fn ig_json() -> String {
    json!({
        "version": "3.4",
        "_links": {
            "self": {"href": "/mdr/sdtmig/3-4"},
            "model": {"href": "/mdr/sdtm/2-0"}
        },
        "classes": [], "domains": [], "datasets": [], "variables": [], "codelists": []
    })
    .to_string()
}

fn tig_json() -> String {
    json!({
        "version": "1.0",
        "_links": {
            "self": {"href": "/api/mdr/integrated/tig/1-0/sdtm"},
            "model": {"href": "/mdr/sdtm/2-0"}
        },
        "classes": [], "domains": [], "datasets": [], "variables": [], "codelists": []
    })
    .to_string()
}

fn rule_yaml(id: &str) -> String {
    format!(
        "Authorities:\n  - Organization: CDISC\n    Standards:\n      - Name: SDTMIG\n        Version: '3.4'\nCore:\n  Id: {id}\n  Status: Published\n  Version: '1'\nDescription: fixture\n"
    )
}

fn write_full_layout(dir: &TestDir) {
    dir.write("library/sdtm-2-0.json", model_json());
    dir.write("library/sdtmig-3-4.json", ig_json());
    dir.write("library/tig-1-0-sdtm.json", tig_json());
    dir.write(
        "ct/sdtmct-2025-03-28.json",
        json!({"version":"2025-03-28","codelists":[]}).to_string(),
    );
    dir.write(
        "ct/ct-catalog.json",
        json!(["sdtmct-2025-03-28"]).to_string(),
    );
    dir.write("rules/nested/core-1.yml", rule_yaml("CORE-900101"));
    dir.write("rules/core-2.yml", rule_yaml("CORE-900102"));
}

#[test]
fn directory_without_index_is_synthesized_from_standard_subdirectories() {
    let dir = TestDir::new("synthesized");
    write_full_layout(&dir);
    let index = CatalogIndex::load(dir.path()).expect("synthesized catalog loads");

    let ig = index
        .standard_entry("SDTMIG", "3.4", None)
        .expect("sdtmig resolves");
    assert_eq!(ig.ig_path, "library/sdtmig-3-4.json");
    assert_eq!(ig.model_path.as_deref(), Some("library/sdtm-2-0.json"));

    let tig = index
        .standard_entry("tig", "1.0", Some("SDTM"))
        .expect("tig substandard resolves");
    assert_eq!(tig.substandard.as_deref(), Some("sdtm"));
    assert_eq!(tig.model_path.as_deref(), Some("library/sdtm-2-0.json"));

    assert!(
        index.ct_packages.contains_key("sdtmct-2025-03-28"),
        "ct package discovered: {:?}",
        index.ct_packages.keys().collect::<Vec<_>>()
    );
    assert!(
        !index
            .ct_packages
            .values()
            .any(|entry| entry.path.contains("ct-catalog")),
        "ct catalog is not a package"
    );
    let ct_catalog = index.ct_catalog.as_ref().expect("ct catalog registered");
    assert_eq!(ct_catalog.path, "ct/ct-catalog.json");

    assert_eq!(index.rules.len(), 2);
    assert!(index.rules.contains_key("CORE-900101"));
    assert!(index.rules.contains_key("CORE-900102"));
    assert_eq!(index.schema_version, 1);
}

#[test]
fn filename_stem_fallback_applies_when_links_are_absent() {
    let dir = TestDir::new("stem-fallback");
    dir.write(
        "library/sdtm-2-0.json",
        json!({"version":"2.0"}).to_string(),
    );
    dir.write(
        "library/sdtmig-3-4.json",
        json!({"version":"3.4"}).to_string(),
    );
    dir.write(
        "library/sendig-3-1-1.json",
        json!({"version":"3.1.1"}).to_string(),
    );
    dir.write(
        "library/tig-1-0-sdtm.json",
        json!({"version":"1.0"}).to_string(),
    );
    let index = CatalogIndex::load(dir.path()).expect("stem fallback loads");

    let ig = index.standard_entry("sdtmig", "3.4", None).expect("ig");
    // No _links.model anywhere: the sdtmig -> sdtm family fallback applies.
    assert_eq!(ig.model_path.as_deref(), Some("library/sdtm-2-0.json"));
    assert!(index.standard_entry("sendig", "3.1.1", None).is_some());
    assert_eq!(normalize_version("3-1-1"), "3.1.1");
    let tig = index
        .standard_entry("tig", "1.0", Some("sdtm"))
        .expect("tig stem");
    assert_eq!(tig.version, "1-0");
}

#[test]
fn duplicate_library_entries_are_rejected() {
    let dir = TestDir::new("duplicate-ig");
    dir.write("library/sdtmig-3-4.json", ig_json());
    dir.write(
        "library/copy.json",
        json!({
            "version": "3.4",
            "_links": {"self": {"href": "/mdr/sdtmig/3-4"}},
        })
        .to_string(),
    );
    let error = CatalogIndex::load(dir.path()).expect_err("duplicate rejected");
    assert!(
        matches!(error, CatalogError::InvalidCatalog { .. }),
        "{error}"
    );
    assert!(
        error.to_string().contains("duplicate library entry"),
        "{error}"
    );
}

#[test]
fn duplicate_rule_ids_are_rejected() {
    let dir = TestDir::new("duplicate-rule");
    dir.write("rules/a.yml", rule_yaml("CORE-900103"));
    dir.write("rules/b.yml", rule_yaml("CORE-900103"));
    let error = CatalogIndex::load(dir.path()).expect_err("duplicate rule id rejected");
    assert!(
        matches!(error, CatalogError::InvalidCatalog { .. }),
        "{error}"
    );
    assert!(
        error.to_string().contains("duplicate rule Core.Id"),
        "{error}"
    );
}

#[test]
fn missing_and_empty_directories_still_report_missing_index() {
    let dir = TestDir::new("empty-dir");
    let error = CatalogIndex::load(dir.path()).expect_err("empty dir has nothing to synthesize");
    assert!(
        matches!(error, CatalogError::MissingIndex { .. }),
        "{error}"
    );

    let missing = dir.path().join("does-not-exist");
    let error = CatalogIndex::load(&missing).expect_err("missing dir");
    assert!(
        matches!(error, CatalogError::MissingIndex { .. }),
        "{error}"
    );
}

#[test]
fn existing_index_json_still_wins_over_subdirectories() {
    let dir = TestDir::new("index-wins");
    write_full_layout(&dir);
    dir.write(
        "index.json",
        serde_json::to_string_pretty(&json!({"schema_version": 1})).unwrap(),
    );
    let index = CatalogIndex::load(dir.path()).expect("index.json loads");
    assert!(index.standards.is_empty());
    assert!(index.rules.is_empty());
}

#[test]
fn synthesized_catalog_with_rules_supports_selection() {
    let dir = TestDir::new("synthesized-selection");
    write_full_layout(&dir);
    let selected = select_rules(&RuleSelectionRequest {
        catalog_dir: Some(dir.path().to_path_buf()),
        standard: Some("SDTMIG".into()),
        version: Some("3.4".into()),
        ..RuleSelectionRequest::default()
    })
    .expect("selection succeeds");
    let mut ids: Vec<_> = selected.iter().map(|rule| rule.id.as_str()).collect();
    ids.sort();
    assert_eq!(ids, ["CORE-900101", "CORE-900102"]);
}

#[test]
fn catalog_without_rules_plus_local_rules_selects_only_local() {
    let dir = TestDir::new("local-only");
    dir.write("library/sdtm-2-0.json", model_json());
    dir.write("library/sdtmig-3-4.json", ig_json());
    let local = dir.write("elsewhere/custom.yml", rule_yaml("CORE-900104"));
    let selected = select_rules(&RuleSelectionRequest {
        catalog_dir: Some(dir.path().to_path_buf()),
        standard: Some("SDTMIG".into()),
        version: Some("3.4".into()),
        local_rules: vec![local],
        ..RuleSelectionRequest::default()
    })
    .expect("0 catalog rules + 1 local rule succeeds");
    assert_eq!(selected.len(), 1);
    assert!(selected[0].local);
    assert_eq!(selected[0].id, "CORE-900104");
}

#[test]
fn ct_catalog_object_form_is_accepted() {
    let dir = TestDir::new("ct-object");
    dir.write("library/sdtm-2-0.json", model_json());
    dir.write("library/sdtmig-3-4.json", ig_json());
    dir.write("ct/sdtmct-2025-03-28.json", json!({"version":"2025-03-28","codelists":[{"conceptId":"C1","submissionValue":"TEST","terms":[]}]}).to_string());
    dir.write(
        "ct-catalog.json",
        json!({"package_ids": ["sdtmct-2025-03-28"]}).to_string(),
    );
    let references = load_references(
        &ReferenceRequest {
            catalog_dir: Some(dir.path().to_path_buf()),
            standard: Some("sdtmig".into()),
            version: Some("3.4".into()),
            ct_packages: vec!["sdtmct-2025-03-28".into()],
            ..ReferenceRequest::default()
        },
        None,
    )
    .expect("object-form ct catalog loads");
    assert!(
        references
            .provenance
            .entries
            .iter()
            .any(|entry| entry.kind == "ct_catalog"),
        "ct catalog provenance recorded"
    );
}

fn define_xml(xml: &str) -> String {
    xml.to_string()
}

const DEFINE_1_0: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.2" xmlns:def="http://www.cdisc.org/ns/def/v1.0" ODMVersion="1.2">
  <Study OID="S1">
    <MetaDataVersion OID="MDV1" def:DefineVersion="1.0.0" Name="test"/>
  </Study>
</ODM>"#;

#[test]
fn define_xml_1_is_a_nonfatal_exclusion_diagnostic() {
    let dir = TestDir::new("define-1-0");
    let path = dir.write("define.xml", define_xml(DEFINE_1_0));
    let references = load_references(
        &ReferenceRequest {
            define_xml: Some(path.clone()),
            ..ReferenceRequest::default()
        },
        None,
    )
    .expect("Define-XML 1.0 does not fail validation setup");
    let diagnostic = references
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "unsupported_define_xml")
        .expect("unsupported_define_xml diagnostic present");
    assert_eq!(diagnostic.path.as_ref(), Some(&path));
    assert!(
        diagnostic.message.contains("Define-XML 1.0"),
        "{}",
        diagnostic.message
    );
}

#[test]
fn malformed_xml_is_still_fatal() {
    let dir = TestDir::new("define-malformed");
    let path = dir.write("define.xml", "<ODM><broken");
    let error = load_references(
        &ReferenceRequest {
            define_xml: Some(path),
            ..ReferenceRequest::default()
        },
        None,
    )
    .expect_err("malformed XML must fail");
    assert!(error.to_string().contains("cannot parse"), "{error}");
}

#[test]
fn unsupported_but_wellformed_xml_other_than_1_0_is_fatal() {
    let dir = TestDir::new("define-other");
    let path = dir.write(
        "define.xml",
        r#"<?xml version="1.0"?><ODM xmlns="http://www.cdisc.org/ns/odm/v1.3"><Study OID="S"/></ODM>"#,
    );
    let error = load_references(
        &ReferenceRequest {
            define_xml: Some(path),
            ..ReferenceRequest::default()
        },
        None,
    )
    .expect_err("ODM 1.3 without valid Define content must fail");
    assert!(error.to_string().contains("cannot parse"), "{error}");
}

#[test]
fn malformed_rule_yaml_is_skipped_with_diagnostic_during_discovery() {
    let dir = TestDir::new("malformed-rule-discovery");
    write_full_layout(&dir);
    // A duplicate-key / broken YAML rule must not fail the catalog.
    dir.write(
        "rules/broken.yml",
        "Core:\n  Id: CORE-999999\n  Item: one\n  Item: two\n",
    );
    let index = CatalogIndex::load(dir.path()).expect("catalog loads despite the broken rule");
    assert_eq!(
        index.rules.len(),
        2,
        "broken rule excluded: {:?}",
        index.rules
    );
    assert!(!index.rules.contains_key("CORE-999999"));

    let request = RuleSelectionRequest {
        catalog_dir: Some(dir.path().to_path_buf()),
        standard: Some("sdtmig".into()),
        version: Some("3.4".into()),
        substandard: None,
        local_rules: Vec::new(),
        include_rules: Vec::new(),
        exclude_rules: Vec::new(),
        format: core_rs_cli::RuleFormat::Cdisc,
    };
    let (rules, diagnostics) =
        core_rs_cli::select_rules_with_diagnostics(&request).expect("valid rules still selected");
    assert_eq!(rules.len(), 2);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0].code, "invalid_rule_yaml");
    assert!(diagnostics[0].path.ends_with("broken.yml"));
}

#[test]
fn single_broken_local_rule_still_fails_selection() {
    let dir = TestDir::new("single-broken-local");
    let broken = dir.write("rules/broken.yml", "Core: [broken");
    let request = RuleSelectionRequest {
        catalog_dir: None,
        standard: None,
        version: None,
        substandard: None,
        local_rules: vec![broken],
        include_rules: Vec::new(),
        exclude_rules: Vec::new(),
        format: core_rs_cli::RuleFormat::Cdisc,
    };
    let error = core_rs_cli::select_rules_with_diagnostics(&request)
        .expect_err("a lone broken rule fails the run");
    assert!(
        matches!(error, CatalogError::InvalidRuleYaml { .. }),
        "{error}"
    );
}
