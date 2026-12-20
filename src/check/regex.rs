//! Regex leaves: Python-compatible regular-expression matching over
//! UTF-8 columns.
//!
//! Whole-cell leaves search the cell at Python `re.search` position;
//! prefix/suffix leaves keep their start-anchored slice semantics.
//! Patterns are written in Python 3.12 `re` syntax and translated to
//! `fancy-regex` syntax at
//! compile time; the compiled pattern is built once and shared across
//! leaves and rows via [`Arc`].
//!
//! A leaf can restrict the tested text to the first or last *n*
//! Unicode scalar values of each cell ([`Target`]); cells shorter than
//! the requested width pass without attempting a match.

use crate::core::decimal::{format_decimal128, supported_decimal128};
use crate::core::error::EvaluationError;
use crate::core::outcome::RowOutcome;
use arrow_array::{
    Array, Decimal128Array, Float32Array, Float64Array, GenericStringArray, Int64Array,
    OffsetSizeTrait,
};
use arrow_schema::DataType;
use std::fmt::Write;
use std::sync::Arc;

/// Maximum backtracking steps before a match attempt fails.
const BACKTRACK_LIMIT: usize = 1_000_000;
/// Maximum program size delegated to the bounded backend.
const DELEGATE_SIZE_LIMIT: usize = 10 << 20;
/// Maximum DFA cache size for delegated sub-expressions.
const DELEGATE_DFA_SIZE_LIMIT: usize = 2 << 20;

/// Errors produced while translating or compiling a Python pattern.
#[derive(Debug)]
pub(crate) enum PatternError {
    /// The pattern is malformed: bad escapes, unbalanced groups,
    /// misplaced flags or repeats, or a backend compile failure.
    Invalid(String),
    /// The pattern is well formed but uses a feature this engine
    /// does not support (octal escapes, conditionals, verbose mode,
    /// repeated lookarounds, ...).
    Unsupported(String),
}

/// A compiled regular expression. Cloning is cheap through [`Arc`]
/// held by the leaves.
#[derive(Debug)]
pub(crate) struct Pattern {
    regex: fancy_regex::Regex,
}

impl Pattern {
    /// Translates `source` from Python `re` syntax and compiles it,
    /// anchoring the match at the start of the text. When
    /// `case_insensitive` is set the whole pattern matches
    /// case-insensitively (the caller's operator choice).
    pub(crate) fn compile(source: &str, case_insensitive: bool) -> Result<Self, PatternError> {
        Self::compile_with(source, case_insensitive, true)
    }

    /// Translates and compiles `source` for an unanchored search: the
    /// leftmost match anywhere in the text wins. Used by the
    /// string-part comparison operators.
    pub(crate) fn compile_search(source: &str) -> Result<Self, PatternError> {
        Self::compile_with(source, false, false)
    }

    /// Compiles a public regex leaf in the anchoring mode belonging
    /// to its target: whole cells search, while prefix/suffix slices
    /// keep the historical start anchor.
    pub(crate) fn compile_leaf(
        source: &str,
        case_insensitive: bool,
        target: Target,
    ) -> Result<Self, PatternError> {
        match target {
            Target::Whole => Self::compile_with(source, case_insensitive, false),
            Target::Prefix(_) | Target::Suffix(_) => Self::compile(source, case_insensitive),
        }
    }

    pub(crate) fn compile_with(
        source: &str,
        case_insensitive: bool,
        anchored: bool,
    ) -> Result<Self, PatternError> {
        let inner = translate(source)?;
        let mut wrapped = String::with_capacity(inner.len() + 8);
        if case_insensitive {
            wrapped.push_str("(?i)");
        }
        wrapped.push_str(if anchored { "\\A(?:" } else { "(?:" });
        wrapped.push_str(&inner);
        wrapped.push(')');
        let regex = fancy_regex::RegexBuilder::new(&wrapped)
            .backtrack_limit(BACKTRACK_LIMIT)
            .delegate_size_limit(DELEGATE_SIZE_LIMIT)
            .delegate_dfa_size_limit(DELEGATE_DFA_SIZE_LIMIT)
            .build()
            .map_err(|error| {
                PatternError::Invalid(format!(
                    "the regular expression cannot be compiled: {error}"
                ))
            })?;
        Ok(Self { regex })
    }

    /// Whether the compiled pattern matches in its configured mode.
    pub(crate) fn is_match(&self, text: &str) -> Result<bool, fancy_regex::Error> {
        self.regex.is_match(text)
    }

    /// Whether the pattern declares at least one capture group.
    pub(crate) fn has_capture(&self) -> bool {
        self.regex.captures_len() > 1
    }

