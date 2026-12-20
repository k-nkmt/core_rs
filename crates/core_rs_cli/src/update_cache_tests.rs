use super::*;
use crate::catalog::{CatalogAssetEntry, RuleFormat};

fn temp_dir(tag: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "core-rs-update-cache-unit-{}-{tag}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).unwrap();
    path
}

#[test]
fn failed_second_asset_publish_rolls_back_new_first_asset_and_preserves_live_cache() {
    let cache = temp_dir("atomic-rollback");
    fs::create_dir_all(cache.join("tables")).unwrap();
    fs::write(cache.join("tables/t1.old.json"), br#"[{"version":1}]"#).unwrap();
    fs::write(cache.join("tables/t2.old.json"), br#"[{"version":1}]"#).unwrap();
    let previous = CatalogIndex {
        schema_version: 1,
        standards: Vec::new(),
        rules: BTreeMap::new(),
        ct_packages: BTreeMap::new(),
        ct_catalog: None,
        reference_tables: BTreeMap::from([
            (
                "t1".to_string(),
                CatalogAssetEntry {
                    path: "tables/t1.old.json".to_string(),
                    source: None,
                },
            ),
            (
                "t2".to_string(),
                CatalogAssetEntry {
                    path: "tables/t2.old.json".to_string(),
                    source: None,
                },
            ),
        ]),
    };
    fs::write(
        cache.join("index.json"),
        serde_json::to_vec_pretty(&previous).unwrap(),
    )
    .unwrap();
    let original_index = fs::read(cache.join("index.json")).unwrap();

    let t1 = PendingAsset::text("tables/t1.json", r#"[{"version":2},{"version":"bad"}]"#);
    let t2 = PendingAsset::text("tables/t2.json", r#"[{"version":2}]"#);
    let mut next = previous.clone();
    next.reference_tables.get_mut("t1").unwrap().path = t1.relative_path.clone();
    next.reference_tables.get_mut("t2").unwrap().path = t2.relative_path.clone();
    let error = publish_with_failure_hook(&cache, &next, &[t1, t2], Some(1))
        .expect_err("injected second publish failure");
    assert!(error.to_string().contains("injected"), "{error}");
    assert_eq!(fs::read(cache.join("index.json")).unwrap(), original_index);
    assert_eq!(
        fs::read(cache.join("tables/t1.old.json")).unwrap(),
        br#"[{"version":1}]"#
    );
    assert_eq!(
        fs::read(cache.join("tables/t2.old.json")).unwrap(),
        br#"[{"version":1}]"#
    );
    assert_eq!(recursive_asset_count(&cache.join("tables")), 2);

    let dataset = cache.join("dm.json");
    fs::write(
        &dataset,
        r#"{"datasetJSONVersion":"1.1.0","itemGroupOID":"IG.DM","records":1,"name":"DM","columns":[{"itemOID":"IT.TESTVAL","name":"TESTVAL","dataType":"decimal"}],"rows":[["0"]]}"#,
    )
    .unwrap();
    let rule = cache.join("rule.yml");
    fs::write(
        &rule,
        "Check:
  all:
    - name: TESTVAL
      operator: greater_than
      value: 99
Outcome:
  Message: no issue
  Output Variables: [TESTVAL]
",
    )
    .unwrap();
    crate::validate::execute_validate(&crate::validate::ValidateOptions {
        cache: Some(cache.clone()),
        dataset_paths: vec![dataset],
        local_rules: vec![rule],
        rule_format: RuleFormat::Custom,
        ..crate::validate::ValidateOptions::default()
    })
    .expect("offline validation still uses the preserved v1 reference table cache");
    let _ = fs::remove_dir_all(cache);
}

fn recursive_asset_count(path: &Path) -> usize {
    fs::read_dir(path)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_file())
        .count()
}

mod rule_validation_tests {
    use super::*;

    fn valid_rule() -> String {
        "Core:\n  Id: CORE-999990\n  Status: Published\n  Version: '1'\n\
             Authorities:\n  - Organization: CDISC\n\
             Description: probe rule\n\
             Executability: Fully Executable\n\
             Rule Type: Record Data\n\
             Sensitivity: Record\n\
             Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
             Outcome:\n  Message: probe\n\
             Check:\n  all:\n    - name: TESTVAL\n      operator: non_empty\n"
            .to_string()
    }

    #[test]
    fn malformed_yaml_is_a_hard_failure() {
        let error = validate_rule_yaml("probe", "Core: [broken").expect_err("must fail");
        assert!(
            matches!(error, UpdateCacheError::Validation { .. }),
            "{error}"
        );
    }

    #[test]
    fn engine_definition_error_becomes_a_warning_not_a_failure() {
        let yaml = valid_rule().replace("operator: non_empty", "operator: no_such_operator");
        let (metadata, warning) = validate_rule_yaml("probe", &yaml).expect("no hard failure");
        assert_eq!(metadata.id.as_deref(), Some("CORE-999990"));
        assert!(
            warning.is_some(),
            "expected warning detail, got {warning:?}"
        );
    }

    #[test]
    fn valid_rule_has_no_warning() {
        let (metadata, warning) = validate_rule_yaml("probe", &valid_rule()).expect("valid");
        assert_eq!(metadata.id.as_deref(), Some("CORE-999990"));
        assert!(warning.is_none(), "unexpected warning: {warning:?}");
    }
}
