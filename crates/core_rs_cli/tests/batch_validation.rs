use core_rs::{CheckOutcome, ExecutionStatus};
use core_rs_cli::{
    BatchValidationError, BatchValidationRequest, LoadedReferences, ReferenceRequest, RuleFormat,
    RuleSelectionRequest, SelectedRule, TableCachePolicy, evaluate_rules_on_inventory,
    load_references, run_batch_validation,
};
use core_rs_io::{DatasetReadOptions, SubmissionInput, SubmissionInventory};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_TEMP: AtomicUsize = AtomicUsize::new(0);

struct TestDir(PathBuf);
impl TestDir {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "core-rs-cli-t05-{}-{tag}-{}",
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

fn write_dataset_json(
    dir: &TestDir,
    file: &str,
    name: &str,
    columns: &[(&str, &str)],
    rows: Vec<Vec<Value>>,
) -> PathBuf {
    dir.write(file, dataset_json(name, columns, rows))
}

fn inventory_for(paths: &[PathBuf]) -> SubmissionInventory {
    SubmissionInventory::load(&SubmissionInput::DatasetPaths(paths.to_vec())).unwrap()
}

fn leaf_check(column: &str, operator: &str, value: &str, literal: bool) -> String {
    let literal = if literal {
        "      value_is_literal: true\n"
    } else {
        ""
    };
    format!("    - name: {column}\n      operator: {operator}\n      value: {value}\n{literal}")
}

fn cdisc_record_rule(
    id: &str,
    domain: &str,
    leaf: &str,
    operations: &str,
    include_outcome: bool,
) -> String {
    format!(
        "Authorities:\n  - Organization: CDISC\n    Standards:\n      - Name: SDTMIG\n        Version: '3.4'\n\
         Core:\n  Id: {id}\n  Status: Published\n  Version: '1'\n\
         Description: batch fixture\n\
         Executability: Fully Executable\n\
         Check:\n  all:\n{leaf}\
         {operations}\
         {outcome}\
         Rule Type: Record Data\n\
         Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [{domain}]\n\
         Sensitivity: Record\n",
        outcome = if include_outcome {
            format!("Outcome:\n  Message: {id} failed\n  Output Variables: [TESTVAL]\n")
        } else {
            String::new()
        }
    )
}

fn write_batch_rule_catalog(dir: &TestDir, rules: &[(&str, String)]) {
    let mut index_rules = serde_json::Map::new();
    for (ordinal, (id, yaml)) in rules.iter().enumerate() {
        let relative = format!("rules/{ordinal}.yml");
        dir.write(&relative, yaml);
        index_rules.insert(
            (*id).to_string(),
            json!({
                "path": relative,
                "authorities": [{"organization":"CDISC","standard":"SDTMIG","version":"3.4"}]
            }),
        );
    }
    dir.write(
        "index.json",
        serde_json::to_string_pretty(&json!({
            "schema_version": 1,
            "rules": index_rules
        }))
        .unwrap(),
    );
}

fn selected_rule(id: &str, yaml: String, format: RuleFormat) -> SelectedRule {
    SelectedRule {
        id: id.to_string(),
        yaml,
        path: PathBuf::from(format!("{id}.yml")),
        local: true,
        format,
        source: None,
    }
}

fn empty_references() -> LoadedReferences {
    LoadedReferences {
        reference_data: core_rs::ReferenceData::new(),
        provenance: Default::default(),
        diagnostics: vec![],
    }
}

fn report_signature(
    report: &core_rs::SubmissionReport,
) -> Vec<(
    ExecutionStatus,
    Option<CheckOutcome>,
    Vec<usize>,
    Vec<String>,
)> {
    report
        .reports()
        .iter()
        .map(|dataset| {
            (
                dataset.status(),
                dataset.outcome(),
                dataset
                    .record_findings()
                    .iter()
                    .map(|finding| finding.origin().global_row)
                    .collect(),
                dataset
                    .record_findings()
                    .iter()
                    .flat_map(|finding| {
                        finding
                            .values()
                            .iter()
                            .map(|value| format!("{}={:?}", value.name(), value.value()))
                            .collect::<Vec<_>>()
                    })
                    .collect(),
            )
        })
        .collect()
}

#[test]
fn mixed_batch_preserves_order_provenance_and_continues_across_rule_outcomes() {
    let files = TestDir::new("mixed");
    let columns = [
        ("DOMAIN", "string"),
        ("TESTVAL", "string"),
        ("TSVCDREF", "string"),
        ("TSVCDVER", "string"),
    ];
    let lb = write_dataset_json(
        &files,
        "submission/lb.json",
        "LB",
        &columns,
        vec![
            vec![json!("LB"), json!("0"), json!("CDISC"), json!("2024-09-27")],
            vec![json!("LB"), json!("1"), json!("CDISC"), json!("2024-09-27")],
        ],
    );
    let ae = write_dataset_json(
        &files,
        "submission/ae.json",
        "AE",
        &columns,
        vec![vec![
            json!("AE"),
            json!("1"),
            json!("CDISC"),
            json!("2024-09-27"),
        ]],
    );

    let pass = cdisc_record_rule(
        "CORE-100001",
        "LB",
        &leaf_check("TESTVAL", "equal_to", "'NO'", true),
        "",
        true,
    );
    let fail = cdisc_record_rule(
        "CORE-100002",
        "LB",
        &leaf_check("TESTVAL", "equal_to", "'0'", true),
        "",
        true,
    );
    let skip = cdisc_record_rule(
        "CORE-100003",
        "AE",
        &leaf_check("TESTVAL", "equal_to", "'0'", true),
        "",
        true,
    );
    let unsupported = cdisc_record_rule(
        "CORE-100004",
        "LB",
        &leaf_check("TESTVAL", "conformant_value_data_type", "'0'", true),
        "",
        true,
    );
    let incomplete_leaf =
        "    - name: TSVCDVER\n      operator: is_not_contained_by\n      value: $valid_dates\n";
    let incomplete = cdisc_record_rule(
        "CORE-100005",
        "LB",
        incomplete_leaf,
        "Operations:\n  - ct_package_types: [SDTM]\n    id: $valid_dates\n    operator: valid_codelist_dates\n",
        true,
    );
    let definition_error = cdisc_record_rule(
        "CORE-100006",
        "LB",
        &leaf_check("TESTVAL", "equal_to", "'0'", true),
        "",
        false,
    );
    let catalog = TestDir::new("mixed-catalog");
    write_batch_rule_catalog(
        &catalog,
        &[
            ("CORE-100001", pass),
            ("CORE-100002", fail),
            ("CORE-100003", skip),
            ("CORE-100004", unsupported),
            ("CORE-100005", incomplete),
            ("CORE-100006", definition_error),
        ],
    );
    let custom = files.write(
        "rules/custom.yml",
        "Check:\n  all:\n    - {name: TESTVAL, operator: equal_to, value: '1', value_is_literal: true}\nOutcome:\n  Message: custom failed\n",
    );

    let result = run_batch_validation(&BatchValidationRequest {
        submission: SubmissionInput::DatasetPaths(vec![lb.clone(), ae.clone()]),
        rules: RuleSelectionRequest {
            catalog_dir: Some(catalog.path().to_path_buf()),
            standard: Some("sdtmig".into()),
            version: Some("3-4".into()),
            local_rules: vec![custom],
            format: RuleFormat::Custom,
            ..RuleSelectionRequest::default()
        },
        references: ReferenceRequest::default(),
        budget: core_rs::Budget::default(),
        table_cache: TableCachePolicy::SharedAcrossRun,
        read_options: DatasetReadOptions::default(),
        skip_invalid_datasets: false,
    })
    .unwrap();

    assert_eq!(
        result
            .datasets
            .iter()
            .map(|dataset| dataset.id.as_str())
            .collect::<Vec<_>>(),
        ["LB", "AE"]
    );
    assert_eq!(result.datasets[0].file_name, "lb.json");
    assert_eq!(result.datasets[0].path, lb);
    assert_eq!(result.datasets[0].row_count, 2);
    assert_eq!(result.datasets[1].file_name, "ae.json");
    assert_eq!(result.rules.len(), 7);
    assert_eq!(
        result
            .rules
            .iter()
            .map(|rule| rule.rule_id.as_str())
            .collect::<Vec<_>>(),
        [
            "CORE-100001",
            "CORE-100002",
            "CORE-100003",
            "CORE-100004",
            "CORE-100005",
            "CORE-100006",
            "local:custom"
        ]
    );

    let lb_report = |index: usize| {
        result.rules[index]
            .report
            .reports()
            .iter()
            .find(|report| report.dataset_id() == "LB")
            .unwrap()
    };
    assert_eq!(lb_report(0).outcome(), Some(CheckOutcome::Pass));
    assert_eq!(lb_report(1).outcome(), Some(CheckOutcome::Fail));
    let finding = &lb_report(1).record_findings()[0];
    assert_eq!(finding.dataset_id(), "LB");
    assert_eq!(finding.origin().global_row, 0);
    assert_eq!(finding.origin().global_row + 1, 1);
    assert_eq!(lb_report(2).outcome(), Some(CheckOutcome::Skip));
    assert_eq!(lb_report(2).diagnostic().unwrap().code, "out_of_scope");
    assert_eq!(
        result.rules[3].report.status(),
        ExecutionStatus::Unsupported
    );
    assert_eq!(lb_report(4).status(), ExecutionStatus::Incomplete);
    assert_eq!(result.rules[5].report.status(), ExecutionStatus::Error);
    assert_eq!(result.rules[6].format, RuleFormat::Custom);
    assert!(result.rules[6].local);
    assert!(
        result.rules[6]
            .report
            .reports()
            .iter()
            .any(|report| report.outcome() == Some(CheckOutcome::Fail))
    );
    assert!(result.metrics.retained_arrow_bytes > 0);
}

#[test]
fn per_rule_eager_inventory_counts_no_disk_decode_while_serving_table_loads() {
    let files = TestDir::new("per-rule-eager-metrics");
    let lb = write_dataset_json(
        &files,
        "lb.json",
        "LB",
        &[("DOMAIN", "string"), ("TESTVAL", "string")],
        vec![vec![json!("LB"), json!("0")]],
    );
    let inventory = inventory_for(&[lb]);
    let yaml = cdisc_record_rule(
        "CORE-200010",
        "LB",
        &leaf_check("TESTVAL", "equal_to", "'0'", true),
        "",
        true,
    );
    let rules = vec![selected_rule("CORE-200010", yaml, RuleFormat::Cdisc)];

    let result = evaluate_rules_on_inventory(
        &inventory,
        &rules,
        &empty_references(),
        &core_rs::Budget::default(),
        TableCachePolicy::PerRule,
    )
    .unwrap();

    assert_eq!(result.metrics.datasets_decoded, 0);
    assert!(
        result.metrics.table_loads_served > 0,
        "{:?}",
        result.metrics
    );
}

#[test]
fn corrupt_submission_file_is_a_fatal_submission_error() {
    let files = TestDir::new("corrupt");
    let bad = files.write("bad.json", "{not dataset json");
    let rule = files.write(
        "rule.yml",
        cdisc_record_rule(
            "CORE-200010",
            "DM",
            &leaf_check("TESTVAL", "equal_to", "'0'", true),
            "",
            true,
        ),
    );
    let error = run_batch_validation(&BatchValidationRequest {
        submission: SubmissionInput::DatasetPaths(vec![bad]),
        rules: RuleSelectionRequest {
            local_rules: vec![rule],
            ..RuleSelectionRequest::default()
        },
        references: ReferenceRequest::default(),
        budget: core_rs::Budget::default(),
        table_cache: TableCachePolicy::SharedAcrossRun,
        read_options: DatasetReadOptions::default(),
        skip_invalid_datasets: false,
    })
    .err()
    .expect("a corrupt submission must fail");
    assert!(
        matches!(error, BatchValidationError::Submission(_)),
        "{error}"
    );
}

#[test]
fn shared_and_per_rule_cache_policies_reuse_or_redecode_tables_with_same_results() {
    let files = TestDir::new("cache-policy");
    let lb = write_dataset_json(
        &files,
        "lb.json",
        "LB",
        &[("DOMAIN", "string"), ("TESTVAL", "string")],
        vec![vec![json!("LB"), json!("0")]],
    );
    let inventory = inventory_for(&[lb]);
    let yaml = cdisc_record_rule(
        "CORE-200001",
        "LB",
        &leaf_check("TESTVAL", "equal_to", "'0'", true),
        "",
        true,
    );
    let rules: Vec<_> = (1..=5)
        .map(|ordinal| {
            selected_rule(
                &format!("CORE-20000{ordinal}"),
                yaml.replace("CORE-200001", &format!("CORE-20000{ordinal}")),
                RuleFormat::Cdisc,
            )
        })
        .collect();
    let references = empty_references();

    let shared = evaluate_rules_on_inventory(
        &inventory,
        &rules,
        &references,
        &core_rs::Budget::default(),
        TableCachePolicy::SharedAcrossRun,
    )
    .unwrap();
    assert_eq!(shared.metrics.datasets_decoded, 0);
    assert!(
        shared.metrics.table_loads_served >= 5,
        "{:?}",
        shared.metrics
    );
    assert!(shared.metrics.retained_arrow_bytes > 0);

    let per_rule = evaluate_rules_on_inventory(
        &inventory,
        &rules,
        &references,
        &core_rs::Budget::default(),
        TableCachePolicy::PerRule,
    )
    .unwrap();
    assert_eq!(
        per_rule.metrics.datasets_decoded, 0,
        "{:?}",
        per_rule.metrics
    );
    assert!(
        per_rule.metrics.table_loads_served >= 5,
        "{:?}",
        per_rule.metrics
    );
    assert!(per_rule.metrics.retained_arrow_bytes > 0);

    let shared_signatures: Vec<_> = shared
        .rules
        .iter()
        .map(|rule| report_signature(&rule.report))
        .collect();
    let per_rule_signatures: Vec<_> = per_rule
        .rules
        .iter()
        .map(|rule| report_signature(&rule.report))
        .collect();
    assert_eq!(shared_signatures, per_rule_signatures);
    assert!(shared_signatures.iter().all(|signature| {
        signature
            .iter()
            .any(|(_, outcome, rows, _)| *outcome == Some(CheckOutcome::Fail) && rows == &vec![0])
    }));
}

#[test]
fn metadata_only_rules_do_not_decode_or_retain_dataset_rows() {
    let files = TestDir::new("metadata-only-metrics");
    let dm = write_dataset_json(
        &files,
        "dm.json",
        "DM",
        &[("DOMAIN", "string"), ("TESTVAL", "string")],
        vec![vec![json!("DM"), json!("0")]],
    );
    let lb = write_dataset_json(
        &files,
        "lb.json",
        "LB",
        &[("DOMAIN", "string"), ("TESTVAL", "string")],
        vec![vec![json!("LB"), json!("1")]],
    );
    let rule = files.write(
        "presence.yml",
        r#"Core:
  Id: CORE-200020
  Version: "1"
  Status: Draft
Description: metadata only
Executability: Fully Executable
Check:
  all:
    - name: DM
      operator: exists
Outcome:
  Message: missing DM
  Output Variables: [DM]
Rule Type: Domain Presence Check
Scope:
  Classes:
    Include: [ALL]
  Domains:
    Include: [DM]
Sensitivity: Dataset
"#,
    );
    let result = run_batch_validation(&BatchValidationRequest {
        submission: SubmissionInput::DatasetPaths(vec![dm, lb]),
        rules: RuleSelectionRequest {
            local_rules: vec![rule],
            ..RuleSelectionRequest::default()
        },
        references: ReferenceRequest::default(),
        budget: core_rs::Budget::default(),
        table_cache: TableCachePolicy::SharedAcrossRun,
        read_options: DatasetReadOptions::default(),
        skip_invalid_datasets: false,
    })
    .unwrap();
    assert_eq!(result.metrics.datasets_decoded, 0);
    assert_eq!(result.metrics.table_loads_served, 0);
    assert_eq!(result.metrics.retained_arrow_bytes, 0);
}

#[test]
fn shared_and_per_rule_metrics_measure_actual_distinct_peak_table_bytes() {
    let files = TestDir::new("cache-memory-metrics");
    let dm = write_dataset_json(
        &files,
        "dm.json",
        "DM",
        &[("DOMAIN", "string"), ("TESTVAL", "string")],
        vec![vec![json!("DM"), json!("0")]],
    );
    let lb = write_dataset_json(
        &files,
        "lb.json",
        "LB",
        &[("DOMAIN", "string"), ("TESTVAL", "string")],
        vec![vec![json!("LB"), json!("1")], vec![json!("LB"), json!("2")]],
    );
    let dm_rule = files.write(
        "dm-rule.yml",
        cdisc_record_rule(
            "CORE-200021",
            "DM",
            &leaf_check("TESTVAL", "equal_to", "'0'", true),
            "",
            true,
        ),
    );
    let lb_rule = files.write(
        "lb-rule.yml",
        cdisc_record_rule(
            "CORE-200022",
            "LB",
            &leaf_check("TESTVAL", "equal_to", "'1'", true),
            "",
            true,
        ),
    );
    let request = |policy| BatchValidationRequest {
        submission: SubmissionInput::DatasetPaths(vec![dm.clone(), lb.clone()]),
        rules: RuleSelectionRequest {
            local_rules: vec![dm_rule.clone(), lb_rule.clone()],
            ..RuleSelectionRequest::default()
        },
        references: ReferenceRequest::default(),
        budget: core_rs::Budget::default(),
        table_cache: policy,
        read_options: DatasetReadOptions::default(),
        skip_invalid_datasets: false,
    };
    let shared = run_batch_validation(&request(TableCachePolicy::SharedAcrossRun)).unwrap();
    let per_rule = run_batch_validation(&request(TableCachePolicy::PerRule)).unwrap();
    let dm_bytes: usize = core_rs_io::read_dataset(&dm)
        .unwrap()
        .batches
        .iter()
        .map(arrow_array::RecordBatch::get_array_memory_size)
        .sum();
    let lb_bytes: usize = core_rs_io::read_dataset(&lb)
        .unwrap()
        .batches
        .iter()
        .map(arrow_array::RecordBatch::get_array_memory_size)
        .sum();
    assert_eq!(shared.metrics.datasets_decoded, 2);
    assert_eq!(shared.metrics.retained_arrow_bytes, dm_bytes + lb_bytes);
    assert_eq!(per_rule.metrics.datasets_decoded, 2);
    assert_eq!(
        per_rule.metrics.retained_arrow_bytes,
        dm_bytes.max(lb_bytes)
    );
    assert!(per_rule.metrics.retained_arrow_bytes > 0);
    assert!(per_rule.metrics.retained_arrow_bytes < dm_bytes + lb_bytes);
}

#[test]
fn invalid_rule_configuration_fails_before_reading_submission_rows() {
    let files = TestDir::new("rule-first");
    let bad = files.write("bad.json", "{not dataset json");
    let catalog = TestDir::new("rule-first-catalog");
    write_batch_rule_catalog(
        &catalog,
        &[(
            "CORE-200030",
            cdisc_record_rule(
                "CORE-200030",
                "DM",
                &leaf_check("TESTVAL", "equal_to", "'0'", true),
                "",
                true,
            ),
        )],
    );
    let error = run_batch_validation(&BatchValidationRequest {
        submission: SubmissionInput::DatasetPaths(vec![bad]),
        rules: RuleSelectionRequest {
            catalog_dir: Some(catalog.path().to_path_buf()),
            standard: Some("sdtmig".into()),
            version: Some("3.4".into()),
            include_rules: vec!["CORE-NO-SUCH".into()],
            ..RuleSelectionRequest::default()
        },
        references: ReferenceRequest::default(),
        budget: core_rs::Budget::default(),
        table_cache: TableCachePolicy::SharedAcrossRun,
        read_options: DatasetReadOptions::default(),
        skip_invalid_datasets: false,
    })
    .err()
    .expect("unknown catalog rule must fail before input loading");
    assert!(matches!(error, BatchValidationError::Catalog(_)), "{error}");
}

// Minimal XPT v5 writer for a two-column DOMAIN/AVAL numeric fixture.
fn xpt_fixed(text: &str, len: usize) -> Vec<u8> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.resize(len, b' ');
    bytes
}
fn xpt_push(out: &mut Vec<u8>, record: &[u8]) {
    assert_eq!(record.len(), 80);
    out.extend_from_slice(record);
}
fn xpt_numeric_lb(rows: &[u64]) -> Vec<u8> {
    let mut out = Vec::new();
    xpt_push(
        &mut out,
        b"HEADER RECORD*******LIBRARY HEADER RECORD!!!!!!!000000000000000000000000000000  ",
    );
    let mut library = Vec::new();
    library.extend(xpt_fixed("SAS", 8));
    library.extend(xpt_fixed("SAS", 8));
    library.extend(xpt_fixed("SASLIB", 8));
    library.extend(xpt_fixed("9.4", 8));
    library.extend(xpt_fixed("LINUX", 8));
    library.extend(xpt_fixed("", 24));
    library.extend(xpt_fixed("01JAN24:00:00:00", 16));
    xpt_push(&mut out, &library);
    let mut second = xpt_fixed("01JAN24:00:00:00", 16);
    second.extend(xpt_fixed("", 64));
    xpt_push(&mut out, &second);
    xpt_push(
        &mut out,
        b"HEADER RECORD*******MEMBER  HEADER RECORD!!!!!!!000000000000000001600000000140  ",
    );
    xpt_push(
        &mut out,
        b"HEADER RECORD*******DSCRPTR HEADER RECORD!!!!!!!000000000000000000000000000000  ",
    );
    for label_part in [true, false] {
        let mut record = Vec::new();
        if label_part {
            record.extend(xpt_fixed("SAS", 8));
            record.extend(xpt_fixed("LB", 8));
            record.extend(xpt_fixed("SASDATA", 8));
            record.extend(xpt_fixed("9.4", 8));
            record.extend(xpt_fixed("LINUX", 8));
            record.extend(xpt_fixed("", 24));
            record.extend(xpt_fixed("01JAN24:00:00:00", 16));
        } else {
            record.extend(xpt_fixed("01JAN24:00:00:00", 16));
            record.extend(xpt_fixed("", 16));
            record.extend(xpt_fixed("Laboratory", 40));
            record.extend(xpt_fixed("    DATA", 8));
        }
        xpt_push(&mut out, &record);
    }
    xpt_push(
        &mut out,
        b"HEADER RECORD*******NAMESTR HEADER RECORD!!!!!!!000000000200000000000000000000  ",
    );
    let mut namestrs = Vec::new();
    for (index, (name, numeric, position)) in [("DOMAIN", false, 0usize), ("AVAL", true, 8usize)]
        .into_iter()
        .enumerate()
    {
        let mut record = vec![0u8; 140];
        record[0..2].copy_from_slice(&if numeric { 1i16 } else { 2i16 }.to_be_bytes());
        record[4..6].copy_from_slice(&8i16.to_be_bytes());
        record[6..8].copy_from_slice(&((index + 1) as i16).to_be_bytes());
        record[8..16].copy_from_slice(&xpt_fixed(name, 8));
        record[84..88].copy_from_slice(&(position as i32).to_be_bytes());
        namestrs.extend(record);
    }
    while namestrs.len() % 80 != 0 {
        namestrs.push(b' ');
    }
    out.extend(namestrs);
    xpt_push(
        &mut out,
        b"HEADER RECORD*******OBS     HEADER RECORD!!!!!!!000000000000000000000000000000  ",
    );
    for value in rows {
        out.extend(xpt_fixed("LB", 8));
        out.extend(&value.to_be_bytes());
    }
    while out.len() % 80 != 0 {
        out.push(b' ');
    }
    out
}

