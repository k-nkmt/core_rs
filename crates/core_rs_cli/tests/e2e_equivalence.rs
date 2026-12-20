use arrow_array::{ArrayRef, RecordBatch, StringArray};
use arrow_schema::{DataType, Field, Schema};
use core_rs::{Budget, DatasetEntry, OutputValue, ReferenceData, SubmissionReport};
use core_rs_cli::{ValidateOptions, execute_validate};
use core_rs_io::{SubmissionInput, SubmissionInventory};
use flate2::{Compression, write::GzEncoder};
use serde_json::{Value, json};
use std::convert::Infallible;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_TEMP: AtomicUsize = AtomicUsize::new(0);

struct TestDir(PathBuf);
impl TestDir {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "core-rs-cli-t09-{}-{tag}-{}",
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

const ROWS: [&[&str; 4]; 2] = [
    &["S1", "LB", "GLUCOSE", "LOW"],
    &["S1", "LB", "GLUCOSE", "HIGH"],
];
const COLUMNS: [(&str, usize); 4] = [
    ("STUDYID", 8),
    ("DOMAIN", 2),
    ("LBTESTCD", 8),
    ("LBORRES", 8),
];

fn xpt_fixed(text: &str, len: usize) -> Vec<u8> {
    let mut bytes = text.as_bytes().to_vec();
    assert!(bytes.len() <= len);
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
    second.extend(xpt_fixed("Laboratory", 40));
    second.extend(xpt_fixed("    DATA", 8));
    [first, second]
}

fn lb_xpt() -> Vec<u8> {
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
    for record in xpt_member_records("LB") {
        push_xpt_record(&mut out, &record);
    }
    let mut header = b"HEADER RECORD*******NAMESTR HEADER RECORD!!!!!!!000000".to_vec();
    header.extend(format!("{:04}", COLUMNS.len()).as_bytes());
    header.extend(b"00000000000000000000  ");
    push_xpt_record(&mut out, &header);

    let mut position = 0i32;
    let mut namestrs = Vec::new();
    for (index, (name, length)) in COLUMNS.iter().enumerate() {
        let mut record = vec![0u8; 140];
        record[0..2].copy_from_slice(&2i16.to_be_bytes());
        record[4..6].copy_from_slice(&(*length as i16).to_be_bytes());
        record[6..8].copy_from_slice(&((index + 1) as i16).to_be_bytes());
        record[8..16].copy_from_slice(&xpt_fixed(name, 8));
        record[16..56].copy_from_slice(&xpt_fixed(
            match *name {
                "STUDYID" => "Study Identifier",
                "DOMAIN" => "Domain Abbreviation",
                "LBTESTCD" => "Lab Test Code",
                _ => "Lab Result",
            },
            40,
        ));
        record[84..88].copy_from_slice(&position.to_be_bytes());
        position += *length as i32;
        namestrs.extend(record);
    }
    while namestrs.len() % 80 != 0 {
        namestrs.push(b' ');
    }
    out.extend(namestrs);
    push_xpt_record(
        &mut out,
        b"HEADER RECORD*******OBS     HEADER RECORD!!!!!!!000000000000000000000000000000  ",
    );
    for row in ROWS {
        for ((_, length), value) in COLUMNS.iter().zip(row) {
            out.extend(xpt_fixed(value, *length));
        }
    }
    while out.len() % 80 != 0 {
        out.push(b' ');
    }
    out
}

fn v11_document() -> Value {
    json!({
        "datasetJSONCreationDateTime":"2024-01-01T00:00:00",
        "datasetJSONVersion":"1.1.0",
        "studyOID":"STUDY.1",
        "metaDataRef":"define.xml",
        "itemGroupOID":"IG.LB",
        "records":ROWS.len(),
        "name":"LB",
        "label":"Laboratory",
        "columns":COLUMNS.iter().map(|(name, length)| json!({
            "itemOID":format!("IT.LB.{name}"),
            "name":name,
            "label":match *name {
                "STUDYID" => "Study Identifier",
                "DOMAIN" => "Domain Abbreviation",
                "LBTESTCD" => "Lab Test Code",
                _ => "Lab Result",
            },
            "dataType":"string",
            "length":length
        })).collect::<Vec<_>>(),
        "rows":ROWS.iter().map(|row| row.iter().map(|value| json!(value)).collect::<Vec<_>>()).collect::<Vec<_>>()
    })
}

fn v10_document() -> Value {
    let mut items =
        vec![json!({"OID":"ITEMGROUPDATASEQ","name":"ITEMGROUPDATASEQ","type":"integer"})];
    items.extend(COLUMNS.iter().map(|(name, length)| {
        json!({
            "OID":format!("IT.LB.{name}"),
            "name":name,
            "label":match *name {
                "STUDYID" => "Study Identifier",
                "DOMAIN" => "Domain Abbreviation",
                "LBTESTCD" => "Lab Test Code",
                _ => "Lab Result",
            },
            "type":"string",
            "length":length
        })
    }));
    json!({
        "datasetJSONVersion":"1.0.0",
        "clinicalData":{
            "studyOID":"STUDY.1",
            "metaDataRef":"define.xml",
            "itemGroupData":{
                "IG.LB":{
                    "records":ROWS.len(),
                    "name":"LB",
                    "label":"Laboratory",
                    "items":items,
                    "itemData":ROWS.iter().enumerate().map(|(index, row)| {
                        let mut values = vec![json!(index + 1)];
                        values.extend(row.iter().map(|value| json!(value)));
                        values
                    }).collect::<Vec<_>>()
                }
            }
        }
    })
}

fn v11_ndjson() -> Vec<u8> {
    let mut document = v11_document();
    let rows = document.as_object_mut().unwrap().remove("rows").unwrap();
    let mut text = serde_json::to_string(&document).unwrap();
    for row in rows.as_array().unwrap() {
        text.push('\n');
        text.push_str(&serde_json::to_string(row).unwrap());
    }
    text.push('\n');
    text.into_bytes()
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

fn equivalence_rule() -> &'static str {
    "Core:\n  Id: CORE-T09-XFMT\n  Version: \"1\"\n  Status: Draft\n\
     Description: cross-format equivalence fixture\n\
     Executability: Fully Executable\n\
     Authorities:\n  - Organization: CDISC\n\
     Rule Type: Record Data\n\
     Sensitivity: Record\n\
     Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [LB]\n\
     Outcome:\n  Message: high result\n  Output Variables: [STUDYID, LBORRES]\n\
     Check:\n  all:\n    - name: LBORRES\n      operator: equal_to\n      value: HIGH\n      value_is_literal: true\n"
}

fn evaluate_file(path: PathBuf, yaml: &str) -> SubmissionReport {
    let inventory = SubmissionInventory::load(&SubmissionInput::DatasetPaths(vec![path])).unwrap();
    let entries = inventory.dataset_entries();
    core_rs::evaluate_rule_on_submission_with_references(
        yaml,
        &entries,
        &ReferenceData::default(),
        &Budget::default(),
        |id| Ok::<_, Infallible>(inventory.batches_for(id).map(<[_]>::to_vec)),
    )
    .unwrap()
}

fn direct_arrow_report(yaml: &str) -> SubmissionReport {
    let fields = COLUMNS
        .iter()
        .map(|(name, _)| Field::new(*name, DataType::Utf8, true))
        .collect::<Vec<_>>();
    let schema = Arc::new(Schema::new(fields));
    let arrays = (0..COLUMNS.len())
        .map(|column| {
            Arc::new(StringArray::from(
                ROWS.iter().map(|row| row[column]).collect::<Vec<_>>(),
            )) as ArrayRef
        })
        .collect::<Vec<_>>();
    let batch = RecordBatch::try_new(Arc::clone(&schema), arrays).unwrap();
    let entry = DatasetEntry::new("LB")
        .with_name("LB")
        .with_domain("LB")
        .with_file_name("lb.arrow")
        .with_schema(schema.as_ref());
    core_rs::evaluate_rule_on_submission_with_references(
        yaml,
        &[entry],
        &ReferenceData::default(),
        &Budget::default(),
        move |_| Ok::<_, Infallible>(Some(vec![batch.clone()])),
    )
    .unwrap()
}

type ReportKey = Vec<(
    String,
    core_rs::ExecutionStatus,
    Option<core_rs::CheckOutcome>,
    Vec<(usize, String, Vec<(String, String)>)>,
)>;

fn output_key(value: &OutputValue) -> String {
    format!("{value:?}")
}

fn report_key(report: &SubmissionReport) -> ReportKey {
    assert_eq!(report.status(), core_rs::ExecutionStatus::Succeeded);
    report
        .reports()
        .iter()
        .map(|dataset| {
            (
                dataset.dataset_id().to_string(),
                dataset.status(),
                dataset.outcome(),
                dataset
                    .record_findings()
                    .iter()
                    .map(|finding| {
                        (
                            finding.origin().global_row + 1,
                            finding.message().to_string(),
                            finding
                                .values()
                                .iter()
                                .map(|value| (value.name().to_string(), output_key(value.value())))
                                .collect::<Vec<_>>(),
                        )
                    })
                    .collect::<Vec<_>>(),
            )
        })
        .collect()
}

#[test]
fn xpt_dataset_json_ndjson_dsjc_and_direct_arrow_have_identical_results() {
    let dir = TestDir::new("cross-format");
    let ndjson = v11_ndjson();
    let files = [
        ("lb.xpt", lb_xpt()),
        ("lb-v10.json", serde_json::to_vec(&v10_document()).unwrap()),
        ("lb-v11.json", serde_json::to_vec(&v11_document()).unwrap()),
        ("lb.ndjson", ndjson.clone()),
        ("lb.dsjc", gzip(&ndjson)),
    ];
    let yaml = equivalence_rule();
    let direct = report_key(&direct_arrow_report(yaml));
    assert_eq!(direct.len(), 1);
    assert_eq!(direct[0].1, core_rs::ExecutionStatus::Succeeded);
    assert_eq!(direct[0].2, Some(core_rs::CheckOutcome::Fail));
    assert_eq!(direct[0].3.len(), 1);
    assert_eq!(direct[0].3[0].0, 2);
    assert_eq!(direct[0].3[0].1, "high result");
    assert_eq!(
        direct[0].3[0].2,
        vec![
            ("STUDYID".to_string(), "Text(\"S1\")".to_string()),
            ("LBORRES".to_string(), "Text(\"HIGH\")".to_string())
        ]
    );

    for (name, bytes) in files {
        let path = dir.write(name, bytes);
        assert_eq!(
            report_key(&evaluate_file(path, yaml)),
            direct,
            "{name} differed from direct Arrow"
        );
    }
}

fn library_ig(
    product_href: &str,
    version: &str,
    class: &str,
    dataset: &str,
    variable: &str,
) -> String {
    json!({
        "version": version,
        "_links": {"self": {"href": format!("/mdr/{product_href}")}},
        "classes": [{
            "name": class,
            "ordinal": "1",
            "datasets": [{
                "name": dataset,
                "ordinal": "1",
                "label": dataset,
                "datasetVariables": [{"name": variable, "ordinal": "1", "core": "Req"}]
            }]
        }]
    })
    .to_string()
}

fn sdtmig_json() -> String {
    library_ig("sdtmig/3-4", "3.4", "Special-Purpose", "DM", "STUDYID")
}

fn sdtmig_md_json() -> String {
    library_ig("sdtmig-md/1-0", "1.0", "Findings", "MD", "MDTEST")
}

fn write_multi_ig_catalog(dir: &TestDir, include_sdtmig: bool, include_md: bool) {
    let mut standards = Vec::new();
    if include_sdtmig {
        dir.write("library/sdtmig.json", sdtmig_json());
        standards
            .push(json!({"standard":"sdtmig","version":"3.4","ig_path":"library/sdtmig.json"}));
    }
    if include_md {
        dir.write("library/sdtmig-md.json", sdtmig_md_json());
        standards.push(
            json!({"standard":"sdtmig-md","version":"1.0","ig_path":"library/sdtmig-md.json"}),
        );
    }
    dir.write(
        "index.json",
        serde_json::to_string_pretty(&json!({"schema_version":1,"standards":standards})).unwrap(),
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

fn dataset_json(name: &str, columns: &[&str], row: &[&str]) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "datasetJSONVersion":"1.1.0",
        "itemGroupOID":format!("IG.{name}"),
        "records":1,
        "name":name,
        "columns":columns.iter().map(|name| json!({
            "itemOID":format!("IT.{name}"),
            "name":name,
            "dataType":"string"
        })).collect::<Vec<_>>(),
        "rows":[row.iter().map(|value| json!(value)).collect::<Vec<_>>()]
    }))
    .unwrap()
}

