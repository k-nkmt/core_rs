//! Membership plan nodes: whole-cell and affix `*_contained_by` leaves
//! over string and string-element list columns.
//!
//! The literal list is sorted/deduplicated once at construction so lookup
//! is a binary search; null/empty cells pass positive leaves and fail
//! negative ones. Leaves produce typed [`RowOutcome`] codes the engine
//! stages as an `Int64` column for Boolean composition.

use crate::check::string_checks::{lowercase_bytes, prefix};
use crate::core::budget::{Budget, WorkingPermit};
use crate::core::error::{CapacityResource, EvaluationError};
use crate::core::outcome::RowOutcome;
use crate::operations::DISTINCT_ENTRY_OVERHEAD_BYTES;
use crate::operations::DistinctValues;
use arrow_array::{Array, LargeListArray, LargeStringArray, ListArray, StringArray};
use arrow_schema::DataType;
use std::cmp::Ordering;
use std::sync::Arc;

/// Which edge of a cell an affix-membership operator compares: the
/// first or last `width` Unicode scalar values — the whole string
/// when shorter. Callers validate a positive width.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Affix {
    /// The `width`-scalar prefix of the cell.
    Prefix(usize),
    /// The `width`-scalar suffix of the cell.
    Suffix(usize),
}

impl Affix {
    /// The `width`-scalar edge of `text` — the whole string when it
    /// is shorter than the width.
    fn select(self, text: &str) -> &str {
        match self {
            Self::Prefix(width) => prefix(text, width),
            Self::Suffix(width) => text
                .char_indices()
                .rev()
                .nth(width - 1)
                .map_or(text, |(start, _)| &text[start..]),
        }
    }
}

/// The case folding a membership comparator applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaseFold {
    /// Byte-exact comparison.
    Sensitive,
    /// ASCII-only folding — the whole-cell `_case_insensitive`
    /// membership operators.
    Ascii,
    /// Unicode-aware folding — the affix `_case_insensitive`
    /// operators, which lowercase the whole cell before cutting.
    Unicode,
}

/// How a membership leaf compares each cell against its list: the
/// whole cell — the adopted `is_*_contained_by` family — or one
/// affix cut by a character width — the
/// `prefix`/`suffix_is_not_contained_by` family.
#[derive(Debug, Clone, Copy)]
pub(crate) enum MembershipMode {
    /// Whole-cell membership; `negated` is `is_not_contained_by`'s
    /// complement polarity.
    Whole {
        negated: bool,
        case_insensitive: bool,
    },
    /// Affix membership; `affix` names the edge and its width and
    /// `negated` is the `is_not_contained_by` complement polarity.
    Affix {
        affix: Affix,
        negated: bool,
        case_insensitive: bool,
    },
    /// Whole-cell membership for a set-left
    /// `contains`/`does_not_contain` leaf — `negated` is
    /// `does_not_contain`'s polarity. Null never equals, so a null
    /// cell contains nothing and `""` is an ordinary member.
    /// `case_insensitive` compares under Unicode lowercase folding.
    CollectionContains {
        negated: bool,
        case_insensitive: bool,
    },
}

impl MembershipMode {
    /// The folding a leaf in this mode needs its list sorted under.
    pub(crate) fn fold(self) -> CaseFold {
        match self {
            Self::Whole {
                case_insensitive: true,
                ..
            } => CaseFold::Ascii,
            Self::Affix {
                case_insensitive: true,
                ..
            }
            | Self::CollectionContains {
                case_insensitive: true,
                ..
            } => CaseFold::Unicode,
            _ => CaseFold::Sensitive,
        }
    }
}

/// A fixed literal list sorted and deduplicated under one comparator,
/// shared by every membership leaf referencing it. `permit` carries a
/// working reservation over from an aggregation — held, never read —
/// and releases when the last shared list drops.
#[derive(Debug)]
pub(crate) struct SortedList {
    /// Literals sorted and deduplicated under `fold`'s comparator —
    /// already lowered text when `fold` folds.
    values: Vec<String>,
    /// The comparator the values are sorted under; a leaf's mode
    /// fold must match so its binary search uses the same ordering.
    fold: CaseFold,
    /// Working reservation carried over from a `distinct`
    /// aggregation or a folded copy; `None` for fixed YAML lists.
    _permit: Option<WorkingPermit>,
}

