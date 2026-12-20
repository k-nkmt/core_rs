//! `Sensitivity: Group` evaluation: the ordinary record scan runs
//! unchanged, then every failing row's `Grouping_Variables` cells
//! collect the row's finding under its typed key — one finding per
//! distinct key, contributors in original failing-row order.

use std::collections::HashMap;
use std::mem::size_of;
use std::sync::Arc;

use arrow_array::RecordBatch;
use arrow_schema::DataType;

use crate::check::engine;
use crate::check::table_checks::{Cell, cell_at, checked_add, checked_mul, map_bytes};
use crate::core::budget::Budget;
use crate::core::name::expand_name;
use crate::rule::{
    ExecutionStatus, Findings, NamedOutputValue, OWNED_OVERHEAD, OutputValue, RecordFinding,
    RuleDiagnostic, RuleReport, VariableFinding, grow_vec, output_len, output_value, status_of,
};

/// One `Grouping_Variables` key's finding: the typed key values in
/// declaration order and the failing rows that produced them, each
/// carrying its own `Output Variables` values. A grouping over a
/// schema-level projection — the `Global Value Check with Variable
/// Metadata` summary — has no physical rows; it carries its failed
/// variables as `variable_contributors` instead.
pub struct GroupFinding {
    key: Vec<NamedOutputValue>,
    pub(in crate::rule) contributors: Vec<RecordFinding>,
    variable_contributors: Vec<VariableFinding>,
}

impl GroupFinding {
    /// The grouping key values in `Grouping_Variables` declaration
    /// order — `Null` for a missing cell, distinct from an empty
    /// text key.
    pub fn key(&self) -> &[NamedOutputValue] {
        &self.key
    }

    /// The failing rows sharing this key, in original row order —
    /// empty for a schema-projection group, which reports variable
    /// contributors instead.
    pub fn contributors(&self) -> &[RecordFinding] {
        &self.contributors
    }

    /// The failed variables under this key for a schema-projection
    /// group — empty for an ordinary row grouping.
    pub fn variable_contributors(&self) -> &[VariableFinding] {
        &self.variable_contributors
    }

    /// `Outcome.Message` — shared by every contributor; a group
    /// never holds zero contributors.
    pub fn message(&self) -> &str {
        match self.contributors.first() {
            Some(contributor) => contributor.message(),
            None => self.variable_contributors[0].message(),
        }
    }
}

/// Resolves the declared `Grouping_Variables` names to the target's
/// column indices: `--NAME` expands against the dataset domain, an
/// absent column is omitted when another grouping column is present.
/// No available grouping column, a wrongly typed column, or two
/// names resolving to one column reports `incomplete`. Returns
/// `(resolved name, column index)` in declaration order — the typed
/// key cells are read with [`cell_at`], which accepts
/// `Utf8`/`LargeUtf8`/`Int64`/`Float32`/`Float64`/supported
/// `Decimal128`, treats `NaN` as missing like
/// the table-key readers, and keeps `""` distinct from `null`.
pub(crate) fn bind_key_columns(
    metadata: &engine::TableMetadata,
    domain: Option<&str>,
    grouping: &[String],
) -> Result<Vec<(String, usize)>, (ExecutionStatus, RuleDiagnostic)> {
    let mut keys = Vec::with_capacity(grouping.len());
    let mut seen = std::collections::HashSet::new();
    let mut first_missing = None;
    for name in grouping {
        let diagnostic = |code: &'static str, message: String| {
            (
                ExecutionStatus::Incomplete,
                RuleDiagnostic {
                    code,
                    message,
                    path: Some("Grouping_Variables".to_string()),
                    line: None,
                    column: None,
                },
            )
        };
        let resolved = expand_name(name.clone(), domain).map_err(|name| {
            diagnostic(
                "missing_attribute",
                format!(
                    "grouping variable {name:?} uses the `--` domain prefix but the \
                     dataset carries no domain attribute"
                ),
            )
        })?;
        if !seen.insert(resolved.clone()) {
            return Err(diagnostic(
                "invalid_definition",
                format!("grouping variable {name:?} resolves to duplicate column {resolved:?}"),
            ));
        }
        let Some(&index) = metadata.name_to_index.get(&resolved) else {
            first_missing.get_or_insert_with(|| {
                diagnostic(
                    "missing_attribute",
                    format!("grouping variable {resolved:?} is not present in the dataset"),
                )
            });
            continue;
        };
        let data_type = &metadata.field_types[index];
        if !matches!(
            data_type,
            DataType::Utf8
                | DataType::LargeUtf8
                | DataType::Int64
                | DataType::Float32
                | DataType::Float64
        ) && !crate::core::decimal::supported_decimal128(data_type)
        {
            return Err(diagnostic(
                "evaluation_error",
                format!("grouping variable {resolved:?} declares unsupported type {data_type}"),
            ));
        }
        keys.push((resolved, index));
    }
    if keys.is_empty()
        && let Some(error) = first_missing
    {
        return Err(error);
    }
    Ok(keys)
}

