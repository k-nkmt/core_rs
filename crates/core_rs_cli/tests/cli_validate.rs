use core_rs_cli::{ValidateOptions, execute_validate};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_TEMP: AtomicUsize = AtomicUsize::new(0);

struct TestDir(PathBuf);
impl TestDir {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "core-rs-cli-t06-{}-{tag}-{}",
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

fn dataset_json(name: &str, columns: &[Value], rows: Vec<Vec<Value>>) -> Vec<u8> {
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

fn column(name: &str, data_type: &str, label: Option<&str>, length: Option<u64>) -> Value {
    let mut column = json!({
        "itemOID":format!("IT.{name}"),
        "name":name,
        "dataType":data_type
    });
    if let Some(label) = label {
        column["label"] = json!(label);
    }
    if let Some(length) = length {
        column["length"] = json!(length);
    }
    column
}

fn simple_columns() -> Vec<Value> {
    vec![
        column("STUDYID", "string", None, Some(8)),
        column("DOMAIN", "string", None, Some(2)),
        column(
            "TESTVAL",
            "decimal",
            Some("a deliberately long test value label"),
            Some(8),
        ),
        column("GRP", "string", None, Some(1)),
    ]
}

fn write_split_lb(dir: &TestDir) -> Vec<PathBuf> {
    let rows1 = vec![
        vec![json!("S1"), json!("LB"), json!("1.20"), json!("LONG")],
        vec![json!("S1"), json!("LB"), json!("2.30"), json!("LONG")],
    ];
    let rows2 = vec![vec![json!("S1"), json!("LB"), json!("1.20"), json!("LONG")]];
    vec![
        dir.write(
            "submission/lbae.json",
            dataset_json("LBAE", &simple_columns(), rows1),
        ),
        dir.write(
            "submission/lbds.json",
            dataset_json("LBDS", &simple_columns(), rows2),
        ),
    ]
}

fn leaf_numeric() -> &'static str {
    "    - name: TESTVAL\n      operator: greater_than\n      value: 1.1\n"
}

fn record_rule(id: &str, sensitivity: &str, extra: &str) -> String {
    format!(
        "Core:\n  Id: {id}\n  Version: \"1\"\n  Status: Draft\n\
         Description: report fixture\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Record Data\n\
         Sensitivity: {sensitivity}\n\
         {extra}\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [LB]\n\
         Outcome:\n  Message: {id} failed\n  Output Variables: [TESTVAL, GRP]\n\
         Check:\n  all:\n{leaf}",
        leaf = leaf_numeric()
    )
}

fn variable_rule(id: &str, sensitivity: &str) -> String {
    format!(
        "Core:\n  Id: {id}\n  Version: \"1\"\n  Status: Draft\n\
         Description: variable metadata fixture\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Variable Metadata Check\n\
         Sensitivity: {sensitivity}\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [LB]\n\
         Outcome:\n  Message: label too long\n  Output Variables: [variable_name, variable_label]\n\
         Check:\n  all:\n    - name: variable_label\n      operator: longer_than\n      value: 10\n"
    )
}

fn global_variable_rule(id: &str) -> String {
    format!(
        "Core:\n  Id: {id}\n  Version: \"1\"\n  Status: Draft\n\
         Description: global variable metadata fixture\n\
         Executability: Fully Executable\n\
         Authorities:\n  - Organization: CDISC\n\
         Rule Type: Global Value Check with Variable Metadata\n\
         Sensitivity: Group\n\
         Grouping_Variables: [variable_name, dataset_name, filter_by_dataset]\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [LB]\n\
         Operations:\n  - id: $max_variable_value_length\n    name: variable_name\n    operator: max_variable_value_length\n\
         Outcome:\n  Message: length mismatch\n  Output Variables: [variable_name, $max_variable_value_length]\n\
         Check:\n  all:\n    - name: variable_data_type\n      operator: equal_to\n      value: Char\n      value_is_literal: true\n    - name: $max_variable_value_length\n      operator: greater_than\n      value: 0\n    - name: variable_length\n      operator: not_equal_to\n      value: $max_variable_value_length\n"
    )
}

fn custom_rule(message: &str, value: f64) -> String {
    format!(
        "Check:\n  all:\n    - name: TESTVAL\n      operator: greater_than\n      value: {value}\nOutcome:\n  Message: {message}\n  Output Variables: [TESTVAL]\n"
    )
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_core-rs"))
        .args(args)
        .output()
        .unwrap()
}

fn stdout_json(output: &Output) -> Value {
    assert!(
        output.stderr.is_empty(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn payload_keys(payload: &Value) -> Vec<&str> {
    let object = payload.as_object().unwrap();
    let mut keys = object.keys().map(String::as_str).collect::<Vec<_>>();
    keys.sort();
    keys
}

#[test]
fn help_and_unsupported_output_format_are_clean_process_contracts() {
    for args in [vec!["--help"], vec!["validate", "--help"]] {
        let output = run_cli(&args);
        assert_eq!(output.status.code(), Some(0));
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("validate"), "{stdout}");
        if args[0] == "validate" {
            for spelling in [
                "-ss", "-ft", "-dp", "-dxp", "-er", "-lr", "-ct", "-ca", "-of",
            ] {
                assert!(stdout.contains(spelling), "missing {spelling}: {stdout}");
            }
        }
    }

    let output = run_cli(&["validate", "-of", "CSV", "-dp", "/missing.xpt"]);
    assert_ne!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("unsupported output format"), "{stderr}");

    let output = run_cli(&["validate", "-of", "", "-dp", "/missing.xpt"]);
    assert_ne!(output.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("unsupported output format"), "{stderr}");
}

#[test]
fn local_custom_binary_writes_distinct_stdout_envelope_and_report_file() {
    let dir = TestDir::new("local-custom");
    let dataset = dir.write(
        "data/lb.json",
        dataset_json(
            "LB",
            &simple_columns(),
            vec![
                vec![json!("S1"), json!("LB"), json!("1.20"), json!("A")],
                vec![json!("S1"), json!("LB"), json!("0.30"), json!("A")],
            ],
        ),
    );
    let rule = dir.write("rules/custom.yml", custom_rule("decimal too large", 1.1));
    let output_base = dir.path().join("out").join("report");
    std::fs::create_dir_all(output_base.parent().unwrap()).unwrap();
    let args = [
        "validate",
        "-dp",
        dataset.to_str().unwrap(),
        "-lr",
        rule.to_str().unwrap(),
        "--rule-format",
        "custom",
        "-o",
        output_base.to_str().unwrap(),
        "-of",
        "json",
    ];
    let output = run_cli(&args);
    assert_eq!(output.status.code(), Some(0));
    let envelope = stdout_json(&output);
    assert_eq!(
        payload_keys(&envelope),
        ["report_paths", "summary", "warnings"]
    );
    let report_path = dir.path().join("out/report.json");
    assert!(report_path.is_file());
    assert!(!dir.path().join("out/report.json.json").exists());
    assert_eq!(
        envelope["report_paths"].as_array().unwrap().len(),
        1,
        "{envelope}"
    );
    assert!(
        envelope["report_paths"][0]
            .as_str()
            .unwrap()
            .ends_with("out/report.json")
    );
    assert_eq!(envelope["summary"]["total_rules"], 1);
    assert_eq!(envelope["summary"]["rules_with_issues"], 1);
    assert_eq!(envelope["summary"]["total_issues"], 1);

    let file_payload: Value =
        serde_json::from_slice(&std::fs::read(&report_path).unwrap()).unwrap();
    assert_eq!(
        payload_keys(&file_payload),
        [
            "Artifact_Hashes",
            "Conformance_Details",
            "Dataset_Details",
            "Issue_Details",
            "Issue_Summary",
            "Rules_Report"
        ]
    );
    let detail = &file_payload["Issue_Details"][0];
    assert_eq!(detail["finding_kind"], "record");
    assert_eq!(detail["row"], 1);
    assert_eq!(detail["values"]["TESTVAL"], "1.20");
    assert_eq!(detail["filename"], "lb.json");

    // A confirmed prior report can be overwritten, and a passing run is still exit zero.
    let pass_rule = dir.write("rules/pass.yml", custom_rule("never fires", 99.0));
    let output = run_cli(&[
        "validate",
        "-dp",
        dataset.to_str().unwrap(),
        "-lr",
        pass_rule.to_str().unwrap(),
        "--rule-format",
        "custom",
        "-o",
        output_base.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(0));
    let envelope = stdout_json(&output);
    assert_eq!(envelope["summary"]["total_issues"], 0);
    assert_eq!(envelope["summary"]["passed_rules"], 1);
}

#[test]
fn dataset_json_boolean_column_evaluates_native_boolean_comparisons() {
    let dir = TestDir::new("dataset-json-boolean");
    let dataset = dir.write(
        "data/dm.json",
        dataset_json(
            "DM",
            &[
                column("STUDYID", "string", None, Some(8)),
                column("DOMAIN", "string", None, Some(2)),
                column("FLAG", "boolean", None, None),
            ],
            vec![
                vec![json!("S1"), json!("DM"), json!(true)],
                vec![json!("S1"), json!("DM"), json!(false)],
                vec![json!("S1"), json!("DM"), Value::Null],
            ],
        ),
    );
    let rule_text = |operator: &str, value: &str| {
        format!(
            "Check:\n  all:\n    - name: FLAG\n      operator: {operator}\n      value: {value}\nOutcome:\n  Message: boolean flag\n  Output Variables: [STUDYID]\n"
        )
    };
    for (operator, value, rows) in [
        ("equal_to", "true", vec![1usize]),
        ("not_equal_to", "false", vec![1usize, 3]),
    ] {
        let rule = dir.write(
            &format!("rules/{operator}-{value}.yml"),
            rule_text(operator, value),
        );
        let output = run_cli(&[
            "validate",
            "-dp",
            dataset.to_str().unwrap(),
            "-lr",
            rule.to_str().unwrap(),
            "--rule-format",
            "custom",
        ]);
        assert_eq!(
            output.status.code(),
            Some(0),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let envelope = stdout_json(&output);
        assert_eq!(envelope["summary"]["total_issues"], rows.len());
        let actual = envelope["payload"]["Issue_Details"]
            .as_array()
            .unwrap()
            .iter()
            .map(|detail| detail["row"].as_u64().unwrap() as usize)
            .collect::<Vec<_>>();
        assert_eq!(actual, rows, "{operator} {value}: {envelope}");
        assert_eq!(
            envelope["payload"]["Issue_Details"][0]["values"]["STUDYID"],
            "S1"
        );
    }
}

#[test]
fn output_collisions_and_unknown_existing_files_are_rejected() {
    let dir = TestDir::new("output-safety");
    let dataset = dir.write(
        "data/lb.json",
        dataset_json(
            "LB",
            &simple_columns(),
            vec![vec![json!("S1"), json!("LB"), json!("1.20"), json!("A")]],
        ),
    );
    let rule = dir.write("rules/custom.yml", custom_rule("failed", 1.1));

    let lexical_dataset = dir.path().join("data/../data/lb.json");
    let output = run_cli(&[
        "validate",
        "-dp",
        lexical_dataset.to_str().unwrap(),
        "-lr",
        rule.to_str().unwrap(),
        "--rule-format",
        "custom",
        "-o",
        dataset.to_str().unwrap(),
    ]);
    assert_ne!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("collides with input"), "{stderr}");

    let existing = dir.write("out/existing.json", b"{}");
    let output = run_cli(&[
        "validate",
        "-dp",
        dataset.to_str().unwrap(),
        "-lr",
        rule.to_str().unwrap(),
        "--rule-format",
        "custom",
        "-o",
        existing.to_str().unwrap(),
    ]);
    assert_ne!(output.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("not a confirmed validation report"),
        "{stderr}"
    );

    let dataset_copy = dir.write("out/dataset-copy.json", std::fs::read(&dataset).unwrap());
    let output = run_cli(&[
        "validate",
        "-dp",
        dataset.to_str().unwrap(),
        "-lr",
        rule.to_str().unwrap(),
        "--rule-format",
        "custom",
        "-o",
        dataset_copy.to_str().unwrap(),
    ]);
    assert_ne!(output.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("not a confirmed validation report"),
        "{stderr}"
    );
}

fn execute_payload(options: &ValidateOptions) -> Value {
    execute_validate(options)
        .unwrap_or_else(|error| panic!("validate failed: {error}"))
        .payload
}

#[test]
fn report_mapper_covers_rowless_and_row_bound_shapes_with_split_provenance() {
    let dir = TestDir::new("shape-mapper");
    let datasets = write_split_lb(&dir);
    let rule_dir = dir.path().join("rules");
    std::fs::create_dir_all(&rule_dir).unwrap();
    for (file, yaml) in [
        ("01-record.yml", record_rule("CORE-600001", "Record", "")),
        ("02-dataset.yml", record_rule("CORE-600002", "Dataset", "")),
        (
            "03-group.yml",
            record_rule("CORE-600003", "Group", "Grouping_Variables: [GRP]\n"),
        ),
        ("04-variable.yml", variable_rule("CORE-600004", "Record")),
        (
            "05-variable-dataset.yml",
            variable_rule("CORE-600005", "Dataset"),
        ),
        ("06-global-group.yml", global_variable_rule("CORE-600006")),
    ] {
        dir.write(&format!("rules/{file}"), yaml);
    }
    let payload = execute_payload(&ValidateOptions {
        dataset_paths: datasets,
        local_rules: vec![rule_dir],
        ..ValidateOptions::default()
    });

    let details = payload["Issue_Details"].as_array().unwrap();
    let record = details
        .iter()
        .find(|detail| detail["core_id"] == "CORE-600001")
        .expect("record detail");
    assert_eq!(record["finding_kind"], "record");
    assert_eq!(record["row"], 1);
    assert_eq!(record["filename"], "lbae.json");
    assert_eq!(record["values"]["TESTVAL"], "1.20");
    assert_ne!(record["source_path"], Value::Null);
    assert!(
        details
            .iter()
            .filter(|detail| detail["core_id"] == "CORE-600001")
            .any(|detail| detail["filename"] == "lbds.json"),
        "split record provenance must reach both physical files: {details:?}"
    );

    let variable = details
        .iter()
        .find(|detail| detail["core_id"] == "CORE-600004")
        .expect("variable detail");
    assert_eq!(variable["finding_kind"], "variable");
    assert_eq!(variable["variable_name"], "TESTVAL");
    assert_eq!(variable["variable_order_number"], 3);
    assert_eq!(variable["row"], Value::Null);
    assert_eq!(
        variable["values"]["variable_label"],
        "a deliberately long test value label"
    );

    let dataset = details
        .iter()
        .find(|detail| detail["core_id"] == "CORE-600002")
        .expect("dataset detail");
    assert_eq!(dataset["finding_kind"], "dataset");
    let rows = dataset["rows"].as_array().unwrap();
    assert!(rows.len() >= 2, "{dataset}");
    assert!(
        rows.iter()
            .any(|row| row["filename"] == "lbae.json" && row["row"] == 1)
    );
    assert!(
        rows.iter()
            .any(|row| row["filename"] == "lbds.json" && row["row"] == 1)
    );
    assert!(dataset["values"]["TESTVAL"]["contributions"].is_array());
    assert!(dataset["scalar_values"].as_object().unwrap().is_empty());

    let variable_dataset = details
        .iter()
        .find(|detail| detail["core_id"] == "CORE-600005")
        .expect("dataset variable detail");
    assert_eq!(variable_dataset["rows"].as_array().unwrap().len(), 0);
    assert_eq!(
        variable_dataset["variable_findings"][0]["variable_name"],
        "TESTVAL"
    );

    let group = details
        .iter()
        .find(|detail| detail["core_id"] == "CORE-600003")
        .expect("group detail");
    assert_eq!(group["finding_kind"], "group");
    assert_eq!(group["key"]["GRP"], "LONG");
    let contributors = group["contributors"].as_array().unwrap();
    assert!(
        contributors
            .iter()
            .any(|row| row["filename"] == "lbae.json" && row["row"] == 1)
    );
    assert!(
        contributors
            .iter()
            .any(|row| row["filename"] == "lbds.json" && row["row"] == 1)
    );

    let global_group = details
        .iter()
        .find(|detail| {
            detail["core_id"] == "CORE-600006" && detail["key"]["variable_name"] == "GRP"
        })
        .unwrap_or_else(|| {
            panic!(
                "missing global group detail; rules {:?}",
                payload["Rules_Report"]
            )
        });
    assert_eq!(global_group["finding_kind"], "group");
    assert_eq!(global_group["key"]["variable_name"], "GRP");
    assert!(global_group["contributors"].as_array().unwrap().is_empty());
    assert_eq!(
        global_group["variable_contributors"][0]["variable_name"],
        "GRP"
    );
    assert_eq!(
        global_group["variable_contributors"][0]["values"]["$max_variable_value_length"],
        4
    );

    let summary_entry = payload["Issue_Summary"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["core_id"] == "CORE-600003")
        .expect("group summary entry");
    assert_eq!(summary_entry["dataset"], "LB");
    assert!(summary_entry["issues"].as_u64().unwrap() >= 1);
    assert!(
        summary_entry["finding_kind"].is_null(),
        "summary must stay clean: {summary_entry}"
    );
}

const TRIAL_DESIGN_PRESENCE_RULE: &str =
    include_str!("../../../tests/fixtures/composed/trial_design_presence.yaml");
const DEFINE_DOCUMENT_PRESENCE_RULE: &str =
    include_str!("../../../tests/fixtures/composed/define_document_presence.yaml");
const TS_DOMAIN_PRESENCE_RULE: &str =
    include_str!("../../../tests/fixtures/composed/ts_domain_presence.yaml");
const STF_FILE_TAG_PRESENCE_RULE: &str =
    include_str!("../../../tests/fixtures/composed/stf_file_tag_presence.yaml");
const DEFINE_EXTENDED_TERM_DUPLICATES_RULE: &str =
    include_str!("../../../tests/fixtures/composed/define_extended_term_duplicates.yaml");

fn dm_dataset(dir: &TestDir) -> PathBuf {
    dir.write(
        "submission/dm.json",
        dataset_json(
            "DM",
            &[
                column("STUDYID", "string", None, Some(8)),
                column("DOMAIN", "string", None, Some(2)),
            ],
            vec![vec![json!("S1"), json!("DM")]],
        ),
    )
}

fn define_presence_rule() -> String {
    "Core: {Id: CORE-600200, Version: \"1\", Status: Draft}\n\
     Description: define presence fixture\n\
     Executability: Fully Executable\n\
     Authorities:\n  - Organization: CDISC\n\
     Rule Type: Domain Presence Check against Define XML\n\
     Sensitivity: Record\n\
     Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
     Outcome:\n  Message: Missing SE dataset.\n  Output Variables: [define_dataset_name, define_dataset_has_no_data, filename]\n\
     Check:\n  all:\n    - name: define_dataset_name\n      operator: equal_to\n      value: SE\n      value_is_literal: true\n    - name: define_dataset_has_no_data\n      operator: equal_to\n      value: false\n    - name: filename\n      operator: empty\n"
        .to_string()
}

fn define_xml_with_se_and_extensible_codelist() -> String {
    r#"<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S1">
    <MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
      <ItemGroupDef OID="IG.SE" Name="SE">
        <ItemRef ItemOID="IT.SE.SEQ" OrderNumber="1" Role="Identifier"/>
      </ItemGroupDef>
      <ItemGroupDef OID="IG.AE" Name="AE">
        <ItemRef ItemOID="IT.AETERM" Mandatory="No" OrderNumber="1" Role="Result Qualifier"/>
      </ItemGroupDef>
      <ItemDef OID="IT.SE.SEQ" Name="SESEQ" DataType="integer"/>
      <ItemDef OID="IT.AETERM" Name="AETERM" DataType="text">
        <CodeListRef CodeListOID="CL.NVTESTCD"/>
      </ItemDef>
      <CodeList OID="CL.NVTESTCD" Name="Nervous System Test Code" DataType="text">
        <CodeListItem CodedValue="INTP" OrderNumber="1" def:ExtendedValue="Yes">
          <Alias Context="nci:ExtCodeID" Name="C22222"/>
        </CodeListItem>
        <Alias Context="nci:ExtCodeID" Name="C22222"/>
      </CodeList>
    </MetaDataVersion>
  </Study>
</ODM>
"#
    .to_string()
}

fn write_library_catalog(dir: &TestDir, with_ct: bool) {
    dir.write(
        "ig.json",
        r#"{
          "version":"3.4",
          "_links":{"self":{"href":"/mdr/sdtmig/3-4"}},
          "classes":[{
            "name":"Trial Design",
            "ordinal":"1",
            "datasets":[
              {"name":"TA","ordinal":"1","datasetVariables":[{"name":"STUDYID","ordinal":"1","core":"Req"}]},
              {"name":"TI","ordinal":"2","datasetVariables":[{"name":"STUDYID","ordinal":"1","core":"Req"}]}
            ]
          }]
        }"#,
    );
    let mut index = json!({
        "schema_version": 1,
        "standards": [{"standard":"sdtmig","version":"3.4","ig_path":"ig.json"}],
        "rules": {}
    });
    if with_ct {
        dir.write(
            "ct/2024.json",
            r#"{"version":"2024-09-27","codelists":[{"conceptId":"C22222","submissionValue":"NVTESTCD","extensible":"true","terms":[{"conceptId":"C1","submissionValue":"INTP"}]}]}"#,
        );
        dir.write(
            "ct/2025.json",
            r#"{"version":"2025-03-28","codelists":[{"conceptId":"C22222","submissionValue":"NVTESTCD","extensible":"true","terms":[{"conceptId":"C2","submissionValue":"OTHER"}]}]}"#,
        );
        index["ct_packages"] = json!({
            "sdtmct-2024-09-27": {"path":"ct/2024.json"},
            "sdtmct-2025-03-28": {"path":"ct/2025.json"}
        });
    }
    dir.write("index.json", serde_json::to_string_pretty(&index).unwrap());
}

fn study_check_failed_rule() -> String {
    "Core:\n  Id: CORE-600201\n  Version: \"1\"\n  Status: Draft\n\
     Description: generic study failure fixture\n\
     Executability: Fully Executable\n\
     Authorities:\n  - Organization: CDISC\n\
     Rule Type: Record Data\n\
     Sensitivity: Study\n\
     Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
     Operations:\n  - id: $submitted\n    operator: dataset_names\n  - id: $missing\n    operator: minus\n    name: [DM, AE]\n    subtract: $submitted\n    case_sensitive: false\n\
     Outcome:\n  Message: generic study failure\n  Output Variables: [$missing]\n\
     Check:\n  all:\n    - name: $missing\n      operator: contains\n      value: AE\n      value_is_literal: true\n"
        .to_string()
}

#[test]
fn study_summary_covers_five_reasons_with_issue_detail_rows() {
    let dir = TestDir::new("study-reasons");
    let dataset = dm_dataset(&dir);
    let catalog = TestDir::new("study-catalog");
    write_library_catalog(&catalog, false);
    let stf = dir.write(
        "stf.xml",
        "<study xmlns=\"http://www.ich.org/ectd\"><study-identifier><study-id>S1</study-id></study-identifier><study-document/></study>",
    );
    for (file, yaml) in [
        ("01-missing-domain.yml", TS_DOMAIN_PRESENCE_RULE.to_string()),
        ("02-missing-stf.yml", STF_FILE_TAG_PRESENCE_RULE.to_string()),
        (
            "03-missing-define.yml",
            DEFINE_DOCUMENT_PRESENCE_RULE.to_string(),
        ),
        (
            "04-missing-trial-design.yml",
            TRIAL_DESIGN_PRESENCE_RULE.to_string(),
        ),
        ("05-check-failed.yml", study_check_failed_rule()),
    ] {
        dir.write(&format!("rules/{file}"), yaml);
    }
    let payload = execute_payload(&ValidateOptions {
        dataset_paths: vec![dataset],
        local_rules: vec![dir.path().join("rules")],
        cache: Some(catalog.path().to_path_buf()),
        standard: Some("sdtmig".into()),
        version: Some("3.4".into()),
        stf_path: Some(stf),
        ..ValidateOptions::default()
    });
    let details = payload["Issue_Details"].as_array().unwrap();
    assert_eq!(details.len(), 5, "{details:?}");
    assert!(
        details
            .iter()
            .all(|detail| detail["finding_kind"] == "study" && detail["row"].is_null())
    );
    let reasons = details
        .iter()
        .map(|entry| entry["reason"].as_str().unwrap().to_string())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        reasons,
        [
            "check_failed",
            "missing_define_xml",
            "missing_domain",
            "missing_stf_file_tags",
            "missing_trial_design_datasets"
        ]
        .into_iter()
        .map(str::to_string)
        .collect()
    );
    let summary = payload["Issue_Summary"].as_array().unwrap();
    assert_eq!(summary.len(), 5, "{summary:?}");
    assert!(
        summary
            .iter()
            .all(|entry| entry["issues"] == 1 && entry["dataset"].is_null())
    );
    for core_id in [
        "SYNTH-COMP-013",
        "SYNTH-COMP-016",
        "SYNTH-COMP-012",
        "SYNTH-COMP-010",
        "CORE-600201",
    ] {
        let rule = payload["Rules_Report"]
            .as_array()
            .unwrap()
            .iter()
            .find(|rule| rule["core_id"] == core_id)
            .unwrap_or_else(|| panic!("missing {core_id}"));
        assert_eq!(rule["status"], "ISSUE REPORTED", "{rule}");
    }
    let missing_tags = details
        .iter()
        .find(|entry| entry["core_id"] == "SYNTH-COMP-016")
        .unwrap();
    assert_eq!(
        missing_tags["targets"],
        json!([
            "data-tabulation-dataset-sdtm",
            "data-tabulation-data-definition"
        ])
    );
}

#[test]
fn define_presence_and_duplicate_extended_terms_reach_details_and_summary() {
    let dir = TestDir::new("presence-ct");
    let dataset = dm_dataset(&dir);
    let catalog = TestDir::new("presence-catalog");
    write_library_catalog(&catalog, true);
    let define = dir.write("define.xml", define_xml_with_se_and_extensible_codelist());
    dir.write("rules/01-presence.yml", define_presence_rule());
    dir.write(
        "rules/02-duplicate.yml",
        DEFINE_EXTENDED_TERM_DUPLICATES_RULE,
    );

    let payload = execute_payload(&ValidateOptions {
        dataset_paths: vec![dataset],
        local_rules: vec![dir.path().join("rules")],
        cache: Some(catalog.path().to_path_buf()),
        define_xml_path: Some(define),
        controlled_terminology_packages: vec!["sdtmct-2024-09-27".into()],
        ..ValidateOptions::default()
    });
    let details = payload["Issue_Details"].as_array().unwrap();
    let presence = details
        .iter()
        .find(|entry| entry["core_id"] == "CORE-600200")
        .expect("presence detail");
    assert_eq!(presence["finding_kind"], "define_presence");
    assert_eq!(presence["dataset"], "SE");
    assert_eq!(presence["item_group_oid"], "IG.SE");
    assert_eq!(presence["reason"], "missing_dataset");
    assert_eq!(presence["values"]["define_dataset_name"], "SE");
    assert!(presence["row"].is_null() && presence["USUBJID"].is_null());
    let duplicate = details
        .iter()
        .find(|entry| entry["core_id"] == "SYNTH-COMP-017")
        .expect("duplicate detail");
    assert_eq!(duplicate["finding_kind"], "study");
    assert_eq!(duplicate["reason"], "duplicate_extended_terms");
    assert_eq!(
        duplicate["targets"],
        json!(["Nervous System Test Code (C22222): INTP"])
    );
    let summary = payload["Issue_Summary"].as_array().unwrap();
    let presence_summary = summary
        .iter()
        .find(|entry| entry["core_id"] == "CORE-600200")
        .expect("presence summary");
    assert_eq!(presence_summary["dataset"], "SE");
    assert_eq!(presence_summary["issues"], 1);
    assert!(presence_summary["reason"].is_null(), "{presence_summary}");
    let duplicate_summary = summary
        .iter()
        .find(|entry| entry["core_id"] == "SYNTH-COMP-017")
        .expect("duplicate summary entry");
    assert_eq!(duplicate_summary["issues"], 1);
    assert!(duplicate_summary["dataset"].is_null());
    assert!(
        payload["Rules_Report"]
            .as_array()
            .unwrap()
            .iter()
            .all(|rule| {
                !matches!(
                    rule["core_id"].as_str(),
                    Some("CORE-600200" | "SYNTH-COMP-017")
                ) || rule["status"] == "ISSUE REPORTED"
            })
    );
}

#[test]
fn full_binary_invocation_accepts_catalog_reference_dictionary_and_alias_flags() {
    let dir = TestDir::new("full-invocation");
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    dir.write(
        "data/lb.json",
        dataset_json(
            "LB",
            &simple_columns(),
            vec![vec![json!("S1"), json!("LB"), json!("0.20"), json!("A")]],
        ),
    );
    let catalog = TestDir::new("full-catalog");
    write_library_catalog(&catalog, true);
    catalog.write(
        "rules/pass.yml",
        record_rule("CORE-700001", "Record", "").replace("Status: Draft", "Status: Published"),
    );
    catalog.write(
        "rules/excluded.yml",
        record_rule("CORE-700002", "Record", "").replace("Status: Draft", "Status: Published"),
    );
    let mut index: Value =
        serde_json::from_str(&std::fs::read_to_string(catalog.path().join("index.json")).unwrap())
            .unwrap();
    index["rules"] = json!({
        "CORE-700001": {"path":"rules/pass.yml","authorities":[{"organization":"CDISC","standard":"SDTMIG","version":"3.4"}]},
        "CORE-700002": {"path":"rules/excluded.yml","authorities":[{"organization":"CDISC","standard":"SDTMIG","version":"3.4"}]}
    });
    catalog.write("index.json", serde_json::to_string_pretty(&index).unwrap());

    let define = dir.write(
        "define/define.xml",
        define_xml_with_se_and_extensible_codelist(),
    );
    let stf = dir.write(
        "stf/stf.xml",
        "<study xmlns=\"http://www.ich.org/ectd\"><study-identifier><study-id>S1</study-id></study-identifier><study-document><doc-content><file-tag name=\"data-tabulation-dataset-sdtm\"/></doc-content></study-document></study>",
    );
    let unii = dir.path().join("dictionaries/unii");
    std::fs::create_dir_all(&unii).unwrap();
    std::fs::write(
        unii.join("UNII_Records_10Apr2026.txt"),
        "UNII\tDisplay Name\tRN\n0001H6R5H1\tCEROUS SALICYLATE\t526-17-0\n",
    )
    .unwrap();
    let extra_table = dir.write(
        "references/study_extra.json",
        json!([{"key":"0001H6R5H1","value":1,"flag":true}]).to_string(),
    );
    let extra_table_arg = format!("study_extra={}", extra_table.display());
    let output_base = dir.path().join("out/full");
    std::fs::create_dir_all(output_base.parent().unwrap()).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_core-rs"))
        .args([
            "validate",
            "-ca",
            catalog.path().to_str().unwrap(),
            "-s",
            "sdtmig",
            "-v",
            "3-4",
            "-d",
            data.to_str().unwrap(),
            "-ft",
            "json",
            "-r",
            "CORE-700001",
            "--rule",
            "CORE-700001",
            "-er",
            "CORE-700002",
            "--exclude-rule",
            "CORE-700002",
            "-ct",
            "sdtmct-2024-09-27",
            "-dxp",
            define.to_str().unwrap(),
            "--stf-path",
            stf.to_str().unwrap(),
            "--unii",
            unii.to_str().unwrap(),
            "--extra-table",
            extra_table_arg.as_str(),
            "-o",
            output_base.to_str().unwrap(),
            "-of",
            "JSON",
        ])
        .env("CT", "sdtmct-2025-03-28")
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let envelope = stdout_json(&output);
    assert_eq!(envelope["summary"]["total_rules"], 1);
    assert_eq!(envelope["summary"]["passed_rules"], 1);
    let file_payload: Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("out/full.json")).unwrap()).unwrap();
    assert!(envelope.get("payload").is_none());
    let conformance = &file_payload["Conformance_Details"];
    assert_eq!(conformance["standard"], "sdtmig");
    assert_eq!(conformance["version"], "3-4");
    assert_eq!(
        conformance["controlled_terminology_packages"],
        json!(["sdtmct-2024-09-27", "sdtmct-2025-03-28"])
    );
    assert!(
        conformance["define_xml_path"]
            .as_str()
            .unwrap()
            .ends_with("define.xml")
    );
    assert!(
        conformance["stf_path"]
            .as_str()
            .unwrap()
            .ends_with("stf.xml")
    );
    assert_eq!(conformance["external_dictionaries"][0]["name"], "unii");
    assert!(
        conformance["provenance"].is_null(),
        "provenance must not leak into Conformance_Details JSON"
    );
    assert!(
        conformance["metrics"].is_null(),
        "metrics must not leak into Conformance_Details JSON"
    );
    let artifacts = file_payload["Artifact_Hashes"].as_array().unwrap();
    assert!(
        artifacts.iter().any(|entry| {
            entry["artifact_type"] == "ct_package" && entry["identifier"] == "sdtmct-2025-03-28"
        }),
        "ct package provenance missing from artifact hashes"
    );
    assert!(
        artifacts.iter().any(|entry| {
            entry["artifact_type"] == "reference_table" && entry["identifier"] == "study_extra"
        }),
        "reference table provenance missing from artifact hashes"
    );
    assert_eq!(file_payload["Rules_Report"][0]["core_id"], "CORE-700001");
}

