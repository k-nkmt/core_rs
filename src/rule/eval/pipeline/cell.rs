use super::*;

/// Evaluates a `Value Check with Variable Metadata` target at
/// `Record` sensitivity: the `variable_data_type` selectors pick the
/// raw schema fields whose cells scan, each selected field projects
/// per batch into the shared `(variable_name, variable_value,
/// row_number)` cell layout plus the consumed typed extras, and the
/// value leaves bind once per field against that field's projected
/// schema — `variable_value` keeps the raw dtype, so a `Num` field
/// under a `Num` selector binds a different leaf type than a `Char`
/// field. Findings keep the original row coordinates.
pub(super) fn evaluate_cell_variable_metadata_target<F, E>(
    rule: &TypedRule,
    target_entry: &crate::DatasetEntry<'_>,
    inventory: &crate::core::dataset::Inventory<'_>,
    references: &crate::reference::define_xml::ReferenceData,
    budget: &Budget,
    cache: &mut crate::rule::TableCache<F>,
) -> Result<RuleReport, E>
where
    F: FnMut(&str) -> Result<Option<Vec<RecordBatch>>, E>,
{
    let dataset_id = target_entry.id();
    let rule_id = rule.id.clone();
    let fail = |status: ExecutionStatus, diagnostic: RuleDiagnostic| {
        RuleReport::failure(dataset_id, rule_id.clone(), status, diagnostic)
    };
    let unsupported = |path: &str, message: String| {
        fail(
            ExecutionStatus::Unsupported,
            RuleDiagnostic {
                code: "unsupported",
                message,
                path: Some(path.to_string()),
                line: None,
                column: None,
            },
        )
    };
    if !rule.matches.is_empty() {
        return Ok(unsupported(
            "Match Datasets",
            "the typed pipeline does not implement Match Datasets on a Value Check with Variable Metadata yet".to_string(),
        ));
    }
    let keyed_integer = |id: &str| {
        rule.operations.iter().any(|operation| {
            operation.id == id && variable_name_keyed_integer(operation.signature())
        })
    };
    // Grouping and sensitivity are reporting capabilities, independent
    // of operation cardinality.
    let group_form = match rule.sensitivity {
        Sensitivity::Group => {
            if rule.grouping != ["variable_name".to_string()] {
                return Ok(unsupported(
                    "Grouping_Variables",
                    "the typed pipeline does not implement these Grouping_Variables on a Value Check with Variable Metadata yet".to_string(),
                ));
            }
            true
        }
        Sensitivity::Record => false,
        _ => {
            return Ok(unsupported(
                "Sensitivity",
                "the typed pipeline does not implement this Sensitivity on a Value Check with Variable Metadata yet".to_string(),
            ));
        }
    };

    let forced_group_value = |child: &crate::rule::ir::TypedCheck| {
        group_form && cell_variable_group_value_leaf_admitted(child, &keyed_integer)
    };
    let partition = crate::rule::ir::partition_submitted_cell_check(
        crate::reference::metadata::MetadataRuleKind::CellVariableMetadata,
        &rule.check,
        &keyed_integer,
        Some(&forced_group_value),
    );
    if group_form
        && (partition.selectors.is_empty()
            || partition.values.is_empty()
            || partition
                .values
                .iter()
                .any(|child| !cell_variable_group_value_leaf_admitted(child, &keyed_integer)))
    {
        return Ok(unsupported(
            "Check",
            "the typed pipeline does not implement this Check shape on a Value Check with Variable Metadata yet".to_string(),
        ));
    }
    let columns = crate::reference::metadata::metadata_columns(
        crate::reference::metadata::MetadataRuleKind::CellVariableMetadata,
    );
    if let Some(name) = rule
        .output_variables
        .iter()
        .find(|name| !name.starts_with('$') && !columns.contains(&name.as_str()))
    {
        return Ok(unsupported(
            "Outcome.Output Variables",
            format!(
                "output variable {name:?} is not a metadata column of a Value Check with Variable Metadata"
            ),
        ));
    }

    // The consumed typed extras — consumption reads the full check's
    // column names plus the outputs, so the selector's own
    // `variable_data_type` reference always consumes that extra.
    let mut names = Vec::new();
    typed_check_column_names(&rule.check, &mut names);
    let consumed = |column: &str| {
        names
            .iter()
            .chain(rule.output_variables.iter())
            .any(|name| name == column)
    };
    let extras = crate::rule::metadata_check::submitted::Extras {
        dataset_name: false,
        data_type: consumed("variable_data_type"),
        length: consumed("variable_length"),
        value_length: consumed("variable_value_length"),
    };

    if let Some((status, diagnostic)) = preflight_target_operations(
        &rule.operations,
        *target_entry,
        inventory.entries(),
        references,
        budget,
        false,
    ) {
        return Ok(fail(status, diagnostic));
    }
    if cache.get(dataset_id)?.is_none() {
        return Ok(fail(
            ExecutionStatus::Incomplete,
            RuleDiagnostic {
                code: "missing_input",
                message: "the target dataset table was not provided".to_string(),
                path: None,
                line: None,
                column: None,
            },
        ));
    }
    let target_batches_owned = cache
        .table(dataset_id)
        .expect("the target table was fetched above")
        .to_vec();
    let batches = target_batches_owned.as_slice();
    let _table = match crate::rule::metadata_check::cell::validate_source_fields(
        *target_entry,
        batches,
        &fail,
    ) {
        Ok(table) => table,
        Err(report) => return Ok(report),
    };
    let fields = batches[0].schema().fields().clone();

    // A malformed `length` declaration reports only when the column is
    // consumed. Selector evaluation needs every field's value; value
    // leaves and outputs then reuse the same parsed projection input.
    let mut lengths: Vec<Option<i64>> = if extras.length {
        vec![None; fields.len()]
    } else {
        Vec::new()
    };
    let selector_reads_length = partition.selectors.iter().any(|selector| {
        let mut names = Vec::new();
        typed_check_column_names(selector, &mut names);
        names.iter().any(|name| name == "variable_length")
    });
    if extras.length && selector_reads_length {
        for (field_index, field) in fields.iter().enumerate() {
            match crate::rule::metadata_check::submitted::parse_variable_length(field) {
                Ok(length) => lengths[field_index] = length,
                Err(diagnostic) => {
                    return Ok(fail(ExecutionStatus::Incomplete, diagnostic));
                }
            }
        }
    }

    // Scalar and set operations are invariant in this fixed rowspace.
    // Evaluate them before selection because generalized selectors may
    // consume their results; keyed length operations wait for the
    // selected physical lanes below.
    let mut row_invariant_rule = rule.clone();
    row_invariant_rule.operations = rule
        .operations
        .iter()
        .filter(|operation| !variable_name_keyed_integer(operation.signature()))
        .cloned()
        .collect();
    let mut results = match evaluate_metadata_operations(
        &row_invariant_rule,
        target_entry,
        inventory,
        references,
        budget,
        cache,
        &fail,
    )? {
        Ok(results) => results,
        Err(report) => return Ok(report),
    };

    let (selected, undecided) = match select_submitted_fields(
        crate::reference::metadata::MetadataRuleKind::CellVariableMetadata,
        &partition.selectors,
        &fields,
        None,
        &lengths,
        &results,
        references,
        budget,
    ) {
        Ok(selected) => selected,
        Err((status, diagnostic)) => return Ok(fail(status, diagnostic)),
    };
    let has_rows = batches.iter().any(|batch| batch.num_rows() > 0);
    if undecided {
        return Ok(RuleReport {
            rule_metadata: crate::RuleMetadata::default(),
            rule_id: rule.id.clone(),
            dataset_id: dataset_id.to_string(),
            status: ExecutionStatus::Succeeded,
            outcome: Some(CheckOutcome::Skip),
            diagnostic: Some(crate::rule::skip_diagnostic(has_rows)),
            result_permit: None,
            matched_dataset_id: None,
            findings: if group_form {
                crate::rule::Findings::Group(Vec::new())
            } else {
                crate::rule::Findings::Record(Vec::new())
            },
        });
    }
    if selected.is_empty() {
        return Ok(RuleReport {
            rule_metadata: crate::RuleMetadata::default(),
            rule_id: rule.id.clone(),
            dataset_id: dataset_id.to_string(),
            status: ExecutionStatus::Succeeded,
            outcome: Some(CheckOutcome::Skip),
            diagnostic: Some(if has_rows {
                RuleDiagnostic {
                    code: "no_matching_columns",
                    message: "the field selector matched no submitted column".to_string(),
                    path: None,
                    line: None,
                    column: None,
                }
            } else {
                crate::rule::skip_diagnostic(false)
            }),
            result_permit: None,
            matched_dataset_id: None,
            findings: if group_form {
                crate::rule::Findings::Group(Vec::new())
            } else {
                crate::rule::Findings::Record(Vec::new())
            },
        });
    }
    if extras.length && !selector_reads_length {
        for &field_index in &selected {
            match crate::rule::metadata_check::submitted::parse_variable_length(
                &fields[field_index],
            ) {
                Ok(length) => lengths[field_index] = length,
                Err(diagnostic) => {
                    return Ok(fail(ExecutionStatus::Incomplete, diagnostic));
                }
            }
        }
    }

    // The projected `max` is a keyed operation result over the exact
    // physical field names of this dataset's selected lanes. Merge
    // those keyed results into the already evaluated row-invariant DAG.
    let keyed_operations: Vec<TypedOperation> = rule
        .operations
        .iter()
        .filter(|operation| matches!(operation.kind, OperationKind::ProjectedValueLengthMax))
        .cloned()
        .collect();
    if !keyed_operations.is_empty() {
        let source_tables = HashMap::new();
        let input_context =
            OperationInputContext::empty().with_projected_value_length_fields(&selected);
        let mut keyed_results = match evaluate_operations_with_context(
            &keyed_operations,
            batches,
            &source_tables,
            &input_context,
            inventory.entries(),
            target_entry,
            references,
            budget,
        ) {
            Ok(results) => results,
            Err(error) => return Ok(fail(status_of(&error.error), (&error.error).into())),
        };
        for operation in &keyed_operations {
            let Some(value) = keyed_results.get_mut(&operation.id) else {
                continue;
            };
            let value = std::mem::replace(value, EvaluatedOperation::Indeterminate);
            results.insert(operation.id.clone(), value);
        }
    }

    let context = crate::rule::metadata_check::submitted::Projection {
        extras,
        dataset_name: None,
        lengths: &lengths,
        fields: &fields,
    };

    let value_check = submitted_cell_value_check(&partition, &rule.check);
    // The base projected schema carries only ordinary rowspace columns
    // and consumed extras. The operation result is not materialized by
    // hand: symbolic binding registers a keyed `$id` projection, and the
    // binder appends it to each scan batch.
    let mut base_projected_schemas = Vec::with_capacity(selected.len());
    let mut metadatas = Vec::with_capacity(selected.len());
    for &field_index in &selected {
        let (schema, metadata) =
            crate::rule::metadata_check::submitted::projected_schema(&fields[field_index], extras);
        base_projected_schemas.push(schema);
        metadatas.push(metadata);
    }
    // One binding per selected field: the plan is identical in shape
    // but `variable_value`'s dtype is not, so type fitness resolves
    // against each field's own base projected schema before any row
    // scans. Keyed operation consumption binds the exact text
    // `variable_name` key column here, before any scan batch exists.
    let mut bounds = Vec::with_capacity(selected.len());
    for metadata in &metadatas {
        match bind_check(&value_check, &results, None, metadata, budget) {
            Ok(bound) => bounds.push(bound),
            Err(error) => {
                let (status, diagnostic) = check_bind_failure(error);
                return Ok(fail(status, diagnostic));
            }
        }
    }

    let list_outputs = match prepare_output_lists(&rule.output_variables, &results, budget) {
        Ok(lists) => lists,
        Err(diagnostic) => return Ok(fail(ExecutionStatus::Error, diagnostic)),
    };
    let fixed_output_names: Vec<String> = rule
        .output_variables
        .iter()
        .filter(|name| name.starts_with('$') && !keyed_integer(name))
        .cloned()
        .collect();
    let operation_outputs =
        match cell_define_operation_outputs(&fixed_output_names, &results, &list_outputs) {
            Ok(outputs) => outputs,
            Err(diagnostic) => return Ok(fail(ExecutionStatus::Error, diagnostic)),
        };

    // `$id` outputs resolve through the same binder projection registry
    // as check consumption, sharing one appended column when both read
    // the operation. Non-`$` outputs remain physical metadata-projection
    // columns in the base schema.
    let mut configs: Vec<Vec<ResolvedOutput<'_>>> = Vec::with_capacity(selected.len());
    for (slot, bound) in bounds.iter_mut().enumerate() {
        let base_columns = base_projected_schemas[slot].fields().len();
        let mut config = Vec::with_capacity(rule.output_variables.len());
        for name in &rule.output_variables {
            if let Some(output) = operation_outputs.get(name) {
                config.push(output.clone());
                continue;
            }
            let index = if name.starts_with('$') {
                let can_project =
                    match bound.project_output(name, &results, None, &metadatas[slot], budget) {
                        Ok(can_project) => can_project,
                        Err(error) => {
                            let (status, diagnostic) = failure_diagnostic(&error);
                            return Ok(fail(status, diagnostic));
                        }
                    };
                if !can_project {
                    return Ok(fail(
                        ExecutionStatus::Error,
                        output_diagnostic(format!(
                            "output variable {name:?} cannot project beside rows"
                        )),
                    ));
                }
                base_columns
                    + bound
                        .projection_position(name)
                        .expect("a registered output projection is present")
            } else {
                metadatas[slot].name_to_index[name.as_str()]
            };
            config.push(ResolvedOutput::Column(index));
        }
        configs.push(config);
    }

    // Preflight the final evaluator metadata through the same base ->
    // binder projection composition the scan uses, but on a zero-row
    // batch. This keeps evaluator metadata exactly aligned with the
    // final schema (including appended/shadowed `$id` columns) without
    // materializing or scanning a synthetic data row. The preflight
    // permits are transient; scan-unit batches reserve their own memory.
    let mut base_metadatas = metadatas.into_iter();
    let mut scan_metadatas = Vec::with_capacity(selected.len());
    for (slot, (&field_index, bound)) in selected.iter().zip(bounds.iter()).enumerate() {
        let base_metadata = base_metadatas
            .next()
            .expect("one metadata entry per selected field");
        if !bound.has_projections() {
            scan_metadatas.push(base_metadata);
            continue;
        }
        let zero_column = arrow_array::new_null_array(fields[field_index].data_type(), 0);
        let (zero_base, _zero_base_permit) =
            match crate::rule::metadata_check::submitted::project_submitted_column(
                zero_column,
                fields[field_index].name(),
                field_index,
                0,
                0,
                &base_projected_schemas[slot],
                &context,
                budget,
            ) {
                Ok(projected) => projected,
                Err(error) => return Ok(fail(status_of(&error), (&error).into())),
            };
        let zero_projected = match bound.project_batch(&zero_base, budget) {
            Ok(projected) => projected,
            Err(error) => return Ok(fail(status_of(&error), (&error).into())),
        };
        match validate_table(std::slice::from_ref(zero_projected.batch())) {
            Ok(metadata) => scan_metadatas.push(metadata),
            Err(error) => return Ok(fail(status_of(&error), (&error).into())),
        }
    }

    let mut evaluators = Vec::with_capacity(selected.len());
    for (slot, bound) in bounds.iter().enumerate() {
        match crate::check::engine::TableEvaluator::new(bound.plan(), &scan_metadatas[slot], budget)
        {
            Ok(evaluator) => evaluators.push(evaluator),
            Err(failure) => {
                return Ok(fail(
                    status_of(failure.error()),
                    engine_diagnostic(&failure),
                ));
            }
        }
    }

    let project = |scan_slot: usize,
                   field_index: usize,
                   column: ArrayRef,
                   name: &str,
                   global_base: usize,
                   rows: usize,
                   schema: &arrow_schema::SchemaRef,
                   budget: &Budget| {
        let (base, mut permit) = crate::rule::metadata_check::submitted::project_submitted_column(
            column,
            name,
            field_index,
            global_base,
            rows,
            schema,
            &context,
            budget,
        )?;
        let bound = &bounds[scan_slot];
        if !bound.has_projections() {
            return Ok((base, permit));
        }
        let projected = bound.project_batch(&base, budget)?;
        let (projected, projection_permit) = projected.into_parts();
        // The final batch Arc-shares every base column and owns the
        // appended projection arrays. Transfer the binder reservation
        // into the base scan-unit permit so both reservations live
        // exactly as long as the composed batch — with no temporary
        // double-count and no early release.
        permit.absorb(projection_permit);
        Ok((projected, permit))
    };
    let report = crate::rule::metadata_check::cell::scan_cells(
        *target_entry,
        batches,
        &fields,
        selected.iter().copied(),
        &mut evaluators,
        &configs,
        &base_projected_schemas,
        &rule.output_variables,
        &rule.message,
        rule.id.clone(),
        budget,
        &fail,
        project,
    );
    // The Group form regroups the scanned record findings under
    // their `variable_name` — the grouping the only adopted Group
    // shape declares.
    Ok(if group_form {
        crate::rule::report::group_findings::regroup_variable_cells(report, budget, &fail)
    } else {
        report
    })
}

