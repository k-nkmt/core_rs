//! Public plan types: columns, operands, and composable boolean plans.

use crate::check::adjacent_rows::AdjacentRows;
use crate::check::boolean::{BooleanKind, BooleanPlan};
use crate::check::comparison::{Comparison, EqualityConversion, Operator};
use crate::check::date::{
    DateCheck, DateComponent, DateOperand, DateValidity, ParsedDate, ParsedDateOperand,
};
use crate::check::enumerated_columns::{EnumeratedCheck, EnumeratedPredicate};
use crate::check::membership::{Affix, CaseFold, Membership, MembershipMode, SortedList};
use crate::check::order_checks::{OrderCheck, OrderMode, SortKey};
use crate::check::presence::{Presence, PresenceOperator};
use crate::check::regex::{Pattern, PatternError, RegexMatch, Target};
use crate::check::string_checks::{
    LengthOperand, StringCheck, StringOperand, StringPredicate, SubstringCandidates, positive_width,
};
use crate::check::table_checks::{
    TableCheck, TableOperator, TableSetCheck, TableSetOperand, TableSetOperator, WholeTableCheck,
};
use crate::core::error::EvaluationError;
use crate::core::name::expand_name;
use crate::core::outcome::RowOutcome;
use crate::operations::GroupedDistinctValues;
use crate::operations::TypedDistinctValues;
use crate::reference::external_dictionary::{
    DictionaryCheck, LookupOptions, MeddraVersionCheck, MeddraVersionOperand,
};
use arrow_array::{Array, ArrayRef, Datum, Scalar};
use arrow_schema::DataType;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Maximum number of Boolean (`all`/`any`/`not`) nodes allowed on any
/// root-to-leaf path of a plan. Comparisons count as zero; each Boolean
/// node adds one.
const MAX_BOOLEAN_DEPTH: usize = 32;

/// A column reference used as a comparison target.
///
/// `Name` resolves against the schema of the record batches passed to
/// [`crate::Plan::collect`] at collection time. `Chunks` supplies the
/// column directly as typed Arrow arrays; every chunk in one column must
/// declare the same Arrow data type.
#[derive(Debug, Clone)]
pub enum Column {
    /// A column name resolved lazily against the input table schema.
    Name(String),
    /// A standalone column given as one or more typed Arrow chunks.
    /// Chunks are never concatenated; evaluation aligns them by logical
    /// row position.
    Chunks(Vec<ArrayRef>),
}

/// The right-hand side of a comparison: either another column or one
/// typed scalar value.
#[derive(Debug, Clone)]
pub enum Operand {
    /// A column compared positionally with the left column.
    Column(Column),
    /// A single typed scalar value broadcast against every row. The
    /// wrapped array must have length exactly one; a typed null is
    /// allowed and treated as an absent value.
    Scalar(Scalar<ArrayRef>),
}

/// A lazily bound comparison or boolean plan.
///
/// Plans are cheap to clone (the node is `Arc`-backed) and may be
/// composed with [`Plan::all`], [`Plan::any`], and [`Plan::not`]. Column
/// names are only resolved when [`Plan::collect`] runs, so the same plan
/// can be evaluated against different tables.
#[derive(Clone)]
pub struct Plan {
    node: Option<Arc<PlanNode>>,
}

/// Why a standalone plan cannot expand its authored column names:
/// either a domain-prefixed name lacks the table domain, or a leaf
/// still references a symbolic rule operation result.
#[derive(Debug)]
pub(crate) enum DomainNameError {
    /// A `--`-prefixed column reference with no domain to expand it.
    MissingDomain(String),
    /// A leaf references a symbolic set result.
    SymbolicSet,
    /// A leaf references a symbolic scalar metadata result.
    SymbolicMetadata,
}

impl Plan {
    /// Borrows the shared plan node. Always `Some` outside `Drop`.
    pub(crate) fn node(&self) -> &PlanNode {
        self.node
            .as_deref()
            .expect("a live plan always holds its node")
    }

    /// Every internal outcome-column leaf still present in the bound
    /// plan. Reachability rewriting may have folded the source leaf
    /// away, so pipelines must evaluate only these survivors.
    pub(crate) fn outcome_column_names(&self) -> Vec<&str> {
        let mut names = Vec::new();
        let mut seen = HashSet::new();
        let mut stack = vec![self];
        while let Some(plan) = stack.pop() {
            if !seen.insert(plan.id()) {
                continue;
            }
            match plan.node() {
                PlanNode::OutcomeColumn(name) => names.push(name.as_str()),
                PlanNode::Boolean(boolean) => stack.extend(boolean.children().iter().rev()),
                _ => {}
            }
        }
        names
    }

    /// Pointer identity of the shared node, used for memoization.
    pub(crate) fn id(&self) -> *const PlanNode {
        Arc::as_ptr(
            self.node
                .as_ref()
                .expect("a live plan always holds its node"),
        )
    }

    /// Expands `--NAME` column references against `domain` throughout
    /// the plan without binding rule-operation results. Node identity
    /// is memoized so shared DAG children rewrite once; unchanged
    /// subtrees retain their original nodes.
    pub(crate) fn expand_domain_names(
        &self,
        domain: Option<&str>,
    ) -> Result<Self, DomainNameError> {
        fn map_column(column: &Column, domain: Option<&str>) -> Result<(Column, bool), String> {
            match column {
                Column::Name(name) => {
                    let expanded = expand_name(name.clone(), domain)?;
                    Ok((Column::Name(expanded.clone()), expanded == *name))
                }
                Column::Chunks(chunks) => Ok((Column::Chunks(chunks.clone()), true)),
            }
        }

        fn map_operand(operand: &Operand, domain: Option<&str>) -> Result<(Operand, bool), String> {
            match operand {
                Operand::Column(column) => {
                    let (column, same) = map_column(column, domain)?;
                    Ok((Operand::Column(column), same))
                }
                Operand::Scalar(scalar) => Ok((Operand::Scalar(scalar.clone()), true)),
            }
        }

        fn map(
            plan: &Plan,
            domain: Option<&str>,
            mapped: &mut HashMap<*const PlanNode, Plan>,
        ) -> Result<Plan, DomainNameError> {
            if let Some(plan) = mapped.get(&plan.id()) {
                return Ok(plan.clone());
            }
            let expanded = match plan.node() {
                PlanNode::Comparison(comparison) => {
                    let (left, same_left) = map_column(comparison.left(), domain)
                        .map_err(DomainNameError::MissingDomain)?;
                    let (right, same_right) = map_operand(comparison.right(), domain)
                        .map_err(DomainNameError::MissingDomain)?;
                    if same_left && same_right {
                        plan.clone()
                    } else {
                        Plan::comparison_with_conversion(
                            comparison.operator(),
                            left,
                            right,
                            comparison.conversion(),
                        )
                    }
                }
                PlanNode::Presence(presence) => {
                    let name = expand_name(presence.name().to_string(), domain)
                        .map_err(DomainNameError::MissingDomain)?;
                    if name == presence.name() {
                        plan.clone()
                    } else {
                        Plan::presence(name, presence.operator())
                    }
                }
                PlanNode::OperationSet(_) => return Err(DomainNameError::SymbolicSet),
                PlanNode::Regex(regex) => {
                    let name = expand_name(regex.name().to_string(), domain)
                        .map_err(DomainNameError::MissingDomain)?;
                    if name == regex.name() {
                        plan.clone()
                    } else {
                        Plan::regex(regex.with_name(name))
                    }
                }
                PlanNode::Membership(membership) => {
                    let name = expand_name(membership.name().to_string(), domain)
                        .map_err(DomainNameError::MissingDomain)?;
                    if name == membership.name() {
                        plan.clone()
                    } else {
                        Plan::membership_leaf(membership.with_name(name))
                    }
                }
                PlanNode::StringCheck(check) => {
                    if check.set_id().is_some() || check.grouped_set_id().is_some() {
                        return Err(DomainNameError::SymbolicSet);
                    }
                    if check.metadata_id().is_some() {
                        return Err(DomainNameError::SymbolicMetadata);
                    }
                    let mut rebound = check.clone();
                    rebound
                        .map_names(|name| expand_name(name, domain))
                        .map_err(DomainNameError::MissingDomain)?;
                    if rebound.name() == check.name()
                        && rebound.operand_column() == check.operand_column()
                    {
                        plan.clone()
                    } else {
                        Plan::string_check(rebound)
                    }
                }
                PlanNode::Date(check) => {
                    let mut rebound = check.clone();
                    rebound.bind_date_aggregate(|_| None);
                    rebound
                        .map_names(|name| expand_name(name, domain))
                        .map_err(DomainNameError::MissingDomain)?;
                    if rebound.name() == check.name()
                        && rebound.operand_column() == check.operand_column()
                    {
                        plan.clone()
                    } else {
                        Plan::date(rebound)
                    }
                }
                PlanNode::Enumerated(check) => {
                    let name = expand_name(check.name().to_string(), domain)
                        .map_err(DomainNameError::MissingDomain)?;
                    if name == check.name() {
                        plan.clone()
                    } else {
                        Plan::enumerated(check.with_name(name))
                    }
                }
                PlanNode::DictionaryCheck(check) => {
                    let mut rebound = check.clone();
                    let bound = rebound
                        .bind_filter(|_| None)
                        .map_err(|_| DomainNameError::SymbolicMetadata)?;
                    rebound
                        .map_name(|name| expand_name(name, domain))
                        .map_err(DomainNameError::MissingDomain)?;
                    if !bound && rebound.name() == check.name() {
                        plan.clone()
                    } else {
                        Plan::dictionary_check(rebound)
                    }
                }
                PlanNode::MeddraVersion(check) => {
                    let mut rebound = check.clone();
                    let bound = rebound
                        .bind_version(|_| None)
                        .map_err(|_| DomainNameError::SymbolicMetadata)?;
                    rebound
                        .map_names(|name| expand_name(name, domain))
                        .map_err(DomainNameError::MissingDomain)?;
                    if !bound && rebound.name() == check.name() {
                        plan.clone()
                    } else {
                        Plan::meddra_version(rebound)
                    }
                }
                PlanNode::UserOutcome(name) => {
                    let expanded = expand_name(name.clone(), domain)
                        .map_err(DomainNameError::MissingDomain)?;
                    if expanded == *name {
                        plan.clone()
                    } else {
                        Plan::from_outcome(expanded)
                    }
                }
                PlanNode::OutcomeColumn(_) | PlanNode::ConstantOutcome(_) => plan.clone(),
                PlanNode::TableCheck(check) => {
                    let mut rebound = check.clone();
                    rebound
                        .map_names(|name| expand_name(name, domain))
                        .map_err(DomainNameError::MissingDomain)?;
                    if rebound.column_names() == check.column_names() {
                        plan.clone()
                    } else {
                        Plan::table_check(rebound)
                    }
                }
                PlanNode::Boolean(boolean) => {
                    let mut changed = false;
                    let mut children = Vec::with_capacity(boolean.children().len());
                    for child in boolean.children() {
                        let mapped_child = map(child, domain, mapped)?;
                        changed |= mapped_child.id() != child.id();
                        children.push(mapped_child);
                    }
                    if changed {
                        match boolean.kind() {
                            BooleanKind::All => Plan::all(children),
                            BooleanKind::Any => Plan::any(children),
                            BooleanKind::Not => Plan::not(
                                children
                                    .into_iter()
                                    .next()
                                    .expect("a not group holds exactly one child"),
                            ),
                        }
                    } else {
                        plan.clone()
                    }
                }
            };
            mapped.insert(plan.id(), expanded.clone());
            Ok(expanded)
        }

        map(self, domain, &mut HashMap::new())
    }

    /// Rejects plans whose deepest root-to-leaf path exceeds
    /// [`MAX_BOOLEAN_DEPTH`] Boolean nodes, so the recursive walk and
    /// compiler that follow cannot overflow the stack. Runs
    /// iteratively: each stack entry counts the Boolean nodes above
    /// the plan on that path, and a shared node is re-expanded
    /// whenever a longer path reaches it, so the longest path always
    /// decides the verdict.
    pub(crate) fn validate_depth(&self) -> Result<(), EvaluationError> {
        let mut worklist: Vec<(&Plan, usize)> = vec![(self, 0)];
        let mut deepest_seen: HashMap<*const PlanNode, usize> = HashMap::new();
        while let Some((node, ancestors)) = worklist.pop() {
            let id = node.id();
            if deepest_seen.get(&id).is_some_and(|seen| *seen >= ancestors) {
                continue;
            }
            deepest_seen.insert(id, ancestors);
            let depth = ancestors + 1;
            match node.node() {
                PlanNode::Comparison(_)
                | PlanNode::Presence(_)
                | PlanNode::Membership(_)
                | PlanNode::OperationSet(_)
                | PlanNode::Regex(_)
                | PlanNode::StringCheck(_)
                | PlanNode::Date(_)
                | PlanNode::TableCheck(_)
                | PlanNode::Enumerated(_)
                | PlanNode::DictionaryCheck(_)
                | PlanNode::OutcomeColumn(_)
                | PlanNode::UserOutcome(_)
                | PlanNode::ConstantOutcome(_)
                | PlanNode::MeddraVersion(_) => {}
                PlanNode::Boolean(boolean) => {
                    if depth > MAX_BOOLEAN_DEPTH {
                        return Err(EvaluationError::InvalidDefinition {
                            reason: format!(
                                "plan exceeds the maximum Boolean depth of {MAX_BOOLEAN_DEPTH}"
                            ),
                        });
                    }
                    worklist.extend(boolean.children().iter().map(|child| (child, depth)));
                }
            }
        }
        Ok(())
    }
}

impl std::fmt::Debug for Plan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Plan").field("node", &self.id()).finish()
    }
}

impl Drop for Plan {
    /// Releases the plan's node chain iteratively: dropping a deep tree
    /// through nested `Arc` drops would recurse once per level, so
    /// owned children are moved to a worklist before their parent is
    /// released.
    fn drop(&mut self) {
        let Some(node) = self.node.take() else {
            return;
        };
        let mut worklist = vec![node];
        while let Some(node) = worklist.pop() {
            // `into_inner` returns `Some` for exactly one owner even
            // under concurrent drops; other owners keep the node — and
            // its subtree — alive for their own traversal.
            let Some(node) = Arc::into_inner(node) else {
                continue;
            };
            if let PlanNode::Boolean(boolean) = node {
                for mut child in boolean.into_children() {
                    if let Some(arc) = child.node.take() {
                        worklist.push(arc);
                    }
                }
            }
        }
    }
}