fn xpt_fixed(text: &str, len: usize) -> Vec<u8> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.resize(len, b' ');
    bytes
}

fn push_xpt_record(out: &mut Vec<u8>, bytes: &[u8]) {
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
    second.extend(xpt_fixed("Transport fixture", 40));
    second.extend(xpt_fixed("    DATA", 8));
    [first, second]
}

fn write_minimal_xpt(name: &str) -> Vec<u8> {
    let mut out = Vec::new();
    push_xpt_record(
        &mut out,
        b"HEADER RECORD*******LIBRARY HEADER RECORD!!!!!!!000000000000000000000000000000  ",
    );
    push_xpt_record(&mut out, &xpt_library_record());
    let mut second = xpt_fixed("01JAN24:00:00:00", 16);
    second.extend(xpt_fixed("", 64));
    push_xpt_record(&mut out, &second);
    push_xpt_record(
        &mut out,
        b"HEADER RECORD*******MEMBER  HEADER RECORD!!!!!!!000000000000000001600000000140  ",
    );
    push_xpt_record(
        &mut out,
        b"HEADER RECORD*******DSCRPTR HEADER RECORD!!!!!!!000000000000000000000000000000  ",
    );
    for record in xpt_member_records(name) {
        push_xpt_record(&mut out, &record);
    }
    push_xpt_record(
        &mut out,
        b"HEADER RECORD*******NAMESTR HEADER RECORD!!!!!!!000000000100000000000000000000  ",
    );
    let mut namestr = vec![0u8; 140];
    namestr[0..2].copy_from_slice(&2i16.to_be_bytes());
    namestr[4..6].copy_from_slice(&1i16.to_be_bytes());
    namestr[6..8].copy_from_slice(&1i16.to_be_bytes());
    namestr[8..16].copy_from_slice(&xpt_fixed("TESTVAL", 8));
    namestr[16..56].copy_from_slice(&xpt_fixed("Test value", 40));
    namestr[84..88].copy_from_slice(&0i32.to_be_bytes());
    while namestr.len() % 80 != 0 {
        namestr.push(b' ');
    }
    out.extend(namestr);
    push_xpt_record(
        &mut out,
        b"HEADER RECORD*******OBS     HEADER RECORD!!!!!!!000000000000000000000000000000  ",
    );
    out.extend_from_slice(b"X");
    while out.len() % 80 != 0 {
        out.push(b' ');
    }
    out
}