/// Evaluates a `Value Check against Define XML VLM` target. The
/// where-clause row masking, per-item projection, and pre-scan
/// reference diagnostics are the shared runtime's own — the typed
/// driver contributes the admission gates and binds the typed check
/// against the projected sibling metadata.
pub(super) fn evaluate_cell_vlm_target<F, E>(
    rule: &TypedRule,
    target_entry: &crate::DatasetEntry<'_>,
    references: &crate::reference::define_xml::ReferenceData,
    budget: &Budget,
    cache: &mut crate::rule::TableCache<F>,
) -> Result<RuleReport, E>
where
    F: FnMut(&str) -> Result<Option<Vec<RecordBatch>>, E>,
{
    let dataset_id = target_entry.id();
    let rule_id = rule.id.clone();
    let fail = |status: ExecutionStatus, diagnostic: RuleDiagnostic| {
        RuleReport::failure(dataset_id, rule_id.clone(), status, diagnostic)
    };
    if let Some(issue) = crate::rule::ir::cell_vlm_capability_issue(rule) {
        return Ok(capability_failure(issue, &fail));
    }
    let (variable, children) = crate::rule::ir::vlm_check_shape(&rule.check)
        .expect("the VLM capability gate admits the check shape");
    crate::rule::eval::vlm_scan::evaluate_vlm_scan(
        *target_entry,
        references,
        &rule.check,
        variable,
        children.iter().filter_map(crate::rule::ir::vlm_sibling),
        &rule.output_variables,
        &rule.message,
        budget,
        cache,
        &fail,
        rule.id.clone(),
    )
}

/// The tri-state outcome of a schema-field selector. An indeterminate
/// operation list is neither a match nor a non-match: the scan cannot
/// know the complete selected field set.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SelectorMatch {
    Match,
    NoMatch,
    Indeterminate,
}

impl SelectorMatch {
    fn or(self, other: Self) -> Self {
        match (self, other) {
            (Self::Match, _) | (_, Self::Match) => Self::Match,
            (Self::Indeterminate, _) | (_, Self::Indeterminate) => Self::Indeterminate,
            _ => Self::NoMatch,
        }
    }

    fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::NoMatch, _) | (_, Self::NoMatch) => Self::NoMatch,
            (Self::Indeterminate, _) | (_, Self::Indeterminate) => Self::Indeterminate,
            _ => Self::Match,
        }
    }

    fn not(self) -> Self {
        match self {
            Self::Match => Self::NoMatch,
            Self::NoMatch => Self::Match,
            Self::Indeterminate => Self::Indeterminate,
        }
    }
}

/// Combines value subtrees into the single value condition. A
/// selector-only variable-metadata check replays the whole original
/// condition against each selected cell, matching the established
/// selector-only contract.
fn submitted_cell_value_check(
    partition: &crate::rule::ir::SubmittedCellPartition<'_>,
    root: &TypedCheck,
) -> TypedCheck {
    if partition.values.is_empty() {
        root.clone()
    } else if partition.values.len() == 1 {
        partition.values[0].clone()
    } else {
        TypedCheck::All(
            partition
                .values
                .iter()
                .map(|leaf| (*leaf).clone())
                .collect::<Vec<_>>()
                .into(),
        )
    }
}

/// The one-row-per-schema-field input against which selector leaves
/// evaluate. Only schema-invariant columns exist here; row-value
/// columns deliberately do not, so a misclassified value reference
/// cannot accidentally become a selector.
#[allow(clippy::too_many_arguments)]
fn selector_schema_input(
    kind: crate::reference::metadata::MetadataRuleKind,
    fields: &arrow_schema::Fields,
    dataset_name: Option<&str>,
    lengths: &[Option<i64>],
    budget: &Budget,
) -> Result<
    (
        RecordBatch,
        crate::check::engine::TableMetadata,
        WorkingPermit,
    ),
    EvaluationError,
