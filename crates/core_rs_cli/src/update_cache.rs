//! CDISC Library cache download, validation, and atomic publication.

use crate::catalog::{
    CatalogAssetEntry, CatalogError, CatalogIndex, CatalogRuleEntry, CatalogStandardEntry,
    ResourceSource, extract_rule_metadata_from_yaml, normalize_standard, normalize_substandard,
    normalize_version,
};
use crate::references::reference_table_batches;
use core_rs::{Budget, CtMetadata, CtPackageId, ExecutionStatus, LibraryMetadata, ReferenceData};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const DEFAULT_API_BASE_URL: &str = "https://library.cdisc.org/api";

/// Inputs for one cache-update run.
#[derive(Clone)]
pub struct UpdateCacheOptions {
    pub cache_path: PathBuf,
    pub api_key: Option<String>,
    pub api_base_url: String,
    pub standard: Option<String>,
    pub version: Option<String>,
    pub substandard: Option<String>,
    pub additional_igs: Vec<(String, String)>,
    pub ct_packages: Vec<String>,
    pub fetch_ct_catalog: bool,
    pub rules_url: Option<String>,
    pub rules_dir: Option<PathBuf>,
    pub reference_tables: Vec<(String, String)>,
}

impl fmt::Debug for UpdateCacheOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UpdateCacheOptions")
            .field("cache_path", &self.cache_path)
            .field("api_key", &self.api_key.as_ref().map(|_| "[REDACTED]"))
            .field("api_base_url", &self.api_base_url)
            .field("standard", &self.standard)
            .field("version", &self.version)
            .field("substandard", &self.substandard)
            .field("additional_igs", &self.additional_igs)
            .field("ct_packages", &self.ct_packages)
            .field("fetch_ct_catalog", &self.fetch_ct_catalog)
            .field("rules_url", &self.rules_url)
            .field("rules_dir", &self.rules_dir)
            .field("reference_tables", &self.reference_tables)
            .finish()
    }
}

impl Default for UpdateCacheOptions {
    fn default() -> Self {
        Self {
            cache_path: PathBuf::new(),
            api_key: None,
            api_base_url: DEFAULT_API_BASE_URL.to_string(),
            standard: None,
            version: None,
            substandard: None,
            additional_igs: Vec::new(),
            ct_packages: Vec::new(),
            fetch_ct_catalog: true,
            rules_url: None,
            rules_dir: None,
            reference_tables: Vec::new(),
        }
    }
}

/// A non-fatal per-asset warning recorded during a successful update.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UpdateCacheWarning {
    pub kind: String,
    pub id: Option<String>,
    pub origin: String,
    pub code: String,
    pub message: String,
}

/// Counts published by a successful update.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UpdateCacheSummary {
    pub cache_path: PathBuf,
    pub index_path: PathBuf,
    pub standards: usize,
    pub rules: usize,
    pub ct_packages: usize,
    pub ct_catalog: bool,
    pub reference_tables: usize,
    pub warnings: Vec<UpdateCacheWarning>,
}

/// Cache-update failure. Error text is scrubbed of the request API key.
#[derive(Debug)]
pub enum UpdateCacheError {
    Config { message: String },
    Catalog(CatalogError),
    Io { path: PathBuf, message: String },
    Http { url: String, message: String },
    Validation { subject: String, message: String },
}

impl fmt::Display for UpdateCacheError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config { message } => write!(f, "invalid update-cache configuration: {message}"),
            Self::Catalog(error) => write!(f, "{error}"),
            Self::Io { path, message } => write!(f, "cannot write {}: {message}", path.display()),
            Self::Http { url, message } => write!(f, "cannot fetch {url}: {message}"),
            Self::Validation { subject, message } => {
                write!(f, "invalid cache resource {subject}: {message}")
            }
        }
    }
}
impl std::error::Error for UpdateCacheError {}
impl From<CatalogError> for UpdateCacheError {
    fn from(error: CatalogError) -> Self {
        Self::Catalog(error)
    }
}

