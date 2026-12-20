//! The row-aligned `split_by` operation: one typed text list per
//! original row, produced by splitting one physical string column on
//! a nonempty literal delimiter.
//!
//! Splitting is byte-exact and never treats the delimiter as a
//! pattern. Rust's `str::split` semantics are the contract: element
//! order, duplicates, and empty elements are preserved; an empty
//! input yields one empty element, and an input null yields an outer
//! null list. The operation never changes the row space: row count
//! and order of each original batch are preserved exactly, and no
//! synthetic rows appear.

use crate::check::engine::{TableMetadata, validate_table};
use crate::check::table_checks::{checked_add, checked_mul};
use crate::core::budget::{Budget, WorkingPermit};
use crate::core::error::{CapacityResource, EvaluationError};
use crate::operations::{StringColumn, bind_string, string_column};
use arrow_array::builder::{ListBuilder, StringBuilder};
use arrow_array::{ArrayRef, ListArray, RecordBatch, StringArray};
use arrow_buffer::Buffer;
use arrow_schema::{DataType, Field};
use std::mem::size_of;
use std::sync::Arc;

/// The Arrow type of a projected `split_by` column. The child uses
/// Arrow's nullable `Utf8` list-member field shape; split execution
/// itself never produces a null member, so only the outer list is
/// semantically nullable.
pub(crate) fn split_list_data_type() -> DataType {
    DataType::List(Arc::new(Field::new_list_field(DataType::Utf8, true)))
}

/// The exact element and text totals of one batch's split output.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct SplitStats {
    /// Total list members across non-null outer lists.
    elements: usize,
    /// Total member text bytes after delimiter removal.
    text_bytes: usize,
    /// Rows whose input cell is non-null.
    lists: usize,
}

impl SplitStats {
    fn add_cell(&mut self, cell: &str, delimiter: &str) -> Result<(), EvaluationError> {
        let mut elements = 0usize;
        let mut bytes = 0usize;
        for part in cell.split(delimiter) {
            elements = checked_add(elements, 1)?;
            bytes = checked_add(bytes, part.len())?;
        }
        self.elements = checked_add(self.elements, elements)?;
        self.text_bytes = checked_add(self.text_bytes, bytes)?;
        self.lists = checked_add(self.lists, 1)?;
        Ok(())
    }
}

fn utf8_bound(needed: usize) -> EvaluationError {
    EvaluationError::CapacityExceeded {
        resource: CapacityResource::WorkingSet,
        needed,
        limit: i32::MAX as usize,
    }
}

fn check_list_bounds(stats: SplitStats) -> Result<(), EvaluationError> {
    // `List<Utf8>` uses i32 offsets in both levels: the outer offsets
    // count members and the child Utf8 offsets count payload bytes.
    if stats.elements > i32::MAX as usize {
        return Err(utf8_bound(stats.elements));
    }
    if stats.text_bytes > i32::MAX as usize {
        return Err(utf8_bound(stats.text_bytes));
    }
    Ok(())
}

/// A `split_by` definition bound against one table's schema. Binding
/// resolves the input column as `Utf8`/`LargeUtf8` before any row is
/// scanned, so a zero-row table still reports a missing or mistyped
/// column. The reservation covers the owned delimiter copy and is
/// released when the recipe drops.
#[derive(Debug)]
pub(crate) struct RowSplit {
    /// The physical input column position.
    index: usize,
    /// The nonempty literal delimiter.
    delimiter: String,
    /// The reservation covering the owned delimiter.
    _permit: WorkingPermit,
}

/// Binds one `split_by` definition against validated table metadata.
/// `name` is the final physical column name — the caller expands any
/// `--` prefix against the source domain first.
pub(crate) fn bind_row_split(
    metadata: &TableMetadata,
    name: &str,
    delimiter: &str,
    budget: &Budget,
) -> Result<RowSplit, EvaluationError> {
    if delimiter.is_empty() {
        return Err(EvaluationError::InvalidDefinition {
            reason: "split_by delimiter must not be empty".to_string(),
        });
    }
    let index = bind_string(metadata, name)?;
    let permit = budget.reserve_working(checked_add(size_of::<String>(), delimiter.len())?)?;
    Ok(RowSplit {
        index,
        delimiter: delimiter.to_string(),
        _permit: permit,
    })
}