/// Regroups a finished `Record`-finding report: each distinct key
/// tuple — read from the contributor rows' own batch cells — takes
/// one [`GroupFinding`], first seen in failing-row order. The moved
/// findings keep their result reservation on the report; a
/// non-succeeded or finding-free report passes through with the
/// group shape it already carries.
pub(crate) fn regroup(
    mut report: RuleReport,
    batches: &[RecordBatch],
    key_names: &[String],
    key_indices: &[usize],
    budget: &Budget,
    fail: &dyn Fn(ExecutionStatus, RuleDiagnostic) -> RuleReport,
) -> RuleReport {
    if report.status != ExecutionStatus::Succeeded {
        return report;
    }
    let findings = match std::mem::replace(&mut report.findings, Findings::Group(Vec::new())) {
        Findings::Record(findings) => findings,
        _ => return report,
    };
    if findings.is_empty() {
        return report;
    }
    let permit = report
        .result_permit
        .as_mut()
        .expect("a report with findings holds its reservation");

    // The scratch probe holds `key_indices` cells; every genuinely
    // new key then grows the reservation by its owned cells plus a
    // conservative one-entry map estimate.
    let mut working = match checked_mul(key_indices.len(), size_of::<Cell>())
        .and_then(|bytes| budget.reserve_working(bytes))
    {
        Ok(permit) => permit,
        Err(error) => return fail(status_of(&error), (&error).into()),
    };
    let new_key_bytes =
        match checked_mul(key_indices.len(), size_of::<Cell>()).and_then(|key_row| {
            checked_mul(2, map_bytes::<Vec<Cell>, usize>(1)?)
                .and_then(|map| checked_add(key_row, map))
        }) {
            Ok(bytes) => bytes,
            Err(error) => return fail(status_of(&error), (&error).into()),
        };

    let mut groups: Vec<GroupFinding> = Vec::new();
    let mut lookup: HashMap<Vec<Cell>, usize> = HashMap::new();
    let mut scratch: Vec<Cell> = Vec::with_capacity(key_indices.len());
    for finding in findings {
        let origin = finding.origin();
        let batch = &batches[origin.batch_ordinal];
        scratch.clear();
        for &index in key_indices {
            match cell_at(batch.column(index).as_ref(), origin.row_in_batch, false) {
                Ok(cell) => scratch.push(cell),
                Err(error) => return fail(status_of(&error), (&error).into()),
            }
        }
        let index = match lookup.get(scratch.as_slice()) {
            Some(&index) => index,
            None => {
                // Charge the new key's slots, names, and text
                // payload before the owned copies land; a `Missing`
                // grouping cell normalizes `NaN` and `null` alike to
                // `Null` for the projected key.
                let bytes = match key_indices.iter().enumerate().try_fold(
                    0usize,
                    |total, (position, &index)| {
                        let payload = if scratch[position] == Cell::Missing {
                            0
                        } else {
                            output_len(batch.column(index).as_ref(), origin.row_in_batch)
                                + OWNED_OVERHEAD
                        };
                        total
                            .checked_add(payload)
                            .and_then(|t| t.checked_add(size_of::<NamedOutputValue>()))
                            .and_then(|t| t.checked_add(key_names[position].len() + OWNED_OVERHEAD))
                    },
                ) {
                    Some(bytes) => bytes,
                    None => {
                        let error = crate::check::table_checks::capacity();
                        return fail(status_of(&error), (&error).into());
                    }
                };
                if let Err(error) = permit.grow(bytes) {
                    return fail(status_of(&error), (&error).into());
                }
                let mut key = Vec::with_capacity(key_names.len());
                for (position, &index) in key_indices.iter().enumerate() {
                    let value = if scratch[position] == Cell::Missing {
                        OutputValue::Null
                    } else {
                        match output_value(batch.column(index).as_ref(), origin.row_in_batch) {
                            Ok(value) => value,
                            Err(error) => {
                                return fail(status_of(&error), (&error).into());
                            }
                        }
                    };
                    key.push(NamedOutputValue {
                        name: Arc::from(key_names[position].as_str()),
                        value,
                    });
                }
                if let Err(error) = grow_vec(&mut groups, permit) {
                    return fail(status_of(&error), (&error).into());
                }
                if let Err(error) = working.grow(new_key_bytes) {
                    return fail(status_of(&error), (&error).into());
                }
                if lookup.try_reserve(1).is_err() {
                    let error = crate::check::table_checks::capacity();
                    return fail(status_of(&error), (&error).into());
                }
                let index = groups.len();
                lookup.insert(scratch.clone(), index);
                groups.push(GroupFinding {
                    key,
                    contributors: Vec::new(),
                    variable_contributors: Vec::new(),
                });
                index
            }
        };
        let group = &mut groups[index];
        if let Err(error) = grow_vec(&mut group.contributors, permit) {
            return fail(status_of(&error), (&error).into());
        }
        group.contributors.push(finding);
    }
    if let Findings::Group(stored) = &mut report.findings {
        *stored = groups;
    } else {
        unreachable!("the report's findings were replaced above")
    }
    report
}

