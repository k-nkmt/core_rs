//! JSON report mapping for completed batch validation results.

use crate::batch::{BatchValidationResult, DatasetSummary, RowKeyEntry, RuleExecutionResult};
use core_rs::{
    CheckOutcome, DatasetFinding, DatasetScalarValue, ExecutionStatus, GroupFinding,
    NamedOutputValue, OutputValue, RecordFinding, RowOrigin, RuleDiagnostic, StudyReason,
    SubmissionReport, VariableFinding,
};
use core_rs_io::dataset_kind_str;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

/// Caller-facing configuration and input provenance written into `Conformance_Details`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReportMetadata {
    pub standard: Option<String>,
    pub version: Option<String>,
    pub substandard: Option<String>,
    pub data_source: Option<String>,
    pub controlled_terminology_packages: Vec<String>,
    pub define_xml_path: Option<String>,
    pub stf_path: Option<String>,
    pub external_dictionaries: Vec<(String, String)>,
}

fn path_json(path: &Path) -> Value {
    Value::String(path.display().to_string())
}

fn optional_string(value: Option<&str>) -> Value {
    value.map_or(Value::Null, |value| Value::String(value.to_string()))
}

fn status_name(status: ExecutionStatus) -> &'static str {
    match status {
        ExecutionStatus::Succeeded => "succeeded",
        ExecutionStatus::Incomplete => "incomplete",
        ExecutionStatus::Unsupported => "unsupported",
        ExecutionStatus::Error => "error",
    }
}

fn diagnostic_json(diagnostic: Option<&RuleDiagnostic>) -> Value {
    let Some(diagnostic) = diagnostic else {
        return Value::Null;
    };
    json!({
        "code": diagnostic.code,
        "message": diagnostic.message,
        "path": diagnostic.path,
        "line": diagnostic.line,
        "column": diagnostic.column,
    })
}

/// Formats a Decimal128 coefficient/scale pair as an exact decimal string.
pub fn decimal128_string(coefficient: i128, scale: i8) -> String {
    if scale <= 0 {
        let mut text = coefficient.to_string();
        for _ in 0..-scale {
            text.push('0');
        }
        return text;
    }
    let scale = scale as usize;
    let negative = coefficient < 0;
    let digits = coefficient.unsigned_abs().to_string();
    let mut out = String::new();
    if negative {
        out.push('-');
    }
    if digits.len() > scale {
        let split = digits.len() - scale;
        out.push_str(&digits[..split]);
        out.push('.');
        out.push_str(&digits[split..]);
    } else {
        out.push_str("0.");
        for _ in 0..scale - digits.len() {
            out.push('0');
        }
        out.push_str(&digits);
    }
    out
}

fn output_value_json(value: &OutputValue) -> Value {
    match value {
        OutputValue::Text(text) => json!(text),
        OutputValue::Int64(value) => json!(value),
        OutputValue::UInt64(value) => json!(value),
        OutputValue::Float64(value) if value.is_finite() => json!(value),
        OutputValue::Float64(value) => json!(value.to_string()),
        OutputValue::Decimal128(coefficient, scale) => {
            json!(decimal128_string(*coefficient, *scale))
        }
        OutputValue::Boolean(value) => json!(value),
        OutputValue::Null => Value::Null,
        OutputValue::StringList(values) => json!(values.values()),
        OutputValue::Int64List(values) => json!(values),
        OutputValue::Float64List(values) => Value::Array(
            values
                .iter()
                .map(|value| {
                    if value.is_finite() {
                        json!(value)
                    } else {
                        json!(value.to_string())
                    }
                })
                .collect(),
        ),
        OutputValue::Decimal128List(values) => Value::Array(
            values
                .iter()
                .map(|(coefficient, scale)| json!(decimal128_string(*coefficient, *scale)))
                .collect(),
        ),
    }
}

fn named_values_json(values: &[NamedOutputValue]) -> Value {
    let mut object = Map::new();
    for value in values {
        object.insert(value.name().to_string(), output_value_json(value.value()));
    }
    Value::Object(object)
}

fn scalar_values_json(values: &[DatasetScalarValue]) -> Value {
    let mut object = Map::new();
    for value in values {
        object.insert(value.name().to_string(), output_value_json(value.value()));
    }
    Value::Object(object)
}

struct DatasetLookup<'a> {
    datasets: &'a [DatasetSummary],
    by_id: HashMap<&'a str, usize>,
}

impl<'a> DatasetLookup<'a> {
    fn new(datasets: &'a [DatasetSummary]) -> Self {
        Self {
            datasets,
            by_id: datasets
                .iter()
                .enumerate()
                .map(|(index, dataset)| (dataset.id.as_str(), index))
                .collect(),
        }
    }

