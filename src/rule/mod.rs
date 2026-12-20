//! YAML rule evaluation over caller-supplied Arrow dataset submissions.

use crate::check::engine::{self, SpanContext};
use crate::check::membership::{CaseFold, SortedList};
use crate::core::budget::{Budget, ResultPermit, WorkingPermit};
use crate::core::dataset::{DatasetEntry, Inventory};
use crate::core::decimal::{format_decimal128, supported_decimal128};
use crate::core::error::{CapacityResource, EvaluationError};
use crate::core::outcome::RowOutcome;
use crate::core::scope::ScopeContext;
use crate::core::scope::{ScopeSpec, Selector, Verdict};
use crate::matching::{JoinedColumns, MatchedRow};
use crate::operations::{self, StringList};
use crate::reference::define_xml::ReferenceData;
use crate::rule::ir::Sensitivity;
use arrow_array::types::{
    ArrowPrimitiveType, Float32Type, Float64Type, Int8Type, Int16Type, Int32Type, Int64Type,
    UInt8Type, UInt16Type, UInt32Type, UInt64Type,
};
use arrow_array::{
    Array, BooleanArray, Decimal128Array, LargeStringArray, ListArray, PrimitiveArray, RecordBatch,
    StringArray,
};
use arrow_schema::DataType;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::mem::size_of;
use std::sync::Arc;

pub(crate) mod builder;
pub(crate) mod eval;
pub(crate) mod ir;
pub(crate) mod metadata_check;
pub(crate) mod report;
pub(crate) mod term_columns;
pub(crate) mod yaml;
pub use crate::core::origin::RowOrigin;
pub use metadata_check::{DefineItemOrigin, VariableFinding};
pub(crate) use metadata_check::{
    dataset_report, define_failure, metadata_failure, resolve_define_dataset, variable_report,
};
pub use report::define_presence::{DefineDatasetFinding, DefinePresenceReport};
pub use report::group_findings::GroupFinding;
pub(crate) use report::study::evaluate_study_presence;
pub use report::study::{StudyFinding, StudyReason, StudyReport};

pub(crate) use report::*;

/// Execution status, independent of the rule's [`CheckOutcome`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionStatus {
    /// Evaluation completed; `outcome` carries the Check result.
    Succeeded,
    /// Required reference or structural input is missing or unusable.
    /// Examples include missing reference data, a domain attribute needed
    /// for `--` expansion, an output name collision after domain expansion,
    /// and unsupported operand types. Absent data columns and absent scope
    /// attributes are not incomplete: the rows they would decide skip, and
    /// scope membership is always decidable.
    Incomplete,
    /// The definition parses and names a recognized capability that
    /// this build does not implement.
    Unsupported,
    /// Malformed YAML, an adopted-shape violation, an inconsistent
    /// Arrow table, or a capacity/backend failure.
    Error,
}

/// The rule verdict when execution [`succeeded`](ExecutionStatus::Succeeded).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckOutcome {
    /// Rows were evaluated and none failed or skipped the check.
    Pass,
    /// At least one row violated the check.
    Fail,
    /// The dataset was outside scope or empty, or at least one row skipped
    /// the check and none failed. [`RuleReport::diagnostic`] gives the reason.
    Skip,
}

/// Why a report did not succeed, or what a `skip` outcome means.
#[derive(Debug, Clone)]
pub struct RuleDiagnostic {
    /// A stable machine-readable reason code identifying the producing
    /// site — `out_of_scope`, `empty_input`, `row_skipped`,
    /// `no_matched_rows`, `invalid_definition`, `unsupported_definition`,
    /// `invalid_inventory`, `missing_scope_attribute`,
    /// `missing_attribute`, `unknown_domain`,
    /// `missing_input`, `unresolved_reference`, `invalid_output`, or
    /// `evaluation_error`.
    pub code: &'static str,
    /// Human-readable reason.
    pub message: String,
    /// Definition path such as `Check.all[0].value`, when the
    /// diagnostic names a place in the rule document.
    pub path: Option<String>,
    /// 1-based source line, when the diagnostic names a position in
    /// the YAML source.
    pub line: Option<usize>,
    /// 1-based source column, paired with `line`.
    pub column: Option<usize>,
}

