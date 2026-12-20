use super::*;

/// Resolves the table-selected Library or projects its standardized
/// failure report. `itemGroupOID` metadata errors keep the shared
/// metadata mapping; an absent selection is `Incomplete` /
/// `missing_library`.
fn target_library_or_report<'a>(
    target_entry: crate::DatasetEntry<'_>,
    references: &'a crate::reference::define_xml::ReferenceData,
    fail: &dyn Fn(ExecutionStatus, RuleDiagnostic) -> RuleReport,
) -> Result<&'a crate::reference::library::LibraryMetadata, RuleReport> {
    let resolution = crate::reference::metadata::table_library(target_entry, references)
        .map_err(|error| crate::rule::metadata_check::metadata_failure(error, None, fail))?;
    resolution.get().ok_or_else(|| {
        fail(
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
        )
    })
}

/// Whether every leaf is a whole-schema collection comparison. The
/// collection shape is a different evaluation table from the plain
/// variable-metadata projection: it compares name lists, never variable
/// rows.
pub(super) fn metadata_collection_only(check: &TypedCheck) -> bool {
    check
        .leaves()
        .all(|leaf| matches!(leaf, TypedCheck::MetadataCollection(_)))
}

/// Whether any collection leaf reads the submitted schema's field
/// names (`variable_name`) rather than an operation list on the left.
pub(super) fn metadata_collection_needs_schema(check: &TypedCheck) -> bool {
    check
        .leaves()
        .any(|leaf| matches!(leaf, TypedCheck::MetadataCollection(leaf) if leaf.left.is_none()))
}

/// Whether an operation feeds the schema-list evaluation: every
/// collection leaf consumes a whole-table text list, so any
/// `(Set, TextList)` producer composes — Library lists, dataset
/// column order, `minus`/`intersect`, inventory and reference reads
/// alike — independent of the producer's name.
pub(super) fn metadata_collection_operation_supported(kind: &OperationKind) -> bool {
    kind.signature() == Signature::new(Grain::Set, ValueType::TextList)
}

/// Evaluates a collection-only `Variable Metadata Check` off the
/// declared operation lists and the submitted schema alone. The loader
/// is never touched; one logical empty row carries the constant outcome
/// into the shared dataset report.
pub(super) fn evaluate_variable_collection_target(
    rule: &TypedRule,
    target_entry: &crate::DatasetEntry<'_>,
    entries: &[crate::DatasetEntry<'_>],
    references: &crate::reference::define_xml::ReferenceData,
    budget: &Budget,
) -> RuleReport {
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
    if rule.sensitivity != Sensitivity::Dataset {
        return unsupported(
            "Sensitivity",
            "the typed pipeline does not implement a metadata collection Check outside Sensitivity: Dataset yet"
                .to_string(),
        );
    }
    for operation in &rule.operations {
        if !metadata_collection_operation_supported(&operation.kind) {
            return unsupported(
                &operation.path,
                format!(
                    "the typed pipeline does not implement operation {:?} on a metadata collection Check yet",
                    operation.id
                ),
            );
        }
    }
    if let Some(output) = rule
        .output_variables
        .iter()
        .find(|output| !output.starts_with('$'))
    {
        return unsupported(
            "Outcome.Output Variables",
            format!("metadata collection output variable {output:?} is not an operation id"),
        );
    }

    // Operation inputs preflight before the check's own schema read.
    // This driver never loads a table, so `ColumnOrder` has no table-schema
    // fallback and its missing schema is an operation input failure.
    if let Some((status, diagnostic)) = preflight_target_operations(
        &rule.operations,
        *target_entry,
        entries,
        references,
        budget,
        true,
    ) {
        return fail(status, diagnostic);
    }
    if metadata_collection_needs_schema(&rule.check) && target_entry.schema().is_none() {
        return crate::rule::metadata_failure(
            crate::reference::metadata::MetadataInputError::MissingSchema,
            None,
            &fail,
        );
    }

    let target_batches: &[RecordBatch] = &[];
    let source_tables = HashMap::new();
    let results = match evaluate_operations(
        &rule.operations,
        target_batches,
        &source_tables,
        entries,
        target_entry,
        references,
        budget,
    ) {
        Ok(results) => results,
        Err(error) => {
            let (status, diagnostic) = operation_failure(error);
            return fail(status, diagnostic);
        }
    };
    let plan = match bind_metadata_collection_check(&rule.check, &results, target_entry.schema()) {
        Ok(plan) => plan,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return fail(status, diagnostic);
        }
    };

    // One logical row over an empty projection — the collection leaf
    // comparisons already folded to constants, so no variable
    // provenance attaches.
    let batch = RecordBatch::try_new_with_options(
        Arc::new(arrow_schema::Schema::empty()),
        Vec::new(),
        &arrow_array::RecordBatchOptions::new().with_row_count(Some(1)),
    )
    .expect("an empty one-row projection is always valid");
    let batches = std::slice::from_ref(&batch);
    let table = match validate_table(batches) {
        Ok(table) => table,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return fail(status, diagnostic);
        }
    };
    let permit = match budget.reserve_working(0) {
        Ok(permit) => permit,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return fail(status, diagnostic);
        }
    };
    let list_outputs = match prepare_output_lists(&rule.output_variables, &results, budget) {
        Ok(lists) => lists,
        Err(diagnostic) => return fail(ExecutionStatus::Error, diagnostic),
    };
    crate::rule::dataset_report(
        *target_entry,
        &batch,
        batches,
        &table,
        &plan,
        permit,
        &rule.message,
        &rule.output_variables,
        &list_outputs,
        budget,
        &fail,
        rule.id.clone(),
    )
}