    fn physical(&self, id: &str) -> Option<(usize, &'a DatasetSummary)> {
        self.by_id
            .get(id)
            .copied()
            .and_then(|index| self.datasets.get(index).map(|dataset| (index, dataset)))
    }
}

#[derive(Debug, Clone)]
struct SourceLocation {
    dataset: String,
    filename: Option<String>,
    source_path: Option<String>,
    row: Option<usize>,
    physical_id: Option<String>,
}

fn locate_origin(
    report: &SubmissionReport,
    lookup: &DatasetLookup<'_>,
    dataset_id: &str,
    origin: RowOrigin,
) -> SourceLocation {
    if let Some(domain) = report.domain_result(dataset_id) {
        if let Some((input_index, physical_origin)) = domain.source_row(origin)
            && let Some(dataset) = lookup.datasets.get(input_index)
        {
            return SourceLocation {
                dataset: dataset.dataset_name.clone(),
                filename: Some(dataset.file_name.clone()),
                source_path: Some(dataset.path.display().to_string()),
                row: Some(physical_origin.global_row + 1),
                physical_id: Some(dataset.id.clone()),
            };
        }
        return SourceLocation {
            dataset: dataset_id.to_string(),
            filename: None,
            source_path: None,
            row: None,
            physical_id: None,
        };
    }
    if let Some((_, dataset)) = lookup.physical(dataset_id) {
        return SourceLocation {
            dataset: dataset.dataset_name.clone(),
            filename: Some(dataset.file_name.clone()),
            source_path: Some(dataset.path.display().to_string()),
            row: Some(origin.global_row + 1),
            physical_id: Some(dataset.id.clone()),
        };
    }
    SourceLocation {
        dataset: dataset_id.to_string(),
        filename: None,
        source_path: None,
        row: Some(origin.global_row + 1),
        physical_id: Some(dataset_id.to_string()),
    }
}

fn location_json(location: &SourceLocation) -> Value {
    json!({
        "dataset": location.dataset,
        "filename": location.filename,
        "source_path": location.source_path,
        "row": location.row,
    })
}

fn dataset_identity(lookup: &DatasetLookup<'_>, dataset_id: &str) -> (String, Value, Value) {
    if let Some((_, dataset)) = lookup.physical(dataset_id) {
        (
            dataset.dataset_name.clone(),
            json!(dataset.file_name),
            path_json(&dataset.path),
        )
    } else {
        (dataset_id.to_string(), Value::Null, Value::Null)
    }
}

fn dataset_identity_in_report(
    report: &SubmissionReport,
    lookup: &DatasetLookup<'_>,
    dataset_id: &str,
) -> (String, Value, Value) {
    if let Some(domain) = report.domain_result(dataset_id) {
        return (domain.domain().to_string(), Value::Null, Value::Null);
    }
    dataset_identity(lookup, dataset_id)
}

fn define_origin_json(origin: Option<&core_rs::DefineItemOrigin>) -> Value {
    origin.map_or(Value::Null, |origin| {
        json!({
            "item_group_oid": origin.item_group_oid(),
            "item_oid": origin.item_oid(),
        })
    })
}

fn variable_finding_json(
    core_id: &str,
    finding: &VariableFinding,
    lookup: &DatasetLookup<'_>,
    include_wrapper_fields: bool,
) -> Value {
    let (dataset, filename, source_path) = dataset_identity(lookup, finding.dataset_id());
    let mut object = Map::new();
    if include_wrapper_fields {
        object.insert("core_id".to_string(), json!(core_id));
        object.insert("finding_kind".to_string(), json!("variable"));
    }
    object.insert("dataset".to_string(), json!(dataset));
    object.insert("filename".to_string(), filename);
    object.insert("source_path".to_string(), source_path);
    object.insert("variable_name".to_string(), json!(finding.variable_name()));
    object.insert(
        "variable_order_number".to_string(),
        json!(finding.variable_order_number()),
    );
    object.insert("row".to_string(), Value::Null);
    object.insert("message".to_string(), json!(finding.message()));
    object.insert("values".to_string(), named_values_json(finding.values()));
    if let Some(origin) = finding.define_origin() {
        object.insert(
            "define_origin".to_string(),
            define_origin_json(Some(origin)),
        );
    }
    Value::Object(object)
}

fn row_key_for<'a>(
    row_keys: &'a HashMap<String, HashMap<u64, RowKeyEntry>>,
    location: &SourceLocation,
) -> Option<&'a RowKeyEntry> {
    let id = location.physical_id.as_deref()?;
    let row = location.row?;
    row_keys.get(id)?.get(&(row as u64))
}

