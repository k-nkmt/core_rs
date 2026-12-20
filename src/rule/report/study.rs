//! `Sensitivity: Study` findings — at most one finding per
//! submission, reported beside an empty per-dataset report list.
//!
//! Two adopted shapes: the published `Domain Presence Check`
//! `Sensitivity: Study` form — an `all` Check of a single
//! `not_exists` domain leaf decided once over the validated
//! inventory — and the `STF Metadata Check` reference form, decided
//! once over the parsed STF document's
//! declared `file-tag` names. Neither repeats per submitted table,
//! so an empty submission still reports.

use crate::check::domain_presence::{self, DomainCondition, ProjectionError};
use crate::core::budget::{Budget, ResultPermit};
use crate::core::dataset::Inventory;
use crate::core::scope::{ScopeSpec, Verdict};
use crate::operations::StringList;
use crate::reference::define_xml::ReferenceData;
use crate::rule::{
    CheckOutcome, DatasetScalarValue, ExecutionStatus, OWNED_OVERHEAD, OutputValue, RuleDiagnostic,
    Sensitivity, SubmissionReport, status_of, use_case_skip_diagnostic,
};
use std::collections::HashMap;
use std::mem::size_of;
use std::sync::Arc;

/// Why a `Sensitivity: Study` check produced its finding.
#[derive(Debug)]
pub enum StudyReason {
    /// The submission does not include a required domain.
    MissingDomain(String),
    /// The submission's STF document does not declare one or more
    /// required `file-tag` names.
    MissingStfFileTags(Vec<String>),
    /// The submission carries no parsed Define-XML document.
    MissingDefineXml,
    /// Trial Design datasets the submitted inventory lacks, in
    /// Library declaration order — the shared list the finding's
    /// output may also reference.
    MissingTrialDesignDatasets(Arc<StringList>),
    /// Define-XML extensible codelist terms that duplicate a loaded
    /// CT package term — the shared list the finding's output may
    /// also reference.
    DuplicateExtendedTerms(Arc<StringList>),
    /// The composed check held outside every producer-specific
    /// decomposition — the finding's output values carry the
    /// evidence. Type-correct Study compositions that are not one of
    /// the pinned reference shapes report this generic reason.
    CheckFailed,
}

/// The single finding of a `Sensitivity: Study` evaluation: the
/// decoded `Outcome.Message`, the typed reason the check fired, and
/// the projected `Output Variables` values in declaration order.
pub struct StudyFinding {
    message: Box<str>,
    reason: StudyReason,
    values: Vec<DatasetScalarValue>,
}

impl StudyFinding {
    /// `Outcome.Message`, verbatim.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Why the study check fired.
    pub fn reason(&self) -> &StudyReason {
        &self.reason
    }

    /// The projected output values, in `Output Variables` order.
    pub fn values(&self) -> &[DatasetScalarValue] {
        &self.values
    }
}

/// The rule-wide result of a `Sensitivity: Study` evaluation — the
/// same status/outcome/diagnostic shape a per-dataset report
/// carries, with at most one [`StudyFinding`].
pub struct StudyReport {
    status: ExecutionStatus,
    outcome: Option<CheckOutcome>,
    diagnostic: Option<RuleDiagnostic>,
    finding: Option<StudyFinding>,
    /// Keeps the finding's owned bytes reserved while the report
    /// lives; `None` when no finding was produced.
    _result_permit: Option<ResultPermit>,
}

impl StudyReport {
    /// A rule-wide result that produced no finding — used by typed
    /// evaluation for implementation gaps before a verdict exists.
    pub(crate) fn without_finding(
        status: ExecutionStatus,
        outcome: Option<CheckOutcome>,
        diagnostic: Option<RuleDiagnostic>,
    ) -> Self {
        Self {
            status,
            outcome,
            diagnostic,
            finding: None,
            _result_permit: None,
        }
    }

    /// Whether the study check completed.
    pub fn status(&self) -> ExecutionStatus {
        self.status
    }

    /// The aggregated outcome; `None` for statuses other than
    /// `Succeeded`.
    pub fn outcome(&self) -> Option<CheckOutcome> {
        self.outcome
    }