fn io(path: &Path, error: std::io::Error) -> UpdateCacheError {
    UpdateCacheError::Io {
        path: path.to_path_buf(),
        message: error.to_string(),
    }
}

fn validation(subject: impl Into<String>, message: impl Into<String>) -> UpdateCacheError {
    UpdateCacheError::Validation {
        subject: subject.into(),
        message: message.into(),
    }
}

fn scrub_secret(text: &str, api_key: Option<&str>) -> String {
    match api_key.filter(|key| !key.is_empty()) {
        Some(key) => text.replace(key, "[REDACTED]"),
        None => text.to_string(),
    }
}

fn safe_uri(uri: &str) -> String {
    uri.split(['?', '#']).next().unwrap_or(uri).to_string()
}

fn url_origin(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let mut authority = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .rsplit('@')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if authority.is_empty() {
        return None;
    }
    let default_port = if scheme.eq_ignore_ascii_case("http") {
        ":80"
    } else {
        ":443"
    };
    if authority.ends_with(default_port) {
        let without_port = authority.trim_end_matches(default_port);
        if !without_port.is_empty() && !without_port.ends_with(':') {
            authority = without_port.to_string();
        }
    }
    Some(format!("{}://{}", scheme.to_ascii_lowercase(), authority))
}

fn fetch_text(
    url: &str,
    transmit_api_key: Option<&str>,
    scrub_api_key: Option<&str>,
) -> Result<String, UpdateCacheError> {
    // Automatic redirect following can replay custom headers to a different
    // host, so redirects are treated as explicit fetch failures instead.
    let config = ureq::Agent::config_builder().max_redirects(0).build();
    let agent = ureq::Agent::new_with_config(config);
    let mut request = agent.get(url);
    if let Some(key) = transmit_api_key {
        request = request.header("api-key", key);
    }
    let safe_url = safe_uri(url);
    let mut response = request.call().map_err(|error| {
        let message = match error {
            ureq::Error::StatusCode(status) => format!("HTTP status {status}"),
            other => other.to_string(),
        };
        UpdateCacheError::Http {
            url: safe_url.clone(),
            message: scrub_secret(&message, scrub_api_key),
        }
    })?;
    if (300..400).contains(&response.status().as_u16()) {
        return Err(UpdateCacheError::Http {
            url: safe_url,
            message: format!("HTTP redirect status {} is not followed", response.status()),
        });
    }
    // `Body::read_to_string` caps at 10MB by default; library payloads
    // can be larger, so stream through the unlimited reader instead.
    let mut body = String::new();
    std::io::Read::read_to_string(&mut response.body_mut().as_reader(), &mut body).map_err(
        |error| UpdateCacheError::Http {
            url: safe_url,
            message: scrub_secret(
                &format!("cannot read response body: {error}"),
                scrub_api_key,
            ),
        },
    )?;
    Ok(body)
}

fn fetch_api_text(
    url: &str,
    api_base_url: &str,
    api_key: Option<&str>,
) -> Result<String, UpdateCacheError> {
    let transmit_api_key = api_key.filter(|_| url_origin(url) == url_origin(api_base_url));
    fetch_text(url, transmit_api_key, api_key)
}

fn dashed_version(version: &str) -> String {
    normalize_version(version).replace('.', "-")
}

fn endpoint(base: &str, suffix: &str) -> String {
    format!(
        "{}/{}",
        base.trim_end_matches('/'),
        suffix.trim_start_matches('/')
    )
}

fn linked_endpoint(base: &str, href: &str) -> String {
    if href.starts_with("http://") || href.starts_with("https://") {
        return href.to_string();
    }
    let base = base.trim_end_matches('/');
    if let Some(root_relative) = href.strip_prefix('/') {
        // CDISC Library deployments sometimes return `/api/mdr/...` even when
        // the configured API base URL already ends in `/api`.
        if base.ends_with("/api")
            && let Some(without_duplicate) = root_relative.strip_prefix("api/")
        {
            return format!("{base}/{without_duplicate}");
        }
        format!("{base}/{root_relative}")
    } else {
        endpoint(base, href)
    }
}