fn numeric_rule(leaf: &str) -> String {
    cdisc_record_rule("CORE-300001", "LB", leaf, "", true).replace("[TESTVAL]", "[AVAL]")
}

fn evaluate_one_rule(path: PathBuf, yaml: String) -> core_rs_cli::BatchValidationResult {
    let inventory = inventory_for(&[path]);
    let rule = selected_rule("CORE-300001", yaml, RuleFormat::Cdisc);
    evaluate_rules_on_inventory(
        &inventory,
        &[rule],
        &empty_references(),
        &core_rs::Budget::default(),
        TableCachePolicy::SharedAcrossRun,
    )
    .unwrap()
}

#[test]
fn equivalent_xpt_float64_and_dataset_json_double_have_identical_results() {
    let files = TestDir::new("numeric-equivalent");
    // IBM hex `0x4110...` is 1.0 and `0x4120...` is 2.0.
    let xpt = files.write(
        "lb.xpt",
        xpt_numeric_lb(&[0x4110_0000_0000_0000, 0x4120_0000_0000_0000]),
    );
    let json = write_dataset_json(
        &files,
        "lb.json",
        "LB",
        &[("DOMAIN", "string"), ("AVAL", "double")],
        vec![vec![json!("LB"), json!(1.0)], vec![json!("LB"), json!(2.0)]],
    );
    let yaml = numeric_rule(&leaf_check("AVAL", "equal_to", "1.0", false));
    let xpt_result = evaluate_one_rule(xpt, yaml.clone());
    let json_result = evaluate_one_rule(json, yaml.clone());
    let xpt_signature = report_signature(&xpt_result.rules[0].report);
    let json_signature = report_signature(&json_result.rules[0].report);
    assert_eq!(xpt_signature, json_signature);
    assert_eq!(xpt_signature[0].1, Some(CheckOutcome::Fail));
    assert_eq!(xpt_signature[0].2, vec![0]);
    assert!(
        xpt_signature[0]
            .3
            .iter()
            .any(|value| value.contains("Float64(1.0)"))
    );
}

