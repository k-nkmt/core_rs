//! Reusable validation execution and output-path safety for the `core-rs` CLI.

use crate::batch::{
    BatchValidationError, BatchValidationRequest, BatchValidationResult, TableCachePolicy,
    run_batch_validation,
};
use crate::catalog::RuleFormat;
use crate::catalog::RuleSelectionRequest;
use crate::references::{ExternalDictionaryPaths, ReferenceRequest};
use crate::report::{ReportMetadata, build_stdout_envelope, build_validation_report};
use core_rs::Budget;
use core_rs_io::{DatasetReadOptions, SubmissionInput, SubmissionInventory};
use serde_json::Value;
use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

/// CLI-shaped validation inputs, independent of process argument parsing.
#[derive(Debug, Clone)]
pub struct ValidateOptions {
    pub standard: Option<String>,
    pub version: Option<String>,
    pub substandard: Option<String>,
    pub data: Option<PathBuf>,
    pub filetypes: Vec<String>,
    pub dataset_paths: Vec<PathBuf>,
    pub define_xml_path: Option<PathBuf>,
    pub stf_path: Option<PathBuf>,
    pub extra_tables: Vec<(String, PathBuf)>,
    pub rules: Vec<String>,
    pub exclude_rules: Vec<String>,
    pub local_rules: Vec<PathBuf>,
    pub rule_format: RuleFormat,
    pub controlled_terminology_packages: Vec<String>,
    pub ct_environment: Option<String>,
    pub dictionaries: ExternalDictionaryPaths,
    pub cache: Option<PathBuf>,
    pub output: Option<PathBuf>,
    pub output_formats: Vec<String>,
    pub table_cache: TableCachePolicy,
    pub empty_to_null: bool,
    pub skip_invalid_datasets: bool,
}

impl Default for ValidateOptions {
    fn default() -> Self {
        Self {
            standard: None,
            version: None,
            substandard: None,
            data: None,
            filetypes: Vec::new(),
            dataset_paths: Vec::new(),
            define_xml_path: None,
            stf_path: None,
            extra_tables: Vec::new(),
            rules: Vec::new(),
            exclude_rules: Vec::new(),
            local_rules: Vec::new(),
            rule_format: RuleFormat::Cdisc,
            controlled_terminology_packages: Vec::new(),
            ct_environment: None,
            dictionaries: ExternalDictionaryPaths::default(),
            cache: None,
            output: None,
            output_formats: vec!["JSON".to_string()],
            table_cache: TableCachePolicy::SharedAcrossRun,
            empty_to_null: true,
            skip_invalid_datasets: false,
        }
    }
}

/// A validation configuration, input, execution, serialization, or output failure.
#[derive(Debug)]
pub enum ValidateError {
    Config(String),
    Batch(BatchValidationError),
    Output { path: PathBuf, message: String },
    Json(String),
}

impl fmt::Display for ValidateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(message) => write!(f, "invalid validate configuration: {message}"),
            Self::Batch(error) => write!(f, "{error}"),
            Self::Output { path, message } => {
                write!(f, "invalid output {}: {message}", path.display())
            }
            Self::Json(message) => write!(f, "cannot serialize validation report: {message}"),
        }
    }
}
impl std::error::Error for ValidateError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Batch(error) => Some(error),
            _ => None,
        }
    }
}
impl From<BatchValidationError> for ValidateError {
    fn from(error: BatchValidationError) -> Self {
        Self::Batch(error)
    }
}

/// One validation report output format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum OutputFormat {
    Json,
    Xlsx,
}

/// Parses CLI `-of` tokens (repeated flags and comma-separated values) into canonical order.
pub fn parse_output_formats(tokens: &[String]) -> Result<Vec<OutputFormat>, ValidateError> {
    let mut formats = Vec::new();
    for token in tokens {
        for part in token.split(',') {
            let trimmed = part.trim();
            match trimmed.to_ascii_lowercase().as_str() {
                "json" => formats.push(OutputFormat::Json),
                "xlsx" => formats.push(OutputFormat::Xlsx),
                _ => {
                    return Err(ValidateError::Config(format!(
                        "unsupported output format {trimmed:?}; supported formats: JSON, XLSX"
                    )));
                }
            }
        }
    }
    if formats.is_empty() {
        formats.push(OutputFormat::Json);
    }
    formats.sort();
    formats.dedup();
    Ok(formats)
}

/// The completed validation, its report payload/envelope, and the confirmed output paths.
pub struct ValidateExecution {
    pub result: BatchValidationResult,
    pub payload: Value,
    pub envelope: Value,
    pub output_paths: Vec<PathBuf>,
    pub envelope_json: String,
}

fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| value.eq_ignore_ascii_case(extension))
}

/// Resolves the output JSON path: append `.json` only when absent and normalize the parent.
pub fn resolve_output_path(raw: &Path) -> Result<PathBuf, ValidateError> {
    resolve_with_extension(raw, "json")
}

