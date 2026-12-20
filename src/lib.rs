//! Rust library for evaluating CDISC Open Rules and custom rules.
//!
//! - [`evaluate_rule_on_submission`] and
//!   [`evaluate_rule_on_submission_with_references`] evaluate one CDISC Open
//!   Rules YAML rule over every submitted dataset — no designated target —
//!   and return a [`SubmissionReport`] of per-dataset [`RuleReport`]s. The
//!   Python binding shares this evaluator.
//! - [`evaluate_custom_rule_on_submission`] evaluates the simplified
//!   custom-rule YAML grammar through the same typed decoder,
//!   reference resolution, inventory, and reporting pipeline.
//! - [`Rule`], [`Scope`], [`BasicMatch`], and [`RuleOperation`] build
//!   reusable rules in code that evaluate through the same engine.
//! - [`ReferenceData`] carries the explicit reference inputs a rule reads:
//!   Define-XML, Library, controlled terminology, STF, external
//!   dictionaries, and named reference tables.
//! - [`domain_table`] and [`DomainTable`] combine split tables of one
//!   logical domain while preserving each row's source position.
//! - [`Plan::collect`] runs standalone checks of every supported leaf
//!   family plus Boolean composition over Arrow data and returns
//!   row-level outcome chunks.
//! - [`operations`] runs the standalone aggregations, metadata queries,
//!   Library/CT/external-dictionary queries, and table-free list operations
//!   a rule's `Operations` block would perform.
//!
//! # Example
//!
//! Evaluate `all(any(A, B), not(A))` where `A` flags rows whose `IDVAR`
//! equals the literal `"VISIT"` and `B` flags rows whose `IDVAR` equals
//! the `VISIT` column:
//!
//! ```
//! use arrow_array::{ArrayRef, RecordBatch, Scalar, StringArray};
//! use arrow_schema::{DataType, Field, Schema};
//! use core_rs::{Budget, Column, Operand, Plan};
//! use std::sync::Arc;
//!
//! let schema = Arc::new(Schema::new(vec![
//!     Field::new("IDVAR", DataType::Utf8, true),
//!     Field::new("VISIT", DataType::Utf8, true),
//! ]));
//! let idvar = StringArray::from(vec![Some("VISIT"), Some("VISITNUM"), None]);
//! let visit = StringArray::from(vec![Some("SCREENING"), Some("VISITNUM"), None]);
//! let batch = RecordBatch::try_new(
//!     schema,
//!     vec![
//!         Arc::new(idvar) as ArrayRef,
//!         Arc::new(visit) as ArrayRef,
//!     ],
//! )
//! .unwrap();
//! let table = vec![batch];
//!
//! let literal_visit = || {
//!     Operand::Scalar(Scalar::new(
//!         Arc::new(StringArray::from(vec![Some("VISIT")])) as ArrayRef,
//!     ))
//! };
//! let a = Plan::equal_to(Column::Name("IDVAR".to_string()), literal_visit());
//! let b = Plan::equal_to(
//!     Column::Name("IDVAR".to_string()),
//!     Operand::Column(Column::Name("VISIT".to_string())),
//! );
//! let plan = Plan::all([Plan::any([a.clone(), b]), Plan::not(a)]);
//!
//! let outcome = plan.collect(Some(&table), &Budget::default()).unwrap();
//! let tags: Vec<&str> = outcome
//!     .chunks()
//!     .iter()
//!     .flat_map(|chunk| chunk.iter().map(|value| value.unwrap()))
//!     .collect();
//! assert_eq!(tags, ["pass", "fail", "pass"]);
//! ```

mod check;
mod core;
pub mod digest;
mod matching;
pub mod operations;
mod reference;
mod rule;

/// The package version of the `core_rs` validation engine.
pub const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

#[doc(hidden)]
pub const DATASET_JSON_HEADER_DECIMAL_SCALE_UNRESOLVED: &str =
    "core_rs_io.decimal_scale_unresolved";

pub use check::comparison::EqualityConversion;
pub use check::date::{DateComponent, DateOperand};
pub use check::domain_presence::DomainCondition;
pub use check::order_checks::SortKey;
pub use check::plan::{Column, Operand, Plan};
pub use check::string_checks::{LengthOperand, StringOperand};
pub use core::budget::Budget;
pub use core::dataset::{DatasetEntry, DatasetKind};
pub use core::domain_table::{DomainTable, domain_table};
pub use core::error::{CapacityResource, EvaluationError};
pub use core::outcome::Outcome;
pub use core::scope::{ScopeContext, TigSubstandard};
pub use matching::JoinType;
pub use operations::{DefineLookupError, ListOperand, define_variable_metadata};
pub use reference::define_xml::{
    DatasetResolution, DefineCodelist, DefineCodelistItem, DefineDataset, DefineMetadata,
    DefineStandard, DefineVariable, DefineVersion, DefineXmlError, ReferenceData,
};
pub use reference::external_dictionary::{
    ExternalDictionary, ExternalDictionaryType, LookupOptions, MeddraVersionOperand,
};
pub use reference::library::{
    CtCodelist, CtMetadata, CtPackageId, CtTerm, LibraryClass, LibraryDomain, LibraryMetadata,
    LibraryStandard, LibraryVariable,
};
pub use reference::metadata::MetadataInputError;
pub use reference::stf::{StfMetadata, StfXmlError};
pub use rule::DomainResult;
pub use rule::builder::{BasicMatch, Rule, RuleOperation, Scope};
pub use rule::ir::Sensitivity;
pub use rule::{
    CheckOutcome, DatasetContributor, DatasetFinding, DatasetOutputValue, DatasetScalarValue,
    DefineDatasetFinding, DefineItemOrigin, DefinePresenceReport, ExecutionStatus, GroupFinding,
    MatchedDatasetRow, NamedOutputValue, OutputValue, RecordFinding, RowOrigin, RuleDiagnostic,
    RuleReport, StudyFinding, StudyReason, StudyReport, SubmissionReport, VariableFinding,
    evaluate_custom_rule_on_submission, evaluate_rule_on_submission,
    evaluate_rule_on_submission_with_references,
};
pub use rule::{RuleAuthorityReference, RuleMetadata};