/// A membership leaf whose set is supplied by a `distinct`
/// [`RuleOperation`](crate::RuleOperation) result, referenced by its
/// `$id` — the symbolic counterpart of `value: $id` on a YAML
/// membership leaf. It binds to a shared sorted set when the owning
/// [`Rule`](crate::Rule) binds its check; `Plan::collect` rejects
/// the unbound node with `InvalidDefinition`.
#[derive(Debug)]
pub(crate) struct OperationSet {
    /// The column the membership test reads, `--`-prefixed when the
    /// check targets a domain-prefixed name — or, under `literal`,
    /// the fixed text the set-left leaf tests.
    pub(crate) name: String,
    /// The `$id` of the supplying `distinct` operation, `$` included.
    pub(crate) id: String,
    /// Whole-cell, affix, or set-left membership, carrying the
    /// leaf's polarity and folding.
    pub(crate) mode: MembershipMode,
    /// A set-left leaf's `value_is_literal`: `name` is fixed text
    /// rather than a column.
    pub(crate) literal: bool,
}

#[derive(Debug)]
pub(crate) enum PlanNode {
    Comparison(Comparison),
    Presence(Presence),
    Membership(Membership),
    OperationSet(OperationSet),
    Regex(RegexMatch),
    StringCheck(StringCheck),
    Date(DateCheck),
    TableCheck(WholeTableCheck),
    Enumerated(EnumeratedCheck),
    DictionaryCheck(DictionaryCheck),
    /// An `Int64` column carrying already-computed `RowOutcome` codes.
    /// Internal evaluation pipelines use this when a leaf's rows are
    /// computed outside the scan input — for example when a matched
    /// whole-table outcome is rebased onto joined rows. Public plan
    /// construction cannot create this leaf.
    OutcomeColumn(String),
    /// A user-authored UTF-8 column carrying per-row `pass`/`fail`/`skip`
    /// tags. Unlike pipeline outcome columns this leaf is part of the
    /// rule language and validates every source value.
    UserOutcome(String),
    /// A constant row outcome broadcast to every row — produced when a
    /// dictionary-version comparison binds its two operation results.
    ConstantOutcome(RowOutcome),
    /// A MedDRA version check leaf — `TSVAL`-style start-date text
    /// against the declared MedDRA version operand.
    MeddraVersion(MeddraVersionCheck),
    Boolean(BooleanPlan),
}

/// The column names a leaf binds — the inputs a presence guard can
/// suppress. Symbolic or unsupported shapes contribute nothing.
fn guarded_leaf_columns(node: &PlanNode) -> Vec<&str> {
    fn named(column: &Column) -> Option<&str> {
        match column {
            Column::Name(name) => Some(name),
            Column::Chunks(_) => None,
        }
    }
    match node {
        PlanNode::Comparison(check) => named(check.left())
            .into_iter()
            .chain(match check.right() {
                Operand::Column(column) => named(column),
                Operand::Scalar(_) => None,
            })
            .collect(),
        PlanNode::Presence(p)
            if matches!(
                p.operator(),
                PresenceOperator::Empty | PresenceOperator::NonEmpty
            ) =>
        {
            vec![p.name()]
        }
        PlanNode::TableCheck(check) => check.column_names(),
        PlanNode::Membership(check) => vec![check.name()],
        PlanNode::Regex(check) => vec![check.name()],
        PlanNode::StringCheck(check) => std::iter::once(check.name())
            .chain(check.operand_column())
            .collect(),
        PlanNode::Date(check) => std::iter::once(check.name())
            .chain(check.operand_column())
            .collect(),
        PlanNode::DictionaryCheck(check) if !check.is_symbolic() => vec![check.name()],
        _ => Vec::new(),
    }
}

fn string_part_with_conversion(
    name: impl Into<String>,
    regex: &str,
    operand: StringOperand,
    conversion: EqualityConversion,
    negated: bool,
) -> Result<Plan, EvaluationError> {
    let pattern = Pattern::compile_search(regex).map_err(|error| match error {
        PatternError::Invalid(reason) | PatternError::Unsupported(reason) => {
            EvaluationError::InvalidDefinition { reason }
        }
    })?;
    Ok(Plan::string_leaf(
        name.into(),
        StringPredicate::StringPart {
            pattern: Arc::new(pattern),
            negated,
            operand: operand.into(),
            conversion: Some(conversion),
        },
    ))
}

impl Plan {
    /// Fails a row when both operands are present and equal.
    /// Arrow nulls and empty strings count as absent.
    pub fn equal_to(left: Column, right: Operand) -> Self {
        Self::comparison(Operator::EqualTo, left, right)
    }

    /// [`Self::equal_to`] with a `type_insensitive` conversion: both
    /// operands convert to one representation at scan time — text or
    /// the safe numeric cast — instead of sharing one comparison
    /// domain.
    pub fn equal_to_with_conversion(
        left: Column,
        right: Operand,
        conversion: EqualityConversion,
    ) -> Self {
        Self::comparison_with_conversion(Operator::EqualTo, left, right, Some(conversion))
    }

    /// Fails a row when exactly one operand is absent or both are present
    /// and unequal. Arrow nulls and empty strings count as absent.
    pub fn not_equal_to(left: Column, right: Operand) -> Self {
        Self::comparison(Operator::NotEqualTo, left, right)
    }

    /// [`Self::not_equal_to`] with a `type_insensitive` conversion —
    /// see [`Self::equal_to_with_conversion`].
    pub fn not_equal_to_with_conversion(
        left: Column,
        right: Operand,
        conversion: EqualityConversion,
    ) -> Self {
        Self::comparison_with_conversion(Operator::NotEqualTo, left, right, Some(conversion))
    }

    /// [`Self::less_than`] with a `type_insensitive` conversion: both
    /// operands convert to one representation at scan time — text or
    /// the safe numeric cast — instead of sharing one comparison
    /// domain. Null, empty, `NaN`, and unconvertible cells pass.
    pub fn less_than_with_conversion(
        left: Column,
        right: Operand,
        conversion: EqualityConversion,
    ) -> Self {
        Self::comparison_with_conversion(Operator::LessThan, left, right, Some(conversion))
    }

    /// [`Self::less_than_or_equal_to`] with a `type_insensitive`
    /// conversion — see [`Self::less_than_with_conversion`].
    pub fn less_than_or_equal_to_with_conversion(
        left: Column,
        right: Operand,
        conversion: EqualityConversion,
    ) -> Self {
        Self::comparison_with_conversion(Operator::LessThanOrEqualTo, left, right, Some(conversion))
    }

    /// [`Self::greater_than`] with a `type_insensitive` conversion —
    /// see [`Self::less_than_with_conversion`].
    pub fn greater_than_with_conversion(
        left: Column,
        right: Operand,
        conversion: EqualityConversion,
    ) -> Self {
        Self::comparison_with_conversion(Operator::GreaterThan, left, right, Some(conversion))
    }

    /// [`Self::greater_than_or_equal_to`] with a `type_insensitive`
    /// conversion — see [`Self::less_than_with_conversion`].
    pub fn greater_than_or_equal_to_with_conversion(
        left: Column,
        right: Operand,
        conversion: EqualityConversion,
    ) -> Self {
        Self::comparison_with_conversion(
            Operator::GreaterThanOrEqualTo,
            left,
            right,
            Some(conversion),
        )
    }

    /// Fails a row when the left value is less than the right value.
    /// An Arrow null — and, for `Float64`, a `NaN` — on either side
    /// passes. Accepted type pairs are `Int64`/`Int64`,
    /// `Float64`/`Float64`, and exact mixed `Int64`/`Float64` operands
    /// in either direction.
    pub fn less_than(left: Column, right: Operand) -> Self {
        Self::comparison(Operator::LessThan, left, right)
    }

    /// Fails a row when the left value is less than or equal to the right
    /// value. An Arrow null — and, for `Float64`, a `NaN` — on either
    /// side passes. `-0.0` and `+0.0` compare equal. Accepted type pairs
    /// are `Int64`/`Int64`, `Float64`/`Float64`, and exact mixed
    /// `Int64`/`Float64` operands in either direction.
    pub fn less_than_or_equal_to(left: Column, right: Operand) -> Self {
        Self::comparison(Operator::LessThanOrEqualTo, left, right)
    }

    /// Fails a row when the left value is greater than the right value.
    /// An Arrow null — and, for `Float64`, a `NaN` — on either side
    /// passes. Accepted type pairs are `Int64`/`Int64`,
    /// `Float64`/`Float64`, and exact mixed `Int64`/`Float64` operands
    /// in either direction.
    pub fn greater_than(left: Column, right: Operand) -> Self {
        Self::comparison(Operator::GreaterThan, left, right)
    }

    /// Fails a row when the left value is greater than or equal to the
    /// right value. An Arrow null — and, for `Float64`, a `NaN` — on
    /// either side passes. `-0.0` and `+0.0` compare equal. Accepted
    /// type pairs are `Int64`/`Int64`, `Float64`/`Float64`, and exact
    /// mixed `Int64`/`Float64` operands in either direction.
    pub fn greater_than_or_equal_to(left: Column, right: Operand) -> Self {
        Self::comparison(Operator::GreaterThanOrEqualTo, left, right)
    }

    /// Fails a row when every child fails. Any skipped child makes the row skip.
    ///
    /// `all` requires at least one child; an empty group is stored and
    /// rejected with `InvalidDefinition` during `collect` preflight.
    pub fn all(children: impl IntoIterator<Item = Plan>) -> Self {
        Self {
            node: Some(Arc::new(PlanNode::Boolean(BooleanPlan::all(
                children.into_iter().collect(),
            )))),
        }
    }

    /// Fails a row when at least one child fails. A failing child makes
    /// `any` fail even if another child skips; otherwise a skipped child
    /// leaves the row undecided.
    ///
    /// `any` requires at least one child; an empty group is stored and
    /// rejected with `InvalidDefinition` during `collect` preflight.
    pub fn any(children: impl IntoIterator<Item = Plan>) -> Self {
        Self {
            node: Some(Arc::new(PlanNode::Boolean(BooleanPlan::any(
                children.into_iter().collect(),
            )))),
        }
    }

    /// Swaps the child's `pass` and `fail` outcomes and preserves `skip`.
    pub fn not(child: Plan) -> Self {
        Self {
            node: Some(Arc::new(PlanNode::Boolean(BooleanPlan::not(child)))),
        }
    }

    /// Fails every row when the named column is declared in the table
    /// schema. Presence is a schema-level decision — an all-null
    /// column still counts, and the declared type is never inspected —
    /// so the outcome is constant across rows and batches.
    pub fn exists(name: impl Into<String>) -> Self {
        Self::presence(name.into(), PresenceOperator::Exists)
    }

    /// Fails every row when the named column is absent from the table
    /// schema. Complement of [`Plan::exists`].
    pub fn not_exists(name: impl Into<String>) -> Self {
        Self::presence(name.into(), PresenceOperator::NotExists)
    }

    /// Fails a row when the named column's cell is empty: an Arrow
    /// null or empty text. A missing column is
    /// a legitimate bind that makes every row `skip`. Scanning accepts
    /// the UTF-8 string family, the integer and float types, and
    /// `Boolean`; another declared type fails `collect` with
    /// `IncompatibleTypes` even on zero-row input.
    pub fn empty(name: impl Into<String>) -> Self {
        Self::presence(name.into(), PresenceOperator::Empty)
    }

    /// Fails a row when the named column's cell is non-empty —
    /// complement of [`Plan::empty`], including the `skip` outcome for
    /// a missing column.
    pub fn non_empty(name: impl Into<String>) -> Self {
        Self::presence(name.into(), PresenceOperator::NonEmpty)
    }

    /// Fails a row when the named column's cell contains a match for
    /// `pattern` — Python `re.search` position, `re` syntax. The
    /// pattern compiles once at construction; a malformed or
    /// unsupported pattern is `InvalidDefinition`. Null cells pass. The column must be `Utf8`/`LargeUtf8`,
    /// `Int64`, `Float32`, `Float64`, or supported `Decimal128`; numeric
    /// cells format as exact/canonical decimal text before matching.
    pub fn matches_regex(name: impl Into<String>, pattern: &str) -> Result<Self, EvaluationError> {
        Self::regex_leaf(name.into(), pattern, Target::Whole, true, false)
    }

    /// Fails a row when the named column's cell contains no match for
    /// `pattern` — complement of [`Plan::matches_regex`],
    /// including the `pass` outcome for null cells.
    pub fn not_matches_regex(
        name: impl Into<String>,
        pattern: &str,
    ) -> Result<Self, EvaluationError> {
        Self::regex_leaf(name.into(), pattern, Target::Whole, false, false)
    }

    /// Fails a row when the first `width` Unicode scalar values of the
    /// named column's cell match `pattern` at their start. `width`
    /// must be positive; a shorter cell passes without attempting a
    /// match, as do null cells.
    pub fn prefix_matches_regex(
        name: impl Into<String>,
        pattern: &str,
        width: usize,
    ) -> Result<Self, EvaluationError> {
        Self::regex_leaf(name.into(), pattern, Target::Prefix(width), true, false)
    }

    /// Complement of [`Plan::prefix_matches_regex`] — a row fails when
    /// the `width`-character prefix does not match. Cells shorter than
    /// `width` and null cells still pass.
    pub fn not_prefix_matches_regex(
        name: impl Into<String>,
        pattern: &str,
        width: usize,
    ) -> Result<Self, EvaluationError> {
        Self::regex_leaf(name.into(), pattern, Target::Prefix(width), false, false)
    }

    /// Fails a row when the last `width` Unicode scalar values of the
    /// named column's cell match `pattern` at their start. `width`
    /// must be positive; a shorter cell passes without attempting a
    /// match, as do null cells.
    pub fn suffix_matches_regex(
        name: impl Into<String>,
        pattern: &str,
        width: usize,
    ) -> Result<Self, EvaluationError> {
        Self::regex_leaf(name.into(), pattern, Target::Suffix(width), true, false)
    }

    /// Complement of [`Plan::suffix_matches_regex`] — a row fails when
    /// the `width`-character suffix does not match. Cells shorter than
    /// `width` and null cells still pass.
    pub fn not_suffix_matches_regex(
        name: impl Into<String>,
        pattern: &str,
        width: usize,
    ) -> Result<Self, EvaluationError> {
        Self::regex_leaf(name.into(), pattern, Target::Suffix(width), false, false)
    }

