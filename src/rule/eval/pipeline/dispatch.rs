use super::*;
use std::borrow::Cow;

pub(super) fn operation_failure(
    failure: OperationFailure<'_>,
) -> (ExecutionStatus, RuleDiagnostic) {
    let (status, mut diagnostic) = failure_diagnostic(&failure.error);
    diagnostic.path = failure.path.map(str::to_owned);
    (status, diagnostic)
}

/// Converts a schema-independent capability diagnostic into the
/// runtime report a programmatic caller sees when it bypassed the
/// validating entry adapter.
pub(super) fn capability_failure(
    issue: crate::rule::ir::DefinitionDiagnostic,
    fail: &dyn Fn(ExecutionStatus, RuleDiagnostic) -> RuleReport,
) -> RuleReport {
    let status = if issue.code == "invalid_definition" {
        ExecutionStatus::Error
    } else {
        ExecutionStatus::Unsupported
    };
    fail(
        status,
        RuleDiagnostic {
            code: issue.code,
            message: issue.message,
            path: Some(issue.path),
            line: None,
            column: None,
        },
    )
}

/// Preflights reference- and target-metadata-backed operation inputs
/// in declaration order. The typed DAG evaluator also checks these
/// inputs, but doing so here preserves the semantic diagnostic codes
/// (`missing_library`, `missing_attribute`) and keeps an early
/// declaration's failure ahead of unrelated table loading.
pub(super) fn operation_reference_preflight(
    operations: &[crate::rule::ir::TypedOperation],
    entry: &crate::DatasetEntry<'_>,
    references: &crate::reference::define_xml::ReferenceData,
    budget: &Budget,
) -> Option<(ExecutionStatus, RuleDiagnostic)> {
    operations.iter().find_map(|operation| {
        let domain_query = matches!(
            &operation.kind,
            OperationKind::DomainLabel
                | OperationKind::DomainIsCustom
                | OperationKind::RelatedDomainIsCustom
        );
        let label_query = matches!(
            &operation.kind,
            OperationKind::RowList(query)
                if matches!(query.kind, crate::operations::RowListKind::LibraryLabel { .. })
        );
        let library_list = if let OperationKind::LibraryList(query) = &operation.kind {
            Some(query)
        } else {
            None
        };
        let missing_library_list_attribute = match library_list {
            Some(crate::operations::LibraryListQuery::ParentModelColumnOrder)
                if entry.parent_domain().is_none_or(str::is_empty) =>
            {
                Some(crate::reference::metadata::MetadataInputError::MissingParentDomain)
            }
            Some(crate::operations::LibraryListQuery::ModelColumnOrder)
                if matches!(
                    entry.kind(),
                    Some(
                        crate::DatasetKind::AssociatedPersons
                            | crate::DatasetKind::AssociatedPersonsSplit
                    )
                ) && entry.parent_domain().is_none_or(str::is_empty) =>
            {
                Some(crate::reference::metadata::MetadataInputError::MissingParentDomain)
            }
            Some(crate::operations::LibraryListQuery::StandardDomains { .. })
            | Some(crate::operations::LibraryListQuery::LibraryClassDomains { .. })
            | Some(crate::operations::LibraryListQuery::ParentModelColumnOrder)
            | None => None,
            Some(
                crate::operations::LibraryListQuery::ExpectedVariables
                | crate::operations::LibraryListQuery::RequiredVariables
                | crate::operations::LibraryListQuery::PermissibleVariables
                | crate::operations::LibraryListQuery::VariableNames
                | crate::operations::LibraryListQuery::DatasetFilteredVariables { .. }
                | crate::operations::LibraryListQuery::ColumnOrder
                | crate::operations::LibraryListQuery::ModelColumnOrder
                | crate::operations::LibraryListQuery::ModelFilteredVariables { .. },
            ) if entry.domain().is_none_or(str::is_empty) => {
                Some(crate::reference::metadata::MetadataInputError::MissingDomain)
            }
            Some(
                crate::operations::LibraryListQuery::ExpectedVariables
                | crate::operations::LibraryListQuery::RequiredVariables
                | crate::operations::LibraryListQuery::PermissibleVariables
                | crate::operations::LibraryListQuery::VariableNames
                | crate::operations::LibraryListQuery::DatasetFilteredVariables { .. }
                | crate::operations::LibraryListQuery::ColumnOrder
                | crate::operations::LibraryListQuery::ModelColumnOrder
                | crate::operations::LibraryListQuery::ModelFilteredVariables { .. },
            ) => None,
        };
        let ct_standard_query = matches!(
            &operation.kind,
            OperationKind::CtList(crate::operations::CtListQuery::ValidDates {
                package_types: None,
            })
        );
        let library_resolution =
            if domain_query || label_query || library_list.is_some() || ct_standard_query {
                match crate::reference::metadata::table_library(*entry, references) {
                    Ok(resolution) => Some(resolution),
                    Err(error) => {
                        let (status, mut diagnostic) =
                            crate::rule::metadata_check::metadata_diagnostic(error, None);
                        diagnostic.path = Some(operation.path.clone());
                        return Some((status, diagnostic));
                    }
                }
            } else {
                None
            };
        let missing_library = library_resolution
            .as_ref()
            .is_some_and(|resolution| resolution.get().is_none());
        let missing_attribute = if let Some(error) = missing_library_list_attribute {
            Some(error.to_string())
        } else if matches!(&operation.kind, OperationKind::RelatedDomainIsCustom)
            && entry.parent_domain().is_none_or(str::is_empty)
        {
            Some(crate::reference::metadata::MetadataInputError::MissingParentDomain.to_string())
        } else if matches!(
            &operation.kind,
            OperationKind::DomainLabel | OperationKind::DomainIsCustom
        ) && entry.domain().filter(|domain| !domain.is_empty()).is_none()
        {
            Some(crate::reference::metadata::MetadataInputError::MissingDomain.to_string())
        } else {
            None
        };
        let library_failure = || {
            (
                "missing_library",
                "the rule requires a CDISC Library reference that was not provided".to_string(),
            )
        };
        let attribute_failure = |message: String| ("missing_attribute", message);
        // External reference availability is the input-independent
        // failure and uniformly precedes the target metadata the query
        // will read. Within one operation this order no longer depends
        // on the driver that happens to consume it.
        let unavailable = if missing_library {
            Some((
                "missing_library",
                library_resolution
                    .as_ref()
                    .and_then(|resolution| resolution.missing_message())
                    .unwrap_or_else(|| library_failure().1),
            ))
        } else {
            missing_attribute.map(attribute_failure)
        };
        if let Some((code, message)) = unavailable {
            return Some((
                ExecutionStatus::Incomplete,
                RuleDiagnostic {
                    code,
                    message,
                    path: Some(operation.path.clone()),
                    line: None,
                    column: None,
                },
            ));
        }
        let error = match &operation.kind {
            OperationKind::RowList(query) => query.preflight(references).err(),
            OperationKind::CtList(query) => query.preflight(references, budget, Some(*entry)).err(),
            OperationKind::CodelistTerms {
                codelists,
                level,
                returntype,
                package,
            } => crate::operations::select_single_ct_body(package.as_ref(), references)
                .and_then(|body| {
                    crate::operations::codelist_terms(body, codelists, *level, *returntype, budget)
                        .map(|_| ())
                })
                .err(),
            OperationKind::CodelistExtensible { codelist, package } => {
                crate::operations::select_single_ct_body(package.as_ref(), references)
                    .and_then(|body| {
                        crate::operations::codelist_extensible(body, codelist).map(|_| ())
                    })
                    .err()
            }
            OperationKind::ValidDefineExternalDictionaryVersion { dictionary_type } => {
                crate::rule::eval::operations::resolve_dictionary_version(
                    references,
                    *dictionary_type,
                    true,
                )
                .and_then(|_| {
                    crate::rule::eval::operations::resolve_dictionary_version(
                        references,
                        *dictionary_type,
                        false,
                    )
                })
                .err()
            }
            OperationKind::ValidExternalDictionaryCode(fields) => {
                crate::operations::preflight_dictionary_lookup(
                    references,
                    fields.dictionary_type,
                    crate::reference::external_dictionary::LookupTarget::Code,
                    fields.term_type.as_deref(),
                    fields.case_sensitive,
                )
                .err()
            }
            OperationKind::ValidExternalDictionaryValue(fields) => {
                crate::operations::preflight_dictionary_lookup(
                    references,
                    fields.dictionary_type,
                    crate::reference::external_dictionary::LookupTarget::Term,
                    fields.term_type.as_deref(),
                    fields.case_sensitive,
                )
                .err()
            }
            OperationKind::DefineExtensibleCodelists { codelists } => {
                references.define().map_or_else(
                    || {
                        Some(EvaluationError::MissingReference {
                            reason:
                                "the rule requires a parsed Define-XML document that was not provided"
                                    .to_string(),
                        })
                    },
                    |define| {
                        crate::operations::define_extensible_codelists(define, codelists, budget)
                            .map(|_| ())
                            .err()
                    },
                )
            }
            OperationKind::DefineExtendedTermsInCt { .. } => {
                if references.define().is_none() {
                    Some(EvaluationError::MissingReference {
                        reason:
                            "the rule requires a parsed Define-XML document that was not provided"
                                .to_string(),
                    })
                } else {
                    crate::operations::select_study_ct_bodies(references, budget).err()
                }
            }
            OperationKind::ExternalDictionaryVersion {
                dictionary_type,
                from_define,
            } => crate::rule::eval::operations::resolve_dictionary_version(
                references,
                *dictionary_type,
                *from_define,
            )
            .err(),
            OperationKind::Count { source, .. }
            | OperationKind::Distinct { source, .. }
            | OperationKind::Min { source, .. }
            | OperationKind::Mean { source, .. }
            | OperationKind::MinDate { source, .. }
            | OperationKind::MaxDate { source, .. }
            | OperationKind::Max(crate::rule::ir::MaxTarget::Column { source, .. })
            | OperationKind::VariableIsNull { source, .. } => source
                .reference_name()
                .and_then(|name| references.table(name).err()),
            OperationKind::Max(crate::rule::ir::MaxTarget::GroupedCount { .. })
            | OperationKind::Dy { .. }
            | OperationKind::VariableLength(_)
            | OperationKind::ProjectedValueLengthMax
            | OperationKind::Minus { .. }
            | OperationKind::Intersect { .. }
            | OperationKind::StudyDomains
            | OperationKind::ColumnOrder
            | OperationKind::Countries { .. }
            | OperationKind::DatasetNames
            | OperationKind::ExtractMetadata { .. }
            | OperationKind::DefineVariableMetadata { .. }
            | OperationKind::VariableExists { .. }
            | OperationKind::VariableCount { .. }
            | OperationKind::LibraryList(_)
            | OperationKind::DomainLabel
            | OperationKind::DomainIsCustom
            | OperationKind::RelatedDomainIsCustom
            | OperationKind::Map { .. }
            | OperationKind::SplitBy { .. } => None,
        }?;
        let (status, mut diagnostic) = failure_diagnostic(&error);
        diagnostic.path = Some(operation.path.clone());
        Some((status, diagnostic))
    })
}

