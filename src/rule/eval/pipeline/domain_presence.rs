use super::*;

/// Converts the inventory-presence subset of a typed check tree into
/// the independently tested three-valued `DomainCondition` evaluator.
/// Anything outside domain existence leaves and Boolean scalar `$id`
/// equality remains an explicit implementation gap rather than being
/// reinterpreted as a table-column check.
pub(super) fn domain_condition_from_typed(
    check: &TypedCheck,
    signatures: &HashMap<&str, Signature>,
) -> Option<crate::check::domain_presence::DomainCondition> {
    fn walk(
        check: &TypedCheck,
        signatures: &HashMap<&str, Signature>,
        memo: &mut HashMap<(u8, *const ()), Option<crate::check::domain_presence::DomainCondition>>,
    ) -> Option<crate::check::domain_presence::DomainCondition> {
        if let Some(result) = memo.get(&check.node_key()) {
            return result.clone();
        }
        let result = match check {
            TypedCheck::All(children) => children
                .iter()
                .map(|child| walk(child, signatures, memo))
                .collect::<Option<Vec<_>>>()
                .map(crate::check::domain_presence::DomainCondition::all),
            TypedCheck::Any(children) => children
                .iter()
                .map(|child| walk(child, signatures, memo))
                .collect::<Option<Vec<_>>>()
                .map(crate::check::domain_presence::DomainCondition::any),
            TypedCheck::Not(child) => walk(child, signatures, memo)
                .map(crate::check::domain_presence::DomainCondition::not),
            TypedCheck::Presence { name, operator } => {
                let NameRef::Column(domain) = name else {
                    memo.insert(check.node_key(), None);
                    return None;
                };
                match operator {
                    crate::check::presence::PresenceOperator::Exists => Some(
                        crate::check::domain_presence::DomainCondition::exists(domain),
                    ),
                    crate::check::presence::PresenceOperator::NotExists => Some(
                        crate::check::domain_presence::DomainCondition::not_exists(domain),
                    ),
                    _ => None,
                }
            }
            TypedCheck::Comparison(leaf) => {
                if leaf.operator != crate::check::comparison::Operator::EqualTo
                    || leaf.conversion.is_some()
                {
                    memo.insert(check.node_key(), None);
                    return None;
                }
                let NameRef::Operation(id) = &leaf.name else {
                    memo.insert(check.node_key(), None);
                    return None;
                };
                let boolean_scalar = matches!(
                    signatures.get(id.as_str()),
                    Some(Signature {
                        grain: Grain::Scalar,
                        value: ValueType::Boolean,
                        ..
                    })
                );
                if !boolean_scalar {
                    memo.insert(check.node_key(), None);
                    return None;
                }
                let expected = match &leaf.operand {
                    ComparisonOperand::Boolean(value) => *value,
                    ComparisonOperand::Text(text) if text == "True" => true,
                    ComparisonOperand::Text(text) if text == "False" => false,
                    _ => {
                        memo.insert(check.node_key(), None);
                        return None;
                    }
                };
                Some(crate::check::domain_presence::DomainCondition::operation_equals(id, expected))
            }
            _ => None,
        };
        memo.insert(check.node_key(), result.clone());
        result
    }
    walk(check, signatures, &mut HashMap::new())
}

/// Whether the operation implementation reads rows or the target
/// table's batch schema. Domain Presence is metadata-only, so these
/// stay an explicit unsupported implementation gap until their
/// inventory-schema semantics are designed; metadata/reference-only
/// operations evaluate without any table fetch.
pub(super) fn domain_presence_operation_reads_table(kind: &OperationKind) -> bool {
    kind.requirements().reads_any_table
}

/// The inventory dataset a Domain Presence operation output came
/// from. Only `variable_exists` carries a source dataset; other
/// metadata scalars carry no source.
pub(super) fn domain_presence_operation_source<'a>(
    operation: &crate::rule::ir::TypedOperation,
    target_entry: &crate::DatasetEntry<'a>,
    inventory: &crate::core::dataset::Inventory<'a>,
) -> Option<&'a str> {
    let OperationKind::VariableExists { domain, .. } = &operation.kind else {
        return None;
    };
    match domain {
        None => Some(target_entry.id()),
        Some(domain) => match inventory.by_domain(domain) {
            crate::core::dataset::Resolution::Unique(entry) => Some(entry.id()),
            _ => None,
        },
    }
}

