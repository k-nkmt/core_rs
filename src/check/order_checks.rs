//! Whole-table group-order checks: the ordered-set forms compare each
//! group's consecutive `name` values in input order, and the sorted-by
//! forms order rows inside each `within` group by declared sort
//! columns — the strict mode compares the 1-based rank against a
//! decimal-integer `name` target, while the default non-strict mode
//! checks agreement between the comparator order and the target order
//! with overlapping-precision ISO-8601 comparator dates forced out of
//! order. Outcomes land on the original row coordinates.

use crate::check::regex::Pattern;
use crate::check::table_checks::{
    Cell, TableLeafOutcomes, capacity, cell_at, cell_text, checked_add, checked_mul, linear,
    reserve_map_insert,
};
use crate::core::budget::Budget;
use crate::core::decimal::supported_decimal128;
use crate::core::error::EvaluationError;
use crate::core::outcome::RowOutcome;
use arrow_array::{Array, RecordBatch};
use arrow_schema::DataType;
use chrono::{Datelike, Timelike};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::mem::size_of;
use std::sync::Arc;

/// One sort key of `target_is_not_sorted_by`: a column name with its
/// direction and null placement.
#[derive(Debug, Clone)]
pub struct SortKey {
    /// The sort column's name — `Utf8`/`LargeUtf8`/`Int64`/`Float64`.
    pub name: String,
    /// `true` for `desc`, `false` for `asc`.
    pub descending: bool,
    /// `true` when nulls sort `first`, `false` for `last` —
    /// independent of `descending`.
    pub nulls_first: bool,
}

/// A whole-table group-order leaf: `name` is the target column,
/// `within` the group-key columns (empty for the whole-table
/// `is_ordered_by` forms), `mode` the operator family, and `negated`
/// the polarity.
#[derive(Debug, Clone)]
pub(crate) struct OrderCheck {
    /// The compared (ordered-set) or ranked (sorted-by) column.
    pub(crate) name: String,
    /// The group-key columns — `value` on the ordered-set forms,
    /// `within` on the sorted-by forms; empty for `is_ordered_by`.
    pub(crate) within: Vec<String>,
    /// The ordered-set or sorted-by evaluation family.
    pub(crate) mode: OrderMode,
    /// `true` for the negative operators (`is_not_ordered_set`,
    /// `is_not_ordered_by`, `target_is_not_sorted_by`).
    pub(crate) negated: bool,
}

/// The evaluation family of an [`OrderCheck`].
#[derive(Debug, Clone)]
pub(crate) enum OrderMode {
    /// Input-order adjacent comparison across `within` groups (or the
    /// whole table when `within` is empty: `is_ordered_by` /
    /// `is_not_ordered_by`).
    OrderedSet {
        /// `true` for a descending (`order: dsc`) comparison.
        descending: bool,
    },
    /// `target_is_sorted_by` / `target_is_not_sorted_by`.
    TargetSortedBy {
        /// The sort columns in declared order.
        value: Vec<SortKey>,
        /// First-capture pattern applied to a text target before
        /// parsing, or `None` to parse the cell verbatim.
        regex: Option<Arc<Pattern>>,
        /// `true` for the strict incremental-rank form.
        strict_incremental_ordering: bool,
    },
}

/// Column indices in `[name, within..., sort...]` order.
#[derive(Debug)]
pub(crate) struct BoundOrderCheck {
    columns: Vec<usize>,
    within_len: usize,
    mode: BoundOrderMode,
    negated: bool,
}

#[derive(Debug)]
enum BoundOrderMode {
    OrderedSet {
        descending: bool,
    },
    TargetSortedBy {
        /// `(descending, nulls_first)` per sort column.
        options: Vec<(bool, bool)>,
        regex: Option<Arc<Pattern>>,
        strict_incremental_ordering: bool,
    },
}

impl OrderCheck {
    /// `name` first, then group keys, then declared sort columns;
    /// `regex` is a pattern, never a column.
    pub(crate) fn column_names(&self) -> Vec<&str> {
        let mut names = Vec::with_capacity(self.columns_len());
        names.push(self.name.as_str());
        names.extend(self.within.iter().map(String::as_str));
        if let OrderMode::TargetSortedBy { value, .. } = &self.mode {
            names.extend(value.iter().map(|key| key.name.as_str()));
        }
        names
    }

    fn columns_len(&self) -> usize {
        1 + self.within.len()
            + match &self.mode {
                OrderMode::OrderedSet { .. } => 0,
                OrderMode::TargetSortedBy { value, .. } => value.len(),
            }
    }

    /// Maps every column reference; the regex pattern is untouched.
    pub(crate) fn map_names(
        &mut self,
        expand: impl Fn(String) -> Result<String, String>,
    ) -> Result<(), String> {
        self.name = expand(std::mem::take(&mut self.name))?;
        for column in &mut self.within {
            *column = expand(std::mem::take(column))?;
        }
        if let OrderMode::TargetSortedBy { value, .. } = &mut self.mode {
            for key in value {
                key.name = expand(std::mem::take(&mut key.name))?;
            }
        }
        Ok(())
    }

