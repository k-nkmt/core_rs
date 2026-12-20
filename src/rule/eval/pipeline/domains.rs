use std::collections::HashMap;
use std::sync::Arc;

use arrow_array::RecordBatch;
use arrow_schema::SchemaRef;

use crate::core::dataset::Inventory;
use crate::core::domain_table::{DomainGroup, DomainGroups, DomainRows, domain_table_with_indices};
use crate::rule::ir::TypedRule;
use crate::rule::{DomainResult, Findings, RuleReport};
use crate::{
    Budget, CheckOutcome, DatasetEntry, ExecutionStatus, OutputValue, ReferenceData, Sensitivity,
    SubmissionReport,
};

use super::dispatch::{evaluate_submission, evaluate_submission_with_outcomes};
use crate::rule::RecordFinding;
use crate::rule::eval::diagnostics::failure_diagnostic;
use crate::rule::report::{OWNED_OVERHEAD, aggregate_outcome, skip_diagnostic};
use crate::rule::term_columns::ABSENT_COLUMN_TEXT;

struct LoadedDomain {
    rows: DomainRows,
    schema: SchemaRef,
}

pub(crate) fn evaluate_with_domains<F, E>(
    rule: &TypedRule,
    inventory: &Inventory<'_>,
    references: &ReferenceData,
    budget: &Budget,
    load: F,
) -> Result<SubmissionReport, E>
where
    F: FnMut(&str) -> Result<Option<Vec<RecordBatch>>, E>,
{
    let entries = inventory.entries();
    let groups = DomainGroups::new(entries);
    if groups.groups.is_empty() {
        return evaluate_submission(rule, inventory, references, budget, load);
    }
    let mut schema_budget = budget
        .reserve_working(0)
        .expect("a zero working reservation succeeds");
    let metadata: Vec<_> = groups
        .groups
        .iter()
        .map(|group| {
            Ok((
                group.dataset_class(entries)?,
                group.schema(entries, &mut schema_budget)?,
            ))
        })
        .collect::<Vec<Result<_, crate::EvaluationError>>>();
    let metadata_errors: Vec<_> = metadata.iter().map(|item| item.as_ref().err()).collect();
    let domains: Vec<_> = groups
        .groups
        .iter()
        .zip(&metadata)
        .map(|(group, metadata)| {
            let source = entries[group.complete.unwrap_or(group.members[0])];
            let domain = source.domain().expect("a split group has a domain");
            let mut target = DatasetEntry::new(&group.id)
                .with_name(domain)
                .with_domain(domain);
            if let Ok((class, schema)) = metadata {
                if let Some(class) = class {
                    target = target.with_class(class);
                }
                if let Some(schema) = schema {
                    target = target.with_schema(schema);
                }
            }
            if let Some(kind) = source.kind() {
                target = target.with_kind(kind);
            }
            if let Some(parent) = source.parent_domain() {
                target = target.with_parent_domain(parent);
            }
            target
        })
        .collect();
    let inventory = inventory.with_domains(&groups, &domains, &metadata_errors);
    let mut physical = crate::rule::TableCache::new(load);
    let mut origins = HashMap::new();
    let mut errors = HashMap::new();
    let mut outcomes = HashMap::new();
    let mut reservations = Vec::new();
    let mut result = evaluate_submission_with_outcomes(
        rule,
        &inventory,
        references,
        budget,
        &mut outcomes,
        |id| {
            let Some((index, group)) = groups
                .groups
                .iter()
                .enumerate()
                .find(|(_, group)| group.id == id)
            else {
                return Ok(physical.get(id)?.cloned());
            };
            if metadata_errors[index].is_some() {
                return Ok(None);
            }
            let members = group.sources();
            for &index in members {
                if physical.get(entries[index].id())?.is_none() {
                    return Ok(None);
                }
            }
            let sources = members.iter().map(|&i| {
                (
                    i,
                    &entries[i],
                    physical
                        .table(entries[i].id())
                        .expect("loaded above")
                        .as_slice(),
                )
            });
            match domain_table_with_indices(
                sources,
                domains[index].domain(),
                domains[index].class(),
                budget,
            ) {
                Ok(table) => {
                    let (batches, rows, reservation) = table.into_parts();
                    origins.insert(
                        id.to_owned(),
                        LoadedDomain {
                            rows,
                            schema: batches[0].schema(),
                        },
                    );
                    reservations.push(reservation);
                    Ok(Some(batches))
                }
                Err(error) => {
                    errors.insert(id.to_owned(), error);
                    Ok(None)
                }
            }
        },
    )?;
    let mut physical_outputs = Vec::new();
    let order: HashMap<_, _> = entries
        .iter()
        .enumerate()
        .map(|(i, entry)| (entry.id(), i))
        .collect();
    let reports = std::mem::take(&mut result.reports);
    for mut report in reports {
        let remap = |finding: &mut RecordFinding| {
            remap_record(
                finding,
                entries,
                &origins,
                &physical,
                &mut report.result_permit,
            )
        };
        let error = match &mut report.findings {
            Findings::Record(findings) => findings.iter_mut().try_for_each(remap).err(),
            Findings::Group(findings) => findings
                .iter_mut()
                .flat_map(|group| group.contributors.iter_mut())
                .try_for_each(remap)
                .err(),
            _ => None,
        };
        if let Some(error) = error.as_ref().or_else(|| errors.get(report.dataset_id())) {
            let (status, diagnostic) = failure_diagnostic(error);
            report = RuleReport::failure(report.dataset_id(), rule.id.clone(), status, diagnostic);
        }
        if rule.sensitivity == Sensitivity::Record
            && let Some(group) = inventory.domain_group(report.dataset_id())
        {
            physical_outputs.extend(record_reports(
                report,
                group,
                entries,
                origins.get(&group.id).map(|domain| &domain.rows),
                &order,
                rule.matches.first(),
                outcomes
                    .get(&group.id)
                    .map(Vec::as_slice)
                    .unwrap_or_default(),
            ));
        } else {
            physical_outputs.push(report);
        }
    }
    if rule.sensitivity == Sensitivity::Record {
        physical_outputs.sort_by_key(|report| order.get(report.dataset_id()).copied());
    }
    result.reports = physical_outputs;
    result.domain_tables = domains
        .iter()
        .zip(&groups.groups)
        .map(|(entry, group)| DomainResult {
            dataset_id: entry.id().to_owned(),
            domain: entry
                .domain()
                .expect("a split group has a domain")
                .to_owned(),
            dataset_class: entry.class().map(str::to_owned),
            source_input_indices: group.sources().to_vec(),
            rows: origins.remove(entry.id()).map(|domain| domain.rows),
        })
        .collect();
    Ok(result)
}

