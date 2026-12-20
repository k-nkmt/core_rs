use super::*;

/// Places a Study implementation gap on the rule-wide report shape —
/// never on per-target reports, which a whole-submission rule does not have.
pub(super) fn unsupported_study_submission(
    rule: &TypedRule,
    path: &str,
    message: String,
) -> crate::SubmissionReport {
    let study = crate::rule::StudyReport::without_finding(
        ExecutionStatus::Unsupported,
        None,
        Some(RuleDiagnostic {
            code: "unsupported",
            message,
            path: Some(path.to_string()),
            line: None,
            column: None,
        }),
    );
    crate::SubmissionReport::from_study_report(
        rule.id.clone(),
        Some(rule.sensitivity),
        Some(rule.message.clone()),
        study,
    )
}

/// Validates and converts the adopted Study Domain Presence shape.
/// Structural deviations carry the same path precedence as submission
/// evaluation: authored rule sections first, then the Check shape.
pub(crate) fn study_presence_condition(
    rule: &TypedRule,
) -> Result<crate::check::domain_presence::DomainCondition, &'static str> {
    let submission_wide_scope = matches!(rule.scope.classes, crate::core::scope::Selector::Any)
        && matches!(
            rule.scope.domains_include,
            None | Some(crate::core::scope::Selector::Any)
        )
        && rule.scope.domains_exclude.is_none()
        && rule.scope.include_split_datasets.is_none();
    if !rule.matches.is_empty() {
        return Err("Match Datasets");
    }
    if !rule.operations.is_empty() {
        return Err("Operations");
    }
    if !rule.grouping.is_empty() {
        return Err("Grouping_Variables");
    }
    if !submission_wide_scope {
        return Err("Scope");
    }
    domain_condition_from_typed(&rule.check, &HashMap::new())
        .filter(|condition| condition.missing_study_domain().is_some())
        .ok_or("Check")
}

pub(super) fn rewrite_define_presence_filename(check: &TypedCheck) -> TypedCheck {
    check.map_leaves(|leaf| match leaf {
        TypedCheck::Presence {
            name: NameRef::Column(name),
            operator,
        } if name == "filename"
            && matches!(
                operator,
                crate::check::presence::PresenceOperator::Empty
                    | crate::check::presence::PresenceOperator::NonEmpty
            ) =>
        {
            TypedCheck::Comparison(ComparisonLeaf {
                operator: crate::check::comparison::Operator::EqualTo,
                name: NameRef::Column(
                    crate::rule::report::define_presence::SUBMITTED_COLUMN.to_string(),
                ),
                operand: ComparisonOperand::Boolean(matches!(
                    operator,
                    crate::check::presence::PresenceOperator::NonEmpty
                )),
                conversion: None,
            })
        }
        _ => leaf.clone(),
    })
}

