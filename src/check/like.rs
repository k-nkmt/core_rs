//! The bounded LIKE matcher behind `contains`/`does_not_contain` and
//! `is_not_substring_of`: `%` any run, `_` one Unicode scalar, `\` escape.
//!
//! Work is bounded per row by [`LIKE_STEP_LIMIT`]; overruns and capacity
//! refusals surface as evaluation errors. No regex machinery is involved.

use crate::core::budget::{Budget, WorkingPermit};
use crate::core::error::EvaluationError;

/// The maximum LIKE scan steps per row, shared by every candidate the
/// row tries.
pub(crate) const LIKE_STEP_LIMIT: usize = 1_000_000;

/// One token of a [`LikePattern`].
#[derive(Debug)]
enum LikeToken {
    /// `%` — any run of characters, including none.
    Many,
    /// `_` — exactly one Unicode scalar value.
    One,
    /// A literal character, including an escaped wildcard.
    Literal(char),
}

/// The `Backend` rejection raised when a match exhausts the step
/// budget or a dynamic operand is too long to compile.
fn like_limit_error() -> EvaluationError {
    EvaluationError::Backend {
        reason: format!("a LIKE substring match exceeded the {LIKE_STEP_LIMIT} step limit"),
    }
}

/// A compiled needle: the operand text wrapped in `%` on both sides.
#[derive(Debug)]
pub(crate) struct LikePattern(Vec<LikeToken>);

impl LikePattern {
    /// Compiles `operand` into the `%operand%` token list. The
    /// appended `%` is also the escape target of a trailing `\`, so a
    /// needle ending in a backslash matches a literal `%` at the end.
    /// Consecutive `%` tokens collapse to one.
    pub(crate) fn parse(operand: &str) -> Self {
        let mut chars = operand.chars().chain(std::iter::once('%'));
        let mut tokens = Vec::with_capacity(operand.len().saturating_add(2));
        tokens.push(LikeToken::Many);
        while let Some(ch) = chars.next() {
            let token = match ch {
                '%' => LikeToken::Many,
                '_' => LikeToken::One,
                '\\' => LikeToken::Literal(chars.next().expect("pattern has an appended percent")),
                ch => LikeToken::Literal(ch),
            };
            if !matches!(token, LikeToken::Many) || !matches!(tokens.last(), Some(LikeToken::Many))
            {
                tokens.push(token);
            }
        }
        Self(tokens)
    }

    /// Compiles a row-time needle, reserving the token-vector bytes
    /// against `budget`. An operand longer than the step limit —
    /// or one whose token capacity overflows — is refused before
    /// allocating; the permit stays alive through the caller's
    /// matching.
    pub(crate) fn parse_dynamic(
        operand: &str,
        budget: &Budget,
    ) -> Result<(Self, WorkingPermit), EvaluationError> {
        if operand.len() > LIKE_STEP_LIMIT {
            return Err(like_limit_error());
        }
        let bytes = operand
            .len()
            .checked_add(2)
            .and_then(|capacity| capacity.checked_mul(std::mem::size_of::<LikeToken>()))
            .filter(|bytes| *bytes <= isize::MAX as usize)
            .ok_or_else(like_limit_error)?;
        let permit = budget.reserve_working(bytes)?;
        Ok((Self::parse(operand), permit))
    }

    /// Whether `text` matches the pattern under the latest-star greedy
    /// scan, decrementing `remaining` once per loop iteration so a row
    /// shares one step budget across all its candidates.
    pub(crate) fn matches(
        &self,
        text: &str,
        remaining: &mut usize,
    ) -> Result<bool, EvaluationError> {
        let mut input = text.chars();
        let mut retry = None;
        let mut index = 0;
        loop {
            *remaining = remaining.checked_sub(1).ok_or_else(like_limit_error)?;
            match self.0.get(index) {
                Some(LikeToken::Many) => {
                    index += 1;
                    if index == self.0.len() {
                        return Ok(true);
                    }
                    retry = Some((index, input.clone()));
                }
                Some(token)
                    if input.clone().next().is_some_and(|c| {
                        matches!(token, LikeToken::One)
                            || matches!(token, LikeToken::Literal(literal) if *literal == c)
                    }) =>
                {
                    input.next();
                    index += 1;
                }
                None if input.as_str().is_empty() => return Ok(true),
                _ => {
                    let Some((next_index, rest)) = &mut retry else {
                        return Ok(false);
                    };
                    if rest.next().is_none() {
                        return Ok(false);
                    }
                    index = *next_index;
                    input = rest.clone();
                }
            }
        }
    }
}
