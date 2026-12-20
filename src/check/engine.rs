//! Evaluation engine: metadata preflight, direct Arrow-array scans,
//! per-span outcome composition, and outcome construction.
//!
//! Resource accounting covers engine-managed buffers only: the result
//! reservation owns the published Arrow outcome buffers, and working
//! reservations cover the span slot table, row outcome buffers, and
//! leaf-local scratch. Plan bookkeeping and allocator/process-wide
//! peaks are outside the reservation scope.

use crate::check::boolean::{BooleanKind, compose};
use crate::check::comparison::{Comparison, Domain};
use crate::check::date::DateCheck;
use crate::check::enumerated_columns::{BoundEnumerated, EnumeratedBinding, EnumeratedCheck};
use crate::check::membership::Membership;
use crate::check::plan::{Column, DomainNameError, Operand, Plan, PlanNode};
use crate::check::presence::{Presence, PresenceBinding};
use crate::check::regex::RegexMatch;
use crate::check::string_checks::{StringCheck, StringOperand};
use crate::check::table_checks::{BoundWholeTableCheck, WholeTableCheck, WholeTableOutcomes};
use crate::core::budget::Budget;
use crate::core::dataset::DatasetEntry;
use crate::core::error::{CapacityResource, EvaluationError};
use crate::core::outcome::{Outcome, RowOutcome, build_string_array};
use crate::operations::{CompositeGroupedSet, GroupColumns, string_column};
use crate::reference::define_xml::ReferenceData;
use crate::reference::external_dictionary::{
    DictionaryCheck, ExternalDictionary, MeddraVersionCheck,
};
use crate::reference::library::LibraryMetadata;
use crate::reference::metadata::{self, MetadataInputError};
use arrow_array::{Array, ArrayRef, Datum, Int64Array, LargeStringArray, RecordBatch, StringArray};
use arrow_schema::{DataType, Fields, Schema};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

fn invalid(reason: impl Into<String>) -> EvaluationError {
    EvaluationError::InvalidDefinition {
        reason: reason.into(),
    }
}

fn capacity_overflow(resource: CapacityResource) -> EvaluationError {
    EvaluationError::CapacityExceeded {
        resource,
        needed: usize::MAX,
        limit: usize::MAX,
    }
}

fn checked_working(total: usize, add: usize) -> Result<usize, EvaluationError> {
    total
        .checked_add(add)
        .ok_or_else(|| capacity_overflow(CapacityResource::WorkingSet))
}

/// An engine evaluation failure: the original [`EvaluationError`]
/// plus, for a comparison preflight type failure, the operand names
/// of the one condition that failed. The rule layer reads the context
/// for its diagnostic; [`Plan::collect`] strips it so the public
/// error surface is unchanged.
pub(crate) struct EvaluationFailure {
    error: EvaluationError,
    /// Formatted operand list of the failing comparison.
    context: Option<String>,
}

impl EvaluationFailure {
    fn with_context(error: EvaluationError, context: String) -> Self {
        Self {
            error,
            context: Some(context),
        }
    }

    /// The underlying error, unchanged.
    pub(crate) fn error(&self) -> &EvaluationError {
        &self.error
    }

    /// The operand names of the failing comparison, when the failure
    /// came from comparison type validation.
    pub(crate) fn context(&self) -> Option<&str> {
        self.context.as_deref()
    }

    /// Drops the context, restoring the bare public error.
    pub(crate) fn into_error(self) -> EvaluationError {
        self.error
    }
}

impl From<EvaluationError> for EvaluationFailure {
    fn from(error: EvaluationError) -> Self {
        Self {
            error,
            context: None,
        }
    }
}

/// The operand names of one comparison for preflight type-failure
/// context: resolved physical column names (deduplicated) plus a
/// `scalar` marker for literal operands.
fn operand_context(comparison: &Comparison) -> String {
    let mut names: Vec<String> = Vec::new();
    if let Column::Name(name) = comparison.left() {
        names.push(name.clone());
    }
    match comparison.right() {
        Operand::Column(Column::Name(name)) => {
            if !names.contains(name) {
                names.push(name.clone());
            }
        }
        Operand::Column(Column::Chunks(_)) => {}
        Operand::Scalar(_) => names.push("scalar".to_string()),
    }
    format!("{names:?}")
}

impl Plan {
    /// Evaluates the plan against `table` and returns row-level outcomes.
    ///
    /// `Some(batches)` evaluates named columns against a non-empty slice of
    /// record batches that all share one ordered field list. `None`
    /// evaluates standalone [`Column::Chunks`] inputs by logical row
    /// position. Names are resolved against the schema on every call.
    /// In table mode, a `--NAME` column reference expands against the
    /// non-empty `domain` schema metadata value, which must agree
    /// across the table's batches. Concrete column names do not
    /// require metadata.
    ///
    /// Equality comparisons accept the `Utf8`/`LargeUtf8` family,
    /// `Int64`, or `Boolean`. Ordering comparisons accept `Int64`/`Int64`,
    /// `Float64`/`Float64`, and exact mixed `Int64`/`Float64` pairs in
    /// either direction.
    /// Boolean nesting is capped at 32 groups per path.
    ///
    /// # Errors
    ///
    /// Returns [`EvaluationError`] when preflight, execution, or resource
    /// accounting fails. A failed collection discards partial results.
    pub fn collect(
        &self,
        table: Option<&[RecordBatch]>,
        budget: &Budget,
    ) -> Result<Outcome, EvaluationError> {
        self.collect_with_references(table, &EMPTY_REFERENCES, budget)
    }

    /// [`Self::collect`] against an explicit reference set:
    /// dictionary leaves resolve their `ExternalDictionary` from
    /// `references`.
    pub fn collect_with_references(
        &self,
        table: Option<&[RecordBatch]>,
        references: &ReferenceData,
        budget: &Budget,
    ) -> Result<Outcome, EvaluationError> {
        self.validate_depth()?;
        let bound;
        let guarded;
        let plan = if let Some((first, rest)) = table.and_then(<[RecordBatch]>::split_first) {
            let domain = first.schema_ref().metadata().get("domain");
            bound = self
                .expand_domain_names(domain.map(String::as_str).filter(|s| !s.is_empty()))
                .map_err(|error| match error {
                    DomainNameError::MissingDomain(name) => invalid(format!(
                        "column {name:?} requires 'domain' metadata on the Arrow schema"
                    )),
                    DomainNameError::SymbolicSet => {
                        invalid("an operation set leaf is symbolic and binds only within a rule")
                    }
                    DomainNameError::SymbolicMetadata => {
                        invalid("a metadata operand is symbolic and binds only within a rule")
                    }
                })?;
            // With no operation set bindings, only domain expansion
            // changes the plan identity.
            if bound.id() != self.id()
                && rest
                    .iter()
                    .any(|batch| batch.schema_ref().metadata().get("domain") != domain)
            {
                return Err(invalid(
                    "Arrow batches must share the same 'domain' metadata to resolve prefixed column names",
                ));
            }
            let (rebound, _) = bound.bind_absent_column_guards(|name| {
                first.schema_ref().column_with_name(name).is_some()
            });
            guarded = rebound;
            &guarded
        } else {
            self
        };
        let mut prepared = Prepared::new(plan, table, None, references, budget)
            .map_err(EvaluationFailure::into_error)?;
        if !prepared.table_checks.is_empty() {
            let batches = match prepared.mode {
                Mode::Table { batches } => batches,
                Mode::Standalone { .. } => {
                    return Err(invalid("table-wide checks require a table input"));
                }
            };
            prepared.precompute_table_checks(batches, budget)?;
        }

        let slot_count = prepared.slot_count.max(1);
        let slot_bytes = slot_count
            .checked_mul(std::mem::size_of::<StringArray>())
            .ok_or_else(|| capacity_overflow(CapacityResource::ResultSet))?;
        if slot_bytes > isize::MAX as usize {
            return Err(EvaluationError::CapacityExceeded {
                resource: CapacityResource::ResultSet,
                needed: slot_bytes,
                limit: isize::MAX as usize,
            });
        }
        let slot_permit = budget.reserve_result(slot_bytes)?;

        let mut chunks: Vec<StringArray> = Vec::with_capacity(slot_count);
        if prepared.slot_count == 0 {
            // Zero-row input still yields one empty, correctly typed chunk
            // whose offsets buffer pins the reservation.
            let permit = budget.reserve_result(result_bytes(0)?)?;
            chunks.push(build_string_array(0, std::iter::empty(), &permit)?);
        } else {
            let compiled = compile_plan(&prepared, plan)?;
            let mut provenance_base = 0usize;
            for span in prepared.spans() {
                chunks.push(eval_span(
                    &prepared,
                    &compiled,
                    &span,
                    provenance_base,
                    budget,
                )?);
                provenance_base += span.rows();
            }
        }
        Ok(Outcome::new(chunks, slot_permit))
    }

