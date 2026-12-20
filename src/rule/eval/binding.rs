//! Typed check-tree binding into executable plans.

use crate::Plan;
use crate::check::membership::{CaseFold, MembershipList, MembershipMode, SortedList};
use crate::check::plan::{Column, Operand};
use crate::check::table_checks::cell_at;
use crate::core::budget::{Budget, WorkingPermit};
use crate::core::decimal::parse_yaml_decimal128_literal;
use crate::core::decimal::supported_decimal128;
use crate::core::error::EvaluationError;
use crate::core::outcome::RowOutcome;
use crate::matching::MatchedRow;
use crate::operations::{
    CompositeGroupedSet, GroupColumns, GroupKeyPart, NumericDistinctValues, NumericKey,
    TypedDistinctValues, VariableLengthValues,
};
use crate::rule::eval::operations::{
    EvaluatedOperation, GroupedExtremaResult, GroupedOperationResult, OperationResults,
};
use crate::rule::ir::{ComparisonLeaf, ComparisonOperand, MembershipValues, NameRef, TypedCheck};
use arrow_array::builder::{
    Float32Builder, Float64Builder, Int64Builder, LargeStringBuilder, UInt64Builder,
};
use arrow_array::{
    ArrayRef, BooleanArray, Decimal128Array, Float32Array, Float64Array, Int64Array,
    LargeStringArray, RecordBatch, Scalar, StringArray, UInt64Array,
};
use arrow_buffer::Buffer;
use arrow_schema::{DataType, Field, Schema};
use std::collections::{HashMap, HashSet};
use std::mem::size_of;
use std::sync::Arc;

#[derive(Debug)]
pub(crate) enum CheckBindError {
    Evaluation(EvaluationError),
    InvalidVersion(String),
}

impl From<EvaluationError> for CheckBindError {
    fn from(error: EvaluationError) -> Self {
        Self::Evaluation(error)
    }
}

/// Replacement columns for whole-table leaves whose row outcomes an
/// evaluation pipeline computes outside the scan input. Keys are the
/// stable addresses of the `WholeTableCheck` values inside the typed
/// check tree being bound; the map is valid only for that exact tree,
/// not for a clone.
pub(crate) type TableOutcomeColumns = HashMap<usize, String>;

/// Where a grouped membership projection reads its needle cells.
enum GroupedNeedle {
    /// A physical input-batch column position.
    Column(usize),
    /// A preceding operation projection's `$id` column.
    Projection(String),
}

/// One operation result materialized as a row-aligned `$id` column.
enum OperationProjection<'a> {
    /// A whole-evaluation scalar broadcast beside every row.
    Scalar {
        /// The operation id, `$` included — also the projected column name.
        id: String,
        /// The evaluated scalar.
        value: &'a crate::operations::AggregateValue,
    },
    /// A grouped count joined through each row's key tuple.
    GroupedCount {
        /// The operation id, `$` included — also the projected column name.
        id: String,
        /// The evaluated grouped counts and their source key layout.
        result: &'a GroupedOperationResult<'a, i64>,
        /// The target-side key columns, bound and compatibility-checked
        /// against the source keys when the tree was bound.
        target_keys: GroupColumns,
    },
    /// A grouped numeric membership outcome joined through each row's
    /// key tuple and materialized as typed `RowOutcome` codes.
    GroupedNumericMembership {
        /// The internal outcome column name.
        id: String,
        /// The tested numeric value column.
        needle: GroupedNeedle,
        /// The target-side key columns, bound and compatibility-checked
        /// against the source keys when the tree was bound.
        target_keys: GroupColumns,
        /// The evaluated grouped numeric members and their source key layout.
        result: &'a GroupedOperationResult<'a, HashMap<NumericKey, usize>>,
        /// `is_not_contained_by`'s complement polarity.
        negated: bool,
    },
    /// A grouped text membership outcome joined through each row's key
    /// tuple and materialized as typed `RowOutcome` codes.
    GroupedTextMembership {
        /// The internal outcome column name.
        id: String,
        /// The tested text value column.
        needle: GroupedNeedle,
        /// The target-side key columns, bound and compatibility-checked
        /// against the source keys when the tree was bound.
        target_keys: GroupColumns,
        /// The evaluated grouped text members and their source key layout.
        result: &'a GroupedOperationResult<'a, Vec<&'a str>>,
        /// `is_not_contained_by`'s complement polarity.
        negated: bool,
        /// Whether membership folds ASCII case.
        case_insensitive: bool,
    },
    /// A joined `dy` value computed from two columns of the row
    /// itself. The positions refer to the input batch before any
    /// operation projections are appended.
    Dy {
        /// The operation id, `$` included — also the projected column name.
        id: String,
        /// The target date column position, if the target declared it.
        target: Option<usize>,
        /// The matched reference date column position.
        reference: usize,
    },
    /// A grouped extrema value joined through each row's key tuple.
    GroupedExtrema {
        /// The operation id, `$` included — also the projected column name.
        id: String,
        /// The evaluated grouped extrema and their source key layout.
        result: &'a GroupedExtremaResult<'a>,
        /// The target-side key columns, bound and compatibility-checked
        /// against the source keys when the tree was bound.
        target_keys: GroupColumns,
        /// The longest text payload one projected cell can carry.
        text_capacity: usize,
    },
    /// A keyed nullable integer value resolved through the row's exact
    /// `variable_name` cell. The key position is bound before scanning;
    /// a missing/null row key or a key absent from the result map
    /// projects a typed null.
    KeyedInt64 {
        /// The operation id, `$` included — also the projected column name.
        id: String,
        /// The owned keyed integer values.
        result: &'a VariableLengthValues,
        /// The consuming rowspace's `variable_name` column position.
        key_index: usize,
    },
    /// A `map` output materialized from the original row's own key
    /// cells — positional within the batch, never reordered or joined.
    RowMapped {
        /// The operation id, `$` included — also the projected column name.
        id: String,
        /// The bound lookup recipe.
        result: &'a crate::operations::RowMap,
    },
    /// A `split_by` list materialized from the original row's own
    /// input cell — positional within the batch, never reordered or
    /// joined.
    RowSplit {
        /// The operation id, `$` included — also the projected column name.
        id: String,
        /// The bound split recipe.
        result: &'a crate::operations::RowSplit,
    },
    /// An external dictionary match flag materialized from the
    /// original row's own input cell — positional within the batch,
    /// never reordered or joined.
    RowDictionary {
        /// The operation id, `$` included — also the projected column name.
        id: String,
        /// The bound lookup recipe.
        result: &'a crate::operations::RowDictionaryLookup,
        /// The dictionary the lookup scans.
        dictionary: &'a crate::reference::external_dictionary::ExternalDictionary,
    },
}

impl OperationProjection<'_> {
    fn id(&self) -> &str {
        match self {
            Self::Scalar { id, .. }
            | Self::GroupedCount { id, .. }
            | Self::GroupedNumericMembership { id, .. }
            | Self::GroupedTextMembership { id, .. }
            | Self::Dy { id, .. }
            | Self::GroupedExtrema { id, .. }
            | Self::KeyedInt64 { id, .. }
            | Self::RowMapped { id, .. }
            | Self::RowSplit { id, .. }
            | Self::RowDictionary { id, .. } => id,
        }
    }

    fn data_type(&self) -> DataType {
        match self {
            Self::Scalar { value, .. } => value.data_type().clone(),
            Self::GroupedCount { .. }
            | Self::GroupedNumericMembership { .. }
            | Self::GroupedTextMembership { .. }
            | Self::Dy { .. }
            | Self::KeyedInt64 { .. } => DataType::Int64,
            Self::GroupedExtrema { result, .. } => result.data_type().clone(),
            Self::RowMapped { .. } => DataType::LargeUtf8,
            Self::RowSplit { .. } => crate::operations::split_list_data_type(),
            Self::RowDictionary { .. } => DataType::Boolean,
        }
    }
}

/// The executable form of one typed check tree: the plan plus the
/// operation projections the evaluation table must carry for that plan.
pub(crate) struct BoundCheck<'a> {
    plan: Plan,
    projections: Vec<OperationProjection<'a>>,
    guarded_absent_columns: HashSet<String>,
}

/// One input batch with its operation projections appended. The working
/// permit stays attached until the batch drops because the projected
/// arrays do not themselves know the reservation that covered them.
pub(crate) struct ProjectedBatch {
    batch: RecordBatch,
    _permit: WorkingPermit,
}

impl ProjectedBatch {
    /// The projected batch the plan evaluates.
    pub(crate) fn batch(&self) -> &RecordBatch {
        &self.batch
    }

    /// Splits the projection into its batch and the reservation that
    /// must remain owned for exactly the batch's useful lifetime.
    /// Callers that compose this projection inside a larger scan-unit
    /// projection transfer — rather than duplicate or drop early — the
    /// reservation into that unit's permit.
    pub(crate) fn into_parts(self) -> (RecordBatch, WorkingPermit) {
        (self.batch, self._permit)
    }
}

impl<'a> BoundCheck<'a> {
    /// The bound executable plan.
    pub(crate) fn plan(&self) -> &Plan {
        &self.plan
    }

    /// The expanded column names whose absence the check tree's own
    /// presence guards prove. Output projection reports these as the
    /// shared `Not in dataset` sentinel rather than a missing-column
    /// output error.
    pub(crate) fn guarded_absent_columns(&self) -> &HashSet<String> {
        &self.guarded_absent_columns
    }

    /// The position of `id` in the projection sequence — a projected
    /// batch carries the column at `input column count + position`.
    pub(crate) fn projection_position(&self, id: &str) -> Option<usize> {
        self.projections
            .iter()
            .position(|projection| projection.id() == id)
    }

    /// Whether the scan needs columns beyond the original input.
    pub(crate) fn has_projections(&self) -> bool {
        !self.projections.is_empty()
    }

    /// Registers a row projection for one output-variable `$id`,
    /// deduplicated against the projections the check itself already
    /// reads. Returns `Ok(false)` when the result has no row
    /// projection — whole-table collections project as shared list
    /// outputs instead of columns.
    pub(crate) fn project_output(
        &mut self,
        id: &str,
        results: &'a OperationResults<'a>,
        domain: Option<&str>,
        metadata: &crate::check::engine::TableMetadata,
        budget: &Budget,
    ) -> Result<bool, EvaluationError> {
        let result = results
            .get(id)
            .ok_or_else(|| invalid(format!("operation id {id:?} is not defined before use")))?;
        bind_operation_projection(id, result, domain, metadata, budget, &mut self.projections)
    }

    /// Applies the missing-`dy`-target guard rewrite to the
    /// bound plan. Returns `false` when the root shape is not the
    /// exact guarded form; the driver then keeps the missing target an
    /// incomplete input rather than approximating it.
    pub(crate) fn rebind_absent_dy_target(
        &mut self,
        target: &str,
        is_result: impl Fn(&str) -> bool,
        has_column: impl Fn(&str) -> bool,
    ) -> bool {
        let Some((plan, guarded)) = self
            .plan
            .bind_absent_dy_target(target, is_result, has_column)
        else {
            return false;
        };
        self.plan = plan;
        self.guarded_absent_columns.extend(guarded);
        true
    }

    /// Appends every row-projected operation result to `batch`. Scalar
    /// results broadcast their one typed value to every row; no synthetic
    /// rows are added and the input row count never changes.
    pub(crate) fn project_batch(
        &self,
        batch: &RecordBatch,
        budget: &Budget,
    ) -> Result<ProjectedBatch, EvaluationError> {
        self.project_batch_inner(batch, budget, None, None)
    }

    /// Appends only the named projections. Dataset output projection uses
    /// this to avoid copying scalar broadcasts that only the check needed.
    pub(crate) fn project_selected_batch(
        &self,
        batch: &RecordBatch,
        budget: &Budget,
        ids: &HashSet<String>,
    ) -> Result<ProjectedBatch, EvaluationError> {
        self.project_batch_inner(batch, budget, None, Some(ids))
    }

    /// Appends row projections for a matched span. `matches[i]` describes
    /// joined row `i`, letting pair-aware projections distinguish an
    /// unmatched left row from a matched key tuple.
    pub(crate) fn project_matched_batch(
        &self,
        batch: &RecordBatch,
        budget: &Budget,
        matches: &[MatchedRow],
    ) -> Result<ProjectedBatch, EvaluationError> {
        self.project_batch_inner(batch, budget, Some(matches), None)
    }

    fn project_batch_inner(
        &self,
        batch: &RecordBatch,
        budget: &Budget,
        matches: Option<&[MatchedRow]>,
        selected: Option<&HashSet<String>>,
    ) -> Result<ProjectedBatch, EvaluationError> {
        let projections = self
            .projections
            .iter()
            .filter(|projection| selected.is_none_or(|ids| ids.contains(projection.id())))
            .collect::<Vec<_>>();
        let rows = batch.num_rows();
        let capacity = || EvaluationError::CapacityExceeded {
            resource: crate::core::error::CapacityResource::WorkingSet,
            needed: usize::MAX,
            limit: usize::MAX,
        };
        let projected = projections.len();
        let mut bytes = batch
            .num_columns()
            .checked_add(projected)
            .and_then(|columns| columns.checked_mul(size_of::<ArrayRef>()))
            .and_then(|arrays| arrays.checked_add(size_of::<RecordBatch>() + size_of::<Schema>()))
            .and_then(|base| {
                base.checked_add(
                    (batch.num_columns() + projected) * size_of::<arrow_schema::FieldRef>(),
                )
            })
            .ok_or_else(capacity)?;
        for projection in &projections {
            let payload_bytes = projection_bytes(rows, projection, batch)?;
            bytes = bytes
                .checked_add(payload_bytes)
                .and_then(|bytes| {
                    bytes.checked_add(
                        size_of::<Field>()
                            + projection.id().len()
                            + size_of::<String>()
                            + 3 * size_of::<Buffer>(),
                    )
                })
                .ok_or_else(capacity)?;
        }
        let schema = batch.schema_ref();
        let mut renamed = Vec::new();
        for (index, field) in schema.fields().iter().enumerate() {
            if !projections
                .iter()
                .any(|projection| projection.id() == field.name())
            {
                continue;
            }
            // `$id` in the rule denotes the operation, not the physical field.
            let mut name = format!("$core_rs:shadowed:{index}:");
            while schema.column_with_name(&name).is_some()
                || projections.iter().any(|projection| projection.id() == name)
            {
                name.push('_');
            }
            bytes = bytes
                .checked_add(size_of::<Field>() + name.len())
                .ok_or_else(capacity)?;
            renamed.push((index, name));
        }
        let permit = budget.reserve_working(bytes)?;
        let mut fields: Vec<arrow_schema::FieldRef> =
            Vec::with_capacity(batch.num_columns() + projected);
        fields.extend(schema.fields().iter().cloned());
        for (index, name) in renamed {
            fields[index] = Arc::new(fields[index].as_ref().clone().with_name(name));
        }
        let mut columns: Vec<ArrayRef> = Vec::with_capacity(batch.num_columns() + projected);
        columns.extend(batch.columns().iter().cloned());
        let mut projected_ids = Vec::with_capacity(projected);
        for projection in projections {
            fields.push(Arc::new(Field::new(
                projection.id(),
                projection.data_type(),
                true,
            )));
            let array =
                projection_array(projection, batch, budget, matches, &columns, &projected_ids)?;
            columns.push(array);
            projected_ids.push(projection.id());
        }
        // `try_new` infers the row count from the columns, so a
        // zero-column input — the table-scalar grain's internal
        // one-row batch — would collapse to zero rows; the explicit
        // option preserves it.
        let batch = RecordBatch::try_new_with_options(
            Arc::new(Schema::new(fields)),
            columns,
            &arrow_array::RecordBatchOptions::new().with_row_count(Some(rows)),
        )
        .map_err(|error| EvaluationError::Backend {
            reason: error.to_string(),
        })?;
        Ok(ProjectedBatch {
            batch,
            _permit: permit,
        })
    }
}

