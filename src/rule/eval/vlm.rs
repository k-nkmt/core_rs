//! Value-level metadata (VLM) Define/schema binding: the pure half of the
//! `Value Check against Define XML VLM` runtime.
//!
//! Every binding step is row-count independent — Define references bind
//! before the table load, so malformed definitions are diagnosable without
//! touching data. Scan orchestration stays with the driving runtime; the
//! diagnostic codes and the returned permits are contractual.

use crate::check::engine::TableMetadata;
use crate::check::table_checks::{self, Cell, cell_at, decimal_key, float_bits, float32_bits};
use crate::core::budget::{Budget, WorkingPermit};
use crate::core::decimal::{parse_decimal128_for_target, supported_decimal128};
use crate::core::error::{CapacityResource, EvaluationError};
use crate::core::name::{NameForm, expand_name, name_form};
use crate::reference::define_xml::{DefineDataset, DefineMetadata, DefineVlmItem};
use crate::rule::{ExecutionStatus, RuleDiagnostic, status_of};
use arrow_array::ArrayRef;
use arrow_schema::DataType;
use std::mem::size_of;

/// One `RangeCheck` bound against the selected variable's
/// Definition references — before the schema's column resolution.
pub(crate) struct BoundRange<'a> {
    /// The tested column's `ItemDef.Name`.
    pub(crate) column: &'a str,
    /// The `Comparator`, restricted to the two adopted spellings.
    pub(crate) comparator: VlmComparator,
    /// The `CheckValue` texts in declaration order.
    pub(crate) values: &'a [String],
}

/// One VLM `ItemRef` bound against its `ItemDef`, first
/// `def:WhereClauseRef`, and first `CodeListRef`.
pub(crate) struct BoundItem<'a> {
    /// The item codelist's NCI C-code — `None` when the item
    /// declares no `CodeListRef`; a dangling one already reported.
    pub(crate) ccode: Option<&'a str>,
    /// The where clause's `RangeCheck`s — all must hold for a row
    /// to be applicable.
    pub(crate) ranges: Vec<BoundRange<'a>>,
}

/// One `RangeCheck` resolved against the submitted schema: the
/// column's raw field index and the `CheckValue`s parsed for its
/// declared type.
pub(crate) struct PreparedRange<'a> {
    /// Raw field index of the tested column.
    pub(crate) column_index: usize,
    /// The `Comparator`, restricted to the two adopted spellings.
    pub(crate) comparator: VlmComparator,
    /// The `CheckValue`s parsed once for the column's declared
    /// Arrow type.
    pub(crate) values: PreparedValues<'a>,
}

/// One VLM item ready to scan: [`BoundItem`] plus schema-bound
/// ranges.
pub(crate) struct PreparedItem<'a> {
    /// The item codelist's NCI C-code, if any.
    pub(crate) ccode: Option<&'a str>,
    /// The where clause's ranges — every one must match.
    pub(crate) ranges: Vec<PreparedRange<'a>>,
}

/// The two `RangeCheck` comparators the VLM check adopts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VlmComparator {
    /// `EQ` — the first `CheckValue` only.
    Eq,
    /// `IN` — any `CheckValue`.
    In,
}

/// `CheckValue`s prepared once against the tested column's declared
/// Arrow type.
pub(crate) enum PreparedValues<'a> {
    /// The texts verbatim — `Utf8`/`LargeUtf8` compare exactly and
    /// case-sensitively; a missing cell matches an empty value.
    Text(&'a [String]),
    /// `Int64` parses — a blank `CheckValue` is `None`, matching a
    /// missing cell.
    Int(Vec<Option<i64>>),
    /// `Float32` parses normalized to `+0.0` bits like
    /// [`cell_at`]'s `Float32` cell — a blank `CheckValue` is `None`,
    /// matching a missing cell.
    Float32(Vec<Option<u32>>),
    /// `Float64` parses normalized to `+0.0` bits like
    /// [`cell_at`]'s `Float` cell — a blank `CheckValue` is `None`,
    /// matching a missing cell.
    Float(Vec<Option<u64>>),
    /// Decimal128 parses exact mathematical values in the target
    /// column's precision/scale, then canonicalizes trailing decimal
    /// zeroes like [`cell_at`]'s `Decimal` key.
    Decimal(Vec<Option<(i128, i8)>>),
}