/// Regroups a joined `Record`-finding report whose grouping keys were
/// resolved in the joined row space. `key_sources` carries
/// `(is_right, source column index)` for each key. Left keys read the
/// contributor's own left row; right keys read its matched right row,
/// with a left-join miss projecting a missing key cell. The grouping
/// fold itself is identical to [`regroup`].
#[allow(clippy::too_many_arguments)]
pub(crate) fn regroup_matched(
    mut report: RuleReport,
    left_batches: &[RecordBatch],
    right_batches: &[RecordBatch],
    key_names: &[String],
    key_sources: &[(bool, usize)],
    budget: &Budget,
    fail: &dyn Fn(ExecutionStatus, RuleDiagnostic) -> RuleReport,
) -> RuleReport {
    if report.status != ExecutionStatus::Succeeded {
        return report;
    }
    let findings = match std::mem::replace(&mut report.findings, Findings::Group(Vec::new())) {
        Findings::Record(findings) => findings,
        _ => return report,
    };
    if findings.is_empty() {
        return report;
    }
    let permit = report
        .result_permit
        .as_mut()
        .expect("a report with findings holds its reservation");

    let mut working = match checked_mul(key_sources.len(), size_of::<Cell>())
        .and_then(|bytes| budget.reserve_working(bytes))
    {
        Ok(permit) => permit,
        Err(error) => return fail(status_of(&error), (&error).into()),
    };
    let new_key_bytes =
        match checked_mul(key_sources.len(), size_of::<Cell>()).and_then(|key_row| {
            checked_mul(2, map_bytes::<Vec<Cell>, usize>(1)?)
                .and_then(|map| checked_add(key_row, map))
        }) {
            Ok(bytes) => bytes,
            Err(error) => return fail(status_of(&error), (&error).into()),
        };

    let mut groups: Vec<GroupFinding> = Vec::new();
    let mut lookup: HashMap<Vec<Cell>, usize> = HashMap::new();
    let mut scratch: Vec<Cell> = Vec::with_capacity(key_sources.len());
    for finding in findings {
        let origin = finding.origin();
        let mut sources: Vec<Option<(&dyn arrow_array::Array, usize)>> =
            Vec::with_capacity(key_sources.len());
        scratch.clear();
        for &(is_right, index) in key_sources {
            let source = if is_right {
                finding.matched_origin().map(|(_, right)| {
                    (
                        right_batches[right.batch_ordinal].column(index).as_ref(),
                        right.row_in_batch,
                    )
                })
            } else {
                Some((
                    left_batches[origin.batch_ordinal].column(index).as_ref(),
                    origin.row_in_batch,
                ))
            };
            match source {
                Some((array, row)) => match cell_at(array, row, false) {
                    Ok(cell) => {
                        scratch.push(cell);
                        sources.push(Some((array, row)));
                    }
                    Err(error) => return fail(status_of(&error), (&error).into()),
                },
                None => {
                    scratch.push(Cell::Missing);
                    sources.push(None);
                }
            }
        }
        let index = match lookup.get(scratch.as_slice()) {
            Some(&index) => index,
            None => {
                let bytes =
                    match key_sources
                        .iter()
                        .enumerate()
                        .try_fold(0usize, |total, (position, _)| {
                            let payload = if scratch[position] == Cell::Missing {
                                0
                            } else {
                                let (array, row) = sources[position]
                                    .expect("a present joined grouping cell keeps its source");
                                output_len(array, row) + OWNED_OVERHEAD
                            };
                            total
                                .checked_add(payload)
                                .and_then(|t| t.checked_add(size_of::<NamedOutputValue>()))
                                .and_then(|t| {
                                    t.checked_add(key_names[position].len() + OWNED_OVERHEAD)
                                })
                        }) {
                        Some(bytes) => bytes,
                        None => {
                            let error = crate::check::table_checks::capacity();
                            return fail(status_of(&error), (&error).into());
                        }
                    };
                if let Err(error) = permit.grow(bytes) {
                    return fail(status_of(&error), (&error).into());
                }
                let mut key = Vec::with_capacity(key_names.len());
                for (position, _) in key_sources.iter().enumerate() {
                    let value = if scratch[position] == Cell::Missing {
                        OutputValue::Null
                    } else {
                        let (array, row) = sources[position]
                            .expect("a present joined grouping cell keeps its source");
                        match output_value(array, row) {
                            Ok(value) => value,
                            Err(error) => {
                                return fail(status_of(&error), (&error).into());
                            }
                        }
                    };
                    key.push(NamedOutputValue {
                        name: Arc::from(key_names[position].as_str()),
                        value,
                    });
                }
                if let Err(error) = grow_vec(&mut groups, permit) {
                    return fail(status_of(&error), (&error).into());
                }
                if let Err(error) = working.grow(new_key_bytes) {
                    return fail(status_of(&error), (&error).into());
                }
                if lookup.try_reserve(1).is_err() {
                    let error = crate::check::table_checks::capacity();
                    return fail(status_of(&error), (&error).into());
                }
                let index = groups.len();
                lookup.insert(scratch.clone(), index);
                groups.push(GroupFinding {
                    key,
                    contributors: Vec::new(),
                    variable_contributors: Vec::new(),
                });
                index
            }
        };
        let group = &mut groups[index];
        if let Err(error) = grow_vec(&mut group.contributors, permit) {
            return fail(status_of(&error), (&error).into());
        }
        group.contributors.push(finding);
    }
    if let Findings::Group(stored) = &mut report.findings {
        *stored = groups;
    } else {
        unreachable!("the report's findings were replaced above")
    }
    report
}