/// One typed `Output Variables` cell for a finding row. Empty strings
/// stay `Text("")`; Arrow nulls stay `Null` — the two never collapse.
#[derive(Debug, PartialEq)]
pub enum OutputValue {
    /// A `Utf8`/`LargeUtf8` cell.
    Text(String),
    /// A signed integer cell — `Int8`/`Int16`/`Int32`/`Int64` all
    /// carry here without loss.
    Int64(i64),
    /// An unsigned integer cell — `UInt8`/`UInt16`/`UInt32`/`UInt64`
    /// all carry here losslessly, `UInt64` max included.
    UInt64(u64),
    /// A `Float64` cell; `Float32` cells carry here after conversion.
    Float64(f64),
    /// A Decimal128 cell as its exact coefficient and scale. Equality
    /// is representation equality: `1.20` and `1.2` differ here even
    /// when they denote the same decimal number.
    Decimal128(i128, i8),
    /// A `Boolean` cell — the `Variable Metadata Check against
    /// Define XML` `define_variable_is_collected` column.
    Boolean(bool),
    /// An Arrow null.
    Null,
    /// A typed string list. Findings for the same whole-table
    /// operation result share one `Arc`.
    StringList(Arc<StringList>),
    /// The joined trial-arm `$id` output over an `Int64` TA
    /// `TAETORD` column — the arm's order-key set in first-
    /// occurrence order.
    Int64List(Vec<i64>),
    /// The joined trial-arm `$id` output over a `Float64` TA
    /// `TAETORD` column — same ordering, float reconstruction.
    Float64List(Vec<f64>),
    /// A typed Decimal128 set as exact coefficient/scale cells.
    Decimal128List(Vec<(i128, i8)>),
}

/// An output variable name paired with its value for one finding row.
#[derive(Debug)]
pub struct NamedOutputValue {
    name: Arc<str>,
    value: OutputValue,
}

impl NamedOutputValue {
    /// The resolved column name, after any `--NAME` expansion.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The typed cell value.
    pub fn value(&self) -> &OutputValue {
        &self.value
    }
}

/// One `Record`-sensitivity finding: a row that violated the check,
/// with its provenance and selected output values.
pub struct RecordFinding {
    dataset_id: Arc<str>,
    message: Arc<str>,
    origin: RowOrigin,
    /// The matched right-side row: `Some` only for Match findings
    /// whose left row paired, carrying the right dataset ID and its
    /// original `RowOrigin`.
    matched: Option<(Arc<str>, RowOrigin)>,
    /// The submitted variable the failing cell came from — `Some`
    /// only on `Value Check against Define XML Variable` findings.
    variable_name: Option<Arc<str>>,
    values: Vec<NamedOutputValue>,
}

impl RecordFinding {
    /// The identity of the dataset the row came from.
    pub fn dataset_id(&self) -> &str {
        &self.dataset_id
    }

    /// `Outcome.Message`, verbatim.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// The row's physical origin.
    pub fn origin(&self) -> RowOrigin {
        self.origin
    }

    /// The matched right-side row's origin and its dataset ID:
    /// `Some` when a `Match Datasets` left row paired with a right
    /// row, `None` for unmatched `left` join rows and for findings of
    /// rules without a Match.
    pub fn matched_origin(&self) -> Option<(&str, RowOrigin)> {
        self.matched
            .as_ref()
            .map(|(id, origin)| (id.as_ref(), *origin))
    }

    /// The submitted variable the failing cell came from: `Some`
    /// for a `Value Check against Define XML Variable` finding,
    /// `None` otherwise.
    pub fn variable_name(&self) -> Option<&str> {
        self.variable_name.as_deref()
    }

