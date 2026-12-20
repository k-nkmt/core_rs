use super::*;

/// Selects the joined-side spelling of each declared numeric grouped
/// distinct key. Declaration order is preserved; a `--` name expands
/// against the candidate side before presence is tested. Keys of a
/// left-declared source stay on the left, keys of a right-declared
/// source stay on the right, and keys of another source use the right
/// when present — except a declared left join key, which stays left.
pub(super) fn matched_numeric_group_keys(
    source: &TableSource,
    left_domain: Option<&str>,
    right_domain: Option<&str>,
    left: &crate::check::engine::TableMetadata,
    right: &crate::check::engine::TableMetadata,
    spec: &crate::rule::ir::TypedMatch,
    match_keys: &[crate::matching::KeyPair],
) -> Result<Vec<String>, EvaluationError> {
    source
        .group
        .iter()
        .map(|name| {
            let left_name = crate::core::name::expand_name(name.clone(), left_domain).ok();
            let right_name = crate::core::name::expand_name(name.clone(), right_domain).ok();
            let left_present = left_name
                .as_ref()
                .is_some_and(|name| left.name_to_index.contains_key(name));
            let right_present = right_name
                .as_ref()
                .is_some_and(|name| right.name_to_index.contains_key(name));
            let use_right = match source.domain.as_deref() {
                None => false,
                Some(domain) if Some(domain) == left_domain => false,
                Some(domain) if Some(domain) == right_domain => true,
                Some(_)
                    if left_name
                        .as_ref()
                        .is_some_and(|name| match_keys.iter().any(|pair| &pair.left == name)) =>
                {
                    false
                }
                Some(_) => right_present,
            };
            if use_right && right_present {
                Ok(format!("{}.{}", spec.name, right_name.as_deref().unwrap()))
            } else if !use_right && left_present {
                Ok(left_name.unwrap())
            } else {
                Err(EvaluationError::UnknownColumn {
                    name: if use_right { right_name } else { left_name }
                        .unwrap_or_else(|| name.clone()),
                })
            }
        })
        .collect()
}

/// Expands each declared match key on its own side: a `--` key
/// concatenates the target domain on the left and the matched
/// dataset's domain on the right, while plain names pass through.
pub(super) fn expand_match_keys(
    spec: &crate::rule::ir::TypedMatch,
    left_domain: Option<&str>,
    right_domain: Option<&str>,
) -> Result<Vec<crate::matching::KeyPair>, String> {
    spec.keys
        .iter()
        .map(|pair| {
            Ok(crate::matching::KeyPair {
                left: crate::core::name::expand_name(pair.left.clone(), left_domain)?,
                right: crate::core::name::expand_name(pair.right.clone(), right_domain)?,
            })
        })
        .collect()
}