fn invalid(reason: impl Into<String>) -> EvaluationError {
    EvaluationError::InvalidDefinition {
        reason: reason.into(),
    }
}

/// One scalar operation value resolved against its scan-established
/// projection type. `None` preserves an Arrow null rather than folding
/// it into an empty or zero value.
enum ScalarCell<'a> {
    Text(Option<&'a str>),
    Int64(Option<i64>),
    UInt64(Option<u64>),
    Float32(Option<f32>),
    Float64(Option<f64>),
    Decimal128(Option<i128>, i8),
    Boolean(Option<bool>),
}

fn scalar_cell<'v>(
    value: &'v crate::OutputValue,
    data_type: &DataType,
) -> Result<ScalarCell<'v>, EvaluationError> {
    let mismatch = || {
        invalid(format!(
            "scalar value {value:?} does not match projected type {data_type}"
        ))
    };
    Ok(match data_type {
        DataType::Utf8 | DataType::LargeUtf8 => ScalarCell::Text(match value {
            crate::OutputValue::Text(text) => Some(text.as_str()),
            crate::OutputValue::Null => None,
            _ => return Err(mismatch()),
        }),
        DataType::Int64 => ScalarCell::Int64(match value {
            crate::OutputValue::Int64(value) => Some(*value),
            crate::OutputValue::Null => None,
            _ => return Err(mismatch()),
        }),
        DataType::UInt64 => ScalarCell::UInt64(match value {
            crate::OutputValue::UInt64(value) => Some(*value),
            crate::OutputValue::Null => None,
            _ => return Err(mismatch()),
        }),
        DataType::Float32 => ScalarCell::Float32(match value {
            crate::OutputValue::Float64(value) => Some(*value as f32),
            crate::OutputValue::Null => None,
            _ => return Err(mismatch()),
        }),
        DataType::Float64 => ScalarCell::Float64(match value {
            crate::OutputValue::Float64(value) => Some(*value),
            crate::OutputValue::Null => None,
            _ => return Err(mismatch()),
        }),
        DataType::Decimal128(_, scale) if supported_decimal128(data_type) => {
            ScalarCell::Decimal128(
                match value {
                    crate::OutputValue::Decimal128(coefficient, value_scale)
                        if value_scale == scale =>
                    {
                        Some(*coefficient)
                    }
                    crate::OutputValue::Null => None,
                    _ => return Err(mismatch()),
                },
                *scale,
            )
        }
        DataType::Boolean => ScalarCell::Boolean(match value {
            crate::OutputValue::Boolean(value) => Some(*value),
            crate::OutputValue::Null => None,
            _ => return Err(mismatch()),
        }),
        other => {
            return Err(invalid(format!(
                "scalar operation results cannot project as Arrow type {other}"
            )));
        }
    })
}

/// Converts one typed scalar operation result into the one-cell Arrow
/// array a comparison scalar uses. The projected type comes from the
/// operation scan, so a null maximum keeps the result type its source
/// column established.
fn scalar_array(
    value: &crate::OutputValue,
    data_type: &DataType,
) -> Result<ArrayRef, EvaluationError> {
    Ok(match scalar_cell(value, data_type)? {
        ScalarCell::Text(cell) if data_type == &DataType::Utf8 => {
            Arc::new(StringArray::from(vec![cell])) as ArrayRef
        }
        ScalarCell::Text(cell) => Arc::new(LargeStringArray::from(vec![cell])) as ArrayRef,
        ScalarCell::Int64(cell) => Arc::new(Int64Array::from(vec![cell])) as ArrayRef,
        ScalarCell::UInt64(cell) => Arc::new(UInt64Array::from(vec![cell])) as ArrayRef,
        ScalarCell::Float32(cell) => Arc::new(Float32Array::from(vec![cell])) as ArrayRef,
        ScalarCell::Float64(cell) => Arc::new(Float64Array::from(vec![cell])) as ArrayRef,
        ScalarCell::Decimal128(cell, scale) => {
            let DataType::Decimal128(precision, _) = data_type else {
                unreachable!("scalar_cell validated the decimal projected type")
            };
            Arc::new(
                Decimal128Array::from(vec![cell])
                    .with_precision_and_scale(*precision, scale)
                    .map_err(|error| EvaluationError::Backend {
                        reason: error.to_string(),
                    })?,
            ) as ArrayRef
        }
        ScalarCell::Boolean(cell) => Arc::new(BooleanArray::from(vec![cell])) as ArrayRef,
    })
}

/// The projected payload and container bytes of one scalar broadcast
/// column. The estimate is deliberately conservative for nullable cells:
/// a missing bitmap byte range is reserved even when the concrete builder
/// omits it for an all-non-null column.
fn scalar_projection_bytes(
    rows: usize,
    value: &crate::OutputValue,
    data_type: &DataType,
) -> Result<usize, EvaluationError> {
    let capacity = || EvaluationError::CapacityExceeded {
        resource: crate::core::error::CapacityResource::WorkingSet,
        needed: usize::MAX,
        limit: usize::MAX,
    };
    let cell = scalar_cell(value, data_type)?;
    let payload = match (data_type, cell) {
        (DataType::Utf8, ScalarCell::Text(text)) => {
            let text_len = text.map_or(0, str::len);
            rows.checked_mul(text_len)
                .and_then(|text| {
                    rows.checked_add(1)
                        .and_then(|offsets| offsets.checked_mul(size_of::<i32>()))
                        .and_then(|offsets| text.checked_add(offsets))
                })
                .and_then(|bytes| {
                    bytes.checked_add(size_of::<StringArray>() + 2 * size_of::<Buffer>())
                })
        }
        (DataType::LargeUtf8, ScalarCell::Text(text)) => {
            let text_len = text.map_or(0, str::len);
            rows.checked_mul(text_len)
                .and_then(|text| {
                    rows.checked_add(1)
                        .and_then(|offsets| offsets.checked_mul(size_of::<i64>()))
                        .and_then(|offsets| text.checked_add(offsets))
                })
                .and_then(|bytes| {
                    bytes.checked_add(size_of::<LargeStringArray>() + 2 * size_of::<Buffer>())
                })
        }
        (DataType::Int64, ScalarCell::Int64(_)) => rows
            .checked_mul(size_of::<i64>())
            .and_then(|bytes| bytes.checked_add(size_of::<Int64Array>() + 2 * size_of::<Buffer>())),
        (DataType::UInt64, ScalarCell::UInt64(_)) => {
            rows.checked_mul(size_of::<u64>()).and_then(|bytes| {
                bytes.checked_add(size_of::<UInt64Array>() + 2 * size_of::<Buffer>())
            })
        }
        (DataType::Float32, ScalarCell::Float32(_)) => {
            rows.checked_mul(size_of::<f32>()).and_then(|bytes| {
                bytes.checked_add(size_of::<Float32Array>() + 2 * size_of::<Buffer>())
            })
        }
        (DataType::Float64, ScalarCell::Float64(_)) => {
            rows.checked_mul(size_of::<f64>()).and_then(|bytes| {
                bytes.checked_add(size_of::<Float64Array>() + 2 * size_of::<Buffer>())
            })
        }
        (DataType::Decimal128(_, _), ScalarCell::Decimal128(_, _)) => {
            rows.checked_mul(size_of::<i128>()).and_then(|bytes| {
                bytes.checked_add(size_of::<Decimal128Array>() + 2 * size_of::<Buffer>())
            })
        }
        (DataType::Boolean, ScalarCell::Boolean(_)) => rows
            .div_ceil(8)
            .checked_add(size_of::<BooleanArray>() + 2 * size_of::<Buffer>()),
        _ => unreachable!("scalar_cell validates the projected type"),
    }
    .ok_or_else(capacity)?;
    payload.checked_add(rows.div_ceil(8)).ok_or_else(capacity)
}

/// Builds the row broadcast of one typed scalar, preserving nullness and
/// the scan-established Arrow type.
fn repeated_scalar_array(
    rows: usize,
    value: &crate::OutputValue,
    data_type: &DataType,
) -> Result<ArrayRef, EvaluationError> {
    Ok(match scalar_cell(value, data_type)? {
        ScalarCell::Text(cell) if data_type == &DataType::Utf8 => {
            Arc::new(StringArray::from(vec![cell; rows])) as ArrayRef
        }
        ScalarCell::Text(cell) => Arc::new(LargeStringArray::from(vec![cell; rows])) as ArrayRef,
        ScalarCell::Int64(cell) => Arc::new(Int64Array::from(vec![cell; rows])) as ArrayRef,
        ScalarCell::UInt64(cell) => Arc::new(UInt64Array::from(vec![cell; rows])) as ArrayRef,
        ScalarCell::Float32(cell) => Arc::new(Float32Array::from(vec![cell; rows])) as ArrayRef,
        ScalarCell::Float64(cell) => Arc::new(Float64Array::from(vec![cell; rows])) as ArrayRef,
        ScalarCell::Decimal128(cell, scale) => {
            let DataType::Decimal128(precision, _) = data_type else {
                unreachable!("scalar_cell validated the decimal projected type")
            };
            Arc::new(
                Decimal128Array::from(vec![cell; rows])
                    .with_precision_and_scale(*precision, scale)
                    .map_err(|error| EvaluationError::Backend {
                        reason: error.to_string(),
                    })?,
            ) as ArrayRef
        }
        ScalarCell::Boolean(cell) => Arc::new(BooleanArray::from(vec![cell; rows])) as ArrayRef,
    })
}

fn capacity_error() -> EvaluationError {
    EvaluationError::CapacityExceeded {
        resource: crate::core::error::CapacityResource::WorkingSet,
        needed: usize::MAX,
        limit: usize::MAX,
    }
}

/// The projected payload bytes of one operation column. Key lookup
/// transient buffers reserve separately inside `GroupColumns::visit`.
fn projection_bytes(
    rows: usize,
    projection: &OperationProjection<'_>,
    batch: &RecordBatch,
) -> Result<usize, EvaluationError> {
    match projection {
        OperationProjection::Scalar { value, .. } => {
            scalar_projection_bytes(rows, value.value(), value.data_type())
        }
        OperationProjection::Dy { .. } => rows
            .checked_mul(size_of::<i64>())
            .and_then(|payload| payload.checked_add(rows.div_ceil(8)))
            .and_then(|payload| {
                payload.checked_add(size_of::<Int64Array>() + 3 * size_of::<Buffer>())
            })
            .ok_or_else(capacity_error),
        // Keyed integers are nullable even when a batch happens to
        // resolve every key: reserve the validity bitmap allowance and
        // the final array/container buffers before the builder allocates.
        OperationProjection::KeyedInt64 { .. } => rows
            .checked_mul(size_of::<i64>())
            .and_then(|payload| payload.checked_add(rows.div_ceil(8)))
            .and_then(|payload| {
                payload.checked_add(size_of::<Int64Array>() + 3 * size_of::<Buffer>())
            })
            .ok_or_else(capacity_error),
        // A mapped text column reserves the output bytes its rows
        // actually match plus offsets, the validity bitmap, and the
        // array containers, before the builder allocates.
        OperationProjection::RowMapped { result, .. } => {
            let text = result.matched_output_bytes(batch)?;
            rows.checked_add(1)
                .and_then(|offsets| offsets.checked_mul(size_of::<i64>()))
                .and_then(|offsets| text.checked_add(offsets))
                .and_then(|payload| payload.checked_add(rows.div_ceil(8)))
                .and_then(|payload| {
                    payload.checked_add(size_of::<LargeStringArray>() + 3 * size_of::<Buffer>())
                })
                .ok_or_else(capacity_error)
        }
        // A split text-list column reserves its exact outer/child
        // offsets and member payload for this batch, plus bitmaps and
        // containers, before the builder allocates. The scan that
        // measures the exact totals copies nothing.
        OperationProjection::RowSplit { result, .. } => result.projection_bytes(batch),
        // A dictionary Boolean column reserves one scan `bool` per
        // row, the values bitmap, and the array container/buffers
        // before the scan allocates.
        OperationProjection::RowDictionary { result, .. } => result.projection_bytes(batch),
        OperationProjection::GroupedCount { .. }
        | OperationProjection::GroupedNumericMembership { .. }
        | OperationProjection::GroupedTextMembership { .. } => rows
            .checked_mul(size_of::<i64>())
            .and_then(|payload| {
                payload.checked_add(size_of::<Int64Array>() + 2 * size_of::<Buffer>())
            })
            .ok_or_else(capacity_error),
        OperationProjection::GroupedExtrema {
            result,
            text_capacity,
            ..
        } => match result.data_type() {
            DataType::LargeUtf8 => rows
                .checked_mul(*text_capacity)
                .and_then(|text| {
                    rows.checked_add(1)
                        .and_then(|offsets| offsets.checked_mul(size_of::<i64>()))
                        .and_then(|offsets| text.checked_add(offsets))
                })
                .and_then(|payload| payload.checked_add(rows.div_ceil(8)))
                .and_then(|payload| {
                    payload.checked_add(size_of::<LargeStringArray>() + 3 * size_of::<Buffer>())
                })
                .ok_or_else(capacity_error),
            DataType::Int64 | DataType::UInt64 | DataType::Float32 | DataType::Float64 => rows
                .checked_mul(size_of::<i64>())
                .and_then(|payload| payload.checked_add(rows.div_ceil(8)))
                .and_then(|payload| {
                    payload.checked_add(size_of::<Int64Array>() + 3 * size_of::<Buffer>())
                })
                .ok_or_else(capacity_error),
            other => Err(invalid(format!(
                "a grouped extrema cannot project as Arrow type {other}"
            ))),
        },
    }
}