    /// Why the check could not complete, or why it was skipped.
    pub fn diagnostic(&self) -> Option<&RuleDiagnostic> {
        self.diagnostic.as_ref()
    }

    /// The single finding; `None` on `pass`, `skip`, and every
    /// non-`Succeeded` status.
    pub fn finding(&self) -> Option<&StudyFinding> {
        self.finding.as_ref()
    }
}

pub(crate) fn report(
    status: ExecutionStatus,
    outcome: Option<CheckOutcome>,
    diagnostic: Option<RuleDiagnostic>,
) -> StudyReport {
    StudyReport {
        status,
        outcome,
        diagnostic,
        finding: None,
        _result_permit: None,
    }
}

pub(crate) fn incomplete(code: &'static str, message: String, path: Option<String>) -> StudyReport {
    report(
        ExecutionStatus::Incomplete,
        None,
        Some(RuleDiagnostic {
            code,
            message,
            path,
            line: None,
            column: None,
        }),
    )
}

/// The submission-level report a Study evaluation produces: an
/// empty per-entry report list with the verdict on `study`.
fn study_summary(
    rule_id: &Option<String>,
    sensitivity: Sensitivity,
    message: &str,
    study: Option<StudyReport>,
) -> SubmissionReport {
    SubmissionReport {
        rule_metadata: crate::RuleMetadata::default(),
        rule_id: rule_id.clone(),
        sensitivity: Some(sensitivity),
        message: Some(message.to_string()),
        status: ExecutionStatus::Succeeded,
        diagnostic: None,
        reports: Vec::new(),
        domain_tables: Vec::new(),
        define_presence: None,
        study,
    }
}

/// A study finding's reason before the budgeted copy runs. The
/// shared-list variants clone the same `Arc` the output projection
/// carries, so their payloads are charged by the list's own
/// reservation and only the finding slots are counted here.
pub(crate) enum StudyReasonSpec {
    /// The absent required `file-tag` names — counted, then moved
    /// into the reason without copying.
    MissingStfFileTags(Vec<String>),
    /// The submission carries no parsed Define-XML document.
    MissingDefineXml,
    /// The Trial Design datasets the submission lacks — the shared
    /// list the `$id` output may also reference.
    MissingTrialDesignDatasets(Arc<StringList>),
    /// The Define-XML extensible codelist terms duplicating a CT
    /// package term — the shared list the `$id` output may also
    /// reference.
    DuplicateExtendedTerms(Arc<StringList>),
    /// The composed check held outside every producer-specific
    /// decomposition.
    CheckFailed,
}

/// A study finding's projected output payload, borrowed until the
/// budgeted copy runs.
pub(crate) enum StudyOutputSpec<'a> {
    /// Borrowed text — its bytes are charged before copying.
    Text(&'a str),
    /// A typed scalar cloned into the finding — a text payload's
    /// bytes are charged before copying; numeric, Boolean, and null
    /// cells are inline in the value slot.
    Scalar(&'a OutputValue),
    /// An already-charged shared list — the output and the typed
    /// reason clone the same `Arc`, so only the slot is charged.
    List(Arc<StringList>),
}

/// One declared output of a study finding, borrowed until the
/// budgeted copy runs.
pub(crate) struct StudyValueSpec<'a> {
    /// The declared `Output Variables` name.
    pub(crate) name: &'a str,
    /// The projected payload.
    pub(crate) value: StudyOutputSpec<'a>,
    /// The source dataset provenance of a cross-dataset scalar.
    pub(crate) source_dataset_id: Option<&'a str>,
}

