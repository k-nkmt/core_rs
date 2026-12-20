use super::*;

/// Evaluates a `Global Value Check with Variable Metadata` once per
/// submission, reusing the shared projection, aggregation, attribution,
/// scan, and regroup machinery. The summary rows have
/// no physical row coordinates, so findings regroup one
/// `GroupFinding` per failed variable with variable contributors.
pub(super) fn evaluate_global_lengths_targets<'a, F, E>(
    rule: &TypedRule,
    entries: &'a [crate::DatasetEntry<'a>],
    references: &crate::reference::define_xml::ReferenceData,
    budget: &Budget,
    mut cache: crate::rule::TableCache<F>,
) -> Result<Vec<RuleReport>, E>
where
    F: FnMut(&str) -> Result<Option<Vec<RecordBatch>>, E>,
{
    use crate::rule::metadata_check::global_lengths::{
        attributed_batch, clone_diagnostic, empty_summary, poisoned,
    };
    use crate::rule::metadata_check::submitted::{VariableLengthError, project_variable_lengths};

    let rule_id = rule.id.clone();
    let fail =
        |entry: &crate::DatasetEntry<'_>, status: ExecutionStatus, diagnostic: RuleDiagnostic| {
            RuleReport::failure(entry.id(), rule_id.clone(), status, diagnostic)
        };
    let finish = |reports: Vec<Option<RuleReport>>| -> Result<Vec<RuleReport>, E> {
        Ok(reports
            .into_iter()
            .map(|report| report.expect("every slot holds a report"))
            .collect())
    };

    // Every scope verdict is metadata-only and decided before any
    // Arrow load; scope-excluded entries keep their skip whatever
    // the adoption gates say, like the per-entry drivers.
    let mut eligible: Vec<usize> = Vec::new();
    let mut reports: Vec<Option<RuleReport>> = Vec::with_capacity(entries.len());
    for (index, &entry) in entries.iter().enumerate() {
        let enriched_class;
        let entry = match crate::reference::metadata::effective_dataset_class(entry, references) {
            Ok(Some(class)) => {
                enriched_class = class.into_owned();
                entry.with_class(&enriched_class)
            }
            Ok(None) => entry,
            Err(error) => {
                reports.push(Some(crate::rule::metadata_check::metadata_failure(
                    error,
                    None,
                    &|status, diagnostic| fail(&entry, status, diagnostic),
                )));
                continue;
            }
        };
        match crate::rule::scope_report(
            entry,
            &rule.scope,
            references.scope_context(),
            rule.id.as_deref(),
        ) {
            Some(report) => reports.push(Some(report)),
            None => {
                eligible.push(index);
                reports.push(None);
            }
        }
    }

    // The shared capability gate replicates one definition diagnostic
    // onto every eligible entry — the rule-wide shape never evaluates.
    if let Some(issue) = crate::rule::ir::global_lengths_capability_issue(rule) {
        let status = if issue.code == "invalid_definition" {
            ExecutionStatus::Error
        } else {
            ExecutionStatus::Unsupported
        };
        for &index in &eligible {
            reports[index] = Some(fail(
                &entries[index],
                status,
                RuleDiagnostic {
                    code: issue.code,
                    message: issue.message.clone(),
                    path: Some(issue.path.clone()),
                    line: None,
                    column: None,
                },
            ));
        }
        return finish(reports);
    }

    // Scope membership is total, so no scope verdict ever leaves the
    // eligible set undecidable: the one `Incomplete` scope state — a
    // TIG context whose substandard is undeclared — is run-wide, so
    // every entry it touches reports `missing_scope_attribute` and no
    // entry is eligible at all, hence nothing to poison.
    if eligible.is_empty() {
        return finish(reports);
    }

    // Phase 1 — load and project every eligible source. The first
    // failure poisons the global input: the implicated entry
    // reports its own diagnostic, every other eligible entry
    // reports `Incomplete`, and nothing downstream runs.
    struct Summary<'a> {
        index: usize,
        dataset_id: &'a str,
        batch: RecordBatch,
    }
    let mut summaries: Vec<Summary<'a>> = Vec::with_capacity(eligible.len());
    // Retains each projection's working reservation for the buffers
    // the summaries Arc-share.
    let mut projections = Vec::with_capacity(eligible.len());
    let mut poison = None;
    for &index in &eligible {
        let entry = entries[index];
        let issue = match cache.get(entry.id())? {
            None => Some(poisoned(
                entry.id(),
                ExecutionStatus::Incomplete,
                RuleDiagnostic {
                    code: "missing_input",
                    message: "the target dataset table was not provided".to_string(),
                    path: None,
                    line: None,
                    column: None,
                },
            )),
            Some(batches) => match project_variable_lengths(entry, batches, budget) {
                Ok(Some(summary)) => {
                    summaries.push(Summary {
                        index,
                        dataset_id: summary.dataset_id,
                        batch: summary.batch.clone(),
                    });
                    projections.push(summary);
                    None
                }
                Ok(None) => {
                    summaries.push(Summary {
                        index,
                        dataset_id: entry.id(),
                        batch: empty_summary(),
                    });
                    None
                }
                Err(VariableLengthError::SchemaMismatch) => Some(poisoned(
                    entry.id(),
                    ExecutionStatus::Error,
                    RuleDiagnostic {
                        code: "metadata_mismatch",
                        message: "the loaded table's fields do not match the pledged \
                                  Arrow schema"
                            .to_string(),
                        path: None,
                        line: None,
                        column: None,
                    },
                )),
                Err(VariableLengthError::InvalidLength(diagnostic)) => Some(poisoned(
                    entry.id(),
                    ExecutionStatus::Incomplete,
                    diagnostic,
                )),
                Err(VariableLengthError::Evaluation(error)) => {
                    let status = status_of(&error);
                    Some(poisoned(entry.id(), status, (&error).into()))
                }
            },
        };
        if let Some((status, source_diagnostic, shared_diagnostic)) = issue {
            poison = Some((index, status, source_diagnostic, shared_diagnostic));
            break;
        }
    }
    if let Some((source_index, status, source_diagnostic, shared_diagnostic)) = poison {
        for &index in &eligible {
            reports[index] = Some(if index == source_index {
                fail(
                    &entries[index],
                    status,
                    clone_diagnostic(&source_diagnostic),
                )
            } else {
                fail(
                    &entries[index],
                    ExecutionStatus::Incomplete,
                    clone_diagnostic(&shared_diagnostic),
                )
            });
        }
        return finish(reports);
    }

    // Phase 2 — every aggregate folds over all projected summaries
    // at once, in operations declaration order. Each result is the
    // submission-global keyed integer map consumed through exact
    // `variable_name` keys; no per-entry `$id` column is materialized
    // here.
    //
    // Production belongs to the generic DAG evaluator. Referenced
    // non-measure operations were rejected above, so the measure-only
    // operation list is exactly the connected input set; unreferenced
    // declarations remain inert rather than forcing a target domain
    // this rowspace does not have.
    let summary_batches: Vec<RecordBatch> = summaries
        .iter()
        .map(|summary| summary.batch.clone())
        .collect();
    let production_operations: Vec<TypedOperation> = rule
        .operations
        .iter()
        .filter(|operation| matches!(operation.kind, OperationKind::VariableLength(_)))
        .cloned()
        .collect();
    let target_batches: &[RecordBatch] = &[];
    let source_tables = HashMap::new();
    let input_context =
        OperationInputContext::empty().with_variable_length_summaries(&summary_batches);
    let operation_target = crate::DatasetEntry::new("");
    let results = match evaluate_operations_with_context(
        &production_operations,
        target_batches,
        &source_tables,
        &input_context,
        entries,
        &operation_target,
        references,
        budget,
    ) {
        Ok(results) => results,
        Err(error) => {
            // Preserve the driver-mediated global aggregate failure
            // shape: this rule type's established diagnostics do not
            // carry the operation definition path.
            for &index in &eligible {
                reports[index] = Some(fail(
                    &entries[index],
                    status_of(&error.error),
                    (&error.error).into(),
                ));
            }
            return finish(reports);
        }
    };
    let summary_index: HashMap<usize, usize> = summaries
        .iter()
        .enumerate()
        .map(|(position, summary)| (summary.index, position))
        .collect();

    // Phase 3 — bind symbolic references against the fixed base
    // summary/attribution schema. Keyed `$id` consumption resolves
    // through the `variable_name` column rather than a hand-appended
    // physical operation column. Binding resolves once; a failure
    // applies to all eligible entries.
    let mut name_to_index = HashMap::new();
    let mut field_types = Vec::new();
    for (index, name) in crate::rule::ir::GLOBAL_LENGTH_COLUMNS.iter().enumerate() {
        name_to_index.insert(name.to_string(), index);
        field_types.push(
            if matches!(*name, "variable_length" | "variable_max_value_length") {
                DataType::Int64
            } else {
                DataType::Utf8
            },
        );
    }
    let bind_metadata = crate::check::engine::TableMetadata {
        name_to_index,
        field_types,
    };
    let mut bound = match bind_check(&rule.check, &results, None, &bind_metadata, budget) {
        Ok(bound) => bound,
        Err(error) => {
            let (status, diagnostic) = check_bind_failure(error);
            for &index in &eligible {
                reports[index] = Some(fail(&entries[index], status, clone_diagnostic(&diagnostic)));
            }
            return finish(reports);
        }
    };
    // Output-only `$id` references use the same projection registry
    // as check consumption. An unknown `$id` remains unregistered so
    // report construction keeps the established `invalid_output`
    // diagnostic instead of inventing a null column.
    for name in &rule.output_variables {
        if name.starts_with('$')
            && let Err(error) = bound.project_output(name, &results, None, &bind_metadata, budget)
        {
            let (status, diagnostic) = failure_diagnostic(&error);
            for &index in &eligible {
                reports[index] = Some(fail(&entries[index], status, clone_diagnostic(&diagnostic)));
            }
            return finish(reports);
        }
    }
    let plan = bound.plan();
    for &index in &eligible {
        let entry = entries[index];
        let entry_fail = |status: ExecutionStatus, diagnostic: RuleDiagnostic| {
            RuleReport::failure(entry.id(), rule_id.clone(), status, diagnostic)
        };
        let dataset_name = match crate::reference::metadata::submission_name(entry) {
            Ok(name) => name,
            Err(error) => {
                reports[index] = Some(crate::rule::metadata_check::metadata_failure(
                    error,
                    None,
                    &entry_fail,
                ));
                continue;
            }
        };
        let summary = &summaries[summary_index[&index]];
        let (base_batch, mut permit) =
            match attributed_batch(&summary.batch, dataset_name, summary.dataset_id, budget) {
                Ok(attributed) => attributed,
                Err(error) => {
                    reports[index] = Some(entry_fail(status_of(&error), (&error).into()));
                    continue;
                }
            };
        let (batch, projection_permit) = match bound.project_batch(&base_batch, budget) {
            Ok(projected) => projected.into_parts(),
            Err(error) => {
                reports[index] = Some(entry_fail(status_of(&error), (&error).into()));
                continue;
            }
        };
        // The final batch shares the base attribution columns and owns
        // the appended keyed projections. Keep both reservations for
        // exactly the scanned batch's lifetime.
        permit.absorb(projection_permit);
        let batches = std::slice::from_ref(&batch);
        let table = match crate::check::engine::validate_table(batches) {
            Ok(table) => table,
            Err(error) => {
                reports[index] = Some(entry_fail(ExecutionStatus::Error, (&error).into()));
                continue;
            }
        };
        let report = crate::rule::metadata_check::variable_report(
            crate::reference::metadata::MetadataRuleKind::GlobalVariableLength,
            entry,
            &batch,
            batches,
            &table,
            plan,
            permit,
            Sensitivity::Record,
            &rule.message,
            &rule.output_variables,
            &HashMap::new(),
            budget,
            &entry_fail,
            rule_id.clone(),
            None,
        );
        reports[index] = Some(crate::rule::report::group_findings::group_variable_lengths(
            report,
            &rule.grouping,
            dataset_name,
            &entry_fail,
        ));
    }
    finish(reports)
}