fn grouped_count_array(
    result: &GroupedOperationResult<'_, i64>,
    target_keys: &GroupColumns,
    batch: &RecordBatch,
    budget: &Budget,
) -> Result<ArrayRef, EvaluationError> {
    let mut values = Vec::with_capacity(batch.num_rows());
    target_keys.visit(batch, budget, |key| {
        // A single-key cross-dataset count never joins null keys: a
        // null target key projects 0 even when the source has a
        // null-key group. Same-table and composite keys use the real
        // typed Null part.
        let null_cross_dataset_key =
            result.cross_dataset() && key.len() == 1 && matches!(key[0], GroupKeyPart::Null);
        values.push(if null_cross_dataset_key {
            0
        } else {
            result.values().get(key).copied().unwrap_or(0)
        });
    })?;
    Ok(Arc::new(Int64Array::from(values)) as ArrayRef)
}

/// Materializes one batch's keyed integer projection. Lookup is the
/// exact case-sensitive `variable_name` cell with no normalization or
/// empty-key special case: a null row key, an absent map key, and a
/// present all-null measurement all produce Arrow null, while a real
/// zero remains a value.
fn keyed_int64_array(
    result: &VariableLengthValues,
    key_index: usize,
    batch: &RecordBatch,
) -> Result<ArrayRef, EvaluationError> {
    let keys = crate::operations::string_column(batch.column(key_index).as_ref())?;
    let mut builder = Int64Builder::with_capacity(batch.num_rows());
    for row in 0..batch.num_rows() {
        builder.append_option(keys.get(row).and_then(|key| result.get(key).flatten()));
    }
    Ok(Arc::new(builder.finish()) as ArrayRef)
}

fn grouped_extrema_array(
    result: &GroupedExtremaResult<'_>,
    target_keys: &GroupColumns,
    text_capacity: usize,
    batch: &RecordBatch,
    budget: &Budget,
) -> Result<ArrayRef, EvaluationError> {
    let rows = batch.num_rows();
    match result.data_type() {
        DataType::LargeUtf8 => {
            let mut builder = LargeStringBuilder::with_capacity(rows, rows * text_capacity);
            target_keys.visit(batch, budget, |key| {
                match result.values().get(key).unwrap_or(result.missing()) {
                    crate::OutputValue::Text(text) => builder.append_value(text),
                    crate::OutputValue::Null => builder.append_null(),
                    _ => unreachable!("a text extrema yields text or null cells"),
                }
            })?;
            Ok(Arc::new(builder.finish()) as ArrayRef)
        }
        DataType::Int64 => {
            let mut builder = Int64Builder::with_capacity(rows);
            target_keys.visit(batch, budget, |key| {
                match result.values().get(key).unwrap_or(result.missing()) {
                    crate::OutputValue::Int64(value) => builder.append_value(*value),
                    crate::OutputValue::Null => builder.append_null(),
                    _ => unreachable!("an Int64 extrema yields Int64 or null cells"),
                }
            })?;
            Ok(Arc::new(builder.finish()) as ArrayRef)
        }
        DataType::UInt64 => {
            let mut builder = UInt64Builder::with_capacity(rows);
            target_keys.visit(batch, budget, |key| {
                match result.values().get(key).unwrap_or(result.missing()) {
                    crate::OutputValue::UInt64(value) => builder.append_value(*value),
                    crate::OutputValue::Null => builder.append_null(),
                    _ => unreachable!("a UInt64 extrema yields UInt64 or null cells"),
                }
            })?;
            Ok(Arc::new(builder.finish()) as ArrayRef)
        }
        DataType::Float32 => {
            let mut builder = Float32Builder::with_capacity(rows);
            target_keys.visit(batch, budget, |key| {
                match result.values().get(key).unwrap_or(result.missing()) {
                    crate::OutputValue::Float64(value) => builder.append_value(*value as f32),
                    crate::OutputValue::Null => builder.append_null(),
                    _ => unreachable!("a Float32 extrema yields widened float or null cells"),
                }
            })?;
            Ok(Arc::new(builder.finish()) as ArrayRef)
        }
        DataType::Float64 => {
            let mut builder = Float64Builder::with_capacity(rows);
            target_keys.visit(batch, budget, |key| {
                match result.values().get(key).unwrap_or(result.missing()) {
                    crate::OutputValue::Float64(value) => builder.append_value(*value),
                    crate::OutputValue::Null => builder.append_null(),
                    _ => unreachable!("a Float64 extrema yields Float64 or null cells"),
                }
            })?;
            Ok(Arc::new(builder.finish()) as ArrayRef)
        }
        other => Err(invalid(format!(
            "a grouped extrema cannot project as Arrow type {other}"
        ))),
    }
}

fn projection_array(
    projection: &OperationProjection<'_>,
    batch: &RecordBatch,
    budget: &Budget,
    matches: Option<&[MatchedRow]>,
    columns: &[ArrayRef],
    projected_ids: &[&str],
) -> Result<ArrayRef, EvaluationError> {
    match projection {
        OperationProjection::Scalar { value, .. } => {
            repeated_scalar_array(batch.num_rows(), value.value(), value.data_type())
        }
        OperationProjection::Dy {
            target, reference, ..
        } => {
            let target = target
                .map(|index| crate::operations::string_column(batch.column(index).as_ref()))
                .transpose()?;
            let reference = crate::operations::string_column(batch.column(*reference).as_ref())?;
            let mut builder = Int64Builder::with_capacity(batch.num_rows());
            for row in 0..batch.num_rows() {
                builder.append_option(crate::operations::dy(
                    target.as_ref().and_then(|cells| cells.get(row)),
                    reference.get(row),
                ));
            }
            Ok(Arc::new(builder.finish()) as ArrayRef)
        }
        OperationProjection::GroupedCount {
            result,
            target_keys,
            ..
        } => grouped_count_array(result, target_keys, batch, budget),
        OperationProjection::GroupedNumericMembership {
            needle,
            target_keys,
            result,
            negated,
            ..
        } => {
            let value = match needle {
                GroupedNeedle::Column(index) => batch.column(*index).as_ref(),
                GroupedNeedle::Projection(id) => {
                    let position = projected_ids
                        .iter()
                        .position(|candidate| candidate == id)
                        .expect("a grouped numeric needle projection precedes its membership");
                    columns[batch.num_columns() + position].as_ref()
                }
            };
            let mut builder = Int64Builder::with_capacity(batch.num_rows());
            target_keys.try_visit(batch, budget, |row, key| {
                let fails =
                    NumericKey::member(cell_at(value, row, false)?).map_or(*negated, |member| {
                        let found = !matches.is_some_and(|matches| matches[row].right.is_none())
                            && !key.contains(&GroupKeyPart::Null)
                            && result
                                .values()
                                .get(key)
                                .is_some_and(|group| group.contains_key(&member));
                        found != *negated
                    });
                builder.append_value(
                    if fails {
                        RowOutcome::Fail
                    } else {
                        RowOutcome::Pass
                    }
                    .code(),
                );
                Ok(())
            })?;
            Ok(Arc::new(builder.finish()))
        }
        OperationProjection::GroupedTextMembership {
            needle,
            target_keys,
            result,
            negated,
            case_insensitive,
            ..
        } => {
            let value = match needle {
                GroupedNeedle::Column(index) => batch.column(*index).as_ref(),
                GroupedNeedle::Projection(id) => {
                    let position = projected_ids
                        .iter()
                        .position(|candidate| candidate == id)
                        .expect("a grouped text needle projection precedes its membership");
                    columns[batch.num_columns() + position].as_ref()
                }
            };
            let values = crate::operations::string_column(value)?;
            let mut builder = Int64Builder::with_capacity(batch.num_rows());
            target_keys.try_visit(batch, budget, |row, key| {
                let fails = match values.get(row) {
                    None | Some("") => *negated,
                    Some(needle) => {
                        let found = !matches.is_some_and(|matches| matches[row].right.is_none())
                            && !key.contains(&GroupKeyPart::Null)
                            && result.values().get(key).is_some_and(|group| {
                                group.iter().any(|member| {
                                    if *case_insensitive {
                                        member.eq_ignore_ascii_case(needle)
                                    } else {
                                        *member == needle
                                    }
                                })
                            });
                        found != *negated
                    }
                };
                builder.append_value(
                    if fails {
                        RowOutcome::Fail
                    } else {
                        RowOutcome::Pass
                    }
                    .code(),
                );
                Ok(())
            })?;
            Ok(Arc::new(builder.finish()))
        }
        OperationProjection::GroupedExtrema {
            result,
            target_keys,
            text_capacity,
            ..
        } => grouped_extrema_array(result, target_keys, *text_capacity, batch, budget),
        OperationProjection::KeyedInt64 {
            result, key_index, ..
        } => keyed_int64_array(result, *key_index, batch),
        OperationProjection::RowMapped { result, .. } => result.project(batch),
        OperationProjection::RowSplit { result, .. } => result.project(batch),
        OperationProjection::RowDictionary {
            result, dictionary, ..
        } => result.project(batch, dictionary, budget),
    }
}

fn decimal_literal_array(text: &str) -> Result<ArrayRef, EvaluationError> {
    let literal =
        parse_yaml_decimal128_literal(text).ok_or_else(|| EvaluationError::IncompatibleTypes {
            reason: format!("YAML decimal literal {text:?} cannot be represented as Decimal128"),
        })?;
    let array = Decimal128Array::from(vec![Some(literal.coefficient)])
        .with_precision_and_scale(literal.precision, literal.scale)
        .map_err(|error| EvaluationError::Backend {
            reason: format!("cannot construct Decimal128 literal {text:?}: {error}"),
        })?;
    Ok(Arc::new(array) as ArrayRef)
}

fn literal_operand(
    operand: &ComparisonOperand,
    decimal_literal: bool,
) -> Result<Option<Operand>, EvaluationError> {
    let scalar = match operand {
        ComparisonOperand::Text(text) => {
            Arc::new(StringArray::from(vec![Some(text.as_str())])) as ArrayRef
        }
        ComparisonOperand::Integer(value) => {
            Arc::new(Int64Array::from(vec![Some(*value)])) as ArrayRef
        }
        ComparisonOperand::DecimalLiteral { text, value } => {
            if decimal_literal {
                decimal_literal_array(text)?
            } else {
                Arc::new(Float64Array::from(vec![Some(*value)])) as ArrayRef
            }
        }
        ComparisonOperand::Float(value) => Arc::new(Float64Array::from(vec![*value])) as ArrayRef,
        ComparisonOperand::Boolean(value) => {
            Arc::new(BooleanArray::from(vec![Some(*value)])) as ArrayRef
        }
        ComparisonOperand::EscapedScalar(scalar) => {
            return Ok(Some(Operand::Scalar(scalar.clone())));
        }
        ComparisonOperand::Column(_) | ComparisonOperand::Operation(_) => return Ok(None),
    };
    Ok(Some(Operand::Scalar(Scalar::new(scalar))))
}

fn missing_column_domain(name: String) -> EvaluationError {
    EvaluationError::MissingReference {
        reason: format!(
            "column operand {name:?} uses the `--` domain prefix but the target carries no domain"
        ),
    }
}

fn expand_column(name: String, domain: Option<&str>) -> Result<String, EvaluationError> {
    crate::core::name::expand_name(name, domain).map_err(missing_column_domain)
}

struct BindingContext<'b> {
    budget: &'b Budget,
    physical_preflight: bool,
    text_sets: HashMap<(String, u8), Arc<SortedList>>,
    numeric_sets: HashMap<String, Arc<NumericDistinctValues>>,
    composite_grouped: HashMap<String, Arc<CompositeGroupedSet>>,
    table_outcome_columns: Option<&'b TableOutcomeColumns>,
    collection_schema: Option<&'b Schema>,
    bound_nodes: HashMap<(u8, *const ()), Plan>,
    /// Column names whose absence is definitive knowledge rather than
    /// an unknown input — the SUPP pivot's undeclared qualifiers.
    /// `empty`/`non_empty` on one of these folds to the emptiness fact
    /// instead of the generic missing-column skip.
    absent_empty_columns: HashSet<String>,
}

impl<'b> BindingContext<'b> {
    fn new(budget: &'b Budget) -> Self {
        Self {
            budget,
            physical_preflight: false,
            text_sets: HashMap::new(),
            numeric_sets: HashMap::new(),
            composite_grouped: HashMap::new(),
            table_outcome_columns: None,
            collection_schema: None,
            bound_nodes: HashMap::new(),
            absent_empty_columns: HashSet::new(),
        }
    }
}

fn fold_key(fold: CaseFold) -> u8 {
    match fold {
        CaseFold::Sensitive => 0,
        CaseFold::Ascii => 1,
        CaseFold::Unicode => 2,
    }
}

/// Copies a computed text collection into the sorted membership shape
/// the leaf needs, charging the copy and any fold expansion to working
/// memory. Repeated leaves over one `$id` share the cached `Arc`.
fn cached_text_set(
    id: &str,
    values: &[String],
    fold: CaseFold,
    context: &mut BindingContext<'_>,
) -> Result<Arc<SortedList>, EvaluationError> {
    let key = (id.to_string(), fold_key(fold));
    if let Some(list) = context.text_sets.get(&key) {
        return Ok(list.clone());
    }
    let list = if fold == CaseFold::Sensitive {
        let bytes = values.iter().try_fold(0usize, |total, value| {
            total
                .checked_add(value.len())
                .and_then(|total| {
                    total.checked_add(crate::operations::DISTINCT_ENTRY_OVERHEAD_BYTES)
                })
                .ok_or_else(|| EvaluationError::CapacityExceeded {
                    resource: crate::core::error::CapacityResource::WorkingSet,
                    needed: usize::MAX,
                    limit: usize::MAX,
                })
        })?;
        let permit = context.budget.reserve_working(bytes)?;
        Arc::new(SortedList::new(
            values.to_vec(),
            CaseFold::Sensitive,
            Some(permit),
        ))
    } else {
        SortedList::folded(values, fold, context.budget)?
    };
    context.text_sets.insert(key, list.clone());
    Ok(list)
}

fn cached_numeric_set(
    id: &str,
    values: &NumericDistinctValues,
    context: &mut BindingContext<'_>,
) -> Result<Arc<NumericDistinctValues>, EvaluationError> {
    if let Some(set) = context.numeric_sets.get(id) {
        return Ok(set.clone());
    }
    let set = values.shared_copy(context.budget)?;
    context.numeric_sets.insert(id.to_string(), set.clone());
    Ok(set)
}

