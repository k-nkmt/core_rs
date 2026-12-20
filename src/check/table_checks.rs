use crate::check::adjacent_rows::{AdjacentOutcomes, AdjacentRows, BoundAdjacentRows};
use crate::check::order_checks::{BoundOrderCheck, OrderCheck};
use crate::core::budget::{Budget, WorkingPermit};
use crate::core::decimal::{format_decimal128, supported_decimal128};
use crate::core::error::{CapacityResource, EvaluationError};
use crate::core::outcome::RowOutcome;
use arrow_array::{
    Array, Decimal128Array, Float32Array, Float64Array, Int64Array, LargeStringArray, RecordBatch,
    StringArray,
};
use arrow_schema::DataType;
use std::borrow::Cow;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::mem::size_of;
use std::sync::Arc;

const MAP_FIXED_BYTES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TableOperator {
    /// Key-tuple uniqueness across the table: `negated` (`is_not_unique_set`)
    /// fails duplicated tuples, `!negated` (`is_unique_set`) fails
    /// tuples occurring exactly once.
    UniqueSet {
        negated: bool,
    },
    /// Left/right pair cardinality conflicts: `negated`
    /// (`is_not_unique_relationship`) fails conflicting rows,
    /// `!negated` (`is_unique_relationship`) fails conflict-free rows.
    UniqueRelationship {
        negated: bool,
    },
    /// Single-column uniformity: `!negated` (`has_same_values`) fails
    /// uniform tables, `negated` (`has_different_values`) fails
    /// tables with two or more distinct values.
    HasSameValues {
        negated: bool,
    },
    InconsistentAcrossDataset,
    MultipleRowsWithin {
        threshold: u64,
        negated: bool,
    },
}

#[derive(Debug, Clone)]
pub(crate) struct TableCheck {
    operator: TableOperator,
    name: String,
    values: Vec<String>,
    populated: bool,
    populated_columns: Vec<String>,
}

#[derive(Debug)]
pub(crate) struct BoundTableCheck {
    operator: TableOperator,
    columns: Vec<usize>,
    filter_columns: Vec<usize>,
}

pub(crate) struct TableLeafOutcomes {
    outcomes: Vec<Vec<RowOutcome>>,
    _permit: WorkingPermit,
}

impl TableLeafOutcomes {
    /// Reserves and allocates the per-batch `Pass` outcome matrix
    /// retained in the result — empty batches keep an empty slice.
    pub(crate) fn new(
        batches: &[RecordBatch],
        total_rows: usize,
        budget: &Budget,
    ) -> Result<Self, EvaluationError> {
        let retained = checked_add(
            linear(checked_mul(batches.len(), size_of::<Vec<RowOutcome>>())?)?,
            linear(checked_mul(total_rows, size_of::<RowOutcome>())?)?,
        )?;
        let permit = budget.reserve_working(retained)?;
        Ok(Self {
            outcomes: batches
                .iter()
                .map(|batch| vec![RowOutcome::Pass; batch.num_rows()])
                .collect(),
            _permit: permit,
        })
    }