    /// Searches `text` for the leftmost match and returns its first
    /// capture group — the whole match when the pattern declares no
    /// groups. `None` means no match, or a first group that did not
    /// participate.
    pub(crate) fn first_capture<'t>(
        &self,
        text: &'t str,
    ) -> Result<Option<&'t str>, fancy_regex::Error> {
        let group = usize::from(self.has_capture());
        Ok(self
            .regex
            .captures(text)?
            .and_then(|captures| captures.get(group))
            .map(|m| m.as_str()))
    }
}

/// Which part of each cell the pattern is tested against.
///
/// Widths count Unicode scalar values, not bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    /// The whole cell.
    Whole,
    /// The first `n` characters; `n == 0` selects the empty string.
    Prefix(usize),
    /// The last `n` characters; `n == 0` selects the empty string.
    Suffix(usize),
}

/// A regex leaf: `pattern` applied to `target` of the named column.
///
/// `fails_on_match` flips the outcome for `not_*` operators: a row
/// fails exactly when `matched == fails_on_match`.
#[derive(Debug)]
pub(crate) struct RegexMatch {
    name: String,
    pattern: Arc<Pattern>,
    target: Target,
    fails_on_match: bool,
}

impl RegexMatch {
    pub(crate) fn new(
        name: String,
        pattern: Arc<Pattern>,
        target: Target,
        fails_on_match: bool,
    ) -> Self {
        Self {
            name,
            pattern,
            target,
            fails_on_match,
        }
    }

    /// The declared column name the leaf tests.
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// The same leaf under another column name, sharing the compiled
    /// pattern.
    pub(crate) fn with_name(&self, name: String) -> Self {
        Self {
            name,
            pattern: self.pattern.clone(),
            target: self.target,
            fails_on_match: self.fails_on_match,
        }
    }

    /// The compiled pattern, shared with every clone of this leaf.
    pub(crate) fn pattern(&self) -> &Arc<Pattern> {
        &self.pattern
    }

    /// Which part of each cell the pattern matches against.
    pub(crate) fn target(&self) -> Target {
        self.target
    }

    /// Whether a match fails the leaf (`not_*` polarity).
    pub(crate) fn fails_on_match(&self) -> bool {
        self.fails_on_match
    }

    /// Rejects declared types the leaf cannot scan. `Utf8`/`LargeUtf8`
    /// text is matched directly, while `Int64`/`Float32`/`Float64` and
    /// supported `Decimal128` values are formatted as decimal text first;
    /// anything else is reported with the column name attached.
    pub(crate) fn validate_type(&self, data_type: &DataType) -> Result<(), EvaluationError> {
        match data_type {
            DataType::Utf8
            | DataType::LargeUtf8
            | DataType::Int64
            | DataType::Float32
            | DataType::Float64 => Ok(()),
            DataType::Decimal128(_, _) if supported_decimal128(data_type) => Ok(()),
            other => Err(EvaluationError::IncompatibleTypes {
                reason: format!(
                    "regex column {:?} declares unsupported type {other}",
                    self.name
                ),
            }),
        }
    }

    /// Decodes one borrowed source array into typed per-row outcomes,
    /// like [`crate::check::presence`]'s `Presence::codes`.
    ///
    /// Null cells pass. Cells shorter than the requested prefix/suffix
    /// width pass without attempting a match. Otherwise the row fails
    /// iff `matched == fails_on_match`. A match runtime error (for
    /// example backtrack-limit exhaustion) is a [`Backend`] error
    /// naming the column.
    ///
    /// [`Backend`]: EvaluationError::Backend
    pub(crate) fn codes(&self, array: &dyn Array) -> Result<Vec<RowOutcome>, EvaluationError> {
        match array.data_type() {
            DataType::Utf8 => {
                self.codes_typed(array.as_any().downcast_ref::<GenericStringArray<i32>>())
            }
            DataType::LargeUtf8 => {
                self.codes_typed(array.as_any().downcast_ref::<GenericStringArray<i64>>())
            }
            DataType::Int64 => self.int64_codes(array.as_any().downcast_ref::<Int64Array>()),
            DataType::Float32 => self.float32_codes(array.as_any().downcast_ref::<Float32Array>()),
            DataType::Float64 => self.float64_codes(array.as_any().downcast_ref::<Float64Array>()),
            DataType::Decimal128(_, scale) if supported_decimal128(array.data_type()) => {
                self.decimal128_codes(array.as_any().downcast_ref::<Decimal128Array>(), *scale)
            }
            _ => Err(EvaluationError::Backend {
                reason: format!("regex column {:?} has an unexpected array type", self.name),
            }),
        }
    }