/// A VLM binding failure — the exact `(status, code, message)` the
/// driving runtime reports, or a working-set capacity failure that
/// follows the ordinary evaluation-error mapping.
#[derive(Debug)]
pub(crate) enum VlmBindingError {
    /// A malformed reference on the selected variable's value list —
    /// `Incomplete`/`missing_reference`.
    MissingReference(String),
    /// A `Comparator` outside the two adopted spellings —
    /// `Unsupported`/`unsupported_vlm_comparator`.
    UnsupportedComparator(String),
    /// A where-clause or sibling column the submitted schema lacks —
    /// An output-only or unexpandable sibling column is
    /// `Incomplete`/`unknown_column`.
    UnknownColumn(String),
    /// A `CheckValue` the column's declared type cannot parse, or a
    /// type no `RangeCheck` can compare —
    /// `Incomplete`/`invalid_vlm_range_value`.
    InvalidRangeValue(String),
    /// A working-set reservation failure — mapped like any
    /// evaluation error.
    Evaluation(EvaluationError),
}

impl VlmBindingError {
    /// The status and diagnostic the driving runtime reports —
    /// reference and schema failures carry their dedicated codes
    /// with no definition path; capacity failures follow the
    /// ordinary evaluation-error mapping.
    pub(crate) fn into_failure(self) -> (ExecutionStatus, RuleDiagnostic) {
        let diagnostic = |code: &'static str, message: String| RuleDiagnostic {
            code,
            message,
            path: None,
            line: None,
            column: None,
        };
        match self {
            Self::MissingReference(message) => (
                ExecutionStatus::Incomplete,
                diagnostic("missing_reference", message),
            ),
            Self::UnsupportedComparator(message) => (
                ExecutionStatus::Unsupported,
                diagnostic("unsupported_vlm_comparator", message),
            ),
            Self::UnknownColumn(message) => (
                ExecutionStatus::Incomplete,
                diagnostic("unknown_column", message),
            ),
            Self::InvalidRangeValue(message) => (
                ExecutionStatus::Incomplete,
                diagnostic("invalid_vlm_range_value", message),
            ),
            Self::Evaluation(error) => (status_of(&error), (&error).into()),
        }
    }
}

impl From<EvaluationError> for VlmBindingError {
    fn from(error: EvaluationError) -> Self {
        Self::Evaluation(error)
    }
}

/// The selected variable's value-list resolution: either no
/// applicable projection — a plain skip with its reason — or the
/// bound items.
pub(crate) enum ValueListBinding<'a> {
    /// The variable is undeclared or declares no
    /// `def:ValueListRef` — a plain `Skip` with the diagnostic code
    /// and message, never a column error.
    Skip {
        /// The skip diagnostic's reason code.
        code: &'static str,
        /// The skip diagnostic's message.
        message: String,
    },
    /// The value list's items bound against the Define references.
    Bound(BoundItems<'a>),
}

/// The value list's items bound against their Define references,
/// plus the working reservation covering the binding slots — hold
/// the permit for the whole evaluation, like the binding's original
/// scope did.
pub(crate) struct BoundItems<'a> {
    /// One entry per `ItemRef` row, in declaration order —
    /// duplicates are never collapsed.
    pub(crate) items: Vec<BoundItem<'a>>,
    /// The total `RangeCheck` count the slots reservation charged,
    /// reused by the schema binding's own reservation.
    pub(crate) range_count: usize,
    /// The binding slots reservation.
    pub(crate) permit: WorkingPermit,
}