impl SortedList {
    /// `values` is sorted and deduplicated in place under `fold`'s
    /// comparator — lowered once up front when `fold` is `Unicode`,
    /// so order and duplicates in the input never affect the
    /// outcome.
    pub(crate) fn new(
        mut values: Vec<String>,
        fold: CaseFold,
        permit: Option<WorkingPermit>,
    ) -> Self {
        if fold == CaseFold::Unicode {
            for value in &mut values {
                *value = value.to_lowercase();
            }
        }
        values.sort_unstable_by(|a, b| comparator(fold, a, b));
        values.dedup_by(|a, b| comparator(fold, a, b) == Ordering::Equal);
        Self {
            values,
            fold,
            _permit: permit,
        }
    }

    /// Takes an already sorted, deduplicated list without re-sorting:
    /// a `distinct` result for `Sensitive`, or a folded copy
    /// deduplicated under the folded byte order for `Ascii` and
    /// `Unicode`.
    pub(crate) fn presorted(
        values: Vec<String>,
        fold: CaseFold,
        permit: Option<WorkingPermit>,
    ) -> Self {
        Self {
            values,
            fold,
            _permit: permit,
        }
    }

    /// A folded copy of `values` — each entry lowered under `fold`
    /// (Unicode expansion for `Unicode`, ASCII for `Ascii`), sorted
    /// and deduplicated — reserved before allocation with the same
    /// per-entry accounting as `distinct`. Only called for
    /// `Ascii`/`Unicode`.
    pub(crate) fn folded(
        values: &[String],
        fold: CaseFold,
        budget: &Budget,
    ) -> Result<Arc<Self>, EvaluationError> {
        // Folding never lengthens ASCII-folded text and dedup only
        // shrinks the list; Unicode expansion is bounded per entry
        // by `lowercase_bytes`.
        let bytes = values.iter().try_fold(0usize, |total, value| {
            let len = if fold == CaseFold::Unicode {
                lowercase_bytes(value.len())?
            } else {
                value.len()
            };
            total
                .checked_add(len)
                .and_then(|total| total.checked_add(DISTINCT_ENTRY_OVERHEAD_BYTES))
                .ok_or_else(|| EvaluationError::CapacityExceeded {
                    resource: CapacityResource::WorkingSet,
                    needed: usize::MAX,
                    limit: usize::MAX,
                })
        })?;
        let permit = budget.reserve_working(bytes)?;
        let mut folded: Vec<String> = values
            .iter()
            .map(|value| {
                if fold == CaseFold::Unicode {
                    value.to_lowercase()
                } else {
                    value.to_ascii_lowercase()
                }
            })
            .collect();
        folded.sort_unstable();
        folded.dedup();
        Ok(Arc::new(Self::presorted(folded, fold, Some(permit))))
    }

    /// The sorted member list — for leaves that iterate the values
    /// rather than binary-search them.
    pub(crate) fn values(&self) -> &[String] {
        &self.values
    }

    /// Whether `cell` equals some list element under the list's
    /// comparator. The list is sorted under the same comparator, so
    /// membership is a binary search.
    pub(crate) fn contains(&self, cell: &str) -> bool {
        self.values
            .binary_search_by(|value| comparator(self.fold, value, cell))
            .is_ok()
    }
}

/// A membership leaf: the named column's cells tested against a shared
/// literal list.
#[derive(Debug)]
pub(crate) struct Membership {
    name: String,
    /// The shared sorted text list — its comparator's fold must
    /// equal `mode`'s fold — or the typed members of a numeric
    /// `distinct`.
    list: MembershipList,
    /// Whole-cell or affix membership, carrying the leaf's polarity
    /// and folding.
    mode: MembershipMode,
    /// Whether the list comes from a computed `distinct` result rather
    /// than a fixed literal list — a computed leaf admits the empty
    /// set while a fixed list is rejected empty at definition time.
    computed: bool,
}

/// The list a membership leaf tests cells against: a shared text
/// list sorted under the leaf's fold, or the typed members of an
/// `Int64`/`Float64` `distinct` result.
#[derive(Debug, Clone)]
pub(crate) enum MembershipList {
    Text(Arc<SortedList>),
    Numeric(Arc<crate::operations::NumericDistinctValues>),
}