/// The single `Fail` report for a fired study check. Every owned
/// byte — the message, each reason payload string, the finding and
/// permit slots, and each named value's name slot, provenance, and
/// payload — is reserved before any allocation, so the retained
/// finding stays charged while the report lives. On a budget
/// rejection the error status and diagnostic come back for the
/// caller to place on a no-finding report.
pub(crate) fn study_fail_report(
    message: &str,
    reason: StudyReasonSpec,
    values: &[StudyValueSpec<'_>],
    budget: &Budget,
) -> Result<StudyReport, (ExecutionStatus, RuleDiagnostic)> {
    let mut bytes = message.len() + size_of::<StudyFinding>() + size_of::<ResultPermit>();
    if let StudyReasonSpec::MissingStfFileTags(tags) = &reason {
        bytes += tags.len() * size_of::<String>();
        for text in tags {
            bytes += text.len() + OWNED_OVERHEAD;
        }
    }
    for spec in values {
        bytes += size_of::<DatasetScalarValue>() + spec.name.len() + OWNED_OVERHEAD;
        match &spec.value {
            StudyOutputSpec::Text(text) => bytes += text.len() + OWNED_OVERHEAD,
            StudyOutputSpec::Scalar(OutputValue::Text(text)) => {
                bytes += text.len() + OWNED_OVERHEAD
            }
            _ => {}
        }
        if let Some(source) = spec.source_dataset_id {
            bytes += source.len() + OWNED_OVERHEAD;
        }
    }
    let permit = budget
        .reserve_result_owned(bytes)
        .map_err(|error| (status_of(&error), RuleDiagnostic::from(&error)))?;
    let reason = match reason {
        StudyReasonSpec::MissingStfFileTags(tags) => StudyReason::MissingStfFileTags(tags),
        StudyReasonSpec::MissingDefineXml => StudyReason::MissingDefineXml,
        StudyReasonSpec::MissingTrialDesignDatasets(list) => {
            StudyReason::MissingTrialDesignDatasets(list)
        }
        StudyReasonSpec::DuplicateExtendedTerms(list) => StudyReason::DuplicateExtendedTerms(list),
        StudyReasonSpec::CheckFailed => StudyReason::CheckFailed,
    };
    Ok(StudyReport {
        status: ExecutionStatus::Succeeded,
        outcome: Some(CheckOutcome::Fail),
        diagnostic: None,
        finding: Some(StudyFinding {
            message: message.into(),
            reason,
            values: values
                .iter()
                .map(|spec| DatasetScalarValue {
                    name: Arc::from(spec.name),
                    value: match &spec.value {
                        StudyOutputSpec::Text(text) => OutputValue::Text(text.to_string()),
                        StudyOutputSpec::Scalar(value) => crate::rule::clone_scalar_output(value),
                        StudyOutputSpec::List(list) => OutputValue::StringList(Arc::clone(list)),
                    },
                    source_dataset_id: spec.source_dataset_id.map(Arc::from),
                })
                .collect(),
        }),
        _result_permit: Some(permit),
    })
}

/// Evaluates a `Sensitivity: Study` `Domain Presence Check` once
/// over the submission inventory. The submission carries no per-entry
/// reports: the rule verdict lands on [`SubmissionReport::study`].
#[allow(clippy::too_many_arguments)]
pub(crate) fn evaluate_study_presence(
    rule_id: Option<String>,
    sensitivity: Sensitivity,
    message: String,
    condition: &DomainCondition,
    output_names: &[String],
    scope: &ScopeSpec,
    inventory: &Inventory<'_>,
    references: &ReferenceData,
    budget: &Budget,
) -> SubmissionReport {
    let summary = |study| study_summary(&rule_id, sensitivity, &message, study);
    // The decoder guarantees the single `not_exists` shape; the
    // checked domain doubles as the use-case verdict's domain — the
    // decision is rule-wide, never per submitted table, or a missing
    // domain would suppress its own absence check on an empty
    // submission.
    let checked_domain = condition
        .missing_study_domain()
        .expect("a Study Domain Presence condition is the single `not_exists` shape");
    match references.scope_context().use_case_verdict(
        scope.use_cases.as_deref().unwrap_or(&[]),
        Some(checked_domain),
    ) {
        Verdict::Excluded => {
            return summary(Some(report(
                ExecutionStatus::Succeeded,
                Some(CheckOutcome::Skip),
                Some(use_case_skip_diagnostic(Some(checked_domain))),
            )));
        }
        Verdict::Unknown => {
            return summary(Some(incomplete(
                "missing_scope_attribute",
                "the rule's use case scope requires a declared TIG substandard the \
                 evaluation does not supply"
                    .to_string(),
                Some("Scope.Use Case".to_string()),
            )));
        }
        Verdict::Applies => {}
    }

    match condition.holds(inventory, &HashMap::new()) {
        Some(false) => {
            return summary(Some(report(
                ExecutionStatus::Succeeded,
                Some(CheckOutcome::Pass),
                None,
            )));
        }
        None => {
            return summary(Some(incomplete(
                "unknown_domain",
                "a submitted dataset entry does not declare its domain, so the Domain \
                 Presence condition cannot be decided"
                    .to_string(),
                Some("Check".to_string()),
            )));
        }
        Some(true) => {}
    }

    // A `not_exists` leaf never binds an operation id: every output
    // name is a domain projected through the inventory exactly like
    // the Dataset shape — file name plus source dataset for a known
    // present domain, `Null` for the absent domain itself.
    enum PendingValue<'a> {
        File(&'a str),
        Missing,
    }
    let pending_bytes = output_names
        .len()
        .checked_mul(size_of::<(PendingValue<'_>, Option<&str>, &str)>())
        .unwrap_or(usize::MAX);
    let _working = match budget.reserve_working(pending_bytes) {
        Ok(permit) => permit,
        Err(error) => {
            return summary(Some(report(status_of(&error), None, Some((&error).into()))));
        }
    };
    let mut pending: Vec<(PendingValue<'_>, Option<&str>, &str)> =
        Vec::with_capacity(output_names.len());
    for (index, name) in output_names.iter().enumerate() {
        let output = match domain_presence::project_output(name, index, inventory) {
            Ok(output) => output,
            Err(error) => {
                let (index, code) = match &error {
                    ProjectionError::UnknownDomain { index, .. } => (*index, "unknown_domain"),
                    ProjectionError::Ambiguous { index, .. } => (*index, "unresolved_reference"),
                    ProjectionError::MissingFileName { index, .. } => (*index, "missing_attribute"),
                };
                return summary(Some(incomplete(
                    code,
                    error.to_string(),
                    Some(format!("Outcome.Output Variables[{index}]")),
                )));
            }
        };
        let (value, source) = match output.file {
            Some(file) => (PendingValue::File(file.file_name), Some(file.dataset_id)),
            None => (PendingValue::Missing, None),
        };
        pending.push((value, source, output.name));
    }

    let mut bytes = message.len()
        + checked_domain.len()
        + 2 * OWNED_OVERHEAD
        + size_of::<StudyFinding>()
        + size_of::<ResultPermit>();
    for (value, source, name) in &pending {
        let mut value_bytes = size_of::<DatasetScalarValue>() + name.len() + OWNED_OVERHEAD;
        if let PendingValue::File(text) = value {
            value_bytes += text.len() + OWNED_OVERHEAD;
        }
        if let Some(source) = source {
            value_bytes += source.len() + OWNED_OVERHEAD;
        }
        let Some(total) = bytes.checked_add(value_bytes) else {
            return summary(Some(incomplete(
                "evaluation_error",
                "the finding exceeded the result budget".to_string(),
                None,
            )));
        };
        bytes = total;
    }
    let permit = match budget.reserve_result_owned(bytes) {
        Ok(permit) => permit,
        Err(error) => {
            return summary(Some(report(status_of(&error), None, Some((&error).into()))));
        }
    };

    let mut scalar_values = Vec::with_capacity(pending.len());
    for (value, source, name) in pending {
        let value = match value {
            PendingValue::File(text) => OutputValue::Text(text.to_string()),
            PendingValue::Missing => OutputValue::Null,
        };
        scalar_values.push(DatasetScalarValue {
            name: Arc::from(name),
            value,
            source_dataset_id: source.map(Arc::from),
        });
    }
    summary(Some(StudyReport {
        status: ExecutionStatus::Succeeded,
        outcome: Some(CheckOutcome::Fail),
        diagnostic: None,
        finding: Some(StudyFinding {
            message: message.as_str().into(),
            reason: StudyReason::MissingDomain(checked_domain.to_string()),
            values: scalar_values,
        }),
        _result_permit: Some(permit),
    }))
}