    fn codes_typed<O: OffsetSizeTrait>(
        &self,
        array: Option<&GenericStringArray<O>>,
    ) -> Result<Vec<RowOutcome>, EvaluationError> {
        let array = array.ok_or_else(|| EvaluationError::Backend {
            reason: format!("regex column {:?} has an unexpected array type", self.name),
        })?;
        let mut codes = Vec::with_capacity(array.len());
        for row in 0..array.len() {
            codes.push(self.row_code(if array.is_null(row) {
                None
            } else {
                Some(array.value(row))
            })?);
        }
        Ok(codes)
    }

    fn int64_codes(&self, array: Option<&Int64Array>) -> Result<Vec<RowOutcome>, EvaluationError> {
        let array = array.ok_or_else(|| EvaluationError::Backend {
            reason: format!("regex column {:?} has an unexpected array type", self.name),
        })?;
        let mut codes = Vec::with_capacity(array.len());
        let mut scratch = String::new();
        for row in 0..array.len() {
            if array.is_null(row) {
                codes.push(self.row_code(None)?);
                continue;
            }
            scratch.clear();
            write!(scratch, "{}", array.value(row)).expect("writing to a String cannot fail");
            codes.push(self.row_code(Some(&scratch))?);
        }
        Ok(codes)
    }

    fn float32_codes(
        &self,
        array: Option<&Float32Array>,
    ) -> Result<Vec<RowOutcome>, EvaluationError> {
        let array = array.ok_or_else(|| EvaluationError::Backend {
            reason: format!("regex column {:?} has an unexpected array type", self.name),
        })?;
        let mut codes = Vec::with_capacity(array.len());
        let mut scratch = String::new();
        for row in 0..array.len() {
            if array.is_null(row) || array.value(row).is_nan() {
                codes.push(self.row_code(None)?);
                continue;
            }
            let value = array.value(row);
            scratch.clear();
            if value == 0.0 {
                scratch.push('0');
            } else if value == f32::INFINITY {
                scratch.push_str("Infinity");
            } else if value == f32::NEG_INFINITY {
                scratch.push_str("-Infinity");
            } else {
                // Formatting the f32 itself keeps its shortest round-trip
                // digits; widening first would expose the exact binary64 value.
                write!(scratch, "{value}").expect("writing to a String cannot fail");
            }
            codes.push(self.row_code(Some(&scratch))?);
        }
        Ok(codes)
    }

    fn float64_codes(
        &self,
        array: Option<&Float64Array>,
    ) -> Result<Vec<RowOutcome>, EvaluationError> {
        let array = array.ok_or_else(|| EvaluationError::Backend {
            reason: format!("regex column {:?} has an unexpected array type", self.name),
        })?;
        let mut codes = Vec::with_capacity(array.len());
        let mut scratch = String::new();
        for row in 0..array.len() {
            if array.is_null(row) || array.value(row).is_nan() {
                codes.push(self.row_code(None)?);
                continue;
            }
            let value = array.value(row);
            scratch.clear();
            if value == 0.0 {
                scratch.push('0');
            } else if value == f64::INFINITY {
                scratch.push_str("Infinity");
            } else if value == f64::NEG_INFINITY {
                scratch.push_str("-Infinity");
            } else {
                write!(scratch, "{value}").expect("writing to a String cannot fail");
            }
            codes.push(self.row_code(Some(&scratch))?);
        }
        Ok(codes)
    }

    fn decimal128_codes(
        &self,
        array: Option<&Decimal128Array>,
        scale: i8,
    ) -> Result<Vec<RowOutcome>, EvaluationError> {
        let array = array.ok_or_else(|| EvaluationError::Backend {
            reason: format!("regex column {:?} has an unexpected array type", self.name),
        })?;
        let mut codes = Vec::with_capacity(array.len());
        let mut scratch = String::new();
        for row in 0..array.len() {
            if array.is_null(row) {
                codes.push(self.row_code(None)?);
                continue;
            }
            format_decimal128(array.value(row), scale, &mut scratch);
            codes.push(self.row_code(Some(&scratch))?);
        }
        Ok(codes)
    }

    fn row_code(&self, cell: Option<&str>) -> Result<RowOutcome, EvaluationError> {
        let Some(text) = cell else {
            return Ok(RowOutcome::Pass);
        };
        let Some(target) = target_text(text, self.target) else {
            return Ok(RowOutcome::Pass);
        };
        let matched = self
            .pattern
            .is_match(target)
            .map_err(|error| EvaluationError::Backend {
                reason: format!(
                    "regular expression on column {:?} failed: {error}",
                    self.name
                ),
            })?;
        Ok(if matched == self.fails_on_match {
            RowOutcome::Fail
        } else {
            RowOutcome::Pass
        })
    }
}