/// A plain `Dataset Metadata Check` projects one row of submission
/// metadata. Operations carry their ordinary semantics: a
/// target-local table read loads the target through the shared
/// cache, a domain-qualified source resolves and loads like the
/// row-scan path, and metadata-only operations never touch the
/// loader.
/// Only the attributes the check or outputs name are resolved, so an
/// unread malformed `file_size` cannot fail a `dataset_name` rule.
pub(super) fn evaluate_dataset_metadata_target<F, E>(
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
    for (rejected, path) in [
        (!rule.matches.is_empty(), "Match Datasets"),
        (!rule.grouping.is_empty(), "Grouping_Variables"),
        (
            !matches!(rule.sensitivity, Sensitivity::Record | Sensitivity::Dataset),
            "Sensitivity",
        ),
    ] {
        if rejected {
            return Ok(fail(
                ExecutionStatus::Unsupported,
                RuleDiagnostic {
                    code: "unsupported",
                    message: format!(
                        "the typed pipeline does not implement {path} on a Dataset Metadata Check yet"
                    ),
                    path: Some(path.to_string()),
                    line: None,
                    column: None,
                },
            ));
        }
    }
    // Operation inputs preflight before inventory source resolution or
    // any table load: reference-backed inputs first, then inventory and
    // schema inputs in operation declaration order.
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

    // Domain-qualified operation sources resolve against the
    // inventory before any table access, exactly like the row-scan
    // path; the target itself is the source whenever the operation
    // leaves the domain unset.
    let sources = match resolve_operation_sources(&rule.operations, inventory) {
        Ok(sources) => sources,
        Err(diagnostic) => return Ok(fail(ExecutionStatus::Incomplete, diagnostic)),
    };
    let target_read = rule.operations.iter().any(|operation| {
        operation
            .kind
            .table_source()
            .is_some_and(|source| source.domain.is_none())
    });
    // Every table load is pledged through the cache's mutable fetch
    // before any slice is borrowed, exactly like the row-scan path.
    if target_read && cache.get(dataset_id)?.is_none() {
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
    for (_, source_entry, path) in &sources {
        if cache.get(source_entry.id())?.is_none() {
            return Ok(fail(
                ExecutionStatus::Incomplete,
                RuleDiagnostic {
                    code: "missing_input",
                    message: format!(
                        "the operation source dataset {:?} table was not provided",
                        source_entry.id()
                    ),
                    path: Some((*path).to_string()),
                    line: None,
                    column: None,
                },
            ));
        }
    }
    let target_batches: &[RecordBatch] = if target_read {
        let batches = cache
            .table(dataset_id)
            .expect("the target table was fetched above")
            .as_slice();
        // An explicitly pledged field list is validated only after
        // the table fetch.
        if let (Some(schema), Some(first)) = (target_entry.schema(), batches.first())
            && !crate::check::engine::declared_schema_matches(first.schema().as_ref(), schema)
        {
            return Ok(fail(
                ExecutionStatus::Error,
                RuleDiagnostic {
                    code: "metadata_mismatch",
                    message: "the target table's field list does not match the submitted schema"
                        .to_string(),
                    path: None,
                    line: None,
                    column: None,
                },
            ));
        }
        batches
    } else {
        &[]
    };
    let mut source_tables = HashMap::new();
    for (domain, source_entry, _) in &sources {
        if let Some(table) = cache.table(source_entry.id()) {
            source_tables.insert((*domain).to_string(), table.as_slice());
        }
    }

    Ok(evaluate_dataset_metadata_projection(
        rule,
        target_entry,
        inventory.entries(),
        references,
        budget,
        target_batches,
        &source_tables,
    ))
}

/// Evaluates the one-row metadata projection after all input and
/// target-table preflights have succeeded. `target_batches` is empty
/// for metadata-only rules and carries the shared-cache target rows
/// when an operation reads the target table.
pub(super) fn evaluate_dataset_metadata_projection<'a>(
    rule: &TypedRule,
    target_entry: &crate::DatasetEntry<'_>,
    entries: &[crate::DatasetEntry<'_>],
    references: &crate::reference::define_xml::ReferenceData,
    budget: &Budget,
    target_batches: &'a [RecordBatch],
    source_tables: &HashMap<String, &'a [RecordBatch]>,
) -> RuleReport {
    let dataset_id = target_entry.id();
    let rule_id = rule.id.clone();
    let fail = |status: ExecutionStatus, diagnostic: RuleDiagnostic| {
        RuleReport::failure(dataset_id, rule_id.clone(), status, diagnostic)
    };
    // A rule with no declared outputs projects the operation ids its
    // check references, de-duplicated in walk order. Pure metadata checks
    // reference no operation ids, so this fallback leaves them
    // unchanged.
    let derived_outputs;
    let output_names = if rule.output_variables.is_empty() {
        let mut seen = HashSet::new();
        derived_outputs = rule
            .check
            .operation_references()
            .into_iter()
            .filter(|name| seen.insert((*name).to_string()))
            .map(str::to_string)
            .collect::<Vec<_>>();
        &derived_outputs
    } else {
        &rule.output_variables
    };
    let mut names = Vec::new();
    typed_check_column_names(&rule.check, &mut names);
    names.extend(output_names.iter().cloned());
    let (batch, permit) = match crate::reference::metadata::dataset_metadata_batch(
        *target_entry,
        names.iter().any(|name| name == "dataset_name"),
        names.iter().any(|name| name == "dataset_size"),
        budget,
    ) {
        Ok(projected) => projected,
        Err(error) => return crate::rule::metadata_failure(error, None, &fail),
    };
    let batches = std::slice::from_ref(&batch);
    let table = match validate_table(batches) {
        Ok(table) => table,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return fail(status, diagnostic);
        }
    };
    let results = match evaluate_operations(
        &rule.operations,
        target_batches,
        source_tables,
        entries,
        target_entry,
        references,
        budget,
    ) {
        Ok(results) => results,
        Err(error) => {
            let (status, diagnostic) = operation_failure(error);
            return fail(status, diagnostic);
        }
    };
    let mut bound = match bind_check(&rule.check, &results, None, &table, budget) {
        Ok(bound) => bound,
        Err(error) => {
            let (status, diagnostic) = check_bind_failure(error);
            return fail(status, diagnostic);
        }
    };
    for name in output_names {
        if matches!(
            results.get(name),
            Some(EvaluatedOperation::Scalar(_) | EvaluatedOperation::KeyedInt64(_))
        ) && let Err(error) = bound.project_output(name, &results, None, &table, budget)
        {
            let (status, diagnostic) = failure_diagnostic(&error);
            return fail(status, diagnostic);
        }
    }
    let projected = match bound.project_batch(&batch, budget) {
        Ok(projected) => projected,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return fail(status, diagnostic);
        }
    };
    let projected_batches = vec![projected.batch().clone()];
    let projected_table = match validate_table(&projected_batches) {
        Ok(table) => table,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return fail(status, diagnostic);
        }
    };
    let list_outputs = match prepare_output_lists(output_names, &results, budget) {
        Ok(lists) => lists,
        Err(diagnostic) => return fail(ExecutionStatus::Error, diagnostic),
    };
    crate::rule::dataset_report(
        *target_entry,
        &projected_batches[0],
        &projected_batches,
        &projected_table,
        bound.plan(),
        permit,
        &rule.message,
        output_names,
        &list_outputs,
        budget,
        &fail,
        rule.id.clone(),
    )
}

