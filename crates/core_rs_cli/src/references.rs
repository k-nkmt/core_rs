//! Reference loading from the catalog and independent caller-supplied paths.

use crate::catalog::{
    CatalogError, CatalogIndex, ResourceSource, normalize_standard, normalize_substandard,
    normalize_version,
};
use arrow_array::{ArrayRef, BooleanArray, Float64Array, Int64Array, RecordBatch, StringArray};
use arrow_schema::{DataType, Field, Schema};
use core_rs::{
    Budget, CtMetadata, CtPackageId, DefineMetadata, ExternalDictionary, ExternalDictionaryType,
    LibraryMetadata, ReferenceData, ScopeContext, StfMetadata, TigSubstandard,
};
use core_rs_io::SubmissionInventory;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Independent external dictionary locations.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExternalDictionaryPaths {
    pub whodrug: Option<PathBuf>,
    pub meddra: Option<PathBuf>,
    pub loinc: Option<PathBuf>,
    pub loinc_version: Option<String>,
    pub medrt: Option<PathBuf>,
    pub unii: Option<PathBuf>,
    pub snomed: Option<PathBuf>,
}

/// Reference-loading inputs. Catalog, dictionaries, and submission-specific paths are independent.
#[derive(Debug, Clone, Default)]
pub struct ReferenceRequest {
    pub catalog_dir: Option<PathBuf>,
    pub standard: Option<String>,
    pub version: Option<String>,
    pub substandard: Option<String>,
    pub define_xml: Option<PathBuf>,
    pub stf_xml: Option<PathBuf>,
    pub extra_tables: Vec<(String, PathBuf)>,
    pub ct_packages: Vec<String>,
    /// Explicitly supplied `CT` environment value; kept out of process-global state for tests.
    pub ct_environment: Option<String>,
    pub dictionaries: ExternalDictionaryPaths,
}

/// One provenance row for a loaded or requested reference asset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvenanceEntry {
    pub kind: &'static str,
    pub key: String,
    pub path: PathBuf,
    pub source: Option<ResourceSource>,
    /// File size in bytes when the entry is a regular file; `None` for directories.
    pub file_size: Option<u64>,
    /// Lowercase hex SHA-256 of the file when the entry is a regular file.
    pub sha256: Option<String>,
}

/// Provenance of the assembled reference inputs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReferenceProvenance {
    pub entries: Vec<ProvenanceEntry>,
}

/// A non-fatal missing optional reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceDiagnostic {
    pub code: &'static str,
    pub message: String,
    pub path: Option<PathBuf>,
}

/// The assembled engine references plus diagnostics and provenance.
#[derive(Debug)]
pub struct LoadedReferences {
    pub reference_data: ReferenceData,
    pub provenance: ReferenceProvenance,
    pub diagnostics: Vec<ReferenceDiagnostic>,
}

/// Fatal reference-loading failure.
#[derive(Debug)]
pub enum ReferenceError {
    Catalog(CatalogError),
    Io { path: PathBuf, message: String },
    InvalidConfig { message: String },
    InvalidJson { path: PathBuf, message: String },
    Parse { path: PathBuf, message: String },
}

impl fmt::Display for ReferenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Catalog(error) => write!(f, "{error}"),
            Self::Io { path, message } => write!(f, "cannot read {}: {message}", path.display()),
            Self::InvalidConfig { message } => {
                write!(f, "invalid reference configuration: {message}")
            }
            Self::InvalidJson { path, message } => {
                write!(f, "invalid JSON {}: {message}", path.display())
            }
            Self::Parse { path, message } => {
                write!(f, "cannot parse {}: {message}", path.display())
            }
        }
    }
}
impl std::error::Error for ReferenceError {}
impl From<CatalogError> for ReferenceError {
    fn from(error: CatalogError) -> Self {
        Self::Catalog(error)
    }
}

fn io(path: &Path, error: std::io::Error) -> ReferenceError {
    ReferenceError::Io {
        path: path.to_path_buf(),
        message: error.to_string(),
    }
}

fn read(path: &Path) -> Result<Vec<u8>, ReferenceError> {
    fs::read(path).map_err(|error| io(path, error))
}