/// Evaluates a `Sensitivity: Study` `Record Data` or `STF Metadata`
/// rule once over the submission, through the normal typed-DAG
/// evaluation and check-binding pipeline. The submission context has
/// no target dataset: operations read the inventory, the references,
/// earlier results, or cross-dataset sources declared with an
/// explicit domain; the check binds over the submission rowspace —
/// one `file_tag_name` row per declared STF file tag in the STF
/// projection form, the reference-only rowspace otherwise — and the
/// per-row outcomes fold into the single submission verdict with the
/// normal three-valued Boolean composition. `define.xml` presence is
/// a schema-level constant of the rowspace: the pseudo-column exists
/// exactly when a parsed Define-XML document was provided.
pub(super) fn evaluate_study_submission<F, E>(
    rule: &TypedRule,
    inventory: &crate::core::dataset::Inventory<'_>,
    references: &crate::reference::define_xml::ReferenceData,
    budget: &Budget,
    load_table: F,
) -> Result<crate::SubmissionReport, E>
where
    F: FnMut(&str) -> Result<Option<Vec<RecordBatch>>, E>,
{
    use crate::rule::report::study;
    let study_report = |report: study::StudyReport| {
        crate::SubmissionReport::from_study_report(
            rule.id.clone(),
            Some(rule.sensitivity),
            Some(rule.message.clone()),
            report,
        )
    };
    let fail = |status: ExecutionStatus, diagnostic: RuleDiagnostic| {
        study_report(crate::rule::StudyReport::without_finding(
            status,
            None,
            Some(diagnostic),
        ))
    };

    // Admission is type/grain/dependency capability, decided by the
    // shared validator; the runtime gates are defensive for
    // programmatic entry points that skip validation.
    if let Some(issue) = crate::rule::ir::study_capability_issues(rule)
        .into_iter()
        .next()
    {
        let status = if issue.code == "invalid_definition" {
            ExecutionStatus::Error
        } else {
            ExecutionStatus::Unsupported
        };
        return Ok(fail(
            status,
            RuleDiagnostic {
                code: issue.code,
                message: issue.message,
                path: Some(issue.path),
                line: None,
                column: None,
            },
        ));
    }

    // The STF document is the projection input of the STF form, so
    // its absence is reported before any other evaluation problem.
    let stf_form = rule.rule_type == RuleTypeKind::StfMetadata;
    if stf_form && references.stf().is_none() {
        return Ok(fail(
            ExecutionStatus::Incomplete,
            RuleDiagnostic {
                code: "missing_reference",
                message: "an STF Metadata Check requires a parsed STF document supplied through \
                          ReferenceData::with_stf"
                    .to_string(),
                path: None,
                line: None,
                column: None,
            },
        ));
    }
    let stf = references.stf();

    // The synthetic target is unreachable for target metadata: capability
    // validation rejects every target-dependent operation before this point.
    let target = crate::DatasetEntry::new("");
    if let Some((status, diagnostic)) =
        operation_reference_preflight(&rule.operations, &target, references, budget)
    {
        return Ok(fail(status, diagnostic));
    }

    // Inventory/schema metadata preflight in declaration order — these
    // are metadata-input failures, not evaluation failures.
    if let Some((status, diagnostic)) = operation_inventory_schema_input_failure(
        &rule.operations,
        None,
        inventory.entries(),
        budget,
        false,
    ) {
        return Ok(fail(status, diagnostic));
    }

    // Cross-dataset sources resolve from the inventory by their
    // explicit domain; the DAG evaluator reads their tables through
    // the source map.
    let sources = match resolve_operation_sources(&rule.operations, inventory) {
        Ok(sources) => sources,
        Err(diagnostic) => return Ok(fail(ExecutionStatus::Incomplete, diagnostic)),
    };
    let mut cache = crate::rule::TableCache::new(load_table);
    let mut loaded: HashMap<String, Vec<RecordBatch>> = HashMap::new();
    for (domain, entry, _) in &sources {
        if loaded.contains_key(*domain) {
            continue;
        }
        if let Some(batches) = cache.get(entry.id())? {
            loaded.insert((*domain).to_string(), batches.clone());
        }
    }
    let source_tables: HashMap<String, &[RecordBatch]> = loaded
        .iter()
        .map(|(domain, batches)| (domain.clone(), batches.as_slice()))
        .collect();

    // The typed DAG evaluates once per submission.
    let results = match evaluate_operations(
        &rule.operations,
        &[],
        &source_tables,
        inventory.entries(),
        &target,
        references,
        budget,
    ) {
        Ok(results) => results,
        Err(failure) => {
            let (status, diagnostic) = operation_failure(failure);
            return Ok(fail(status, diagnostic));
        }
    };

    // The submission rowspace: `file_tag_name` carries one row per
    // declared STF file tag in the STF projection form; `define.xml`
    // exists exactly when the document was provided. A tagless STF
    // scans one all-null surrogate row so the single submission
    // outcome still folds — the null cell contributes no present
    // value, which matches the empty-collection meaning.
    let tags: &[String] = stf.map_or(&[], |stf| stf.file_tags());
    let rows = if stf_form { tags.len().max(1) } else { 1 };
    let mut fields = Vec::new();
    let mut columns: Vec<arrow_array::ArrayRef> = Vec::new();
    if stf_form {
        fields.push(arrow_schema::Field::new(
            "file_tag_name",
            arrow_schema::DataType::LargeUtf8,
            true,
        ));
        let values: Vec<Option<&str>> = (0..rows)
            .map(|row| tags.get(row).map(String::as_str))
            .collect();
        columns.push(std::sync::Arc::new(
            arrow_array::LargeStringArray::from_iter(values),
        ));
    }
    if references.define().is_some() {
        fields.push(arrow_schema::Field::new(
            "define.xml",
            arrow_schema::DataType::LargeUtf8,
            true,
        ));
        columns.push(std::sync::Arc::new(
            arrow_array::LargeStringArray::from_iter(vec![None::<&str>; rows]),
        ));
    }
    let schema = std::sync::Arc::new(arrow_schema::Schema::new(fields));
    // A reference-only rowspace has no columns whose length Arrow
    // could infer: carry the one submission row explicitly.
    let batch = match RecordBatch::try_new_with_options(
        schema,
        columns,
        &arrow_array::RecordBatchOptions::new().with_row_count(Some(rows)),
    ) {
        Ok(batch) => batch,
        Err(error) => {
            return Ok(fail(
                ExecutionStatus::Error,
                RuleDiagnostic {
                    code: "invalid_input",
                    message: format!("the submission rowspace batch is malformed: {error}"),
                    path: None,
                    line: None,
                    column: None,
                },
            ));
        }
    };
    let batches = vec![batch];
    let metadata = match validate_table(&batches) {
        Ok(metadata) => metadata,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return Ok(fail(status, diagnostic));
        }
    };

    let bound = match bind_check(&rule.check, &results, None, &metadata, budget) {
        Ok(bound) => bound,
        Err(error) => {
            let (status, diagnostic) = check_bind_failure(error);
            return Ok(fail(status, diagnostic));
        }
    };
    let scan_batches;
    let scan_metadata;
    if bound.has_projections() {
        let mut projected = Vec::new();
        for batch in &batches {
            match bound.project_batch(batch, budget) {
                Ok(projection) => projected.push(projection.batch().clone()),
                Err(error) => {
                    let (status, diagnostic) = failure_diagnostic(&error);
                    return Ok(fail(status, diagnostic));
                }
            }
        }
        match validate_table(&projected) {
            Ok(table) => {
                scan_batches = projected;
                scan_metadata = table;
            }
            Err(error) => {
                let (status, diagnostic) = failure_diagnostic(&error);
                return Ok(fail(status, diagnostic));
            }
        }
    } else {
        scan_batches = batches;
        scan_metadata = metadata;
    }

    let (mut saw_fail, mut saw_rows, mut saw_skip) = (false, false, false);
    let scan = crate::check::engine::evaluate_table_with_references(
        bound.plan(),
        &scan_batches,
        &scan_metadata,
        references,
        budget,
        &mut |_, tags| {
            saw_rows = true;
            for tag in tags {
                match tag? {
                    crate::core::outcome::RowOutcome::Fail => saw_fail = true,
                    crate::core::outcome::RowOutcome::Skip => saw_skip = true,
                    crate::core::outcome::RowOutcome::Pass => {}
                }
            }
            Ok(())
        },
    );
    if let Err(failure) = scan {
        return Ok(fail(
            status_of(failure.error()),
            engine_diagnostic(&failure),
        ));
    }
    let outcome = crate::rule::aggregate_outcome(saw_fail, saw_rows, saw_skip);
    match outcome {
        CheckOutcome::Pass => {
            return Ok(study_report(study::report(
                ExecutionStatus::Succeeded,
                Some(CheckOutcome::Pass),
                None,
            )));
        }
        CheckOutcome::Skip => {
            return Ok(study_report(study::report(
                ExecutionStatus::Succeeded,
                Some(CheckOutcome::Skip),
                Some(crate::rule::skip_diagnostic(saw_rows)),
            )));
        }
        CheckOutcome::Fail => {}
    }

    // Output projection — scalar and set operation results project
    // once per submission; the STF `study_id` document constant is a
    // borrowed text. Shared string lists are cached per operation so
    // the output and the adapted reason clone one `Arc`.
    let mut shared_lists: HashMap<&str, std::sync::Arc<crate::operations::StringList>> =
        HashMap::new();
    let invalid_output = |index: usize, message: String| {
        fail(
            ExecutionStatus::Incomplete,
            RuleDiagnostic {
                code: "invalid_output",
                message,
                path: Some(format!("Outcome.Output Variables[{index}]")),
                line: None,
                column: None,
            },
        )
    };
    let mut specs: Vec<study::StudyValueSpec<'_>> = Vec::new();
    for (index, name) in rule.output_variables.iter().enumerate() {
        if name == "study_id" && stf_form {
            let stf = stf.expect("stf form requires the document");
            specs.push(study::StudyValueSpec {
                name,
                value: study::StudyOutputSpec::Text(stf.study_id()),
                source_dataset_id: None,
            });
            continue;
        }
        if !name.starts_with('$') {
            return Ok(invalid_output(
                index,
                format!("output variable {name:?} is not part of the Study submission projection"),
            ));
        }
        let Some(evaluated) = results.get(name) else {
            return Ok(invalid_output(
                index,
                format!("output variable {name:?} is not a defined operation"),
            ));
        };
        match evaluated {
            EvaluatedOperation::Scalar(scalar) => {
                specs.push(study::StudyValueSpec {
                    name,
                    value: study::StudyOutputSpec::Scalar(scalar.value()),
                    source_dataset_id: scalar_source_dataset_id(
                        name,
                        &rule.operations,
                        &target,
                        inventory.entries(),
                    ),
                });
            }
            EvaluatedOperation::TextList(list) => {
                let arc = match shared_text_list(&mut shared_lists, name, list.values(), budget) {
                    Ok(arc) => arc,
                    Err((status, diagnostic)) => return Ok(fail(status, diagnostic)),
                };
                specs.push(study::StudyValueSpec {
                    name,
                    value: study::StudyOutputSpec::List(arc),
                    source_dataset_id: None,
                });
            }
            EvaluatedOperation::Distinct(crate::operations::TypedDistinctValues::Text(
                distinct,
            )) => {
                let arc = match shared_text_list(&mut shared_lists, name, distinct.values(), budget)
                {
                    Ok(arc) => arc,
                    Err((status, diagnostic)) => return Ok(fail(status, diagnostic)),
                };
                specs.push(study::StudyValueSpec {
                    name,
                    value: study::StudyOutputSpec::List(arc),
                    source_dataset_id: None,
                });
            }
            EvaluatedOperation::Indeterminate => {
                return Ok(invalid_output(
                    index,
                    format!(
                        "output variable {name:?} is indeterminate — a source it reads is absent"
                    ),
                ));
            }
            _ => {
                return Ok(invalid_output(
                    index,
                    format!(
                        "output variable {name:?} does not hold a scalar or text-list value the \
                         Study finding can project"
                    ),
                ));
            }
        }
    }

    // Reason adaptation: the pinned reference compositions keep
    // their public reasons; every other admitted composition reports
    // the generic check_failed reason with the evidence in the
    // outputs.
    let reason = match adapt_study_reason(rule, &results, stf, stf_form, &mut shared_lists, budget)
    {
        Ok(reason) => reason,
        Err((status, diagnostic)) => return Ok(fail(status, diagnostic)),
    };
    let report = match study::study_fail_report(&rule.message, reason, &specs, budget) {
        Ok(report) => report,
        Err((status, diagnostic)) => return Ok(fail(status, diagnostic)),
    };
    Ok(study_report(report))
}