pub(super) fn evaluate_variable_define_library_target<F, E>(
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
    for (rejected, path) in [
        (!rule.matches.is_empty(), "Match Datasets"),
        (
            !rule.grouping.is_empty() && rule.sensitivity == Sensitivity::Group,
            "Grouping_Variables",
        ),
    ] {
        if rejected {
            return Ok(fail(
                ExecutionStatus::Unsupported,
                RuleDiagnostic {
                    code: "unsupported",
                    message: format!(
                        "the typed pipeline does not implement {path} on a three-way Variable Metadata Check yet"
                    ),
                    path: Some(path.to_string()),
                    line: None,
                    column: None,
                },
            ));
        }
    }
    if !matches!(rule.sensitivity, Sensitivity::Record | Sensitivity::Dataset) {
        return Ok(fail(
            ExecutionStatus::Unsupported,
            RuleDiagnostic {
                code: "unsupported",
                message:
                    "the typed pipeline does not implement Sensitivity on a three-way Variable Metadata Check yet"
                        .to_string(),
                path: Some("Sensitivity".to_string()),
                line: None,
                column: None,
            },
        ));
    }

    let define_dataset = match crate::rule::resolve_define_dataset(*target_entry, references) {
        Ok(dataset) => dataset,
        Err(error) => return Ok(crate::rule::define_failure(error, &fail)),
    };
    let library = match target_library_or_report(*target_entry, references, &fail) {
        Ok(library) => library,
        Err(report) => return Ok(report),
    };
    if target_entry.schema().is_none() {
        return Ok(crate::rule::metadata_failure(
            crate::reference::metadata::MetadataInputError::MissingSchema,
            None,
            &fail,
        ));
    }
    if target_entry
        .domain()
        .filter(|domain| !domain.is_empty())
        .is_none()
    {
        return Ok(crate::rule::metadata_failure(
            crate::reference::metadata::MetadataInputError::MissingDomain,
            None,
            &fail,
        ));
    }

    let mut names = Vec::new();
    typed_check_column_names(&rule.check, &mut names);
    let internal_column = |name: &String| {
        matches!(
            name.as_str(),
            "__variable_identity" | "__submitted_variable"
        )
    };
    if names.iter().any(internal_column) {
        return Ok(fail(
            ExecutionStatus::Unsupported,
            RuleDiagnostic {
                code: "unsupported",
                message:
                    "the typed pipeline does not expose internal union-projection columns in a Check"
                        .to_string(),
                path: Some("Check".to_string()),
                line: None,
                column: None,
            },
        ));
    }
    if rule.output_variables.iter().any(internal_column) {
        return Ok(fail(
            ExecutionStatus::Unsupported,
            RuleDiagnostic {
                code: "unsupported",
                message:
                    "the typed pipeline does not expose internal union-projection columns as outputs"
                        .to_string(),
                path: Some("Outcome.Output Variables".to_string()),
                line: None,
                column: None,
            },
        ));
    }
    // Operation inputs preflight after the Define/Library/schema/domain
    // inputs that define this rowspace, but before a `variable_is_empty`
    // projection may load the target table.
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
    let needs_table = names.iter().any(|name| name == "variable_is_empty")
        || rule
            .output_variables
            .iter()
            .any(|name| name == "variable_is_empty");
    let contents = if needs_table {
        match cache.get(target_entry.id())? {
            Some(batches) => Some(batches.as_slice()),
            None => {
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
        }
    } else {
        None
    };

    let check = rewrite_submitted_variable_presence(&rule.check);
    let (batch, permit) = match crate::reference::metadata::variable_define_library_batch(
        *target_entry,
        define_dataset,
        library,
        contents,
        budget,
    ) {
        Ok(projected) => projected,
        Err(error) => return Ok(crate::rule::metadata_failure(error, None, &fail)),
    };
    let batches = std::slice::from_ref(&batch);
    let table = match validate_table(batches) {
        Ok(table) => table,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return Ok(fail(status, diagnostic));
        }
    };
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
    let mut bound = match bind_check(&check, &results, None, &table, budget) {
        Ok(bound) => bound,
        Err(error) => {
            let (status, diagnostic) = check_bind_failure(error);
            return Ok(fail(status, diagnostic));
        }
    };
    for name in &rule.output_variables {
        if matches!(
            results.get(name),
            Some(EvaluatedOperation::Scalar(_) | EvaluatedOperation::KeyedInt64(_))
        ) {
            match bound.project_output(name, &results, None, &table, budget) {
                Ok(true) => {}
                Ok(false) => {
                    return Ok(fail(
                        ExecutionStatus::Incomplete,
                        output_diagnostic(format!(
                            "output variable {name:?} does not hold a scalar value the metadata rows can project"
                        )),
                    ));
                }
                Err(error) => {
                    let (status, diagnostic) = failure_diagnostic(&error);
                    return Ok(fail(status, diagnostic));
                }
            }
        }
    }
    let projected = match bound.project_batch(&batch, budget) {
        Ok(projected) => projected,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return Ok(fail(status, diagnostic));
        }
    };
    let projected_batches = vec![projected.batch().clone()];
    let projected_table = match validate_table(&projected_batches) {
        Ok(table) => table,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return Ok(fail(status, diagnostic));
        }
    };
    Ok(crate::rule::variable_report(
        crate::reference::metadata::MetadataRuleKind::VariableDefineLibrary,
        *target_entry,
        &projected_batches[0],
        &projected_batches,
        &projected_table,
        bound.plan(),
        permit,
        rule.sensitivity,
        &rule.message,
        &rule.output_variables,
        &HashMap::new(),
        budget,
        &fail,
        rule.id.clone(),
        None,
    ))
}