impl Membership {
    /// `values` is sorted and deduplicated in place under the leaf's
    /// comparator, so order and duplicates in the input never affect
    /// the outcome. The YAML loader rejects empty fixed lists; an
    /// empty list — an aggregated empty `distinct` set — makes
    /// `is_contained_by` pass every row and `is_not_contained_by` fail
    /// every cell.
    pub(crate) fn new(name: String, values: Vec<String>, mode: MembershipMode) -> Self {
        Self {
            name,
            list: MembershipList::Text(Arc::new(SortedList::new(values, mode.fold(), None))),
            mode,
            computed: false,
        }
    }

    /// A membership leaf over a text `distinct` result: whole-cell
    /// case-sensitive membership, `negated` carrying the leaf's
    /// polarity. The set is re-sorted and deduplicated under the
    /// leaf's comparator and its working reservation moves into the
    /// shared list, living exactly as long as the plan node.
    pub(crate) fn from_distinct(name: String, values: DistinctValues, negated: bool) -> Self {
        let (values, permit) = values.into_parts();
        let mode = MembershipMode::Whole {
            negated,
            case_insensitive: false,
        };
        Self {
            name,
            list: MembershipList::Text(Arc::new(SortedList::new(
                values,
                mode.fold(),
                Some(permit),
            ))),
            mode,
            computed: true,
        }
    }

    /// A membership leaf over a shared, already-sorted list. The
    /// leaf's mode fold must match the list's comparator so the
    /// binary search order is the one the list was sorted under.
    /// Shared lists come from evaluated sets, so the leaf is computed.
    pub(crate) fn shared(name: String, list: Arc<SortedList>, mode: MembershipMode) -> Self {
        debug_assert_eq!(list.fold, mode.fold());
        Self {
            name,
            list: MembershipList::Text(list),
            mode,
            computed: true,
        }
    }

    /// A membership leaf over a numeric `distinct` result — only a
    /// whole-cell case-sensitive leaf binds one. The set's working
    /// reservation moves into the shared `Arc` and lives exactly as
    /// long as the plan node.
    pub(crate) fn shared_numeric(
        name: String,
        set: Arc<crate::operations::NumericDistinctValues>,
        mode: MembershipMode,
    ) -> Self {
        debug_assert!(matches!(
            mode,
            MembershipMode::Whole {
                case_insensitive: false,
                ..
            }
        ));
        Self {
            name,
            list: MembershipList::Numeric(set),
            mode,
            computed: true,
        }
    }

    /// The declared column name the leaf tests.
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// The same leaf under another column name, sharing the sorted
    /// list.
    pub(crate) fn with_name(&self, name: String) -> Self {
        Self {
            name,
            list: self.list.clone(),
            mode: self.mode,
            computed: self.computed,
        }
    }

    /// Whether the leaf's set is a computed `distinct` result rather
    /// than a fixed literal list — a computed leaf admits the empty
    /// set where a fixed empty list is an invalid definition.
    pub(crate) fn is_computed(&self) -> bool {
        self.computed
    }

    /// The membership mode — polarity, folding, and whole-cell/affix
    /// shape — the leaf was constructed with.
    pub(crate) fn mode(&self) -> MembershipMode {
        self.mode
    }

    /// The shared list or typed numeric members the leaf tests
    /// against, preserved without decomposing numeric values through
    /// text.
    pub(crate) fn list(&self) -> &MembershipList {
        &self.list
    }

    /// Whether the list is empty: `is_contained_by` then passes every
    /// row and `is_not_contained_by` fails every cell.
    pub(crate) fn is_empty(&self) -> bool {
        match &self.list {
            MembershipList::Text(list) => list.values.is_empty(),
            MembershipList::Numeric(set) => set.is_empty(),
        }
    }

