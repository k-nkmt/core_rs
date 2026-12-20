//! Domain-pattern column handling shared by the `Record Data` and
//! `Dataset Contents Check against Define XML` projection paths.
//!
//! A `--`-prefixed name (`--TERM`, `--TESTCD`, `--TRT`, and every
//! other `NameForm::Prefixed` pattern) resolves against the declared
//! domain — never the loaded table — and presence is decided on the
//! raw submitted schema before any projected sentinel column could
//! mask an absence. An output for an absent expanded column reports
//! [`ABSENT_COLUMN_TEXT`] (`"Not in dataset"`).

use crate::check::engine::TableMetadata;
use crate::core::name::{NameForm, expand_name, name_form};

/// The output text an absent expanded pattern column reports.
pub(crate) const ABSENT_COLUMN_TEXT: &str = "Not in dataset";

/// Whether `name` is a `--`-prefixed domain pattern (`--TERM`,
/// `--TESTCD`, `--TRT`, and every other `NameForm::Prefixed` form).
pub(crate) fn is_domain_pattern(name: &str) -> bool {
    name_form(name) == NameForm::Prefixed
}

/// Expands `name` against the declared `domain` — `Err(name)` when a
/// domain pattern has no declared domain; non-patterns pass through.
pub(crate) fn expanded_column(name: &str, domain: Option<&str>) -> Result<String, String> {
    expand_name(name.to_string(), domain)
}

/// Whether the already-expanded column exists in the submitted
/// table's raw schema — the check that runs before a projected
/// sentinel would mask the absence.
pub(crate) fn column_present(table: &TableMetadata, expanded: &str) -> bool {
    table.name_to_index.contains_key(expanded)
}

#[cfg(test)]
#[path = "term_columns_tests.rs"]
mod tests;