    /// The `variable_name` handle itself — a regroup clones the
    /// `Arc` for its lookup key rather than copying the text.
    pub(crate) fn variable_name_arc(&self) -> Option<Arc<str>> {
        self.variable_name.clone()
    }

    /// Selected `Output Variables` values, in declaration order.
    pub fn values(&self) -> &[NamedOutputValue] {
        &self.values
    }
}

/// One distinct output value and the dataset rows that produced it.
/// Rows keep their physical order and provenance.
pub struct DatasetContributor {
    value: Arc<str>,
    rows: Vec<RowOrigin>,
    /// The per-input dataset this contribution came from. `None` on
    /// ordinary single-source reports; multi-counterpart RELREC merges
    /// tag the target or one counterpart on every contribution.
    source_dataset_id: Option<Arc<str>>,
}

impl DatasetContributor {
    /// The original cell text, unescaped.
    pub fn value(&self) -> &str {
        &self.value
    }

    /// The rows contributing this value, in global row order.
    pub fn rows(&self) -> &[RowOrigin] {
        &self.rows
    }

    /// The input dataset this contribution came from; `None` unless
    /// a multi-counterpart joined Dataset finding carries per-source
    /// provenance.
    pub fn source_dataset_id(&self) -> Option<&str> {
        self.source_dataset_id.as_deref()
    }
}

/// One `Output Variables` result for a `Dataset`-sensitivity finding:
/// the resolved column name, the formatted value, and the distinct texts
/// that contributed to it in first-occurrence order.
pub struct DatasetOutputValue {
    name: Arc<str>,
    value: String,
    contributions: Vec<DatasetContributor>,
    /// The dataset the contributing cells came from — `Some` only on
    /// a `Match Datasets` finding whose projected column read the
    /// joined tables.
    source_dataset_id: Option<Arc<str>>,
}

impl DatasetOutputValue {
    /// The resolved column name, after any `--NAME` expansion.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The distinct cell texts joined with `", "`, each with `\` and
    /// `,` escaped, in first-occurrence order.
    pub fn value(&self) -> &str {
        &self.value
    }

    /// The distinct values and their contributing rows.
    pub fn contributions(&self) -> &[DatasetContributor] {
        &self.contributions
    }

    /// The dataset ID the contributing cells came from; `Some` only
    /// for a `Match Datasets` finding where the column could read
    /// either side of the join.
    pub fn source_dataset_id(&self) -> Option<&str> {
        self.source_dataset_id.as_deref()
    }
}

/// One joined row pair of a `Sensitivity: Dataset` `Match Datasets`
/// finding: the failing left (target) row and its matched right row —
/// `None` when a left-join row carried no right match.
pub struct MatchedDatasetRow {
    left: RowOrigin,
    right: Option<RowOrigin>,
    /// The right-side dataset for this pair. `None` means the report's
    /// single `matched_dataset_id` applies; multi-counterpart RELREC
    /// merges tag each pair whose row came from a different counterpart.
    right_dataset_id: Option<Arc<str>>,
}

impl MatchedDatasetRow {
    /// The left (target) row's origin.
    pub fn left(&self) -> RowOrigin {
        self.left
    }

    /// The matched right row's origin; `None` for an unmatched
    /// left-join row.
    pub fn right(&self) -> Option<RowOrigin> {
        self.right
    }

    /// The right-side dataset for this pair; `None` on ordinary
    /// single-counterpart reports, whose report-level matched ID applies.
    pub fn right_dataset_id(&self) -> Option<&str> {
        self.right_dataset_id.as_deref()
    }
}

/// One typed scalar `Output Variables` value of a Dataset finding,
/// with the dataset it came from.
#[derive(Debug)]
pub struct DatasetScalarValue {
    pub(crate) name: Arc<str>,
    pub(crate) value: OutputValue,
    pub(crate) source_dataset_id: Option<Arc<str>>,
}