/// Evaluates one typed rule against a target joined with its single
/// `Match Datasets` counterpart: the check scans the gathered joined
/// rows through the same bound plan an unjoined rule uses, while
/// findings report the source rows each pair came from. `Record`
/// findings carry their left origin plus the matched right origin;
/// `Dataset` keeps the failing pairs and projects each declared
/// output off the original tables; `Group` regroups the record
/// findings on the left table's grouping keys. Operations evaluate
/// on their declared sources — never on the join.
#[allow(clippy::too_many_arguments)]
pub(super) fn evaluate_matched_target<'a>(
    rule: &TypedRule,
    spec: &crate::rule::ir::TypedMatch,
    target_batches: &'a [RecordBatch],
    right_entry: &crate::DatasetEntry<'a>,
    right_batches: &'a [RecordBatch],
    relrec_batches: Option<&'a [RecordBatch]>,
    target_entry: &crate::DatasetEntry<'a>,
    source_tables: &HashMap<String, &'a [RecordBatch]>,
    entries: &[crate::DatasetEntry<'a>],
    references: &crate::reference::define_xml::ReferenceData,
    budget: &Budget,
    relrec_wildcard: Option<(&str, &str)>,
    mut batch_outcomes: Option<&mut Vec<(bool, bool)>>,
) -> RuleReport {
    let right_id = right_entry.id();
    let dataset_id = target_entry.id();
    let rule_id = rule.id.clone();
    let fail = |status: ExecutionStatus, diagnostic: RuleDiagnostic| {
        RuleReport::failure(dataset_id, rule_id.clone(), status, diagnostic)
    };
    // `Study` never reaches the per-target path; every other
    // sensitivity folds over the joined row scan.
    if !matches!(
        rule.sensitivity,
        Sensitivity::Record | Sensitivity::Dataset | Sensitivity::Group
    ) {
        return fail(
            ExecutionStatus::Unsupported,
            RuleDiagnostic {
                code: "unsupported",
                message: format!(
                    "the typed pipeline does not implement Sensitivity {:?} over a Match Datasets join yet",
                    rule.sensitivity
                ),
                path: Some(spec.path.clone()),
                line: None,
                column: None,
            },
        );
    }
    let mut operation_references = HashSet::new();
    operation_references.extend(rule.check.operation_references());
    operation_references.extend(
        rule.output_variables
            .iter()
            .filter(|name| name.starts_with('$'))
            .map(String::as_str),
    );
    let dy_operations: Vec<_> = rule
        .operations
        .iter()
        .filter(|operation| matches!(operation.kind, OperationKind::Dy { .. }))
        .collect();
    // `dy` is pair-aligned: the ordinary DAG evaluates every other
    // operation, while the joined projection below registers the dy
    // recipe once its input column positions are known.
    let unjoined_operations: Vec<_> = rule
        .operations
        .iter()
        .filter(|operation| !matches!(operation.kind, OperationKind::Dy { .. }))
        .cloned()
        .collect();
    let mut results = match evaluate_operations(
        &unjoined_operations,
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
    let left_meta = match validate_table(target_batches) {
        Ok(metadata) => metadata,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return fail(status, diagnostic);
        }
    };
    let right_meta = match validate_table(right_batches) {
        Ok(metadata) => metadata,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return fail(status, diagnostic);
        }
    };
    let relrec_meta = match relrec_batches.map(validate_table).transpose() {
        Ok(metadata) => metadata,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return fail(status, diagnostic);
        }
    };
    let domain = target_entry.domain();
    let match_keys = match expand_match_keys(spec, domain, right_entry.domain()) {
        Ok(keys) => keys,
        Err(name) => {
            return fail(
                ExecutionStatus::Incomplete,
                RuleDiagnostic {
                    code: "missing_attribute",
                    message: format!(
                        "match key {name:?} uses the `--` domain prefix but the dataset carries no domain attribute"
                    ),
                    path: Some(spec.path.clone()),
                    line: None,
                    column: None,
                },
            );
        }
    };
    // Numeric grouped distinct keys select their joined side below.
    // Every other grouped operation's keys project onto joined rows
    // through the left table regardless of the operation's source
    // dataset; require those keys there before the joined metadata can
    // resolve a same-named right column instead.
    for operation in &rule.operations {
        if !operation_references.contains(operation.id.as_str()) {
            continue;
        }
        let Some(source) = operation.kind.table_source() else {
            continue;
        };
        if !source.is_grouped() {
            continue;
        }
        if let Some(EvaluatedOperation::GroupedNumericDistinct { grouped, .. }) =
            results.get_mut(&operation.id)
        {
            let key_names = matched_numeric_group_keys(
                source,
                domain,
                right_entry.domain(),
                &left_meta,
                &right_meta,
                spec,
                &match_keys,
            );
            match key_names {
                Ok(key_names) => grouped.set_key_names(key_names),
                Err(error) => {
                    let (status, mut diagnostic) = failure_diagnostic(&error);
                    diagnostic.path = Some(operation.path.clone());
                    return fail(status, diagnostic);
                }
            }
            continue;
        }
        for name in &source.group {
            let expanded = match crate::core::name::expand_name(name.clone(), domain) {
                Ok(expanded) => expanded,
                Err(name) => {
                    return fail(
                        ExecutionStatus::Incomplete,
                        RuleDiagnostic {
                            code: "missing_attribute",
                            message: format!(
                                "column operand {name:?} uses the `--` domain prefix but the \
                                 dataset carries no domain attribute"
                            ),
                            path: Some(operation.path.clone()),
                            line: None,
                            column: None,
                        },
                    );
                }
            };
            if !left_meta.name_to_index.contains_key(&expanded) {
                let error = EvaluationError::UnknownColumn { name: expanded };
                let (status, mut diagnostic) = failure_diagnostic(&error);
                diagnostic.path = Some(operation.path.clone());
                return fail(status, diagnostic);
            }
        }
    }
    // A Basic match binds its declared keys here. RELREC pairs through
    // the relationship table instead; its links bind after the check
    // plan's metadata preflight.
    let bound_keys = if matches!(spec.mode, crate::rule::ir::MatchMode::Basic) {
        match crate::matching::BoundKeys::bind(&match_keys, &left_meta, &right_meta) {
            Ok(keys) => Some(keys),
            Err(error) => {
                return fail(
                    status_of(&error),
                    RuleDiagnostic {
                        code: "evaluation_error",
                        message: error.to_string(),
                        path: Some(spec.path.clone()),
                        line: None,
                        column: None,
                    },
                );
            }
        }
    } else {
        None
    };
    // Every name the check, grouped row projections, or the outputs
    // reference, expanded against the target's domain; qualified
    // `{Name}.{VAR}` names pass through. A `$id` output names an
    // operation result, never a joined column.
    let mut names = Vec::new();
    typed_check_column_names(&rule.check, &mut names);
    for operation in &rule.operations {
        if !operation_references.contains(operation.id.as_str()) {
            continue;
        }
        if let Some(source) = operation.kind.table_source() {
            let key_names = match results.get(&operation.id) {
                Some(EvaluatedOperation::GroupedNumericDistinct { grouped, .. }) => {
                    grouped.key_names()
                }
                _ => &source.group,
            };
            for name in key_names {
                if !names.iter().any(|seen| seen == name) {
                    names.push(name.clone());
                }
            }
        }
    }
    if rule.sensitivity == Sensitivity::Group {
        for name in &rule.grouping {
            if !names.iter().any(|seen| seen == name) {
                names.push(name.clone());
            }
        }
    }
    names.extend(rule.output_variables.iter().filter_map(|name| {
        if name.starts_with('$') {
            return None;
        }
        Some(
            relrec_wildcard
                .and_then(|(placeholder, counterpart)| {
                    substitute_relrec_wildcard(name, placeholder, counterpart)
                })
                .unwrap_or_else(|| name.clone()),
        )
    }));
    let mut dy_targets = Vec::with_capacity(dy_operations.len());
    for operation in &dy_operations {
        let OperationKind::Dy { name } = &operation.kind else {
            unreachable!("dy_operations filters the dy kind");
        };
        // The reference must be the matched table's own RFSTDTC:
        // gather it qualified so a left column can never substitute.
        if !right_meta.name_to_index.contains_key("RFSTDTC") {
            return fail(
                ExecutionStatus::Incomplete,
                RuleDiagnostic {
                    code: "missing_attribute",
                    message: format!(
                        "column {:?} does not exist",
                        format!("{}.RFSTDTC", spec.name)
                    ),
                    path: Some(operation.path.clone()),
                    line: None,
                    column: None,
                },
            );
        }
        let target_name = match crate::core::name::expand_name(name.clone(), domain) {
            Ok(name) => name,
            Err(name) => {
                return fail(
                    ExecutionStatus::Incomplete,
                    RuleDiagnostic {
                        code: "missing_attribute",
                        message: format!(
                            "column operand {name:?} uses the `--` domain prefix but the \
                             dataset carries no domain attribute"
                        ),
                        path: Some(operation.path.clone()),
                        line: None,
                        column: None,
                    },
                );
            }
        };
        // Gather a declared target only. An absent target must not
        // resolve through a same-named right column below.
        if left_meta.name_to_index.contains_key(&target_name) {
            names.push(name.clone());
        }
        dy_targets.push(target_name);
    }
    if !dy_targets.is_empty() {
        names.push(format!("{}.RFSTDTC", spec.name));
    }
    let mut expanded = Vec::with_capacity(names.len());
    for name in names {
        match crate::core::name::expand_name(name, domain) {
            Ok(name) => expanded.push(name),
            Err(name) => {
                return fail(
                    ExecutionStatus::Incomplete,
                    RuleDiagnostic {
                        code: "missing_attribute",
                        message: format!(
                            "column operand {name:?} uses the `--` domain prefix but the \
                             dataset carries no domain attribute"
                        ),
                        path: Some(spec.path.clone()),
                        line: None,
                        column: None,
                    },
                );
            }
        }
    }
    let columns = match crate::matching::JoinedColumns::resolve(
        &spec.name,
        &left_meta,
        &right_meta,
        &expanded.iter().map(String::as_str).collect::<Vec<_>>(),
    ) {
        Ok(columns) => columns,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return fail(status, diagnostic);
        }
    };
    // Grouping keys bind in the joined row space: left-first for
    // unqualified names, with `{Match}.NAME` or a right-only name
    // resolving to the matched table through `JoinedColumns`.
    let mut group_key_error = None;
    let group_keys = if rule.sensitivity == Sensitivity::Group {
        match crate::rule::report::group_findings::bind_key_columns(
            columns.metadata(),
            domain,
            &rule.grouping,
        ) {
            Ok(keys) => Some(keys),
            Err(error) => {
                group_key_error = Some(error);
                None
            }
        }
    } else {
        None
    };
    for (operation, target_name) in dy_operations.iter().zip(&dy_targets) {
        // Absence is a target-table fact. The absent name was not
        // gathered above, so a same-named right column cannot substitute;
        // whether the Check's exact guard shape permits evaluation is
        // decided on the bound plan below.
        let target = left_meta
            .name_to_index
            .contains_key(target_name)
            .then(|| columns.metadata().name_to_index[target_name]);
        let reference_name = format!("{}.RFSTDTC", spec.name);
        let reference = match columns.metadata().name_to_index.get(&reference_name) {
            Some(&index) => index,
            None => {
                return fail(
                    ExecutionStatus::Incomplete,
                    RuleDiagnostic {
                        code: "missing_attribute",
                        message: format!("column {reference_name:?} does not exist"),
                        path: Some(operation.path.clone()),
                        line: None,
                        column: None,
                    },
                );
            }
        };
        let text = |index| {
            matches!(
                columns.metadata().field_types[index],
                DataType::Utf8 | DataType::LargeUtf8
            )
        };
        if target.is_some_and(|index| !text(index)) || !text(reference) {
            let wrong = target.filter(|&index| !text(index)).unwrap_or(reference);
            let error = EvaluationError::UnsupportedType {
                data_type: columns.metadata().field_types[wrong].clone(),
            };
            return fail(
                status_of(&error),
                RuleDiagnostic {
                    code: "evaluation_error",
                    message: error.to_string(),
                    path: Some(operation.path.clone()),
                    line: None,
                    column: None,
                },
            );
        }
        results.insert(
            operation.id.clone(),
            EvaluatedOperation::Dy { target, reference },
        );
    }
    // Membership against a grouped numeric distinct reads its tested
    // column even when presence guards would fold the leaf away. Report
    // that missing physical input before outcome planning rewrites or
    // binding drops the guarded branch.
    let mut checks = vec![&rule.check];
    let mut seen_checks = HashSet::new();
    while let Some(check) = checks.pop() {
        if !seen_checks.insert(check.node_key()) {
            continue;
        }
        match check {
            TypedCheck::All(children) | TypedCheck::Any(children) => {
                checks.extend(children.iter().rev())
            }
            TypedCheck::Not(child) => checks.push(child),
            TypedCheck::Membership {
                name: NameRef::Column(name),
                values: MembershipValues::Operation(id),
                ..
            } if matches!(
                results.get(id),
                Some(EvaluatedOperation::GroupedNumericDistinct { .. })
            ) =>
            {
                let name = crate::core::name::expand_name(name.clone(), domain)
                    .expect("physical check names were expanded before the join");
                if !columns.metadata().name_to_index.contains_key(&name) {
                    let (status, mut diagnostic) =
                        failure_diagnostic(&EvaluationError::UnknownColumn { name });
                    diagnostic.path = rule
                        .operations
                        .iter()
                        .find(|operation| operation.id == *id)
                        .map(|operation| operation.path.clone());
                    return fail(status, diagnostic);
                }
            }
            _ => (),
        }
    }
    let (table_outcome_columns, mut table_outcome_plans) =
        match prepare_table_outcome_plans(rule, domain, &columns, &spec.name, &right_meta) {
            Ok(prepared) => prepared,
            Err(TableOutcomePreparationError::MissingDomain(name)) => {
                return fail(
                    ExecutionStatus::Incomplete,
                    RuleDiagnostic {
                        code: "missing_attribute",
                        message: format!(
                            "column operand {name:?} uses the `--` domain prefix but the \
                         dataset carries no domain attribute"
                        ),
                        path: Some(spec.path.clone()),
                        line: None,
                        column: None,
                    },
                );
            }
            Err(TableOutcomePreparationError::MixedSources) => {
                return fail(
                    ExecutionStatus::Unsupported,
                    RuleDiagnostic {
                        code: "unsupported",
                        message: "a whole-table check leaf whose columns resolve to both sides of \
                              a Match Datasets join is not supported"
                            .to_string(),
                        path: Some(spec.path.clone()),
                        line: None,
                        column: None,
                    },
                );
            }
        };
    // Dynamic RELREC counterpart resolution proves these expanded
    // columns absent from the counterpart schema. Their emptiness is
    // therefore definitive rather than an unknown scan input: without
    // this, a missing `--TRT`/`--DECOD` sibling would propagate Skip
    // through the Boolean groups even though the rule's `not_exists`
    // guards describe exactly that absence.
    let mut absent_empty_columns = HashSet::new();
    if relrec_wildcard.is_some() {
        for name in &expanded {
            if let Some(variable) = name.strip_prefix("RELREC.")
                && !right_meta.name_to_index.contains_key(variable)
            {
                absent_empty_columns.insert(name.clone());
            }
        }
    }
    let absent_empty = (!absent_empty_columns.is_empty()).then_some(&absent_empty_columns);
    let binding = if table_outcome_columns.is_empty() && absent_empty.is_none() {
        bind_check(&rule.check, &results, domain, columns.metadata(), budget)
    } else {
        bind_check_with_table_outcomes(
            &rule.check,
            &results,
            domain,
            columns.metadata(),
            budget,
            &table_outcome_columns,
            absent_empty,
        )
    };
    let mut bound = match binding {
        Ok(bound) => bound,
        Err(error) => {
            let (status, diagnostic) = check_bind_failure(error);
            return fail(status, diagnostic);
        }
    };
    // A missing `dy` target evaluates only when the root `all` guards
    // it with `is_complete_date`. Apply the shared guard rewrite to the
    // bound plan so its exact leaves and output evidence stay identical.
    let mut guarded_targets = HashSet::new();
    for (operation, target_name) in dy_operations.iter().zip(&dy_targets) {
        if !left_meta.name_to_index.contains_key(target_name)
            && guarded_targets.insert(target_name)
            && !bound.rebind_absent_dy_target(
                target_name,
                |id| {
                    dy_operations
                        .iter()
                        .zip(&dy_targets)
                        .any(|(op, target)| op.id == id && target == target_name)
                },
                |name| {
                    operation_references.contains(name)
                        || columns.metadata().name_to_index.contains_key(name)
                },
            )
        {
            return fail(
                ExecutionStatus::Incomplete,
                RuleDiagnostic {
                    code: "missing_attribute",
                    message: format!("column {target_name:?} does not exist"),
                    path: Some(operation.path.clone()),
                    line: None,
                    column: None,
                },
            );
        }
    }
    // Presence-guard rewriting may make a table leaf unreachable and
    // fold it out of the executable plan. Only survivors may scan their
    // source table; otherwise an intentionally absent guarded column
    // would surface as a missing-column error.
    let needed_outcome_columns = bound.plan().outcome_column_names();
    table_outcome_plans.retain(|plan| {
        needed_outcome_columns
            .iter()
            .any(|name| *name == plan.column)
    });
    let base_columns = columns.metadata().name_to_index.len();
    let (lists, prepare_error) =
        match prepare_output_lists(&rule.output_variables, &results, budget) {
            Ok(lists) => (lists, None),
            Err(diagnostic) => (HashMap::new(), Some(diagnostic)),
        };
    let mut resolved = match prepare_error {
        Some(diagnostic) => Err(diagnostic),
        None => resolve_outputs(
            &rule.output_variables,
            &results,
            &mut bound,
            base_columns,
            domain,
            columns.metadata(),
            &lists,
            rule.sensitivity == Sensitivity::Dataset,
            rule.sensitivity != Sensitivity::Dataset,
            relrec_wildcard,
            budget,
        ),
    };
    // A matched `Dataset` finding projects column outputs off the
    // original tables, while a typed scalar output carries one
    // evaluation-wide value. Row-aligned and grouped projections have
    // no per-source origin and no Dataset output meaning here.
    if rule.sensitivity == Sensitivity::Dataset
        && let Ok((names, outputs)) = &mut resolved
    {
        for (name, output) in names.iter().zip(outputs.iter_mut()) {
            match output {
                ResolvedOutput::Scalar {
                    source_dataset_id, ..
                }
                | ResolvedOutput::NumericList {
                    source_dataset_id, ..
                } => {
                    *source_dataset_id =
                        scalar_source_dataset_id(name, &rule.operations, target_entry, entries);
                }
                _ => {}
            }
        }
        let adoptable = outputs.iter().all(|output| match output {
            ResolvedOutput::Column(index) => *index < base_columns,
            ResolvedOutput::Text(_)
            | ResolvedOutput::Scalar { .. }
            | ResolvedOutput::NumericList { .. } => true,
            _ => false,
        });
        if !adoptable {
            return fail(
                ExecutionStatus::Unsupported,
                RuleDiagnostic {
                    code: "unsupported",
                    message: "the typed pipeline does not implement this Output Variables shape \
                              over a Match Datasets join yet"
                        .to_string(),
                    path: Some("Outcome.Output Variables".to_string()),
                    line: None,
                    column: None,
                },
            );
        }
    }
    // The projection appends the same columns to every span batch —
    // project the typed zero-row joined batch once for the
    // evaluation metadata.
    let projected_empty = match bound.project_batch(&columns.empty_batch(), budget) {
        Ok(batch) => batch,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return fail(status, diagnostic);
        }
    };
    let projected_metadata = {
        let preflight_batch = match append_empty_table_outcome_columns(
            projected_empty.batch(),
            &table_outcome_plans,
            budget,
        ) {
            Ok(batch) => batch,
            Err(error) => {
                let (status, diagnostic) = failure_diagnostic(&error);
                return fail(status, diagnostic);
            }
        };
        match validate_table(std::slice::from_ref(preflight_batch.batch())) {
            Ok(metadata) => metadata,
            Err(error) => {
                let (status, diagnostic) = failure_diagnostic(&error);
                return fail(status, diagnostic);
            }
        }
    };
    // The pair index binds after the plan's metadata preflight — name
    // and operand-type problems surface first.
    let mut evaluator = match crate::check::engine::TableEvaluator::new_with_references(
        bound.plan(),
        &projected_metadata,
        references,
        budget,
    ) {
        Ok(evaluator) => evaluator,
        Err(failure) => {
            return fail(status_of(failure.error()), engine_diagnostic(&failure));
        }
    };
    let rebased_table_outcomes = match evaluate_table_outcome_plans(
        table_outcome_plans,
        &left_meta,
        &right_meta,
        target_batches,
        right_batches,
        budget,
    ) {
        Ok(outcomes) => outcomes,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return fail(status, diagnostic);
        }
    };
    enum PairSource<'a> {
        Basic(crate::matching::BoundKeys, crate::matching::RightIndex<'a>),
        Relrec(crate::matching::RelrecLinks<'a>),
    }
    let pair_source = match (&spec.mode, bound_keys) {
        (crate::rule::ir::MatchMode::Relrec { wildcard }, _) => {
            let left_domain = domain
                .filter(|domain| !domain.is_empty())
                .expect("RELREC target domains validate before table loads");
            let right_domain = relrec_wildcard
                .map(|(_, counterpart)| counterpart)
                .or_else(|| wildcard.as_deref())
                .expect("RELREC evaluation records an explicit or discovered counterpart domain");
            match crate::matching::RelrecLinks::bind(
                &left_meta,
                &right_meta,
                relrec_batches.expect("a RELREC match loaded the relation table"),
                relrec_meta
                    .as_ref()
                    .expect("a RELREC match validated the relation table"),
                right_batches,
                left_domain,
                right_domain,
                budget,
            ) {
                Ok(links) => PairSource::Relrec(links),
                Err(error) => {
                    return fail(
                        status_of(&error),
                        RuleDiagnostic {
                            path: Some(spec.path.clone()),
                            ..(&error).into()
                        },
                    );
                }
            }
        }
        (crate::rule::ir::MatchMode::Basic, Some(bound)) => {
            match crate::matching::RightIndex::build(&bound, right_batches, budget) {
                Ok(index) => PairSource::Basic(bound, index),
                Err(error) => {
                    let (status, diagnostic) = failure_diagnostic(&error);
                    return fail(status, diagnostic);
                }
            }
        }
        _ => unreachable!("evaluate_matched_target admits only Basic and RELREC pairings"),
    };

    enum Collector<'a> {
        Record(FindingCollector<'a>),
        Dataset(crate::rule::MatchedDatasetCollector),
        // Output resolution already failed: retain only whether any
        // joined row fails before surfacing the resolution error.
        Survey {
            saw_fail: bool,
            saw_rows: bool,
            saw_skip: bool,
        },
    }
    let (resolved_names, outputs, resolution_error) = match resolved {
        Ok((names, outputs)) => (names, outputs, None),
        Err(diagnostic) => (Vec::new(), Vec::new(), Some(diagnostic)),
    };
    let mut collector = if resolution_error.is_some() {
        Collector::Survey {
            saw_fail: false,
            saw_rows: false,
            saw_skip: false,
        }
    } else {
        match rule.sensitivity {
            Sensitivity::Dataset => {
                Collector::Dataset(match crate::rule::MatchedDatasetCollector::new(budget) {
                    Ok(collector) => collector,
                    Err(error) => {
                        let (status, diagnostic) = failure_diagnostic(&error);
                        return fail(status, diagnostic);
                    }
                })
            }
            _ => Collector::Record(
                match FindingCollector::new(
                    dataset_id,
                    &rule.message,
                    &resolved_names,
                    outputs.clone(),
                    Some(right_id),
                    budget,
                ) {
                    Ok(collector) => collector,
                    Err(error) => {
                        let (status, diagnostic) = failure_diagnostic(&error);
                        return fail(status, diagnostic);
                    }
                },
            ),
        }
    };

    let mut failure = None;
    if let Some(outcomes) = batch_outcomes.as_deref_mut() {
        outcomes.resize(target_batches.len(), (false, false));
    }
    let join_result = crate::matching::for_each_pairs_span::<EvaluationError>(
        &columns,
        target_batches,
        right_batches,
        budget,
        |batch, ordinal, base| match &pair_source {
            PairSource::Basic(bound, index) => {
                index.match_batch(bound, spec.join, batch, ordinal, base, budget)
            }
            PairSource::Relrec(links) => links.match_batch(batch, ordinal, base, budget),
        },
        |span| {
            if failure.is_some() {
                return Ok(());
            }
            let projected = bound.project_matched_batch(span.batch, budget, span.rows)?;
            let outcome_batch = append_table_outcome_columns(
                projected.batch(),
                span.rows,
                &rebased_table_outcomes,
                budget,
            )?;
            match evaluator.evaluate_batch(
                outcome_batch.batch(),
                0,
                0,
                budget,
                &mut |context, tags| {
                    let mut collect = |tags: &mut dyn Iterator<
                        Item = Result<crate::core::outcome::RowOutcome, EvaluationError>,
                    >| match &mut collector {
                        Collector::Record(collector) => {
                            collector.on_matched_span(context, tags, span.rows)
                        }
                        Collector::Dataset(collector) => {
                            collector.on_matched_span(context, tags, span.rows)
                        }
                        Collector::Survey {
                            saw_fail,
                            saw_rows,
                            saw_skip,
                        } => {
                            *saw_rows = true;
                            for tag in tags {
                                match tag? {
                                    crate::core::outcome::RowOutcome::Fail => *saw_fail = true,
                                    crate::core::outcome::RowOutcome::Skip => *saw_skip = true,
                                    crate::core::outcome::RowOutcome::Pass => (),
                                }
                            }
                            Ok(())
                        }
                    };
                    if let Some(outcomes) = batch_outcomes.as_deref_mut() {
                        let outcome = &mut outcomes[span.rows[0].left.batch_ordinal];
                        outcome.0 = true;
                        let mut tags = tags.inspect(|tag| {
                            outcome.1 |= matches!(tag, Ok(crate::core::outcome::RowOutcome::Skip));
                        });
                        collect(&mut tags)
                    } else {
                        collect(tags)
                    }
                },
            ) {
                Ok(()) => Ok(()),
                Err(f) => {
                    failure = Some(f);
                    Err(EvaluationError::Backend {
                        reason: "match evaluation stopped after a failure".to_string(),
                    })
                }
            }
        },
    );
    if let Some(failure) = failure {
        return fail(status_of(failure.error()), engine_diagnostic(&failure));
    }
    if let Err(error) = join_result {
        let (status, diagnostic) = failure_diagnostic(&error);
        return fail(status, diagnostic);
    }

    // A nonempty left with no join pairs yields no spans at all; the
    // helpers report it as an unmatched join rather than an empty
    // input.
    let left_has_rows = target_batches.iter().any(|batch| batch.num_rows() > 0);
    let outcome_report = |saw_rows: bool, saw_skip: bool| {
        let outcome = crate::rule::aggregate_outcome(false, saw_rows, saw_skip);
        let diagnostic = (outcome == crate::CheckOutcome::Skip).then(|| {
            if saw_rows || !left_has_rows {
                crate::rule::skip_diagnostic(saw_rows)
            } else {
                RuleDiagnostic {
                    code: "no_matched_rows",
                    message: format!("the join produced no rows for match dataset {right_id:?}"),
                    path: Some(spec.path.clone()),
                    line: None,
                    column: None,
                }
            }
        });
        RuleReport {
            rule_metadata: crate::RuleMetadata::default(),
            rule_id: rule_id.clone(),
            dataset_id: dataset_id.to_string(),
            status: ExecutionStatus::Succeeded,
            outcome: Some(outcome),
            diagnostic,
            result_permit: None,
            findings: match rule.sensitivity {
                Sensitivity::Dataset => crate::rule::Findings::Dataset(None),
                Sensitivity::Group => crate::rule::Findings::Group(Vec::new()),
                _ => crate::rule::Findings::Record(Vec::new()),
            },
            matched_dataset_id: Some(Arc::from(right_id)),
        }
    };

    match collector {
        Collector::Survey {
            saw_fail,
            saw_rows,
            saw_skip,
        } => {
            if saw_fail {
                if let Some((status, diagnostic)) = group_key_error {
                    return fail(status, diagnostic);
                }
                return fail(
                    ExecutionStatus::Incomplete,
                    resolution_error.expect("a survey collector pairs a resolution failure"),
                );
            }
            outcome_report(saw_rows, saw_skip)
        }
        Collector::Record(collector) => {
            let report = crate::rule::matched_record_report(
                rule_id.clone(),
                dataset_id,
                right_id,
                &spec.path,
                left_has_rows,
                collector,
            );
            if rule.sensitivity != Sensitivity::Group {
                return report;
            }
            if report.outcome == Some(CheckOutcome::Fail)
                && let Some((status, diagnostic)) = group_key_error
            {
                return fail(status, diagnostic);
            }
            let Some(group_keys) = group_keys else {
                return report;
            };
            let (key_names, key_indices): (Vec<String>, Vec<usize>) =
                group_keys.into_iter().unzip();
            let key_sources = key_indices
                .iter()
                .map(|&index| columns.source_of(index))
                .collect::<Vec<_>>();
            crate::rule::report::group_findings::regroup_matched(
                report,
                target_batches,
                right_batches,
                &key_names,
                &key_sources,
                budget,
                &fail,
            )
        }
        Collector::Dataset(collector) => {
            match crate::rule::matched_dataset_report(
                rule_id.clone(),
                dataset_id,
                right_id,
                &spec.path,
                left_has_rows,
                &rule.message,
                &resolved_names,
                &outputs,
                collector,
                &columns,
                target_batches,
                right_batches,
                budget,
            ) {
                Ok(report) => report,
                Err((status, diagnostic)) => fail(status, diagnostic),
            }
        }
    }
}