    /// Resolves every referenced column against the schema before any
    /// row is scanned: `Utf8`/`LargeUtf8`/`Int64`/`Float64` only, and a
    /// `regex` target must be text.
    pub(crate) fn bind(
        &self,
        name_to_index: &HashMap<String, usize>,
        field_types: &[DataType],
    ) -> Result<BoundOrderCheck, EvaluationError> {
        let mut columns = Vec::with_capacity(self.columns_len());
        for name in self.column_names() {
            let index = *name_to_index
                .get(name)
                .ok_or_else(|| EvaluationError::UnknownColumn {
                    name: name.to_string(),
                })?;
            match &field_types[index] {
                DataType::Utf8 | DataType::LargeUtf8 | DataType::Int64 | DataType::Float64 => {
                    columns.push(index)
                }
                DataType::Float32 => columns.push(index),
                DataType::Decimal128(_, _) if supported_decimal128(&field_types[index]) => {
                    columns.push(index)
                }
                other => {
                    return Err(EvaluationError::UnsupportedType {
                        data_type: other.clone(),
                    });
                }
            }
        }
        let mode = match &self.mode {
            OrderMode::OrderedSet { descending } => BoundOrderMode::OrderedSet {
                descending: *descending,
            },
            OrderMode::TargetSortedBy {
                value,
                regex,
                strict_incremental_ordering,
            } => {
                if regex.is_some()
                    && !matches!(
                        field_types[columns[0]],
                        DataType::Utf8 | DataType::LargeUtf8
                    )
                {
                    return Err(EvaluationError::UnsupportedType {
                        data_type: field_types[columns[0]].clone(),
                    });
                }
                BoundOrderMode::TargetSortedBy {
                    options: value
                        .iter()
                        .map(|key| (key.descending, key.nulls_first))
                        .collect(),
                    regex: regex.clone(),
                    strict_incremental_ordering: *strict_incremental_ordering,
                }
            }
        };
        Ok(BoundOrderCheck {
            columns,
            within_len: self.within.len(),
            mode,
            negated: self.negated,
        })
    }
}

impl BoundOrderCheck {
    pub(crate) fn evaluate(
        &self,
        batches: &[RecordBatch],
        budget: &Budget,
    ) -> Result<TableLeafOutcomes, EvaluationError> {
        let total_rows = batches
            .iter()
            .try_fold(0usize, |total, batch| total.checked_add(batch.num_rows()))
            .ok_or_else(capacity)?;
        match &self.mode {
            BoundOrderMode::TargetSortedBy {
                options,
                regex,
                strict_incremental_ordering,
            } => self.evaluate_target_sorted_by(
                batches,
                budget,
                total_rows,
                options,
                regex.as_deref(),
                *strict_incremental_ordering,
            ),
            BoundOrderMode::OrderedSet { descending } => {
                // A typed-empty input keeps only the outcome batch
                // slots — no reusable key or map entry is charged.
                if total_rows == 0 {
                    return TableLeafOutcomes::new(batches, total_rows, budget);
                }
                // One reusable group key plus its boxed copy per new
                // group — the map grows one entry at a time instead
                // of staging every row's cells.
                let key_bytes = linear(checked_mul(self.within_len, size_of::<Cell>())?)?;
                let mut scratch = key_bytes;
                if matches!(
                    batches[0].column(self.columns[0]).data_type(),
                    DataType::Int64
                        | DataType::Float64
                        | DataType::Float32
                        | DataType::Decimal128(_, _)
                ) {
                    // Two numeric-to-text scratch strings — i64/f64
                    // Display stays far under 384 bytes.
                    scratch = checked_add(scratch, linear(2 * 384)?)?;
                }
                let mut _scratch = budget.reserve_working(scratch)?;
                let mut key = Vec::new();
                key.try_reserve_exact(self.within_len)
                    .map_err(|_| capacity())?;
                let mut groups: HashMap<Box<[Cell]>, (Cell, bool)> = HashMap::new();
                // Input order: map group to (last target, group failed).
                for batch in batches {
                    let target_array = batch.column(self.columns[0]).as_ref();
                    for row in 0..batch.num_rows() {
                        let target = ordered_target(target_array, row)?;
                        key.clear();
                        for &index in &self.columns[1..] {
                            key.push(cell_at(batch.column(index).as_ref(), row, false)?);
                        }
                        let (prev, failed) = match groups.get_mut(key.as_slice()) {
                            Some(entry) => entry,
                            None => {
                                reserve_map_insert(&mut groups, &mut _scratch)?;
                                _scratch.grow(key_bytes)?;
                                groups
                                    .entry(key.clone().into_boxed_slice())
                                    .or_insert((Cell::Missing, false))
                            }
                        };
                        if !*failed
                            && !matches!((*prev, target), (Cell::Missing, _) | (_, Cell::Missing))
                        {
                            let ordering = ordered_set_cmp(*prev, target);
                            *failed = if *descending {
                                ordering.is_lt()
                            } else {
                                ordering.is_gt()
                            };
                        }
                        *prev = target;
                    }
                }
                let mut outcomes = TableLeafOutcomes::new(batches, total_rows, budget)?;
                for (batch, outcome_rows) in batches.iter().zip(outcomes.outcomes_mut().iter_mut())
                {
                    let target_array = batch.column(self.columns[0]).as_ref();
                    for (row, outcome) in outcome_rows.iter_mut().enumerate() {
                        let target = ordered_target(target_array, row)?;
                        if matches!(target, Cell::Missing | Cell::Text("")) {
                            continue;
                        }
                        key.clear();
                        for &index in &self.columns[1..] {
                            key.push(cell_at(batch.column(index).as_ref(), row, false)?);
                        }
                        if groups[key.as_slice()].1 == self.negated {
                            *outcome = RowOutcome::Fail;
                        }
                    }
                }
                Ok(outcomes)
            }
        }
    }

