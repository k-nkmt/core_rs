use crate::check::like::{LIKE_STEP_LIMIT, LikePattern};
use crate::check::membership::SortedList;
use crate::check::regex::Pattern;
use crate::core::budget::{Budget, WorkingPermit};
use crate::core::error::{CapacityResource, EvaluationError};
use crate::core::outcome::RowOutcome;
use crate::operations::{CompositeGroupedSet, GroupedDistinctValues};
use arrow_array::{Array, LargeStringArray, ListArray, StringArray};
use arrow_schema::DataType;
use std::sync::{Arc, OnceLock};

/// The right-hand side of a string comparison: either a fixed
/// literal or another named column in the same table.
#[derive(Debug, Clone)]
pub enum StringOperand {
    /// A column name resolved against the input table schema.
    Column(String),
    /// Fixed text. The operator determines whether it is compared
    /// verbatim or lowercased.
    Literal(String),
    /// A symbolic scalar, grouped, or row-aligned text operation
    /// result. Inside a rule the evaluated operation binds it in place
    /// or as a projected column for the string-part, case-insensitive
    /// equality, prefix, suffix, and containment operators.
    Metadata(String),
}

/// The internal right-hand side of a scalar string comparison. Bound
/// scalar operation results share their [`crate::operations::AggregateValue`]
/// instead of copying their text payload.
#[derive(Debug, Clone)]
pub(crate) enum TextOperand {
    /// A column name resolved against the input table schema.
    Column(String),
    /// Fixed text. The operator determines whether it is compared
    /// verbatim or lowercased.
    Literal(String),
    /// A shared scalar operation result.
    Scalar(Arc<crate::operations::AggregateValue>),
    /// A symbolic scalar, grouped, or row-aligned text operation
    /// result.
    Metadata(String),
}

impl From<StringOperand> for TextOperand {
    fn from(operand: StringOperand) -> Self {
        match operand {
            StringOperand::Column(name) => Self::Column(name),
            StringOperand::Literal(text) => Self::Literal(text),
            StringOperand::Metadata(id) => Self::Metadata(id),
        }
    }
}

impl TextOperand {
    /// The per-row operand text. A null scalar contributes empty text;
    /// a non-text scalar — rejected while binding — contributes nothing.
    fn cell<'a>(&'a self, column: Option<&'a str>) -> Option<&'a str> {
        match self {
            Self::Column(_) => column,
            Self::Literal(text) => Some(text.as_str()),
            Self::Scalar(value) => match value.value() {
                crate::OutputValue::Text(text) => Some(text.as_str()),
                crate::OutputValue::Null => Some(""),
                _ => None,
            },
            Self::Metadata(_) => None,
        }
    }
}

/// The right-hand side of [`crate::Plan::has_not_equal_length`]: either a
/// fixed length threshold or another named column whose cell lengths
/// are compared per row.
#[derive(Debug, Clone)]
pub enum LengthOperand {
    /// A column name resolved against the input table schema; each
    /// row compares its two cell lengths (a null operand cell passes).
    Column(String),
    /// A fixed character count the `name` cell's length must equal —
    /// a row fails when the lengths differ.
    Threshold(u64),
}

#[derive(Debug, Clone)]
pub(crate) enum StringPredicate {
    /// `is_not_title_case` — and with `negated` clear, `is_title_case`:
    /// the `name` cell tested against the deterministic English
    /// title-case contract.
    TitleCase {
        negated: bool,
    },
    /// `split_parts_have_unequal_length` — and with `negated` clear,
    /// `split_parts_have_equal_length`: the `separator`-split parts of
    /// the `name` cell compared by Unicode character count.
    SplitPartsLength {
        separator: String,
        negated: bool,
    },
    StartsWith(String),
    EndsWith(String),
    LongerThan(u64),
    LongerThanOrEqualTo(u64),
    ShorterThan(u64),
    ShorterThanOrEqualTo(u64),
    CaseInsensitive {
        negated: bool,
        operand: TextOperand,
    },
    /// `has_not_equal_length` — and with `negated` clear,
    /// `has_equal_length`: the `name` cell's length compared against
    /// `operand`.
    EqualLength {
        negated: bool,
        operand: LengthOperand,
    },
    /// `prefix_not_equal_to` — and with `negated` clear,
    /// `prefix_equal_to`: the `width`-character prefix of the `name`
    /// cell compared case-insensitively against `operand`.
    Prefix {
        width: usize,
        negated: bool,
        operand: TextOperand,
    },
    /// `suffix_equal_to` — and with `negated` set,
    /// `suffix_not_equal_to`: the `width`-character suffix of the
    /// `name` cell compared case-insensitively against `operand`.
    Suffix {
        width: usize,
        negated: bool,
        operand: TextOperand,
    },
    /// `does_not_equal_string_part` — and with `negated` clear,
    /// `equals_string_part`: `pattern` searched (unanchored) in the
    /// `operand` text, its first capture compared verbatim against
    /// the `name` cell.
    StringPart {
        pattern: Arc<Pattern>,
        negated: bool,
        operand: TextOperand,
        conversion: Option<crate::EqualityConversion>,
    },
    /// `contains` — and with `negated` set, `does_not_contain`: the
    /// `name` cell must match the needle wrapped in `%` on both sides.
    /// `case_insensitive` lowercases both sides with Unicode folding
    /// before matching.
    Contains {
        negated: bool,
        case_insensitive: bool,
        needle: ContainsNeedle,
    },
    /// `is_not_substring_of`: the `name` cell is itself the needle and
    /// must appear inside at least one candidate string.
    NotSubstringOf(SubstringCandidates),
    /// A bound grouped `contains`/`does_not_contain`: the `name` cell
    /// is the group key and `value` must appear — byte-exact, no
    /// LIKE interpretation — in that key's set.
    GroupedContains {
        negated: bool,
        case_insensitive: bool,
        value: String,
        groups: Arc<GroupedDistinctValues>,
    },
    /// A bound composite-key grouped `contains`/`does_not_contain`:
    /// the `keys` columns form each row's key tuple and `value` must
    /// appear — byte-exact — in that tuple's set. The engine scans
    /// the key columns and evaluates membership itself; the per-row
    /// `holds` path never sees this variant.
    CompositeGroupedContains {
        keys: Arc<[String]>,
        negated: bool,
        case_insensitive: bool,
        operand: StringOperand,
        groups: Arc<CompositeGroupedSet>,
    },
    /// A symbolic grouped `contains`/`does_not_contain`: the check's
    /// `name` holds the grouped `distinct` operation id, bound only
    /// inside a rule.
    GroupedContainsOperation {
        negated: bool,
        case_insensitive: bool,
        value: String,
    },
    /// A bound row-keyed list leaf: the check's `name` is the key
    /// column (a CT version or a Library label) and `values` maps
    /// every distinct key cell to its resolved membership list.
    /// `value_column` is the tested cell of a `NotContainedBy` or
    /// `NotSubstringOf` leaf; `None` for `NonEmpty` and `Contains`.
    RowList {
        mode: RowListPredicate,
        values: Arc<crate::operations::RowLists>,
        value_column: Option<String>,
    },
    /// A bound original-row-positional list leaf: the check's `name`
    /// is the projected `List<Utf8>` operation column. Membership modes
    /// read `value_column` as the scalar cell tested against the same
    /// row's list; containment modes test their fixed literal against
    /// the list itself. Comparison is byte-exact, null and empty scalar
    /// needles are never members, and an outer null list skips the row.
    RowPositionList {
        /// The positional assertion applied to the row's list.
        mode: RowListPredicate,
        /// The tested scalar column for membership modes.
        value_column: Option<String>,
    },
}

