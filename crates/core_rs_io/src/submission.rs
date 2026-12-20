//! Submission file discovery and inventory assembly.

use crate::{
    AttributeDiagnostic, DatasetRead, DatasetReadOptions, DerivedDatasetAttributes,
    FileDatasetMetadata, ReadError, derive_dataset_attributes,
    derive_dataset_attributes_from_strings, read_dataset_with_options,
};
use arrow_array::{Array, RecordBatch, StringArray};
use arrow_schema::SchemaRef;
use core_rs::{DatasetEntry, DatasetKind};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};

/// Input files supplied either by directory discovery or by explicit dataset paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubmissionInput {
    /// Discover dataset files recursively under one directory.
    DataDir {
        /// The directory scanned recursively for dataset files.
        dir: PathBuf,
        /// Lowercase extensions selecting the discovered files; empty accepts all.
        filetypes: Vec<String>,
    },
    /// Explicitly listed dataset file paths in submission order.
    DatasetPaths(Vec<PathBuf>),
}

impl SubmissionInput {
    /// Builds CLI-shaped input, rejecting mutually exclusive or absent input sources.
    pub fn from_cli(
        data_dir: Option<PathBuf>,
        dataset_paths: Vec<PathBuf>,
        filetypes: Vec<String>,
    ) -> Result<Self, SubmissionInputError> {
        match (data_dir, dataset_paths.is_empty()) {
            (Some(dir), true) => Ok(Self::DataDir { dir, filetypes }),
            (Some(_), false) => Err(SubmissionInputError::ConflictingInputOptions),
            (None, false) => Ok(Self::DatasetPaths(dataset_paths)),
            (None, true) => Err(SubmissionInputError::MissingInput),
        }
    }
}

/// A submission discovery or assembly failure.
#[derive(Debug, Clone, PartialEq)]
pub enum SubmissionInputError {
    /// Both a data directory and explicit dataset paths were supplied.
    ConflictingInputOptions,
    /// Neither a data directory nor explicit dataset paths were supplied.
    MissingInput,
    /// No supported dataset files were found.
    EmptyDiscovery {
        /// Description of the searched input.
        input: String,
    },
    /// A discovery filetype filter is not a supported dataset extension.
    UnknownFiletype {
        /// The rejected filetype filter as supplied.
        filetype: String,
    },
    /// An explicit dataset path has no supported extension.
    UnknownExtension {
        /// The rejected path.
        path: PathBuf,
    },
    /// A path or directory could not be read.
    UnreadablePath {
        /// The unreadable path.
        path: PathBuf,
        /// The underlying I/O error message.
        message: String,
    },
    /// Two input paths canonicalize to the same file.
    DuplicatePath {
        /// The duplicated path as supplied.
        path: PathBuf,
    },
    /// Two datasets declare the same case-insensitive dataset name.
    DuplicateDatasetName {
        /// The duplicated dataset name as declared.
        name: String,
        /// The path of the first file declaring the name.
        first_path: PathBuf,
        /// The path of the second file declaring the name.
        second_path: PathBuf,
    },
    /// A dataset file failed to read.
    Read {
        /// The underlying read failure.
        error: ReadError,
    },
    /// One or more dataset files failed validation during inventory loading.
    DatasetLoadFailures {
        /// Every failed `(path, message)` pair in discovery order.
        failures: Vec<(PathBuf, String)>,
    },
    /// Split members of one domain declare conflicting study identifiers.
    ConflictingStudyIds {
        /// The split domain the conflict was detected in.
        domain: String,
        /// The conflicting attribute: `STUDYID` or `studyOID`.
        attribute: &'static str,
        /// The conflicting `(path, value)` pairs in discovery order.
        values: Vec<(PathBuf, String)>,
    },
}