fn multi_ig_rule() -> &'static str {
    "Core:\n  Id: CORE-T09-MULTIIG\n  Version: \"1\"\n  Status: Draft\n\
     Description: multi-IG equivalence fixture\n\
     Executability: Fully Executable\n\
     Authorities:\n  - Organization: CDISC\n\
     Rule Type: Variable Metadata Check against Library Metadata\n\
     Sensitivity: Record\n\
     Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
     Outcome:\n  Message: unresolved library variable\n  Output Variables: [variable_name]\n\
     Check:\n  all:\n    - name: library_variable_name\n      operator: empty\n"
}

fn write_multi_ig_submission(dir: &TestDir) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
    let dm = dir.write(
        "submission/dm.json",
        dataset_json("DM", &["STUDYID"], &["S1"]),
    );
    let md = dir.write(
        "submission/md.json",
        dataset_json("MD", &["MDTEST", "MDEXTRA"], &["A", "B"]),
    );
    let define = dir.write("define/define.xml", MULTI_IG_DEFINE_XML);
    let rule = dir.write("rules/multiig.yml", multi_ig_rule());
    (dm, md, define, rule)
}

fn run_multi_ig(cache: &Path, files: &TestDir, default: bool) -> Value {
    let (dm, md, define, rule) = write_multi_ig_submission(files);
    let execution = execute_validate(&ValidateOptions {
        dataset_paths: vec![dm, md],
        define_xml_path: Some(define),
        local_rules: vec![rule],
        cache: Some(cache.to_path_buf()),
        standard: default.then(|| "sdtmig".to_string()),
        version: default.then(|| "3.4".to_string()),
        ..ValidateOptions::default()
    })
    .unwrap();
    execution.payload
}

