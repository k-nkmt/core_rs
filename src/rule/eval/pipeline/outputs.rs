use super::*;
use arrow_array::{Decimal128Array, Float32Array, Float64Array};

/// Resolves the declared `Output Variables` against the evaluated
/// results and the target schema. `$id` outputs project beside rows
/// through the same mechanism the check binding uses — scalar
/// broadcasts and grouped per-key joins land in the projected batch
/// as ordinary columns — while whole-table lists share one `Arc`
/// across findings. Real columns expand their `--` prefix in the
/// target domain and accept the record-sensitivity output types.
pub(super) fn output_diagnostic(message: String) -> RuleDiagnostic {
    RuleDiagnostic {
        code: "invalid_output",
        message,
        path: Some("Outcome.Output Variables".to_string()),
        line: None,
        column: None,
    }
}

/// Copies every whole-table list output into one shared `Arc` per
/// `$id` — the scan borrows these, so they are built before output
/// resolution and never mutated afterwards.
pub(super) fn prepare_output_lists(
    output_names: &[String],
    results: &OperationResults<'_>,
    budget: &Budget,
) -> Result<HashMap<String, Arc<crate::operations::StringList>>, RuleDiagnostic> {
    let mut lists = HashMap::new();
    for name in output_names {
        if !name.starts_with('$') || lists.contains_key(name) {
            continue;
        }
        let values = match results.get(name) {
            Some(EvaluatedOperation::Distinct(crate::operations::TypedDistinctValues::Text(
                values,
            ))) => values.values(),
            Some(EvaluatedOperation::TextList(list)) => list.values(),
            // A numeric distinct result has no text list projection —
            // resolution reports it in declaration order below.
            _ => continue,
        };
        let shared = crate::operations::StringList::copy(values.iter().map(String::as_str), budget)
            .and_then(|list| list.into_shared())
            .map_err(|error| output_diagnostic(error.to_string()))?;
        lists.insert(name.clone(), shared);
    }
    Ok(lists)
}