fn insert_row_keys(
    object: &mut Map<String, Value>,
    row_keys: &HashMap<String, HashMap<u64, RowKeyEntry>>,
    location: &SourceLocation,
) {
    let entry = row_key_for(row_keys, location);
    object.insert(
        "USUBJID".to_string(),
        entry
            .and_then(|entry| entry.usubjid.clone())
            .map_or(Value::Null, Value::String),
    );
    object.insert(
        "SEQ".to_string(),
        entry
            .and_then(|entry| entry.seq)
            .map_or(Value::Null, |seq| json!(seq)),
    );
}

fn record_detail_json(
    core_id: &str,
    report: &SubmissionReport,
    finding: &RecordFinding,
    lookup: &DatasetLookup<'_>,
    row_keys: &HashMap<String, HashMap<u64, RowKeyEntry>>,
) -> Value {
    let location = locate_origin(report, lookup, finding.dataset_id(), finding.origin());
    let mut object = Map::new();
    object.insert("core_id".to_string(), json!(core_id));
    object.insert("finding_kind".to_string(), json!("record"));
    object.insert("dataset".to_string(), json!(location.dataset));
    object.insert(
        "filename".to_string(),
        optional_string(location.filename.as_deref()),
    );
    object.insert(
        "source_path".to_string(),
        optional_string(location.source_path.as_deref()),
    );
    object.insert(
        "row".to_string(),
        location.row.map_or(Value::Null, |row| json!(row)),
    );
    insert_row_keys(&mut object, row_keys, &location);
    object.insert("message".to_string(), json!(finding.message()));
    object.insert("values".to_string(), named_values_json(finding.values()));
    if let Some(variable) = finding.variable_name() {
        object.insert("variable_name".to_string(), json!(variable));
    }
    if let Some((matched_id, origin)) = finding.matched_origin() {
        let matched = locate_origin(report, lookup, matched_id, origin);
        object.insert(
            "matched".to_string(),
            json!({
                "dataset": matched.dataset,
                "filename": matched.filename,
                "source_path": matched.source_path,
                "row": matched.row,
            }),
        );
    }
    Value::Object(object)
}

fn row_locations_json(
    report: &SubmissionReport,
    lookup: &DatasetLookup<'_>,
    dataset_id: &str,
    rows: &[RowOrigin],
) -> Value {
    Value::Array(
        rows.iter()
            .map(|origin| location_json(&locate_origin(report, lookup, dataset_id, *origin)))
            .collect(),
    )
}

fn dataset_output_values_json(
    report: &SubmissionReport,
    lookup: &DatasetLookup<'_>,
    finding: &DatasetFinding,
) -> Value {
    let mut object = Map::new();
    for output in finding.values() {
        let source_id = output
            .source_dataset_id()
            .unwrap_or_else(|| finding.dataset_id());
        let contributions = output
            .contributions()
            .iter()
            .map(|contribution| {
                let contribution_id = contribution.source_dataset_id().unwrap_or(source_id);
                json!({
                    "value": contribution.value(),
                    "dataset": contribution_id,
                    "rows": row_locations_json(report, lookup, contribution_id, contribution.rows()),
                })
            })
            .collect::<Vec<_>>();
        object.insert(
            output.name().to_string(),
            json!({
                "value": output.value(),
                "source_dataset": output.source_dataset_id(),
                "contributions": contributions,
            }),
        );
    }
    Value::Object(object)
}

fn dataset_detail_json(
    core_id: &str,
    report: &SubmissionReport,
    finding: &DatasetFinding,
    lookup: &DatasetLookup<'_>,
) -> Value {
    let (dataset, filename, source_path) =
        dataset_identity_in_report(report, lookup, finding.dataset_id());
    let matched_rows = finding
        .matched_rows()
        .iter()
        .map(|row| {
            let left = locate_origin(report, lookup, finding.dataset_id(), row.left());
            let right_dataset_id = row
                .right_dataset_id()
                .or_else(|| report_matched_dataset_id(report, finding.dataset_id()));
            let right = row.right().map(|origin| {
                location_json(&locate_origin(
                    report,
                    lookup,
                    right_dataset_id.unwrap_or(finding.dataset_id()),
                    origin,
                ))
            });
            json!({
                "left": location_json(&left),
                "right": right,
                "right_dataset": row.right_dataset_id(),
            })
        })
        .collect::<Vec<_>>();
    let variable_findings = finding
        .variable_findings()
        .iter()
        .map(|variable| variable_finding_json(core_id, variable, lookup, false))
        .collect::<Vec<_>>();
    json!({
        "core_id": core_id,
        "finding_kind": "dataset",
        "dataset": dataset,
        "filename": filename,
        "source_path": source_path,
        "message": finding.message(),
        "rows": row_locations_json(report, lookup, finding.dataset_id(), finding.failing_rows()),
        "matched_rows": matched_rows,
        "values": dataset_output_values_json(report, lookup, finding),
        "scalar_values": scalar_values_json(finding.scalar_values()),
        "variable_findings": variable_findings,
    })
}