#[test]
fn distinct_dataset_json_numeric_types_and_type_diagnostics_are_explicit() {
    let files = TestDir::new("numeric-distinct");
    let integer = write_dataset_json(
        &files,
        "lb-int.json",
        "LB",
        &[("DOMAIN", "string"), ("AVAL", "integer")],
        vec![vec![json!("LB"), json!(1)], vec![json!("LB"), json!(2)]],
    );
    let decimal = write_dataset_json(
        &files,
        "lb-decimal.json",
        "LB",
        &[
            ("DOMAIN", "string"),
            ("AVAL", "decimal"),
            ("BFLOAT", "double"),
        ],
        vec![
            vec![json!("LB"), json!("1.0"), json!(1.0)],
            vec![json!("LB"), json!("2.0"), json!(3.0)],
        ],
    );

    let integer_read = core_rs_io::read_dataset(&integer).unwrap();
    let decimal_read = core_rs_io::read_dataset(&decimal).unwrap();
    assert_eq!(
        integer_read
            .schema
            .field_with_name("AVAL")
            .unwrap()
            .data_type(),
        &arrow_schema::DataType::Int64
    );
    assert_eq!(
        decimal_read
            .schema
            .field_with_name("AVAL")
            .unwrap()
            .data_type(),
        &arrow_schema::DataType::Decimal128(38, 1)
    );
    assert_eq!(
        decimal_read
            .schema
            .field_with_name("BFLOAT")
            .unwrap()
            .data_type(),
        &arrow_schema::DataType::Float64
    );

    let integer_result = evaluate_one_rule(
        integer,
        numeric_rule(&leaf_check("AVAL", "equal_to", "1", false)),
    );
    assert_eq!(
        integer_result.rules[0].report.reports()[0].outcome(),
        Some(CheckOutcome::Fail)
    );
    assert!(
        report_signature(&integer_result.rules[0].report)[0]
            .3
            .iter()
            .any(|value| value.contains("Int64(1)"))
    );

    let incompatible_yaml =
        numeric_rule("    - name: AVAL\n      operator: equal_to\n      value: BFLOAT\n");
    let decimal_result = evaluate_one_rule(decimal, incompatible_yaml);
    let report = &decimal_result.rules[0].report.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().unwrap();
    assert_eq!(diagnostic.code, "evaluation_error");
    assert!(
        diagnostic.message.contains("incompatible") || diagnostic.message.contains("Decimal128")
    );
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
                "datasetVariables": [{"name": variable, "ordinal": "1"}]
            }]
        }]
    })
    .to_string()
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

