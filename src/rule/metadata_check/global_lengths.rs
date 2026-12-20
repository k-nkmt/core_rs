//! `Global Value Check with Variable Metadata` — one cross-submission
//! variable-length evaluation over the shared `project_variable_lengths`
//! summaries of every scope-eligible table.
//!
//! Aggregates are trustworthy only when every eligible source projects:
//! any failure poisons the global input, so the implicated source reports
//! its own diagnostic and every other target reports `Incomplete` rather
//! than publishing statistics computed from partial input.

use std::mem::size_of;
use std::sync::Arc;

use arrow_array::{ArrayRef, Int64Array, RecordBatch, StringArray};
use arrow_schema::{DataType, Field, Schema};

use crate::check::table_checks::{checked_add, checked_mul};
use crate::core::budget::{Budget, WorkingPermit};
use crate::core::error::EvaluationError;
use crate::rule::{ExecutionStatus, RuleDiagnostic};

/// A `Utf8` column's buffers for a repeated text constant: offsets
/// plus the per-row payload.
fn utf8_cells(rows: usize, payload: usize) -> Result<usize, EvaluationError> {
    checked_add(
        checked_mul(rows, size_of::<i32>())?,
        size_of::<i32>() + payload,
    )
}

/// The zero-row `project_variable_lengths` output — the fixed
/// summary schema with empty columns, shared by sources whose table
/// carried no rows or fields so the aggregation scan still sees a
/// well-typed input.
pub(crate) fn empty_summary() -> RecordBatch {
    let schema = Schema::new(vec![
        Field::new("variable_name", DataType::Utf8, false),
        Field::new("variable_data_type", DataType::Utf8, true),
        Field::new("variable_length", DataType::Int64, true),
        Field::new("variable_max_value_length", DataType::Int64, true),
    ]);
    RecordBatch::try_new(
        Arc::new(schema),
        vec![
            Arc::new(StringArray::from(Vec::<&str>::new())),
            Arc::new(StringArray::from(Vec::<Option<&str>>::new())),
            Arc::new(Int64Array::from(Vec::<Option<i64>>::new())),
            Arc::new(Int64Array::from(Vec::<Option<i64>>::new())),
        ],
    )
    .expect("a fixed empty summary schema always builds")
}

/// Appends the per-source attribution columns to the projected
/// summary: the `dataset_name`/`filter_by_dataset` text constants.
/// Operation `$id` values are intentionally absent here; keyed
/// operation results are appended by the typed binder after this base
/// batch is built. The four summary columns Arc-share the projection's
/// buffers.
pub(crate) fn attributed_batch(
    summary: &RecordBatch,
    dataset_name: &str,
    dataset_id: &str,
    budget: &Budget,
) -> Result<(RecordBatch, WorkingPermit), EvaluationError> {
    let rows = summary.num_rows();

    let fields = vec![
        Field::new("variable_name", DataType::Utf8, false),
        Field::new("variable_data_type", DataType::Utf8, true),
        Field::new("variable_length", DataType::Int64, true),
        Field::new("variable_max_value_length", DataType::Int64, true),
        Field::new("dataset_name", DataType::Utf8, false),
        Field::new("filter_by_dataset", DataType::Utf8, false),
    ];
    let column_count = fields.len();
    let schema_names: usize = fields.iter().map(|field| field.name().len()).sum();

    let mut bytes = checked_add(
        size_of::<RecordBatch>()
            + size_of::<Schema>()
            + checked_mul(column_count, size_of::<Field>() + size_of::<Arc<Field>>())?
            + schema_names
            + checked_mul(column_count, size_of::<ArrayRef>())?,
        utf8_cells(rows, checked_mul(rows, dataset_name.len())?)?,
    )?;
    bytes = checked_add(
        bytes,
        utf8_cells(rows, checked_mul(rows, dataset_id.len())?)?,
    )?;
    let permit = budget.reserve_working(bytes)?;

    let mut columns: Vec<ArrayRef> = (0..4).map(|index| summary.column(index).clone()).collect();
    columns.push(Arc::new(StringArray::from(vec![dataset_name; rows])));
    columns.push(Arc::new(StringArray::from(vec![dataset_id; rows])));
    let batch = RecordBatch::try_new(Arc::new(Schema::new(fields)), columns).map_err(|error| {
        EvaluationError::Backend {
            reason: format!("global length summary failed to build: {error}"),
        }
    })?;
    Ok((batch, permit))
}

/// `RuleDiagnostic` carries no `Clone` — rebuild one field-wise
/// where a diagnostic replicates across report slots.
pub(crate) fn clone_diagnostic(diagnostic: &RuleDiagnostic) -> RuleDiagnostic {
    RuleDiagnostic {
        code: diagnostic.code,
        message: diagnostic.message.clone(),
        path: diagnostic.path.clone(),
        line: diagnostic.line,
        column: diagnostic.column,
    }
}

/// The pair of reports a poisoned global input produces: the
/// implicated source's own `(status, diagnostic)` and the
/// `Incomplete` diagnostic every other eligible target receives
/// because the global aggregates could not be computed.
pub(crate) fn poisoned(
    source: &str,
    status: ExecutionStatus,
    diagnostic: RuleDiagnostic,
) -> (ExecutionStatus, RuleDiagnostic, RuleDiagnostic) {
    let shared = RuleDiagnostic {
        code: diagnostic.code,
        message: format!(
            "the global variable-length aggregates require every eligible input: \
             dataset {source:?} — {}",
            diagnostic.message
        ),
        path: None,
        line: None,
        column: None,
    };
    (status, diagnostic, shared)
}
