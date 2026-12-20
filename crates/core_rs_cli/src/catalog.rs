//! Self-contained local catalog indexing and rule selection.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};
use yaml_rust2::{Yaml, YamlLoader};

/// Provenance recorded for one catalog resource.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceSource {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retrieved_at: Option<String>,
}

/// One standard/model asset in the catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogStandardEntry {
    pub standard: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub substandard: Option<String>,
    pub ig_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ResourceSource>,
}

/// One authority applicability row of a cataloged rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleAuthorityEntry {
    pub organization: String,
    pub standard: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub substandard: Option<String>,
}

/// One cataloged rule YAML.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogRuleEntry {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default)]
    pub authorities: Vec<RuleAuthorityEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ResourceSource>,
}

/// One file asset in the catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogAssetEntry {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ResourceSource>,
}

/// The schema-versioned root catalog index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogIndex {
    pub schema_version: u32,
    #[serde(default)]
    pub standards: Vec<CatalogStandardEntry>,
    #[serde(default)]
    pub rules: BTreeMap<String, CatalogRuleEntry>,
    #[serde(default)]
    pub ct_packages: BTreeMap<String, CatalogAssetEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ct_catalog: Option<CatalogAssetEntry>,
    #[serde(default)]
    pub reference_tables: BTreeMap<String, CatalogAssetEntry>,
}

/// Metadata extracted from an original rule YAML without interpreting the rule.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuleMetadata {
    pub id: Option<String>,
    pub status: Option<String>,
    pub version: Option<String>,
    pub authorities: Vec<RuleAuthorityEntry>,
}

/// YAML input format selected explicitly by the caller.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RuleFormat {
    #[default]
    Cdisc,
    Custom,
}

/// Rule-selection inputs independent of process CLI parsing.
#[derive(Debug, Clone, Default)]
pub struct RuleSelectionRequest {
    pub catalog_dir: Option<PathBuf>,
    pub standard: Option<String>,
    pub version: Option<String>,
    pub substandard: Option<String>,
    pub local_rules: Vec<PathBuf>,
    pub include_rules: Vec<String>,
    pub exclude_rules: Vec<String>,
    pub format: RuleFormat,
}

/// One selected rule and its original YAML text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectedRule {
    pub id: String,
    pub yaml: String,
    pub path: PathBuf,
    pub local: bool,
    pub format: RuleFormat,
    pub source: Option<ResourceSource>,
}

/// A non-fatal rule-selection problem: one malformed or incomplete
/// rule file skipped while the remaining rules continue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RuleSelectionDiagnostic {
    pub code: &'static str,
    pub path: PathBuf,
    pub message: String,
}

/// Catalog or rule-selection failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogError {
    Io {
        path: PathBuf,
        message: String,
    },
    InvalidCatalog {
        path: PathBuf,
        message: String,
    },
    UnsafeCatalogPath {
        path: String,
    },
    UnsupportedSchemaVersion {
        version: u32,
    },
    MissingIndex {
        path: PathBuf,
    },
    InvalidRuleYaml {
        path: PathBuf,
        message: String,
    },
    MissingRuleId {
        path: PathBuf,
    },
    DuplicateRuleId {
        id: String,
        first_path: PathBuf,
        second_path: PathBuf,
    },
    UnknownRuleId {
        id: String,
    },
    NoRulesSelected,
    MissingSelectionKey {
        key: &'static str,
    },
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, message } => write!(f, "cannot read {}: {message}", path.display()),
            Self::InvalidCatalog { path, message } => {
                write!(f, "invalid catalog {}: {message}", path.display())
            }
            Self::UnsafeCatalogPath { path } => {
                write!(f, "catalog path {path:?} is not a safe relative path")
            }
            Self::UnsupportedSchemaVersion { version } => {
                write!(f, "unsupported catalog schema_version {version}")
            }
            Self::MissingIndex { path } => {
                write!(f, "catalog index {} does not exist", path.display())
            }
            Self::InvalidRuleYaml { path, message } => {
                write!(f, "invalid rule YAML {}: {message}", path.display())
            }
            Self::MissingRuleId { path } => {
                write!(f, "CDISC-format rule {} has no Core.Id", path.display())
            }
            Self::DuplicateRuleId {
                id,
                first_path,
                second_path,
            } => write!(
                f,
                "duplicate rule id {id:?} with different definitions in {} and {}",
                first_path.display(),
                second_path.display()
            ),
            Self::UnknownRuleId { id } => write!(f, "requested rule id {id:?} is not available"),
            Self::NoRulesSelected => write!(f, "no rules remain after selection and exclusion"),
            Self::MissingSelectionKey { key } => write!(f, "catalog rule selection requires {key}"),
        }
    }
}
impl std::error::Error for CatalogError {}