    /// The shared sorted-by pipeline: stage every row's target and
    /// key cells once, sort by group keys then declared sort keys,
    /// then evaluate either strict incremental ranks or non-strict
    /// sortedness. Group keys read with `fold_empty = false` in both
    /// modes so null and `""` groups stay distinct; comparator keys
    /// fold empty strings to missing only in the non-strict mode.
    fn evaluate_target_sorted_by(
        &self,
        batches: &[RecordBatch],
        budget: &Budget,
        total_rows: usize,
        options: &[(bool, bool)],
        regex: Option<&Pattern>,
        strict_incremental_ordering: bool,
    ) -> Result<TableLeafOutcomes, EvaluationError> {
        let width = self.columns.len();
        let entry = size_of::<(usize, usize, usize)>();
        let cell_count = checked_mul(total_rows, width)?;
        let mut scratch = linear(checked_mul(cell_count, size_of::<Cell>())?)?;
        scratch = checked_add(scratch, linear(checked_mul(total_rows, entry)?)?)?;
        if !strict_incremental_ordering {
            // `by_value` entries, `by_target` positions, `overlapped`
            // flags, the `dated` run buffer, and the ancestor-stack
            // index storage — each bounded by the row count because
            // groups partition the table and are processed one at a
            // time.
            scratch = checked_add(scratch, linear(checked_mul(total_rows, entry)?)?)?;
            scratch = checked_add(
                scratch,
                linear(checked_mul(total_rows, size_of::<usize>())?)?,
            )?;
            scratch = checked_add(scratch, linear(total_rows)?)?;
            scratch = checked_add(
                scratch,
                linear(checked_mul(
                    total_rows,
                    size_of::<(usize, IsoDatePrefix)>(),
                )?)?,
            )?;
            scratch = checked_add(
                scratch,
                linear(checked_mul(total_rows, size_of::<usize>())?)?,
            )?;
        }
        let _scratch = budget.reserve_working(scratch)?;
        let mut cells: Vec<Cell> = Vec::new();
        cells
            .try_reserve_exact(cell_count)
            .map_err(|_| capacity())?;
        let mut sorted: Vec<(usize, usize, usize)> = Vec::new();
        sorted
            .try_reserve_exact(total_rows)
            .map_err(|_| capacity())?;
        let mut global = 0usize;
        for (batch_ordinal, batch) in batches.iter().enumerate() {
            let target_array = batch.column(self.columns[0]).as_ref();
            for row in 0..batch.num_rows() {
                let target = cell_at(target_array, row, false)?;
                // The parsed target takes the `name` slot; the sort
                // keys never compare position 0.
                cells.push(if strict_incremental_ordering {
                    strict_target(target, target_array, row, regex, self.negated)?
                } else {
                    non_strict_target(target, regex)?
                });
                for &index in &self.columns[1..1 + self.within_len] {
                    cells.push(cell_at(batch.column(index).as_ref(), row, false)?);
                }
                for &index in &self.columns[1 + self.within_len..] {
                    cells.push(cell_at(
                        batch.column(index).as_ref(),
                        row,
                        !strict_incremental_ordering,
                    )?);
                }
                sorted.push((global, batch_ordinal, row));
                global += 1;
            }
        }
        if strict_incremental_ordering {
            sorted.sort_unstable_by(|&a, &b| {
                strict_cmp(&cells, width, self.within_len, options, a, b)
            });
        } else {
            sorted.sort_unstable_by(|&a, &b| {
                non_strict_cmp(&cells, width, self.within_len, options, a, b)
            });
        }
        let mut outcomes = TableLeafOutcomes::new(batches, total_rows, budget)?;
        if strict_incremental_ordering {
            let mut rank = 0usize;
            let mut group: Option<&[Cell]> = None;
            for &(global, batch_ordinal, row) in &sorted {
                let key = &cells[global * width + 1..global * width + 1 + self.within_len];
                if group != Some(key) {
                    group = Some(key);
                    rank = 0;
                }
                // Null and unmatched targets still occupy a rank.
                rank += 1;
                if let Cell::Int(value) = cells[global * width] {
                    let matches_rank = usize::try_from(value).ok() == Some(rank);
                    if matches_rank != self.negated {
                        outcomes.outcomes_mut()[batch_ordinal][row] = RowOutcome::Fail;
                    }
                }
            }
            return Ok(outcomes);
        }
        let key_count = options.len();
        let key_is_text: Vec<bool> = self.columns[1 + self.within_len..]
            .iter()
            .map(|&index| {
                batches.first().map_or(false, |batch| {
                    matches!(
                        batch.column(index).data_type(),
                        DataType::Utf8 | DataType::LargeUtf8
                    )
                })
            })
            .collect();
        let mut by_value: Vec<(usize, usize, usize)> = Vec::new();
        let mut by_target: Vec<usize> = Vec::new();
        let mut overlapped: Vec<bool> = Vec::new();
        let mut dated: Vec<(usize, IsoDatePrefix)> = Vec::new();
        let mut stack: Vec<(IsoDatePrefix, Vec<usize>)> = Vec::new();
        let mut start = 0usize;
        while start < sorted.len() {
            let mut end = start + 1;
            while end < sorted.len() {
                let before = sorted[start].0 * width + 1;
                let probe = sorted[end].0 * width + 1;
                if cells[probe..probe + self.within_len] != cells[before..before + self.within_len]
                {
                    break;
                }
                end += 1;
            }
            by_value.clear();
            for &entry in &sorted[start..end] {
                if !matches!(cells[entry.0 * width], Cell::Missing) {
                    by_value.push(entry);
                }
            }
            overlapped.clear();
            overlapped.resize(by_value.len(), false);
            for key in 0..key_count {
                if !key_is_text[key] {
                    continue;
                }
                detect_overlapping_dates(
                    &cells,
                    width,
                    self.within_len,
                    options,
                    &by_value,
                    key,
                    &mut overlapped,
                    &mut dated,
                    &mut stack,
                );
            }
            by_target.clear();
            by_target.extend(0..by_value.len());
            by_target.sort_unstable_by(|&left, &right| {
                compare_non_strict_target(
                    cells[by_value[left].0 * width],
                    cells[by_value[right].0 * width],
                )
                .then_with(|| left.cmp(&right))
            });
            for position in 0..by_target.len() {
                let local = by_target[position];
                let sorted_entry = by_value[position];
                let candidate = by_value[local];
                let agrees = (0..key_count).all(|key| {
                    compare_sort_key_cell(
                        cells[candidate.0 * width + 1 + self.within_len + key],
                        cells[sorted_entry.0 * width + 1 + self.within_len + key],
                        options[key].0,
                        options[key].1,
                    ) == Ordering::Equal
                });
                let is_sorted = !overlapped[local] && agrees;
                if is_sorted != self.negated {
                    outcomes.outcomes_mut()[candidate.1][candidate.2] = RowOutcome::Fail;
                }
            }
            start = end;
        }
        Ok(outcomes)
    }
}