    /// Binds the leaf against resolved table metadata, returning the
    /// physical column index to scan. Unlike presence leaves a missing
    /// column is an error. Text leaves scan `Utf8`/`LargeUtf8` scalar
    /// columns and, for whole-cell membership, `List`/`LargeList`
    /// columns with string children; numeric leaves require a numeric
    /// column compatible with their typed distinct set.
    pub(crate) fn bind(
        &self,
        index: Option<usize>,
        field_types: &[DataType],
    ) -> Result<usize, EvaluationError> {
        let index = index.ok_or_else(|| EvaluationError::UnknownColumn {
            name: self.name.clone(),
        })?;
        let data_type = &field_types[index];
        if let MembershipList::Numeric(set) = &self.list {
            let decimal_set = matches!(
                set.values(),
                crate::operations::NumericDistinctMembers::Decimal128(_, _)
            );
            let float_set = matches!(
                set.values(),
                crate::operations::NumericDistinctMembers::Float32(_)
                    | crate::operations::NumericDistinctMembers::Float64(_)
            );
            let compatible = match data_type {
                DataType::Int64 => true,
                DataType::Float32 | DataType::Float64 => !decimal_set,
                DataType::Decimal128(_, _) => {
                    crate::core::decimal::supported_decimal128(data_type) && !float_set
                }
                _ => false,
            };
            return if compatible {
                Ok(index)
            } else {
                Err(EvaluationError::IncompatibleTypes {
                    reason: format!(
                        "membership column {:?} declares unsupported type {data_type}",
                        self.name
                    ),
                })
            };
        }
        match (self.mode, data_type) {
            (MembershipMode::Whole { .. }, DataType::List(child) | DataType::LargeList(child))
                if matches!(child.data_type(), DataType::Utf8 | DataType::LargeUtf8) =>
            {
                Ok(index)
            }
            (_, DataType::Utf8 | DataType::LargeUtf8) => Ok(index),
            (_, other) => Err(EvaluationError::IncompatibleTypes {
                reason: format!(
                    "membership column {:?} declares unsupported type {other}",
                    self.name
                ),
            }),
        }
    }

    /// Decodes one borrowed source array into per-row outcome codes.
    /// Only called for columns whose declared type was validated
    /// during `bind`; the defensive fallback still rejects a
    /// mismatched array. Null and empty cells pass a positive
    /// whole-cell leaf and fail a negative whole-cell or affix leaf.
    pub(crate) fn codes(
        &self,
        array: &dyn Array,
        budget: &Budget,
    ) -> Result<Vec<RowOutcome>, EvaluationError> {
        if let MembershipList::Numeric(set) = &self.list {
            let MembershipMode::Whole { negated, .. } = self.mode else {
                unreachable!("a numeric membership binds only a whole-cell leaf")
            };
            let mut codes = Vec::with_capacity(array.len());
            for row in 0..array.len() {
                // A missing cell — null or NaN — is not a member:
                // positive containment passes it and negative containment
                // fails it.
                let pass = match crate::check::table_checks::cell_at(array, row, false)? {
                    crate::check::table_checks::Cell::Missing => !negated,
                    cell => set.contains(cell) == negated,
                };
                codes.push(if pass {
                    RowOutcome::Pass
                } else {
                    RowOutcome::Fail
                });
            }
            return Ok(codes);
        }
        let name = self.name.as_str();
        macro_rules! scan {
            ($array_ty:ty) => {{
                let typed = array.as_any().downcast_ref::<$array_ty>().ok_or_else(|| {
                    EvaluationError::Backend {
                        reason: format!("membership column {name:?} has an unexpected array type"),
                    }
                })?;
                let mut codes = Vec::with_capacity(typed.len());
                for row in 0..typed.len() {
                    let pass =
                        self.passes((!typed.is_null(row)).then(|| typed.value(row)), budget)?;
                    codes.push(if pass {
                        RowOutcome::Pass
                    } else {
                        RowOutcome::Fail
                    });
                }
                Ok(codes)
            }};
        }
        macro_rules! scan_list {
            ($list_ty:ty, $child_ty:ty) => {{
                let typed = array.as_any().downcast_ref::<$list_ty>().ok_or_else(|| {
                    EvaluationError::Backend {
                        reason: format!("membership column {name:?} has an unexpected array type"),
                    }
                })?;
                let values = typed
                    .values()
                    .as_any()
                    .downcast_ref::<$child_ty>()
                    .ok_or_else(|| EvaluationError::Backend {
                        reason: format!("membership column {name:?} has an unexpected child type"),
                    })?;
                let offsets = typed.value_offsets();
                let MembershipMode::Whole { negated, .. } = self.mode else {
                    return Err(EvaluationError::IncompatibleTypes {
                        reason: format!(
                            "membership column {:?} declares a list type incompatible with this operator",
                            self.name
                        ),
                    });
                };
                let mut codes = Vec::with_capacity(typed.len());
                for row in 0..typed.len() {
                    let mut offending_member = false;
                    if !typed.is_null(row) {
                        for index in offsets[row] as usize..offsets[row + 1] as usize {
                            if values.is_null(index) || values.value(index).is_empty() {
                                continue;
                            }
                            let contained = self.contains(values.value(index));
                            offending_member |= if negated { !contained } else { contained };
                        }
                    }
                    codes.push(if offending_member {
                        RowOutcome::Fail
                    } else {
                        RowOutcome::Pass
                    });
                }
                Ok(codes)
            }};
        }
        match array.data_type() {
            DataType::Utf8 => scan!(StringArray),
            DataType::LargeUtf8 => scan!(LargeStringArray),
            DataType::List(child) if child.data_type() == &DataType::Utf8 => {
                scan_list!(ListArray, StringArray)
            }
            DataType::List(child) if child.data_type() == &DataType::LargeUtf8 => {
                scan_list!(ListArray, LargeStringArray)
            }
            DataType::LargeList(child) if child.data_type() == &DataType::Utf8 => {
                scan_list!(LargeListArray, StringArray)
            }
            DataType::LargeList(child) if child.data_type() == &DataType::LargeUtf8 => {
                scan_list!(LargeListArray, LargeStringArray)
            }
            other => Err(EvaluationError::UnsupportedType {
                data_type: other.clone(),
            }),
        }
    }