impl DatasetScalarValue {
    /// The declared output name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The typed scalar value.
    pub fn value(&self) -> &OutputValue {
        &self.value
    }

    /// The dataset ID the value came from; `None` when the value
    /// names a dataset that was absent from the inventory.
    pub fn source_dataset_id(&self) -> Option<&str> {
        self.source_dataset_id.as_deref()
    }
}

/// One `Dataset`-sensitivity finding: the whole selected dataset
/// violated the check. `failing_rows` carries the violating rows and
/// `values` is projected over every selected row; a metadata-only
/// finding instead carries `scalar_values` and no rows, and a `minus`
/// output lands in `scalar_values` alongside its failing rows. A
/// `Match Datasets` finding additionally carries `matched_rows` and
/// can mix row-based `values` with `$id` scalars. A
/// `Variable Metadata Check` under `Sensitivity: Dataset` instead
/// carries every failing variable in `variable_findings`.
pub struct DatasetFinding {
    pub(crate) dataset_id: Arc<str>,
    pub(crate) message: Arc<str>,
    pub(crate) failing_rows: Vec<RowOrigin>,
    /// The joined `(left, right)` pairs that failed — nonempty only
    /// on a `Match Datasets` finding under `Sensitivity: Dataset`.
    pub(crate) matched_rows: Vec<MatchedDatasetRow>,
    pub(crate) values: Vec<DatasetOutputValue>,
    pub(crate) scalar_values: Vec<DatasetScalarValue>,
    pub(crate) variable_findings: Vec<VariableFinding>,
}

impl DatasetFinding {
    /// The identity of the dataset the finding came from.
    pub fn dataset_id(&self) -> &str {
        &self.dataset_id
    }

    /// `Outcome.Message`, verbatim.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// The rows that violated the check, in global row order.
    pub fn failing_rows(&self) -> &[RowOrigin] {
        &self.failing_rows
    }

    /// The joined `(left, right)` row pairs that failed a `Match
    /// Datasets` evaluation, in join order. Empty for every other
    /// finding shape.
    pub fn matched_rows(&self) -> &[MatchedDatasetRow] {
        &self.matched_rows
    }

    /// Selected row-based `Output Variables` values, in declaration
    /// order. Empty on a metadata-only finding such as Domain
    /// Presence; see [`DatasetFinding::scalar_values`].
    pub fn values(&self) -> &[DatasetOutputValue] {
        &self.values
    }

    /// Selected scalar `Output Variables` values, in declaration
    /// order. A `Match Datasets` finding can carry these alongside
    /// row-based `values`; every other finding shape carries one
    /// form or the other. A `minus` output is
    /// [`OutputValue::StringList`], one `Arc` shared by every finding
    /// that outputs the same list.
    pub fn scalar_values(&self) -> &[DatasetScalarValue] {
        &self.scalar_values
    }

    /// The failing variables of a `Variable Metadata Check` under
    /// `Sensitivity: Dataset`, in schema order. Empty for every
    /// other finding shape.
    pub fn variable_findings(&self) -> &[VariableFinding] {
        &self.variable_findings
    }
}

/// One `Authorities` organization/standard/reference combination
/// decoded from a rule definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleAuthorityReference {
    /// The `Organization` name, such as `CDISC`, `FDA`, or `PMDA`.
    pub organization: String,
    /// The standard `Name`.
    pub standard: String,
    /// The standard `Version`.
    pub standard_version: String,
    /// The standard `Substandard`, when declared.
    pub substandard: Option<String>,
    /// The reference's `Rule Identifier.Id`, when declared.
    pub rule_identifier_id: Option<String>,
    /// The reference's `Rule Identifier.Version`, when declared.
    pub rule_identifier_version: Option<String>,
}