fn read_string(path: &Path) -> Result<String, ReferenceError> {
    fs::read_to_string(path).map_err(|error| io(path, error))
}

fn diagnostic(
    code: &'static str,
    message: impl Into<String>,
    path: Option<PathBuf>,
) -> ReferenceDiagnostic {
    ReferenceDiagnostic {
        code,
        message: message.into(),
        path,
    }
}

fn asset_hashes(path: &Path) -> (Option<u64>, Option<String>) {
    if path.is_file() {
        (
            std::fs::metadata(path).map(|metadata| metadata.len()).ok(),
            core_rs::digest::sha256_file(path).ok(),
        )
    } else {
        (None, None)
    }
}

fn provenance_entry(kind: &'static str, key: impl Into<String>, path: &Path) -> ProvenanceEntry {
    let (file_size, sha256) = asset_hashes(path);
    ProvenanceEntry {
        kind,
        key: key.into(),
        path: path.to_path_buf(),
        source: None,
        file_size,
        sha256,
    }
}

fn provenance_asset(
    kind: &'static str,
    key: impl Into<String>,
    path: &Path,
    source: &Option<ResourceSource>,
) -> ProvenanceEntry {
    let (file_size, sha256) = asset_hashes(path);
    ProvenanceEntry {
        kind,
        key: key.into(),
        path: path.to_path_buf(),
        source: source.clone(),
        file_size,
        sha256,
    }
}

/// Detects a well-formed Define-XML 1.0 (ODM 1.2) document so it can be
/// excluded non-fatally instead of failing validation outright.
fn is_define_xml_1(xml: &str) -> bool {
    let Ok(document) = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            ..Default::default()
        },
    ) else {
        return false;
    };
    let root = document.root_element();
    if root.tag_name().name() != "ODM" {
        return false;
    }
    if root.tag_name().namespace() == Some("http://www.cdisc.org/ns/odm/v1.2") {
        return true;
    }
    if root
        .attribute("ODMVersion")
        .is_some_and(|version| version.trim_start().starts_with("1.2"))
    {
        return true;
    }
    if document
        .root_element()
        .namespaces()
        .any(|namespace| namespace.uri() == "http://www.cdisc.org/ns/def/v1.0")
    {
        return true;
    }
    root.descendants().any(|node| {
        node.tag_name().name() == "MetaDataVersion"
            && node.attributes().any(|attribute| {
                attribute.name() == "DefineVersion"
                    && attribute.value().trim_start().starts_with("1.")
            })
    })
}

fn valid_ct_date(value: &str) -> bool {
    CtPackageId::parse(&format!("sdtmct-{value}")).is_ok()
}

fn load_library(
    catalog_dir: &Path,
    entry: &crate::catalog::CatalogStandardEntry,
    budget: &Budget,
) -> Result<LibraryMetadata, ReferenceError> {
    let ig_path = CatalogIndex::asset_path(catalog_dir, &entry.ig_path)?;
    let ig = read_string(&ig_path)?;
    let model_path = entry
        .model_path
        .as_deref()
        .map(|path| CatalogIndex::asset_path(catalog_dir, path))
        .transpose()?;
    let model = model_path.as_deref().map(read_string).transpose()?;
    let product = match &entry.substandard {
        Some(substandard) => format!(
            "{}/{}",
            normalize_standard(&entry.standard),
            normalize_substandard(substandard)
        ),
        None => normalize_standard(&entry.standard),
    };
    LibraryMetadata::from_json(
        &product,
        &normalize_version(&entry.version),
        &ig,
        model.as_deref(),
        budget,
    )
    .map_err(|error| ReferenceError::Parse {
        path: ig_path,
        message: error.to_string(),
    })
}

fn parse_ct_tokens(request: &ReferenceRequest) -> Vec<String> {
    let mut values = request.ct_packages.clone();
    if let Some(environment) = &request.ct_environment {
        values.extend(
            environment
                .split([',', ';', ' ', '\t', '\n', '\r'])
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string),
        );
    }
    let mut seen = BTreeSet::new();
    values
        .into_iter()
        .filter(|value| seen.insert(value.clone()))
        .collect()
}

