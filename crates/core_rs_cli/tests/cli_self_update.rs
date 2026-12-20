//! `core-rs self-update` CLI surface: argument parsing, help output,
//! and the placeholder-repository guard — all offline.

use std::process::Command;

fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_core-rs"))
        .args(args)
        .output()
        .expect("core-rs binary runs")
}

#[test]
fn self_update_help_lists_options() {
    let output = run(&["self-update", "--help"]);
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    for flag in ["--check", "--version", "--yes", "--repo", "--token"] {
        assert!(stdout.contains(flag), "help is missing {flag}:\n{stdout}");
    }
}

/// A placeholder repository is rejected before any network
/// access: exit code 2, a clear stderr message, and empty stdout.
#[test]
fn self_update_check_with_placeholder_repo_fails_cleanly() {
    let output = run(&["self-update", "--check", "--repo", "OWNER/core_rs"]);
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("OWNER/core_rs"), "{stderr}");
    assert!(stderr.contains("placeholder"), "{stderr}");
    assert!(stdout_is_empty(&output), "stdout must stay clean");
}

#[test]
fn self_update_without_check_with_placeholder_repo_fails_cleanly() {
    let output = run(&["self-update", "--yes", "--repo", "OWNER/core_rs"]);
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("placeholder"), "{stderr}");
    assert!(stdout_is_empty(&output), "stdout must stay clean");
}

#[test]
fn self_update_repo_override_rejects_malformed_values() {
    for raw in ["noslash", "a/b/c", "owner/", "https://github.com/a/b"] {
        let output = run(&["self-update", "--check", "--repo", raw]);
        assert_eq!(output.status.code(), Some(2), "repo {raw:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("invalid self-update configuration"),
            "repo {raw:?}: {stderr}"
        );
    }
}

#[test]
fn self_update_rejects_invalid_version_before_network() {
    let output = run(&[
        "self-update",
        "--check",
        "--repo",
        "octocat/core_rs",
        "--version",
        "not semver",
    ]);
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("semver"), "{stderr}");
}

fn stdout_is_empty(output: &std::process::Output) -> bool {
    output.stdout.is_empty()
}
