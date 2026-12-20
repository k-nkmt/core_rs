//! Local catalog and reference loading for the `core-rs` CLI.

pub mod batch;
pub mod catalog;
pub mod references;
pub mod report;
pub mod self_update;
pub mod update_cache;
pub mod validate;
pub mod xlsx;

pub use batch::{
    BatchExecutionMetrics, BatchValidationError, BatchValidationRequest, BatchValidationResult,
    DatasetSummary, RuleExecutionResult, TableCachePolicy, evaluate_rules_on_inventory,
    run_batch_validation,
};
pub use catalog::{
    CatalogAssetEntry, CatalogError, CatalogIndex, CatalogRuleEntry, CatalogStandardEntry,
    ResourceSource, RuleAuthorityEntry, RuleFormat, RuleMetadata, RuleSelectionDiagnostic,
    RuleSelectionRequest, SelectedRule, extract_rule_metadata_from_yaml, normalize_standard,
    normalize_substandard, normalize_version, select_rules, select_rules_with_diagnostics,
};
pub use references::{
    ExternalDictionaryPaths, LoadedReferences, ProvenanceEntry, ReferenceDiagnostic,
    ReferenceError, ReferenceProvenance, ReferenceRequest, load_references,
    reference_table_batches,
};
pub use report::{
    ReportMetadata, build_stdout_envelope, build_validation_report, decimal128_string,
};
pub use self_update::{
    CHECKSUM_ASSET_NAME, DEFAULT_UPDATE_REPO, SelfUpdateError, SelfUpdateOptions,
    SelfUpdateSummary, normalize_version_tag, parse_repo, run_self_update,
};
pub use update_cache::{UpdateCacheError, UpdateCacheOptions, UpdateCacheSummary, update_cache};
pub use validate::{
    OutputFormat, ValidateError, ValidateExecution, ValidateOptions, execute_validate,
    resolve_output_path, resolve_output_paths, validate_output_target,
};
pub use xlsx::{build_validation_report_xlsx_bytes, write_validation_report_xlsx};