fn resolve_ct_key(index: &CatalogIndex, requested: &str) -> Option<String> {
    let lowered = requested.trim().to_ascii_lowercase();
    if index.ct_packages.contains_key(&lowered) {
        return Some(lowered);
    }
    let matches: Vec<_> = index
        .ct_packages
        .keys()
        .filter(|key| {
            key.rsplit_once("ct-")
                .is_some_and(|(_, date)| date == lowered)
        })
        .cloned()
        .collect();
    (matches.len() == 1).then(|| matches[0].clone())
}

fn ct_family_for_standard(
    standard: Option<&str>,
    substandard: Option<&str>,
) -> Option<&'static str> {
    match (standard?, substandard) {
        ("sdtmig", _) | ("tig", Some("sdtm")) => Some("sdtm"),
        ("sendig", _) | ("tig", Some("send")) => Some("send"),
        ("adamig", _) | ("tig", Some("adam")) => Some("adam"),
        ("cdashig", _) | ("tig", Some("cdash")) => Some("cdash"),
        _ => None,
    }
}

fn resolve_ts_ct_key(index: &CatalogIndex, value: &str, family: Option<&str>) -> Option<String> {
    let lowered = value.trim().to_ascii_lowercase();
    if index.ct_packages.contains_key(&lowered) {
        return Some(lowered);
    }
    if let Some(family) = family {
        let key = format!("{family}ct-{lowered}");
        if index.ct_packages.contains_key(&key) {
            return Some(key);
        }
    }
    let matches: Vec<_> = index
        .ct_packages
        .keys()
        .filter(|key| {
            key.rsplit_once("ct-")
                .is_some_and(|(_, date)| date == lowered)
        })
        .cloned()
        .collect();
    (matches.len() == 1).then(|| matches[0].clone())
}