/// Resolves the selected variable's first `def:ValueListRef` and binds
/// every `ItemRef` row against its `ItemDef`, first `def:WhereClauseRef`,
/// and first `CodeListRef` — before any table load, so malformed
/// references report regardless of row count.
///
/// Dangling or malformed references are [`VlmBindingError::MissingReference`];
/// a comparator outside `EQ`/`IN` is [`VlmBindingError::UnsupportedComparator`].
/// Item rows diagnose in declaration order, first failure first.
pub(crate) fn bind_value_list<'a>(
    define: &'a DefineMetadata,
    dataset: &DefineDataset,
    variable: &str,
    budget: &Budget,
) -> Result<ValueListBinding<'a>, VlmBindingError> {
    // The resolved ItemGroupDef binds the selected variable's
    // `def:ValueListRef`; a variable the group never declares — or
    // one without a value list — yields no applicable projection.
    let Some(define_variable) = dataset.variable_named(variable) else {
        return Ok(ValueListBinding::Skip {
            code: "vlm_variable_not_declared",
            message: format!(
                "variable {variable} is not declared in ItemGroupDef {}",
                dataset.oid()
            ),
        });
    };
    let Some(value_list_oid) = define_variable.value_list_oid() else {
        return Ok(ValueListBinding::Skip {
            code: "vlm_no_value_list",
            message: format!(
                "variable {variable} in ItemGroupDef {} declares no def:ValueListRef",
                dataset.oid()
            ),
        });
    };
    let Some(items) = define.value_list(value_list_oid) else {
        return Err(VlmBindingError::MissingReference(format!(
            "variable {} in ItemGroupDef {} references undeclared ValueListDef {value_list_oid}",
            define_variable.oid(),
            dataset.oid()
        )));
    };

    // Every Definition reference the check needs binds before the
    // table load — a malformed item row or an unsupported
    // `Comparator` on the selected variable reports regardless of
    // row count; other variables' definitions stay unread.
    let range_count = items.iter().try_fold(0usize, |count, item| {
        item.where_clause_oid
            .as_deref()
            .and_then(|oid| define.where_clause(oid))
            .map_or(Some(count), |ranges| count.checked_add(ranges.len()))
    });
    // A capacity error here — the count or the slot arithmetic
    // overflowing, or the reservation itself — lands before any
    // item resolves, so it precedes every reference diagnostic.
    let capacity = || EvaluationError::CapacityExceeded {
        resource: CapacityResource::WorkingSet,
        needed: usize::MAX,
        limit: isize::MAX as usize,
    };
    let Some(range_count) = range_count else {
        return Err(capacity().into());
    };
    let bound_slots = items
        .len()
        .checked_mul(size_of::<BoundItem>())
        .and_then(|slots| slots.checked_add(range_count.checked_mul(size_of::<BoundRange>())?))
        .filter(|bytes| *bytes <= isize::MAX as usize);
    let permit = match bound_slots {
        Some(bytes) => budget.reserve_working(bytes)?,
        None => return Err(capacity().into()),
    };
    let mut bound: Vec<BoundItem> = Vec::with_capacity(items.len());
    for item in items {
        bound.push(bind_item(define, value_list_oid, item)?);
    }
    Ok(ValueListBinding::Bound(BoundItems {
        items: bound,
        range_count,
        permit,
    }))
}

