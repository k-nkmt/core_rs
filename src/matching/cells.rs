//! Shared cell readers and dynamic-column resolution for derived matches.

use std::borrow::Cow;

use arrow_array::Array;
use arrow_schema::DataType;

use crate::check::engine::TableMetadata;
use crate::check::table_checks::{Cell, cell_at, cell_text as render_cell};
use crate::core::error::EvaluationError;

/// A text-cell read on a column verified `Utf8`/`LargeUtf8` at bind.
pub(super) fn text_cell<'a>(
    array: &'a dyn Array,
    row: usize,
) -> Result<Option<&'a str>, EvaluationError> {
    match cell_at(array, row, true)? {
        Cell::Missing => Ok(None),
        Cell::Text(value) => Ok(Some(value)),
        _ => unreachable!("a text-verified column reads only text or missing cells"),
    }
}

/// A left cell as comparable text: text borrows, numbers render in
/// shortest form for linking-text comparison.
pub(super) fn cell_text<'a>(
    array: &'a dyn Array,
    row: usize,
) -> Result<Option<Cow<'a, str>>, EvaluationError> {
    match cell_at(array, row, true)? {
        Cell::Missing => Ok(None),
        Cell::Text(value) => Ok(Some(Cow::Borrowed(value))),
        cell => Ok(Some(match cell {
            Cell::Text(value) => Cow::Borrowed(value),
            other => Cow::Owned(render_cell(other).into_owned()),
        })),
    }
}

/// Whether the left dynamic field type feeds [`cell_at`].
pub(super) fn readable(data_type: &DataType) -> bool {
    matches!(
        data_type,
        DataType::Utf8
            | DataType::LargeUtf8
            | DataType::Int64
            | DataType::Float32
            | DataType::Float64
    ) || matches!(data_type, DataType::Decimal128(_, _) if crate::core::decimal::supported_decimal128(data_type))
}

/// An `IDVAR` name resolves to one parent column — exact match
/// preferred, then a unique case-insensitive match; two differing-
/// case fields error as ambiguous, no match as unknown.
pub(super) fn resolve_dynamic(meta: &TableMetadata, name: &str) -> Result<usize, EvaluationError> {
    if let Some(&index) = meta.name_to_index.get(name) {
        return Ok(index);
    }
    let mut found = None;
    for (field, &index) in &meta.name_to_index {
        if field.eq_ignore_ascii_case(name) && found.replace(index).is_some() {
            return Err(EvaluationError::AmbiguousColumn {
                name: name.to_string(),
            });
        }
    }
    found.ok_or_else(|| EvaluationError::UnknownColumn {
        name: name.to_string(),
    })
}