impl fmt::Display for SubmissionInputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ConflictingInputOptions => write!(
                f,
                "data directory and explicit dataset paths cannot be combined"
            ),
            Self::MissingInput => write!(
                f,
                "either a data directory or explicit dataset paths are required"
            ),
            Self::EmptyDiscovery { input } => {
                write!(f, "no supported dataset files found in {input}")
            }
            Self::UnknownFiletype { filetype } => {
                write!(f, "unsupported dataset filetype {filetype:?}")
            }
            Self::UnknownExtension { path } => write!(
                f,
                "unsupported dataset file extension for {}",
                path.display()
            ),
            Self::UnreadablePath { path, message } => {
                write!(f, "cannot read {}: {message}", path.display())
            }
            Self::DuplicatePath { path } => write!(f, "duplicate dataset path {}", path.display()),
            Self::DuplicateDatasetName {
                name,
                first_path,
                second_path,
            } => write!(
                f,
                "duplicate dataset name {name:?} in {} and {}",
                first_path.display(),
                second_path.display()
            ),
            Self::Read { error } => write!(f, "{error}"),
            Self::DatasetLoadFailures { failures } => {
                write!(
                    f,
                    "{} dataset file{} failed to load:",
                    failures.len(),
                    if failures.len() == 1 { "" } else { "s" }
                )?;
                for (path, message) in failures {
                    write!(f, " {}: {message};", path.display())?;
                }
                Ok(())
            }
            Self::ConflictingStudyIds {
                domain,
                attribute,
                values,
            } => {
                write!(
                    f,
                    "conflicting {attribute} values across split domain {domain:?}:"
                )?;
                for (path, value) in values {
                    write!(f, " {value:?} in {}", path.display())?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for SubmissionInputError {}

impl From<ReadError> for SubmissionInputError {
    fn from(error: ReadError) -> Self {
        Self::Read { error }
    }
}

/// A dataset file excluded from validation because it could not be loaded
/// or because its split-domain family is incomplete.
#[derive(Debug, Clone, PartialEq)]
pub struct DatasetExclusionDiagnostic {
    /// The excluded file path.
    pub path: PathBuf,
    /// The excluded file's base name.
    pub file_name: String,
    /// `dataset_load_failed` or `split_domain_incomplete`.
    pub code: &'static str,
    /// Human-readable explanation.
    pub message: String,
}

/// One physical dataset in a submission inventory.
#[derive(Debug, Clone)]
pub struct SubmittedDataset {
    /// The inventory identifier: the declared dataset name.
    pub id: String,
    /// The file path the dataset was read from.
    pub path: PathBuf,
    /// The file's base name, falling back to the full path display.
    pub file_name: String,
    /// The file-derived dataset metadata.
    pub metadata: FileDatasetMetadata,
    /// The derived scope attributes and their non-fatal diagnostics.
    pub derived: DerivedDatasetAttributes,
    /// The dataset's Arrow schema, including variable metadata.
    pub schema: SchemaRef,
    /// Eager Arrow batches when explicitly requested. Metadata-only inventories retain none.
    pub batches: Option<Vec<RecordBatch>>,
    /// The total number of data rows in the file.
    pub row_count: usize,
    /// Distinct non-empty `STUDYID` values observed in the dataset.
    pub study_ids: Vec<String>,
    /// Distinct TSVCDVER values for the TS dataset, extracted without retaining Arrow data.
    pub ts_ct_versions: Vec<String>,
}

/// A loaded submission inventory in deterministic physical-file order.
#[derive(Debug, Clone)]
pub struct SubmissionInventory {
    /// The physical datasets in deterministic file order.
    pub datasets: Vec<SubmittedDataset>,
    /// Non-fatal attribute-derivation diagnostics across all datasets.
    pub diagnostics: Vec<AttributeDiagnostic>,
}

impl SubmissionInventory {
    /// Discovers, eagerly reads, validates, and annotates all submission datasets.
    pub fn load(input: &SubmissionInput) -> Result<Self, SubmissionInputError> {
        Self::load_with_options(input, &DatasetReadOptions::default())
    }

    /// Discovers and eagerly reads all submission datasets with conversion options.
    pub fn load_with_options(
        input: &SubmissionInput,
        options: &DatasetReadOptions,
    ) -> Result<Self, SubmissionInputError> {
        let paths = checked_paths(input)?;
        let mut datasets = Vec::with_capacity(paths.len());
        let mut names: HashMap<String, PathBuf> = HashMap::new();
        for path in paths {
            let read =
                read_dataset_with_options(&path, options).map_err(SubmissionInputError::from)?;
            let dataset = submitted_dataset(path, read);
            check_duplicate_name(&mut names, &dataset)?;
            datasets.push(dataset);
        }
        finish_inventory(datasets)
    }

    /// Discovers submission metadata and file-derived attributes without retaining Arrow rows.
    ///
    /// Each file is opened at most once for XPT. Dataset-JSON files are additionally
    /// decode-validated once (buffers dropped immediately) so cell-level type errors
    /// surface at inventory time rather than mid-validation. Every per-file load
    /// failure across all candidates is collected and reported together.
    pub fn load_metadata_with_options(
        input: &SubmissionInput,
        options: &DatasetReadOptions,
    ) -> Result<Self, SubmissionInputError> {
        let (inventory, _) = Self::load_metadata_validated(input, options, false)?;
        Ok(inventory)
    }

    /// Metadata inventory loading with upfront per-file validation.
    ///
    /// With `skip_invalid == false` every file must validate; all failures are
    /// reported together as `DatasetLoadFailures`. With `skip_invalid == true`
    /// failed files are excluded and returned as diagnostics; surviving members
    /// of an incomplete split-domain family are excluded with them.
    pub fn load_metadata_validated(
        input: &SubmissionInput,
        options: &DatasetReadOptions,
        skip_invalid: bool,
    ) -> Result<(Self, Vec<DatasetExclusionDiagnostic>), SubmissionInputError> {
        let paths = checked_paths(input)?;
        let mut inspected = Vec::with_capacity(paths.len());
        let mut failures: Vec<(PathBuf, String)> = Vec::new();
        for path in paths {
            match validate_dataset_file(&path, options) {
                Ok(inspection) => inspected.push((path, inspection)),
                Err(error) => failures.push((path, error.to_string())),
            }
        }
        if !failures.is_empty() && !skip_invalid {
            return Err(SubmissionInputError::DatasetLoadFailures { failures });
        }

        let mut exclusions: Vec<DatasetExclusionDiagnostic> = failures
            .iter()
            .map(|(path, message)| DatasetExclusionDiagnostic {
                file_name: file_name_of(path),
                path: path.clone(),
                code: "dataset_load_failed",
                message: format!("dataset file failed to load and was excluded: {message}"),
            })
            .collect();

        let mut datasets = Vec::with_capacity(inspected.len());
        let mut names: HashMap<String, PathBuf> = HashMap::new();
        for (path, inspection) in inspected {
            let dataset = assemble_dataset(path, inspection);
            check_duplicate_name(&mut names, &dataset)?;
            datasets.push(dataset);
        }

        // Split-family safety: when one member of a split domain family failed
        // to load, the surviving members are incomplete and excluded as well.
        if skip_invalid && !failures.is_empty() {
            let mut excluded_families: Vec<String> = Vec::new();
            for (failed_path, _) in &failures {
                let Some(prefix) = split_family_prefix(failed_path) else {
                    continue;
                };
                if excluded_families.iter().any(|seen| seen == &prefix) {
                    continue;
                }
                let family_present = datasets.iter().any(|dataset| {
                    dataset
                        .derived
                        .dataset_kind
                        .is_some_and(|kind| kind.is_split())
                        && dataset
                            .derived
                            .domain
                            .as_deref()
                            .is_some_and(|domain| domain.eq_ignore_ascii_case(&prefix))
                });
                if family_present {
                    excluded_families.push(prefix);
                }
            }
            for prefix in excluded_families {
                let mut remaining = Vec::with_capacity(datasets.len());
                for dataset in datasets {
                    let in_family = dataset
                        .derived
                        .domain
                        .as_deref()
                        .is_some_and(|domain| domain.eq_ignore_ascii_case(&prefix));
                    if in_family {
                        exclusions.push(DatasetExclusionDiagnostic {
                            file_name: dataset.file_name.clone(),
                            path: dataset.path.clone(),
                            code: "split_domain_incomplete",
                            message: format!(
                                "excluded because another member of the split {prefix} domain family failed to load; partial split families cannot be validated"
                            ),
                        });
                    } else {
                        remaining.push(dataset);
                    }
                }
                datasets = remaining;
            }
        }

        if datasets.is_empty() {
            let failures = if failures.is_empty() {
                exclusions
                    .iter()
                    .map(|exclusion| (exclusion.path.clone(), exclusion.message.clone()))
                    .collect()
            } else {
                failures
            };
            return Err(SubmissionInputError::DatasetLoadFailures { failures });
        }
        let inventory = finish_inventory(datasets)?;
        Ok((inventory, exclusions))
    }

    /// The physical datasets in deterministic file order.
    pub fn datasets(&self) -> &[SubmittedDataset] {
        &self.datasets
    }

    /// Non-fatal attribute-derivation diagnostics collected during assembly.
    pub fn diagnostics(&self) -> &[AttributeDiagnostic] {
        &self.diagnostics
    }

    /// Borrows this inventory as engine dataset entries. `class` is deliberately left to the engine.
    pub fn dataset_entries(&self) -> Vec<DatasetEntry<'_>> {
        self.datasets
            .iter()
            .map(|dataset| {
                let mut entry = DatasetEntry::new(&dataset.id)
                    .with_name(&dataset.metadata.dataset_name)
                    .with_file_name(&dataset.file_name)
                    .with_file_size(dataset.metadata.file_size)
                    .with_schema(dataset.schema.as_ref());
                if let Some(oid) = dataset
                    .metadata
                    .item_group_oid
                    .as_deref()
                    .filter(|oid| !oid.is_empty())
                {
                    entry = entry.with_item_group_oid(oid);
                }
                if let Some(domain) = &dataset.derived.domain {
                    entry = entry.with_domain(domain);
                }
                if let Some(kind) = dataset.derived.dataset_kind {
                    entry = entry.with_kind(kind);
                }
                if let Some(parent) = &dataset.derived.parent_domain {
                    entry = entry.with_parent_domain(parent);
                }
                entry
            })
            .collect()
    }

    /// The retained Arrow batches of the dataset with inventory id `id`, when
    /// the inventory holds eager batches for it.
    pub fn batches_for(&self, id: &str) -> Option<&[RecordBatch]> {
        self.dataset_by_id(id)
            .and_then(|dataset| dataset.batches.as_deref())
    }

    /// The dataset with inventory id `id`, when present.
    pub fn dataset_by_id(&self, id: &str) -> Option<&SubmittedDataset> {
        self.datasets.iter().find(|dataset| dataset.id == id)
    }

    /// Recognizes prior CLI report JSON shapes so directory discovery does not read reports as datasets.
    pub fn is_validation_report_json(bytes: &[u8]) -> bool {
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) else {
            return false;
        };
        let Some(object) = value.as_object() else {
            return false;
        };
        if object.contains_key("datasetJSONVersion") {
            return false;
        }
        let report_file = [
            "Conformance_Details",
            "Dataset_Details",
            "Issue_Summary",
            "Issue_Details",
            "Rules_Report",
        ]
        .iter()
        .all(|key| object.contains_key(*key));
        let stdout_envelope = ["report_paths", "summary", "warnings", "payload"]
            .iter()
            .all(|key| object.contains_key(*key));
        report_file || stdout_envelope
    }
}