/// Selects the text to match, or `None` when the cell is shorter than
/// the requested prefix/suffix width.
fn target_text<'a>(text: &'a str, target: Target) -> Option<&'a str> {
    match target {
        Target::Whole => Some(text),
        Target::Prefix(n) => {
            if n == 0 {
                return Some("");
            }
            match text.char_indices().nth(n) {
                Some((byte, _)) => Some(&text[..byte]),
                None => {
                    if text.chars().count() < n {
                        None
                    } else {
                        Some(text)
                    }
                }
            }
        }
        Target::Suffix(n) => {
            if n == 0 {
                return Some("");
            }
            let count = text.chars().count();
            if count < n {
                return None;
            }
            let byte = text.char_indices().nth(count - n).map_or(0, |(b, _)| b);
            Some(&text[byte..])
        }
    }
}

/// Which kind of token was emitted most recently; decides whether a
/// repetition operator is legal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Prev {
    Nothing,
    Atom,
    Repeat,
    RepeatSuffix,
    Lookaround,
}

/// An open `( ...)` group, tracking flags to restore and whether the
/// group is a lookaround (which Python forbids repeating).
#[derive(Debug)]
struct Frame {
    saved_multiline: bool,
    lookaround: bool,
}

/// One parsed character-class item.
enum ClassItem {
    Literal(char),
    Range(char, char),
    /// `\d`, `\D`, `\s`, `\S`, `\w`, `\W` — copied verbatim.
    Escape(char),
}

/// Translates a Python 3.12 `re` pattern into `fancy-regex` syntax.
///
/// Every literal produced from an escape or a character-class item is
/// emitted as `\x{HEX}` so Rust metasyntax can never reinterpret it;
/// this neutralizes Rust's nested `[`, `&&`, `--` and `~~` class
/// syntax, which Python treats literally.
fn translate(source: &str) -> Result<String, PatternError> {
    let chars: Vec<char> = source.chars().collect();
    let mut out = String::with_capacity(chars.len() + 8);
    let mut stack: Vec<Frame> = Vec::new();
    let mut multiline = false;
    let mut prev = Prev::Nothing;
    let mut at_pattern_start = true;
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];
        i += 1;
        let mut preserves_start = false;
        match c {
            '\\' => {
                prev = translate_escape(&chars, &mut i, &mut out)?;
            }
            '[' => {
                translate_class(&chars, &mut i, &mut out)?;
                prev = Prev::Atom;
            }
            '(' => {
                let group = translate_group(
                    &chars,
                    &mut i,
                    &mut out,
                    &mut stack,
                    &mut multiline,
                    at_pattern_start,
                    prev,
                )?;
                prev = group.prev;
                preserves_start = group.preserves_start;
            }
            ')' => {
                let Some(frame) = stack.pop() else {
                    return Err(PatternError::Invalid("unbalanced parenthesis".to_string()));
                };
                multiline = frame.saved_multiline;
                out.push(')');
                prev = if frame.lookaround {
                    Prev::Lookaround
                } else {
                    Prev::Atom
                };
            }
            '|' | '^' => {
                out.push(c);
                prev = Prev::Nothing;
            }
            '.' => {
                out.push('.');
                prev = Prev::Atom;
            }
            '$' => {
                // Python's `$` also matches before a final newline.
                if multiline {
                    out.push_str("(?m:$)");
                } else if stack.is_empty() && (i == chars.len() || chars[i] == '|') {
                    // Last token of a top-level alternative: the
                    // consuming `\n?\z` is equivalent to the lookahead
                    // under the `\A(?: ... )` wrapper and keeps the
                    // pattern delegable to the bounded backend.
                    out.push_str("\\n?\\z");
                } else {
                    out.push_str("(?=\\n?\\z)");
                }
                prev = Prev::Nothing;
            }
            '*' | '+' | '?' => {
                if prev == Prev::Repeat && (c == '?' || c == '+') {
                    // Lazy/possessive suffix after a repetition.
                    out.push(c);
                    prev = Prev::RepeatSuffix;
                } else {
                    apply_repeat(prev)?;
                    out.push(c);
                    prev = Prev::Repeat;
                }
            }
            '{' => {
                if let Some((lo, hi, end)) = parse_braced_repeat(&chars, i - 1)? {
                    apply_repeat(prev)?;
                    match (lo, hi) {
                        (lo, Some(hi)) if hi < lo => {
                            return Err(PatternError::Invalid(
                                "min repeat greater than max repeat".to_string(),
                            ));
                        }
                        (lo, Some(hi)) if hi == lo => {
                            out.push_str(&format!("{{{lo}}}"));
                        }
                        (lo, Some(hi)) => {
                            out.push_str(&format!("{{{lo},{hi}}}"));
                        }
                        (lo, None) => {
                            out.push_str(&format!("{{{lo},}}"));
                        }
                    }
                    i = end;
                    prev = Prev::Repeat;
                } else {
                    out.push_str("\\{");
                    prev = Prev::Atom;
                }
            }
            '}' => {
                out.push_str("\\}");
                prev = Prev::Atom;
            }
            ']' => {
                out.push_str("\\]");
                prev = Prev::Atom;
            }
            other => {
                out.push(other);
                prev = Prev::Atom;
            }
        }
        if !preserves_start {
            at_pattern_start = false;
        }
    }

    if !stack.is_empty() {
        return Err(PatternError::Invalid(
            "missing ), unterminated subpattern".to_string(),
        ));
    }
    Ok(out)
}