    /// Fails a row when the named column's cell matches `pattern` at
    /// its start without regard to case — [`Plan::matches_regex`]
    /// with the engine's case-insensitive (Unicode-aware) matching.
    pub fn matches_regex_case_insensitive(
        name: impl Into<String>,
        pattern: &str,
    ) -> Result<Self, EvaluationError> {
        Self::regex_leaf(name.into(), pattern, Target::Whole, true, true)
    }

    /// Fails a row when the `width`-character prefix of the named
    /// column's cell does not match `pattern` case-insensitively —
    /// [`Plan::not_prefix_matches_regex`] with the engine's
    /// Unicode-aware case-insensitive matching. Cells shorter than
    /// `width` and null cells still pass.
    pub fn not_prefix_matches_regex_case_insensitive(
        name: impl Into<String>,
        pattern: &str,
        width: usize,
    ) -> Result<Self, EvaluationError> {
        Self::regex_leaf(name.into(), pattern, Target::Prefix(width), false, true)
    }

    /// Complement of [`Plan::matches_regex_case_insensitive`] — a
    /// row fails when the cell contains no case-insensitive match,
    /// including the `pass` outcome for null cells.
    pub fn not_matches_regex_case_insensitive(
        name: impl Into<String>,
        pattern: &str,
    ) -> Result<Self, EvaluationError> {
        Self::regex_leaf(name.into(), pattern, Target::Whole, false, true)
    }

    /// [`Plan::prefix_matches_regex`] with the engine's Unicode-aware
    /// case-insensitive matching. Cells shorter than `width` and null
    /// cells still pass.
    pub fn prefix_matches_regex_case_insensitive(
        name: impl Into<String>,
        pattern: &str,
        width: usize,
    ) -> Result<Self, EvaluationError> {
        Self::regex_leaf(name.into(), pattern, Target::Prefix(width), true, true)
    }

    /// [`Plan::suffix_matches_regex`] with the engine's Unicode-aware
    /// case-insensitive matching. Cells shorter than `width` and null
    /// cells still pass.
    pub fn suffix_matches_regex_case_insensitive(
        name: impl Into<String>,
        pattern: &str,
        width: usize,
    ) -> Result<Self, EvaluationError> {
        Self::regex_leaf(name.into(), pattern, Target::Suffix(width), true, true)
    }

    /// Complement of [`Plan::suffix_matches_regex_case_insensitive`]
    /// — a row fails when the `width`-character suffix does not match
    /// case-insensitively. Cells shorter than `width` and null cells
    /// still pass.
    pub fn not_suffix_matches_regex_case_insensitive(
        name: impl Into<String>,
        pattern: &str,
        width: usize,
    ) -> Result<Self, EvaluationError> {
        Self::regex_leaf(name.into(), pattern, Target::Suffix(width), false, true)
    }

    /// Fails a row when the named column's cell is contained in
    /// `values`, compared case-sensitively with no trimming. Null and
    /// empty-string cells always pass. An empty list passes every
    /// row. The column must be `Utf8`/`LargeUtf8`, or a
    /// `List`/`LargeList` with `Utf8`/`LargeUtf8` elements for
    /// element-wise membership.
    pub fn is_contained_by(name: impl Into<String>, values: Vec<String>) -> Self {
        Self::membership(
            name.into(),
            values,
            MembershipMode::Whole {
                negated: false,
                case_insensitive: false,
            },
        )
    }

    /// Fails a row when the named column's cell is not contained in
    /// `values` — complement of [`Plan::is_contained_by`]. Null and
    /// empty-string cells are not members and therefore fail, even
    /// when the list contains an empty string. An empty list fails
    /// every cell.
    pub fn is_not_contained_by(name: impl Into<String>, values: Vec<String>) -> Self {
        Self::membership(
            name.into(),
            values,
            MembershipMode::Whole {
                negated: true,
                case_insensitive: false,
            },
        )
    }

    /// Fails a row when the named column's cell is contained in the
    /// set a [`crate::operations::distinct_typed`] call already
    /// computed — the direct form of a membership leaf's `value: $id`,
    /// with the computed result owned by the leaf instead of bound
    /// from an operation id. A text set compares case-sensitively
    /// against `Utf8`/`LargeUtf8` cells or string-element
    /// `List`/`LargeList` cells member-wise; a numeric set compares each
    /// `Int64`/`Float64` cell exactly across the two types — an
    /// `Int64` with no exact `Float64` representation is not the
    /// equal-looking member. Null, `NaN`, and empty-string cells pass.
    /// An empty set passes every row.
    pub fn is_contained_by_distinct(name: impl Into<String>, values: TypedDistinctValues) -> Self {
        Self::distinct_membership(name.into(), values, false)
    }

    /// Complement of [`Plan::is_contained_by_distinct`] — a row fails
    /// when the cell is not a member of the computed set. Null,
    /// empty-string, and NaN cells are not members and therefore fail.
    /// An empty set fails every cell.
    pub fn is_not_contained_by_distinct(
        name: impl Into<String>,
        values: TypedDistinctValues,
    ) -> Self {
        Self::distinct_membership(name.into(), values, true)
    }

    /// Fails a row when the named column's cell is contained in
    /// `values` under ASCII case folding — [`Plan::is_contained_by`]
    /// matched case-insensitively on both the cells and the list.
    pub fn is_contained_by_case_insensitive(name: impl Into<String>, values: Vec<String>) -> Self {
        Self::membership(
            name.into(),
            values,
            MembershipMode::Whole {
                negated: false,
                case_insensitive: true,
            },
        )
    }

    /// Complement of [`Plan::is_contained_by_case_insensitive`] — a
    /// row fails when the cell is not a member under ASCII case
    /// folding. Null and empty-string cells are not members and
    /// therefore fail, even when the list contains an empty string.
    pub fn is_not_contained_by_case_insensitive(
        name: impl Into<String>,
        values: Vec<String>,
    ) -> Self {
        Self::membership(
            name.into(),
            values,
            MembershipMode::Whole {
                negated: true,
                case_insensitive: true,
            },
        )
    }

    /// Fails a row when the first `width` characters of the named
    /// column's cell are not in `values`, compared case-sensitively
    /// with no trimming. `width` counts Unicode scalar values and
    /// must be positive — a cell shorter than `width` compares
    /// whole. Null and empty-string cells fail, matching the
    /// negative-only upstream operator. An empty list fails every
    /// row. The column must be `Utf8`/`LargeUtf8`.
    pub fn prefix_is_not_contained_by(
        name: impl Into<String>,
        width: usize,
        values: Vec<String>,
    ) -> Result<Self, EvaluationError> {
        Self::affix_membership(name.into(), Affix::Prefix(width), values, true, false)
    }

    /// Fails a row when the first `width` characters of the named
    /// column's cell are contained in `values` — complement of
    /// [`Plan::prefix_is_not_contained_by`], including the `pass`
    /// outcome for null and empty-string cells and an empty list
    /// passing every row.
    pub fn prefix_is_contained_by(
        name: impl Into<String>,
        width: usize,
        values: Vec<String>,
    ) -> Result<Self, EvaluationError> {
        Self::affix_membership(name.into(), Affix::Prefix(width), values, false, false)
    }

    /// [`Plan::prefix_is_not_contained_by`] under Unicode case
    /// folding: the cell is lowercased before the prefix is cut and
    /// the list is matched on its own folded copy, so U+0130 lowercases
    /// to two scalars before the width applies.
    pub fn prefix_is_not_contained_by_case_insensitive(
        name: impl Into<String>,
        width: usize,
        values: Vec<String>,
    ) -> Result<Self, EvaluationError> {
        Self::affix_membership(name.into(), Affix::Prefix(width), values, true, true)
    }

    /// [`Plan::prefix_is_contained_by`] under Unicode case folding —
    /// see [`Plan::prefix_is_not_contained_by_case_insensitive`].
    pub fn prefix_is_contained_by_case_insensitive(
        name: impl Into<String>,
        width: usize,
        values: Vec<String>,
    ) -> Result<Self, EvaluationError> {
        Self::affix_membership(name.into(), Affix::Prefix(width), values, false, true)
    }

    /// [`Plan::prefix_is_not_contained_by`] on the last `width`
    /// characters of the cell instead of the first.
    pub fn suffix_is_not_contained_by(
        name: impl Into<String>,
        width: usize,
        values: Vec<String>,
    ) -> Result<Self, EvaluationError> {
        Self::affix_membership(name.into(), Affix::Suffix(width), values, true, false)
    }

    /// [`Plan::prefix_is_contained_by`] on the last `width`
    /// characters of the cell instead of the first.
    pub fn suffix_is_contained_by(
        name: impl Into<String>,
        width: usize,
        values: Vec<String>,
    ) -> Result<Self, EvaluationError> {
        Self::affix_membership(name.into(), Affix::Suffix(width), values, false, false)
    }

    /// [`Plan::suffix_is_not_contained_by`] under Unicode case
    /// folding — see [`Plan::prefix_is_not_contained_by_case_insensitive`].
    pub fn suffix_is_not_contained_by_case_insensitive(
        name: impl Into<String>,
        width: usize,
        values: Vec<String>,
    ) -> Result<Self, EvaluationError> {
        Self::affix_membership(name.into(), Affix::Suffix(width), values, true, true)
    }

    /// [`Plan::suffix_is_contained_by`] under Unicode case folding —
    /// see [`Plan::prefix_is_not_contained_by_case_insensitive`].
    pub fn suffix_is_contained_by_case_insensitive(
        name: impl Into<String>,
        width: usize,
        values: Vec<String>,
    ) -> Result<Self, EvaluationError> {
        Self::affix_membership(name.into(), Affix::Suffix(width), values, false, true)
    }

    /// Fails a row when the named column's cell is contained in the
    /// set a `distinct` [`RuleOperation`](crate::RuleOperation)
    /// produces for `set_id` — the code form of `value: $id` on a
    /// membership leaf, including the `pass` outcome for null and
    /// empty-string cells. `set_id` is the declared id, `$`
    /// included; `case_insensitive` matches under ASCII case
    /// folding. The leaf is symbolic: valid only inside
    /// [`Rule::record_data`](crate::Rule::record_data), which binds
    /// it to the evaluated set — `collect` rejects it with
    /// `InvalidDefinition`.
    pub fn is_contained_by_operation(
        name: impl Into<String>,
        set_id: impl Into<String>,
        case_insensitive: bool,
    ) -> Self {
        Self::operation_set(
            name.into(),
            set_id.into(),
            MembershipMode::Whole {
                negated: false,
                case_insensitive,
            },
            false,
        )
    }

    /// Complement of [`Plan::is_contained_by_operation`] — a row
    /// fails when the cell is not a member of the referenced set.
    /// Null, empty-string, and NaN cells are not members and therefore
    /// fail.
    pub fn is_not_contained_by_operation(
        name: impl Into<String>,
        set_id: impl Into<String>,
        case_insensitive: bool,
    ) -> Self {
        Self::operation_set(
            name.into(),
            set_id.into(),
            MembershipMode::Whole {
                negated: true,
                case_insensitive,
            },
            false,
        )
    }

    /// [`Plan::prefix_is_not_contained_by`] against the set a
    /// `distinct` [`RuleOperation`](crate::RuleOperation) produces
    /// for `set_id` — the code form of `value: $id`. `width` counts
    /// Unicode scalar values and must be positive; `case_insensitive`
    /// lowercases the cell with Unicode folding before the prefix is
    /// cut and matches it against a folded copy of the set. The leaf
    /// is symbolic: valid only inside
    /// [`Rule::record_data`](crate::Rule::record_data).
    pub fn prefix_is_not_contained_by_operation(
        name: impl Into<String>,
        width: usize,
        set_id: impl Into<String>,
        case_insensitive: bool,
    ) -> Result<Self, EvaluationError> {
        let affix = Affix::Prefix(positive_width(width)?);
        Ok(Self::operation_set(
            name.into(),
            set_id.into(),
            MembershipMode::Affix {
                affix,
                negated: true,
                case_insensitive,
            },
            false,
        ))
    }

    /// [`Plan::prefix_is_contained_by`] against the set a `distinct`
    /// [`RuleOperation`](crate::RuleOperation) produces for `set_id`
    /// — complement of [`Plan::prefix_is_not_contained_by_operation`],
    /// including the `pass` outcome for null and empty-string cells.
    /// The leaf is symbolic: valid only inside
    /// [`Rule::record_data`](crate::Rule::record_data).
    pub fn prefix_is_contained_by_operation(
        name: impl Into<String>,
        width: usize,
        set_id: impl Into<String>,
        case_insensitive: bool,
    ) -> Result<Self, EvaluationError> {
        let affix = Affix::Prefix(positive_width(width)?);
        Ok(Self::operation_set(
            name.into(),
            set_id.into(),
            MembershipMode::Affix {
                affix,
                negated: false,
                case_insensitive,
            },
            false,
        ))
    }

    /// [`Plan::prefix_is_not_contained_by_operation`] on the last
    /// `width` characters of the cell instead of the first.
    pub fn suffix_is_not_contained_by_operation(
        name: impl Into<String>,
        width: usize,
        set_id: impl Into<String>,
        case_insensitive: bool,
    ) -> Result<Self, EvaluationError> {
        let affix = Affix::Suffix(positive_width(width)?);
        Ok(Self::operation_set(
            name.into(),
            set_id.into(),
            MembershipMode::Affix {
                affix,
                negated: true,
                case_insensitive,
            },
            false,
        ))
    }

    /// [`Plan::prefix_is_contained_by_operation`] on the last
    /// `width` characters of the cell instead of the first.
    pub fn suffix_is_contained_by_operation(
        name: impl Into<String>,
        width: usize,
        set_id: impl Into<String>,
        case_insensitive: bool,
    ) -> Result<Self, EvaluationError> {
        let affix = Affix::Suffix(positive_width(width)?);
        Ok(Self::operation_set(
            name.into(),
            set_id.into(),
            MembershipMode::Affix {
                affix,
                negated: false,
                case_insensitive,
            },
            false,
        ))
    }

    /// Fails a row when the list a list-producing
    /// [`RuleOperation`](crate::RuleOperation) result named by
    /// `set_id` contains the operand — the code form of a set-left
    /// `contains` leaf. `operand` is a
    /// [`StringOperand::Column`]/[`StringOperand::Literal`]; a null
    /// cell never contains and `""` is an ordinary member. The leaf
    /// is symbolic: valid only inside
    /// [`Rule::record_data`](crate::Rule::record_data), which binds
    /// it to the evaluated list.
    ///
    /// # Errors
    ///
    /// Returns [`EvaluationError::InvalidDefinition`] when `operand`
    /// is a symbolic `extract_metadata` result.
    pub fn contains_operation_list(
        set_id: impl Into<String>,
        operand: StringOperand,
    ) -> Result<Self, EvaluationError> {
        Self::operation_contains(set_id.into(), operand, false, false)
    }