pub(super) fn validate_physical_outputs<'a>(
    rule: &TypedRule,
    physical_results: &'a OperationResults<'a>,
    bound: &mut BoundCheck<'a>,
    domain: Option<&str>,
    metadata: &crate::check::engine::TableMetadata,
    lists: &'a HashMap<String, Arc<crate::operations::StringList>>,
    budget: &Budget,
) -> Result<(), RuleDiagnostic> {
    let physical_names: Vec<_> = rule
        .output_variables
        .iter()
        .filter(|name| name.as_str() != "dataset_name" && !name.starts_with('$'))
        .cloned()
        .collect();
    resolve_outputs(
        &physical_names,
        physical_results,
        bound,
        metadata.name_to_index.len(),
        domain,
        metadata,
        lists,
        false,
        true,
        None,
        budget,
    )
    .map(|_| ())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_outputs<'a>(
    output_names: &[String],
    results: &'a OperationResults<'a>,
    bound: &mut BoundCheck<'a>,
    base_columns: usize,
    domain: Option<&str>,
    metadata: &crate::check::engine::TableMetadata,
    lists: &'a HashMap<String, Arc<crate::operations::StringList>>,
    scalar_as_dataset_output: bool,
    missing_output_sentinel: bool,
    relrec_wildcard: Option<(&str, &str)>,
    budget: &Budget,
) -> Result<(Vec<String>, Vec<ResolvedOutput<'a>>), RuleDiagnostic> {
    let mut resolved_names = Vec::with_capacity(output_names.len());
    let mut outputs = Vec::with_capacity(output_names.len());
    let mut seen_physical_columns = HashSet::new();
    for name in output_names {
        if name.starts_with('$') {
            let result = results.get(name).ok_or_else(|| {
                output_diagnostic(format!(
                    "output variable {name:?} is not a defined operation"
                ))
            })?;
            // A grouped result whose key columns are absent from the
            // target cannot key any row: no per-row value exists, so
            // the finding reports the shared absence sentinel exactly
            // like an indeterminate result.
            let grouped_keys = result.grouped_keys();
            if grouped_keys.is_some_and(|(key_names, source_keys)| {
                matches!(
                    crate::rule::eval::binding::bind_target_keys(
                        key_names,
                        source_keys,
                        domain,
                        metadata,
                        budget,
                    ),
                    Err(EvaluationError::UnknownColumn { .. })
                )
            }) {
                resolved_names.push(name.clone());
                outputs.push(ResolvedOutput::Text(Some(
                    crate::rule::term_columns::ABSENT_COLUMN_TEXT,
                )));
                continue;
            }
            match result {
                EvaluatedOperation::Scalar(scalar) if scalar_as_dataset_output => {
                    resolved_names.push(name.clone());
                    outputs.push(ResolvedOutput::Scalar {
                        value: scalar.value(),
                        source_dataset_id: None,
                    });
                }
                EvaluatedOperation::Scalar(_)
                | EvaluatedOperation::GroupedCount(_)
                | EvaluatedOperation::GroupedExtrema(_)
                | EvaluatedOperation::Dy { .. }
                | EvaluatedOperation::KeyedInt64(_)
                | EvaluatedOperation::RowMapped(_)
                | EvaluatedOperation::RowDictionary { .. } => {
                    if !bound
                        .project_output(name, results, domain, metadata, budget)
                        .map_err(|error| output_diagnostic(error.to_string()))?
                    {
                        return Err(output_diagnostic(format!(
                            "output variable {name:?} cannot project beside rows"
                        )));
                    }
                    let position = bound
                        .projection_position(name)
                        .expect("a registered projection is present");
                    resolved_names.push(name.clone());
                    outputs.push(ResolvedOutput::Column(base_columns + position));
                }
                EvaluatedOperation::RowSplit(_) => {
                    // The projected `List<Utf8>` cell copies members
                    // in row order through the existing list-output
                    // machinery; an outer null stays `Null`.
                    if !bound
                        .project_output(name, results, domain, metadata, budget)
                        .map_err(|error| output_diagnostic(error.to_string()))?
                    {
                        return Err(output_diagnostic(format!(
                            "output variable {name:?} cannot project beside rows"
                        )));
                    }
                    let position = bound
                        .projection_position(name)
                        .expect("a registered projection is present");
                    resolved_names.push(name.clone());
                    outputs.push(ResolvedOutput::ColumnStringList(base_columns + position));
                }
                EvaluatedOperation::Distinct(crate::operations::TypedDistinctValues::Text(_))
                | EvaluatedOperation::TextList(_) => {
                    resolved_names.push(name.clone());
                    outputs.push(ResolvedOutput::StringList(
                        lists.get(name).expect("list outputs are prepared above"),
                    ));
                }
                EvaluatedOperation::Distinct(crate::operations::TypedDistinctValues::Numeric(
                    members,
                )) => {
                    resolved_names.push(name.clone());
                    outputs.push(ResolvedOutput::NumericList {
                        members,
                        source_dataset_id: None,
                    });
                }
                EvaluatedOperation::GroupedNumericDistinct {
                    grouped, data_type, ..
                } => {
                    let (_, keys) = crate::rule::eval::binding::bind_target_keys(
                        grouped.key_names(),
                        grouped.source_keys(),
                        domain,
                        metadata,
                        budget,
                    )
                    .map_err(|error| output_diagnostic(error.to_string()))?;
                    resolved_names.push(name.clone());
                    outputs.push(ResolvedOutput::GroupedNumericList {
                        keys: Arc::new(keys),
                        groups: grouped.values(),
                        element_type: data_type,
                    });
                }
                EvaluatedOperation::RowList { key, values } => {
                    let Some(&index) = metadata.name_to_index.get(key) else {
                        return Err(output_diagnostic(format!(
                            "output variable {name:?} keys on column {key:?}, which is not \
                             present in the dataset"
                        )));
                    };
                    resolved_names.push(name.clone());
                    outputs.push(ResolvedOutput::RowStringList(index, values.as_ref()));
                }
                // An indeterminate result has no truthful value to
                // project: the finding reports the shared absence
                // sentinel, like a column absent from the schema.
                EvaluatedOperation::Indeterminate => {
                    resolved_names.push(name.clone());
                    outputs.push(ResolvedOutput::Text(Some(
                        crate::rule::term_columns::ABSENT_COLUMN_TEXT,
                    )));
                }
                EvaluatedOperation::GroupedDistinct(grouped) => {
                    let (_, keys) = crate::rule::eval::binding::bind_target_keys(
                        grouped.key_names(),
                        grouped.source_keys(),
                        domain,
                        metadata,
                        budget,
                    )
                    .map_err(|error| output_diagnostic(error.to_string()))?;
                    resolved_names.push(name.clone());
                    outputs.push(ResolvedOutput::GroupedStringList(
                        Arc::new(keys),
                        grouped.values(),
                    ));
                }
            }
            continue;
        }
        let lookup_name = relrec_wildcard
            .and_then(|(placeholder, counterpart)| {
                substitute_relrec_wildcard(name, placeholder, counterpart)
            })
            .unwrap_or_else(|| name.clone());
        let resolved = crate::core::name::expand_name(lookup_name, domain).map_err(|_| {
            output_diagnostic(format!(
                "output variable {name:?} uses the `--` domain prefix but the dataset carries \
                 no domain attribute"
            ))
        })?;
        let display_name = if relrec_wildcard.is_some_and(|(placeholder, counterpart)| {
            substitute_relrec_wildcard(name, placeholder, counterpart).is_some()
        }) {
            name.clone()
        } else {
            resolved.clone()
        };
        let Some(&index) = metadata.name_to_index.get(&resolved) else {
            if missing_output_sentinel || bound.guarded_absent_columns().contains(&resolved) {
                resolved_names.push(display_name);
                outputs.push(ResolvedOutput::Text(Some(
                    crate::rule::term_columns::ABSENT_COLUMN_TEXT,
                )));
                continue;
            }
            return Err(output_diagnostic(format!(
                "output variable {resolved:?} is not present in the dataset"
            )));
        };
        if !seen_physical_columns.insert(index) {
            return Err(output_diagnostic(format!(
                "output variable {name:?} resolves to duplicate column {resolved:?}"
            )));
        }
        let data_type = &metadata.field_types[index];
        let accepted = matches!(data_type, DataType::Utf8 | DataType::LargeUtf8)
            || is_record_numeric_output(data_type);
        if !accepted {
            return Err(output_diagnostic(format!(
                "output variable {resolved:?} has unsupported type {data_type:?}"
            )));
        }
        resolved_names.push(display_name);
        outputs.push(ResolvedOutput::Column(index));
    }
    Ok((resolved_names, outputs))
}

/// Grows a working vector by one element's real capacity when it is
/// full, reserving before allocation — the working-memory counterpart
/// of the result-buffer growth helper.
pub(super) fn grow_working_vec<T>(
    items: &mut Vec<T>,
    permit: &mut WorkingPermit,
) -> Result<(), EvaluationError> {
    if items.len() < items.capacity() {
        return Ok(());
    }
    let new_capacity = items.capacity().saturating_mul(2).max(4);
    let additional = (new_capacity - items.capacity())
        .checked_mul(size_of::<T>())
        .filter(|bytes| *bytes <= isize::MAX as usize)
        .ok_or_else(crate::check::table_checks::capacity)?;
    permit.grow(additional)?;
    items
        .try_reserve_exact(new_capacity - items.capacity())
        .map_err(|_| crate::check::table_checks::capacity())
}

/// The key column values of the grouped-only evaluation batch. Text
/// cells borrow the target batches while groups are deduplicated; the
/// owned Arrow array copies them once when the batch is built.
pub(super) enum GroupBatchColumn<'a> {
    Text {
        values: Vec<Option<&'a str>>,
        large: bool,
        text_bytes: usize,
    },
    Int64(Vec<Option<i64>>),
    Float32(Vec<Option<f32>>),
    Float64(Vec<Option<f64>>),
    Decimal128 {
        values: Vec<Option<i128>>,
        precision: u8,
        scale: i8,
    },
}

impl GroupBatchColumn<'_> {
    fn len(&self) -> usize {
        match self {
            Self::Text { values, .. } => values.len(),
            Self::Int64(values) => values.len(),
            Self::Float32(values) => values.len(),
            Self::Float64(values) => values.len(),
            Self::Decimal128 { values, .. } => values.len(),
        }
    }
}

