//! `Dataset Metadata Check` / `Variable Metadata Check` bodies: the
//! metadata projections built from a `DatasetEntry`'s explicit
//! attributes and borrowed Arrow schema evaluate through the shared
//! table engine — the loader is never touched.

use super::*;
use crate::reference::define_xml::{DatasetResolution, DefineDataset, ReferenceData};
use crate::reference::metadata::MetadataRuleKind;
use crate::reference::metadata::{self, MetadataInputError};

pub(crate) mod cell;
pub(crate) mod contents;
pub(crate) mod global_lengths;
pub(crate) mod submitted;

/// The Define-XML provenance of a projection row that has no
/// submitted-schema position: the `ItemGroupDef` OID the row's
/// `ItemRef` belongs to and the `ItemDef` OID it resolves to.
/// Carried only by `Define Item Metadata Check` findings.
pub struct DefineItemOrigin {
    item_group_oid: Arc<str>,
    item_oid: Arc<str>,
}

impl DefineItemOrigin {
    /// `ItemGroupDef.OID` of the owning group.
    pub fn item_group_oid(&self) -> &str {
        &self.item_group_oid
    }

    /// `ItemDef.OID` the row's `ItemRef` references.
    pub fn item_oid(&self) -> &str {
        &self.item_oid
    }
}

/// One failing variable of a `Variable Metadata Check`: the schema
/// field the check row came from, its 1-based position, and the
/// selected `Output Variables` values — the record finding the
/// projection row produced, with the synthetic row origin replaced
/// by schema provenance.
pub struct VariableFinding {
    dataset_id: Arc<str>,
    message: Arc<str>,
    variable_name: Arc<str>,
    variable_order_number: usize,
    values: Vec<NamedOutputValue>,
    define_origin: Option<DefineItemOrigin>,
}

impl VariableFinding {
    /// The identity of the dataset the variable belongs to.
    pub fn dataset_id(&self) -> &str {
        &self.dataset_id
    }

    /// `Outcome.Message`, verbatim.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// The Arrow field name the finding row came from.
    pub fn variable_name(&self) -> &str {
        &self.variable_name
    }

    /// The variable's 1-based position in the submitted schema.
    pub fn variable_order_number(&self) -> usize {
        self.variable_order_number
    }

    /// Selected `Output Variables` values, in declaration order.
    pub fn values(&self) -> &[NamedOutputValue] {
        &self.values
    }

    /// The Define-XML provenance of the finding row — `Some` for a
    /// Define Item projection row, which has no submitted-schema
    /// position.
    pub fn define_origin(&self) -> Option<&DefineItemOrigin> {
        self.define_origin.as_ref()
    }
}

/// Maps a projection input failure to its report — before any loader
/// access: a missing input is `Incomplete`, an explicit/schema
/// disagreement is an `Error`, and capacity or backend failures
/// follow the ordinary mapping. `path` locates the diagnostic at the
/// operation that produced it when one did.
pub(crate) fn metadata_failure(
    error: MetadataInputError,
    path: Option<&str>,
    fail: &dyn Fn(ExecutionStatus, RuleDiagnostic) -> RuleReport,
) -> RuleReport {
    let (status, diagnostic) = metadata_diagnostic(error, path);
    fail(status, diagnostic)
}

