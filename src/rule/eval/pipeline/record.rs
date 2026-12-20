use super::*;

/// Whether a metadata check tree carries a leaf form the fixed
/// metadata projections do not adopt: table-wide, enumerated,
/// dictionary, row-list, collection, or operation-fed string leaves.
/// Ordinary row leaves — comparisons, presence, regex, date,
/// membership, and string predicates over columns — remain admissible.
/// Operation results bind by type and grain at those generic positions.
pub(super) fn metadata_unadopted_leaf(rule: &TypedRule) -> bool {
    rule.check.leaves().any(|leaf| match leaf {
        TypedCheck::StringCheck(leaf) => leaf.set_id().is_some() || leaf.grouped_set_id().is_some(),
        TypedCheck::TableCheck(_)
        | TypedCheck::Enumerated { .. }
        | TypedCheck::DictionaryCheck(_)
        | TypedCheck::MeddraVersion(_)
        | TypedCheck::RowList(_)
        | TypedCheck::MetadataCollection(_) => true,
        _ => false,
    })
}

pub(super) fn rewrite_submitted_variable_presence(check: &TypedCheck) -> TypedCheck {
    check.map_leaves(|leaf| {
        let TypedCheck::Presence { name, operator } = leaf else {
            return leaf.clone();
        };
        let rewrite = matches!(name, NameRef::Column(column) if column == "variable_name")
            && matches!(
                operator,
                crate::check::presence::PresenceOperator::Exists
                    | crate::check::presence::PresenceOperator::NotExists
            );
        if !rewrite {
            return leaf.clone();
        }
        TypedCheck::Comparison(ComparisonLeaf {
            operator: crate::check::comparison::Operator::EqualTo,
            name: NameRef::Column("__submitted_variable".to_string()),
            operand: ComparisonOperand::Boolean(matches!(
                operator,
                crate::check::presence::PresenceOperator::Exists
            )),
            conversion: None,
        })
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TableOutcomeSide {
    Left,
    Right,
}

/// One whole-table leaf rebound to an externally supplied outcome
/// column: the source-table form of the leaf plus the generated
/// column name the joined scan will carry.
pub(super) struct TableOutcomePlan {
    pub(super) column: String,
    pub(super) side: TableOutcomeSide,
    pub(super) check: crate::check::table_checks::WholeTableCheck,
}

/// The evaluated source-table outcomes behind one generated column.
pub(super) struct RebasedTableOutcome {
    column: String,
    side: TableOutcomeSide,
    outcomes: crate::check::table_checks::WholeTableOutcomes,
}

/// A scan batch carrying generated outcome columns. The permits are
/// declared after the batch so the batch drops before their working
/// reservations are released.
pub(super) struct OutcomeColumnBatch {
    batch: RecordBatch,
    _permits: Vec<WorkingPermit>,
}

impl OutcomeColumnBatch {
    pub(super) fn batch(&self) -> &RecordBatch {
        &self.batch
    }
}

pub(super) enum TableOutcomePreparationError {
    MissingDomain(String),
    MixedSources,
}

pub(super) fn collect_table_check_leaves<'a>(
    check: &'a TypedCheck,
    leaves: &mut Vec<&'a crate::check::table_checks::WholeTableCheck>,
) {
    for leaf in check.leaves() {
        if let TypedCheck::TableCheck(check) = leaf {
            leaves.push(check);
        }
    }
}

/// Generates an outcome column name that cannot be captured by a
/// joined source column or an operation projection. The `$` prefix is
/// deliberate — operation ids are the only other projected names that
/// use it, and they are checked explicitly.
pub(super) fn fresh_table_outcome_column(
    serial: &mut usize,
    columns: &crate::matching::JoinedColumns,
    rule: &TypedRule,
    used: &mut HashSet<String>,
) -> String {
    loop {
        let candidate = format!("$core_rs_table_outcome_{serial}");
        *serial += 1;
        if columns.metadata().name_to_index.contains_key(&candidate)
            || rule
                .operations
                .iter()
                .any(|operation| operation.id == candidate)
            || !used.insert(candidate.clone())
        {
            continue;
        }
        return candidate;
    }
}

/// Plans the source-table evaluation of every whole-table leaf in a
/// matched check. A leaf is adoptable only when every column the join
/// resolved for it comes from one original table; mixed leaves have no
/// defined whole-table input and are rejected rather than evaluated
/// over copied joined rows.
pub(super) fn prepare_table_outcome_plans(
    rule: &TypedRule,
    domain: Option<&str>,
    columns: &crate::matching::JoinedColumns,
    right_name: &str,
    right_meta: &crate::check::engine::TableMetadata,
) -> Result<(TableOutcomeColumns, Vec<TableOutcomePlan>), TableOutcomePreparationError> {
    let mut leaves = Vec::new();
    collect_table_check_leaves(&rule.check, &mut leaves);
    let mut outcome_columns = TableOutcomeColumns::new();
    let mut plans = Vec::with_capacity(leaves.len());
    if leaves.is_empty() {
        return Ok((outcome_columns, plans));
    }

    let prefix = format!("{right_name}.");
    let right_names: HashMap<usize, &str> = right_meta
        .name_to_index
        .iter()
        .map(|(name, index)| (*index, name.as_str()))
        .collect();
    let mut serial = 0usize;
    let mut used = HashSet::new();
    for leaf in leaves {
        // Expand exactly as the ordinary binder would, then classify
        // the joined projection's resolution of each physical name.
        let mut expanded = leaf.clone();
        expanded
            .map_names(|name| crate::core::name::expand_name(name, domain))
            .map_err(TableOutcomePreparationError::MissingDomain)?;
        let mut side = None;
        for name in expanded.column_names() {
            let this = if let Some(&joined_index) = columns.metadata().name_to_index.get(name) {
                let (right, _) = columns.source_of(joined_index);
                if right {
                    TableOutcomeSide::Right
                } else {
                    TableOutcomeSide::Left
                }
            } else if name.starts_with(&prefix) {
                // A qualified reference denotes the right table even
                // when the column itself is missing; source binding
                // should report the stripped right-local name. If the
                // left table literally contains the qualified spelling
                // the projection lookup above has already resolved it
                // to the left, mirroring `JoinedColumns`.
                TableOutcomeSide::Right
            } else {
                // An unqualified name absent from both tables has no
                // side evidence; source binding reports it on the
                // default left side if the leaf requires it. Optional
                // populated-column filters may legitimately be absent.
                continue;
            };
            match side {
                None => side = Some(this),
                Some(previous) if previous == this => {}
                Some(_) => return Err(TableOutcomePreparationError::MixedSources),
            }
        }
        // With no resolvable column there is no evidence for either
        // side; binding on the left produces the same missing-column
        // diagnostic class without inventing a semantic.
        let side = side.unwrap_or(TableOutcomeSide::Left);

        // Rewrite the leaf into the selected source table's physical
        // namespace. Left-resolved fields already use the left column
        // name. Right-resolved fields use `source_of` so even a right
        // column literally containing a dot is not mistaken for the
        // match-name qualifier.
        let mut source_check = expanded;
        source_check
            .map_names(|name| {
                if side != TableOutcomeSide::Right {
                    return Ok(name);
                }
                if let Some(&joined_index) = columns.metadata().name_to_index.get(&name) {
                    let (is_right, source_index) = columns.source_of(joined_index);
                    if is_right {
                        return Ok(right_names
                            .get(&source_index)
                            .expect("source_of returns a right column index")
                            .to_string());
                    }
                }
                // A missing qualified right name is still a right-side
                // reference: strip the match qualifier before source
                // binding so the diagnostic names the source column.
                if let Some(remainder) = name.strip_prefix(&prefix) {
                    return Ok(remainder.to_string());
                }
                Ok(name)
            })
            .map_err(TableOutcomePreparationError::MissingDomain)?;

        let column = fresh_table_outcome_column(&mut serial, columns, rule, &mut used);
        outcome_columns.insert(leaf as *const _ as usize, column.clone());
        plans.push(TableOutcomePlan {
            column,
            side,
            check: source_check,
        });
    }
    Ok((outcome_columns, plans))
}

/// Binds and evaluates every planned whole-table leaf against its
/// original source table. Binding all leaves before evaluation keeps
/// every schema/type failure ahead of the first source scan.
pub(super) fn evaluate_table_outcome_plans<'a>(
    plans: Vec<TableOutcomePlan>,
    left_meta: &crate::check::engine::TableMetadata,
    right_meta: &crate::check::engine::TableMetadata,
    left_batches: &'a [RecordBatch],
    right_batches: &'a [RecordBatch],
    budget: &Budget,
) -> Result<Vec<RebasedTableOutcome>, EvaluationError> {
    let mut bound = Vec::with_capacity(plans.len());
    for plan in plans {
        let (metadata, batches) = match plan.side {
            TableOutcomeSide::Left => (left_meta, left_batches),
            TableOutcomeSide::Right => (right_meta, right_batches),
        };
        let check = plan
            .check
            .bind(&metadata.name_to_index, &metadata.field_types)?;
        bound.push((plan.column, plan.side, check, batches));
    }
    let mut rebased = Vec::with_capacity(bound.len());
    for (column, side, check, batches) in bound {
        rebased.push(RebasedTableOutcome {
            column,
            side,
            outcomes: check.evaluate(batches, budget)?,
        });
    }
    Ok(rebased)
}

/// Appends zero-row outcome columns for evaluator preflight. The
/// generated names and `Int64` types are the metadata contract; no
/// source outcome is needed because the batch has no rows.
pub(super) fn append_empty_table_outcome_columns(
    batch: &RecordBatch,
    plans: &[TableOutcomePlan],
    budget: &Budget,
) -> Result<OutcomeColumnBatch, EvaluationError> {
    let mut current = batch.clone();
    let mut permits = Vec::with_capacity(plans.len());
    for plan in plans {
        let (next, permit) =
            crate::matching::with_joined_int64(&current, &plan.column, budget, |_| Ok(()))?;
        current = next;
        permits.push(permit);
    }
    Ok(OutcomeColumnBatch {
        batch: current,
        _permits: permits,
    })
}

/// Appends every rebased whole-table outcome as an `Int64` code column
/// in joined-row order. `rows` are the matched pairs that produced
/// `batch`; a right-side leaf reads `row.right`, so an unmatched row of
/// a left join receives `Skip` through `take_source_outcome`.
pub(super) fn append_table_outcome_columns(
    batch: &RecordBatch,
    rows: &[crate::matching::MatchedRow],
    rebased: &[RebasedTableOutcome],
    budget: &Budget,
) -> Result<OutcomeColumnBatch, EvaluationError> {
    let mut current = batch.clone();
    let mut permits = Vec::with_capacity(rebased.len());
    for outcome in rebased {
        let (next, permit) =
            crate::matching::with_joined_int64(&current, &outcome.column, budget, |builder| {
                for row in rows {
                    let origin = match outcome.side {
                        TableOutcomeSide::Left => Some(row.left),
                        TableOutcomeSide::Right => row.right,
                    };
                    let code =
                        crate::matching::take_source_outcome(&outcome.outcomes, origin)?.code();
                    builder.append_value(code);
                }
                Ok(())
            })?;
        current = next;
        permits.push(permit);
    }
    Ok(OutcomeColumnBatch {
        batch: current,
        _permits: permits,
    })
}

/// The physical column one dynamic `RELREC` wildcard reference reads
/// on a counterpart: `RELREC.<placeholder><suffix>` substitutes only
/// the placeholder with the counterpart domain. Every other name is
/// untouched.
pub(super) fn substitute_relrec_wildcard(
    name: &str,
    placeholder: &str,
    domain: &str,
) -> Option<String> {
    let variable = name.strip_prefix("RELREC.")?;
    let suffix = variable.strip_prefix(placeholder)?;
    if suffix.is_empty() {
        return None;
    }
    Some(format!("RELREC.{domain}{suffix}"))
}

pub(super) fn rewrite_column_wildcard(name: &str, placeholder: &str, domain: &str) -> String {
    substitute_relrec_wildcard(name, placeholder, domain).unwrap_or_else(|| name.to_string())
}

pub(super) fn rewrite_name_ref_wildcard(
    name: &NameRef,
    placeholder: &str,
    domain: &str,
) -> NameRef {
    match name {
        NameRef::Column(name) => {
            NameRef::Column(rewrite_column_wildcard(name, placeholder, domain))
        }
        NameRef::Operation(id) => NameRef::Operation(id.clone()),
    }
}

/// Copies a check tree with the dynamic `RELREC` placeholder resolved
/// for one counterpart. The output variables keep their authored
/// wildcard spelling; only the evaluation tree is rewritten.
pub(super) fn rewrite_relrec_wildcard_check(
    check: &TypedCheck,
    placeholder: &str,
    domain: &str,
) -> TypedCheck {
    check.map_leaves(|leaf| match leaf {
        TypedCheck::Comparison(leaf) => TypedCheck::Comparison(ComparisonLeaf {
            operator: leaf.operator,
            name: rewrite_name_ref_wildcard(&leaf.name, placeholder, domain),
            operand: match &leaf.operand {
                ComparisonOperand::Column(name) => {
                    ComparisonOperand::Column(rewrite_column_wildcard(name, placeholder, domain))
                }
                operand => operand.clone(),
            },
            conversion: leaf.conversion,
        }),
        TypedCheck::Presence { name, operator } => TypedCheck::Presence {
            name: rewrite_name_ref_wildcard(name, placeholder, domain),
            operator: *operator,
        },
        TypedCheck::Membership {
            name,
            values,
            mode,
            literal,
        } => TypedCheck::Membership {
            name: rewrite_name_ref_wildcard(name, placeholder, domain),
            values: values.clone(),
            mode: *mode,
            literal: *literal,
        },
        TypedCheck::Regex {
            name,
            pattern,
            target,
            fails_on_match,
        } => TypedCheck::Regex {
            name: rewrite_name_ref_wildcard(name, placeholder, domain),
            pattern: pattern.clone(),
            target: *target,
            fails_on_match: *fails_on_match,
        },
        TypedCheck::StringCheck(leaf) => {
            let mut leaf = leaf.clone();
            leaf.map_names(|name| -> Result<String, String> {
                Ok(rewrite_column_wildcard(&name, placeholder, domain))
            })
            .expect("wildcard rewriting is infallible");
            TypedCheck::StringCheck(leaf)
        }
        TypedCheck::Date(leaf) => {
            let mut leaf = leaf.clone();
            leaf.map_names(|name| -> Result<String, String> {
                Ok(rewrite_column_wildcard(&name, placeholder, domain))
            })
            .expect("wildcard rewriting is infallible");
            TypedCheck::Date(leaf)
        }
        TypedCheck::DictionaryCheck(leaf) => {
            let mut leaf = leaf.clone();
            leaf.map_name(|name| -> Result<String, String> {
                Ok(rewrite_column_wildcard(&name, placeholder, domain))
            })
            .expect("wildcard rewriting is infallible");
            TypedCheck::DictionaryCheck(leaf)
        }
        TypedCheck::MeddraVersion(leaf) => {
            let mut leaf = leaf.clone();
            leaf.map_names(|name| -> Result<String, String> {
                Ok(rewrite_column_wildcard(&name, placeholder, domain))
            })
            .expect("wildcard rewriting is infallible");
            TypedCheck::MeddraVersion(leaf)
        }
        TypedCheck::TableCheck(leaf) => {
            let mut leaf = leaf.clone();
            leaf.map_names(|name| -> Result<String, String> {
                Ok(rewrite_column_wildcard(&name, placeholder, domain))
            })
            .expect("wildcard rewriting is infallible");
            TypedCheck::TableCheck(leaf)
        }
        TypedCheck::Enumerated { name, predicate } => TypedCheck::Enumerated {
            name: rewrite_column_wildcard(name, placeholder, domain),
            predicate: predicate.clone(),
        },
        TypedCheck::RowList(leaf) => TypedCheck::RowList(crate::rule::ir::RowListLeaf {
            id: leaf.id.clone(),
            mode: leaf.mode.clone(),
            name: leaf
                .name
                .as_ref()
                .map(|name| rewrite_column_wildcard(name, placeholder, domain)),
        }),
        TypedCheck::MetadataCollection(leaf) => TypedCheck::MetadataCollection(leaf.clone()),
        _ => leaf.clone(),
    })
}

pub(super) fn multi_relrec_skip_diagnostic(
    outcome: CheckOutcome,
    saw_rows: bool,
    target_batches: &[RecordBatch],
    spec: &crate::rule::ir::TypedMatch,
) -> Option<RuleDiagnostic> {
    (outcome == CheckOutcome::Skip).then(|| {
        if saw_rows || target_batches.iter().all(|batch| batch.num_rows() == 0) {
            crate::rule::skip_diagnostic(saw_rows)
        } else {
            RuleDiagnostic {
                code: "no_matched_rows",
                message: format!(
                    "the join produced no rows for match dataset {:?}",
                    spec.name
                ),
                path: Some(spec.path.clone()),
                line: None,
                column: None,
            }
        }
    })
}

/// Evaluates a dynamic RELREC target against each discovered counterpart
/// schema, then merges findings without losing origins.
#[allow(clippy::too_many_arguments)]
pub(super) fn evaluate_dynamic_relrec_target<'a, F, E>(
    rule: &TypedRule,
    spec: &crate::rule::ir::TypedMatch,
    target_entry: &crate::DatasetEntry<'a>,
    inventory: &crate::core::dataset::Inventory<'a>,
    sources: &[(String, String)],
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
    let incomplete = |code: &'static str, message: String, path: Option<String>| {
        fail(
            ExecutionStatus::Incomplete,
            RuleDiagnostic {
                code,
                message,
                path,
                line: None,
                column: None,
            },
        )
    };
    let Some(left_domain) = target_entry.domain().filter(|domain| !domain.is_empty()) else {
        return Ok(incomplete(
            "missing_attribute",
            "a RELREC match requires the target dataset's domain attribute".to_string(),
            Some(spec.path.clone()),
        ));
    };
    if cache.get(target_entry.id())?.is_none() {
        return Ok(incomplete(
            "missing_input",
            "the target dataset table was not provided".to_string(),
            None,
        ));
    }
    if let Err(error) = validate_table(
        cache
            .table(target_entry.id())
            .expect("the target table was fetched above"),
    ) {
        let (status, diagnostic) = failure_diagnostic(&error);
        return Ok(fail(status, diagnostic));
    }
    let rel_entry = match inventory.by_name(&spec.name) {
        crate::core::dataset::Resolution::Unique(entry) => entry,
        _ => {
            return Ok(incomplete(
                "unresolved_reference",
                format!(
                    "match name {:?} did not resolve to a unique inventory dataset",
                    spec.name
                ),
                Some(format!("{}.Name", spec.path)),
            ));
        }
    };
    if cache.get(rel_entry.id())?.is_none() {
        return Ok(incomplete(
            "missing_input",
            format!(
                "the match dataset {:?} table was not provided",
                rel_entry.id()
            ),
            Some(spec.path.clone()),
        ));
    }
    // Clone the batch handles before resolving/loading the dynamic
    // counterpart: the relation scan must not hold an immutable cache
    // borrow across those later mutable cache loads.
    let rel_batches = cache
        .table(rel_entry.id())
        .cloned()
        .expect("the relation table was fetched above");
    let rel_meta = match validate_table(&rel_batches) {
        Ok(meta) => meta,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return Ok(fail(status, diagnostic));
        }
    };
    let domains =
        match crate::matching::relrec_counterpart_domains(&rel_batches, &rel_meta, left_domain) {
            Ok(domains) => domains,
            Err(error) => {
                let (status, mut diagnostic) = failure_diagnostic(&error);
                diagnostic.path = Some(spec.path.clone());
                return Ok(fail(status, diagnostic));
            }
        };
    if domains.is_empty() {
        return Ok(RuleReport {
            rule_metadata: crate::RuleMetadata::default(),
            rule_id: rule.id.clone(),
            dataset_id: dataset_id.to_string(),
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
    }
    let mut counterparts = Vec::with_capacity(domains.len());
    for domain in &domains {
        let right_entry = match inventory.by_domain(domain) {
            crate::core::dataset::Resolution::Unique(entry) => entry,
            _ => {
                return Ok(incomplete(
                    "unresolved_reference",
                    format!(
                        "dynamic RELREC counterpart domain {domain:?} did not resolve to a unique inventory dataset"
                    ),
                    Some(format!("{}.Wildcard", spec.path)),
                ));
            }
        };
        counterparts.push((&**domain, right_entry));
    }
    counterparts.sort_by_key(|(_, entry)| {
        inventory
            .entries()
            .iter()
            .position(|candidate| candidate.id() == entry.id())
            .expect("a resolved counterpart belongs to the inventory")
    });
    for (_, right_entry) in &counterparts {
        if cache.get(right_entry.id())?.is_none() {
            return Ok(incomplete(
                "missing_input",
                format!(
                    "the match dataset {:?} table was not provided",
                    right_entry.id()
                ),
                Some(spec.path.clone()),
            ));
        }
    }
    for (_, source_id) in sources {
        if cache.get(source_id)?.is_none() {
            return Ok(incomplete(
                "missing_input",
                format!("the operation source dataset {source_id:?} table was not provided"),
                Some("Operations".to_string()),
            ));
        }
    }

    let placeholder = match spec.mode {
        crate::rule::ir::MatchMode::Relrec { ref wildcard } => match wildcard.as_deref() {
            Some("__") => "__",
            _ => "**",
        },
        _ => unreachable!("the dynamic RELREC dispatch selects only RELREC matches"),
    };
    let mut source_tables = HashMap::new();
    for (domain, source_id) in sources {
        if let Some(table) = cache.table(source_id) {
            source_tables.insert(domain.clone(), table.as_slice());
        }
    }
    let target_batches = cache
        .table(target_entry.id())
        .expect("the target table was fetched above");
    let evaluate_counterpart =
        |rule: &TypedRule, (domain, entry): (&str, crate::DatasetEntry<'a>)| {
            let mut rewritten = rule.clone();
            rewritten.check = rewrite_relrec_wildcard_check(&rule.check, placeholder, domain);
            evaluate_matched_target(
                &rewritten,
                spec,
                target_batches,
                &entry,
                cache
                    .table(entry.id())
                    .expect("the counterpart table was fetched above"),
                Some(&rel_batches),
                target_entry,
                &source_tables,
                inventory.entries(),
                references,
                budget,
                Some((placeholder, domain)),
                None,
            )
        };
    if counterparts.len() == 1 {
        return Ok(evaluate_counterpart(rule, counterparts[0]));
    }

    if rule.sensitivity == Sensitivity::Dataset {
        let side_bytes = counterparts
            .len()
            .checked_mul(size_of::<RuleReport>())
            .ok_or_else(crate::check::table_checks::capacity);
        let Ok(side_bytes) = side_bytes else {
            let error = crate::check::table_checks::capacity();
            let (status, diagnostic) = failure_diagnostic(&error);
            return Ok(fail(status, diagnostic));
        };
        let _sides_working = match budget.reserve_working(side_bytes) {
            Ok(permit) => permit,
            Err(error) => {
                let (status, diagnostic) = failure_diagnostic(&error);
                return Ok(fail(status, diagnostic));
            }
        };
        let mut sides = Vec::with_capacity(counterparts.len());
        let mut saw_rows = false;
        let mut saw_skip = false;
        for &side in &counterparts {
            let mut report = evaluate_counterpart(rule, side);
            if report.status != ExecutionStatus::Succeeded {
                report.matched_dataset_id = None;
                return Ok(report);
            }
            let skipped = report
                .diagnostic()
                .is_some_and(|diagnostic| diagnostic.code == "row_skipped");
            saw_skip |= skipped;
            saw_rows |= skipped
                || matches!(
                    report.outcome(),
                    Some(CheckOutcome::Pass | CheckOutcome::Fail)
                );
            if report.dataset_finding().is_some() {
                sides.push(report);
            }
        }
        let outcome = crate::rule::aggregate_outcome(!sides.is_empty(), saw_rows, saw_skip);
        let diagnostic = multi_relrec_skip_diagnostic(outcome, saw_rows, target_batches, spec);
        let (finding, result_permit) = if sides.is_empty() {
            (None, None)
        } else {
            match crate::rule::report::matched_relrec_dataset::merge_findings(
                dataset_id,
                target_entry.domain(),
                &rule.message,
                &rule.output_variables,
                &sides,
                budget,
            ) {
                Ok((finding, permit)) => (Some(finding), Some(permit)),
                Err((status, diagnostic)) => return Ok(fail(status, diagnostic)),
            }
        };
        return Ok(RuleReport {
            rule_metadata: crate::RuleMetadata::default(),
            rule_id,
            dataset_id: dataset_id.to_string(),
            status: ExecutionStatus::Succeeded,
            outcome: Some(outcome),
            diagnostic,
            result_permit,
            findings: crate::rule::Findings::Dataset(finding),
            matched_dataset_id: None,
        });
    }

    let mut group_key_error = None;
    let group_keys = if rule.sensitivity == Sensitivity::Group {
        let left_meta = match validate_table(target_batches) {
            Ok(meta) => meta,
            Err(error) => {
                let (status, diagnostic) = failure_diagnostic(&error);
                return Ok(fail(status, diagnostic));
            }
        };
        match crate::rule::report::group_findings::bind_key_columns(
            &left_meta,
            target_entry.domain(),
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
    let mut pair_rule = rule.clone();
    pair_rule.sensitivity = Sensitivity::Record;
    let mut permit = budget
        .reserve_result_owned(0)
        .expect("zero bytes always fit");
    let mut findings = Vec::new();
    let mut saw_rows = false;
    let mut saw_skip = false;
    for &(domain, right_entry) in &counterparts {
        let mut report = evaluate_counterpart(&pair_rule, (domain, right_entry));
        if report.status != ExecutionStatus::Succeeded {
            return Ok(report);
        }
        match report.outcome {
            Some(CheckOutcome::Pass | CheckOutcome::Fail) => saw_rows = true,
            Some(CheckOutcome::Skip)
                if report
                    .diagnostic
                    .as_ref()
                    .is_some_and(|d| d.code == "row_skipped") =>
            {
                saw_rows = true;
                saw_skip = true;
            }
            _ => (),
        }
        let crate::rule::Findings::Record(side_findings) = report.findings else {
            unreachable!("counterparts are evaluated at record sensitivity");
        };
        let side_capacity_bytes = side_findings.capacity() * size_of::<crate::RecordFinding>();
        if findings.is_empty() {
            findings = side_findings;
            if let Some(side_permit) = report.result_permit.take() {
                permit.absorb(side_permit, 0);
            }
            continue;
        }
        for finding in side_findings {
            if let Err(error) = crate::rule::grow_vec(&mut findings, &mut permit) {
                let (status, diagnostic) = failure_diagnostic(&error);
                return Ok(fail(status, diagnostic));
            }
            findings.push(finding);
        }
        if let Some(side_permit) = report.result_permit.take() {
            permit.absorb(side_permit, side_capacity_bytes);
        }
    }
    let counterpart_order: HashMap<_, _> = counterparts
        .iter()
        .enumerate()
        .map(|(index, (_, entry))| (entry.id(), index))
        .collect();
    let finding_order = |finding: &crate::RecordFinding| {
        let (right_id, origin) = finding
            .matched_origin()
            .expect("RELREC emits paired findings");
        let side = counterpart_order[right_id];
        (finding.origin().global_row, side, origin.global_row)
    };
    findings.sort_unstable_by_key(finding_order);
    let outcome = crate::rule::aggregate_outcome(!findings.is_empty(), saw_rows, saw_skip);
    let diagnostic = multi_relrec_skip_diagnostic(outcome, saw_rows, target_batches, spec);
    let report = RuleReport {
        rule_metadata: crate::RuleMetadata::default(),
        rule_id: rule_id.clone(),
        dataset_id: dataset_id.to_string(),
        status: ExecutionStatus::Succeeded,
        outcome: Some(outcome),
        diagnostic,
        result_permit: (!findings.is_empty()).then_some(permit),
        findings: crate::rule::Findings::Record(findings),
        matched_dataset_id: None,
    };
    if report.outcome == Some(CheckOutcome::Fail)
        && let Some((status, diagnostic)) = group_key_error
    {
        return Ok(fail(status, diagnostic));
    }
    Ok(if let Some(keys) = group_keys {
        let (names, indices): (Vec<_>, Vec<_>) = keys.into_iter().unzip();
        crate::rule::report::group_findings::regroup(
            report,
            target_batches,
            &names,
            &indices,
            budget,
            &fail,
        )
    } else {
        report
    })
}

/// The consumed columns a completely unsubmitted SUPP pivot proves
/// absent: with no supplemental table there are zero declared
/// qualifiers, so every consumed name outside the parent schema is
/// definitively absent rather than an unknown input column.
pub(super) fn missing_supp_absent_empty(
    rule: &TypedRule,
    spec: &crate::rule::ir::TypedMatch,
    target_batches: &[RecordBatch],
    target_entry: &crate::DatasetEntry<'_>,
) -> Result<HashSet<String>, RuleReport> {
    let fail = |status: ExecutionStatus, diagnostic: RuleDiagnostic| {
        RuleReport::failure(target_entry.id(), rule.id.clone(), status, diagnostic)
    };
    let incomplete = |code: &'static str, message: String| {
        fail(
            ExecutionStatus::Incomplete,
            RuleDiagnostic {
                code,
                message,
                path: Some(spec.path.clone()),
                line: None,
                column: None,
            },
        )
    };
    let metadata = match validate_table(target_batches) {
        Ok(metadata) => metadata,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return Err(fail(status, diagnostic));
        }
    };
    let domain = target_entry
        .domain()
        .expect("the missing-SUPP preflight requires a target domain");
    let mut names = Vec::new();
    typed_check_column_names(&rule.check, &mut names);
    names.extend(
        rule.output_variables
            .iter()
            .filter(|name| !name.starts_with('$'))
            .cloned(),
    );
    let mut absent = HashSet::new();
    for name in names {
        let expanded = match crate::core::name::expand_name(name, Some(domain)) {
            Ok(expanded) => expanded,
            Err(name) => {
                return Err(incomplete(
                    "missing_attribute",
                    format!(
                        "column operand {name:?} uses the `--` domain prefix but the \
                         dataset carries no domain attribute"
                    ),
                ));
            }
        };
        if !metadata.name_to_index.contains_key(&expanded) {
            absent.insert(expanded);
        }
    }
    Ok(absent)
}

/// The `SUPP<domain>` `Match Datasets` pivot: a left-preserving
/// qualifier augmentation, not a row-pair join. Consumed qualifier
/// names the supplemental rows declare project as nullable `Utf8`
/// columns appended to the parent batches; consumed names no
/// qualifier row declares are definitively absent — their emptiness
/// is a fact, not an unknown. Row coordinates never change, so the
/// scan, sensitivity fold, and output projection are exactly the
/// unmatched pipeline's over the augmented table.
#[allow(clippy::too_many_arguments)]
pub(super) fn evaluate_supp_target<'a>(
    rule: &TypedRule,
    spec: &crate::rule::ir::TypedMatch,
    target_batches: &'a [RecordBatch],
    right_entry: &crate::DatasetEntry<'a>,
    right_batches: &'a [RecordBatch],
    target_entry: &crate::DatasetEntry<'a>,
    source_tables: &HashMap<String, &'a [RecordBatch]>,
    entries: &[crate::DatasetEntry<'a>],
    references: &crate::reference::define_xml::ReferenceData,
    budget: &Budget,
) -> RuleReport {
    let dataset_id = target_entry.id();
    let rule_id = rule.id.clone();
    let fail = |status: ExecutionStatus, diagnostic: RuleDiagnostic| {
        RuleReport::failure(dataset_id, rule_id.clone(), status, diagnostic)
    };
    let incomplete = |code: &'static str, message: String| {
        fail(
            ExecutionStatus::Incomplete,
            RuleDiagnostic {
                code,
                message,
                path: Some(spec.path.clone()),
                line: None,
                column: None,
            },
        )
    };

    let domain = target_entry
        .domain()
        .expect("SUPP identity preflight requires a target domain");
    let right_id = right_entry.id();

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
    let supp = match crate::matching::Supplemental::bind(
        &left_meta,
        domain,
        right_batches,
        &right_meta,
        budget,
    ) {
        Ok(supp) => supp,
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
    };

    // Every column the check or the outputs consume, expanded against
    // the target domain: a name that is both a parent column and a
    // declared qualifier is ambiguous; a consumed name that is
    // neither projects nothing — it is definitively absent.
    let mut names = Vec::new();
    typed_check_column_names(&rule.check, &mut names);
    names.extend(
        rule.output_variables
            .iter()
            .filter(|name| !name.starts_with('$'))
            .cloned(),
    );
    let mut series_permit = match budget.reserve_working(0) {
        Ok(permit) => permit,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return fail(status, diagnostic);
        }
    };
    for leaf in rule.check.leaves() {
        let TypedCheck::Enumerated { name, .. } = leaf else {
            continue;
        };
        let base = crate::core::name::expand_name(name.clone(), Some(domain))
            .expect("SUPP identity preflight requires a target domain");
        let mut members = Vec::new();
        for member in supp.names().filter(|name| {
            crate::check::enumerated_columns::EnumeratedCheck::suffix(&base, name).is_some()
        }) {
            if let Err(error) = series_permit.grow(member.len() + size_of::<String>() * 4) {
                let (status, diagnostic) = failure_diagnostic(&error);
                return fail(status, diagnostic);
            }
            members.push(member);
        }
        members.sort_unstable();
        names.extend(members.into_iter().map(str::to_owned));
    }
    let mut qualifiers: Vec<String> = Vec::new();
    let mut absent_empty: HashSet<String> = HashSet::new();
    let mut seen: HashSet<String> = HashSet::new();
    for name in names {
        let expanded = match crate::core::name::expand_name(name, Some(domain)) {
            Ok(expanded) => expanded,
            Err(name) => {
                return incomplete(
                    "missing_attribute",
                    format!(
                        "column operand {name:?} uses the `--` domain prefix but the \
                         dataset carries no domain attribute"
                    ),
                );
            }
        };
        if !seen.insert(expanded.clone()) {
            continue;
        }
        let in_parent = left_meta.name_to_index.contains_key(&expanded);
        if in_parent && supp.contains(&expanded) {
            let error = EvaluationError::AmbiguousColumn {
                name: expanded.clone(),
            };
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
        if !in_parent {
            if supp.contains(&expanded) {
                qualifiers.push(expanded);
            } else {
                absent_empty.insert(expanded);
            }
        }
    }

    // The augmented schema appends one nullable Utf8 field per
    // consumed declared qualifier. Parent column `Arc`s share with
    // the source batches; only the projected qualifier columns
    // allocate row data.
    let parent_schema = target_batches[0].schema();
    let capacity = || EvaluationError::CapacityExceeded {
        resource: crate::core::error::CapacityResource::WorkingSet,
        needed: usize::MAX,
        limit: usize::MAX,
    };
    let schema_bytes = qualifiers
        .iter()
        .try_fold(size_of::<arrow_schema::Schema>(), |bytes, name| {
            bytes.checked_add(
                size_of::<arrow_schema::FieldRef>()
                    + size_of::<arrow_schema::Field>()
                    + name.len() * 2
                    + 64,
            )
        })
        .ok_or_else(capacity);
    let schema_bytes = match schema_bytes {
        Ok(bytes) => bytes,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return fail(status, diagnostic);
        }
    };
    let schema_permit = match budget.reserve_working(schema_bytes) {
        Ok(permit) => permit,
        Err(error) => {
            let (status, diagnostic) = failure_diagnostic(&error);
            return fail(status, diagnostic);
        }
    };
    let mut fields: Vec<arrow_schema::FieldRef> =
        Vec::with_capacity(parent_schema.fields().len() + qualifiers.len());
    fields.extend(parent_schema.fields().iter().cloned());
    for name in &qualifiers {
        fields.push(Arc::new(arrow_schema::Field::new(
            name,
            DataType::Utf8,
            true,
        )));
    }
    let augmented_schema = Arc::new(arrow_schema::Schema::new(fields));

    let mut augmented: Vec<RecordBatch> = Vec::with_capacity(target_batches.len());
    let mut permits: Vec<WorkingPermit> = Vec::with_capacity(target_batches.len() + 1);
    permits.push(schema_permit);
    for batch in target_batches {
        let vec_bytes = match (batch.num_columns() + qualifiers.len() * 2)
            .checked_mul(size_of::<ArrayRef>() + size_of::<WorkingPermit>())
        {
            Some(bytes) => bytes,
            None => {
                let (status, diagnostic) = failure_diagnostic(&capacity());
                return fail(status, diagnostic);
            }
        };
        match budget.reserve_working(vec_bytes) {
            Ok(permit) => permits.push(permit),
            Err(error) => {
                let (status, diagnostic) = failure_diagnostic(&error);
                return fail(status, diagnostic);
            }
        }
        let mut columns: Vec<ArrayRef> = Vec::with_capacity(batch.num_columns() + qualifiers.len());
        columns.extend(batch.columns().iter().cloned());
        for name in &qualifiers {
            match supp.project_column(batch, name, budget) {
                Ok((column, permit)) => {
                    permits.push(permit);
                    columns.push(column);
                }
                Err(crate::matching::SuppValueError::Ambiguous) => {
                    return incomplete(
                        "ambiguous_supp_value",
                        format!("conflicting qualifier values in match dataset {right_id:?}"),
                    );
                }
                Err(crate::matching::SuppValueError::Evaluation(error)) => {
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
        }
        match RecordBatch::try_new(augmented_schema.clone(), columns) {
            Ok(batch) => augmented.push(batch),
            Err(error) => {
                return fail(
                    ExecutionStatus::Error,
                    RuleDiagnostic {
                        code: "evaluation_error",
                        message: format!("projected SUPP batch: {error}"),
                        path: None,
                        line: None,
                        column: None,
                    },
                );
            }
        }
    }

    let mut report = evaluate_target_with_absent_empty(
        rule,
        Some(&augmented),
        target_entry,
        source_tables,
        entries,
        references,
        budget,
        Some(&absent_empty),
        None,
    );
    // Findings report parent coordinates and the report carries the
    // pivot dataset id. `permits` drops at the end of the function —
    // after the scan above has finished with the projected columns.
    report.matched_dataset_id = Some(Arc::from(right_id));
    report
}

/// The `Child` match driver: the target itself carries
/// `RDOMAIN`/`IDVAR`/`IDVARVAL`, and each fully populated reference
/// compares against the same-study/subject rows of the parent the
/// `RDOMAIN` cell names. The per-row mismatch feeds a virtual Boolean
/// column appended to every batch — a column-augmentation model like
/// the SUPP pivot, so the shared unmatched target evaluation scans
/// the projected table unchanged. Parent tables resolve from the
/// target rows themselves, so the driver sequences its cache access:
/// scan the target, drop the borrow, load parents, then hold only
/// immutable borrows.
#[allow(clippy::too_many_arguments)]
pub(super) fn evaluate_child_target<'a, F, E>(
    rule: &TypedRule,
    spec: &crate::rule::ir::TypedMatch,
    entry: &crate::DatasetEntry<'a>,
    inventory: &crate::core::dataset::Inventory<'a>,
    sources: &[(&str, crate::DatasetEntry<'a>, &str)],
    references: &crate::reference::define_xml::ReferenceData,
    budget: &Budget,
    cache: &mut crate::rule::TableCache<F>,
) -> Result<RuleReport, E>
where
    F: FnMut(&str) -> Result<Option<Vec<RecordBatch>>, E>,
{
    use crate::matching::child;
    use crate::matching::child::CHILD_MISMATCH_COLUMN;

    let dataset_id = entry.id();
    let rule_id = rule.id.clone();
    let fail = |status: ExecutionStatus, diagnostic: RuleDiagnostic| {
        RuleReport::failure(dataset_id, rule_id.clone(), status, diagnostic)
    };
    let incomplete = |code: &'static str, message: String| {
        fail(
            ExecutionStatus::Incomplete,
            RuleDiagnostic {
                code,
                message,
                path: Some(spec.path.clone()),
                line: None,
                column: None,
            },
        )
    };
    let crate::rule::ir::MatchMode::Child { names } = &spec.mode else {
        unreachable!("evaluate_child_target runs only for a Child match spec");
    };

    // Declared order picks the first spec the target's own attributes
    // make applicable; a spec the entry's metadata cannot decide is
    // undecidable, not skipped.
    let mut undecidable = None;
    let mut applicable = false;
    for name in names {
        match child::spec_applies(name, *entry) {
            Some(true) => {
                applicable = true;
                break;
            }
            Some(false) => {}
            None => undecidable = undecidable.or(Some(name.as_str())),
        }
    }
    if !applicable {
        if let Some(name) = undecidable {
            return Ok(incomplete(
                "missing_attribute",
                format!(
                    "child match {name:?} cannot decide applicability without the target \
                     dataset's kind and domain attributes"
                ),
            ));
        }
        return Ok(RuleReport {
            rule_metadata: crate::RuleMetadata::default(),
            rule_id: rule.id.clone(),
            dataset_id: dataset_id.to_string(),
            status: ExecutionStatus::Succeeded,
            outcome: Some(CheckOutcome::Skip),
            diagnostic: Some(RuleDiagnostic {
                code: "no_matching_child_spec",
                message: format!("no child match spec applies to dataset {dataset_id:?}"),
                path: Some(spec.path.clone()),
                line: None,
                column: None,
            }),
            findings: crate::rule::Findings::Record(Vec::new()),
            result_permit: None,
            matched_dataset_id: None,
        });
    }

    if cache.get(dataset_id)?.is_none() {
        return Ok(incomplete(
            "missing_input",
            "the target dataset table was not provided".to_string(),
        ));
    }
    for (_, source_entry, path) in sources {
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

    // One scoped immutable borrow validates the target schema and
    // scans the referenced `(RDOMAIN, IDVAR)` pairs — owned strings,
    // since the parent loads below take `cache` mutably.
    let mut permit = match budget.reserve_working(0) {
        Ok(permit) => permit,
        Err(error) => return Ok(fail(crate::rule::status_of(&error), (&error).into())),
    };
    let target_id = entry.id().to_string();
    let (child_columns, rdomains, idvar_pairs) = {
        let left = cache.table(&target_id).expect("the target was loaded");
        let left_meta = match validate_table(left) {
            Ok(metadata) => metadata,
            Err(error) => return Ok(fail(ExecutionStatus::Error, (&error).into())),
        };
        let column = |name: &str| {
            left_meta.name_to_index.get(name).copied().ok_or_else(|| {
                EvaluationError::UnknownColumn {
                    name: name.to_string(),
                }
            })
        };
        let child_columns = match [
            column("STUDYID"),
            column("USUBJID"),
            column("RDOMAIN"),
            column("IDVAR"),
            column("IDVARVAL"),
        ]
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        {
            Ok(columns) => columns,
            Err(error) => {
                return Ok(fail(
                    crate::rule::status_of(&error),
                    RuleDiagnostic {
                        path: Some(spec.path.clone()),
                        ..(&error).into()
                    },
                ));
            }
        };
        for &index in &child_columns {
            let data_type = &left_meta.field_types[index];
            if !matches!(data_type, DataType::Utf8 | DataType::LargeUtf8) {
                let error = EvaluationError::UnsupportedType {
                    data_type: data_type.clone(),
                };
                return Ok(fail(
                    crate::rule::status_of(&error),
                    RuleDiagnostic {
                        path: Some(spec.path.clone()),
                        ..(&error).into()
                    },
                ));
            }
        }
        match child::needed_references(
            left,
            child_columns[2],
            child_columns[3],
            child_columns[4],
            &mut permit,
        ) {
            Ok((rdomains, idvar_pairs)) => (child_columns, rdomains, idvar_pairs),
            Err(error) => {
                return Ok(fail(
                    crate::rule::status_of(&error),
                    RuleDiagnostic {
                        path: Some(spec.path.clone()),
                        ..(&error).into()
                    },
                ));
            }
        }
    };
    let [study_col, subject_col, rdomain_col, idvar_col, idvarval_col] =
        child_columns[..].try_into().expect("five child columns");

    // Each used `RDOMAIN` binds the first declared parent in inventory
    // order — an undeclared domain binds nothing and its rows never
    // mismatch; a declared-but-unloaded parent is a missing input.
    let mut parent_refs: Vec<(String, crate::DatasetEntry<'_>)> = Vec::new();
    for rdomain in &rdomains {
        let parent_entry = inventory
            .entries()
            .iter()
            .copied()
            .find(|candidate| child::parent_candidate(*candidate, rdomain, &target_id));
        let Some(parent_entry) = parent_entry else {
            continue;
        };
        if cache.get(parent_entry.id())?.is_none() {
            return Ok(incomplete(
                "missing_input",
                format!("the referenced domain {rdomain:?} parent table was not provided"),
            ));
        }
        parent_refs.push((rdomain.clone(), parent_entry));
    }

    // Every load is complete: only immutable borrows follow.
    let mut parents = Vec::new();
    let mut parent_slots: HashMap<String, usize> = HashMap::new();
    for (rdomain, parent_entry) in &parent_refs {
        let batches = cache
            .table(parent_entry.id())
            .expect("the parent was loaded");
        let parent_meta = match validate_table(batches) {
            Ok(metadata) => metadata,
            Err(error) => return Ok(fail(ExecutionStatus::Error, (&error).into())),
        };
        // An explicitly supplied parent schema pledges the loaded
        // table's ordered field list.
        if let Some(pledged) = parent_entry.schema()
            && !crate::check::engine::declared_schema_matches(batches[0].schema().as_ref(), pledged)
        {
            return Ok(fail(
                ExecutionStatus::Error,
                RuleDiagnostic {
                    code: "metadata_mismatch",
                    message: "the referenced parent table's field list does not match the \
                              submitted schema"
                        .to_string(),
                    path: Some(spec.path.clone()),
                    line: None,
                    column: None,
                },
            ));
        }
        let idvars_needed: HashSet<&str> = idvar_pairs
            .iter()
            .filter(|(pair_rdomain, _)| pair_rdomain == rdomain)
            .map(|(_, idvar)| idvar.as_str())
            .collect();
        let parent = match child::bind_parent(batches, &parent_meta, &idvars_needed, &mut permit) {
            Ok(parent) => parent,
            Err(error) => {
                return Ok(fail(
                    crate::rule::status_of(&error),
                    RuleDiagnostic {
                        path: Some(spec.path.clone()),
                        ..(&error).into()
                    },
                ));
            }
        };
        parent_slots.insert(rdomain.clone(), parents.len());
        parents.push(parent);
    }

    // The projected schema appends the virtual Boolean mismatch
    // column — a raw source field carrying its name is a collision.
    let left = cache.table(&target_id).expect("the target was loaded");
    if left
        .first()
        .map(|batch| {
            batch
                .schema()
                .fields()
                .iter()
                .any(|field| field.name() == CHILD_MISMATCH_COLUMN)
        })
        .unwrap_or(false)
    {
        let error = EvaluationError::AmbiguousColumn {
            name: CHILD_MISMATCH_COLUMN.to_string(),
        };
        return Ok(fail(
            crate::rule::status_of(&error),
            RuleDiagnostic {
                path: Some(spec.path.clone()),
                ..(&error).into()
            },
        ));
    }

    // Each batch projects in place: shared column `Arc`s plus the
    // per-row Boolean mismatch column.
    let mut projected_batches = Vec::with_capacity(left.len());
    for batch in left.iter() {
        let rows = batch.num_rows();
        let mut builder = arrow_array::builder::BooleanBuilder::with_capacity(rows);
        for row in 0..rows {
            let mismatch = match child::child_mismatch(
                (
                    &**batch.column(rdomain_col),
                    &**batch.column(idvar_col),
                    &**batch.column(idvarval_col),
                    &**batch.column(study_col),
                    &**batch.column(subject_col),
                ),
                row,
                &parents,
                &parent_slots,
            ) {
                Ok(mismatch) => mismatch,
                Err(error) => {
                    return Ok(fail(
                        crate::rule::status_of(&error),
                        RuleDiagnostic {
                            path: Some(spec.path.clone()),
                            ..(&error).into()
                        },
                    ));
                }
            };
            builder.append_value(mismatch);
        }
        let mut columns: Vec<ArrayRef> = Vec::with_capacity(batch.num_columns() + 1);
        columns.extend(batch.columns().iter().cloned());
        columns.push(Arc::new(builder.finish()));
        let mut fields: Vec<arrow_schema::FieldRef> = Vec::with_capacity(batch.num_columns() + 1);
        fields.extend(batch.schema().fields().iter().cloned());
        fields.push(Arc::new(arrow_schema::Field::new(
            CHILD_MISMATCH_COLUMN,
            DataType::Boolean,
            true,
        )));
        let projected_schema = Arc::new(arrow_schema::Schema::new(fields));
        match RecordBatch::try_new(projected_schema, columns) {
            Ok(projected) => projected_batches.push(projected),
            Err(error) => {
                return Ok(fail(
                    ExecutionStatus::Error,
                    (&EvaluationError::Backend {
                        reason: format!("projected child batch: {error}"),
                    })
                        .into(),
                ));
            }
        }
    }

    let mut source_tables = HashMap::new();
    for (domain, source_entry, _) in sources {
        if let Some(table) = cache.table(source_entry.id()) {
            source_tables.insert((*domain).to_string(), table.as_slice());
        }
    }
    Ok(evaluate_target(
        rule,
        &projected_batches,
        entry,
        &source_tables,
        inventory.entries(),
        references,
        budget,
    ))
}