/// The assertion mode of a bound row-keyed list leaf — each row's
/// key cell picks its resolved membership list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RowListPredicate {
    /// The row's resolved list is empty.
    Empty,
    /// The row's resolved list is non-empty — the leaf fails when
    /// it is.
    NonEmpty,
    /// The membership cell belongs to the row's resolved list — the
    /// leaf fails when the cell is null, empty, or not in it.
    NotContainedBy,
    /// The membership cell belongs to the row's resolved list — null
    /// and empty cells pass, and a non-empty cell fails when it is in
    /// the list.
    ContainedBy,
    /// The row's resolved list contains the fixed literal — the
    /// leaf fails when it does (an empty literal only ever equals an
    /// empty member). `case_insensitive` compares under Unicode
    /// lowercase folding.
    Contains {
        literal: String,
        case_insensitive: bool,
    },
    /// The row's resolved list does not contain the fixed literal —
    /// the leaf fails when it does not.
    DoesNotContain {
        literal: String,
        case_insensitive: bool,
    },
    /// The membership cell appears — as a LIKE pattern — inside at
    /// least one list member; the leaf fails when it does not.
    NotSubstringOf,
}

/// A scalar operation needle compiled at most once — on the first row
/// with a non-empty left cell — through [`LikePattern::parse_dynamic`].
/// Keeping the [`WorkingPermit`] inside the [`OnceLock`] ties the
/// reservation to the bound leaf's lifetime while matching column and
/// grouped operands on tables whose left cells are all null or empty.
#[derive(Debug)]
pub(crate) struct DeferredLikePattern {
    source: Arc<crate::operations::AggregateValue>,
    case_insensitive: bool,
    compiled: OnceLock<(LikePattern, WorkingPermit)>,
}

impl DeferredLikePattern {
    fn new(source: Arc<crate::operations::AggregateValue>, case_insensitive: bool) -> Self {
        Self {
            source,
            case_insensitive,
            compiled: OnceLock::new(),
        }
    }

    fn matches(
        &self,
        left: &str,
        budget: &Budget,
        remaining: &mut usize,
    ) -> Result<bool, EvaluationError> {
        let (pattern, _permit) = match self.compiled.get() {
            Some(entry) => entry,
            None => {
                let crate::OutputValue::Text(text) = self.source.value() else {
                    return Ok(false);
                };
                let lowered;
                let text = if self.case_insensitive {
                    let _permit = budget.reserve_working(lowercase_bytes(text.len())?)?;
                    lowered = (text.to_lowercase(), _permit);
                    &lowered.0
                } else {
                    text
                };
                let entry = LikePattern::parse_dynamic(text, budget)?;
                let _ = self.compiled.set(entry);
                self.compiled.get().expect("OnceLock initialized")
            }
        };
        pattern.matches(left, remaining)
    }
}

/// The needle of a [`StringPredicate::Contains`] leaf.
#[derive(Debug, Clone)]
pub(crate) enum ContainsNeedle {
    /// A column whose cells provide the needle text per row.
    Column(String),
    /// A fixed needle compiled once; `None` for an empty literal,
    /// which never matches.
    Literal(Option<Arc<LikePattern>>),
    /// A scalar operation needle compiled lazily on the first row that
    /// can use it.
    DeferredScalar(Arc<DeferredLikePattern>),
    /// A symbolic text operation operand, bound only inside a rule.
    Metadata(String),
}

/// The candidate strings a [`StringPredicate::NotSubstringOf`] leaf
/// searches for the `name` cell.
#[derive(Debug, Clone)]
pub(crate) enum SubstringCandidates {
    /// One candidate per row — a literal or another column's cell.
    Scalar(StringOperand),
    /// A fixed sorted list, or a `distinct` set bound into the same
    /// shape.
    Values(Arc<SortedList>),
    /// A symbolic `distinct` operation id; symbolic leaves bind only
    /// inside a rule.
    Operation(String),
}

const TITLE_CASE_MINOR_WORDS: &[&str] = &[
    "a", "an", "and", "as", "at", "but", "by", "en", "for", "from", "if", "in", "nor", "of", "on",
    "or", "per", "the", "to", "v", "via", "vs",
];

const TITLE_CASE_TRIM: &[char] = &[
    '"', '\'', '(', ')', '[', ']', '{', '}', ',', ';', ':', '.', '?', '!',
];

fn title_case(text: &str) -> bool {
    let words: Vec<&str> = text.split_whitespace().collect();
    for (word_idx, word) in words.iter().enumerate() {
        let prev_ends_colon = word_idx > 0 && words[word_idx - 1].ends_with(':');
        let subwords: Vec<&str> = word.split(['-', '/']).collect();
        for (sub_idx, sub) in subwords.iter().enumerate() {
            let strong = (word_idx == 0 && sub_idx == 0)
                || (word_idx + 1 == words.len() && sub_idx + 1 == subwords.len())
                || (prev_ends_colon && sub_idx == 0);
            let core = sub.trim_matches(|c| TITLE_CASE_TRIM.contains(&c));
            let letters: Vec<char> = core.chars().filter(|c| c.is_alphabetic()).collect();
            if letters.is_empty() {
                continue;
            }
            if letters.len() >= 2 && letters.iter().all(|c| c.is_uppercase()) {
                continue;
            }
            if !strong
                && core.is_ascii()
                && TITLE_CASE_MINOR_WORDS.contains(&core.to_ascii_lowercase().as_str())
            {
                if letters.iter().all(|c| c.is_lowercase()) {
                    continue;
                }
                return false;
            }
            if letters[0].is_uppercase() && letters[1..].iter().all(|c| c.is_lowercase()) {
                continue;
            }
            return false;
        }
    }
    true
}