#[test]
fn data_directory_excludes_prior_reports_but_rejects_nonreport_json_and_filetype_narrows() {
    let dir = TestDir::new("discovery-report");
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    dir.write("data/lb.xpt", write_minimal_xpt("LB"));
    let rule = dir.write(
        "rules/custom.yml",
        "Check:\n  all:\n    - name: TESTVAL\n      operator: equal_to\n      value: 'NO'\n      value_is_literal: true\nOutcome:\n  Message: no failure expected\n",
    );
    let output_base = data.join("arbitrary-name");
    let first = run_cli(&[
        "validate",
        "-d",
        data.to_str().unwrap(),
        "-lr",
        rule.to_str().unwrap(),
        "--rule-format",
        "custom",
        "-o",
        output_base.to_str().unwrap(),
    ]);
    assert_eq!(
        first.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert!(data.join("arbitrary-name.json").is_file());

    // The arbitrarily named prior report inside `-d` is excluded on rerun.
    let second = run_cli(&[
        "validate",
        "-d",
        data.to_str().unwrap(),
        "-lr",
        rule.to_str().unwrap(),
        "--rule-format",
        "custom",
        "-o",
        output_base.to_str().unwrap(),
    ]);
    assert_eq!(second.status.code(), Some(0));
    let envelope = stdout_json(&second);
    assert_eq!(envelope["summary"]["total_datasets"], 1);

    // An invalid non-report `.json` is a positioned input failure.
    dir.write("data/not-a-report.json", b"{}");
    let third = run_cli(&[
        "validate",
        "-d",
        data.to_str().unwrap(),
        "-lr",
        rule.to_str().unwrap(),
        "--rule-format",
        "custom",
    ]);
    assert_ne!(third.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&third.stderr);
    assert!(stderr.contains("not-a-report.json"), "{stderr}");

    // `-ft xpt` narrows discovery away from every JSON file and succeeds.
    let fourth = run_cli(&[
        "validate",
        "-d",
        data.to_str().unwrap(),
        "-ft",
        "xpt",
        "-lr",
        rule.to_str().unwrap(),
        "--rule-format",
        "custom",
    ]);
    assert_eq!(
        fourth.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&fourth.stderr)
    );
    let envelope = stdout_json(&fourth);
    assert_eq!(envelope["summary"]["total_datasets"], 1);
    assert_eq!(envelope["payload"]["Dataset_Details"][0]["format"], "XptV5");
}

