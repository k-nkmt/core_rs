//! `Domain Presence Check against Define XML`: one rule-wide check
//! evaluated once per submission — every `ItemGroupDef` row against
//! the validated inventory — before any per-entry scope verdict or
//! table read. A submitted dataset maps onto its `ItemGroupDef` by
//! `itemGroupOID` first and by name otherwise; the `filename`
//! `empty`/`non_empty` leaf binds to an internal submitted flag so a
//! submitted dataset with no display file name still counts as
//! present.

use std::collections::HashMap;
use std::mem::size_of;
use std::sync::Arc;

use arrow_array::RecordBatch;
use arrow_array::builder::{BooleanBuilder, StringBuilder};
use arrow_schema::{DataType, Field, Schema};

use crate::check::engine;
use crate::check::table_checks::map_bytes;
use crate::core::budget::{Budget, ResultPermit, WorkingPermit};
use crate::core::dataset::{DatasetEntry, Inventory};
use crate::core::error::{CapacityResource, EvaluationError};
use crate::reference::define_xml::{DatasetResolution, DefineMetadata, ReferenceData};
use crate::reference::metadata::{self, MetadataInputError};
use crate::rule::eval::binding::BoundCheck;

use crate::rule::{
    CheckOutcome, ExecutionStatus, FindingCollector, NamedOutputValue, OWNED_OVERHEAD,
    RuleDiagnostic, aggregate_outcome, engine_diagnostic, skip_diagnostic, status_of,
};

/// The internal Boolean column recording whether an `ItemGroupDef`
/// row has a submitted dataset. The exposed `filename` presence leaf
/// binds here so a submitted entry without a display filename still
/// counts as present.
pub(crate) const SUBMITTED_COLUMN: &str = "__submitted_dataset";

/// The submission-wide result of a `Domain Presence Check against
/// Define XML`: the typed outcome plus every `ItemGroupDef` the
/// check flagged, reported beside — never inside — the per-dataset
/// reports.
pub struct DefinePresenceReport {
    status: ExecutionStatus,
    outcome: Option<CheckOutcome>,
    diagnostic: Option<RuleDiagnostic>,
    findings: Vec<DefineDatasetFinding>,
    /// The reservation covering `findings`' owned payloads, held
    /// until the report drops.
    _permit: Option<ResultPermit>,
}

/// One flagged `ItemGroupDef`: its Define identity, the submitted
/// dataset that matched it when one did, and the declared output
/// values projected off its presence row.
pub struct DefineDatasetFinding {
    item_group_oid: Arc<str>,
    dataset_name: Arc<str>,
    /// The inventory ID of the submitted dataset mapped onto this
    /// `ItemGroupDef` — `None` when no submission matched (the
    /// absent-dataset failure this rule exists to report).
    submitted_dataset_id: Option<Arc<str>>,
    values: Vec<NamedOutputValue>,
}

impl DefinePresenceReport {
    fn new(
        status: ExecutionStatus,
        outcome: Option<CheckOutcome>,
        diagnostic: Option<RuleDiagnostic>,
        findings: Vec<DefineDatasetFinding>,
        permit: Option<ResultPermit>,
    ) -> Self {
        Self {
            status,
            outcome,
            diagnostic,
            findings,
            _permit: permit,
        }
    }

    pub(crate) fn failure(status: ExecutionStatus, diagnostic: RuleDiagnostic) -> Self {
        Self::new(status, None, Some(diagnostic), Vec::new(), None)
    }

    /// The rule-level input failures that must precede operation
    /// evaluation: without Define rows there is no ItemGroup rowspace
    /// whose check the operation results could feed.
    pub(crate) fn missing_define() -> Self {
        Self::failure(
            ExecutionStatus::Incomplete,
            diagnostic(
                "missing_define",
                "the rule requires a Define-XML reference that was not provided",
            ),
        )
    }

    pub(crate) fn empty_input() -> Self {
        Self::new(
            ExecutionStatus::Succeeded,
            Some(CheckOutcome::Skip),
            Some(skip_diagnostic(false)),
            Vec::new(),
            None,
        )
    }

    /// Whether the rule-wide check itself ran to completion.
    pub fn status(&self) -> ExecutionStatus {
        self.status
    }

    /// The aggregated outcome — `Fail` when at least one
    /// `ItemGroupDef` row violated the check.
    pub fn outcome(&self) -> Option<CheckOutcome> {
        self.outcome
    }

    /// Why the check did not run — `None` on a typed Pass/Fail
    /// outcome; a `Skip` carries its `empty_input`/`row_skipped`
    /// diagnostic.
    pub fn diagnostic(&self) -> Option<&RuleDiagnostic> {
        self.diagnostic.as_ref()
    }