/// The ordered-set target cell: a present `NaN` participates,
/// rendered like any other nonnumeric shape.
fn ordered_target(array: &dyn Array, row: usize) -> Result<Cell<'_>, EvaluationError> {
    let cell = cell_at(array, row, false)?;
    Ok(if matches!(cell, Cell::Missing) && !array.is_null(row) {
        Cell::Text("NaN")
    } else {
        cell
    })
}

/// The SQL INTEGER-range violation shared by every invalid strict
/// target cell — an evaluation `Error`, not `Incomplete`.
fn strict_value_error(negated: bool) -> EvaluationError {
    let operator = if negated {
        "target_is_not_sorted_by"
    } else {
        "target_is_sorted_by"
    };
    EvaluationError::Backend {
        reason: format!("{operator} requires a decimal integer in the SQL INTEGER range"),
    }
}

/// Parses one strict target cell once: `Cell::Int` on success,
/// `Cell::Missing` for a real null, a nonmatching pattern, or a
/// nonparticipating capture; every other nonnumeric content errors.
fn strict_float(value: f64, negated: bool) -> Result<Cell<'static>, EvaluationError> {
    if value.is_finite()
        && value.fract() == 0.0
        && value >= i32::MIN as f64
        && value <= i32::MAX as f64
    {
        Ok(Cell::Int(value as i64))
    } else {
        Err(strict_value_error(negated))
    }
}

fn strict_target<'c>(
    cell: Cell<'c>,
    array: &dyn Array,
    row: usize,
    regex: Option<&Pattern>,
    negated: bool,
) -> Result<Cell<'c>, EvaluationError> {
    match cell {
        Cell::Missing => {
            if array.is_null(row) {
                Ok(Cell::Missing)
            } else {
                // A present NaN is not an integral value.
                Err(strict_value_error(negated))
            }
        }
        Cell::Int(value) => i32::try_from(value)
            .map(|value| Cell::Int(value as i64))
            .map_err(|_| strict_value_error(negated)),
        Cell::Float(bits) => {
            let value = f64::from_bits(bits);
            strict_float(value, negated)
        }
        Cell::Float32(bits) => {
            let value = f64::from(f32::from_bits(bits));
            strict_float(value, negated)
        }
        Cell::Decimal(coefficient, scale) => {
            if scale == 0
                && coefficient >= i128::from(i32::MIN)
                && coefficient <= i128::from(i32::MAX)
            {
                Ok(Cell::Int(coefficient as i64))
            } else {
                Err(strict_value_error(negated))
            }
        }
        Cell::Text(text) => {
            let text =
                match regex {
                    Some(pattern) => match pattern.first_capture(text).map_err(|error| {
                        EvaluationError::Backend {
                            reason: format!("the regular expression failed: {error}"),
                        }
                    })? {
                        // No match, or a first group that did not
                        // participate: the row keeps its rank and passes.
                        None => return Ok(Cell::Missing),
                        // An empty capture is an invalid extracted value.
                        Some("") => return Err(strict_value_error(negated)),
                        Some(capture) => capture,
                    },
                    None => text,
                };
            text.trim_ascii()
                .parse::<i32>()
                .map(|value| Cell::Int(value as i64))
                .map_err(|_| strict_value_error(negated))
        }
    }
}