> {
    let rows = fields.len();
    let capacity = || EvaluationError::CapacityExceeded {
        resource: crate::core::error::CapacityResource::WorkingSet,
        needed: usize::MAX,
        limit: isize::MAX as usize,
    };
    let checked = |bytes: Option<usize>| {
        bytes
            .filter(|bytes| *bytes <= isize::MAX as usize)
            .ok_or_else(capacity)
    };
    let offsets = checked(
        rows.checked_add(1)
            .and_then(|rows| rows.checked_mul(size_of::<i32>())),
    )?;
    let validity = rows.div_ceil(8);
    let names_len = checked(
        fields
            .iter()
            .try_fold(0usize, |total, field| total.checked_add(field.name().len()))
            .into(),
    )?;
    let name_bytes = checked(names_len.checked_add(offsets).and_then(|bytes| {
        bytes.checked_add(
            size_of::<arrow_array::StringArray>() + 2 * size_of::<arrow_buffer::Buffer>(),
        )
    }))?;
    let nullable_text_bytes = |payload_len: usize| -> Result<usize, EvaluationError> {
        checked(
            payload_len
                .checked_add(offsets)
                .and_then(|bytes| bytes.checked_add(validity))
                .and_then(|bytes| {
                    bytes.checked_add(
                        size_of::<arrow_array::StringArray>()
                            + 3 * size_of::<arrow_buffer::Buffer>(),
                    )
                }),
        )
    };
    let (kind_bytes, column_count) = match kind {
        crate::reference::metadata::MetadataRuleKind::CellDatasetMetadata => {
            let payload = checked(rows.checked_mul(dataset_name.map_or(0, str::len)))?;
            (nullable_text_bytes(payload)?, 2usize)
        }
        crate::reference::metadata::MetadataRuleKind::CellVariableMetadata => {
            let type_payload = checked(rows.checked_mul(4))?;
            let type_bytes = nullable_text_bytes(type_payload)?;
            let length_bytes = checked(
                checked(rows.checked_mul(size_of::<i64>()))?
                    .checked_add(validity)
                    .and_then(|bytes| {
                        bytes.checked_add(
                            size_of::<arrow_array::Int64Array>()
                                + 3 * size_of::<arrow_buffer::Buffer>(),
                        )
                    }),
            )?;
            (checked(type_bytes.checked_add(length_bytes))?, 3usize)
        }
        _ => unreachable!("only submitted-cell metadata kinds have selectors"),
    };
    let container_bytes = checked(
        checked(column_count.checked_mul(
            size_of::<arrow_schema::Field>()
                + size_of::<arrow_schema::FieldRef>()
                + size_of::<ArrayRef>(),
        ))?
        .checked_add(size_of::<arrow_schema::Schema>() + size_of::<RecordBatch>()),
    )?;
    let total_bytes =
        checked(checked(name_bytes.checked_add(kind_bytes))?.checked_add(container_bytes))?;
    let permit = budget.reserve_working(total_bytes)?;

    let mut names = arrow_array::builder::StringBuilder::with_capacity(rows, names_len);
    for field in fields.iter() {
        names.append_value(field.name());
    }
    let names: ArrayRef = Arc::new(names.finish());

    let (schema_fields, columns) = match kind {
        crate::reference::metadata::MetadataRuleKind::CellDatasetMetadata => {
            let mut dataset = arrow_array::builder::StringBuilder::with_capacity(
                rows,
                dataset_name
                    .map_or(0, str::len)
                    .checked_mul(rows)
                    .expect("selector input sizes were checked before reservation"),
            );
            for _ in 0..rows {
                match dataset_name {
                    Some(name) => dataset.append_value(name),
                    None => dataset.append_null(),
                }
            }
            (
                vec![
                    arrow_schema::Field::new("variable_name", DataType::Utf8, false),
                    arrow_schema::Field::new("dataset_name", DataType::Utf8, true),
                ],
                vec![names, Arc::new(dataset.finish()) as ArrayRef],
            )
        }
        crate::reference::metadata::MetadataRuleKind::CellVariableMetadata => {
            let mut types = arrow_array::builder::StringBuilder::with_capacity(
                rows,
                rows.checked_mul(4)
                    .expect("selector input sizes were checked before reservation"),
            );
            let mut declared = arrow_array::builder::Int64Builder::with_capacity(rows);
            for (index, field) in fields.iter().enumerate() {
                match crate::reference::metadata::submitted_data_type(field.data_type()) {
                    Some(data_type) => types.append_value(data_type),
                    None => types.append_null(),
                }
                declared.append_option(lengths.get(index).copied().flatten());
            }
            (
                vec![
                    arrow_schema::Field::new("variable_name", DataType::Utf8, false),
                    arrow_schema::Field::new("variable_data_type", DataType::Utf8, true),
                    arrow_schema::Field::new("variable_length", DataType::Int64, true),
                ],
                vec![
                    names,
                    Arc::new(types.finish()) as ArrayRef,
                    Arc::new(declared.finish()) as ArrayRef,
                ],
            )
        }
        _ => unreachable!("only submitted-cell metadata kinds have selectors"),
    };
    let schema = Arc::new(arrow_schema::Schema::new(schema_fields));
    let batch =
        RecordBatch::try_new(schema, columns).map_err(|error| EvaluationError::Backend {
            reason: format!("selector schema batch failed to build: {error}"),
        })?;
    let metadata = validate_table(std::slice::from_ref(&batch))?;
    Ok((batch, metadata, permit))
}

/// Recursive selector evaluation with selector-specific Kleene logic.
/// Leaves use the ordinary typed binder and engine — a failure outcome
/// means the field satisfies the authored failure predicate, hence the
/// selector matches — while Boolean nodes combine the tri-state field
/// selections without the row engine's `Pass AND Skip = Skip` rule.
fn eval_selector_matches(
    check: &TypedCheck,
    batch: &RecordBatch,
    metadata: &crate::check::engine::TableMetadata,
    results: &OperationResults<'_>,
    references: &crate::reference::define_xml::ReferenceData,
    budget: &Budget,
    permit: &mut WorkingPermit,
    memo: &mut HashMap<(u8, *const ()), Arc<[SelectorMatch]>>,
) -> Result<Arc<[SelectorMatch]>, (ExecutionStatus, RuleDiagnostic)> {
    if let Some(result) = memo.get(&check.node_key()) {
        return Ok(result.clone());
    }
    let rows = batch.num_rows();
    let overflow = || {
        (
            ExecutionStatus::Error,
            output_diagnostic("selector working-set size overflow".to_string()),
        )
    };
    let per_row_bytes = match check {
        leaf if !matches!(
            leaf,
            TypedCheck::All(_) | TypedCheck::Any(_) | TypedCheck::Not(_)
        ) =>
        {
            2 * size_of::<SelectorMatch>() + size_of::<crate::core::outcome::RowOutcome>()
        }
        // Boolean nodes keep their accumulator/result vector while the
        // memoized `Arc` copy is created.
        _ => 2 * size_of::<SelectorMatch>(),
    };
    let node_bytes = rows
        .checked_mul(per_row_bytes)
        .and_then(|bytes| {
            bytes.checked_add(
                size_of::<((u8, *const ()), Arc<[SelectorMatch]>)>()
                    + size_of::<Arc<[SelectorMatch]>>(),
            )
        })
        .filter(|bytes| *bytes <= isize::MAX as usize)
        .ok_or_else(overflow)?;
    permit
        .grow(node_bytes)
        .map_err(|error| (status_of(&error), (&error).into()))?;

    let result: Vec<SelectorMatch> = match check {
        TypedCheck::All(children) => {
            let mut acc = vec![SelectorMatch::Match; rows];
            for child in children.iter() {
                let child_matches = eval_selector_matches(
                    child, batch, metadata, results, references, budget, permit, memo,
                )?;
                for (acc, child) in acc.iter_mut().zip(child_matches.iter()) {
                    *acc = acc.and(*child);
                }
            }
            acc
        }
        TypedCheck::Any(children) => {
            let mut acc = vec![SelectorMatch::NoMatch; rows];
            for child in children.iter() {
                let child_matches = eval_selector_matches(
                    child, batch, metadata, results, references, budget, permit, memo,
                )?;
                for (acc, child) in acc.iter_mut().zip(child_matches.iter()) {
                    *acc = acc.or(*child);
                }
            }
            acc
        }
        TypedCheck::Not(child) => eval_selector_matches(
            child, batch, metadata, results, references, budget, permit, memo,
        )?
        .iter()
        .map(|matched| matched.not())
        .collect(),
        leaf => {
            let bound =
                bind_check(leaf, results, None, metadata, budget).map_err(check_bind_failure)?;
            let (eval_batch, _projection_permit) = if bound.has_projections() {
                let projected = bound
                    .project_batch(batch, budget)
                    .map_err(|error| (status_of(&error), (&error).into()))?;
                let (batch, permit) = projected.into_parts();
                (batch, Some(permit))
            } else {
                (batch.clone(), None)
            };
            let eval_metadata = validate_table(std::slice::from_ref(&eval_batch))
                .map_err(|error| (status_of(&error), (&error).into()))?;
            let mut outcomes = Vec::with_capacity(eval_batch.num_rows());
            let scan = crate::check::engine::evaluate_table_with_references(
                bound.plan(),
                std::slice::from_ref(&eval_batch),
                &eval_metadata,
                references,
                budget,
                &mut |_context, tags| {
                    for tag in tags {
                        outcomes.push(tag?);
                    }
                    Ok(())
                },
            );
            if let Err(failure) = scan {
                return Err((status_of(failure.error()), engine_diagnostic(&failure)));
            }
            outcomes
                .into_iter()
                .map(|outcome| match outcome {
                    crate::core::outcome::RowOutcome::Fail => SelectorMatch::Match,
                    crate::core::outcome::RowOutcome::Pass => SelectorMatch::NoMatch,
                    crate::core::outcome::RowOutcome::Skip => SelectorMatch::Indeterminate,
                })
                .collect()
        }
    };
    let result: Arc<[SelectorMatch]> = result.into();
    memo.insert(check.node_key(), result.clone());
    Ok(result)
}

/// Selects schema fields with the generalized selector evaluator.
/// Returns `(selected, undecided)`; root sibling selectors intersect.
fn select_submitted_fields(
    kind: crate::reference::metadata::MetadataRuleKind,
    selectors: &[&TypedCheck],
    fields: &arrow_schema::Fields,
    dataset_name: Option<&str>,
    lengths: &[Option<i64>],
    results: &OperationResults<'_>,
    references: &crate::reference::define_xml::ReferenceData,
    budget: &Budget,
) -> Result<(Vec<usize>, bool), (ExecutionStatus, RuleDiagnostic)> {
    if selectors.is_empty() {
        let bytes = fields
            .len()
            .checked_mul(size_of::<usize>())
            .ok_or_else(|| {
                (
                    ExecutionStatus::Error,
                    output_diagnostic("selector working-set size overflow".to_string()),
                )
            })?;
        let permit = budget
            .reserve_working(bytes)
            .map_err(|error| (status_of(&error), (&error).into()))?;
        let selected: Vec<usize> = (0..fields.len()).collect();
        drop(permit);
        return Ok((selected, false));
    }
    let (batch, metadata, mut permit) =
        selector_schema_input(kind, fields, dataset_name, lengths, budget)
            .map_err(|error| (status_of(&error), (&error).into()))?;
    let vector_bytes = fields
        .len()
        .checked_mul(size_of::<SelectorMatch>() + size_of::<usize>())
        .ok_or_else(|| {
            (
                ExecutionStatus::Error,
                output_diagnostic("selector working-set size overflow".to_string()),
            )
        })?;
    permit
        .grow(vector_bytes)
        .map_err(|error| (status_of(&error), (&error).into()))?;
    let mut memo = HashMap::new();
    let mut matches = vec![SelectorMatch::Match; fields.len()];
    for selector in selectors {
        let selector_matches = eval_selector_matches(
            selector,
            &batch,
            &metadata,
            results,
            references,
            budget,
            &mut permit,
            &mut memo,
        )?;
        for (acc, selector) in matches.iter_mut().zip(selector_matches.iter()) {
            *acc = acc.and(*selector);
        }
    }
    let mut selected = Vec::with_capacity(fields.len());
    let mut undecided = false;
    for (index, result) in matches.into_iter().enumerate() {
        match result {
            SelectorMatch::Match => selected.push(index),
            SelectorMatch::NoMatch => {}
            SelectorMatch::Indeterminate => undecided = true,
        }
    }
    Ok((selected, undecided))
}