/// Structured rule metadata decoded alongside the definition:
/// `Core`/`Executability`/`Authorities` content plus provenance
/// digests of the source document and its executable definition.
/// YAML-authored rules populate every captured field; code-built
/// rules carry the default empty metadata.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuleMetadata {
    /// The decoded `Core.Version`, when declared.
    pub core_version: Option<String>,
    /// The decoded `Core.Status`, when declared.
    pub core_status: Option<String>,
    /// The decoded `Executability`, when declared.
    pub executability: Option<String>,
    /// The decoded `Authorities` references in document order.
    pub authorities: Vec<RuleAuthorityReference>,
    /// Lowercase hex SHA-256 of the raw YAML source text. `None` for
    /// code-built rules.
    pub source_sha256: Option<String>,
    /// Lowercase hex SHA-256 of the canonicalized executable
    /// definition — the root keys that drive evaluation
    /// (`Check`, `Grouping_Variables`, `Match Datasets`,
    /// `Operations`, `Outcome`, `Rule Type`, `Scope`,
    /// `Sensitivity`) with mapping keys sorted and YAML scalar
    /// spelling normalized. `None` for code-built rules and for
    /// documents without any of those keys.
    pub definition_sha256: Option<String>,
}

/// The owned result of rule evaluation.
///
/// Findings are published after successful evaluation and projection. The
/// report holds their result reservation until it is dropped.
pub struct RuleReport {
    pub(crate) rule_id: Option<String>,
    pub(crate) dataset_id: String,
    pub(crate) status: ExecutionStatus,
    pub(crate) outcome: Option<CheckOutcome>,
    pub(crate) diagnostic: Option<RuleDiagnostic>,
    pub(crate) findings: Findings,
    /// The result reservation covering everything this report owns;
    /// `Some` only when findings exist, kept alive so buffers remain
    /// accounted while reachable.
    pub(crate) result_permit: Option<ResultPermit>,
    /// The right dataset's ID when the evaluation ran a
    /// `Match Datasets` join; `None` for rules without a match.
    pub(crate) matched_dataset_id: Option<Arc<str>>,
    pub(crate) rule_metadata: RuleMetadata,
}

impl RuleReport {
    /// The decoded `Core.Id`, retained if a later stage fails.
    pub fn rule_id(&self) -> Option<&str> {
        self.rule_id.as_deref()
    }

    /// The rule metadata decoded alongside the definition.
    pub fn rule_metadata(&self) -> &RuleMetadata {
        &self.rule_metadata
    }

    /// The dataset ID supplied by the caller.
    pub fn dataset_id(&self) -> &str {
        &self.dataset_id
    }

    /// Whether evaluation succeeded, and otherwise why not.
    pub fn status(&self) -> ExecutionStatus {
        self.status
    }

    /// The Check outcome; present only when `status` is `Succeeded`.
    pub fn outcome(&self) -> Option<CheckOutcome> {
        self.outcome
    }

    /// The right dataset's ID when the evaluation ran a
    /// `Match Datasets` join; `None` otherwise.
    pub fn matched_dataset_id(&self) -> Option<&str> {
        self.matched_dataset_id.as_deref()
    }

    /// Why the run did not succeed, or why a `Succeeded`/`Skip`
    /// outcome carried no findings.
    pub fn diagnostic(&self) -> Option<&RuleDiagnostic> {
        self.diagnostic.as_ref()
    }

    /// `Record`-sensitivity findings in row order. Empty whenever
    /// `status` is not `Succeeded`, and always empty for a
    /// `Dataset`-sensitivity rule.
    pub fn record_findings(&self) -> &[RecordFinding] {
        match &self.findings {
            Findings::Record(findings) => findings,
            _ => &[],
        }
    }

    /// `Record`-sensitivity findings of a `Variable Metadata Check`,
    /// in schema order — each carrying its variable name and 1-based
    /// schema position instead of a row origin. Empty for every
    /// other rule kind and under `Sensitivity: Dataset`; see
    /// [`DatasetFinding::variable_findings`].
    pub fn variable_findings(&self) -> &[VariableFinding] {
        match &self.findings {
            Findings::Variable(findings) => findings,
            _ => &[],
        }
    }