fn write_multi_ig_catalog(dir: &TestDir) {
    dir.write(
        "sdtmig.json",
        library_ig("sdtmig/3-4", "3.4", "Special-Purpose", "DM", "STUDYID"),
    );
    dir.write(
        "md.json",
        library_ig("sdtmig-md/1-0", "1.0", "Findings", "MD", "MDTEST"),
    );
    dir.write(
        "index.json",
        serde_json::to_string_pretty(&json!({
            "schema_version": 1,
            "standards": [
                {"standard":"sdtmig","version":"3.4","ig_path":"sdtmig.json"},
                {"standard":"sdtmig-md","version":"1.0","ig_path":"md.json"}
            ]
        }))
        .unwrap(),
    );
}

fn write_dm_md(dir: &TestDir) -> Vec<PathBuf> {
    [
        write_dataset_json(
            dir,
            "dm.json",
            "DM",
            &[("STUDYID", "string"), ("DOMAIN", "string")],
            vec![vec![json!("S1"), json!("DM")]],
        ),
        write_dataset_json(
            dir,
            "md.json",
            "MD",
            &[
                ("STUDYID", "string"),
                ("DOMAIN", "string"),
                ("MDTEST", "string"),
            ],
            vec![vec![json!("S1"), json!("MD"), json!("X")]],
        ),
    ]
    .into()
}