/// Compares two `(global, batch, row)` index entries: group columns
/// lexicographically, then declared sort columns with each key's
/// `(descending, nulls_first)` — null placement independent of
/// direction — and finally the original index.
fn strict_cmp(
    cells: &[Cell],
    width: usize,
    within_len: usize,
    options: &[(bool, bool)],
    a: (usize, usize, usize),
    b: (usize, usize, usize),
) -> Ordering {
    let left = &cells[a.0 * width..a.0 * width + width];
    let right = &cells[b.0 * width..b.0 * width + width];
    for index in 0..within_len {
        let order = compare_cells(left[1 + index], right[1 + index]);
        if order != Ordering::Equal {
            return order;
        }
    }
    for (index, &(descending, nulls_first)) in options.iter().enumerate() {
        let a_cell = left[1 + within_len + index];
        let b_cell = right[1 + within_len + index];
        match (a_cell, b_cell) {
            (Cell::Missing, Cell::Missing) => {}
            (Cell::Missing, _) => {
                return if nulls_first {
                    Ordering::Less
                } else {
                    Ordering::Greater
                };
            }
            (_, Cell::Missing) => {
                return if nulls_first {
                    Ordering::Greater
                } else {
                    Ordering::Less
                };
            }
            _ => {
                let order = compare_cells(a_cell, b_cell);
                let order = if descending { order.reverse() } else { order };
                if order != Ordering::Equal {
                    return order;
                }
            }
        }
    }
    a.0.cmp(&b.0)
}

/// Typed cell order for group and sort columns: Missing first, text
/// byte order, integers numerically, floats by `total_cmp` of the
/// normalized value. Columns share one declared type, so a mixed pair
/// falls back to a deterministic variant order.
fn compare_cells(left: Cell, right: Cell) -> Ordering {
    fn rank(cell: Cell) -> u8 {
        match cell {
            Cell::Missing => 0,
            Cell::Text(_) => 1,
            Cell::Int(_) => 2,
            Cell::Float(_) => 3,
            Cell::Float32(_) => 4,
            Cell::Decimal(..) => 5,
        }
    }
    match (left, right) {
        (Cell::Missing, Cell::Missing) => Ordering::Equal,
        (Cell::Missing, _) => Ordering::Less,
        (_, Cell::Missing) => Ordering::Greater,
        (Cell::Text(a), Cell::Text(b)) => a.cmp(b),
        (Cell::Int(a), Cell::Int(b)) => a.cmp(&b),
        (Cell::Float(a), Cell::Float(b)) => f64::from_bits(a).total_cmp(&f64::from_bits(b)),
        (Cell::Float32(a), Cell::Float32(b)) => f32::from_bits(a).total_cmp(&f32::from_bits(b)),
        (Cell::Decimal(a, sa), Cell::Decimal(b, sb)) => crate::core::decimal::cmp_decimal_parts(
            &crate::core::decimal::DecimalParts::decimal128(a, sa),
            &crate::core::decimal::DecimalParts::decimal128(b, sb),
        ),
        (a, b) => rank(a).cmp(&rank(b)),
    }
}

/// `^[0-9]+(\.[0-9]+)?$` per the pinned SQL: the integer part, then an
/// optional nonempty fraction.
fn unsigned_decimal(text: &str) -> Option<(&str, &str)> {
    let (integer, fraction) = text.split_once('.').unwrap_or((text, ""));
    if integer.is_empty() || !integer.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if text.contains('.') && (fraction.is_empty() || !fraction.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    Some((integer, fraction))
}

/// Ordered-set comparison: when both sides render as unsigned decimal
/// the values compare numerically — integer length after trimming
/// leading zeros, then integer bytes, then fraction after trimming
/// trailing zeros; anything else compares as text.
fn ordered_set_cmp(left: Cell<'_>, right: Cell<'_>) -> Ordering {
    let left = cell_text(left);
    let right = cell_text(right);
    match (unsigned_decimal(&left), unsigned_decimal(&right)) {
        (Some((li, lf)), Some((ri, rf))) => {
            let li = li.trim_start_matches('0');
            let ri = ri.trim_start_matches('0');
            li.len()
                .cmp(&ri.len())
                .then_with(|| li.cmp(ri))
                .then_with(|| lf.trim_end_matches('0').cmp(rf.trim_end_matches('0')))
        }
        _ => left.as_ref().cmp(right.as_ref()),
    }
}

/// The non-strict target cell: numeric cells keep their natural type,
/// a present `NaN` is missing, and text passes through the optional
/// capture pattern — a numeric capture parses to `Int` or finite
/// `Float`, anything else compares as the captured text. Missing
/// targets never participate in the sortedness comparison.
fn non_strict_target<'c>(
    cell: Cell<'c>,
    regex: Option<&Pattern>,
) -> Result<Cell<'c>, EvaluationError> {
    match cell {
        Cell::Text(text) => {
            let text =
                match regex {
                    Some(pattern) => match pattern.first_capture(text).map_err(|error| {
                        EvaluationError::Backend {
                            reason: format!("the regular expression failed: {error}"),
                        }
                    })? {
                        None => return Ok(Cell::Missing),
                        Some(capture) => capture,
                    },
                    None => text,
                };
            if text.is_empty() {
                return Ok(Cell::Missing);
            }
            let trimmed = text.trim_ascii();
            if regex.is_some() {
                if let Ok(value) = trimmed.parse::<i64>() {
                    return Ok(Cell::Int(value));
                }
                if let Ok(value) = trimmed.parse::<f64>() {
                    if value.is_finite() {
                        return Ok(Cell::Float(value.to_bits()));
                    }
                }
            }
            Ok(Cell::Text(text))
        }
        Cell::Float(bits) if f64::from_bits(bits).is_nan() => Ok(Cell::Missing),
        Cell::Float32(bits) if f32::from_bits(bits).is_nan() => Ok(Cell::Missing),
        other => Ok(other),
    }
}