fn io(path: &Path, error: std::io::Error) -> CatalogError {
    CatalogError::Io {
        path: path.to_path_buf(),
        message: error.to_string(),
    }
}

/// Normalizes a standard/product key. The Define-XML `STDTMIG` typo is the SDTMIG product.
pub fn normalize_standard(value: &str) -> String {
    let normalized = value.trim().to_ascii_lowercase();
    if normalized == "stdtmig" {
        "sdtmig".to_string()
    } else {
        normalized
    }
}

/// Normalizes dotted or dashed numeric versions (`3-4` and `3.4` both become `3.4`).
pub fn normalize_version(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed
        .bytes()
        .all(|byte| byte.is_ascii_digit() || byte == b'.' || byte == b'-')
    {
        trimmed.replace('-', ".")
    } else {
        trimmed.to_string()
    }
}

/// Normalizes a TIG substandard key.
pub fn normalize_substandard(value: &str) -> String {
    value.trim().to_ascii_lowercase()
}

fn safe_relative(root: &Path, relative: &str) -> Result<PathBuf, CatalogError> {
    let rel = Path::new(relative);
    if relative.is_empty()
        || rel.is_absolute()
        || rel.components().any(|component| {
            matches!(
                component,
                Component::Prefix(_) | Component::RootDir | Component::ParentDir
            )
        })
    {
        return Err(CatalogError::UnsafeCatalogPath {
            path: relative.to_string(),
        });
    }
    Ok(root.join(rel))
}

impl CatalogIndex {
    /// Loads and validates `<catalog_dir>/index.json`.
    ///
    /// When the directory exists but has no `index.json`, a catalog is
    /// synthesized from the standard `library/`, `ct/`, and `rules/`
    /// subdirectories; a directory with none of those still fails as missing.
    pub fn load(catalog_dir: impl AsRef<Path>) -> Result<Self, CatalogError> {
        Self::load_with_diagnostics(catalog_dir).map(|(index, _)| index)
    }

    /// [`CatalogIndex::load`] plus the non-fatal rule-file problems
    /// collected during `rules/` discovery — malformed YAML files are
    /// skipped and reported instead of failing the whole catalog.
    pub fn load_with_diagnostics(
        catalog_dir: impl AsRef<Path>,
    ) -> Result<(Self, Vec<RuleSelectionDiagnostic>), CatalogError> {
        let root = catalog_dir.as_ref();
        let index_path = root.join("index.json");
        if !index_path.is_file() {
            if root.is_dir() {
                return Self::discover(root, &index_path);
            }
            return Err(CatalogError::MissingIndex { path: index_path });
        }
        let bytes = fs::read(&index_path).map_err(|error| io(&index_path, error))?;
        let index: Self =
            serde_json::from_slice(&bytes).map_err(|error| CatalogError::InvalidCatalog {
                path: index_path.clone(),
                message: format!("invalid JSON: {error}"),
            })?;
        if index.schema_version != 1 {
            return Err(CatalogError::UnsupportedSchemaVersion {
                version: index.schema_version,
            });
        }
        index.validate_paths()?;
        Ok((index, Vec::new()))
    }