fn resolve_with_extension(raw: &Path, extension: &str) -> Result<PathBuf, ValidateError> {
    let with_extension = if has_extension(raw, extension) {
        raw.to_path_buf()
    } else {
        let mut text: OsString = raw.as_os_str().to_os_string();
        text.push(".");
        text.push(extension);
        PathBuf::from(text)
    };
    let parent = with_extension
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let canonical_parent =
        std::fs::canonicalize(parent).map_err(|error| ValidateError::Output {
            path: with_extension.clone(),
            message: format!(
                "parent directory {} cannot be resolved: {error}",
                parent.display()
            ),
        })?;
    let Some(file_name) = with_extension.file_name() else {
        return Err(ValidateError::Output {
            path: with_extension,
            message: "the output path has no file name".to_string(),
        });
    };
    Ok(canonical_parent.join(file_name))
}

/// Resolves one output path per format: shared stem for multi-format, format extension otherwise.
pub fn resolve_output_paths(
    raw: &Path,
    formats: &[OutputFormat],
) -> Result<Vec<(OutputFormat, PathBuf)>, ValidateError> {
    if formats.len() == 1 {
        let extension = match formats[0] {
            OutputFormat::Json => "json",
            OutputFormat::Xlsx => "xlsx",
        };
        return Ok(vec![(formats[0], resolve_with_extension(raw, extension)?)]);
    }
    let mut stem: OsString = raw.as_os_str().to_os_string();
    if has_extension(raw, "json") || has_extension(raw, "xlsx") {
        if let Some(file_stem) = raw.file_stem() {
            let mut base = raw
                .parent()
                .map_or_else(PathBuf::new, |parent| parent.to_path_buf());
            base.push(file_stem);
            stem = base.into_os_string();
        }
    }
    let mut resolved = Vec::new();
    for format in formats {
        let extension = match format {
            OutputFormat::Json => "json",
            OutputFormat::Xlsx => "xlsx",
        };
        let mut text = stem.clone();
        text.push(".");
        text.push(extension);
        resolved.push((
            *format,
            resolve_with_extension(&PathBuf::from(&text), extension)?,
        ));
    }
    Ok(resolved)
}

fn normalized_existing_or_lexical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| {
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let canonical_parent =
            std::fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
        path.file_name()
            .map_or_else(|| path.to_path_buf(), |name| canonical_parent.join(name))
    })
}

/// Rejects an output path colliding with a protected input or overwriting a non-report file.
pub fn validate_output_target(
    output: &Path,
    protected_inputs: &[PathBuf],
) -> Result<(), ValidateError> {
    let normalized_output = normalized_existing_or_lexical(output);
    for input in protected_inputs {
        if input.is_file() && normalized_output == normalized_existing_or_lexical(input) {
            return Err(ValidateError::Output {
                path: output.to_path_buf(),
                message: format!("the output path collides with input {}", input.display()),
            });
        }
    }
    if output.exists() {
        let bytes = std::fs::read(output).map_err(|error| ValidateError::Output {
            path: output.to_path_buf(),
            message: format!("cannot inspect existing file: {error}"),
        })?;
        if has_extension(output, "json") && !SubmissionInventory::is_validation_report_json(&bytes)
        {
            return Err(ValidateError::Output {
                path: output.to_path_buf(),
                message: "the existing file is not a confirmed validation report JSON".to_string(),
            });
        }
        if has_extension(output, "xlsx") && !crate::xlsx::is_validation_report_xlsx(&bytes) {
            return Err(ValidateError::Output {
                path: output.to_path_buf(),
                message: "the existing file is not a confirmed validation report XLSX".to_string(),
            });
        }
    }
    Ok(())
}

fn ct_tokens(options: &ValidateOptions) -> Vec<String> {
    let mut values = options.controlled_terminology_packages.clone();
    if let Some(environment) = &options.ct_environment {
        values.extend(
            environment
                .split([',', ';', ' ', '\t', '\n', '\r'])
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string),
        );
    }
    values
}

fn dictionary_entries(dictionaries: &ExternalDictionaryPaths) -> Vec<(String, String)> {
    [
        ("whodrug", &dictionaries.whodrug),
        ("meddra", &dictionaries.meddra),
        ("loinc", &dictionaries.loinc),
        ("medrt", &dictionaries.medrt),
        ("unii", &dictionaries.unii),
        ("snomed", &dictionaries.snomed),
    ]
    .into_iter()
    .filter_map(|(name, path)| {
        path.as_ref()
            .map(|path| (name.to_string(), path.display().to_string()))
    })
    .collect()
}