/// The numeric-cast string-part comparison: the exact
/// unconvertible-cell contract of converted numeric equality — two
/// unconvertible texts are equal to each other and to nothing valid —
/// except the non-finite spellings a converted floating-point cell
/// formats to, which count as absent rather than unconvertible text.
fn numeric_part_equal(left: &str, part: &str) -> Option<bool> {
    let non_finite = |text: &str| matches!(text, "NaN" | "Infinity" | "-Infinity");
    if non_finite(left) || non_finite(part) {
        return None;
    }
    Some(crate::check::comparison::numeric_equal(left, part))
}

impl StringPredicate {
    /// A `contains`/`does_not_contain` leaf over `operand`; a literal
    /// needle compiles once and an empty literal never matches. A
    /// case-insensitive literal needle is lowercased before parsing —
    /// the LIKE wildcards are ASCII and invariant under folding.
    pub(crate) fn contains(operand: StringOperand, negated: bool, case_insensitive: bool) -> Self {
        let needle = match operand {
            StringOperand::Column(name) => ContainsNeedle::Column(name),
            StringOperand::Literal(text) => {
                ContainsNeedle::Literal((!text.is_empty()).then(|| {
                    let text = if case_insensitive {
                        text.to_lowercase()
                    } else {
                        text
                    };
                    Arc::new(LikePattern::parse(&text))
                }))
            }
            StringOperand::Metadata(id) => ContainsNeedle::Metadata(id),
        };
        Self::Contains {
            negated,
            case_insensitive,
            needle,
        }
    }