/// Binds one `ItemRef` row against its `ItemDef`, first
/// `def:WhereClauseRef`, and first `CodeListRef` — the item's
/// `RangeCheck`s in declaration order, first failure first.
fn bind_item<'a>(
    define: &'a DefineMetadata,
    value_list_oid: &str,
    item: &'a DefineVlmItem,
) -> Result<BoundItem<'a>, VlmBindingError> {
    let Some(item_oid) = item.item_oid.as_deref() else {
        return Err(VlmBindingError::MissingReference(format!(
            "ValueListDef {value_list_oid} declares an ItemRef with no ItemOID"
        )));
    };
    if !item.item_exists {
        return Err(VlmBindingError::MissingReference(format!(
            "VLM item {item_oid} of ValueListDef {value_list_oid} names no declared ItemDef"
        )));
    }
    let Some(where_oid) = item.where_clause_oid.as_deref() else {
        return Err(VlmBindingError::MissingReference(format!(
            "VLM item {item_oid} declares no def:WhereClauseRef"
        )));
    };
    let Some(ranges) = define.where_clause(where_oid) else {
        return Err(VlmBindingError::MissingReference(format!(
            "VLM item {item_oid} references undeclared WhereClauseDef {where_oid}"
        )));
    };
    if ranges.is_empty() {
        return Err(VlmBindingError::MissingReference(format!(
            "WhereClauseDef {where_oid} declares no RangeCheck"
        )));
    }
    let mut bound_ranges = Vec::with_capacity(ranges.len());
    for range in ranges {
        let Some(column) = range.column.as_deref() else {
            let reason = match range.item_oid.as_deref() {
                Some(oid) => {
                    format!("RangeCheck def:ItemOID {oid} names no declared ItemDef")
                }
                None => {
                    format!("a RangeCheck in WhereClauseDef {where_oid} carries no def:ItemOID")
                }
            };
            return Err(VlmBindingError::MissingReference(reason));
        };
        if range.values.is_empty() {
            return Err(VlmBindingError::MissingReference(format!(
                "a RangeCheck on column {column} in WhereClauseDef {where_oid} declares no CheckValue"
            )));
        }
        let comparator = match range.comparator.as_deref() {
            None => {
                return Err(VlmBindingError::MissingReference(format!(
                    "a RangeCheck on column {column} in WhereClauseDef {where_oid} carries no Comparator"
                )));
            }
            Some("EQ") => VlmComparator::Eq,
            Some("IN") => VlmComparator::In,
            Some(other) => {
                return Err(VlmBindingError::UnsupportedComparator(format!(
                    "a RangeCheck on column {column} in WhereClauseDef {where_oid} uses unsupported Comparator {other:?}"
                )));
            }
        };
        bound_ranges.push(BoundRange {
            column,
            comparator,
            values: &range.values,
        });
    }
    let ccode = match item.codelist_oid.as_deref() {
        Some(oid) => match define.codelist(oid) {
            Some(codelist) => codelist.ccode(),
            None => {
                return Err(VlmBindingError::MissingReference(format!(
                    "VLM item {item_oid} CodeListRef {oid} names no declared CodeList"
                )));
            }
        },
        None => None,
    };
    Ok(BoundItem {
        ccode,
        ranges: bound_ranges,
    })
}

/// The sibling columns the check's sibling leaves and the outputs
/// borrow by name — expanded against the dataset's domain,
/// deduplicated in first-use order, and resolved against the
/// submitted schema — plus the working reservation covering the
/// name copies. Check-reading columns the schema lacks are not
/// projected; the row engine binds their leaves as indeterminate
/// instead. Output-only columns remain required projection inputs.
pub(crate) struct SiblingColumns {
    /// The expanded present physical names in first-use order.
    pub(crate) names: Vec<String>,
    /// Each present name's raw field index in the submitted schema,
    /// parallel to [`SiblingColumns::names`].
    pub(crate) indices: Vec<usize>,
    /// Expanded check-reading names absent from the submitted schema,
    /// in first-use order. These names must not enter the projected
    /// schema: their absence is what makes each reading leaf skip.
    pub(crate) absent_check: Vec<String>,
    /// The name slots and payload reservation.
    pub(crate) permit: WorkingPermit,
}