    /// The `Dataset`-sensitivity finding, when the rule declared
    /// `Sensitivity: Dataset` and at least one row failed. `None`
    /// for `Record` rules and for every non-failing outcome.
    pub fn dataset_finding(&self) -> Option<&DatasetFinding> {
        match &self.findings {
            Findings::Dataset(finding) => finding.as_ref(),
            _ => None,
        }
    }

    /// `Group`-sensitivity findings in first-failing-row group
    /// order. Empty whenever `status` is not `Succeeded`, and always
    /// empty for `Record`/`Dataset` rules.
    pub fn group_findings(&self) -> &[GroupFinding] {
        match &self.findings {
            Findings::Group(findings) => findings,
            _ => &[],
        }
    }

    pub(crate) fn failure(
        dataset_id: &str,
        rule_id: Option<String>,
        status: ExecutionStatus,
        diagnostic: RuleDiagnostic,
    ) -> Self {
        Self {
            rule_id,
            dataset_id: dataset_id.to_string(),
            status,
            outcome: None,
            diagnostic: Some(diagnostic),
            findings: Findings::Record(Vec::new()),
            result_permit: None,
            matched_dataset_id: None,
            rule_metadata: RuleMetadata::default(),
        }
    }
}

/// The per-dataset reports from [`evaluate_rule_on_submission`].
///
/// `status` describes the batch itself — whether the definition and
/// inventory were accepted and per-dataset reports were produced.
/// There is no aggregated Check outcome; read each entry's own
/// [`RuleReport`].
pub struct SubmissionReport {
    rule_id: Option<String>,
    sensitivity: Option<Sensitivity>,
    message: Option<String>,
    status: ExecutionStatus,
    diagnostic: Option<RuleDiagnostic>,
    reports: Vec<RuleReport>,
    domain_tables: Vec<DomainResult>,
    /// The rule-wide result of a `Domain Presence Check against
    /// Define XML` — `Some` only for that rule type, reported
    /// beside the empty per-dataset report list.
    define_presence: Option<DefinePresenceReport>,
    /// The rule-wide result of a `Sensitivity: Study` check — `Some`
    /// only when a submission evaluation ran one.
    study: Option<StudyReport>,
    rule_metadata: RuleMetadata,
}

/// An evaluation target assembled from split files and its row provenance.
pub struct DomainResult {
    dataset_id: String,
    domain: String,
    dataset_class: Option<String>,
    source_input_indices: Vec<usize>,
    rows: Option<crate::core::domain_table::DomainRows>,
}

impl DomainResult {
    /// The domain selected for evaluation.
    pub fn domain(&self) -> &str {
        &self.domain
    }

    /// Its declared dataset class.
    pub fn dataset_class(&self) -> Option<&str> {
        self.dataset_class.as_deref()
    }

    /// Physical inputs used by this target, in submission order.
    pub fn source_input_indices(&self) -> &[usize] {
        &self.source_input_indices
    }

    /// The submitted input index and its physical row position.
    pub fn source_row(&self, origin: RowOrigin) -> Option<(usize, RowOrigin)> {
        self.rows.as_ref()?.source_row(origin)
    }
}

impl SubmissionReport {
    /// Assembles an accepted submission result from per-target reports.
    /// Batch-level validation failures and rule-wide results are constructed
    /// by their owning evaluation paths; this crate-internal constructor keeps
    /// the typed pipeline from depending on the report's private layout.
    pub(crate) fn from_target_reports(
        rule_id: Option<String>,
        sensitivity: Option<Sensitivity>,
        message: Option<String>,
        reports: Vec<RuleReport>,
    ) -> Self {
        Self {
            rule_id,
            sensitivity,
            message,
            status: ExecutionStatus::Succeeded,
            diagnostic: None,
            reports,
            domain_tables: Vec::new(),
            define_presence: None,
            study: None,
            rule_metadata: RuleMetadata::default(),
        }
    }