/// Copies a scanned grouped distinct result into the owned key-sorted
/// membership view the leaf needs — the plan cannot borrow the source
/// batches. Repeated leaves over one `$id` share the cached `Arc`.
fn cached_composite_group_set(
    id: &str,
    values: &crate::operations::GroupedValues<'_, Vec<&str>>,
    context: &mut BindingContext<'_>,
) -> Result<Arc<CompositeGroupedSet>, EvaluationError> {
    if let Some(set) = context.composite_grouped.get(id) {
        return Ok(set.clone());
    }
    let set = Arc::new(CompositeGroupedSet::from_borrowed(values, context.budget)?);
    context
        .composite_grouped
        .insert(id.to_string(), set.clone());
    Ok(set)
}

fn scalar_is_empty(value: &crate::OutputValue) -> bool {
    match value {
        crate::OutputValue::Null => true,
        crate::OutputValue::Text(text) => text.is_empty(),
        crate::OutputValue::Int64(_)
        | crate::OutputValue::UInt64(_)
        | crate::OutputValue::Float64(_)
        | crate::OutputValue::Decimal128(_, _)
        | crate::OutputValue::Boolean(_) => false,
        crate::OutputValue::StringList(values) => values.values().is_empty(),
        crate::OutputValue::Int64List(values) => values.is_empty(),
        crate::OutputValue::Float64List(values) => values.is_empty(),
        crate::OutputValue::Decimal128List(values) => values.is_empty(),
    }
}

fn operation_is_empty(result: &EvaluatedOperation<'_>) -> Result<bool, EvaluationError> {
    Ok(match result {
        EvaluatedOperation::Scalar(value) => scalar_is_empty(value.value()),
        EvaluatedOperation::Distinct(TypedDistinctValues::Text(values)) => {
            values.values().is_empty()
        }
        EvaluatedOperation::Distinct(TypedDistinctValues::Numeric(values)) => values.is_empty(),
        EvaluatedOperation::TextList(list) => list.values().is_empty(),
        EvaluatedOperation::GroupedCount(values) => values.values().iter().next().is_none(),
        EvaluatedOperation::GroupedExtrema(values) => values.values().iter().next().is_none(),
        EvaluatedOperation::GroupedDistinct(groups) => groups.values().iter().next().is_none(),
        EvaluatedOperation::GroupedNumericDistinct { grouped, .. } => {
            grouped.values().iter().next().is_none()
        }
        EvaluatedOperation::Dy { .. }
        | EvaluatedOperation::KeyedInt64(_)
        | EvaluatedOperation::RowList { .. }
        | EvaluatedOperation::RowMapped(_)
        | EvaluatedOperation::RowSplit(_)
        | EvaluatedOperation::RowDictionary { .. } => {
            return Err(invalid(
                "row-aligned operation emptiness is row-dependent and cannot fold to a constant",
            ));
        }
        // Unreachable in rule evaluation: a leaf referencing an
        // indeterminate result binds as constant skip before any
        // emptiness fold. The value is only a defensive answer.
        EvaluatedOperation::Indeterminate => false,
    })
}

fn presence_result_outcome(
    operator: crate::check::presence::PresenceOperator,
    empty: bool,
) -> Result<RowOutcome, EvaluationError> {
    use crate::check::presence::PresenceOperator;
    Ok(match operator {
        // An evaluated operation always exists; existence never
        // inspects its payload.
        PresenceOperator::Exists => RowOutcome::Fail,
        PresenceOperator::NotExists => RowOutcome::Pass,
        PresenceOperator::Empty => {
            if empty {
                RowOutcome::Fail
            } else {
                RowOutcome::Pass
            }
        }
        PresenceOperator::NonEmpty => {
            if empty {
                RowOutcome::Pass
            } else {
                RowOutcome::Fail
            }
        }
    })
}

fn bind_presence<'a>(
    name: &NameRef,
    operator: crate::check::presence::PresenceOperator,
    results: &'a OperationResults<'a>,
    domain: Option<&str>,
    metadata: &crate::check::engine::TableMetadata,
    budget: &Budget,
    projections: &mut Vec<OperationProjection<'a>>,
    absent_empty_columns: &HashSet<String>,
) -> Result<Plan, EvaluationError> {
    match name {
        NameRef::Column(name) => {
            let expanded = expand_column(name.clone(), domain)?;
            // Existence is schema-level: the scan binds the same
            // constant against the table metadata, so folding it here
            // is outcome-identical for a row scan and lets a
            // table-scalar tree evaluate without the real columns.
            if matches!(
                operator,
                crate::check::presence::PresenceOperator::Exists
                    | crate::check::presence::PresenceOperator::NotExists
            ) {
                let present = metadata.name_to_index.contains_key(&expanded);
                let outcome = match operator {
                    crate::check::presence::PresenceOperator::Exists => {
                        if present {
                            RowOutcome::Fail
                        } else {
                            RowOutcome::Pass
                        }
                    }
                    crate::check::presence::PresenceOperator::NotExists => {
                        if present {
                            RowOutcome::Pass
                        } else {
                            RowOutcome::Fail
                        }
                    }
                    _ => unreachable!("the match above narrows the operator"),
                };
                return Ok(Plan::constant_outcome(outcome));
            }
            // A column whose absence is definitive knowledge — the
            // SUPP pivot's undeclared qualifiers — is empty by fact:
            // `empty` fails everywhere, `non_empty` never does. The
            // generic missing-column scan would skip instead.
            if matches!(
                operator,
                crate::check::presence::PresenceOperator::Empty
                    | crate::check::presence::PresenceOperator::NonEmpty
            ) && absent_empty_columns.contains(&expanded)
            {
                let outcome = match operator {
                    crate::check::presence::PresenceOperator::Empty => RowOutcome::Fail,
                    _ => RowOutcome::Pass,
                };
                return Ok(Plan::constant_outcome(outcome));
            }
            Ok(Plan::presence(expanded, operator))
        }
        NameRef::Operation(id) => match results.get(id) {
            Some(_)
                if matches!(
                    operator,
                    crate::check::presence::PresenceOperator::Exists
                        | crate::check::presence::PresenceOperator::NotExists
                ) =>
            {
                Ok(Plan::constant_outcome(presence_result_outcome(
                    operator, false,
                )?))
            }
            Some(EvaluatedOperation::RowList { .. })
                if matches!(
                    operator,
                    crate::check::presence::PresenceOperator::Empty
                        | crate::check::presence::PresenceOperator::NonEmpty
                ) =>
            {
                let mode = if matches!(operator, crate::check::presence::PresenceOperator::Empty) {
                    crate::check::string_checks::RowListPredicate::Empty
                } else {
                    crate::check::string_checks::RowListPredicate::NonEmpty
                };
                bind_row_list(
                    &crate::rule::ir::RowListLeaf {
                        id: id.clone(),
                        mode,
                        name: None,
                    },
                    results,
                    domain,
                    metadata,
                    budget,
                    projections,
                )
            }
            // A grouped or keyed scalar value tests emptiness per row:
            // the projected column carries each row key's value — an
            // absent key projects the operation's default (a zero
            // count, an empty date text, or a typed null integer/`max`),
            // which the presence scan classifies like any column cell.
            Some(
                result @ (EvaluatedOperation::GroupedCount(_)
                | EvaluatedOperation::GroupedExtrema(_)
                | EvaluatedOperation::Dy { .. }
                | EvaluatedOperation::KeyedInt64(_)
                | EvaluatedOperation::RowMapped(_)
                | EvaluatedOperation::RowSplit(_)
                | EvaluatedOperation::RowDictionary { .. }),
            ) => {
                if !bind_operation_projection(id, result, domain, metadata, budget, projections)? {
                    return Err(invalid(format!(
                        "operation id {id:?} cannot project beside rows"
                    )));
                }
                Ok(Plan::presence(id.clone(), operator))
            }
            Some(result) => Ok(Plan::constant_outcome(presence_result_outcome(
                operator,
                operation_is_empty(result)?,
            )?)),
            None => {
                return Err(invalid(format!(
                    "operation id {id:?} is not defined before use"
                )));
            }
        },
    }
}

fn bind_membership<'a>(
    name: &NameRef,
    values: &MembershipValues,
    mode: MembershipMode,
    literal: bool,
    results: &'a OperationResults<'a>,
    domain: Option<&str>,
    metadata: &crate::check::engine::TableMetadata,
    projections: &mut Vec<OperationProjection<'a>>,
    context: &mut BindingContext<'_>,
) -> Result<Plan, EvaluationError> {
    if !literal && let NameRef::Operation(id) = name {
        let result = results
            .get(id)
            .ok_or_else(|| invalid(format!("operation id {id:?} is not defined before use")))?;
        if !bind_operation_projection(id, result, domain, metadata, context.budget, projections)? {
            return Err(invalid(format!(
                "operation id {id:?} cannot project beside rows"
            )));
        }
    }
    let expanded_name = |name: &NameRef| -> Result<String, EvaluationError> {
        match name {
            NameRef::Column(name) if !literal => expand_column(name.clone(), domain),
            NameRef::Column(name) | NameRef::Operation(name) => Ok(name.clone()),
        }
    };
    if let MembershipValues::Fixed(values) = values {
        let name = expanded_name(name)?;
        if literal {
            let MembershipMode::CollectionContains {
                negated,
                case_insensitive,
            } = mode
            else {
                return Err(invalid(
                    "a literal membership operand requires a collection-contains leaf",
                ));
            };
            let list = SortedList::new(values.clone(), mode.fold(), None);
            let found = if case_insensitive {
                let lowered;
                let name = {
                    let _permit = context.budget.reserve_working(
                        crate::check::string_checks::lowercase_bytes(name.len())?,
                    )?;
                    lowered = (name.to_lowercase(), _permit);
                    &lowered.0
                };
                list.contains(name)
            } else {
                list.contains(&name)
            };
            return Ok(Plan::constant_outcome(if found != negated {
                RowOutcome::Fail
            } else {
                RowOutcome::Pass
            }));
        }
        return Ok(Plan::membership(name, values.clone(), mode));
    }

    if let MembershipValues::Computed(values) = values {
        debug_assert!(!literal, "computed membership leaves read a column");
        let name = expanded_name(name)?;
        return Ok(match values {
            MembershipList::Text(list) => Plan::shared_membership(name, Arc::clone(list), mode),
            MembershipList::Numeric(set) => {
                Plan::shared_numeric_membership(name, Arc::clone(set), mode)
            }
        });
    }

    let MembershipValues::Operation(id) = values else {
        return Err(invalid(
            "a metadata list must be resolved by its projection",
        ));
    };
    let source: &[String] = match results.get(id) {
        Some(EvaluatedOperation::Distinct(TypedDistinctValues::Text(values))) => values.values(),
        Some(EvaluatedOperation::TextList(list)) => list.values(),
        Some(EvaluatedOperation::Distinct(TypedDistinctValues::Numeric(values))) => {
            if literal {
                return Err(invalid(format!(
                    "numeric distinct operation id {id:?} cannot test a text literal"
                )));
            }
            if !matches!(
                mode,
                MembershipMode::Whole {
                    case_insensitive: false,
                    ..
                }
            ) {
                return Err(invalid(format!(
                    "numeric distinct operation id {id:?} supports only whole-cell case-sensitive membership"
                )));
            }
            let set = cached_numeric_set(id, values, context)?;
            let name = expanded_name(name)?;
            return Ok(Plan::shared_numeric_membership(name, set, mode));
        }
        Some(EvaluatedOperation::GroupedNumericDistinct {
            grouped,
            data_type: set_type,
        }) => {
            let MembershipMode::Whole {
                negated,
                case_insensitive: false,
            } = mode
            else {
                return Err(invalid(format!(
                    "numeric distinct operation id {id:?} supports only whole-cell case-sensitive membership"
                )));
            };
            if literal {
                return Err(invalid(format!(
                    "numeric distinct operation id {id:?} cannot test a text literal"
                )));
            }
            // The needle column and the target key columns are value
            // inputs of this leaf: absent, the rows are indeterminate
            // and skip rather than erroring. A projected operation
            // needle was already appended by the generic left-side
            // `$id` projection above.
            let (needle, value_type) = match name {
                NameRef::Column(_) => {
                    let name = expanded_name(name)?;
                    let Some(&value_index) = metadata.name_to_index.get(&name) else {
                        return Ok(Plan::constant_outcome(RowOutcome::Skip));
                    };
                    (
                        GroupedNeedle::Column(value_index),
                        metadata.field_types[value_index].clone(),
                    )
                }
                NameRef::Operation(left_id) => {
                    let result = results.get(left_id).ok_or_else(|| {
                        invalid(format!(
                            "operation id {left_id:?} is not defined before use"
                        ))
                    })?;
                    let Some(value_type) = operation_row_type(result) else {
                        return Err(invalid(format!(
                            "operation id {left_id:?} cannot feed a grouped numeric membership needle"
                        )));
                    };
                    (GroupedNeedle::Projection(left_id.clone()), value_type)
                }
            };
            if matches!(value_type, DataType::Decimal128(_, _))
                && !supported_decimal128(&value_type)
            {
                return Err(EvaluationError::IncompatibleTypes {
                    reason: format!("unsupported Decimal128 precision or scale: {value_type}"),
                });
            }
            if !matches!(
                value_type,
                DataType::Int64
                    | DataType::Float32
                    | DataType::Float64
                    | DataType::Decimal128(_, _)
            ) {
                return Err(EvaluationError::UnsupportedType {
                    data_type: value_type,
                });
            }
            let decimal_set = matches!(set_type, DataType::Decimal128(_, _));
            let float_set = matches!(set_type, DataType::Float32 | DataType::Float64);
            let decimal_value = matches!(value_type, DataType::Decimal128(_, _));
            let float_value = matches!(value_type, DataType::Float32 | DataType::Float64);
            if (decimal_set && float_value) || (float_set && decimal_value) {
                return Err(EvaluationError::IncompatibleTypes {
                    reason: format!(
                        "Decimal128 and binary floating-point numeric distinct operands do not compare directly: {set_type} vs {value_type}"
                    ),
                });
            }
            let (_, target_keys) = match bind_target_keys(
                grouped.key_names(),
                grouped.source_keys(),
                domain,
                metadata,
                context.budget,
            ) {
                Ok(keys) => keys,
                Err(EvaluationError::UnknownColumn { .. }) => {
                    return Ok(Plan::constant_outcome(RowOutcome::Skip));
                }
                Err(error) => return Err(error),
            };
            let mut serial = projections.len();
            let column = loop {
                // The colon disambiguates these internal names from authored operation IDs and table-outcome names.
                let candidate = format!("$core_rs:numeric_membership:{serial}");
                if !metadata.name_to_index.contains_key(&candidate)
                    && !projections
                        .iter()
                        .any(|projection| projection.id() == candidate)
                {
                    break candidate;
                }
                serial += 1;
            };
            projections.push(OperationProjection::GroupedNumericMembership {
                id: column.clone(),
                needle,
                target_keys,
                result: grouped,
                negated,
            });
            return Ok(Plan::outcome_column(column));
        }
        Some(EvaluatedOperation::GroupedDistinct(grouped))
            if matches!(mode, MembershipMode::Whole { .. }) =>
        {
            let MembershipMode::Whole {
                negated,
                case_insensitive,
            } = mode
            else {
                unreachable!()
            };
            if literal {
                return Err(invalid(format!(
                    "grouped distinct operation id {id:?} cannot test a text literal"
                )));
            }
            let needle = match name {
                NameRef::Column(_) => {
                    let name = expanded_name(name)?;
                    let Some(&value_index) = metadata.name_to_index.get(&name) else {
                        return Ok(Plan::constant_outcome(RowOutcome::Skip));
                    };
                    let value_type = &metadata.field_types[value_index];
                    if !matches!(value_type, DataType::Utf8 | DataType::LargeUtf8) {
                        return Err(EvaluationError::UnsupportedType {
                            data_type: value_type.clone(),
                        });
                    }
                    GroupedNeedle::Column(value_index)
                }
                NameRef::Operation(left_id) => {
                    let result = results.get(left_id).ok_or_else(|| {
                        invalid(format!(
                            "operation id {left_id:?} is not defined before use"
                        ))
                    })?;
                    let Some(value_type) = operation_row_type(result) else {
                        return Err(invalid(format!(
                            "operation id {left_id:?} cannot feed a grouped text membership needle"
                        )));
                    };
                    if !matches!(value_type, DataType::Utf8 | DataType::LargeUtf8) {
                        return Err(EvaluationError::UnsupportedType {
                            data_type: value_type,
                        });
                    }
                    GroupedNeedle::Projection(left_id.clone())
                }
            };
            let (_, target_keys) = match bind_target_keys(
                grouped.key_names(),
                grouped.source_keys(),
                domain,
                metadata,
                context.budget,
            ) {
                Ok(keys) => keys,
                Err(EvaluationError::UnknownColumn { .. }) => {
                    return Ok(Plan::constant_outcome(RowOutcome::Skip));
                }
                Err(error) => return Err(error),
            };
            let mut serial = projections.len();
            let column = loop {
                let candidate = format!("$core_rs:text_membership:{serial}");
                if !metadata.name_to_index.contains_key(&candidate)
                    && !projections
                        .iter()
                        .any(|projection| projection.id() == candidate)
                {
                    break candidate;
                }
                serial += 1;
            };
            projections.push(OperationProjection::GroupedTextMembership {
                id: column.clone(),
                needle,
                target_keys,
                result: grouped,
                negated,
                case_insensitive,
            });
            return Ok(Plan::outcome_column(column));
        }
        Some(EvaluatedOperation::GroupedDistinct(grouped))
            if matches!(mode, MembershipMode::CollectionContains { .. }) =>
        {
            use crate::check::string_checks::{StringCheck, StringOperand};
            let MembershipMode::CollectionContains {
                negated,
                case_insensitive,
            } = mode
            else {
                unreachable!()
            };
            let (keys, _) = bind_target_keys(
                grouped.key_names(),
                grouped.source_keys(),
                domain,
                metadata,
                context.budget,
            )?;
            let groups = cached_composite_group_set(id, grouped.values(), context)?;
            let raw = match name {
                NameRef::Column(raw) | NameRef::Operation(raw) => raw,
            };
            let operand = if literal {
                StringOperand::Literal(raw.clone())
            } else {
                match crate::core::name::expand_name(raw.clone(), domain) {
                    Ok(name) if metadata.name_to_index.contains_key(&name) => {
                        StringOperand::Column(name)
                    }
                    _ => StringOperand::Literal(raw.clone()),
                }
            };
            return Ok(Plan::string_check(StringCheck::composite_group_contains(
                keys,
                groups,
                operand,
                negated,
                case_insensitive,
            )));
        }
        Some(_) => {
            return Err(invalid(format!(
                "operation id {id:?} cannot feed a membership collection"
            )));
        }
        None => {
            return Err(invalid(format!(
                "operation id {id:?} is not defined before use"
            )));
        }
    };
    let list = cached_text_set(id, source, mode.fold(), context)?;
    let name = expanded_name(name)?;
    if literal {
        let MembershipMode::CollectionContains {
            negated,
            case_insensitive,
        } = mode
        else {
            return Err(invalid(
                "a literal membership operand requires a collection-contains leaf",
            ));
        };
        let found = if case_insensitive {
            let lowered;
            let name = {
                let _permit = context
                    .budget
                    .reserve_working(crate::check::string_checks::lowercase_bytes(name.len())?)?;
                lowered = (name.to_lowercase(), _permit);
                &lowered.0
            };
            list.contains(name)
        } else {
            list.contains(&name)
        };
        return Ok(Plan::constant_outcome(if found != negated {
            RowOutcome::Fail
        } else {
            RowOutcome::Pass
        }));
    }
    Ok(Plan::shared_membership(name, list, mode))
}