    /// [`Plan::contains_operation_list`] compared case-insensitively
    /// under Unicode lowercase folding, on both the operand and the
    /// list members.
    ///
    /// # Errors
    ///
    /// Returns [`EvaluationError::InvalidDefinition`] when `operand`
    /// is a symbolic `extract_metadata` result.
    pub fn contains_case_insensitive_operation_list(
        set_id: impl Into<String>,
        operand: StringOperand,
    ) -> Result<Self, EvaluationError> {
        Self::operation_contains(set_id.into(), operand, false, true)
    }

    /// Complement of [`Plan::contains_operation_list`] — a row fails
    /// when the referenced list does not contain the operand.
    ///
    /// # Errors
    ///
    /// Returns [`EvaluationError::InvalidDefinition`] when `operand`
    /// is a symbolic `extract_metadata` result.
    pub fn does_not_contain_operation_list(
        set_id: impl Into<String>,
        operand: StringOperand,
    ) -> Result<Self, EvaluationError> {
        Self::operation_contains(set_id.into(), operand, true, false)
    }

    /// Complement of [`Plan::contains_case_insensitive_operation_list`]
    /// — a row fails when the referenced list does not contain the
    /// operand under Unicode lowercase folding.
    ///
    /// # Errors
    ///
    /// Returns [`EvaluationError::InvalidDefinition`] when `operand`
    /// is a symbolic `extract_metadata` result.
    pub fn does_not_contain_case_insensitive_operation_list(
        set_id: impl Into<String>,
        operand: StringOperand,
    ) -> Result<Self, EvaluationError> {
        Self::operation_contains(set_id.into(), operand, true, true)
    }

    /// A symbolic set-left leaf: `operand` supplies the tested
    /// member — a column name or, `literal`, fixed text.
    fn operation_contains(
        id: String,
        operand: StringOperand,
        negated: bool,
        case_insensitive: bool,
    ) -> Result<Self, EvaluationError> {
        let (name, literal) = match operand {
            StringOperand::Column(name) => (name, false),
            StringOperand::Literal(value) => (value, true),
            StringOperand::Metadata(id) => {
                return Err(EvaluationError::InvalidDefinition {
                    reason: format!("metadata operand {id:?} does not bind a collection leaf"),
                });
            }
        };
        Ok(Self::operation_set(
            name,
            id,
            MembershipMode::CollectionContains {
                negated,
                case_insensitive,
            },
            literal,
        ))
    }

    /// Fails a row when the named column's non-empty cell equals
    /// `operand` case-insensitively — verbatim otherwise, no
    /// trimming; ASCII pairs compare per byte and non-ASCII pairs
    /// compare under Unicode lowercase folding. Rows where either
    /// side is null or empty pass. Both sides must be
    /// `Utf8`/`LargeUtf8`.
    pub fn equal_to_case_insensitive(name: impl Into<String>, operand: StringOperand) -> Self {
        Self::string_leaf(
            name.into(),
            StringPredicate::CaseInsensitive {
                negated: false,
                operand: operand.into(),
            },
        )
    }

    /// Fails a row when the named column's non-empty cell does not
    /// equal `operand` case-insensitively — the same comparison as
    /// [`Plan::equal_to_case_insensitive`] negated: a row absent on
    /// both sides still passes, and a row absent on exactly one
    /// side fails.
    pub fn not_equal_to_case_insensitive(name: impl Into<String>, operand: StringOperand) -> Self {
        Self::string_leaf(
            name.into(),
            StringPredicate::CaseInsensitive {
                negated: true,
                operand: operand.into(),
            },
        )
    }

    /// Fails a row when the first `width` Unicode scalar values of
    /// the named column's non-empty cell do not equal `operand`
    /// case-insensitively — the prefix is cut before folding and a
    /// cell shorter than `width` compares whole. `width` must be a
    /// positive integer. A null or empty `name` cell fails, as does
    /// a null column operand cell; a literal operand always compares.
    /// Columns must be `Utf8`/`LargeUtf8`.
    pub fn prefix_not_equal_to(
        name: impl Into<String>,
        width: usize,
        operand: StringOperand,
    ) -> Result<Self, EvaluationError> {
        Ok(Self::string_leaf(
            name.into(),
            StringPredicate::Prefix {
                width: positive_width(width)?,
                negated: true,
                operand: operand.into(),
            },
        ))
    }

    /// Complement of [`Plan::prefix_not_equal_to`] — a row fails when
    /// the first `width` Unicode scalar values of the named column's
    /// non-empty cell equal `operand` case-insensitively. A null or
    /// empty `name` cell passes, as does a null column operand cell.
    pub fn prefix_equal_to(
        name: impl Into<String>,
        width: usize,
        operand: StringOperand,
    ) -> Result<Self, EvaluationError> {
        Ok(Self::string_leaf(
            name.into(),
            StringPredicate::Prefix {
                width: positive_width(width)?,
                negated: false,
                operand: operand.into(),
            },
        ))
    }

    /// Fails a row when the last `width` Unicode scalar values of
    /// the named column's non-empty cell equal `operand`
    /// case-insensitively — the suffix is cut before folding and a
    /// cell shorter than `width` compares whole. `width` must be a
    /// positive integer. A null or empty `name` cell passes, as does
    /// a null column operand cell or a mismatched value. Columns must
    /// be `Utf8`/`LargeUtf8`.
    pub fn suffix_equal_to(
        name: impl Into<String>,
        width: usize,
        operand: StringOperand,
    ) -> Result<Self, EvaluationError> {
        Ok(Self::string_leaf(
            name.into(),
            StringPredicate::Suffix {
                width: positive_width(width)?,
                negated: false,
                operand: operand.into(),
            },
        ))
    }

    /// Complement of [`Plan::suffix_equal_to`] — a row fails when the
    /// last `width` Unicode scalar values of the named column's
    /// non-empty cell do not equal `operand` case-insensitively. A
    /// null or empty `name` cell fails, as does a null column operand
    /// cell, mirroring [`Plan::prefix_not_equal_to`].
    pub fn suffix_not_equal_to(
        name: impl Into<String>,
        width: usize,
        operand: StringOperand,
    ) -> Result<Self, EvaluationError> {
        Ok(Self::string_leaf(
            name.into(),
            StringPredicate::Suffix {
                width: positive_width(width)?,
                negated: true,
                operand: operand.into(),
            },
        ))
    }

    /// Fails a row when the named column's non-empty cell does not
    /// equal the part `regex` extracts from `operand` — the leftmost
    /// match's first capture group, or the whole match when the
    /// pattern declares none. The search is unanchored: without `^`
    /// the match may start anywhere in the operand text. A null or
    /// empty cell on either side passes, as do a missing match and a
    /// non-participating first group; the extraction itself compares
    /// verbatim — case-sensitive, no trimming. `regex` uses Python
    /// `re` syntax and compiles at construction; a malformed or
    /// unsupported pattern is `InvalidDefinition`. Columns must be
    /// `Utf8`/`LargeUtf8`.
    pub fn does_not_equal_string_part(
        name: impl Into<String>,
        regex: &str,
        operand: StringOperand,
    ) -> Result<Self, EvaluationError> {
        let pattern = Pattern::compile_search(regex).map_err(|error| match error {
            PatternError::Invalid(reason) | PatternError::Unsupported(reason) => {
                EvaluationError::InvalidDefinition { reason }
            }
        })?;
        Ok(Self::string_leaf(
            name.into(),
            StringPredicate::StringPart {
                pattern: Arc::new(pattern),
                negated: true,
                operand: operand.into(),
                conversion: None,
            },
        ))
    }

    /// Complement of [`Plan::does_not_equal_string_part`] — a row
    /// fails when the named column's non-empty cell equals the part
    /// `regex` extracts from `operand`, sharing the same extraction
    /// and the same `pass` outcome for null or empty cells, a missing
    /// match, and a non-participating first group.
    pub fn equals_string_part(
        name: impl Into<String>,
        regex: &str,
        operand: StringOperand,
    ) -> Result<Self, EvaluationError> {
        let pattern = Pattern::compile_search(regex).map_err(|error| match error {
            PatternError::Invalid(reason) | PatternError::Unsupported(reason) => {
                EvaluationError::InvalidDefinition { reason }
            }
        })?;
        Ok(Self::string_leaf(
            name.into(),
            StringPredicate::StringPart {
                pattern: Arc::new(pattern),
                negated: false,
                operand: operand.into(),
                conversion: None,
            },
        ))
    }

    /// [`Self::equals_string_part`] with a `type_insensitive`
    /// conversion: both sides accept the convertible numeric types in
    /// addition to text, formatting numeric cells before the
    /// comparison. `EqualityConversion::Text` still compares verbatim;
    /// `EqualityConversion::Numeric` compares the cell and the captured
    /// part through the same safe numeric cast as
    /// [`Self::equal_to_with_conversion`]. Null, empty, `NaN`, and
    /// non-finite cells pass in both polarities.
    pub fn equals_string_part_with_conversion(
        name: impl Into<String>,
        regex: &str,
        operand: StringOperand,
        conversion: EqualityConversion,
    ) -> Result<Self, EvaluationError> {
        string_part_with_conversion(name, regex, operand, conversion, false)
    }

    /// Complement of [`Self::equals_string_part_with_conversion`] —
    /// [`Self::does_not_equal_string_part`] with a `type_insensitive`
    /// conversion.
    pub fn does_not_equal_string_part_with_conversion(
        name: impl Into<String>,
        regex: &str,
        operand: StringOperand,
        conversion: EqualityConversion,
    ) -> Result<Self, EvaluationError> {
        string_part_with_conversion(name, regex, operand, conversion, true)
    }

    /// Fails a row when the named column's cell starts with `value`,
    /// compared verbatim — case and whitespace preserved, an empty
    /// affix matching every non-null cell. Null cells pass. The
    /// column must be `Utf8`/`LargeUtf8`.
    pub fn starts_with(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self::string_leaf(name.into(), StringPredicate::StartsWith(value.into()))
    }

    /// Fails a row when the named column's cell is title case under the
    /// deterministic English contract: major words uppercase-initialed,
    /// minor words lowercased except in first, last, and post-colon
    /// positions, acronyms uppercased. Null, empty, and alphabetic-free
    /// cells pass. The column must be `Utf8`/`LargeUtf8`.
    pub fn is_title_case(name: impl Into<String>) -> Self {
        Self::string_leaf(name.into(), StringPredicate::TitleCase { negated: false })
    }

    /// Fails a row when the named column's cell departs from title case —
    /// [`Plan::is_title_case`] inverted.
    pub fn is_not_title_case(name: impl Into<String>) -> Self {
        Self::string_leaf(name.into(), StringPredicate::TitleCase { negated: true })
    }

    /// Fails a row when the named column's cell splits into two or more
    /// `separator`-delimited parts of equal Unicode character count.
    /// Null, empty, and separator-less cells pass. The column must be
    /// `Utf8`/`LargeUtf8`; the separator must be non-empty.
    pub fn split_parts_have_equal_length(
        name: impl Into<String>,
        separator: impl Into<String>,
    ) -> Result<Self, EvaluationError> {
        Ok(Self::string_leaf(
            name.into(),
            StringPredicate::SplitPartsLength {
                separator: Self::split_separator(separator.into())?,
                negated: false,
            },
        ))
    }

    /// Fails a row when the named column's cell splits into two or more
    /// `separator`-delimited parts of unequal Unicode character count —
    /// [`Plan::split_parts_have_equal_length`] inverted.
    pub fn split_parts_have_unequal_length(
        name: impl Into<String>,
        separator: impl Into<String>,
    ) -> Result<Self, EvaluationError> {
        Ok(Self::string_leaf(
            name.into(),
            StringPredicate::SplitPartsLength {
                separator: Self::split_separator(separator.into())?,
                negated: true,
            },
        ))
    }

    /// Fails a row when the named column's cell ends with `value` —
    /// the same verbatim comparison and null handling as
    /// [`Plan::starts_with`].
    pub fn ends_with(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self::string_leaf(name.into(), StringPredicate::EndsWith(value.into()))
    }

    /// Fails a row when the named column's cell contains `operand` —
    /// the needle is a LIKE pattern: `%` matches any run of
    /// characters, `_` exactly one Unicode scalar, and `\` escapes a
    /// wildcard. Both sides must be non-null and non-empty to
    /// compare, so a null or empty cell or needle passes. The column
    /// must be `Utf8`/`LargeUtf8`.
    pub fn contains(name: impl Into<String>, operand: StringOperand) -> Self {
        Self::string_leaf(
            name.into(),
            StringPredicate::contains(operand, false, false),
        )
    }

    /// [`Plan::contains`] matched case-insensitively: the needle and
    /// the cell are lowercased with Unicode folding before the LIKE
    /// match — the `%`/`_`/`\` wildcards are ASCII and invariant
    /// under folding — sharing the null/empty polarity of
    /// [`Plan::contains`].
    pub fn contains_case_insensitive(name: impl Into<String>, operand: StringOperand) -> Self {
        Self::string_leaf(name.into(), StringPredicate::contains(operand, false, true))
    }

    /// Complement of [`Plan::contains_case_insensitive`]: a row fails
    /// when the cell does not contain `operand` under Unicode
    /// lowercase folding — an unmatched comparison fails, including a
    /// null or empty cell or needle.
    pub fn does_not_contain_case_insensitive(
        name: impl Into<String>,
        operand: StringOperand,
    ) -> Self {
        Self::string_leaf(name.into(), StringPredicate::contains(operand, true, true))
    }

    /// Complement of [`Plan::contains`]: a row fails when the cell
    /// does not contain `operand` — an unmatched comparison fails,
    /// including a null or empty cell or needle.
    pub fn does_not_contain(name: impl Into<String>, operand: StringOperand) -> Self {
        Self::string_leaf(name.into(), StringPredicate::contains(operand, true, false))
    }