#[test]
fn batch_execution_resolves_multi_ig_define_libraries_across_rules() {
    let catalog = TestDir::new("batch-multi-ig-catalog");
    write_multi_ig_catalog(&catalog);
    let files = TestDir::new("batch-multi-ig-files");
    let define = files.write("define.xml", MULTI_IG_DEFINE_XML);
    let inventory = inventory_for(&write_dm_md(&files));
    let references = load_references(
        &ReferenceRequest {
            catalog_dir: Some(catalog.path().to_path_buf()),
            standard: Some("sdtmig".into()),
            version: Some("3.4".into()),
            define_xml: Some(define),
            ..ReferenceRequest::default()
        },
        Some(&inventory),
    )
    .unwrap();
    assert!(
        references
            .reference_data
            .library_for_standard("sdtmig-md", "1.0")
            .is_some()
    );

    let yaml = "Core:\n  Id: CORE-400001\n  Version: \"1\"\n  Status: Draft\n\
        Description: class probe\n\
        Executability: Fully Executable\n\
        Authorities:\n  - Organization: CDISC\n\
        Check:\n  all:\n    - name: MD\n      operator: exists\n\
        Outcome:\n  Message: missing\n  Output Variables: [MD]\n\
        Rule Type: Domain Presence Check\n\
        Scope:\n  Classes:\n    Include: [FINDINGS]\n  Domains:\n    Include: [MD]\n\
        Sensitivity: Dataset\n"
        .to_string();
    let result = evaluate_rules_on_inventory(
        &inventory,
        &[selected_rule("CORE-400001", yaml, RuleFormat::Cdisc)],
        &references,
        &core_rs::Budget::default(),
        TableCachePolicy::SharedAcrossRun,
    )
    .unwrap();
    let md = result.rules[0]
        .report
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "MD")
        .unwrap();
    assert_eq!(md.status(), ExecutionStatus::Succeeded);
    assert_ne!(md.outcome(), Some(CheckOutcome::Skip));
    assert!(
        result
            .provenance
            .entries
            .iter()
            .any(|entry| entry.kind == "additional_library")
    );
}