fn dataset_diagnostic<'a>(payload: &'a Value, dataset: &str) -> Option<&'a Value> {
    payload["Rules_Report"][0]["dataset_diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|report| report["dataset"] == dataset)
}

fn dataset_succeeded(payload: &Value, dataset: &str) -> bool {
    dataset_diagnostic(payload, dataset).is_none()
}

fn variable_names(payload: &Value, dataset: &str) -> Vec<String> {
    payload["Issue_Details"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|entry| entry["dataset"] == dataset)
        .map(|entry| entry["variable_name"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn define_xml_21_multi_ig_registration_fallback_and_missing_library_are_end_to_end() {
    // Full registration: the `STDTMIG` Define typo normalizes to SDTMIG 3.4,
    // while SDTMIG-MD 1.0 is auto-registered from the catalog for MD.
    let catalog = TestDir::new("multi-ig-full-catalog");
    write_multi_ig_catalog(&catalog, true, true);
    let files = TestDir::new("multi-ig-full-files");
    let payload = run_multi_ig(catalog.path(), &files, true);
    assert!(
        dataset_succeeded(&payload, "DM"),
        "DM must evaluate cleanly: {payload}"
    );
    assert!(
        dataset_succeeded(&payload, "MD"),
        "MD must evaluate without dataset-level diagnostics: {payload}"
    );
    assert_eq!(variable_names(&payload, "DM"), Vec::<String>::new());
    assert_eq!(variable_names(&payload, "MD"), ["MDEXTRA"]);
    assert!(
        payload["Artifact_Hashes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["artifact_type"] == "additional_library"
                && entry["identifier"] == "sdtmig-md/1.0"),
        "{payload}"
    );

    // A referenced but absent IG falls back to the supplied default Library:
    // MD is evaluated through that fallback IG even though the IG does not
    // declare the dataset, rather than reporting missing_library.
    let fallback_catalog = TestDir::new("multi-ig-fallback-catalog");
    write_multi_ig_catalog(&fallback_catalog, true, false);
    let fallback_files = TestDir::new("multi-ig-fallback-files");
    let fallback = run_multi_ig(fallback_catalog.path(), &fallback_files, true);
    assert!(
        dataset_succeeded(&fallback, "MD"),
        "MD must evaluate through the fallback library: {fallback}"
    );
    assert_eq!(variable_names(&fallback, "MD"), ["MDTEST", "MDEXTRA"]);

    // Without a default Library, the same dangling referenced IG is an
    // incomplete table-level missing_library result. A registered additional
    // IG in the same run still resolves MD independently.
    let missing_catalog = TestDir::new("multi-ig-missing-catalog");
    write_multi_ig_catalog(&missing_catalog, false, true);
    let missing_files = TestDir::new("multi-ig-missing-files");
    let missing = run_multi_ig(missing_catalog.path(), &missing_files, false);
    let dm = dataset_diagnostic(&missing, "DM").expect("DM dataset diagnostic");
    assert_eq!(dm["status"], "incomplete");
    assert_eq!(dm["diagnostic"]["code"], "missing_library");
    assert!(
        dm["diagnostic"]["message"]
            .as_str()
            .unwrap()
            .contains("sdtmig")
    );
    assert!(
        dataset_succeeded(&missing, "MD"),
        "MD must still resolve through the registered additional IG: {missing}"
    );
    assert_eq!(variable_names(&missing, "MD"), ["MDEXTRA"]);
}

fn write_shell_fixture(dir: &TestDir, result: &str) -> (PathBuf, PathBuf) {
    let data = dir.write(
        "lb.json",
        dataset_json(
            "LB",
            &["STUDYID", "DOMAIN", "LBORRES"],
            &["S1", "LB", result],
        ),
    );
    let rule = dir.write(
        "rule.yml",
        "Check:\n  all:\n    - name: LBORRES\n      operator: equal_to\n      value: HIGH\n      value_is_literal: true\nOutcome:\n  Message: high result\n  Output Variables: [LBORRES]\n",
    );
    (data, rule)
}

fn run_redirected(dir: &TestDir, data: &Path, rule: &Path, extra: &str) -> (Output, PathBuf) {
    let out = dir.path().join(format!(
        "redirect-{}.json",
        NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
    ));
    let script = format!(
        "\"$BIN\" validate -dp \"$DATA\" -lr \"$RULE\" --rule-format custom {extra} > \"$OUT\""
    );
    let output = Command::new("/bin/sh")
        .arg("-c")
        .arg(script)
        .env("BIN", env!("CARGO_BIN_EXE_core-rs"))
        .env("DATA", data)
        .env("RULE", rule)
        .env("OUT", &out)
        .output()
        .unwrap();
    (output, out)
}

fn exactly_one_json_object(bytes: &[u8]) -> Value {
    let text = std::str::from_utf8(bytes).unwrap();
    let mut values = serde_json::Deserializer::from_str(text).into_iter::<Value>();
    let first = values.next().unwrap().unwrap();
    assert!(
        values.next().is_none(),
        "stdout had more than one JSON value"
    );
    first
}

#[test]
fn shell_stdout_redirection_is_single_json_and_exit_codes_are_clean() {
    let dir = TestDir::new("shell-redirect");
    let (failing_data, rule) = write_shell_fixture(&dir, "HIGH");
    let (output, out) = run_redirected(&dir, &failing_data, &rule, "");
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty());
    let envelope = exactly_one_json_object(&std::fs::read(&out).unwrap());
    assert_eq!(envelope["summary"]["total_rules"], 1);
    assert_eq!(envelope["summary"]["failed_rules"], 1);
    assert_eq!(envelope["summary"]["total_issues"], 1);

    let (passing_data, rule) = write_shell_fixture(&dir, "LOW");
    let (output, out) = run_redirected(&dir, &passing_data, &rule, "");
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    let envelope = exactly_one_json_object(&std::fs::read(&out).unwrap());
    assert_eq!(envelope["summary"]["passed_rules"], 1);
    assert_eq!(envelope["summary"]["total_issues"], 0);

    let (output, out) = run_redirected(&dir, &passing_data, &rule, "-of XLSX");
    assert_ne!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
    assert!(!output.stderr.is_empty());
    assert_eq!(std::fs::read(&out).unwrap(), b"");
}
