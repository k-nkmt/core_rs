//! `--skip-invalid-datasets`: strict multi-error default, exclusion mode,
//! split-family safety, and warning surfacing in report outputs.

use core_rs_cli::{ValidateOptions, execute_validate};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_TEMP: AtomicUsize = AtomicUsize::new(0);

struct TestDir(PathBuf);
impl TestDir {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "core-rs-cli-skip-{}-{tag}-{}",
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

fn dataset_json(name: &str, domain: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "datasetJSONVersion": "1.1.0",
        "itemGroupOID": format!("IG.{name}"),
        "records": 1,
        "name": name,
        "columns": [
            {"itemOID": "IT.STUDYID", "name": "STUDYID", "dataType": "string"},
            {"itemOID": "IT.DOMAIN", "name": "DOMAIN", "dataType": "string"},
            {"itemOID": "IT.TESTVAL", "name": "TESTVAL", "dataType": "decimal"}
        ],
        "rows": [["S1", domain, "1.5"]]
    }))
    .unwrap()
}

/// Structurally valid Dataset-JSON whose decimal cell cannot decode.
fn undecodable_json(name: &str, domain: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "datasetJSONVersion": "1.1.0",
        "itemGroupOID": format!("IG.{name}"),
        "records": 1,
        "name": name,
        "columns": [
            {"itemOID": "IT.STUDYID", "name": "STUDYID", "dataType": "string"},
            {"itemOID": "IT.DOMAIN", "name": "DOMAIN", "dataType": "string"},
            {"itemOID": "IT.TESTVAL", "name": "TESTVAL", "dataType": "decimal"}
        ],
        "rows": [["S1", domain, "not-a-number"]]
    }))
    .unwrap()
}

fn custom_rule() -> &'static str {
    "Check:\n  all:\n    - name: TESTVAL\n      operator: greater_than\n      value: 1.0\nOutcome:\n  Message: probe\n  Output Variables: [TESTVAL]\n"
}

fn options(_dir: &TestDir, datasets: &[PathBuf], rule: &Path, skip: bool) -> ValidateOptions {
    ValidateOptions {
        dataset_paths: datasets.to_vec(),
        local_rules: vec![rule.to_path_buf()],
        rule_format: core_rs_cli::RuleFormat::Custom,
        skip_invalid_datasets: skip,
        ..ValidateOptions::default()
    }
}

#[test]
fn invalid_decimal_json_is_caught_at_inventory_time() {
    let dir = TestDir::new("decimal-strict");
    let bad = dir.write("data/cm.json", undecodable_json("CM", "CM"));
    let rule = dir.write("rules/rule.yml", custom_rule());
    let error = execute_validate(&options(&dir, &[bad], &rule, false))
        .err()
        .expect("strict failure");
    let text = error.to_string();
    assert!(text.contains("failed to load"), "{text}");
    assert!(text.contains("cm.json"), "{text}");
}

#[test]
fn strict_mode_reports_every_failed_file_in_one_error() {
    let dir = TestDir::new("multi-error");
    let bad1 = dir.write("data/cm.json", undecodable_json("CM", "CM"));
    let bad2 = dir.write("data/mh.json", undecodable_json("MH", "MH"));
    let good = dir.write("data/dm.json", dataset_json("DM", "DM"));
    let rule = dir.write("rules/rule.yml", custom_rule());
    let error = execute_validate(&options(
        &dir,
        &[bad1.clone(), good, bad2.clone()],
        &rule,
        false,
    ))
    .err()
    .expect("strict failure");
    let text = error.to_string();
    assert!(text.contains("2 dataset files failed to load"), "{text}");
    assert!(text.contains("cm.json"), "{text}");
    assert!(text.contains("mh.json"), "{text}");
    assert!(!text.contains("dm.json failed"), "{text}");
}

#[test]
fn skip_mode_excludes_invalid_and_surfaces_warnings() {
    let dir = TestDir::new("skip-basic");
    let bad = dir.write("data/cm.json", undecodable_json("CM", "CM"));
    let good = dir.write("data/dm.json", dataset_json("DM", "DM"));
    let rule = dir.write("rules/rule.yml", custom_rule());
    let execution = execute_validate(&options(&dir, &[bad.clone(), good], &rule, true))
        .expect("skip mode succeeds");

    assert_eq!(execution.result.datasets.len(), 1);
    assert_eq!(execution.result.datasets[0].dataset_name, "DM");
    assert_eq!(execution.result.dataset_diagnostics.len(), 1);
    let exclusion = &execution.result.dataset_diagnostics[0];
    assert_eq!(exclusion.code, "dataset_load_failed");
    assert_eq!(exclusion.path, bad);

    let warnings = execution.payload["Conformance_Details"]["warnings"]
        .as_array()
        .expect("Conformance_Details carries warnings");
    assert!(
        warnings
            .iter()
            .any(|warning| warning["kind"] == "dataset" && warning["code"] == "dataset_load_failed"),
        "warnings: {warnings:?}"
    );
    let envelope_warnings = execution.envelope["warnings"].as_array().unwrap();
    assert!(
        envelope_warnings
            .iter()
            .any(|warning| warning["kind"] == "dataset"),
        "envelope warnings: {envelope_warnings:?}"
    );
}

#[test]
fn corrupt_xpt_is_excluded_in_skip_mode() {
    let dir = TestDir::new("skip-xpt");
    // Minimal garbage that is not a valid XPT at all.
    let bad = dir.write("data/lb.xpt", b"not an xpt file at all");
    let good = dir.write("data/dm.json", dataset_json("DM", "DM"));
    let rule = dir.write("rules/rule.yml", custom_rule());
    let execution =
        execute_validate(&options(&dir, &[bad, good], &rule, true)).expect("skip mode succeeds");
    assert_eq!(execution.result.datasets.len(), 1);
    assert_eq!(execution.result.dataset_diagnostics.len(), 1);
}