/// Rekeys a `Global Value Check with Variable Metadata` report:
/// each `VariableFinding` becomes one `GroupFinding` whose authored
/// `Grouping_Variables` key resolves `variable_name` from the
/// finding's name and `dataset_name`/`filter_by_dataset` from the
/// projected text constants (`filter_by_dataset` carries the
/// `DatasetEntry` id, separating same-named sources), with the
/// finding itself as the group's sole variable contributor. A
/// non-succeeded or finding-free report passes through with the
/// group shape it already carries.
pub(crate) fn group_variable_lengths(
    mut report: RuleReport,
    grouping: &[String],
    dataset_name: &str,
    fail: &dyn Fn(ExecutionStatus, RuleDiagnostic) -> RuleReport,
) -> RuleReport {
    if report.status != ExecutionStatus::Succeeded {
        return report;
    }
    let findings = match std::mem::replace(&mut report.findings, Findings::Group(Vec::new())) {
        Findings::Variable(findings) => findings,
        _ => return report,
    };
    if findings.is_empty() {
        return report;
    }
    let permit = report
        .result_permit
        .as_mut()
        .expect("a report with findings holds its reservation");
    let cell_len = |finding: &VariableFinding, name: &str| match name {
        "variable_name" => finding.variable_name().len(),
        "dataset_name" => dataset_name.len(),
        "filter_by_dataset" => finding.dataset_id().len(),
        other => unreachable!("the global grouping admits only validated names, got {other:?}"),
    };
    // The group slots, each key cell's owned name and text payload,
    // and the contributor vector's slot charge before allocating.
    let mut bytes = match checked_mul(findings.len(), size_of::<GroupFinding>()) {
        Ok(bytes) => bytes,
        Err(error) => return fail(status_of(&error), (&error).into()),
    };
    for finding in &findings {
        for name in grouping {
            bytes = match checked_add(
                bytes,
                size_of::<NamedOutputValue>()
                    + name.len()
                    + OWNED_OVERHEAD
                    + cell_len(finding, name)
                    + OWNED_OVERHEAD,
            ) {
                Ok(bytes) => bytes,
                Err(error) => return fail(status_of(&error), (&error).into()),
            };
        }
        bytes = match checked_add(bytes, size_of::<VariableFinding>()) {
            Ok(bytes) => bytes,
            Err(error) => return fail(status_of(&error), (&error).into()),
        };
    }
    if let Err(error) = permit.grow(bytes) {
        return fail(status_of(&error), (&error).into());
    }
    let cell = |finding: &VariableFinding, name: &str| -> String {
        match name {
            "variable_name" => finding.variable_name().to_string(),
            "dataset_name" => dataset_name.to_string(),
            "filter_by_dataset" => finding.dataset_id().to_string(),
            other => {
                unreachable!("the global grouping admits only validated names, got {other:?}")
            }
        }
    };
    let mut groups = Vec::with_capacity(findings.len());
    for finding in findings {
        let key = grouping
            .iter()
            .map(|name| NamedOutputValue {
                name: Arc::from(name.as_str()),
                value: OutputValue::Text(cell(&finding, name)),
            })
            .collect();
        groups.push(GroupFinding {
            key,
            contributors: Vec::new(),
            variable_contributors: vec![finding],
        });
    }
    if let Findings::Group(stored) = &mut report.findings {
        *stored = groups;
    } else {
        unreachable!("the report's findings were replaced above")
    }
    report
}