fn report_matched_dataset_id<'a>(
    report: &'a SubmissionReport,
    dataset_id: &str,
) -> Option<&'a str> {
    report
        .reports()
        .iter()
        .find(|report| report.dataset_id() == dataset_id)
        .and_then(|report| report.matched_dataset_id())
}

fn group_detail_json(
    core_id: &str,
    report: &SubmissionReport,
    finding: &GroupFinding,
    dataset_id: &str,
    lookup: &DatasetLookup<'_>,
    row_keys: &HashMap<String, HashMap<u64, RowKeyEntry>>,
) -> Value {
    let (dataset, filename, source_path) = dataset_identity_in_report(report, lookup, dataset_id);
    let first_location = finding.contributors().first().map(|contributor| {
        locate_origin(
            report,
            lookup,
            contributor.dataset_id(),
            contributor.origin(),
        )
    });
    let contributors = finding
        .contributors()
        .iter()
        .map(|contributor| {
            let location = locate_origin(
                report,
                lookup,
                contributor.dataset_id(),
                contributor.origin(),
            );
            json!({
                "dataset": location.dataset,
                "filename": location.filename,
                "source_path": location.source_path,
                "row": location.row,
                "message": contributor.message(),
                "values": named_values_json(contributor.values()),
            })
        })
        .collect::<Vec<_>>();
    let variable_contributors = finding
        .variable_contributors()
        .iter()
        .map(|variable| {
            let (dataset, filename, source_path) = dataset_identity(lookup, variable.dataset_id());
            json!({
                "dataset": dataset,
                "filename": filename,
                "source_path": source_path,
                "variable_name": variable.variable_name(),
                "variable_order_number": variable.variable_order_number(),
                "message": variable.message(),
                "values": named_values_json(variable.values()),
                "define_origin": define_origin_json(variable.define_origin()),
            })
        })
        .collect::<Vec<_>>();
    let mut object = json!({
        "core_id": core_id,
        "finding_kind": "group",
        "dataset": dataset,
        "filename": filename,
        "source_path": source_path,
        "message": finding.message(),
        "key": named_values_json(finding.key()),
        "contributors": contributors,
        "variable_contributors": variable_contributors,
    });
    if let Value::Object(map) = &mut object {
        match &first_location {
            Some(location) => {
                map.insert(
                    "row".to_string(),
                    location.row.map_or(Value::Null, |row| json!(row)),
                );
                insert_row_keys(map, row_keys, location);
            }
            None => {
                map.insert("row".to_string(), Value::Null);
                map.insert("USUBJID".to_string(), Value::Null);
                map.insert("SEQ".to_string(), Value::Null);
            }
        }
    }
    object
}

struct SummaryAgg {
    dataset: Value,
    message: String,
    issues: usize,
}

/// Aggregates findings strictly by `(dataset, core_id)` into one clean entry.
#[derive(Default)]
struct SummaryBuilder {
    map: BTreeMap<(String, String), SummaryAgg>,
}

impl SummaryBuilder {
    fn add(&mut self, core_id: &str, dataset: Value, message: &str, count: usize) {
        let dataset_key = match &dataset {
            Value::String(text) => text.clone(),
            _ => String::new(),
        };
        let entry = self
            .map
            .entry((dataset_key, core_id.to_string()))
            .or_insert_with(|| SummaryAgg {
                dataset: dataset.clone(),
                message: String::new(),
                issues: 0,
            });
        if entry.message.is_empty() && !message.is_empty() {
            entry.message = message.to_string();
        }
        entry.issues += count;
    }

    fn entries(self) -> Vec<Value> {
        self.map
            .into_iter()
            .map(|((_, core_id), agg)| {
                json!({
                    "dataset": agg.dataset,
                    "core_id": core_id,
                    "message": agg.message,
                    "issues": agg.issues,
                })
            })
            .collect()
    }
}

fn study_reason(reason: &StudyReason) -> (&'static str, Value) {
    match reason {
        StudyReason::MissingDomain(domain) => ("missing_domain", json!([domain])),
        StudyReason::MissingStfFileTags(tags) => ("missing_stf_file_tags", json!(tags)),
        StudyReason::MissingDefineXml => ("missing_define_xml", json!([])),
        StudyReason::MissingTrialDesignDatasets(domains) => {
            ("missing_trial_design_datasets", json!(domains.values()))
        }
        StudyReason::DuplicateExtendedTerms(terms) => {
            ("duplicate_extended_terms", json!(terms.values()))
        }
        StudyReason::CheckFailed => ("check_failed", json!([])),
    }
}

fn null_detail_fields(object: &mut Map<String, Value>) {
    object.insert("USUBJID".to_string(), Value::Null);
    object.insert("SEQ".to_string(), Value::Null);
    object.insert("row".to_string(), Value::Null);
}