/// Numeric ordering across the integer, float, and decimal target
/// shapes a non-strict target can take; cross-type pairs compare
/// through `f64`, exact for every magnitude regex captures produce.
fn numeric_target_ordering(left: Cell, right: Cell) -> Ordering {
    fn as_float(cell: Cell) -> f64 {
        match cell {
            Cell::Int(value) => value as f64,
            Cell::Float(bits) => f64::from_bits(bits),
            Cell::Float32(bits) => f64::from(f32::from_bits(bits)),
            Cell::Decimal(coefficient, scale) => coefficient as f64 * 10f64.powi(-i32::from(scale)),
            _ => unreachable!("numeric ordering on non-numeric cell"),
        }
    }
    if let (Cell::Int(a), Cell::Int(b)) = (left, right) {
        return a.cmp(&b);
    }
    if let (Cell::Decimal(a, sa), Cell::Decimal(b, sb)) = (left, right) {
        return crate::core::decimal::cmp_decimal_parts(
            &crate::core::decimal::DecimalParts::decimal128(a, sa),
            &crate::core::decimal::DecimalParts::decimal128(b, sb),
        );
    }
    as_float(left).total_cmp(&as_float(right))
}

/// The total order of non-strict targets: numeric values numerically,
/// text lexically, and a deterministic variant rank for mixed pairs.
fn compare_non_strict_target(left: Cell, right: Cell) -> Ordering {
    fn rank(cell: Cell) -> u8 {
        match cell {
            Cell::Missing => 0,
            Cell::Int(_) | Cell::Float(_) | Cell::Float32(_) | Cell::Decimal(..) => 1,
            Cell::Text(_) => 2,
        }
    }
    match (left, right) {
        (Cell::Missing, Cell::Missing) => Ordering::Equal,
        (Cell::Text(a), Cell::Text(b)) => a.cmp(b),
        (
            Cell::Int(_) | Cell::Float(_) | Cell::Float32(_) | Cell::Decimal(..),
            Cell::Int(_) | Cell::Float(_) | Cell::Float32(_) | Cell::Decimal(..),
        ) => numeric_target_ordering(left, right),
        _ => rank(left).cmp(&rank(right)),
    }
}

/// One comparator-column comparison: missing cells place by
/// `nulls_first` independent of direction; two ISO-8601 partial dates
/// compare by precision-aware value; anything else falls back to the
/// typed cell order. Direction reverses only the content comparison.
fn compare_sort_key_cell(left: Cell, right: Cell, descending: bool, nulls_first: bool) -> Ordering {
    let content = match (left, right) {
        (Cell::Missing, Cell::Missing) => return Ordering::Equal,
        (Cell::Missing, _) => {
            return if nulls_first {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }
        (_, Cell::Missing) => {
            return if nulls_first {
                Ordering::Greater
            } else {
                Ordering::Less
            };
        }
        (Cell::Text(a), Cell::Text(b)) => {
            match (IsoDatePrefix::parse(a), IsoDatePrefix::parse(b)) {
                (Some(a), Some(b)) => a.compare(&b),
                // A total order: dates sort before non-dates so mixed
                // runs never cycle against byte order.
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => a.cmp(b),
            }
        }
        _ => compare_cells(left, right),
    };
    if descending {
        content.reverse()
    } else {
        content
    }
}

/// The non-strict `sorted` order: group keys, then declared sort keys
/// with per-key direction and null placement, then the target, then
/// the input position.
fn non_strict_cmp(
    cells: &[Cell],
    width: usize,
    within_len: usize,
    options: &[(bool, bool)],
    a: (usize, usize, usize),
    b: (usize, usize, usize),
) -> Ordering {
    let left = &cells[a.0 * width..a.0 * width + width];
    let right = &cells[b.0 * width..b.0 * width + width];
    for index in 0..within_len {
        let order = compare_cells(left[1 + index], right[1 + index]);
        if order != Ordering::Equal {
            return order;
        }
    }
    for (index, &(descending, nulls_first)) in options.iter().enumerate() {
        let order = compare_sort_key_cell(
            left[1 + within_len + index],
            right[1 + within_len + index],
            descending,
            nulls_first,
        );
        if order != Ordering::Equal {
            return order;
        }
    }
    compare_non_strict_target(left[0], right[0]).then_with(|| a.0.cmp(&b.0))
}

/// An ISO-8601 partial date or datetime normalized to UTC when a
/// timezone offset accompanies a complete time. Components cascade in
/// precision order: year, month, day, hour, minute, second, fraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct IsoDatePrefix {
    year: i32,
    month: Option<u32>,
    day: Option<u32>,
    hour: Option<u32>,
    minute: Option<u32>,
    second: Option<u32>,
    frac_nanos: Option<u32>,
}