    /// [`Self::collect`] over the `Variable Metadata Check against
    /// Library Metadata` projection: builds one row per `schema`
    /// field carrying the submitted variable attributes joined to
    /// `library`, then collects the plan on the projected batch.
    /// `domain` selects the IG/model domain; `dataset_class` feeds
    /// the observational-class fallback when neither domain document
    /// declares one. The check's column operands read the
    /// projection's `variable_*`/`library_variable_*` columns by
    /// name.
    ///
    /// # Errors
    ///
    /// [`MetadataInputError::MissingDomain`]/[`MetadataInputError::MissingSchema`]
    /// without an explicit domain or schema, and the mapped
    /// projection/collection failures otherwise.
    pub fn collect_library_variables(
        &self,
        schema: &Schema,
        domain: &str,
        dataset_class: Option<&str>,
        library: &LibraryMetadata,
        budget: &Budget,
    ) -> Result<Outcome, MetadataInputError> {
        let mut entry = DatasetEntry::new("library-variable-check")
            .with_schema(schema)
            .with_domain(domain);
        if let Some(class) = dataset_class {
            entry = entry.with_class(class);
        }
        let (batch, _permit) = metadata::library_variable_metadata_batch(entry, library, budget)?;
        self.collect(Some(std::slice::from_ref(&batch)), budget)
            .map_err(Into::into)
    }
}

/// One aligned evaluation span produced lazily by [`Prepared::spans`].
#[derive(Clone, Copy)]
enum SpanRef {
    /// A whole non-empty table batch.
    Table { batch: usize, rows: usize },
    /// An aligned slice pair inside the standalone chunk columns.
    Direct(DirectSpan),
}

/// `(chunk index, offset, len)` for the left standalone column and, when
/// the right operand is also a column, for the right column. Both sides
/// always cover the same number of rows.
#[derive(Clone, Copy)]
struct DirectSpan {
    left: (usize, usize, usize),
    right: Option<(usize, usize, usize)>,
}

impl SpanRef {
    fn rows(&self) -> usize {
        match self {
            SpanRef::Table { rows, .. } => *rows,
            SpanRef::Direct(span) => span.left.2,
        }
    }
}

enum Mode<'a> {
    Table {
        batches: &'a [RecordBatch],
    },
    Standalone {
        left: &'a [ArrayRef],
        right: Option<&'a [ArrayRef]>,
    },
}

struct Prepared<'a> {
    mode: Mode<'a>,
    domains: HashMap<*const PlanNode, Domain>,
    /// Leaf input sources keyed by node pointer: a constant outcome
    /// for presence leaves that need no data, or a column scan decoded
    /// by the leaf in `scan_leaves`.
    leaf_inputs: HashMap<*const PlanNode, InputSource>,
    /// The scanning leaves themselves for span-time decoding.
    scan_leaves: HashMap<*const PlanNode, ScanLeaf<'a>>,
    /// MedDRA version leaves read up to three columns per span, so
    /// they stage through `InputSource::MeddraVersion` instead of a
    /// two-column `ScanLeaf`.
    meddra_leaves: HashMap<*const PlanNode, &'a MeddraVersionCheck>,
    table_checks: HashMap<*const PlanNode, (BoundWholeTableCheck, Option<WholeTableOutcomes>)>,
    enumerated: HashMap<*const PlanNode, BoundEnumerated<'a>>,
    /// Composite grouped containment leaves scan the key columns per
    /// span and look each row's tuple up in the rule's owned set.
    composite_grouped: HashMap<*const PlanNode, CompositeGroupedScan<'a>>,
    /// Comparisons read both operands per span — the input source holds
    /// the resolved column indices (or `None` for a standalone chunk /
    /// scalar side) while the `Comparison` owns the domain predicate.
    comparisons: HashMap<*const PlanNode, &'a Comparison>,
    /// Exact number of non-empty spans, computed from metadata only.
    /// Zero means the input has no rows.
    slot_count: usize,
}

impl<'a> Prepared<'a> {
    /// Iterates evaluation spans without materializing them: non-empty
    /// batches for table mode, aligned chunk-boundary slices for
    /// standalone columns.
    fn spans(&self) -> Spans<'a> {
        match &self.mode {
            Mode::Table { batches } => Spans::Table { batches, next: 0 },
            Mode::Standalone { left, right } => Spans::Direct(DirectCursor::new(left, *right)),
        }
    }
}

enum Spans<'a> {
    Table {
        batches: &'a [RecordBatch],
        next: usize,
    },
    Direct(DirectCursor<'a>),
}

impl<'a> Iterator for Spans<'a> {
    type Item = SpanRef;

    fn next(&mut self) -> Option<SpanRef> {
        match self {
            Spans::Table { batches, next } => {
                while let Some(batch) = batches.get(*next) {
                    *next += 1;
                    let rows = batch.num_rows();
                    if rows > 0 {
                        return Some(SpanRef::Table {
                            batch: *next - 1,
                            rows,
                        });
                    }
                }
                None
            }
            Spans::Direct(cursor) => cursor.next().map(SpanRef::Direct),
        }
    }
}

/// Lazily produces aligned spans for two standalone chunk columns.
///
/// A two-pointer walk splits at either side's chunk boundary, so every
/// emitted span lies inside exactly one chunk of each side and covers
/// the same number of rows on both. With a scalar right operand each
/// non-empty left chunk is one span. The cursor reads array metadata
/// only; `Clone` lets callers count spans without consuming them.
#[derive(Clone)]
struct DirectCursor<'a> {
    left: &'a [ArrayRef],
    right: Option<&'a [ArrayRef]>,
    left_chunk: usize,
    left_offset: usize,
    right_chunk: usize,
    right_offset: usize,
}

impl<'a> DirectCursor<'a> {
    fn new(left: &'a [ArrayRef], right: Option<&'a [ArrayRef]>) -> Self {
        Self {
            left,
            right,
            left_chunk: 0,
            left_offset: 0,
            right_chunk: 0,
            right_offset: 0,
        }
    }
}

impl<'a> Iterator for DirectCursor<'a> {
    type Item = DirectSpan;

    fn next(&mut self) -> Option<DirectSpan> {
        match self.right {
            None => {
                while let Some(chunk) = self.left.get(self.left_chunk) {
                    self.left_chunk += 1;
                    if chunk.len() > 0 {
                        return Some(DirectSpan {
                            left: (self.left_chunk - 1, 0, chunk.len()),
                            right: None,
                        });
                    }
                }
                None
            }
            Some(right) => loop {
                while let Some(chunk) = self.left.get(self.left_chunk) {
                    if chunk.len() > self.left_offset {
                        break;
                    }
                    self.left_chunk += 1;
                    self.left_offset = 0;
                }
                while let Some(chunk) = right.get(self.right_chunk) {
                    if chunk.len() > self.right_offset {
                        break;
                    }
                    self.right_chunk += 1;
                    self.right_offset = 0;
                }
                let left = self.left.get(self.left_chunk)?;
                let right = right.get(self.right_chunk)?;
                // Row totals were validated during preflight, so both
                // sides exhaust together.
                let left_len = left.len() - self.left_offset;
                let right_len = right.len() - self.right_offset;
                let take = left_len.min(right_len);
                let span = DirectSpan {
                    left: (self.left_chunk, self.left_offset, take),
                    right: Some((self.right_chunk, self.right_offset, take)),
                };
                self.left_offset += take;
                self.right_offset += take;
                return Some(span);
            },
        }
    }
}

struct ComparisonRef<'a> {
    ptr: *const PlanNode,
    comparison: &'a Comparison,
}

struct PresenceRef<'a> {
    ptr: *const PlanNode,
    presence: &'a Presence,
}

struct MembershipRef<'a> {
    ptr: *const PlanNode,
    membership: &'a Membership,
}

struct RegexRef<'a> {
    ptr: *const PlanNode,
    leaf: &'a RegexMatch,
}

struct StringCheckRef<'a> {
    ptr: *const PlanNode,
    leaf: &'a StringCheck,
}

struct DateRef<'a> {
    ptr: *const PlanNode,
    leaf: &'a DateCheck,
}

struct DictionaryRef<'a> {
    ptr: *const PlanNode,
    leaf: &'a DictionaryCheck,
}

struct MeddraVersionRef<'a> {
    ptr: *const PlanNode,
    leaf: &'a MeddraVersionCheck,
}

struct TableCheckRef<'a> {
    ptr: *const PlanNode,
    check: &'a WholeTableCheck,
}

struct OutcomeColumnRef<'a> {
    ptr: *const PlanNode,
    name: &'a str,
}

struct EnumeratedRef<'a> {
    ptr: *const PlanNode,
    leaf: &'a EnumeratedCheck,
}