/// A `Dataset Contents Check against Define XML` uses the contents
/// projection machinery and the shared collector/table evaluator.
/// Record form binds the typed check after the key-attribute
/// projection; Dataset form first evaluates its typed operation DAG
/// against original sources, then binds raw domain-pattern presence
/// before sentinel output columns can mask it.
pub(super) fn evaluate_define_contents_target<F, E>(
    rule: &TypedRule,
    target: &crate::DatasetEntry<'_>,
    inventory: &crate::core::dataset::Inventory<'_>,
    references: &crate::reference::define_xml::ReferenceData,
    budget: &Budget,
    cache: &mut crate::rule::TableCache<F>,
    batch_outcomes: Option<&mut Vec<(bool, bool)>>,
) -> Result<RuleReport, E>
where
    F: FnMut(&str) -> Result<Option<Vec<RecordBatch>>, E>,
{
    let fail = |status: ExecutionStatus, diagnostic: RuleDiagnostic| {
        RuleReport::failure(target.id(), rule.id.clone(), status, diagnostic)
    };
    let incomplete = |code: &'static str, message: String| {
        fail(
            ExecutionStatus::Incomplete,
            RuleDiagnostic {
                code,
                message,
                path: None,
                line: None,
                column: None,
            },
        )
    };
    let unsupported = |path: &str| {
        fail(
            ExecutionStatus::Unsupported,
            RuleDiagnostic {
                code: "unsupported",
                message: format!(
                    "the typed pipeline does not implement {path} on a Dataset Contents Check against Define XML yet"
                ),
                path: Some(path.to_string()),
                line: None,
                column: None,
            },
        )
    };
    if !rule.matches.is_empty() {
        return Ok(unsupported("Match Datasets"));
    }
    if !rule.grouping.is_empty() {
        return Ok(unsupported("Grouping_Variables"));
    }
    if !matches!(rule.sensitivity, Sensitivity::Record | Sensitivity::Dataset) {
        return Ok(unsupported("Sensitivity"));
    }
    if rule.sensitivity == Sensitivity::Record && !rule.operations.is_empty() {
        return Ok(unsupported("Operations"));
    }
    if rule.sensitivity == Sensitivity::Dataset
        && rule.operations.iter().any(|operation| {
            matches!(
                operation.signature().grain,
                Grain::Grouped | Grain::RowAligned
            )
        })
    {
        return Ok(unsupported("Operations"));
    }

    let mut define_target = *target;
    if let Some(domain) = inventory.domain_group(target.id()) {
        let mut oid = None;
        for &index in domain.sources() {
            let candidate = match crate::reference::metadata::submission_item_group_oid(
                inventory.entries()[index],
            ) {
                Ok(candidate) => candidate,
                Err(error) => return Ok(crate::rule::metadata_failure(error, None, &fail)),
            };
            if let Some(candidate) = candidate {
                if oid.is_some_and(|oid| oid != candidate) {
                    return Ok(incomplete(
                        "ambiguous_define_dataset",
                        "the domain fragments declare different Define-XML ItemGroupDefs".into(),
                    ));
                }
                oid = Some(candidate);
            }
        }
        if let Some(oid) = oid {
            define_target = define_target.with_item_group_oid(oid);
        }
    }
    let group = match crate::rule::resolve_define_dataset(define_target, references) {
        Ok(group) => group,
        Err(error) => return Ok(crate::rule::define_failure(error, &fail)),
    };
    let mut names = Vec::new();
    typed_check_column_names(&rule.check, &mut names);
    if rule.sensitivity == Sensitivity::Record {
        let results = OperationResults::empty();
        return crate::rule::metadata_check::contents::evaluate_contents_record(
            *target,
            inventory,
            references,
            group,
            &names,
            &rule.message,
            &rule.output_variables,
            budget,
            cache,
            &incomplete,
            &fail,
            rule.id.clone(),
            batch_outcomes,
            |metadata| {
                bind_check(&rule.check, &results, target.domain(), metadata, budget)
                    .map(|bound| bound.plan().clone())
                    .map_err(|error| {
                        let (status, diagnostic) = check_bind_failure(error);
                        fail(status, diagnostic)
                    })
            },
        );
    }

    if let Some((status, diagnostic)) = preflight_target_operations(
        &rule.operations,
        *target,
        inventory.entries(),
        references,
        budget,
        false,
    ) {
        return Ok(fail(status, diagnostic));
    }
    // The scan itself always reads the target table. Clone its batch
    // handles before operation evaluation because evaluated table
    // results borrow the shared cache for the rest of the scan.
    if cache.get(target.id())?.is_none() {
        return Ok(incomplete(
            "missing_input",
            "the target dataset table was not provided".to_string(),
        ));
    }
    let target_batches = cache
        .table(target.id())
        .expect("the target was loaded")
        .to_vec();
    let results = match evaluate_metadata_operations(
        rule, target, inventory, references, budget, cache, &fail,
    )? {
        Ok(results) => results,
        Err(report) => return Ok(report),
    };
    let domain = target.domain().filter(|domain| !domain.is_empty());
    if let Some(name) = names
        .iter()
        .chain(rule.output_variables.iter())
        .find(|name| crate::rule::term_columns::is_domain_pattern(name))
        && domain.is_none()
    {
        return Ok(fail(
            ExecutionStatus::Incomplete,
            RuleDiagnostic {
                code: "missing_attribute",
                message: format!(
                    "column operand {name:?} uses the `--` domain prefix but the dataset carries no domain attribute"
                ),
                path: Some("Check".to_string()),
                line: None,
                column: None,
            },
        ));
    }

    let batches = target_batches.as_slice();
    let table =
        match crate::rule::metadata_check::cell::validate_source_fields(*target, batches, &fail) {
            Ok(table) => table,
            Err(report) => return Ok(report),
        };
    let mut absent_outputs = Vec::new();
    for name in &rule.output_variables {
        if !crate::rule::term_columns::is_domain_pattern(name) {
            continue;
        }
        let expanded = crate::rule::term_columns::expanded_column(name, domain)
            .expect("the domain is present");
        if !crate::rule::term_columns::column_present(&table, &expanded)
            && !absent_outputs.contains(&expanded)
        {
            absent_outputs.push(expanded);
        }
    }
    let (projected, mut projected_table, _working) =
        match crate::rule::metadata_check::contents::project_contents_dataset(
            batches,
            &table,
            group,
            domain,
            &names,
            &rule.output_variables,
            &absent_outputs,
            budget,
            &fail,
        ) {
            Ok(projection) => projection,
            Err(report) => return Ok(report),
        };
    let mut removed = Vec::new();
    for name in &absent_outputs {
        if let Some(entry) = projected_table.name_to_index.remove_entry(name) {
            removed.push(entry);
        }
    }
    let bound = match bind_check(&rule.check, &results, domain, &projected_table, budget) {
        Ok(bound) => bound,
        Err(error) => {
            let (status, diagnostic) = check_bind_failure(error);
            return Ok(fail(status, diagnostic));
        }
    };
    for (name, index) in removed {
        projected_table.name_to_index.insert(name, index);
    }
    Ok(
        crate::rule::metadata_check::contents::report_contents_dataset(
            *target,
            &projected,
            &projected_table,
            bound.plan().clone(),
            references,
            budget,
            &fail,
            &rule.message,
            &rule.output_variables,
            rule.id.clone(),
        ),
    )
}