fn report_metadata(options: &ValidateOptions) -> ReportMetadata {
    let data_source = if let Some(data) = &options.data {
        Some(data.display().to_string())
    } else if !options.dataset_paths.is_empty() {
        Some(
            options
                .dataset_paths
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(","),
        )
    } else {
        None
    };
    ReportMetadata {
        standard: options.standard.clone(),
        version: options.version.clone(),
        substandard: options.substandard.clone(),
        data_source,
        controlled_terminology_packages: ct_tokens(options),
        define_xml_path: options
            .define_xml_path
            .as_ref()
            .map(|path| path.display().to_string()),
        stf_path: options
            .stf_path
            .as_ref()
            .map(|path| path.display().to_string()),
        external_dictionaries: dictionary_entries(&options.dictionaries),
    }
}

fn protected_input_paths(
    result: &BatchValidationResult,
    options: &ValidateOptions,
) -> Vec<PathBuf> {
    let mut paths = result
        .datasets
        .iter()
        .map(|dataset| dataset.path.clone())
        .collect::<Vec<_>>();
    paths.extend(options.define_xml_path.iter().cloned());
    paths.extend(options.stf_path.iter().cloned());
    paths.extend(
        options
            .local_rules
            .iter()
            .filter(|path| path.is_file())
            .cloned(),
    );
    paths
}

/// Runs validation, validates output safety, writes requested reports, and builds stdout JSON.
pub fn execute_validate(options: &ValidateOptions) -> Result<ValidateExecution, ValidateError> {
    let formats = parse_output_formats(&options.output_formats)?;
    if formats.contains(&OutputFormat::Xlsx) && options.output.is_none() {
        return Err(ValidateError::Config(
            "XLSX output format requires -o / --output".to_string(),
        ));
    }
    let submission = SubmissionInput::from_cli(
        options.data.clone(),
        options.dataset_paths.clone(),
        options.filetypes.clone(),
    )
    .map_err(BatchValidationError::Submission)?;
    let catalog_for_rules = if options.standard.is_some() || options.version.is_some() {
        options.cache.clone()
    } else {
        None
    };
    let request = BatchValidationRequest {
        submission,
        rules: RuleSelectionRequest {
            catalog_dir: catalog_for_rules,
            standard: options.standard.clone(),
            version: options.version.clone(),
            substandard: options.substandard.clone(),
            local_rules: options.local_rules.clone(),
            include_rules: options.rules.clone(),
            exclude_rules: options.exclude_rules.clone(),
            format: options.rule_format,
        },
        references: ReferenceRequest {
            catalog_dir: options.cache.clone(),
            standard: options.standard.clone(),
            version: options.version.clone(),
            substandard: options.substandard.clone(),
            define_xml: options.define_xml_path.clone(),
            stf_xml: options.stf_path.clone(),
            extra_tables: options.extra_tables.clone(),
            ct_packages: options.controlled_terminology_packages.clone(),
            ct_environment: options.ct_environment.clone(),
            dictionaries: options.dictionaries.clone(),
        },
        budget: Budget::default(),
        table_cache: options.table_cache,
        read_options: DatasetReadOptions {
            empty_to_null: options.empty_to_null,
        },
        skip_invalid_datasets: options.skip_invalid_datasets,
    };
    let result = run_batch_validation(&request)?;
    let targets = match options.output.as_deref() {
        Some(raw) => resolve_output_paths(raw, &formats)?,
        None => Vec::new(),
    };
    let protected = protected_input_paths(&result, options);
    for (_, path) in &targets {
        validate_output_target(path, &protected)?;
    }
    let payload = build_validation_report(&result, &report_metadata(options));
    let output_paths = targets
        .iter()
        .map(|(_, path)| path.clone())
        .collect::<Vec<_>>();
    let envelope = build_stdout_envelope(&result, &payload, &output_paths);
    let envelope_json =
        serde_json::to_string(&envelope).map_err(|error| ValidateError::Json(error.to_string()))?;
    for (format, path) in &targets {
        match format {
            OutputFormat::Json => {
                let mut bytes = serde_json::to_vec_pretty(&payload)
                    .map_err(|error| ValidateError::Json(error.to_string()))?;
                bytes.push(b'\n');
                std::fs::write(path, bytes).map_err(|error| ValidateError::Output {
                    path: path.clone(),
                    message: format!("cannot write output: {error}"),
                })?;
            }
            OutputFormat::Xlsx => {
                let bytes =
                    crate::xlsx::build_validation_report_xlsx_bytes(&payload).map_err(|error| {
                        ValidateError::Output {
                            path: path.clone(),
                            message: format!("cannot build XLSX workbook: {error}"),
                        }
                    })?;
                std::fs::write(path, bytes).map_err(|error| ValidateError::Output {
                    path: path.clone(),
                    message: format!("cannot write output: {error}"),
                })?;
            }
        }
    }
    Ok(ValidateExecution {
        result,
        payload,
        envelope,
        output_paths,
        envelope_json,
    })
}