/// A leaf node that decodes one borrowed column into per-row outcome
/// codes at span time.
#[derive(Clone, Copy)]
enum ScanLeaf<'a> {
    Presence(&'a Presence),
    Membership(&'a Membership),
    Regex(&'a RegexMatch),
    StringCheck(&'a StringCheck),
    Date(&'a DateCheck),
    Dictionary(&'a DictionaryCheck, &'a ExternalDictionary),
    /// A precomputed `Int64` outcome-code column supplied by the
    /// evaluation pipeline rather than decoded from source data.
    OutcomeColumn,
    /// A user-authored text or Int64 outcome column.
    UserOutcome(&'a str),
}

impl ScanLeaf<'_> {
    fn codes(
        self,
        left: &dyn Array,
        right: Option<&dyn Array>,
        budget: &Budget,
    ) -> Result<Vec<RowOutcome>, EvaluationError> {
        match self {
            ScanLeaf::Presence(presence) => presence.codes(left),
            ScanLeaf::Membership(membership) => membership.codes(left, budget),
            ScanLeaf::Regex(leaf) => leaf.codes(left),
            ScanLeaf::StringCheck(leaf) => leaf.codes(left, right, budget),
            ScanLeaf::Date(leaf) => leaf.codes(left, right),
            ScanLeaf::Dictionary(leaf, dictionary) => leaf.codes(left, dictionary, budget),
            ScanLeaf::OutcomeColumn => {
                let array = left.as_any().downcast_ref::<Int64Array>().ok_or_else(|| {
                    EvaluationError::Backend {
                        reason: "outcome column has an unexpected array type".to_string(),
                    }
                })?;
                array.iter().map(RowOutcome::try_from).collect()
            }
            ScanLeaf::UserOutcome(_) => Err(EvaluationError::Backend {
                reason: "user outcome decoding requires span row provenance".to_string(),
            }),
        }
    }
}

fn decode_user_outcome(
    array: &dyn Array,
    name: &str,
    row_base: usize,
) -> Result<Vec<RowOutcome>, EvaluationError> {
    fn decode_values<T: Copy + std::fmt::Debug>(
        values: impl Iterator<Item = Option<T>>,
        name: &str,
        row_base: usize,
        decode: impl Fn(Option<T>) -> Option<RowOutcome>,
    ) -> Result<Vec<RowOutcome>, EvaluationError> {
        values
            .enumerate()
            .map(|(index, value)| {
                decode(value).ok_or_else(|| EvaluationError::InvalidOutcome {
                    reason: format!(
                        "user outcome column {name:?} row {} contains invalid value {}",
                        row_base + index + 1,
                        value.map_or_else(|| "null".to_string(), |value| format!("{value:?}"))
                    ),
                })
            })
            .collect()
    }

    fn decode_tag(value: Option<&str>) -> Option<RowOutcome> {
        match value {
            Some("pass") => Some(RowOutcome::Pass),
            Some("fail") => Some(RowOutcome::Fail),
            Some("skip") => Some(RowOutcome::Skip),
            _ => None,
        }
    }

    match array.data_type() {
        DataType::Utf8 => {
            let array = array
                .as_any()
                .downcast_ref::<StringArray>()
                .ok_or_else(|| EvaluationError::Backend {
                    reason: "user outcome column array does not match its declared type"
                        .to_string(),
                })?;
            decode_values(array.iter(), name, row_base, decode_tag)
        }
        DataType::LargeUtf8 => {
            let array = array
                .as_any()
                .downcast_ref::<LargeStringArray>()
                .ok_or_else(|| EvaluationError::Backend {
                    reason: "user outcome column array does not match its declared type"
                        .to_string(),
                })?;
            decode_values(array.iter(), name, row_base, decode_tag)
        }
        DataType::Int64 => {
            let array = array.as_any().downcast_ref::<Int64Array>().ok_or_else(|| {
                EvaluationError::Backend {
                    reason: "user outcome column array does not match its declared type"
                        .to_string(),
                }
            })?;
            decode_values(array.iter(), name, row_base, |value| match value {
                Some(0) => Some(RowOutcome::Pass),
                Some(1) => Some(RowOutcome::Fail),
                None => Some(RowOutcome::Skip),
                _ => None,
            })
        }
        _ => Err(EvaluationError::Backend {
            reason: "user outcome column has an unexpected array type".to_string(),
        }),
    }
}

#[derive(Default)]
struct WalkInfo<'a> {
    comparisons: Vec<ComparisonRef<'a>>,
    presence: Vec<PresenceRef<'a>>,
    membership: Vec<MembershipRef<'a>>,
    regex: Vec<RegexRef<'a>>,
    string_checks: Vec<StringCheckRef<'a>>,
    dates: Vec<DateRef<'a>>,
    dictionaries: Vec<DictionaryRef<'a>>,
    meddra_versions: Vec<MeddraVersionRef<'a>>,
    table_checks: Vec<TableCheckRef<'a>>,
    outcome_columns: Vec<OutcomeColumnRef<'a>>,
    user_outcomes: Vec<OutcomeColumnRef<'a>>,
    enumerated: Vec<EnumeratedRef<'a>>,
    /// `(node ptr, outcome)` for constant-outcome leaves.
    constants: Vec<(*const PlanNode, RowOutcome)>,
    uses_names: bool,
    uses_chunks: bool,
}

fn mark_column(column: &Column, info: &mut WalkInfo<'_>) {
    match column {
        Column::Name(_) => info.uses_names = true,
        Column::Chunks(_) => info.uses_chunks = true,
    }
}

fn walk_plan<'a>(
    plan: &'a Plan,
    visited: &mut HashSet<*const PlanNode>,
    info: &mut WalkInfo<'a>,
) -> Result<(), EvaluationError> {
    let ptr = plan.id();
    if !visited.insert(ptr) {
        return Ok(());
    }
    match plan.node() {
        PlanNode::Comparison(comparison) => {
            mark_column(comparison.left(), info);
            if let Operand::Column(column) = comparison.right() {
                mark_column(column, info);
            }
            info.comparisons.push(ComparisonRef { ptr, comparison });
        }
        PlanNode::Presence(presence) => {
            // A missing column is a legitimate presence bind, not an
            // unknown-name error.
            info.uses_names = true;
            info.presence.push(PresenceRef { ptr, presence });
        }
        PlanNode::Membership(membership) => {
            // A missing column is a bind-time error raised by
            // `Membership::bind`, not an unknown-name error here.
            info.uses_names = true;
            info.membership.push(MembershipRef { ptr, membership });
        }
        PlanNode::OperationSet(_) => {
            return Err(invalid(
                "an operation set leaf is symbolic and binds only within a rule",
            ));
        }
        PlanNode::Regex(leaf) => {
            info.uses_names = true;
            info.regex.push(RegexRef { ptr, leaf });
        }
        PlanNode::StringCheck(leaf) => {
            info.uses_names = true;
            info.string_checks.push(StringCheckRef { ptr, leaf });
        }
        PlanNode::Date(leaf) => {
            info.uses_names = true;
            info.dates.push(DateRef { ptr, leaf });
        }
        PlanNode::TableCheck(check) => {
            info.uses_names = true;
            info.table_checks.push(TableCheckRef { ptr, check });
        }
        PlanNode::OutcomeColumn(name) => {
            info.uses_names = true;
            info.outcome_columns.push(OutcomeColumnRef { ptr, name });
        }
        PlanNode::UserOutcome(name) => {
            if name.is_empty() || name.starts_with('$') || name.contains('.') {
                return Err(invalid(format!(
                    "user outcome column {name:?} must be an unqualified column name, not an operation reference or qualified column"
                )));
            }
            info.uses_names = true;
            info.user_outcomes.push(OutcomeColumnRef { ptr, name });
        }
        PlanNode::Enumerated(leaf) => {
            info.uses_names = true;
            info.enumerated.push(EnumeratedRef { ptr, leaf });
        }
        PlanNode::DictionaryCheck(leaf) => {
            info.uses_names = true;
            info.dictionaries.push(DictionaryRef { ptr, leaf });
        }
        PlanNode::MeddraVersion(leaf) => {
            info.uses_names = true;
            info.meddra_versions.push(MeddraVersionRef { ptr, leaf });
        }
        PlanNode::ConstantOutcome(outcome) => {
            info.constants.push((ptr, *outcome));
        }
        PlanNode::Boolean(boolean) => {
            boolean.validate()?;
            for child in boolean.children() {
                walk_plan(child, visited, info)?;
            }
        }
    }
    Ok(())
}

/// Compares two batch field lists by name, declared type, and
/// nullability; schema- and field-level metadata is ignored.
pub(crate) fn same_field_list(a: &Fields, b: &Fields) -> bool {
    a.len() == b.len()
        && a.iter().zip(b.iter()).all(|(x, y)| {
            x.name() == y.name()
                && x.data_type() == y.data_type()
                && x.is_nullable() == y.is_nullable()
        })
}

pub(crate) fn declared_schema_matches(actual: &Schema, declared: &Schema) -> bool {
    if same_field_list(actual.fields(), declared.fields()) {
        return true;
    }
    actual.fields().len() == declared.fields().len()
        && actual.fields().iter().zip(declared.fields().iter()).all(
            |(actual_field, declared_field)| {
                if actual_field.name() != declared_field.name()
                    || actual_field.is_nullable() != declared_field.is_nullable()
                {
                    return false;
                }
                if actual_field.data_type() == declared_field.data_type() {
                    return true;
                }
                matches!(
                    (actual_field.data_type(), declared_field.data_type()),
                    (DataType::Decimal128(38, _), DataType::Decimal128(38, 0))
                ) && declared_field
                    .metadata()
                    .contains_key(crate::DATASET_JSON_HEADER_DECIMAL_SCALE_UNRESOLVED)
            },
        )
}

/// An empty reference set shared by entry points that take no
/// `ReferenceData` — dictionary and Define-XML leaves resolve against
/// it as absent.
pub(crate) static EMPTY_REFERENCES: std::sync::LazyLock<ReferenceData> =
    std::sync::LazyLock::new(ReferenceData::new);

/// Resolved table metadata shared by [`Plan::collect`] preflight and
/// the rule-evaluation path.
pub(crate) struct TableMetadata {
    pub(crate) name_to_index: HashMap<String, usize>,
    pub(crate) field_types: Vec<DataType>,
}

/// Validates a table input — at least one batch, one shared ordered
/// field list across all batches, and unambiguous field names — and
/// returns the resolved name index and declared types.
pub(crate) fn validate_table(batches: &[RecordBatch]) -> Result<TableMetadata, EvaluationError> {
    if batches.is_empty() {
        return Err(invalid("table requires at least one record batch"));
    }
    let first_schema = batches[0].schema();
    for batch in batches.iter().skip(1) {
        if !same_field_list(batch.schema().fields(), first_schema.fields()) {
            return Err(invalid(
                "record batches do not share one ordered field list",
            ));
        }
    }
    let mut name_to_index = HashMap::new();
    let mut field_types = Vec::with_capacity(first_schema.fields().len());
    for (index, field) in first_schema.fields().iter().enumerate() {
        if name_to_index.insert(field.name().clone(), index).is_some() {
            return Err(EvaluationError::AmbiguousColumn {
                name: field.name().clone(),
            });
        }
        field_types.push(field.data_type().clone());
    }
    Ok(TableMetadata {
        name_to_index,
        field_types,
    })
}

/// Resolves declared types and row counts for columns and operands.
struct Resolver<'a> {
    name_to_index: Option<&'a HashMap<String, usize>>,
    field_types: Option<&'a [DataType]>,
}

impl<'a> Resolver<'a> {
    /// Whether the table declares `name`. Standalone inputs declare no
    /// named columns at all.
    fn has_column(&self, name: &str) -> bool {
        self.name_to_index.is_some_and(|map| map.contains_key(name))
    }

    fn named_column(&self, name: &str) -> Result<(usize, &DataType), EvaluationError> {
        let index = self
            .name_to_index
            .and_then(|map| map.get(name))
            .copied()
            .ok_or_else(|| EvaluationError::UnknownColumn {
                name: name.to_string(),
            })?;
        let data_type = self
            .field_types
            .and_then(|types| types.get(index))
            .ok_or_else(|| invalid("named column cannot be resolved without a table"))?;
        Ok((index, data_type))
    }

    fn column(&self, column: &Column) -> Result<(DataType, Option<usize>), EvaluationError> {
        match column {
            Column::Name(name) => {
                let index = self
                    .name_to_index
                    .and_then(|map| map.get(name))
                    .ok_or_else(|| EvaluationError::UnknownColumn { name: name.clone() })?;
                let data_type = self
                    .field_types
                    .and_then(|types| types.get(*index))
                    .ok_or_else(|| invalid("named column cannot be resolved without a table"))?
                    .clone();
                Ok((data_type, None))
            }
            Column::Chunks(chunks) => {
                if chunks.is_empty() {
                    return Err(invalid("standalone column has no chunks"));
                }
                let data_type = chunks[0].data_type().clone();
                for chunk in chunks.iter().skip(1) {
                    if chunk.data_type() != &data_type {
                        return Err(EvaluationError::IncompatibleTypes {
                            reason: format!(
                                "chunks in one column declare different types: {data_type} vs {}",
                                chunk.data_type()
                            ),
                        });
                    }
                }
                let rows = chunks.iter().try_fold(0usize, |total, chunk| {
                    total
                        .checked_add(chunk.len())
                        .ok_or_else(|| EvaluationError::RowAlignment {
                            reason: "standalone column row count overflow".to_string(),
                        })
                })?;
                Ok((data_type, Some(rows)))
            }
        }
    }

    /// Resolves an operand's declared Arrow type and optional logical
    /// row count; a scalar contributes no row count. The comparison
    /// checks compatibility after both operands have been resolved.
    fn operand(&self, operand: &Operand) -> Result<(DataType, Option<usize>), EvaluationError> {
        match operand {
            Operand::Column(column) => self.column(column),
            Operand::Scalar(scalar) => {
                let (array, _) = scalar.get();
                if array.len() != 1 {
                    return Err(invalid("scalar operand array must have length 1"));
                }
                Ok((array.data_type().clone(), None))
            }
        }
    }
}

impl<'a> Prepared<'a> {
    fn new(
        plan: &'a Plan,
        table: Option<&'a [RecordBatch]>,
        metadata: Option<&'a TableMetadata>,
        references: &'a ReferenceData,
        budget: &Budget,
    ) -> Result<Self, EvaluationFailure> {
        let mut visited = HashSet::new();
        let mut info = WalkInfo::default();
        walk_plan(plan, &mut visited, &mut info)?;

        if info.uses_names && info.uses_chunks {
            return Err(
                invalid("named table columns and standalone chunks cannot be mixed").into(),
            );
        }

        let (mode, name_to_index, field_types) = match table {
            Some(batches) => {
                if info.uses_chunks {
                    return Err(
                        invalid("standalone chunks cannot be evaluated against a table").into(),
                    );
                }
                match metadata {
                    // Rule evaluation reuses the metadata it validated
                    // for output-column resolution instead of rescanning.
                    Some(metadata) => (
                        Mode::Table { batches },
                        Some(Cow::Borrowed(&metadata.name_to_index)),
                        Some(Cow::Borrowed(metadata.field_types.as_slice())),
                    ),
                    None => {
                        let metadata = validate_table(batches)?;
                        (
                            Mode::Table { batches },
                            Some(Cow::Owned(metadata.name_to_index)),
                            Some(Cow::Owned(metadata.field_types)),
                        )
                    }
                }
            }
            None => {
                if info.uses_names {
                    return Err(invalid("named columns require a table input").into());
                }
                if info.comparisons.len() > 1 {
                    return Err(EvaluationError::RowAlignment {
                        reason: "standalone comparisons must share a single row \
                                 domain; separately created plans cannot be composed"
                            .to_string(),
                    }
                    .into());
                }
                let comparison = info
                    .comparisons
                    .first()
                    .ok_or_else(|| invalid("plan contains no comparison"))?;
                let left = match comparison.comparison.left() {
                    Column::Chunks(chunks) => chunks.as_slice(),
                    Column::Name(_) => {
                        return Err(invalid("standalone comparison has a named column").into());
                    }
                };
                let right = match comparison.comparison.right() {
                    Operand::Column(Column::Chunks(chunks)) => Some(chunks.as_slice()),
                    Operand::Scalar(_) => None,
                    Operand::Column(Column::Name(_)) => {
                        return Err(invalid("standalone comparison has a named column").into());
                    }
                };
                (Mode::Standalone { left, right }, None, None)
            }
        };

        let resolver = Resolver {
            name_to_index: name_to_index.as_deref(),
            field_types: field_types.as_deref(),
        };

        let mut domains = HashMap::new();
        let mut leaf_inputs = HashMap::new();
        let mut comparisons = HashMap::new();
        for comparison in &info.comparisons {
            let node = comparison.comparison;
            let operands = resolver
                .column(node.left())
                .and_then(|left| resolver.operand(node.right()).map(|right| (left, right)));
            let ((left_type, left_rows), (right_type, right_rows)) = match operands {
                Ok(resolved) => resolved,
                Err(EvaluationError::UnknownColumn { .. }) => {
                    // A value-reading leaf over an absent column cannot
                    // decide its rows: the comparison broadcasts `skip`
                    // and never scans, so no operand types validate.
                    leaf_inputs.insert(
                        comparison.ptr,
                        InputSource::ConstantOutcome(RowOutcome::Skip),
                    );
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            let domain = node
                .validate_operand_types(&left_type, &right_type)
                .map_err(|error| EvaluationFailure::with_context(error, operand_context(node)))?;
            domains.insert(comparison.ptr, domain);
            // Every comparison reads both operand arrays directly per
            // span. Named sides resolve their physical index here;
            // `None` means a standalone chunk side or scalar operand.
            let left = match node.left() {
                Column::Name(name) => Some(resolver.named_column(name)?.0),
                Column::Chunks(_) => None,
            };
            let right = match node.right() {
                Operand::Column(Column::Name(name)) => Some(resolver.named_column(name)?.0),
                _ => None,
            };
            leaf_inputs.insert(
                comparison.ptr,
                InputSource::Comparison {
                    node: comparison.ptr,
                    left,
                    right,
                },
            );
            comparisons.insert(comparison.ptr, node);
            if let (Some(left_rows), Some(right_rows)) = (left_rows, right_rows) {
                if left_rows != right_rows {
                    return Err(EvaluationError::RowAlignment {
                        reason: format!(
                            "columns have different row counts: {left_rows} vs {right_rows}"
                        ),
                    }
                    .into());
                }
            }
        }

        // Presence leaves bind against the same metadata, before the
        // first span and even for zero-row inputs. `empty`/`non_empty`
        // validate the declared type here; `exists`/`not_exists` and
        // absent columns resolve to constants without scanning.
        let mut scan_leaves = HashMap::new();
        let mut meddra_leaves = HashMap::new();
        for presence_ref in &info.presence {
            let index = resolver
                .name_to_index
                .and_then(|map| map.get(presence_ref.presence.name()))
                .copied();
            let binding = presence_ref
                .presence
                .bind(index, resolver.field_types.unwrap_or(&[]))
                .map_err(|error| match error {
                    EvaluationError::UnsupportedType { data_type } => {
                        EvaluationError::IncompatibleTypes {
                            reason: format!(
                                "presence column {:?} declares unsupported type {data_type}",
                                presence_ref.presence.name()
                            ),
                        }
                    }
                    other => other,
                })?;
            let source = match binding {
                PresenceBinding::Constant(outcome) => InputSource::ConstantOutcome(outcome),
                PresenceBinding::Scan(index) => {
                    scan_leaves.insert(presence_ref.ptr, ScanLeaf::Presence(presence_ref.presence));
                    InputSource::LeafScan {
                        node: presence_ref.ptr,
                        index,
                        right: None,
                    }
                }
            };
            leaf_inputs.insert(presence_ref.ptr, source);
        }

        // Membership leaves bind after presence ones against the same
        // metadata, before the first span and even for zero-row
        // inputs: a missing column broadcasts `skip` without scanning
        // and a non-string declared type is `IncompatibleTypes`.
        for membership_ref in &info.membership {
            let index = resolver
                .name_to_index
                .and_then(|map| map.get(membership_ref.membership.name()))
                .copied();
            let Some(index) = index else {
                leaf_inputs.insert(
                    membership_ref.ptr,
                    InputSource::ConstantOutcome(RowOutcome::Skip),
                );
                continue;
            };
            let index = membership_ref
                .membership
                .bind(Some(index), resolver.field_types.unwrap_or(&[]))?;
            scan_leaves.insert(
                membership_ref.ptr,
                ScanLeaf::Membership(membership_ref.membership),
            );
            leaf_inputs.insert(
                membership_ref.ptr,
                InputSource::LeafScan {
                    node: membership_ref.ptr,
                    index,
                    right: None,
                },
            );
        }

        // Regex leaves resolve their column before the first span and
        // even for zero-row inputs: a missing name broadcasts `skip`
        // without scanning and a present column's declared type is
        // validated here.
        for regex_ref in &info.regex {
            if !resolver.has_column(regex_ref.leaf.name()) {
                leaf_inputs.insert(
                    regex_ref.ptr,
                    InputSource::ConstantOutcome(RowOutcome::Skip),
                );
                continue;
            }
            let (index, data_type) = resolver.named_column(regex_ref.leaf.name())?;
            regex_ref.leaf.validate_type(data_type)?;
            scan_leaves.insert(regex_ref.ptr, ScanLeaf::Regex(regex_ref.leaf));
            leaf_inputs.insert(
                regex_ref.ptr,
                InputSource::LeafScan {
                    node: regex_ref.ptr,
                    index,
                    right: None,
                },
            );
        }

        for date_ref in &info.dates {
            let leaf = date_ref.leaf;
            // A date leaf reading an absent column broadcasts `skip`
            // without scanning; declared types validate only when
            // every read column is present.
            if !resolver.has_column(leaf.name())
                || leaf
                    .operand_column()
                    .is_some_and(|name| !resolver.has_column(name))
            {
                leaf_inputs.insert(date_ref.ptr, InputSource::ConstantOutcome(RowOutcome::Skip));
                continue;
            }
            let bind_date_column = |name: &str| -> Result<usize, EvaluationError> {
                let (index, data_type) = resolver.named_column(name)?;
                if !DateCheck::accepts(data_type) {
                    return Err(EvaluationError::IncompatibleTypes {
                        reason: format!(
                            "date column {name:?} declares unsupported type {data_type}"
                        ),
                    });
                }
                Ok(index)
            };
            let index = bind_date_column(leaf.name())?;
            let right = leaf.operand_column().map(&bind_date_column).transpose()?;
            scan_leaves.insert(date_ref.ptr, ScanLeaf::Date(leaf));
            leaf_inputs.insert(
                date_ref.ptr,
                InputSource::LeafScan {
                    node: date_ref.ptr,
                    index,
                    right,
                },
            );
        }

        // Dictionary leaves resolve their `ReferenceData` dictionary
        // and column before the first span — a missing dictionary or
        // required file fails here, not mid-scan.
        for dictionary_ref in &info.dictionaries {
            let leaf = dictionary_ref.leaf;
            if leaf.is_symbolic() {
                return Err(
                    invalid("a symbolic dictionary filter binds only within a rule").into(),
                );
            }
            let dictionary = leaf.resolve_reference(references)?;
            if !resolver.has_column(leaf.name()) {
                leaf_inputs.insert(
                    dictionary_ref.ptr,
                    InputSource::ConstantOutcome(RowOutcome::Skip),
                );
                continue;
            }
            let (index, data_type) = resolver.named_column(leaf.name())?;
            if !leaf.accepts_type(data_type) {
                return Err(EvaluationError::IncompatibleTypes {
                    reason: format!(
                        "external dictionary column {:?} declares unsupported type {data_type}",
                        leaf.name()
                    ),
                }
                .into());
            }
            scan_leaves.insert(dictionary_ref.ptr, ScanLeaf::Dictionary(leaf, dictionary));
            leaf_inputs.insert(
                dictionary_ref.ptr,
                InputSource::LeafScan {
                    node: dictionary_ref.ptr,
                    index,
                    right: None,
                },
            );
        }

        // MedDRA version leaves resolve their start-date column, an
        // optional operand column, and an optional guard column before
        // the first span; any absent column broadcasts `skip` without
        // scanning, and a present column's unsupported type fails
        // here, not mid-scan.
        for version_ref in &info.meddra_versions {
            let leaf = version_ref.leaf;
            if leaf.is_symbolic() {
                return Err(
                    invalid("a symbolic MedDRA version operand binds only within a rule").into(),
                );
            }
            if !resolver.has_column(leaf.name())
                || leaf
                    .version_column()
                    .is_some_and(|name| !resolver.has_column(name))
                || leaf
                    .applicability_column()
                    .is_some_and(|name| !resolver.has_column(name))
            {
                leaf_inputs.insert(
                    version_ref.ptr,
                    InputSource::ConstantOutcome(RowOutcome::Skip),
                );
                continue;
            }
            let bind_text_column = |name: &str| -> Result<usize, EvaluationError> {
                let (index, data_type) = resolver.named_column(name)?;
                if !MeddraVersionCheck::accepts(data_type) {
                    return Err(EvaluationError::IncompatibleTypes {
                        reason: format!(
                            "MedDRA version column {name:?} declares unsupported type {data_type}"
                        ),
                    });
                }
                Ok(index)
            };
            let index = bind_text_column(leaf.name())?;
            let version = leaf.version_column().map(&bind_text_column).transpose()?;
            let guard = leaf
                .applicability_column()
                .map(&bind_text_column)
                .transpose()?;
            meddra_leaves.insert(version_ref.ptr, leaf);
            leaf_inputs.insert(
                version_ref.ptr,
                InputSource::MeddraVersion {
                    node: version_ref.ptr,
                    index,
                    version,
                    guard,
                },
            );
        }

        // Constant-outcome leaves read no input — the Int64 code
        // broadcasts to every row.
        for (ptr, outcome) in &info.constants {
            leaf_inputs.insert(*ptr, InputSource::ConstantOutcome(*outcome));
        }

        let mut composite_grouped = HashMap::new();
        for string_ref in &info.string_checks {
            let leaf = string_ref.leaf;
            if leaf.set_id().is_some() || leaf.grouped_set_id().is_some() {
                return Err(invalid(
                    "an operation set leaf is symbolic and binds only within a rule",
                )
                .into());
            }
            if let Some((keys, groups, operand, negated, case_insensitive)) =
                leaf.composite_group_set()
            {
                let name_to_index = resolver.name_to_index.ok_or_else(|| {
                    invalid("a composite grouped set leaf requires a table input")
                })?;
                let field_types = resolver.field_types.ok_or_else(|| {
                    invalid("a composite grouped set leaf requires a table input")
                })?;
                let refs: Vec<&str> = keys.iter().map(String::as_str).collect();
                let bound = GroupColumns::bind_fields(name_to_index, field_types, &refs, budget)?;
                let operand = match operand {
                    StringOperand::Literal(value) => Ok(value.as_str()),
                    StringOperand::Column(name) => {
                        let (index, data_type) = resolver.named_column(name)?;
                        StringCheck::validate_column(name, data_type)?;
                        Err(index)
                    }
                    StringOperand::Metadata(_) => {
                        unreachable!("a grouped membership needle is bound to a cell or literal")
                    }
                };
                composite_grouped.insert(
                    string_ref.ptr,
                    CompositeGroupedScan {
                        keys: bound,
                        groups,
                        operand,
                        negated,
                        case_insensitive,
                    },
                );
                leaf_inputs.insert(
                    string_ref.ptr,
                    InputSource::CompositeGrouped {
                        node: string_ref.ptr,
                    },
                );
                continue;
            }
            // A string leaf reading an absent column broadcasts
            // `skip` without scanning; declared types validate only
            // when every read column is present.
            if !resolver.has_column(leaf.name())
                || leaf
                    .operand_column()
                    .is_some_and(|name| !resolver.has_column(name))
            {
                leaf_inputs.insert(
                    string_ref.ptr,
                    InputSource::ConstantOutcome(RowOutcome::Skip),
                );
                continue;
            }
            let bind_column = |name: &str| -> Result<usize, EvaluationError> {
                let (index, data_type) = resolver.named_column(name)?;
                leaf.validate_column_type(name, data_type)?;
                Ok(index)
            };
            let index = if leaf.is_row_position_list() {
                let (index, data_type) = resolver.named_column(leaf.name())?;
                StringCheck::validate_list_column(leaf.name(), data_type)?;
                index
            } else {
                bind_column(leaf.name())?
            };
            let right = leaf.operand_column().map(&bind_column).transpose()?;
            scan_leaves.insert(string_ref.ptr, ScanLeaf::StringCheck(leaf));
            leaf_inputs.insert(
                string_ref.ptr,
                InputSource::LeafScan {
                    node: string_ref.ptr,
                    index,
                    right,
                },
            );
        }

        let mut table_checks = HashMap::with_capacity(info.table_checks.len());
        for table_ref in &info.table_checks {
            let bound = match table_ref.check.bind(
                resolver
                    .name_to_index
                    .ok_or_else(|| invalid("table checks require a table input"))?,
                resolver
                    .field_types
                    .ok_or_else(|| invalid("table checks require a table input"))?,
            ) {
                Ok(bound) => bound,
                // A whole-table leaf over an absent column cannot
                // decide any row: it broadcasts `skip` and never scans.
                Err(EvaluationError::UnknownColumn { .. }) => {
                    leaf_inputs.insert(
                        table_ref.ptr,
                        InputSource::ConstantOutcome(RowOutcome::Skip),
                    );
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            leaf_inputs.insert(
                table_ref.ptr,
                InputSource::TableOutcome {
                    node: table_ref.ptr,
                },
            );
            table_checks.insert(table_ref.ptr, (bound, None));
        }

        // Precomputed outcome columns are pipeline-supplied data, but
        // their name and Int64 declaration validate against the input
        // metadata before the first span like every other scan leaf.
        for outcome_ref in &info.outcome_columns {
            let (index, data_type) = resolver.named_column(outcome_ref.name)?;
            if data_type != &DataType::Int64 {
                return Err(EvaluationError::IncompatibleTypes {
                    reason: format!(
                        "outcome column {:?} declares {data_type}, expected Int64",
                        outcome_ref.name
                    ),
                }
                .into());
            }
            scan_leaves.insert(outcome_ref.ptr, ScanLeaf::OutcomeColumn);
            leaf_inputs.insert(
                outcome_ref.ptr,
                InputSource::LeafScan {
                    node: outcome_ref.ptr,
                    index,
                    right: None,
                },
            );
        }

        // Bind user outcome columns by name and type even on empty tables.
        for outcome_ref in &info.user_outcomes {
            let (index, data_type) = resolver.named_column(outcome_ref.name)?;
            if !matches!(
                data_type,
                DataType::Utf8 | DataType::LargeUtf8 | DataType::Int64
            ) {
                return Err(EvaluationError::IncompatibleTypes {
                    reason: format!(
                        "user outcome column {:?} declares {data_type}, expected Utf8, LargeUtf8, or Int64",
                        outcome_ref.name
                    ),
                }
                .into());
            }
            scan_leaves.insert(outcome_ref.ptr, ScanLeaf::UserOutcome(outcome_ref.name));
            leaf_inputs.insert(
                outcome_ref.ptr,
                InputSource::LeafScan {
                    node: outcome_ref.ptr,
                    index,
                    right: None,
                },
            );
        }

        let mut enumerated = HashMap::new();
        for enumerated_ref in &info.enumerated {
            let map = resolver
                .name_to_index
                .ok_or_else(|| invalid("enumerated columns require a table input"))?;
            let binding =
                enumerated_ref
                    .leaf
                    .bind(map, resolver.field_types.unwrap_or(&[]), budget)?;
            let source = match binding {
                EnumeratedBinding::Constant(outcome) => InputSource::ConstantOutcome(outcome),
                EnumeratedBinding::Scan(bound) => {
                    enumerated.insert(enumerated_ref.ptr, bound);
                    InputSource::EnumeratedScan {
                        node: enumerated_ref.ptr,
                    }
                }
            };
            leaf_inputs.insert(enumerated_ref.ptr, source);
        }

        let slot_count = match &mode {
            Mode::Table { batches } => batches.iter().filter(|batch| batch.num_rows() > 0).count(),
            Mode::Standalone { left, right } => DirectCursor::new(left, *right).count(),
        };

        Ok(Self {
            mode,
            domains,
            leaf_inputs,
            scan_leaves,
            meddra_leaves,
            table_checks,
            enumerated,
            composite_grouped,
            comparisons,
            slot_count,
        })
    }

    fn precompute_table_checks(
        &mut self,
        batches: &[RecordBatch],
        budget: &Budget,
    ) -> Result<(), EvaluationError> {
        if self.table_checks.is_empty() || batches.iter().all(|batch| batch.num_rows() == 0) {
            return Ok(());
        }
        for (node, (check, outcomes)) in &mut self.table_checks {
            match check.evaluate(batches, budget)? {
                WholeTableOutcomes::Constant(outcome) => {
                    self.leaf_inputs
                        .insert(*node, InputSource::ConstantOutcome(outcome));
                }
                rows => *outcomes = Some(rows),
            }
        }
        Ok(())
    }

    fn table_batch_outcomes(
        &self,
        node: *const PlanNode,
        ordinal: usize,
        rows: usize,
    ) -> Result<&[RowOutcome], EvaluationError> {
        let outcomes = self
            .table_checks
            .get(&node)
            .and_then(|(_, outcomes)| outcomes.as_ref())
            .ok_or_else(|| invalid("table check outcomes were not precomputed"))?;
        let batch = outcomes
            .batch(ordinal)
            .ok_or_else(|| invalid("table check leaf is missing its batch outcomes"))?;
        if batch.len() != rows {
            return Err(EvaluationError::InvalidOutcome {
                reason: format!(
                    "table check outcome has {} rows, expected {rows}",
                    batch.len()
                ),
            });
        }
        Ok(batch)
    }
}

/// Typed outcomes produced for one span: either a row-independent
/// constant or one owned row buffer.
#[derive(Debug)]
pub(crate) enum SpanOutcomes {
    Constant(RowOutcome),
    Rows(Vec<RowOutcome>),
}

/// A bound composite grouped containment leaf: `keys` resolves the
/// row's key tuple against the target batch, `groups` is the rule's
/// owned sorted set, and `operand` is either the literal tested or the
/// physical index of the value column. A row fails exactly when
/// `contains != negated`.
struct CompositeGroupedScan<'a> {
    keys: GroupColumns,
    groups: &'a CompositeGroupedSet,
    operand: Result<&'a str, usize>,
    negated: bool,
    case_insensitive: bool,
}

/// Where one leaf instruction reads its data. Unlike the old frame-column
/// inputs, these sources are evaluated directly into `RowOutcome` values;
/// no raw input column participates in Boolean composition.
#[derive(Clone, Copy)]
enum InputSource {
    /// A constant outcome broadcast to every row. No source data is read.
    ConstantOutcome(RowOutcome),
    /// A scan over the table column at `index`, decoded by the leaf
    /// behind `node` (a presence, membership, regex, date, dictionary,
    /// string, or pipeline outcome leaf).
    LeafScan {
        node: *const PlanNode,
        index: usize,
        right: Option<usize>,
    },
    TableOutcome {
        node: *const PlanNode,
    },
    EnumeratedScan {
        node: *const PlanNode,
    },
    /// A composite grouped containment leaf: the span scan reads
    /// the key columns itself via `Prepared::composite_grouped`.
    CompositeGrouped {
        node: *const PlanNode,
    },
    /// A comparison over two operand arrays. Each side holds the
    /// resolved column index for a named column, or `None` for a
    /// standalone chunk (left) / scalar or standalone chunk (right).
    Comparison {
        node: *const PlanNode,
        left: Option<usize>,
        right: Option<usize>,
    },
    /// A MedDRA version leaf scans up to three columns of one batch:
    /// the start-date column at `index`, the operand column at
    /// `version` when the operand is per-row, and the applicability
    /// guard column at `guard` when inferred.
    MeddraVersion {
        node: *const PlanNode,
        index: usize,
        version: Option<usize>,
        guard: Option<usize>,
    },
}

enum Instruction {
    Leaf {
        source: InputSource,
    },
    Boolean {
        kind: BooleanKind,
        children: Vec<usize>,
    },
}

struct CompiledPlan {
    instructions: Vec<Instruction>,
    /// Slot of the root node's outcome. Compilation emits children before
    /// parents, so evaluating instructions in order satisfies dependencies.
    outcome: usize,
    /// Number of instruction slots that may materialize one row buffer.
    row_slots: usize,
}

struct Compiler<'a> {
    leaf_inputs: &'a HashMap<*const PlanNode, InputSource>,
    instructions: Vec<Instruction>,
    slot_lookup: HashMap<*const PlanNode, usize>,
    constant_slots: Vec<bool>,
}

impl<'a> Compiler<'a> {
    fn new(leaf_inputs: &'a HashMap<*const PlanNode, InputSource>) -> Self {
        Self {
            leaf_inputs,
            instructions: Vec::new(),
            slot_lookup: HashMap::new(),
            constant_slots: Vec::new(),
        }
    }

    fn compile(mut self, plan: &Plan) -> Result<CompiledPlan, EvaluationError> {
        let outcome = self.compile_node(plan)?;
        let row_slots = self
            .constant_slots
            .iter()
            .filter(|constant| !**constant)
            .count();
        Ok(CompiledPlan {
            instructions: self.instructions,
            outcome,
            row_slots,
        })
    }

    /// Emits `plan` once per shared node identity and returns its slot.
    /// Boolean children are emitted before their parent; shared DAG
    /// subtrees reuse the already emitted slot.
    fn compile_node(&mut self, plan: &Plan) -> Result<usize, EvaluationError> {
        let ptr = plan.id();
        if let Some(slot) = self.slot_lookup.get(&ptr) {
            return Ok(*slot);
        }
        let (slot, constant) = match plan.node() {
            PlanNode::OperationSet(_) => {
                return Err(invalid(
                    "an operation set leaf is symbolic and binds only within a rule",
                ));
            }
            PlanNode::Comparison(_)
            | PlanNode::Presence(_)
            | PlanNode::Membership(_)
            | PlanNode::Regex(_)
            | PlanNode::StringCheck(_)
            | PlanNode::Date(_)
            | PlanNode::TableCheck(_)
            | PlanNode::Enumerated(_)
            | PlanNode::DictionaryCheck(_)
            | PlanNode::OutcomeColumn(_)
            | PlanNode::UserOutcome(_)
            | PlanNode::MeddraVersion(_)
            | PlanNode::ConstantOutcome(_) => {
                let source = self
                    .leaf_inputs
                    .get(&ptr)
                    .copied()
                    .ok_or_else(|| invalid("leaf node missing validated binding"))?;
                let constant = matches!(source, InputSource::ConstantOutcome(_));
                let slot = self.instructions.len();
                self.instructions.push(Instruction::Leaf { source });
                (slot, constant)
            }
            PlanNode::Boolean(boolean) => {
                boolean.validate()?;
                let mut children = Vec::with_capacity(boolean.children().len());
                for child in boolean.children() {
                    children.push(self.compile_node(child)?);
                }
                let constant = children.iter().all(|child| self.constant_slots[*child]);
                let slot = self.instructions.len();
                self.instructions.push(Instruction::Boolean {
                    kind: boolean.kind(),
                    children,
                });
                (slot, constant)
            }
        };
        debug_assert_eq!(slot, self.instructions.len() - 1);
        self.constant_slots.push(constant);
        self.slot_lookup.insert(ptr, slot);
        Ok(slot)
    }
}

fn compile_plan(prepared: &Prepared<'_>, plan: &Plan) -> Result<CompiledPlan, EvaluationError> {
    Compiler::new(&prepared.leaf_inputs).compile(plan)
}

fn checked_mul_working(left: usize, right: usize) -> Result<usize, EvaluationError> {
    left.checked_mul(right)
        .filter(|bytes| *bytes <= isize::MAX as usize)
        .ok_or_else(|| capacity_overflow(CapacityResource::WorkingSet))
}

/// Exact pre-reservation for the span-owned slot table and every row
/// outcome buffer that direct evaluation may materialize.
fn span_working_bytes(compiled: &CompiledPlan, rows: usize) -> Result<usize, EvaluationError> {
    let slots = checked_mul_working(
        compiled.instructions.len(),
        std::mem::size_of::<SpanOutcomes>(),
    )?;
    let row_bytes = checked_mul_working(compiled.row_slots, rows)
        .and_then(|bytes| checked_mul_working(bytes, std::mem::size_of::<RowOutcome>()))?;
    checked_working(slots, row_bytes)
}

/// Resolves a comparison's borrowed operand arrays and their offsets for
/// one span. A scalar right operand pins row zero instead of advancing.
#[allow(clippy::type_complexity)]
fn comparison_arrays<'a, 'b>(
    prepared: &Prepared<'a>,
    comparison: &'a Comparison,
    source_left: Option<usize>,
    source_right: Option<usize>,
    span: &SpanRef,
    table_batch: Option<&'b RecordBatch>,
) -> Result<(&'b dyn Array, usize, &'b dyn Array, usize, bool), EvaluationError>
where
    'a: 'b,
{
    let scalar_right = || match comparison.right() {
        Operand::Scalar(scalar) => {
            let (array, _) = scalar.get();
            Ok((array, 0usize, true))
        }
        Operand::Column(_) => Err(invalid("comparison right missing its column")),
    };
    match (span, &prepared.mode) {
        (SpanRef::Table { .. }, Mode::Table { .. }) => {
            let batch = table_batch.ok_or_else(|| invalid("table span without its batch"))?;
            let left_index =
                source_left.ok_or_else(|| invalid("comparison left missing its column"))?;
            let left_array = batch.column(left_index).as_ref();
            match comparison.right() {
                Operand::Column(_) => {
                    let right_index = source_right
                        .ok_or_else(|| invalid("comparison right missing its column"))?;
                    Ok((left_array, 0, batch.column(right_index).as_ref(), 0, false))
                }
                Operand::Scalar(_) => {
                    let (array, offset, scalar) = scalar_right()?;
                    Ok((left_array, 0, array, offset, scalar))
                }
            }
        }
        (
            SpanRef::Direct(direct),
            Mode::Standalone {
                left: left_chunks,
                right: right_chunks,
            },
        ) => {
            // Each side reads its own chunk at its own offset — chunk
            // boundaries need not align.
            let (left_index, left_offset, _) = direct.left;
            let left_array = left_chunks[left_index].as_ref();
            match (direct.right, right_chunks) {
                (Some((right_index, right_offset, _)), Some(chunks)) => Ok((
                    left_array,
                    left_offset,
                    chunks[right_index].as_ref(),
                    right_offset,
                    false,
                )),
                _ => {
                    let (array, right_offset, scalar) = scalar_right()?;
                    Ok((left_array, left_offset, array, right_offset, scalar))
                }
            }
        }
        _ => Err(invalid("comparison input does not match evaluation mode")),
    }
}

fn evaluate_leaf<'a, 'b>(
    prepared: &Prepared<'a>,
    source: InputSource,
    span: &SpanRef,
    table_batch: Option<&'b RecordBatch>,
    rows: usize,
    provenance_base: usize,
    budget: &Budget,
) -> Result<SpanOutcomes, EvaluationError>
where
    'a: 'b,
{
    match source {
        InputSource::ConstantOutcome(outcome) => Ok(SpanOutcomes::Constant(outcome)),
        InputSource::LeafScan { node, index, right } => {
            let leaf = prepared
                .scan_leaves
                .get(&node)
                .ok_or_else(|| invalid("leaf input missing its leaf"))?;
            let batch = table_batch.ok_or_else(|| invalid("a scan leaf requires a table input"))?;
            let left = batch.column(index).as_ref();
            let right = right.map(|index| batch.column(index).as_ref());
            if let ScanLeaf::UserOutcome(name) = leaf {
                decode_user_outcome(left, name, provenance_base).map(SpanOutcomes::Rows)
            } else {
                leaf.codes(left, right, budget).map(SpanOutcomes::Rows)
            }
        }
        InputSource::MeddraVersion {
            node,
            index,
            version,
            guard,
        } => {
            let leaf = prepared
                .meddra_leaves
                .get(&node)
                .ok_or_else(|| invalid("leaf input missing its leaf"))?;
            let batch = table_batch
                .ok_or_else(|| invalid("a MedDRA version leaf requires a table input"))?;
            let left = batch.column(index).as_ref();
            let version = version.map(|index| batch.column(index).as_ref());
            let guard = guard.map(|index| batch.column(index).as_ref());
            leaf.codes(left, version, guard).map(SpanOutcomes::Rows)
        }
        InputSource::TableOutcome { node } => {
            let ordinal = match span {
                SpanRef::Table { batch, .. } => *batch,
                SpanRef::Direct(_) => {
                    return Err(invalid("table check outcome in standalone input"));
                }
            };
            prepared
                .table_batch_outcomes(node, ordinal, rows)
                .map(|outcomes| SpanOutcomes::Rows(outcomes.to_vec()))
        }
        InputSource::EnumeratedScan { node } => {
            let bound = prepared
                .enumerated
                .get(&node)
                .ok_or_else(|| invalid("enumerated input missing its bound leaf"))?;
            let batch = table_batch.ok_or_else(|| invalid("enumerated scan without its batch"))?;
            bound.codes(batch, budget).map(SpanOutcomes::Rows)
        }
        InputSource::CompositeGrouped { node } => {
            let scan = prepared
                .composite_grouped
                .get(&node)
                .ok_or_else(|| invalid("composite grouped input missing its scan"))?;
            let batch =
                table_batch.ok_or_else(|| invalid("composite grouped scan without its batch"))?;
            let column = scan
                .operand
                .err()
                .map(|index| string_column(batch.column(index).as_ref()))
                .transpose()?;
            let mut outcomes = Vec::with_capacity(rows);
            let mut contains_error = None;
            scan.keys.visit(batch, budget, |key| {
                let value = match scan.operand {
                    Ok(value) => Some(value),
                    Err(_) => column.as_ref().and_then(|cells| cells.get(outcomes.len())),
                };
                let found = match value {
                    Some(value) if scan.case_insensitive => {
                        match scan
                            .groups
                            .members(key)
                            .iter()
                            .try_fold(false, |found, member| {
                                if found {
                                    return Ok(true);
                                }
                                crate::check::string_checks::case_equal(member, value, budget)
                            }) {
                            Ok(found) => found,
                            Err(error) => {
                                contains_error = Some(error);
                                false
                            }
                        }
                    }
                    Some(value) => scan.groups.contains(key, value),
                    None => false,
                };
                outcomes.push(if found != scan.negated {
                    RowOutcome::Fail
                } else {
                    RowOutcome::Pass
                });
            })?;
            if let Some(error) = contains_error {
                return Err(error.into());
            }
            Ok(SpanOutcomes::Rows(outcomes))
        }
        InputSource::Comparison { node, left, right } => {
            let comparison = prepared
                .comparisons
                .get(&node)
                .copied()
                .ok_or_else(|| invalid("comparison input missing its comparison"))?;
            let domain = *prepared
                .domains
                .get(&node)
                .ok_or_else(|| invalid("comparison node missing validated domain"))?;
            let (left_array, left_offset, right_array, right_offset, right_scalar) =
                comparison_arrays(prepared, comparison, left, right, span, table_batch)?;
            comparison
                .evaluate_span(
                    domain,
                    left_array,
                    left_offset,
                    right_array,
                    right_offset,
                    right_scalar,
                    rows,
                    budget,
                )
                .map(SpanOutcomes::Rows)
        }
    }
}

/// Evaluates all instructions for one span. The returned working permit
/// covers the slot table and row buffers; callers keep it alive until
/// their consumer has finished reading the outcome values.
fn evaluate_span_outcomes<'a, 'b>(
    prepared: &Prepared<'a>,
    compiled: &CompiledPlan,
    span: &SpanRef,
    table_batch: Option<&'b RecordBatch>,
    provenance_base: usize,
    budget: &Budget,
) -> Result<(SpanOutcomes, crate::core::budget::WorkingPermit), EvaluationError>
where
    'a: 'b,
{
    let rows = span.rows();
    let working_permit = budget.reserve_working(span_working_bytes(compiled, rows)?)?;
    let mut slots = Vec::with_capacity(compiled.instructions.len());
    for instruction in &compiled.instructions {
        let outcomes = match instruction {
            Instruction::Leaf { source } => evaluate_leaf(
                prepared,
                *source,
                span,
                table_batch,
                rows,
                provenance_base,
                budget,
            )?,
            Instruction::Boolean { kind, children } => compose(*kind, children, &slots, rows)?,
        };
        slots.push(outcomes);
    }
    let outcome = slots
        .into_iter()
        .nth(compiled.outcome)
        .ok_or_else(|| invalid("compiled plan is missing its outcome slot"))?;
    Ok((outcome, working_permit))
}

/// Evaluates one span: reserves result capacity, evaluates the direct
/// span instructions under their working reservation, and builds a
/// permit-owned [`StringArray`].
fn eval_span<'a>(
    prepared: &Prepared<'a>,
    compiled: &CompiledPlan,
    span: &SpanRef,
    provenance_base: usize,
    budget: &Budget,
) -> Result<StringArray, EvaluationError> {
    let rows = span.rows();
    let result_permit = budget.reserve_result(result_bytes(rows)?)?;
    let table_batch = match (&prepared.mode, span) {
        (Mode::Table { batches }, SpanRef::Table { batch, .. }) => Some(&batches[*batch]),
        _ => None,
    };
    let (outcome, _working_permit) = evaluate_span_outcomes(
        prepared,
        compiled,
        span,
        table_batch,
        provenance_base,
        budget,
    )?;
    match outcome {
        SpanOutcomes::Constant(outcome) => build_string_array(
            rows,
            std::iter::repeat_with(|| Ok(outcome)).take(rows),
            &result_permit,
        ),
        SpanOutcomes::Rows(outcomes) => {
            build_string_array(rows, outcomes.into_iter().map(Ok), &result_permit)
        }
    }
}

/// Borrowed context for one evaluated table span: the covered source
/// batch and the row coordinates a consumer needs for provenance.
pub(crate) struct SpanContext<'a> {
    /// The source batch the span covers, borrowed in full.
    pub(crate) batch: &'a RecordBatch,
    /// Zero-based ordinal of the covered batch. Empty batches count
    /// toward the ordinal even though they produce no span.
    pub(crate) batch_ordinal: usize,
    /// Rows covered by earlier spans; `global_base + row_in_batch` is
    /// the logical row position across the whole input.
    pub(crate) global_base: usize,
}

/// One reusable table evaluator: metadata-only preflight runs once in
/// [`TableEvaluator::new`], and [`TableEvaluator::evaluate_batch`]
/// evaluates each batch against the shared direct instructions. The
/// instructions compile lazily after whole-table precomputation, since a
/// constant whole-table outcome rewrites its leaf input before the first
/// non-empty batch.
pub(crate) struct TableEvaluator<'a> {
    plan: &'a Plan,
    prepared: Prepared<'a>,
    compiled: Option<CompiledPlan>,
}