impl IsoDatePrefix {
    fn parse(text: &str) -> Option<Self> {
        let (date, time) = match text.find(['T', 't']) {
            Some(index) => (&text[..index], Some(&text[index + 1..])),
            None => (text, None),
        };
        let mut segments = date.split('-');
        let year_text = segments.next()?;
        if year_text.len() != 4 || !year_text.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let year: i32 = year_text.parse().ok()?;
        if segments.clone().count() > 2 {
            return None;
        }
        let month = match segments.next() {
            None => None,
            Some(text) if text.is_empty() => return None,
            Some(text) => {
                if text.len() > 2 || !text.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let month: u32 = text.parse().ok()?;
                if !(1..=12).contains(&month) {
                    return None;
                }
                Some(month)
            }
        };
        let day = match segments.next() {
            None => None,
            Some(text) if text.is_empty() => return None,
            Some(text) => {
                if text.len() > 2 || !text.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let day: u32 = text.parse().ok()?;
                if month.is_none() {
                    return None;
                }
                if chrono::NaiveDate::from_ymd_opt(year, month?, day).is_none() {
                    return None;
                }
                Some(day)
            }
        };
        if segments.next().is_some() {
            return None;
        }
        let mut prefix = IsoDatePrefix {
            year,
            month,
            day,
            hour: None,
            minute: None,
            second: None,
            frac_nanos: None,
        };
        let Some(time) = time else {
            return Some(prefix);
        };
        // A trailing bare `T` is malformed, and a time of day needs a
        // complete calendar date to keep precision meaningful.
        if time.is_empty() || prefix.day.is_none() {
            return None;
        }
        // Split the timezone suffix first: `Z`, or `±HH:MM`.
        let mut offset_minutes: Option<i32> = None;
        let mut clock = time;
        if clock.len() > 1 && matches!(clock.as_bytes()[clock.len() - 1], b'Z' | b'z') {
            offset_minutes = Some(0);
            clock = &clock[..clock.len() - 1];
        } else if let Some(position) = clock.find(|c| c == '+' || c == '-') {
            if position > 0 {
                let zone = &clock[position + 1..];
                let (hours, minutes) = zone.split_once(':')?;
                if !hours.bytes().all(|b| b.is_ascii_digit())
                    || !minutes.bytes().all(|b| b.is_ascii_digit())
                {
                    return None;
                }
                let hours: i32 = hours.parse().ok()?;
                let minutes: i32 = minutes.parse().ok()?;
                if hours > 23 || minutes > 59 {
                    return None;
                }
                let sign = if clock.as_bytes()[position] == b'-' {
                    -1
                } else {
                    1
                };
                offset_minutes = Some(sign * (hours * 60 + minutes));
                clock = &clock[..position];
            }
        }
        let mut units = clock.split(':');
        let hour_text = units.next()?;
        if hour_text.len() != 2 || !hour_text.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let hour: u32 = hour_text.parse().ok()?;
        if hour > 23 {
            return None;
        }
        prefix.hour = Some(hour);
        if let Some(minute_text) = units.next() {
            if minute_text.len() != 2 || !minute_text.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let minute: u32 = minute_text.parse().ok()?;
            if minute > 59 {
                return None;
            }
            prefix.minute = Some(minute);
            if let Some(second_text) = units.next() {
                let (second_text, frac) = match second_text.split_once('.') {
                    Some((seconds, frac)) => (seconds, Some(frac)),
                    None => (second_text, None),
                };
                if second_text.len() != 2 || !second_text.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let second: u32 = second_text.parse().ok()?;
                if second > 59 {
                    return None;
                }
                prefix.second = Some(second);
                if let Some(frac) = frac {
                    if frac.is_empty()
                        || frac.len() > 9
                        || !frac.bytes().all(|b| b.is_ascii_digit())
                    {
                        return None;
                    }
                    let nanos = format!("{frac:0<9}").parse::<u32>().ok()?;
                    // `.0`-style zero fractions are ties of the plain
                    // second, not a finer precision.
                    prefix.frac_nanos = (nanos != 0).then_some(nanos);
                }
            }
        }
        if units.next().is_some() {
            return None;
        }
        // A timezone is meaningful only with a complete date and time;
        // normalize the instant to UTC.
        if let Some(offset) = offset_minutes {
            let (day, hour) = (prefix.day?, prefix.hour?);
            let date = chrono::NaiveDate::from_ymd_opt(year, prefix.month?, day)?;
            let time = chrono::NaiveTime::from_hms_nano_opt(
                hour,
                prefix.minute.unwrap_or(0),
                prefix.second.unwrap_or(0),
                prefix.frac_nanos.unwrap_or(0),
            )?;
            let shifted = chrono::NaiveDateTime::new(date, time)
                .checked_sub_signed(chrono::Duration::minutes(i64::from(offset)))?;
            prefix.year = shifted.year();
            prefix.month = Some(shifted.month());
            prefix.day = Some(shifted.day());
            prefix.hour = Some(shifted.hour());
            prefix.minute = prefix.minute.map(|_| shifted.minute());
            prefix.second = prefix.second.map(|_| shifted.second());
            prefix.frac_nanos = prefix
                .frac_nanos
                .map(|_| shifted.nanosecond() % 1_000_000_000);
        }
        Some(prefix)
    }