    /// Fails a row when the named column's cell is a substring of no
    /// candidate — the cell is the LIKE needle matched against
    /// `operand`, a literal or another column's cell. A null or empty
    /// cell fails; a null or empty candidate is skipped and, when no
    /// usable candidate remains, the row fails. Candidates are never
    /// parsed as patterns. The column must be `Utf8`/`LargeUtf8`.
    pub fn is_not_substring_of(name: impl Into<String>, operand: StringOperand) -> Self {
        Self::string_leaf(
            name.into(),
            StringPredicate::NotSubstringOf(SubstringCandidates::Scalar(operand)),
        )
    }

    /// [`Plan::is_not_substring_of`] over a fixed list of candidate
    /// strings, sorted and deduplicated. An empty list fails every
    /// non-null, non-empty cell.
    pub fn is_not_substring_of_values(name: impl Into<String>, values: Vec<String>) -> Self {
        Self::string_leaf(
            name.into(),
            StringPredicate::NotSubstringOf(SubstringCandidates::Values(Arc::new(
                SortedList::new(values, CaseFold::Sensitive, None),
            ))),
        )
    }

    /// [`Plan::is_not_substring_of`] over the set a `distinct`
    /// [`RuleOperation`](crate::RuleOperation) produces for `set_id` —
    /// the code form of `value: $id`, `$` included. The leaf is
    /// symbolic: valid only inside
    /// [`Rule::record_data`](crate::Rule::record_data), which binds it
    /// to the evaluated set — `collect` rejects it with
    /// `InvalidDefinition`.
    pub fn is_not_substring_of_operation(
        name: impl Into<String>,
        set_id: impl Into<String>,
    ) -> Self {
        Self::string_leaf(
            name.into(),
            StringPredicate::NotSubstringOf(SubstringCandidates::Operation(set_id.into())),
        )
    }

    /// Fails a row when the named column's cell keys a group that
    /// contains `value` — the cell is the group key looked up in
    /// `groups`, and membership compares byte-exact: `%`, `_`, and
    /// `""` are ordinary set members, never LIKE wildcards. A null
    /// key reads the empty group, so it passes. The column must be
    /// `Utf8`/`LargeUtf8`.
    pub fn contains_grouped(
        name: impl Into<String>,
        value: impl Into<String>,
        groups: Arc<GroupedDistinctValues>,
    ) -> Self {
        Self::grouped_contains(name.into(), value.into(), groups, false)
    }

    /// Complement of [`Plan::contains_grouped`]: a row fails when
    /// `value` is absent from the group its `name` key cell selects —
    /// a null key, which reads the empty group, fails.
    pub fn does_not_contain_grouped(
        name: impl Into<String>,
        value: impl Into<String>,
        groups: Arc<GroupedDistinctValues>,
    ) -> Self {
        Self::grouped_contains(name.into(), value.into(), groups, true)
    }

    /// [`Plan::contains_grouped`] over the groups a grouped `distinct`
    /// [`RuleOperation`](crate::RuleOperation) produces for `set_id`
    /// — the code form of `name: $id`, `$` included. The rule binds
    /// the leaf's group-key column from the operation's `group` and
    /// `set_id` to the evaluated sets. Symbolic like
    /// [`Plan::is_not_substring_of_operation`]: valid only inside
    /// [`Rule::record_data`](crate::Rule::record_data); `collect`
    /// rejects it with `InvalidDefinition`.
    pub fn contains_grouped_operation(set_id: impl Into<String>, value: impl Into<String>) -> Self {
        Self::grouped_contains_op(set_id.into(), value.into(), false)
    }

    /// Complement of [`Plan::contains_grouped_operation`], sharing its
    /// symbolic binding and byte-exact membership — a row fails when
    /// `value` is absent from the group its key selects, a null key
    /// failing like an empty group.
    pub fn does_not_contain_grouped_operation(
        set_id: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        Self::grouped_contains_op(set_id.into(), value.into(), true)
    }

    /// [`Plan::contains_grouped`] compared case-insensitively under
    /// Unicode lowercase folding.
    pub fn contains_case_insensitive_grouped(
        name: impl Into<String>,
        value: impl Into<String>,
        groups: Arc<GroupedDistinctValues>,
    ) -> Self {
        Self::grouped_contains_ci(name.into(), value.into(), groups, false, true)
    }

    /// Complement of [`Plan::contains_case_insensitive_grouped`] — a
    /// row fails when `value` is absent from the group its key
    /// selects under Unicode lowercase folding.
    pub fn does_not_contain_case_insensitive_grouped(
        name: impl Into<String>,
        value: impl Into<String>,
        groups: Arc<GroupedDistinctValues>,
    ) -> Self {
        Self::grouped_contains_ci(name.into(), value.into(), groups, true, true)
    }

    /// [`Plan::contains_grouped_operation`] compared case-insensitively
    /// under Unicode lowercase folding, sharing its symbolic binding.
    pub fn contains_case_insensitive_grouped_operation(
        set_id: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        Self::grouped_contains_op_ci(set_id.into(), value.into(), false, true)
    }

    /// Complement of
    /// [`Plan::contains_case_insensitive_grouped_operation`] — a row
    /// fails when `value` is absent from the group its key selects
    /// under Unicode lowercase folding.
    pub fn does_not_contain_case_insensitive_grouped_operation(
        set_id: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        Self::grouped_contains_op_ci(set_id.into(), value.into(), true, true)
    }

    fn grouped_contains(
        name: String,
        value: String,
        groups: Arc<GroupedDistinctValues>,
        negated: bool,
    ) -> Self {
        Self::grouped_contains_ci(name, value, groups, negated, false)
    }

    /// [`Plan::contains_grouped`] — or its complement with `negated`
    /// set — compared case-insensitively under Unicode lowercase
    /// folding when `case_insensitive` is set.
    fn grouped_contains_ci(
        name: String,
        value: String,
        groups: Arc<GroupedDistinctValues>,
        negated: bool,
        case_insensitive: bool,
    ) -> Self {
        Self::string_leaf(
            name,
            StringPredicate::GroupedContains {
                negated,
                case_insensitive,
                value,
                groups,
            },
        )
    }

    fn grouped_contains_op(set_id: String, value: String, negated: bool) -> Self {
        Self::grouped_contains_op_ci(set_id, value, negated, false)
    }

    fn grouped_contains_op_ci(
        set_id: String,
        value: String,
        negated: bool,
        case_insensitive: bool,
    ) -> Self {
        Self::string_leaf(
            set_id,
            StringPredicate::GroupedContainsOperation {
                negated,
                case_insensitive,
                value,
            },
        )
    }

    /// Fails a row when the named column's cell is longer than
    /// `threshold` Unicode scalar values — not bytes. `threshold`
    /// must be non-negative. Null cells pass; an empty cell has
    /// length 0.
    pub fn longer_than(name: impl Into<String>, threshold: i64) -> Result<Self, EvaluationError> {
        Ok(Self::string_leaf(
            name.into(),
            StringPredicate::LongerThan(Self::length_threshold(threshold)?),
        ))
    }

    /// Fails a row when the named column's cell is `threshold`
    /// Unicode scalar values long or longer — [`Plan::longer_than`]
    /// with the boundary included.
    pub fn longer_than_or_equal_to(
        name: impl Into<String>,
        threshold: i64,
    ) -> Result<Self, EvaluationError> {
        Ok(Self::string_leaf(
            name.into(),
            StringPredicate::LongerThanOrEqualTo(Self::length_threshold(threshold)?),
        ))
    }

    /// Fails a row when the named column's cell is shorter than
    /// `threshold` Unicode scalar values — an empty cell (length 0)
    /// fails for any positive `threshold`; null cells pass.
    pub fn shorter_than(name: impl Into<String>, threshold: i64) -> Result<Self, EvaluationError> {
        Ok(Self::string_leaf(
            name.into(),
            StringPredicate::ShorterThan(Self::length_threshold(threshold)?),
        ))
    }

    /// Fails a row when the named column's cell is `threshold` Unicode
    /// scalar values long or shorter — [`Plan::shorter_than`] with the
    /// boundary included.
    pub fn shorter_than_or_equal_to(
        name: impl Into<String>,
        threshold: i64,
    ) -> Result<Self, EvaluationError> {
        Ok(Self::string_leaf(
            name.into(),
            StringPredicate::ShorterThanOrEqualTo(Self::length_threshold(threshold)?),
        ))
    }

    /// Fails a row when the named column's non-empty cell length
    /// differs from `operand` — a fixed threshold in Unicode scalar
    /// values or another column's cell length. A null or empty `name`
    /// cell passes, and a null column operand cell passes; an empty
    /// operand cell has length 0. `Threshold` must fit the `i64`
    /// range.
    pub fn has_not_equal_length(
        name: impl Into<String>,
        operand: LengthOperand,
    ) -> Result<Self, EvaluationError> {
        if let LengthOperand::Threshold(threshold) = operand {
            if threshold > i64::MAX as u64 {
                return Err(EvaluationError::InvalidDefinition {
                    reason: format!("the length threshold {threshold} is out of range"),
                });
            }
        }
        Ok(Self::string_leaf(
            name.into(),
            StringPredicate::EqualLength {
                negated: true,
                operand,
            },
        ))
    }

    /// Complement of [`Plan::has_not_equal_length`] — a row fails
    /// when the named column's non-empty cell length equals
    /// `operand`, sharing the `pass` outcome for a null or empty
    /// `name` cell and a null column operand cell.
    pub fn has_equal_length(
        name: impl Into<String>,
        operand: LengthOperand,
    ) -> Result<Self, EvaluationError> {
        if let LengthOperand::Threshold(threshold) = operand {
            if threshold > i64::MAX as u64 {
                return Err(EvaluationError::InvalidDefinition {
                    reason: format!("the length threshold {threshold} is out of range"),
                });
            }
        }
        Ok(Self::string_leaf(
            name.into(),
            StringPredicate::EqualLength {
                negated: false,
                operand,
            },
        ))
    }

    fn split_separator(separator: String) -> Result<String, EvaluationError> {
        if separator.is_empty() {
            return Err(EvaluationError::InvalidDefinition {
                reason: "the split separator must be non-empty".to_string(),
            });
        }
        Ok(separator)
    }

    fn length_threshold(threshold: i64) -> Result<u64, EvaluationError> {
        u64::try_from(threshold).map_err(|_| EvaluationError::InvalidDefinition {
            reason: format!("the length threshold must be non-negative, got {threshold}"),
        })
    }

    fn string_leaf(name: String, predicate: StringPredicate) -> Self {
        Self::string_check(StringCheck::new(name, predicate))
    }

    /// Fails a row when the named column's date cell compares equal
    /// to `operand` at `component` granularity — `Auto` uses the
    /// shared precision of both values. Rows not comparable — a
    /// missing, empty, or unparseable cell on either side — pass.
    /// The column must be `Utf8`/`LargeUtf8`.
    pub fn date_equal_to(
        name: impl Into<String>,
        operand: DateOperand,
        component: DateComponent,
    ) -> Result<Self, EvaluationError> {
        Self::date_comparison(Operator::EqualTo, name.into(), operand, component)
    }

    /// Fails a row when the named column's date cell does not compare
    /// equal to `operand` at `component` granularity — a row with a
    /// missing, empty, or invalid value on either side fails,
    /// including two invalid values; only a row absent on both
    /// sides passes. Two valid dates sharing no precision also
    /// pass.
    pub fn date_not_equal_to(
        name: impl Into<String>,
        operand: DateOperand,
        component: DateComponent,
    ) -> Result<Self, EvaluationError> {
        Self::date_comparison(Operator::NotEqualTo, name.into(), operand, component)
    }

    /// Fails a row when the named column's date cell compares later
    /// than `operand` at `component` granularity.
    pub fn date_greater_than(
        name: impl Into<String>,
        operand: DateOperand,
        component: DateComponent,
    ) -> Result<Self, EvaluationError> {
        Self::date_comparison(Operator::GreaterThan, name.into(), operand, component)
    }

    /// Fails a row when the named column's date cell compares later
    /// than or equal to `operand` at `component` granularity.
    pub fn date_greater_than_or_equal_to(
        name: impl Into<String>,
        operand: DateOperand,
        component: DateComponent,
    ) -> Result<Self, EvaluationError> {
        Self::date_comparison(
            Operator::GreaterThanOrEqualTo,
            name.into(),
            operand,
            component,
        )
    }

    /// Fails a row when the named column's date cell compares earlier
    /// than `operand` at `component` granularity.
    pub fn date_less_than(
        name: impl Into<String>,
        operand: DateOperand,
        component: DateComponent,
    ) -> Result<Self, EvaluationError> {
        Self::date_comparison(Operator::LessThan, name.into(), operand, component)
    }

    /// Fails a row when the named column's date cell compares earlier
    /// than or equal to `operand` at `component` granularity.
    pub fn date_less_than_or_equal_to(
        name: impl Into<String>,
        operand: DateOperand,
        component: DateComponent,
    ) -> Result<Self, EvaluationError> {
        Self::date_comparison(Operator::LessThanOrEqualTo, name.into(), operand, component)
    }

    /// Fails a row when the named column's cell is not a valid ISO
    /// 8601 date — a missing or empty cell fails as well.
    pub fn invalid_date(name: impl Into<String>) -> Self {
        Self::date(DateCheck::validity(name.into(), DateValidity::InvalidDate))
    }

    /// Fails a row when the named column's cell is a complete ISO
    /// 8601 date — a missing, empty, or partial cell passes.
    pub fn is_complete_date(name: impl Into<String>) -> Self {
        Self::date(DateCheck::validity(
            name.into(),
            DateValidity::IsCompleteDate,
        ))
    }

    /// Fails a row when the named column's cell is not a complete
    /// ISO 8601 date — a missing, empty, or partial cell fails as
    /// well.
    pub fn is_incomplete_date(name: impl Into<String>) -> Self {
        Self::date(DateCheck::validity(
            name.into(),
            DateValidity::IsIncompleteDate,
        ))
    }

    /// Fails a row when the named column's cell is not a valid ISO
    /// 8601 date interval — a missing or empty cell fails as well.
    pub fn invalid_date_interval(name: impl Into<String>) -> Self {
        Self::date(DateCheck::validity(
            name.into(),
            DateValidity::InvalidDateInterval,
        ))
    }

    /// Fails a row when the named column's populated cell is not a
    /// valid ISO 8601 duration; `negative: true` also admits a
    /// leading `-`. A missing cell passes and an empty cell fails.
    pub fn invalid_duration(name: impl Into<String>, negative: bool) -> Self {
        Self::date(DateCheck::validity(
            name.into(),
            DateValidity::InvalidDuration { negative },
        ))
    }