impl<'a> TableEvaluator<'a> {
    /// Preflights `plan` against `metadata`: plan depth, name
    /// resolution, operand types, and leaf binding all run here so
    /// column and type problems surface before the first batch.
    pub(crate) fn new(
        plan: &'a Plan,
        metadata: &'a TableMetadata,
        budget: &Budget,
    ) -> Result<Self, EvaluationFailure> {
        Self::new_with_references(plan, metadata, &EMPTY_REFERENCES, budget)
    }

    /// [`Self::new`] binding dictionary leaves against `references`.
    pub(crate) fn new_with_references(
        plan: &'a Plan,
        metadata: &'a TableMetadata,
        references: &'a ReferenceData,
        budget: &Budget,
    ) -> Result<Self, EvaluationFailure> {
        plan.validate_depth()?;
        let prepared = Prepared::new(plan, Some(&[]), Some(metadata), references, budget)?;
        Ok(Self {
            plan,
            prepared,
            compiled: None,
        })
    }

    /// Evaluates `batch` — an empty batch is a no-op — and streams
    /// typed per-row outcomes to `sink` with the given coordinates.
    pub(crate) fn evaluate_batch(
        &mut self,
        batch: &RecordBatch,
        batch_ordinal: usize,
        global_base: usize,
        budget: &Budget,
        sink: &mut dyn FnMut(
            &SpanContext<'_>,
            &mut dyn Iterator<Item = Result<RowOutcome, EvaluationError>>,
        ) -> Result<(), EvaluationError>,
    ) -> Result<(), EvaluationFailure> {
        let rows = batch.num_rows();
        if rows == 0 {
            for (node, (_, outcomes)) in &self.prepared.table_checks {
                if outcomes.is_some() {
                    self.prepared
                        .table_batch_outcomes(*node, batch_ordinal, 0)?;
                }
            }
            return Ok(());
        }
        if self.compiled.is_none() {
            self.compiled = Some(compile_plan(&self.prepared, self.plan)?);
        }
        let span = SpanRef::Table {
            batch: batch_ordinal,
            rows,
        };
        let (outcome, _working_permit) = evaluate_span_outcomes(
            &self.prepared,
            self.compiled.as_ref().expect("compiled above"),
            &span,
            Some(batch),
            global_base,
            budget,
        )?;
        let context = SpanContext {
            batch,
            batch_ordinal,
            global_base,
        };
        match outcome {
            SpanOutcomes::Constant(outcome) => {
                let mut tags = std::iter::repeat_with(|| Ok(outcome)).take(rows);
                sink(&context, &mut tags)?;
            }
            SpanOutcomes::Rows(outcomes) => {
                let mut tags = outcomes.into_iter().map(Ok);
                sink(&context, &mut tags)?;
            }
        }
        Ok(())
    }
}