/// Evaluates the operations of a metadata projection against their
/// original physical sources. The projection batch itself is never a
/// record-count input; target-backed operations load the submitted
/// table through the shared cache only when an operation declares that
/// source, and explicit source domains resolve in operation order.
pub(super) fn evaluate_metadata_operations<'a, F, E>(
    rule: &TypedRule,
    target_entry: &crate::DatasetEntry<'_>,
    inventory: &crate::core::dataset::Inventory<'_>,
    references: &'a crate::reference::define_xml::ReferenceData,
    budget: &Budget,
    cache: &'a mut crate::rule::TableCache<F>,
    fail: &dyn Fn(ExecutionStatus, RuleDiagnostic) -> RuleReport,
) -> Result<Result<OperationResults<'a>, RuleReport>, E>
where
    F: FnMut(&str) -> Result<Option<Vec<RecordBatch>>, E>,
{
    if rule.operations.is_empty() {
        return Ok(Ok(OperationResults::empty()));
    }
    if let Some(issue) = crate::rule::ir::rowspace_alignment_issues(rule)
        .into_iter()
        .next()
    {
        return Ok(Err(capability_failure(issue, fail)));
    }
    for operation in &rule.operations {
        if matches!(
            &operation.kind,
            OperationKind::LibraryList(crate::operations::LibraryListQuery::ModelColumnOrder)
        ) && matches!(
            target_entry.kind(),
            Some(
                crate::DatasetKind::AssociatedPersons | crate::DatasetKind::AssociatedPersonsSplit
            )
        ) && target_entry.parent_domain().is_none_or(str::is_empty)
        {
            return Ok(Err(crate::rule::metadata_failure(
                crate::reference::metadata::MetadataInputError::MissingParentDomain,
                Some(&operation.path),
                fail,
            )));
        }
    }
    let sources = match resolve_operation_sources(&rule.operations, inventory) {
        Ok(sources) => sources,
        Err(diagnostic) => return Ok(Err(fail(ExecutionStatus::Incomplete, diagnostic))),
    };
    let reads_target = rule.operations.iter().any(|operation| {
        operation
            .kind
            .requirements()
            .needs_target_table(target_entry)
    });
    if reads_target && cache.get(target_entry.id())?.is_none() {
        return Ok(Err(fail(
            ExecutionStatus::Incomplete,
            RuleDiagnostic {
                code: "missing_input",
                message: "the target dataset table was not provided".to_string(),
                path: None,
                line: None,
                column: None,
            },
        )));
    }
    for (_, source_entry, path) in &sources {
        if cache.get(source_entry.id())?.is_none() {
            return Ok(Err(fail(
                ExecutionStatus::Incomplete,
                RuleDiagnostic {
                    code: "missing_input",
                    message: format!(
                        "the operation source dataset {:?} table was not provided",
                        source_entry.id()
                    ),
                    path: Some((*path).to_string()),
                    line: None,
                    column: None,
                },
            )));
        }
    }
    let target_batches: &[RecordBatch] = if reads_target {
        cache
            .table(target_entry.id())
            .expect("the target was loaded")
            .as_slice()
    } else {
        &[]
    };
    if reads_target
        && let Err(report) = crate::rule::metadata_check::cell::validate_source_fields(
            *target_entry,
            target_batches,
            fail,
        )
    {
        return Ok(Err(report));
    }
    let mut source_tables = HashMap::new();
    for (domain, source_entry, _) in &sources {
        source_tables.insert(
            (*domain).to_string(),
            cache
                .table(source_entry.id())
                .expect("the source was loaded")
                .as_slice(),
        );
    }
    Ok(evaluate_operations(
        &rule.operations,
        target_batches,
        &source_tables,
        inventory.entries(),
        target_entry,
        references,
        budget,
    )
    .map_err(|error| {
        let (status, diagnostic) = operation_failure(error);
        fail(status, diagnostic)
    }))
}