fn standard_endpoint(
    base: &str,
    standard: &str,
    version: &str,
    substandard: Option<&str>,
) -> String {
    let product = normalize_standard(standard);
    let version = dashed_version(version);
    if product == "tig" {
        if let Some(substandard) = substandard {
            return endpoint(
                base,
                &format!(
                    "mdr/integrated/tig/{}/{}",
                    version,
                    normalize_substandard(substandard)
                ),
            );
        }
    }
    endpoint(base, &format!("mdr/{product}/{version}"))
}

fn model_href(ig_json: &str) -> Option<String> {
    let value: Value = serde_json::from_str(ig_json).ok()?;
    value
        .get("_links")?
        .get("model")?
        .get("href")?
        .as_str()
        .map(str::to_string)
}

fn iso_timestamp_now() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let days = seconds.div_euclid(86_400);
    let seconds_of_day = seconds.rem_euclid(86_400);
    // Howard Hinnant's civil-from-days conversion, with day zero at 1970-01-01.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        seconds_of_day / 3_600,
        (seconds_of_day % 3_600) / 60,
        seconds_of_day % 60
    )
}

fn source(name: &str, version: Option<&str>, uri: &str, retrieved_at: &str) -> ResourceSource {
    ResourceSource {
        name: Some(name.to_string()),
        version: version.map(str::to_string),
        uri: Some(safe_uri(uri)),
        retrieved_at: Some(retrieved_at.to_string()),
    }
}

fn safe_file_component(raw: &str) -> String {
    let mut out = String::new();
    for character in raw.chars() {
        if character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.') {
            out.push(character);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "resource".to_string()
    } else {
        out
    }
}

fn unique_rule_path(id: &str, used: &mut BTreeSet<String>) -> String {
    let stem = safe_file_component(id);
    let mut candidate = format!("rules/{stem}.yaml");
    let mut ordinal = 2;
    while !used.insert(candidate.clone()) {
        candidate = format!("rules/{stem}-{ordinal}.yaml");
        ordinal += 1;
    }
    candidate
}

fn upsert_standard(index: &mut CatalogIndex, entry: CatalogStandardEntry) {
    let key_matches = |existing: &CatalogStandardEntry| {
        normalize_standard(&existing.standard) == normalize_standard(&entry.standard)
            && normalize_version(&existing.version) == normalize_version(&entry.version)
            && existing.substandard.as_deref().map(normalize_substandard)
                == entry.substandard.as_deref().map(normalize_substandard)
    };
    if let Some(existing) = index
        .standards
        .iter_mut()
        .find(|existing| key_matches(existing))
    {
        *existing = entry;
    } else {
        index.standards.push(entry);
    }
    index.standards.sort_by(|left, right| {
        (
            normalize_standard(&left.standard),
            normalize_version(&left.version),
            left.substandard.clone(),
        )
            .cmp(&(
                normalize_standard(&right.standard),
                normalize_version(&right.version),
                right.substandard.clone(),
            ))
    });
}