/// Outcome of translating one `( ...` token.
struct GroupOutcome {
    prev: Prev,
    /// Global flag groups and comments do not end the "start of
    /// pattern" region where global flags are legal.
    preserves_start: bool,
}

/// Checks the shared repetition legality rules: a `*`-family or
/// `{m,n}` operator must follow a repeatable atom.
fn apply_repeat(prev: Prev) -> Result<(), PatternError> {
    match prev {
        Prev::Nothing => Err(PatternError::Invalid("nothing to repeat".to_string())),
        Prev::Repeat | Prev::RepeatSuffix => {
            Err(PatternError::Invalid("multiple repeat".to_string()))
        }
        Prev::Lookaround => Err(PatternError::Unsupported(
            "repeated lookaround assertions".to_string(),
        )),
        Prev::Atom => Ok(()),
    }
}

/// Tries to parse a Python `{m}` / `{m,}` / `{m,n}` quantifier
/// starting at `chars[start] == '{'`. The exact spelling `{}` is not a
/// quantifier (Python treats it literally). On success returns
/// `(lo, hi, end)` where `hi == None` means unbounded and `end` is the
/// index just past `}`. A repetition number that does not fit Python's
/// `MAXREPEAT` (`4294967295`, exclusive) is an error, matching
/// CPython's "the repetition number is too large".
fn parse_braced_repeat(
    chars: &[char],
    start: usize,
) -> Result<Option<(u64, Option<u64>, usize)>, PatternError> {
    fn repeat_number(digits: &str) -> Result<u64, PatternError> {
        match digits.parse() {
            Ok(value) if value < 4_294_967_295 => Ok(value),
            _ => Err(PatternError::Invalid(
                "the repetition number is too large".to_string(),
            )),
        }
    }
    let mut j = start + 1;
    let lo_digits = take_digits(chars, &mut j);
    let mut comma = false;
    let mut hi_digits = String::new();
    if chars.get(j) == Some(&',') {
        comma = true;
        j += 1;
        hi_digits = take_digits(chars, &mut j);
    }
    if chars.get(j) != Some(&'}') {
        return Ok(None);
    }
    if lo_digits.is_empty() && !comma {
        // `{}` is a literal in Python.
        return Ok(None);
    }
    let lo = if lo_digits.is_empty() {
        0
    } else {
        repeat_number(&lo_digits)?
    };
    let hi = if comma {
        if hi_digits.is_empty() {
            None
        } else {
            Some(repeat_number(&hi_digits)?)
        }
    } else {
        Some(lo)
    };
    Ok(Some((lo, hi, j + 1)))
}

fn take_digits(chars: &[char], j: &mut usize) -> String {
    let mut digits = String::new();
    while let Some(c) = chars.get(*j) {
        if !c.is_ascii_digit() {
            break;
        }
        digits.push(*c);
        *j += 1;
    }
    digits
}

/// Appends `c` as an uninterpretable `\x{HEX}` literal.
fn push_literal(out: &mut String, c: char) {
    out.push_str(&format!("\\x{{{:X}}}", c as u32));
}

/// Reads `n` hexadecimal digits as a code point, applying Python's
/// validity checks.
fn read_hex_escape(chars: &[char], i: &mut usize, n: usize) -> Result<char, PatternError> {
    let mut value: u32 = 0;
    for _ in 0..n {
        let Some(c) = chars.get(*i) else {
            return Err(PatternError::Invalid("incomplete escape".to_string()));
        };
        let Some(digit) = c.to_digit(16) else {
            return Err(PatternError::Invalid("incomplete escape".to_string()));
        };
        value = value * 16 + digit;
        *i += 1;
    }
    if value > 0x10FFFF {
        return Err(PatternError::Invalid(format!(
            "escape out of range: {value:#X}"
        )));
    }
    if (0xD800..=0xDFFF).contains(&value) {
        return Err(PatternError::Unsupported(
            "surrogate code point escapes".to_string(),
        ));
    }
    Ok(char::from_u32(value).expect("validated scalar value"))
}