/// Builds the grouped-only evaluation input: one row per distinct
/// real target key tuple, in first-observed order. The batch carries
/// only key columns. This is not synthetic row data — every key cell
/// is copied from a row that actually occurs — and the grouped-only
/// tree is statically guaranteed not to read any non-key row column.
/// Cross-batch keys are deduplicated through the same typed
/// `GroupKeyPart` equality the grouped operations use, including
/// null distinct from empty text.
pub(super) fn grouped_key_batch<'a>(
    target_batches: &'a [RecordBatch],
    metadata: &crate::check::engine::TableMetadata,
    key_names: &[String],
    domain: Option<&str>,
    budget: &Budget,
) -> Result<(RecordBatch, WorkingPermit), EvaluationError> {
    use crate::check::table_checks::{checked_add, checked_mul, reserve_map_insert};
    use crate::operations::GroupKeyPart;

    let mut expanded = Vec::with_capacity(key_names.len());
    for name in key_names {
        expanded.push(crate::core::name::expand_name(name.clone(), domain).map_err(|name| {
            EvaluationError::InvalidDefinition {
                reason: format!(
                    "grouping column {name:?} uses the `--` domain prefix but the target carries no domain"
                ),
            }
        })?);
    }
    let refs: Vec<&str> = expanded.iter().map(String::as_str).collect();
    let groups = crate::operations::GroupColumns::bind(metadata, &refs, budget)?;

    let mut scan_permit = budget.reserve_working(checked_mul(
        expanded.len(),
        size_of::<GroupBatchColumn<'_>>(),
    )?)?;
    let mut columns = Vec::with_capacity(expanded.len());
    for name in &expanded {
        let index = metadata
            .name_to_index
            .get(name)
            .copied()
            .ok_or_else(|| EvaluationError::UnknownColumn { name: name.clone() })?;
        columns.push(match &metadata.field_types[index] {
            DataType::Utf8 => GroupBatchColumn::Text {
                values: Vec::new(),
                large: false,
                text_bytes: 0,
            },
            DataType::LargeUtf8 => GroupBatchColumn::Text {
                values: Vec::new(),
                large: true,
                text_bytes: 0,
            },
            DataType::Int64 => GroupBatchColumn::Int64(Vec::new()),
            DataType::Float32 => GroupBatchColumn::Float32(Vec::new()),
            DataType::Float64 => GroupBatchColumn::Float64(Vec::new()),
            DataType::Decimal128(precision, scale)
                if crate::core::decimal::supported_decimal128(&metadata.field_types[index]) =>
            {
                GroupBatchColumn::Decimal128 {
                    values: Vec::new(),
                    precision: *precision,
                    scale: *scale,
                }
            }
            other => {
                return Err(EvaluationError::IncompatibleTypes {
                    reason: format!("group key column {name:?} declares unsupported type {other}"),
                });
            }
        });
    }

    let mut seen: HashMap<Box<[GroupKeyPart<'a>]>, ()> = HashMap::new();
    let mut insert_error = None;
    for batch in target_batches {
        groups.visit(batch, budget, |key| {
            if insert_error.is_some() || seen.contains_key(key) {
                return;
            }
            let prepared = (|| {
                scan_permit.grow(checked_mul(key.len(), size_of::<GroupKeyPart<'a>>())?)?;
                reserve_map_insert(&mut seen, &mut scan_permit)?;
                for column in &mut columns {
                    match column {
                        GroupBatchColumn::Text { values, .. } => {
                            grow_working_vec(values, &mut scan_permit)?;
                        }
                        GroupBatchColumn::Int64(values) => {
                            grow_working_vec(values, &mut scan_permit)?;
                        }
                        GroupBatchColumn::Float32(values) => {
                            grow_working_vec(values, &mut scan_permit)?;
                        }
                        GroupBatchColumn::Float64(values) => {
                            grow_working_vec(values, &mut scan_permit)?;
                        }
                        GroupBatchColumn::Decimal128 { values, .. } => {
                            grow_working_vec(values, &mut scan_permit)?;
                        }
                    }
                }
                Ok::<(), EvaluationError>(())
            })();
            if let Err(error) = prepared {
                insert_error = Some(error);
                return;
            }
            seen.insert(key.to_vec().into_boxed_slice(), ());
            for (part, column) in key.iter().zip(&mut columns) {
                match (part, column) {
                    (
                        GroupKeyPart::Text(text),
                        GroupBatchColumn::Text {
                            values, text_bytes, ..
                        },
                    ) => {
                        values.push(Some(*text));
                        *text_bytes += text.len();
                    }
                    (GroupKeyPart::Null, GroupBatchColumn::Text { values, .. }) => {
                        values.push(None);
                    }
                    (GroupKeyPart::Int64(value), GroupBatchColumn::Int64(values)) => {
                        values.push(Some(*value));
                    }
                    (GroupKeyPart::Null, GroupBatchColumn::Int64(values)) => values.push(None),
                    (GroupKeyPart::Float32(value), GroupBatchColumn::Float32(values)) => {
                        values.push(Some(*value));
                    }
                    (GroupKeyPart::Null, GroupBatchColumn::Float32(values)) => values.push(None),
                    (GroupKeyPart::Float64(value), GroupBatchColumn::Float64(values)) => {
                        values.push(Some(*value));
                    }
                    (GroupKeyPart::Null, GroupBatchColumn::Float64(values)) => values.push(None),
                    (
                        GroupKeyPart::Decimal128(coefficient, _),
                        GroupBatchColumn::Decimal128 { values, .. },
                    ) => {
                        values.push(Some(*coefficient));
                    }
                    (GroupKeyPart::Null, GroupBatchColumn::Decimal128 { values, .. }) => {
                        values.push(None);
                    }
                    _ => unreachable!("GroupColumns binds keys against their declared types"),
                }
            }
        })?;
        if let Some(error) = insert_error.take() {
            return Err(error);
        }
    }

    let rows = columns.first().map_or(0, GroupBatchColumn::len);
    let mut bytes = size_of::<RecordBatch>()
        + size_of::<arrow_schema::Schema>()
        + checked_mul(
            expanded.len(),
            size_of::<ArrayRef>() + size_of::<arrow_schema::FieldRef>(),
        )?;
    for column in &columns {
        bytes = checked_add(
            bytes,
            match column {
                GroupBatchColumn::Text {
                    large: false,
                    text_bytes,
                    ..
                } => {
                    checked_add(*text_bytes, checked_mul(rows + 1, size_of::<i32>())?)?
                        + rows.div_ceil(8)
                        + size_of::<StringArray>()
                        + 3 * size_of::<Buffer>()
                }
                GroupBatchColumn::Text {
                    large: true,
                    text_bytes,
                    ..
                } => {
                    checked_add(*text_bytes, checked_mul(rows + 1, size_of::<i64>())?)?
                        + rows.div_ceil(8)
                        + size_of::<LargeStringArray>()
                        + 3 * size_of::<Buffer>()
                }
                GroupBatchColumn::Int64(_) => {
                    checked_mul(rows, size_of::<i64>())?
                        + rows.div_ceil(8)
                        + size_of::<Int64Array>()
                        + 3 * size_of::<Buffer>()
                }
                GroupBatchColumn::Float32(_) => {
                    checked_mul(rows, size_of::<f32>())?
                        + rows.div_ceil(8)
                        + size_of::<Float32Array>()
                        + 3 * size_of::<Buffer>()
                }
                GroupBatchColumn::Float64(_) => {
                    checked_mul(rows, size_of::<f64>())?
                        + rows.div_ceil(8)
                        + size_of::<Float64Array>()
                        + 3 * size_of::<Buffer>()
                }
                GroupBatchColumn::Decimal128 { .. } => {
                    checked_mul(rows, size_of::<i128>())?
                        + rows.div_ceil(8)
                        + size_of::<Decimal128Array>()
                        + 3 * size_of::<Buffer>()
                }
            },
        )?;
    }
    let batch_permit = budget.reserve_working(bytes)?;

    let mut fields = Vec::with_capacity(expanded.len());
    let mut arrays: Vec<ArrayRef> = Vec::with_capacity(expanded.len());
    for (name, column) in expanded.iter().zip(columns) {
        match column {
            GroupBatchColumn::Text {
                values,
                large: false,
                ..
            } => {
                fields.push(Arc::new(arrow_schema::Field::new(
                    name,
                    DataType::Utf8,
                    true,
                )));
                arrays.push(Arc::new(StringArray::from(values)) as ArrayRef);
            }
            GroupBatchColumn::Text {
                values,
                large: true,
                ..
            } => {
                fields.push(Arc::new(arrow_schema::Field::new(
                    name,
                    DataType::LargeUtf8,
                    true,
                )));
                arrays.push(Arc::new(LargeStringArray::from(values)) as ArrayRef);
            }
            GroupBatchColumn::Int64(values) => {
                fields.push(Arc::new(arrow_schema::Field::new(
                    name,
                    DataType::Int64,
                    true,
                )));
                arrays.push(Arc::new(Int64Array::from(values)) as ArrayRef);
            }
            GroupBatchColumn::Float32(values) => {
                fields.push(Arc::new(arrow_schema::Field::new(
                    name,
                    DataType::Float32,
                    true,
                )));
                arrays.push(Arc::new(Float32Array::from(values)) as ArrayRef);
            }
            GroupBatchColumn::Float64(values) => {
                fields.push(Arc::new(arrow_schema::Field::new(
                    name,
                    DataType::Float64,
                    true,
                )));
                arrays.push(Arc::new(Float64Array::from(values)) as ArrayRef);
            }
            GroupBatchColumn::Decimal128 {
                values,
                precision,
                scale,
            } => {
                let data_type = DataType::Decimal128(precision, scale);
                fields.push(Arc::new(arrow_schema::Field::new(name, data_type, true)));
                let array = Decimal128Array::from(values)
                    .with_precision_and_scale(precision, scale)
                    .map_err(|error| EvaluationError::Backend {
                        reason: error.to_string(),
                    })?;
                arrays.push(Arc::new(array) as ArrayRef);
            }
        }
    }
    let batch = RecordBatch::try_new(Arc::new(arrow_schema::Schema::new(fields)), arrays).map_err(
        |error| EvaluationError::Backend {
            reason: error.to_string(),
        },
    )?;
    drop(seen);
    drop(scan_permit);
    Ok((batch, batch_permit))
}

/// Evaluates the grouped-only grain under `Sensitivity: Dataset`.
/// The ordinary bound plan runs unchanged over one row per real
/// target group; scalar broadcasts and constant folds use the same
/// engine semantics as every other grain. A group verdict is not a
/// row verdict, so the Dataset finding carries no failing row
/// origins even though row-based outputs still project the whole
/// target table.
#[allow(clippy::too_many_arguments)]
pub(super) fn evaluate_grouped_only_dataset<'a>(
    rule: &TypedRule,
    results: &OperationResults<'a>,
    bound: BoundCheck<'a>,
    target_batches: &[RecordBatch],
    target_entry: &crate::DatasetEntry<'a>,
    entries: &[crate::DatasetEntry<'a>],
    target_metadata: &crate::check::engine::TableMetadata,
    references: &crate::reference::define_xml::ReferenceData,
    budget: &Budget,
) -> RuleReport {
    let dataset_id = target_entry.id();
    let rule_id = rule.id.clone();
    let signatures: HashMap<&str, Signature> = rule
        .operations
        .iter()
        .map(|operation| (operation.id.as_str(), operation.signature()))
        .collect();
    let grouped = grouped_collection_references(&rule.check, &signatures);
    let Some(keys) = shared_grouped_collection_keys(rule, &grouped) else {
        let error = EvaluationError::InvalidDefinition {
            reason: "grouped-only evaluation requires one shared collection key layout".to_string(),
        };
        let (status, diagnostic) = failure_diagnostic(&error);
        return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
    };
    let (batch, _batch_permit) = match grouped_key_batch(
        target_batches,
        target_metadata,
        &keys,
        target_entry.domain(),
        budget,
    ) {
        Ok(batch) => batch,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
        }
    };
    let projected = match bound.project_batch(&batch, budget) {
        Ok(projected) => projected,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
        }
    };
    let batches = vec![projected.batch().clone()];
    let metadata = match validate_table(&batches) {
        Ok(metadata) => metadata,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
        }
    };
    let (mut saw_fail, mut saw_rows, mut saw_skip) = (false, false, false);
    let scan = crate::check::engine::evaluate_table_with_references(
        bound.plan(),
        &batches,
        &metadata,
        references,
        budget,
        &mut |_context, tags| {
            saw_rows = true;
            for tag in tags {
                match tag? {
                    crate::core::outcome::RowOutcome::Fail => saw_fail = true,
                    crate::core::outcome::RowOutcome::Skip => saw_skip = true,
                    crate::core::outcome::RowOutcome::Pass => (),
                }
            }
            Ok(())
        },
    );
    if let Err(failure) = scan {
        return RuleReport::failure(
            dataset_id,
            rule_id,
            status_of(failure.error()),
            engine_diagnostic(&failure),
        );
    }
    let outcome = crate::rule::aggregate_outcome(saw_fail, saw_rows, saw_skip);
    if !saw_fail {
        return RuleReport {
            rule_metadata: crate::RuleMetadata::default(),
            rule_id,
            dataset_id: dataset_id.to_string(),
            status: ExecutionStatus::Succeeded,
            outcome: Some(outcome),
            diagnostic: (outcome == crate::CheckOutcome::Skip)
                .then(|| crate::rule::skip_diagnostic(saw_rows)),
            findings: crate::rule::Findings::Dataset(None),
            result_permit: None,
            matched_dataset_id: None,
        };
    }
    let permit = match budget.reserve_result_owned(0) {
        Ok(permit) => permit,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
        }
    };
    match build_dataset_finding(
        rule,
        results,
        target_batches,
        target_entry,
        entries,
        target_metadata,
        None,
        bound.guarded_absent_columns(),
        budget,
        Vec::new(),
        permit,
    ) {
        Ok((finding, permit)) => RuleReport {
            rule_metadata: crate::RuleMetadata::default(),
            rule_id,
            dataset_id: dataset_id.to_string(),
            status: ExecutionStatus::Succeeded,
            outcome: Some(crate::CheckOutcome::Fail),
            diagnostic: None,
            findings: crate::rule::Findings::Dataset(Some(finding)),
            result_permit: Some(permit),
            matched_dataset_id: None,
        },
        Err((status, diagnostic)) => RuleReport::failure(dataset_id, rule_id, status, diagnostic),
    }
}