/// An inventory/schema operation input failure. Metadata reads use
/// the shared metadata diagnostic mapping, while an explicit
/// `variable_exists` source domain is an inventory reference resolution
/// failure before its schema can be read.
pub(super) enum OperationInputFailure {
    Metadata(crate::reference::metadata::MetadataInputError),
    UnresolvedDomain { domain: String },
}

/// Preflights inventory-, target-metadata-, and schema-backed operation
/// inputs in operation declaration order. `entries` must be the same
/// submission slice the DAG evaluator will receive: record scans use
/// `Inventory::submitted_entries`, while metadata rowspaces use
/// `Inventory::entries`.
pub(super) fn operation_inventory_schema_input_failure(
    operations: &[TypedOperation],
    target: Option<crate::DatasetEntry<'_>>,
    entries: &[crate::DatasetEntry<'_>],
    budget: &Budget,
    column_order_requires_schema: bool,
) -> Option<(ExecutionStatus, RuleDiagnostic)> {
    let (path, failure) = operations.iter().find_map(|operation| {
        let failure = match &operation.kind {
            OperationKind::DatasetNames => crate::operations::dataset_names(entries, budget)
                .err()
                .map(OperationInputFailure::Metadata),
            OperationKind::StudyDomains => crate::operations::study_domains(entries, budget)
                .err()
                .map(OperationInputFailure::Metadata),
            OperationKind::ExtractMetadata { attribute } => {
                let target = target?;
                crate::operations::extract_metadata(target, attribute.key())
                    .err()
                    .map(OperationInputFailure::Metadata)
            }
            OperationKind::VariableExists { name, domain } => match domain {
                None => crate::operations::variable_exists(target?, name)
                    .err()
                    .map(OperationInputFailure::Metadata),
                Some(domain) => {
                    match crate::operations::variable_exists_in_domain(entries, domain, name) {
                        Ok(Some(_)) => None,
                        Ok(None) => Some(OperationInputFailure::UnresolvedDomain {
                            domain: domain.clone(),
                        }),
                        Err(error) => Some(OperationInputFailure::Metadata(error)),
                    }
                }
            },
            OperationKind::VariableCount { name } => {
                let target = target?;
                crate::operations::variable_count(entries, target.domain(), name)
                    .err()
                    .map(OperationInputFailure::Metadata)
            }
            OperationKind::Count { .. }
            | OperationKind::Distinct { .. }
            | OperationKind::Min { .. }
            | OperationKind::Mean { .. }
            | OperationKind::MinDate { .. }
            | OperationKind::MaxDate { .. }
            | OperationKind::Max(_)
            | OperationKind::Dy { .. }
            | OperationKind::VariableLength(_)
            | OperationKind::ProjectedValueLengthMax
            | OperationKind::Minus { .. }
            | OperationKind::Intersect { .. }
            | OperationKind::Countries { .. }
            | OperationKind::DefineVariableMetadata { .. }
            | OperationKind::ExternalDictionaryVersion { .. }
            | OperationKind::ValidDefineExternalDictionaryVersion { .. }
            | OperationKind::VariableIsNull { .. }
            | OperationKind::LibraryList(_)
            | OperationKind::DomainLabel
            | OperationKind::DomainIsCustom
            | OperationKind::RelatedDomainIsCustom
            | OperationKind::CtList(_)
            | OperationKind::CodelistTerms { .. }
            | OperationKind::CodelistExtensible { .. }
            | OperationKind::DefineExtensibleCodelists { .. }
            | OperationKind::DefineExtendedTermsInCt { .. }
            | OperationKind::RowList(_)
            | OperationKind::Map { .. }
            | OperationKind::SplitBy { .. }
            | OperationKind::ValidExternalDictionaryCode(_)
            | OperationKind::ValidExternalDictionaryValue(_) => None,
            OperationKind::ColumnOrder => {
                if column_order_requires_schema {
                    let target = target?;
                    target
                        .schema()
                        .is_none()
                        .then_some(OperationInputFailure::Metadata(
                            crate::reference::metadata::MetadataInputError::MissingSchema,
                        ))
                } else {
                    None
                }
            }
        }?;
        Some((operation.path.clone(), failure))
    })?;
    Some(match failure {
        OperationInputFailure::Metadata(error) => {
            crate::rule::metadata_check::metadata_diagnostic(error, Some(&path))
        }
        OperationInputFailure::UnresolvedDomain { domain } => (
            ExecutionStatus::Incomplete,
            RuleDiagnostic {
                code: "unresolved_reference",
                message: format!(
                    "operation source domain {domain:?} did not resolve to a unique inventory dataset"
                ),
                path: Some(path),
                line: None,
                column: None,
            },
        ),
    })
}

/// The per-target operation input preflight entry point shared by all
/// target drivers. Reference-backed inputs form the first phase; the
/// inventory/schema inputs form the second phase and keep operation
/// declaration order within that phase.
pub(super) fn preflight_target_operations(
    operations: &[TypedOperation],
    target: crate::DatasetEntry<'_>,
    entries: &[crate::DatasetEntry<'_>],
    references: &crate::reference::define_xml::ReferenceData,
    budget: &Budget,
    column_order_requires_schema: bool,
) -> Option<(ExecutionStatus, RuleDiagnostic)> {
    if let Some(failure) = operation_reference_preflight(operations, &target, references, budget) {
        return Some(failure);
    }
    operation_inventory_schema_input_failure(
        operations,
        Some(target),
        entries,
        budget,
        column_order_requires_schema,
    )
}

/// The evaluation grain of a typed check tree — how the check reads
/// its target. The spec's grain rule: a tree that reads only
/// table-level constants and schema existence evaluates once per
/// target even for a zero-row table; a tree whose only operation
/// consumption is grouped collections tested wholesale evaluates each
/// real target group; a tree that reads row values scans the batches
/// row-wise. Consumption shapes this pipeline cannot yet classify
/// precisely stay conservative row scans.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EvaluationGrain {
    /// Every leaf is a schema-level existence test or a constant the
    /// binder folds at bind time — the tree never reads a row value.
    TableScalar,
    /// No leaf reads row values, but at least one leaf tests a
    /// grouped collection wholesale. The evaluation units are the
    /// target's real group keys — never synthetic rows.
    GroupedOnly,
    /// At least one leaf reads row values: a real column in a row
    /// position, a grouped or row-aligned result consumed through the
    /// row's key, or a whole-table/row-list/metadata leaf.
    RowScan,
}

/// Whether the operation result is a grouped text collection tested
/// wholesale — the narrow grouped-only shape this slice implements.
/// Grouped scalar values still project through keys
/// and conservatively scan rows in this classification.
pub(super) fn grouped_collection_ref(id: &str, signatures: &HashMap<&str, Signature>) -> bool {
    matches!(
        signatures.get(id),
        Some(Signature {
            grain: Grain::Grouped,
            value: crate::rule::ir::ValueType::ElementSet,
            ..
        })
    )
}

/// Every grouped collection `$id` a tree tests wholesale, in
/// first-occurrence order with duplicates removed.
pub(super) fn grouped_collection_references(
    check: &TypedCheck,
    signatures: &HashMap<&str, Signature>,
) -> Vec<String> {
    let mut references: Vec<String> = Vec::new();
    let mut stack = vec![check];
    let mut seen = HashSet::new();
    while let Some(check) = stack.pop() {
        if !seen.insert(check.node_key()) {
            continue;
        }
        match check {
            TypedCheck::All(children) | TypedCheck::Any(children) => {
                stack.extend(children.iter().rev());
            }
            TypedCheck::Not(child) => stack.push(child),
            TypedCheck::StringCheck(leaf) => {
                if let Some(id) = leaf.grouped_set_id() {
                    if grouped_collection_ref(id, signatures)
                        && !references.iter().any(|seen| seen == id)
                    {
                        references.push(id.to_string());
                    }
                }
            }
            _ => {}
        }
    }
    references
}

/// The one target key layout every grouped collection reference
/// shares. Multiple different layouts have no single group iteration
/// and conservatively remain row scans.
pub(super) fn shared_grouped_collection_keys(
    rule: &TypedRule,
    references: &[String],
) -> Option<Vec<String>> {
    let mut shared: Option<Vec<String>> = None;
    for id in references {
        let operation = rule
            .operations
            .iter()
            .find(|operation| &operation.id == id)?;
        let crate::rule::ir::OperationKind::Distinct { source, .. } = &operation.kind else {
            return None;
        };
        if source.group.is_empty() {
            return None;
        }
        match &shared {
            None => shared = Some(source.group.clone()),
            Some(keys) if keys != &source.group => return None,
            Some(_) => {}
        }
    }
    shared
}

/// Classifies the check tree's evaluation grain from the declared
/// operation signatures — a pure static analysis independent of any
/// dataset.
pub(crate) fn evaluation_grain(rule: &TypedRule) -> EvaluationGrain {
    let signatures: HashMap<&str, Signature> = rule
        .operations
        .iter()
        .map(|operation| (operation.id.as_str(), operation.signature()))
        .collect();
    let mut stack = vec![&rule.check];
    let mut seen = HashSet::new();
    let mut reads_rows = false;
    while let Some(check) = stack.pop() {
        if !seen.insert(check.node_key()) {
            continue;
        }
        match check {
            TypedCheck::All(children) | TypedCheck::Any(children) => {
                stack.extend(children.iter());
            }
            TypedCheck::Not(child) => stack.push(child),
            leaf => reads_rows |= crate::rule::ir::leaf_reads_rows(leaf, &signatures),
        }
    }
    if reads_rows {
        return EvaluationGrain::RowScan;
    }
    let grouped = grouped_collection_references(&rule.check, &signatures);
    if grouped.is_empty() {
        EvaluationGrain::TableScalar
    } else if shared_grouped_collection_keys(rule, &grouped).is_some() {
        EvaluationGrain::GroupedOnly
    } else {
        // Different group-key layouts have no single partition of the
        // target into evaluation groups; keep the conservative scan.
        EvaluationGrain::RowScan
    }
}

fn operation_needs_target_table(
    operation: &crate::rule::ir::TypedOperation,
    target: &crate::DatasetEntry<'_>,
) -> bool {
    operation.kind.requirements().needs_target_table(target)
}

/// Whether a missing target table can still evaluate as indeterminate
/// because every target-table-reading operation is a target
/// `variable_is_null` scalar. Table-independent operations do not
/// affect that contract; other table-reading scalar operations keep
/// the existing missing-input behavior.
fn missing_target_is_indeterminate_null_scan(
    rule: &TypedRule,
    target: &crate::DatasetEntry<'_>,
) -> bool {
    let mut has_target_null_scan = false;
    for operation in &rule.operations {
        if matches!(
            &operation.kind,
            OperationKind::VariableIsNull { source, .. } if source.domain.is_none()
        ) {
            has_target_null_scan = true;
        } else if operation_needs_target_table(operation, target) {
            return false;
        }
    }
    has_target_null_scan
        && rule.matches.is_empty()
        && evaluation_grain(rule) == EvaluationGrain::TableScalar
        && !rule.check.leaves().any(|leaf| {
            matches!(
                leaf,
                TypedCheck::Presence {
                    name: NameRef::Column(_),
                    ..
                }
            )
        })
        && !rule
            .output_variables
            .iter()
            .any(|name| name != "dataset_name" && !name.starts_with('$'))
}

pub(super) fn needs_target_table(rule: &TypedRule, target: &crate::DatasetEntry<'_>) -> bool {
    if missing_target_is_indeterminate_null_scan(rule, target) {
        return false;
    }
    rule.sensitivity != Sensitivity::Dataset
        || !rule.matches.is_empty()
        || evaluation_grain(rule) != EvaluationGrain::TableScalar
        // The grain cannot distinguish schema-only presence from a
        // table-independent leaf: a raw column Presence still needs
        // the actual table schema.
        || rule.check.leaves().any(|leaf| {
            matches!(
                leaf,
                TypedCheck::Presence {
                    name: NameRef::Column(_),
                    ..
                }
            )
        })
        || rule
            .operations
            .iter()
            .any(|operation| operation_needs_target_table(operation, target))
        || rule
            .output_variables
            .iter()
            .any(|name| name != "dataset_name" && !name.starts_with('$'))
}

/// Resolves each distinct domain-qualified operation source against
/// inventory metadata before any table access — even the target's.
pub(super) fn resolve_operation_sources<'a, 'r>(
    operations: &'r [crate::rule::ir::TypedOperation],
    inventory: &crate::core::dataset::Inventory<'a>,
) -> Result<Vec<(&'r str, crate::DatasetEntry<'a>, &'r str)>, RuleDiagnostic> {
    let mut sources = Vec::new();
    for operation in operations {
        let Some(domain) = operation
            .kind
            .table_source()
            .filter(|source| source.reference_name().is_none())
            .and_then(|source| source.domain.as_deref())
        else {
            continue;
        };
        if sources.iter().any(|(resolved, _, _)| *resolved == domain) {
            continue;
        }
        match inventory.by_domain(domain) {
            crate::core::dataset::Resolution::Unique(entry) => {
                if let Some(error) = inventory.domain_error(entry.id()) {
                    return Err(domain_input_diagnostic(error, Some(&operation.path)).1);
                }
                sources.push((domain, entry, operation.path.as_str()));
            }
            // An inventory domain with no entries has no rows to scan:
            // the operation itself becomes indeterminate in the DAG
            // instead of making the whole rule input-incomplete. An
            // ambiguous inventory reference remains unresolved because
            // it is not a truthful empty input.
            crate::core::dataset::Resolution::Missing => {}
            crate::core::dataset::Resolution::Ambiguous => {
                return Err(RuleDiagnostic {
                    code: "unresolved_reference",
                    message: format!(
                        "operation source domain {domain:?} did not resolve to a unique inventory dataset"
                    ),
                    path: Some(operation.path.clone()),
                    line: None,
                    column: None,
                });
            }
        }
    }
    Ok(sources)
}

fn domain_input_diagnostic(
    error: &EvaluationError,
    path: Option<&str>,
) -> (ExecutionStatus, RuleDiagnostic) {
    let (status, mut diagnostic) = failure_diagnostic(error);
    if matches!(error, EvaluationError::InvalidDefinition { .. }) {
        diagnostic.code = "metadata_mismatch";
    }
    diagnostic.path = path.map(str::to_owned);
    (status, diagnostic)
}

fn domain_target_rule(rule: &TypedRule) -> Option<Cow<'_, TypedRule>> {
    use crate::reference::metadata::MetadataRuleKind::DatasetContentsDefine;

    if rule.scope.selects_split_files()
        || !matches!(
            rule.rule_type,
            RuleTypeKind::RecordData | RuleTypeKind::Metadata(DatasetContentsDefine)
        )
    {
        return None;
    }
    let reads_file = |operation: &TypedOperation| {
        matches!(operation.kind, OperationKind::ExtractMetadata { .. })
    };
    if !rule.operations.iter().any(reads_file) {
        return Some(Cow::Borrowed(rule));
    }
    let mut pending = rule.check.operation_references();
    pending.extend(
        rule.output_variables
            .iter()
            .filter(|name| name.starts_with('$'))
            .map(String::as_str),
    );
    let mut used = HashSet::new();
    while let Some(id) = pending.pop() {
        if used.insert(id)
            && let Some(operation) = rule.operations.iter().find(|operation| operation.id == id)
        {
            pending.extend(operation.kind.dependencies());
        }
    }
    if rule
        .operations
        .iter()
        .any(|operation| reads_file(operation) && used.contains(operation.id.as_str()))
    {
        return None;
    }
    // A domain target has no file attributes. Remove unused file
    // reads and their unused dependents after definition validation.
    let mut inactive: HashSet<_> = rule
        .operations
        .iter()
        .filter(|operation| reads_file(operation))
        .map(|operation| operation.id.as_str())
        .collect();
    loop {
        let previous = inactive.len();
        for operation in &rule.operations {
            if operation
                .kind
                .dependencies()
                .iter()
                .any(|id| inactive.contains(id))
            {
                inactive.insert(&operation.id);
            }
        }
        if inactive.len() == previous {
            break;
        }
    }
    let mut rule = rule.clone();
    rule.operations
        .retain(|operation| !inactive.contains(operation.id.as_str()));
    Some(Cow::Owned(rule))
}