/// Resolves row-invariant `$id` outputs of a Dataset-sensitivity cell
/// finding, charging their owned copies to the finding permit.
fn cell_dataset_scalar_outputs(
    output_names: &[String],
    results: &OperationResults<'_>,
    list_outputs: &HashMap<String, Arc<crate::operations::StringList>>,
    operations: &[TypedOperation],
    target_entry: &crate::DatasetEntry<'_>,
    entries: &[crate::DatasetEntry<'_>],
    permit: &mut crate::core::budget::ResultPermit,
) -> Result<Vec<crate::rule::DatasetScalarValue>, (ExecutionStatus, RuleDiagnostic)> {
    let invalid = |message: String| {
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
    let mut scalar_values = Vec::new();
    for name in output_names {
        if !name.starts_with('$') {
            continue;
        }
        let Some(result) = results.get(name) else {
            return Err(invalid(format!(
                "output variable {name:?} is not a defined operation"
            )));
        };
        let payload = match result {
            EvaluatedOperation::Scalar(scalar) => scalar_payload_bytes(scalar.value()),
            EvaluatedOperation::TextList(_)
            | EvaluatedOperation::Distinct(crate::operations::TypedDistinctValues::Text(_)) => 0,
            EvaluatedOperation::Distinct(crate::operations::TypedDistinctValues::Numeric(
                members,
            )) => crate::rule::numeric_distinct_payload_bytes(members),
            EvaluatedOperation::Indeterminate => {
                crate::rule::term_columns::ABSENT_COLUMN_TEXT.len()
            }
            _ => {
                return Err(invalid(format!(
                    "output variable {name:?} cannot project in this fixed metadata rowspace"
                )));
            }
        };
        let source = scalar_source_dataset_id(name, operations, target_entry, entries);
        let bytes = size_of::<crate::rule::DatasetScalarValue>()
            + name.len()
            + source.map_or(0, str::len)
            + payload
            + 2 * crate::rule::OWNED_OVERHEAD;
        if let Err(error) = permit.grow(bytes) {
            return Err((status_of(&error), (&error).into()));
        }
        let value = match result {
            EvaluatedOperation::Scalar(scalar) => clone_scalar_output(scalar.value()),
            EvaluatedOperation::TextList(_)
            | EvaluatedOperation::Distinct(crate::operations::TypedDistinctValues::Text(_)) => {
                crate::OutputValue::StringList(
                    list_outputs
                        .get(name)
                        .expect("list outputs are prepared above")
                        .clone(),
                )
            }
            EvaluatedOperation::Distinct(crate::operations::TypedDistinctValues::Numeric(
                members,
            )) => crate::rule::numeric_distinct_output(members),
            EvaluatedOperation::Indeterminate => {
                crate::OutputValue::Text(crate::rule::term_columns::ABSENT_COLUMN_TEXT.to_string())
            }
            _ => unreachable!("unsupported outputs rejected before the reservation"),
        };
        scalar_values.push(crate::rule::DatasetScalarValue {
            name: Arc::from(name.as_str()),
            value,
            source_dataset_id: source.map(Arc::from),
        });
    }
    Ok(scalar_values)
}

fn grow_working_vec<T>(
    items: &mut Vec<T>,
    permit: &mut WorkingPermit,
) -> Result<(), EvaluationError> {
    if items.len() < items.capacity() {
        return Ok(());
    }
    let new_cap = items.capacity().saturating_mul(2).max(4);
    let additional = (new_cap - items.capacity())
        .checked_mul(size_of::<T>())
        .filter(|bytes| *bytes <= isize::MAX as usize)
        .ok_or_else(|| EvaluationError::CapacityExceeded {
            resource: crate::core::error::CapacityResource::WorkingSet,
            needed: usize::MAX,
            limit: isize::MAX as usize,
        })?;
    permit.grow(additional)?;
    items
        .try_reserve_exact(new_cap - items.capacity())
        .map_err(|_| EvaluationError::Backend {
            reason: "working buffer allocation failed".to_string(),
        })
}

/// Merges same-shaped per-field Dataset output projections in selected
/// field order. Equal cell texts share one contribution; their row
/// lists concatenate in field order and deduplicate exact physical row
/// origins.
fn merge_cell_dataset_outputs(
    per_field: Vec<Vec<crate::rule::DatasetOutputValue>>,
    permit: &mut crate::core::budget::ResultPermit,
    temp_permit: &mut WorkingPermit,
) -> Result<Vec<crate::rule::DatasetOutputValue>, (ExecutionStatus, RuleDiagnostic)> {
    let Some(first) = per_field.first() else {
        return Ok(Vec::new());
    };
    let output_count = first.len();
    let overflow = || {
        (
            ExecutionStatus::Error,
            output_diagnostic("dataset output size overflow".to_string()),
        )
    };
    let allocation_failed = || {
        (
            ExecutionStatus::Error,
            output_diagnostic("dataset output allocation failed".to_string()),
        )
    };
    let mut staging_bytes = output_count
        .checked_mul(size_of::<Vec<(&str, Vec<crate::RowOrigin>)>>() + size_of::<usize>())
        .ok_or_else(overflow)?;
    for output_index in 0..output_count {
        let mut contribution_count = 0usize;
        let mut row_count = 0usize;
        for field_values in &per_field {
            let output = &field_values[output_index];
            contribution_count = contribution_count
                .checked_add(output.contributions().len())
                .ok_or_else(overflow)?;
            row_count = row_count
                .checked_add(
                    output
                        .contributions()
                        .iter()
                        .map(|contribution| contribution.rows().len())
                        .sum::<usize>(),
                )
                .ok_or_else(overflow)?;
        }
        staging_bytes = staging_bytes
            .checked_add(
                contribution_count
                    .checked_mul(
                        size_of::<(&str, usize)>() + size_of::<(&str, Vec<crate::RowOrigin>)>(),
                    )
                    .and_then(|bytes| {
                        row_count
                            .checked_mul(size_of::<crate::RowOrigin>())
                            .and_then(|rows_bytes| bytes.checked_add(rows_bytes))
                    })
                    .ok_or_else(overflow)?,
            )
            .ok_or_else(overflow)?;
    }
    temp_permit
        .grow(staging_bytes)
        .map_err(|error| (status_of(&error), (&error).into()))?;

    let mut staged: Vec<Vec<(&str, Vec<crate::RowOrigin>)>> = Vec::new();
    staged
        .try_reserve_exact(output_count)
        .map_err(|_| allocation_failed())?;
    for output_index in 0..output_count {
        let mut contribution_count = 0usize;
        let mut row_count = 0usize;
        for field_values in &per_field {
            let output = &field_values[output_index];
            contribution_count = contribution_count
                .checked_add(output.contributions().len())
                .ok_or_else(overflow)?;
            row_count = row_count
                .checked_add(
                    output
                        .contributions()
                        .iter()
                        .map(|contribution| contribution.rows().len())
                        .sum::<usize>(),
                )
                .ok_or_else(overflow)?;
        }
        let mut counts: Vec<(&str, usize)> = Vec::new();
        counts
            .try_reserve_exact(contribution_count)
            .map_err(|_| allocation_failed())?;
        for field_values in &per_field {
            for contribution in field_values[output_index].contributions() {
                if let Some((_, max_rows)) = counts
                    .iter_mut()
                    .find(|(value, _)| *value == contribution.value())
                {
                    *max_rows = max_rows
                        .checked_add(contribution.rows().len())
                        .ok_or_else(overflow)?;
                } else {
                    counts.push((contribution.value(), contribution.rows().len()));
                }
            }
        }
        debug_assert_eq!(
            counts.iter().map(|(_, max_rows)| *max_rows).sum::<usize>(),
            row_count
        );

        let mut values: Vec<(&str, Vec<crate::RowOrigin>)> = Vec::new();
        values
            .try_reserve_exact(counts.len())
            .map_err(|_| allocation_failed())?;
        for (value, max_rows) in counts {
            let mut rows: Vec<crate::RowOrigin> = Vec::new();
            rows.try_reserve_exact(max_rows)
                .map_err(|_| allocation_failed())?;
            for field_values in &per_field {
                for contribution in field_values[output_index].contributions() {
                    if contribution.value() == value {
                        if rows.is_empty() {
                            rows.extend_from_slice(contribution.rows());
                        } else {
                            for row in contribution.rows() {
                                if !rows.contains(row) {
                                    rows.push(*row);
                                }
                            }
                        }
                    }
                }
            }
            debug_assert!(rows.len() <= max_rows);
            debug_assert_eq!(rows.capacity(), max_rows);
            values.push((value, rows));
        }
        debug_assert_eq!(values.capacity(), values.len());
        staged.push(values);
    }

    let mut final_bytes = output_count
        .checked_mul(size_of::<crate::rule::DatasetOutputValue>())
        .ok_or_else(overflow)?;
    let mut joined_lens = Vec::new();
    joined_lens
        .try_reserve_exact(output_count)
        .map_err(|_| allocation_failed())?;
    for (output_index, values) in staged.iter().enumerate() {
        let joined_len = values
            .iter()
            .enumerate()
            .try_fold(0usize, |total, (index, (value, _))| {
                total
                    .checked_add(crate::rule::report::escaped_len(value))
                    .and_then(|total| total.checked_add(usize::from(index > 0) * 2))
            })
            .ok_or_else(overflow)?;
        joined_lens.push(joined_len);
        let contribution_bytes = values
            .iter()
            .try_fold(0usize, |total, (value, rows)| {
                total
                    .checked_add(size_of::<crate::rule::DatasetContributor>())
                    .and_then(|total| {
                        rows.len()
                            .checked_mul(size_of::<crate::RowOrigin>())
                            .and_then(|rows_bytes| total.checked_add(rows_bytes))
                    })
                    .and_then(|total| {
                        value
                            .len()
                            .checked_add(crate::rule::OWNED_OVERHEAD)
                            .and_then(|value_bytes| total.checked_add(value_bytes))
                    })
            })
            .ok_or_else(overflow)?;
        final_bytes = final_bytes
            .checked_add(
                first[output_index]
                    .name()
                    .len()
                    .checked_add(crate::rule::OWNED_OVERHEAD)
                    .ok_or_else(overflow)?,
            )
            .and_then(|total| {
                joined_len
                    .checked_add(crate::rule::OWNED_OVERHEAD)
                    .and_then(|joined_bytes| total.checked_add(joined_bytes))
            })
            .and_then(|total| total.checked_add(contribution_bytes))
            .ok_or_else(overflow)?;
    }
    permit
        .grow(final_bytes)
        .map_err(|error| (status_of(&error), (&error).into()))?;

    let mut merged = Vec::new();
    merged
        .try_reserve_exact(output_count)
        .map_err(|_| allocation_failed())?;
    for (output_index, values) in staged.into_iter().enumerate() {
        let name = first[output_index].name();
        let joined_len = joined_lens[output_index];
        let mut joined = String::new();
        joined
            .try_reserve_exact(joined_len)
            .map_err(|_| allocation_failed())?;
        let mut contributions = Vec::new();
        contributions
            .try_reserve_exact(values.len())
            .map_err(|_| allocation_failed())?;
        for (index, (value, rows)) in values.into_iter().enumerate() {
            if index > 0 {
                joined.push_str(", ");
            }
            crate::rule::report::escape_into(value, &mut joined);
            let rows = if rows.capacity() > rows.len() {
                let mut exact_rows = Vec::new();
                exact_rows
                    .try_reserve_exact(rows.len())
                    .map_err(|_| allocation_failed())?;
                exact_rows.extend_from_slice(&rows);
                exact_rows
            } else {
                rows
            };
            debug_assert_eq!(rows.capacity(), rows.len());
            contributions.push(crate::rule::DatasetContributor {
                value: Arc::from(value),
                rows,
                source_dataset_id: None,
            });
        }
        debug_assert_eq!(joined.len(), joined_len);
        merged.push(crate::rule::DatasetOutputValue {
            name: Arc::from(name),
            value: joined,
            contributions,
            source_dataset_id: None,
        });
    }
    Ok(merged)
}

/// Evaluates a `Value Check with Dataset Metadata` over the target
/// table's cells. Schema-only subtrees select fields through the
/// Kleene selector evaluator; row-value subtrees bind once per selected
/// field against that field's projected cell schema with the admitted
/// scalar/set operation results. The projected layout is the shared
/// `(variable_name, variable_value, row_number)` cell shape plus the
/// submission dataset's declared name when consumed. `Record`
/// sensitivity reports per-cell findings. `Dataset` sensitivity scans
/// every selected field independently, merges distinct failing rows in
/// original row order, and merges each field's whole-column output
/// contributions in schema-field order.
pub(super) fn evaluate_cell_dataset_metadata_target<F, E>(
    rule: &TypedRule,
    target_entry: &crate::DatasetEntry<'_>,
    inventory: &crate::core::dataset::Inventory<'_>,
    references: &crate::reference::define_xml::ReferenceData,
    budget: &Budget,
    cache: &mut crate::rule::TableCache<F>,
) -> Result<RuleReport, E>
where
    F: FnMut(&str) -> Result<Option<Vec<RecordBatch>>, E>,
{
    let dataset_id = target_entry.id();
    let rule_id = rule.id.clone();
    let fail = |status: ExecutionStatus, diagnostic: RuleDiagnostic| {
        RuleReport::failure(dataset_id, rule_id.clone(), status, diagnostic)
    };
    let unsupported = |path: &str, message: String| {
        fail(
            ExecutionStatus::Unsupported,
            RuleDiagnostic {
                code: "unsupported",
                message,
                path: Some(path.to_string()),
                line: None,
                column: None,
            },
        )
    };
    for (rejected, path) in [
        (!rule.matches.is_empty(), "Match Datasets"),
        (
            !matches!(rule.sensitivity, Sensitivity::Record | Sensitivity::Dataset),
            "Sensitivity",
        ),
    ] {
        if rejected {
            return Ok(unsupported(
                path,
                format!(
                    "the typed pipeline does not implement {path} on a Value Check with Dataset Metadata yet"
                ),
            ));
        }
    }

    let partition = crate::rule::ir::partition_submitted_cell_check(
        crate::reference::metadata::MetadataRuleKind::CellDatasetMetadata,
        &rule.check,
        &|_| false,
        None,
    );
    if partition.values.is_empty() {
        return Ok(unsupported(
            "Check",
            "the typed pipeline does not implement this Check shape on a Value Check with Dataset Metadata yet".to_string(),
        ));
    }
    let columns = crate::reference::metadata::metadata_columns(
        crate::reference::metadata::MetadataRuleKind::CellDatasetMetadata,
    );
    if rule.sensitivity == Sensitivity::Dataset
        && let Some(name) = rule
            .output_variables
            .iter()
            .find(|name| name.as_str() == "row_number")
    {
        return Ok(unsupported(
            "Outcome.Output Variables",
            format!(
                "a Value Check with Dataset Metadata at Dataset sensitivity does not adopt {name:?} as an output"
            ),
        ));
    }
    if let Some(name) = rule
        .output_variables
        .iter()
        .find(|name| !name.starts_with('$') && !columns.contains(&name.as_str()))
    {
        return Ok(unsupported(
            "Outcome.Output Variables",
            format!(
                "output variable {name:?} is not a metadata column of a Value Check with Dataset Metadata"
            ),
        ));
    }

    let mut names = Vec::new();
    typed_check_column_names(&rule.check, &mut names);
    let consumed = |column: &str| {
        names
            .iter()
            .chain(rule.output_variables.iter())
            .any(|name| name == column)
    };
    let extras = crate::rule::metadata_check::submitted::Extras {
        dataset_name: consumed("dataset_name"),
        data_type: false,
        length: false,
        value_length: false,
    };

    // Operation inputs resolve before the table load: reference-backed
    // inputs first, then inventory/schema inputs in operation
    // declaration order. The DAG itself may compose several list operations.
    if let Some((status, diagnostic)) = preflight_target_operations(
        &rule.operations,
        *target_entry,
        inventory.entries(),
        references,
        budget,
        false,
    ) {
        return Ok(fail(status, diagnostic));
    }

    // The submission dataset's declared name resolves before the load
    // when consumed — uppercased, never derived from the file id or
    // domain.
    let dataset_name = if extras.dataset_name {
        let name = match crate::reference::metadata::submission_name(*target_entry) {
            Ok(name) => name,
            Err(error) => {
                return Ok(crate::rule::metadata_failure(error, None, &fail));
            }
        };
        Some(name.to_ascii_uppercase())
    } else {
        None
    };

    // The scan reads the target regardless of the operations. Clone
    // its batch handles before evaluation because table-reading
    // operation results borrow the shared cache.
    if cache.get(dataset_id)?.is_none() {
        return Ok(fail(
            ExecutionStatus::Incomplete,
            RuleDiagnostic {
                code: "missing_input",
                message: "the target dataset table was not provided".to_string(),
                path: None,
                line: None,
                column: None,
            },
        ));
    }
    let target_batches_owned = cache
        .table(dataset_id)
        .expect("the target table was fetched above")
        .to_vec();
    let results = match evaluate_metadata_operations(
        rule,
        target_entry,
        inventory,
        references,
        budget,
        cache,
        &fail,
    )? {
        Ok(results) => results,
        Err(report) => return Ok(report),
    };

    let batches = target_batches_owned.as_slice();
    let _table = match crate::rule::metadata_check::cell::validate_source_fields(
        *target_entry,
        batches,
        &fail,
    ) {
        Ok(table) => table,
        Err(report) => return Ok(report),
    };
    let fields = batches[0].schema().fields().clone();

    let (selected, undecided) = match select_submitted_fields(
        crate::reference::metadata::MetadataRuleKind::CellDatasetMetadata,
        &partition.selectors,
        &fields,
        dataset_name.as_deref(),
        &[],
        &results,
        references,
        budget,
    ) {
        Ok(selected) => selected,
        Err((status, diagnostic)) => return Ok(fail(status, diagnostic)),
    };
    let has_rows = batches.iter().any(|batch| batch.num_rows() > 0);
    if undecided {
        return Ok(RuleReport {
            rule_metadata: crate::RuleMetadata::default(),
            rule_id: rule.id.clone(),
            dataset_id: dataset_id.to_string(),
            status: ExecutionStatus::Succeeded,
            outcome: Some(CheckOutcome::Skip),
            diagnostic: Some(crate::rule::skip_diagnostic(has_rows)),
            result_permit: None,
            matched_dataset_id: None,
            findings: match rule.sensitivity {
                Sensitivity::Dataset => crate::rule::Findings::Dataset(None),
                _ => crate::rule::Findings::Record(Vec::new()),
            },
        });
    }
    if selected.is_empty() {
        return Ok(RuleReport {
            rule_metadata: crate::RuleMetadata::default(),
            rule_id: rule.id.clone(),
            dataset_id: dataset_id.to_string(),
            status: ExecutionStatus::Succeeded,
            outcome: Some(CheckOutcome::Skip),
            diagnostic: Some(if has_rows {
                RuleDiagnostic {
                    code: "no_matching_columns",
                    message: "the field selector matched no submitted column".to_string(),
                    path: None,
                    line: None,
                    column: None,
                }
            } else {
                crate::rule::skip_diagnostic(false)
            }),
            result_permit: None,
            matched_dataset_id: None,
            findings: match rule.sensitivity {
                Sensitivity::Dataset => crate::rule::Findings::Dataset(None),
                _ => crate::rule::Findings::Record(Vec::new()),
            },
        });
    }

    let value_check = submitted_cell_value_check(&partition, &rule.check);
    let lengths: Vec<Option<i64>> = Vec::new();
    let list_outputs = match prepare_output_lists(&rule.output_variables, &results, budget) {
        Ok(lists) => lists,
        Err(diagnostic) => return Ok(fail(ExecutionStatus::Error, diagnostic)),
    };

    if rule.sensitivity == Sensitivity::Dataset {
        // Every selected field scans independently through the same
        // projected cell shape. Failing row coordinates merge across
        // fields, while output contributions concatenate in selected
        // field (schema) order rather than global row order.
        let context = crate::rule::metadata_check::submitted::Projection {
            extras,
            dataset_name: dataset_name.as_deref(),
            lengths: &lengths,
            fields: &fields,
        };
        let capacity = |limit: usize| EvaluationError::CapacityExceeded {
            resource: crate::core::error::CapacityResource::WorkingSet,
            needed: usize::MAX,
            limit,
        };
        let mut collector = match crate::rule::DatasetCollector::new(budget) {
            Ok(collector) => collector,
            Err(error) => return Ok(fail(status_of(&error), (&error).into())),
        };
        let multi_field = selected.len() > 1;
        let mut temp_permit = match budget.reserve_working(0) {
            Ok(permit) => permit,
            Err(error) => return Ok(fail(status_of(&error), (&error).into())),
        };
        let mut working_failing_rows: Vec<crate::RowOrigin> = Vec::new();
        let mut scan_saw_rows = false;
        let mut scan_saw_skip = false;
        let per_field_slots = match selected
            .len()
            .checked_mul(size_of::<Vec<crate::rule::DatasetOutputValue>>())
            .filter(|bytes| *bytes <= isize::MAX as usize)
            .ok_or_else(|| capacity(isize::MAX as usize))
        {
            Ok(bytes) => bytes,
            Err(error) => return Ok(fail(status_of(&error), (&error).into())),
        };
        if multi_field && let Err(error) = temp_permit.grow(per_field_slots) {
            return Ok(fail(status_of(&error), (&error).into()));
        }
        let mut per_field_outputs =
            Vec::with_capacity(if multi_field { selected.len() } else { 0 });
        let mut single_outputs = None;
        for &field_index in &selected {
            let (schema, base_metadata) = crate::rule::metadata_check::submitted::projected_schema(
                &fields[field_index],
                extras,
            );
            let bound = match bind_check(&value_check, &results, None, &base_metadata, budget) {
                Ok(bound) => bound,
                Err(error) => {
                    let (status, diagnostic) = check_bind_failure(error);
                    return Ok(fail(status, diagnostic));
                }
            };
            let mut projected = Vec::with_capacity(batches.len());
            let mut permits = Vec::with_capacity(batches.len());
            let mut global_base = 0usize;
            for batch in batches {
                let source_rows = batch.num_rows();
                let projected_base =
                    match crate::rule::metadata_check::submitted::project_submitted_column(
                        batch.column(field_index).clone(),
                        fields[field_index].name(),
                        field_index,
                        global_base,
                        batch.num_rows(),
                        &schema,
                        &context,
                        budget,
                    ) {
                        Ok((batch, permit)) => (batch, permit),
                        Err(error) => return Ok(fail(status_of(&error), (&error).into())),
                    };
                let (base, mut permit) = projected_base;
                let batch = if bound.has_projections() {
                    let projected_batch = match bound.project_batch(&base, budget) {
                        Ok(projected) => projected,
                        Err(error) => return Ok(fail(status_of(&error), (&error).into())),
                    };
                    let (projected, projection_permit) = projected_batch.into_parts();
                    permit.absorb(projection_permit);
                    projected
                } else {
                    base
                };
                projected.push(batch);
                permits.push(permit);
                global_base = match global_base.checked_add(source_rows) {
                    Some(base) => base,
                    None => {
                        let error = capacity(i64::MAX as usize);
                        return Ok(fail(status_of(&error), (&error).into()));
                    }
                };
            }
            let metadata = if bound.has_projections() {
                match validate_table(std::slice::from_ref(&projected[0])) {
                    Ok(metadata) => metadata,
                    Err(error) => return Ok(fail(status_of(&error), (&error).into())),
                }
            } else {
                base_metadata
            };
            let failures_before = if multi_field {
                working_failing_rows.len()
            } else {
                collector.failing_rows.len()
            };
            let result = if multi_field {
                crate::check::engine::evaluate_table_with_references(
                    bound.plan(),
                    &projected,
                    &metadata,
                    references,
                    budget,
                    &mut |context, tags| {
                        scan_saw_rows = true;
                        for (row, tag) in tags.enumerate() {
                            match tag? {
                                crate::core::outcome::RowOutcome::Fail => {
                                    grow_working_vec(&mut working_failing_rows, &mut temp_permit)?;
                                    working_failing_rows.push(crate::RowOrigin {
                                        batch_ordinal: context.batch_ordinal,
                                        row_in_batch: row,
                                        global_row: context.global_base + row,
                                    });
                                }
                                crate::core::outcome::RowOutcome::Skip => scan_saw_skip = true,
                                crate::core::outcome::RowOutcome::Pass => {}
                            }
                        }
                        Ok(())
                    },
                )
            } else {
                crate::check::engine::evaluate_table_with_references(
                    bound.plan(),
                    &projected,
                    &metadata,
                    references,
                    budget,
                    &mut |context, tags| collector.on_span(context, tags),
                )
            };
            if let Err(failure) = result {
                return Ok(fail(
                    status_of(failure.error()),
                    engine_diagnostic(&failure),
                ));
            }
            let failure_count = if multi_field {
                working_failing_rows.len()
            } else {
                collector.failing_rows.len()
            };
            if failure_count > failures_before {
                let column_output_names: Vec<String> = rule
                    .output_variables
                    .iter()
                    .filter(|name| !name.starts_with('$'))
                    .cloned()
                    .collect();
                if multi_field {
                    let values = match crate::rule::project_dataset_outputs_working(
                        &column_output_names,
                        target_entry.domain(),
                        &projected,
                        &metadata,
                        budget,
                        &mut temp_permit,
                    ) {
                        Ok(values) => values,
                        Err((status, diagnostic)) => return Ok(fail(status, diagnostic)),
                    };
                    per_field_outputs.push(values);
                } else {
                    let values = match crate::rule::project_dataset_outputs(
                        &column_output_names,
                        target_entry.domain(),
                        &projected,
                        &metadata,
                        budget,
                        &mut collector.permit,
                    ) {
                        Ok(values) => values,
                        Err((status, diagnostic)) => return Ok(fail(status, diagnostic)),
                    };
                    single_outputs = Some(values);
                }
            }
            drop(permits);
        }

        collector.saw_rows |= scan_saw_rows;
        collector.saw_skip |= scan_saw_skip;
        if multi_field {
            working_failing_rows.sort_unstable_by_key(|origin| {
                (origin.global_row, origin.batch_ordinal, origin.row_in_batch)
            });
            working_failing_rows.dedup();
            let bytes = match working_failing_rows
                .len()
                .checked_mul(size_of::<crate::RowOrigin>())
                .filter(|bytes| *bytes <= isize::MAX as usize)
                .ok_or_else(|| capacity(isize::MAX as usize))
            {
                Ok(bytes) => bytes,
                Err(error) => return Ok(fail(status_of(&error), (&error).into())),
            };
            if let Err(error) = collector.permit.grow(bytes) {
                return Ok(fail(status_of(&error), (&error).into()));
            }
            let mut failing_rows = Vec::with_capacity(working_failing_rows.len());
            failing_rows.extend(working_failing_rows.iter().copied());
            collector.failing_rows = failing_rows;
            drop(working_failing_rows);
        }
        let saw_fail = !collector.failing_rows.is_empty();
        let outcome =
            crate::rule::aggregate_outcome(saw_fail, collector.saw_rows, collector.saw_skip);
        if !saw_fail {
            return Ok(RuleReport {
                rule_metadata: crate::RuleMetadata::default(),
                rule_id: rule.id.clone(),
                dataset_id: dataset_id.to_string(),
                status: ExecutionStatus::Succeeded,
                outcome: Some(outcome),
                diagnostic: (outcome == CheckOutcome::Skip)
                    .then(|| crate::rule::skip_diagnostic(collector.saw_rows)),
                result_permit: None,
                matched_dataset_id: None,
                findings: crate::rule::Findings::Dataset(None),
            });
        }
        if !multi_field {
            collector.failing_rows.sort_unstable_by_key(|origin| {
                (origin.global_row, origin.batch_ordinal, origin.row_in_batch)
            });
            collector.failing_rows.dedup();
        }
        let values = if multi_field {
            let values = match merge_cell_dataset_outputs(
                per_field_outputs,
                &mut collector.permit,
                &mut temp_permit,
            ) {
                Ok(values) => values,
                Err((status, diagnostic)) => return Ok(fail(status, diagnostic)),
            };
            drop(temp_permit);
            values
        } else {
            single_outputs.unwrap_or_default()
        };
        let scalar_values = match cell_dataset_scalar_outputs(
            &rule.output_variables,
            &results,
            &list_outputs,
            &rule.operations,
            target_entry,
            inventory.entries(),
            &mut collector.permit,
        ) {
            Ok(values) => values,
            Err((status, diagnostic)) => return Ok(fail(status, diagnostic)),
        };
        let shared = dataset_id.len()
            + rule.message.len()
            + 2 * crate::rule::OWNED_OVERHEAD
            + size_of::<crate::rule::DatasetFinding>();
        if let Err(error) = collector.permit.grow(shared) {
            return Ok(fail(status_of(&error), (&error).into()));
        }
        let crate::rule::DatasetCollector {
            permit,
            failing_rows,
            ..
        } = collector;
        return Ok(RuleReport {
            rule_metadata: crate::RuleMetadata::default(),
            rule_id: rule.id.clone(),
            dataset_id: dataset_id.to_string(),
            status: ExecutionStatus::Succeeded,
            outcome: Some(CheckOutcome::Fail),
            diagnostic: None,
            result_permit: Some(permit),
            matched_dataset_id: None,
            findings: crate::rule::Findings::Dataset(Some(crate::rule::DatasetFinding {
                dataset_id: std::sync::Arc::from(dataset_id),
                message: std::sync::Arc::from(rule.message.as_str()),
                failing_rows,
                matched_rows: Vec::new(),
                values,
                scalar_values,
                variable_findings: Vec::new(),
            })),
        });
    }

    let mut projected_schemas = Vec::with_capacity(selected.len());
    let mut metadatas = Vec::with_capacity(selected.len());
    for &field_index in &selected {
        let (schema, metadata) =
            crate::rule::metadata_check::submitted::projected_schema(&fields[field_index], extras);
        projected_schemas.push(schema);
        metadatas.push(metadata);
    }
    let mut bounds = Vec::with_capacity(selected.len());
    for metadata in &metadatas {
        match bind_check(&value_check, &results, None, metadata, budget) {
            Ok(bound) => bounds.push(bound),
            Err(error) => {
                let (status, diagnostic) = check_bind_failure(error);
                return Ok(fail(status, diagnostic));
            }
        }
    }
    let operation_outputs =
        match cell_define_operation_outputs(&rule.output_variables, &results, &list_outputs) {
            Ok(outputs) => outputs,
            Err(diagnostic) => return Ok(fail(ExecutionStatus::Error, diagnostic)),
        };
    let mut config = Vec::with_capacity(rule.output_variables.len());
    for name in &rule.output_variables {
        if let Some(output) = operation_outputs.get(name) {
            config.push(output.clone());
        } else if let Some(&index) = metadatas[0].name_to_index.get(name.as_str()) {
            config.push(ResolvedOutput::Column(index));
        } else {
            return Ok(fail(
                ExecutionStatus::Error,
                output_diagnostic(format!(
                    "output variable {name:?} is not present in the dataset"
                )),
            ));
        }
    }
    let configs: Vec<Vec<ResolvedOutput<'_>>> = vec![config; selected.len()];

    let context = crate::rule::metadata_check::submitted::Projection {
        extras,
        dataset_name: dataset_name.as_deref(),
        lengths: &lengths,
        fields: &fields,
    };

    // Preflight evaluator metadata against the same zero-row projected
    // shape the scan composes. Scalar operation consumption can append
    // broadcast columns, so the base cell metadata alone is not always
    // the evaluator schema.
    let mut base_metadatas = metadatas.into_iter();
    let mut scan_metadatas = Vec::with_capacity(selected.len());
    for (slot, (&field_index, bound)) in selected.iter().zip(bounds.iter()).enumerate() {
        let base_metadata = base_metadatas
            .next()
            .expect("one metadata entry per selected field");
        if !bound.has_projections() {
            scan_metadatas.push(base_metadata);
            continue;
        }
        let zero_column = arrow_array::new_null_array(fields[field_index].data_type(), 0);
        let (zero_base, _zero_base_permit) =
            match crate::rule::metadata_check::submitted::project_submitted_column(
                zero_column,
                fields[field_index].name(),
                field_index,
                0,
                0,
                &projected_schemas[slot],
                &context,
                budget,
            ) {
                Ok(projected) => projected,
                Err(error) => return Ok(fail(status_of(&error), (&error).into())),
            };
        let zero_projected = match bound.project_batch(&zero_base, budget) {
            Ok(projected) => projected,
            Err(error) => return Ok(fail(status_of(&error), (&error).into())),
        };
        match validate_table(std::slice::from_ref(zero_projected.batch())) {
            Ok(metadata) => scan_metadatas.push(metadata),
            Err(error) => return Ok(fail(status_of(&error), (&error).into())),
        }
    }

    let mut evaluators = Vec::with_capacity(selected.len());
    for (slot, bound) in bounds.iter().enumerate() {
        match crate::check::engine::TableEvaluator::new(bound.plan(), &scan_metadatas[slot], budget)
        {
            Ok(evaluator) => evaluators.push(evaluator),
            Err(failure) => {
                return Ok(fail(
                    status_of(failure.error()),
                    engine_diagnostic(&failure),
                ));
            }
        }
    }

    let project = |scan_slot: usize,
                   field_index: usize,
                   column: ArrayRef,
                   name: &str,
                   global_base: usize,
                   rows: usize,
                   schema: &arrow_schema::SchemaRef,
                   budget: &Budget| {
        let (base, mut permit) = crate::rule::metadata_check::submitted::project_submitted_column(
            column,
            name,
            field_index,
            global_base,
            rows,
            schema,
            &context,
            budget,
        )?;
        let bound = &bounds[scan_slot];
        if !bound.has_projections() {
            return Ok((base, permit));
        }
        let projected = bound.project_batch(&base, budget)?;
        let (projected, projection_permit) = projected.into_parts();
        permit.absorb(projection_permit);
        Ok((projected, permit))
    };
    let report = crate::rule::metadata_check::cell::scan_cells(
        *target_entry,
        batches,
        &fields,
        selected.iter().copied(),
        &mut evaluators,
        &configs,
        &projected_schemas,
        &rule.output_variables,
        &rule.message,
        rule.id.clone(),
        budget,
        &fail,
        project,
    );
    Ok(report)
}

/// Preflights the Define-backed variable metadata inputs in operation
/// declaration order. The generic DAG performs the same lookup for the
/// values used by checks and outputs; this focused pass exists only to
/// preserve the cell driver's distinct diagnostics and their position
/// before any table read.
pub(super) fn cell_define_input_failure(
    operations: &[TypedOperation],
    target_entry: &crate::DatasetEntry<'_>,
    define: &crate::reference::define_xml::DefineMetadata,
    define_dataset: &crate::reference::define_xml::DefineDataset,
) -> Option<RuleDiagnostic> {
    for operation in operations {
        let OperationKind::DefineVariableMetadata { name, attribute } = &operation.kind else {
            continue;
        };
        let expanded = match crate::core::name::expand_name(name.clone(), target_entry.domain()) {
            Ok(expanded) => expanded,
            Err(name) => {
                return Some(RuleDiagnostic {
                    code: "unresolved_reference",
                    message: format!(
                        "variable {name:?} uses the `--` domain prefix but the dataset carries \
                         no domain attribute"
                    ),
                    path: Some(operation.path.clone()),
                    line: None,
                    column: None,
                });
            }
        };
        match crate::operations::define_attribute(
            define,
            define_dataset,
            &expanded,
            attribute.key(),
        ) {
            Ok(_) => {}
            Err(crate::operations::DefineLookupError::VariableNotFound) => {
                return Some(RuleDiagnostic {
                    code: "define_variable_not_found",
                    message: format!(
                        "variable {expanded:?} is not in the resolved Define-XML ItemGroupDef"
                    ),
                    path: Some(operation.path.clone()),
                    line: None,
                    column: None,
                });
            }
            Err(crate::operations::DefineLookupError::CodeListNotFound) => {
                let oid = define_dataset
                    .variable_named(&expanded)
                    .and_then(|variable| variable.codelist_oid())
                    .unwrap_or_default();
                return Some(RuleDiagnostic {
                    code: "missing_reference",
                    message: format!(
                        "variable {expanded:?} CodeListRef {oid:?} names no declared CodeList"
                    ),
                    path: Some(operation.path.clone()),
                    line: None,
                    column: None,
                });
            }
            Err(_) => unreachable!("the group resolved and the attribute is validated"),
        }
    }
    None
}

/// Resolves the row-invariant operation outputs a cell-Define finding
/// can carry. Scalar results report their typed value directly, an
/// indeterminate result carries the shared absent-column sentinel, and
/// whole-table text lists/text distinct sets share the prepared `Arc`
/// list. Numeric distinct and row/group-aligned shapes have no output
/// projection in this fixed rowspace.
pub(super) fn cell_define_operation_outputs<'a>(
    output_names: &[String],
    results: &'a OperationResults<'a>,
    lists: &'a HashMap<String, Arc<crate::operations::StringList>>,
) -> Result<HashMap<String, ResolvedOutput<'a>>, RuleDiagnostic> {
    let mut resolved = HashMap::new();
    for name in output_names {
        if !name.starts_with('$') {
            continue;
        }
        let result = results.get(name).ok_or_else(|| {
            output_diagnostic(format!(
                "output variable {name:?} is not a declared operation result"
            ))
        })?;
        let output = match result {
            EvaluatedOperation::Scalar(scalar) => ResolvedOutput::Scalar {
                value: scalar.value(),
                source_dataset_id: None,
            },
            EvaluatedOperation::Distinct(crate::operations::TypedDistinctValues::Text(_))
            | EvaluatedOperation::TextList(_) => ResolvedOutput::StringList(
                lists.get(name).expect("list outputs are prepared above"),
            ),
            EvaluatedOperation::Distinct(crate::operations::TypedDistinctValues::Numeric(
                members,
            )) => ResolvedOutput::NumericList {
                members,
                source_dataset_id: None,
            },
            // An input the operation reads is absent, so no truthful
            // scalar/list value exists. The finding reports the same
            // sentinel as an absent physical output column.
            EvaluatedOperation::Indeterminate => {
                ResolvedOutput::Text(Some(crate::rule::term_columns::ABSENT_COLUMN_TEXT))
            }
            _ => {
                return Err(output_diagnostic(format!(
                    "output variable {name:?} cannot project in this fixed metadata rowspace"
                )));
            }
        };
        if resolved.insert(name.clone(), output).is_some() {
            return Err(output_diagnostic(format!(
                "output variable {name:?} resolves to a duplicate output"
            )));
        }
    }
    Ok(resolved)
}