/// Evaluates a row-scan check tree under `Sensitivity: Dataset`:
/// the scan keeps only the failing row origins, and the output
/// projection resolves only once a violation is certain — deferred,
/// so no output problem ever surfaces for a passing scan.
#[allow(clippy::too_many_arguments)]
pub(super) fn evaluate_row_scan_dataset<'a>(
    rule: &TypedRule,
    results: &OperationResults<'a>,
    plan: &crate::check::plan::Plan,
    guarded_absent_columns: &HashSet<String>,
    projected_batches: &[RecordBatch],
    projected_metadata: &crate::check::engine::TableMetadata,
    target_batches: &[RecordBatch],
    target_entry: &crate::DatasetEntry<'a>,
    entries: &[crate::DatasetEntry<'a>],
    target_metadata: &crate::check::engine::TableMetadata,
    references: &crate::reference::define_xml::ReferenceData,
    budget: &Budget,
) -> RuleReport {
    let dataset_id = target_entry.id();
    let rule_id = rule.id.clone();
    let mut collector = match crate::rule::DatasetCollector::new(budget) {
        Ok(collector) => collector,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
        }
    };
    let result = crate::check::engine::evaluate_table_with_references(
        plan,
        projected_batches,
        projected_metadata,
        references,
        budget,
        &mut |context, tags| collector.on_span(context, tags),
    );
    if let Err(failure) = result {
        return RuleReport::failure(
            dataset_id,
            rule_id,
            status_of(failure.error()),
            engine_diagnostic(&failure),
        );
    }
    let saw_fail = !collector.failing_rows.is_empty();
    let outcome = crate::rule::aggregate_outcome(saw_fail, collector.saw_rows, collector.saw_skip);
    if !saw_fail {
        return RuleReport {
            rule_metadata: crate::RuleMetadata::default(),
            rule_id,
            dataset_id: dataset_id.to_string(),
            status: ExecutionStatus::Succeeded,
            outcome: Some(outcome),
            diagnostic: (outcome == crate::CheckOutcome::Skip)
                .then(|| crate::rule::skip_diagnostic(collector.saw_rows)),
            findings: crate::rule::Findings::Dataset(None),
            result_permit: None,
            matched_dataset_id: None,
        };
    }
    let crate::rule::DatasetCollector {
        permit,
        failing_rows,
        ..
    } = collector;
    match build_dataset_finding(
        rule,
        results,
        target_batches,
        target_entry,
        entries,
        target_metadata,
        Some((projected_batches, projected_metadata)),
        guarded_absent_columns,
        budget,
        failing_rows,
        permit,
    ) {
        Ok((finding, permit)) => RuleReport {
            rule_metadata: crate::RuleMetadata::default(),
            rule_id,
            dataset_id: dataset_id.to_string(),
            status: ExecutionStatus::Succeeded,
            outcome: Some(crate::CheckOutcome::Fail),
            diagnostic: None,
            findings: crate::rule::Findings::Dataset(Some(finding)),
            result_permit: Some(permit),
            matched_dataset_id: None,
        },
        Err((status, diagnostic)) => RuleReport::failure(dataset_id, rule_id, status, diagnostic),
    }
}

