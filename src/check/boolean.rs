//! Boolean composition plan nodes and direct outcome composition.
//!
//! A [`BooleanPlan`] composes child outcomes over `pass`/`fail`/`skip`:
//! `all` fails only where every child fails, `any` fails where any
//! child fails even when another child skips, and `not` inverts
//! `pass`/`fail`. `all` and `not` propagate `skip`; `any` propagates
//! it only when no child fails. Undefined (null or unknown) child
//! outcomes are rejected while decoding the originating outcome column,
//! before composition; an invalid child is never hidden by a dominating
//! valid sibling.

use crate::check::engine::SpanOutcomes;
use crate::check::plan::Plan;
use crate::core::error::EvaluationError;
use crate::core::outcome::RowOutcome;

/// Boolean node kinds for plan construction and evaluation.
#[derive(Debug, Clone, Copy)]
pub(crate) enum BooleanKind {
    All,
    Any,
    Not,
}

/// A boolean plan node: `kind` applied to its children's outcomes.
///
/// `not` stores exactly one child; `all`/`any` store one or more.
#[derive(Debug)]
pub(crate) struct BooleanPlan {
    kind: BooleanKind,
    children: Vec<Plan>,
}

impl BooleanPlan {
    pub(crate) fn all(children: Vec<Plan>) -> Self {
        Self {
            kind: BooleanKind::All,
            children,
        }
    }

    pub(crate) fn any(children: Vec<Plan>) -> Self {
        Self {
            kind: BooleanKind::Any,
            children,
        }
    }

    pub(crate) fn not(child: Plan) -> Self {
        Self {
            kind: BooleanKind::Not,
            children: vec![child],
        }
    }

    pub(crate) fn children(&self) -> &[Plan] {
        &self.children
    }

    /// The Boolean operation this node applies to its children.
    pub(crate) fn kind(&self) -> BooleanKind {
        self.kind
    }

    /// Returns the children for ownership transfer (iterative drop).
    pub(crate) fn into_children(self) -> Vec<Plan> {
        self.children
    }

    /// Validates group cardinality before evaluation.
    pub(crate) fn validate(&self) -> Result<(), EvaluationError> {
        match self.kind {
            BooleanKind::All | BooleanKind::Any if self.children.is_empty() => {
                Err(EvaluationError::InvalidDefinition {
                    reason: "all/any requires at least one child plan".to_string(),
                })
            }
            BooleanKind::Not if self.children.len() != 1 => {
                Err(EvaluationError::InvalidDefinition {
                    reason: "not requires exactly one child plan".to_string(),
                })
            }
            _ => Ok(()),
        }
    }
}

/// Composes one Boolean node over child outcome slots compiled for the span.
///
/// All-constant children compose in O(1) to another constant. Otherwise
/// the result is one row buffer of length `rows`; every row-valued child
/// must have exactly that length. The truth tables match the public
/// contract: `all` propagates any `skip`, `any` gives a `fail` precedence
/// over `skip`, and `not` preserves `skip`.
pub(crate) fn compose(
    kind: BooleanKind,
    children: &[usize],
    slots: &[SpanOutcomes],
    rows: usize,
) -> Result<SpanOutcomes, EvaluationError> {
    for &slot in children {
        if slot >= slots.len() {
            return Err(EvaluationError::InvalidDefinition {
                reason: "boolean instruction references an unevaluated child".to_string(),
            });
        }
    }
    let child = |position: usize| &slots[children[position]];
    match kind {
        BooleanKind::Not if children.len() != 1 => {
            return Err(EvaluationError::InvalidDefinition {
                reason: "not requires exactly one child outcome".to_string(),
            });
        }
        BooleanKind::All | BooleanKind::Any if children.is_empty() => {
            return Err(EvaluationError::InvalidDefinition {
                reason: "all/any requires at least one child outcome".to_string(),
            });
        }
        _ => {}
    }
    for position in 0..children.len() {
        if let SpanOutcomes::Rows(values) = child(position) {
            if values.len() != rows {
                return Err(EvaluationError::InvalidOutcome {
                    reason: format!(
                        "boolean child outcome has {} rows, expected {rows}",
                        values.len()
                    ),
                });
            }
        }
    }

    if (0..children.len()).all(|position| matches!(child(position), SpanOutcomes::Constant(_))) {
        let values = (0..children.len()).map(|position| match child(position) {
            SpanOutcomes::Constant(outcome) => *outcome,
            SpanOutcomes::Rows(_) => unreachable!("checked all-constant above"),
        });
        return Ok(SpanOutcomes::Constant(compose_row(kind, values)));
    }

    let mut outcomes = Vec::with_capacity(rows);
    for row in 0..rows {
        let values = (0..children.len()).map(|position| match child(position) {
            SpanOutcomes::Constant(outcome) => *outcome,
            SpanOutcomes::Rows(values) => values[row],
        });
        outcomes.push(compose_row(kind, values));
    }
    Ok(SpanOutcomes::Rows(outcomes))
}

fn compose_row(kind: BooleanKind, values: impl Iterator<Item = RowOutcome>) -> RowOutcome {
    match kind {
        BooleanKind::Not => {
            let mut values = values;
            match values.next().expect("not cardinality was validated") {
                RowOutcome::Skip => RowOutcome::Skip,
                RowOutcome::Fail => RowOutcome::Pass,
                RowOutcome::Pass => RowOutcome::Fail,
            }
        }
        BooleanKind::All => {
            let mut any_skip = false;
            let mut all_fail = true;
            for value in values {
                any_skip |= value == RowOutcome::Skip;
                all_fail &= value == RowOutcome::Fail;
            }
            if any_skip {
                RowOutcome::Skip
            } else if all_fail {
                RowOutcome::Fail
            } else {
                RowOutcome::Pass
            }
        }
        BooleanKind::Any => {
            let mut any_fail = false;
            let mut any_skip = false;
            for value in values {
                any_fail |= value == RowOutcome::Fail;
                any_skip |= value == RowOutcome::Skip;
            }
            if any_fail {
                RowOutcome::Fail
            } else if any_skip {
                RowOutcome::Skip
            } else {
                RowOutcome::Pass
            }
        }
    }
}
