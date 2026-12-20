//! Reusable cell-rowspace scanning: batch-major, lanes in caller order.
//!
//! A lane carries the evaluator slot, fan-out ordinal, and source-field
//! identity; repeating one source lane at several ordinals forms a virtual
//! rowspace. Rule-specific metadata semantics stay with the caller.

use crate::check::engine::{self, EvaluationFailure};
use crate::core::budget::{Budget, WorkingPermit};
use crate::core::error::{CapacityResource, EvaluationError};
use crate::core::outcome::RowOutcome;
use crate::rule::{FindingCollector, RecordFinding, ResolvedOutput};
use arrow_array::RecordBatch;
use arrow_schema::SchemaRef;
use std::mem::size_of;

/// One scan lane in canonical scan order.
///
/// `scan_slot` selects the evaluator, output configuration, and
/// projected schema. `fanout_ordinal` distinguishes repeated scans of
/// one logical lane. `field_index` and `variable_name` are opaque lane
/// coordinates for the projection callback and finding collector;
/// ordinary physical-cell scans set `fanout_ordinal` to zero and use
/// the schema position as both the field index and scan slot.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ScanLane<'a> {
    pub(crate) scan_slot: usize,
    /// Carried for fan-out callers; the ordinary cell scan always uses zero.
    pub(crate) fanout_ordinal: usize,
    pub(crate) field_index: usize,
    pub(crate) variable_name: &'a str,
}

/// One batch/lane scan invocation.
///
/// Units are generated batch-major; within one source batch they are
/// generated in the lane iterator's canonical order. The stable row
/// sort after each batch therefore keeps same-row findings in that
/// canonical order without deriving lane identity back from finding
/// contents.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ScanUnit<'a> {
    pub(crate) lane: ScanLane<'a>,
    /// Exposed to projection callers; evaluation receives the same
    /// ordinal separately through the table evaluator.
    pub(crate) batch_ordinal: usize,
    pub(crate) global_base: usize,
    pub(crate) rows: usize,
}

/// Whether one source row participates in one scan unit.
///
/// This is a closed row-state type: callers may mask a row as not
/// applicable or undecidable, but no additional states can leak into
/// the collector contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum RowApplicability {
    /// Evaluate and collect the row outcome unchanged.
    Applicable,
    /// The row is outside the scan unit. Its outcome is forced to
    /// `Pass` before the collector can allocate or type-check a
    /// finding for it.
    Inapplicable,
}

impl RowApplicability {
    fn apply(self, outcome: RowOutcome) -> RowOutcome {
        match self {
            Self::Applicable => outcome,
            Self::Inapplicable => RowOutcome::Pass,
        }
    }
}

/// One scan unit's prepared row applicability mask and the working
/// reservation that covers its storage. The executor owns the mask
/// only for that unit's projection/evaluation span.
pub(crate) struct ScanApplicability {
    rows: Vec<RowApplicability>,
    _permit: WorkingPermit,
}

impl ScanApplicability {
    /// Takes ownership of a caller-prepared mask and its reservation.
    /// The row-state vector must have exactly one entry per source row
    /// of the unit it prepares; the executor checks that invariant
    /// before scanning.
    pub(crate) fn new(rows: Vec<RowApplicability>, permit: WorkingPermit) -> Self {
        Self {
            rows,
            _permit: permit,
        }
    }

    /// Mutable access to the scan-unit reservation. Drivers may grow
    /// it while building a lane-specific projection when part of that
    /// projection's storage had the same owner and lifetime as the
    /// applicability mask in the pre-composition implementation.
    pub(crate) fn permit_mut(&mut self) -> &mut WorkingPermit {
        &mut self._permit
    }
}

/// The caller's terminal decision for one scan unit.
///
/// The executor deliberately does not infer scan policy from a mask:
/// a caller may scan an all-masked unit when its row states are
/// semantically significant, or may skip projection/evaluation when
/// no row can contribute. Preparation errors and skip decisions belong
/// to the caller; batch and global coordinates are unaffected either
/// way.
pub(crate) enum ScanUnitPreparation {
    /// Scan with every row applicable.
    ScanUnmasked,
    /// Scan with a per-row applicability mask.
    ScanMasked(ScanApplicability),
    /// Do not project or evaluate this unit.
    Skip,
}

/// One scan failure, preserving whether it came from projection or
/// collection (a bare evaluation error) or from the table evaluator
/// (whose comparison context feeds the caller's diagnostic).
pub(crate) enum CellRowspaceError {
    Evaluation(EvaluationError),
    Engine(EvaluationFailure),
}

impl std::fmt::Debug for CellRowspaceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Evaluation(error) => formatter.debug_tuple("Evaluation").field(error).finish(),
            Self::Engine(failure) => formatter
                .debug_tuple("Engine")
                .field(failure.error())
                .finish(),
        }
    }
}

impl From<EvaluationError> for CellRowspaceError {
    fn from(error: EvaluationError) -> Self {
        Self::Evaluation(error)
    }
}

