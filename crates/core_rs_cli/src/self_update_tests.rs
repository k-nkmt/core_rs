use super::*;

#[test]
fn parse_repo_accepts_owner_slash_name() {
    assert_eq!(
        parse_repo("octocat/core_rs").unwrap(),
        ("octocat", "core_rs")
    );
    assert_eq!(parse_repo("my-org/core.rs").unwrap(), ("my-org", "core.rs"));
}

#[test]
fn parse_repo_rejects_malformed_values() {
    for raw in [
        "",
        "noslash",
        "/name",
        "owner/",
        "a/b/c",
        "https://github.com/a/b",
        "git@github.com:a/b",
        "own er/name",
        "owner/na me",
    ] {
        assert!(parse_repo(raw).is_err(), "expected rejection: {raw:?}");
    }
}

#[test]
fn parse_repo_rejects_placeholder() {
    assert_eq!(
        parse_repo(DEFAULT_UPDATE_REPO).unwrap(),
        ("k-nkmt", "core_rs")
    );
    let error = parse_repo("OWNER/core_rs").expect_err("placeholder must be rejected");
    let message = error.to_string();
    assert!(message.contains("OWNER/core_rs"), "{message}");
    assert!(message.contains("--repo"), "{message}");
    assert!(message.contains("CORE_RS_UPDATE_REPO"), "{message}");
    // case-insensitive owner match
    assert!(parse_repo("owner/core_rs").is_err());
    assert!(parse_repo("Owner/core_rs").is_err());
}

#[test]
fn normalize_version_tag_accepts_bare_and_prefixed_semver() {
    assert_eq!(normalize_version_tag("0.2.0").unwrap(), "v0.2.0");
    assert_eq!(normalize_version_tag("v0.2.0").unwrap(), "v0.2.0");
    assert_eq!(normalize_version_tag("1.0.0-rc.1").unwrap(), "v1.0.0-rc.1");
}

#[test]
fn normalize_version_tag_rejects_invalid_values() {
    for raw in ["", "  ", "nightly", "1.0", "v 1.0.0", "1.0.0 "] {
        assert!(
            normalize_version_tag(raw).is_err(),
            "expected rejection: {raw:?}"
        );
    }
}

/// A placeholder repository fails validation before network access.
#[test]
fn placeholder_repo_fails_before_network() {
    let error = run_self_update(&SelfUpdateOptions {
        repo: "OWNER/core_rs".to_string(),
        target_version: None,
        check_only: true,
        auth_token: None,
        target: None,
    })
    .expect_err("placeholder must fail");
    assert!(error.to_string().contains("placeholder"), "{error}");
}

#[test]
fn invalid_version_fails_before_network_even_with_valid_repo() {
    let error = run_self_update(&SelfUpdateOptions {
        repo: "octocat/core_rs".to_string(),
        target_version: Some("not semver".to_string()),
        check_only: true,
        auth_token: None,
        target: None,
    })
    .expect_err("invalid version must fail");
    assert!(error.to_string().contains("semver"), "{error}");
}

#[test]
fn token_scrubbing_replaces_secret() {
    assert_eq!(
        scrub_secret(
            "authorization failed for token abc123xyz",
            Some("abc123xyz")
        ),
        "authorization failed for token [REDACTED]"
    );
    assert_eq!(scrub_secret("plain", Some("")), "plain");
    assert_eq!(scrub_secret("plain", None), "plain");
}