    /// Assembles an accepted rule-wide Define-presence result beside an
    /// empty per-target report list.
    pub(crate) fn from_define_presence_report(
        rule_id: Option<String>,
        sensitivity: Sensitivity,
        message: String,
        presence: DefinePresenceReport,
    ) -> Self {
        Self {
            define_presence: Some(presence),
            ..Self::from_target_reports(rule_id, Some(sensitivity), Some(message), Vec::new())
        }
    }

    /// Assembles an accepted rule-wide Study result beside an empty
    /// per-target report list.
    pub(crate) fn from_study_report(
        rule_id: Option<String>,
        sensitivity: Option<Sensitivity>,
        message: Option<String>,
        study: StudyReport,
    ) -> Self {
        Self {
            rule_id,
            sensitivity,
            message,
            status: ExecutionStatus::Succeeded,
            diagnostic: None,
            reports: Vec::new(),
            domain_tables: Vec::new(),
            define_presence: None,
            study: Some(study),
            rule_metadata: RuleMetadata::default(),
        }
    }

    /// The decoded `Core.Id`, retained even when the batch was rejected.
    pub fn rule_id(&self) -> Option<&str> {
        self.rule_id.as_deref()
    }

    /// The rule metadata decoded alongside the definition.
    pub fn rule_metadata(&self) -> &RuleMetadata {
        &self.rule_metadata
    }

    /// Stamps one rule's metadata onto the batch report and every
    /// per-dataset report — all of them evaluate the same rule.
    pub(crate) fn set_rule_metadata(&mut self, metadata: RuleMetadata) {
        self.rule_metadata = metadata.clone();
        for report in &mut self.reports {
            report.rule_metadata = metadata.clone();
        }
    }

    /// The decoded `Sensitivity` — `Dataset` also for a
    /// `Domain Presence Check` rule. `None` whenever the definition
    /// was rejected; retained for an invalid inventory since the
    /// definition decoded successfully.
    pub fn sensitivity(&self) -> Option<Sensitivity> {
        self.sensitivity
    }

    /// The decoded `Outcome.Message`, subject to the same
    /// availability as [`SubmissionReport::sensitivity`].
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    /// `Succeeded` means the definition and inventory were accepted.
    pub fn status(&self) -> ExecutionStatus {
        self.status
    }

    /// Why the batch itself was rejected — definition errors or
    /// unsupported capabilities, and inventory inconsistencies such
    /// as a duplicate dataset ID. `None` for an accepted batch.
    pub fn diagnostic(&self) -> Option<&RuleDiagnostic> {
        self.diagnostic.as_ref()
    }

    /// Reports for physical inputs or logical targets in inventory order.
    pub fn reports(&self) -> &[RuleReport] {
        &self.reports
    }

    /// Resolves a logical target or reference used by a report.
    pub fn domain_result(&self, id: &str) -> Option<&DomainResult> {
        self.domain_tables
            .iter()
            .find(|domain| domain.dataset_id == id)
    }

    /// The `Domain Presence Check against Define XML` result — one
    /// rule-wide check over the submission inventory and the Define
    /// `ItemGroupDef` list. `Some` only for that rule type: its
    /// evaluation produces no per-dataset reports, so `reports` is
    /// empty whenever this is set.
    pub fn define_presence(&self) -> Option<&DefinePresenceReport> {
        self.define_presence.as_ref()
    }

    /// The `Sensitivity: Study` rule-wide result — `Some` only for a
    /// Study rule evaluated over a submission inventory; `reports`
    /// is empty whenever this is set.
    pub fn study(&self) -> Option<&StudyReport> {
        self.study.as_ref()
    }