struct PendingAsset {
    relative_path: String,
    bytes: Vec<u8>,
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn hashed_relative_path(relative_path: &str, bytes: &[u8]) -> String {
    let hash = format!("{:016x}", fnv1a64(bytes));
    let slash = relative_path.rfind('/').map_or(0, |index| index + 1);
    if let Some(dot) = relative_path[slash..].rfind('.') {
        let dot = slash + dot;
        format!(
            "{}.{}.{}",
            &relative_path[..dot],
            hash,
            &relative_path[dot + 1..]
        )
    } else {
        format!("{relative_path}.{hash}")
    }
}

impl PendingAsset {
    fn text(relative_path: impl Into<String>, text: &str) -> Self {
        let relative_path = relative_path.into();
        let bytes = text.as_bytes().to_vec();
        let relative_path = hashed_relative_path(&relative_path, &bytes);
        Self {
            relative_path,
            bytes,
        }
    }
}

fn push_text_asset(assets: &mut Vec<PendingAsset>, relative_path: &str, text: &str) -> String {
    let asset = PendingAsset::text(relative_path, text);
    let path = asset.relative_path.clone();
    assets.push(asset);
    path
}

struct StagedFile {
    temporary: PathBuf,
    final_path: PathBuf,
    published: bool,
}

struct PublishGuard {
    staged: Vec<StagedFile>,
    index_temporary: Option<PathBuf>,
    committed: bool,
}

impl PublishGuard {
    fn new() -> Self {
        Self {
            staged: Vec::new(),
            index_temporary: None,
            committed: false,
        }
    }
}

impl Drop for PublishGuard {
    fn drop(&mut self) {
        if !self.committed {
            for file in &self.staged {
                if file.published {
                    let _ = fs::remove_file(&file.final_path);
                } else {
                    let _ = fs::remove_file(&file.temporary);
                }
            }
            if let Some(path) = &self.index_temporary {
                let _ = fs::remove_file(path);
            }
        }
    }
}

fn stage_assets(
    cache_path: &Path,
    assets: &[PendingAsset],
) -> Result<PublishGuard, UpdateCacheError> {
    fs::create_dir_all(cache_path).map_err(|error| io(cache_path, error))?;
    let mut guard = PublishGuard::new();
    let mut seen = BTreeSet::new();
    for (ordinal, asset) in assets.iter().enumerate() {
        if !seen.insert(asset.relative_path.clone()) {
            continue;
        }
        let final_path = CatalogIndex::asset_path(cache_path, &asset.relative_path)?;
        if final_path.exists() {
            let existing = fs::read(&final_path).map_err(|error| io(&final_path, error))?;
            if existing == asset.bytes {
                continue;
            }
            return Err(validation(
                &asset.relative_path,
                "content-addressed catalog asset collision or conflicting non-file path",
            ));
        }
        if let Some(parent) = final_path.parent() {
            fs::create_dir_all(parent).map_err(|error| io(parent, error))?;
        }
        let temporary = final_path.with_file_name(format!(
            ".{}.tmp-{}-{ordinal}",
            final_path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("asset"),
            std::process::id()
        ));
        fs::write(&temporary, &asset.bytes).map_err(|error| io(&temporary, error))?;
        guard.staged.push(StagedFile {
            temporary,
            final_path,
            published: false,
        });
    }
    Ok(guard)
}

fn publish(
    cache_path: &Path,
    index: &CatalogIndex,
    assets: &[PendingAsset],
) -> Result<(), UpdateCacheError> {
    publish_with_failure_hook(cache_path, index, assets, None)
}

fn publish_with_failure_hook(
    cache_path: &Path,
    index: &CatalogIndex,
    assets: &[PendingAsset],
    fail_after_asset_renames: Option<usize>,
) -> Result<(), UpdateCacheError> {
    let mut guard = stage_assets(cache_path, assets)?;
    let index_path = cache_path.join("index.json");
    let index_temporary = cache_path.join(format!("index.json.tmp-{}", std::process::id()));
    let bytes = serde_json::to_vec_pretty(index).map_err(|error| {
        validation(
            "index.json",
            format!("cannot serialize catalog index: {error}"),
        )
    })?;
    fs::write(&index_temporary, bytes).map_err(|error| io(&index_temporary, error))?;
    guard.index_temporary = Some(index_temporary.clone());
    for (ordinal, file) in guard.staged.iter_mut().enumerate() {
        fs::rename(&file.temporary, &file.final_path)
            .map_err(|error| io(&file.final_path, error))?;
        file.published = true;
        if fail_after_asset_renames == Some(ordinal + 1) {
            return Err(validation(
                file.final_path.display().to_string(),
                "injected catalog asset publish failure",
            ));
        }
    }
    fs::rename(&index_temporary, &index_path).map_err(|error| io(&index_path, error))?;
    guard.committed = true;
    Ok(())
}

/// Validates rule YAML syntax and identity strictly. An engine-level
/// definition error (unsupported constructs in individual published rules)
/// is returned as a warning detail instead of aborting the update.
fn validate_rule_yaml(
    subject: &str,
    yaml: &str,
) -> Result<(crate::catalog::RuleMetadata, Option<String>), UpdateCacheError> {
    let metadata =
        extract_rule_metadata_from_yaml(yaml).map_err(|message| validation(subject, message))?;
    let budget = Budget::default();
    let report = core_rs::evaluate_rule_on_submission(yaml, &[], &budget, |_| {
        Ok::<_, std::convert::Infallible>(None)
    });
    let report = report.unwrap_or_else(|never| match never {});
    if report.status() == ExecutionStatus::Error {
        let detail = report
            .diagnostic()
            .map(|diagnostic| format!("{diagnostic:?}"))
            .unwrap_or_else(|| "rule evaluation failed".to_string());
        return Ok((metadata, Some(detail)));
    }
    Ok((metadata, None))
}

fn parse_rules_payload(
    body: &str,
    subject: &str,
) -> Result<Vec<(Option<String>, String)>, UpdateCacheError> {
    let parse_entry = |entry: &Value| -> Result<(Option<String>, String), UpdateCacheError> {
        if let Some(yaml) = entry.as_str() {
            return Ok((None, yaml.to_string()));
        }
        let object = entry
            .as_object()
            .ok_or_else(|| validation(subject, "rule entries must be strings or objects"))?;
        let yaml = object
            .get("yaml")
            .and_then(Value::as_str)
            .ok_or_else(|| validation(subject, "rule object has no string yaml field"))?;
        let id = object.get("id").and_then(Value::as_str).map(str::to_string);
        Ok((id, yaml.to_string()))
    };
    let Ok(value) = serde_json::from_str::<Value>(body) else {
        return Ok(vec![(None, body.to_string())]);
    };
    if let Some(rules) = value.get("rules").and_then(Value::as_object) {
        let mut entries = Vec::with_capacity(rules.len());
        let mut keys: Vec<&String> = rules.keys().collect();
        keys.sort();
        for key in keys {
            let rule_value = &rules[key];
            if let Some(yaml) = rule_value.as_str() {
                entries.push((Some(key.clone()), yaml.to_string()));
            } else if let Some(object) = rule_value.as_object() {
                if let Some(yaml) = object.get("yaml").and_then(Value::as_str) {
                    entries.push((Some(key.clone()), yaml.to_string()));
                } else {
                    let yaml = serde_json::to_string_pretty(rule_value).map_err(|error| {
                        validation(subject, format!("cannot serialize rule object: {error}"))
                    })?;
                    entries.push((Some(key.clone()), yaml));
                }
            } else {
                return Err(validation(
                    subject,
                    "rules object values must be strings or objects",
                ));
            }
        }
        return Ok(entries);
    }
    let entries = if let Some(array) = value.as_array() {
        array
    } else if let Some(array) = value.get("rules").and_then(Value::as_array) {
        array
    } else {
        return Err(validation(
            subject,
            "rules response must be a JSON array, an object with rules, or YAML text",
        ));
    };
    entries.iter().map(parse_entry).collect()
}

fn read_local_rules(dir: &Path) -> Result<Vec<(String, String)>, UpdateCacheError> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), UpdateCacheError> {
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
    let mut paths = Vec::new();
    walk(dir, &mut paths)?;
    paths.sort();
    paths
        .into_iter()
        .map(|path| {
            let yaml = fs::read_to_string(&path).map_err(|error| io(&path, error))?;
            Ok((path.display().to_string(), yaml))
        })
        .collect()
}