/// Builds one scanned field's executable plan for the admitted
/// Library value check. The field's meta leaves compile to embedded
/// constant outcomes — the codelist membership is the conditioned
/// eligibility, the `library_variable_ccode_values` presence the
/// candidate terms' presence, and the terms leaf the vacuous constant
/// when no candidate list resolves — constant-folded, so the Boolean
/// composition's outcome propagation is unchanged. The terms leaf with
/// candidates binds the field's sorted list; `variable_value` leaves
/// bind row-wise against the projected schema.
pub(super) fn build_cell_library_plan(
    check: &TypedCheck,
    eligible: bool,
    has_candidates: bool,
    terms: Option<&Arc<crate::check::membership::SortedList>>,
    metadata: &crate::check::engine::TableMetadata,
    budget: &Budget,
) -> Result<crate::check::plan::Plan, CheckBindError> {
    fn walk(
        check: &TypedCheck,
        eligible: bool,
        has_candidates: bool,
        terms: Option<&Arc<crate::check::membership::SortedList>>,
        metadata: &crate::check::engine::TableMetadata,
        budget: &Budget,
        memo: &mut HashMap<(u8, *const ()), crate::check::plan::Plan>,
    ) -> Result<crate::check::plan::Plan, CheckBindError> {
        if let Some(plan) = memo.get(&check.node_key()) {
            return Ok(plan.clone());
        }
        let constant = |holds: bool| {
            crate::check::plan::Plan::constant_outcome(if holds {
                crate::core::outcome::RowOutcome::Fail
            } else {
                crate::core::outcome::RowOutcome::Pass
            })
        };
        let projection = crate::reference::metadata::MetadataRuleKind::CellLibrary;
        let resolve_list =
            |name: &str| terms.filter(|_| has_candidates && projection.has_text_list_input(name));
        let bind_residual =
            |leaf: &TypedCheck| -> Result<crate::check::plan::Plan, CheckBindError> {
                let empty_results = OperationResults::empty();
                let bound = bind_check(leaf, &empty_results, None, metadata, budget)?;
                Ok(bound.plan().clone())
            };
        let plan = match check {
            TypedCheck::All(children) => {
                let mut plans = Vec::with_capacity(children.len());
                for child in children.iter() {
                    plans.push(walk(
                        child,
                        eligible,
                        has_candidates,
                        terms,
                        metadata,
                        budget,
                        memo,
                    )?);
                }
                crate::check::plan::Plan::all(plans)
            }
            TypedCheck::Any(children) => {
                let mut plans = Vec::with_capacity(children.len());
                for child in children.iter() {
                    plans.push(walk(
                        child,
                        eligible,
                        has_candidates,
                        terms,
                        metadata,
                        budget,
                        memo,
                    )?);
                }
                crate::check::plan::Plan::any(plans)
            }
            TypedCheck::Not(child) => crate::check::plan::Plan::not(walk(
                child,
                eligible,
                has_candidates,
                terms,
                metadata,
                budget,
                memo,
            )?),
            TypedCheck::Presence {
                name: NameRef::Column(column),
                ..
            } if projection.has_text_list_input(column) => constant(resolve_list(column).is_some()),
            TypedCheck::Membership {
                name,
                values: crate::rule::ir::MembershipValues::MetadataList(input),
                mode: mode @ crate::check::membership::MembershipMode::Whole { negated, .. },
                literal,
            } => match resolve_list(input) {
                Some(list) => bind_residual(&TypedCheck::Membership {
                    name: name.clone(),
                    values: crate::rule::ir::MembershipValues::Computed(
                        crate::check::membership::MembershipList::Text(Arc::clone(list)),
                    ),
                    mode: *mode,
                    literal: *literal,
                })?,
                None => constant(*negated),
            },
            TypedCheck::Membership { .. } => constant(eligible),
            TypedCheck::StringCheck(leaf) => {
                match leaf.substring_candidate_column().and_then(resolve_list) {
                    Some(list) => {
                        let mut leaf = leaf.clone();
                        leaf.bind_substring_candidates(Arc::clone(list));
                        bind_residual(&TypedCheck::StringCheck(leaf))?
                    }
                    None => constant(true),
                }
            }
            residual => bind_residual(residual)?,
        };
        memo.insert(check.node_key(), plan.clone());
        Ok(plan)
    }

    walk(
        check,
        eligible,
        has_candidates,
        terms,
        metadata,
        budget,
        &mut HashMap::new(),
    )
}