    /// The flagged `ItemGroupDef` rows, in declaration order.
    pub fn findings(&self) -> &[DefineDatasetFinding] {
        &self.findings
    }
}

impl DefineDatasetFinding {
    /// The `ItemGroupDef.OID` the flagged row declares.
    pub fn item_group_oid(&self) -> &str {
        &self.item_group_oid
    }

    /// `ItemGroupDef.Name`.
    pub fn dataset_name(&self) -> &str {
        &self.dataset_name
    }

    /// The submitted dataset ID that satisfied this `ItemGroupDef`'s
    /// presence — `None` when none did.
    pub fn submitted_dataset_id(&self) -> Option<&str> {
        self.submitted_dataset_id.as_deref()
    }

    /// The declared `Output Variables` values for this row.
    pub fn values(&self) -> &[NamedOutputValue] {
        &self.values
    }
}

/// The single `Record`-sensitivity finding of a plain `Domain
/// Presence Check` target. The inventory projection is a single-row
/// record space — one row, one column per domain — so a holding
/// condition yields exactly one finding on the space's only row:
/// batch zero, row zero. Outputs follow the Domain Presence contract
/// the caller resolved — bare domain names carry submission file
/// names (null for an absent domain), `$id` names carry typed scalar
/// operation values. Unlike the `Dataset` shape, a record finding has
/// no per-value source-dataset channel, so that provenance is not
/// represented here.
pub(crate) fn domain_presence_record_finding(
    dataset_id: Arc<str>,
    message: Arc<str>,
    outputs: Vec<(Arc<str>, crate::OutputValue)>,
) -> crate::rule::RecordFinding {
    crate::rule::RecordFinding {
        dataset_id,
        message,
        origin: crate::rule::RowOrigin {
            batch_ordinal: 0,
            row_in_batch: 0,
            global_row: 0,
        },
        matched: None,
        variable_name: None,
        values: outputs
            .into_iter()
            .map(|(name, value)| NamedOutputValue { name, value })
            .collect(),
    }
}

fn diagnostic(code: &'static str, message: impl Into<String>) -> RuleDiagnostic {
    RuleDiagnostic {
        code,
        message: message.into(),
        path: None,
        line: None,
        column: None,
    }
}

/// The inventory-identity failures share the metadata projection's
/// codes and statuses — an undecidable attribute is `Incomplete`, an
/// explicit/schema disagreement an `Error`.
fn identity_failure(error: MetadataInputError) -> DefinePresenceReport {
    match error {
        MetadataInputError::MissingName
        | MetadataInputError::MissingSize
        | MetadataInputError::MissingDomain => DefinePresenceReport::failure(
            ExecutionStatus::Incomplete,
            diagnostic("missing_attribute", error.to_string()),
        ),
        MetadataInputError::InvalidItemGroupOid => DefinePresenceReport::failure(
            ExecutionStatus::Incomplete,
            diagnostic("invalid_item_group_oid", error.to_string()),
        ),
        MetadataInputError::ConflictingAttribute(attribute) => DefinePresenceReport::failure(
            ExecutionStatus::Error,
            diagnostic(
                "metadata_mismatch",
                format!("the explicit {attribute} conflicts with the schema metadata"),
            ),
        ),
        MetadataInputError::Evaluation(error) => {
            DefinePresenceReport::failure(status_of(&error), (&error).into())
        }
        // The remaining variants cannot arise reading name and
        // ItemGroup OID only — report them defensively rather than
        // unreachable.
        other => DefinePresenceReport::failure(
            ExecutionStatus::Error,
            diagnostic("evaluation_error", other.to_string()),
        ),
    }
}

fn result_capacity() -> EvaluationError {
    EvaluationError::CapacityExceeded {
        resource: CapacityResource::ResultSet,
        needed: usize::MAX,
        limit: usize::MAX,
    }
}

fn evaluation_failure(error: &EvaluationError) -> DefinePresenceReport {
    DefinePresenceReport::failure(status_of(error), error.into())
}