/// Expands and validates the sibling columns: the check's sibling
/// leaf names first, then the `Plain`/`Prefixed` output names —
/// `Plain`/`Prefixed` names only, expanded against the dataset's
/// domain like the plan binds them, deduplicated in first-use
/// order. `String`/`usize` slots plus a worst-case expanded payload
/// are leased before any name copies. A check-reading name that
/// expands successfully but is absent is returned in
/// [`SiblingColumns::absent_check`] rather than projected. An
/// output-only sibling the submitted schema lacks — or a `--` name
/// that cannot expand against the dataset domain — is
/// [`VlmBindingError::UnknownColumn`], even on a zero-row table.
pub(crate) fn bind_siblings<'a>(
    check_siblings: impl Iterator<Item = &'a str> + Clone,
    output_names: &[String],
    domain: Option<&str>,
    table: &TableMetadata,
    budget: &Budget,
) -> Result<SiblingColumns, VlmBindingError> {
    let domain_len = domain.map_or(0, str::len);
    let sibling_bound = (|| -> Option<(usize, usize)> {
        let mut slots = 0usize;
        let mut payload = 0usize;
        for name in check_siblings.clone() {
            slots = slots.checked_add(1)?;
            payload = payload.checked_add(name.len().checked_add(domain_len)?)?;
        }
        for name in output_names {
            if matches!(name_form(name), NameForm::Plain | NameForm::Prefixed) {
                slots = slots.checked_add(1)?;
                payload = payload.checked_add(name.len().checked_add(domain_len)?)?;
            }
        }
        let bytes = slots
            .checked_mul(
                size_of::<(String, bool)>()
                    .checked_add(size_of::<String>())?
                    .checked_add(size_of::<usize>())?,
            )?
            .checked_add(payload)
            .filter(|bytes| *bytes <= isize::MAX as usize)?;
        Some((slots, bytes))
    })();
    let (sibling_capacity, permit) = match sibling_bound {
        Some((slots, bytes)) => (slots, budget.reserve_working(bytes)?),
        None => return Err(table_checks::capacity().into()),
    };
    let mut siblings: Vec<(String, bool)> = Vec::with_capacity(sibling_capacity);
    for name in check_siblings {
        let expanded = expand_name(name.to_string(), domain);
        let row_reading = expanded.is_ok();
        let expanded = expanded.unwrap_or_else(|name| name);
        if !siblings.iter().any(|(sibling, _)| sibling == &expanded) {
            siblings.push((expanded, row_reading));
        }
    }
    for name in output_names {
        if matches!(name_form(name), NameForm::Plain | NameForm::Prefixed) {
            let expanded = expand_name(name.to_string(), domain).unwrap_or_else(|name| name);
            if !siblings.iter().any(|(sibling, _)| sibling == &expanded) {
                siblings.push((expanded, false));
            }
        }
    }
    // A missing row-reading column is absent from the projected
    // schema so the typed scan broadcasts `skip` for that leaf. An
    // output-only or unexpandable column remains an unresolved
    // required column — `unknown_column` even on a zero-row table.
    let present_count = siblings
        .iter()
        .filter(|(name, _)| table.name_to_index.contains_key(name))
        .count();
    let absent_count = siblings
        .iter()
        .filter(|(name, row_reading)| *row_reading && !table.name_to_index.contains_key(name))
        .count();
    let mut names = Vec::with_capacity(present_count);
    let mut sibling_indices = Vec::with_capacity(present_count);
    let mut absent_check = Vec::with_capacity(absent_count);
    for (name, row_reading) in siblings {
        match table.name_to_index.get(&name) {
            Some(&index) => {
                names.push(name);
                sibling_indices.push(index);
            }
            None if row_reading => absent_check.push(name),
            None => {
                return Err(VlmBindingError::UnknownColumn(format!(
                    "where clause or output column {name} is not a column of the submitted table"
                )));
            }
        }
    }
    Ok(SiblingColumns {
        names,
        indices: sibling_indices,
        absent_check,
        permit,
    })
}

/// The bound items resolved against the submitted schema, plus the
/// working reservation covering the prepared slots and the parsed
/// numeric values — hold the permit for the whole scan.
pub(crate) struct PreparedItems<'a> {
    /// One entry per bound item, in declaration order.
    pub(crate) items: Vec<PreparedItem<'a>>,
    /// The prepared slots and parsed-values reservation.
    pub(crate) permit: WorkingPermit,
}