fn load_ct_package(
    catalog_dir: &Path,
    index: &CatalogIndex,
    key: &str,
    budget: &Budget,
) -> Result<CtMetadata, ReferenceError> {
    let entry = index
        .ct_packages
        .get(key)
        .ok_or_else(|| ReferenceError::InvalidConfig {
            message: format!("CT package {key:?} is not present in the catalog"),
        })?;
    let path = CatalogIndex::asset_path(catalog_dir, &entry.path)?;
    let json = read_string(&path)?;
    CtMetadata::from_json(key, &json, budget).map_err(|error| ReferenceError::Parse {
        path,
        message: error.to_string(),
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ColumnKind {
    Int,
    Float,
    Bool,
    String,
}

fn infer_kind(current: Option<ColumnKind>, value: &Value) -> Result<Option<ColumnKind>, String> {
    let incoming = match value {
        Value::Null => return Ok(current),
        Value::Bool(_) => ColumnKind::Bool,
        Value::Number(number) if number.as_i64().is_some() || number.as_u64().is_some() => {
            ColumnKind::Int
        }
        Value::Number(_) => ColumnKind::Float,
        Value::String(_) => ColumnKind::String,
        other => {
            return Err(format!(
                "nested value {other} is not supported in reference tables"
            ));
        }
    };
    Ok(Some(match (current, incoming) {
        (None, incoming) => incoming,
        (Some(ColumnKind::Int), ColumnKind::Float) | (Some(ColumnKind::Float), ColumnKind::Int) => {
            ColumnKind::Float
        }
        (Some(kind), incoming) if kind == incoming => kind,
        (Some(ColumnKind::String), _) | (_, ColumnKind::String) => ColumnKind::String,
        (Some(_), _) => ColumnKind::String,
    }))
}

/// Converts a JSON array of flat objects into a one-batch Arrow table.
pub fn reference_table_batches(
    json: &str,
    path: &Path,
) -> Result<Vec<RecordBatch>, ReferenceError> {
    let value: Value = serde_json::from_str(json).map_err(|error| ReferenceError::InvalidJson {
        path: path.to_path_buf(),
        message: error.to_string(),
    })?;
    let rows = value
        .as_array()
        .ok_or_else(|| ReferenceError::InvalidJson {
            path: path.to_path_buf(),
            message: "reference table JSON must be an array of objects".to_string(),
        })?;
    let mut names = Vec::<String>::new();
    let mut positions = HashMap::<String, usize>::new();
    let mut kinds = Vec::<Option<ColumnKind>>::new();
    let mut cells = Vec::<Vec<Value>>::new();
    for row in rows {
        let object = row.as_object().ok_or_else(|| ReferenceError::InvalidJson {
            path: path.to_path_buf(),
            message: "reference table rows must be objects".to_string(),
        })?;
        for key in object.keys() {
            if !positions.contains_key(key) {
                positions.insert(key.clone(), names.len());
                names.push(key.clone());
                kinds.push(None);
                for prior in &mut cells {
                    prior.push(Value::Null);
                }
            }
        }
        let row_index = cells.len();
        cells.push(vec![Value::Null; names.len()]);
        for (key, value) in object {
            let index = positions[key];
            cells[row_index][index] = value.clone();
            kinds[index] =
                infer_kind(kinds[index], value).map_err(|message| ReferenceError::InvalidJson {
                    path: path.to_path_buf(),
                    message,
                })?;
        }
    }
    // Rows appended before later-discovered columns need their widths normalized.
    for row in &mut cells {
        row.resize(names.len(), Value::Null);
    }
    let mut fields = Vec::new();
    let mut arrays = Vec::<ArrayRef>::new();
    for (index, name) in names.iter().enumerate() {
        let kind = kinds[index].unwrap_or(ColumnKind::String);
        let (data_type, array): (DataType, ArrayRef) = match kind {
            ColumnKind::Int => (
                DataType::Int64,
                Arc::new(Int64Array::from(
                    cells
                        .iter()
                        .map(|row| {
                            row[index]
                                .as_i64()
                                .or_else(|| row[index].as_u64().and_then(|v| i64::try_from(v).ok()))
                        })
                        .collect::<Vec<_>>(),
                )) as ArrayRef,
            ),
            ColumnKind::Float => (
                DataType::Float64,
                Arc::new(Float64Array::from(
                    cells
                        .iter()
                        .map(|row| row[index].as_f64())
                        .collect::<Vec<_>>(),
                )) as ArrayRef,
            ),
            ColumnKind::Bool => (
                DataType::Boolean,
                Arc::new(BooleanArray::from(
                    cells
                        .iter()
                        .map(|row| row[index].as_bool())
                        .collect::<Vec<_>>(),
                )) as ArrayRef,
            ),
            ColumnKind::String => (
                DataType::Utf8,
                Arc::new(StringArray::from(
                    cells
                        .iter()
                        .map(|row| match &row[index] {
                            Value::Null => None,
                            Value::String(value) => Some(value.clone()),
                            Value::Number(value) => Some(value.to_string()),
                            Value::Bool(value) => Some(value.to_string()),
                            _ => None,
                        })
                        .collect::<Vec<_>>(),
                )) as ArrayRef,
            ),
        };
        fields.push(Field::new(name, data_type, true));
        arrays.push(array);
    }
    let schema = Arc::new(Schema::new(fields));
    let batch = if rows.is_empty() {
        RecordBatch::new_empty(schema)
    } else {
        RecordBatch::try_new(schema, arrays).map_err(|error| ReferenceError::InvalidJson {
            path: path.to_path_buf(),
            message: error.to_string(),
        })?
    };
    Ok(vec![batch])
}

fn walk_dictionary(
    path: &Path,
    base: &Path,
    files: &mut Vec<(String, Vec<u8>)>,
) -> Result<(), ReferenceError> {
    if path.is_file() {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("dictionary")
            .to_string();
        files.push((name, read(path)?));
        return Ok(());
    }
    let mut entries = Vec::new();
    for entry in fs::read_dir(path).map_err(|error| io(path, error))? {
        entries.push(entry.map_err(|error| io(path, error))?.path());
    }
    entries.sort();
    for entry in entries {
        if entry.is_dir() {
            walk_dictionary(&entry, base, files)?;
        } else if entry.is_file() {
            let relative = entry
                .strip_prefix(base)
                .unwrap_or(&entry)
                .to_string_lossy()
                .replace('\\', "/");
            files.push((relative, read(&entry)?));
        }
    }
    Ok(())
}

fn load_dictionary(
    path: &Path,
    dictionary_type: ExternalDictionaryType,
    version: Option<&str>,
    budget: &Budget,
) -> Result<ExternalDictionary, ReferenceError> {
    let mut files = Vec::new();
    walk_dictionary(path, path, &mut files)?;
    ExternalDictionary::from_files(dictionary_type, files, version, budget).map_err(|error| {
        ReferenceError::Parse {
            path: path.to_path_buf(),
            message: error.to_string(),
        }
    })
}

fn distinct_ts_ct_versions(inventory: &SubmissionInventory) -> Vec<String> {
    let mut values = Vec::new();
    for dataset in inventory.datasets() {
        for value in &dataset.ts_ct_versions {
            if !values.iter().any(|seen| seen == value) {
                values.push(value.clone());
            }
        }
    }
    values
}

fn referenced_dataset_oids(
    define: &DefineMetadata,
    inventory: Option<&SubmissionInventory>,
) -> BTreeSet<String> {
    let mut datasets: Vec<_> = define.datasets().iter().collect();
    if let Some(inventory) = inventory {
        datasets.retain(|dataset| {
            inventory.datasets().iter().any(|submitted| {
                submitted.metadata.item_group_oid.as_deref() == Some(dataset.oid())
                    || submitted
                        .metadata
                        .dataset_name
                        .eq_ignore_ascii_case(dataset.name())
            })
        });
    }
    datasets
        .into_iter()
        .filter_map(|dataset| dataset.standard_oid().map(str::to_string))
        .collect()
}

/// Loads all configured references while keeping catalog, dictionary, and submission paths independent.
pub fn load_references(
    request: &ReferenceRequest,
    inventory: Option<&SubmissionInventory>,
) -> Result<LoadedReferences, ReferenceError> {
    let budget = Budget::default();
    let mut references = ReferenceData::new();
    let mut provenance = ReferenceProvenance::default();
    let mut diagnostics = Vec::new();

    let standard = request
        .standard
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let version = request
        .version
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let normalized_standard = standard.map(normalize_standard);
    if request.substandard.is_some() && normalized_standard.as_deref() != Some("tig") {
        return Err(ReferenceError::InvalidConfig {
            message: "--substandard is only valid with the TIG standard".to_string(),
        });
    }
    if normalized_standard.as_deref() == Some("tig") {
        let substandard = match request.substandard.as_deref().map(normalize_substandard) {
            None => None,
            Some(value) if value == "sdtm" => Some(TigSubstandard::Sdtm),
            Some(value) if value == "send" => Some(TigSubstandard::Send),
            Some(value) if value == "adam" => Some(TigSubstandard::Adam),
            Some(value) if value == "cdash" => Some(TigSubstandard::Cdash),
            Some(value) => {
                return Err(ReferenceError::InvalidConfig {
                    message: format!("unknown TIG substandard {value:?}"),
                });
            }
        };
        references = references.with_scope_context(ScopeContext::tig(substandard));
    }

    let catalog = match &request.catalog_dir {
        Some(path) => Some((path.clone(), CatalogIndex::load(path)?)),
        None => None,
    };
    for requested in parse_ct_tokens(request) {
        if CtPackageId::parse(&requested).is_err() && !valid_ct_date(&requested) {
            return Err(ReferenceError::InvalidConfig {
                message: format!("invalid CT package id or date {requested:?}"),
            });
        }
    }

    if let (Some((catalog_dir, index)), Some(standard), Some(version)) =
        (&catalog, standard, version)
    {
        if let Some(entry) = index.standard_entry(standard, version, request.substandard.as_deref())
        {
            let key = format!(
                "{}/{}",
                normalize_standard(&entry.standard),
                normalize_version(&entry.version)
            );
            let library = load_library(catalog_dir, entry, &budget)?;
            provenance.entries.push(provenance_asset(
                "library",
                key,
                &CatalogIndex::asset_path(catalog_dir, &entry.ig_path)?,
                &entry.source,
            ));
            references = references.with_library(Arc::new(library));
        } else {
            diagnostics.push(diagnostic(
                "missing_library",
                format!("catalog has no library for {standard} {version}"),
                Some(catalog_dir.join("index.json")),
            ));
        }
    }

    let mut define = None;
    if let Some(path) = &request.define_xml {
        let xml = read_string(path)?;
        match DefineMetadata::from_xml(&xml, None, None, &budget) {
            Ok(parsed) => {
                provenance
                    .entries
                    .push(provenance_entry("define_xml", "define", path));
                define = Some(Arc::new(parsed));
            }
            Err(error) => {
                if is_define_xml_1(&xml) {
                    diagnostics.push(diagnostic(
                        "unsupported_define_xml",
                        "Define-XML 1.0 (ODM 1.2) is not supported; excluded from validation and continuing without Define-XML",
                        Some(path.clone()),
                    ));
                } else {
                    return Err(ReferenceError::Parse {
                        path: path.clone(),
                        message: error.to_string(),
                    });
                }
            }
        }
    }
    if let Some(path) = &request.stf_xml {
        let xml = read_string(path)?;
        let parsed =
            StfMetadata::from_xml(&xml, &budget).map_err(|error| ReferenceError::Parse {
                path: path.clone(),
                message: error.to_string(),
            })?;
        provenance
            .entries
            .push(provenance_entry("stf_xml", "stf", path));
        references = references.with_stf(Arc::new(parsed));
    }

    if let (Some(define), Some((catalog_dir, index))) = (&define, &catalog) {
        let default_key = standard
            .zip(version)
            .map(|(standard, version)| (normalize_standard(standard), normalize_version(version)));
        let referenced = referenced_dataset_oids(define, inventory);
        let mut seen = BTreeSet::new();
        for oid in referenced {
            let Some(define_standard) = define.standard(&oid) else {
                continue;
            };
            if !define_standard
                .standard_type()
                .is_some_and(|kind| kind.eq_ignore_ascii_case("IG"))
            {
                continue;
            }
            let product = normalize_standard(define_standard.name());
            let Some(raw_version) = define_standard.version() else {
                diagnostics.push(diagnostic(
                    "invalid_referenced_ig",
                    format!(
                        "Define-XML standard {oid} declares IG {product} without a usable version"
                    ),
                    None,
                ));
                continue;
            };
            let version = normalize_version(raw_version);
            if !seen.insert((product.clone(), version.clone())) {
                continue;
            }
            if default_key.as_ref() == Some(&(product.clone(), version.clone())) {
                continue;
            }
            if let Some(entry) = index.standard_entry(&product, &version, None) {
                let library = load_library(catalog_dir, entry, &budget)?;
                references = references
                    .with_additional_library(Arc::new(library))
                    .map_err(|error| ReferenceError::InvalidConfig {
                        message: error.to_string(),
                    })?;
                provenance.entries.push(provenance_asset(
                    "additional_library",
                    format!("{product}/{version}"),
                    &CatalogIndex::asset_path(catalog_dir, &entry.ig_path)?,
                    &entry.source,
                ));
            } else {
                diagnostics.push(diagnostic(
                    "missing_referenced_ig",
                    format!(
                        "Define-XML standard {oid} references unregistered IG {product}/{version}"
                    ),
                    Some(catalog_dir.join("index.json")),
                ));
            }
        }
    }
    if let Some(define) = define {
        references = references.with_define(define);
    }

    if let Some((catalog_dir, index)) = &catalog {
        let mut loaded_ct = BTreeSet::new();
        let mut selected_ct = BTreeSet::new();
        let mut selected_ids = Vec::new();
        for requested in parse_ct_tokens(request) {
            let Some(key) = resolve_ct_key(index, &requested) else {
                if let Ok(package_id) = CtPackageId::parse(&requested) {
                    let selected_key =
                        format!("{}ct-{}", package_id.standard_type(), package_id.date());
                    if selected_ct.insert(selected_key) {
                        selected_ids.push(package_id);
                    }
                }
                diagnostics.push(diagnostic(
                    "missing_ct_package",
                    format!("requested CT package {requested:?} is not present in the catalog"),
                    Some(catalog_dir.join("index.json")),
                ));
                continue;
            };
            if selected_ct.insert(key.clone()) {
                let package_id =
                    CtPackageId::parse(&key).map_err(|error| ReferenceError::InvalidConfig {
                        message: error.to_string(),
                    })?;
                selected_ids.push(package_id);
            }
            if loaded_ct.insert(key.clone()) {
                let package = load_ct_package(catalog_dir, index, &key, &budget)?;
                let entry = &index.ct_packages[&key];
                provenance.entries.push(provenance_asset(
                    "ct_package",
                    &key,
                    &CatalogIndex::asset_path(catalog_dir, &entry.path)?,
                    &entry.source,
                ));
                references = references
                    .with_ct_package(Arc::new(package))
                    .map_err(|error| ReferenceError::InvalidConfig {
                        message: error.to_string(),
                    })?;
            }
        }
        if !selected_ids.is_empty() {
            references = references.with_selected_ct_packages(selected_ids);
        }
        if let Some(asset) = &index.ct_catalog {
            let path = CatalogIndex::asset_path(catalog_dir, &asset.path)?;
            let json = read_string(&path)?;
            let raw_json: serde_json::Value =
                serde_json::from_str(&json).map_err(|error| ReferenceError::InvalidJson {
                    path: path.clone(),
                    message: error.to_string(),
                })?;
            let raw: Vec<String> = if let Some(items) = raw_json.as_array() {
                items
                    .iter()
                    .map(|item| {
                        item.as_str().map(str::to_string).ok_or_else(|| {
                            ReferenceError::InvalidJson {
                                path: path.clone(),
                                message: "CT catalog entries must be strings".to_string(),
                            }
                        })
                    })
                    .collect::<Result<_, _>>()?
            } else if let Some(items) = raw_json.get("package_ids").and_then(|ids| ids.as_array()) {
                items
                    .iter()
                    .map(|item| {
                        item.as_str().map(str::to_string).ok_or_else(|| {
                            ReferenceError::InvalidJson {
                                path: path.clone(),
                                message: "CT catalog package_ids entries must be strings"
                                    .to_string(),
                            }
                        })
                    })
                    .collect::<Result<_, _>>()?
            } else {
                return Err(ReferenceError::InvalidJson {
                    path: path.clone(),
                    message: "CT catalog must be an array of package ids or an object with a package_ids array"
                        .to_string(),
                });
            };
            let mut ids = Vec::new();
            for item in raw {
                ids.push(
                    CtPackageId::parse(&item).map_err(|error| ReferenceError::Parse {
                        path: path.clone(),
                        message: error.to_string(),
                    })?,
                );
            }
            references = references.with_ct_catalog(ids);
            provenance.entries.push(provenance_asset(
                "ct_catalog",
                "ct_catalog",
                &path,
                &asset.source,
            ));
        }
        if let Some(inventory) = inventory {
            for value in distinct_ts_ct_versions(inventory) {
                if CtPackageId::parse(&value).is_err() && !valid_ct_date(&value) {
                    continue;
                }
                let key = if CtPackageId::parse(&value).is_ok() {
                    value.to_ascii_lowercase()
                } else if let Some(key) = resolve_ts_ct_key(
                    index,
                    &value,
                    ct_family_for_standard(
                        normalized_standard.as_deref(),
                        request
                            .substandard
                            .as_deref()
                            .map(normalize_substandard)
                            .as_deref(),
                    ),
                ) {
                    key
                } else {
                    diagnostics.push(diagnostic(
                        "missing_ct_package",
                        format!(
                            "TSVCDVER value {value:?} does not match a CT package in the catalog"
                        ),
                        None,
                    ));
                    continue;
                };
                if loaded_ct.insert(key.clone()) {
                    if !index.ct_packages.contains_key(&key) {
                        diagnostics.push(diagnostic(
                            "missing_ct_package",
                            format!("TSVCDVER CT package {key:?} is not present in the catalog"),
                            None,
                        ));
                        continue;
                    }
                    let package = load_ct_package(catalog_dir, index, &key, &budget)?;
                    let entry = &index.ct_packages[&key];
                    provenance.entries.push(provenance_asset(
                        "ct_package",
                        key,
                        &CatalogIndex::asset_path(catalog_dir, &entry.path)?,
                        &entry.source,
                    ));
                    references =
                        references
                            .with_ct_package(Arc::new(package))
                            .map_err(|error| ReferenceError::InvalidConfig {
                                message: error.to_string(),
                            })?;
                }
            }
        }

        let mut table_names = BTreeSet::new();
        for (name, asset) in &index.reference_tables {
            let path = CatalogIndex::asset_path(catalog_dir, &asset.path)?;
            let json = read_string(&path)?;
            let batches = reference_table_batches(&json, &path)?;
            references = references.with_table(name, batches).map_err(|error| {
                ReferenceError::InvalidConfig {
                    message: error.to_string(),
                }
            })?;
            table_names.insert(name.clone());
            provenance.entries.push(provenance_asset(
                "reference_table",
                name,
                &path,
                &asset.source,
            ));
        }
        for (name, path) in &request.extra_tables {
            if !table_names.insert(name.clone()) {
                return Err(ReferenceError::InvalidConfig {
                    message: format!("reference table {name:?} is supplied twice"),
                });
            }
            let json = read_string(path)?;
            let batches = reference_table_batches(&json, path)?;
            references = references.with_table(name, batches).map_err(|error| {
                ReferenceError::InvalidConfig {
                    message: error.to_string(),
                }
            })?;
            provenance
                .entries
                .push(provenance_entry("reference_table", name, path));
        }
    } else {
        for requested in parse_ct_tokens(request) {
            diagnostics.push(diagnostic(
                "missing_catalog",
                format!("requested CT package {requested:?} requires a local catalog"),
                None,
            ));
        }
        if !request.extra_tables.is_empty() {
            let mut table_names = BTreeSet::new();
            for (name, path) in &request.extra_tables {
                if !table_names.insert(name.clone()) {
                    return Err(ReferenceError::InvalidConfig {
                        message: format!("reference table {name:?} is supplied twice"),
                    });
                }
                let json = read_string(path)?;
                let batches = reference_table_batches(&json, path)?;
                references = references.with_table(name, batches).map_err(|error| {
                    ReferenceError::InvalidConfig {
                        message: error.to_string(),
                    }
                })?;
                provenance
                    .entries
                    .push(provenance_entry("reference_table", name, path));
            }
        }
    }

    let dictionary_inputs = [
        (
            ExternalDictionaryType::WhoDrug,
            request.dictionaries.whodrug.as_ref(),
            None,
        ),
        (
            ExternalDictionaryType::Meddra,
            request.dictionaries.meddra.as_ref(),
            None,
        ),
        (
            ExternalDictionaryType::Loinc,
            request.dictionaries.loinc.as_ref(),
            request.dictionaries.loinc_version.as_deref(),
        ),
        (
            ExternalDictionaryType::Medrt,
            request.dictionaries.medrt.as_ref(),
            None,
        ),
        (
            ExternalDictionaryType::Unii,
            request.dictionaries.unii.as_ref(),
            None,
        ),
        (
            ExternalDictionaryType::Snomed,
            request.dictionaries.snomed.as_ref(),
            None,
        ),
    ];
    for (dictionary_type, path, version) in dictionary_inputs {
        let Some(path) = path else { continue };
        let dictionary = load_dictionary(path, dictionary_type, version, &budget)?;
        references = references
            .with_external_dictionary(Arc::new(dictionary))
            .map_err(|error| ReferenceError::InvalidConfig {
                message: error.to_string(),
            })?;
        provenance.entries.push(provenance_entry(
            "external_dictionary",
            dictionary_type.as_str(),
            path,
        ));
    }

    Ok(LoadedReferences {
        reference_data: references,
        provenance,
        diagnostics,
    })
}