/// Translates one `\` escape outside a character class; `i` points
/// just past the backslash.
fn translate_escape(chars: &[char], i: &mut usize, out: &mut String) -> Result<Prev, PatternError> {
    let Some(e) = chars.get(*i).copied() else {
        return Err(PatternError::Invalid("trailing backslash".to_string()));
    };
    *i += 1;
    match e {
        'A' => {
            out.push_str("\\A");
            Ok(Prev::Nothing)
        }
        'Z' => {
            out.push_str("\\z");
            Ok(Prev::Nothing)
        }
        'b' | 'B' => {
            out.push('\\');
            out.push(e);
            Ok(Prev::Nothing)
        }
        'd' | 'D' | 's' | 'S' | 'w' | 'W' => {
            out.push('\\');
            out.push(e);
            Ok(Prev::Atom)
        }
        'a' => {
            push_literal(out, '\x07');
            Ok(Prev::Atom)
        }
        'f' => {
            push_literal(out, '\x0C');
            Ok(Prev::Atom)
        }
        'n' => {
            push_literal(out, '\n');
            Ok(Prev::Atom)
        }
        'r' => {
            push_literal(out, '\r');
            Ok(Prev::Atom)
        }
        't' => {
            push_literal(out, '\t');
            Ok(Prev::Atom)
        }
        'v' => {
            push_literal(out, '\x0B');
            Ok(Prev::Atom)
        }
        'x' => {
            let c = read_hex_escape(chars, i, 2)?;
            push_literal(out, c);
            Ok(Prev::Atom)
        }
        'u' => {
            let c = read_hex_escape(chars, i, 4)?;
            push_literal(out, c);
            Ok(Prev::Atom)
        }
        'U' => {
            let c = read_hex_escape(chars, i, 8)?;
            push_literal(out, c);
            Ok(Prev::Atom)
        }
        'N' => Err(PatternError::Unsupported(
            "named Unicode escapes".to_string(),
        )),
        '0' => Err(PatternError::Unsupported("octal escapes".to_string())),
        '1'..='9' => {
            // Python reads `\12` as an octal escape only when all
            // digits are 0-7 *and* it is not a backreference; with
            // three octal digits it is always octal.
            let next_two_octal = chars
                .get(*i)
                .zip(chars.get(*i + 1))
                .is_some_and(|(a, b)| ('0'..='7').contains(a) && ('0'..='7').contains(b));
            if next_two_octal && e <= '7' {
                return Err(PatternError::Unsupported("octal escapes".to_string()));
            }
            // Wrap the backreference in a group so a following literal
            // digit cannot extend the group number (`\12` + `8` is
            // group 12 then literal `8`).
            out.push_str("(?:\\");
            out.push(e);
            if chars.get(*i).is_some_and(|c| c.is_ascii_digit()) {
                out.push(chars[*i]);
                *i += 1;
            }
            out.push(')');
            Ok(Prev::Atom)
        }
        e if e.is_ascii_alphabetic() => Err(PatternError::Invalid(format!("bad escape \\{e}"))),
        other => {
            push_literal(out, other);
            Ok(Prev::Atom)
        }
    }
}