/// Regroups a `Value Check with Variable Metadata` Group report:
/// the submitted-cell scan already sorted its record
/// findings row-major, so folding them under their scanned
/// `variable_name` yields one `GroupFinding` per failed variable in
/// first-failing-row order — schema order breaking ties on a shared
/// row. The findings stay ordinary row contributors carrying their
/// real origins; the key is the single authored
/// `variable_name` text cell. A non-succeeded or finding-free
/// report passes through with the group shape it already carries.
pub(crate) fn regroup_variable_cells(
    mut report: RuleReport,
    budget: &Budget,
    fail: &dyn Fn(ExecutionStatus, RuleDiagnostic) -> RuleReport,
) -> RuleReport {
    if report.status != ExecutionStatus::Succeeded {
        return report;
    }
    let findings = match std::mem::replace(&mut report.findings, Findings::Group(Vec::new())) {
        Findings::Record(findings) => findings,
        other => {
            report.findings = other;
            return report;
        }
    };
    if findings.is_empty() {
        return report;
    }
    let permit = report
        .result_permit
        .as_mut()
        .expect("a report with findings holds its reservation");
    let mut working = match budget.reserve_working(0) {
        Ok(permit) => permit,
        Err(error) => return fail(status_of(&error), (&error).into()),
    };
    let mut groups: Vec<GroupFinding> = Vec::new();
    let mut lookup: HashMap<Arc<str>, usize> = HashMap::new();
    for finding in findings {
        let name = finding
            .variable_name_arc()
            .expect("submitted-cell findings carry the variable name");
        let index = match lookup.get(name.as_ref() as &str) {
            Some(&index) => index,
            None => {
                // Charge the new group's slots, its key cell's
                // owned name and text payload, and a scratch map
                // slot before the owned copies land.
                let bytes = match checked_add(
                    size_of::<GroupFinding>()
                        + size_of::<NamedOutputValue>()
                        + "variable_name".len()
                        + name.len()
                        + 2 * OWNED_OVERHEAD,
                    size_of::<Vec<NamedOutputValue>>() + size_of::<Vec<RecordFinding>>(),
                ) {
                    Ok(bytes) => bytes,
                    Err(error) => return fail(status_of(&error), (&error).into()),
                };
                if let Err(error) = permit.grow(bytes) {
                    return fail(status_of(&error), (&error).into());
                }
                if let Err(error) =
                    crate::check::table_checks::reserve_map_insert(&mut lookup, &mut working)
                {
                    return fail(status_of(&error), (&error).into());
                }
                let index = groups.len();
                lookup.insert(Arc::clone(&name), index);
                groups.push(GroupFinding {
                    key: vec![NamedOutputValue {
                        name: Arc::from("variable_name"),
                        value: OutputValue::Text(name.to_string()),
                    }],
                    contributors: Vec::new(),
                    variable_contributors: Vec::new(),
                });
                index
            }
        };
        let group = &mut groups[index];
        if let Err(error) = grow_vec(&mut group.contributors, permit) {
            return fail(status_of(&error), (&error).into());
        }
        group.contributors.push(finding);
    }
    if let Findings::Group(stored) = &mut report.findings {
        *stored = groups;
    } else {
        unreachable!("the report's findings were replaced above")
    }
    report
}