    /// Mutable access for modules filling outcomes at original row
    /// coordinates.
    pub(crate) fn outcomes_mut(&mut self) -> &mut [Vec<RowOutcome>] {
        &mut self.outcomes
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Cell<'a> {
    Missing,
    Text(&'a str),
    Int(i64),
    Float(u64),
    Float32(u32),
    /// Canonical decimal key: insignificant fractional zeroes are
    /// removed so `1.20` and `1.2` share one key; zero is `(0, 0)`.
    Decimal(i128, i8),
}

/// Canonical key form of a Decimal128 coefficient/scale pair.
pub(crate) fn decimal_key(coefficient: i128, scale: i8) -> (i128, i8) {
    if coefficient == 0 {
        return (0, 0);
    }
    let mut coefficient = coefficient;
    let mut scale = scale;
    while scale > 0 && coefficient % 10 == 0 {
        coefficient /= 10;
        scale -= 1;
    }
    (coefficient, scale)
}

impl TableCheck {
    pub(crate) fn new(operator: TableOperator, name: String, values: Vec<String>) -> Self {
        Self {
            operator,
            name,
            values,
            populated: false,
            populated_columns: Vec::new(),
        }
    }

    pub(crate) fn inconsistent(
        name: String,
        values: Vec<String>,
        populated: bool,
        populated_columns: Vec<String>,
    ) -> Self {
        Self {
            operator: TableOperator::InconsistentAcrossDataset,
            name,
            values,
            populated,
            populated_columns,
        }
    }

    fn column_names(&self) -> Vec<&str> {
        std::iter::once(self.name.as_str())
            .chain(self.values.iter().map(String::as_str))
            .chain(self.populated_columns.iter().map(String::as_str))
            .collect()
    }

    pub(crate) fn map_names(
        &mut self,
        expand: impl Fn(String) -> Result<String, String>,
    ) -> Result<(), String> {
        self.name = expand(std::mem::take(&mut self.name))?;
        for value in &mut self.values {
            *value = expand(std::mem::take(value))?;
        }
        for column in &mut self.populated_columns {
            *column = expand(std::mem::take(column))?;
        }
        Ok(())
    }

    pub(crate) fn bind(
        &self,
        name_to_index: &HashMap<String, usize>,
        field_types: &[DataType],
    ) -> Result<BoundTableCheck, EvaluationError> {
        let partial_keys = matches!(
            self.operator,
            TableOperator::UniqueRelationship { .. } | TableOperator::InconsistentAcrossDataset
        );
        let values = self
            .values
            .iter()
            .filter(|name| !partial_keys || name_to_index.contains_key(name.as_str()));
        if partial_keys && values.clone().next().is_none() {
            return Err(EvaluationError::UnknownColumn {
                name: self.values.first().unwrap_or(&self.name).clone(),
            });
        }
        let mut columns = Vec::with_capacity(self.values.len() + 1);
        for name in std::iter::once(&self.name).chain(values) {
            let index = *name_to_index
                .get(name.as_str())
                .ok_or_else(|| EvaluationError::UnknownColumn { name: name.clone() })?;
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
        let mut filter_columns = Vec::new();
        if self.populated {
            filter_columns.extend(columns.iter().copied());
        }
        if !self.populated_columns.is_empty() {
            let mut found = false;
            for name in &self.populated_columns {
                if let Some(&index) = name_to_index.get(name.as_str()) {
                    found = true;
                    if !filter_columns.contains(&index) {
                        filter_columns.push(index);
                    }
                }
            }
            if !found && !self.populated {
                return Err(EvaluationError::IncompatibleTypes {
                    reason: "no where_populated_columns exist in the table".to_string(),
                });
            }
        }
        for &index in &filter_columns {
            match &field_types[index] {
                DataType::Utf8 | DataType::LargeUtf8 | DataType::Int64 | DataType::Float64 => {}
                DataType::Float32 => {}
                DataType::Decimal128(_, _) if supported_decimal128(&field_types[index]) => {}
                other => {
                    return Err(EvaluationError::UnsupportedType {
                        data_type: other.clone(),
                    });
                }
            }
        }
        Ok(BoundTableCheck {
            operator: self.operator,
            columns,
            filter_columns,
        })
    }
}

impl BoundTableCheck {
    pub(crate) fn evaluate(
        &self,
        batches: &[RecordBatch],
        budget: &Budget,
    ) -> Result<WholeTableOutcomes, EvaluationError> {
        let fold_empty = matches!(
            self.operator,
            TableOperator::UniqueSet { .. } | TableOperator::UniqueRelationship { .. }
        );
        self.evaluate_inner(batches, budget, fold_empty)
    }

    /// Define key-sequence uniqueness: same globally
    /// grouped key tuples as `UniqueSet` — every occurrence of a
    /// duplicated tuple fails — but an empty string is not folded to
    /// null, matching what the declared keys contain.
    pub(crate) fn evaluate_define_key_uniqueness(
        &self,
        batches: &[RecordBatch],
        budget: &Budget,
    ) -> Result<WholeTableOutcomes, EvaluationError> {
        debug_assert_eq!(self.operator, TableOperator::UniqueSet { negated: true });
        self.evaluate_inner(batches, budget, false)
    }

    fn evaluate_inner(
        &self,
        batches: &[RecordBatch],
        budget: &Budget,
        fold_empty: bool,
    ) -> Result<WholeTableOutcomes, EvaluationError> {
        if let TableOperator::HasSameValues { negated } = self.operator {
            let uniform = self.uniform_values(batches)?;
            let fail = uniform != negated;
            return Ok(WholeTableOutcomes::Constant(if fail {
                RowOutcome::Fail
            } else {
                RowOutcome::Pass
            }));
        }
        let total_rows = batches
            .iter()
            .try_fold(0usize, |total, batch| total.checked_add(batch.num_rows()))
            .ok_or_else(capacity)?;
        let key_len = self.columns.len();
        let filter_len = self.filter_columns.len();
        let key_cells = checked_mul(total_rows, key_len)?;
        let key_bytes = linear(checked_mul(key_cells, size_of::<Cell>())?)?;
        let mut scratch = checked_add(
            key_bytes,
            checked_mul(checked_add(key_len, filter_len)?, size_of::<&dyn Array>())?,
        )?;
        scratch = match self.operator {
            TableOperator::UniqueSet { .. } | TableOperator::MultipleRowsWithin { .. } => {
                checked_add(scratch, map_bytes::<&[Cell<'_>], u64>(total_rows)?)?
            }
            TableOperator::UniqueRelationship { .. } => checked_add(
                scratch,
                checked_add(
                    map_bytes::<Cell<'_>, (usize, bool)>(total_rows)?,
                    map_bytes::<&[Cell<'_>], (usize, bool)>(total_rows)?,
                )?,
            )?,
            TableOperator::HasSameValues { .. } => unreachable!("evaluated before building keys"),
            TableOperator::InconsistentAcrossDataset => {
                let mut extra = map_bytes::<&[Cell<'_>], (Cell<'_>, bool)>(total_rows)?;
                if filter_len > 0 {
                    extra =
                        checked_add(extra, linear(checked_mul(total_rows, size_of::<bool>())?)?)?;
                }
                checked_add(scratch, extra)?
            }
        };
        let _scratch = budget.reserve_working(scratch)?;

        let mut keys: Vec<Cell> = Vec::with_capacity(key_cells);
        let mut participating: Vec<bool> = if filter_len > 0 {
            Vec::with_capacity(total_rows)
        } else {
            Vec::new()
        };
        for batch in batches {
            let arrays: Vec<&dyn Array> = self
                .columns
                .iter()
                .map(|&index| batch.column(index).as_ref())
                .collect();
            let filter_arrays: Vec<&dyn Array> = self
                .filter_columns
                .iter()
                .map(|&index| batch.column(index).as_ref())
                .collect();
            for row in 0..batch.num_rows() {
                if filter_len > 0 {
                    let mut include = true;
                    for array in &filter_arrays {
                        include &= populated_at(*array, row)?;
                    }
                    participating.push(include);
                }
                for array in &arrays {
                    keys.push(cell_at(*array, row, fold_empty)?);
                }
            }
        }

        let mut outcomes = TableLeafOutcomes::new(batches, total_rows, budget)?;

        match self.operator {
            TableOperator::UniqueSet { negated } => {
                let mut counts: HashMap<&[Cell], u64> = HashMap::new();
                counts.try_reserve(total_rows).map_err(|_| capacity())?;
                for key in keys.chunks_exact(key_len) {
                    *counts.entry(key).or_insert(0) += 1;
                }
                for (outcome, key) in outcomes
                    .outcomes
                    .iter_mut()
                    .flatten()
                    .zip(keys.chunks_exact(key_len))
                {
                    let count = counts.get(key).copied().unwrap_or(0);
                    if if negated { count > 1 } else { count == 1 } {
                        *outcome = RowOutcome::Fail;
                    }
                }
            }
            TableOperator::MultipleRowsWithin { threshold, negated } => {
                let mut counts: HashMap<&[Cell], u64> = HashMap::new();
                counts.try_reserve(total_rows).map_err(|_| capacity())?;
                for key in keys.chunks_exact(key_len) {
                    *counts.entry(key).or_insert(0) += 1;
                }
                for (outcome, key) in outcomes
                    .outcomes
                    .iter_mut()
                    .flatten()
                    .zip(keys.chunks_exact(key_len))
                {
                    let count = counts.get(key).copied().unwrap_or(0);
                    if if negated {
                        count <= threshold
                    } else {
                        count > threshold
                    } {
                        *outcome = RowOutcome::Fail;
                    }
                }
            }
            TableOperator::UniqueRelationship { negated } => {
                let mut left: HashMap<Cell, (usize, bool)> = HashMap::new();
                left.try_reserve(total_rows).map_err(|_| capacity())?;
                let mut right: HashMap<&[Cell], (usize, bool)> = HashMap::new();
                right.try_reserve(total_rows).map_err(|_| capacity())?;
                for (index, key) in keys.chunks_exact(key_len).enumerate() {
                    match left.entry(key[0]) {
                        Entry::Occupied(mut entry) => {
                            if key_at(&keys, entry.get().0, key_len)[1..] != key[1..] {
                                entry.get_mut().1 = true;
                            }
                        }
                        Entry::Vacant(entry) => {
                            entry.insert((index, false));
                        }
                    }
                    match right.entry(&key[1..]) {
                        Entry::Occupied(mut entry) => {
                            if key_at(&keys, entry.get().0, key_len)[0] != key[0] {
                                entry.get_mut().1 = true;
                            }
                        }
                        Entry::Vacant(entry) => {
                            entry.insert((index, false));
                        }
                    }
                }
                for (outcome, key) in outcomes
                    .outcomes
                    .iter_mut()
                    .flatten()
                    .zip(keys.chunks_exact(key_len))
                {
                    let conflict = left.get(&key[0]).is_some_and(|(_, conflict)| *conflict)
                        || right.get(&key[1..]).is_some_and(|(_, conflict)| *conflict);
                    if conflict == negated {
                        *outcome = RowOutcome::Fail;
                    }
                }
            }
            TableOperator::HasSameValues { .. } => {
                unreachable!("evaluated before building keys")
            }
            TableOperator::InconsistentAcrossDataset => {
                let mut groups: HashMap<&[Cell], (Cell, bool)> = HashMap::new();
                groups.try_reserve(total_rows).map_err(|_| capacity())?;
                for (index, key) in keys.chunks_exact(key_len).enumerate() {
                    if !participates(&participating, index) {
                        continue;
                    }
                    match groups.entry(&key[1..]) {
                        Entry::Occupied(mut entry) => {
                            if entry.get().0 != key[0] {
                                entry.get_mut().1 = true;
                            }
                        }
                        Entry::Vacant(entry) => {
                            entry.insert((key[0], false));
                        }
                    }
                }
                for (index, (outcome, key)) in outcomes
                    .outcomes
                    .iter_mut()
                    .flatten()
                    .zip(keys.chunks_exact(key_len))
                    .enumerate()
                {
                    if participates(&participating, index)
                        && groups.get(&key[1..]).is_some_and(|(_, conflict)| *conflict)
                    {
                        *outcome = RowOutcome::Fail;
                    }
                }
            }
        }
        Ok(WholeTableOutcomes::Columns(outcomes))
    }

    /// `true` when every row shares one value — including empty and
    /// single-row tables, which have no differing pair.
    fn uniform_values(&self, batches: &[RecordBatch]) -> Result<bool, EvaluationError> {
        let mut first = None;
        for batch in batches {
            let column = batch.column(self.columns[0]).as_ref();
            for row in 0..batch.num_rows() {
                let value = cell_at(column, row, false)?;
                if *first.get_or_insert(value) != value {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
}

/// The whole-table set and ordered-list operators: `name` reads a
/// string column across every batch and `right` is a fixed string
/// list or a second string column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TableSetOperator {
    NotContainsAll,
    ContainsAll,
    SharesNoElementsWith,
    SharesAtLeastOneElementWith,
    SharesExactlyOneElementWith,
    IsNotOrderedSubsetOf,
    IsOrderedSubsetOf,
}

/// Evaluates a whole-schema collection comparison: `true` is the
/// failing outcome. `not_contains_all` fails when a required name is
/// absent, `is_not_ordered_subset_of` fails when `left` is not an
/// ordered subsequence of `right` (each member needs its own later
/// match), and `shares_no_elements_with` fails when the lists share no
/// names.
pub(crate) fn collection_fails<'a>(
    operator: &TableSetOperator,
    mut left: impl Iterator<Item = &'a str> + Clone,
    right: &[String],
) -> bool {
    match operator {
        TableSetOperator::NotContainsAll => right
            .iter()
            .any(|required| !left.clone().any(|actual| actual == required.as_str())),
        TableSetOperator::ContainsAll => right
            .iter()
            .all(|required| left.clone().any(|actual| actual == required.as_str())),
        TableSetOperator::IsNotOrderedSubsetOf => {
            let mut stream = right.iter();
            !left.all(|value| stream.any(|next| next.as_str() == value))
        }
        TableSetOperator::IsOrderedSubsetOf => {
            let mut stream = right.iter();
            left.all(|value| stream.any(|next| next.as_str() == value))
        }
        TableSetOperator::SharesNoElementsWith => {
            !left.any(|value| right.iter().any(|other| other.as_str() == value))
        }
        TableSetOperator::SharesAtLeastOneElementWith => {
            left.any(|value| right.iter().any(|other| other.as_str() == value))
        }
        TableSetOperator::SharesExactlyOneElementWith => {
            let mut first_match: Option<&str> = None;
            for value in left {
                if right.iter().any(|other| other.as_str() == value) {
                    match first_match {
                        None => first_match = Some(value),
                        Some(first) if first != value => return false,
                        _ => {}
                    }
                }
            }
            first_match.is_some()
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) enum TableSetOperand<C> {
    Values(Arc<[String]>),
    Column(C),
}

#[derive(Debug, Clone)]
pub(crate) struct TableSetCheck {
    pub(crate) operator: TableSetOperator,
    pub(crate) name: String,
    pub(crate) right: TableSetOperand<String>,
}

#[derive(Debug)]
pub(crate) struct BoundTableSetCheck {
    operator: TableSetOperator,
    name: usize,
    right: TableSetOperand<usize>,
}

#[derive(Debug, Clone)]
pub(crate) enum WholeTableCheck {
    Columns(TableCheck),
    Adjacent(AdjacentRows<String>),
    Set(TableSetCheck),
    Order(OrderCheck),
}

impl From<TableCheck> for WholeTableCheck {
    fn from(check: TableCheck) -> Self {
        WholeTableCheck::Columns(check)
    }
}

impl From<AdjacentRows<String>> for WholeTableCheck {
    fn from(check: AdjacentRows<String>) -> Self {
        WholeTableCheck::Adjacent(check)
    }
}

impl From<OrderCheck> for WholeTableCheck {
    fn from(check: OrderCheck) -> Self {
        WholeTableCheck::Order(check)
    }
}

impl WholeTableCheck {
    pub(crate) fn column_names(&self) -> Vec<&str> {
        match self {
            WholeTableCheck::Columns(check) => check.column_names(),
            WholeTableCheck::Adjacent(adjacent) => adjacent.column_names(),
            WholeTableCheck::Set(set) => set.column_names(),
            WholeTableCheck::Order(check) => check.column_names(),
        }
    }

    pub(crate) fn map_names(
        &mut self,
        expand: impl Fn(String) -> Result<String, String>,
    ) -> Result<(), String> {
        match self {
            WholeTableCheck::Columns(check) => check.map_names(expand),
            WholeTableCheck::Adjacent(adjacent) => adjacent.map_names(expand),
            WholeTableCheck::Set(set) => set.map_names(expand),
            WholeTableCheck::Order(check) => check.map_names(expand),
        }
    }

    pub(crate) fn bind(
        &self,
        name_to_index: &HashMap<String, usize>,
        field_types: &[DataType],
    ) -> Result<BoundWholeTableCheck, EvaluationError> {
        Ok(match self {
            WholeTableCheck::Columns(check) => {
                BoundWholeTableCheck::Columns(check.bind(name_to_index, field_types)?)
            }
            WholeTableCheck::Adjacent(adjacent) => {
                BoundWholeTableCheck::Adjacent(adjacent.bind(name_to_index, field_types)?)
            }
            WholeTableCheck::Set(set) => {
                BoundWholeTableCheck::Set(set.bind(name_to_index, field_types)?)
            }
            WholeTableCheck::Order(check) => {
                BoundWholeTableCheck::Order(check.bind(name_to_index, field_types)?)
            }
        })
    }
}

impl TableSetCheck {
    /// `name` first, then the column operand when `right` is one —
    /// fixed lists contribute no column references.
    fn column_names(&self) -> Vec<&str> {
        let mut names = vec![self.name.as_str()];
        if let TableSetOperand::Column(column) = &self.right {
            names.push(column.as_str());
        }
        names
    }

    /// Maps real column names only; list elements stay literal.
    fn map_names(
        &mut self,
        expand: impl Fn(String) -> Result<String, String>,
    ) -> Result<(), String> {
        self.name = expand(std::mem::take(&mut self.name))?;
        if let TableSetOperand::Column(column) = &mut self.right {
            *column = expand(std::mem::take(column))?;
        }
        Ok(())
    }

    fn bind(
        &self,
        name_to_index: &HashMap<String, usize>,
        field_types: &[DataType],
    ) -> Result<BoundTableSetCheck, EvaluationError> {
        fn string_column(
            name_to_index: &HashMap<String, usize>,
            field_types: &[DataType],
            name: &str,
        ) -> Result<usize, EvaluationError> {
            let index = *name_to_index
                .get(name)
                .ok_or_else(|| EvaluationError::UnknownColumn {
                    name: name.to_string(),
                })?;
            match &field_types[index] {
                DataType::Utf8 | DataType::LargeUtf8 => Ok(index),
                other => Err(EvaluationError::UnsupportedType {
                    data_type: other.clone(),
                }),
            }
        }
        Ok(BoundTableSetCheck {
            operator: self.operator,
            name: string_column(name_to_index, field_types, &self.name)?,
            right: match &self.right {
                TableSetOperand::Values(values) => TableSetOperand::Values(Arc::clone(values)),
                TableSetOperand::Column(column) => {
                    TableSetOperand::Column(string_column(name_to_index, field_types, column)?)
                }
            },
        })
    }
}

impl BoundTableSetCheck {
    /// Evaluates the whole-table predicate once: the outcome is
    /// constant across rows, so the right-side index and its scratch
    /// reservation drop with this call.
    pub(crate) fn evaluate(
        &self,
        batches: &[RecordBatch],
        budget: &Budget,
    ) -> Result<WholeTableOutcomes, EvaluationError> {
        // First-position index over non-empty right values,
        // preserving earliest occurrence across all batches.
        let mut scratch = budget.reserve_working(0)?;
        let mut right: HashMap<&str, usize> = HashMap::new();
        match &self.right {
            TableSetOperand::Values(values) => {
                scratch.grow(map_bytes::<&str, usize>(values.len())?)?;
                right.try_reserve(values.len()).map_err(|_| capacity())?;
                for (position, value) in values.iter().enumerate() {
                    if !value.is_empty() {
                        right.entry(value.as_str()).or_insert(position);
                    }
                }
            }
            TableSetOperand::Column(column) => {
                // A column operand grows the index per new value —
                // each insert charges only the capacity delta.
                for (position, value) in text_values(batches, *column).enumerate() {
                    let value = value?;
                    if !right.contains_key(value) {
                        reserve_map_insert(&mut right, &mut scratch)?;
                        right.insert(value, position);
                    }
                }
            }
        }
        let fail = match self.operator {
            TableSetOperator::NotContainsAll => {
                // `not_contains_all` only takes a fixed list; the
                // original length keeps duplicates and empty
                // strings, which can never be matched.
                let TableSetOperand::Values(values) = &self.right else {
                    unreachable!("not_contains_all takes a fixed list")
                };
                let mut matched = 0usize;
                for value in text_values(batches, self.name) {
                    if right.remove(value?).is_some() {
                        matched += 1;
                    }
                }
                matched < values.len()
            }
            TableSetOperator::ContainsAll => {
                // The exact complement of `not_contains_all`: the
                // original length keeps duplicates and empty strings,
                // which can never be matched.
                let TableSetOperand::Values(values) = &self.right else {
                    unreachable!("contains_all takes a fixed list")
                };
                let mut matched = 0usize;
                for value in text_values(batches, self.name) {
                    if right.remove(value?).is_some() {
                        matched += 1;
                    }
                }
                matched == values.len()
            }
            TableSetOperator::SharesNoElementsWith => {
                let mut shares = false;
                for value in text_values(batches, self.name) {
                    if right.contains_key(value?) {
                        shares = true;
                        break;
                    }
                }
                !shares
            }
            TableSetOperator::SharesAtLeastOneElementWith => {
                let mut shares = false;
                for value in text_values(batches, self.name) {
                    if right.contains_key(value?) {
                        shares = true;
                        break;
                    }
                }
                shares
            }
            TableSetOperator::SharesExactlyOneElementWith => {
                // `remove` deduplicates repeated shared values in the
                // left column, so only distinct shared members count.
                let mut shared = 0usize;
                for value in text_values(batches, self.name) {
                    if right.remove(value?).is_some() {
                        shared += 1;
                        if shared > 1 {
                            break;
                        }
                    }
                }
                shared == 1
            }
            TableSetOperator::IsNotOrderedSubsetOf => {
                let mut fail = false;
                let mut previous: Option<usize> = None;
                for value in text_values(batches, self.name) {
                    let Some(&position) = right.get(value?) else {
                        fail = true;
                        break;
                    };
                    if previous.is_some_and(|previous| position <= previous) {
                        fail = true;
                        break;
                    }
                    previous = Some(position);
                }
                fail
            }
            TableSetOperator::IsOrderedSubsetOf => {
                let mut not_subset = false;
                let mut previous: Option<usize> = None;
                for value in text_values(batches, self.name) {
                    let Some(&position) = right.get(value?) else {
                        not_subset = true;
                        break;
                    };
                    if previous.is_some_and(|previous| position <= previous) {
                        not_subset = true;
                        break;
                    }
                    previous = Some(position);
                }
                !not_subset
            }
        };
        Ok(WholeTableOutcomes::Constant(if fail {
            RowOutcome::Fail
        } else {
            RowOutcome::Pass
        }))
    }
}

pub(crate) enum BoundWholeTableCheck {
    Columns(BoundTableCheck),
    Adjacent(BoundAdjacentRows),
    Set(BoundTableSetCheck),
    Order(BoundOrderCheck),
}

impl BoundWholeTableCheck {
    pub(crate) fn evaluate(
        &self,
        batches: &[RecordBatch],
        budget: &Budget,
    ) -> Result<WholeTableOutcomes, EvaluationError> {
        match self {
            BoundWholeTableCheck::Columns(check) => check.evaluate(batches, budget),
            BoundWholeTableCheck::Adjacent(adjacent) => Ok(WholeTableOutcomes::Adjacent(
                adjacent.evaluate(batches, budget)?,
            )),
            BoundWholeTableCheck::Set(set) => set.evaluate(batches, budget),
            BoundWholeTableCheck::Order(check) => Ok(WholeTableOutcomes::Columns(
                check.evaluate(batches, budget)?,
            )),
        }
    }
}

pub(crate) enum WholeTableOutcomes {
    Constant(RowOutcome),
    Columns(TableLeafOutcomes),
    Adjacent(AdjacentOutcomes),
}

impl WholeTableOutcomes {
    pub(crate) fn batch(&self, ordinal: usize) -> Option<&[RowOutcome]> {
        match self {
            WholeTableOutcomes::Constant(_) => None,
            WholeTableOutcomes::Columns(outcomes) => outcomes.batch(ordinal),
            WholeTableOutcomes::Adjacent(outcomes) => outcomes.batch(ordinal),
        }
    }
}

impl TableLeafOutcomes {
    pub(crate) fn batch(&self, ordinal: usize) -> Option<&[RowOutcome]> {
        self.outcomes.get(ordinal).map(Vec::as_slice)
    }
}

fn participates(participating: &[bool], index: usize) -> bool {
    participating.is_empty() || participating[index]
}

fn populated_at(array: &dyn Array, row: usize) -> Result<bool, EvaluationError> {
    Ok(match cell_at(array, row, false)? {
        Cell::Missing => false,
        Cell::Text(text) => !text.is_empty(),
        Cell::Int(_) | Cell::Float(_) | Cell::Float32(_) | Cell::Decimal(..) => true,
    })
}

/// Non-empty text cells of a bound string column, in batch order:
/// nulls and empty strings drop out of every set operand.
fn text_values(
    batches: &[RecordBatch],
    column: usize,
) -> impl Iterator<Item = Result<&str, EvaluationError>> {
    batches.iter().flat_map(move |batch| {
        let array = batch.column(column).as_ref();
        (0..batch.num_rows()).filter_map(move |row| match cell_at(array, row, true) {
            Ok(Cell::Missing) => None,
            Ok(Cell::Text(value)) => Some(Ok(value)),
            Err(error) => Some(Err(error)),
            _ => unreachable!("bound as a string column"),
        })
    })
}

/// Renders a non-missing cell as its canonical linking/ordered-set
/// text: integers exactly, floats in the shortest round-trip notation
/// of their input width, and decimals in canonical non-exponential
/// notation.
pub(crate) fn cell_text(cell: Cell<'_>) -> Cow<'_, str> {
    match cell {
        Cell::Text(text) => Cow::Borrowed(text),
        Cell::Int(value) => Cow::Owned(value.to_string()),
        Cell::Float(bits) => Cow::Owned(f64::from_bits(bits).to_string()),
        Cell::Float32(bits) => Cow::Owned(f32::from_bits(bits).to_string()),
        Cell::Decimal(coefficient, scale) => {
            let mut text = String::new();
            format_decimal128(coefficient, scale, &mut text);
            Cow::Owned(text)
        }
        Cell::Missing => Cow::Borrowed(""),
    }
}

pub(crate) fn cell_at(
    array: &dyn Array,
    row: usize,
    fold_empty: bool,
) -> Result<Cell<'_>, EvaluationError> {
    if array.is_null(row) {
        return Ok(Cell::Missing);
    }
    match array.data_type() {
        DataType::Utf8 => {
            let value = typed_array::<StringArray>(array)?.value(row);
            Ok(if fold_empty && value.is_empty() {
                Cell::Missing
            } else {
                Cell::Text(value)
            })
        }
        DataType::LargeUtf8 => {
            let value = typed_array::<LargeStringArray>(array)?.value(row);
            Ok(if fold_empty && value.is_empty() {
                Cell::Missing
            } else {
                Cell::Text(value)
            })
        }
        DataType::Int64 => Ok(Cell::Int(typed_array::<Int64Array>(array)?.value(row))),
        DataType::Float32 => {
            let value = typed_array::<Float32Array>(array)?.value(row);
            Ok(if value.is_nan() {
                Cell::Missing
            } else {
                Cell::Float32(float32_bits(value))
            })
        }
        DataType::Float64 => {
            let value = typed_array::<Float64Array>(array)?.value(row);
            Ok(if value.is_nan() {
                Cell::Missing
            } else {
                Cell::Float(float_bits(value))
            })
        }
        DataType::Decimal128(_, scale) if supported_decimal128(array.data_type()) => {
            let value = typed_array::<Decimal128Array>(array)?.value(row);
            let (coefficient, scale) = decimal_key(value, *scale);
            Ok(Cell::Decimal(coefficient, scale))
        }
        other => Err(EvaluationError::UnsupportedType {
            data_type: other.clone(),
        }),
    }
}

fn typed_array<'a, T: Array + 'static>(array: &'a dyn Array) -> Result<&'a T, EvaluationError> {
    array
        .as_any()
        .downcast_ref::<T>()
        .ok_or_else(|| EvaluationError::Backend {
            reason: "table check column has an unexpected array type".to_string(),
        })
}

/// `value` as an `i64` when it is a finite, in-range integer — the
/// exactness gate every cross-type numeric equality uses.
pub(crate) fn exact_i64(value: f64) -> Option<i64> {
    (value.is_finite()
        && (-9223372036854775808.0..9223372036854775808.0).contains(&value)
        && value.fract() == 0.0)
        .then_some(value as i64)
}

pub(crate) fn float32_bits(value: f32) -> u32 {
    if value == 0.0 {
        0.0f32.to_bits()
    } else {
        value.to_bits()
    }
}

pub(crate) fn float_bits(value: f64) -> u64 {
    if value == 0.0 {
        0.0f64.to_bits()
    } else {
        value.to_bits()
    }
}

fn key_at<'a>(keys: &'a [Cell<'a>], index: usize, key_len: usize) -> &'a [Cell<'a>] {
    &keys[index * key_len..index * key_len + key_len]
}

/// Grows `map`'s working-set reservation by the `map_bytes` delta of
/// one new entry, then reserves real capacity for it. The cumulative
/// permit covers a conservative full-size estimate before the map's
/// own allocation lands.
pub(crate) fn reserve_map_insert<K: Eq + std::hash::Hash, V>(
    map: &mut HashMap<K, V>,
    permit: &mut WorkingPermit,
) -> Result<(), EvaluationError> {
    let next = checked_add(map.len(), 1)?;
    let extra = map_bytes::<K, V>(next)? - map_bytes::<K, V>(map.len())?;
    if extra != 0 {
        permit.grow(extra)?;
    }
    map.try_reserve(1).map_err(|_| capacity())
}

pub(crate) fn map_bytes<K, V>(entries: usize) -> Result<usize, EvaluationError> {
    if entries == 0 {
        return Ok(0);
    }
    let buckets = checked_mul(
        entries
            .checked_next_power_of_two()
            .ok_or_else(capacity)?
            .max(4),
        2,
    )?;
    checked_add(
        checked_mul(buckets, size_of::<(K, V)>() + 1)?,
        MAP_FIXED_BYTES,
    )
}

pub(crate) fn linear(bytes: usize) -> Result<usize, EvaluationError> {
    if bytes > isize::MAX as usize {
        return Err(capacity());
    }
    Ok(bytes)
}

pub(crate) fn capacity() -> EvaluationError {
    EvaluationError::CapacityExceeded {
        resource: CapacityResource::WorkingSet,
        needed: usize::MAX,
        limit: usize::MAX,
    }
}

pub(crate) fn checked_add(base: usize, extra: usize) -> Result<usize, EvaluationError> {
    base.checked_add(extra).ok_or_else(capacity)
}

pub(crate) fn checked_mul(base: usize, factor: usize) -> Result<usize, EvaluationError> {
    base.checked_mul(factor).ok_or_else(capacity)
}

#[cfg(test)]
#[path = "table_checks_tests.rs"]
mod tests;