/// The single dataset supplying rows to a scalar operation or any of
/// its dependencies — `None` when the result reads no table source or
/// when multiple distinct sources contribute, so a two-table set
/// combination is not attributed to either side.
pub(super) fn scalar_source_dataset_id<'a>(
    id: &str,
    operations: &[crate::rule::ir::TypedOperation],
    target_entry: &crate::DatasetEntry<'a>,
    entries: &[crate::DatasetEntry<'a>],
) -> Option<&'a str> {
    let mut pending = vec![id];
    let mut visited = HashSet::new();
    let mut unique = None;
    while let Some(id) = pending.pop() {
        if !visited.insert(id) {
            continue;
        }
        let operation = operations.iter().find(|operation| operation.id == id)?;
        if let Some(source) = operation.kind.table_source() {
            if source.reference_name().is_some() {
                return None;
            }
            let dataset_id = match &source.domain {
                None => target_entry.id(),
                Some(domain) => {
                    let mut matching = entries
                        .iter()
                        .filter(|entry| entry.domain() == Some(domain.as_str()));
                    let dataset_id = matching.next()?.id();
                    if matching.next().is_some() {
                        return None;
                    }
                    dataset_id
                }
            };
            if unique.is_some_and(|prior| prior != dataset_id) {
                return None;
            }
            unique = Some(dataset_id);
        }
        pending.extend(operation.kind.dependencies());
    }
    unique
}