/// Evaluates one target dataset for a `Value Check against Library
/// Metadata` rule. Like the Define cell check there is no selector
/// split: every raw field scans and the check evaluates row-wise over
/// the projected `(variable_name, variable_value, row_number)` cells.
/// References resolve before any table read — the Library, the domain,
/// then the operation's conditioned CT packages; every scanned field
/// then resolves its Library variable's single linked codelist code,
/// and the check's meta leaves compile to constants or bind the
/// field's candidate term list. Outputs resolve per scanned field: the
/// borrowed codelist code and the conditioned codelist's submission
/// value — typed null when the variable is unlinked or ineligible.
pub(super) fn evaluate_cell_library_target<F, E>(
    rule: &TypedRule,
    target_entry: &crate::DatasetEntry<'_>,
    references: &crate::reference::define_xml::ReferenceData,
    budget: &Budget,
    cache: &mut crate::rule::TableCache<F>,
) -> Result<RuleReport, E>
where
    F: FnMut(&str) -> Result<Option<Vec<RecordBatch>>, E>,
{
    let dataset_id = target_entry.id();
    let rule_id = rule.id.clone();
    let fail = |status: ExecutionStatus, diagnostic: RuleDiagnostic| {
        RuleReport::failure(dataset_id, rule_id.clone(), status, diagnostic)
    };
    if let Some(issue) = crate::rule::ir::cell_library_capability_issue(rule) {
        return Ok(capability_failure(issue, &fail));
    }
    let check_ids = rule.check.operation_references();
    let operation = match (check_ids.split_first(), rule.operations.as_slice()) {
        (Some((id, rest)), operations) if rest.iter().all(|other| other == id) => {
            operations.iter().find(|operation| operation.id == *id)
        }
        (None, [operation]) => Some(operation),
        _ => None,
    }
    .expect("the Library capability gate selects one operation");
    let OperationKind::CtList(
        query @ crate::operations::CtListQuery::Attributes { conditions, .. },
    ) = &operation.kind
    else {
        unreachable!("the Library capability gate admits only codelist attribute operations")
    };
    // References resolve before any table read: the Library, the
    // domain, then the conditioned CT packages.
    let resolution = match crate::reference::metadata::table_library(*target_entry, references) {
        Ok(resolution) => resolution,
        Err(error) => {
            return Ok(crate::rule::metadata_check::metadata_failure(
                error, None, &fail,
            ));
        }
    };
    let Some(library) = resolution.get() else {
        return Ok(fail(
            ExecutionStatus::Incomplete,
            RuleDiagnostic {
                code: "missing_library",
                message: resolution.missing_message().unwrap_or_else(|| {
                    "the rule requires a CDISC Library reference that was not provided".to_string()
                }),
                path: None,
                line: None,
                column: None,
            },
        ));
    };
    let Some(domain) = target_entry.domain().filter(|domain| !domain.is_empty()) else {
        return Ok(crate::rule::metadata_check::metadata_failure(
            crate::reference::metadata::MetadataInputError::MissingDomain,
            None,
            &fail,
        ));
    };
    let mut selected_bodies = None;
    for declared in &rule.operations {
        let OperationKind::CtList(declared_query) = &declared.kind else {
            unreachable!("all Library cell operations are CT attribute queries");
        };
        let resolved = if declared.id == operation.id {
            query
                .evaluate_attribute_bodies(references, budget)
                .map(|bodies| {
                    selected_bodies = Some(bodies);
                })
        } else {
            declared_query.preflight(references, budget, Some(*target_entry))
        };
        if let Err(error) = resolved {
            return Ok(fail(
                status_of(&error),
                RuleDiagnostic {
                    path: Some(declared.path.clone()),
                    ..(&error).into()
                },
            ));
        }
    }
    let (bodies, _bodies_permit) =
        selected_bodies.expect("the term-source operation was checked above");

    if cache.get(dataset_id)?.is_none() {
        return Ok(fail(
            ExecutionStatus::Incomplete,
            RuleDiagnostic {
                code: "missing_input",
                message: "the target dataset table was not provided".to_string(),
                path: None,
                line: None,
                column: None,
            },
        ));
    }
    let batches = cache
        .table(dataset_id)
        .expect("the target table was fetched above");
    let _table = match crate::rule::metadata_check::cell::validate_source_fields(
        *target_entry,
        batches,
        &fail,
    ) {
        Ok(table) => table,
        Err(report) => return Ok(report),
    };
    let fields = batches[0].schema().fields().clone();
    let max_name = fields
        .iter()
        .map(|field| field.name().len())
        .max()
        .unwrap_or(0);
    let mut source = match crate::reference::metadata::LibraryVariableSource::new(
        library,
        domain,
        target_entry.class(),
        max_name,
        budget,
    ) {
        Ok(source) => source,
        Err(error) => {
            return Ok(crate::rule::metadata_check::metadata_failure(
                error, None, &fail,
            ));
        }
    };

    // Per-field schemas, plans, and output configs — each field's
    // Library variable resolves once up front; repeated codes share
    // one candidate `SortedList` through the cache.
    let extras = crate::rule::metadata_check::submitted::Extras {
        dataset_name: false,
        data_type: false,
        length: false,
        value_length: false,
    };
    let mut term_lists: HashMap<&str, Option<(&str, Arc<crate::check::membership::SortedList>)>> =
        HashMap::new();
    let mut projected_schemas = Vec::with_capacity(fields.len());
    let mut metadatas = Vec::with_capacity(fields.len());
    let mut plans = Vec::with_capacity(fields.len());
    let mut configs = Vec::with_capacity(fields.len());
    for field in fields.iter() {
        // The Library variable's single linked code qualifies the
        // check: absent or multiple codes admit no candidate list.
        let ccode = source.variable(field.name()).and_then(|variable| {
            (variable.codelist_codes.len() == 1).then(|| variable.codelist_codes[0].as_str())
        });
        // One cached resolution per distinct linked code — misses
        // included — so repeated fields sharing a code reuse both
        // the submission value and the sorted candidate list.
        let resolved = match ccode {
            Some(code) => match term_lists.get(code) {
                Some(entry) => entry.clone(),
                None => {
                    let entry = crate::rule::metadata_check::cell::library_cell_terms(
                        &bodies, conditions, code, budget,
                    );
                    let entry = match entry {
                        Ok(entry) => entry,
                        Err(error) => {
                            return Ok(fail(status_of(&error), (&error).into()));
                        }
                    };
                    term_lists.insert(code, entry.clone());
                    entry
                }
            },
            None => None,
        };
        let binding = crate::rule::metadata_check::cell::CellLibraryField {
            ccode,
            codelist_value: resolved.as_ref().map(|entry| entry.0),
            terms: resolved.map(|entry| entry.1),
        };
        let (projected_schema, metadata) =
            crate::rule::metadata_check::submitted::projected_schema(field, extras);
        projected_schemas.push(projected_schema);
        let has_candidates = binding
            .terms
            .as_ref()
            .is_some_and(|list| list.values().iter().any(|value| !value.is_empty()));
        let plan = match build_cell_library_plan(
            &rule.check,
            binding.codelist_value.is_some(),
            has_candidates,
            binding.terms.as_ref(),
            &metadata,
            budget,
        ) {
            Ok(plan) => plan,
            Err(error) => {
                let (status, diagnostic) = check_bind_failure(error);
                return Ok(fail(status, diagnostic));
            }
        };
        metadatas.push(metadata);
        plans.push(plan);
        configs.push(crate::rule::metadata_check::cell::cell_library_outputs(
            &rule.output_variables,
            &binding,
        ));
    }
    let mut evaluators = Vec::with_capacity(fields.len());
    for (slot, plan) in plans.iter().enumerate() {
        match crate::check::engine::TableEvaluator::new(plan, &metadatas[slot], budget) {
            Ok(evaluator) => evaluators.push(evaluator),
            Err(failure) => {
                return Ok(fail(
                    status_of(failure.error()),
                    engine_diagnostic(&failure),
                ));
            }
        }
    }

    let context = crate::rule::metadata_check::submitted::Projection {
        extras,
        dataset_name: None,
        lengths: &[],
        fields: &fields,
    };
    let project = |_scan_slot: usize,
                   field_index: usize,
                   column: ArrayRef,
                   name: &str,
                   global_base: usize,
                   rows: usize,
                   schema: &arrow_schema::SchemaRef,
                   budget: &Budget| {
        crate::rule::metadata_check::submitted::project_submitted_column(
            column,
            name,
            field_index,
            global_base,
            rows,
            schema,
            &context,
            budget,
        )
    };
    let report = crate::rule::metadata_check::cell::scan_cells(
        *target_entry,
        batches,
        &fields,
        0..fields.len(),
        &mut evaluators,
        &configs,
        &projected_schemas,
        &rule.output_variables,
        &rule.message,
        rule.id.clone(),
        budget,
        &fail,
        project,
    );
    Ok(report)
}

