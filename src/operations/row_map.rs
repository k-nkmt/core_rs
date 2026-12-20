//! The row-aligned `map` operation: a lookup table taking the values
//! of input columns of the original table to an output string,
//! producing one typed text value per original row.
//!
//! The operation never changes the row space: row count and order of
//! each original batch are preserved exactly, and no synthetic rows
//! appear. A single item carrying only `output` is a constant
//! assignment; otherwise every item shares one nonempty key-column set
//! and string cells match byte-exactly — case, whitespace, and `""`
//! significant. Duplicate key conditions are a definition error rather
//! than a multi-row expansion. An unmatched tuple and a null key cell
//! both produce a typed null, while a physically absent key column
//! leaves no truthful value at all.

use crate::check::engine::{TableMetadata, validate_table};
use crate::check::table_checks::{checked_add, checked_mul};
use crate::core::budget::{Budget, WorkingPermit};
use crate::core::error::EvaluationError;
use crate::operations::{StringColumn, bind_string, string_column};
use arrow_array::builder::LargeStringBuilder;
use arrow_array::{ArrayRef, RecordBatch};
use std::collections::HashMap;
use std::mem::size_of;

/// One `map` item: the key-cell conditions a row must match exactly,
/// plus the output those rows receive. A keyless item matches every
/// row — the constant-assignment form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapEntry {
    keys: Vec<(String, String)>,
    output: String,
}

impl MapEntry {
    /// Creates one item: `keys` are the `(column, value)` exact-match
    /// conditions in declaration order, `output` the result text rows
    /// receive when every condition matches.
    pub fn new(keys: Vec<(String, String)>, output: String) -> Self {
        Self { keys, output }
    }

    /// The `(column, value)` conditions in declaration order.
    pub fn keys(&self) -> &[(String, String)] {
        &self.keys
    }

    /// The output matched rows receive.
    pub fn output(&self) -> &str {
        &self.output
    }
}

/// The structural defect of one `map` definition, independent of any
/// dataset schema. Rule validation reports these as definition
/// diagnostics; the evaluation paths surface them as
/// [`EvaluationError::InvalidDefinition`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MapStructureError {
    /// The array carries no item.
    EmptyEntries,
    /// One item repeats a key column.
    RepeatedKeyColumn {
        /// The item index.
        entry: usize,
        /// The repeated column.
        column: String,
    },
    /// One item's key columns differ from the shared set — including
    /// a keyless item outside the constant-assignment form.
    InconsistentKeyColumns {
        /// The item index.
        entry: usize,
    },
    /// Two items carry the same key conditions.
    DuplicateConditions {
        /// The later item index.
        entry: usize,
        /// The earlier item index carrying the same conditions.
        earlier: usize,
    },
}

impl MapStructureError {
    /// The standalone/evaluation rendering of the defect.
    pub(crate) fn message(&self) -> String {
        match self {
            Self::EmptyEntries => "map must be a non-empty array".to_string(),
            Self::RepeatedKeyColumn { entry, column } => {
                format!("map item {entry} repeats key column {column:?}")
            }
            Self::InconsistentKeyColumns { entry } => {
                format!("map item {entry} does not use the shared key column set")
            }
            Self::DuplicateConditions { entry, earlier } => {
                format!("map items {earlier} and {entry} carry the same key conditions")
            }
        }
    }

    /// Converts the defect into an evaluation-time definition error.
    pub(crate) fn into_error(self) -> EvaluationError {
        EvaluationError::InvalidDefinition {
            reason: self.message(),
        }
    }
}

/// The canonicalized structural analysis of one `map` definition:
/// the shared key columns in first-item declaration order and each
/// item's key values aligned to that order.
pub(crate) struct MapLayout {
    /// The shared key columns — empty only for the constant
    /// assignment form.
    pub(crate) keys: Vec<String>,
    /// Per-item key values aligned with `keys`, parallel to the input
    /// items.
    pub(crate) values: Vec<Vec<String>>,
}