/// Expands the declared logical key names in the target domain and
/// binds them against the target metadata, checking the source-side
/// key types component-wise even when the grouped result is empty.
/// The expanded names accompany the binding because grouped set
/// leaves carry the key columns by name.
pub(crate) fn bind_target_keys(
    key_names: &[String],
    source_keys: &GroupColumns,
    domain: Option<&str>,
    metadata: &crate::check::engine::TableMetadata,
    budget: &Budget,
) -> Result<(Arc<[String]>, GroupColumns), EvaluationError> {
    let mut expanded = Vec::with_capacity(key_names.len());
    for name in key_names {
        expanded.push(expand_column(name.clone(), domain)?);
    }
    let refs: Vec<&str> = expanded.iter().map(String::as_str).collect();
    let target_keys = GroupColumns::bind(metadata, &refs, budget)?;
    source_keys.require_compatible(&target_keys)?;
    Ok((Arc::from(expanded), target_keys))
}

fn grouped_text_capacity(result: &GroupedExtremaResult<'_>) -> usize {
    let values = result
        .values()
        .iter()
        .map(|(_, value)| match value {
            crate::OutputValue::Text(text) => text.len(),
            _ => 0,
        })
        .max()
        .unwrap_or(0);
    let missing = match result.missing() {
        crate::OutputValue::Text(text) => text.len(),
        _ => 0,
    };
    values.max(missing)
}

/// Adds the row projection one comparison position needs. Returns
/// `false` when the operation grain cannot produce a per-row scalar;
/// key/type and capacity failures remain errors.
fn bind_operation_projection<'a>(
    id: &str,
    result: &'a EvaluatedOperation<'a>,
    domain: Option<&str>,
    metadata: &crate::check::engine::TableMetadata,
    budget: &Budget,
    projections: &mut Vec<OperationProjection<'a>>,
) -> Result<bool, EvaluationError> {
    if projections.iter().any(|projection| projection.id() == id) {
        return Ok(true);
    }
    if !result.is_row_projectable() {
        return Ok(false);
    }
    match result {
        EvaluatedOperation::Scalar(value) => {
            projections.push(OperationProjection::Scalar {
                id: id.to_string(),
                value,
            });
        }
        EvaluatedOperation::GroupedCount(grouped) => {
            let (_, target_keys) = bind_target_keys(
                grouped.key_names(),
                grouped.source_keys(),
                domain,
                metadata,
                budget,
            )?;
            projections.push(OperationProjection::GroupedCount {
                id: id.to_string(),
                result: grouped,
                target_keys,
            });
        }
        EvaluatedOperation::GroupedExtrema(grouped) => {
            let (_, target_keys) = bind_target_keys(
                grouped.key_names(),
                grouped.source_keys(),
                domain,
                metadata,
                budget,
            )?;
            projections.push(OperationProjection::GroupedExtrema {
                id: id.to_string(),
                result: grouped,
                target_keys,
                text_capacity: grouped_text_capacity(grouped),
            });
        }
        EvaluatedOperation::Dy { target, reference } => {
            projections.push(OperationProjection::Dy {
                id: id.to_string(),
                target: *target,
                reference: *reference,
            });
        }
        EvaluatedOperation::KeyedInt64(values) => {
            // The consuming rowspace must expose submitted-variable
            // identity through a text `variable_name` column. Bind it
            // before any scan/projection; a missing or mistyped key
            // column is a rowspace/input contract failure, not a null
            // key on every row.
            let key_index = crate::operations::bind_string(metadata, "variable_name")?;
            projections.push(OperationProjection::KeyedInt64 {
                id: id.to_string(),
                result: values,
                key_index,
            });
        }
        EvaluatedOperation::RowMapped(recipe) => {
            // The recipe bound its key columns when the DAG evaluated,
            // so projection is positional reading of the row's own
            // cells — no further input can go missing here.
            projections.push(OperationProjection::RowMapped {
                id: id.to_string(),
                result: recipe,
            });
        }
        EvaluatedOperation::RowSplit(recipe) => {
            // The recipe bound its input column when the DAG evaluated;
            // projection is positional reading of the row's own cell.
            projections.push(OperationProjection::RowSplit {
                id: id.to_string(),
                result: recipe,
            });
        }
        EvaluatedOperation::RowDictionary { recipe, dictionary } => {
            // The recipe bound its input column and preflighted the
            // dictionary when the DAG evaluated; projection is the
            // positional lookup of the row's own cell.
            projections.push(OperationProjection::RowDictionary {
                id: id.to_string(),
                result: recipe,
                dictionary,
            });
        }
        EvaluatedOperation::Distinct(_)
        | EvaluatedOperation::TextList(_)
        | EvaluatedOperation::GroupedDistinct(_)
        | EvaluatedOperation::GroupedNumericDistinct { .. }
        | EvaluatedOperation::RowList { .. }
        | EvaluatedOperation::Indeterminate => {
            unreachable!("non-projectable operations return before projection binding")
        }
    }
    Ok(true)
}

/// Binds one row-keyed list leaf to the resolved per-key lists. The
/// operation's key column is already physical; only the tested value
/// column expands in the target domain.
fn bind_row_list<'a>(
    leaf: &crate::rule::ir::RowListLeaf,
    results: &'a OperationResults<'a>,
    domain: Option<&str>,
    metadata: &crate::check::engine::TableMetadata,
    budget: &Budget,
    projections: &mut Vec<OperationProjection<'a>>,
) -> Result<Plan, EvaluationError> {
    if matches!(
        results.get(&leaf.id),
        Some(EvaluatedOperation::Indeterminate)
    ) {
        // A physically absent split input leaves every row
        // indeterminate; membership cannot decide against a
        // fabricated empty list.
        return Ok(Plan::constant_outcome(RowOutcome::Skip));
    }
    if matches!(results.get(&leaf.id), Some(EvaluatedOperation::RowSplit(_))) {
        use crate::check::string_checks::RowListPredicate;
        let membership = matches!(
            leaf.mode,
            RowListPredicate::NotContainedBy | RowListPredicate::ContainedBy
        );
        let containment = matches!(
            leaf.mode,
            RowListPredicate::Contains { .. } | RowListPredicate::DoesNotContain { .. }
        );
        if !(membership && leaf.name.is_some()) && !(containment && leaf.name.is_none()) {
            return Err(invalid(format!(
                "operation id {:?} does not support this same-row list assertion",
                leaf.id
            )));
        }
        let value_column = leaf
            .name
            .clone()
            .map(|name| expand_column(name, domain))
            .transpose()?;
        let result = results.get(&leaf.id).expect("matched above");
        if !bind_operation_projection(&leaf.id, result, domain, metadata, budget, projections)? {
            return Err(invalid(format!(
                "operation id {:?} cannot project beside rows",
                leaf.id
            )));
        }
        return Ok(Plan::string_check(
            crate::check::string_checks::StringCheck::new(
                leaf.id.clone(),
                crate::check::string_checks::StringPredicate::RowPositionList {
                    mode: leaf.mode.clone(),
                    value_column,
                },
            ),
        ));
    }
    let (key, values) = match results.get(&leaf.id) {
        Some(EvaluatedOperation::RowList { key, values }) => (key, values),
        Some(_) => {
            return Err(invalid(format!(
                "operation id {:?} is not a row-keyed text list",
                leaf.id
            )));
        }
        None => {
            return Err(invalid(format!(
                "operation id {:?} is not defined before use",
                leaf.id
            )));
        }
    };
    let value_column = leaf
        .name
        .clone()
        .map(|name| expand_column(name, domain))
        .transpose()?;
    Ok(Plan::string_check(
        crate::check::string_checks::StringCheck::new(
            key.clone(),
            crate::check::string_checks::StringPredicate::RowList {
                mode: leaf.mode.clone(),
                values: Arc::clone(values),
                value_column,
            },
        ),
    ))
}