#[test]
fn tig_library_product_uses_substandard_product_format() {
    let catalog = TestDir::new("tig-product-catalog");
    catalog.write(
        "tig.json",
        library_ig("tig/sdtm/1-0", "1.0", "Findings", "IE", "IETEST"),
    );
    catalog.write(
        "index.json",
        serde_json::to_string_pretty(&json!({
            "schema_version": 1,
            "standards": [{
                "standard":"tig",
                "version":"1.0",
                "substandard":"sdtm",
                "ig_path":"tig.json"
            }]
        }))
        .unwrap(),
    );
    let loaded = load_references(
        &ReferenceRequest {
            catalog_dir: Some(catalog.path().to_path_buf()),
            standard: Some("tig".into()),
            version: Some("1.0".into()),
            substandard: Some("sdtm".into()),
            ..ReferenceRequest::default()
        },
        None,
    )
    .unwrap();
    assert_eq!(
        loaded.reference_data.library().unwrap().ig().product(),
        "tig/sdtm"
    );
}

#[test]
fn missing_selected_ct_stays_selected_and_does_not_fall_back_to_tsvcdver_body() {
    let catalog = TestDir::new("ct-selection-catalog");
    catalog.write(
        "ct2024.json",
        r#"{"version":"2024-09-27","codelists":[{"conceptId":"C1","submissionValue":"TEST","terms":[{"conceptId":"T1","submissionValue":"A"}]}]}"#,
    );
    catalog.write(
        "index.json",
        serde_json::to_string_pretty(&json!({
            "schema_version": 1,
            "ct_packages": {"sdtmct-2024-09-27": {"path":"ct2024.json"}}
        }))
        .unwrap(),
    );
    let files = TestDir::new("ct-selection-files");
    let ts = write_dataset_json(
        &files,
        "ts.json",
        "TS",
        &[
            ("DOMAIN", "string"),
            ("TSVCDVER", "string"),
            ("TSVAL", "string"),
        ],
        vec![vec![json!("TS"), json!("2024-09-27"), json!("A")]],
    );
    let inventory = inventory_for(&[ts]);
    let references = load_references(
        &ReferenceRequest {
            catalog_dir: Some(catalog.path().to_path_buf()),
            ct_packages: vec!["sdtmct-2025-03-28".into()],
            ..ReferenceRequest::default()
        },
        Some(&inventory),
    )
    .unwrap();
    assert!(
        references
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "missing_ct_package")
    );
    let selected: Vec<_> = references
        .reference_data
        .selected_ct_packages()
        .unwrap()
        .iter()
        .map(|id| format!("{}ct-{}", id.standard_type(), id.date()))
        .collect();
    assert_eq!(selected, ["sdtmct-2025-03-28"]);
    let loaded: Vec<_> = references
        .reference_data
        .ct_packages()
        .iter()
        .map(|package| package.package_id())
        .collect();
    assert_eq!(loaded, ["sdtmct-2024-09-27"]);

    let yaml = "Core:\n  Id: CORE-400002\n  Version: \"1\"\n  Status: Draft\n\
        Description: ct probe\n\
        Executability: Fully Executable\n\
        Authorities:\n  - Organization: CDISC\n\
        Check:\n  all:\n    - name: TSVAL\n      operator: is_not_contained_by\n      value: $terms\n\
        Operations:\n  - id: $terms\n    operator: get_codelist_attributes\n    ct_attribute: Term Signification\n    ct_conditions:\n      - Codelist Code: C1\n\
        Outcome:\n  Message: ct miss\n  Output Variables: [TSVAL]\n\
        Rule Type: Record Data\n\
        Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [TS]\n\
        Sensitivity: Record\n"
        .to_string();
    let result = evaluate_rules_on_inventory(
        &inventory,
        &[selected_rule("CORE-400002", yaml, RuleFormat::Cdisc)],
        &references,
        &core_rs::Budget::default(),
        TableCachePolicy::SharedAcrossRun,
    )
    .unwrap();
    let report = &result.rules[0].report.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "missing_reference");
}