/// Validates the structural contract and canonicalizes the key order.
/// Key-column names are not inspected here; callers provide final
/// physical names and binding resolves them against the table schema.
pub(crate) fn analyze_map_entries(entries: &[MapEntry]) -> Result<MapLayout, MapStructureError> {
    if entries.is_empty() {
        return Err(MapStructureError::EmptyEntries);
    }
    let canonical: Vec<String> = entries[0]
        .keys
        .iter()
        .map(|(column, _)| column.clone())
        .collect();
    let canonical_set: std::collections::HashSet<&str> =
        canonical.iter().map(String::as_str).collect();
    let mut values = Vec::with_capacity(entries.len());
    let mut seen: HashMap<Vec<String>, usize> = HashMap::new();
    for (index, entry) in entries.iter().enumerate() {
        let mut item_columns = std::collections::HashSet::new();
        for (column, _) in &entry.keys {
            if !item_columns.insert(column.as_str()) {
                return Err(MapStructureError::RepeatedKeyColumn {
                    entry: index,
                    column: column.clone(),
                });
            }
        }
        if item_columns.len() != canonical_set.len()
            || !item_columns
                .iter()
                .all(|column| canonical_set.contains(column))
        {
            return Err(MapStructureError::InconsistentKeyColumns { entry: index });
        }
        let aligned: Vec<String> = canonical
            .iter()
            .map(|column| {
                entry
                    .keys
                    .iter()
                    .find(|(name, _)| name == column)
                    .map(|(_, value)| value.clone())
                    .expect("the key sets are verified equal")
            })
            .collect();
        if !canonical.is_empty() {
            if let Some(earlier) = seen.insert(aligned.clone(), index) {
                return Err(MapStructureError::DuplicateConditions {
                    entry: index,
                    earlier,
                });
            }
        } else if index > 0 {
            return Err(MapStructureError::InconsistentKeyColumns { entry: index });
        }
        values.push(aligned);
    }
    Ok(MapLayout {
        keys: canonical,
        values,
    })
}

/// The nested key-cell lookup: each level consumes one key column in
/// canonical order, so a row lookup hashes each cell once and never
/// materializes a tuple.
#[derive(Debug)]
enum MapLookup {
    /// The output a fully matched tuple receives.
    Output(String),
    /// The next key column's cell selects the continuation.
    Next(HashMap<String, MapLookup>),
}

/// A `map` definition bound against one table's schema: the physical
/// key column positions plus the compiled lookup. Building validates
/// the structural contract and binds every key column as
/// `Utf8`/`LargeUtf8` before any row is scanned, so a zero-row table
/// still reports missing or mistyped columns. The working reservation
/// covering the lookup copies lives inside the recipe and is released
/// when it drops.
#[derive(Debug)]
pub(crate) struct RowMap {
    /// The physical key column positions in canonical tuple order.
    keys: Vec<usize>,
    /// The compiled exact-match lookup.
    lookup: MapLookup,
    /// The constant output of the keyless single-item form.
    constant: Option<String>,
    /// The reservation covering the lookup and output copies.
    _permit: WorkingPermit,
}

/// The approximate reservation bytes of the compiled lookup: every
/// key value and output copy plus a per-node allowance. The estimate
/// is deliberately conservative — a single flat map of the same
/// entries would cost more than the nesting actually allocates.
fn lookup_reservation(layout: &MapLayout, entries: &[MapEntry]) -> Result<usize, EvaluationError> {
    let key_bytes = layout
        .values
        .iter()
        .flatten()
        .try_fold(0usize, |total, value| checked_add(total, value.len()))?;
    let output_bytes = entries.iter().try_fold(0usize, |total, entry| {
        checked_add(total, entry.output.len())
    })?;
    let nodes = checked_mul(entries.len(), layout.keys.len().max(1))?;
    checked_add(
        checked_add(key_bytes, output_bytes)?,
        checked_mul(
            nodes,
            size_of::<(String, MapLookup)>() + size_of::<MapLookup>() + 32,
        )?,
    )
}

/// Binds one `map` definition against validated table metadata.
/// `entries` carry final physical column names — the caller expands
/// any `--` prefix against the source domain first.
pub(crate) fn bind_row_map(
    metadata: &TableMetadata,
    entries: &[MapEntry],
    budget: &Budget,
) -> Result<RowMap, EvaluationError> {
    let layout = analyze_map_entries(entries).map_err(MapStructureError::into_error)?;
    let mut positions = Vec::with_capacity(layout.keys.len());
    for column in &layout.keys {
        positions.push(bind_string(metadata, column)?);
    }
    let constant = if layout.keys.is_empty() {
        debug_assert_eq!(entries.len(), 1, "the keyless form is a single item");
        Some(entries[0].output.clone())
    } else {
        None
    };
    let permit = budget.reserve_working(lookup_reservation(&layout, entries)?)?;
    let mut lookup = MapLookup::Next(HashMap::new());
    if constant.is_none() {
        for (aligned, entry) in layout.values.iter().zip(entries) {
            let mut node = &mut lookup;
            for value in aligned {
                let MapLookup::Next(level) = node else {
                    unreachable!("a duplicate condition cannot reach a finished leaf")
                };
                node = level
                    .entry(value.clone())
                    .or_insert_with(|| MapLookup::Next(HashMap::new()));
            }
            *node = MapLookup::Output(entry.output.clone());
        }
    }
    Ok(RowMap {
        keys: positions,
        lookup,
        constant,
        _permit: permit,
    })
}

