//! Targeted integration tests for the upstream-aligned report revision:
//! `(dataset, core_id)` summary aggregation, row-key columns, authority rule
//! identifiers, and the streamlined XLSX sheets.

use core_rs_cli::{ValidateOptions, execute_validate};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_TEMP: AtomicUsize = AtomicUsize::new(0);

struct TestDir(PathBuf);
impl TestDir {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "core-rs-cli-revision-{}-{tag}-{}",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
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

fn dataset_json(name: &str, columns: &[(&str, &str)], rows: Vec<Vec<Value>>) -> Vec<u8> {
    let columns: Vec<Value> = columns
        .iter()
        .map(|(name, data_type)| {
            json!({
                "itemOID": format!("IT.{name}"),
                "name": name,
                "dataType": data_type,
            })
        })
        .collect();
    serde_json::to_vec(&json!({
        "datasetJSONVersion": "1.1.0",
        "itemGroupOID": format!("IG.{name}"),
        "records": rows.len(),
        "name": name,
        "columns": columns,
        "rows": rows,
    }))
    .unwrap()
}

fn lb_keyed_rows() -> (Vec<(&'static str, &'static str)>, Vec<Vec<Value>>) {
    let columns = vec![
        ("STUDYID", "string"),
        ("DOMAIN", "string"),
        ("USUBJID", "string"),
        ("LBSEQ", "integer"),
        ("TESTVAL", "decimal"),
    ];
    let rows = vec![
        vec![
            json!("S1"),
            json!("LB"),
            json!("01-701-1015"),
            json!(1),
            json!("1.20"),
        ],
        vec![
            json!("S1"),
            json!("LB"),
            json!("01-701-1023"),
            json!(2),
            json!("1.30"),
        ],
        vec![
            json!("S1"),
            json!("LB"),
            json!("01-701-1045"),
            json!(3),
            json!("0.30"),
        ],
    ];
    (columns, rows)
}

fn authority_rule(id: &str) -> String {
    format!(
        "Core:\n  Id: {id}\n  Version: \"1\"\n  Status: Draft\n\
         Description: authority fixture\n\
         Executability: Fully Executable\n\
         Authorities:\n\
         \x20 - Organization: CDISC\n\
         \x20   Standards:\n\
         \x20     - Name: SDTMIG\n\
         \x20       Version: \"3.4\"\n\
         \x20       References:\n\
         \x20         - Rule Identifier:\n\
         \x20             Id: CG0435\n\
         \x20             Version: \"1\"\n\
         \x20           Version: \"2.0\"\n\
         \x20     - Name: SDTMIG\n\
         \x20       Version: \"3.3\"\n\
         \x20       References:\n\
         \x20         - Rule Identifier:\n\
         \x20             Id: CG9999\n\
         \x20             Version: \"1\"\n\
         \x20           Version: \"2.0\"\n\
         \x20 - Organization: FDA\n\
         \x20   Standards:\n\
         \x20     - Name: SDTMIG\n\
         \x20       Version: \"3.4\"\n\
         \x20       References:\n\
         \x20         - Rule Identifier:\n\
         \x20             Id: FB0606\n\
         \x20             Version: \"1\"\n\
         \x20           Version: \"1.0\"\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [LB]\n\
         Outcome:\n  Message: value too large\n  Output Variables: [TESTVAL]\n\
         Check:\n  all:\n    - name: TESTVAL\n      operator: greater_than\n      value: 1.1\n"
    )
}

fn run_validation(_dir: &TestDir, dataset: PathBuf, rule: PathBuf) -> Value {
    execute_validate(&ValidateOptions {
        dataset_paths: vec![dataset],
        local_rules: vec![rule],
        standard: Some("sdtmig".into()),
        version: Some("3.4".into()),
        ..ValidateOptions::default()
    })
    .unwrap_or_else(|error| panic!("validate failed: {error}"))
    .payload
}

#[test]
fn issue_summary_aggregates_multiple_findings_into_exactly_one_record() {
    let dir = TestDir::new("summary-aggregation");
    let (columns, rows) = lb_keyed_rows();
    let dataset = dir.write("data/lb.json", dataset_json("LB", &columns, rows));
    let rule = dir.write("rules/rule.yml", authority_rule("CORE-REV-1"));
    let payload = run_validation(&dir, dataset, rule);

    // Two rows fail (1.20 and 1.30 > 1.1), producing two record findings.
    let details: Vec<&Value> = payload["Issue_Details"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|detail| detail["core_id"] == "CORE-REV-1")
        .collect();
    assert_eq!(details.len(), 2, "{details:?}");

    // Exactly ONE summary record per (dataset, core_id) with summed issues.
    let summary = payload["Issue_Summary"].as_array().unwrap();
    let matching: Vec<&Value> = summary
        .iter()
        .filter(|entry| entry["core_id"] == "CORE-REV-1")
        .collect();
    assert_eq!(matching.len(), 1, "summary split per value: {summary:?}");
    assert_eq!(matching[0]["dataset"], "LB");
    assert_eq!(matching[0]["issues"], 2);
    assert_eq!(
        matching[0].as_object().unwrap().keys().collect::<Vec<_>>(),
        ["core_id", "dataset", "issues", "message"]
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
    );
    let total: u64 = summary
        .iter()
        .map(|entry| entry["issues"].as_u64().unwrap())
        .sum();
    assert_eq!(total, 2);
}

#[test]
fn issue_details_populate_usubjid_sequence_and_executability() {
    let dir = TestDir::new("row-keys");
    let (columns, rows) = lb_keyed_rows();
    let dataset = dir.write("data/lb.json", dataset_json("LB", &columns, rows));
    let rule = dir.write("rules/rule.yml", authority_rule("CORE-REV-2"));
    let payload = run_validation(&dir, dataset, rule);

    let details: Vec<&Value> = payload["Issue_Details"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|detail| detail["core_id"] == "CORE-REV-2")
        .collect();
    assert_eq!(details.len(), 2);
    let mut by_row: Vec<(u64, &str, u64)> = details
        .iter()
        .map(|detail| {
            (
                detail["row"].as_u64().unwrap(),
                detail["USUBJID"].as_str().unwrap(),
                detail["SEQ"].as_u64().unwrap(),
            )
        })
        .collect();
    by_row.sort();
    assert_eq!(by_row, [(1, "01-701-1015", 1), (2, "01-701-1023", 2)]);
    for detail in &details {
        assert_eq!(detail["executability"], "Fully Executable");
    }
}

#[test]
fn issue_details_fall_back_to_aseq_for_adam_style_datasets() {
    let dir = TestDir::new("aseq-fallback");
    let columns = vec![
        ("STUDYID", "string"),
        ("USUBJID", "string"),
        ("ASEQ", "integer"),
        ("TESTVAL", "decimal"),
    ];
    let rows = vec![vec![
        json!("S1"),
        json!("01-701-1015"),
        json!(9),
        json!("1.20"),
    ]];
    // No DOMAIN column and no `{DOMAIN}SEQ`; the ASEQ fallback must engage.
    let dataset = dir.write("data/adsl.json", dataset_json("ADSL", &columns, rows));
    let rule_yaml = authority_rule("CORE-REV-3").replace("Include: [LB]", "Include: [ALL]");
    let rule = dir.write("rules/rule.yml", rule_yaml);
    let payload = run_validation(&dir, dataset, rule);

    let detail = payload["Issue_Details"]
        .as_array()
        .unwrap()
        .iter()
        .find(|detail| detail["core_id"] == "CORE-REV-3")
        .expect("ADSL detail row");
    assert_eq!(detail["USUBJID"], "01-701-1015");
    assert_eq!(detail["SEQ"], 9, "{detail}");
}

#[test]
fn rules_report_exposes_authority_ids_filtered_by_active_standard() {
    let dir = TestDir::new("authority-ids");
    let (columns, rows) = lb_keyed_rows();
    let dataset = dir.write("data/lb.json", dataset_json("LB", &columns, rows));
    let rule = dir.write("rules/rule.yml", authority_rule("CORE-REV-4"));
    let payload = run_validation(&dir, dataset, rule);

    let entry = &payload["Rules_Report"][0];
    assert_eq!(entry["cdisc_rule_id"], "CG0435", "{entry}");
    assert_eq!(entry["fda_rule_id"], "FB0606", "{entry}");
    assert_eq!(entry["version"], "1");
    for removed in [
        "execution_status",
        "submission_status",
        "outcome",
        "has_issues",
        "issue_count",
        "sensitivity",
        "local",
        "rule_path",
        "source",
        "reports",
        "rule_version",
    ] {
        assert!(
            entry.get(removed).is_none(),
            "{removed} must be removed: {entry}"
        );
    }
}

#[test]
fn incomplete_rule_surfaces_dataset_diagnostics() {
    let dir = TestDir::new("incomplete-diagnostic");
    let (columns, rows) = lb_keyed_rows();
    let dataset = dir.write("data/lb.json", dataset_json("LB", &columns, rows));
    let dm = dir.write(
        "data/dm.json",
        dataset_json(
            "DM",
            &[("STUDYID", "string"), ("DOMAIN", "string")],
            vec![vec![json!("S1"), json!("DM")]],
        ),
    );
    // Requires Define-XML variable metadata, but none is supplied: the rule
    // is incomplete with a missing_define diagnostic at the dataset level.
    let yaml = "Core:\n  Id: CORE-REV-5\n  Version: \"1\"\n  Status: Draft\n\
         Description: define-dependent fixture\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Variable Metadata Check against Define XML\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
         Outcome:\n  Message: unresolved define variable\n  Output Variables: [define_variable_name]\n\
         Check:\n  all:\n    - name: define_variable_name\n      operator: empty\n"
        .to_string();
    let rule = dir.write("rules/rule.yml", yaml);
    let payload = execute_validate(&ValidateOptions {
        dataset_paths: vec![dataset, dm],
        local_rules: vec![rule],
        standard: Some("sdtmig".into()),
        version: Some("3.4".into()),
        ..ValidateOptions::default()
    })
    .unwrap_or_else(|error| panic!("validate failed: {error}"))
    .payload;

    let entry = &payload["Rules_Report"][0];
    assert_eq!(entry["status"], "INCOMPLETE", "{entry}");
    // Dataset-level diagnostics are never duplicated into the top-level field.
    assert!(
        entry["diagnostic"].is_null(),
        "dataset-level diagnostic leaked into top-level diagnostic: {entry}"
    );
    let dataset_diagnostics = entry["dataset_diagnostics"].as_array().unwrap();
    assert_eq!(
        dataset_diagnostics.len(),
        2,
        "expected one diagnostic per incomplete dataset: {entry}"
    );
    assert_eq!(dataset_diagnostics[0]["status"], "incomplete");
    assert!(!dataset_diagnostics[0]["diagnostic"].is_null(), "{entry}");
}

#[test]
fn malformed_local_rule_yaml_is_skipped_and_recorded_in_warnings() {
    let dir = TestDir::new("malformed-local-rule");
    let (columns, rows) = lb_keyed_rows();
    let dataset = dir.write("data/lb.json", dataset_json("LB", &columns, rows));
    let good = dir.write("rules/good.yml", authority_rule("CORE-REV-9"));
    // Duplicate mapping key — the CORE-000133 failure shape.
    dir.write(
        "rules/broken.yml",
        "Core:\n  Id: CORE-REV-BROKEN\n  Item: one\n  Item: two\n",
    );
    let payload = execute_validate(&ValidateOptions {
        dataset_paths: vec![dataset],
        local_rules: vec![good.parent().unwrap().to_path_buf()],
        standard: Some("sdtmig".into()),
        version: Some("3.4".into()),
        ..ValidateOptions::default()
    })
    .unwrap_or_else(|error| panic!("validate must continue past the broken rule: {error}"))
    .payload;

    let rules = payload["Rules_Report"].as_array().unwrap();
    assert_eq!(rules.len(), 1, "only the valid rule runs: {rules:?}");
    assert_eq!(rules[0]["core_id"], "CORE-REV-9");

    let warnings = payload["Conformance_Details"]["warnings"]
        .as_array()
        .unwrap();
    let rule_warnings: Vec<&Value> = warnings
        .iter()
        .filter(|warning| warning["kind"] == "rule")
        .collect();
    assert_eq!(rule_warnings.len(), 1, "{warnings:?}");
    assert_eq!(rule_warnings[0]["code"], "invalid_rule_yaml");
    assert!(
        rule_warnings[0]["path"]
            .as_str()
            .unwrap()
            .ends_with("broken.yml"),
        "{:?}",
        rule_warnings[0]
    );
}