/// Evaluates a table-scalar check tree exactly once. Dataset-sensitive
/// rules use this evaluate-once path for every target; Record-sensitive
/// rules use it only for an empty target, where the zero-row contract is
/// a verdict without public row findings. The mechanism runs the
/// ordinary engine path over an internal one-row batch that carries only
/// the projection columns: scalar `$id` broadcasts materialize their
/// typed values beside the single row, existence tests already folded to
/// schema-level constants at binding time, and no leaf reads a real
/// column's row values — so the row carries no synthetic data and
/// findings never reference its origin.
#[allow(clippy::too_many_arguments)]
pub(super) fn evaluate_scalar_grain<'a>(
    rule: &TypedRule,
    results: &'a OperationResults<'a>,
    mut bound: BoundCheck<'a>,
    target_batches: &[RecordBatch],
    target_entry: &crate::DatasetEntry<'a>,
    entries: &[crate::DatasetEntry<'a>],
    target_metadata: &crate::check::engine::TableMetadata,
    references: &crate::reference::define_xml::ReferenceData,
    budget: &Budget,
) -> RuleReport {
    let dataset_id = target_entry.id();
    let rule_id = rule.id.clone();
    let schema = Arc::new(arrow_schema::Schema::empty());
    let batch = match RecordBatch::try_new_with_options(
        schema,
        Vec::new(),
        &arrow_array::RecordBatchOptions::new().with_row_count(Some(1)),
    ) {
        Ok(batch) => batch,
        Err(error) => {
            let error = EvaluationError::Backend {
                reason: error.to_string(),
            };
            let (status, diagnostic) = failure_diagnostic(&error);
            return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
        }
    };
    let projected = match bound.project_batch(&batch, budget) {
        Ok(projected) => projected,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
        }
    };
    let batches = vec![projected.batch().clone()];
    let metadata = match validate_table(&batches) {
        Ok(metadata) => metadata,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
        }
    };
    let mut outcome = None;
    let scan = crate::check::engine::evaluate_table_with_references(
        bound.plan(),
        &batches,
        &metadata,
        references,
        budget,
        &mut |_context, tags| {
            for tag in tags {
                outcome = Some(tag?);
            }
            Ok(())
        },
    );
    if let Err(failure) = scan {
        return RuleReport::failure(
            dataset_id,
            rule_id,
            status_of(failure.error()),
            engine_diagnostic(&failure),
        );
    }
    let Some(outcome) = outcome else {
        let error = EvaluationError::Backend {
            reason: "the table-scalar evaluation produced no outcome".to_string(),
        };
        let (status, diagnostic) = failure_diagnostic(&error);
        return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
    };

    if rule.sensitivity == Sensitivity::Record {
        // This path is reachable only for a zero-row target. No rows
        // exist to attach findings to: the single verdict is the
        // report's outcome and the public findings stay empty.
        let check_outcome = match outcome {
            crate::core::outcome::RowOutcome::Fail => crate::CheckOutcome::Fail,
            crate::core::outcome::RowOutcome::Skip => crate::CheckOutcome::Skip,
            crate::core::outcome::RowOutcome::Pass => crate::CheckOutcome::Pass,
        };
        return RuleReport {
            rule_metadata: crate::RuleMetadata::default(),
            rule_id,
            dataset_id: dataset_id.to_string(),
            status: ExecutionStatus::Succeeded,
            outcome: Some(check_outcome),
            diagnostic: (check_outcome == crate::CheckOutcome::Skip)
                .then(|| crate::rule::skip_diagnostic(false)),
            findings: crate::rule::Findings::Record(Vec::new()),
            result_permit: None,
            matched_dataset_id: None,
        };
    }

    // `Sensitivity: Dataset` — a pass or skip carries no finding.
    if !matches!(outcome, crate::core::outcome::RowOutcome::Fail) {
        let check_outcome = match outcome {
            crate::core::outcome::RowOutcome::Skip => crate::CheckOutcome::Skip,
            _ => crate::CheckOutcome::Pass,
        };
        return RuleReport {
            rule_metadata: crate::RuleMetadata::default(),
            rule_id,
            dataset_id: dataset_id.to_string(),
            status: ExecutionStatus::Succeeded,
            outcome: Some(check_outcome),
            diagnostic: (check_outcome == crate::CheckOutcome::Skip)
                .then(|| crate::rule::skip_diagnostic(false)),
            findings: crate::rule::Findings::Dataset(None),
            result_permit: None,
            matched_dataset_id: None,
        };
    }

    // The violation is certain: resolve the declared outputs. `$id`
    // scalars and whole-table lists land in `scalar_values` in
    // declaration order; real columns project over the whole target
    // table through the cell projection. Output problems
    // surface only now — a passing evaluation never needed them.
    let permit = match budget.reserve_result_owned(0) {
        Ok(permit) => permit,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
        }
    };
    // A table-scalar violation still reports row-aligned `$id` outputs.
    // Bind those outputs only now, after the violation is certain, then
    // materialize them beside the original rows. Indeterminate row
    // operations stay unprojected and use the finding's missing-output
    // sentinel below.
    let mut project_row_outputs = false;
    let mut row_output_ids = HashSet::new();
    for name in &rule.output_variables {
        let row_aligned = rule.operations.iter().any(|operation| {
            operation.id == *name
                && operation.kind.signature().grain == crate::rule::ir::Grain::RowAligned
        });
        if !row_aligned {
            continue;
        }
        match bound.project_output(
            name,
            results,
            target_entry.domain(),
            target_metadata,
            budget,
        ) {
            Ok(projected) => {
                project_row_outputs |= projected;
                if projected {
                    row_output_ids.insert(name.clone());
                }
            }
            Err(error) => {
                let (status, diagnostic) = failure_diagnostic(&error);
                return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
            }
        }
    }
    let mut projected_storage = None;
    if project_row_outputs {
        // The projection units stay alive inside the storage tuple so
        // their budget permits cover the projection's full lifetime.
        let units = match target_batches
            .iter()
            .map(|batch| bound.project_selected_batch(batch, budget, &row_output_ids))
            .collect::<Result<Vec<_>, _>>()
        {
            Ok(units) => units,
            Err(error) => {
                let (status, diagnostic) = failure_diagnostic(&error);
                return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
            }
        };
        let projected = units
            .iter()
            .map(|unit| unit.batch().clone())
            .collect::<Vec<_>>();
        let metadata = match validate_table(&projected) {
            Ok(metadata) => metadata,
            Err(error) => {
                let (status, diagnostic) = failure_diagnostic(&error);
                return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
            }
        };
        projected_storage = Some((projected, metadata, units));
    }
    let row_projection = projected_storage
        .as_ref()
        .map(|(batches, metadata, _units)| (batches.as_slice(), metadata));
    match build_dataset_finding(
        rule,
        results,
        target_batches,
        target_entry,
        entries,
        target_metadata,
        row_projection,
        bound.guarded_absent_columns(),
        budget,
        Vec::new(),
        permit,
    ) {
        Ok((finding, permit)) => RuleReport {
            rule_metadata: crate::RuleMetadata::default(),
            rule_id,
            dataset_id: dataset_id.to_string(),
            status: ExecutionStatus::Succeeded,
            outcome: Some(crate::CheckOutcome::Fail),
            diagnostic: None,
            findings: crate::rule::Findings::Dataset(Some(finding)),
            result_permit: Some(permit),
            matched_dataset_id: None,
        },
        Err((status, diagnostic)) => RuleReport::failure(dataset_id, rule_id, status, diagnostic),
    }
}