/// Translates one `( ...` group opener; `i` points just past `(`.
fn translate_group(
    chars: &[char],
    i: &mut usize,
    out: &mut String,
    stack: &mut Vec<Frame>,
    multiline: &mut bool,
    at_pattern_start: bool,
    prev: Prev,
) -> Result<GroupOutcome, PatternError> {
    let invalid = |msg: &str| PatternError::Invalid(msg.to_string());
    let push = |lookaround: bool, stack: &mut Vec<Frame>, multiline: bool| {
        stack.push(Frame {
            saved_multiline: multiline,
            lookaround,
        });
    };
    if chars.get(*i) != Some(&'?') {
        out.push('(');
        push(false, stack, *multiline);
        return Ok(GroupOutcome {
            prev: Prev::Nothing,
            preserves_start: false,
        });
    }
    *i += 1;
    match chars.get(*i).copied() {
        Some(':') => {
            *i += 1;
            out.push_str("(?:");
            push(false, stack, *multiline);
            Ok(GroupOutcome {
                prev: Prev::Nothing,
                preserves_start: false,
            })
        }
        Some('P') => {
            *i += 1;
            match chars.get(*i).copied() {
                Some('<') => {
                    *i += 1;
                    let start = *i;
                    while chars.get(*i).is_some_and(|c| *c != '>') {
                        *i += 1;
                    }
                    if chars.get(*i) != Some(&'>') {
                        return Err(invalid("unterminated group name"));
                    }
                    let name: String = chars[start..*i].iter().collect();
                    *i += 1;
                    out.push_str(&format!("(?P<{name}>"));
                    push(false, stack, *multiline);
                    Ok(GroupOutcome {
                        prev: Prev::Nothing,
                        preserves_start: false,
                    })
                }
                Some('=') => {
                    *i += 1;
                    let start = *i;
                    while chars.get(*i).is_some_and(|c| *c != ')') {
                        *i += 1;
                    }
                    if chars.get(*i) != Some(&')') {
                        return Err(invalid("unterminated group name"));
                    }
                    let name: String = chars[start..*i].iter().collect();
                    *i += 1;
                    out.push_str(&format!("\\k<{name}>"));
                    Ok(GroupOutcome {
                        prev: Prev::Atom,
                        preserves_start: false,
                    })
                }
                _ => Err(invalid("unknown extension (?P")),
            }
        }
        Some('=') | Some('!') => {
            out.push_str(if chars[*i] == '=' { "(?=" } else { "(?!" });
            *i += 1;
            push(true, stack, *multiline);
            Ok(GroupOutcome {
                prev: Prev::Nothing,
                preserves_start: false,
            })
        }
        Some('<') => {
            *i += 1;
            match chars.get(*i).copied() {
                Some('=') => {
                    out.push_str("(?<=");
                    *i += 1;
                    push(true, stack, *multiline);
                    Ok(GroupOutcome {
                        prev: Prev::Nothing,
                        preserves_start: false,
                    })
                }
                Some('!') => {
                    out.push_str("(?<!");
                    *i += 1;
                    push(true, stack, *multiline);
                    Ok(GroupOutcome {
                        prev: Prev::Nothing,
                        preserves_start: false,
                    })
                }
                _ => Err(invalid("unknown extension (?<")),
            }
        }
        Some('>') => {
            out.push_str("(?>");
            *i += 1;
            push(false, stack, *multiline);
            Ok(GroupOutcome {
                prev: Prev::Nothing,
                preserves_start: false,
            })
        }
        Some('#') => {
            *i += 1;
            while chars.get(*i).is_some_and(|c| *c != ')') {
                *i += 1;
            }
            if chars.get(*i) != Some(&')') {
                return Err(invalid("unterminated comment"));
            }
            *i += 1;
            // Emits nothing; prev and at_pattern_start are unchanged.
            Ok(GroupOutcome {
                prev,
                preserves_start: true,
            })
        }
        Some('(') => Err(PatternError::Unsupported("conditional groups".to_string())),
        Some(c) if "aiLmsux-".contains(c) => {
            translate_flags(chars, i, out, stack, multiline, at_pattern_start)
        }
        _ => Err(invalid("unknown extension")),
    }
}

/// Translates `(?flags)` and `(?flags:...)` groups; `i` points at the
/// first flag letter or `-`.
fn translate_flags(
    chars: &[char],
    i: &mut usize,
    out: &mut String,
    stack: &mut Vec<Frame>,
    multiline: &mut bool,
    at_pattern_start: bool,
) -> Result<GroupOutcome, PatternError> {
    let invalid = |msg: &str| PatternError::Invalid(msg.to_string());
    let mut add = String::new();
    while chars.get(*i).is_some_and(|c| "aiLmsux".contains(*c)) {
        add.push(chars[*i]);
        *i += 1;
    }
    let mut has_minus = false;
    let mut sub = String::new();
    if chars.get(*i) == Some(&'-') {
        has_minus = true;
        *i += 1;
        while chars.get(*i).is_some_and(|c| "imsx".contains(*c)) {
            sub.push(chars[*i]);
            *i += 1;
        }
    }
    let terminator = chars.get(*i).copied();
    if !matches!(terminator, Some(')') | Some(':')) {
        return Err(invalid("unknown extension"));
    }
    *i += 1;

    if add.contains('L') {
        return Err(invalid("cannot use the L flag with a str pattern"));
    }
    if add.contains('a') && add.contains('u') {
        return Err(invalid(
            "bad inline flags: flags 'a' and 'u' are incompatible",
        ));
    }
    if add.contains('a') {
        return Err(PatternError::Unsupported(
            "ASCII-only matching (?a)".to_string(),
        ));
    }
    if add.contains('x') || sub.contains('x') {
        return Err(PatternError::Unsupported("verbose mode (?x)".to_string()));
    }
    let had_flags = !add.is_empty() || !sub.is_empty();
    // `u` is the default for str patterns; drop it.
    add.retain(|c| c != 'u');

    match terminator {
        Some(')') => {
            if has_minus {
                return Err(invalid("missing :"));
            }
            if !at_pattern_start {
                return Err(invalid("global flags not at the start of the expression"));
            }
            if !add.is_empty() {
                out.push_str(&format!("(?{add})"));
            }
            if add.contains('m') {
                *multiline = true;
            }
            Ok(GroupOutcome {
                prev: Prev::Nothing,
                preserves_start: true,
            })
        }
        _ => {
            if !had_flags {
                return Err(invalid("missing flag"));
            }
            stack.push(Frame {
                saved_multiline: *multiline,
                lookaround: false,
            });
            *multiline = (*multiline || add.contains('m')) && !sub.contains('m');
            if add.is_empty() && sub.is_empty() {
                out.push_str("(?:");
            } else if sub.is_empty() {
                out.push_str(&format!("(?{add}:"));
            } else {
                out.push_str(&format!("(?{add}-{sub}:"));
            }
            Ok(GroupOutcome {
                prev: Prev::Nothing,
                preserves_start: false,
            })
        }
    }
}

