//! Sequential bulk rule evaluation over one finalized submission inventory.

use crate::catalog::{
    CatalogError, ResourceSource, RuleFormat, RuleSelectionDiagnostic, RuleSelectionRequest,
    SelectedRule, select_rules_with_diagnostics,
};
use crate::references::{
    LoadedReferences, ReferenceDiagnostic, ReferenceError, ReferenceProvenance, ReferenceRequest,
    load_references,
};
use core_rs::{Budget, SubmissionReport};
use core_rs_io::{
    AttributeDiagnostic, DatasetExclusionDiagnostic, DatasetFormat, DatasetReadOptions, ReadError,
    SubmissionInput, SubmissionInputError, SubmissionInventory, read_dataset_with_options,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;

/// How dataset Arrow tables are served to rules.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TableCachePolicy {
    /// Decode each needed dataset at most once and reuse its Arrow buffers for every rule.
    #[default]
    SharedAcrossRun,
    /// Decode each needed dataset once per rule and drop rule-held buffers at rule end.
    PerRule,
}

/// Inputs for one offline batch validation run.
pub struct BatchValidationRequest {
    pub submission: SubmissionInput,
    pub rules: RuleSelectionRequest,
    pub references: ReferenceRequest,
    pub budget: Budget,
    pub table_cache: TableCachePolicy,
    pub read_options: DatasetReadOptions,
    /// Exclude unreadable dataset files instead of failing the whole run.
    pub skip_invalid_datasets: bool,
}

/// Counts and retained-memory measurements for batch execution.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BatchExecutionMetrics {
    pub datasets_decoded: usize,
    pub table_loads_served: usize,
    pub retained_arrow_bytes: usize,
}

/// Row-level key columns (`USUBJID` / `{DOMAIN}SEQ`) for one physical row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RowKeyEntry {
    pub usubjid: Option<String>,
    pub seq: Option<i64>,
}

/// File and derived metadata for one physical submitted dataset.
///
/// This summary deliberately owns no Arrow batch buffers.
#[derive(Debug, Clone, PartialEq)]
pub struct DatasetSummary {
    pub id: String,
    pub path: PathBuf,
    pub file_name: String,
    pub file_size: i64,
    pub format: DatasetFormat,
    pub dataset_name: String,
    pub dataset_label: Option<String>,
    pub domain: Option<String>,
    pub dataset_kind: Option<core_rs::DatasetKind>,
    pub parent_domain: Option<String>,
    pub item_group_oid: Option<String>,
    pub row_count: usize,
    /// Lowercase hex SHA-256 of the raw dataset file for full reads.
    pub sha256: Option<String>,
}

/// One rule's completed execution report and catalog/local provenance.
pub struct RuleExecutionResult {
    pub rule_id: String,
    pub format: RuleFormat,
    pub local: bool,
    pub rule_path: PathBuf,
    pub source: Option<ResourceSource>,
    pub report: SubmissionReport,
    /// Byte length of the rule YAML source.
    pub file_size: Option<u64>,
}

/// The result of one batch validation run.
pub struct BatchValidationResult {
    pub datasets: Vec<DatasetSummary>,
    pub rules: Vec<RuleExecutionResult>,
    pub attribute_diagnostics: Vec<AttributeDiagnostic>,
    pub reference_diagnostics: Vec<ReferenceDiagnostic>,
    /// Dataset files excluded by `--skip-invalid-datasets`.
    pub dataset_diagnostics: Vec<DatasetExclusionDiagnostic>,
    pub provenance: ReferenceProvenance,
    pub metrics: BatchExecutionMetrics,
    /// Physical dataset id -> 1-based row number -> row key columns, for rows
    /// referenced by record/group findings.
    pub row_keys: HashMap<String, HashMap<u64, RowKeyEntry>>,
    /// Rule files skipped during selection (malformed YAML, missing
    /// `Core.Id`) — validation continued with the remaining rules.
    pub rule_diagnostics: Vec<RuleSelectionDiagnostic>,
}

/// Fatal batch setup or table-loading failure.
#[derive(Debug)]
pub enum BatchValidationError {
    Submission(SubmissionInputError),
    Catalog(CatalogError),
    Reference(ReferenceError),
    TableLoad(ReadError),
}