/// public entry point's responsibility.
pub(crate) fn evaluate_submission<'a, F, E>(
    rule: &TypedRule,
    inventory: &crate::core::dataset::Inventory<'a>,
    references: &crate::reference::define_xml::ReferenceData,
    budget: &Budget,
    load_table: F,
) -> Result<crate::SubmissionReport, E>
where
    F: FnMut(&str) -> Result<Option<Vec<RecordBatch>>, E>,
{
    evaluate_submission_with_outcomes(
        rule,
        inventory,
        references,
        budget,
        &mut HashMap::new(),
        load_table,
    )
}

pub(super) fn evaluate_submission_with_outcomes<'a, F, E>(
    rule: &TypedRule,
    inventory: &crate::core::dataset::Inventory<'a>,
    references: &crate::reference::define_xml::ReferenceData,
    budget: &Budget,
    domain_outcomes: &mut HashMap<String, Vec<(bool, bool)>>,
    mut load_table: F,
) -> Result<crate::SubmissionReport, E>
where
    F: FnMut(&str) -> Result<Option<Vec<RecordBatch>>, E>,
{
    if rule.rule_type == RuleTypeKind::StfMetadata && rule.sensitivity != Sensitivity::Study {
        return Ok(crate::rule::rejected_submission(
            rule.id.clone(),
            ExecutionStatus::Unsupported,
            RuleDiagnostic {
                code: "unsupported",
                message: "STF Metadata Check currently supports only Study reporting".to_string(),
                path: Some("Sensitivity".to_string()),
                line: None,
                column: None,
            },
            rule.metadata.clone(),
        ));
    }
    if rule.rule_type
        == RuleTypeKind::Metadata(
            crate::reference::metadata::MetadataRuleKind::DomainPresenceDefine,
        )
    {
        let reject = |status: ExecutionStatus, diagnostic: RuleDiagnostic| {
            crate::SubmissionReport::from_define_presence_report(
                rule.id.clone(),
                rule.sensitivity,
                rule.message.clone(),
                crate::rule::report::define_presence::DefinePresenceReport::failure(
                    status, diagnostic,
                ),
            )
        };
        let unsupported = |path: &str| {
            reject(
                ExecutionStatus::Unsupported,
                RuleDiagnostic {
                    code: "unsupported",
                    message: format!(
                        "the typed pipeline does not implement {path} on a Domain Presence Check against Define XML yet"
                    ),
                    path: Some(path.to_string()),
                    line: None,
                    column: None,
                },
            )
        };
        // No target dataset exists in this submission rowspace. A
        // table-reading operation therefore must name its source
        // explicitly; intrinsic target metadata operations and
        // row/group-aligned results have no defined input or alignment.
        if rule.operations.iter().any(|operation| {
            operation
                .kind
                .table_source()
                .is_some_and(|source| source.domain.is_none())
                || crate::rule::ir::target_bound_operation(&operation.kind)
                || matches!(
                    operation.signature().grain,
                    Grain::Grouped | Grain::RowAligned
                )
        }) {
            return Ok(unsupported("Operations"));
        }

        // The ItemGroup rows are the rowspace itself. If that input is
        // absent or empty, operation evaluation cannot change the
        // verdict and must not load operation source tables first.
        if references.define().is_none() {
            return Ok(crate::SubmissionReport::from_define_presence_report(
                rule.id.clone(),
                rule.sensitivity,
                rule.message.clone(),
                crate::rule::report::define_presence::DefinePresenceReport::missing_define(),
            ));
        }
        if references
            .define()
            .expect("the Define reference was checked")
            .datasets()
            .is_empty()
        {
            return Ok(crate::SubmissionReport::from_define_presence_report(
                rule.id.clone(),
                rule.sensitivity,
                rule.message.clone(),
                crate::rule::report::define_presence::DefinePresenceReport::empty_input(),
            ));
        }

        let dummy_target = crate::DatasetEntry::new("");
        if let Some((status, diagnostic)) =
            operation_reference_preflight(&rule.operations, &dummy_target, references, budget)
        {
            return Ok(reject(status, diagnostic));
        }
        if let Some((status, diagnostic)) = operation_inventory_schema_input_failure(
            &rule.operations,
            None,
            inventory.entries(),
            budget,
            false,
        ) {
            return Ok(reject(status, diagnostic));
        }
        let sources = match resolve_operation_sources(&rule.operations, inventory) {
            Ok(sources) => sources,
            Err(diagnostic) => return Ok(reject(ExecutionStatus::Incomplete, diagnostic)),
        };
        let mut loaded_sources = Vec::with_capacity(sources.len());
        for (domain, entry, path) in &sources {
            let Some(batches) = load_table(entry.id())? else {
                return Ok(reject(
                    ExecutionStatus::Incomplete,
                    RuleDiagnostic {
                        code: "missing_input",
                        message: format!(
                            "the operation source table for domain {domain:?} was not provided"
                        ),
                        path: Some((*path).to_string()),
                        line: None,
                        column: None,
                    },
                ));
            };
            loaded_sources.push((*domain, batches));
        }
        let source_tables: HashMap<String, &[RecordBatch]> = loaded_sources
            .iter()
            .map(|(domain, batches)| ((*domain).to_string(), batches.as_slice()))
            .collect();
        let target_batches: &[RecordBatch] = &[];
        let results = match evaluate_operations(
            &rule.operations,
            target_batches,
            &source_tables,
            inventory.entries(),
            &dummy_target,
            references,
            budget,
        ) {
            Ok(results) => results,
            Err(error) => {
                let (status, diagnostic) = operation_failure(error);
                return Ok(reject(status, diagnostic));
            }
        };

        // Shared text-list outputs are row-invariant values of this
        // submission scan. Copy them once so findings clone Arcs rather
        // than duplicating list payloads.
        let mut output_lists: HashMap<String, Arc<crate::operations::StringList>> = HashMap::new();
        for name in rule
            .output_variables
            .iter()
            .filter(|name| name.starts_with('$'))
        {
            let values = match results.get(name) {
                Some(EvaluatedOperation::TextList(list)) => Some(list.values()),
                Some(EvaluatedOperation::Distinct(
                    crate::operations::TypedDistinctValues::Text(distinct),
                )) => Some(distinct.values()),
                _ => None,
            };
            if let Some(values) = values {
                let list = match crate::operations::StringList::copy(
                    values.iter().map(String::as_str),
                    budget,
                ) {
                    Ok(list) => Arc::new(list),
                    Err(error) => {
                        let (status, diagnostic) = failure_diagnostic(&error);
                        return Ok(reject(status, diagnostic));
                    }
                };
                output_lists.insert(name.clone(), list);
            }
        }

        let check = rewrite_define_presence_filename(&rule.check);
        let presence = crate::rule::report::define_presence::evaluate_define_presence_with(
            inventory,
            &rule.message,
            &rule.output_variables,
            references,
            budget,
            |metadata| {
                let bound = bind_check(&check, &results, None, metadata, budget)
                    .map_err(|error| check_bind_failure(error).1)?;
                let mut outputs = Vec::with_capacity(rule.output_variables.len());
                for name in &rule.output_variables {
                    if let Some(&index) = metadata.name_to_index.get(name) {
                        outputs.push(ResolvedOutput::Column(index));
                        continue;
                    }
                    if name.starts_with('$') {
                        match results.get(name) {
                            Some(EvaluatedOperation::Scalar(value)) => {
                                outputs.push(ResolvedOutput::Scalar {
                                    value: value.value(),
                                    source_dataset_id: None,
                                });
                                continue;
                            }
                            Some(EvaluatedOperation::TextList(_))
                            | Some(EvaluatedOperation::Distinct(
                                crate::operations::TypedDistinctValues::Text(_),
                            )) => {
                                if let Some(list) = output_lists.get(name) {
                                    outputs.push(ResolvedOutput::StringList(list));
                                    continue;
                                }
                            }
                            Some(EvaluatedOperation::Distinct(
                                crate::operations::TypedDistinctValues::Numeric(members),
                            )) => {
                                outputs.push(ResolvedOutput::NumericList {
                                    members,
                                    source_dataset_id: None,
                                });
                                continue;
                            }
                            _ => {}
                        }
                    }
                    return Err(output_diagnostic(format!(
                        "output variable {name:?} is not present in the dataset"
                    )));
                }
                Ok((bound, outputs))
            },
        );
        return Ok(crate::SubmissionReport::from_define_presence_report(
            rule.id.clone(),
            rule.sensitivity,
            rule.message.clone(),
            presence,
        ));
    }
    if rule.rule_type == RuleTypeKind::DomainPresence && rule.sensitivity == Sensitivity::Study {
        return Ok(match study_presence_condition(rule) {
            Ok(condition) => crate::rule::evaluate_study_presence(
                rule.id.clone(),
                rule.sensitivity,
                rule.message.clone(),
                &condition,
                &rule.output_variables,
                &rule.scope,
                inventory,
                references,
                budget,
            ),
            Err(path) => unsupported_study_submission(
                rule,
                path,
                "the typed pipeline does not implement this Study Domain Presence shape yet"
                    .to_string(),
            ),
        });
    }
    if rule.sensitivity == Sensitivity::Study
        && matches!(
            rule.rule_type,
            RuleTypeKind::RecordData | RuleTypeKind::StfMetadata
        )
    {
        return evaluate_study_submission(rule, inventory, references, budget, load_table);
    }
    if rule.sensitivity == Sensitivity::Study {
        return Ok(unsupported_study_submission(
            rule,
            "Rule Type",
            format!(
                "the typed pipeline does not implement {:?} at Sensitivity Study yet",
                rule.rule_type
            ),
        ));
    }

    let reports = evaluate_scoped_targets_with_outcomes(
        rule,
        inventory,
        references,
        budget,
        domain_outcomes,
        load_table,
    )?;
    Ok(crate::SubmissionReport::from_target_reports(
        rule.id.clone(),
        Some(rule.sensitivity),
        Some(rule.message.clone()),
        reports,
    ))
}

