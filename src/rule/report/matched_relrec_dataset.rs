//! Combination of per-counterpart RELREC Dataset findings.
//!
//! Each counterpart is still evaluated by the ordinary single-side
//! matched-Dataset path. This module only merges their already
//! projected findings, preserving which input supplied every pair,
//! contribution, and guarded missing-column sentinel.

use crate::core::budget::{Budget, ResultPermit};
use crate::core::error::{CapacityResource, EvaluationError};
use crate::core::origin::RowOrigin;
use crate::rule::ExecutionStatus;
use crate::rule::{
    DatasetContributor, DatasetFinding, DatasetOutputValue, DatasetScalarValue, MatchedDatasetRow,
    OWNED_OVERHEAD, OutputValue, ProjectionResult, RuleDiagnostic, RuleReport, clone_scalar_output,
    escape_into, escaped_len, grow_vec, projection_error, scalar_payload_bytes,
};
use std::mem::size_of;
use std::sync::Arc;

fn capacity_error(resource: CapacityResource) -> EvaluationError {
    EvaluationError::CapacityExceeded {
        resource,
        needed: usize::MAX,
        limit: usize::MAX,
    }
}

fn grow_result(permit: &mut ResultPermit, bytes: usize) -> ProjectionResult<()> {
    permit.grow(bytes).map_err(|error| projection_error(&error))
}

fn invalid_output(message: String) -> (ExecutionStatus, RuleDiagnostic) {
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
}