    /// Synthesizes an index from `library/`, `ct/`, and `rules/` subdirectories.
    fn discover(
        root: &Path,
        index_path: &Path,
    ) -> Result<(Self, Vec<RuleSelectionDiagnostic>), CatalogError> {
        let library_dir = root.join("library");
        let ct_dir = root.join("ct");
        let rules_dir = root.join("rules");
        let ct_catalog_rel = [
            "ct-catalog.json",
            "ct_catalog.json",
            "ct/ct-catalog.json",
            "ct/ct_catalog.json",
        ]
        .iter()
        .find(|relative| root.join(relative).is_file())
        .map(|relative| relative.to_string());
        if !library_dir.is_dir()
            && !ct_dir.is_dir()
            && !rules_dir.is_dir()
            && ct_catalog_rel.is_none()
        {
            return Err(CatalogError::MissingIndex {
                path: index_path.to_path_buf(),
            });
        }

        let mut standards = Vec::new();
        let mut seen_standards = BTreeSet::new();
        if library_dir.is_dir() {
            standards = discover_library(root, &library_dir, &mut seen_standards)?;
        }

        let mut ct_packages = BTreeMap::new();
        if ct_dir.is_dir() {
            for file in sorted_files(&ct_dir, false)? {
                if file
                    .extension()
                    .is_none_or(|extension| !extension.eq_ignore_ascii_case("json"))
                {
                    continue;
                }
                let Some(stem) = file.file_stem().and_then(|stem| stem.to_str()) else {
                    continue;
                };
                if stem.eq_ignore_ascii_case("ct_catalog")
                    || stem.eq_ignore_ascii_case("ct-catalog")
                {
                    continue;
                }
                let name = file
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                ct_packages.insert(
                    stem.to_ascii_lowercase(),
                    CatalogAssetEntry {
                        path: format!("ct/{name}"),
                        source: None,
                    },
                );
            }
        }

        let mut rules = BTreeMap::new();
        let mut diagnostics = Vec::new();
        if rules_dir.is_dir() {
            for file in sorted_files(&rules_dir, true)? {
                let is_yaml = file.extension().is_some_and(|extension| {
                    extension.eq_ignore_ascii_case("yml") || extension.eq_ignore_ascii_case("yaml")
                });
                if !is_yaml {
                    continue;
                }
                let yaml = read_yaml(&file)?;
                let metadata = match extract_rule_metadata_from_yaml(&yaml) {
                    Ok(metadata) => metadata,
                    Err(message) => {
                        diagnostics.push(RuleSelectionDiagnostic {
                            code: "invalid_rule_yaml",
                            path: file.clone(),
                            message,
                        });
                        continue;
                    }
                };
                let Some(id) = metadata.id.filter(|id| !id.trim().is_empty()) else {
                    continue;
                };
                let relative = file
                    .strip_prefix(root)
                    .unwrap_or(&file)
                    .to_string_lossy()
                    .replace('\\', "/");
                if rules.contains_key(&id) {
                    return Err(CatalogError::InvalidCatalog {
                        path: rules_dir.clone(),
                        message: format!("duplicate rule Core.Id {id:?} in rules/"),
                    });
                }
                rules.insert(
                    id,
                    CatalogRuleEntry {
                        path: relative,
                        status: metadata.status,
                        version: metadata.version,
                        authorities: metadata.authorities,
                        source: None,
                    },
                );
            }
        }

        let index = Self {
            schema_version: 1,
            standards,
            rules,
            ct_packages,
            ct_catalog: ct_catalog_rel.map(|path| CatalogAssetEntry { path, source: None }),
            reference_tables: BTreeMap::new(),
        };
        index.validate_paths()?;
        Ok((index, diagnostics))
    }
}