impl fmt::Display for BatchValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Submission(error) => write!(f, "submission input failed: {error}"),
            Self::Catalog(error) => write!(f, "rule catalog failed: {error}"),
            Self::Reference(error) => write!(f, "reference loading failed: {error}"),
            Self::TableLoad(error) => write!(f, "dataset table loading failed: {error}"),
        }
    }
}
impl std::error::Error for BatchValidationError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Submission(error) => Some(error),
            Self::Catalog(error) => Some(error),
            Self::Reference(error) => Some(error),
            Self::TableLoad(error) => Some(error),
        }
    }
}
impl From<SubmissionInputError> for BatchValidationError {
    fn from(error: SubmissionInputError) -> Self {
        Self::Submission(error)
    }
}
impl From<CatalogError> for BatchValidationError {
    fn from(error: CatalogError) -> Self {
        Self::Catalog(error)
    }
}
impl From<ReferenceError> for BatchValidationError {
    fn from(error: ReferenceError) -> Self {
        Self::Reference(error)
    }
}
impl From<ReadError> for BatchValidationError {
    fn from(error: ReadError) -> Self {
        Self::TableLoad(error)
    }
}

fn dataset_summaries(inventory: &SubmissionInventory) -> Vec<DatasetSummary> {
    inventory
        .datasets()
        .iter()
        .map(|dataset| DatasetSummary {
            id: dataset.id.clone(),
            path: dataset.path.clone(),
            file_name: dataset.file_name.clone(),
            file_size: dataset.metadata.file_size,
            format: dataset.metadata.format,
            dataset_name: dataset.metadata.dataset_name.clone(),
            dataset_label: dataset.metadata.dataset_label.clone(),
            domain: dataset.derived.domain.clone(),
            dataset_kind: dataset.derived.dataset_kind,
            parent_domain: dataset.derived.parent_domain.clone(),
            item_group_oid: dataset.metadata.item_group_oid.clone(),
            row_count: dataset.row_count,
            sha256: dataset.metadata.sha256.clone(),
        })
        .collect()
}

fn batches_bytes(batches: &[arrow_array::RecordBatch]) -> usize {
    batches
        .iter()
        .map(arrow_array::RecordBatch::get_array_memory_size)
        .sum()
}

fn load_dataset_batches(
    inventory: &SubmissionInventory,
    id: &str,
    read_options: &DatasetReadOptions,
) -> Result<Option<(Vec<arrow_array::RecordBatch>, bool)>, ReadError> {
    let Some(dataset) = inventory.dataset_by_id(id) else {
        return Ok(None);
    };
    if let Some(batches) = dataset.batches.as_ref() {
        return Ok(Some((batches.clone(), false)));
    }
    let read = read_dataset_with_options(&dataset.path, read_options)?;
    Ok(Some((read.batches, true)))
}