/// Resolves every bound item's where-clause ranges against the
/// submitted schema: each column's declared type fixes how its
/// `CheckValue`s parse — text stays verbatim, `Int64`/`Float64`
/// parse once, anything else cannot compare. `EQ` consumes the
/// first `CheckValue` only, so malformed secondary values are never
/// parsed; `IN` parses them all. A where-clause column the schema
/// lacks is [`VlmBindingError::UnknownColumn`], an unparsable
/// numeric value or an uncomparable declared type is
/// [`VlmBindingError::InvalidRangeValue`] — all before any row is
/// scanned. The slots reservation reuses the binding's range count
/// and is leased before any column resolves; parsed numeric values
/// grow it per range.
pub(crate) fn prepare_items<'a>(
    bound: Vec<BoundItem<'a>>,
    range_count: usize,
    table: &TableMetadata,
    budget: &Budget,
) -> Result<PreparedItems<'a>, VlmBindingError> {
    // The binding only reaches the schema resolution with a
    // successful range count, so the slots arithmetic starts from
    // the plain count the binding charged.
    let prepared_slots = bound
        .len()
        .checked_mul(size_of::<PreparedItem>())
        .and_then(|slots| slots.checked_add(range_count.checked_mul(size_of::<PreparedRange>())?))
        .filter(|bytes| *bytes <= isize::MAX as usize);
    let mut prepared_permit = match prepared_slots {
        Some(bytes) => budget.reserve_working(bytes)?,
        None => {
            return Err(EvaluationError::CapacityExceeded {
                resource: CapacityResource::WorkingSet,
                needed: usize::MAX,
                limit: isize::MAX as usize,
            }
            .into());
        }
    };
    let mut prepared: Vec<PreparedItem> = Vec::with_capacity(bound.len());
    for item in bound {
        let mut prepared_ranges = Vec::with_capacity(item.ranges.len());
        for range in item.ranges {
            prepared_ranges.push(prepare_range(range, table, &mut prepared_permit)?);
        }
        prepared.push(PreparedItem {
            ccode: item.ccode,
            ranges: prepared_ranges,
        });
    }
    Ok(PreparedItems {
        items: prepared,
        permit: prepared_permit,
    })
}

/// Resolves one bound range against the schema and parses its
/// consumed `CheckValue`s for the column's declared type.
fn prepare_range<'a>(
    range: BoundRange<'a>,
    table: &TableMetadata,
    prepared_permit: &mut WorkingPermit,
) -> Result<PreparedRange<'a>, VlmBindingError> {
    let column_index = match table.name_to_index.get(range.column) {
        Some(&index) => index,
        None => {
            return Err(VlmBindingError::UnknownColumn(format!(
                "where clause column {} is not a column of the submitted table",
                range.column
            )));
        }
    };
    let consumed = match range.comparator {
        VlmComparator::Eq => &range.values[..1],
        VlmComparator::In => range.values,
    };
    let values = match &table.field_types[column_index] {
        DataType::Utf8 | DataType::LargeUtf8 => PreparedValues::Text(consumed),
        DataType::Int64 => {
            let parsed_slots = table_checks::checked_mul(consumed.len(), size_of::<Option<i64>>())?;
            prepared_permit.grow(parsed_slots)?;
            let mut parsed = Vec::with_capacity(consumed.len());
            for text in consumed {
                parsed.push(match text.as_str() {
                    "" => None,
                    text => match text.parse::<i64>() {
                        Ok(value) => Some(value),
                        Err(_) => {
                            return Err(VlmBindingError::InvalidRangeValue(format!(
                                "CheckValue {text:?} does not parse as an integer for Int64 column {}",
                                range.column
                            )));
                        }
                    },
                });
            }
            PreparedValues::Int(parsed)
        }
        DataType::Float32 => {
            let parsed_slots = table_checks::checked_mul(consumed.len(), size_of::<Option<u32>>())?;
            prepared_permit.grow(parsed_slots)?;
            let mut parsed = Vec::with_capacity(consumed.len());
            for text in consumed {
                parsed.push(match text.as_str() {
                    "" => None,
                    text => match text.parse::<f32>() {
                        Ok(value) => Some(float32_bits(value)),
                        Err(_) => {
                            return Err(VlmBindingError::InvalidRangeValue(format!(
                                "CheckValue {text:?} does not parse as a float for Float32 column {}",
                                range.column
                            )));
                        }
                    },
                });
            }
            PreparedValues::Float32(parsed)
        }
        DataType::Float64 => {
            let parsed_slots = table_checks::checked_mul(consumed.len(), size_of::<Option<u64>>())?;
            prepared_permit.grow(parsed_slots)?;
            let mut parsed = Vec::with_capacity(consumed.len());
            for text in consumed {
                parsed.push(match text.as_str() {
                    "" => None,
                    text => match text.parse::<f64>() {
                        Ok(value) => Some(float_bits(value)),
                        Err(_) => {
                            return Err(VlmBindingError::InvalidRangeValue(format!(
                                "CheckValue {text:?} does not parse as a float for Float64 column {}",
                                range.column
                            )));
                        }
                    },
                });
            }
            PreparedValues::Float(parsed)
        }
        DataType::Decimal128(precision, scale)
            if supported_decimal128(&table.field_types[column_index]) =>
        {
            let parsed_slots =
                table_checks::checked_mul(consumed.len(), size_of::<Option<(i128, i8)>>())?;
            prepared_permit.grow(parsed_slots)?;
            let mut parsed = Vec::with_capacity(consumed.len());
            for text in consumed {
                parsed.push(match text.as_str() {
                    "" => None,
                    text => match parse_decimal128_for_target(text, *precision, *scale) {
                        Some(coefficient) => Some(decimal_key(coefficient, *scale)),
                        None => {
                            return Err(VlmBindingError::InvalidRangeValue(format!(
                                "CheckValue {text:?} does not parse exactly for Decimal128({precision}, {scale}) column {}",
                                range.column
                            )));
                        }
                    },
                });
            }
            PreparedValues::Decimal(parsed)
        }
        other => {
            return Err(VlmBindingError::InvalidRangeValue(format!(
                "where clause column {} declares {other}, which a RangeCheck cannot compare",
                range.column
            )));
        }
    };
    Ok(PreparedRange {
        column_index,
        comparator: range.comparator,
        values,
    })
}