/// Evaluates one target dataset for a `Value Check against Define XML
/// Variable` rule. Unlike the other submitted-cell kinds there is no
/// selector split: every raw field scans and the whole check tree —
/// including the `variable_name` leaves — evaluates row-wise over the
/// projected `(variable_name, variable_value, row_number)` cells, so a
/// field whose name fails the suffix leaf simply contributes no
/// failing rows. Operations evaluate once through the generic typed
/// DAG as row-invariant results; the admitted Boolean scalar
/// comparisons fold through the generic equality/null semantics.
/// Outputs resolve per scanned field: the `define_variable_*` names
/// read the scanned variable's own Define attribute — typed null when
/// the variable or attribute is absent, like a left join — while a
/// `$id` output reads its typed operation result.
pub(super) fn evaluate_cell_define_target<F, E>(
    rule: &TypedRule,
    target_entry: &crate::DatasetEntry<'_>,
    inventory: &crate::core::dataset::Inventory<'_>,
    references: &crate::reference::define_xml::ReferenceData,
    budget: &Budget,
    cache: &mut crate::rule::TableCache<F>,
) -> Result<RuleReport, E>
where
    F: FnMut(&str) -> Result<Option<Vec<RecordBatch>>, E>,
{
    let dataset_id = target_entry.id();
    let rule_id = rule.id.clone();
    let fail = |status: ExecutionStatus, diagnostic: RuleDiagnostic| {
        RuleReport::failure(dataset_id, rule_id.clone(), status, diagnostic)
    };
    if let Some(issue) = crate::rule::ir::cell_define_capability_issue(rule) {
        return Ok(capability_failure(issue, &fail));
    }
    if let Some(issue) = crate::rule::ir::rowspace_alignment_issues(rule)
        .into_iter()
        .next()
    {
        return Ok(capability_failure(issue, &fail));
    }
    // The Define dataset resolution comes first because it defines
    // this rowspace: a missing or ambiguous reference reports before
    // any operation read or table load.
    let define_dataset =
        match crate::rule::metadata_check::resolve_define_dataset(*target_entry, references) {
            Ok(dataset) => dataset,
            Err(error) => {
                return Ok(crate::rule::metadata_check::define_failure(error, &fail));
            }
        };
    let define = references
        .define()
        .expect("the dataset resolution consumed the Define reference");

    // `define_variable_metadata` inputs preflight in declaration
    // order so their distinct Define diagnostics stay ahead of every
    // table read. The values themselves come from the generic DAG
    // below, not from this lookup.
    if let Some(diagnostic) =
        cell_define_input_failure(&rule.operations, target_entry, define, define_dataset)
    {
        return Ok(fail(ExecutionStatus::Incomplete, diagnostic));
    }
    // Other operation inputs keep the shared metadata-driver preflight
    // and their operation paths. `define_variable_metadata` remains
    // specialized above because it needs the resolved rowspace ItemGroup.
    if let Some((status, diagnostic)) = preflight_target_operations(
        &rule.operations,
        *target_entry,
        inventory.entries(),
        references,
        budget,
        false,
    ) {
        return Ok(fail(status, diagnostic));
    }

    // The scan itself always reads the target table. Clone its batch
    // handles before operation evaluation because table-reading
    // operation results borrow the shared cache for the rest of the
    // scan.
    if cache.get(dataset_id)?.is_none() {
        return Ok(fail(
            ExecutionStatus::Incomplete,
            RuleDiagnostic {
                code: "missing_input",
                message: "the target dataset table was not provided".to_string(),
                path: None,
                line: None,
                column: None,
            },
        ));
    }
    let batches = cache
        .table(dataset_id)
        .expect("the target table was fetched above")
        .to_vec();
    let _table = match crate::rule::metadata_check::cell::validate_define_source_table(
        *target_entry,
        &batches,
        &fail,
    ) {
        Ok(table) => table,
        Err(report) => return Ok(report),
    };
    let fields = batches[0].schema().fields().clone();
    let results = match evaluate_metadata_operations(
        rule,
        target_entry,
        inventory,
        references,
        budget,
        cache,
        &fail,
    )? {
        Ok(results) => results,
        Err(report) => return Ok(report),
    };

    // Every field scans — the `variable_name` leaves filter rows
    // inside the evaluation, so there is no schema-level selection.
    let mut projected_schemas = Vec::with_capacity(fields.len());
    let mut metadatas = Vec::with_capacity(fields.len());
    for field in fields.iter() {
        let projected_schema = Arc::new(arrow_schema::Schema::new(vec![
            arrow_schema::Field::new("variable_name", DataType::Utf8, false),
            arrow_schema::Field::new(
                "variable_value",
                field.data_type().clone(),
                field.is_nullable(),
            ),
            arrow_schema::Field::new("row_number", DataType::Int64, false),
        ]));
        metadatas.push(crate::check::engine::TableMetadata {
            name_to_index: projected_schema
                .fields()
                .iter()
                .enumerate()
                .map(|(index, field)| (field.name().clone(), index))
                .collect(),
            field_types: projected_schema
                .fields()
                .iter()
                .map(|field| field.data_type().clone())
                .collect(),
        });
        projected_schemas.push(projected_schema);
    }
    let mut bounds = Vec::with_capacity(fields.len());
    for metadata in &metadatas {
        match bind_check(&rule.check, &results, None, metadata, budget) {
            Ok(bound) => bounds.push(bound),
            Err(error) => {
                let (status, diagnostic) = check_bind_failure(error);
                return Ok(fail(status, diagnostic));
            }
        }
    }
    if batches.iter().all(|batch| batch.num_rows() == 0)
        && !bounds.is_empty()
        && rule.check.all_leaves_admitted(|leaf| {
            matches!(
                leaf,
                TypedCheck::Presence {
                    operator: crate::check::presence::PresenceOperator::Exists
                        | crate::check::presence::PresenceOperator::NotExists,
                    ..
                }
            )
        })
    {
        let bound = bounds.swap_remove(0);
        return Ok(evaluate_scalar_grain(
            rule,
            &results,
            bound,
            &batches,
            target_entry,
            inventory.entries(),
            &metadatas[0],
            references,
            budget,
        ));
    }
    let mut evaluators = Vec::with_capacity(fields.len());
    for (slot, bound) in bounds.iter().enumerate() {
        match crate::check::engine::TableEvaluator::new(bound.plan(), &metadatas[slot], budget) {
            Ok(evaluator) => evaluators.push(evaluator),
            Err(failure) => {
                return Ok(fail(
                    status_of(failure.error()),
                    engine_diagnostic(&failure),
                ));
            }
        }
    }
    let list_outputs = match prepare_output_lists(&rule.output_variables, &results, budget) {
        Ok(lists) => lists,
        Err(diagnostic) => return Ok(fail(ExecutionStatus::Error, diagnostic)),
    };
    let operation_outputs =
        match cell_define_operation_outputs(&rule.output_variables, &results, &list_outputs) {
            Ok(outputs) => outputs,
            Err(diagnostic) => return Ok(fail(ExecutionStatus::Error, diagnostic)),
        };
    let mut configs = Vec::with_capacity(fields.len());
    for field in fields.iter() {
        match crate::rule::metadata_check::cell::resolve_cell_outputs(
            &rule.output_variables,
            field.name(),
            define,
            define_dataset,
            &operation_outputs,
        ) {
            Ok(outputs) => configs.push(outputs),
            Err(diagnostic) => return Ok(fail(ExecutionStatus::Error, diagnostic)),
        }
    }
    let project = |_scan_slot: usize,
                   _field_index: usize,
                   column: ArrayRef,
                   name: &str,
                   global_base: usize,
                   rows: usize,
                   schema: &arrow_schema::SchemaRef,
                   budget: &Budget| {
        crate::rule::metadata_check::cell::project_column(
            column,
            name,
            global_base,
            rows,
            schema,
            budget,
        )
    };
    let report = crate::rule::metadata_check::cell::scan_cells(
        *target_entry,
        &batches,
        &fields,
        0..fields.len(),
        &mut evaluators,
        &configs,
        &projected_schemas,
        &rule.output_variables,
        &rule.message,
        rule.id.clone(),
        budget,
        &fail,
        project,
    );
    Ok(report)
}

#[cfg(test)]
#[path = "cell_tests.rs"]
mod tests;