/// Maps a projection input failure to its status and diagnostic.
/// Shared by the per-target metadata reports and submission-wide
/// metadata rowspaces, which cannot use a target report constructor.
pub(crate) fn metadata_diagnostic(
    error: MetadataInputError,
    path: Option<&str>,
) -> (ExecutionStatus, RuleDiagnostic) {
    match error {
        MetadataInputError::MissingSchema => (
            ExecutionStatus::Incomplete,
            RuleDiagnostic {
                code: "missing_schema",
                message: "the target dataset's Arrow schema was not provided".to_string(),
                path: path.map(str::to_string),
                line: None,
                column: None,
            },
        ),
        MetadataInputError::MissingName
        | MetadataInputError::MissingSize
        | MetadataInputError::MissingDomain
        | MetadataInputError::MissingParentDomain => (
            ExecutionStatus::Incomplete,
            RuleDiagnostic {
                code: "missing_attribute",
                message: error.to_string(),
                path: path.map(str::to_string),
                line: None,
                column: None,
            },
        ),
        MetadataInputError::InvalidSize => (
            ExecutionStatus::Incomplete,
            RuleDiagnostic {
                code: "invalid_file_size",
                message: error.to_string(),
                path: path.map(str::to_string),
                line: None,
                column: None,
            },
        ),
        MetadataInputError::InvalidItemGroupOid => (
            ExecutionStatus::Incomplete,
            RuleDiagnostic {
                code: "invalid_item_group_oid",
                message: error.to_string(),
                path: path.map(str::to_string),
                line: None,
                column: None,
            },
        ),
        MetadataInputError::ConflictingAttribute(attribute) => (
            ExecutionStatus::Error,
            RuleDiagnostic {
                code: "metadata_mismatch",
                message: format!("the explicit {attribute} conflicts with the schema metadata"),
                path: path.map(str::to_string),
                line: None,
                column: None,
            },
        ),
        // The projections only read `dataset_name`/`dataset_size`, so
        // an unknown attribute is a definition defect, not an input
        // failure.
        MetadataInputError::UnknownAttribute(name) => (
            ExecutionStatus::Error,
            RuleDiagnostic {
                code: "invalid_definition",
                message: format!("unsupported metadata attribute {name:?}"),
                path: path.map(str::to_string),
                line: None,
                column: None,
            },
        ),
        MetadataInputError::Evaluation(error) => (
            status_of(&error),
            match path {
                Some(path) => RuleDiagnostic {
                    path: Some(path.to_string()),
                    ..(&error).into()
                },
                None => (&error).into(),
            },
        ),
    }
}

/// `Dataset Metadata Check` findings: the one-row scan yields a
/// single Dataset finding whose scalar values are the declared
/// outputs typed off the projection row.
/// The Define-XML resolution failures a `Variable Metadata Check
/// against Define XML` or `Value Check against Define XML Variable`
/// can hit — all map to `Incomplete` diagnostics except attribute
/// errors, which reuse the metadata mapping.
pub(crate) enum DefineInputError {
    Missing,
    DatasetNotFound,
    AmbiguousDataset,
    Metadata(MetadataInputError),
}

/// Resolves `target`'s `ItemGroupDef` in the supplied Define-XML
/// reference: an explicit `item_group_oid` — explicit or schema —
/// selects by exact OID without consulting the dataset's name;
/// otherwise `submission_name` resolves by case-insensitive name,
/// and a missing or ambiguous result reports here.
pub(crate) fn resolve_define_dataset<'a>(
    target: DatasetEntry<'_>,
    references: &'a ReferenceData,
) -> Result<&'a DefineDataset, DefineInputError> {
    let define = references.define().ok_or(DefineInputError::Missing)?;
    let item_group_oid =
        metadata::submission_item_group_oid(target).map_err(DefineInputError::Metadata)?;
    let name = match item_group_oid {
        // An explicit OID decides alone — the name is never read.
        Some(_) => "",
        None => metadata::submission_name(target).map_err(DefineInputError::Metadata)?,
    };
    match define.resolve_dataset(name, item_group_oid) {
        DatasetResolution::Unique(dataset) => Ok(dataset),
        DatasetResolution::Missing => Err(DefineInputError::DatasetNotFound),
        DatasetResolution::Ambiguous => Err(DefineInputError::AmbiguousDataset),
    }
}