    /// Fails a row when an adjacent pair of the enumerated column
    /// series named by `name` goes from missing to populated — the
    /// later column is populated while the earlier one is not.
    /// `name` is the series base (such as `"TSVAL"`): the series
    /// selects, from the table's schema, the base column plus every
    /// column named `name` followed by ASCII digits only, matching
    /// the base with ASCII case folded and ordered base first then
    /// by numeric suffix regardless of schema order. A series of
    /// zero or one columns can never fail. A null, empty-string, or
    /// `NaN` cell counts as missing. Selected columns must be
    /// `Utf8`, `LargeUtf8`, `Int64`, `Float32`, `Float64`, or
    /// supported `Decimal128`.
    pub fn inconsistent_enumerated_columns(name: impl Into<String>) -> Self {
        Self::enumerated(EnumeratedCheck::new(
            name.into(),
            EnumeratedPredicate::Inconsistent,
        ))
    }

    /// Fails a row when no column of the enumerated series named by
    /// `name` holds a non-empty cell exactly equal to `value` —
    /// case-sensitive, no trimming. A row where every cell is
    /// missing fails, as does every row when the series selects no
    /// columns or `value` is empty. The series resolves like
    /// [`Plan::inconsistent_enumerated_columns`]; selected columns
    /// must be `Utf8` or `LargeUtf8`.
    pub fn not_in_enumerated_columns(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self::enumerated(EnumeratedCheck::new(
            name.into(),
            EnumeratedPredicate::NotIn(value.into()),
        ))
    }

    /// Fails every row whose `(name, keys...)` column tuple repeats
    /// anywhere in the table — uniqueness state spans all input
    /// batches, so a duplicate in a later batch flags a row in an
    /// earlier one. An empty `keys` checks `name` alone. Arrow
    /// nulls and `""` cells fold into one missing key component;
    /// `NaN` counts as missing and `-0.0` equals `0.0`. Every key
    /// column must be `Utf8`/`LargeUtf8`, `Int64`, `Float32`, `Float64`,
    /// or supported `Decimal128`. Decimal keys compare as exact decimal
    /// values independent of insignificant fractional zeroes.
    pub fn is_not_unique_set(name: impl Into<String>, keys: Vec<String>) -> Self {
        Self::table_check(TableCheck::new(
            TableOperator::UniqueSet { negated: true },
            name.into(),
            keys,
        ))
    }

    /// Complement of [`Plan::is_not_unique_set`] — fails every row
    /// whose `(name, keys...)` column tuple occurs exactly once in
    /// the table, so duplicated tuples pass and singletons fail.
    /// Shares the key columns, null/`""` folding, and type contract
    /// of [`Plan::is_not_unique_set`].
    pub fn is_unique_set(name: impl Into<String>, keys: Vec<String>) -> Self {
        Self::table_check(TableCheck::new(
            TableOperator::UniqueSet { negated: false },
            name.into(),
            keys,
        ))
    }

    /// Fails every row that breaks the 1-to-1 mapping between `name`
    /// and the `columns` tuple: a `name` cell paired with different
    /// tuples, or a tuple paired with different `name` cells, fails
    /// every involved row in either direction. Rows repeating an
    /// identical pair do not collide. `columns` must be non-empty.
    /// Uses the declared comparison columns present in the table.
    /// Rows skip when `name` or all comparison columns are absent.
    /// Null and `""` cells fold into one missing component.
    pub fn is_not_unique_relationship(
        name: impl Into<String>,
        columns: Vec<String>,
    ) -> Result<Self, EvaluationError> {
        if columns.is_empty() {
            return Err(EvaluationError::InvalidDefinition {
                reason: "a relationship check needs at least one paired column".to_string(),
            });
        }
        Ok(Self::table_check(TableCheck::new(
            TableOperator::UniqueRelationship { negated: true },
            name.into(),
            columns,
        )))
    }

    /// Complement of [`Plan::is_not_unique_relationship`] — fails
    /// every row that does not break the 1-to-1 mapping between
    /// `name` and the `columns` tuple, so rows involved in a
    /// cardinality conflict pass. `columns` must be non-empty.
    pub fn is_unique_relationship(
        name: impl Into<String>,
        columns: Vec<String>,
    ) -> Result<Self, EvaluationError> {
        if columns.is_empty() {
            return Err(EvaluationError::InvalidDefinition {
                reason: "a relationship check needs at least one paired column".to_string(),
            });
        }
        Ok(Self::table_check(TableCheck::new(
            TableOperator::UniqueRelationship { negated: false },
            name.into(),
            columns,
        )))
    }

    /// Fails a row whose `(name, within)` value tuple appears more
    /// than `threshold` times across the whole table; `threshold`
    /// must be a positive integer. A missing (`null` or `NaN`)
    /// `name` or `within` cell still counts; `""` stays a distinct
    /// value.
    pub fn present_on_multiple_rows_within(
        name: impl Into<String>,
        within: impl Into<String>,
        threshold: i64,
    ) -> Result<Self, EvaluationError> {
        Self::multiple_rows_within(name.into(), within.into(), threshold, false)
    }

    /// Complement of [`Plan::present_on_multiple_rows_within`] —
    /// fails a row whose `(name, within)` tuple appears at most
    /// `threshold` times, so singleton groups are flagged and
    /// over-threshold groups pass.
    pub fn not_present_on_multiple_rows_within(
        name: impl Into<String>,
        within: impl Into<String>,
        threshold: i64,
    ) -> Result<Self, EvaluationError> {
        Self::multiple_rows_within(name.into(), within.into(), threshold, true)
    }

    /// Fails every row when all `name` cells in the table are equal
    /// — including all missing (null or `NaN`); a `""` cell stays a
    /// distinct value, so a mix of `""` and another value passes.
    pub fn has_same_values(name: impl Into<String>) -> Self {
        Self::table_check(TableCheck::new(
            TableOperator::HasSameValues { negated: false },
            name.into(),
            Vec::new(),
        ))
    }

    /// Complement of [`Plan::has_same_values`] — fails every row when
    /// the `name` cells take two or more distinct values; uniform,
    /// single-row, and empty tables pass. Missing (null or `NaN`)
    /// cells fold into one value and `""` stays distinct, exactly
    /// like [`Plan::has_same_values`].
    pub fn has_different_values(name: impl Into<String>) -> Self {
        Self::table_check(TableCheck::new(
            TableOperator::HasSameValues { negated: true },
            name.into(),
            Vec::new(),
        ))
    }

    /// Groups records by the `keys` column tuple and fails every
    /// participating row in a group where `name` takes more than
    /// one distinct value — a missing `name` cell counts as a
    /// distinct value. `keys` must be non-empty. `where_populated`
    /// restricts participation to rows where `name` and every key
    /// column are populated; `where_populated_columns` — `None`
    /// for none, an explicit empty list is invalid — additionally
    /// requires every listed column populated. Excluded rows pass.
    pub fn is_inconsistent_across_dataset(
        name: impl Into<String>,
        keys: Vec<String>,
        where_populated: bool,
        where_populated_columns: Option<Vec<String>>,
    ) -> Result<Self, EvaluationError> {
        if keys.is_empty() {
            return Err(EvaluationError::InvalidDefinition {
                reason: "an inconsistency check needs at least one key column".to_string(),
            });
        }
        if matches!(&where_populated_columns, Some(columns) if columns.is_empty()) {
            return Err(EvaluationError::InvalidDefinition {
                reason: "where_populated_columns must be non-empty".to_string(),
            });
        }
        Ok(Self::table_check(TableCheck::inconsistent(
            name.into(),
            keys,
            where_populated,
            where_populated_columns.unwrap_or_default(),
        )))
    }

    /// Fails every row when the `name` column's non-empty values do
    /// not cover every element of the required list `values` — a
    /// whole-table `not_contains_all`: the same outcome lands on
    /// every row of every batch. Null and `""` cells drop out of the
    /// observed set; case and whitespace compare verbatim. Each
    /// element counts, so a duplicated required element or a
    /// required `""` can never be fully matched; an empty `values`
    /// list passes every row. The
    /// column must be `Utf8`/`LargeUtf8`.
    pub fn not_contains_all(
        name: impl Into<String>,
        values: impl IntoIterator<Item = String>,
    ) -> Self {
        Self::table_set(
            TableSetOperator::NotContainsAll,
            name.into(),
            TableSetOperand::Values(values.into_iter().collect()),
        )
    }

    /// Complement of [`Plan::not_contains_all`] — fails every row
    /// when the `name` column's non-empty values cover every element
    /// of the required list `values`. Shares the whole-table
    /// outcome, the verbatim comparison, and the duplicate/empty
    /// element contract of [`Plan::not_contains_all`].
    pub fn contains_all(name: impl Into<String>, values: impl IntoIterator<Item = String>) -> Self {
        Self::table_set(
            TableSetOperator::ContainsAll,
            name.into(),
            TableSetOperand::Values(values.into_iter().collect()),
        )
    }

    /// Fails every row when the non-empty `name` values and the
    /// fixed list `values` share no element — a whole-table
    /// `shares_no_elements_with` decided once over all batches.
    /// Null and `""` entries drop out of both sets; duplicates and
    /// order never matter. An empty left set fails. The column must
    /// be `Utf8`/`LargeUtf8`.
    pub fn shares_no_elements_with(
        name: impl Into<String>,
        values: impl IntoIterator<Item = String>,
    ) -> Self {
        Self::table_set(
            TableSetOperator::SharesNoElementsWith,
            name.into(),
            TableSetOperand::Values(values.into_iter().collect()),
        )
    }

    /// [`Plan::shares_no_elements_with`] reading the right set from
    /// another column of the same table — all of its batches.
    pub fn shares_no_elements_with_column(
        name: impl Into<String>,
        column: impl Into<String>,
    ) -> Self {
        Self::table_set(
            TableSetOperator::SharesNoElementsWith,
            name.into(),
            TableSetOperand::Column(column.into()),
        )
    }

    /// Complement of [`Plan::shares_no_elements_with`] — fails
    /// every row when the non-empty `name` values and the fixed list
    /// `values` share at least one element. Null and `""` entries
    /// drop out of both sets; an empty left set passes. The column
    /// must be `Utf8`/`LargeUtf8`.
    pub fn shares_at_least_one_element_with(
        name: impl Into<String>,
        values: impl IntoIterator<Item = String>,
    ) -> Self {
        Self::table_set(
            TableSetOperator::SharesAtLeastOneElementWith,
            name.into(),
            TableSetOperand::Values(values.into_iter().collect()),
        )
    }

    /// [`Plan::shares_at_least_one_element_with`] reading the right
    /// set from another column of the same table — all of its
    /// batches.
    pub fn shares_at_least_one_element_with_column(
        name: impl Into<String>,
        column: impl Into<String>,
    ) -> Self {
        Self::table_set(
            TableSetOperator::SharesAtLeastOneElementWith,
            name.into(),
            TableSetOperand::Column(column.into()),
        )
    }

    /// Fails every row when the non-empty `name` values and the
    /// fixed list `values` share exactly one distinct element —
    /// repeated occurrences of the same shared member still count
    /// once. Null and `""` entries drop out of both sets; zero or
    /// two-or-more shared elements pass. The column must be
    /// `Utf8`/`LargeUtf8`.
    pub fn shares_exactly_one_element_with(
        name: impl Into<String>,
        values: impl IntoIterator<Item = String>,
    ) -> Self {
        Self::table_set(
            TableSetOperator::SharesExactlyOneElementWith,
            name.into(),
            TableSetOperand::Values(values.into_iter().collect()),
        )
    }

    /// [`Plan::shares_exactly_one_element_with`] reading the right
    /// set from another column of the same table — all of its
    /// batches.
    pub fn shares_exactly_one_element_with_column(
        name: impl Into<String>,
        column: impl Into<String>,
    ) -> Self {
        Self::table_set(
            TableSetOperator::SharesExactlyOneElementWith,
            name.into(),
            TableSetOperand::Column(column.into()),
        )
    }

    /// Fails every row when the non-empty `name` values, in input
    /// order, do not form an ordered subset of the fixed list
    /// `values` — a whole-table `is_not_ordered_subset_of`. Each
    /// right value keeps its first match position and each left
    /// value must land strictly later than the previous one; a left
    /// value with no right counterpart fails, as does a repeat that
    /// cannot advance. Null and `""` entries drop out of both sides;
    /// an empty left set passes. The column must be
    /// `Utf8`/`LargeUtf8`.
    pub fn is_not_ordered_subset_of(
        name: impl Into<String>,
        values: impl IntoIterator<Item = String>,
    ) -> Self {
        Self::table_set(
            TableSetOperator::IsNotOrderedSubsetOf,
            name.into(),
            TableSetOperand::Values(values.into_iter().collect()),
        )
    }

    /// [`Plan::is_not_ordered_subset_of`] reading the right
    /// sequence from another column of the same table — all of its
    /// batches, in Arrow input order.
    pub fn is_not_ordered_subset_of_column(
        name: impl Into<String>,
        column: impl Into<String>,
    ) -> Self {
        Self::table_set(
            TableSetOperator::IsNotOrderedSubsetOf,
            name.into(),
            TableSetOperand::Column(column.into()),
        )
    }

    /// Complement of [`Plan::is_not_ordered_subset_of`] — fails
    /// every row when the non-empty `name` values, in input order,
    /// form an ordered subset of the fixed list `values`. Shares
    /// the first-match positions, strict advancement, and null/`""`
    /// handling of [`Plan::is_not_ordered_subset_of`].
    pub fn is_ordered_subset_of(
        name: impl Into<String>,
        values: impl IntoIterator<Item = String>,
    ) -> Self {
        Self::table_set(
            TableSetOperator::IsOrderedSubsetOf,
            name.into(),
            TableSetOperand::Values(values.into_iter().collect()),
        )
    }

    /// [`Plan::is_ordered_subset_of`] reading the right sequence
    /// from another column of the same table — all of its batches,
    /// in Arrow input order.
    pub fn is_ordered_subset_of_column(name: impl Into<String>, column: impl Into<String>) -> Self {
        Self::table_set(
            TableSetOperator::IsOrderedSubsetOf,
            name.into(),
            TableSetOperand::Column(column.into()),
        )
    }

    fn table_set(operator: TableSetOperator, name: String, right: TableSetOperand<String>) -> Self {
        Self::table_check(WholeTableCheck::Set(TableSetCheck {
            operator,
            name,
            right,
        }))
    }