/// Binds one string predicate leaf. Non-symbolic leaves expand their
/// column names in the target domain and bind directly. The symbolic
/// surfaces resolve against the evaluated operations first: a grouped
/// containment leaf's `$id` rebinds to the owned composite set the
/// engine scans per row — with the declared logical keys expanded in
/// the target domain and compatibility-checked before any row is
/// scanned, single keys sharing the composite representation — or, for
/// a whole-table collection, folds the fixed literal's membership to a
/// constant outcome. An `is_not_substring_of` leaf's `$id` candidates
/// bind the case-sensitive sorted view of the collected set, and a
/// metadata string operand binds the evaluated text scalar verbatim.
fn bind_string_check<'a>(
    leaf: &crate::check::string_checks::StringCheck,
    results: &'a OperationResults<'a>,
    domain: Option<&str>,
    metadata: &crate::check::engine::TableMetadata,
    projections: &mut Vec<OperationProjection<'a>>,
    context: &mut BindingContext<'_>,
) -> Result<Plan, EvaluationError> {
    let mut leaf = leaf.clone();
    if let Some(id) = leaf.grouped_set_id() {
        let id = id.to_string();
        let (negated, case_insensitive, value) = leaf
            .grouped_contains_parts()
            .map(|(negated, case_insensitive, value)| {
                (negated, case_insensitive, value.to_string())
            })
            .expect("a grouped set leaf carries its containment parts");
        let result = match results.get(&id) {
            Some(result) => result,
            None => {
                return Err(invalid(format!(
                    "operation id {id:?} is not defined before use"
                )));
            }
        };
        // A whole-table collection tests the fixed literal once — the
        // outcome is row-invariant and folds to a constant.
        let constant = |values: &[String]| -> Result<Plan, EvaluationError> {
            let mut found = false;
            for member in values {
                let equal = if case_insensitive {
                    crate::check::string_checks::case_equal(member, &value, context.budget)?
                } else {
                    member == &value
                };
                if equal {
                    found = true;
                    break;
                }
            }
            Ok(Plan::constant_outcome(if found != negated {
                RowOutcome::Fail
            } else {
                RowOutcome::Pass
            }))
        };
        match result {
            EvaluatedOperation::Distinct(TypedDistinctValues::Text(values)) => {
                return constant(values.values());
            }
            EvaluatedOperation::TextList(list) => {
                return constant(list.values());
            }
            EvaluatedOperation::GroupedDistinct(grouped) => {
                let (keys, _) = bind_target_keys(
                    grouped.key_names(),
                    grouped.source_keys(),
                    domain,
                    metadata,
                    context.budget,
                )?;
                let groups = cached_composite_group_set(&id, grouped.values(), context)?;
                leaf.bind_composite_group_set(keys, groups);
                return Ok(Plan::string_check(leaf));
            }
            _ => {
                return Err(invalid(format!(
                    "operation id {id:?} is not a text element set or list — \
                     a grouped containment leaf cannot consume it"
                )));
            }
        }
    }
    // An `is_not_substring_of` leaf's `$id` candidates bind the
    // byte-exact case-sensitive view of the collected set — the only
    // fold substring matching adopts.
    if let Some(id) = leaf.set_id() {
        let id = id.to_string();
        let source: &[String] = match results.get(&id) {
            Some(EvaluatedOperation::Distinct(TypedDistinctValues::Text(values))) => {
                values.values()
            }
            Some(EvaluatedOperation::TextList(list)) => list.values(),
            Some(_) => {
                return Err(invalid(format!(
                    "operation id {id:?} is not a text element set or list — \
                     substring candidates cannot consume it"
                )));
            }
            None => {
                return Err(invalid(format!(
                    "operation id {id:?} is not defined before use"
                )));
            }
        };
        let list = cached_text_set(&id, source, CaseFold::Sensitive, context)?;
        leaf.bind_set(list);
    }
    // A metadata text operand binds the evaluated scalar verbatim;
    // a null scalar binds as empty text — the case-insensitive
    // operators treat null and empty identically. A grouped text
    // result rebinds to the projected
    // `$id` column, each row's key selecting its operand cell.
    if let Some(id) = leaf.metadata_id() {
        let id = id.to_string();
        match results.get(&id) {
            Some(EvaluatedOperation::Scalar(value)) => {
                if !matches!(
                    value.value(),
                    crate::OutputValue::Text(_) | crate::OutputValue::Null
                ) {
                    return Err(invalid(format!(
                        "operation id {id:?} is not a text scalar — \
                         a metadata string operand cannot consume it"
                    )));
                }
                leaf.bind_metadata(Arc::clone(value));
            }
            Some(
                result @ (EvaluatedOperation::GroupedExtrema(_) | EvaluatedOperation::RowMapped(_)),
            ) => {
                if !bind_operation_projection(
                    &id,
                    result,
                    domain,
                    metadata,
                    context.budget,
                    projections,
                )? {
                    return Err(invalid(format!(
                        "operation id {id:?} cannot feed a row string operand"
                    )));
                }
                leaf.bind_metadata_column(id.clone());
            }
            Some(_) => {
                return Err(invalid(format!(
                    "operation id {id:?} is not a text scalar or grouped text — \
                     a metadata string operand cannot consume it"
                )));
            }
            None => {
                return Err(invalid(format!(
                    "operation id {id:?} is not defined before use"
                )));
            }
        }
    }
    if leaf.name().starts_with('$') {
        let id = leaf.name().to_string();
        let result = results
            .get(&id)
            .ok_or_else(|| invalid(format!("operation id {id:?} is not defined before use")))?;
        if !bind_operation_projection(&id, result, domain, metadata, context.budget, projections)? {
            return Err(invalid(format!(
                "operation id {id:?} cannot feed a row string operand"
            )));
        }
    }
    leaf.map_names(|name| expand_column(name, domain))?;
    Ok(Plan::string_check(leaf))
}

/// Binds one date leaf. Validity leaves expand their column name in
/// the target domain and bind directly. A symbolic `$id` comparison
/// operand resolves the evaluated scalar: text binds as the parsed
/// literal date — aggregate results are canonical ISO text — and
/// empty text or a null scalar binds as a missing operand, so rows
/// become incomparable and pass.
fn bind_date<'a>(
    leaf: &crate::check::date::DateCheck,
    results: &'a OperationResults<'a>,
    domain: Option<&str>,
    metadata: &crate::check::engine::TableMetadata,
    budget: &Budget,
    projections: &mut Vec<OperationProjection<'a>>,
) -> Result<Plan, EvaluationError> {
    let mut leaf = leaf.clone();
    if let Some(id) = leaf.name_operation_id() {
        let id = id.to_string();
        match results.get(&id) {
            Some(result)
                if matches!(
                    result,
                    EvaluatedOperation::Scalar(_)
                        | EvaluatedOperation::GroupedExtrema(_)
                        | EvaluatedOperation::RowMapped(_)
                ) =>
            {
                let text_typed = match result {
                    EvaluatedOperation::Scalar(value) => {
                        matches!(value.data_type(), DataType::Utf8 | DataType::LargeUtf8)
                    }
                    EvaluatedOperation::GroupedExtrema(grouped) => {
                        matches!(grouped.data_type(), DataType::Utf8 | DataType::LargeUtf8)
                    }
                    EvaluatedOperation::RowMapped(_) => true,
                    _ => unreachable!("the match guard narrows the result"),
                };
                if !text_typed {
                    return Err(invalid(format!(
                        "operation id {id:?} is not a text scalar or grouped date extrema — \
                         a date comparison left operand cannot consume it"
                    )));
                }
                if !bind_operation_projection(&id, result, domain, metadata, budget, projections)? {
                    return Err(invalid(format!(
                        "operation id {id:?} cannot feed a row date left operand"
                    )));
                }
            }
            Some(_) => {
                return Err(invalid(format!(
                    "operation id {id:?} is not a text scalar or grouped date extrema — \
                     a date comparison left operand cannot consume it"
                )));
            }
            None => {
                return Err(invalid(format!(
                    "operation id {id:?} is not defined before use"
                )));
            }
        }
    }
    if let Some(id) = leaf.operation_id() {
        let id = id.to_string();
        match results.get(&id) {
            Some(EvaluatedOperation::Scalar(value)) => {
                let text = match value.value() {
                    crate::OutputValue::Text(text) => text.clone(),
                    crate::OutputValue::Null => String::new(),
                    _ => {
                        return Err(invalid(format!(
                            "operation id {id:?} is not a text scalar — \
                             a date comparison operand cannot consume it"
                        )));
                    }
                };
                leaf.bind_date_aggregate(|_| Some(text.as_str()));
            }
            Some(
                result @ (EvaluatedOperation::GroupedExtrema(_) | EvaluatedOperation::RowMapped(_)),
            ) => {
                // A grouped date extrema resolves per row: the
                // projected `$id` column carries each key tuple's
                // extremum, with the absent-key empty text the date
                // scan reads as a missing value — the operand stays
                // the column reference the IR already carries.
                if !bind_operation_projection(&id, result, domain, metadata, budget, projections)? {
                    return Err(invalid(format!(
                        "operation id {id:?} cannot feed a row date operand"
                    )));
                }
            }
            Some(_) => {
                return Err(invalid(format!(
                    "operation id {id:?} is not a text scalar or grouped date extrema — \
                     a date comparison operand cannot consume it"
                )));
            }
            None => {
                return Err(invalid(format!(
                    "operation id {id:?} is not defined before use"
                )));
            }
        }
    }
    leaf.map_names(|name| expand_column(name, domain))?;
    Ok(Plan::date(leaf))
}

/// Resolves a symbolic `$id` text operand — a dictionary filter or
/// MedDRA version — to the evaluated scalar text. A null scalar has
/// no empty-text meaning for a dictionary operand and is rejected
/// with the wrong types; a wrong-grained or missing operation is a
/// defensive definition error — the validator is the semantic
/// authority.
fn scalar_text_operand<'a>(
    id: &str,
    results: &'a OperationResults<'a>,
) -> Result<String, EvaluationError> {
    match results.get(id) {
        Some(EvaluatedOperation::Scalar(value)) => match value.value() {
            crate::OutputValue::Text(text) => Ok(text.clone()),
            _ => Err(invalid(format!(
                "operation id {id:?} is not a text scalar — \
                 a symbolic dictionary operand cannot consume it"
            ))),
        },
        Some(_) => Err(invalid(format!(
            "operation id {id:?} is not a text scalar — \
             a symbolic dictionary operand cannot consume it"
        ))),
        None => Err(invalid(format!(
            "operation id {id:?} is not defined before use"
        ))),
    }
}

/// The exact text spellings a Boolean comparison literal adopts.
/// YAML's native Boolean scalars are decoded separately; these are the
/// recognized quoted spellings. Case is significant.
fn boolean_text_value(text: &str) -> Option<bool> {
    match text {
        "True" => Some(true),
        "False" => Some(false),
        _ => None,
    }
}

/// The row-invariant Boolean cell of one operation result: outer
/// `None` when the result is not a scalar of the Boolean type, inner
/// `None` when that scalar is a typed null. A mismatched value/type pair
/// is an internal definition error rather than a false absent value.
fn boolean_scalar_cell(
    result: &EvaluatedOperation<'_>,
) -> Result<Option<Option<bool>>, EvaluationError> {
    let EvaluatedOperation::Scalar(value) = result else {
        return Ok(None);
    };
    if value.data_type() != &DataType::Boolean {
        return Ok(None);
    }
    let ScalarCell::Boolean(cell) = scalar_cell(value.value(), value.data_type())? else {
        unreachable!("scalar_cell validates a Boolean projection as Boolean")
    };
    Ok(Some(cell))
}

/// Whether one operation result carries Boolean values at a row-value
/// position, regardless of whether they are row-invariant.
fn operation_result_boolean(result: &EvaluatedOperation<'_>) -> bool {
    match result {
        EvaluatedOperation::Scalar(value) => value.data_type() == &DataType::Boolean,
        EvaluatedOperation::GroupedExtrema(grouped) => grouped.data_type() == &DataType::Boolean,
        EvaluatedOperation::RowDictionary { .. } => true,
        _ => false,
    }
}

/// Whether the equality relation that makes a row fail holds for two
/// row-invariant Boolean cells. Null is the only absent Boolean value:
/// equality never matches through an absent side, while inequality
/// matches exactly-one-absent in addition to unequal present values.
fn boolean_equality_violates(
    operator: crate::check::comparison::Operator,
    left: Option<bool>,
    right: Option<bool>,
) -> bool {
    match operator {
        crate::check::comparison::Operator::EqualTo => {
            matches!((left, right), (Some(left), Some(right)) if left == right)
        }
        crate::check::comparison::Operator::NotEqualTo => match (left, right) {
            (Some(left), Some(right)) => left != right,
            (Some(_), None) | (None, Some(_)) => true,
            (None, None) => false,
        },
        _ => unreachable!("Boolean equality folding requires an equality operator"),
    }
}

fn operation_row_type(result: &EvaluatedOperation<'_>) -> Option<DataType> {
    match result {
        EvaluatedOperation::Scalar(value) => Some(value.data_type().clone()),
        EvaluatedOperation::GroupedExtrema(result) => Some(result.data_type().clone()),
        EvaluatedOperation::GroupedCount(_)
        | EvaluatedOperation::KeyedInt64(_)
        | EvaluatedOperation::Dy { .. } => Some(DataType::Int64),
        EvaluatedOperation::RowMapped(_) => Some(DataType::LargeUtf8),
        EvaluatedOperation::RowSplit(_) => Some(crate::operations::split_list_data_type()),
        EvaluatedOperation::RowDictionary { .. } => Some(DataType::Boolean),
        _ => None,
    }
}

