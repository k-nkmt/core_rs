use core_rs_cli::{CatalogIndex, UpdateCacheOptions, extract_rule_metadata_from_yaml};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

static NEXT_TEMP: AtomicUsize = AtomicUsize::new(0);
const SECRET: &str = "SECRET-TEST-API-KEY-987654";

struct TestDir(PathBuf);
impl TestDir {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "core-rs-cli-t08-{}-{tag}-{}",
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

#[derive(Debug, Clone)]
struct RecordedRequest {
    path: String,
    api_key: Option<String>,
}

type Routes = Arc<Mutex<BTreeMap<String, (u16, String)>>>;
type Requests = Arc<Mutex<Vec<RecordedRequest>>>;

struct MockServer {
    base_url: String,
    routes: Routes,
    requests: Requests,
    shutdown: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
}

impl MockServer {
    fn new(routes: BTreeMap<String, (u16, String)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let routes = Arc::new(Mutex::new(routes));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let shutdown = Arc::new(AtomicBool::new(false));
        let thread_routes = Arc::clone(&routes);
        let thread_requests = Arc::clone(&requests);
        let thread_shutdown = Arc::clone(&shutdown);
        let join = thread::spawn(move || {
            while !thread_shutdown.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let connection_routes = Arc::clone(&thread_routes);
                        let connection_requests = Arc::clone(&thread_requests);
                        thread::spawn(move || {
                            handle_connection(stream, &connection_routes, &connection_requests)
                        });
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            base_url: format!("http://127.0.0.1:{port}/api"),
            routes,
            requests,
            shutdown,
            join: Some(join),
        }
    }

    fn set_route(&self, path: &str, status: u16, body: String) {
        self.routes
            .lock()
            .unwrap()
            .insert(path.to_string(), (status, body));
    }

    fn recorded(&self) -> Vec<RecordedRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn handle_connection(mut stream: TcpStream, routes: &Routes, requests: &Requests) {
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    loop {
        let mut bytes = Vec::new();
        let mut buffer = [0u8; 4096];
        while !bytes.windows(4).any(|window| window == b"\r\n\r\n") {
            match stream.read(&mut buffer) {
                Ok(0) => return,
                Ok(count) => bytes.extend_from_slice(&buffer[..count]),
                Err(_) => return,
            }
            if bytes.len() > 64 * 1024 {
                return;
            }
        }
        let text = String::from_utf8_lossy(&bytes);
        let mut lines = text.split("\r\n");
        let request_line = lines.next().unwrap_or_default();
        let mut parts = request_line.split_whitespace();
        let _method = parts.next();
        let path = parts.next().unwrap_or("/").to_string();
        let mut api_key = None;
        for line in lines {
            if line.is_empty() {
                break;
            }
            if let Some((name, value)) = line.split_once(':')
                && name.trim().eq_ignore_ascii_case("api-key")
            {
                api_key = Some(value.trim().to_string());
            }
        }
        requests.lock().unwrap().push(RecordedRequest {
            path: path.clone(),
            api_key,
        });
        let (status, body) = routes
            .lock()
            .unwrap()
            .get(&path)
            .cloned()
            .unwrap_or_else(|| (404, "{\"error\":\"not found\"}".to_string()));
        let reason = match status {
            200 => "OK",
            500 => "Internal Server Error",
            _ => "Not Found",
        };
        let response = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        if stream.write_all(response.as_bytes()).is_err() || stream.flush().is_err() {
            return;
        }
    }
}

fn command() -> Command {
    Command::new(env!("CARGO_BIN_EXE_core-rs"))
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).to_string()
}

fn primary_ig(version: &str) -> String {
    json!({
        "version": version,
        "_links": {
            "self": {"href": "/mdr/sdtmig/3-4"},
            "model": {"href": "/mdr/sdtm/2-0"}
        },
        "classes": [{
            "name": "Special-Purpose",
            "ordinal": "1",
            "datasets": [{
                "name": "DM", "ordinal": "1", "label": "Demographics",
                "datasetVariables": [
                    {"name":"STUDYID","ordinal":"1"},
                    {"name":"DOMAIN","ordinal":"2"}
                ]
            }]
        }]
    })
    .to_string()
}

fn additional_ig() -> String {
    json!({
        "version": "1.1",
        "_links": {"self": {"href": "/mdr/sdtmig-md/1-1"}},
        "classes": [{
            "name": "Findings",
            "ordinal": "1",
            "datasets": [{
                "name": "DI", "ordinal": "1", "label": "Device Findings",
                "datasetVariables": [
                    {"name":"STUDYID","ordinal":"1"},
                    {"name":"DOMAIN","ordinal":"2"},
                    {"name":"DITEST","ordinal":"3"}
                ]
            }]
        }]
    })
    .to_string()
}

fn model_json() -> String {
    json!({
        "version": "2.0",
        "_links": {"self": {"href": "/mdr/sdtm/2-0"}},
        "classes": [{"name":"Special-Purpose","ordinal":"1"}],
        "datasets": []
    })
    .to_string()
}

fn ct_package() -> String {
    json!({
        "version":"2025-03-28",
        "codelists":[{
            "conceptId":"C1",
            "submissionValue":"TEST",
            "terms":[{"conceptId":"T1","submissionValue":"A"}]
        }]
    })
    .to_string()
}

fn rule_yaml() -> String {
    "Authorities:\n  - Organization: CDISC\n    Standards:\n      - Name: SDTMIG\n        Version: '3.4'\n\
     Core:\n  Id: CORE-900001\n  Status: Published\n  Version: '1'\n\
     Description: update-cache fixture\n\
     Executability: Fully Executable\n\
     Check:\n  all:\n    - name: DITEST\n      operator: greater_than\n      value: 0\n\
     Outcome:\n  Message: non-positive value\n  Output Variables: [DITEST]\n\
     Rule Type: Record Data\n\
     Scope:\n  Classes:\n    Include: [FINDINGS]\n  Domains:\n    Include: [DI]\n\
     Sensitivity: Record\n"
        .to_string()
}

fn official_rule_object() -> Value {
    json!({
        "Authorities": [{
            "Organization": "CDISC",
            "Standards": [{"Name": "SDTMIG", "Version": "3.4"}]
        }],
        "Core": {"Id": "CORE-900001", "Status": "Published", "Version": "1"},
        "Description": "official object fixture",
        "Executability": "Fully Executable",
        "Rule Type": "Record Data",
        "Sensitivity": "Record",
        "Scope": {
            "Classes": {"Include": ["FINDINGS"]},
            "Domains": {"Include": ["DI"]}
        },
        "Check": {
            "all": [{"name": "DITEST", "operator": "equal_to", "value": -1}]
        },
        "Outcome": {"Message": "non-positive value", "Output Variables": ["DITEST"]}
    })
}

fn valid_routes() -> BTreeMap<String, (u16, String)> {
    let rules = json!([{"id":"CORE-900001","yaml":rule_yaml()}]).to_string();
    let ct_catalog = json!({
        "_links": {"packages": [
            {"href":"/mdr/ct/packages/sdtmct-2025-03-28"},
            {"href":"/mdr/ct/packages/sdtmct-2025-03-28"},
            {"href":"/mdr/ct/packages/sdtmct-2024-09-27"}
        ]}
    })
    .to_string();
    BTreeMap::from([
        ("/api/mdr/sdtmig/3-4".to_string(), (200, primary_ig("3.4"))),
        ("/api/mdr/sdtm/2-0".to_string(), (200, model_json())),
        ("/api/mdr/sdtmig-md/1-1".to_string(), (200, additional_ig())),
        (
            "/api/mdr/ct/packages/sdtmct-2025-03-28".to_string(),
            (200, ct_package()),
        ),
        ("/api/mdr/ct/packages".to_string(), (200, ct_catalog)),
        ("/api/mdr/rules/sdtmig/3-4".to_string(), (200, rules)),
        (
            "/api/tables/cg_taugs.json".to_string(),
            (200, json!([{"fda_guides":"Oncology"}]).to_string()),
        ),
        (
            "/api/tables/fda.json".to_string(),
            (
                200,
                json!([{"use":"submission","standard":"SDTM","fda_centers":"CDER","exchange_format":"XPT","sdo":"CDISC","property":"SDTM","property_version":"3.4"}]).to_string(),
            ),
        ),
    ])
}

fn update_args(cache: &Path, base_url: &str, apikey: bool) -> Vec<String> {
    let mut args = vec![
        "update-cache".to_string(),
        "--cache-path".to_string(),
        cache.display().to_string(),
        "-s".to_string(),
        "sdtmig".to_string(),
        "-v".to_string(),
        "3.4".to_string(),
        "--additional-ig".to_string(),
        "sdtmig-md:1-1".to_string(),
        "-ct".to_string(),
        "sdtmct-2025-03-28".to_string(),
        "--reference-table".to_string(),
        format!("cg_taugs={base_url}/tables/cg_taugs.json"),
        "--reference-table".to_string(),
        format!("fda_submission_standards={base_url}/tables/fda.json"),
        "--api-base-url".to_string(),
        base_url.to_string(),
    ];
    if apikey {
        args.push("--apikey".to_string());
        args.push(SECRET.to_string());
    }
    args
}

fn update_output(cache: &Path, server: &MockServer, use_flag: bool) -> Output {
    let mut cmd = command();
    cmd.args(update_args(cache, &server.base_url, use_flag));
    if use_flag {
        cmd.env_remove("CDISC_LIBRARY_API_KEY");
    } else {
        cmd.env("CDISC_LIBRARY_API_KEY", SECRET);
    }
    cmd.output().unwrap()
}

fn recursive_files(root: &Path) -> Vec<PathBuf> {
    fn walk(path: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(path).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, out);
            } else {
                out.push(path);
            }
        }
    }
    let mut files = Vec::new();
    if root.exists() {
        walk(root, &mut files);
    }
    files.sort();
    files
}