/// Maps every submitted entry onto its `ItemGroupDef`: an explicit
/// OID decides alone — an unknown OID matches nothing rather than
/// falling back to the name — while a name resolves ASCII
/// case-insensitively. When several submitted entries map to one
/// `ItemGroupDef` the first in submitted inventory order wins; the
/// presence verdict is the same either way, so the choice only
/// decides which `filename`/ID the row reports.
fn match_submitted<'a>(
    inventory: &Inventory<'a>,
    define: &'a DefineMetadata,
    budget: &Budget,
) -> Result<(HashMap<&'a str, DatasetEntry<'a>>, WorkingPermit), DefinePresenceReport> {
    let entries = inventory.entries().len();
    let reserve =
        map_bytes::<&str, DatasetEntry>(entries).map_err(|error| evaluation_failure(&error))?;
    let permit = budget
        .reserve_working(reserve)
        .map_err(|error| evaluation_failure(&error))?;
    let mut matched = HashMap::new();
    matched
        .try_reserve(entries)
        .map_err(|_| evaluation_failure(&crate::check::table_checks::capacity()))?;
    for entry in inventory.entries() {
        let oid = metadata::submission_item_group_oid(*entry).map_err(identity_failure)?;
        let resolution = match oid {
            // An explicit OID decides alone; the name is not
            // consulted even on a miss.
            Some(oid) => define.resolve_dataset("", Some(oid)),
            None => {
                let name = metadata::submission_name(*entry).map_err(identity_failure)?;
                define.resolve_dataset(name, None)
            }
        };
        match resolution {
            DatasetResolution::Unique(group) => {
                matched.entry(group.oid()).or_insert(*entry);
            }
            DatasetResolution::Ambiguous => {
                return Err(DefinePresenceReport::failure(
                    ExecutionStatus::Incomplete,
                    diagnostic(
                        "ambiguous_define_dataset",
                        "the submitted dataset name matches more than one \
                         Define-XML ItemGroupDef",
                    ),
                ));
            }
            DatasetResolution::Missing => {}
        }
    }
    Ok((matched, permit))
}

/// The one-row-per-`ItemGroupDef` presence projection: name,
/// collection flag, submitted `filename` (null when absent or
/// nameless), and the internal `__submitted_dataset` flag the
/// `filename` check binds to.
fn presence_batch(
    define: &DefineMetadata,
    matched: &HashMap<&str, DatasetEntry<'_>>,
    budget: &Budget,
) -> Result<(RecordBatch, WorkingPermit), DefinePresenceReport> {
    let rows = define.datasets().len();
    let mut name_bytes = 0usize;
    let mut file_bytes = 0usize;
    for group in define.datasets() {
        name_bytes = name_bytes
            .checked_add(group.name().len())
            .ok_or_else(|| evaluation_failure(&crate::check::table_checks::capacity()))?;
        if let Some(name) = matched.get(group.oid()).and_then(DatasetEntry::file_name) {
            file_bytes = file_bytes
                .checked_add(name.len())
                .ok_or_else(|| evaluation_failure(&crate::check::table_checks::capacity()))?;
        }
    }
    // Two Utf8 value buffers (i32 offsets plus payload), one Utf8
    // validity bitmap, and two Boolean bitmaps — reserved before any
    // builder allocates.
    let offsets = (rows + 1)
        .checked_mul(size_of::<i32>())
        .ok_or_else(|| evaluation_failure(&crate::check::table_checks::capacity()))?;
    let bitmap = (rows + 7) / 8;
    let reserve = name_bytes
        .checked_add(file_bytes)
        .and_then(|bytes| bytes.checked_add(2 * offsets))
        .and_then(|bytes| bytes.checked_add(3 * bitmap))
        .ok_or_else(|| evaluation_failure(&crate::check::table_checks::capacity()))?;
    if name_bytes > i32::MAX as usize || file_bytes > i32::MAX as usize {
        return Err(evaluation_failure(&crate::check::table_checks::capacity()));
    }
    let permit = budget
        .reserve_working(reserve)
        .map_err(|error| evaluation_failure(&error))?;

    let mut names = StringBuilder::with_capacity(rows, name_bytes);
    let mut collected = BooleanBuilder::with_capacity(rows);
    let mut files = StringBuilder::with_capacity(rows, file_bytes);
    let mut submitted = BooleanBuilder::with_capacity(rows);
    for group in define.datasets() {
        names.append_value(group.name());
        collected.append_value(group.has_no_data());
        let entry = matched.get(group.oid());
        files.append_option(entry.and_then(|entry| entry.file_name()));
        submitted.append_value(entry.is_some());
    }

    let schema = Arc::new(Schema::new(vec![
        Field::new("define_dataset_name", DataType::Utf8, false),
        Field::new("define_dataset_has_no_data", DataType::Boolean, false),
        Field::new("filename", DataType::Utf8, true),
        Field::new(SUBMITTED_COLUMN, DataType::Boolean, false),
    ]));
    match RecordBatch::try_new(
        schema,
        vec![
            Arc::new(names.finish()),
            Arc::new(collected.finish()),
            Arc::new(files.finish()),
            Arc::new(submitted.finish()),
        ],
    ) {
        Ok(batch) => Ok((batch, permit)),
        Err(error) => Err(evaluation_failure(&EvaluationError::Backend {
            reason: error.to_string(),
        })),
    }
}