/// Merges failed per-counterpart Dataset findings into one target-level
/// finding. `sides` is already in inventory order and contains only
/// succeeded reports with a Dataset finding.
pub(crate) fn merge_findings(
    dataset_id: &str,
    domain: Option<&str>,
    message: &str,
    authored_outputs: &[String],
    sides: &[RuleReport],
    budget: &Budget,
) -> ProjectionResult<(DatasetFinding, ResultPermit)> {
    let working_capacity = || projection_error(&capacity_error(CapacityResource::WorkingSet));
    let result_capacity = || projection_error(&capacity_error(CapacityResource::ResultSet));
    let pair_count = sides.iter().try_fold(0usize, |total, side| {
        total.checked_add(
            side.dataset_finding()
                .expect("the caller passes only reports with findings")
                .matched_rows()
                .len(),
        )
    });
    let Some(pair_count) = pair_count else {
        return Err(working_capacity());
    };
    let scratch = pair_count
        .checked_mul(size_of::<(usize, MatchedDatasetRow)>())
        .and_then(|bytes| bytes.checked_add((sides.len() + 1).checked_mul(size_of::<Arc<str>>())?))
        .filter(|bytes| *bytes <= isize::MAX as usize);
    let Some(scratch) = scratch else {
        return Err(working_capacity());
    };
    let _working = budget
        .reserve_working(scratch)
        .map_err(|error| (ExecutionStatus::Error, (&error).into()))?;

    let mut permit = budget
        .reserve_result_owned(0)
        .expect("zero bytes always fit");

    // One shared handle per participating input: rank 0 is the target;
    // rank `side + 1` is that counterpart. Handles are charged before
    // any pair or output copies them.
    let source_bytes = std::iter::once(dataset_id)
        .chain(sides.iter().map(|side| {
            side.matched_dataset_id()
                .expect("a matched counterpart has a right ID")
        }))
        .try_fold(0usize, |total, id| {
            total.checked_add(id.len() + OWNED_OVERHEAD)
        });
    let Some(source_bytes) = source_bytes else {
        return Err(result_capacity());
    };
    grow_result(&mut permit, source_bytes)?;
    let mut source_ids = Vec::with_capacity(sides.len() + 1);
    source_ids.push(Arc::from(dataset_id));
    for side in sides {
        source_ids.push(
            side.matched_dataset_id
                .clone()
                .expect("a matched counterpart report carries its right ID"),
        );
    }

    let mut staged: Vec<(usize, MatchedDatasetRow)> = Vec::new();
    staged.try_reserve_exact(pair_count).map_err(|_| {
        projection_error(&EvaluationError::Backend {
            reason: "matched row merge allocation failed".to_string(),
        })
    })?;
    for (side_index, side) in sides.iter().enumerate() {
        let source_id = Arc::clone(&source_ids[side_index + 1]);
        let finding = side
            .dataset_finding()
            .expect("the caller passes only reports with findings");
        for pair in finding.matched_rows() {
            staged.push((
                side_index,
                MatchedDatasetRow {
                    left: pair.left,
                    right: pair.right,
                    right_dataset_id: pair.right.map(|_| Arc::clone(&source_id)),
                },
            ));
        }
    }
    staged.sort_unstable_by_key(|(side, pair)| {
        (
            pair.left.global_row,
            *side,
            pair.right.map_or(0, |row| row.global_row),
        )
    });

    let pair_bytes = staged.len().checked_mul(size_of::<MatchedDatasetRow>());
    let Some(pair_bytes) = pair_bytes else {
        return Err(result_capacity());
    };
    grow_result(&mut permit, pair_bytes)?;
    let mut pairs = Vec::new();
    pairs.try_reserve_exact(staged.len()).map_err(|_| {
        projection_error(&EvaluationError::Backend {
            reason: "matched row result allocation failed".to_string(),
        })
    })?;
    let mut failing_rows = Vec::new();
    for (_, pair) in staged {
        if failing_rows.last() != Some(&pair.left) {
            grow_vec(&mut failing_rows, &mut permit).map_err(|error| projection_error(&error))?;
            failing_rows.push(pair.left);
        }
        pairs.push(pair);
    }

    let mut values = Vec::new();
    let mut scalar_values = Vec::new();
    for authored in authored_outputs {
        let name = crate::core::name::expand_name(authored.clone(), domain)
            .expect("the per-side reports resolved the output name");
        if authored.starts_with('$') {
            let Some(scalar) = sides
                .iter()
                .filter_map(|side| side.dataset_finding())
                .flat_map(|finding| finding.scalar_values())
                .find(|scalar| scalar.name() == name)
            else {
                return Err(invalid_output(format!(
                    "output variable {name:?} is not a defined operation result"
                )));
            };
            let payload = scalar_payload_bytes(scalar.value()) + OWNED_OVERHEAD;
            let bytes = size_of::<DatasetScalarValue>()
                .checked_add(name.len() + OWNED_OVERHEAD)
                .and_then(|total| total.checked_add(payload))
                .and_then(|total| {
                    total.checked_add(
                        scalar
                            .source_dataset_id
                            .as_ref()
                            .map_or(0, |id| id.len() + OWNED_OVERHEAD),
                    )
                });
            let Some(bytes) = bytes else {
                return Err(result_capacity());
            };
            grow_result(&mut permit, bytes)?;
            grow_vec(&mut scalar_values, &mut permit).map_err(|error| projection_error(&error))?;
            scalar_values.push(DatasetScalarValue {
                name: Arc::from(name.as_str()),
                value: clone_scalar_output(scalar.value()),
                source_dataset_id: scalar.source_dataset_id.clone(),
            });
            continue;
        }

        // `(source rank, optional source row, borrowed text)`. A
        // guarded missing-column scalar contributes one row-less
        // sentinel at its counterpart's rank; a literal cell with the
        // same text still carries a row and stays distinct.
        let cell_count = sides.iter().try_fold(0usize, |total, side| {
            let finding = side
                .dataset_finding()
                .expect("the caller passes only reports with findings");
            let columns = finding
                .values()
                .iter()
                .find(|output| output.name() == name)
                .map_or(0, |output| {
                    output
                        .contributions()
                        .iter()
                        .map(|contribution| contribution.rows().len())
                        .sum()
                });
            let sentinel = usize::from(finding.scalar_values().iter().any(|scalar| {
                scalar.name() == name && matches!(scalar.value(), OutputValue::Text(_))
            }));
            total.checked_add(columns + sentinel)
        });
        let Some(cell_count) = cell_count else {
            return Err(working_capacity());
        };
        let scratch = cell_count
            .checked_mul(size_of::<(usize, Option<RowOrigin>, &str)>())
            .and_then(|bytes| {
                bytes.checked_add(cell_count.checked_mul(size_of::<(usize, usize)>())?)
            })
            .and_then(|bytes| {
                bytes.checked_add(cell_count.checked_mul(size_of::<(&str, usize)>())?)
            })
            .filter(|bytes| *bytes <= isize::MAX as usize);
        let Some(scratch) = scratch else {
            return Err(working_capacity());
        };
        let _output_working = budget
            .reserve_working(scratch)
            .map_err(|error| (ExecutionStatus::Error, (&error).into()))?;
        let mut cells: Vec<(usize, Option<RowOrigin>, &str)> = Vec::new();
        cells.try_reserve_exact(cell_count).map_err(|_| {
            projection_error(&EvaluationError::Backend {
                reason: "merged output staging allocation failed".to_string(),
            })
        })?;
        let mut single_rank: Option<usize> = None;
        let mut mixed_sources = false;
        let mut add_rank = |rank| {
            if *single_rank.get_or_insert(rank) != rank {
                mixed_sources = true;
            }
        };
        for (side_index, side) in sides.iter().enumerate() {
            let finding = side
                .dataset_finding()
                .expect("the caller passes only reports with findings");
            if let Some(output) = finding.values().iter().find(|output| output.name() == name) {
                let source = output
                    .source_dataset_id()
                    .expect("a matched Dataset column output carries its source dataset");
                let rank = if source == dataset_id {
                    0
                } else {
                    side_index + 1
                };
                add_rank(rank);
                for contribution in output.contributions() {
                    for row in contribution.rows() {
                        cells.push((rank, Some(*row), contribution.value()));
                    }
                }
            }
            if let Some(scalar) = finding
                .scalar_values()
                .iter()
                .find(|scalar| scalar.name() == name)
            {
                if let OutputValue::Text(text) = scalar.value() {
                    add_rank(side_index + 1);
                    cells.push((side_index + 1, None, text.as_str()));
                }
            }
        }
        cells.sort_unstable_by(|a, b| {
            a.0.cmp(&b.0).then_with(|| a.2.cmp(b.2)).then_with(|| {
                a.1.map_or(usize::MAX, |row| row.global_row)
                    .cmp(&b.1.map_or(usize::MAX, |row| row.global_row))
            })
        });
        cells.dedup_by_key(|cell| (cell.0, cell.1, cell.2));

        // Groups are contiguous in `(rank, text, rowlessness)` after the
        // sort. Their output order is source rank, then first source row;
        // row-less sentinels remain tagged to their own source rank.
        let mut groups: Vec<(usize, usize)> = Vec::with_capacity(cells.len());
        let mut start = 0;
        while start < cells.len() {
            let mut end = start + 1;
            while end < cells.len()
                && cells[end].0 == cells[start].0
                && cells[end].2 == cells[start].2
                && cells[end].1.is_none() == cells[start].1.is_none()
            {
                end += 1;
            }
            groups.push((start, end));
            start = end;
        }
        groups.sort_unstable_by_key(|&(start, _)| {
            let first = cells[start];
            (
                first.0,
                first.1.map_or(0, |row| row.global_row),
                first.1.is_none(),
            )
        });

        let copied_text = groups.iter().try_fold(0usize, |total, &(start, _)| {
            total.checked_add(cells[start].2.len() + OWNED_OVERHEAD)
        });
        let Some(copied_text) = copied_text else {
            return Err(result_capacity());
        };
        let row_count = cells.iter().filter(|cell| cell.1.is_some()).count();
        let bytes = groups
            .len()
            .checked_mul(size_of::<DatasetContributor>())
            .zip(row_count.checked_mul(size_of::<RowOrigin>()))
            .and_then(|(a, b)| a.checked_add(b))
            .and_then(|total| total.checked_add(copied_text))
            .and_then(|total| total.checked_add(name.len() + OWNED_OVERHEAD));
        let Some(bytes) = bytes else {
            return Err(result_capacity());
        };
        grow_result(&mut permit, bytes)?;
        grow_vec(&mut values, &mut permit).map_err(|error| projection_error(&error))?;

        let mut contributions = Vec::new();
        contributions.try_reserve_exact(groups.len()).map_err(|_| {
            projection_error(&EvaluationError::Backend {
                reason: "merged contribution allocation failed".to_string(),
            })
        })?;
        for &(start, end) in &groups {
            let first = cells[start];
            let mut rows = Vec::new();
            rows.try_reserve_exact(if first.1.is_none() { 0 } else { end - start })
                .map_err(|_| {
                    projection_error(&EvaluationError::Backend {
                        reason: "merged contribution rows allocation failed".to_string(),
                    })
                })?;
            rows.extend(cells[start..end].iter().filter_map(|cell| cell.1));
            contributions.push(DatasetContributor {
                value: Arc::from(first.2),
                rows,
                source_dataset_id: Some(Arc::clone(&source_ids[first.0])),
            });
        }
        // Distinct aggregate text follows contributor order — source
        // rank first, then first row — while one spelling appears once
        // even when separate counterparts produced it. The scratch text
        // index avoids a quadratic membership scan without retaining a
        // second copy of any string.
        let mut text_positions: Vec<(&str, usize)> = groups
            .iter()
            .enumerate()
            .map(|(position, &(start, _))| (cells[start].2, position))
            .collect();
        text_positions.sort_unstable();
        text_positions.dedup_by(|a, b| a.0 == b.0);
        text_positions.sort_unstable_by_key(|(_, position)| *position);
        let joined_len =
            text_positions
                .iter()
                .enumerate()
                .try_fold(0usize, |total, (index, (text, _))| {
                    total
                        .checked_add(escaped_len(text))
                        .and_then(|total| total.checked_add(usize::from(index > 0) * 2))
                });
        let Some(joined_len) = joined_len else {
            return Err(result_capacity());
        };
        grow_result(&mut permit, joined_len + OWNED_OVERHEAD)?;
        let mut joined = String::new();
        joined.try_reserve_exact(joined_len).map_err(|_| {
            projection_error(&EvaluationError::Backend {
                reason: "merged joined value allocation failed".to_string(),
            })
        })?;
        for (index, (text, _)) in text_positions.iter().enumerate() {
            if index > 0 {
                joined.push_str(", ");
            }
            escape_into(text, &mut joined);
        }
        let shared_source = single_rank
            .filter(|_| !mixed_sources)
            .map(|rank| Arc::clone(&source_ids[rank]));
        values.push(DatasetOutputValue {
            name: Arc::from(name.as_str()),
            value: joined,
            contributions,
            source_dataset_id: shared_source,
        });
    }

    let shared =
        dataset_id.len() + message.len() + 2 * OWNED_OVERHEAD + size_of::<DatasetFinding>();
    grow_result(&mut permit, shared)?;
    Ok((
        DatasetFinding {
            dataset_id: Arc::from(dataset_id),
            message: Arc::from(message),
            failing_rows,
            matched_rows: pairs,
            values,
            scalar_values,
            variable_findings: Vec::new(),
        },
        permit,
    ))
}