fn canonical_ct_id(raw: &str) -> Result<String, UpdateCacheError> {
    let parsed = CtPackageId::parse(raw)
        .map_err(|error| validation(format!("CT package {raw:?}"), error.to_string()))?;
    Ok(format!("{}ct-{}", parsed.standard_type(), parsed.date()))
}

fn extract_ct_catalog(body: &str) -> Result<Vec<String>, UpdateCacheError> {
    let value: Value = serde_json::from_str(body)
        .map_err(|error| validation("ct catalog", format!("invalid JSON: {error}")))?;
    let links = value
        .get("_links")
        .and_then(|links| links.get("packages"))
        .and_then(Value::as_array)
        .ok_or_else(|| validation("ct catalog", "missing _links.packages array"))?;
    let mut ids = BTreeSet::new();
    for entry in links {
        let href = entry
            .get("href")
            .and_then(Value::as_str)
            .ok_or_else(|| validation("ct catalog", "package link has no href string"))?;
        let tail = href
            .split(['?', '#'])
            .next()
            .unwrap_or(href)
            .rsplit('/')
            .next()
            .unwrap_or(href);
        ids.insert(canonical_ct_id(tail)?);
    }
    Ok(ids.into_iter().collect())
}

fn validate_reference_table(name: &str, body: &str) -> Result<(), UpdateCacheError> {
    let display_path = Path::new(name);
    let batches = reference_table_batches(body, display_path)
        .map_err(|error| validation(format!("reference table {name:?}"), error.to_string()))?;
    ReferenceData::new()
        .with_table(name, batches)
        .map_err(|error| validation(format!("reference table {name:?}"), error.to_string()))?;
    Ok(())
}