fn insert_executability(object: &mut Map<String, Value>, report: &SubmissionReport) {
    let executability = report.rule_metadata().executability.clone();
    object.insert(
        "executability".to_string(),
        executability.map_or(Value::Null, Value::String),
    );
}

fn finalize_detail(detail: &mut Value, report: &SubmissionReport) {
    if let Value::Object(map) = detail {
        insert_executability(map, report);
        if !map.contains_key("USUBJID") {
            map.insert("USUBJID".to_string(), Value::Null);
        }
        if !map.contains_key("SEQ") {
            map.insert("SEQ".to_string(), Value::Null);
        }
        if !map.contains_key("row") {
            map.insert("row".to_string(), Value::Null);
        }
    }
}

fn append_rule_findings(
    result: &RuleExecutionResult,
    lookup: &DatasetLookup<'_>,
    row_keys: &HashMap<String, HashMap<u64, RowKeyEntry>>,
    details: &mut Vec<Value>,
    summary: &mut SummaryBuilder,
) -> usize {
    let report = &result.report;
    let core_id = result.rule_id.as_str();
    let mut issue_count = 0;

    for dataset_report in report.reports() {
        for finding in dataset_report.record_findings() {
            let mut detail = record_detail_json(core_id, report, finding, lookup, row_keys);
            finalize_detail(&mut detail, report);
            summary.add(core_id, detail["dataset"].clone(), finding.message(), 1);
            details.push(detail);
            issue_count += 1;
        }
        for finding in dataset_report.variable_findings() {
            let mut detail = variable_finding_json(core_id, finding, lookup, true);
            finalize_detail(&mut detail, report);
            summary.add(core_id, detail["dataset"].clone(), finding.message(), 1);
            details.push(detail);
            issue_count += 1;
        }
        if let Some(finding) = dataset_report.dataset_finding() {
            let mut detail = dataset_detail_json(core_id, report, finding, lookup);
            finalize_detail(&mut detail, report);
            let row_count = detail["rows"].as_array().map_or(1, Vec::len).max(1);
            summary.add(
                core_id,
                detail["dataset"].clone(),
                finding.message(),
                row_count,
            );
            details.push(detail);
            issue_count += 1;
        }
        for finding in dataset_report.group_findings() {
            let mut detail = group_detail_json(
                core_id,
                report,
                finding,
                dataset_report.dataset_id(),
                lookup,
                row_keys,
            );
            finalize_detail(&mut detail, report);
            let count = finding
                .contributors()
                .len()
                .max(finding.variable_contributors().len())
                .max(1);
            summary.add(core_id, detail["dataset"].clone(), finding.message(), count);
            details.push(detail);
            issue_count += 1;
        }
    }

    if let Some(presence) = report.define_presence() {
        for finding in presence.findings() {
            let reason = if finding.submitted_dataset_id().is_some() {
                "check_failed"
            } else {
                "missing_dataset"
            };
            let message = report
                .message()
                .unwrap_or("Define dataset presence check failed");
            let mut object = Map::new();
            object.insert("core_id".to_string(), json!(core_id));
            object.insert("finding_kind".to_string(), json!("define_presence"));
            object.insert("dataset".to_string(), json!(finding.dataset_name()));
            object.insert("filename".to_string(), Value::Null);
            object.insert("source_path".to_string(), Value::Null);
            object.insert("message".to_string(), json!(message));
            object.insert("reason".to_string(), json!(reason));
            object.insert("targets".to_string(), json!([finding.dataset_name()]));
            object.insert("values".to_string(), named_values_json(finding.values()));
            object.insert(
                "item_group_oid".to_string(),
                json!(finding.item_group_oid()),
            );
            object.insert(
                "submitted_dataset_id".to_string(),
                optional_string(finding.submitted_dataset_id()),
            );
            null_detail_fields(&mut object);
            insert_executability(&mut object, report);
            details.push(Value::Object(object));
            summary.add(core_id, json!(finding.dataset_name()), message, 1);
            issue_count += 1;
        }
    }

    if let Some(finding) = report.study_finding() {
        let (reason, targets) = study_reason(finding.reason());
        let mut object = Map::new();
        object.insert("core_id".to_string(), json!(core_id));
        object.insert("finding_kind".to_string(), json!("study"));
        object.insert("dataset".to_string(), Value::Null);
        object.insert("filename".to_string(), Value::Null);
        object.insert("source_path".to_string(), Value::Null);
        object.insert("message".to_string(), json!(finding.message()));
        object.insert("reason".to_string(), json!(reason));
        object.insert("targets".to_string(), targets);
        object.insert("values".to_string(), scalar_values_json(finding.values()));
        null_detail_fields(&mut object);
        insert_executability(&mut object, report);
        details.push(Value::Object(object));
        summary.add(core_id, Value::Null, finding.message(), 1);
        issue_count += 1;
    }

    issue_count
}