fn bind_comparison<'a>(
    leaf: &ComparisonLeaf,
    results: &'a OperationResults<'a>,
    domain: Option<&str>,
    metadata: &crate::check::engine::TableMetadata,
    budget: &Budget,
    projections: &mut Vec<OperationProjection<'a>>,
) -> Result<Plan, CheckBindError> {
    let operand = &leaf.operand;
    if leaf.operator.is_ordering()
        && leaf.conversion.is_none()
        && let NameRef::Operation(left) = &leaf.name
        && let Some(left_text) = results.dictionary_version(left)
    {
        let parse = |text: &str| {
            text.parse::<f64>()
                .ok()
                .filter(|value| value.is_finite())
                .ok_or_else(|| CheckBindError::InvalidVersion(text.to_string()))
        };
        let right_number = match operand {
            ComparisonOperand::Operation(right) => results
                .dictionary_version(right)
                .map(|text| parse(text))
                .transpose()?,
            ComparisonOperand::Text(text) => Some(parse(text)?),
            ComparisonOperand::Integer(value) => Some(*value as f64),
            ComparisonOperand::Float(value) => {
                if value.is_finite() {
                    Some(*value)
                } else {
                    return Err(CheckBindError::InvalidVersion(value.to_string()));
                }
            }
            ComparisonOperand::DecimalLiteral { text, value } => {
                if value.is_finite() {
                    Some(*value)
                } else {
                    return Err(CheckBindError::InvalidVersion(text.clone()));
                }
            }
            _ => None,
        };
        if let Some(right_number) = right_number {
            let left_number = parse(left_text)?;
            let violates = match leaf.operator {
                crate::check::comparison::Operator::GreaterThan => left_number > right_number,
                crate::check::comparison::Operator::GreaterThanOrEqualTo => {
                    left_number >= right_number
                }
                crate::check::comparison::Operator::LessThan => left_number < right_number,
                crate::check::comparison::Operator::LessThanOrEqualTo => {
                    left_number <= right_number
                }
                _ => unreachable!("the guard admits only ordering operators"),
            };
            return Ok(Plan::constant_outcome(if violates {
                RowOutcome::Fail
            } else {
                RowOutcome::Pass
            }));
        }
    }
    // A Boolean scalar operation compared with a Boolean literal or
    // another Boolean scalar operation is row-invariant: fold it while
    // binding instead of projecting a broadcast column. Exact
    // `"True"`/`"False"` text literals coerce because the other side is
    // Boolean; every other spelling remains text and reaches the generic
    // comparison binding, where it is incompatible with Boolean.
    if leaf.conversion.is_none()
        && let NameRef::Operation(id) = &leaf.name
        && let Some(result) = results.get(id)
        && let Some(actual) = boolean_scalar_cell(result)?
    {
        let expected = match operand {
            ComparisonOperand::Boolean(expected) => Some(Some(*expected)),
            ComparisonOperand::Text(text) => boolean_text_value(text).map(Some),
            ComparisonOperand::Operation(right) => match results.get(right) {
                Some(result) => boolean_scalar_cell(result)?,
                None => None,
            },
            _ => None,
        };
        if let Some(expected) = expected {
            if leaf.operator.is_ordering() {
                return Err(invalid(format!(
                    "Boolean operation id {id:?} supports only equality comparisons"
                ))
                .into());
            }
            let violates = boolean_equality_violates(leaf.operator, actual, expected);
            return Ok(Plan::constant_outcome(if violates {
                RowOutcome::Fail
            } else {
                RowOutcome::Pass
            }));
        }
    }
    let left = match &leaf.name {
        NameRef::Column(name) => Column::Name(expand_column(name.clone(), domain)?),
        NameRef::Operation(id) => match results.get(id) {
            Some(result) => {
                if !bind_operation_projection(id, result, domain, metadata, budget, projections)? {
                    return Err(invalid(format!(
                        "operation id {id:?} cannot feed a row scalar value"
                    ))
                    .into());
                }
                Column::Name(id.clone())
            }
            None => {
                return Err(
                    invalid(format!("operation id {id:?} is not defined before use")).into(),
                );
            }
        },
    };
    // Once the left side is known to carry Boolean values, exact
    // BooleanText literals adopt that domain. Lowercase and other text
    // intentionally does not coerce; it keeps the text domain and fails
    // compatibility validation against Boolean.
    let mut boolean_operand = None;
    if leaf.conversion.is_none()
        && let ComparisonOperand::Text(text) = operand
        && let Some(value) = boolean_text_value(text)
    {
        let left_boolean = match &leaf.name {
            NameRef::Operation(id) => results.get(id).is_some_and(operation_result_boolean),
            NameRef::Column(_) => match &left {
                Column::Name(name) => metadata
                    .name_to_index
                    .get(name)
                    .is_some_and(|index| metadata.field_types[*index] == DataType::Boolean),
                Column::Chunks(_) => false,
            },
        };
        if left_boolean {
            boolean_operand = Some(ComparisonOperand::Boolean(value));
        }
    }
    let operand = boolean_operand.as_ref().unwrap_or(operand);
    let decimal_literal = matches!(operand, ComparisonOperand::DecimalLiteral { .. })
        && match &leaf.name {
            NameRef::Operation(id) => results
                .get(id)
                .and_then(operation_row_type)
                .is_some_and(|data_type| matches!(data_type, DataType::Decimal128(_, _))),
            NameRef::Column(_) => match &left {
                Column::Name(name) => metadata.name_to_index.get(name).is_some_and(|index| {
                    matches!(metadata.field_types[*index], DataType::Decimal128(_, _))
                }),
                Column::Chunks(_) => false,
            },
        };
    let right = match operand {
        ComparisonOperand::Column(name) => {
            Operand::Column(Column::Name(expand_column(name.clone(), domain)?))
        }
        ComparisonOperand::Operation(id) => match results.get(id) {
            Some(EvaluatedOperation::Scalar(value)) => {
                Operand::Scalar(Scalar::new(scalar_array(value.value(), value.data_type())?))
            }
            Some(result) => {
                if !bind_operation_projection(id, result, domain, metadata, budget, projections)? {
                    return Err(invalid(format!(
                        "operation id {id:?} cannot feed a scalar comparison operand"
                    ))
                    .into());
                }
                Operand::Column(Column::Name(id.clone()))
            }
            None => {
                return Err(
                    invalid(format!("operation id {id:?} is not defined before use")).into(),
                );
            }
        },
        literal => {
            literal_operand(literal, decimal_literal)?.expect("literal operands match exhaustively")
        }
    };
    Ok(Plan::comparison_with_conversion(
        leaf.operator,
        left,
        right,
        leaf.conversion,
    ))
}

/// The schema column names one leaf reads in row-value positions —
/// the inputs a presence guard can make unreachable. Operation `$id`
/// references are not schema columns and do not participate; grouped
/// operation key projections stay conservative for the same reason.
fn typed_guard_leaf_columns(check: &TypedCheck) -> Vec<&str> {
    let mut columns = Vec::new();
    match check {
        TypedCheck::Comparison(leaf) => {
            if let NameRef::Column(name) = &leaf.name {
                columns.push(name.as_str());
            }
            if let ComparisonOperand::Column(name) = &leaf.operand {
                columns.push(name.as_str());
            }
        }
        TypedCheck::Presence { name, operator }
            if matches!(
                operator,
                crate::check::presence::PresenceOperator::Empty
                    | crate::check::presence::PresenceOperator::NonEmpty
            ) =>
        {
            if let NameRef::Column(name) = name {
                columns.push(name.as_str());
            }
        }
        TypedCheck::Membership {
            name,
            literal: false,
            ..
        } => {
            if let NameRef::Column(name) = name {
                columns.push(name.as_str());
            }
        }
        TypedCheck::Regex { name, .. } => {
            if let NameRef::Column(name) = name {
                columns.push(name.as_str());
            }
        }
        TypedCheck::StringCheck(check) => {
            columns.push(check.name());
            if let Some(name) = check.operand_column() {
                columns.push(name);
            }
        }
        TypedCheck::Date(check) => {
            columns.push(check.name());
            if let Some(name) = check.operand_column() {
                columns.push(name);
            }
        }
        TypedCheck::DictionaryCheck(check) => {
            columns.push(check.name());
        }
        TypedCheck::MeddraVersion(check) => {
            columns.push(check.name());
            if let Some(name) = check.version_column() {
                columns.push(name);
            }
            if let Some(name) = check.applicability_column() {
                columns.push(name);
            }
        }
        TypedCheck::RowList(leaf) => {
            if let Some(name) = &leaf.name {
                columns.push(name.as_str());
            }
        }
        TypedCheck::TableCheck(check) => return check.column_names(),
        _ => {}
    }
    columns.retain(|name| !name.starts_with('$'));
    columns
}

fn absent_alternative_columns(
    children: &[TypedCheck],
    domain: Option<&str>,
    metadata: &crate::check::engine::TableMetadata,
) -> HashSet<String> {
    children
        .iter()
        .filter_map(|child| match child {
            TypedCheck::All(leaves) => Some(leaves.iter()),
            _ => None,
        })
        .flatten()
        .filter_map(|leaf| match leaf {
            TypedCheck::Presence {
                name: NameRef::Column(name),
                operator: crate::check::presence::PresenceOperator::NotExists,
            } => expand_column(name.clone(), domain).ok(),
            _ => None,
        })
        .filter(|name| !metadata.name_to_index.contains_key(name))
        .collect()
}

fn guarded_absent_alternative_inputs(
    child: &TypedCheck,
    absent_alternatives: &HashSet<String>,
    domain: Option<&str>,
    metadata: &crate::check::engine::TableMetadata,
) -> Option<HashSet<String>> {
    use crate::check::presence::PresenceOperator;
    let TypedCheck::All(leaves) = child else {
        return None;
    };
    if absent_alternatives.is_empty() {
        return None;
    }
    let mut missing = HashSet::new();
    let mut local_guards = HashSet::new();
    for leaf in leaves.iter() {
        match leaf {
            TypedCheck::Presence {
                name: NameRef::Column(name),
                operator: PresenceOperator::NotExists,
            } => {
                let Ok(name) = expand_column(name.clone(), domain) else {
                    return None;
                };
                local_guards.insert(name);
                continue;
            }
            TypedCheck::Presence {
                name: NameRef::Column(_),
                operator: PresenceOperator::Empty | PresenceOperator::NonEmpty,
            }
            | TypedCheck::Comparison(ComparisonLeaf {
                name: NameRef::Column(_),
                operand:
                    ComparisonOperand::Column(_)
                    | ComparisonOperand::Text(_)
                    | ComparisonOperand::Integer(_)
                    | ComparisonOperand::DecimalLiteral { .. }
                    | ComparisonOperand::Float(_)
                    | ComparisonOperand::EscapedScalar(_),
                conversion: None,
                ..
            }) => {}
            _ => return None,
        }
        for name in typed_guard_leaf_columns(leaf) {
            let Ok(name) = expand_column(name.to_string(), domain) else {
                return None;
            };
            if !metadata.name_to_index.contains_key(&name) {
                if !absent_alternatives.contains(&name) {
                    return None;
                }
                missing.insert(name);
            }
        }
    }
    (!missing.is_empty() && missing.is_disjoint(&local_guards)).then_some(missing)
}

/// Binds an `all`/`any` group with presence-guard reachability
/// rewriting. An absent column's `exists` leaf under `all` passes, so
/// the conjunction cannot fail; its `not_exists` leaf under `any`
/// already fails the disjunction. A sibling leaf whose missing inputs
/// are all guarded columns is unreachable and folds to the group
/// outcome instead of scanning as a skip or missing-column error.
#[allow(clippy::too_many_arguments)]
fn bind_boolean_group<'a>(
    all: bool,
    children: &[TypedCheck],
    results: &'a OperationResults<'a>,
    domain: Option<&str>,
    metadata: &crate::check::engine::TableMetadata,
    projections: &mut Vec<OperationProjection<'a>>,
    context: &mut BindingContext<'_>,
    guarded_absent_columns: &mut HashSet<String>,
) -> Result<Plan, CheckBindError> {
    use crate::check::presence::PresenceOperator;
    let (guard_operator, outcome) = if all {
        (PresenceOperator::Exists, RowOutcome::Pass)
    } else {
        (PresenceOperator::NotExists, RowOutcome::Fail)
    };
    let mut absent_guards = HashSet::new();
    for child in children.iter() {
        if let TypedCheck::Presence {
            name: NameRef::Column(name),
            operator,
        } = child
            && *operator == guard_operator
            && let Ok(expanded) = expand_column(name.clone(), domain)
            && !metadata.name_to_index.contains_key(&expanded)
        {
            absent_guards.insert(expanded);
        }
    }
    guarded_absent_columns.extend(absent_guards.iter().cloned());
    if !all {
        // A different `any` branch can already prove a violation.
        // Report the missing presence operand without changing its row outcome.
        for child in children {
            if let TypedCheck::Presence {
                name: NameRef::Column(name),
                operator: PresenceOperator::Empty | PresenceOperator::NonEmpty,
            } = child
                && let Ok(expanded) = expand_column(name.clone(), domain)
                && !metadata.name_to_index.contains_key(&expanded)
            {
                guarded_absent_columns.insert(expanded);
            }
        }
    }

    let absent_alternatives = if all {
        HashSet::new()
    } else {
        absent_alternative_columns(children, domain, metadata)
    };
    let mut bound_children = Vec::with_capacity(children.len());
    for child in children.iter() {
        if let TypedCheck::All(leaves) = child
            && let Some(missing) =
                guarded_absent_alternative_inputs(child, &absent_alternatives, domain, metadata)
        {
            // A sibling conjunction explicitly covers these absent inputs.
            // Still bind the other leaves, so their diagnostics are preserved.
            let mut alternative = Vec::with_capacity(leaves.len());
            for leaf in leaves.iter() {
                if typed_guard_leaf_columns(leaf).into_iter().any(|name| {
                    expand_column(name.to_string(), domain)
                        .is_ok_and(|name| missing.contains(&name))
                }) {
                    alternative.push(Plan::constant_outcome(RowOutcome::Pass));
                } else {
                    alternative.push(bind_tree(
                        leaf,
                        results,
                        domain,
                        metadata,
                        projections,
                        context,
                        guarded_absent_columns,
                    )?);
                }
            }
            bound_children.push(Plan::all(alternative));
            continue;
        }
        let mut missing = Vec::new();
        if !absent_guards.is_empty() {
            for name in typed_guard_leaf_columns(child) {
                if let Ok(expanded) = expand_column(name.to_string(), domain)
                    && !metadata.name_to_index.contains_key(&expanded)
                {
                    missing.push(expanded);
                }
            }
        }
        if !missing.is_empty()
            && missing
                .iter()
                .all(|name| absent_guards.contains(name.as_str()))
        {
            guarded_absent_columns.extend(missing);
            bound_children.push(Plan::constant_outcome(outcome));
            continue;
        }
        bound_children.push(bind_tree(
            child,
            results,
            domain,
            metadata,
            projections,
            context,
            guarded_absent_columns,
        )?);
    }
    Ok(if all {
        Plan::all(bound_children)
    } else {
        Plan::any(bound_children)
    })
}

fn bind_tree<'a>(
    check: &TypedCheck,
    results: &'a OperationResults<'a>,
    domain: Option<&str>,
    metadata: &crate::check::engine::TableMetadata,
    projections: &mut Vec<OperationProjection<'a>>,
    context: &mut BindingContext<'_>,
    guarded_absent_columns: &mut HashSet<String>,
) -> Result<Plan, CheckBindError> {
    if let Some(plan) = context.bound_nodes.get(&check.node_key()) {
        return Ok(plan.clone());
    }
    let plan = bind_tree_uncached(
        check,
        results,
        domain,
        metadata,
        projections,
        context,
        guarded_absent_columns,
    )?;
    context.bound_nodes.insert(check.node_key(), plan.clone());
    Ok(plan)
}