/// Evaluates one typed rule against every in-scope inventory entry in
/// submission order. Scope decisions are metadata-only and happen
/// before any table fetch; in-scope targets share one table cache with
/// their cross-dataset operation sources, so every dataset ID is
/// requested at most once across the whole batch.
///
/// The inventory is already validated by the caller — duplicate IDs
/// are a submission-level rejection the public entry point
/// reports before this driver runs.
#[cfg(test)]
pub(crate) fn evaluate_scoped_targets<'a, F, E>(
    rule: &TypedRule,
    inventory: &crate::core::dataset::Inventory<'a>,
    references: &crate::reference::define_xml::ReferenceData,
    budget: &Budget,
    load_table: F,
) -> Result<Vec<RuleReport>, E>
where
    F: FnMut(&str) -> Result<Option<Vec<RecordBatch>>, E>,
{
    evaluate_scoped_targets_with_outcomes(
        rule,
        inventory,
        references,
        budget,
        &mut HashMap::new(),
        load_table,
    )
}

fn evaluate_scoped_targets_with_outcomes<'a, F, E>(
    rule: &TypedRule,
    inventory: &crate::core::dataset::Inventory<'a>,
    references: &crate::reference::define_xml::ReferenceData,
    budget: &Budget,
    domain_outcomes: &mut HashMap<String, Vec<(bool, bool)>>,
    load_table: F,
) -> Result<Vec<RuleReport>, E>
where
    F: FnMut(&str) -> Result<Option<Vec<RecordBatch>>, E>,
{
    // Study reports require the submission driver and cannot be represented
    // by this target-only driver.
    if rule.sensitivity == Sensitivity::Study {
        return Ok(inventory
            .entries()
            .iter()
            .map(|entry| {
                RuleReport::failure(
                    entry.id(),
                    rule.id.clone(),
                    ExecutionStatus::Unsupported,
                    RuleDiagnostic {
                        code: "unsupported",
                        message: "Study sensitivity requires submission-wide evaluation"
                            .to_string(),
                        path: Some("Sensitivity".to_string()),
                        line: None,
                        column: None,
                    },
                )
            })
            .collect());
    }

    let mut cache = crate::rule::TableCache::new(load_table);

    // A `Global Value Check with Variable Metadata` scans the
    // cross-submission variable-length summary once — it takes the
    // whole entry list and scope verdicts before the per-entry loop
    // ever runs.
    if matches!(
        rule.rule_type,
        RuleTypeKind::Metadata(crate::reference::metadata::MetadataRuleKind::GlobalVariableLength)
    ) {
        return evaluate_global_lengths_targets(
            rule,
            inventory.entries(),
            references,
            budget,
            cache,
        );
    }

    let logical_rule = domain_target_rule(rule);
    let mut reports = Vec::with_capacity(inventory.entries().len());
    for (index, &physical_entry) in inventory.entries().iter().enumerate() {
        let (entry, rule) = if let Some(logical_rule) = &logical_rule
            && let Some((representative, domain)) = inventory.domain_target(index)
        {
            if representative != index {
                continue;
            }
            (domain, logical_rule.as_ref())
        } else {
            (physical_entry, rule)
        };
        let enriched_class;
        let entry = match crate::reference::metadata::effective_dataset_class(entry, references) {
            Ok(Some(class)) => {
                enriched_class = class.into_owned();
                entry.with_class(&enriched_class)
            }
            Ok(None) => entry,
            Err(error) => {
                let fail = |status, diagnostic| {
                    RuleReport::failure(entry.id(), rule.id.clone(), status, diagnostic)
                };
                reports.push(crate::rule::metadata_check::metadata_failure(
                    error, None, &fail,
                ));
                continue;
            }
        };
        if let Some(error) = inventory.domain_error(entry.id())
            && rule.scope.domains_verdict(entry) != crate::core::scope::Verdict::Excluded
        {
            let (status, diagnostic) = domain_input_diagnostic(error, None);
            reports.push(RuleReport::failure(
                entry.id(),
                rule.id.clone(),
                status,
                diagnostic,
            ));
            continue;
        }
        if let Some(report) = crate::rule::scope_report(
            entry,
            &rule.scope,
            references.scope_context(),
            rule.id.as_deref(),
        ) {
            reports.push(report);
            continue;
        }
        let batch_outcomes = inventory
            .domain_group(entry.id())
            .filter(|_| rule.sensitivity == Sensitivity::Record)
            .map(|group| domain_outcomes.entry(group.id.clone()).or_default());

        // A Domain Presence Check reads inventory metadata only. In
        // particular it must not resolve or fetch even its target table.
        if rule.rule_type == RuleTypeKind::DomainPresence {
            reports.push(evaluate_domain_presence_target(
                rule, &entry, inventory, references, budget,
            ));
            continue;
        }

        // A metadata projection reads the entry's explicit attributes
        // and borrowed Arrow schema. Most metadata shapes never touch
        // the batch loader; the exceptions are a plain Variable Metadata
        // Check whose operations read record bodies, a Dataset Metadata
        // Check carrying the bare target `record_count`, a three-way
        // Variable Metadata Check consuming `variable_is_empty`, and
        // the submitted-cell checks scanning row values, which fetch
        // through this shared cache after their metadata preflights.
        if let RuleTypeKind::Metadata(kind) = &rule.rule_type {
            let report = match kind {
                crate::reference::metadata::MetadataRuleKind::VariableDefineLibrary => {
                    evaluate_variable_define_library_target(
                        rule, &entry, inventory, references, budget, &mut cache,
                    )?
                }
                crate::reference::metadata::MetadataRuleKind::CellVariableMetadata => {
                    evaluate_cell_variable_metadata_target(
                        rule, &entry, inventory, references, budget, &mut cache,
                    )?
                }
                crate::reference::metadata::MetadataRuleKind::CellDefine => {
                    evaluate_cell_define_target(
                        rule, &entry, inventory, references, budget, &mut cache,
                    )?
                }
                crate::reference::metadata::MetadataRuleKind::CellLibrary => {
                    evaluate_cell_library_target(rule, &entry, references, budget, &mut cache)?
                }
                crate::reference::metadata::MetadataRuleKind::CellDefineVlm => {
                    evaluate_cell_vlm_target(rule, &entry, references, budget, &mut cache)?
                }
                crate::reference::metadata::MetadataRuleKind::CellDatasetMetadata => {
                    evaluate_cell_dataset_metadata_target(
                        rule, &entry, inventory, references, budget, &mut cache,
                    )?
                }
                crate::reference::metadata::MetadataRuleKind::Variable
                | crate::reference::metadata::MetadataRuleKind::VariableDefine
                | crate::reference::metadata::MetadataRuleKind::VariableLibrary
                | crate::reference::metadata::MetadataRuleKind::DefineItem
                | crate::reference::metadata::MetadataRuleKind::DefineItemLibrary => {
                    evaluate_variable_metadata_target(
                        rule, *kind, &entry, inventory, references, budget, &mut cache,
                    )?
                }
                crate::reference::metadata::MetadataRuleKind::DatasetContentsDefine => {
                    evaluate_define_contents_target(
                        rule,
                        &entry,
                        inventory,
                        references,
                        budget,
                        &mut cache,
                        batch_outcomes,
                    )?
                }
                crate::reference::metadata::MetadataRuleKind::Dataset => {
                    evaluate_dataset_metadata_target(
                        rule, &entry, inventory, references, budget, &mut cache,
                    )?
                }
                other => RuleReport::failure(
                    entry.id(),
                    rule.id.clone(),
                    ExecutionStatus::Unsupported,
                    RuleDiagnostic {
                        code: "unsupported",
                        message: format!(
                            "the typed pipeline does not implement the {other:?} metadata rule type yet"
                        ),
                        path: Some("Rule Type".to_string()),
                        line: None,
                        column: None,
                    },
                ),
            };
            reports.push(report);
            continue;
        }

        if let Some(error) = rule.check.leaves().find_map(|leaf| match leaf {
            TypedCheck::DictionaryCheck(check) => check.resolve_reference(references).err(),
            _ => None,
        }) {
            let (status, diagnostic) = failure_diagnostic(&error);
            reports.push(RuleReport::failure(
                entry.id(),
                rule.id.clone(),
                status,
                diagnostic,
            ));
            continue;
        }

        if let Some((status, diagnostic)) = preflight_target_operations(
            &rule.operations,
            entry,
            inventory.entries(),
            references,
            budget,
            false,
        ) {
            reports.push(RuleReport::failure(
                entry.id(),
                rule.id.clone(),
                status,
                diagnostic,
            ));
            continue;
        }

        let sources = match resolve_operation_sources(&rule.operations, inventory) {
            Ok(sources) => sources,
            Err(diagnostic) => {
                reports.push(RuleReport::failure(
                    entry.id(),
                    rule.id.clone(),
                    ExecutionStatus::Incomplete,
                    diagnostic,
                ));
                continue;
            }
        };

        // A dynamic RELREC pairing discovers its counterpart domains
        // from the relation rows themselves, so it cannot resolve a
        // static right inventory entry here. Drive it before the
        // immutable table borrows begin, like the Child driver.
        if rule.matches.len() == 1 {
            let spec = &rule.matches[0];
            let dynamic = matches!(
                &spec.mode,
                crate::rule::ir::MatchMode::Relrec { wildcard }
                    if matches!(wildcard.as_deref(), None | Some("") | Some("**") | Some("__"))
            );
            if dynamic {
                let source_ids: Vec<(String, String)> = sources
                    .iter()
                    .map(|(domain, source_entry, _)| {
                        ((*domain).to_string(), source_entry.id().to_string())
                    })
                    .collect();
                reports.push(evaluate_dynamic_relrec_target(
                    rule,
                    spec,
                    &entry,
                    inventory,
                    &source_ids,
                    references,
                    budget,
                    &mut cache,
                )?);
                continue;
            }
        }

        // A `Match Datasets` rule resolves its counterpart before any
        // table access, after the operation source resolution above.
        // RELREC resolves two metadata references:
        // the relation table by match name and an explicit wildcard
        // counterpart by domain.
        let mut missing_supp_match = false;
        let matched = if rule.matches.is_empty() {
            None
        } else {
            let spec = &rule.matches[0];
            let unsupported = |message: &str| {
                RuleReport::failure(
                    entry.id(),
                    rule.id.clone(),
                    ExecutionStatus::Unsupported,
                    RuleDiagnostic {
                        code: "unsupported",
                        message: format!("the typed pipeline does not implement {message} yet"),
                        path: Some(spec.path.clone()),
                        line: None,
                        column: None,
                    },
                )
            };
            if rule.matches.len() != 1 {
                reports.push(unsupported("multiple Match Datasets items"));
                continue;
            }
            if !matches!(
                spec.mode,
                crate::rule::ir::MatchMode::Basic
                    | crate::rule::ir::MatchMode::Supplemental
                    | crate::rule::ir::MatchMode::Relrec { .. }
                    | crate::rule::ir::MatchMode::Child { .. }
            ) {
                reports.push(unsupported("this Match Datasets mode"));
                continue;
            }
            // A Child match names no static counterpart — its parents
            // resolve from the target rows inside the driver — so only
            // the pairing modes resolve inventory entries here. The
            // `referenced_domain_variable_names` pairing is the one
            // exception: that operation reads submitted schemas row by
            // row, so the Child spec is dropped entirely rather than
            // loading or joining parent table bodies.
            if matches!(spec.mode, crate::rule::ir::MatchMode::Child { .. }) {
                if rule.reads_referenced_domain_schemas() {
                    None
                } else {
                    Some((spec, entry, None))
                }
            } else if let crate::rule::ir::MatchMode::Relrec { wildcard } = &spec.mode {
                let explicit = wildcard.as_deref().filter(|wildcard| {
                    !wildcard.is_empty() && *wildcard != "**" && *wildcard != "__"
                });
                let Some(wildcard) = explicit else {
                    reports.push(unsupported("dynamic RELREC wildcards"));
                    continue;
                };
                let rel = match inventory.by_name(&spec.name) {
                    crate::core::dataset::Resolution::Unique(rel) => rel,
                    _ => {
                        reports.push(RuleReport::failure(
                            entry.id(),
                            rule.id.clone(),
                            ExecutionStatus::Incomplete,
                            RuleDiagnostic {
                                code: "unresolved_reference",
                                message: format!(
                                    "match name {:?} did not resolve to a unique inventory dataset",
                                    spec.name
                                ),
                                path: Some(format!("{}.Name", spec.path)),
                                line: None,
                                column: None,
                            },
                        ));
                        continue;
                    }
                };
                let right = match inventory.by_domain(wildcard) {
                    crate::core::dataset::Resolution::Unique(right) => right,
                    crate::core::dataset::Resolution::Missing => {
                        if entry.domain().filter(|domain| !domain.is_empty()).is_none() {
                            reports.push(RuleReport::failure(
                                entry.id(),
                                rule.id.clone(),
                                ExecutionStatus::Incomplete,
                                RuleDiagnostic {
                                    code: "missing_attribute",
                                    message:
                                        "a RELREC match requires the target dataset's domain attribute"
                                            .to_string(),
                                    path: Some(spec.path.clone()),
                                    line: None,
                                    column: None,
                                },
                            ));
                            continue;
                        }
                        if cache.get(rel.id())?.is_none() {
                            reports.push(RuleReport::failure(
                                entry.id(),
                                rule.id.clone(),
                                ExecutionStatus::Incomplete,
                                RuleDiagnostic {
                                    code: "missing_input",
                                    message: format!(
                                        "the match dataset {:?} table was not provided",
                                        rel.id()
                                    ),
                                    path: Some(spec.path.clone()),
                                    line: None,
                                    column: None,
                                },
                            ));
                            continue;
                        }
                        let rel_batches = cache
                            .table(rel.id())
                            .expect("the relation table was fetched above");
                        let rel_meta = match validate_table(rel_batches) {
                            Ok(meta) => meta,
                            Err(error) => {
                                let (status, diagnostic) = failure_diagnostic(&error);
                                reports.push(RuleReport::failure(
                                    entry.id(),
                                    rule.id.clone(),
                                    status,
                                    diagnostic,
                                ));
                                continue;
                            }
                        };
                        let left_domain = entry
                            .domain()
                            .expect("the missing-wildcard preflight checked the target domain");
                        let has_relation = match crate::matching::has_relrec_relation(
                            rel_batches,
                            &rel_meta,
                            left_domain,
                            wildcard,
                        ) {
                            Ok(has_relation) => has_relation,
                            Err(error) => {
                                let (status, mut diagnostic) = failure_diagnostic(&error);
                                diagnostic.path = Some(spec.path.clone());
                                reports.push(RuleReport::failure(
                                    entry.id(),
                                    rule.id.clone(),
                                    status,
                                    diagnostic,
                                ));
                                continue;
                            }
                        };
                        if !has_relation {
                            reports.push(RuleReport {
                                rule_metadata: crate::RuleMetadata::default(),
                                rule_id: rule.id.clone(),
                                dataset_id: entry.id().to_string(),
                                status: ExecutionStatus::Succeeded,
                                outcome: Some(crate::CheckOutcome::Skip),
                                diagnostic: Some(RuleDiagnostic {
                                    code: "no_matched_rows",
                                    message: format!(
                                        "the join produced no rows for match dataset {:?}",
                                        spec.name
                                    ),
                                    path: Some(spec.path.clone()),
                                    line: None,
                                    column: None,
                                }),
                                result_permit: None,
                                findings: match rule.sensitivity {
                                    Sensitivity::Dataset => crate::rule::Findings::Dataset(None),
                                    Sensitivity::Group => crate::rule::Findings::Group(Vec::new()),
                                    _ => crate::rule::Findings::Record(Vec::new()),
                                },
                                matched_dataset_id: None,
                            });
                            continue;
                        }
                        reports.push(RuleReport::failure(
                            entry.id(),
                            rule.id.clone(),
                            ExecutionStatus::Incomplete,
                            RuleDiagnostic {
                                code: "unresolved_reference",
                                message: format!(
                                    "match wildcard {wildcard:?} did not resolve to a unique inventory domain"
                                ),
                                path: Some(format!("{}.Wildcard", spec.path)),
                                line: None,
                                column: None,
                            },
                        ));
                        continue;
                    }
                    crate::core::dataset::Resolution::Ambiguous => {
                        reports.push(RuleReport::failure(
                            entry.id(),
                            rule.id.clone(),
                            ExecutionStatus::Incomplete,
                            RuleDiagnostic {
                                code: "unresolved_reference",
                                message: format!(
                                    "match wildcard {wildcard:?} did not resolve to a unique inventory domain"
                                ),
                                path: Some(format!("{}.Wildcard", spec.path)),
                                line: None,
                                column: None,
                            },
                        ));
                        continue;
                    }
                };
                // The RELREC pairing filters relation rows by the
                // target's declared domain. This metadata requirement
                // is checked after reference resolution and before any
                // table load.
                if entry.domain().filter(|domain| !domain.is_empty()).is_none() {
                    reports.push(RuleReport::failure(
                        entry.id(),
                        rule.id.clone(),
                        ExecutionStatus::Incomplete,
                        RuleDiagnostic {
                            code: "missing_attribute",
                            message:
                                "a RELREC match requires the target dataset's domain attribute"
                                    .to_string(),
                            path: Some(spec.path.clone()),
                            line: None,
                            column: None,
                        },
                    ));
                    continue;
                }
                Some((spec, right, Some(rel)))
            } else {
                match inventory.by_name(&spec.name) {
                    crate::core::dataset::Resolution::Unique(right) => Some((spec, right, None)),
                    crate::core::dataset::Resolution::Missing
                        if matches!(spec.mode, crate::rule::ir::MatchMode::Supplemental) =>
                    {
                        if entry.domain().filter(|domain| !domain.is_empty()).is_none() {
                            reports.push(RuleReport::failure(
                                entry.id(),
                                rule.id.clone(),
                                ExecutionStatus::Incomplete,
                                RuleDiagnostic {
                                    code: "missing_attribute",
                                    message:
                                        "a SUPP match requires the target dataset's domain attribute"
                                            .to_string(),
                                    path: Some(spec.path.clone()),
                                    line: None,
                                    column: None,
                                },
                            ));
                            continue;
                        }
                        missing_supp_match = true;
                        None
                    }
                    _ => {
                        reports.push(RuleReport::failure(
                            entry.id(),
                            rule.id.clone(),
                            ExecutionStatus::Incomplete,
                            RuleDiagnostic {
                                code: "unresolved_reference",
                                message: format!(
                                    "match name {:?} did not resolve to a unique inventory dataset",
                                    spec.name
                                ),
                                path: Some(format!("{}.Name", spec.path)),
                                line: None,
                                column: None,
                            },
                        ));
                        continue;
                    }
                }
            }
        };

        if let Some((spec, right_entry, _)) = &matched
            && let Some(error) = inventory.domain_error(right_entry.id())
        {
            let (status, diagnostic) = domain_input_diagnostic(error, Some(&spec.path));
            reports.push(RuleReport::failure(
                entry.id(),
                rule.id.clone(),
                status,
                diagnostic,
            ));
            continue;
        }
        // A named SUPP entry must declare the target's domain as its parent before either table is loaded.
        if let Some((spec, right_entry, _)) = &matched
            && matches!(spec.mode, crate::rule::ir::MatchMode::Supplemental)
        {
            let domain = entry.domain().filter(|domain| !domain.is_empty());
            let error = match domain {
                None => Some((
                    "missing_attribute",
                    "a SUPP match requires the target dataset's domain attribute".to_string(),
                )),
                Some(domain)
                    if right_entry.kind() != Some(crate::DatasetKind::Supplemental)
                        || right_entry.parent_domain() != Some(domain) =>
                {
                    Some((
                        "unresolved_reference",
                        format!(
                            "match dataset {:?} requires a supplemental dataset whose parent domain is {domain:?}",
                            spec.name
                        ),
                    ))
                }
                Some(_) => None,
            };
            if let Some((code, message)) = error {
                reports.push(RuleReport::failure(
                    entry.id(),
                    rule.id.clone(),
                    ExecutionStatus::Incomplete,
                    RuleDiagnostic {
                        code,
                        message,
                        path: Some(spec.path.clone()),
                        line: None,
                        column: None,
                    },
                ));
                continue;
            }
        }

        // A Child match drives off the cache directly: its parent
        // tables resolve from the target rows themselves, so the
        // driver sequences its own loads. This must run before the
        // immutable table borrows below begin.
        if let Some((spec, _, _)) = &matched {
            if matches!(spec.mode, crate::rule::ir::MatchMode::Child { .. }) {
                reports.push(evaluate_child_target(
                    rule, spec, &entry, inventory, &sources, references, budget, &mut cache,
                )?);
                continue;
            }
        }

        let needs_target = needs_target_table(rule, &entry);
        let probe_target = needs_target || missing_target_is_indeterminate_null_scan(rule, &entry);
        let target_missing = probe_target && cache.get(entry.id())?.is_none();
        if needs_target && target_missing {
            reports.push(RuleReport::failure(
                entry.id(),
                rule.id.clone(),
                ExecutionStatus::Incomplete,
                RuleDiagnostic {
                    code: "missing_input",
                    message: "the target dataset table was not provided".to_string(),
                    path: None,
                    line: None,
                    column: None,
                },
            ));
            continue;
        }

        if rule.rule_type == RuleTypeKind::RecordData
            && rule
                .operations
                .iter()
                .any(|operation| matches!(operation.kind, OperationKind::ExtractMetadata { .. }))
            && let Some(schema) = entry.schema()
            && let Some(first) = cache.table(entry.id()).and_then(|batches| batches.first())
            && !crate::check::engine::declared_schema_matches(first.schema().as_ref(), schema)
        {
            reports.push(RuleReport::failure(
                entry.id(),
                rule.id.clone(),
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
            continue;
        }

        if let Some((spec, right_entry, rel_entry)) = &matched {
            if cache.get(right_entry.id())?.is_none() {
                reports.push(RuleReport::failure(
                    entry.id(),
                    rule.id.clone(),
                    ExecutionStatus::Incomplete,
                    RuleDiagnostic {
                        code: "missing_input",
                        message: format!(
                            "the match dataset {:?} table was not provided",
                            right_entry.id()
                        ),
                        path: Some(spec.path.clone()),
                        line: None,
                        column: None,
                    },
                ));
                continue;
            }
            if let Some(rel_entry) = rel_entry {
                if cache.get(rel_entry.id())?.is_none() {
                    reports.push(RuleReport::failure(
                        entry.id(),
                        rule.id.clone(),
                        ExecutionStatus::Incomplete,
                        RuleDiagnostic {
                            code: "missing_input",
                            message: format!(
                                "the match dataset {:?} table was not provided",
                                rel_entry.id()
                            ),
                            path: Some(spec.path.clone()),
                            line: None,
                            column: None,
                        },
                    ));
                    continue;
                }
            }
        }

        let mut missing_source = None;
        for (_, source_entry, path) in &sources {
            if cache.get(source_entry.id())?.is_none() {
                missing_source = Some(RuleReport::failure(
                    entry.id(),
                    rule.id.clone(),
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
                break;
            }
        }
        if let Some(report) = missing_source {
            reports.push(report);
            continue;
        }

        let report = {
            let mut source_tables = HashMap::new();
            for (domain, source_entry, _) in &sources {
                if let Some(table) = cache.table(source_entry.id()) {
                    source_tables.insert((*domain).to_string(), table.as_slice());
                }
            }
            let target_batches = cache.table(entry.id()).map(Vec::as_slice);
            if let Some((spec, right_entry, rel_entry)) = &matched {
                let right_batches = cache
                    .table(right_entry.id())
                    .expect("the right table was fetched above");
                let rel_batches = rel_entry.map(|rel_entry| {
                    cache
                        .table(rel_entry.id())
                        .expect("the relation table was fetched above")
                        .as_slice()
                });
                match spec.mode {
                    crate::rule::ir::MatchMode::Basic
                    | crate::rule::ir::MatchMode::Relrec { .. } => evaluate_matched_target(
                        rule,
                        spec,
                        target_batches.expect("a match requires the target table"),
                        right_entry,
                        right_batches,
                        rel_batches,
                        &entry,
                        &source_tables,
                        inventory.entries(),
                        references,
                        budget,
                        None,
                        batch_outcomes,
                    ),
                    crate::rule::ir::MatchMode::Supplemental => evaluate_supp_target(
                        rule,
                        spec,
                        target_batches.expect("a match requires the target table"),
                        right_entry,
                        right_batches,
                        &entry,
                        &source_tables,
                        inventory.entries(),
                        references,
                        budget,
                    ),
                    _ => unreachable!(
                        "the mode gate above admits only Basic, RELREC, and Supplemental"
                    ),
                }
            } else {
                let absent_empty = if missing_supp_match {
                    match missing_supp_absent_empty(
                        rule,
                        &rule.matches[0],
                        target_batches.expect("a SUPP match requires the target table"),
                        &entry,
                    ) {
                        Ok(columns) => Some(columns),
                        Err(report) => {
                            reports.push(report);
                            continue;
                        }
                    }
                } else {
                    None
                };
                evaluate_target_with_absent_empty(
                    rule,
                    target_batches,
                    &entry,
                    &source_tables,
                    inventory.entries(),
                    references,
                    budget,
                    absent_empty.as_ref(),
                    batch_outcomes,
                )
            }
        };
        reports.push(report);
    }
    Ok(reports)
}

/// Evaluates one typed rule against one target dataset and produces
/// the sensitivity-shaped report. Row scans report under `Record`,
/// `Dataset`, and `Group`; the table-scalar grain evaluates once per
/// target under `Dataset`, and under `Record` only when the target is
/// empty (outcome-only — no rows exist to attach findings to). A
/// non-empty Record target uses the ordinary row scan even when the
/// bound check is constant, preserving record findings and output
/// projection. Dataset reports a grouped-only verdict once per target;
/// Record and Group produce findings from the actual target rows.
/// Other grain/sensitivity combinations remain unsupported.
pub(crate) fn evaluate_target<'a>(
    rule: &TypedRule,
    target_batches: &'a [RecordBatch],
    target_entry: &crate::DatasetEntry<'a>,
    source_tables: &HashMap<String, &'a [RecordBatch]>,
    entries: &[crate::DatasetEntry<'a>],
    references: &crate::reference::define_xml::ReferenceData,
    budget: &Budget,
) -> RuleReport {
    evaluate_target_with_absent_empty(
        rule,
        Some(target_batches),
        target_entry,
        source_tables,
        entries,
        references,
        budget,
        None,
        None,
    )
}

/// [`evaluate_target`] with the SUPP pivot's definitively-absent
/// qualifier set: presence leaves on one of these names bind the
/// emptiness fact rather than the generic missing-column skip.
#[allow(clippy::too_many_arguments)]
pub(super) fn evaluate_target_with_absent_empty<'a>(
    rule: &TypedRule,
    target_batches: Option<&'a [RecordBatch]>,
    target_entry: &crate::DatasetEntry<'a>,
    source_tables: &HashMap<String, &'a [RecordBatch]>,
    entries: &[crate::DatasetEntry<'a>],
    references: &crate::reference::define_xml::ReferenceData,
    budget: &Budget,
    absent_empty_columns: Option<&HashSet<String>>,
    mut batch_outcomes: Option<&mut Vec<(bool, bool)>>,
) -> RuleReport {
    let unloaded = target_batches.is_none();
    let target_batches = target_batches.unwrap_or_default();
    let dataset_id = target_entry.id();
    let rule_id = rule.id.clone();
    let grain = match (rule.sensitivity, evaluation_grain(rule)) {
        // Record and Group reports need the actual rows whose keys have the failing verdict.
        (Sensitivity::Record | Sensitivity::Group, EvaluationGrain::GroupedOnly) => {
            EvaluationGrain::RowScan
        }
        (_, grain) => grain,
    };
    let supported = match (rule.sensitivity, grain) {
        (
            Sensitivity::Record | Sensitivity::Dataset,
            EvaluationGrain::TableScalar | EvaluationGrain::RowScan,
        ) => true,
        (Sensitivity::Dataset, EvaluationGrain::GroupedOnly) => true,
        // Group is a reporting fold over the row scan's record
        // findings. A table-scalar tree has no rows from which the
        // grouping key could be read, so that combination stays
        // unsupported until the spec answers its finding shape.
        (Sensitivity::Group, EvaluationGrain::RowScan) => true,
        _ => false,
    };
    if !supported {
        return RuleReport::failure(
            dataset_id,
            rule_id,
            ExecutionStatus::Unsupported,
            RuleDiagnostic {
                code: "unsupported",
                message: format!(
                    "the typed pipeline does not implement Sensitivity {:?} over the {:?} grain yet",
                    rule.sensitivity, grain
                ),
                path: None,
                line: None,
                column: None,
            },
        );
    }
    // Row scans consume grouped counts through each row's key, so a
    // definitively rowless target never needs the source rows scanned.
    let empty_row_scan = matches!(grain, EvaluationGrain::RowScan)
        && !target_batches.is_empty()
        && target_batches.iter().all(|batch| batch.num_rows() == 0);
    let metadata = if unloaded {
        crate::check::engine::TableMetadata {
            name_to_index: HashMap::new(),
            field_types: Vec::new(),
        }
    } else {
        match validate_table(target_batches) {
            Ok(metadata) => metadata,
            Err(error) => {
                let (status, diagnostic) = failure_diagnostic(&error);
                return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
            }
        }
    };
    let domain = target_entry.domain();
    let empty_physical_lists = HashMap::new();
    let physical_results = OperationResults::empty();
    let mut physical_check = if !unloaded && !rule.operations.is_empty() {
        let bound = match bind_physical_check(
            &rule.check,
            &physical_results,
            domain,
            &metadata,
            budget,
            absent_empty_columns,
        ) {
            Ok(bound) => bound,
            Err(error) => {
                let (status, diagnostic) = check_bind_failure(error);
                return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
            }
        };
        if let Err(failure) = crate::check::engine::TableEvaluator::new_with_references(
            bound.plan(),
            &metadata,
            references,
            budget,
        ) {
            return RuleReport::failure(
                dataset_id,
                rule_id,
                status_of(failure.error()),
                engine_diagnostic(&failure),
            );
        }
        Some(bound)
    } else {
        None
    };
    // Record minus rules have always checked physical outputs before
    // evaluating the difference, including on a typed empty input.
    if empty_row_scan
        && rule.sensitivity == Sensitivity::Record
        && rule
            .operations
            .iter()
            .any(|operation| matches!(operation.kind, OperationKind::Minus { .. }))
        && let Some(bound) = &mut physical_check
        && let Err(diagnostic) = validate_physical_outputs(
            rule,
            &physical_results,
            bound,
            domain,
            &metadata,
            &empty_physical_lists,
            budget,
        )
    {
        return RuleReport::failure(dataset_id, rule_id, ExecutionStatus::Incomplete, diagnostic);
    }
    let results = match evaluate_operations_for_row_scan(
        &rule.operations,
        target_batches,
        source_tables,
        entries,
        target_entry,
        references,
        budget,
        empty_row_scan,
        unloaded,
    ) {
        Ok(results) => results,
        Err(error) => {
            // Capacity can stop operations before the lazy output scan;
            // physical reporting columns still have an independent schema
            // diagnosis, so surface that instead of the secondary capacity
            // failure. Other operation errors keep their existing priority.
            if matches!(error.error, EvaluationError::CapacityExceeded { .. })
                && matches!(grain, EvaluationGrain::RowScan)
                && let Some(bound) = &mut physical_check
            {
                if let Err(diagnostic) = validate_physical_outputs(
                    rule,
                    &physical_results,
                    bound,
                    domain,
                    &metadata,
                    &empty_physical_lists,
                    budget,
                ) {
                    return RuleReport::failure(
                        dataset_id,
                        rule_id,
                        ExecutionStatus::Incomplete,
                        diagnostic,
                    );
                }
            }
            let (status, diagnostic) = operation_failure(error);
            return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
        }
    };
    drop(physical_check);
    // Grouping keys are part of the report shape, not the check. Keep
    // a binding failure latent through the scan: like an output
    // projection defect, it is needed only when a violating row
    // materializes a finding.
    let mut group_key_error = None;
    let group_keys = if rule.sensitivity == Sensitivity::Group {
        match crate::rule::report::group_findings::bind_key_columns(
            &metadata,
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
    let binding = match absent_empty_columns {
        Some(absent_empty_columns) => bind_check_with_absent_empty(
            &rule.check,
            &results,
            domain,
            &metadata,
            budget,
            absent_empty_columns,
        ),
        None => bind_check(&rule.check, &results, domain, &metadata, budget),
    };
    let mut bound = match binding {
        Ok(bound) => bound,
        Err(error) => {
            let (status, diagnostic) = check_bind_failure(error);
            return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
        }
    };
    if grain == EvaluationGrain::TableScalar
        && (rule.sensitivity != Sensitivity::Record
            || target_batches.iter().all(|batch| batch.num_rows() == 0))
    {
        return evaluate_scalar_grain(
            rule,
            &results,
            bound,
            target_batches,
            target_entry,
            entries,
            &metadata,
            references,
            budget,
        );
    }
    if grain == EvaluationGrain::GroupedOnly {
        return evaluate_grouped_only_dataset(
            rule,
            &results,
            bound,
            target_batches,
            target_entry,
            entries,
            &metadata,
            references,
            budget,
        );
    }
    let base_columns = metadata.name_to_index.len();
    let (lists, prepare_error) =
        match prepare_output_lists(&rule.output_variables, &results, budget) {
            Ok(lists) => (lists, None),
            Err(diagnostic) => (HashMap::new(), Some(diagnostic)),
        };
    let resolved = match prepare_error {
        Some(diagnostic) => Err(diagnostic),
        None => resolve_outputs(
            &rule.output_variables,
            &results,
            &mut bound,
            base_columns,
            domain,
            &metadata,
            &lists,
            false,
            true,
            None,
            budget,
        ),
    };

    // Only rebuild input batches when the plan or findings read a projected column.
    let projected;
    let projected_batches;
    let projected_metadata;
    let (scan_batches, scan_metadata) = if bound.has_projections() {
        projected = match target_batches
            .iter()
            .map(|batch| bound.project_batch(batch, budget))
            .collect::<Result<Vec<_>, _>>()
        {
            Ok(batches) => batches,
            Err(error) => {
                let (status, diagnostic) = failure_diagnostic(&error);
                return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
            }
        };
        projected_batches = projected
            .iter()
            .map(|batch| batch.batch().clone())
            .collect::<Vec<_>>();
        projected_metadata = match validate_table(&projected_batches) {
            Ok(metadata) => metadata,
            Err(error) => {
                let (status, diagnostic) = failure_diagnostic(&error);
                return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
            }
        };
        (projected_batches.as_slice(), &projected_metadata)
    } else {
        (target_batches, &metadata)
    };

    if rule.sensitivity == Sensitivity::Dataset {
        return evaluate_row_scan_dataset(
            rule,
            &results,
            bound.plan(),
            bound.guarded_absent_columns(),
            scan_batches,
            scan_metadata,
            target_batches,
            target_entry,
            entries,
            &metadata,
            references,
            budget,
        );
    }

    let (resolved_names, outputs) = match resolved {
        Ok(resolved) => resolved,
        Err(diagnostic) => {
            // Output bindings are required only to materialize a
            // finding: scan without collecting, and report the output
            // problem only when a row genuinely fails.
            let (mut saw_fail, mut saw_rows, mut saw_skip) = (false, false, false);
            if let Some(outcomes) = batch_outcomes.as_deref_mut() {
                outcomes.resize(target_batches.len(), (false, false));
            }
            let result = crate::check::engine::evaluate_table_with_references(
                bound.plan(),
                scan_batches,
                scan_metadata,
                references,
                budget,
                &mut |context, tags| {
                    saw_rows = true;
                    if let Some(outcomes) = batch_outcomes.as_deref_mut() {
                        outcomes[context.batch_ordinal].0 = true;
                    }
                    for tag in tags {
                        match tag? {
                            crate::core::outcome::RowOutcome::Fail => saw_fail = true,
                            crate::core::outcome::RowOutcome::Skip => {
                                saw_skip = true;
                                if let Some(outcomes) = batch_outcomes.as_deref_mut() {
                                    outcomes[context.batch_ordinal].1 = true;
                                }
                            }
                            crate::core::outcome::RowOutcome::Pass => (),
                        }
                    }
                    Ok(())
                },
            );
            if let Err(failure) = result {
                return RuleReport::failure(
                    dataset_id,
                    rule_id,
                    status_of(failure.error()),
                    engine_diagnostic(&failure),
                );
            }
            if saw_fail {
                if let Some((status, group_diagnostic)) = group_key_error {
                    return RuleReport::failure(dataset_id, rule_id, status, group_diagnostic);
                }
                return RuleReport::failure(
                    dataset_id,
                    rule_id,
                    ExecutionStatus::Incomplete,
                    diagnostic,
                );
            }
            return row_outcome_report(
                dataset_id,
                rule_id,
                false,
                saw_rows,
                saw_skip,
                rule.sensitivity,
            );
        }
    };

    let mut collector = match FindingCollector::new(
        dataset_id,
        &rule.message,
        &resolved_names,
        outputs,
        None,
        budget,
    ) {
        Ok(collector) => collector,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
        }
    };
    if let Some(outcomes) = batch_outcomes.as_deref_mut() {
        outcomes.resize(target_batches.len(), (false, false));
    }
    let result = crate::check::engine::evaluate_table_with_references(
        bound.plan(),
        scan_batches,
        scan_metadata,
        references,
        budget,
        &mut |context, tags| {
            if let Some(outcomes) = batch_outcomes.as_deref_mut() {
                let outcome = &mut outcomes[context.batch_ordinal];
                outcome.0 = true;
                let mut tags = tags.inspect(|tag| {
                    outcome.1 |= matches!(tag, Ok(crate::core::outcome::RowOutcome::Skip));
                });
                collector.on_span(context, &mut tags)
            } else {
                collector.on_span(context, tags)
            }
        },
    );
    if let Err(failure) = result {
        return RuleReport::failure(
            dataset_id,
            rule_id,
            status_of(failure.error()),
            engine_diagnostic(&failure),
        );
    }
    let report = record_report(rule_id.clone(), dataset_id, collector);
    if rule.sensitivity != Sensitivity::Group {
        return report;
    }
    if report.outcome == Some(CheckOutcome::Fail)
        && let Some((status, diagnostic)) = group_key_error
    {
        return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
    }
    let Some(group_keys) = group_keys else {
        return report;
    };
    let (key_names, key_indices): (Vec<String>, Vec<usize>) = group_keys.into_iter().unzip();
    let fail =
        |status, diagnostic| RuleReport::failure(dataset_id, rule_id.clone(), status, diagnostic);
    crate::rule::report::group_findings::regroup(
        report,
        target_batches,
        &key_names,
        &key_indices,
        budget,
        &fail,
    )
}