    /// The number of leading components present — year alone is 1.
    fn precision(&self) -> usize {
        if self.frac_nanos.is_some() || self.second.is_some() {
            6
        } else if self.minute.is_some() {
            5
        } else if self.hour.is_some() {
            4
        } else if self.day.is_some() {
            3
        } else if self.month.is_some() {
            2
        } else {
            1
        }
    }

    /// Lexicographic component order with `None` sorting before any
    /// present component at the same position.
    fn compare(&self, other: &Self) -> Ordering {
        self.year
            .cmp(&other.year)
            .then_with(|| self.month.cmp(&other.month))
            .then_with(|| self.day.cmp(&other.day))
            .then_with(|| self.hour.cmp(&other.hour))
            .then_with(|| self.minute.cmp(&other.minute))
            .then_with(|| self.second.cmp(&other.second))
            .then_with(|| self.frac_nanos.cmp(&other.frac_nanos))
    }

    /// `true` when `self` is a coarser prefix naming the same calendar
    /// interval as the leading components of `fine`.
    fn is_strict_prefix_of(&self, fine: &Self) -> bool {
        if self.precision() >= fine.precision() {
            return false;
        }
        self.year == fine.year
            && (self.precision() < 2 || self.month == fine.month)
            && (self.precision() < 3 || self.day == fine.day)
            && (self.precision() < 4 || self.hour == fine.hour)
            && (self.precision() < 5 || self.minute == fine.minute)
            && (self.precision() < 6 || self.second == fine.second)
    }
}

/// Marks every `by_value` position whose comparator cell at sort key
/// `key` participates in an overlapping-precision date cluster: a
/// coarser partial date sharing the leading components of a finer
/// one. Runs scope to entries tied on all preceding sort keys, and
/// equal-precision values never overlap.
fn detect_overlapping_dates(
    cells: &[Cell],
    width: usize,
    within_len: usize,
    options: &[(bool, bool)],
    by_value: &[(usize, usize, usize)],
    key: usize,
    overlapped: &mut [bool],
    dated: &mut Vec<(usize, IsoDatePrefix)>,
    stack: &mut Vec<(IsoDatePrefix, Vec<usize>)>,
) {
    let mut run_start = 0usize;
    while run_start < by_value.len() {
        let mut run_end = run_start + 1;
        while run_end < by_value.len() {
            let tied = (0..key).all(|prior| {
                compare_sort_key_cell(
                    cells[by_value[run_end].0 * width + 1 + within_len + prior],
                    cells[by_value[run_start].0 * width + 1 + within_len + prior],
                    options[prior].0,
                    options[prior].1,
                ) == Ordering::Equal
            });
            if !tied {
                break;
            }
            run_end += 1;
        }
        dated.clear();
        for local in run_start..run_end {
            let cell = cells[by_value[local].0 * width + 1 + within_len + key];
            if let Cell::Text(text) = cell {
                if let Some(prefix) = IsoDatePrefix::parse(text) {
                    dated.push((local, prefix));
                }
            }
        }
        dated.sort_by(|a, b| a.1.compare(&b.1).then_with(|| a.0.cmp(&b.0)));
        stack.clear();
        for &(local, prefix) in dated.iter() {
            while stack.last().is_some_and(|(ancestor, _)| {
                !ancestor.is_strict_prefix_of(&prefix) && *ancestor != prefix
            }) {
                stack.pop();
            }
            let depth = stack.len();
            match stack.last_mut() {
                Some((top, indices)) if *top == prefix => {
                    // An equal-precision tie overlaps only when a
                    // coarser ancestor sits below it.
                    if depth > 1 {
                        overlapped[local] = true;
                    }
                    indices.push(local);
                }
                _ => {
                    if !stack.is_empty() {
                        overlapped[local] = true;
                        for (_, indices) in stack.iter() {
                            for &ancestor in indices {
                                overlapped[ancestor] = true;
                            }
                        }
                    }
                    stack.push((prefix, vec![local]));
                }
            }
        }
        run_start = run_end;
    }
}
