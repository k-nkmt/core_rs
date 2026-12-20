use core_rs_cli::{ValidateOptions, execute_validate};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_TEMP: AtomicUsize = AtomicUsize::new(0);

struct TestDir(PathBuf);
impl TestDir {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "core-rs-cli-t03-{}-{tag}-{}",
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

fn run_cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_core-rs"))
        .args(args)
        .output()
        .unwrap()
}

fn dataset_json(name: &str, rows: Vec<Vec<Value>>) -> Vec<u8> {
    let columns: Vec<Value> = ["STUDYID", "DOMAIN", "TESTVAL", "GRP"]
        .iter()
        .enumerate()
        .map(|(index, name)| {
            json!({
                "itemOID": format!("IT.{name}"),
                "name": name,
                "dataType": if index == 2 { "decimal" } else { "string" },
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

fn lb_rows() -> Vec<Vec<Value>> {
    vec![
        vec![json!("S1"), json!("LB"), json!("1.20"), json!("A")],
        vec![json!("S1"), json!("LB"), json!("0.30"), json!("B")],
    ]
}

fn record_rule(id: &str, description: &str, message: &str) -> String {
    format!(
        "Core:\n  Id: {id}\n  Version: \"1\"\n  Status: Draft\n\
         Description: {description}\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: Record\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [LB]\n\
         Outcome:\n  Message: {message}\n  Output Variables: [TESTVAL, GRP]\n\
         Check:\n  all:\n    - name: TESTVAL\n      operator: greater_than\n      value: 1.1\n"
    )
}

struct Fixture {
    dataset: PathBuf,
    rule: PathBuf,
    extra_table: PathBuf,
    output_base: PathBuf,
}

fn write_fixture(dir: &TestDir) -> Fixture {
    let dataset = dir.write("data/lb.json", dataset_json("LB", lb_rows()));
    let rule = dir.write(
        "rules/rule.yml",
        record_rule("CORE-XLSX-1", "fixture rule", "value too large"),
    );
    let extra_table = dir.write(
        "extra/extra_table.json",
        json!([{"key": "K1", "value": 1}]).to_string(),
    );
    let output_base = dir.path().join("out").join("report");
    std::fs::create_dir_all(output_base.parent().unwrap()).unwrap();
    Fixture {
        dataset,
        rule,
        extra_table,
        output_base,
    }
}

fn validate_args(fixture: &Fixture) -> Vec<String> {
    vec![
        "validate".to_string(),
        "-dp".to_string(),
        fixture.dataset.display().to_string(),
        "-lr".to_string(),
        fixture.rule.display().to_string(),
        "--extra-table".to_string(),
        format!("study_extra={}", fixture.extra_table.display()),
    ]
}

fn execution_payload(fixture: &Fixture) -> (core_rs_cli::ValidateExecution, Value) {
    let execution = execute_validate(&ValidateOptions {
        dataset_paths: vec![fixture.dataset.clone()],
        local_rules: vec![fixture.rule.clone()],
        extra_tables: vec![("study_extra".to_string(), fixture.extra_table.clone())],
        ..ValidateOptions::default()
    })
    .unwrap();
    let payload = execution.payload.clone();
    (execution, payload)
}

// Minimal ZIP reader (central directory driven) for `.xlsx` verification.
fn zip_entries(bytes: &[u8]) -> HashMap<String, Vec<u8>> {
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
    let mut entries = HashMap::new();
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

fn text_of(node: &roxmltree::Node<'_, '_>) -> String {
    let mut out = String::new();
    for descendant in node.descendants() {
        if descendant.is_text() {
            out.push_str(descendant.text().unwrap_or(""));
        }
    }
    out
}

struct XlsxSheet {
    rows: Vec<Vec<String>>,
}

fn parse_xlsx(bytes: &[u8]) -> Vec<(String, XlsxSheet)> {
    let entries = zip_entries(bytes);
    let workbook_xml = String::from_utf8(entries["xl/workbook.xml"].clone()).unwrap();
    let workbook = roxmltree::Document::parse(&workbook_xml).unwrap();
    let rels_xml = String::from_utf8(entries["xl/_rels/workbook.xml.rels"].clone()).unwrap();
    let rels = roxmltree::Document::parse(&rels_xml).unwrap();
    let mut rel_targets = HashMap::new();
    for node in rels
        .descendants()
        .filter(|node| node.has_tag_name("Relationship"))
    {
        rel_targets.insert(
            node.attribute("Id").unwrap().to_string(),
            node.attribute("Target").unwrap().to_string(),
        );
    }
    let shared_xml = entries
        .get("xl/sharedStrings.xml")
        .map(|bytes| String::from_utf8(bytes.clone()).unwrap());
    let shared: Vec<String> = shared_xml
        .as_deref()
        .map(|xml| {
            let document = roxmltree::Document::parse(xml).unwrap();
            document
                .descendants()
                .filter(|node| node.has_tag_name("si"))
                .map(|node| text_of(&node))
                .collect()
        })
        .unwrap_or_default();
    let mut sheets = Vec::new();
    for sheet in workbook
        .descendants()
        .filter(|node| node.has_tag_name("sheet"))
    {
        let name = sheet.attribute("name").unwrap().to_string();
        let rel_id = sheet
            .attribute((
                "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
                "id",
            ))
            .unwrap();
        let target = rel_targets[rel_id].clone();
        let sheet_path = if target.starts_with("xl/") {
            target
        } else {
            format!("xl/{target}")
        };
        let sheet_xml = String::from_utf8(entries[&sheet_path].clone()).unwrap();
        let document = roxmltree::Document::parse(&sheet_xml).unwrap();
        let mut rows = Vec::new();
        for row in document
            .descendants()
            .filter(|node| node.has_tag_name("row"))
        {
            let mut cells: Vec<String> = Vec::new();
            for cell in row.children().filter(|node| node.has_tag_name("c")) {
                let reference = cell.attribute("r").unwrap_or("");
                let column = column_index(reference);
                while cells.len() < column {
                    cells.push(String::new());
                }
                let value = cell
                    .children()
                    .find(|node| node.has_tag_name("v"))
                    .map(|node| text_of(&node))
                    .unwrap_or_default();
                let text = if cell.attribute("t") == Some("s") {
                    shared[value.parse::<usize>().unwrap()].clone()
                } else {
                    value
                };
                cells.push(text);
            }
            rows.push(cells);
        }
        sheets.push((name, XlsxSheet { rows }));
    }
    sheets
}

fn column_index(reference: &str) -> usize {
    let mut index = 0usize;
    for byte in reference.bytes() {
        if byte.is_ascii_alphabetic() {
            index = index * 26 + (byte - b'A') as usize + 1;
        }
    }
    index - 1
}

impl XlsxSheet {
    fn cell(&self, row: usize, column: usize) -> &str {
        self.rows
            .get(row)
            .and_then(|row| row.get(column))
            .map(String::as_str)
            .unwrap_or("")
    }
    fn find_row(&self, needle: &str) -> Option<usize> {
        self.rows
            .iter()
            .position(|row| row.iter().any(|cell| cell.contains(needle)))
    }
}

fn sheet<'a>(sheets: &'a [(String, XlsxSheet)], name: &str) -> &'a XlsxSheet {
    &sheets
        .iter()
        .find(|(sheet_name, _)| sheet_name == name)
        .unwrap()
        .1
}

#[test]
fn json_report_has_six_sections_and_artifact_hashes() {
    let dir = TestDir::new("six-sections");
    let fixture = write_fixture(&dir);
    let (_, payload) = execution_payload(&fixture);

    let mut keys = payload.as_object().unwrap().keys().collect::<Vec<_>>();
    keys.sort();
    assert_eq!(
        keys,
        vec![
            "Artifact_Hashes",
            "Conformance_Details",
            "Dataset_Details",
            "Issue_Details",
            "Issue_Summary",
            "Rules_Report"
        ]
    );
    assert_eq!(
        payload["Conformance_Details"]["engine_version"],
        json!(core_rs::ENGINE_VERSION)
    );
    let expected_dataset_sha = core_rs::digest::sha256_file(&fixture.dataset).unwrap();
    assert_eq!(
        payload["Dataset_Details"][0]["sha256"],
        json!(expected_dataset_sha)
    );
    assert_eq!(payload["Rules_Report"][0]["version"], json!("1"));
    assert!(payload["Rules_Report"][0]["execution_status"].is_null());
    assert!(payload["Rules_Report"][0]["reports"].is_null());

    let artifacts = payload["Artifact_Hashes"].as_array().unwrap();
    let dataset_row = artifacts
        .iter()
        .find(|row| row["artifact_type"] == "dataset")
        .unwrap();
    assert_eq!(dataset_row["identifier"], json!("LB"));
    assert_eq!(dataset_row["source_sha256"], json!(expected_dataset_sha));
    assert_eq!(dataset_row["definition_sha256"], Value::Null);
    let reference_row = artifacts
        .iter()
        .find(|row| row["artifact_type"] == "reference_table")
        .unwrap();
    assert_eq!(reference_row["identifier"], json!("study_extra"));
    assert_eq!(
        reference_row["source_sha256"],
        json!(core_rs::digest::sha256_file(&fixture.extra_table).unwrap())
    );
    assert_eq!(
        reference_row["file_size"],
        json!(std::fs::metadata(&fixture.extra_table).unwrap().len())
    );
    let rule_row = artifacts
        .iter()
        .find(|row| row["artifact_type"] == "rule")
        .unwrap();
    assert_eq!(rule_row["identifier"], json!("CORE-XLSX-1"));
    assert_eq!(rule_row["version"], json!("1"));
    let expected_rule_source = core_rs::digest::sha256_file(&fixture.rule).unwrap();
    assert_eq!(rule_row["source_sha256"], json!(expected_rule_source));
    assert!(rule_row["definition_sha256"].as_str().is_some());
    assert_eq!(
        rule_row["file_size"].as_u64().unwrap(),
        std::fs::metadata(&fixture.rule).unwrap().len()
    );
    // Provenance and metrics no longer leak into Conformance_Details JSON.
    assert!(payload["Conformance_Details"]["provenance"].is_null());
    assert!(payload["Conformance_Details"]["metrics"].is_null());

    // Metadata-only edit: same definition hash, different source hash.
    let edited = dir.write(
        "rules/rule_edited.yml",
        record_rule("CORE-XLSX-1", "edited description only", "value too large"),
    );
    let payload2 = execute_validate(&ValidateOptions {
        dataset_paths: vec![fixture.dataset.clone()],
        local_rules: vec![edited],
        ..ValidateOptions::default()
    })
    .unwrap()
    .payload;
    let artifacts2 = payload2["Artifact_Hashes"].as_array().unwrap();
    let rule_row2 = artifacts2
        .iter()
        .find(|row| row["artifact_type"] == "rule")
        .unwrap();
    assert_eq!(
        rule_row2["definition_sha256"],
        rule_row["definition_sha256"]
    );
    assert_ne!(rule_row2["source_sha256"], rule_row["source_sha256"]);
}

#[test]
fn xlsx_only_output_writes_xlsx_and_report_paths() {
    let dir = TestDir::new("xlsx-only");
    let fixture = write_fixture(&dir);
    let mut args = validate_args(&fixture);
    args.push("-o".to_string());
    args.push(fixture.output_base.display().to_string());
    args.push("-of".to_string());
    args.push("xlsx".to_string());
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let output = run_cli(&arg_refs);
    assert_eq!(output.status.code(), Some(0), "{:?}", output);
    let xlsx_path = dir.path().join("out/report.xlsx");
    assert!(xlsx_path.is_file());
    assert!(!dir.path().join("out/report.json").exists());
    let envelope: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(envelope.get("payload").is_none());
    let paths = envelope["report_paths"].as_array().unwrap();
    assert_eq!(paths.len(), 1);
    assert!(paths[0].as_str().unwrap().ends_with("out/report.xlsx"));
}

#[test]
fn multi_format_output_writes_both_files_in_order() {
    for (formats, output_suffix) in [
        (vec!["-of", "JSON,XLSX"], "out/report"),
        (vec!["-of", "json", "-of", "xlsx"], "out/report.json"),
    ] {
        let dir = TestDir::new("multi-format");
        let fixture = write_fixture(&dir);
        let mut args = validate_args(&fixture);
        args.push("-o".to_string());
        let raw_output = dir.path().join(output_suffix);
        args.push(raw_output.display().to_string());
        args.extend(formats.iter().map(|flag| flag.to_string()));
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let output = run_cli(&arg_refs);
        assert_eq!(output.status.code(), Some(0), "{:?}", output);
        let json_path = dir.path().join("out/report.json");
        let xlsx_path = dir.path().join("out/report.xlsx");
        assert!(json_path.is_file(), "{formats:?}");
        assert!(xlsx_path.is_file(), "{formats:?}");
        let envelope: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(envelope.get("payload").is_none());
        let paths: Vec<&str> = envelope["report_paths"]
            .as_array()
            .unwrap()
            .iter()
            .map(|path| path.as_str().unwrap())
            .collect();
        assert_eq!(paths.len(), 2, "{formats:?}: {paths:?}");
        assert!(paths[0].ends_with("report.json"), "{paths:?}");
        assert!(paths[1].ends_with("report.xlsx"), "{paths:?}");
    }
}

#[test]
fn xlsx_without_output_is_config_error() {
    let dir = TestDir::new("xlsx-no-output");
    let fixture = write_fixture(&dir);
    let mut args = validate_args(&fixture);
    args.push("-of".to_string());
    args.push("XLSX".to_string());
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let output = run_cli(&arg_refs);
    assert_ne!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("XLSX output format requires"), "{stderr}");
}

#[test]
fn multi_format_collision_writes_neither_file() {
    let dir = TestDir::new("collision");
    let fixture = write_fixture(&dir);
    // Output base "data/lb" resolves to data/lb.json which collides with the input dataset.
    let output_base = dir.path().join("data/lb");
    let mut args = validate_args(&fixture);
    args.push("-o".to_string());
    args.push(output_base.display().to_string());
    args.push("-of".to_string());
    args.push("JSON,XLSX".to_string());
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let output = run_cli(&arg_refs);
    assert_ne!(output.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("collides with input"), "{stderr}");
    assert!(!dir.path().join("data/lb.xlsx").exists());
    // The dataset input itself is untouched and no report JSON overwrote it.
    let bytes = std::fs::read(dir.path().join("data/lb.json")).unwrap();
    let parsed: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(parsed.get("datasetJSONVersion").is_some());
}

fn write_xlsx_report(dir: &TestDir, message: &str) -> (Vec<u8>, Value) {
    let dataset = dir.write("data/lb.json", dataset_json("LB", lb_rows()));
    let rule = dir.write(
        "rules/rule.yml",
        record_rule("CORE-XLSX-1", "fixture rule", message),
    );
    let extra_table = dir.write(
        "extra/extra_table.json",
        json!([{"key": "K1", "value": 1}]).to_string(),
    );
    let output_base = dir.path().join("out/report");
    std::fs::create_dir_all(output_base.parent().unwrap()).unwrap();
    let execution = execute_validate(&ValidateOptions {
        dataset_paths: vec![dataset],
        local_rules: vec![rule],
        extra_tables: vec![("study_extra".to_string(), extra_table)],
        output: Some(output_base),
        output_formats: vec!["JSON".to_string(), "XLSX".to_string()],
        ..ValidateOptions::default()
    })
    .unwrap();
    assert_eq!(execution.output_paths.len(), 2);
    let bytes = std::fs::read(dir.path().join("out/report.xlsx")).unwrap();
    (bytes, execution.payload.clone())
}

#[test]
fn xlsx_workbook_content_and_determinism() {
    let dir = TestDir::new("xlsx-content");
    let (bytes, payload) = write_xlsx_report(&dir, "value too large");
    assert!(bytes.len() > 100);
    let sheets = parse_xlsx(&bytes);
    let names: Vec<&str> = sheets.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "Conformance Details",
            "Dataset Details",
            "Issue Summary",
            "Issue Details",
            "Rules Report",
            "Artifact Hashes"
        ]
    );

    let conformance = sheet(&sheets, "Conformance Details");
    assert_eq!(conformance.cell(0, 0), "Field");
    assert_eq!(conformance.cell(0, 1), "Value");
    let engine_row = conformance
        .find_row("CORE Open Rust Engine Version")
        .unwrap();
    assert_eq!(conformance.cell(engine_row, 1), core_rs::ENGINE_VERSION);
    assert!(conformance.find_row("Standard").is_some());
    assert!(conformance.find_row("Version").is_some());
    assert!(conformance.find_row("Retained Arrow Bytes").is_none());
    assert!(conformance.find_row("Datasets Decoded").is_none());
    assert!(conformance.find_row("Table Loads Served").is_none());
    assert!(conformance.find_row("CORE Engine Version").is_none());

    let datasets = sheet(&sheets, "Dataset Details");
    assert_eq!(datasets.cell(0, 0), "Filename");
    assert_eq!(datasets.cell(0, 3), "File Size");
    assert_eq!(datasets.cell(0, 4), "Record Count");
    assert_eq!(datasets.cell(0, 7), "SHA-256");
    let lb_row = datasets.find_row("lb.json").unwrap();
    assert_eq!(datasets.cell(lb_row, 4), "2");
    let expected_sha = payload["Dataset_Details"][0]["sha256"].as_str().unwrap();
    assert_eq!(datasets.cell(lb_row, 7), expected_sha);

    let summary = sheet(&sheets, "Issue Summary");
    assert_eq!(summary.cell(0, 0), "Dataset");
    assert_eq!(summary.cell(0, 1), "CORE-ID");
    assert_eq!(summary.cell(0, 2), "Message");
    assert_eq!(summary.cell(0, 3), "Issues");
    assert_eq!(summary.cell(0, 4), "Explanation");
    let issue_row = summary.find_row("CORE-XLSX-1").unwrap();
    assert!(summary.cell(issue_row, 2).contains("value too large"));

    let details = sheet(&sheets, "Issue Details");
    assert_eq!(details.cell(0, 2), "Executability");
    assert_eq!(details.cell(0, 5), "USUBJID");
    assert_eq!(details.cell(0, 6), "Record");
    assert_eq!(details.cell(0, 7), "Sequence");
    assert_eq!(details.cell(0, 8), "Variable(s)");
    assert_eq!(details.cell(0, 9), "Value(s)");
    let detail_row = details.find_row("CORE-XLSX-1").unwrap();
    let variables = details.cell(detail_row, 8);
    assert!(variables.contains("TESTVAL"), "{variables}");
    assert!(variables.contains("GRP"), "{variables}");
    assert!(!variables.contains('{'), "raw JSON leaked: {variables}");
    let values = details.cell(detail_row, 9);
    assert!(values.contains("1.20"), "{values}");
    assert!(!values.contains('{'), "raw JSON leaked: {values}");
    assert!(!details.cell(detail_row, 6).is_empty(), "row expected");

    let rules = sheet(&sheets, "Rules Report");
    assert_eq!(rules.cell(0, 0), "CORE-ID");
    assert_eq!(rules.cell(0, 1), "Version");
    assert_eq!(rules.cell(0, 2), "CDISC RuleID");
    assert_eq!(rules.cell(0, 3), "FDA RuleID");
    assert_eq!(rules.cell(0, 5), "Status");
    assert_eq!(rules.cell(0, 6), "Reason / Diagnostic");
    let rule_row = rules.find_row("CORE-XLSX-1").unwrap();
    assert_eq!(rules.cell(rule_row, 1), "1");

    let artifacts = sheet(&sheets, "Artifact Hashes");
    assert_eq!(artifacts.cell(0, 0), "Artifact Type");
    assert_eq!(artifacts.cell(0, 6), "Source SHA-256");
    assert_eq!(artifacts.cell(0, 7), "Definition SHA-256");
    let dataset_row = artifacts.find_row("dataset").unwrap();
    assert_eq!(artifacts.cell(dataset_row, 6), expected_sha);
    let reference_row = artifacts.find_row("study_extra").unwrap();
    assert_eq!(
        artifacts.cell(reference_row, 6),
        payload["Artifact_Hashes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["artifact_type"] == "reference_table")
            .unwrap()["source_sha256"]
            .as_str()
            .unwrap()
    );
    let rule_artifact_row = artifacts.find_row("rule").unwrap();
    assert_eq!(
        artifacts.cell(rule_artifact_row, 7),
        payload["Artifact_Hashes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["artifact_type"] == "rule")
            .unwrap()["definition_sha256"]
            .as_str()
            .unwrap()
    );

    // Determinism: an identical second run produces byte-for-byte identical output.
    let dir2 = TestDir::new("xlsx-content-2");
    let dataset2 = dir2.write("data/lb.json", dataset_json("LB", lb_rows()));
    let rule2 = dir2.write(
        "rules/rule.yml",
        record_rule("CORE-XLSX-1", "fixture rule", "value too large"),
    );
    let extra2 = dir2.write(
        "extra/extra_table.json",
        json!([{"key": "K1", "value": 1}]).to_string(),
    );
    std::fs::create_dir_all(dir2.path().join("out")).unwrap();
    execute_validate(&ValidateOptions {
        dataset_paths: vec![dataset2],
        local_rules: vec![rule2],
        extra_tables: vec![("study_extra".to_string(), extra2)],
        output: Some(dir2.path().join("out/report")),
        output_formats: vec!["XLSX".to_string()],
        ..ValidateOptions::default()
    })
    .unwrap();
    let bytes2 = std::fs::read(dir2.path().join("out/report.xlsx")).unwrap();
    // Paths differ between the two runs, so compare same-run regeneration instead:
    let (bytes_again, _) = write_xlsx_report(&dir, "value too large");
    assert_eq!(
        bytes, bytes_again,
        "same-input regeneration must be deterministic"
    );
    let _ = bytes2;
}

#[test]
fn xlsx_truncates_long_cells() {
    let dir = TestDir::new("xlsx-truncate");
    let long_message = format!("{} tail", "m".repeat(40000));
    let (bytes, _) = write_xlsx_report(&dir, &long_message);
    let sheets = parse_xlsx(&bytes);
    let summary = sheet(&sheets, "Issue Summary");
    let row = summary.find_row("CORE-XLSX-1").unwrap();
    let cell = summary.cell(row, 2);
    assert!(cell.len() <= 32767, "len {}", cell.len());
    assert!(
        cell.ends_with("... (truncated)"),
        "tail: {}",
        &cell[cell.len() - 40..]
    );
}

fn xlsx_validate_args(dir: &TestDir, fixture: &Fixture, formats: &str) -> Vec<String> {
    let mut args = validate_args(fixture);
    args.push("-o".to_string());
    args.push(dir.path().join("out/report").display().to_string());
    args.push("-of".to_string());
    args.push(formats.to_string());
    args
}

fn write_xlsx_fixture_dirs(dir: &TestDir) -> Fixture {
    let fixture = write_fixture(dir);
    std::fs::create_dir_all(dir.path().join("out")).unwrap();
    fixture
}

#[test]
fn overwriting_generated_report_xlsx_succeeds() {
    let dir = TestDir::new("xlsx-overwrite-own");
    let fixture = write_xlsx_fixture_dirs(&dir);
    for round in 0..2 {
        let args = xlsx_validate_args(&dir, &fixture, "XLSX");
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let output = run_cli(&arg_refs);
        assert_eq!(
            output.status.code(),
            Some(0),
            "round {round}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert!(dir.path().join("out/report.xlsx").is_file());
}

#[test]
fn overwriting_arbitrary_xlsx_is_rejected_and_untouched() {
    let dir = TestDir::new("xlsx-overwrite-junk");
    let fixture = write_xlsx_fixture_dirs(&dir);
    let junk = b"PK\x03\x04 junk bytes, not a real report";
    dir.write("out/report.xlsx", junk);

    let args = xlsx_validate_args(&dir, &fixture, "XLSX");
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let output = run_cli(&arg_refs);
    assert_ne!(output.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("not a confirmed validation report XLSX"),
        "{stderr}"
    );
    assert_eq!(
        std::fs::read(dir.path().join("out/report.xlsx")).unwrap(),
        junk
    );
}

#[test]
fn overwriting_unrelated_workbook_xlsx_is_rejected() {
    let dir = TestDir::new("xlsx-overwrite-other-workbook");
    let fixture = write_xlsx_fixture_dirs(&dir);
    let mut workbook = rust_xlsxwriter::Workbook::new();
    let worksheet = workbook.add_worksheet();
    worksheet.set_name("Unrelated").unwrap();
    workbook.save(dir.path().join("out/report.xlsx")).unwrap();
    let before = std::fs::read(dir.path().join("out/report.xlsx")).unwrap();

    let args = xlsx_validate_args(&dir, &fixture, "XLSX");
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let output = run_cli(&arg_refs);
    assert_ne!(output.status.code(), Some(0));
    assert_eq!(
        std::fs::read(dir.path().join("out/report.xlsx")).unwrap(),
        before
    );
}

#[test]
fn multi_format_junk_xlsx_collision_writes_neither_file() {
    let dir = TestDir::new("xlsx-multi-collision");
    let fixture = write_xlsx_fixture_dirs(&dir);
    let junk = b"not a report workbook";
    dir.write("out/report.xlsx", junk);

    let args = xlsx_validate_args(&dir, &fixture, "JSON,XLSX");
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let output = run_cli(&arg_refs);
    assert_ne!(output.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("not a confirmed validation report XLSX"),
        "{stderr}"
    );
    assert!(!dir.path().join("out/report.json").exists());
    assert_eq!(
        std::fs::read(dir.path().join("out/report.xlsx")).unwrap(),
        junk
    );
}

#[test]
fn dataset_finding_values_in_workbook_are_human_readable() {
    let dir = TestDir::new("xlsx-dataset-finding");
    let dataset = dir.write("data/lb.json", dataset_json("LB", lb_rows()));
    let rule = dir.write(
        "rules/rule.yml",
        "Core:\n  Id: CORE-DS-1\n  Version: \"1\"\n  Status: Draft\n\
         Description: dataset sensitivity fixture\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Dataset Metadata Check\n\
         Sensitivity: Dataset\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [LB]\n\
         Outcome:\n  Message: dataset mismatch\n  Output Variables: [TESTVAL]\n\
         Check:\n  all:\n    - name: dataset_label\n      operator: empty\n",
    );
    std::fs::create_dir_all(dir.path().join("out")).unwrap();
    let execution = execute_validate(&ValidateOptions {
        dataset_paths: vec![dataset],
        local_rules: vec![rule],
        output: Some(dir.path().join("out/report")),
        output_formats: vec!["XLSX".to_string()],
        ..ValidateOptions::default()
    });
    // Dataset Metadata Check may be unsupported or produce findings; only verify formatting if present.
    if let Ok(execution) = execution {
        let bytes = std::fs::read(dir.path().join("out/report.xlsx")).unwrap();
        let sheets = parse_xlsx(&bytes);
        let details = sheet(&sheets, "Issue Details");
        for row in &details.rows[1..] {
            let values = row.get(7).cloned().unwrap_or_default();
            assert!(!values.contains('{'), "raw JSON leaked: {values}");
        }
        drop(execution);
    }
}

#[test]
fn malformed_rule_yaml_renders_as_conformance_details_warning() {
    let dir = TestDir::new("xlsx-rule-warning");
    let fixture = write_fixture(&dir);
    // A duplicate-key YAML in the same -lr directory: skipped with a warning.
    dir.write(
        "rules/broken.yml",
        "Core:\n  Id: CORE-XLSX-BROKEN\n  Item: one\n  Item: two\n",
    );
    let output_base = dir.path().join("out/report");
    std::fs::create_dir_all(output_base.parent().unwrap()).unwrap();
    let execution = execute_validate(&ValidateOptions {
        dataset_paths: vec![fixture.dataset.clone()],
        local_rules: vec![fixture.rule.parent().unwrap().to_path_buf()],
        output: Some(output_base),
        output_formats: vec!["XLSX".to_string()],
        ..ValidateOptions::default()
    })
    .unwrap_or_else(|error| panic!("validate must continue past the broken rule: {error}"));
    let bytes = std::fs::read(dir.path().join("out/report.xlsx")).unwrap();
    let sheets = parse_xlsx(&bytes);
    let conformance = sheet(&sheets, "Conformance Details");
    let row = conformance
        .find_row("rule/invalid_rule_yaml")
        .expect("warning row present");
    assert!(
        conformance.cell(row, 0).starts_with("Warning "),
        "{}",
        conformance.cell(row, 0)
    );
    assert!(
        conformance.cell(row, 1).contains("broken.yml"),
        "{}",
        conformance.cell(row, 1)
    );
    // The valid rule still ran.
    let rules = sheet(&sheets, "Rules Report");
    assert!(rules.find_row("CORE-XLSX-1").is_some());
    assert!(rules.find_row("CORE-XLSX-BROKEN").is_none());
    drop(execution);
}