/// Builds the `Dataset` finding of a failed evaluation: typed scalar
/// outputs in declaration order and row-based column outputs
/// projected over the whole target. `failing_rows` is empty for the
/// table-scalar grain — no rows exist — and carries the scan's
/// failing origins for the row-scan grain. The permit starts as the
/// collector's own reservation (zero bytes for the table-scalar
/// grain, where nothing was collected) and grows into one owned unit
/// covering the report.
#[allow(clippy::too_many_arguments)]
pub(super) fn build_dataset_finding<'a>(
    rule: &TypedRule,
    results: &OperationResults<'a>,
    target_batches: &[RecordBatch],
    target_entry: &crate::DatasetEntry<'a>,
    entries: &[crate::DatasetEntry<'a>],
    target_metadata: &crate::check::engine::TableMetadata,
    row_projection: Option<(&[RecordBatch], &crate::check::engine::TableMetadata)>,
    guarded_absent_columns: &HashSet<String>,
    budget: &Budget,
    failing_rows: Vec<crate::core::origin::RowOrigin>,
    permit: crate::core::budget::ResultPermit,
) -> Result<
    (
        crate::rule::DatasetFinding,
        crate::core::budget::ResultPermit,
    ),
    (ExecutionStatus, RuleDiagnostic),
> {
    let dataset_id = target_entry.id();
    let invalid_output = |message: String| {
        (
            ExecutionStatus::Incomplete,
            RuleDiagnostic {
                code: "invalid_output",
                message,
                path: Some("Outcome.Output Variables".to_string()),
                line: None,
                column: None,
            },
        )
    };

    // Split the declared outputs into `$id` scalars and real columns.
    // A bare `dataset_name` output resolves
    // to the submission name attribute as a scalar value — never to a
    // same-named data column or the domain code, per the spec. The
    // attribute resolves eagerly so its payload bytes charge the
    // reservation before any copy.
    let dataset_name_output = if rule
        .output_variables
        .iter()
        .any(|name| name == "dataset_name")
    {
        let value = crate::operations::extract_metadata(*target_entry, "dataset_name").map_err(
            |error| {
                let error = EvaluationError::MissingReference {
                    reason: error.to_string(),
                };
                (status_of(&error), RuleDiagnostic::from(&error))
            },
        )?;
        Some(value)
    } else {
        None
    };
    enum ColumnOutput {
        Real(String),
        GuardedMissing(String),
    }
    let mut column_outputs = Vec::new();
    let mut real_column_names = Vec::new();
    let row_aligned_operation = |name: &str| {
        name.starts_with('$')
            && rule.operations.iter().any(|operation| {
                operation.id == name
                    && operation.kind.signature().grain == crate::rule::ir::Grain::RowAligned
            })
    };
    let projected_operation_output = |name: &str| {
        row_aligned_operation(name)
            && matches!(
                results.get(name),
                Some(
                    EvaluatedOperation::RowMapped(_)
                        | EvaluatedOperation::RowSplit(_)
                        | EvaluatedOperation::RowDictionary { .. }
                )
            )
            && row_projection.is_some_and(|(_, metadata)| metadata.name_to_index.contains_key(name))
    };
    let indeterminate_row_output = |name: &str| {
        row_aligned_operation(name)
            && matches!(results.get(name), Some(EvaluatedOperation::Indeterminate))
    };
    for name in &rule.output_variables {
        if name == "dataset_name"
            || (name.starts_with('$')
                && !projected_operation_output(name)
                && !indeterminate_row_output(name))
        {
            continue;
        }
        let output = if indeterminate_row_output(name) {
            ColumnOutput::GuardedMissing(name.clone())
        } else {
            match crate::core::name::expand_name(name.clone(), target_entry.domain()) {
                Ok(resolved)
                    if !target_metadata.name_to_index.contains_key(&resolved)
                        && guarded_absent_columns.contains(&resolved) =>
                {
                    ColumnOutput::GuardedMissing(resolved)
                }
                _ => ColumnOutput::Real(name.clone()),
            }
        };
        if let ColumnOutput::Real(name) = &output {
            real_column_names.push(name.clone());
        }
        column_outputs.push(output);
    }

    let capacity = || {
        let error = EvaluationError::CapacityExceeded {
            resource: crate::core::error::CapacityResource::ResultSet,
            needed: usize::MAX,
            limit: usize::MAX,
        };
        (status_of(&error), RuleDiagnostic::from(&error))
    };
    let guarded_missing_slots = column_outputs
        .iter()
        .filter(|output| matches!(output, ColumnOutput::GuardedMissing(_)))
        .count()
        .checked_mul(size_of::<crate::rule::DatasetOutputValue>());
    let mut bytes = dataset_id.len()
        + rule.message.len()
        + 2 * crate::rule::OWNED_OVERHEAD
        + size_of::<crate::rule::DatasetFinding>()
        + size_of::<crate::core::budget::ResultPermit>();
    let Some(slots) = guarded_missing_slots else {
        return Err(capacity());
    };
    let Some(total) = bytes.checked_add(slots) else {
        return Err(capacity());
    };
    bytes = total;
    let mut scalar_sources = HashMap::new();
    for name in &rule.output_variables {
        let source = if name == "dataset_name" {
            Some(dataset_id)
        } else if name.starts_with('$') {
            scalar_source_dataset_id(name, &rule.operations, target_entry, entries)
        } else {
            None
        };
        scalar_sources.insert(name.as_str(), source);
        let payload = if name == "dataset_name" {
            dataset_name_output
                .as_ref()
                .map(scalar_payload_bytes)
                .unwrap_or(0)
        } else {
            results
                .get(name)
                .and_then(|result| match result {
                    EvaluatedOperation::Scalar(scalar) => {
                        Some(scalar_payload_bytes(scalar.value()))
                    }
                    EvaluatedOperation::Distinct(
                        crate::operations::TypedDistinctValues::Numeric(members),
                    ) => Some(crate::rule::numeric_distinct_payload_bytes(members)),
                    _ => None,
                })
                .unwrap_or(0)
        };
        let value_bytes = size_of::<crate::rule::DatasetScalarValue>()
            + name.len()
            + source.map_or(0, str::len)
            + payload
            + 2 * crate::rule::OWNED_OVERHEAD;
        let Some(total) = bytes.checked_add(value_bytes) else {
            return Err(capacity());
        };
        bytes = total;
    }
    let mut permit = permit;
    permit
        .grow(bytes)
        .map_err(|error| (status_of(&error), RuleDiagnostic::from(&error)))?;

    // Row-based column outputs project over the whole target table —
    // at zero rows the cells are empty and each declared output still
    // carries its (empty) grouped value.
    let (projection_batches, projection_metadata) =
        row_projection.unwrap_or((target_batches, target_metadata));
    let real_values = crate::rule::project_dataset_outputs(
        &real_column_names,
        target_entry.domain(),
        projection_batches,
        projection_metadata,
        budget,
        &mut permit,
    )?;
    let mut real_values = real_values.into_iter();
    let mut values = Vec::with_capacity(column_outputs.len());
    for output in column_outputs {
        match output {
            ColumnOutput::Real(_) => values.push(
                real_values
                    .next()
                    .expect("real column outputs project in declaration order"),
            ),
            ColumnOutput::GuardedMissing(resolved) => values.push(
                crate::rule::missing_column_dataset_output(&resolved, &mut permit)?,
            ),
        }
    }

    // Scalar values carry in declaration order: `$id` operation
    // results interleaved with the bare `dataset_name` submission
    // attribute, each tagged with its source dataset.
    let mut scalar_values = Vec::new();
    for name in &rule.output_variables {
        if name == "dataset_name" {
            scalar_values.push(crate::rule::DatasetScalarValue {
                name: std::sync::Arc::from(name.as_str()),
                value: clone_scalar_output(
                    dataset_name_output
                        .as_ref()
                        .expect("the dataset_name output resolved above"),
                ),
                source_dataset_id: Some(std::sync::Arc::from(dataset_id)),
            });
            continue;
        }
        if !name.starts_with('$')
            || projected_operation_output(name)
            || indeterminate_row_output(name)
        {
            continue;
        }
        let Some(result) = results.get(name) else {
            return Err(invalid_output(format!(
                "output variable {name:?} is not a defined operation"
            )));
        };
        let value = match result {
            EvaluatedOperation::Scalar(scalar) => clone_scalar_output(scalar.value()),
            EvaluatedOperation::TextList(list) => {
                let shared = crate::operations::StringList::copy(
                    list.values().iter().map(String::as_str),
                    budget,
                )
                .and_then(|list| list.into_shared())
                .map_err(|error| (status_of(&error), RuleDiagnostic::from(&error)))?;
                crate::OutputValue::StringList(shared)
            }
            EvaluatedOperation::Distinct(crate::operations::TypedDistinctValues::Text(values)) => {
                let shared = crate::operations::StringList::copy(
                    values.values().iter().map(String::as_str),
                    budget,
                )
                .and_then(|list| list.into_shared())
                .map_err(|error| (status_of(&error), RuleDiagnostic::from(&error)))?;
                crate::OutputValue::StringList(shared)
            }
            EvaluatedOperation::Distinct(crate::operations::TypedDistinctValues::Numeric(
                members,
            )) => crate::rule::numeric_distinct_output(members),
            _ => {
                return Err(invalid_output(format!(
                    "output variable {name:?} cannot project as a dataset scalar value"
                )));
            }
        };
        scalar_values.push(crate::rule::DatasetScalarValue {
            name: std::sync::Arc::from(name.as_str()),
            value,
            source_dataset_id: scalar_sources[name.as_str()].map(Arc::from),
        });
    }

    Ok((
        crate::rule::DatasetFinding {
            dataset_id: std::sync::Arc::from(dataset_id),
            message: std::sync::Arc::from(rule.message.as_str()),
            failing_rows,
            matched_rows: Vec::new(),
            values,
            scalar_values,
            variable_findings: Vec::new(),
        },
        permit,
    ))
}

/// Builds the outcome-only report for scans that ran without output
/// bindings: no finding materialized, so the output problem stays
/// latent and the plain scan outcome is reported.
pub(super) fn row_outcome_report(
    dataset_id: &str,
    rule_id: Option<String>,
    saw_fail: bool,
    saw_rows: bool,
    saw_skip: bool,
    sensitivity: Sensitivity,
) -> RuleReport {
    let outcome = crate::rule::aggregate_outcome(saw_fail, saw_rows, saw_skip);
    RuleReport {
        rule_metadata: crate::RuleMetadata::default(),
        rule_id,
        dataset_id: dataset_id.to_string(),
        status: ExecutionStatus::Succeeded,
        outcome: Some(outcome),
        diagnostic: (outcome == crate::CheckOutcome::Skip)
            .then(|| crate::rule::skip_diagnostic(saw_rows)),
        findings: match sensitivity {
            Sensitivity::Group => crate::rule::Findings::Group(Vec::new()),
            _ => crate::rule::Findings::Record(Vec::new()),
        },
        result_permit: None,
        matched_dataset_id: None,
    }
}
