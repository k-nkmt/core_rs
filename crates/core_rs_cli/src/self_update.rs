//! `core-rs self-update` — GitHub Releases binary replacement with
//! mandatory checksum verification.

use serde::Serialize;
use std::fmt;

/// Default release repository.
pub const DEFAULT_UPDATE_REPO: &str = "k-nkmt/core_rs";

/// The release asset carrying `sha256sum`-format checksums for every
/// binary asset; verification against it is mandatory.
pub const CHECKSUM_ASSET_NAME: &str = "SHA256SUMS";

/// Inputs for one self-update run.
#[derive(Debug, Clone)]
pub struct SelfUpdateOptions {
    pub repo: String,
    pub target_version: Option<String>,
    pub check_only: bool,
    pub auth_token: Option<String>,
    pub target: Option<String>,
}

/// The JSON summary printed after a check or install.
#[derive(Debug, Clone, Serialize)]
pub struct SelfUpdateSummary {
    pub status: String,
    pub current_version: String,
    pub target_version: String,
    pub repository: String,
    pub target: String,
    pub asset_name: Option<String>,
    pub replaced: bool,
}

/// Self-update failure. Error text is scrubbed of the auth token.
#[derive(Debug)]
pub enum SelfUpdateError {
    Config { message: String },
    Update { message: String },
}

impl fmt::Display for SelfUpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config { message } => write!(f, "invalid self-update configuration: {message}"),
            Self::Update { message } => write!(f, "self-update failed: {message}"),
        }
    }
}
impl std::error::Error for SelfUpdateError {}

fn config(message: impl Into<String>) -> SelfUpdateError {
    SelfUpdateError::Config {
        message: message.into(),
    }
}

fn scrub_secret(text: &str, token: Option<&str>) -> String {
    match token.filter(|token| !token.is_empty()) {
        Some(token) => text.replace(token, "[REDACTED]"),
        None => text.to_string(),
    }
}

/// Splits `owner/name`, rejecting empty segments, extra separators,
/// whitespace, URL schemes, and the placeholder owner.
pub fn parse_repo(raw: &str) -> Result<(&str, &str), SelfUpdateError> {
    if raw.contains("://") || raw.contains('@') {
        return Err(config(format!(
            "repository must use owner/name form, got {raw:?}"
        )));
    }
    let parts: Vec<&str> = raw.split('/').collect();
    if parts.len() != 2 {
        return Err(config(format!(
            "repository must use exactly one owner/name separator, got {raw:?}"
        )));
    }
    let (owner, name) = (parts[0], parts[1]);
    if owner.is_empty() || name.is_empty() {
        return Err(config(format!(
            "repository owner and name must be non-empty, got {raw:?}"
        )));
    }
    if raw.bytes().any(|byte| byte.is_ascii_whitespace()) {
        return Err(config(format!(
            "repository must not contain whitespace, got {raw:?}"
        )));
    }
    if owner.eq_ignore_ascii_case("OWNER") {
        return Err(config(format!(
            "the placeholder repository {raw:?} must be replaced with the real \
             release repository via --repo <owner/repo> / CORE_RS_UPDATE_REPO"
        )));
    }
    Ok((owner, name))
}

/// Normalizes `0.2.0` or `v0.2.0` to the `v0.2.0` release tag form;
/// rejects empty, whitespace, or non-semver strings.
pub fn normalize_version_tag(raw: &str) -> Result<String, SelfUpdateError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(config("version must be non-empty"));
    }
    if trimmed.len() != raw.len() || raw.bytes().any(|byte| byte.is_ascii_whitespace()) {
        return Err(config(format!(
            "version must not contain whitespace: {raw:?}"
        )));
    }
    let bare = trimmed.strip_prefix('v').unwrap_or(trimmed);
    if semver::Version::parse(bare).is_err() {
        return Err(config(format!(
            "version is not a valid semver tag: {raw:?}"
        )));
    }
    Ok(format!("v{bare}"))
}

/// Runs the self-update check or install. Validation of the
/// repository and target version completes before any network call.
pub fn run_self_update(options: &SelfUpdateOptions) -> Result<SelfUpdateSummary, SelfUpdateError> {
    let (owner, name) = parse_repo(&options.repo)?;
    let tag = options
        .target_version
        .as_deref()
        .map(normalize_version_tag)
        .transpose()?;
    let target = options
        .target
        .clone()
        .unwrap_or_else(|| self_update::get_target().to_string());
    let current_version = env!("CARGO_PKG_VERSION").to_string();
    let token = options
        .auth_token
        .as_deref()
        .filter(|token| !token.is_empty());
    let scrub = |message: &str| scrub_secret(message, token);

    let mut builder = self_update::backends::github::Update::configure();
    builder
        .repo_owner(owner)
        .repo_name(name)
        .bin_name("core-rs")
        .current_version(&current_version)
        .target(&target)
        .show_download_progress(false)
        .show_output(false)
        .no_confirm(true)
        .checksum_from_asset(CHECKSUM_ASSET_NAME)
        .verify_release_digest(true);
    if let Some(token) = token {
        builder.auth_token(token);
    }
    if let Some(tag) = &tag {
        builder.release_tag(tag);
    }
    let updater = builder
        .build()
        .map_err(|error| config(scrub(&error.to_string())))?;

    let base = SelfUpdateSummary {
        status: String::new(),
        current_version,
        target_version: String::new(),
        repository: format!("{owner}/{name}"),
        target: target.clone(),
        asset_name: None,
        replaced: false,
    };

    if options.check_only {
        let release = if let Some(tag) = &tag {
            updater.get_release_version(tag)
        } else {
            updater.get_latest_release().and_then(|releases| {
                releases
                    .into_vec()
                    .into_iter()
                    .next()
                    .ok_or_else(self_update::Error::no_release_found)
            })
        }
        .map_err(|error| SelfUpdateError::Update {
            message: scrub(&error.to_string()),
        })?;
        let asset = release
            .asset_for(&target, None)
            .ok_or_else(|| SelfUpdateError::Update {
                message: format!("no release asset matches target {target}"),
            })?;
        let newer = match &tag {
            // An explicit pin reports any difference — downgrades
            // included — as an available change.
            Some(_) => release.version() != base.current_version,
            None => self_update::version::bump_is_greater(&base.current_version, release.version())
                .unwrap_or(false),
        };
        return Ok(SelfUpdateSummary {
            status: if newer {
                "update_available"
            } else {
                "up_to_date"
            }
            .to_string(),
            target_version: release.version().to_string(),
            asset_name: Some(asset.name().to_string()),
            ..base
        });
    }

    let status = updater.update().map_err(|error| SelfUpdateError::Update {
        message: scrub(&error.to_string()),
    })?;
    match status {
        self_update::VersionStatus::UpToDate(version) => Ok(SelfUpdateSummary {
            status: "up_to_date".to_string(),
            target_version: version,
            replaced: false,
            ..base
        }),
        self_update::VersionStatus::Updated(version) => Ok(SelfUpdateSummary {
            status: "updated".to_string(),
            target_version: version,
            replaced: true,
            ..base
        }),
        other => Err(SelfUpdateError::Update {
            message: format!("unexpected update status: {other:?}"),
        }),
    }
}

#[cfg(test)]
#[path = "self_update_tests.rs"]
mod tests;