fn bind_tree_uncached<'a>(
    check: &TypedCheck,
    results: &'a OperationResults<'a>,
    domain: Option<&str>,
    metadata: &crate::check::engine::TableMetadata,
    projections: &mut Vec<OperationProjection<'a>>,
    context: &mut BindingContext<'_>,
    guarded_absent_columns: &mut HashSet<String>,
) -> Result<Plan, CheckBindError> {
    if context.physical_preflight
        && !check.is_group_rooted()
        && !check.operation_references().is_empty()
    {
        return Ok(Plan::constant_outcome(RowOutcome::Skip));
    }

    // A leaf consuming an indeterminate operation result cannot
    // decide its rows — the scan input was absent, so no truthful
    // value exists to compare, test, or project. The leaf skips,
    // exactly as if it read an absent column directly. A grouped
    // result whose key columns are absent from the target is
    // indeterminate per row the same way: the row's key tuple cannot
    // be read, so no group value exists for it. Groups are excluded:
    // their references span children that bind individually, folding
    // the skip through the Boolean algebra.
    if !matches!(
        check,
        TypedCheck::All(_) | TypedCheck::Any(_) | TypedCheck::Not(_)
    ) && check.operation_references().iter().any(|id| {
        let result = results.get(id);
        if matches!(result, Some(EvaluatedOperation::Indeterminate)) {
            return true;
        }
        let keys = result.and_then(EvaluatedOperation::grouped_keys);
        keys.is_some_and(|(key_names, source_keys)| {
            matches!(
                bind_target_keys(key_names, source_keys, domain, metadata, context.budget),
                Err(EvaluationError::UnknownColumn { .. })
            )
        })
    }) {
        return Ok(Plan::constant_outcome(RowOutcome::Skip));
    }

    match check {
        TypedCheck::All(children) => bind_boolean_group(
            true,
            children,
            results,
            domain,
            metadata,
            projections,
            context,
            guarded_absent_columns,
        ),
        TypedCheck::Any(children) => bind_boolean_group(
            false,
            children,
            results,
            domain,
            metadata,
            projections,
            context,
            guarded_absent_columns,
        ),
        TypedCheck::Not(child) => Ok(Plan::not(bind_tree(
            child,
            results,
            domain,
            metadata,
            projections,
            context,
            guarded_absent_columns,
        )?)),
        TypedCheck::MetadataCollection(leaf) if context.collection_schema.is_some() => Ok(
            bind_metadata_collection_leaf(leaf, results, context.collection_schema)?,
        ),
        TypedCheck::Comparison(leaf) => {
            bind_comparison(leaf, results, domain, metadata, context.budget, projections)
        }
        TypedCheck::Regex {
            name,
            pattern,
            target,
            fails_on_match,
        } => {
            let name = match name {
                NameRef::Column(name) => expand_column(name.clone(), domain)?,
                NameRef::Operation(id) => {
                    let result = results.get(id).ok_or_else(|| {
                        invalid(format!("operation id {id:?} is not defined before use"))
                    })?;
                    if !bind_operation_projection(
                        id,
                        result,
                        domain,
                        metadata,
                        context.budget,
                        projections,
                    )? {
                        return Err(invalid(format!(
                            "operation id {id:?} cannot feed a row regex operand"
                        ))
                        .into());
                    }
                    id.clone()
                }
            };
            Ok(Plan::regex(crate::check::regex::RegexMatch::new(
                name,
                pattern.clone(),
                *target,
                *fails_on_match,
            )))
        }
        TypedCheck::Presence { name, operator } => Ok(bind_presence(
            name,
            *operator,
            results,
            domain,
            metadata,
            context.budget,
            projections,
            &context.absent_empty_columns,
        )?),
        TypedCheck::TableCheck(check) => {
            if let Some(column) = context
                .table_outcome_columns
                .and_then(|columns| columns.get(&(check as *const _ as usize)))
            {
                return Ok(Plan::outcome_column(column.clone()));
            }
            let mut check = check.clone();
            check
                .map_names(|name| crate::core::name::expand_name(name, domain))
                .map_err(missing_column_domain)?;
            Ok(Plan::table_check(check))
        }
        TypedCheck::Membership {
            name,
            values,
            mode,
            literal,
        } => Ok(bind_membership(
            name,
            values,
            *mode,
            *literal,
            results,
            domain,
            metadata,
            projections,
            context,
        )?),
        TypedCheck::StringCheck(leaf) => Ok(bind_string_check(
            leaf,
            results,
            domain,
            metadata,
            projections,
            context,
        )?),
        TypedCheck::RowList(leaf) => Ok(bind_row_list(
            leaf,
            results,
            domain,
            metadata,
            context.budget,
            projections,
        )?),
        TypedCheck::Date(leaf) => Ok(bind_date(
            leaf,
            results,
            domain,
            metadata,
            context.budget,
            projections,
        )?),
        TypedCheck::Enumerated { name, predicate } => {
            // The series base expands in the target domain; the
            // schema-dependent suffix discovery and per-row scan stay
            // inside the engine leaf.
            Ok(Plan::enumerated(
                crate::check::enumerated_columns::EnumeratedCheck::new(
                    expand_column(name.clone(), domain)?,
                    predicate.clone(),
                ),
            ))
        }
        TypedCheck::DictionaryCheck(leaf) => {
            let mut leaf = leaf.clone();
            if let Some(id) = leaf.operation_id() {
                let text = scalar_text_operand(id, results)?;
                leaf.bind_filter(|_| Some(text.as_str()))
                    .map_err(|_| invalid("the symbolic dictionary filter did not bind"))?;
            }
            leaf.map_name(|name| expand_column(name, domain))?;
            Ok(Plan::dictionary_check(leaf))
        }
        TypedCheck::MeddraVersion(leaf) => {
            let mut leaf = leaf.clone();
            if let Some(id) = leaf.operation_id() {
                let text = scalar_text_operand(id, results)?;
                leaf.bind_version(|_| Some(text.as_str()))
                    .map_err(|_| invalid("the symbolic MedDRA version did not bind"))?;
            }
            leaf.map_names(|name| expand_column(name, domain))?;
            Ok(Plan::meddra_version(leaf))
        }
        TypedCheck::UserOutcome { name } => Ok(Plan::from_outcome(
            crate::core::name::expand_name(name.clone(), domain).map_err(|name| {
                EvaluationError::MissingAttribute {
                    reason: format!(
                        "column operand {name:?} uses the `--` domain prefix but the target carries no domain attribute"
                    ),
                }
            })?,
        )),
        _ => Err(invalid("this typed check leaf is not implemented in the binding slice").into()),
    }
}

fn metadata_collection_text_list<'a>(
    id: &str,
    results: &'a OperationResults<'_>,
) -> Result<&'a crate::operations::StringList, EvaluationError> {
    match results.get(id) {
        Some(EvaluatedOperation::TextList(list)) => Ok(list),
        Some(_) => Err(invalid(format!("operation id {id:?} is not a text list"))),
        None => Err(invalid(format!(
            "operation id {id:?} is not defined before use"
        ))),
    }
}

fn bind_metadata_collection_leaf(
    leaf: &crate::rule::ir::MetadataCollectionLeaf,
    results: &OperationResults<'_>,
    schema: Option<&Schema>,
) -> Result<Plan, EvaluationError> {
    let right = metadata_collection_text_list(&leaf.right, results)?;
    let fails = match &leaf.left {
        Some(id) => crate::check::table_checks::collection_fails(
            &leaf.operator,
            metadata_collection_text_list(id, results)?
                .values()
                .iter()
                .map(String::as_str),
            right.values(),
        ),
        None => {
            let Some(schema) = schema else {
                return Err(invalid(
                    "a variable_name collection leaf requires the target dataset schema",
                ));
            };
            crate::check::table_checks::collection_fails(
                &leaf.operator,
                schema.fields().iter().map(|field| field.name().as_str()),
                right.values(),
            )
        }
    };
    Ok(Plan::constant_outcome(if fails {
        RowOutcome::Fail
    } else {
        RowOutcome::Pass
    }))
}

/// Binds a whole-schema collection check into one executable [`Plan`].
///
/// This is the schema-list shape of a `Variable Metadata Check`: every
/// leaf is constant for one submitted schema, so the recursive binding
/// resolves each comparison immediately and broadcasts only `Fail` or
/// `Pass` to the caller's single logical row. `schema` is the original
/// dataset schema — not the variable-metadata projection — so a
/// `variable_name` left operand reads the submitted field names in
/// order, duplicates included.
pub(crate) fn bind_metadata_collection_check(
    check: &TypedCheck,
    results: &OperationResults<'_>,
    schema: Option<&Schema>,
) -> Result<Plan, EvaluationError> {
    fn walk(
        check: &TypedCheck,
        results: &OperationResults<'_>,
        schema: Option<&Schema>,
        memo: &mut HashMap<(u8, *const ()), Plan>,
    ) -> Result<Plan, EvaluationError> {
        if let Some(plan) = memo.get(&check.node_key()) {
            return Ok(plan.clone());
        }
        let plan = (|| match check {
            TypedCheck::All(children) => Ok(Plan::all(
                children
                    .iter()
                    .map(|child| walk(child, results, schema, memo))
                    .collect::<Result<Vec<_>, _>>()?,
            )),
            TypedCheck::Any(children) => Ok(Plan::any(
                children
                    .iter()
                    .map(|child| walk(child, results, schema, memo))
                    .collect::<Result<Vec<_>, _>>()?,
            )),
            TypedCheck::Not(child) => Ok(Plan::not(walk(child, results, schema, memo)?)),
            TypedCheck::MetadataCollection(leaf) => {
                bind_metadata_collection_leaf(leaf, results, schema)
            }
            _ => Err(invalid(
                "a metadata collection check cannot contain non-collection leaves",
            )),
        })()?;
        memo.insert(check.node_key(), plan.clone());
        Ok(plan)
    }

    walk(check, results, schema, &mut HashMap::new())
}

/// Binds a typed check tree into one executable [`Plan`].
///
/// Binding is whole-tree rather than leaf-at-a-time so every `$id`
/// reference resolves against the same evaluated operation results.
/// The validator is the semantic authority; missing or ill-grained
/// references are defensive definition errors here.
pub(crate) fn bind_check<'a>(
    check: &TypedCheck,
    results: &'a OperationResults<'a>,
    domain: Option<&str>,
    metadata: &crate::check::engine::TableMetadata,
    budget: &Budget,
) -> Result<BoundCheck<'a>, CheckBindError> {
    bind_check_inner(
        check, results, domain, metadata, budget, None, None, false, None,
    )
}

/// [`bind_check`] with selected whole-table leaves replaced by
/// precomputed outcome columns. The match pipeline uses this after it
/// evaluates those leaves on their original source tables.
pub(crate) fn bind_check_with_table_outcomes<'a>(
    check: &TypedCheck,
    results: &'a OperationResults<'a>,
    domain: Option<&str>,
    metadata: &crate::check::engine::TableMetadata,
    budget: &Budget,
    table_outcome_columns: &TableOutcomeColumns,
    absent_empty_columns: Option<&HashSet<String>>,
) -> Result<BoundCheck<'a>, CheckBindError> {
    bind_check_inner(
        check,
        results,
        domain,
        metadata,
        budget,
        Some(table_outcome_columns),
        absent_empty_columns,
        false,
        None,
    )
}

/// [`bind_check`] with the definitively-absent column set of the
/// SUPP pivot: `empty`/`non_empty` presence leaves on one of these
/// names fold to the emptiness fact instead of the generic
/// missing-column skip. The driver guarantees every name in the set
/// is absent from the evaluation schema.
pub(crate) fn bind_check_with_absent_empty<'a>(
    check: &TypedCheck,
    results: &'a OperationResults<'a>,
    domain: Option<&str>,
    metadata: &crate::check::engine::TableMetadata,
    budget: &Budget,
    absent_empty_columns: &HashSet<String>,
) -> Result<BoundCheck<'a>, CheckBindError> {
    bind_check_inner(
        check,
        results,
        domain,
        metadata,
        budget,
        None,
        Some(absent_empty_columns),
        false,
        None,
    )
}

/// Binds only the physical-column portion of a check tree for
/// evaluator preflight. Leaves depending on operation results bind as
/// inert skips here and are bound for real after operations evaluate;
/// the caller supplies empty results precisely because this binding
/// must not manufacture operation values.
pub(crate) fn bind_physical_check<'a>(
    check: &TypedCheck,
    results: &'a OperationResults<'a>,
    domain: Option<&str>,
    metadata: &crate::check::engine::TableMetadata,
    budget: &Budget,
    absent_empty_columns: Option<&HashSet<String>>,
) -> Result<BoundCheck<'a>, CheckBindError> {
    bind_check_inner(
        check,
        results,
        domain,
        metadata,
        budget,
        None,
        absent_empty_columns,
        true,
        None,
    )
}

/// Binds a Variable Metadata Check against the projected metadata table
/// while giving whole-schema collection leaves the target entry's original
/// schema. The projection scan still consumes only projected rows; a
/// collection leaf broadcasts its constant schema verdict across them.
pub(crate) fn bind_variable_metadata_check<'a>(
    check: &TypedCheck,
    results: &'a OperationResults<'a>,
    metadata: &crate::check::engine::TableMetadata,
    schema: Option<&Schema>,
    budget: &Budget,
) -> Result<BoundCheck<'a>, CheckBindError> {
    bind_check_inner(
        check, results, None, metadata, budget, None, None, false, schema,
    )
}

fn bind_check_inner<'a>(
    check: &TypedCheck,
    results: &'a OperationResults<'a>,
    domain: Option<&str>,
    metadata: &crate::check::engine::TableMetadata,
    budget: &Budget,
    table_outcome_columns: Option<&TableOutcomeColumns>,
    absent_empty_columns: Option<&HashSet<String>>,
    physical_preflight: bool,
    collection_schema: Option<&Schema>,
) -> Result<BoundCheck<'a>, CheckBindError> {
    let mut projections = Vec::new();
    let mut context = BindingContext::new(budget);
    context.physical_preflight = physical_preflight;
    context.table_outcome_columns = table_outcome_columns;
    context.collection_schema = collection_schema;
    if let Some(absent_empty_columns) = absent_empty_columns {
        context.absent_empty_columns = absent_empty_columns.clone();
    }
    let mut guarded_absent_columns = HashSet::new();
    let plan = bind_tree(
        check,
        results,
        domain,
        metadata,
        &mut projections,
        &mut context,
        &mut guarded_absent_columns,
    )?
    .with_meddra_applicability();

    // Reachability rewriting records the group-local guards while
    // binding. Output projection additionally treats any `not_exists`
    // leaf naming an absent column as evidence that the absence is an
    // expected input condition — the contract nested-group absence
    // guards need.
    collect_direct_absence_guards(check, domain, metadata, &mut guarded_absent_columns);
    Ok(BoundCheck {
        plan,
        projections,
        guarded_absent_columns,
    })
}

/// Adds every absent column named by a `not_exists` presence leaf.
/// Reachability rewriting already records the stricter group-local
/// guards (`exists` under `all`, `not_exists` under `any`) while
/// binding. Output projection uses the wider schema-intent evidence:
/// any `not_exists` leaf makes the column's absence an expected input
/// condition rather than an output-resolution error, even when the
/// leaf sits inside a nested `all` group. The walk
/// deliberately traverses `not` as well; this is absence tolerance
/// for reporting, not a verdict-rewriting rule.
fn collect_direct_absence_guards(
    check: &TypedCheck,
    domain: Option<&str>,
    metadata: &crate::check::engine::TableMetadata,
    guarded: &mut HashSet<String>,
) {
    for leaf in check.leaves() {
        if let TypedCheck::Presence {
            name: NameRef::Column(name),
            operator: crate::check::presence::PresenceOperator::NotExists,
        } = leaf
            && let Ok(expanded) = expand_column(name.clone(), domain)
            && !metadata.name_to_index.contains_key(&expanded)
        {
            guarded.insert(expanded);
        }
    }
}

#[cfg(test)]
#[path = "binding_tests.rs"]
mod tests;