    /// Fails every non-empty `name` row of a `within` group whose
    /// input-order cell sequence contains a descending adjacent pair.
    /// A null target cell breaks the comparison but retains its row;
    /// null group keys form a group and remain distinct from
    /// empty-string keys, and an empty `name` cell participates in
    /// text order.
    /// Groups are formed over the table's batches in input order; both
    /// sides render as text and compare as unsigned decimal numbers
    /// when both match `^[0-9]+(\.[0-9]+)?$`, byte order otherwise.
    /// `within` must be non-empty; every column must be
    /// `Utf8`/`LargeUtf8`/`Int64`/`Float32`/`Float64`/supported
    /// `Decimal128`.
    ///
    /// # Errors
    ///
    /// `InvalidDefinition` when `within` is empty.
    pub fn is_not_ordered_set(
        name: impl Into<String>,
        within: Vec<String>,
    ) -> Result<Self, EvaluationError> {
        if within.is_empty() {
            return Err(EvaluationError::InvalidDefinition {
                reason: "an ordered-set check needs at least one group column".to_string(),
            });
        }
        Ok(Self::table_check(OrderCheck {
            name: name.into(),
            within,
            mode: OrderMode::OrderedSet { descending: false },
            negated: true,
        }))
    }

    /// Positive complement of [`Plan::is_not_ordered_set`]: fails
    /// every non-empty `name` row of a `within` group whose
    /// input-order cell sequence has no descending adjacent pair.
    ///
    /// # Errors
    ///
    /// `InvalidDefinition` when `within` is empty.
    pub fn is_ordered_set(
        name: impl Into<String>,
        within: Vec<String>,
    ) -> Result<Self, EvaluationError> {
        if within.is_empty() {
            return Err(EvaluationError::InvalidDefinition {
                reason: "an ordered-set check needs at least one group column".to_string(),
            });
        }
        Ok(Self::table_check(OrderCheck {
            name: name.into(),
            within,
            mode: OrderMode::OrderedSet { descending: false },
            negated: false,
        }))
    }

    /// Fails every non-empty `name` row when the whole table's
    /// input-order cell sequence has no violating adjacent pair — the
    /// positive `is_ordered_by` polarity over a single whole-table
    /// group, ascending when `descending` is `false`.
    pub fn is_ordered_by(name: impl Into<String>, descending: bool) -> Self {
        Self::table_check(OrderCheck {
            name: name.into(),
            within: Vec::new(),
            mode: OrderMode::OrderedSet { descending },
            negated: false,
        })
    }

    /// Negative complement of [`Plan::is_ordered_by`]: fails every
    /// non-empty `name` row when the whole table's input-order cell
    /// sequence contains a violating adjacent pair.
    pub fn is_not_ordered_by(name: impl Into<String>, descending: bool) -> Self {
        Self::table_check(OrderCheck {
            name: name.into(),
            within: Vec::new(),
            mode: OrderMode::OrderedSet { descending },
            negated: true,
        })
    }

    /// Fails a `name` row whose decimal-integer cell is not the
    /// 1-based rank of its row inside its `within` group sorted by
    /// `value` — each [`SortKey`] applies its `descending` direction
    /// and `nulls_first` placement, and null placement is independent
    /// of direction. Ties keep input order. A null, nonmatching, or
    /// nonparticipating-capture `name` cell occupies its rank and
    /// passes; every other non-integer `name` cell — including a
    /// present NaN — is an evaluation error. `regex` (a `re` search
    /// pattern, compiled once at construction) extracts the number
    /// from a text target and must contain a capture group; a `regex`
    /// target column must be `Utf8`/`LargeUtf8`. `within` and `value`
    /// must be non-empty; every column must be
    /// `Utf8`/`LargeUtf8`/`Int64`/`Float32`/`Float64`/supported
    /// `Decimal128`.
    ///
    /// # Errors
    ///
    /// `InvalidDefinition` when `within` or `value` is empty, or when
    /// `regex` is malformed, uses an unsupported construct, or
    /// declares no capture group.
    pub fn target_is_not_sorted_by(
        name: impl Into<String>,
        within: Vec<String>,
        value: Vec<SortKey>,
        regex: Option<&str>,
        strict_incremental_ordering: bool,
    ) -> Result<Self, EvaluationError> {
        Self::target_sorted_by(
            name,
            within,
            value,
            regex,
            strict_incremental_ordering,
            true,
        )
    }

    /// Positive complement of [`Plan::target_is_not_sorted_by`]:
    /// fails a `name` row whose decimal-integer cell equals the
    /// 1-based rank of its row inside its `within` group sorted by
    /// `value`.
    ///
    /// # Errors
    ///
    /// `InvalidDefinition` under the same operand contract as
    /// [`Plan::target_is_not_sorted_by`].
    pub fn target_is_sorted_by(
        name: impl Into<String>,
        within: Vec<String>,
        value: Vec<SortKey>,
        regex: Option<&str>,
        strict_incremental_ordering: bool,
    ) -> Result<Self, EvaluationError> {
        Self::target_sorted_by(
            name,
            within,
            value,
            regex,
            strict_incremental_ordering,
            false,
        )
    }

    fn target_sorted_by(
        name: impl Into<String>,
        within: Vec<String>,
        value: Vec<SortKey>,
        regex: Option<&str>,
        strict_incremental_ordering: bool,
        negated: bool,
    ) -> Result<Self, EvaluationError> {
        if within.is_empty() {
            return Err(EvaluationError::InvalidDefinition {
                reason: "a sorted-by check needs at least one group column".to_string(),
            });
        }
        if value.is_empty() {
            return Err(EvaluationError::InvalidDefinition {
                reason: "a sorted-by check needs at least one sort column".to_string(),
            });
        }
        let regex = regex
            .map(|source| {
                Pattern::compile_search(source)
                    .map_err(|error| match error {
                        PatternError::Invalid(reason) | PatternError::Unsupported(reason) => {
                            EvaluationError::InvalidDefinition { reason }
                        }
                    })
                    .and_then(|pattern| {
                        if pattern.has_capture() {
                            Ok(Arc::new(pattern))
                        } else {
                            Err(EvaluationError::InvalidDefinition {
                                reason: "a regular expression for target_is_sorted_by \
                                         must contain a capture group"
                                    .to_string(),
                            })
                        }
                    })
            })
            .transpose()?;
        Ok(Self::table_check(OrderCheck {
            name: name.into(),
            within,
            mode: OrderMode::TargetSortedBy {
                value,
                regex,
                strict_incremental_ordering,
            },
            negated,
        }))
    }

    /// Fails a row that has a next row in its `within` group when
    /// the current row's `name` cell does not equal that next row's
    /// `value` cell — including when either side is missing. Groups
    /// sort by `ordering` ascending (strings lexically, numbers
    /// numerically, nulls last, equal ranks keep input order) and
    /// outcomes land on the original rows. `name` and `value` must
    /// share a logical domain: string widths together, binary float
    /// widths together (Float32 widening exactly), supported Decimal128
    /// types together as exact decimal values, or integer. Decimal128
    /// equality is independent of insignificant fractional zeroes.
    pub fn does_not_have_next_corresponding_record(
        name: impl Into<String>,
        value: impl Into<String>,
        within: impl Into<String>,
        ordering: impl Into<String>,
    ) -> Self {
        Self::table_check(AdjacentRows::NextCorrespondingRecord {
            name: name.into(),
            value: value.into(),
            within: within.into(),
            ordering: ordering.into(),
            negated: true,
        })
    }

    /// Positive complement of
    /// [`Plan::does_not_have_next_corresponding_record`]: fails a row
    /// that has a next row in its `within` group when the current
    /// row's `name` cell equals that next row's `value` cell. A
    /// group-final row always passes.
    pub fn has_next_corresponding_record(
        name: impl Into<String>,
        value: impl Into<String>,
        within: impl Into<String>,
        ordering: impl Into<String>,
    ) -> Self {
        Self::table_check(AdjacentRows::NextCorrespondingRecord {
            name: name.into(),
            value: value.into(),
            within: within.into(),
            ordering: ordering.into(),
            negated: false,
        })
    }

    /// Fails a row that has a next row in its `within` group when
    /// the current row's `name` cell is missing or empty. Groups
    /// sort by `ordering` like
    /// [`Plan::does_not_have_next_corresponding_record`]; `None`
    /// keeps the Arrow input order. A group-final row always
    /// passes.
    pub fn empty_within_except_last_row(
        name: impl Into<String>,
        within: impl Into<String>,
        ordering: Option<String>,
    ) -> Self {
        Self::table_check(AdjacentRows::EmptyWithinExceptLastRow {
            name: name.into(),
            value: within.into(),
            ordering,
            negated: false,
        })
    }

    /// Complement of [`Plan::empty_within_except_last_row`]: fails a
    /// row that has a next row in its `within` group when the current
    /// row's `name` cell is present and non-empty. A group-final row
    /// always passes.
    pub fn non_empty_within_except_last_row(
        name: impl Into<String>,
        within: impl Into<String>,
        ordering: Option<String>,
    ) -> Self {
        Self::table_check(AdjacentRows::EmptyWithinExceptLastRow {
            name: name.into(),
            value: within.into(),
            ordering,
            negated: true,
        })
    }

    fn multiple_rows_within(
        name: String,
        within: String,
        threshold: i64,
        negated: bool,
    ) -> Result<Self, EvaluationError> {
        let threshold = u64::try_from(threshold)
            .ok()
            .filter(|threshold| *threshold >= 1)
            .ok_or_else(|| EvaluationError::InvalidDefinition {
                reason: format!("the row threshold must be a positive integer, got {threshold}"),
            })?;
        Ok(Self::table_check(TableCheck::new(
            TableOperator::MultipleRowsWithin { threshold, negated },
            name,
            vec![within],
        )))
    }

    fn date_comparison(
        operator: Operator,
        name: String,
        operand: DateOperand,
        component: DateComponent,
    ) -> Result<Self, EvaluationError> {
        let operand = match operand {
            DateOperand::Column(name) => ParsedDateOperand::Column(name),
            DateOperand::Literal(text) => {
                ParsedDateOperand::Literal(ParsedDate::parse(&text).ok_or_else(|| {
                    EvaluationError::InvalidDefinition {
                        reason: format!("{text:?} is not a valid date literal"),
                    }
                })?)
            }
        };
        Ok(Self::date(DateCheck::comparison(
            name, operator, component, operand,
        )))
    }

    fn regex_leaf(
        name: String,
        source: &str,
        target: Target,
        fails_on_match: bool,
        case_insensitive: bool,
    ) -> Result<Self, EvaluationError> {
        if matches!(target, Target::Prefix(0) | Target::Suffix(0)) {
            return Err(EvaluationError::InvalidDefinition {
                reason: "the regex width must be a positive integer".to_string(),
            });
        }
        let pattern =
            Pattern::compile_leaf(source, case_insensitive, target).map_err(
                |error| match error {
                    PatternError::Invalid(message) | PatternError::Unsupported(message) => {
                        EvaluationError::InvalidDefinition { reason: message }
                    }
                },
            )?;
        Ok(Self::regex(RegexMatch::new(
            name,
            Arc::new(pattern),
            target,
            fails_on_match,
        )))
    }

    /// Creates a presence leaf on the named column. Internal: YAML
    /// decoding binds these against rule scope and schema metadata.
    pub(crate) fn presence(name: String, operator: PresenceOperator) -> Self {
        Self {
            node: Some(Arc::new(PlanNode::Presence(Presence::new(name, operator)))),
        }
    }

    /// Creates a membership leaf on the named column against a fixed
    /// literal list. Internal: YAML decoding binds these against rule
    /// scope and schema metadata.
    pub(crate) fn membership(name: String, values: Vec<String>, mode: MembershipMode) -> Self {
        Self {
            node: Some(Arc::new(PlanNode::Membership(Membership::new(
                name, values, mode,
            )))),
        }
    }

    /// A fixed-list affix-membership leaf — `width` is validated
    /// before the mode is built.
    fn affix_membership(
        name: String,
        affix: Affix,
        values: Vec<String>,
        negated: bool,
        case_insensitive: bool,
    ) -> Result<Self, EvaluationError> {
        let affix = match affix {
            Affix::Prefix(width) => Affix::Prefix(positive_width(width)?),
            Affix::Suffix(width) => Affix::Suffix(positive_width(width)?),
        };
        Ok(Self::membership(
            name,
            values,
            MembershipMode::Affix {
                affix,
                negated,
                case_insensitive,
            },
        ))
    }

    /// A symbolic membership leaf supplied by a `distinct` operation.
    /// Internal: the public `_operation` factories validate and build
    /// the mode.
    fn operation_set(name: String, id: String, mode: MembershipMode, literal: bool) -> Self {
        Self {
            node: Some(Arc::new(PlanNode::OperationSet(OperationSet {
                name,
                id,
                mode,
                literal,
            }))),
        }
    }

    /// Creates a membership leaf on the named column against a
    /// computed `distinct` set — text values move into a sorted list
    /// carrying the set's working reservation, numeric values share
    /// the typed set itself. Internal: the public `_distinct`
    /// factories supply the result.
    fn distinct_membership(name: String, values: TypedDistinctValues, negated: bool) -> Self {
        let membership = match values {
            TypedDistinctValues::Text(values) => Membership::from_distinct(name, values, negated),
            TypedDistinctValues::Numeric(values) => Membership::shared_numeric(
                name,
                Arc::new(values),
                MembershipMode::Whole {
                    negated,
                    case_insensitive: false,
                },
            ),
        };
        Self {
            node: Some(Arc::new(PlanNode::Membership(membership))),
        }
    }

    /// Creates a membership leaf on the named column against a shared,
    /// already-sorted set — the `distinct` result itself or its folded
    /// copy — so every leaf referencing one set id reuses it.
    /// Internal: the rule layer builds these from [`crate::operations`]
    /// results.
    pub(crate) fn shared_membership(
        name: String,
        list: Arc<crate::check::membership::SortedList>,
        mode: MembershipMode,
    ) -> Self {
        Self {
            node: Some(Arc::new(PlanNode::Membership(Membership::shared(
                name, list, mode,
            )))),
        }
    }

    /// The same leaf over a numeric `distinct` result — shares the
    /// typed set; only a whole-cell case-sensitive mode applies.
    /// Internal: the rule layer builds these from
    /// [`crate::operations`] results.
    pub(crate) fn shared_numeric_membership(
        name: String,
        set: Arc<crate::operations::NumericDistinctValues>,
        mode: MembershipMode,
    ) -> Self {
        Self {
            node: Some(Arc::new(PlanNode::Membership(Membership::shared_numeric(
                name, set, mode,
            )))),
        }
    }

