//! Shared typed-evaluation failure-to-report diagnostic mapping.

use crate::core::error::EvaluationError;
use crate::rule::eval::binding::CheckBindError;
use crate::rule::status_of;
use crate::{ExecutionStatus, RuleDiagnostic};

/// The interim diagnostic mapping for operation/binding failures —
/// the pipeline's dedicated diagnostic stage replaces this when the
/// remaining grains land. `InvalidDefinition` is defensive here: the
/// shared validator is the semantic authority.
pub(crate) fn failure_diagnostic(error: &EvaluationError) -> (ExecutionStatus, RuleDiagnostic) {
    let code = match error {
        EvaluationError::InvalidDefinition { .. } => "invalid_definition",
        EvaluationError::MissingAttribute { .. } => "missing_attribute",
        EvaluationError::MissingReference { .. } => "missing_reference",
        EvaluationError::UnresolvedReference { .. } => "unresolved_reference",
        _ => "evaluation_error",
    };
    (
        status_of(error),
        RuleDiagnostic {
            code,
            message: error.to_string(),
            path: None,
            line: None,
            column: None,
        },
    )
}

/// Maps a typed check-binding failure without losing the dedicated
/// invalid-version diagnostic shape.
pub(crate) fn check_bind_failure(error: CheckBindError) -> (ExecutionStatus, RuleDiagnostic) {
    match error {
        CheckBindError::Evaluation(error) => failure_diagnostic(&error),
        CheckBindError::InvalidVersion(text) => (
            ExecutionStatus::Error,
            RuleDiagnostic {
                code: "invalid_version",
                message: format!("dictionary version operand {text:?} is not a finite number"),
                path: Some("Check".to_string()),
                line: None,
                column: None,
            },
        ),
    }
}