fn remap_record<F, E>(
    finding: &mut RecordFinding,
    entries: &[DatasetEntry<'_>],
    origins: &HashMap<String, LoadedDomain>,
    physical: &crate::rule::TableCache<F>,
    permit: &mut Option<crate::core::budget::ResultPermit>,
) -> Result<(), crate::EvaluationError>
where
    F: FnMut(&str) -> Result<Option<Vec<RecordBatch>>, E>,
{
    if let Some(domain) = origins.get(finding.dataset_id()) {
        let (index, origin) = domain
            .rows
            .source_row(finding.origin())
            .expect("a domain finding comes from a source row");
        let id = entries[index].id();
        finding.dataset_id = Arc::from(id);
        finding.origin = origin;
        let schema = physical.table(id).expect("source was loaded")[0].schema_ref();
        // A padded column can participate in the Check; a Record output
        // still describes the file the row came from.
        for cell in &mut finding.values {
            if matches!(cell.value, OutputValue::Null)
                && domain.schema.index_of(&cell.name).is_ok()
                && schema.index_of(&cell.name).is_err()
            {
                if let Some(permit) = permit {
                    permit.grow(ABSENT_COLUMN_TEXT.len() + OWNED_OVERHEAD)?;
                }
                cell.value = OutputValue::Text(ABSENT_COLUMN_TEXT.to_owned());
            }
        }
    }
    if let Some((id, origin)) = &mut finding.matched
        && let Some(domain) = origins.get(id.as_ref())
    {
        let (index, row) = domain
            .rows
            .source_row(*origin)
            .expect("a matched domain row has a physical source");
        *id = Arc::from(entries[index].id());
        *origin = row;
    }
    Ok(())
}

fn record_reports(
    mut report: RuleReport,
    group: &DomainGroup,
    entries: &[DatasetEntry<'_>],
    rows: Option<&DomainRows>,
    order: &HashMap<&str, usize>,
    match_spec: Option<&crate::rule::ir::TypedMatch>,
    outcomes: &[(bool, bool)],
) -> Vec<RuleReport> {
    let mut findings = HashMap::<usize, Vec<_>>::new();
    if let Findings::Record(records) =
        std::mem::replace(&mut report.findings, Findings::Record(Vec::new()))
    {
        for finding in records {
            findings
                .entry(order[finding.dataset_id()])
                .or_default()
                .push(finding);
        }
    }
    let scope_rejected = report.diagnostic.as_ref().is_some_and(|diagnostic| {
        diagnostic
            .path
            .as_deref()
            .is_some_and(|path| path.starts_with("Scope."))
    });
    let rows = rows.filter(|_| !scope_rejected);
    let mut batch_results = HashMap::<usize, (bool, bool, bool)>::new();
    if let Some(rows) = rows {
        for (batch, (i, len)) in rows.batches().enumerate() {
            let state = batch_results.entry(i).or_default();
            state.0 |= len != 0;
            let (saw_rows, saw_skip) = outcomes.get(batch).copied().unwrap_or((
                len != 0
                    && !report
                        .diagnostic
                        .as_ref()
                        .is_some_and(|diagnostic| diagnostic.code == "no_matched_rows"),
                report.outcome == Some(CheckOutcome::Skip),
            ));
            state.1 |= saw_rows;
            state.2 |= saw_skip;
        }
    }
    group
        .members
        .iter()
        .map(|&i| {
            let id = entries[i].id();
            if group.complete.is_some_and(|complete| complete != i) && rows.is_some() {
                return RuleReport {
                    rule_metadata: crate::RuleMetadata::default(),
                    dataset_id: id.to_owned(),
                    rule_id: report.rule_id.clone(),
                    status: ExecutionStatus::Succeeded,
                    outcome: Some(CheckOutcome::Skip),
                    diagnostic: Some(crate::rule::RuleDiagnostic {
                        code: "alternate_split_copy",
                        message: "the complete domain was evaluated".to_owned(),
                        path: None,
                        line: None,
                        column: None,
                    }),
                    findings: Findings::Record(Vec::new()),
                    result_permit: None,
                    matched_dataset_id: None,
                };
            }
            let file_findings = findings.remove(&i).unwrap_or_default();
            let (outcome, diagnostic) =
                if report.status == ExecutionStatus::Succeeded && rows.is_some() {
                    let (has_rows, saw_rows, saw_skip) =
                        batch_results.get(&i).copied().unwrap_or_default();
                    let outcome = aggregate_outcome(!file_findings.is_empty(), saw_rows, saw_skip);
                    let diagnostic = (outcome == CheckOutcome::Skip).then(|| {
                        if let Some(spec) = match_spec.filter(|_| has_rows && !saw_rows) {
                            return crate::rule::RuleDiagnostic {
                                code: "no_matched_rows",
                                message: format!(
                                    "the join produced no rows for match dataset {:?}",
                                    spec.name
                                ),
                                path: Some(spec.path.clone()),
                                line: None,
                                column: None,
                            };
                        }
                        skip_diagnostic(saw_rows)
                    });
                    (Some(outcome), diagnostic)
                } else {
                    (report.outcome, report.diagnostic.clone())
                };
            let result_permit = (!file_findings.is_empty())
                .then(|| report.result_permit.take())
                .flatten();
            RuleReport {
                rule_metadata: crate::RuleMetadata::default(),
                dataset_id: id.to_owned(),
                rule_id: report.rule_id.clone(),
                status: report.status,
                outcome,
                diagnostic,
                findings: Findings::Record(file_findings),
                result_permit,
                matched_dataset_id: report.matched_dataset_id.clone(),
            }
        })
        .collect()
}