/// Evaluates submission-wide Define presence over the inventory projection.
/// The typed pipeline supplies the plan after the projection metadata is known.
pub(crate) fn evaluate_define_presence_with<'a>(
    inventory: &Inventory<'_>,
    message: &str,
    output_names: &[String],
    references: &ReferenceData,
    budget: &Budget,
    bind: impl FnOnce(
        &engine::TableMetadata,
    )
        -> Result<(BoundCheck<'a>, Vec<crate::rule::ResolvedOutput<'a>>), RuleDiagnostic>,
) -> DefinePresenceReport {
    let Some(define) = references.define() else {
        return DefinePresenceReport::missing_define();
    };
    if define.datasets().is_empty() {
        return DefinePresenceReport::empty_input();
    }
    let (matched, _working) = match match_submitted(inventory, define, budget) {
        Ok(mapped) => mapped,
        Err(report) => return report,
    };
    let (batch, _batch_permit) = match presence_batch(define, &matched, budget) {
        Ok(projected) => projected,
        Err(report) => return report,
    };

    let batches = std::slice::from_ref(&batch);
    let metadata = match engine::validate_table(batches) {
        Ok(metadata) => metadata,
        Err(error) => return evaluation_failure(&error),
    };
    let (bound, outputs) = match bind(&metadata) {
        Ok(bound) => bound,
        Err(diagnostic) => {
            return DefinePresenceReport::failure(ExecutionStatus::Error, diagnostic);
        }
    };
    // Operation references consumed by the check bind as typed
    // projections. Append those columns before the scan; the physical
    // ItemGroup columns keep their original output indexes.
    let projected_batch = if bound.has_projections() {
        match bound.project_batch(&batch, budget) {
            Ok(projected) => Some(projected),
            Err(error) => return evaluation_failure(&error),
        }
    } else {
        None
    };
    let scan_batch = projected_batch
        .as_ref()
        .map_or(&batch, crate::rule::eval::binding::ProjectedBatch::batch);
    let scan_batches = vec![scan_batch.clone()];
    let scan_metadata = match engine::validate_table(&scan_batches) {
        Ok(metadata) => metadata,
        Err(error) => return evaluation_failure(&error),
    };

    let mut collector =
        match FindingCollector::new("", message, output_names, outputs, None, budget) {
            Ok(collector) => collector,
            Err(error) => return evaluation_failure(&error),
        };
    if let Err(failure) = engine::evaluate_table(
        bound.plan(),
        &scan_batches,
        &scan_metadata,
        budget,
        &mut |context, tags| collector.on_span(context, tags),
    ) {
        return DefinePresenceReport::failure(
            status_of(failure.error()),
            engine_diagnostic(&failure),
        );
    }

    let crate::rule::FindingCollector {
        findings: records,
        saw_rows,
        saw_skip,
        mut permit,
        ..
    } = collector;
    let outcome = aggregate_outcome(!records.is_empty(), saw_rows, saw_skip);

    // Convert the record findings into dataset findings: the row
    // identity is the `ItemGroupDef` position, the owned OIDs and
    // optional submitted ID reserve into the collector's permit
    // before any allocation. No findings means nothing to reserve.
    if records.is_empty() {
        return DefinePresenceReport::new(
            ExecutionStatus::Succeeded,
            Some(outcome),
            (outcome == CheckOutcome::Skip).then(|| skip_diagnostic(saw_rows)),
            Vec::new(),
            None,
        );
    }
    let mut payload = 0usize;
    for record in &records {
        let group = &define.datasets()[record.origin().global_row];
        let entry = matched.get(group.oid());
        let Some(next) = payload
            .checked_add(group.oid().len() + OWNED_OVERHEAD)
            .and_then(|bytes| bytes.checked_add(group.name().len() + OWNED_OVERHEAD))
            .and_then(|bytes| {
                bytes.checked_add(entry.map_or(0, |entry| entry.id().len() + OWNED_OVERHEAD))
            })
        else {
            return evaluation_failure(&result_capacity());
        };
        payload = next;
    }
    let Some(bytes) = records
        .len()
        .checked_mul(size_of::<DefineDatasetFinding>())
        .and_then(|total| total.checked_add(payload))
    else {
        return evaluation_failure(&result_capacity());
    };
    if let Err(error) = permit.grow(bytes) {
        return evaluation_failure(&error);
    }
    // `bytes` already charged every finding slot and payload — the
    // Vec lands inside the reservation, not beside it.
    let mut findings = Vec::with_capacity(records.len());
    for record in records {
        let group = &define.datasets()[record.origin().global_row];
        findings.push(DefineDatasetFinding {
            item_group_oid: Arc::from(group.oid()),
            dataset_name: Arc::from(group.name()),
            submitted_dataset_id: matched.get(group.oid()).map(|entry| Arc::from(entry.id())),
            values: record.values,
        });
    }

    DefinePresenceReport::new(
        ExecutionStatus::Succeeded,
        Some(outcome),
        (outcome == CheckOutcome::Skip).then(|| skip_diagnostic(saw_rows)),
        findings,
        Some(permit),
    )
}