fn file_name_of(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// The alphabetic split-family prefix of a numbered split member file name
/// (`lb2.xpt` -> `lb`); `None` when the stem carries no trailing digits.
fn split_family_prefix(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_str()?;
    let trimmed = stem.trim_end_matches(|c: char| c.is_ascii_digit());
    if trimmed.len() >= 2
        && trimmed.len() < stem.len()
        && trimmed.chars().all(|c| c.is_ascii_alphabetic())
    {
        Some(trimmed.to_string())
    } else {
        None
    }
}

/// Validates one candidate file once: XPT inspection certifies full
/// decodability in a single pass; Dataset-JSON formats additionally decode
/// once with the caller's conversion options so cell-level type errors are
/// caught upfront. The returned inspection is reused for metadata assembly.
fn validate_dataset_file(
    path: &Path,
    options: &DatasetReadOptions,
) -> Result<crate::DatasetInspection, ReadError> {
    let inspection = crate::inspect_dataset_file(path)?;
    let is_xpt = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("xpt"));
    if !is_xpt {
        // Cell-level type conversion errors only surface at decode time for
        // Dataset-JSON; decode once and drop the buffers immediately.
        let _dropped = read_dataset_with_options(path, options)?;
    }
    Ok(inspection)
}

fn assemble_dataset(path: PathBuf, inspection: crate::DatasetInspection) -> SubmittedDataset {
    let header = inspection.header;
    let strings = inspection.strings;
    let derived =
        derive_dataset_attributes_from_strings(&header.metadata, &header.schema, &strings);
    let is_ts = header.metadata.dataset_name.eq_ignore_ascii_case("TS")
        || derived
            .domain
            .as_deref()
            .is_some_and(|domain| domain.eq_ignore_ascii_case("TS"));
    let study_ids = strings.get("STUDYID").cloned().unwrap_or_default();
    let ts_ct_versions = if is_ts {
        strings
            .get("TSVCDVER")
            .map(|values| distinct_trimmed_strings(values))
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let file_name = header
        .metadata
        .file_name
        .clone()
        .unwrap_or_else(|| file_name_of(&path));
    SubmittedDataset {
        id: header.metadata.dataset_name.clone(),
        path,
        file_name,
        metadata: header.metadata,
        derived,
        schema: header.schema,
        batches: None,
        row_count: inspection.row_count,
        study_ids,
        ts_ct_versions,
    }
}

fn input_description(input: &SubmissionInput) -> String {
    match input {
        SubmissionInput::DataDir { dir, .. } => dir.display().to_string(),
        SubmissionInput::DatasetPaths(_) => "explicit dataset paths".to_string(),
    }
}

fn supported_extension(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .filter(|extension| matches!(extension.as_str(), "xpt" | "json" | "ndjson" | "dsjc"))
}

fn normalized_filetypes(filetypes: &[String]) -> Result<Vec<String>, SubmissionInputError> {
    filetypes
        .iter()
        .map(|filetype| {
            let normalized = filetype.trim_start_matches('.').to_ascii_lowercase();
            if matches!(normalized.as_str(), "xpt" | "json" | "ndjson" | "dsjc") {
                Ok(normalized)
            } else {
                Err(SubmissionInputError::UnknownFiletype {
                    filetype: filetype.clone(),
                })
            }
        })
        .collect()
}

fn walk_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), SubmissionInputError> {
    let entries = std::fs::read_dir(dir).map_err(|error| SubmissionInputError::UnreadablePath {
        path: dir.to_path_buf(),
        message: error.to_string(),
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| SubmissionInputError::UnreadablePath {
            path: dir.to_path_buf(),
            message: error.to_string(),
        })?;
        let path = entry.path();
        let file_type =
            entry
                .file_type()
                .map_err(|error| SubmissionInputError::UnreadablePath {
                    path: path.clone(),
                    message: error.to_string(),
                })?;
        if file_type.is_dir() {
            walk_files(&path, out)?;
        } else if file_type.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

fn discover_paths(input: &SubmissionInput) -> Result<Vec<PathBuf>, SubmissionInputError> {
    match input {
        SubmissionInput::DataDir { dir, filetypes } => {
            let filetypes = normalized_filetypes(filetypes)?;
            let mut files = Vec::new();
            walk_files(dir, &mut files)?;
            files.sort();
            let mut selected = Vec::new();
            for path in files {
                let Some(extension) = supported_extension(&path) else {
                    continue;
                };
                if !filetypes.is_empty() && !filetypes.iter().any(|allowed| allowed == &extension) {
                    continue;
                }
                if extension == "json" {
                    let bytes = std::fs::read(&path).map_err(|error| {
                        SubmissionInputError::UnreadablePath {
                            path: path.clone(),
                            message: error.to_string(),
                        }
                    })?;
                    if SubmissionInventory::is_validation_report_json(&bytes) {
                        continue;
                    }
                }
                selected.push(path);
            }
            Ok(selected)
        }
        SubmissionInput::DatasetPaths(paths) => {
            for path in paths {
                if supported_extension(path).is_none() {
                    return Err(SubmissionInputError::UnknownExtension { path: path.clone() });
                }
                if !path.is_file() {
                    return Err(SubmissionInputError::UnreadablePath {
                        path: path.clone(),
                        message: "not a readable regular file".to_string(),
                    });
                }
            }
            Ok(paths.clone())
        }
    }
}

fn checked_paths(input: &SubmissionInput) -> Result<Vec<PathBuf>, SubmissionInputError> {
    let paths = discover_paths(input)?;
    if paths.is_empty() {
        return Err(SubmissionInputError::EmptyDiscovery {
            input: input_description(input),
        });
    }
    let mut canonical_seen = HashSet::new();
    for path in &paths {
        let canonical =
            std::fs::canonicalize(path).map_err(|error| SubmissionInputError::UnreadablePath {
                path: path.clone(),
                message: error.to_string(),
            })?;
        if !canonical_seen.insert(canonical) {
            return Err(SubmissionInputError::DuplicatePath { path: path.clone() });
        }
    }
    Ok(paths)
}

fn check_duplicate_name(
    names: &mut HashMap<String, PathBuf>,
    dataset: &SubmittedDataset,
) -> Result<(), SubmissionInputError> {
    let key = dataset.metadata.dataset_name.to_ascii_uppercase();
    if let Some(first) = names.get(&key) {
        return Err(SubmissionInputError::DuplicateDatasetName {
            name: dataset.metadata.dataset_name.clone(),
            first_path: first.clone(),
            second_path: dataset.path.clone(),
        });
    }
    names.insert(key, dataset.path.clone());
    Ok(())
}

fn finish_inventory(
    datasets: Vec<SubmittedDataset>,
) -> Result<SubmissionInventory, SubmissionInputError> {
    check_split_study_consistency(&datasets)?;
    let mut diagnostics = Vec::new();
    for dataset in &datasets {
        diagnostics.extend(dataset.derived.diagnostics.iter().cloned());
    }
    Ok(SubmissionInventory {
        datasets,
        diagnostics,
    })
}

fn distinct_trimmed_strings(values: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for value in values {
        let value = value.trim();
        if !value.is_empty() && !out.iter().any(|seen| seen == value) {
            out.push(value.to_string());
        }
    }
    out
}

fn distinct_strings(read: &DatasetRead, name: &str) -> Vec<String> {
    let mut values = Vec::new();
    for batch in &read.batches {
        let Ok(index) = batch.schema().index_of(name) else {
            continue;
        };
        let Some(strings) = batch.column(index).as_any().downcast_ref::<StringArray>() else {
            continue;
        };
        for row in 0..strings.len() {
            if strings.is_null(row) {
                continue;
            }
            let value = strings.value(row);
            if !value.is_empty() && !values.iter().any(|seen| seen == value) {
                values.push(value.to_string());
            }
        }
    }
    values
}

fn submitted_dataset(path: PathBuf, read: DatasetRead) -> SubmittedDataset {
    let derived = derive_dataset_attributes(&read);
    let file_name = read
        .metadata
        .file_name
        .clone()
        .or_else(|| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| path.display().to_string());
    let study_ids = distinct_strings(&read, "STUDYID");
    let is_ts = read.metadata.dataset_name.eq_ignore_ascii_case("TS")
        || derived
            .domain
            .as_deref()
            .is_some_and(|domain| domain.eq_ignore_ascii_case("TS"));
    let ts_ct_versions = if is_ts {
        distinct_trimmed_strings(&distinct_strings(&read, "TSVCDVER"))
    } else {
        Vec::new()
    };
    SubmittedDataset {
        id: read.metadata.dataset_name.clone(),
        path,
        file_name,
        schema: read.schema.clone(),
        batches: Some(read.batches),
        row_count: read.row_count,
        study_ids,
        ts_ct_versions,
        metadata: read.metadata,
        derived,
    }
}

fn check_split_study_consistency(
    datasets: &[SubmittedDataset],
) -> Result<(), SubmissionInputError> {
    let mut groups: BTreeMap<(String, bool), Vec<&SubmittedDataset>> = BTreeMap::new();
    for dataset in datasets {
        let Some(kind) = dataset.derived.dataset_kind else {
            continue;
        };
        let Some(domain) = &dataset.derived.domain else {
            continue;
        };
        let is_ap = matches!(
            kind,
            DatasetKind::AssociatedPersons | DatasetKind::AssociatedPersonsSplit
        );
        groups
            .entry((domain.clone(), is_ap))
            .or_default()
            .push(dataset);
    }
    for ((domain, _), members) in groups {
        if !members.iter().any(|dataset| {
            dataset
                .derived
                .dataset_kind
                .is_some_and(|kind| kind.is_split())
        }) {
            continue;
        }
        let mut study_values: Vec<(PathBuf, String)> = Vec::new();
        for dataset in &members {
            for value in &dataset.study_ids {
                if !study_values.iter().any(|(_, seen)| seen == value) {
                    study_values.push((dataset.path.clone(), value.clone()));
                }
            }
        }
        if study_values.len() > 1 {
            return Err(SubmissionInputError::ConflictingStudyIds {
                domain: domain.clone(),
                attribute: "STUDYID",
                values: study_values,
            });
        }
        let mut oid_values: Vec<(PathBuf, String)> = Vec::new();
        for dataset in &members {
            if let Some(value) = dataset
                .metadata
                .study_oid
                .as_deref()
                .filter(|value| !value.is_empty())
                && !oid_values.iter().any(|(_, seen)| seen == value)
            {
                oid_values.push((dataset.path.clone(), value.to_string()));
            }
        }
        if oid_values.len() > 1 {
            return Err(SubmissionInputError::ConflictingStudyIds {
                domain,
                attribute: "studyOID",
                values: oid_values,
            });
        }
    }
    Ok(())
}