/// Scans every scan unit into `collector`.
///
/// The scan is batch-major; within a non-empty batch lanes are consumed
/// in canonical order, and `scan_slot` selects the evaluator, output
/// configuration, and projected schema per unit. After each batch the
/// collected findings are stable-sorted by source row only, so rows are
/// row-major and equal rows retain canonical lane order.
///
/// `prepare` runs once per unit before projection: a skipped unit never
/// evaluates, `Inapplicable` rows are forced to `Pass`, and errors from
/// preparation, projection, or the evaluator propagate unchanged.
#[allow(clippy::too_many_arguments)]
pub(crate) fn scan_cell_rowspace<'lane, 'output, L>(
    batches: &[RecordBatch],
    lanes: impl Fn() -> L,
    evaluators: &mut [engine::TableEvaluator<'_>],
    configs: &[Vec<ResolvedOutput<'output>>],
    projected_schemas: &[SchemaRef],
    budget: &Budget,
    collector: &mut FindingCollector<'output>,
    mut prepare: impl FnMut(
        &ScanUnit<'lane>,
        &RecordBatch,
        &Budget,
    ) -> Result<ScanUnitPreparation, EvaluationError>,
    mut project: impl FnMut(
        &ScanUnit<'lane>,
        &RecordBatch,
        &SchemaRef,
        Option<&mut WorkingPermit>,
        &Budget,
    ) -> Result<(RecordBatch, WorkingPermit), EvaluationError>,
) -> Result<(), CellRowspaceError>
where
    L: Iterator<Item = ScanLane<'lane>>,
{
    let mut global_base = 0usize;
    for (batch_ordinal, batch) in batches.iter().enumerate() {
        let rows = batch.num_rows();
        let findings_start = collector.findings.len();
        if rows > 0 {
            for lane in lanes() {
                let unit = ScanUnit {
                    lane,
                    batch_ordinal,
                    global_base,
                    rows,
                };
                let slot = lane.scan_slot;
                let mut applicability = match prepare(&unit, batch, budget)? {
                    ScanUnitPreparation::ScanUnmasked => None,
                    ScanUnitPreparation::ScanMasked(mask) => {
                        if mask.rows.len() != unit.rows {
                            return Err(CellRowspaceError::Evaluation(EvaluationError::Backend {
                                reason: format!(
                                    "scan unit applicability mask has {} rows, expected {}",
                                    mask.rows.len(),
                                    unit.rows
                                ),
                            }));
                        }
                        Some(mask)
                    }
                    ScanUnitPreparation::Skip => continue,
                };
                let applicability_permit =
                    applicability.as_mut().map(ScanApplicability::permit_mut);
                let (projected, _projected_permit) = project(
                    &unit,
                    batch,
                    &projected_schemas[slot],
                    applicability_permit,
                    budget,
                )?;
                collector.outputs.clone_from(&configs[slot]);
                if let Err(failure) = evaluators[slot].evaluate_batch(
                    &projected,
                    unit.batch_ordinal,
                    unit.global_base,
                    budget,
                    &mut |context, tags| {
                        let mut applicable_tags = tags.enumerate().map(|(row, tag)| {
                            tag.map(|outcome| {
                                applicability
                                    .as_ref()
                                    .map_or(RowApplicability::Applicable, |mask| mask.rows[row])
                                    .apply(outcome)
                            })
                        });
                        collector.on_cell_span(
                            context,
                            &mut applicable_tags,
                            unit.lane.variable_name,
                        )
                    },
                ) {
                    return Err(CellRowspaceError::Engine(failure));
                }
            }
            // Unit generation is already in canonical lane order.
            // Stability carries that order through for equal rows;
            // no lane identity is recovered from the finding itself.
            sort_findings_by_row(&mut collector.findings[findings_start..], budget)?;
        }
        global_base = global_base.checked_add(rows).ok_or_else(|| {
            CellRowspaceError::Evaluation(EvaluationError::CapacityExceeded {
                resource: CapacityResource::WorkingSet,
                needed: usize::MAX,
                limit: usize::MAX,
            })
        })?;
    }
    Ok(())
}

/// Stable-sorts one batch's findings by source row under a working
/// scratch reservation of one finding slot per finding — the merge
/// sort's buffer is working memory, reserved before the allocation
/// and released when the permit drops. Slices of fewer than two
/// findings are already ordered and reserve nothing.
fn sort_findings_by_row(
    findings: &mut [RecordFinding],
    budget: &Budget,
) -> Result<(), EvaluationError> {
    if findings.len() > 1 {
        let scratch = findings
            .len()
            .checked_mul(size_of::<RecordFinding>())
            .filter(|bytes| *bytes <= isize::MAX as usize);
        let _sort_permit = match scratch {
            Some(bytes) => budget.reserve_working(bytes)?,
            None => {
                return Err(EvaluationError::CapacityExceeded {
                    resource: CapacityResource::WorkingSet,
                    needed: usize::MAX,
                    limit: isize::MAX as usize,
                });
            }
        };
        findings.sort_by_key(|finding| finding.origin().row_in_batch);
    }
    Ok(())
}

#[cfg(test)]
#[path = "cell_rowspace_tests.rs"]
mod tests;