#[test]
fn split_family_members_are_excluded_together() {
    let dir = TestDir::new("skip-split");
    // `lb1` is a valid split member (dataset name LB01, DOMAIN LB);
    // `lb2` fails to load, so the surviving member must be excluded too.
    let good_split = dir.write("data/lb1.json", dataset_json("LB01", "LB"));
    let bad_split = dir.write("data/lb2.json", undecodable_json("LB02", "LB"));
    let dm = dir.write("data/dm.json", dataset_json("DM", "DM"));
    let rule = dir.write("rules/rule.yml", custom_rule());
    let execution = execute_validate(&options(
        &dir,
        &[good_split.clone(), bad_split, dm],
        &rule,
        true,
    ))
    .expect("skip mode succeeds");

    let names: Vec<_> = execution
        .result
        .datasets
        .iter()
        .map(|dataset| dataset.dataset_name.as_str())
        .collect();
    assert_eq!(names, ["DM"], "only DM survives: {names:?}");

    let codes: Vec<_> = execution
        .result
        .dataset_diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code)
        .collect();
    assert!(codes.contains(&"dataset_load_failed"), "codes: {codes:?}");
    assert!(
        codes.contains(&"split_domain_incomplete"),
        "codes: {codes:?}"
    );
    let split_exclusion = execution
        .result
        .dataset_diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "split_domain_incomplete")
        .unwrap();
    assert_eq!(split_exclusion.path, good_split);
}

#[test]
fn all_invalid_still_fails_even_in_skip_mode() {
    let dir = TestDir::new("skip-all-invalid");
    let bad1 = dir.write("data/cm.json", undecodable_json("CM", "CM"));
    let bad2 = dir.write("data/mh.json", undecodable_json("MH", "MH"));
    let rule = dir.write("rules/rule.yml", custom_rule());
    let error = execute_validate(&options(&dir, &[bad1, bad2], &rule, true))
        .err()
        .expect("no valid datasets remain");
    assert!(error.to_string().contains("failed to load"), "{error}");
}

fn run_cli(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_core-rs"))
        .args(args)
        .output()
        .expect("core-rs binary runs")
}

#[test]
fn cli_flag_plumbs_through_and_xlsx_renders_warnings() {
    let dir = TestDir::new("skip-cli");
    let bad = dir.write("data/cm.json", undecodable_json("CM", "CM"));
    let good = dir.write("data/dm.json", dataset_json("DM", "DM"));
    let rule = dir.write("rules/rule.yml", custom_rule());
    let output = run_cli(&[
        "validate",
        "-dp",
        bad.to_str().unwrap(),
        "-dp",
        good.to_str().unwrap(),
        "-lr",
        rule.to_str().unwrap(),
        "--rule-format",
        "custom",
        "--skip-invalid-datasets",
        "-of",
        "JSON,XLSX",
        "-o",
        dir.path().join("report").to_str().unwrap(),
    ]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(
        stdout["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|warning| warning["kind"] == "dataset"),
        "stdout warnings: {}",
        stdout["warnings"]
    );
    let xlsx_path = dir.path().join("report.xlsx");
    assert!(xlsx_path.is_file(), "xlsx report written");
    let bytes = std::fs::read(&xlsx_path).unwrap();
    let entries = zip_entries(&bytes);
    let mut found_warning = false;
    for (name, data) in &entries {
        if !name.ends_with(".xml") {
            continue;
        }
        let text = String::from_utf8_lossy(data);
        if text.contains("dataset_load_failed") || text.contains("Warning 1") {
            found_warning = true;
        }
    }
    assert!(found_warning, "xlsx should render warning rows");
}

// Minimal ZIP reader (central directory driven), mirroring report_xlsx tests.
fn zip_entries(bytes: &[u8]) -> std::collections::HashMap<String, Vec<u8>> {
    use std::io::Read;
    let u16_at = |pos: usize| u16::from_le_bytes([bytes[pos], bytes[pos + 1]]) as usize;
    let u32_at = |pos: usize| {
        u32::from_le_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]]) as usize
    };
    let mut pos = bytes.len() - 22;
    while bytes[pos..pos + 4] != [0x50, 0x4b, 0x05, 0x06] {
        pos -= 1;
    }
    let count = u16_at(pos + 10);
    let mut cursor = u32_at(pos + 16);
    let mut entries = std::collections::HashMap::new();
    for _ in 0..count {
        assert_eq!(&bytes[cursor..cursor + 4], &[0x50, 0x4b, 0x01, 0x02]);
        let method = u16_at(cursor + 10);
        let compressed_size = u32_at(cursor + 20);
        let name_len = u16_at(cursor + 28);
        let extra_len = u16_at(cursor + 30);
        let comment_len = u16_at(cursor + 32);
        let local_offset = u32_at(cursor + 42);
        let name = String::from_utf8(bytes[cursor + 46..cursor + 46 + name_len].to_vec()).unwrap();
        let local_name_len = u16_at(local_offset + 26);
        let local_extra_len = u16_at(local_offset + 28);
        let data_start = local_offset + 30 + local_name_len + local_extra_len;
        let compressed = &bytes[data_start..data_start + compressed_size];
        let data = if method == 8 {
            let mut out = Vec::new();
            flate2::read::DeflateDecoder::new(compressed)
                .read_to_end(&mut out)
                .unwrap();
            out
        } else {
            compressed.to_vec()
        };
        entries.insert(name, data);
        cursor += 46 + name_len + extra_len + comment_len;
    }
    entries
}