/// A Define resolution failure becomes an `Incomplete` report with
/// its dedicated diagnostic code; attribute failures reuse the
/// shared metadata mapping.
pub(crate) fn define_failure(
    error: DefineInputError,
    fail: &dyn Fn(ExecutionStatus, RuleDiagnostic) -> RuleReport,
) -> RuleReport {
    let diagnostic = |code: &'static str, message: &str| RuleDiagnostic {
        code,
        message: message.to_string(),
        path: None,
        line: None,
        column: None,
    };
    match error {
        DefineInputError::Missing => fail(
            ExecutionStatus::Incomplete,
            diagnostic(
                "missing_define",
                "the rule requires a Define-XML reference that was not provided",
            ),
        ),
        DefineInputError::DatasetNotFound => fail(
            ExecutionStatus::Incomplete,
            diagnostic(
                "define_dataset_not_found",
                "the submitted dataset matches no Define-XML ItemGroupDef",
            ),
        ),
        DefineInputError::AmbiguousDataset => fail(
            ExecutionStatus::Incomplete,
            diagnostic(
                "ambiguous_define_dataset",
                "the submitted dataset name matches more than one Define-XML ItemGroupDef",
            ),
        ),
        DefineInputError::Metadata(error) => metadata_failure(error, None, fail),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn dataset_report(
    target: DatasetEntry<'_>,
    batch: &RecordBatch,
    batches: &[RecordBatch],
    table: &engine::TableMetadata,
    plan: &crate::check::plan::Plan,
    _permit: WorkingPermit,
    message: &str,
    output_names: &[String],
    list_outputs: &HashMap<String, Arc<StringList>>,
    budget: &Budget,
    fail: &dyn Fn(ExecutionStatus, RuleDiagnostic) -> RuleReport,
    rule_id: Option<String>,
) -> RuleReport {
    let mut collector = match DatasetCollector::new(budget) {
        Ok(collector) => collector,
        Err(error) => return fail(ExecutionStatus::Error, (&error).into()),
    };
    if let Err(failure) =
        engine::evaluate_table(plan, batches, table, budget, &mut |context, tags| {
            collector.on_span(context, tags)
        })
    {
        return fail(status_of(failure.error()), engine_diagnostic(&failure));
    }
    let saw_fail = !collector.failing_rows.is_empty();
    let outcome = aggregate_outcome(saw_fail, collector.saw_rows, collector.saw_skip);
    let mut report = RuleReport {
        rule_metadata: crate::RuleMetadata::default(),
        rule_id,
        dataset_id: target.id().to_string(),
        status: ExecutionStatus::Succeeded,
        outcome: Some(outcome),
        diagnostic: (outcome == CheckOutcome::Skip).then(|| skip_diagnostic(collector.saw_rows)),
        result_permit: None,
        matched_dataset_id: None,
        findings: Findings::Dataset(None),
    };
    if !saw_fail {
        return report;
    }

    let capacity = || EvaluationError::CapacityExceeded {
        resource: CapacityResource::ResultSet,
        needed: usize::MAX,
        limit: usize::MAX,
    };
    let mut bytes = target.id().len()
        + message.len()
        + 2 * OWNED_OVERHEAD
        + size_of::<DatasetFinding>()
        + size_of::<ResultPermit>();
    for name in output_names {
        // A `dataset_names` `$id` output projects the shared list —
        // the slot is charged, not the shared payload.
        let payload = if let Some(_list) = list_outputs.get(name) {
            0
        } else {
            let Some(&index) = table.name_to_index.get(name.as_str()) else {
                let error = EvaluationError::InvalidOutcome {
                    reason: format!("metadata output column {name:?} is not in the projection"),
                };
                return fail(status_of(&error), (&error).into());
            };
            output_len(batch.column(index).as_ref(), 0)
        };
        let value_bytes = size_of::<DatasetScalarValue>()
            + name.len()
            + target.id().len()
            + payload
            + 3 * OWNED_OVERHEAD;
        let Some(total) = bytes.checked_add(value_bytes) else {
            return fail(status_of(&capacity()), (&capacity()).into());
        };
        bytes = total;
    }
    if let Err(error) = collector.permit.grow(bytes) {
        return fail(status_of(&error), (&error).into());
    }
    let DatasetCollector { permit, .. } = collector;
    let mut scalar_values = Vec::with_capacity(output_names.len());
    for name in output_names {
        let value = match list_outputs.get(name) {
            Some(list) => OutputValue::StringList(Arc::clone(list)),
            None => {
                let index = table.name_to_index[name.as_str()];
                match output_value(batch.column(index).as_ref(), 0) {
                    Ok(value) => value,
                    Err(error) => return fail(status_of(&error), (&error).into()),
                }
            }
        };
        scalar_values.push(DatasetScalarValue {
            name: Arc::from(name.as_str()),
            value,
            source_dataset_id: Some(Arc::from(target.id())),
        });
    }
    report.findings = Findings::Dataset(Some(DatasetFinding {
        dataset_id: Arc::from(target.id()),
        message: Arc::from(message),
        failing_rows: Vec::new(),
        matched_rows: Vec::new(),
        values: Vec::new(),
        scalar_values,
        variable_findings: Vec::new(),
    }));
    report.result_permit = Some(permit);
    report
}

/// `Variable Metadata Check` findings: the record collector scans
/// the schema-order projection — the `Record` output type set
/// accepts the `Int64` order column — then each finding's synthetic
/// origin maps back to its variable: `global_row` is the field's
/// 0-based schema position. `Sensitivity: Dataset` packs every
/// failing variable into one Dataset finding.
#[allow(clippy::too_many_arguments)]
pub(crate) fn variable_report(
    kind: MetadataRuleKind,
    target: DatasetEntry<'_>,
    batch: &RecordBatch,
    batches: &[RecordBatch],
    table: &engine::TableMetadata,
    plan: &crate::check::plan::Plan,
    _permit: WorkingPermit,
    sensitivity: Sensitivity,
    message: &str,
    output_names: &[String],
    list_outputs: &HashMap<String, Arc<StringList>>,
    budget: &Budget,
    fail: &dyn Fn(ExecutionStatus, RuleDiagnostic) -> RuleReport,
    rule_id: Option<String>,
    define_provenance: Option<&DefineDataset>,
) -> RuleReport {
    let (resolved_names, outputs) = if matches!(
        kind,
        MetadataRuleKind::VariableDefine
            | MetadataRuleKind::VariableLibrary
            | MetadataRuleKind::VariableDefineLibrary
            | MetadataRuleKind::DefineItem
            | MetadataRuleKind::DefineItemLibrary
    ) {
        // The Define join's Boolean, the Library join's Int64, and the
        // Define Item list column resolve directly. Validation normally
        // keeps names inside the projection; report construction still
        // diagnoses a mismatch rather than indexing into a panic.
        let mut outputs = Vec::with_capacity(output_names.len());
        for name in output_names {
            if let Some(list) = list_outputs.get(name) {
                outputs.push(ResolvedOutput::StringList(list));
                continue;
            }
            let Some(&index) = table.name_to_index.get(name.as_str()) else {
                return fail(
                    ExecutionStatus::Incomplete,
                    RuleDiagnostic {
                        code: "invalid_output",
                        message: format!(
                            "output variable {name:?} is not present in the metadata projection"
                        ),
                        path: Some("Outcome.Output Variables".to_string()),
                        line: None,
                        column: None,
                    },
                );
            };
            outputs.push(
                if matches!(
                    kind,
                    MetadataRuleKind::DefineItem | MetadataRuleKind::DefineItemLibrary
                ) && name == "define_variable_codelist_coded_codes"
                {
                    ResolvedOutput::ColumnStringList(index)
                } else {
                    ResolvedOutput::Column(index)
                },
            );
        }
        (output_names.to_vec(), outputs)
    } else {
        match resolve_output_columns(
            output_names,
            None,
            table,
            Sensitivity::Record,
            Some(list_outputs),
        ) {
            Ok(resolved) => resolved,
            Err(diagnostic) => return fail(ExecutionStatus::Incomplete, diagnostic),
        }
    };
    let mut collector =
        match FindingCollector::new(target.id(), message, &resolved_names, outputs, None, budget) {
            Ok(collector) => collector,
            Err(error) => return fail(ExecutionStatus::Error, (&error).into()),
        };
    if let Err(failure) =
        engine::evaluate_table(plan, batches, table, budget, &mut |context, tags| {
            collector.on_span(context, tags)
        })
    {
        return fail(status_of(failure.error()), engine_diagnostic(&failure));
    }
    let FindingCollector {
        findings,
        mut permit,
        saw_rows,
        saw_skip,
        ..
    } = collector;
    let outcome = aggregate_outcome(!findings.is_empty(), saw_rows, saw_skip);
    let mut report = RuleReport {
        rule_metadata: crate::RuleMetadata::default(),
        rule_id,
        dataset_id: target.id().to_string(),
        status: ExecutionStatus::Succeeded,
        outcome: Some(outcome),
        diagnostic: (outcome == CheckOutcome::Skip).then(|| skip_diagnostic(saw_rows)),
        result_permit: None,
        matched_dataset_id: None,
        findings: match sensitivity {
            Sensitivity::Record | Sensitivity::Group => Findings::Variable(Vec::new()),
            Sensitivity::Dataset => Findings::Dataset(None),
            Sensitivity::Study => {
                unreachable!("a metadata rule rejects Sensitivity: Study at definition")
            }
        },
    };
    if findings.is_empty() {
        return report;
    }

    // Findings are certain: reserve the variable-finding slots and
    // each name's owned copy before converting.
    // The three-way projection keeps the authoritative union names
    // on `__variable_identity` — `variable_name` itself is null on
    // Define-only rows — while every other projection's names live
    // on column 0.
    let identity_index = table
        .name_to_index
        .get("__variable_identity")
        .copied()
        .unwrap_or(0);
    let names = batch
        .column(identity_index)
        .as_any()
        .downcast_ref::<StringArray>()
        .expect("the projection declares its identity names Utf8");
    let Some(bytes) = findings
        .len()
        .checked_mul(size_of::<VariableFinding>())
        .and_then(|total| {
            findings.iter().try_fold(total, |total, finding| {
                let mut owned = names.value(finding.origin.global_row).len() + OWNED_OVERHEAD;
                if let Some(group) = define_provenance {
                    owned +=
                        group.variables()[finding.origin.global_row].oid().len() + OWNED_OVERHEAD;
                }
                total.checked_add(owned)
            })
        })
        .and_then(|total| {
            define_provenance
                .map(|group| total.checked_add(group.oid().len() + OWNED_OVERHEAD))
                .unwrap_or(Some(total))
        })
    else {
        let error = EvaluationError::CapacityExceeded {
            resource: CapacityResource::ResultSet,
            needed: usize::MAX,
            limit: usize::MAX,
        };
        return fail(status_of(&error), (&error).into());
    };
    if let Err(error) = permit.grow(bytes) {
        return fail(status_of(&error), (&error).into());
    }
    // One shared `ItemGroupDef` OID arc covers every finding row;
    // each row's `ItemRef` position names its `ItemDef` OID.
    let group_oid = define_provenance.map(|group| Arc::<str>::from(group.oid()));
    let mut variable_findings = Vec::with_capacity(findings.len());
    for finding in findings {
        let row = finding.origin.global_row;
        variable_findings.push(VariableFinding {
            dataset_id: finding.dataset_id,
            message: finding.message,
            variable_name: Arc::from(names.value(row)),
            variable_order_number: row + 1,
            values: finding.values,
            define_origin: define_provenance
                .zip(group_oid.as_ref())
                .map(|(group, group_oid)| DefineItemOrigin {
                    item_group_oid: group_oid.clone(),
                    item_oid: Arc::from(group.variables()[row].oid()),
                }),
        });
    }
    let mut scalar_values = Vec::new();
    if matches!(sensitivity, Sensitivity::Dataset) {
        let capacity = || EvaluationError::CapacityExceeded {
            resource: CapacityResource::ResultSet,
            needed: usize::MAX,
            limit: usize::MAX,
        };
        let mut bytes = 0usize;
        for name in output_names {
            if !list_outputs.contains_key(name) {
                continue;
            }
            let value_bytes = size_of::<DatasetScalarValue>()
                + name.len()
                + target.id().len()
                + 2 * OWNED_OVERHEAD;
            let Some(total) = bytes.checked_add(value_bytes) else {
                return fail(status_of(&capacity()), (&capacity()).into());
            };
            bytes = total;
        }
        if let Err(error) = permit.grow(bytes) {
            return fail(status_of(&error), (&error).into());
        }
        scalar_values = output_names
            .iter()
            .filter_map(|name| {
                list_outputs.get(name).map(|list| DatasetScalarValue {
                    name: Arc::from(name.as_str()),
                    value: OutputValue::StringList(Arc::clone(list)),
                    source_dataset_id: Some(Arc::from(target.id())),
                })
            })
            .collect();
    }
    report.findings = match sensitivity {
        Sensitivity::Record | Sensitivity::Group => Findings::Variable(variable_findings),
        Sensitivity::Dataset => Findings::Dataset(Some(DatasetFinding {
            dataset_id: variable_findings[0].dataset_id.clone(),
            message: variable_findings[0].message.clone(),
            failing_rows: Vec::new(),
            matched_rows: Vec::new(),
            values: Vec::new(),
            scalar_values,
            variable_findings,
        })),
        Sensitivity::Study => {
            unreachable!("a metadata rule rejects Sensitivity: Study at definition")
        }
    };
    report.result_permit = Some(permit);
    report
}