fn legacy_rule_status(
    execution_status: ExecutionStatus,
    outcome: Option<CheckOutcome>,
    has_issues: bool,
) -> &'static str {
    match execution_status {
        ExecutionStatus::Succeeded => {
            if has_issues || outcome == Some(CheckOutcome::Fail) {
                "ISSUE REPORTED"
            } else if outcome == Some(CheckOutcome::Skip) {
                "SKIPPED"
            } else {
                "SUCCESS"
            }
        }
        ExecutionStatus::Incomplete => "INCOMPLETE",
        ExecutionStatus::Unsupported => "UNSUPPORTED",
        ExecutionStatus::Error => "ERROR",
    }
}

fn aggregate_rule_execution(report: &SubmissionReport) -> (ExecutionStatus, Option<CheckOutcome>) {
    if report.status() != ExecutionStatus::Succeeded {
        return (report.status(), None);
    }
    let mut status = ExecutionStatus::Succeeded;
    let mut outcomes = Vec::new();
    let mut consider = |item_status: ExecutionStatus, outcome: Option<CheckOutcome>| {
        let rank = |status| match status {
            ExecutionStatus::Error => 4,
            ExecutionStatus::Unsupported => 3,
            ExecutionStatus::Incomplete => 2,
            ExecutionStatus::Succeeded => 1,
        };
        if rank(item_status) > rank(status) {
            status = item_status;
        }
        if let Some(outcome) = outcome {
            outcomes.push(outcome);
        }
    };
    for dataset in report.reports() {
        consider(dataset.status(), dataset.outcome());
    }
    if let Some(presence) = report.define_presence() {
        consider(presence.status(), presence.outcome());
    }
    if let Some(study) = report.study() {
        consider(study.status(), study.outcome());
    }
    let outcome = if outcomes
        .iter()
        .any(|outcome| *outcome == CheckOutcome::Fail)
    {
        Some(CheckOutcome::Fail)
    } else if outcomes
        .iter()
        .any(|outcome| *outcome == CheckOutcome::Pass)
    {
        Some(CheckOutcome::Pass)
    } else if outcomes
        .iter()
        .any(|outcome| *outcome == CheckOutcome::Skip)
    {
        Some(CheckOutcome::Skip)
    } else {
        None
    };
    (status, outcome)
}

/// Normalizes a standard version so `.` and `-` separators compare equal.
fn normalize_rule_version_text(version: &str) -> String {
    version.replace('-', ".").to_ascii_lowercase()
}

/// Extracts deduplicated rule identifiers declared by one authority
/// organization, preferring references matching the active standard/version.
pub fn authority_rule_ids_for_org(
    authorities: &[core_rs::RuleAuthorityReference],
    organization: &str,
    standard: Option<&str>,
    version: Option<&str>,
) -> Option<String> {
    let candidates: Vec<&core_rs::RuleAuthorityReference> = authorities
        .iter()
        .filter(|auth| {
            auth.organization.eq_ignore_ascii_case(organization)
                && auth.rule_identifier_id.is_some()
        })
        .collect();
    if candidates.is_empty() {
        return None;
    }
    let standard_matches = |auth: &core_rs::RuleAuthorityReference, standard: &str| {
        auth.standard.eq_ignore_ascii_case(standard)
    };
    let picked: Vec<&core_rs::RuleAuthorityReference> = match standard {
        Some(standard) => {
            let both: Vec<_> = match version {
                Some(version) => {
                    let normalized = normalize_rule_version_text(version);
                    candidates
                        .iter()
                        .filter(|auth| {
                            standard_matches(auth, standard)
                                && normalize_rule_version_text(&auth.standard_version) == normalized
                        })
                        .copied()
                        .collect()
                }
                None => Vec::new(),
            };
            if !both.is_empty() {
                both
            } else {
                let standard_only: Vec<_> = candidates
                    .iter()
                    .filter(|auth| standard_matches(auth, standard))
                    .copied()
                    .collect();
                if standard_only.is_empty() {
                    candidates.clone()
                } else {
                    standard_only
                }
            }
        }
        None => candidates.clone(),
    };
    let mut seen = std::collections::HashSet::new();
    let mut ids = Vec::new();
    for auth in picked {
        if let Some(id) = &auth.rule_identifier_id {
            if seen.insert(id.clone()) {
                ids.push(id.clone());
            }
        }
    }
    if ids.is_empty() {
        None
    } else {
        Some(ids.join(", "))
    }
}