    /// The single `Sensitivity: Study` finding — `None` on `pass`,
    /// `skip`, and every non-`Succeeded` study status, and for every
    /// other rule.
    pub fn study_finding(&self) -> Option<&StudyFinding> {
        self.study.as_ref().and_then(StudyReport::finding)
    }
}

/// Evaluates a YAML rule against every submitted dataset, with no
/// designated target.
///
/// `entries` is the caller's inventory — dataset IDs plus optional
/// `name`/`domain`/`class`/`file_name` metadata. `load_table` fetches
/// the table for a dataset ID on demand: `Ok(Some(batches))` supplies
/// at least one batch — a typed zero-row batch is valid — `Ok(None)`
/// declares the table unavailable, `Err` returns the caller's error
/// unchanged, and each ID is requested at most once across the whole
/// batch.
///
/// The ordering is fixed: (1) the rule definition is checked; (2) the
/// inventory is validated for unique IDs; (3) every entry's scope
/// verdict is decided from metadata alone — excluded entries report
/// `Skip` and undecidable ones `Incomplete`, and neither fetches its
/// own table, though an in-scope entry can still fetch them when it
/// references them through `Operations` or `Match Datasets`; (4) each
/// in-scope entry is evaluated in inventory order against
/// the shared table cache, so `Operations` and `Match Datasets`
/// references resolve against the entire submission. A rejected
/// definition or inventory reports `Error`/`Unsupported` on the
/// [`SubmissionReport`] itself with no per-dataset reports; a valid
/// definition over an empty inventory is `Succeeded` with no reports.
///
/// # Errors
///
/// Returns the loader's error unchanged.
pub fn evaluate_rule_on_submission<E>(
    yaml: &str,
    entries: &[DatasetEntry<'_>],
    budget: &Budget,
    load_table: impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, E>,
) -> Result<SubmissionReport, E> {
    evaluate_rule_on_submission_with_references(
        yaml,
        entries,
        &ReferenceData::default(),
        budget,
        load_table,
    )
}

/// Evaluates a YAML rule against a whole submission with caller-
/// supplied [`ReferenceData`] — the parsed Define-XML document a
/// `Variable Metadata Check against Define XML` rule joins against.
///
/// The report shape, ordering, inventory and scope handling, and the
/// shared table-cache loader contract are exactly
/// [`evaluate_rule_on_submission`]'s; `references` is resolved inside
/// each in-scope entry's evaluation — it is never consulted for a
/// scope-excluded entry.
///
/// # Errors
///
/// Returns the loader's error unchanged.
pub fn evaluate_rule_on_submission_with_references<E>(
    yaml: &str,
    entries: &[DatasetEntry<'_>],
    references: &ReferenceData,
    budget: &Budget,
    load_table: impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, E>,
) -> Result<SubmissionReport, E> {
    evaluate_rule_for_entries(
        yaml,
        entries,
        references,
        budget,
        yaml::RuleFormat::Cdisc,
        load_table,
    )
}

/// Evaluates a simplified custom YAML rule against a whole submission.
///
/// The custom grammar shares the typed decoder and evaluation pipeline
/// with CDISC-format rules but makes only `Check` and
/// `Outcome.Message` mandatory: an omitted Rule Type is Record Data,
/// an omitted Scope applies to every dataset, and an omitted
/// Sensitivity is Record only for Record Data rules. `references` is
/// resolved exactly as in [`evaluate_rule_on_submission_with_references`].
///
/// # Errors
///
/// Returns the loader's error unchanged.
pub fn evaluate_custom_rule_on_submission<E>(
    yaml: &str,
    entries: &[DatasetEntry<'_>],
    references: &ReferenceData,
    budget: &Budget,
    load_table: impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, E>,
) -> Result<SubmissionReport, E> {
    evaluate_rule_for_entries(
        yaml,
        entries,
        references,
        budget,
        yaml::RuleFormat::Custom,
        load_table,
    )
}