/// Translates one `[ ... ]` character class (Python `sre` parsing):
/// a leading `]` is literal, `-` is a range separator or a trailing
/// literal, and every emitted literal is `\x{HEX}`-escaped.
fn translate_class(chars: &[char], i: &mut usize, out: &mut String) -> Result<(), PatternError> {
    let invalid = |msg: &str| PatternError::Invalid(msg.to_string());
    let negate = chars.get(*i) == Some(&'^');
    if negate {
        *i += 1;
    }
    let mut items: Vec<ClassItem> = Vec::new();
    loop {
        let Some(c) = chars.get(*i).copied() else {
            return Err(invalid("unterminated character set"));
        };
        *i += 1;
        if c == ']' && !items.is_empty() {
            break;
        }
        let item1 = if c == '\\' {
            class_escape(chars, i)?
        } else {
            ClassItem::Literal(c)
        };
        if chars.get(*i) == Some(&'-') {
            *i += 1;
            let Some(c2) = chars.get(*i).copied() else {
                return Err(invalid("unterminated character set"));
            };
            *i += 1;
            if c2 == ']' {
                items.push(item1);
                items.push(ClassItem::Literal('-'));
                break;
            }
            let item2 = if c2 == '\\' {
                class_escape(chars, i)?
            } else {
                ClassItem::Literal(c2)
            };
            match (item1, item2) {
                (ClassItem::Literal(lo), ClassItem::Literal(hi)) if lo <= hi => {
                    items.push(ClassItem::Range(lo, hi));
                }
                _ => return Err(invalid("bad character range")),
            }
        } else {
            items.push(item1);
        }
    }
    out.push('[');
    if negate {
        out.push('^');
    }
    for item in items {
        match item {
            ClassItem::Literal(c) => push_literal(out, c),
            ClassItem::Range(lo, hi) => {
                push_literal(out, lo);
                out.push('-');
                push_literal(out, hi);
            }
            ClassItem::Escape(e) => {
                out.push('\\');
                out.push(e);
            }
        }
    }
    out.push(']');
    Ok(())
}

/// Parses one `\` escape inside a character class; `i` points just
/// past the backslash.
fn class_escape(chars: &[char], i: &mut usize) -> Result<ClassItem, PatternError> {
    let Some(e) = chars.get(*i).copied() else {
        return Err(PatternError::Invalid(
            "unterminated character set".to_string(),
        ));
    };
    *i += 1;
    match e {
        'd' | 'D' | 's' | 'S' | 'w' | 'W' => Ok(ClassItem::Escape(e)),
        'a' => Ok(ClassItem::Literal('\x07')),
        // `\b` is backspace inside a class, not a word boundary.
        'b' => Ok(ClassItem::Literal('\x08')),
        'f' => Ok(ClassItem::Literal('\x0C')),
        'n' => Ok(ClassItem::Literal('\n')),
        'r' => Ok(ClassItem::Literal('\r')),
        't' => Ok(ClassItem::Literal('\t')),
        'v' => Ok(ClassItem::Literal('\x0B')),
        'x' => Ok(ClassItem::Literal(read_hex_escape(chars, i, 2)?)),
        'u' => Ok(ClassItem::Literal(read_hex_escape(chars, i, 4)?)),
        'U' => Ok(ClassItem::Literal(read_hex_escape(chars, i, 8)?)),
        'N' => Err(PatternError::Unsupported(
            "named Unicode escapes".to_string(),
        )),
        '0'..='7' => Err(PatternError::Unsupported("octal escapes".to_string())),
        e if e.is_ascii_alphanumeric() => Err(PatternError::Invalid(format!("bad escape \\{e}"))),
        other => Ok(ClassItem::Literal(other)),
    }
}

#[cfg(test)]
#[path = "regex_matching_tests.rs"]
mod tests;