/// Picks the submission-level diagnostic for a rule: submission-level first,
/// then define-presence/study. Dataset-level diagnostics stay inside
/// `dataset_diagnostics` and are never duplicated here.
fn pick_rule_diagnostic(report: &SubmissionReport) -> Value {
    if let Some(diagnostic) = report.diagnostic() {
        return diagnostic_json(Some(diagnostic));
    }
    if let Some(presence) = report.define_presence() {
        if let Some(diagnostic) = presence.diagnostic() {
            return diagnostic_json(Some(diagnostic));
        }
    }
    if let Some(study) = report.study() {
        if let Some(diagnostic) = study.diagnostic() {
            return diagnostic_json(Some(diagnostic));
        }
    }
    Value::Null
}

fn rules_report_entries(rules: &[RuleExecutionResult], metadata: &ReportMetadata) -> Vec<Value> {
    let mut report_entries = Vec::new();
    for result in rules {
        let report = &result.report;
        let rule_metadata = report.rule_metadata();
        let (execution_status, outcome) = aggregate_rule_execution(report);
        let has_findings = report.reports().iter().any(|dataset| {
            !dataset.record_findings().is_empty()
                || !dataset.variable_findings().is_empty()
                || dataset.dataset_finding().is_some()
                || !dataset.group_findings().is_empty()
        }) || report
            .define_presence()
            .is_some_and(|presence| !presence.findings().is_empty())
            || report.study_finding().is_some();
        let diagnostic = pick_rule_diagnostic(report);
        let dataset_diagnostics = report
            .reports()
            .iter()
            .filter(|dataset| dataset.status() != ExecutionStatus::Succeeded)
            .map(|dataset| {
                json!({
                    "dataset": dataset.dataset_id(),
                    "status": status_name(dataset.status()),
                    "diagnostic": diagnostic_json(dataset.diagnostic()),
                })
            })
            .collect::<Vec<_>>();
        report_entries.push(json!({
            "core_id": result.rule_id,
            "version": rule_metadata.core_version,
            "cdisc_rule_id": authority_rule_ids_for_org(
                &rule_metadata.authorities,
                "CDISC",
                metadata.standard.as_deref(),
                metadata.version.as_deref(),
            ),
            "fda_rule_id": authority_rule_ids_for_org(
                &rule_metadata.authorities,
                "FDA",
                metadata.standard.as_deref(),
                metadata.version.as_deref(),
            ),
            "message": report.message(),
            "status": legacy_rule_status(execution_status, outcome, has_findings),
            "diagnostic": diagnostic,
            "dataset_diagnostics": dataset_diagnostics,
        }));
    }
    report_entries
}

fn dataset_details(result: &BatchValidationResult) -> Vec<Value> {
    result
        .datasets
        .iter()
        .map(|dataset| {
            json!({
                "dataset_id": dataset.id,
                "filename": dataset.file_name,
                "path": dataset.path.display().to_string(),
                "dataset_name": dataset.dataset_name,
                "label": dataset.dataset_label,
                "domain": dataset.domain,
                "dataset_kind": dataset.dataset_kind.map(dataset_kind_str),
                "parent_domain": dataset.parent_domain,
                "item_group_oid": dataset.item_group_oid,
                "format": format!("{:?}", dataset.format),
                "file_size": dataset.file_size,
                "record_count": dataset.row_count,
                "sha256": dataset.sha256,
            })
        })
        .collect()
}

fn artifact_hashes_json(result: &BatchValidationResult) -> Vec<Value> {
    let mut entries = Vec::new();
    for dataset in &result.datasets {
        entries.push(json!({
            "artifact_type": "dataset",
            "identifier": dataset.id,
            "version": null,
            "path": dataset.path.display().to_string(),
            "source": null,
            "file_size": dataset.file_size,
            "source_sha256": dataset.sha256,
            "definition_sha256": null,
        }));
    }
    let mut seen = std::collections::HashSet::new();
    for entry in &result.provenance.entries {
        let key = (
            entry.kind,
            entry.key.clone(),
            entry.path.display().to_string(),
        );
        if !seen.insert(key) {
            continue;
        }
        entries.push(json!({
            "artifact_type": entry.kind,
            "identifier": entry.key,
            "version": null,
            "path": entry.path.display().to_string(),
            "source": entry.source,
            "file_size": entry.file_size,
            "source_sha256": entry.sha256,
            "definition_sha256": null,
        }));
    }
    for rule in &result.rules {
        let metadata = rule.report.rule_metadata();
        entries.push(json!({
            "artifact_type": "rule",
            "identifier": rule.rule_id,
            "version": metadata.core_version,
            "path": rule.rule_path.display().to_string(),
            "source": rule.source,
            "file_size": rule.file_size,
            "source_sha256": metadata.source_sha256,
            "definition_sha256": metadata.definition_sha256,
        }));
    }
    entries
}