/// Evaluates `plan` against `batches` in table mode, streaming typed
/// per-row outcomes to `sink` once per non-empty batch in order.
///
/// `metadata` is the caller-validated [`TableMetadata`] for `batches`;
/// preflight reuses it instead of rescanning the schema. Preflight —
/// name resolution and operand types — runs before the first span, so
/// zero-row inputs still apply all checks and simply never invoke the
/// sink. There is no per-span Arrow outcome conversion or result
/// reservation; the sink owns whatever result storage it accumulates.
pub(crate) fn evaluate_table(
    plan: &Plan,
    batches: &[RecordBatch],
    metadata: &TableMetadata,
    budget: &Budget,
    sink: &mut dyn FnMut(
        &SpanContext<'_>,
        &mut dyn Iterator<Item = Result<RowOutcome, EvaluationError>>,
    ) -> Result<(), EvaluationError>,
) -> Result<(), EvaluationFailure> {
    evaluate_table_with_references(plan, batches, metadata, &EMPTY_REFERENCES, budget, sink)
}

/// [`evaluate_table`] binding dictionary leaves against `references`.
pub(crate) fn evaluate_table_with_references(
    plan: &Plan,
    batches: &[RecordBatch],
    metadata: &TableMetadata,
    references: &ReferenceData,
    budget: &Budget,
    sink: &mut dyn FnMut(
        &SpanContext<'_>,
        &mut dyn Iterator<Item = Result<RowOutcome, EvaluationError>>,
    ) -> Result<(), EvaluationError>,
) -> Result<(), EvaluationFailure> {
    let mut evaluator = TableEvaluator::new_with_references(plan, metadata, references, budget)?;
    evaluator
        .prepared
        .precompute_table_checks(batches, budget)?;
    let mut global_base = 0usize;
    for (batch_ordinal, batch) in batches.iter().enumerate() {
        evaluator.evaluate_batch(batch, batch_ordinal, global_base, budget, sink)?;
        global_base = global_base
            .checked_add(batch.num_rows())
            .ok_or_else(|| capacity_overflow(CapacityResource::WorkingSet))?;
    }
    Ok(())
}