/// Whether one `RangeCheck` holds for `row` of `column`: `EQ` uses
/// the first `CheckValue`, `IN` any of them. A missing cell matches
/// a blank value; text compares exactly and case-sensitively.
pub(crate) fn range_matches(
    range: &PreparedRange<'_>,
    column: &ArrayRef,
    row: usize,
) -> Result<bool, EvaluationError> {
    let cell = cell_at(column.as_ref(), row, false)?;
    let test = |index: usize| -> bool {
        match &range.values {
            PreparedValues::Text(values) => match cell {
                Cell::Missing => values[index].is_empty(),
                Cell::Text(text) => values[index] == text,
                _ => false,
            },
            PreparedValues::Int(values) => match cell {
                Cell::Missing => values[index].is_none(),
                Cell::Int(value) => values[index] == Some(value),
                _ => false,
            },
            PreparedValues::Float32(values) => match cell {
                Cell::Missing => values[index].is_none(),
                Cell::Float32(bits) => values[index] == Some(bits),
                _ => false,
            },
            PreparedValues::Float(values) => match cell {
                Cell::Missing => values[index].is_none(),
                Cell::Float(bits) => values[index] == Some(bits),
                _ => false,
            },
            PreparedValues::Decimal(values) => match cell {
                Cell::Missing => values[index].is_none(),
                Cell::Decimal(coefficient, scale) => values[index] == Some((coefficient, scale)),
                _ => false,
            },
        }
    };
    Ok(match range.comparator {
        VlmComparator::Eq => test(0),
        VlmComparator::In => (0..match &range.values {
            PreparedValues::Text(values) => values.len(),
            PreparedValues::Int(values) => values.len(),
            PreparedValues::Float32(values) => values.len(),
            PreparedValues::Float(values) => values.len(),
            PreparedValues::Decimal(values) => values.len(),
        })
            .any(test),
    })
}

#[cfg(test)]
#[path = "vlm_tests.rs"]
mod tests;