impl RowSplit {
    /// Borrows the input cells of one batch as text.
    fn input<'a>(&self, batch: &'a RecordBatch) -> Result<StringColumn<'a>, EvaluationError> {
        string_column(batch.column(self.index).as_ref())
    }

    /// Computes the exact output member and payload totals of one
    /// batch. This scan copies nothing; the projection reservation is
    /// taken before the builders allocate.
    fn stats(&self, batch: &RecordBatch) -> Result<SplitStats, EvaluationError> {
        let input = self.input(batch)?;
        let mut stats = SplitStats::default();
        for row in 0..batch.num_rows() {
            if let Some(cell) = input.get(row) {
                stats.add_cell(cell, &self.delimiter)?;
            }
        }
        check_list_bounds(stats)?;
        Ok(stats)
    }

    /// The exact projected payload and container bytes of one batch,
    /// including the outer offsets/validity bitmap, the child offsets
    /// and payload, and conservative array/container allowances. The
    /// member text itself is exact because delimiters never survive
    /// the split.
    pub(crate) fn projection_bytes(&self, batch: &RecordBatch) -> Result<usize, EvaluationError> {
        let rows = batch.num_rows();
        let stats = self.stats(batch)?;
        let outer_offsets = checked_mul(checked_add(rows, 1)?, size_of::<i32>())?;
        let child_offsets = checked_mul(checked_add(stats.elements, 1)?, size_of::<i32>())?;
        let payload = checked_add(checked_add(outer_offsets, child_offsets)?, stats.text_bytes)?;
        let bitmaps = checked_add(rows.div_ceil(8), stats.elements.div_ceil(8))?;
        checked_add(
            checked_add(payload, bitmaps)?,
            size_of::<ListArray>() + size_of::<StringArray>() + 6 * size_of::<Buffer>(),
        )
    }

    /// Materializes the split lists of one original batch as a
    /// nullable `List<Utf8>` column preserving the batch's row count
    /// and order exactly. The caller reserves
    /// [`Self::projection_bytes`] before calling; the builder itself
    /// allocates only after the exact i32-offset bounds pass.
    pub(crate) fn project(&self, batch: &RecordBatch) -> Result<ArrayRef, EvaluationError> {
        let rows = batch.num_rows();
        let stats = self.stats(batch)?;
        let input = self.input(batch)?;
        let mut builder = ListBuilder::with_capacity(
            StringBuilder::with_capacity(stats.elements, stats.text_bytes),
            rows,
        );
        for row in 0..rows {
            match input.get(row) {
                Some(cell) => {
                    for part in cell.split(&self.delimiter) {
                        builder.values().append_value(part);
                    }
                    builder.append(true);
                }
                None => builder.append_null(),
            }
        }
        Ok(Arc::new(builder.finish()) as ArrayRef)
    }

    /// Visits one batch's split results in row order without
    /// materializing the Arrow list column.
    fn scan<'a>(
        &'a self,
        batch: &'a RecordBatch,
        mut consume: impl FnMut(Option<&'a str>, &'a str),
    ) -> Result<(), EvaluationError> {
        let input = self.input(batch)?;
        for row in 0..batch.num_rows() {
            match input.get(row) {
                Some(cell) => consume(Some(cell), &self.delimiter),
                None => consume(None, &self.delimiter),
            }
        }
        Ok(())
    }
}

/// The per-original-row split lists of one table, concatenated in
/// batch order.
///
/// Obtained from [`split_by`].
pub struct SplitColumn {
    values: Vec<Option<Vec<String>>>,
    _permit: WorkingPermit,
}

impl SplitColumn {
    /// The split lists in original row order — an outer null for an
    /// input null. Empty elements, duplicates, and order are part of
    /// each list.
    pub fn values(&self) -> &[Option<Vec<String>>] {
        &self.values
    }
}

/// Evaluates `split_by` standalone: every row of the caller's batches
/// in order receives the literal-delimiter split of the physical
/// string column `name`. The delimiter is never a regular expression;
/// multi-character delimiters match byte-exactly. Input nulls produce
/// outer null lists.
///
/// # Errors
///
/// Returns [`EvaluationError`] when the table shape is invalid, the
/// delimiter is empty, the column is missing or not a string column,
/// the Arrow `List<Utf8>` i32-offset bounds would be exceeded, or the
/// reservation exceeds `budget`'s limits.
pub fn split_by(
    batches: &[RecordBatch],
    name: &str,
    delimiter: &str,
    budget: &Budget,
) -> Result<SplitColumn, EvaluationError> {
    let metadata = validate_table(batches)?;
    let recipe = bind_row_split(&metadata, name, delimiter, budget)?;
    let rows: usize = batches.iter().map(RecordBatch::num_rows).sum();
    let mut total = SplitStats::default();
    for batch in batches {
        let stats = recipe.stats(batch)?;
        total.elements = checked_add(total.elements, stats.elements)?;
        total.text_bytes = checked_add(total.text_bytes, stats.text_bytes)?;
        total.lists = checked_add(total.lists, stats.lists)?;
    }
    // The standalone representation owns every string. Charge the
    // outer vector, one exact `Vec<String>` per non-null row, one
    // `String` header per member, and the member payload before any
    // allocation; scanning below uses exact per-row capacities rather
    // than geometric growth.
    let payload = checked_add(
        checked_add(
            checked_mul(rows, size_of::<Option<Vec<String>>>())?,
            checked_mul(total.lists, size_of::<Vec<String>>())?,
        )?,
        checked_add(
            checked_mul(total.elements, size_of::<String>())?,
            total.text_bytes,
        )?,
    )?;
    let permit = budget.reserve_working(payload)?;
    let mut values = Vec::with_capacity(rows);
    for batch in batches {
        recipe.scan(batch, |cell, delimiter| {
            let row_values = cell.map(|cell| {
                let count = cell.split(delimiter).count();
                let mut parts = Vec::with_capacity(count);
                parts.extend(cell.split(delimiter).map(str::to_string));
                parts
            });
            values.push(row_values);
        })?;
    }
    Ok(SplitColumn {
        values,
        _permit: permit,
    })
}