#[test]
fn non_ascii_associated_persons_dataset_name_does_not_panic_validate() {
    let files = TestDir::new("non-ascii-ap");
    let dataset = files.write(
        "ap.json",
        dataset_json(
            "APあ",
            &[column("APID", "string", None, Some(8))],
            vec![vec![json!("A1")]],
        ),
    );
    let rule = files.write("rule.yml", custom_rule("probe", 0.0));
    let output = run_cli(&[
        "validate",
        "-dp",
        dataset.to_str().unwrap(),
        "-lr",
        rule.to_str().unwrap(),
        "--rule-format",
        "custom",
    ]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn draft_probe_rule(id: &str, status: &str) -> String {
    format!(
        r#"Authorities:
  - Organization: CDISC
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Core:
  Id: {id}
  Version: "1"
  Status: {status}
Description: draft selection probe
Executability: Fully Executable
Rule Type: Domain Presence Check
Sensitivity: Dataset
Scope:
  Classes:
    Include: [ALL]
  Domains:
    Include: [DM]
Outcome:
  Message: missing DM
  Output Variables: [DM]
Check:
  all:
    - name: DM
      operator: exists
"#
    )
}

#[test]
fn catalog_draft_rules_are_excluded_but_local_draft_rules_still_run() {
    let files = TestDir::new("draft-selection");
    let dm = files.write(
        "dm.json",
        dataset_json(
            "DM",
            &[
                column("STUDYID", "string", None, Some(8)),
                column("DOMAIN", "string", None, Some(2)),
            ],
            vec![vec![json!("S1"), json!("DM")]],
        ),
    );
    let catalog = TestDir::new("draft-selection-catalog");
    catalog.write(
        "rules/published.yml",
        draft_probe_rule("CORE-PUBLISHED", "Published"),
    );
    catalog.write("rules/draft.yml", draft_probe_rule("CORE-DRAFT", "Draft"));
    catalog.write(
        "index.json",
        serde_json::to_string_pretty(&json!({
            "schema_version": 1,
            "rules": {
                "CORE-PUBLISHED": {
                    "path": "rules/published.yml",
                    "status": "Published",
                    "authorities": [{"organization":"CDISC","standard":"SDTMIG","version":"3.4"}]
                },
                "CORE-DRAFT": {
                    "path": "rules/draft.yml",
                    "status": "Draft",
                    "authorities": [{"organization":"CDISC","standard":"SDTMIG","version":"3.4"}]
                }
            }
        }))
        .unwrap(),
    );
    let output = run_cli(&[
        "validate",
        "-dp",
        dm.to_str().unwrap(),
        "-ca",
        catalog.path().to_str().unwrap(),
        "-s",
        "sdtmig",
        "-v",
        "3.4",
    ]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let envelope = stdout_json(&output);
    let ids: Vec<&str> = envelope["payload"]["Rules_Report"]
        .as_array()
        .unwrap()
        .iter()
        .map(|rule| rule["core_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["CORE-PUBLISHED"]);

    let draft = files.write("local-draft.yml", draft_probe_rule("CORE-DRAFT", "Draft"));
    let output = run_cli(&[
        "validate",
        "-dp",
        dm.to_str().unwrap(),
        "-lr",
        draft.to_str().unwrap(),
    ]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let envelope = stdout_json(&output);
    let ids: Vec<&str> = envelope["payload"]["Rules_Report"]
        .as_array()
        .unwrap()
        .iter()
        .map(|rule| rule["core_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["CORE-DRAFT"]);
}

#[test]
fn cli_empty_to_null_controls_decimal_empty_string_reads() {
    let dir = TestDir::new("empty-to-null-cli");
    let dataset = dir.write(
        "lb.json",
        dataset_json(
            "LB",
            &[
                column("STUDYID", "string", None, Some(8)),
                column("DOMAIN", "string", None, Some(2)),
                column("TESTVAL", "decimal", None, Some(8)),
            ],
            vec![vec![json!("S1"), json!("LB"), json!("")]],
        ),
    );
    let rule = dir.write(
        "rule.yml",
        r#"Core: {Id: CORE-EMPTY, Version: "1", Status: Draft}
Description: empty decimal probe
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Record Data
Sensitivity: Record
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [LB]}
Outcome:
  Message: fired
  Output Variables: [TESTVAL]
Check:
  all:
    - name: TESTVAL
      operator: greater_than
      value: 1
"#,
    );
    let base_args = vec![
        "validate".to_string(),
        "-dp".to_string(),
        dataset.to_string_lossy().into_owned(),
        "-lr".to_string(),
        rule.to_string_lossy().into_owned(),
    ];
    let output = run_cli(&base_args.iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut args = base_args.clone();
    args.push("--empty-to-null".to_string());
    args.push("false".to_string());
    let output = run_cli(&args.iter().map(String::as_str).collect::<Vec<_>>());
    assert_ne!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("invalid decimal string"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn metadata_only_rule_rejects_dataset_json_table_integrity_errors() {
    let files = TestDir::new("metadata-integrity-cli");
    let mut document: Value = serde_json::from_slice(&dataset_json(
        "LB",
        &simple_columns(),
        vec![vec![json!("S1"), json!("LB"), json!("0"), json!("A")]],
    ))
    .unwrap();
    document["records"] = json!(0);
    let dataset = files.write("lb.json", document.to_string());
    let rule = files.write(
        "variable.yml",
        variable_rule("CORE-METADATA-INTEGRITY", "Variable"),
    );
    let output = run_cli(&[
        "validate",
        "-dp",
        dataset.to_str().unwrap(),
        "-lr",
        rule.to_str().unwrap(),
    ]);
    assert_ne!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("records is 0 but 1 data rows"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