/// Exact result-buffer bytes for `rows` four-byte ASCII tags:
/// `4 * (rows + 1)` offset bytes plus `4 * rows` value bytes. Also
/// enforces the `i32` offset limit of Arrow `Utf8` arrays and the
/// `isize` bound on `Vec` allocations.
fn result_bytes(rows: usize) -> Result<usize, EvaluationError> {
    let offset_bytes = rows
        .checked_add(1)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| capacity_overflow(CapacityResource::ResultSet))?;
    let value_bytes = rows
        .checked_mul(4)
        .ok_or_else(|| capacity_overflow(CapacityResource::ResultSet))?;
    let needed = offset_bytes
        .checked_add(value_bytes)
        .ok_or_else(|| capacity_overflow(CapacityResource::ResultSet))?;
    if value_bytes > i32::MAX as usize || needed > isize::MAX as usize {
        return Err(EvaluationError::CapacityExceeded {
            resource: CapacityResource::ResultSet,
            needed,
            limit: (i32::MAX as usize).min(isize::MAX as usize),
        });
    }
    Ok(needed)
}

#[cfg(test)]
#[path = "boolean_composition_tests.rs"]
mod boolean_composition_tests;

#[cfg(test)]
#[path = "table_evaluator_tests.rs"]
mod table_evaluator_tests;

#[cfg(test)]
#[path = "user_outcome_tests.rs"]
mod user_outcome_tests;