/// Builds the six-section validation report written to `-o` and embedded in stdout.
pub fn build_validation_report(result: &BatchValidationResult, metadata: &ReportMetadata) -> Value {
    let lookup = DatasetLookup::new(&result.datasets);
    let mut details = Vec::new();
    let mut summary = SummaryBuilder::default();
    for rule in &result.rules {
        append_rule_findings(rule, &lookup, &result.row_keys, &mut details, &mut summary);
    }
    let rules_report = rules_report_entries(&result.rules, metadata);
    let external_dictionaries = metadata
        .external_dictionaries
        .iter()
        .map(|(name, path)| json!({"name": name, "path": path}))
        .collect::<Vec<_>>();
    json!({
        "Conformance_Details": {
            "engine_version": core_rs::ENGINE_VERSION,
            "standard": metadata.standard,
            "version": metadata.version,
            "substandard": metadata.substandard,
            "data_source": metadata.data_source,
            "controlled_terminology_packages": metadata.controlled_terminology_packages,
            "define_xml_path": metadata.define_xml_path,
            "stf_path": metadata.stf_path,
            "external_dictionaries": external_dictionaries,
            "warnings": warnings_json(result),
        },
        "Dataset_Details": dataset_details(result),
        "Issue_Summary": summary.entries(),
        "Issue_Details": details,
        "Rules_Report": rules_report,
        "Artifact_Hashes": artifact_hashes_json(result),
    })
}

fn warnings_json(result: &BatchValidationResult) -> Vec<Value> {
    let attribute = result.attribute_diagnostics.iter().map(|diagnostic| {
        json!({
            "kind": "attribute",
            "attribute": diagnostic.attribute,
            "message": diagnostic.message,
            "path": diagnostic.path.as_ref().map(|path| path.display().to_string()),
        })
    });
    let reference = result.reference_diagnostics.iter().map(|diagnostic| {
        json!({
            "kind": "reference",
            "code": diagnostic.code,
            "message": diagnostic.message,
            "path": diagnostic.path.as_ref().map(|path| path.display().to_string()),
        })
    });
    let dataset = result.dataset_diagnostics.iter().map(|diagnostic| {
        json!({
            "kind": "dataset",
            "code": diagnostic.code,
            "message": diagnostic.message,
            "path": diagnostic.path.display().to_string(),
        })
    });
    let rule = result.rule_diagnostics.iter().map(|diagnostic| {
        json!({
            "kind": "rule",
            "code": diagnostic.code,
            "message": diagnostic.message,
            "path": diagnostic.path.display().to_string(),
        })
    });
    attribute
        .chain(reference)
        .chain(dataset)
        .chain(rule)
        .collect()
}

/// Builds the single stdout JSON envelope for a completed validation.
pub fn build_stdout_envelope(
    result: &BatchValidationResult,
    payload: &Value,
    output_paths: &[PathBuf],
) -> Value {
    let issue_summary = payload["Issue_Summary"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let total_issues = issue_summary
        .iter()
        .map(|entry| entry["issues"].as_u64().unwrap_or(0))
        .sum::<u64>();
    let rules_with_issue: std::collections::HashSet<&str> = issue_summary
        .iter()
        .filter_map(|entry| entry["core_id"].as_str())
        .collect();
    let mut with_issues = 0u64;
    let mut passed = 0u64;
    let mut failed = 0u64;
    let mut skipped = 0u64;
    let mut incomplete = 0u64;
    let mut unsupported = 0u64;
    let mut error = 0u64;
    for rule in &result.rules {
        let (execution_status, outcome) = aggregate_rule_execution(&rule.report);
        if rules_with_issue.contains(rule.rule_id.as_str()) {
            with_issues += 1;
        }
        match execution_status {
            ExecutionStatus::Error => error += 1,
            ExecutionStatus::Unsupported => unsupported += 1,
            ExecutionStatus::Incomplete => incomplete += 1,
            ExecutionStatus::Succeeded => match outcome {
                Some(CheckOutcome::Fail) => failed += 1,
                Some(CheckOutcome::Skip) => skipped += 1,
                _ => passed += 1,
            },
        }
    }
    let summary = json!({
        "total_rules": result.rules.len(),
        "rules_with_issues": with_issues,
        "total_issues": total_issues,
        "passed_rules": passed,
        "failed_rules": failed,
        "skipped_rules": skipped,
        "incomplete_rules": incomplete,
        "unsupported_rules": unsupported,
        "error_rules": error,
        "total_datasets": result.datasets.len(),
    });
    let mut envelope = json!({
        "report_paths": output_paths
            .iter()
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>(),
        "summary": summary,
        "warnings": warnings_json(result),
    });
    if output_paths.is_empty() {
        envelope["payload"] = payload.clone();
    }
    envelope
}