    /// Whether `cell` passes the leaf's membership test. A null or
    /// empty cell passes a positive whole-cell or affix leaf and
    /// fails a negative whole-cell or affix leaf. A
    /// case-insensitive affix leaf lowercases the whole cell first,
    /// so the cut follows the fold (U+0130 lowercases to two scalars)
    /// and the list is the pre-lowered copy; nothing is trimmed or
    /// normalized.
    fn passes(&self, cell: Option<&str>, budget: &Budget) -> Result<bool, EvaluationError> {
        // A set-left leaf tests every cell — `""` is an ordinary
        // member and a null cell simply is not one.
        if let MembershipMode::CollectionContains {
            negated,
            case_insensitive,
        } = self.mode
        {
            let found = match cell {
                Some(text) if case_insensitive => {
                    if self.is_empty() {
                        false
                    } else {
                        let _permit = budget.reserve_working(lowercase_bytes(text.len())?)?;
                        self.contains(&text.to_lowercase())
                    }
                }
                Some(text) => self.contains(text),
                None => false,
            };
            return Ok(found == negated);
        }
        let Some(text) = cell.filter(|text| !text.is_empty()) else {
            return Ok(match self.mode {
                MembershipMode::Whole { negated, .. } | MembershipMode::Affix { negated, .. } => {
                    !negated
                }
                MembershipMode::CollectionContains { .. } => {
                    unreachable!("a set-left leaf returns before the null/empty filter")
                }
            });
        };
        match self.mode {
            MembershipMode::Whole { negated, .. } => Ok(self.contains(text) == negated),
            MembershipMode::Affix {
                affix,
                negated,
                case_insensitive: false,
            } => Ok(self.contains(affix.select(text)) == negated),
            MembershipMode::Affix {
                affix,
                negated,
                case_insensitive: true,
            } => {
                if self.is_empty() {
                    return Ok(!negated);
                }
                let _permit = budget.reserve_working(lowercase_bytes(text.len())?)?;
                let text = text.to_lowercase();
                Ok(self.contains(affix.select(&text)) == negated)
            }
            MembershipMode::CollectionContains { .. } => {
                unreachable!("a set-left leaf returns before the null/empty filter")
            }
        }
    }

    /// Whether `cell` equals some list element under the shared
    /// list's comparator.
    fn contains(&self, cell: &str) -> bool {
        let MembershipList::Text(list) = &self.list else {
            unreachable!("text comparison requires a text list")
        };
        list.contains(cell)
    }
}

/// The leaf ordering: byte-wise for sensitive and already-lowered
/// lists, ASCII case-folded byte-wise for the whole-cell
/// case-insensitive variants. Non-ASCII bytes and whitespace compare
/// as-is; nothing is trimmed or normalized.
fn comparator(fold: CaseFold, a: &str, b: &str) -> Ordering {
    if fold == CaseFold::Ascii {
        a.bytes()
            .map(|byte| byte.to_ascii_lowercase())
            .cmp(b.bytes().map(|byte| byte.to_ascii_lowercase()))
    } else {
        a.cmp(b)
    }
}

#[cfg(test)]
#[path = "membership_tests.rs"]
mod tests;