fn evaluate_with_loader(
    rule: &SelectedRule,
    entries: &[core_rs::DatasetEntry<'_>],
    references: &core_rs::ReferenceData,
    budget: &Budget,
    loader: impl FnMut(&str) -> Result<Option<Vec<arrow_array::RecordBatch>>, ReadError>,
) -> Result<SubmissionReport, ReadError> {
    match rule.format {
        RuleFormat::Cdisc => core_rs::evaluate_rule_on_submission_with_references(
            &rule.yaml, entries, references, budget, loader,
        ),
        RuleFormat::Custom => core_rs::evaluate_custom_rule_on_submission(
            &rule.yaml, entries, references, budget, loader,
        ),
    }
}

struct SharedCacheState {
    cached: HashMap<String, Vec<arrow_array::RecordBatch>>,
    current_bytes: usize,
    peak_bytes: usize,
}

struct PerRuleState {
    loaded: HashMap<String, Vec<arrow_array::RecordBatch>>,
    bytes: usize,
}

/// Evaluates already selected rules against an inventory using eager batches when present.
///
/// This compatibility entry point uses default Dataset-JSON conversion options.
pub fn evaluate_rules_on_inventory(
    inventory: &SubmissionInventory,
    rules: &[SelectedRule],
    references: &LoadedReferences,
    budget: &Budget,
    cache_policy: TableCachePolicy,
) -> Result<BatchValidationResult, BatchValidationError> {
    evaluate_rules_on_inventory_with_options(
        inventory,
        rules,
        references,
        budget,
        cache_policy,
        &DatasetReadOptions::default(),
    )
}

/// Evaluates already selected rules with on-demand dataset decoding and explicit read options.
pub fn evaluate_rules_on_inventory_with_options(
    inventory: &SubmissionInventory,
    rules: &[SelectedRule],
    references: &LoadedReferences,
    budget: &Budget,
    cache_policy: TableCachePolicy,
    read_options: &DatasetReadOptions,
) -> Result<BatchValidationResult, BatchValidationError> {
    evaluate_rules_on_inventory_full(
        inventory,
        rules,
        references,
        budget,
        cache_policy,
        read_options,
        Vec::new(),
    )
}

/// Full evaluation entry point carrying dataset-exclusion diagnostics.
pub fn evaluate_rules_on_inventory_full(
    inventory: &SubmissionInventory,
    rules: &[SelectedRule],
    references: &LoadedReferences,
    budget: &Budget,
    cache_policy: TableCachePolicy,
    read_options: &DatasetReadOptions,
    dataset_diagnostics: Vec<DatasetExclusionDiagnostic>,
) -> Result<BatchValidationResult, BatchValidationError> {
    let entries = inventory.dataset_entries();
    let metrics = RefCell::new(BatchExecutionMetrics::default());
    let shared = RefCell::new(SharedCacheState {
        cached: HashMap::new(),
        current_bytes: 0,
        peak_bytes: 0,
    });
    let mut results = Vec::with_capacity(rules.len());

    for rule in rules {
        let report = match cache_policy {
            TableCachePolicy::SharedAcrossRun => {
                let loader = |id: &str| {
                    metrics.borrow_mut().table_loads_served += 1;
                    if let Some(batches) = shared.borrow().cached.get(id) {
                        return Ok(Some(batches.clone()));
                    }
                    let Some((batches, decoded_from_disk)) =
                        load_dataset_batches(inventory, id, read_options)?
                    else {
                        return Ok(None);
                    };
                    let bytes = batches_bytes(&batches);
                    let mut shared = shared.borrow_mut();
                    let mut metrics = metrics.borrow_mut();
                    if decoded_from_disk {
                        metrics.datasets_decoded += 1;
                    }
                    shared.current_bytes += bytes;
                    shared.peak_bytes = shared.peak_bytes.max(shared.current_bytes);
                    metrics.retained_arrow_bytes = shared.peak_bytes;
                    shared.cached.insert(id.to_string(), batches.clone());
                    Ok(Some(batches))
                };
                evaluate_with_loader(rule, &entries, &references.reference_data, budget, loader)
            }
            TableCachePolicy::PerRule => {
                let state = RefCell::new(PerRuleState {
                    loaded: HashMap::new(),
                    bytes: 0,
                });
                let loader = |id: &str| {
                    metrics.borrow_mut().table_loads_served += 1;
                    if let Some(batches) = state.borrow().loaded.get(id) {
                        return Ok(Some(batches.clone()));
                    }
                    let Some((batches, decoded_from_disk)) =
                        load_dataset_batches(inventory, id, read_options)?
                    else {
                        return Ok(None);
                    };
                    let bytes = batches_bytes(&batches);
                    let mut state = state.borrow_mut();
                    let mut metrics = metrics.borrow_mut();
                    if decoded_from_disk {
                        metrics.datasets_decoded += 1;
                    }
                    state.bytes += bytes;
                    metrics.retained_arrow_bytes = metrics.retained_arrow_bytes.max(state.bytes);
                    state.loaded.insert(id.to_string(), batches.clone());
                    Ok(Some(batches))
                };
                evaluate_with_loader(rule, &entries, &references.reference_data, budget, loader)
            }
        }
        .map_err(BatchValidationError::TableLoad)?;
        results.push(RuleExecutionResult {
            rule_id: rule.id.clone(),
            format: rule.format,
            local: rule.local,
            rule_path: rule.path.clone(),
            source: rule.source.clone(),
            report,
            file_size: Some(rule.yaml.len() as u64),
        });
    }

    let metrics = metrics.into_inner();
    let row_keys = extract_all_row_keys(
        inventory,
        &results,
        cache_policy,
        &shared.borrow(),
        read_options,
    );
    Ok(BatchValidationResult {
        datasets: dataset_summaries(inventory),
        rules: results,
        attribute_diagnostics: inventory.diagnostics().to_vec(),
        reference_diagnostics: references.diagnostics.clone(),
        dataset_diagnostics,
        provenance: references.provenance.clone(),
        metrics,
        row_keys,
        rule_diagnostics: Vec::new(),
    })
}

use arrow_array::Array;

fn string_at(array: &arrow_array::ArrayRef, row: usize) -> Option<String> {
    use arrow_array::{LargeStringArray, StringArray, StringViewArray};
    use arrow_schema::DataType;
    if array.is_null(row) {
        return None;
    }
    let text: Option<String> = match array.data_type() {
        DataType::Utf8 => array
            .as_any()
            .downcast_ref::<StringArray>()
            .map(|a| a.value(row).to_string()),
        DataType::LargeUtf8 => array
            .as_any()
            .downcast_ref::<LargeStringArray>()
            .map(|a| a.value(row).to_string()),
        DataType::Utf8View => array
            .as_any()
            .downcast_ref::<StringViewArray>()
            .map(|a| a.value(row).to_string()),
        DataType::Dictionary(_, value_type) if matches!(value_type.as_ref(), DataType::Utf8) => {
            dictionary_string_at(array, row)
        }
        DataType::Int8 | DataType::Int16 | DataType::Int32 | DataType::Int64 => {
            numeric_string_at(array, row)
        }
        DataType::UInt8 | DataType::UInt16 | DataType::UInt32 | DataType::UInt64 => {
            numeric_string_at(array, row)
        }
        DataType::Float32 | DataType::Float64 => numeric_string_at(array, row),
        _ => None,
    };
    text.filter(|text| !text.is_empty())
}

fn dictionary_string_at(array: &arrow_array::ArrayRef, row: usize) -> Option<String> {
    use arrow_array::StringArray;
    use arrow_schema::DataType;
    macro_rules! dict_lookup {
        ($arr_ty:ty) => {{
            let typed = array.as_any().downcast_ref::<$arr_ty>()?;
            let key = typed.key(row)?;
            let values = typed.values();
            let strings = values.as_any().downcast_ref::<StringArray>()?;
            Some(strings.value(key as usize).to_string())
        }};
    }
    match array.data_type() {
        DataType::Dictionary(key_type, _) => match key_type.as_ref() {
            DataType::Int8 => {
                dict_lookup!(arrow_array::DictionaryArray<arrow_array::types::Int8Type>)
            }
            DataType::Int16 => {
                dict_lookup!(arrow_array::DictionaryArray<arrow_array::types::Int16Type>)
            }
            DataType::Int32 => {
                dict_lookup!(arrow_array::DictionaryArray<arrow_array::types::Int32Type>)
            }
            DataType::UInt8 => {
                dict_lookup!(arrow_array::DictionaryArray<arrow_array::types::UInt8Type>)
            }
            DataType::UInt16 => {
                dict_lookup!(arrow_array::DictionaryArray<arrow_array::types::UInt16Type>)
            }
            DataType::UInt32 => {
                dict_lookup!(arrow_array::DictionaryArray<arrow_array::types::UInt32Type>)
            }
            _ => None,
        },
        _ => None,
    }
}

fn numeric_string_at(array: &arrow_array::ArrayRef, row: usize) -> Option<String> {
    use arrow_array::{
        Float32Array, Float64Array, Int8Array, Int16Array, Int32Array, Int64Array, UInt8Array,
        UInt16Array, UInt32Array, UInt64Array,
    };
    use arrow_schema::DataType;
    match array.data_type() {
        DataType::Int8 => Some(
            array
                .as_any()
                .downcast_ref::<Int8Array>()?
                .value(row)
                .to_string(),
        ),
        DataType::Int16 => Some(
            array
                .as_any()
                .downcast_ref::<Int16Array>()?
                .value(row)
                .to_string(),
        ),
        DataType::Int32 => Some(
            array
                .as_any()
                .downcast_ref::<Int32Array>()?
                .value(row)
                .to_string(),
        ),
        DataType::Int64 => Some(
            array
                .as_any()
                .downcast_ref::<Int64Array>()?
                .value(row)
                .to_string(),
        ),
        DataType::UInt8 => Some(
            array
                .as_any()
                .downcast_ref::<UInt8Array>()?
                .value(row)
                .to_string(),
        ),
        DataType::UInt16 => Some(
            array
                .as_any()
                .downcast_ref::<UInt16Array>()?
                .value(row)
                .to_string(),
        ),
        DataType::UInt32 => Some(
            array
                .as_any()
                .downcast_ref::<UInt32Array>()?
                .value(row)
                .to_string(),
        ),
        DataType::UInt64 => Some(
            array
                .as_any()
                .downcast_ref::<UInt64Array>()?
                .value(row)
                .to_string(),
        ),
        DataType::Float32 => Some(
            array
                .as_any()
                .downcast_ref::<Float32Array>()?
                .value(row)
                .to_string(),
        ),
        DataType::Float64 => Some(
            array
                .as_any()
                .downcast_ref::<Float64Array>()?
                .value(row)
                .to_string(),
        ),
        _ => None,
    }
}

fn seq_at(array: &arrow_array::ArrayRef, row: usize) -> Option<i64> {
    use arrow_array::{
        Decimal128Array, Float32Array, Float64Array, Int8Array, Int16Array, Int32Array, Int64Array,
        UInt8Array, UInt16Array, UInt32Array, UInt64Array,
    };
    use arrow_schema::DataType;
    if array.is_null(row) {
        return None;
    }
    match array.data_type() {
        DataType::Int8 => Some(
            array
                .as_any()
                .downcast_ref::<Int8Array>()?
                .value(row)
                .into(),
        ),
        DataType::Int16 => Some(
            array
                .as_any()
                .downcast_ref::<Int16Array>()?
                .value(row)
                .into(),
        ),
        DataType::Int32 => Some(
            array
                .as_any()
                .downcast_ref::<Int32Array>()?
                .value(row)
                .into(),
        ),
        DataType::Int64 => Some(array.as_any().downcast_ref::<Int64Array>()?.value(row)),
        DataType::UInt8 => Some(
            array
                .as_any()
                .downcast_ref::<UInt8Array>()?
                .value(row)
                .into(),
        ),
        DataType::UInt16 => Some(
            array
                .as_any()
                .downcast_ref::<UInt16Array>()?
                .value(row)
                .into(),
        ),
        DataType::UInt32 => Some(
            array
                .as_any()
                .downcast_ref::<UInt32Array>()?
                .value(row)
                .into(),
        ),
        DataType::UInt64 => {
            let value = array.as_any().downcast_ref::<UInt64Array>()?.value(row);
            i64::try_from(value).ok()
        }
        DataType::Float32 => {
            let value = array.as_any().downcast_ref::<Float32Array>()?.value(row) as f64;
            integral_f64(value)
        }
        DataType::Float64 => {
            let value = array.as_any().downcast_ref::<Float64Array>()?.value(row);
            integral_f64(value)
        }
        DataType::Decimal128(_, scale) => {
            let typed = array.as_any().downcast_ref::<Decimal128Array>()?;
            let coefficient = typed.value(row);
            decimal_integral(coefficient, *scale)
        }
        _ => None,
    }
}

fn integral_f64(value: f64) -> Option<i64> {
    if !value.is_finite() || value.fract() != 0.0 {
        return None;
    }
    if value < i64::MIN as f64 || value > i64::MAX as f64 {
        return None;
    }
    Some(value as i64)
}

fn decimal_integral(coefficient: i128, scale: i8) -> Option<i64> {
    if scale <= 0 {
        let multiplier = 10i128.checked_pow((-scale) as u32)?;
        return i64::try_from(coefficient.checked_mul(multiplier)?).ok();
    }
    let divisor = 10i128.checked_pow(scale as u32)?;
    if coefficient % divisor != 0 {
        return None;
    }
    i64::try_from(coefficient / divisor).ok()
}

/// Resolves a finding `(dataset_id, origin)` to its physical dataset id and
/// 1-based physical row number, mirroring `locate_origin` in the report layer.
fn resolve_physical_row(
    report: &SubmissionReport,
    inventory: &SubmissionInventory,
    dataset_id: &str,
    origin: core_rs::RowOrigin,
) -> (String, u64) {
    if let Some(domain) = report.domain_result(dataset_id) {
        if let Some((input_index, physical_origin)) = domain.source_row(origin) {
            if let Some(dataset) = inventory.datasets().get(input_index) {
                return (dataset.id.clone(), physical_origin.global_row as u64 + 1);
            }
        }
        return (dataset_id.to_string(), origin.global_row as u64 + 1);
    }
    (dataset_id.to_string(), origin.global_row as u64 + 1)
}

/// Collects `(physical dataset id, 1-based row)` pairs referenced by record
/// findings and by the first contributor of each group finding.
fn collect_needed_rows(
    results: &[RuleExecutionResult],
    inventory: &SubmissionInventory,
) -> HashMap<String, Vec<u64>> {
    let mut needed: HashMap<String, std::collections::BTreeSet<u64>> = HashMap::new();
    for result in results {
        let report = &result.report;
        for dataset_report in report.reports() {
            for finding in dataset_report.record_findings() {
                let (id, row) =
                    resolve_physical_row(report, inventory, finding.dataset_id(), finding.origin());
                needed.entry(id).or_default().insert(row);
            }
            for finding in dataset_report.group_findings() {
                if let Some(contributor) = finding.contributors().first() {
                    let (id, row) = resolve_physical_row(
                        report,
                        inventory,
                        contributor.dataset_id(),
                        contributor.origin(),
                    );
                    needed.entry(id).or_default().insert(row);
                }
            }
        }
    }
    needed
        .into_iter()
        .map(|(id, rows)| (id, rows.into_iter().collect()))
        .collect()
}

fn extract_row_keys(
    batches: &[arrow_array::RecordBatch],
    rows: &[u64],
    usubjid_column: Option<usize>,
    seq_column: Option<usize>,
) -> HashMap<u64, RowKeyEntry> {
    use std::collections::BTreeSet;
    let wanted: BTreeSet<u64> = rows.iter().copied().collect();
    let mut out = HashMap::new();
    let mut offset = 0u64;
    for batch in batches {
        let batch_len = batch.num_rows() as u64;
        if batch_len > 0 {
            for row in wanted.range((offset + 1)..=(offset + batch_len)) {
                let row = *row;
                if out.contains_key(&row) {
                    continue;
                }
                let local = (row - offset - 1) as usize;
                let usubjid = usubjid_column
                    .and_then(|index| batch.columns().get(index))
                    .and_then(|array| string_at(array, local));
                let seq = seq_column
                    .and_then(|index| batch.columns().get(index))
                    .and_then(|array| seq_at(array, local));
                out.insert(row, RowKeyEntry { usubjid, seq });
            }
        }
        offset += batch_len;
    }
    out
}

fn extract_all_row_keys(
    inventory: &SubmissionInventory,
    results: &[RuleExecutionResult],
    cache_policy: TableCachePolicy,
    shared: &SharedCacheState,
    read_options: &DatasetReadOptions,
) -> HashMap<String, HashMap<u64, RowKeyEntry>> {
    let needed = collect_needed_rows(results, inventory);
    let mut row_keys = HashMap::new();
    for (id, rows) in needed {
        let Some(dataset) = inventory.dataset_by_id(&id) else {
            continue;
        };
        let batches = if cache_policy == TableCachePolicy::SharedAcrossRun {
            match shared.cached.get(&id) {
                Some(batches) => Some(batches.clone()),
                None => load_dataset_batches(inventory, &id, read_options)
                    .ok()
                    .flatten()
                    .map(|(batches, _)| batches),
            }
        } else {
            load_dataset_batches(inventory, &id, read_options)
                .ok()
                .flatten()
                .map(|(batches, _)| batches)
        };
        let Some(batches) = batches else {
            continue;
        };
        let schema = batches.first().map(arrow_array::RecordBatch::schema);
        let Some(schema) = schema else {
            continue;
        };
        let find_column = |name: &str| {
            schema
                .fields()
                .iter()
                .position(|field| field.name().eq_ignore_ascii_case(name))
        };
        let usubjid_column = find_column("USUBJID");
        let seq_column = dataset
            .derived
            .domain
            .as_deref()
            .filter(|domain| !domain.is_empty())
            .and_then(|domain| find_column(&format!("{}SEQ", domain.to_ascii_uppercase())))
            .or_else(|| find_column("ASEQ"));
        if usubjid_column.is_none() && seq_column.is_none() {
            continue;
        }
        let keys = extract_row_keys(&batches, &rows, usubjid_column, seq_column);
        row_keys.insert(id, keys);
    }
    row_keys
}

/// Selects rules first, then loads lightweight submission metadata, references, and evaluates every rule.
pub fn run_batch_validation(
    request: &BatchValidationRequest,
) -> Result<BatchValidationResult, BatchValidationError> {
    let (rules, rule_diagnostics) =
        select_rules_with_diagnostics(&request.rules).map_err(BatchValidationError::Catalog)?;
    let (inventory, dataset_diagnostics) = SubmissionInventory::load_metadata_validated(
        &request.submission,
        &request.read_options,
        request.skip_invalid_datasets,
    )
    .map_err(BatchValidationError::Submission)?;
    let references = load_references(&request.references, Some(&inventory))
        .map_err(BatchValidationError::Reference)?;
    let mut result = evaluate_rules_on_inventory_full(
        &inventory,
        &rules,
        &references,
        &request.budget,
        request.table_cache,
        &request.read_options,
        dataset_diagnostics,
    )?;
    result.rule_diagnostics = rule_diagnostics;
    Ok(result)
}

#[cfg(test)]
#[path = "batch_tests.rs"]
mod tests;