/// The shared-copy cache of one text-list result: copies the values
/// once per operation so the finding's output values and its adapted
/// reason clone a single `Arc`.
pub(super) fn shared_text_list<'a>(
    cache: &mut HashMap<&'a str, std::sync::Arc<crate::operations::StringList>>,
    id: &'a str,
    values: &[String],
    budget: &Budget,
) -> Result<std::sync::Arc<crate::operations::StringList>, (ExecutionStatus, RuleDiagnostic)> {
    if let Some(arc) = cache.get(id) {
        return Ok(std::sync::Arc::clone(arc));
    }
    let arc = crate::operations::StringList::copy(values.iter().map(String::as_str), budget)
        .and_then(crate::operations::StringList::into_shared)
        .map_err(|error| (status_of(&error), RuleDiagnostic::from(&error)))?;
    cache.insert(id, std::sync::Arc::clone(&arc));
    Ok(arc)
}

/// Adapts the fired composition to its public reason. The pinned
/// producer decompositions — the STF required-file-tag collection
/// leaves in any negation-free Boolean arrangement, the lone Trial
/// Design `minus` failure, the lone duplicate-extended-terms
/// failure, and the lone `define.xml` absence — carry their specific
/// public variants; every other type-correct composition reports
/// `CheckFailed`. Arc identity is preserved through the shared-list
/// cache the output projection also uses.
pub(super) fn adapt_study_reason<'a>(
    rule: &'a TypedRule,
    results: &crate::rule::eval::operations::OperationResults<'a>,
    stf: Option<&crate::reference::stf::StfMetadata>,
    stf_form: bool,
    shared_lists: &mut HashMap<&'a str, std::sync::Arc<crate::operations::StringList>>,
    budget: &Budget,
) -> Result<crate::rule::report::study::StudyReasonSpec, (ExecutionStatus, RuleDiagnostic)> {
    use crate::rule::report::study::StudyReasonSpec;

    fn has_negation(
        check: &TypedCheck,
        seen: &mut std::collections::HashSet<(u8, *const ())>,
    ) -> bool {
        if !seen.insert(check.node_key()) {
            return false;
        }
        match check {
            TypedCheck::Not(_) => true,
            TypedCheck::All(children) | TypedCheck::Any(children) => {
                children.iter().any(|child| has_negation(child, seen))
            }
            _ => false,
        }
    }

    let negated = has_negation(&rule.check, &mut std::collections::HashSet::new());
    let leaves: Vec<&TypedCheck> = rule.check.leaves().collect();

    // STF form: negation-free trees of required-file-tag collection
    // leaves carry the absent required tags in first-leaf order,
    // de-duplicated.
    if stf_form && !negated && !leaves.is_empty() {
        let mut missing: Vec<String> = Vec::new();
        let mut all_tag_leaves = true;
        for leaf in &leaves {
            let Some(values) = crate::rule::ir::file_tag_not_contains_all_values(leaf) else {
                all_tag_leaves = false;
                break;
            };
            for value in values {
                let absent = stf.is_none_or(|stf| !stf.file_tags().contains(&value));
                if absent && !missing.contains(&value) {
                    missing.push(value);
                }
            }
        }
        if all_tag_leaves {
            return Ok(StudyReasonSpec::MissingStfFileTags(missing));
        }
    }

    if leaves.len() == 1 && !negated {
        let leaf = leaves[0];
        if let TypedCheck::Presence {
            name: crate::rule::ir::NameRef::Operation(id),
            operator: crate::check::presence::PresenceOperator::NonEmpty,
        } = leaf
        {
            let operation = rule.operations.iter().find(|operation| &operation.id == id);
            let kind = operation.map(|operation| &operation.kind);
            let producer = |operand: &crate::operations::ListOperand| {
                if let crate::operations::ListOperand::Operation(id) = operand {
                    rule.operations
                        .iter()
                        .find(|operation| &operation.id == id)
                        .map(|operation| &operation.kind)
                } else {
                    None
                }
            };
            let trial_design = matches!(
                kind,
                Some(OperationKind::Minus { name, subtract, .. })
                if matches!(
                    producer(name),
                    Some(OperationKind::LibraryList(
                        crate::operations::LibraryListQuery::StandardDomains {
                            domain_class: Some(class),
                        }
                    )) if class == "TRIAL DESIGN"
                ) && matches!(producer(subtract), Some(OperationKind::DatasetNames))
            );
            let duplicate_terms =
                matches!(kind, Some(OperationKind::DefineExtendedTermsInCt { .. }));
            if trial_design || duplicate_terms {
                let values = match results.get(id) {
                    Some(EvaluatedOperation::TextList(list)) => Some(list.values()),
                    Some(EvaluatedOperation::Distinct(
                        crate::operations::TypedDistinctValues::Text(distinct),
                    )) => Some(distinct.values()),
                    _ => None,
                };
                if let Some(values) = values {
                    let arc = shared_text_list(shared_lists, id.as_str(), values, budget)?;
                    return Ok(if trial_design {
                        StudyReasonSpec::MissingTrialDesignDatasets(arc)
                    } else {
                        StudyReasonSpec::DuplicateExtendedTerms(arc)
                    });
                }
            }
        }
        if let TypedCheck::Presence {
            name: crate::rule::ir::NameRef::Column(name),
            operator: crate::check::presence::PresenceOperator::NotExists,
        } = leaf
            && name == "define.xml"
        {
            return Ok(StudyReasonSpec::MissingDefineXml);
        }
    }
    Ok(StudyReasonSpec::CheckFailed)
}