/// Evaluates one in-scope target of a `Domain Presence Check`. The
/// condition reads only inventory metadata and metadata-only operation
/// results, so no target or source table is ever fetched. Outputs are
/// projected only after the violation is certain: `$id` names carry
/// typed scalar operation values while bare names are domain codes
/// resolving to submission file names (or null for an absent domain).
pub(super) fn evaluate_domain_presence_target<'a>(
    rule: &TypedRule,
    target_entry: &crate::DatasetEntry<'a>,
    inventory: &crate::core::dataset::Inventory<'a>,
    references: &crate::reference::define_xml::ReferenceData,
    budget: &Budget,
) -> RuleReport {
    let dataset_id = target_entry.id();
    let rule_id = rule.id.clone();
    let unsupported = |message: String, path: Option<String>| {
        RuleReport::failure(
            dataset_id,
            rule_id.clone(),
            ExecutionStatus::Unsupported,
            RuleDiagnostic {
                code: "unsupported",
                message,
                path,
                line: None,
                column: None,
            },
        )
    };
    if !rule.matches.is_empty() {
        return unsupported(
            "the typed pipeline does not implement Domain Presence with Match Datasets yet"
                .to_string(),
            Some("Match Datasets".to_string()),
        );
    }
    // The inventory projection is a single-row record space — one
    // row, one column per domain — so `Sensitivity: Record` reports
    // the one applicable record finding while `Sensitivity: Dataset`
    // folds the same verdict into the dataset finding.
    if !matches!(rule.sensitivity, Sensitivity::Dataset | Sensitivity::Record) {
        return unsupported(
            format!(
                "the typed pipeline does not implement Domain Presence at Sensitivity {:?} yet",
                rule.sensitivity
            ),
            Some("Sensitivity".to_string()),
        );
    }
    for operation in &rule.operations {
        if domain_presence_operation_reads_table(&operation.kind) {
            return unsupported(
                "Domain Presence evaluation does not implement table-reading operations yet"
                    .to_string(),
                Some(operation.path.clone()),
            );
        }
    }

    if let Some((status, diagnostic)) = preflight_target_operations(
        &rule.operations,
        *target_entry,
        inventory.entries(),
        references,
        budget,
        false,
    ) {
        return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
    }

    let target_batches: &[RecordBatch] = &[];
    let source_tables = HashMap::new();
    let results = match evaluate_operations(
        &rule.operations,
        target_batches,
        &source_tables,
        inventory.entries(),
        target_entry,
        references,
        budget,
    ) {
        Ok(results) => results,
        Err(error) => {
            let (status, diagnostic) = operation_failure(error);
            return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
        }
    };

    let signatures: HashMap<&str, Signature> = rule
        .operations
        .iter()
        .map(|operation| (operation.id.as_str(), operation.signature()))
        .collect();
    let Some(condition) = domain_condition_from_typed(&rule.check, &signatures) else {
        return unsupported(
            "the typed pipeline does not implement this Domain Presence check shape yet"
                .to_string(),
            Some("Check".to_string()),
        );
    };

    // Only the Boolean result of `DomainCondition::holds` participates
    // in the verdict; the source id is projected separately below.
    let operation_references = rule.check.operation_references();
    let mut booleans = HashMap::new();
    for operation in &rule.operations {
        if !operation_references
            .iter()
            .any(|id| *id == operation.id.as_str())
        {
            continue;
        }
        let boolean_scalar = matches!(
            operation.signature(),
            Signature {
                grain: Grain::Scalar,
                value: ValueType::Boolean,
                ..
            }
        );
        if !boolean_scalar {
            continue;
        }
        let value = match results.get(&operation.id) {
            Some(EvaluatedOperation::Scalar(scalar)) => match scalar.value() {
                crate::OutputValue::Boolean(value) => Some(*value),
                crate::OutputValue::Null => None,
                _ => {
                    let error = EvaluationError::Backend {
                        reason: format!(
                            "Boolean operation {:?} did not evaluate to a Boolean",
                            operation.id
                        ),
                    };
                    let (status, diagnostic) = failure_diagnostic(&error);
                    return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
                }
            },
            _ => {
                let error = EvaluationError::Backend {
                    reason: format!(
                        "Boolean operation {:?} did not produce a scalar result",
                        operation.id
                    ),
                };
                let (status, diagnostic) = failure_diagnostic(&error);
                return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
            }
        };
        booleans.insert(operation.id.clone(), (value, ""));
    }

    let empty_findings = || match rule.sensitivity {
        Sensitivity::Dataset => crate::rule::Findings::Dataset(None),
        _ => crate::rule::Findings::Record(Vec::new()),
    };
    match condition.holds(inventory, &booleans) {
        Some(false) => {
            return RuleReport {
                rule_metadata: crate::RuleMetadata::default(),
                rule_id,
                dataset_id: dataset_id.to_string(),
                status: ExecutionStatus::Succeeded,
                outcome: Some(crate::CheckOutcome::Pass),
                diagnostic: None,
                findings: empty_findings(),
                result_permit: None,
                matched_dataset_id: None,
            };
        }
        Some(true) => {}
        None => {
            return RuleReport::failure(
                dataset_id,
                rule_id,
                ExecutionStatus::Incomplete,
                RuleDiagnostic {
                    code: "unknown_domain",
                    message: "a submitted dataset entry does not declare its domain, so the Domain Presence condition cannot be decided".to_string(),
                    path: Some("Check".to_string()),
                    line: None,
                    column: None,
                },
            );
        }
    }

    // The finding is certain. Project outputs lazily now: `$id` names
    // carry scalar operation values and bare names resolve as domain
    // codes through the inventory. Nothing owned is allocated until
    // the result reservation below succeeds.
    enum PendingValue<'a, 'r> {
        Scalar(&'r crate::OutputValue),
        File(&'a str),
        Missing,
    }
    let pending_bytes = rule
        .output_variables
        .len()
        .checked_mul(size_of::<(
            PendingValue<'static, 'static>,
            Option<&'static str>,
            &'static str,
        )>())
        .unwrap_or(usize::MAX);
    let _working = match budget.reserve_working(pending_bytes) {
        Ok(permit) => permit,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
        }
    };
    let invalid_output = |message: String| {
        RuleReport::failure(
            dataset_id,
            rule_id.clone(),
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
    let mut pending = Vec::with_capacity(rule.output_variables.len());
    for (index, name) in rule.output_variables.iter().enumerate() {
        if name.starts_with('$') {
            let Some(result) = results.get(name) else {
                return invalid_output(format!(
                    "output variable {name:?} is not a defined operation"
                ));
            };
            let EvaluatedOperation::Scalar(scalar) = result else {
                return invalid_output(format!(
                    "output variable {name:?} cannot project as a Domain Presence scalar value"
                ));
            };
            let source = rule
                .operations
                .iter()
                .find(|operation| operation.id == *name)
                .and_then(|operation| {
                    domain_presence_operation_source(operation, target_entry, inventory)
                });
            pending.push((PendingValue::Scalar(scalar.value()), source, name.as_str()));
            continue;
        }
        let output = match crate::check::domain_presence::project_output(name, index, inventory) {
            Ok(output) => output,
            Err(error) => {
                let (index, code) = match &error {
                    crate::check::domain_presence::ProjectionError::UnknownDomain {
                        index, ..
                    } => (*index, "unknown_domain"),
                    crate::check::domain_presence::ProjectionError::Ambiguous { index, .. } => {
                        (*index, "unresolved_reference")
                    }
                    crate::check::domain_presence::ProjectionError::MissingFileName {
                        index,
                        ..
                    } => (*index, "missing_attribute"),
                };
                return RuleReport::failure(
                    dataset_id,
                    rule_id,
                    ExecutionStatus::Incomplete,
                    RuleDiagnostic {
                        code,
                        message: error.to_string(),
                        path: Some(format!("Outcome.Output Variables[{index}]")),
                        line: None,
                        column: None,
                    },
                );
            }
        };
        let (value, source) = match output.file {
            Some(file) => (PendingValue::File(file.file_name), Some(file.dataset_id)),
            None => (PendingValue::Missing, None),
        };
        pending.push((value, source, output.name));
    }

    let capacity = || EvaluationError::CapacityExceeded {
        resource: crate::core::error::CapacityResource::ResultSet,
        needed: usize::MAX,
        limit: usize::MAX,
    };
    if rule.sensitivity == Sensitivity::Record {
        // The inventory projection is a single-row record space, so
        // the holding condition yields exactly one record finding on
        // its only row. The same pending outputs fold into the
        // finding's values in declaration order; the per-value source
        // dataset the `Dataset` shape carries has no channel on a
        // record finding. The reservation mirrors the dataset fold:
        // every owned byte is accounted before the first allocation.
        let mut bytes = dataset_id.len()
            + rule.message.len()
            + 2 * crate::rule::OWNED_OVERHEAD
            + size_of::<crate::rule::RecordFinding>()
            + size_of::<crate::core::budget::ResultPermit>();
        for (value, _source, name) in &pending {
            let mut value_bytes = size_of::<crate::rule::NamedOutputValue>()
                + name.len()
                + crate::rule::OWNED_OVERHEAD;
            let payload = match value {
                PendingValue::Scalar(value) => scalar_payload_bytes(value),
                PendingValue::File(text) => text.len(),
                PendingValue::Missing => 0,
            };
            if payload > 0 {
                value_bytes += payload + crate::rule::OWNED_OVERHEAD;
            }
            let Some(total) = bytes.checked_add(value_bytes) else {
                let error = capacity();
                let (status, diagnostic) = failure_diagnostic(&error);
                return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
            };
            bytes = total;
        }
        let permit = match budget.reserve_result_owned(bytes) {
            Ok(permit) => permit,
            Err(error) => {
                let (status, diagnostic) = failure_diagnostic(&error);
                return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
            }
        };
        let mut outputs = Vec::with_capacity(pending.len());
        for (value, _source, name) in pending {
            let value = match value {
                PendingValue::Scalar(value) => clone_scalar_output(value),
                PendingValue::File(text) => crate::OutputValue::Text(text.to_string()),
                PendingValue::Missing => crate::OutputValue::Null,
            };
            outputs.push((Arc::from(name), value));
        }
        let finding = crate::rule::report::define_presence::domain_presence_record_finding(
            Arc::from(dataset_id),
            Arc::from(rule.message.as_str()),
            outputs,
        );
        return RuleReport {
            rule_metadata: crate::RuleMetadata::default(),
            rule_id,
            dataset_id: dataset_id.to_string(),
            status: ExecutionStatus::Succeeded,
            outcome: Some(crate::CheckOutcome::Fail),
            diagnostic: None,
            findings: crate::rule::Findings::Record(vec![finding]),
            result_permit: Some(permit),
            matched_dataset_id: None,
        };
    }
    let mut bytes = dataset_id.len()
        + rule.message.len()
        + 2 * crate::rule::OWNED_OVERHEAD
        + size_of::<crate::rule::DatasetFinding>()
        + size_of::<crate::core::budget::ResultPermit>();
    for (value, source, name) in &pending {
        let mut value_bytes =
            size_of::<crate::rule::DatasetScalarValue>() + name.len() + crate::rule::OWNED_OVERHEAD;
        let payload = match value {
            PendingValue::Scalar(value) => scalar_payload_bytes(value),
            PendingValue::File(text) => text.len(),
            PendingValue::Missing => 0,
        };
        if payload > 0 {
            value_bytes += payload + crate::rule::OWNED_OVERHEAD;
        }
        if let Some(source) = source {
            value_bytes += source.len() + crate::rule::OWNED_OVERHEAD;
        }
        let Some(total) = bytes.checked_add(value_bytes) else {
            let error = capacity();
            let (status, diagnostic) = failure_diagnostic(&error);
            return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
        };
        bytes = total;
    }
    let permit = match budget.reserve_result_owned(bytes) {
        Ok(permit) => permit,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return RuleReport::failure(dataset_id, rule_id, status, diagnostic);
        }
    };

    let mut scalar_values = Vec::with_capacity(pending.len());
    for (value, source, name) in pending {
        let value = match value {
            PendingValue::Scalar(value) => clone_scalar_output(value),
            PendingValue::File(text) => crate::OutputValue::Text(text.to_string()),
            PendingValue::Missing => crate::OutputValue::Null,
        };
        scalar_values.push(crate::rule::DatasetScalarValue {
            name: Arc::from(name),
            value,
            source_dataset_id: source.map(Arc::from),
        });
    }
    RuleReport {
        rule_metadata: crate::RuleMetadata::default(),
        rule_id,
        dataset_id: dataset_id.to_string(),
        status: ExecutionStatus::Succeeded,
        outcome: Some(crate::CheckOutcome::Fail),
        diagnostic: None,
        findings: crate::rule::Findings::Dataset(Some(crate::rule::DatasetFinding {
            dataset_id: Arc::from(dataset_id),
            message: Arc::from(rule.message.as_str()),
            failing_rows: Vec::new(),
            matched_rows: Vec::new(),
            values: Vec::new(),
            scalar_values,
            variable_findings: Vec::new(),
        })),
        result_permit: Some(permit),
        matched_dataset_id: None,
    }
}