    fn holds(
        &self,
        left: Option<&str>,
        right: Option<&str>,
        budget: &Budget,
        like: &mut usize,
    ) -> Result<bool, EvaluationError> {
        match self {
            StringPredicate::TitleCase { negated } => {
                Ok(left.filter(|text| !text.is_empty()).is_some_and(|text| {
                    if !text.chars().any(char::is_alphabetic) {
                        return false;
                    }
                    title_case(text) != *negated
                }))
            }
            StringPredicate::SplitPartsLength { separator, negated } => {
                Ok(left.filter(|text| !text.is_empty()).is_some_and(|text| {
                    if !text.contains(separator.as_str()) {
                        return false;
                    }
                    let mut parts = text.split(separator.as_str());
                    let first_len = parts.next().map_or(0, |part| part.chars().count());
                    let all_equal = parts.all(|part| part.chars().count() == first_len);
                    all_equal != *negated
                }))
            }
            StringPredicate::StartsWith(affix) => {
                Ok(left.is_some_and(|text| text.starts_with(affix.as_str())))
            }
            StringPredicate::EndsWith(affix) => {
                Ok(left.is_some_and(|text| text.ends_with(affix.as_str())))
            }
            StringPredicate::LongerThan(threshold) => {
                Ok(left.is_some_and(|text| length(text) > *threshold))
            }
            StringPredicate::LongerThanOrEqualTo(threshold) => {
                Ok(left.is_some_and(|text| length(text) >= *threshold))
            }
            StringPredicate::ShorterThan(threshold) => {
                Ok(left.is_some_and(|text| length(text) < *threshold))
            }
            StringPredicate::ShorterThanOrEqualTo(threshold) => {
                Ok(left.is_some_and(|text| length(text) <= *threshold))
            }
            StringPredicate::CaseInsensitive { negated, operand } => {
                // An unbound symbolic metadata operand is a
                // definition error, not a pass.
                if let TextOperand::Metadata(_) = operand {
                    return Err(symbolic_metadata_error());
                }
                match (
                    left.filter(|text| !text.is_empty()),
                    operand.cell(right).filter(|text| !text.is_empty()),
                ) {
                    (None, None) => Ok(false),
                    (None, Some(_)) | (Some(_), None) => Ok(*negated),
                    (Some(left), Some(right)) => {
                        case_equal(left, right, budget).map(|equal| equal != *negated)
                    }
                }
            }
            StringPredicate::EqualLength { negated, operand } => {
                Ok(left.filter(|text| !text.is_empty()).is_some_and(|text| {
                    let right_len = match operand {
                        LengthOperand::Threshold(threshold) => Some(*threshold),
                        LengthOperand::Column(_) => right.map(length),
                    };
                    right_len.is_some_and(|right_len| (length(text) == right_len) != *negated)
                }))
            }
            StringPredicate::Prefix {
                width,
                negated,
                operand,
            } => {
                // An unbound symbolic metadata operand is a
                // definition error, not a pass.
                if let TextOperand::Metadata(_) = operand {
                    return Err(symbolic_metadata_error());
                }
                // The negative form fails an absent cell on either
                // side; the positive form passes it.
                match (left.filter(|text| !text.is_empty()), operand.cell(right)) {
                    (Some(left), Some(right)) => case_equal(prefix(left, *width), right, budget)
                        .map(|equal| equal != *negated),
                    _ => Ok(*negated),
                }
            }
            StringPredicate::Suffix {
                width,
                negated,
                operand,
            } => {
                // An unbound symbolic metadata operand is a
                // definition error, not a pass.
                if let TextOperand::Metadata(_) = operand {
                    return Err(symbolic_metadata_error());
                }
                // Only a present, non-empty pair compares; the
                // positive form passes anything else, the negative
                // form fails it.
                match (left.filter(|text| !text.is_empty()), operand.cell(right)) {
                    (Some(left), Some(right)) => case_equal(suffix(left, *width), right, budget)
                        .map(|equal| equal != *negated),
                    _ => Ok(*negated),
                }
            }
            StringPredicate::StringPart {
                pattern,
                negated,
                operand,
                conversion,
            } => {
                // An unbound symbolic metadata operand is a
                // definition error, not a pass.
                if let TextOperand::Metadata(_) = operand {
                    return Err(symbolic_metadata_error());
                }
                let (Some(left), Some(right)) = (
                    left.filter(|text| !text.is_empty()),
                    operand.cell(right).filter(|text| !text.is_empty()),
                ) else {
                    return Ok(false);
                };
                pattern
                    .first_capture(right)
                    .map(|part| {
                        part.is_some_and(|part| {
                            let equal = match conversion {
                                None | Some(crate::EqualityConversion::Text) => left == part,
                                Some(crate::EqualityConversion::Numeric) => {
                                    match numeric_part_equal(left, part) {
                                        Some(equal) => equal,
                                        None => return false,
                                    }
                                }
                            };
                            equal != *negated
                        })
                    })
                    .map_err(|error| EvaluationError::Backend {
                        reason: format!(
                            "regular expression for string-part comparison failed: {error}"
                        ),
                    })
            }
            StringPredicate::Contains {
                negated,
                case_insensitive,
                needle,
            } => {
                // An unbound symbolic metadata operand is a
                // definition error, not a pass.
                if let ContainsNeedle::Metadata(_) = needle {
                    return Err(symbolic_metadata_error());
                }
                let lowered;
                let left = match left.filter(|text| !text.is_empty()) {
                    Some(left) if *case_insensitive => {
                        // The wildcards are ASCII and invariant under
                        // folding, so lowering both sides compares
                        // case-insensitively.
                        let _permit = budget.reserve_working(lowercase_bytes(left.len())?)?;
                        lowered = (left.to_lowercase(), _permit);
                        Some(lowered.0.as_str())
                    }
                    other => other,
                };
                let matched = match left {
                    None => false,
                    Some(left) => match needle {
                        ContainsNeedle::Column(_) => match right.filter(|text| !text.is_empty()) {
                            Some(text) => {
                                let lowered_needle;
                                let text = if *case_insensitive {
                                    let _permit =
                                        budget.reserve_working(lowercase_bytes(text.len())?)?;
                                    lowered_needle = (text.to_lowercase(), _permit);
                                    &lowered_needle.0
                                } else {
                                    text
                                };
                                let (pattern, _permit) = LikePattern::parse_dynamic(text, budget)?;
                                pattern.matches(left, like)?
                            }
                            None => false,
                        },
                        ContainsNeedle::Literal(pattern) => match pattern {
                            Some(pattern) => pattern.matches(left, like)?,
                            None => false,
                        },
                        ContainsNeedle::DeferredScalar(pattern) => {
                            pattern.matches(left, budget, like)?
                        }
                        ContainsNeedle::Metadata(_) => {
                            return Err(symbolic_metadata_error());
                        }
                    },
                };
                Ok(matched != *negated)
            }
            StringPredicate::NotSubstringOf(SubstringCandidates::Values(list)) => {
                not_substring_of_list(left, list.values(), budget, like)
            }
            StringPredicate::NotSubstringOf(candidates) => {
                let Some(needle) = left.filter(|text| !text.is_empty()) else {
                    return Ok(true);
                };
                let usable = match candidates {
                    SubstringCandidates::Scalar(operand) => match operand {
                        StringOperand::Column(_) => right.is_some_and(|text| !text.is_empty()),
                        StringOperand::Literal(text) => !text.is_empty(),
                        StringOperand::Metadata(_) => {
                            return Err(symbolic_metadata_error());
                        }
                    },
                    SubstringCandidates::Values(_) => {
                        unreachable!("a fixed candidate list handles above")
                    }
                    SubstringCandidates::Operation(_) => {
                        return Err(symbolic_set_error());
                    }
                };
                if !usable {
                    return Ok(true);
                }
                let (pattern, _permit) = LikePattern::parse_dynamic(needle, budget)?;
                let SubstringCandidates::Scalar(operand) = candidates else {
                    unreachable!("a fixed candidate list handles above")
                };
                let candidate = match operand {
                    StringOperand::Column(_) => right,
                    StringOperand::Literal(text) => Some(text.as_str()),
                    StringOperand::Metadata(_) => {
                        return Err(symbolic_metadata_error());
                    }
                };
                Ok(!match candidate.filter(|text| !text.is_empty()) {
                    Some(candidate) => pattern.matches(candidate, like)?,
                    None => false,
                })
            }
            StringPredicate::GroupedContains {
                negated,
                case_insensitive,
                value,
                groups,
            } => {
                let members = groups.get(left);
                let found = if *case_insensitive {
                    let mut found = false;
                    for candidate in members.iter() {
                        if case_equal(candidate, value, budget)? {
                            found = true;
                            break;
                        }
                    }
                    found
                } else {
                    members
                        .binary_search_by(|candidate| candidate.as_str().cmp(value.as_str()))
                        .is_ok()
                };
                Ok(found != *negated)
            }
            StringPredicate::GroupedContainsOperation { .. } => Err(symbolic_set_error()),
            // The engine's composite grouped scan evaluates
            // membership directly; a bound composite leaf never
            // reaches the single-column path.
            StringPredicate::CompositeGroupedContains { .. } => Err(composite_set_error()),
            // The record scan resolves every row's list up front;
            // the per-row `holds` path never sees these variants.
            StringPredicate::RowList { .. } | StringPredicate::RowPositionList { .. } => {
                Err(row_list_set_error())
            }
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct StringCheck {
    name: String,
    predicate: StringPredicate,
}

impl StringCheck {
    pub(crate) fn new(name: String, predicate: StringPredicate) -> Self {
        Self { name, predicate }
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn operand_column(&self) -> Option<&str> {
        match &self.predicate {
            StringPredicate::CaseInsensitive {
                operand: TextOperand::Column(name),
                ..
            }
            | StringPredicate::EqualLength {
                operand: LengthOperand::Column(name),
                ..
            }
            | StringPredicate::Prefix {
                operand: TextOperand::Column(name),
                ..
            }
            | StringPredicate::Suffix {
                operand: TextOperand::Column(name),
                ..
            }
            | StringPredicate::StringPart {
                operand: TextOperand::Column(name),
                ..
            }
            | StringPredicate::Contains {
                needle: ContainsNeedle::Column(name),
                ..
            }
            | StringPredicate::NotSubstringOf(SubstringCandidates::Scalar(
                StringOperand::Column(name),
            )) => Some(name),
            StringPredicate::RowList {
                value_column: Some(name),
                ..
            } => Some(name),
            StringPredicate::RowPositionList {
                value_column: Some(value_column),
                ..
            } => Some(value_column),
            _ => None,
        }
    }

    pub(crate) fn map_names<E>(
        &mut self,
        mut map: impl FnMut(String) -> Result<String, E>,
    ) -> Result<(), E> {
        self.name = map(std::mem::take(&mut self.name))?;
        match &mut self.predicate {
            StringPredicate::CaseInsensitive {
                operand: TextOperand::Column(name),
                ..
            }
            | StringPredicate::EqualLength {
                operand: LengthOperand::Column(name),
                ..
            }
            | StringPredicate::Prefix {
                operand: TextOperand::Column(name),
                ..
            }
            | StringPredicate::Suffix {
                operand: TextOperand::Column(name),
                ..
            }
            | StringPredicate::StringPart {
                operand: TextOperand::Column(name),
                ..
            }
            | StringPredicate::Contains {
                needle: ContainsNeedle::Column(name),
                ..
            }
            | StringPredicate::NotSubstringOf(SubstringCandidates::Scalar(
                StringOperand::Column(name),
            )) => {
                *name = map(std::mem::take(name))?;
            }
            StringPredicate::RowList {
                value_column: Some(name),
                ..
            } => {
                *name = map(std::mem::take(name))?;
            }
            StringPredicate::RowPositionList {
                value_column: Some(value_column),
                ..
            } => {
                *value_column = map(std::mem::take(value_column))?;
            }
            _ => {}
        }
        Ok(())
    }

    /// The `distinct` operation id of an unbound `is_not_substring_of`
    /// leaf — `None` once bound or for any other operand shape.
    pub(crate) fn set_id(&self) -> Option<&str> {
        match &self.predicate {
            StringPredicate::NotSubstringOf(SubstringCandidates::Operation(id)) => Some(id),
            _ => None,
        }
    }

    /// The named candidate input of a substring leaf.
    pub(crate) fn substring_candidate_column(&self) -> Option<&str> {
        match &self.predicate {
            StringPredicate::NotSubstringOf(SubstringCandidates::Scalar(
                StringOperand::Column(name),
            )) => Some(name),
            _ => None,
        }
    }

    /// Binds a named substring candidate input to a resolved list.
    pub(crate) fn bind_substring_candidates(&mut self, values: Arc<SortedList>) {
        debug_assert!(self.substring_candidate_column().is_some());
        self.predicate = StringPredicate::NotSubstringOf(SubstringCandidates::Values(values));
    }

    pub(crate) fn bind_set(&mut self, values: Arc<SortedList>) {
        if let StringPredicate::NotSubstringOf(candidates) = &mut self.predicate {
            if matches!(candidates, SubstringCandidates::Operation(_)) {
                *candidates = SubstringCandidates::Values(values);
            }
        }
    }

    /// Promotes a `$`-prefixed column operand of a metadata-capable
    /// predicate to its symbolic operation reference. Returns the
    /// referenced id when a promotion happened. `is_not_substring_of`
    /// is intentionally excluded: its operation form is the candidate
    /// set id, not a scalar text operand.
    pub(crate) fn promote_column_operation_ref(&mut self) -> Option<String> {
        fn promote_operand(operand: &mut TextOperand) -> Option<String> {
            let TextOperand::Column(name) = operand else {
                return None;
            };
            if !name.starts_with('$') {
                return None;
            }
            let id = std::mem::take(name);
            *operand = TextOperand::Metadata(id.clone());
            Some(id)
        }

        match &mut self.predicate {
            StringPredicate::Contains { needle, .. } => {
                if let ContainsNeedle::Column(name) = needle
                    && name.starts_with('$')
                {
                    let id = std::mem::take(name);
                    *needle = ContainsNeedle::Metadata(id.clone());
                    Some(id)
                } else {
                    None
                }
            }
            StringPredicate::CaseInsensitive { operand, .. }
            | StringPredicate::Prefix { operand, .. }
            | StringPredicate::Suffix { operand, .. }
            | StringPredicate::StringPart { operand, .. } => promote_operand(operand),
            _ => None,
        }
    }

    /// The operation id of an unbound metadata operand of a
    /// string-part, case-insensitive equality, prefix, or suffix leaf —
    /// `None` once bound or for any other operand shape.
    pub(crate) fn metadata_id(&self) -> Option<&str> {
        match &self.predicate {
            StringPredicate::StringPart {
                operand: TextOperand::Metadata(id),
                ..
            }
            | StringPredicate::CaseInsensitive {
                operand: TextOperand::Metadata(id),
                ..
            }
            | StringPredicate::Prefix {
                operand: TextOperand::Metadata(id),
                ..
            }
            | StringPredicate::Suffix {
                operand: TextOperand::Metadata(id),
                ..
            } => Some(id),
            StringPredicate::Contains {
                needle: ContainsNeedle::Metadata(id),
                ..
            } => Some(id),
            _ => None,
        }
    }

    /// Replaces the symbolic metadata operand with the evaluated
    /// text. A scalar containment needle compiles lazily on the first
    /// row whose left cell is non-empty.
    pub(crate) fn bind_metadata(&mut self, value: Arc<crate::operations::AggregateValue>) {
        if let StringPredicate::Contains {
            needle,
            case_insensitive,
            ..
        } = &mut self.predicate
            && matches!(needle, ContainsNeedle::Metadata(_))
        {
            let case_insensitive = *case_insensitive;
            *needle = if matches!(value.value(), crate::OutputValue::Text(text) if !text.is_empty())
            {
                ContainsNeedle::DeferredScalar(Arc::new(DeferredLikePattern::new(
                    value,
                    case_insensitive,
                )))
            } else {
                ContainsNeedle::Literal(None)
            };
            return;
        }
        if let StringPredicate::StringPart { operand, .. }
        | StringPredicate::CaseInsensitive { operand, .. }
        | StringPredicate::Prefix { operand, .. }
        | StringPredicate::Suffix { operand, .. } = &mut self.predicate
        {
            if matches!(operand, TextOperand::Metadata(_)) {
                *operand = TextOperand::Scalar(value);
            }
        }
    }

    /// Replaces the symbolic metadata operand with a column
    /// reference — a grouped text result projected beside each row,
    /// where the row's key selects its operand cell.
    pub(crate) fn bind_metadata_column(&mut self, column: String) {
        if let StringPredicate::Contains { needle, .. } = &mut self.predicate
            && matches!(needle, ContainsNeedle::Metadata(_))
        {
            *needle = ContainsNeedle::Column(column);
            return;
        }
        if let StringPredicate::StringPart { operand, .. }
        | StringPredicate::CaseInsensitive { operand, .. }
        | StringPredicate::Prefix { operand, .. }
        | StringPredicate::Suffix { operand, .. } = &mut self.predicate
        {
            if matches!(operand, TextOperand::Metadata(_)) {
                *operand = TextOperand::Column(column);
            }
        }
    }

    /// Every symbolic `$id` the unbound leaf references — the
    /// `distinct` set of a substring leaf, the grouped set id carried
    /// as the leaf's `name`, and each `extract_metadata`/`domain_label`
    /// operand. Bound leaves report nothing.
    #[allow(dead_code)] // the leaf's complete symbolic-id inventory
    pub(crate) fn operation_ids(&self) -> Vec<&str> {
        fn operand_id(operand: &TextOperand) -> Option<&str> {
            match operand {
                TextOperand::Metadata(id) => Some(id.as_str()),
                _ => None,
            }
        }
        let mut ids = Vec::new();
        if let Some(id) = self.set_id() {
            ids.push(id);
        }
        if let Some(id) = self.grouped_set_id() {
            ids.push(id);
        }
        match &self.predicate {
            StringPredicate::CaseInsensitive { operand, .. }
            | StringPredicate::Prefix { operand, .. }
            | StringPredicate::Suffix { operand, .. }
            | StringPredicate::StringPart { operand, .. } => {
                if let Some(id) = operand_id(operand) {
                    ids.push(id);
                }
            }
            StringPredicate::Contains {
                needle: ContainsNeedle::Metadata(id),
                ..
            } => ids.push(id),
            _ => {}
        }
        ids
    }

    /// The grouped `distinct` operation id of an unbound grouped
    /// containment leaf — the symbolic leaf carries the id as its
    /// `name`, `None` once bound or for any other predicate.
    pub(crate) fn grouped_set_id(&self) -> Option<&str> {
        matches!(
            self.predicate,
            StringPredicate::GroupedContainsOperation { .. }
        )
        .then_some(self.name())
    }

    /// The `(negated, case_insensitive, value)` of an unbound grouped
    /// containment leaf, `None` once bound or for any other predicate.
    pub(crate) fn grouped_contains_parts(&self) -> Option<(bool, bool, &str)> {
        match &self.predicate {
            StringPredicate::GroupedContainsOperation {
                negated,
                case_insensitive,
                value,
            } => Some((*negated, *case_insensitive, value.as_str())),
            _ => None,
        }
    }

    pub(crate) fn composite_group_contains(
        keys: Arc<[String]>,
        groups: Arc<CompositeGroupedSet>,
        operand: StringOperand,
        negated: bool,
        case_insensitive: bool,
    ) -> Self {
        Self::new(
            keys[0].clone(),
            StringPredicate::CompositeGroupedContains {
                keys,
                negated,
                case_insensitive,
                operand,
                groups,
            },
        )
    }

    /// Binds a symbolic grouped containment leaf for a composite-key
    /// `distinct`: `name` becomes the first key column for
    /// diagnostics and the predicate carries the key tuple and the
    /// evaluated set for the engine's grouped scan.
    pub(crate) fn bind_composite_group_set(
        &mut self,
        keys: Arc<[String]>,
        groups: Arc<CompositeGroupedSet>,
    ) {
        if let StringPredicate::GroupedContainsOperation {
            negated,
            case_insensitive,
            value,
        } = &mut self.predicate
        {
            self.name = keys.first().cloned().unwrap_or_else(|| self.name.clone());
            self.predicate = StringPredicate::CompositeGroupedContains {
                keys,
                negated: *negated,
                case_insensitive: *case_insensitive,
                operand: StringOperand::Literal(std::mem::take(value)),
                groups,
            };
        }
    }

    /// The `(keys, set, operand, negated, case_insensitive)` of a
    /// bound composite grouped containment leaf — `None` for any
    /// other predicate.
    pub(crate) fn composite_group_set(
        &self,
    ) -> Option<(&[String], &CompositeGroupedSet, &StringOperand, bool, bool)> {
        match &self.predicate {
            StringPredicate::CompositeGroupedContains {
                keys,
                negated,
                case_insensitive,
                operand,
                groups,
            } => Some((keys, groups, operand, *negated, *case_insensitive)),
            _ => None,
        }
    }

    /// Whether the leaf carries a fixed empty candidate list —
    /// admissible for a direct check, invalid inside a rule.
    pub(crate) fn has_empty_candidates(&self) -> bool {
        matches!(
            &self.predicate,
            StringPredicate::NotSubstringOf(SubstringCandidates::Values(list))
                if list.values().is_empty()
        )
    }

    pub(crate) fn validate_column(name: &str, data_type: &DataType) -> Result<(), EvaluationError> {
        match data_type {
            DataType::Utf8 | DataType::LargeUtf8 => Ok(()),
            other => Err(EvaluationError::IncompatibleTypes {
                reason: format!("string check column {name:?} declares unsupported type {other}"),
            }),
        }
    }

    /// The instance-aware column gate: a converted string-part leaf
    /// accepts the `type_insensitive` convertible types because its
    /// scan formats numeric cells, while every other leaf keeps the
    /// strict text contract of [`Self::validate_column`].
    pub(crate) fn validate_column_type(
        &self,
        name: &str,
        data_type: &DataType,
    ) -> Result<(), EvaluationError> {
        if matches!(
            self.predicate,
            StringPredicate::StringPart {
                conversion: Some(_),
                ..
            }
        ) {
            return crate::check::comparison::validate_convertible_types(data_type, data_type);
        }
        Self::validate_column(name, data_type)
    }

    /// Whether the scan reads cells through the conversion
    /// representation rather than raw text.
    fn converted_string_part(&self) -> bool {
        matches!(
            self.predicate,
            StringPredicate::StringPart {
                conversion: Some(_),
                ..
            }
        )
    }

    /// Validates the projected list column of an original-row
    /// positional list leaf. The child is `Utf8` — `split_by`'s exact
    /// projection type — and only the outer list is nullable.
    pub(crate) fn validate_list_column(
        name: &str,
        data_type: &DataType,
    ) -> Result<(), EvaluationError> {
        match data_type {
            DataType::List(field) if field.data_type() == &DataType::Utf8 => Ok(()),
            other => Err(EvaluationError::IncompatibleTypes {
                reason: format!(
                    "row-positional list column {name:?} declares unsupported type {other}"
                ),
            }),
        }
    }

    /// Whether the leaf reads a projected row-positional list column
    /// rather than a string column as its `name` input.
    pub(crate) fn is_row_position_list(&self) -> bool {
        matches!(self.predicate, StringPredicate::RowPositionList { .. })
    }

    pub(crate) fn codes(
        &self,
        left: &dyn Array,
        right: Option<&dyn Array>,
        budget: &Budget,
    ) -> Result<Vec<RowOutcome>, EvaluationError> {
        if self.set_id().is_some() || self.grouped_set_id().is_some() {
            return Err(symbolic_set_error());
        }
        if self.composite_group_set().is_some() {
            return Err(composite_set_error());
        }
        if let StringPredicate::RowPositionList { mode, value_column } = &self.predicate {
            let list = left.as_any().downcast_ref::<ListArray>().ok_or_else(|| {
                EvaluationError::IncompatibleTypes {
                    reason: format!(
                        "row-positional list column {:?} declares unsupported type {}",
                        self.name,
                        left.data_type()
                    ),
                }
            })?;
            let members = list
                .values()
                .as_any()
                .downcast_ref::<StringArray>()
                .ok_or_else(|| EvaluationError::Backend {
                    reason: format!(
                        "row-positional list column {:?} has an unexpected member array type",
                        self.name
                    ),
                })?;
            let right = value_column
                .as_deref()
                .map(|name| right_cells(right, name, list.len()))
                .transpose()?;
            let offsets = list.value_offsets();
            let mut codes = Vec::with_capacity(list.len());
            for row in 0..list.len() {
                if list.is_null(row) {
                    codes.push(RowOutcome::Skip);
                    continue;
                }
                let range = offsets[row] as usize..offsets[row + 1] as usize;
                let contains = |needle: &str| {
                    range
                        .clone()
                        .any(|index| !members.is_null(index) && members.value(index) == needle)
                };
                let contains_folded = |needle: &str| -> Result<bool, EvaluationError> {
                    for index in range.clone() {
                        if members.is_null(index) {
                            continue;
                        }
                        if case_equal(members.value(index), needle, budget)? {
                            return Ok(true);
                        }
                    }
                    Ok(false)
                };
                let fails = match mode {
                    RowListPredicate::NotContainedBy => {
                        let contained = right
                            .as_ref()
                            .and_then(|cells| cells.cell(row))
                            .is_some_and(|value| !value.is_empty() && contains(value));
                        !contained
                    }
                    RowListPredicate::ContainedBy => right
                        .as_ref()
                        .and_then(|cells| cells.cell(row))
                        .is_some_and(|value| !value.is_empty() && contains(value)),
                    RowListPredicate::Contains {
                        literal,
                        case_insensitive: false,
                    } => contains(literal),
                    RowListPredicate::Contains {
                        literal,
                        case_insensitive: true,
                    } => contains_folded(literal)?,
                    RowListPredicate::DoesNotContain {
                        literal,
                        case_insensitive: false,
                    } => !contains(literal),
                    RowListPredicate::DoesNotContain {
                        literal,
                        case_insensitive: true,
                    } => !contains_folded(literal)?,
                    RowListPredicate::Empty | RowListPredicate::NonEmpty => {
                        return Err(EvaluationError::InvalidDefinition {
                            reason:
                                "row-positional lists support only membership and containment modes"
                                    .to_string(),
                        });
                    }
                    RowListPredicate::NotSubstringOf => {
                        return Err(EvaluationError::InvalidDefinition {
                            reason: "row-positional lists do not support substring membership"
                                .to_string(),
                        });
                    }
                };
                codes.push(if fails {
                    RowOutcome::Fail
                } else {
                    RowOutcome::Pass
                });
            }
            return Ok(codes);
        }
        if self.converted_string_part() {
            return self.converted_string_part_codes(left, right, budget);
        }
        let left = StringCells::new(left, &self.name)?;
        let right = self
            .operand_column()
            .map(|name| right_cells(right, name, left.len()))
            .transpose()?;
        if let StringPredicate::RowList { mode, values, .. } = &self.predicate {
            let mut codes = Vec::with_capacity(left.len());
            for row in 0..left.len() {
                let list = values.get(left.cell(row));
                let fails = match mode {
                    RowListPredicate::Empty => list.is_empty(),
                    RowListPredicate::NonEmpty => !list.is_empty(),
                    RowListPredicate::NotContainedBy => right
                        .as_ref()
                        .and_then(|cells| cells.cell(row))
                        .is_none_or(|value| {
                            value.is_empty() || !list.iter().any(|item| item == value)
                        }),
                    RowListPredicate::ContainedBy => right
                        .as_ref()
                        .and_then(|cells| cells.cell(row))
                        .is_some_and(|value| {
                            !value.is_empty() && list.iter().any(|item| item == value)
                        }),
                    RowListPredicate::Contains {
                        literal,
                        case_insensitive: false,
                    } => list.iter().any(|item| item == literal),
                    RowListPredicate::Contains {
                        literal,
                        case_insensitive: true,
                    } => {
                        let mut found = false;
                        for item in list {
                            if case_equal(item, literal, budget)? {
                                found = true;
                                break;
                            }
                        }
                        found
                    }
                    RowListPredicate::DoesNotContain {
                        literal,
                        case_insensitive: false,
                    } => !list.iter().any(|item| item == literal),
                    RowListPredicate::DoesNotContain {
                        literal,
                        case_insensitive: true,
                    } => {
                        let mut found = false;
                        for item in list {
                            if case_equal(item, literal, budget)? {
                                found = true;
                                break;
                            }
                        }
                        !found
                    }
                    RowListPredicate::NotSubstringOf => {
                        let mut like = LIKE_STEP_LIMIT;
                        not_substring_of_list(
                            right.as_ref().and_then(|cells| cells.cell(row)),
                            list,
                            budget,
                            &mut like,
                        )?
                    }
                };
                codes.push(if fails {
                    RowOutcome::Fail
                } else {
                    RowOutcome::Pass
                });
            }
            return Ok(codes);
        }
        let mut codes = Vec::with_capacity(left.len());
        for row in 0..left.len() {
            let mut like = LIKE_STEP_LIMIT;
            let holds = self.predicate.holds(
                left.cell(row),
                right.as_ref().and_then(|cells| cells.cell(row)),
                budget,
                &mut like,
            )?;
            codes.push(if holds {
                RowOutcome::Fail
            } else {
                RowOutcome::Pass
            });
        }
        Ok(codes)
    }
}

impl StringCheck {
    /// Scans a converted string-part leaf: both sides read through the
    /// conversion representation — numeric cells format to their text
    /// spelling — and the capture comparison runs in `holds`. Numeric
    /// formatting reuses one bounded scratch buffer per side.
    fn converted_string_part_codes(
        &self,
        left: &dyn Array,
        right: Option<&dyn Array>,
        budget: &Budget,
    ) -> Result<Vec<RowOutcome>, EvaluationError> {
        use crate::check::comparison::ConvertedCells;
        let left_cells = ConvertedCells::new(left)?;
        let rows = arrow_array::Array::len(left);
        let right_cells = match self.operand_column() {
            Some(name) => {
                let array = right.ok_or_else(|| EvaluationError::Backend {
                    reason: format!("string check operand column {name:?} has no array"),
                })?;
                Some(ConvertedCells::new(array)?)
            }
            None => None,
        };
        let _scratch = (left_cells.numeric() || right_cells.as_ref().is_some_and(|c| c.numeric()))
            .then(|| budget.reserve_working(2 * 384))
            .transpose()?;
        let mut left_scratch = String::new();
        let mut right_scratch = String::new();
        let mut codes = Vec::with_capacity(rows);
        for row in 0..rows {
            let left_text = left_cells.cell(row, &mut left_scratch);
            let right_text = right_cells
                .as_ref()
                .and_then(|cells| cells.cell(row, &mut right_scratch));
            let mut like = LIKE_STEP_LIMIT;
            let holds = self.predicate.holds(
                left_text.as_deref(),
                right_text.as_deref(),
                budget,
                &mut like,
            )?;
            codes.push(if holds {
                RowOutcome::Fail
            } else {
                RowOutcome::Pass
            });
        }
        Ok(codes)
    }
}

enum StringCells<'a> {
    Utf8(&'a StringArray),
    LargeUtf8(&'a LargeStringArray),
}

impl<'a> StringCells<'a> {
    fn new(array: &'a dyn Array, name: &str) -> Result<Self, EvaluationError> {
        match array.data_type() {
            DataType::Utf8 => Ok(Self::Utf8(
                array
                    .as_any()
                    .downcast_ref::<StringArray>()
                    .ok_or_else(|| EvaluationError::Backend {
                        reason: format!(
                            "string check column {name:?} has an unexpected array type"
                        ),
                    })?,
            )),
            DataType::LargeUtf8 => Ok(Self::LargeUtf8(
                array
                    .as_any()
                    .downcast_ref::<LargeStringArray>()
                    .ok_or_else(|| EvaluationError::Backend {
                        reason: format!(
                            "string check column {name:?} has an unexpected array type"
                        ),
                    })?,
            )),
            other => Err(EvaluationError::IncompatibleTypes {
                reason: format!("string check column {name:?} declares unsupported type {other}"),
            }),
        }
    }

    fn len(&self) -> usize {
        match self {
            StringCells::Utf8(array) => array.len(),
            StringCells::LargeUtf8(array) => array.len(),
        }
    }

    fn cell(&self, row: usize) -> Option<&'a str> {
        match self {
            StringCells::Utf8(array) => (!array.is_null(row)).then(|| array.value(row)),
            StringCells::LargeUtf8(array) => (!array.is_null(row)).then(|| array.value(row)),
        }
    }
}

fn right_cells<'a>(
    right: Option<&'a dyn Array>,
    name: &str,
    rows: usize,
) -> Result<StringCells<'a>, EvaluationError> {
    let cells = StringCells::new(
        right.ok_or_else(|| EvaluationError::Backend {
            reason: format!("string operand {name:?} has no bound column"),
        })?,
        name,
    )?;
    if cells.len() != rows {
        return Err(EvaluationError::RowAlignment {
            reason: format!(
                "string operand {name:?} has {} rows, expected {rows}",
                cells.len()
            ),
        });
    }
    Ok(cells)
}

/// An `is_not_substring_of` leaf whose `distinct` operand was never
/// bound — symbolic leaves evaluate only inside a rule.
fn symbolic_set_error() -> EvaluationError {
    EvaluationError::InvalidDefinition {
        reason: "an operation set leaf is symbolic and binds only within a rule".to_string(),
    }
}

/// A `does_not_equal_string_part` leaf whose `extract_metadata`
/// operand was never bound — symbolic operands evaluate only inside
/// a rule.
fn symbolic_metadata_error() -> EvaluationError {
    EvaluationError::InvalidDefinition {
        reason: "a metadata operand is symbolic and binds only within a rule".to_string(),
    }
}

/// A bound composite grouped containment leaf reaching the
/// single-column path — the engine's grouped scan owns it.
fn composite_set_error() -> EvaluationError {
    EvaluationError::InvalidDefinition {
        reason: "a composite grouped set leaf evaluates only through the grouped scan".to_string(),
    }
}

/// A bound row-keyed list leaf reaching the single-column `holds`
/// path — the record scan owns it.
fn row_list_set_error() -> EvaluationError {
    EvaluationError::InvalidDefinition {
        reason: "a row-keyed list leaf evaluates only in a record plan".to_owned(),
    }
}

/// `is_not_substring_of` membership over a candidate list: `true`
/// — the finding condition — when the needle is null or empty,
/// when no non-empty candidate exists, or when the needle, compiled
/// as a LIKE pattern, matches no non-empty candidate.
fn not_substring_of_list(
    needle: Option<&str>,
    candidates: &[String],
    budget: &Budget,
    like: &mut usize,
) -> Result<bool, EvaluationError> {
    let Some(needle) = needle.filter(|text| !text.is_empty()) else {
        return Ok(true);
    };
    if !candidates.iter().any(|text| !text.is_empty()) {
        return Ok(true);
    }
    let (pattern, _permit) = LikePattern::parse_dynamic(needle, budget)?;
    for candidate in candidates {
        if !candidate.is_empty() && pattern.matches(candidate, like)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn length(text: &str) -> u64 {
    text.chars().count() as u64
}

/// The first `width` Unicode scalar values of `text` — the whole
/// string when it is shorter.
pub(crate) fn prefix(text: &str, width: usize) -> &str {
    text.char_indices()
        .nth(width)
        .map_or(text, |(end, _)| &text[..end])
}

/// The last `width` Unicode scalar values of `text` — the whole
/// string when it is shorter.
pub(crate) fn suffix(text: &str, width: usize) -> &str {
    let count = text.chars().count();
    let skip = count.saturating_sub(width);
    text.char_indices()
        .nth(skip)
        .map_or(text, |(start, _)| &text[start..])
}

/// The positive width the prefix/suffix operators require; `0` is a
/// definition error.
pub(crate) fn positive_width(width: usize) -> Result<usize, EvaluationError> {
    if width == 0 {
        Err(EvaluationError::InvalidDefinition {
            reason: "the width must be a positive integer".to_string(),
        })
    } else {
        Ok(width)
    }
}

/// Conservative byte bound for a temporary `str::to_lowercase`
/// buffer, capped at `isize::MAX` so the reservation stays
/// representable.
pub(crate) fn lowercase_bytes(len: usize) -> Result<usize, EvaluationError> {
    len.checked_mul(16)
        .filter(|bytes| *bytes <= isize::MAX as usize)
        .ok_or_else(|| EvaluationError::CapacityExceeded {
            resource: CapacityResource::WorkingSet,
            needed: usize::MAX,
            limit: usize::MAX,
        })
}

pub(crate) fn case_equal(
    left: &str,
    right: &str,
    budget: &Budget,
) -> Result<bool, EvaluationError> {
    if left.is_ascii() && right.is_ascii() {
        return Ok(left.eq_ignore_ascii_case(right));
    }
    let len =
        left.len()
            .checked_add(right.len())
            .ok_or_else(|| EvaluationError::CapacityExceeded {
                resource: CapacityResource::WorkingSet,
                needed: usize::MAX,
                limit: usize::MAX,
            })?;
    let permit = budget.reserve_working(lowercase_bytes(len)?)?;
    let equal = left.to_lowercase() == right.to_lowercase();
    drop(permit);
    Ok(equal)
}

#[cfg(test)]
#[path = "string_checks_tests.rs"]
mod tests;