#[allow(clippy::too_many_lines)]
/// Downloads, validates, merges, and atomically publishes cache resources.
pub fn update_cache(options: &UpdateCacheOptions) -> Result<UpdateCacheSummary, UpdateCacheError> {
    if options.cache_path.as_os_str().is_empty() {
        return Err(UpdateCacheError::Config {
            message: "cache path is required".to_string(),
        });
    }
    if let Some(key) = &options.api_key
        && key.bytes().any(|byte| byte < 0x20 || byte == 0x7f)
    {
        return Err(UpdateCacheError::Config {
            message: "API key contains invalid HTTP header characters".to_string(),
        });
    }
    if options.standard.is_some() != options.version.is_some() {
        return Err(UpdateCacheError::Config {
            message: "standard and version must be supplied together".to_string(),
        });
    }
    let is_tig = options
        .standard
        .as_deref()
        .map(normalize_standard)
        .as_deref()
        == Some("tig");
    if options.substandard.is_some() && !is_tig {
        return Err(UpdateCacheError::Config {
            message: "substandard is only valid for TIG updates".to_string(),
        });
    }
    if is_tig {
        let Some(substandard) = options.substandard.as_deref() else {
            return Err(UpdateCacheError::Config {
                message: "TIG updates require a substandard".to_string(),
            });
        };
        if !matches!(
            normalize_substandard(substandard).as_str(),
            "sdtm" | "send" | "adam" | "cdash"
        ) {
            return Err(UpdateCacheError::Config {
                message: "TIG substandard must be SDTM, SEND, ADaM, or CDASH".to_string(),
            });
        }
    }

    let index_path = options.cache_path.join("index.json");
    let previous_index = index_path
        .is_file()
        .then(|| CatalogIndex::load(&options.cache_path))
        .transpose()?;
    let mut index = if let Some(existing) = previous_index.clone() {
        existing
    } else {
        CatalogIndex {
            schema_version: 1,
            standards: Vec::new(),
            rules: BTreeMap::new(),
            ct_packages: BTreeMap::new(),
            ct_catalog: None,
            reference_tables: BTreeMap::new(),
        }
    };
    let mut assets = Vec::<PendingAsset>::new();
    let retrieved_at = iso_timestamp_now();
    let api_key = options.api_key.as_deref();
    let base = options.api_base_url.trim_end_matches('/');
    let budget = Budget::default();
    let mut counts = UpdateCacheSummary {
        cache_path: options.cache_path.clone(),
        index_path: index_path.clone(),
        standards: 0,
        rules: 0,
        ct_packages: 0,
        ct_catalog: false,
        reference_tables: 0,
        warnings: Vec::new(),
    };

    let mut standard_requests = Vec::new();
    if let (Some(standard), Some(version)) = (&options.standard, &options.version) {
        standard_requests.push((
            standard.clone(),
            version.clone(),
            options.substandard.clone(),
        ));
    }
    for (standard, version) in &options.additional_igs {
        standard_requests.push((standard.clone(), version.clone(), None));
    }

    for (raw_standard, raw_version, substandard) in standard_requests {
        let standard = normalize_standard(&raw_standard);
        let version = normalize_version(&raw_version);
        let url = standard_endpoint(base, &standard, &version, substandard.as_deref());
        let ig_json = fetch_api_text(&url, base, api_key)?;
        let model_json = match model_href(&ig_json) {
            Some(href) => Some(fetch_api_text(
                &linked_endpoint(base, &href),
                base,
                api_key,
            )?),
            None => None,
        };
        let product = if standard == "tig" {
            match substandard.as_deref() {
                Some(substandard) => format!("tig/{}", normalize_substandard(substandard)),
                None => {
                    return Err(UpdateCacheError::Config {
                        message: "TIG updates require a substandard".to_string(),
                    });
                }
            }
        } else {
            standard.clone()
        };
        let subject = format!("{product}/{version}");
        LibraryMetadata::from_json(&product, &version, &ig_json, model_json.as_deref(), &budget)
            .map_err(|error| validation(&subject, error.to_string()))?;
        let directory = if standard == "tig" {
            format!(
                "library/tig/{}/{}",
                dashed_version(&version),
                substandard
                    .as_deref()
                    .map(normalize_substandard)
                    .unwrap_or_default()
            )
        } else {
            format!("library/{standard}/{}", dashed_version(&version))
        };
        let ig_path = push_text_asset(&mut assets, &format!("{directory}/ig.json"), &ig_json);
        let model_path = if let Some(model_json) = &model_json {
            Some(push_text_asset(
                &mut assets,
                &format!("{directory}/model.json"),
                model_json,
            ))
        } else {
            None
        };
        upsert_standard(
            &mut index,
            CatalogStandardEntry {
                standard: standard.clone(),
                version: version.clone(),
                substandard: substandard.as_deref().map(normalize_substandard),
                ig_path,
                model_path,
                source: Some(source(&subject, Some(&version), &url, &retrieved_at)),
            },
        );
        counts.standards += 1;
    }

    for raw_package in &options.ct_packages {
        let canonical = canonical_ct_id(raw_package)?;
        let url = endpoint(base, &format!("mdr/ct/packages/{canonical}"));
        let json = fetch_api_text(&url, base, api_key)?;
        CtMetadata::from_json(&canonical, &json, &budget)
            .map_err(|error| validation(format!("CT package {canonical}"), error.to_string()))?;
        let path = push_text_asset(&mut assets, &format!("ct/{canonical}.json"), &json);
        index.ct_packages.insert(
            canonical.clone(),
            CatalogAssetEntry {
                path,
                source: Some(source(
                    &canonical,
                    canonical.rsplit_once("ct-").map(|(_, date)| date),
                    &url,
                    &retrieved_at,
                )),
            },
        );
        counts.ct_packages += 1;
    }

    if options.fetch_ct_catalog {
        let url = endpoint(base, "mdr/ct/packages");
        let body = fetch_api_text(&url, base, api_key)?;
        let ids = extract_ct_catalog(&body)?;
        let json = serde_json::to_string_pretty(&ids).map_err(|error| {
            validation("ct catalog", format!("cannot serialize catalog: {error}"))
        })?;
        let catalog_path = push_text_asset(&mut assets, "ct/catalog.json", &json);
        index.ct_catalog = Some(CatalogAssetEntry {
            path: catalog_path,
            source: Some(source("ct_catalog", None, &url, &retrieved_at)),
        });
        counts.ct_catalog = true;
    }

    let mut rule_payloads = Vec::<(String, Option<String>, String)>::new();
    if let Some(dir) = &options.rules_dir {
        for (path, yaml) in read_local_rules(dir)? {
            rule_payloads.push((path, None, yaml));
        }
    } else if let Some(url) = options.rules_url.clone().or_else(|| {
        options.standard.as_ref().and_then(|standard| {
            options.version.as_ref().map(|version| {
                endpoint(
                    base,
                    &format!(
                        "mdr/rules/{}/{}",
                        normalize_standard(standard),
                        dashed_version(version)
                    ),
                )
            })
        })
    }) {
        let body = fetch_api_text(&url, base, api_key)?;
        for (id, yaml) in parse_rules_payload(&body, &url)? {
            rule_payloads.push((url.clone(), id, yaml));
        }
    }

    if !rule_payloads.is_empty() {
        let mut used_rule_paths = BTreeSet::new();
        for (origin, payload_id, yaml) in rule_payloads {
            // Malformed YAML or a missing Core.Id skips only this rule —
            // the rest of the catalog update continues.
            if let Err(message) = extract_rule_metadata_from_yaml(&yaml) {
                counts.warnings.push(UpdateCacheWarning {
                    kind: "rule".to_string(),
                    id: payload_id.clone(),
                    origin: origin.clone(),
                    code: "invalid_rule_yaml".to_string(),
                    message: format!("rule skipped: {message}"),
                });
                continue;
            }
            let (metadata, warning) = validate_rule_yaml(&origin, &yaml)?;
            let Some(id) = metadata.id.as_deref() else {
                counts.warnings.push(UpdateCacheWarning {
                    kind: "rule".to_string(),
                    id: payload_id.clone(),
                    origin: origin.clone(),
                    code: "missing_rule_id".to_string(),
                    message: "rule skipped: cataloged CDISC rules require Core.Id".to_string(),
                });
                continue;
            };
            if let Some(detail) = warning {
                counts.warnings.push(UpdateCacheWarning {
                    kind: "rule".to_string(),
                    id: Some(id.to_string()),
                    origin: origin.clone(),
                    code: "rule_evaluation_error".to_string(),
                    message: format!(
                        "rule {id} cataloged despite engine definition error: {detail}"
                    ),
                });
            }
            if let Some(payload_id) = payload_id.as_deref()
                && payload_id != id
            {
                return Err(validation(
                    &origin,
                    format!("rule payload id {payload_id:?} does not match YAML Core.Id {id:?}"),
                ));
            }
            let base_path = unique_rule_path(id, &mut used_rule_paths);
            let asset_path = push_text_asset(&mut assets, &base_path, &yaml);
            index.rules.insert(
                id.to_string(),
                CatalogRuleEntry {
                    path: asset_path,
                    status: metadata.status,
                    version: metadata.version.clone(),
                    authorities: metadata.authorities,
                    source: Some(source(
                        id,
                        metadata.version.as_deref(),
                        &origin,
                        &retrieved_at,
                    )),
                },
            );
            counts.rules += 1;
        }
    }

    for (name, location) in &options.reference_tables {
        let body = if location.starts_with("http://") || location.starts_with("https://") {
            fetch_api_text(location, base, api_key)?
        } else {
            let path = PathBuf::from(location);
            fs::read_to_string(&path).map_err(|error| io(&path, error))?
        };
        validate_reference_table(name, &body)?;
        let path = push_text_asset(
            &mut assets,
            &format!("tables/{}.json", safe_file_component(name)),
            &body,
        );
        index.reference_tables.insert(
            name.clone(),
            CatalogAssetEntry {
                path,
                source: Some(source(name, None, location, &retrieved_at)),
            },
        );
        counts.reference_tables += 1;
    }

    publish(&options.cache_path, &index, &assets)?;
    Ok(counts)
}

#[cfg(test)]
#[path = "update_cache_tests.rs"]
mod tests;