    /// Rebinds an existing membership leaf. Internal: `--` name
    /// expansion shares the leaf's sorted list via `with_name`.
    pub(crate) fn membership_leaf(membership: Membership) -> Self {
        Self {
            node: Some(Arc::new(PlanNode::Membership(membership))),
        }
    }

    pub(crate) fn string_check(leaf: StringCheck) -> Self {
        Self {
            node: Some(Arc::new(PlanNode::StringCheck(leaf))),
        }
    }

    /// Internal: YAML decoding builds these after compiling the pattern.
    pub(crate) fn regex(leaf: RegexMatch) -> Self {
        Self {
            node: Some(Arc::new(PlanNode::Regex(leaf))),
        }
    }

    pub(crate) fn date(check: DateCheck) -> Self {
        Self {
            node: Some(Arc::new(PlanNode::Date(check))),
        }
    }

    pub(crate) fn table_check(check: impl Into<WholeTableCheck>) -> Self {
        Self {
            node: Some(Arc::new(PlanNode::TableCheck(check.into()))),
        }
    }

    /// Internal: reads typed `RowOutcome` codes from an `Int64` column
    /// supplied by the evaluation pipeline.
    pub(crate) fn outcome_column(name: impl Into<String>) -> Self {
        Self {
            node: Some(Arc::new(PlanNode::OutcomeColumn(name.into()))),
        }
    }

    /// Reads user-authored row verdicts from a column in the input table.
    /// `Utf8` and `LargeUtf8` accept exact lowercase `pass`, `fail`, and
    /// `skip`. `Int64` accepts 0 for pass, 1 for fail, and null for skip.
    /// Other values, including null text cells, are evaluation errors.
    pub fn from_outcome(name: impl Into<String>) -> Self {
        Self {
            node: Some(Arc::new(PlanNode::UserOutcome(name.into()))),
        }
    }

    pub(crate) fn enumerated(check: EnumeratedCheck) -> Self {
        Self {
            node: Some(Arc::new(PlanNode::Enumerated(check))),
        }
    }

    /// Fails a row when its cell is (or is not) a valid external
    /// dictionary reference: `operator` is one of the thirteen
    /// `is_{not_}valid_*_reference` names, `options` the adopted
    /// case/filter options. The dictionary itself comes from the
    /// `ReferenceData` supplied at evaluation. An unknown operator or
    /// an inapplicable filter is `InvalidDefinition`.
    pub fn external_dictionary(
        name: impl Into<String>,
        operator: &str,
        options: LookupOptions,
    ) -> Result<Self, EvaluationError> {
        Ok(Self::dictionary_check(DictionaryCheck::new(
            name.into(),
            operator,
            options,
        )?))
    }

    /// A LOINC code lookup leaf whose `version` filter is the `$id`
    /// of a declared dictionary-version operation — bound inside a
    /// rule before evaluation.
    ///
    /// # Errors
    ///
    /// Returns [`EvaluationError::InvalidDefinition`] when `operator`
    /// is not a LOINC code lookup or `filter_id` is not a `$id` name.
    pub fn external_dictionary_with_version_filter(
        name: impl Into<String>,
        operator: &str,
        filter_id: impl Into<String>,
    ) -> Result<Self, EvaluationError> {
        let filter_id = filter_id.into();
        if !filter_id.starts_with('$') {
            return Err(EvaluationError::InvalidDefinition {
                reason: format!("dictionary filter id {filter_id:?} must be a $id reference"),
            });
        }
        Ok(Self::dictionary_check(
            DictionaryCheck::new(
                name.into(),
                operator,
                LookupOptions {
                    case_insensitive: false,
                    filter_attribute: Some("version".to_string()),
                    // The `$id` stands in as the paired literal for
                    // shape validation; `with_filter_id` records it
                    // as the operand to bind.
                    filter_value: Some(filter_id.clone()),
                },
            )?
            .with_filter_id(filter_id)?,
        ))
    }

    /// A leaf broadcasting `outcome` to every row — internal, produced
    /// by binding a dictionary-version `greater_than` comparison.
    pub(crate) fn constant_outcome(outcome: RowOutcome) -> Self {
        Self {
            node: Some(Arc::new(PlanNode::ConstantOutcome(outcome))),
        }
    }

    /// Fails a row whose start-date text names a MedDRA version other
    /// than the latest release available at that date: the YAML
    /// `is_not_latest_available_external_dictionary_version` leaf.
    /// `version` is the declared version — a literal, a per-row
    /// column, or a dictionary-version operation's `$id` bound inside
    /// a rule (a symbolic operand outside a rule is rejected when
    /// evaluation binds). An empty literal or a malformed id is
    /// `InvalidDefinition`. A null start-date cell selects no release
    /// and fails; a malformed date is `IncompatibleTypes`.
    pub fn is_not_latest_available_external_dictionary_version(
        name: impl Into<String>,
        version: MeddraVersionOperand,
    ) -> Result<Self, EvaluationError> {
        Ok(Self::meddra_version(MeddraVersionCheck::new(
            name.into(),
            version,
        )?))
    }

    pub(crate) fn meddra_version(check: MeddraVersionCheck) -> Self {
        Self {
            node: Some(Arc::new(PlanNode::MeddraVersion(check))),
        }
    }

    /// Attaches the applicability guard the rule derives: when the
    /// root is an `all` group carrying an `equal_to` comparison of a
    /// `TSPARMCD` column (bare or `{Name}.`-qualified) against a
    /// non-empty text literal, sibling `MeddraVersion` leaves adopt
    /// `(column, expected)` so only guarded rows parse the date.
    /// Every other shape returns the plan unchanged — nested or
    /// unguarded leaves evaluate every row.
    pub(crate) fn with_meddra_applicability(&self) -> Self {
        let PlanNode::Boolean(boolean) = self.node() else {
            return self.clone();
        };
        if !matches!(boolean.kind(), crate::check::boolean::BooleanKind::All) {
            return self.clone();
        }
        let guard = boolean.children().iter().find_map(|child| {
            let PlanNode::Comparison(comparison) = child.node() else {
                return None;
            };
            if comparison.operator() != Operator::EqualTo {
                return None;
            }
            let Column::Name(name) = comparison.left() else {
                return None;
            };
            if name != "TSPARMCD" && name.rsplit('.').next() != Some("TSPARMCD") {
                return None;
            }
            let Operand::Scalar(scalar) = comparison.right() else {
                return None;
            };
            let (array, _) = scalar.get();
            let expected = match array.data_type() {
                DataType::Utf8 => array
                    .as_any()
                    .downcast_ref::<arrow_array::StringArray>()
                    .filter(|array| !array.is_null(0))
                    .map(|array| array.value(0)),
                DataType::LargeUtf8 => array
                    .as_any()
                    .downcast_ref::<arrow_array::LargeStringArray>()
                    .filter(|array| !array.is_null(0))
                    .map(|array| array.value(0)),
                _ => None,
            }?;
            (!expected.is_empty()).then(|| (name.clone(), expected.to_string()))
        });
        let Some((guard_column, expected)) = guard else {
            return self.clone();
        };
        let children: Vec<Plan> = boolean
            .children()
            .iter()
            .map(|child| match child.node() {
                PlanNode::MeddraVersion(check) if check.applicability_column().is_none() => {
                    Self::meddra_version(
                        check
                            .clone()
                            .with_applicability(guard_column.clone(), expected.clone()),
                    )
                }
                _ => child.clone(),
            })
            .collect();
        Self::all(children)
    }

    /// Rebinds the guarded leaves of a joined `dy` whose target date
    /// column is absent from the target table.
    ///
    /// A root `all` whose direct children carry an `is_complete_date`
    /// leaf on `target` cannot fail on the missing input: the guard
    /// leaf, each `non_empty` leaf of a missing study-day column
    /// paired with a direct comparison of that column against the
    /// `dy` result `id`, and the comparison itself rebind to a
    /// constant `Pass`. Only the exact matched leaves rebind — any
    /// other leaf reading the same names keeps its binding and still
    /// binds/evaluates against the joined view. `has_column` answers
    /// column presence on that view. Returns `None` when the shape
    /// does not match — the caller then reports the missing target
    /// `incomplete` — or the rebound plan plus the guarded names
    /// (`target` included) for `Output Variables` resolution.
    pub(crate) fn bind_absent_dy_target(
        &self,
        target: &str,
        is_result: impl Fn(&str) -> bool,
        has_column: impl Fn(&str) -> bool,
    ) -> Option<(Plan, HashSet<String>)> {
        let PlanNode::Boolean(root) = self.node() else {
            return None;
        };
        let is_date_guard = |node: &PlanNode| matches!(node, PlanNode::Date(date) if date.requires_complete_date(target));
        if !matches!(root.kind(), BooleanKind::All)
            || !root
                .children()
                .iter()
                .any(|child| is_date_guard(child.node()))
        {
            return None;
        }
        let missing_days: HashSet<&str> = root
            .children()
            .iter()
            .filter_map(|child| match child.node() {
                PlanNode::Presence(p)
                    if p.operator() == PresenceOperator::NonEmpty && !has_column(p.name()) =>
                {
                    Some(p.name())
                }
                _ => None,
            })
            .collect();
        let day_operand = |node: &PlanNode| match node {
            PlanNode::Comparison(c) => match (c.left(), c.right()) {
                (Column::Name(day), Operand::Column(Column::Name(id)))
                | (Column::Name(id), Operand::Column(Column::Name(day)))
                    if is_result(id) && missing_days.contains(day.as_str()) =>
                {
                    Some(day.to_owned())
                }
                _ => None,
            },
            _ => None,
        };
        let mut guarded: HashSet<String> = root
            .children()
            .iter()
            .filter_map(|child| day_operand(child.node()))
            .collect();
        guarded.insert(target.to_owned());
        let children = root.children().iter().map(|child| {
            let node = child.node();
            if is_date_guard(node)
                || day_operand(node).is_some()
                || matches!(node, PlanNode::Presence(p) if p.operator() == PresenceOperator::NonEmpty && missing_days.contains(p.name()) && guarded.contains(p.name()))
            {
                Plan::constant_outcome(RowOutcome::Pass)
            } else {
                child.clone()
            }
        });
        let plan = Plan::all(children);
        Some((plan, guarded))
    }

    /// Rebinds guarded missing columns after symbolic name binding.
    ///
    /// An `all` group carrying a missing column's `exists` leaf, or
    /// an `any` group carrying its `not_exists` leaf, can never reach
    /// another leaf that has missing inputs only on guarded columns:
    /// that leaf reduces to the group's constant outcome (`pass` for
    /// `all`, `fail` for `any`), while a leaf with an unguarded
    /// missing column keeps its own binding. `not` groups never
    /// guard, and a leaf shared into a group without the guard keeps
    /// its original binding. Returns the rebound plan and the absent
    /// column names guarded this way — callers resolve a matching
    /// output variable as guarded-missing rather than absent.
    pub(crate) fn bind_absent_column_guards(
        &self,
        has_column: impl Fn(&str) -> bool,
    ) -> (Plan, HashSet<String>) {
        let mut guarded = HashSet::new();
        let mut memo = HashMap::new();
        let plan = self.guard_absent_columns(&has_column, &mut guarded, &mut memo);
        (plan, guarded)
    }

    fn guard_absent_columns(
        &self,
        has_column: &dyn Fn(&str) -> bool,
        guarded: &mut HashSet<String>,
        memo: &mut HashMap<*const PlanNode, Plan>,
    ) -> Plan {
        if let Some(plan) = memo.get(&self.id()) {
            return plan.clone();
        }
        let PlanNode::Boolean(boolean) = self.node() else {
            memo.insert(self.id(), self.clone());
            return self.clone();
        };
        // A missing column is guarded when the group carries the
        // presence leaf that makes leaves on it unreachable: `exists`
        // under `all` (constant pass) or `not_exists` under `any`
        // (constant fail).
        let (guard, outcome) = match boolean.kind() {
            BooleanKind::All => (Some(PresenceOperator::Exists), RowOutcome::Pass),
            BooleanKind::Any => (Some(PresenceOperator::NotExists), RowOutcome::Fail),
            BooleanKind::Not => (None, RowOutcome::Pass),
        };
        let absent_guards: HashSet<&str> = boolean
            .children()
            .iter()
            .filter_map(|child| match child.node() {
                PlanNode::Presence(p) if Some(p.operator()) == guard && !has_column(p.name()) => {
                    Some(p.name())
                }
                _ => None,
            })
            .collect();
        let children: Vec<Plan> = boolean
            .children()
            .iter()
            .map(|child| {
                if !absent_guards.is_empty() {
                    let columns = guarded_leaf_columns(child.node());
                    let mut missing = columns
                        .into_iter()
                        .filter(|name| !has_column(name))
                        .peekable();
                    if missing.peek().is_some()
                        && missing.clone().all(|name| absent_guards.contains(name))
                    {
                        guarded.extend(missing.map(str::to_string));
                        return Plan::constant_outcome(outcome);
                    }
                }
                child.guard_absent_columns(has_column, guarded, memo)
            })
            .collect();
        let rebound = if children
            .iter()
            .zip(boolean.children())
            .any(|(new, old)| new.id() != old.id())
        {
            match boolean.kind() {
                BooleanKind::All => Self::all(children),
                BooleanKind::Any => Self::any(children),
                BooleanKind::Not => Self::not(
                    children
                        .into_iter()
                        .next()
                        .expect("not stores exactly one child"),
                ),
            }
        } else {
            self.clone()
        };
        memo.insert(self.id(), rebound.clone());
        rebound
    }

    pub(crate) fn dictionary_check(check: DictionaryCheck) -> Self {
        Self {
            node: Some(Arc::new(PlanNode::DictionaryCheck(check))),
        }
    }

    /// Creates a comparison leaf on `left` for any operator. Internal:
    /// YAML decoding binds the operator chosen by the definition.
    pub(crate) fn comparison(operator: Operator, left: Column, right: Operand) -> Self {
        Self::comparison_with_conversion(operator, left, right, None)
    }

    /// [`Self::comparison`] carrying a `type_insensitive` conversion
    /// — `None` is the ordinary comparison.
    pub(crate) fn comparison_with_conversion(
        operator: Operator,
        left: Column,
        right: Operand,
        conversion: Option<EqualityConversion>,
    ) -> Self {
        Self {
            node: Some(Arc::new(PlanNode::Comparison(
                Comparison::new(operator, left, right).with_conversion(conversion),
            ))),
        }
    }
}