impl RowMap {
    /// The mapped output of one row: the exact-matching item's output,
    /// or `None` when a key cell is null or no item matches.
    fn value<'a>(&self, columns: &[StringColumn<'a>], row: usize) -> Option<&str> {
        if let Some(constant) = &self.constant {
            return Some(constant);
        }
        let mut node = &self.lookup;
        for column in columns {
            let cell = column.get(row)?;
            let MapLookup::Next(level) = node else {
                unreachable!("key count and lookup depth agree by construction")
            };
            node = level.get(cell)?;
        }
        match node {
            MapLookup::Output(output) => Some(output),
            MapLookup::Next(_) => {
                unreachable!("key count and lookup depth agree by construction")
            }
        }
    }

    /// The exact output text bytes matched by rows of one batch.
    pub(crate) fn matched_output_bytes(
        &self,
        batch: &RecordBatch,
    ) -> Result<usize, EvaluationError> {
        let mut columns = Vec::with_capacity(self.keys.len());
        for index in &self.keys {
            columns.push(string_column(batch.column(*index).as_ref())?);
        }
        let mut bytes = 0usize;
        for row in 0..batch.num_rows() {
            if let Some(output) = self.value(&columns, row) {
                bytes = checked_add(bytes, output.len())?;
            }
        }
        Ok(bytes)
    }

    /// Visits the mapped outputs of one original batch in row order,
    /// borrowing the recipe's output texts.
    fn scan<'a>(
        &'a self,
        batch: &RecordBatch,
        mut consume: impl FnMut(Option<&'a str>),
    ) -> Result<(), EvaluationError> {
        let mut columns = Vec::with_capacity(self.keys.len());
        for index in &self.keys {
            columns.push(string_column(batch.column(*index).as_ref())?);
        }
        for row in 0..batch.num_rows() {
            consume(self.value(&columns, row));
        }
        Ok(())
    }

    /// Materializes the mapped outputs of one original batch as a
    /// nullable `LargeUtf8` column preserving the batch's row count
    /// and order exactly. The builder allocates the text bytes rows
    /// actually match — the caller reserves that measured payload
    /// before calling, exactly like the other row projections.
    pub(crate) fn project(&self, batch: &RecordBatch) -> Result<ArrayRef, EvaluationError> {
        let rows = batch.num_rows();
        let output_bytes = self.matched_output_bytes(batch)?;
        let mut builder = LargeStringBuilder::with_capacity(rows, output_bytes);
        self.scan(batch, |value| match value {
            Some(output) => builder.append_value(output),
            None => builder.append_null(),
        })?;
        Ok(std::sync::Arc::new(builder.finish()) as ArrayRef)
    }
}

/// The per-original-row mapped outputs of one table, concatenated in
/// batch order.
///
/// Obtained from [`map`].
pub struct MappedColumn {
    values: Vec<Option<String>>,
    _permit: WorkingPermit,
}

impl MappedColumn {
    /// The mapped outputs in original row order — a typed null for
    /// unmatched tuples and null key cells.
    pub fn values(&self) -> &[Option<String>] {
        &self.values
    }
}

/// Evaluates `map` standalone: every row of the caller's batches in
/// order receives the exact-matching item's output, or a typed null
/// when a key cell is null or no item matches. A single keyless item
/// is a constant assignment. `entries` must form a non-empty array
/// sharing one nonempty key column set outside the constant form,
/// with no repeated or duplicated conditions; key columns must
/// resolve to `Utf8`/`LargeUtf8`.
///
/// # Errors
///
/// Returns [`EvaluationError`] when the table shape is invalid, the
/// definition violates the structural contract, a key column is
/// missing or not a string column, or the reservation exceeds
/// `budget`'s limits.
pub fn map(
    batches: &[RecordBatch],
    entries: &[MapEntry],
    budget: &Budget,
) -> Result<MappedColumn, EvaluationError> {
    let metadata = validate_table(batches)?;
    let recipe = bind_row_map(&metadata, entries, budget)?;
    let rows: usize = batches.iter().map(RecordBatch::num_rows).sum();
    let mut output_bytes = 0usize;
    for batch in batches {
        output_bytes = checked_add(output_bytes, recipe.matched_output_bytes(batch)?)?;
    }
    let payload = checked_add(
        checked_mul(rows, size_of::<Option<String>>())?,
        output_bytes,
    )?;
    let permit = budget.reserve_working(payload)?;
    let mut values = Vec::with_capacity(rows);
    for batch in batches {
        recipe.scan(batch, |value| values.push(value.map(str::to_string)))?;
    }
    Ok(MappedColumn {
        values,
        _permit: permit,
    })
}