/// A plain, Define-joined, or Library-joined `Variable Metadata Check`
/// projects the target entry's borrowed Arrow schema — one row per field.
/// Table-backed operations evaluate the original physical batches through
/// the shared cache; reference-only operations never load record bodies.
/// A `Define Item Metadata Check` instead projects the resolved
/// `ItemGroupDef`'s direct `ItemRef` list schema-only. The typed check
/// binds against the projection's own schema, and findings convert their
/// projection row into variable provenance.
pub(super) fn evaluate_variable_metadata_target<F, E>(
    rule: &TypedRule,
    kind: crate::reference::metadata::MetadataRuleKind,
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
    let rule_description = match kind {
        crate::reference::metadata::MetadataRuleKind::Variable => "a Variable Metadata Check",
        crate::reference::metadata::MetadataRuleKind::VariableDefine => {
            "a Define-joined Variable Metadata Check"
        }
        crate::reference::metadata::MetadataRuleKind::VariableLibrary => {
            "a Library-joined Variable Metadata Check"
        }
        crate::reference::metadata::MetadataRuleKind::DefineItem => "a Define Item Metadata Check",
        crate::reference::metadata::MetadataRuleKind::DefineItemLibrary => {
            "a Define Item Metadata Check against Library Metadata"
        }
        other => unreachable!("the variable metadata driver does not admit {other:?}"),
    };
    for (rejected, path) in [
        (!rule.matches.is_empty(), "Match Datasets"),
        (
            !rule.grouping.is_empty() && matches!(rule.sensitivity, Sensitivity::Group),
            "Grouping_Variables",
        ),
    ] {
        if rejected {
            return Ok(fail(
                ExecutionStatus::Unsupported,
                RuleDiagnostic {
                    code: "unsupported",
                    message: format!(
                        "the typed pipeline does not implement {path} on {rule_description} yet"
                    ),
                    path: Some(path.to_string()),
                    line: None,
                    column: None,
                },
            ));
        }
    }
    if kind == crate::reference::metadata::MetadataRuleKind::Variable
        && metadata_collection_only(&rule.check)
    {
        return Ok(evaluate_variable_collection_target(
            rule,
            target_entry,
            inventory.entries(),
            references,
            budget,
        ));
    }
    let define_item_kind = matches!(
        kind,
        crate::reference::metadata::MetadataRuleKind::DefineItem
            | crate::reference::metadata::MetadataRuleKind::DefineItemLibrary
    );

    // `Sensitivity: Dataset` is the reporting fold of the same ItemRef
    // or schema projection: `variable_report` nests every failing row
    // as a variable finding inside the single dataset finding, so the
    // record and dataset sensitivities share one admission here.
    if !matches!(rule.sensitivity, Sensitivity::Record | Sensitivity::Dataset) {
        return Ok(fail(
            ExecutionStatus::Unsupported,
            RuleDiagnostic {
                code: "unsupported",
                message: format!(
                    "the typed pipeline does not implement Sensitivity on {rule_description} yet"
                ),
                path: Some("Sensitivity".to_string()),
                line: None,
                column: None,
            },
        ));
    }
    let mut define_item_names = Vec::new();
    if define_item_kind {
        if metadata_unadopted_leaf(rule) {
            return Ok(fail(
                ExecutionStatus::Unsupported,
                RuleDiagnostic {
                    code: "unsupported",
                    message: format!(
                        "the typed pipeline does not implement this Check leaf on {rule_description} yet"
                    ),
                    path: Some("Check".to_string()),
                    line: None,
                    column: None,
                },
            ));
        }
        typed_check_column_names(&rule.check, &mut define_item_names);
        let columns = crate::reference::metadata::metadata_columns(kind);
        if let Some(name) = define_item_names
            .iter()
            .find(|name| !columns.contains(&name.as_str()))
        {
            return Ok(fail(
                ExecutionStatus::Unsupported,
                RuleDiagnostic {
                    code: "unsupported",
                    message: format!(
                        "column {name:?} is not a metadata column of {rule_description}"
                    ),
                    path: Some("Check".to_string()),
                    line: None,
                    column: None,
                },
            ));
        }
        if let Some(name) = rule
            .output_variables
            .iter()
            .find(|name| !name.starts_with('$') && !columns.contains(&name.as_str()))
        {
            return Ok(fail(
                ExecutionStatus::Unsupported,
                RuleDiagnostic {
                    code: "unsupported",
                    message: format!(
                        "output variable {name:?} is not a metadata column of {rule_description}"
                    ),
                    path: Some("Outcome.Output Variables".to_string()),
                    line: None,
                    column: None,
                },
            ));
        }
    }
    let mut define_provenance = None;
    let projected = match kind {
        crate::reference::metadata::MetadataRuleKind::Variable => {
            crate::reference::metadata::variable_metadata_batch(*target_entry, budget)
        }
        crate::reference::metadata::MetadataRuleKind::VariableDefine => {
            let define_dataset =
                match crate::rule::resolve_define_dataset(*target_entry, references) {
                    Ok(dataset) => dataset,
                    Err(error) => return Ok(crate::rule::define_failure(error, &fail)),
                };
            crate::reference::metadata::define_variable_metadata_batch(
                *target_entry,
                define_dataset,
                budget,
            )
        }
        crate::reference::metadata::MetadataRuleKind::DefineItem => {
            let define_dataset =
                match crate::rule::resolve_define_dataset(*target_entry, references) {
                    Ok(dataset) => dataset,
                    Err(error) => return Ok(crate::rule::define_failure(error, &fail)),
                };
            let define = references
                .define()
                .expect("resolve_define_dataset resolved the Define reference");
            let mut names = define_item_names.clone();
            names.extend(rule.output_variables.iter().cloned());
            if names.iter().any(|name| {
                matches!(
                    name.as_str(),
                    "define_variable_ccode"
                        | "define_variable_codelist_coded_values"
                        | "define_variable_codelist_coded_codes"
                )
            }) && let Some((variable, oid)) =
                define_dataset.variables().iter().find_map(|variable| {
                    let oid = variable.codelist_oid()?;
                    define.codelist(oid).is_none().then_some((variable, oid))
                })
            {
                return Ok(fail(
                    ExecutionStatus::Incomplete,
                    RuleDiagnostic::from(&EvaluationError::MissingReference {
                        reason: format!(
                            "Define ItemGroup {:?} ItemDef {:?} references missing CodeList {oid:?}",
                            define_dataset.oid(),
                            variable.oid()
                        ),
                    }),
                ));
            }
            define_provenance = Some(define_dataset);
            crate::reference::metadata::define_item_batch(define, define_dataset, budget)
        }
        crate::reference::metadata::MetadataRuleKind::DefineItemLibrary => {
            let define_dataset =
                match crate::rule::resolve_define_dataset(*target_entry, references) {
                    Ok(dataset) => dataset,
                    Err(error) => return Ok(crate::rule::define_failure(error, &fail)),
                };
            let define = references
                .define()
                .expect("resolve_define_dataset resolved the Define reference");
            let library = match target_library_or_report(*target_entry, references, &fail) {
                Ok(library) => library,
                Err(report) => return Ok(report),
            };
            if target_entry
                .domain()
                .filter(|domain| !domain.is_empty())
                .is_none()
            {
                return Ok(crate::rule::metadata_failure(
                    crate::reference::metadata::MetadataInputError::MissingDomain,
                    None,
                    &fail,
                ));
            }
            // CT input failures belong to the operation declaration
            // that reads them. Resolve only the selected package bodies
            // here; the shared DAG evaluator performs the actual list
            // projection once below.
            for operation in &rule.operations {
                if let OperationKind::CtList(query) = &operation.kind
                    && let Err(error) = query.evaluate_attribute_bodies(references, budget)
                {
                    let (status, mut diagnostic) = failure_diagnostic(&error);
                    diagnostic.path = Some(operation.path.clone());
                    return Ok(fail(status, diagnostic));
                }
            }
            define_provenance = Some(define_dataset);
            crate::reference::metadata::define_item_library_batch(
                *target_entry,
                define,
                define_dataset,
                library,
                budget,
            )
        }
        crate::reference::metadata::MetadataRuleKind::VariableLibrary => {
            let library = match target_library_or_report(*target_entry, references, &fail) {
                Ok(library) => library,
                Err(report) => return Ok(report),
            };
            crate::reference::metadata::library_variable_metadata_batch(
                *target_entry,
                library,
                budget,
            )
        }
        other => unreachable!("the variable metadata driver does not admit {other:?}"),
    };
    let (batch, permit) = match projected {
        Ok(projected) => projected,
        Err(error) => return Ok(crate::rule::metadata_failure(error, None, &fail)),
    };
    let batches = std::slice::from_ref(&batch);
    let table = match validate_table(batches) {
        Ok(table) => table,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return Ok(fail(status, diagnostic));
        }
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
    let bound_result = if kind == crate::reference::metadata::MetadataRuleKind::Variable {
        bind_variable_metadata_check(&rule.check, &results, &table, target_entry.schema(), budget)
    } else {
        bind_check(&rule.check, &results, None, &table, budget)
    };
    let mut bound = match bound_result {
        Ok(bound) => bound,
        Err(error) => {
            let (status, diagnostic) = check_bind_failure(error);
            return Ok(fail(status, diagnostic));
        }
    };
    for name in &rule.output_variables {
        if matches!(
            results.get(name),
            Some(EvaluatedOperation::Scalar(_) | EvaluatedOperation::KeyedInt64(_))
        ) {
            match bound.project_output(name, &results, None, &table, budget) {
                Ok(true) => {}
                Ok(false) => {
                    return Ok(fail(
                        ExecutionStatus::Incomplete,
                        output_diagnostic(format!(
                            "output variable {name:?} does not hold a scalar value the metadata rows can project"
                        )),
                    ));
                }
                Err(error) => {
                    let (status, diagnostic) = failure_diagnostic(&error);
                    return Ok(fail(status, diagnostic));
                }
            }
        }
    }
    // The projection only appends trailing columns (guarded-absent
    // columns the binding materialized), so the identity column and
    // every output index stay put in the projected schema.
    let projected = match bound.project_batch(&batch, budget) {
        Ok(projected) => projected,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return Ok(fail(status, diagnostic));
        }
    };
    let projected_batches = vec![projected.batch().clone()];
    let projected_table = match validate_table(&projected_batches) {
        Ok(table) => table,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return Ok(fail(status, diagnostic));
        }
    };
    let list_outputs = match prepare_output_lists(&rule.output_variables, &results, budget) {
        Ok(lists) => lists,
        Err(diagnostic) => return Ok(fail(ExecutionStatus::Incomplete, diagnostic)),
    };
    Ok(crate::rule::variable_report(
        kind,
        *target_entry,
        &projected_batches[0],
        &projected_batches,
        &projected_table,
        bound.plan(),
        permit,
        rule.sensitivity,
        &rule.message,
        &rule.output_variables,
        &list_outputs,
        budget,
        &fail,
        rule.id.clone(),
        define_provenance,
    ))
}