/// Files directly or recursively under `dir` in sorted order.
fn sorted_files(dir: &Path, recursive: bool) -> Result<Vec<PathBuf>, CatalogError> {
    let mut out = Vec::new();
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), CatalogError> {
        for entry in fs::read_dir(dir).map_err(|error| io(dir, error))? {
            let entry = entry.map_err(|error| io(dir, error))?;
            let path = entry.path();
            let file_type = entry.file_type().map_err(|error| io(&path, error))?;
            if file_type.is_dir() {
                walk(&path, out)?;
            } else if file_type.is_file() {
                out.push(path);
            }
        }
        Ok(())
    }
    if recursive {
        walk(dir, &mut out)?;
    } else {
        for entry in fs::read_dir(dir).map_err(|error| io(dir, error))? {
            let entry = entry.map_err(|error| io(dir, error))?;
            let path = entry.path();
            if entry
                .file_type()
                .map_err(|error| io(&path, error))?
                .is_file()
            {
                out.push(path);
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Normalizes a `_links` href to the canonical `/mdr/...` form.
fn normalize_href(href: &str) -> String {
    let trimmed = href.trim();
    let without_api = trimmed.strip_prefix("/api").unwrap_or(trimmed);
    if without_api.starts_with('/') {
        without_api.to_string()
    } else {
        format!("/{without_api}")
    }
}

/// One parsed `library/*.json` file before cross-resolution.
struct LibraryCandidate {
    path: String,
    self_href: Option<String>,
    model_href: Option<String>,
    stem: String,
}

/// Classifies a library href or filename stem as a model or an IG entry.
enum LibraryIdentity {
    Model {
        name: String,
        version: String,
    },
    Ig {
        standard: String,
        version: String,
        substandard: Option<String>,
    },
}

fn classify_library_key(key: &str) -> Option<LibraryIdentity> {
    // `/mdr/integrated/tig/<version>/<substandard>`
    let normalized = key.trim_matches('/');
    let segments: Vec<&str> = normalized.split('/').collect();
    if segments.len() == 5 && segments[0] == "mdr" && segments[1] == "integrated" {
        return Some(LibraryIdentity::Ig {
            standard: segments[2].to_string(),
            version: segments[3].to_string(),
            substandard: Some(segments[4].to_string()),
        });
    }
    if segments.len() == 3 && segments[0] == "mdr" {
        let name = segments[1];
        let version = segments[2];
        if name.ends_with("ig") && name.len() > 2 {
            return Some(LibraryIdentity::Ig {
                standard: name.to_string(),
                version: version.to_string(),
                substandard: None,
            });
        }
        return Some(LibraryIdentity::Model {
            name: name.to_string(),
            version: version.to_string(),
        });
    }
    None
}

fn classify_library_stem(stem: &str) -> Option<LibraryIdentity> {
    // `tig-<version>-<substandard>` before the plain `<name>-<version>` form.
    if let Some(rest) = stem.strip_prefix("tig-") {
        let mut parts = rest.rsplitn(2, '-');
        if let (Some(substandard), Some(version)) = (parts.next(), parts.next()) {
            if !version.is_empty() && !substandard.is_empty() {
                return Some(LibraryIdentity::Ig {
                    standard: "tig".to_string(),
                    version: version.to_string(),
                    substandard: Some(substandard.to_string()),
                });
            }
        }
    }
    let split = stem.find('-')?;
    let (name, version) = (&stem[..split], &stem[split + 1..]);
    if name.is_empty() || version.is_empty() {
        return None;
    }
    if name.ends_with("ig") && name.len() > 2 {
        Some(LibraryIdentity::Ig {
            standard: name.to_string(),
            version: version.to_string(),
            substandard: None,
        })
    } else {
        Some(LibraryIdentity::Model {
            name: name.to_string(),
            version: version.to_string(),
        })
    }
}

fn discover_library(
    root: &Path,
    library_dir: &Path,
    seen: &mut BTreeSet<(String, String, String)>,
) -> Result<Vec<CatalogStandardEntry>, CatalogError> {
    let _ = root;
    let mut candidates = Vec::new();
    for file in sorted_files(library_dir, false)? {
        if file
            .extension()
            .is_none_or(|extension| !extension.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        let name = file
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let stem = file
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_default()
            .to_string();
        let text = fs::read_to_string(&file).map_err(|error| io(&file, error))?;
        let json: serde_json::Value =
            serde_json::from_str(&text).map_err(|error| CatalogError::InvalidCatalog {
                path: file.clone(),
                message: format!("invalid JSON: {error}"),
            })?;
        let links = json.get("_links");
        let self_href = links
            .and_then(|links| links.get("self"))
            .and_then(|link| link.get("href"))
            .and_then(serde_json::Value::as_str)
            .map(normalize_href);
        let model_href = links
            .and_then(|links| links.get("model"))
            .and_then(|link| link.get("href"))
            .and_then(serde_json::Value::as_str)
            .map(normalize_href);
        candidates.push(LibraryCandidate {
            path: format!("library/{name}"),
            self_href,
            model_href,
            stem,
        });
    }

    // Models first so IG entries can resolve their `_links.model` href.
    let mut model_paths: HashMap<String, String> = HashMap::new();
    let mut model_keys: BTreeMap<(String, String), String> = BTreeMap::new();
    for candidate in &candidates {
        let identity = candidate
            .self_href
            .as_deref()
            .and_then(classify_library_key)
            .or_else(|| classify_library_stem(&candidate.stem));
        if let Some(LibraryIdentity::Model { name, version }) = identity {
            model_keys.insert(
                (normalize_standard(&name), normalize_version(&version)),
                candidate.path.clone(),
            );
            if let Some(href) = &candidate.self_href {
                model_paths.insert(href.clone(), candidate.path.clone());
            }
        }
    }

    let mut standards = Vec::new();
    for candidate in &candidates {
        let identity = candidate
            .self_href
            .as_deref()
            .and_then(classify_library_key)
            .or_else(|| classify_library_stem(&candidate.stem));
        let Some(LibraryIdentity::Ig {
            standard,
            version,
            substandard,
        }) = identity
        else {
            continue;
        };
        let model_path = match candidate.model_href.as_deref() {
            // An explicitly declared `_links.model.href` only ever matches the
            // exact href; never bind a different model version silently.
            Some(href) => model_paths.get(href).cloned(),
            None => {
                // Fall back to the conventional model for the IG family: the
                // IG name without its trailing `ig` (sdtmig -> sdtm). `tig`
                // itself is not a `<product>ig` family name. With several
                // models in the family, pick the lexicographically last
                // version deterministically.
                let model_name = standard.strip_suffix("ig").filter(|name| name.len() >= 2);
                model_name.and_then(|model_name| {
                    let normalized = normalize_standard(model_name);
                    model_keys
                        .iter()
                        .rev()
                        .find(|((name, _), _)| name == &normalized)
                        .map(|(_, path)| path.clone())
                })
            }
        };
        let key = (
            normalize_standard(&standard),
            normalize_version(&version),
            substandard
                .as_deref()
                .map(normalize_substandard)
                .unwrap_or_default(),
        );
        if !seen.insert(key.clone()) {
            return Err(CatalogError::InvalidCatalog {
                path: library_dir.to_path_buf(),
                message: format!(
                    "duplicate library entry for {} {}{}",
                    key.0,
                    key.1,
                    if key.2.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", key.2)
                    }
                ),
            });
        }
        standards.push(CatalogStandardEntry {
            standard,
            version,
            substandard,
            ig_path: candidate.path.clone(),
            model_path,
            source: None,
        });
    }
    Ok(standards)
}

impl CatalogIndex {
    fn validate_paths(&self) -> Result<(), CatalogError> {
        let root = Path::new(".");
        for entry in &self.standards {
            safe_relative(root, &entry.ig_path)?;
            if let Some(path) = &entry.model_path {
                safe_relative(root, path)?;
            }
        }
        for entry in self.rules.values() {
            safe_relative(root, &entry.path)?;
        }
        for entry in self
            .ct_packages
            .values()
            .chain(self.ct_catalog.iter())
            .chain(self.reference_tables.values())
        {
            safe_relative(root, &entry.path)?;
        }
        Ok(())
    }

    /// Resolves a catalog-relative asset path after the same traversal validation used at load.
    pub fn asset_path(
        catalog_dir: impl AsRef<Path>,
        relative: &str,
    ) -> Result<PathBuf, CatalogError> {
        safe_relative(catalog_dir.as_ref(), relative)
    }

    /// Finds a standard asset by normalized key; an omitted requested substandard matches only entries without one.
    pub fn standard_entry(
        &self,
        standard: &str,
        version: &str,
        substandard: Option<&str>,
    ) -> Option<&CatalogStandardEntry> {
        let standard = normalize_standard(standard);
        let version = normalize_version(version);
        let substandard = substandard.map(normalize_substandard);
        self.standards.iter().find(|entry| {
            normalize_standard(&entry.standard) == standard
                && normalize_version(&entry.version) == version
                && entry.substandard.as_deref().map(normalize_substandard) == substandard
        })
    }
}

fn yaml_value<'a>(mapping: &'a Yaml, key: &str) -> Option<&'a Yaml> {
    mapping.as_hash()?.get(&Yaml::String(key.to_string()))
}

fn yaml_string(value: Option<&Yaml>) -> Option<String> {
    match value? {
        Yaml::String(value) => Some(value.clone()),
        Yaml::Real(value) => Some(value.to_string()),
        Yaml::Integer(value) => Some(value.to_string()),
        Yaml::Boolean(value) => Some(value.to_string()),
        _ => None,
    }
}

/// Extracts rule identity and authority applicability directly from original YAML text.
pub fn extract_rule_metadata_from_yaml(yaml: &str) -> Result<RuleMetadata, String> {
    let documents = YamlLoader::load_from_str(yaml).map_err(|error| error.to_string())?;
    let root = documents
        .first()
        .ok_or_else(|| "empty YAML document".to_string())?;
    let core = yaml_value(root, "Core");
    let id = yaml_string(core.and_then(|core| yaml_value(core, "Id")));
    let status = yaml_string(core.and_then(|core| yaml_value(core, "Status")));
    let version = yaml_string(core.and_then(|core| yaml_value(core, "Version")));
    let mut authorities = Vec::new();
    if let Some(entries) = yaml_value(root, "Authorities").and_then(Yaml::as_vec) {
        for authority in entries {
            let Some(organization) = yaml_string(yaml_value(authority, "Organization")) else {
                continue;
            };
            if let Some(standards) = yaml_value(authority, "Standards").and_then(Yaml::as_vec) {
                for standard in standards {
                    let Some(name) = yaml_string(yaml_value(standard, "Name")) else {
                        continue;
                    };
                    let Some(version) = yaml_string(yaml_value(standard, "Version")) else {
                        continue;
                    };
                    authorities.push(RuleAuthorityEntry {
                        organization: organization.clone(),
                        standard: name,
                        version,
                        substandard: yaml_string(yaml_value(standard, "Substandard")),
                    });
                }
            }
        }
    }
    Ok(RuleMetadata {
        id,
        status,
        version,
        authorities,
    })
}

fn read_yaml(path: &Path) -> Result<String, CatalogError> {
    fs::read_to_string(path).map_err(|error| io(path, error))
}

fn authority_matches(
    authority: &RuleAuthorityEntry,
    standard: &str,
    version: &str,
    substandard: Option<&str>,
) -> bool {
    let organization = authority.organization.trim().to_ascii_lowercase();
    (organization == "cdisc" || organization == "fda")
        && normalize_standard(&authority.standard) == standard
        && normalize_version(&authority.version) == version
        && substandard.is_none_or(|requested| {
            authority.substandard.as_deref().is_none_or(|actual| {
                normalize_substandard(actual) == normalize_substandard(requested)
            })
        })
}

fn insert_candidate(
    candidates: &mut HashMap<String, SelectedRule>,
    rule: SelectedRule,
) -> Result<(), CatalogError> {
    match candidates.entry(rule.id.clone()) {
        std::collections::hash_map::Entry::Vacant(entry) => {
            entry.insert(rule);
            Ok(())
        }
        std::collections::hash_map::Entry::Occupied(entry) => {
            if entry.get().yaml == rule.yaml {
                Ok(())
            } else {
                Err(CatalogError::DuplicateRuleId {
                    id: rule.id,
                    first_path: entry.get().path.clone(),
                    second_path: rule.path,
                })
            }
        }
    }
}

fn local_rule_files(paths: &[PathBuf]) -> Result<Vec<PathBuf>, CatalogError> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), CatalogError> {
        for entry in fs::read_dir(dir).map_err(|error| io(dir, error))? {
            let entry = entry.map_err(|error| io(dir, error))?;
            let path = entry.path();
            let file_type = entry.file_type().map_err(|error| io(&path, error))?;
            if file_type.is_dir() {
                walk(&path, out)?;
            } else if file_type.is_file()
                && path.extension().is_some_and(|extension| {
                    extension.eq_ignore_ascii_case("yml") || extension.eq_ignore_ascii_case("yaml")
                })
            {
                out.push(path);
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    for path in paths {
        if path.is_dir() {
            let mut nested = Vec::new();
            walk(path, &mut nested)?;
            nested.sort();
            files.extend(nested);
        } else if path.is_file() {
            files.push(path.clone());
        } else {
            return Err(CatalogError::Io {
                path: path.clone(),
                message: "not a YAML file or directory".to_string(),
            });
        }
    }
    Ok(files)
}

fn custom_file_id(path: &Path, used: &mut BTreeSet<String>) -> String {
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("rule");
    let mut id = format!("local:{stem}");
    let mut ordinal = 2;
    while !used.insert(id.clone()) {
        id = format!("local:{stem}:{ordinal}");
        ordinal += 1;
    }
    id
}

/// Selects catalog and local rules, then applies include/exclude ID filters.
pub fn select_rules(request: &RuleSelectionRequest) -> Result<Vec<SelectedRule>, CatalogError> {
    select_rules_with_diagnostics(request).map(|(rules, _)| rules)
}

/// [`select_rules`] plus the non-fatal per-rule problems collected
/// along the way. Malformed or `Core.Id`-less rule files are skipped
/// and reported; when every candidate file is broken the first
/// diagnostic is returned as the error so a single broken `-lr` file
/// still fails the run.
pub fn select_rules_with_diagnostics(
    request: &RuleSelectionRequest,
) -> Result<(Vec<SelectedRule>, Vec<RuleSelectionDiagnostic>), CatalogError> {
    let mut diagnostics = Vec::new();
    let mut candidates = HashMap::new();
    let mut catalog_order = Vec::new();
    if let Some(catalog_dir) = &request.catalog_dir {
        let standard = request
            .standard
            .as_deref()
            .ok_or(CatalogError::MissingSelectionKey { key: "standard" })?;
        let version = request
            .version
            .as_deref()
            .ok_or(CatalogError::MissingSelectionKey { key: "version" })?;
        let (index, catalog_diagnostics) = CatalogIndex::load_with_diagnostics(catalog_dir)?;
        diagnostics.extend(catalog_diagnostics);
        let normalized_standard = normalize_standard(standard);
        let normalized_version = normalize_version(version);
        for (id, entry) in &index.rules {
            if entry
                .status
                .as_deref()
                .is_some_and(|status| !status.eq_ignore_ascii_case("Published"))
            {
                continue;
            }
            if !entry.authorities.iter().any(|authority| {
                authority_matches(
                    authority,
                    &normalized_standard,
                    &normalized_version,
                    request.substandard.as_deref(),
                )
            }) {
                continue;
            }
            let path = CatalogIndex::asset_path(catalog_dir, &entry.path)?;
            let yaml = read_yaml(&path)?;
            let metadata = match extract_rule_metadata_from_yaml(&yaml) {
                Ok(metadata) => metadata,
                Err(message) => {
                    diagnostics.push(RuleSelectionDiagnostic {
                        code: "invalid_rule_yaml",
                        path: path.clone(),
                        message,
                    });
                    continue;
                }
            };
            if metadata.id.as_deref() != Some(id.as_str()) {
                diagnostics.push(RuleSelectionDiagnostic {
                    code: "invalid_rule_yaml",
                    path: path.clone(),
                    message: format!(
                        "catalog key {id:?} does not match YAML Core.Id {:?}",
                        metadata.id
                    ),
                });
                continue;
            }
            if !metadata
                .status
                .as_deref()
                .is_some_and(|status| status.eq_ignore_ascii_case("Published"))
            {
                continue;
            }
            catalog_order.push(id.clone());
            insert_candidate(
                &mut candidates,
                SelectedRule {
                    id: id.clone(),
                    yaml,
                    path,
                    local: false,
                    format: RuleFormat::Cdisc,
                    source: entry.source.clone(),
                },
            )?;
        }
    }

    let mut local_order = Vec::new();
    let mut used_custom_ids = BTreeSet::new();
    for path in local_rule_files(&request.local_rules)? {
        let yaml = read_yaml(&path)?;
        let metadata = match extract_rule_metadata_from_yaml(&yaml) {
            Ok(metadata) => metadata,
            Err(message) => {
                diagnostics.push(RuleSelectionDiagnostic {
                    code: "invalid_rule_yaml",
                    path: path.clone(),
                    message,
                });
                continue;
            }
        };
        let id = match metadata.id.filter(|id| !id.trim().is_empty()) {
            Some(id) => id,
            None if request.format == RuleFormat::Custom => {
                custom_file_id(&path, &mut used_custom_ids)
            }
            None => {
                diagnostics.push(RuleSelectionDiagnostic {
                    code: "missing_rule_id",
                    path: path.clone(),
                    message: "rule YAML has no Core.Id".to_string(),
                });
                continue;
            }
        };
        local_order.push(id.clone());
        insert_candidate(
            &mut candidates,
            SelectedRule {
                id,
                yaml,
                path,
                local: true,
                format: request.format,
                source: None,
            },
        )?;
    }

    let includes: BTreeSet<_> = request.include_rules.iter().cloned().collect();
    if !includes.is_empty() {
        for id in &includes {
            if !candidates.contains_key(id) {
                return Err(CatalogError::UnknownRuleId { id: id.clone() });
            }
        }
    }
    let excludes: BTreeSet<_> = request.exclude_rules.iter().cloned().collect();
    let mut ordered_ids = catalog_order;
    for id in local_order {
        if !ordered_ids.contains(&id) {
            ordered_ids.push(id);
        }
    }
    let selected: Vec<_> = ordered_ids
        .into_iter()
        .filter(|id| includes.is_empty() || includes.contains(id))
        .filter(|id| !excludes.contains(id))
        .filter_map(|id| candidates.get(&id).cloned())
        .collect();
    if selected.is_empty() {
        if let Some(first) = diagnostics.first() {
            return Err(match first.code {
                "missing_rule_id" => CatalogError::MissingRuleId {
                    path: first.path.clone(),
                },
                _ => CatalogError::InvalidRuleYaml {
                    path: first.path.clone(),
                    message: first.message.clone(),
                },
            });
        }
        return Err(CatalogError::NoRulesSelected);
    }
    Ok((selected, diagnostics))
}