fn assert_secret_absent(cache: &Path, stdout: &str, stderr: &str) {
    assert!(!stdout.contains(SECRET), "stdout leaked API key");
    assert!(!stderr.contains(SECRET), "stderr leaked API key");
    for file in recursive_files(cache) {
        let bytes = std::fs::read(&file).unwrap();
        assert!(
            !String::from_utf8_lossy(&bytes).contains(SECRET),
            "{} leaked API key",
            file.display()
        );
    }
}

fn dataset_json(name: &str, columns: &[(&str, &str)], rows: Vec<Vec<Value>>) -> Vec<u8> {
    let columns: Vec<Value> = columns
        .iter()
        .map(|(name, data_type)| {
            json!({"itemOID":format!("IT.{name}"),"name":name,"dataType":data_type})
        })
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

const MULTI_IG_DEFINE_XML: &str = r#"<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
<Study OID="S1"><MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
<def:Standards>
  <def:Standard OID="STD.1" Name="STDTMIG" Type="IG" Version="3.4"/>
  <def:Standard OID="STD.2" Name="SDTMIG-MD" Type="IG" Version="1.1"/>
</def:Standards>
<ItemGroupDef OID="IG.DM" Name="DM" def:StandardOID="STD.1"/>
<ItemGroupDef OID="IG.DI" Name="DI" def:StandardOID="STD.2"/>
</MetaDataVersion></Study></ODM>"#;

fn write_offline_submission(dir: &TestDir) -> (PathBuf, PathBuf, PathBuf) {
    let dm = dir.write(
        "submission/dm.json",
        dataset_json(
            "DM",
            &[("STUDYID", "string"), ("DOMAIN", "string")],
            vec![vec![json!("S1"), json!("DM")]],
        ),
    );
    let di = dir.write(
        "submission/di.json",
        dataset_json(
            "DI",
            &[
                ("STUDYID", "string"),
                ("DOMAIN", "string"),
                ("DITEST", "double"),
            ],
            vec![vec![json!("S1"), json!("DI"), json!(-1.0)]],
        ),
    );
    let define = dir.write("define.xml", MULTI_IG_DEFINE_XML);
    (dm, di, define)
}

fn validate_offline(cache: &Path, files: &TestDir) -> Output {
    let (dm, di, define) = write_offline_submission(files);
    let report = files.path().join("report.json");
    let output = command()
        .args([
            "validate",
            "--cache",
            cache.to_str().unwrap(),
            "-s",
            "sdtmig",
            "-v",
            "3.4",
            "-dp",
            dm.to_str().unwrap(),
            "-dp",
            di.to_str().unwrap(),
            "-dxp",
            define.to_str().unwrap(),
            "-r",
            "CORE-900001",
            "-o",
            report.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    output
}

#[test]
fn update_cache_help_is_available() {
    let options = UpdateCacheOptions {
        api_key: Some(SECRET.to_string()),
        ..UpdateCacheOptions::default()
    };
    let debug = format!("{options:?}");
    assert!(debug.contains("[REDACTED]"));
    assert!(!debug.contains(SECRET));

    let output = command()
        .args(["update-cache", "--help"])
        .env("CDISC_LIBRARY_API_KEY", SECRET)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(!text.contains(SECRET), "help leaked API key:\n{text}");
    for expected in [
        "--cache-path",
        "--apikey",
        "--additional-ig",
        "--controlled-terminology-package",
        "--rules-url",
        "--rules-dir",
        "--reference-table",
        "--api-base-url",
    ] {
        assert!(text.contains(expected), "missing {expected}:\n{text}");
    }
}

#[test]
fn update_cache_end_to_end_is_secret_safe_and_validates_offline() {
    let server = MockServer::new(valid_routes());
    let cache = TestDir::new("cache");
    let cache_path = cache.path().join("catalog");

    let first = update_output(&cache_path, &server, false);
    assert!(
        first.status.success(),
        "env update failed: {}",
        stderr(&first)
    );
    let summary: Value = serde_json::from_str(&stdout(&first)).unwrap();
    assert_eq!(summary["standards"], 2);
    assert_eq!(summary["rules"], 1);
    assert_eq!(summary["ct_packages"], 1);
    assert_eq!(summary["ct_catalog"], true);
    assert_eq!(summary["reference_tables"], 2);
    assert_secret_absent(&cache_path, &stdout(&first), &stderr(&first));

    let second = update_output(&cache_path, &server, true);
    assert!(
        second.status.success(),
        "flag update failed: {}",
        stderr(&second)
    );
    assert_secret_absent(&cache_path, &stdout(&second), &stderr(&second));

    let recorded = server.recorded();
    for path in [
        "/api/mdr/sdtmig/3-4",
        "/api/mdr/sdtm/2-0",
        "/api/mdr/sdtmig-md/1-1",
        "/api/mdr/ct/packages/sdtmct-2025-03-28",
        "/api/mdr/ct/packages",
        "/api/mdr/rules/sdtmig/3-4",
        "/api/tables/cg_taugs.json",
        "/api/tables/fda.json",
    ] {
        assert!(
            recorded.iter().any(|request| request.path == path),
            "server did not receive {path}: {recorded:?}"
        );
    }
    assert!(
        recorded
            .iter()
            .any(|request| request.api_key.as_deref() == Some(SECRET)),
        "api-key header was not received: {recorded:?}"
    );

    let index: Value =
        serde_json::from_str(&std::fs::read_to_string(cache_path.join("index.json")).unwrap())
            .unwrap();
    assert_eq!(index["standards"].as_array().unwrap().len(), 2);
    assert!(index["rules"]["CORE-900001"]["path"].is_string());
    assert!(index["ct_packages"]["sdtmct-2025-03-28"]["path"].is_string());
    assert_eq!(
        serde_json::from_str::<Vec<String>>(
            &std::fs::read_to_string(
                cache_path.join(index["ct_catalog"]["path"].as_str().unwrap())
            )
            .unwrap()
        )
        .unwrap(),
        vec![
            "sdtmct-2024-09-27".to_string(),
            "sdtmct-2025-03-28".to_string()
        ]
    );

    drop(server);
    let files = TestDir::new("offline-files");
    let validation = validate_offline(&cache_path, &files);
    assert!(
        validation.status.success(),
        "offline validate failed\nstdout:{}\nstderr:{}",
        stdout(&validation),
        stderr(&validation)
    );
    let report: Value =
        serde_json::from_slice(&std::fs::read(files.path().join("report.json")).unwrap()).unwrap();
    let rule = report["Rules_Report"]
        .as_array()
        .unwrap()
        .iter()
        .find(|rule| rule["core_id"] == "CORE-900001")
        .expect("updated rule report");
    assert_eq!(rule["status"], "SUCCESS", "{rule}");
    assert!(rule["diagnostic"].is_null(), "{rule}");
    assert!(
        rule["dataset_diagnostics"].as_array().unwrap().is_empty(),
        "rule did not evaluate successfully offline: {rule}"
    );
}

#[test]
fn official_cdisc_rules_object_updates_cache_and_executes_offline() {
    let mut routes = valid_routes();
    routes.insert(
        "/api/mdr/rules/sdtmig/3-4".to_string(),
        (
            200,
            json!({"rules": {"CORE-900001": official_rule_object()}}).to_string(),
        ),
    );
    let server = MockServer::new(routes);
    let cache = TestDir::new("official-rules-cache");
    let cache_path = cache.path().join("catalog");
    let output = update_output(&cache_path, &server, true);
    assert!(output.status.success(), "{}", stderr(&output));

    let index: Value =
        serde_json::from_str(&std::fs::read_to_string(cache_path.join("index.json")).unwrap())
            .unwrap();
    let rule_path = index["rules"]["CORE-900001"]["path"].as_str().unwrap();
    let stored = std::fs::read_to_string(cache_path.join(rule_path)).unwrap();
    assert!(
        stored.contains(r#""Core""#),
        "stored rule is not object YAML: {stored}"
    );
    assert!(stored.contains(r#""Id": "CORE-900001""#), "{stored}");

    drop(server);
    let files = TestDir::new("official-rules-offline");
    let validation = validate_offline(&cache_path, &files);
    assert!(
        validation.status.success(),
        "offline validate failed
stdout:{}
stderr:{}",
        stdout(&validation),
        stderr(&validation)
    );
    let report: Value =
        serde_json::from_slice(&std::fs::read(files.path().join("report.json")).unwrap()).unwrap();
    let rule = report["Rules_Report"]
        .as_array()
        .unwrap()
        .iter()
        .find(|rule| rule["core_id"] == "CORE-900001")
        .expect("official object rule report");
    assert_eq!(rule["status"], "ISSUE REPORTED", "{rule}");
    let details = report["Issue_Details"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|detail| detail["core_id"] == "CORE-900001" && detail["dataset"] == "DI")
        .count();
    assert_eq!(
        details, 1,
        "official object rule did not produce the expected finding: {rule}"
    );
}

#[test]
fn completed_update_retains_prior_hashed_rule_for_concurrent_snapshot() {
    let server = MockServer::new(valid_routes());
    let cache = TestDir::new("snapshot-cache");
    let cache_path = cache.path().join("catalog");
    let first = update_output(&cache_path, &server, true);
    assert!(first.status.success(), "{}", stderr(&first));

    // Simulate a concurrent validator that resolved index.json before the update.
    let old_index = CatalogIndex::load(&cache_path).unwrap();
    let old_rule_path = old_index.rules["CORE-900001"].path.clone();

    let rule_v2 = rule_yaml().replace("update-cache fixture", "update-cache fixture v2");
    server.set_route(
        "/api/mdr/rules/sdtmig/3-4",
        200,
        json!([{"id":"CORE-900001","yaml":rule_v2}]).to_string(),
    );
    let second = update_output(&cache_path, &server, true);
    assert!(second.status.success(), "{}", stderr(&second));

    let new_index = CatalogIndex::load(&cache_path).unwrap();
    let new_rule_path = new_index.rules["CORE-900001"].path.clone();
    assert_ne!(old_rule_path, new_rule_path);
    let old_asset = CatalogIndex::asset_path(&cache_path, &old_rule_path).unwrap();
    let new_asset = CatalogIndex::asset_path(&cache_path, &new_rule_path).unwrap();
    assert!(
        old_asset.is_file(),
        "old snapshot asset missing: {old_asset:?}"
    );
    assert!(new_asset.is_file(), "new asset missing: {new_asset:?}");

    let old_yaml = std::fs::read_to_string(&old_asset).unwrap();
    assert!(
        old_yaml.contains(
            "update-cache fixture
"
        ),
        "{old_yaml}"
    );
    extract_rule_metadata_from_yaml(&old_yaml).unwrap();
    let report =
        core_rs::evaluate_rule_on_submission(&old_yaml, &[], &core_rs::Budget::default(), |_| {
            Ok::<_, std::convert::Infallible>(None)
        })
        .unwrap_or_else(|never| match never {});
    assert_ne!(report.status(), core_rs::ExecutionStatus::Error);
    let new_yaml = std::fs::read_to_string(&new_asset).unwrap();
    assert!(new_yaml.contains("update-cache fixture v2"), "{new_yaml}");
}

#[test]
fn rules_dir_local_tables_and_no_ct_catalog_merge_existing_cache_entries() {
    let mut routes = BTreeMap::new();
    routes.insert("/api/mdr/sdtmig/3-4".to_string(), (200, primary_ig("3.4")));
    routes.insert("/api/mdr/sdtm/2-0".to_string(), (200, model_json()));
    let server = MockServer::new(routes);
    let external = MockServer::new(BTreeMap::from([(
        "/api/table.json".to_string(),
        (200, json!([{"remote": true}]).to_string()),
    )]));
    let cache = TestDir::new("merge-cache");
    let cache_path = cache.path().join("catalog");
    cache.write(
        "catalog/ct/old.json",
        ct_package().replace("2025-03-28", "2000-01-01"),
    );
    cache.write(
        "catalog/index.json",
        serde_json::to_string_pretty(&json!({
            "schema_version": 1,
            "ct_packages": {
                "sdtmct-2000-01-01": {"path":"ct/old.json"}
            },
            "reference_tables": {
                "legacy_table": {"path":"tables/legacy.json"}
            }
        }))
        .unwrap(),
    );
    let inputs = TestDir::new("local-update-inputs");
    inputs.write("rules/nested/local.yml", rule_yaml());
    let table = inputs.write("tables/local.json", json!([{"key":"value"}]).to_string());

    let output = command()
        .args([
            "update-cache",
            "-c",
            cache_path.to_str().unwrap(),
            "--apikey",
            SECRET,
            "-s",
            "sdtmig",
            "-v",
            "3-4",
            "--no-ct-catalog",
            "--rules-dir",
            inputs.path().join("rules").to_str().unwrap(),
            "--reference-table",
            &format!("local_table={}", table.display()),
            "--reference-table",
            &format!("remote_table={}/table.json", external.base_url),
            "--api-base-url",
            &server.base_url,
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    assert_secret_absent(&cache_path, &stdout(&output), &stderr(&output));
    let summary: Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(summary["ct_catalog"], false);
    assert_eq!(summary["rules"], 1);
    assert_eq!(summary["reference_tables"], 2);
    let index: Value =
        serde_json::from_str(&std::fs::read_to_string(cache_path.join("index.json")).unwrap())
            .unwrap();
    assert!(index["ct_packages"]["sdtmct-2000-01-01"].is_object());
    assert!(index["reference_tables"]["legacy_table"].is_object());
    assert!(index["reference_tables"]["local_table"].is_object());
    let rule_path = index["rules"]["CORE-900001"]["path"].as_str().unwrap();
    assert!(rule_path.starts_with("rules/CORE-900001."), "{rule_path}");
    assert!(rule_path.ends_with(".yaml"), "{rule_path}");
    assert!(cache_path.join(rule_path).is_file());
    assert!(
        server
            .recorded()
            .iter()
            .all(|request| request.path != "/api/mdr/ct/packages"),
        "--no-ct-catalog still fetched the CT catalog"
    );
    assert!(
        external
            .recorded()
            .iter()
            .all(|request| request.api_key.is_none()),
        "API key was sent to a non-API reference-table host: {:?}",
        external.recorded()
    );
}

#[test]
fn tig_update_uses_integrated_endpoint_and_records_substandard() {
    let tig = json!({
        "version":"1.0",
        "_links":{"self":{"href":"/mdr/integrated/tig/1-0/sdtm"}},
        "classes":[{"name":"Special-Purpose","ordinal":"1","datasets":[]}]
    })
    .to_string();
    let server = MockServer::new(BTreeMap::from([
        ("/api/mdr/integrated/tig/1-0/sdtm".to_string(), (200, tig)),
        (
            "/api/mdr/rules/tig/1-0".to_string(),
            (200, "[]".to_string()),
        ),
    ]));
    let cache = TestDir::new("tig-cache");
    let output = command()
        .args([
            "update-cache",
            "-c",
            cache.path().to_str().unwrap(),
            "--apikey",
            SECRET,
            "-s",
            "tig",
            "-v",
            "1.0",
            "-ss",
            "sdtm",
            "--no-ct-catalog",
            "--api-base-url",
            &server.base_url,
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    let index: Value =
        serde_json::from_str(&std::fs::read_to_string(cache.path().join("index.json")).unwrap())
            .unwrap();
    assert_eq!(index["standards"][0]["standard"], "tig");
    assert_eq!(index["standards"][0]["substandard"], "sdtm");
    let ig_path = index["standards"][0]["ig_path"].as_str().unwrap();
    assert!(ig_path.starts_with("library/tig/1-0/sdtm/ig."), "{ig_path}");
    assert!(ig_path.ends_with(".json"), "{ig_path}");
    assert!(cache.path().join(ig_path).is_file());
}

#[test]
fn substandard_is_rejected_for_non_tig_updates() {
    let cache = TestDir::new("non-tig-substandard");
    let output = command()
        .args([
            "update-cache",
            "-c",
            cache.path().to_str().unwrap(),
            "-s",
            "sdtmig",
            "-v",
            "3.4",
            "-ss",
            "sdtm",
            "--no-ct-catalog",
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(stderr(&output).contains("substandard is only valid for TIG"));
    assert!(!cache.path().join("index.json").exists());
}

#[test]
fn update_failures_preserve_existing_cache_and_never_print_secret() {
    let server = MockServer::new(valid_routes());
    let cache = TestDir::new("failure-cache");
    let cache_path = cache.path().join("catalog");
    let initial = update_output(&cache_path, &server, true);
    assert!(
        initial.status.success(),
        "initial update failed: {}",
        stderr(&initial)
    );
    let original_index = std::fs::read(cache_path.join("index.json")).unwrap();

    // Malformed rule YAML no longer belongs here: per-rule YAML problems
    // are non-fatal warnings now, so the scenarios keep only the failures
    // that must stay atomic.
    let scenarios: [(&str, u16, String, &str); 3] = [
        (
            "/api/mdr/sdtmig/3-4",
            500,
            "{\"error\":\"server\"}".to_string(),
            "HTTP 500",
        ),
        (
            "/api/mdr/sdtmig/3-4",
            200,
            "{not json".to_string(),
            "malformed IG JSON",
        ),
        (
            "/api/mdr/sdtmig/3-4",
            200,
            primary_ig("3.2"),
            "IG version mismatch",
        ),
    ];

    for (path, status, body, label) in scenarios {
        let original = valid_routes().remove(path).unwrap();
        server.set_route(path, status, body);
        let output = update_output(&cache_path, &server, true);
        assert!(
            !output.status.success(),
            "{label} unexpectedly succeeded\nstdout:{}",
            stdout(&output)
        );
        assert!(
            !stderr(&output).contains(SECRET),
            "{label} stderr leaked the API key: {}",
            stderr(&output)
        );
        assert_eq!(
            std::fs::read(cache_path.join("index.json")).unwrap(),
            original_index,
            "{label} changed index.json"
        );
        server.set_route(path, original.0, original.1);
    }

    drop(server);
    let files = TestDir::new("failure-offline-files");
    let validation = validate_offline(&cache_path, &files);
    assert!(
        validation.status.success(),
        "offline validate after failures\nstdout:{}\nstderr:{}",
        stdout(&validation),
        stderr(&validation)
    );
}

/// A rule with a valid document shape but an engine-level definition error
/// (unknown operator) is cataloged with a warning instead of aborting the
/// update; malformed YAML still fails atomically.
#[test]
fn engine_error_rules_are_cataloged_with_warnings_malformed_yaml_skipped() {
    let routes = BTreeMap::from([
        ("/api/mdr/sdtmig/3-4".to_string(), (200, primary_ig("3.4"))),
        ("/api/mdr/sdtm/2-0".to_string(), (200, model_json())),
    ]);
    let server = MockServer::new(routes);
    let inputs = TestDir::new("warning-rules-inputs");
    inputs.write("rules/good.yml", rule_yaml());
    let engine_error_rule = rule_yaml()
        .replace("operator: greater_than", "operator: no_such_operator")
        .replace("CORE-900001", "CORE-900002");
    inputs.write("rules/bad-operator.yml", engine_error_rule);

    let cache = TestDir::new("warning-cache");
    let output = command()
        .args([
            "update-cache",
            "-c",
            cache.path().to_str().unwrap(),
            "--apikey",
            SECRET,
            "-s",
            "sdtmig",
            "-v",
            "3-4",
            "--no-ct-catalog",
            "--rules-dir",
            inputs.path().join("rules").to_str().unwrap(),
            "--api-base-url",
            &server.base_url,
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    assert_secret_absent(cache.path(), &stdout(&output), &stderr(&output));
    let summary: Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(summary["rules"], 2, "both rules cataloged: {summary}");
    let warnings = summary["warnings"]
        .as_array()
        .expect("warnings array present");
    assert_eq!(warnings.len(), 1, "warnings: {warnings:?}");
    assert_eq!(warnings[0]["kind"], "rule");
    assert_eq!(warnings[0]["id"], "CORE-900002");
    assert_eq!(warnings[0]["code"], "rule_evaluation_error");
    let index: Value =
        serde_json::from_str(&std::fs::read_to_string(cache.path().join("index.json")).unwrap())
            .unwrap();
    assert!(index["rules"]["CORE-900001"].is_object());
    assert!(index["rules"]["CORE-900002"].is_object());

    // Malformed YAML is now skipped with a warning: the valid rules are
    // still cataloged and the update succeeds.
    let inputs2 = TestDir::new("malformed-rules-inputs");
    inputs2.write("rules/good.yml", rule_yaml());
    inputs2.write("rules/broken.yml", "Core: [broken");
    let cache2 = TestDir::new("malformed-cache");
    let output = command()
        .args([
            "update-cache",
            "-c",
            cache2.path().to_str().unwrap(),
            "--apikey",
            SECRET,
            "-s",
            "sdtmig",
            "-v",
            "3-4",
            "--no-ct-catalog",
            "--rules-dir",
            inputs2.path().join("rules").to_str().unwrap(),
            "--api-base-url",
            &server.base_url,
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "malformed YAML is skipped, not fatal: {}",
        stderr(&output)
    );
    let summary: Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(
        summary["rules"], 1,
        "only the valid rule cataloged: {summary}"
    );
    let warnings = summary["warnings"].as_array().unwrap();
    let malformed: Vec<&Value> = warnings
        .iter()
        .filter(|warning| warning["code"] == "invalid_rule_yaml")
        .collect();
    assert_eq!(malformed.len(), 1, "{warnings:?}");
    assert!(
        malformed[0]["origin"]
            .as_str()
            .unwrap()
            .contains("broken.yml")
    );
    let index: Value =
        serde_json::from_str(&std::fs::read_to_string(cache2.path().join("index.json")).unwrap())
            .unwrap();
    assert!(index["rules"]["CORE-900001"].is_object());
    assert_eq!(index["rules"].as_object().unwrap().len(), 1);
    assert_secret_absent(cache2.path(), &stdout(&output), &stderr(&output));
}
