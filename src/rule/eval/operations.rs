//! Typed operations DAG evaluation for the unified rule pipeline.

use crate::core::budget::Budget;
use crate::core::error::EvaluationError;
use crate::operations::{
    AggregateValue, GroupColumns, GroupedValues, ListOperand, NumericKey, StringList,
    TypedDistinctValues, VariableLengthValues,
};
use crate::rule::ir::{OperationKind, TableSource, TypedOperation};
use arrow_array::RecordBatch;
use arrow_schema::DataType;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// A grouped operation result together with the key layout needed to
/// project it beside rows of the evaluation table. `key_names` retains
/// the declared logical names, or the bound joined names after a matched
/// rebase; `source_keys` retains the source-side
/// type-domain sequence so target-key compatibility is checked even
/// when the grouped result is empty.
#[derive(Debug)]
pub(crate) struct GroupedOperationResult<'a, V> {
    values: GroupedValues<'a, V>,
    key_names: Arc<[String]>,
    source_keys: GroupColumns,
    cross_dataset: bool,
}

impl<'a, V> GroupedOperationResult<'a, V> {
    fn new(
        values: GroupedValues<'a, V>,
        key_names: Vec<String>,
        source_keys: GroupColumns,
        cross_dataset: bool,
    ) -> Self {
        Self {
            values,
            key_names: Arc::from(key_names),
            source_keys,
            cross_dataset,
        }
    }

    /// The scanned per-key values.
    pub(crate) fn values(&self) -> &GroupedValues<'a, V> {
        &self.values
    }

    /// The logical group-key names in declaration order — the declared
    /// names, or the bound joined names after a matched rebase.
    pub(crate) fn key_names(&self) -> &[String] {
        &self.key_names
    }

    /// Rebinds the logical group-key names after a match fixes which
    /// joined side each key reads. The scanned source-key layout is unchanged.
    pub(crate) fn set_key_names(&mut self, names: Vec<String>) {
        self.key_names = Arc::from(names);
    }

    /// The source-side key columns the scan bound.
    pub(crate) fn source_keys(&self) -> &GroupColumns {
        &self.source_keys
    }

    /// Whether the scan read a source other than the evaluation target.
    pub(crate) fn cross_dataset(&self) -> bool {
        self.cross_dataset
    }
}

/// A grouped extrema result plus the projection type and absent-key
/// cell its scan established. The absent-key cell is `""` for date
/// extrema and null for `max`, matching the independent operations.
#[derive(Debug)]
pub(crate) struct GroupedExtremaResult<'a> {
    grouped: GroupedOperationResult<'a, crate::OutputValue>,
    data_type: DataType,
    missing: crate::OutputValue,
}

impl<'a> GroupedExtremaResult<'a> {
    fn new(
        grouped: GroupedOperationResult<'a, crate::OutputValue>,
        data_type: DataType,
        missing: crate::OutputValue,
    ) -> Self {
        Self {
            grouped,
            data_type,
            missing,
        }
    }

    /// The scanned per-key values.
    pub(crate) fn values(&self) -> &GroupedValues<'a, crate::OutputValue> {
        self.grouped.values()
    }

    /// The declared logical group-key names in declaration order.
    pub(crate) fn key_names(&self) -> &[String] {
        self.grouped.key_names()
    }

    /// The source-side key columns the scan bound.
    pub(crate) fn source_keys(&self) -> &GroupColumns {
        self.grouped.source_keys()
    }

    /// The Arrow type a row projection of this result carries.
    pub(crate) fn data_type(&self) -> &DataType {
        &self.data_type
    }

    /// The cell a key tuple absent from the grouped result projects.
    pub(crate) fn missing(&self) -> &crate::OutputValue {
        &self.missing
    }
}

/// An evaluated operation result, preserving the result's type and
/// owning any reservation-backed payloads.
#[derive(Debug)]
pub(crate) enum EvaluatedOperation<'a> {
    /// A typed scalar result — counts, extrema, and metadata scalars
    /// share the one representation so consumers bind by type.
    Scalar(Arc<AggregateValue>),
    /// A whole-table typed distinct set.
    Distinct(TypedDistinctValues),
    /// A typed string list.
    TextList(StringList),
    /// Per-key integer counts borrowing the source table's keys.
    GroupedCount(GroupedOperationResult<'a, i64>),
    /// Per-key sorted distinct member sets borrowing the source
    /// table's keys and member text.
    GroupedDistinct(GroupedOperationResult<'a, Vec<&'a str>>),
    /// Per-key exact numeric distinct members. Map values are the
    /// members' first-occurrence positions within their group, and
    /// `data_type` is the source Arrow element type.
    GroupedNumericDistinct {
        /// The grouped exact numeric membership map.
        grouped: GroupedOperationResult<'a, HashMap<NumericKey, usize>>,
        /// The source column's Arrow element type (`Int64`, `Float32`,
        /// `Float64`, or supported Decimal128).
        data_type: DataType,
    },
    /// Per-key typed extrema borrowing the source table's keys.
    GroupedExtrema(GroupedExtremaResult<'a>),
    /// Owned nullable integer values keyed by submitted-variable
    /// identity. Keys are exact, case-sensitive UTF-8 names precisely
    /// as the producer recorded them: consumers must not normalize,
    /// filter, or invent keys. A present key carrying `None` is a
    /// typed null measurement and remains distinct both from a real
    /// zero and from an absent key. Consumers read the physical key
    /// through the consuming rowspace's `variable_name` column.
    KeyedInt64(VariableLengthValues),
    /// A joined `dy` recipe: the gathered joined-view positions of
    /// the target date column (when declared) and the matched table's
    /// reference date column. The values exist only per joined row,
    /// so the check binder materializes them as a row projection.
    Dy {
        /// The joined-view target date column, or `None` when the
        /// target table never declared it.
        target: Option<usize>,
        /// The joined-view matched reference date column.
        reference: usize,
    },
    /// A row-keyed list result: the physical key column plus the
    /// resolved per-key lists, owned so leaves and output projection
    /// can share them after the source batches drop.
    RowList {
        /// The expanded key column read on the evaluation table.
        key: String,
        /// The resolved lists by key cell.
        values: Arc<crate::operations::RowLists>,
    },
    /// A `map` recipe bound against the original target table: the
    /// typed text column materializes once per original batch at
    /// projection time, preserving the batch's row count and order.
    RowMapped(crate::operations::RowMap),
    /// A `split_by` recipe bound against the original target table:
    /// the typed text-list column materializes once per original
    /// batch at projection time, preserving the batch's row count
    /// and order.
    RowSplit(crate::operations::RowSplit),
    /// A `valid_external_dictionary_code`/`valid_external_dictionary_value`
    /// recipe bound against the original target table, plus the shared
    /// dictionary it scans. The typed Boolean column materializes
    /// once per original batch at projection time, preserving the
    /// batch's row count and order.
    RowDictionary {
        /// The bound lookup recipe.
        recipe: crate::operations::RowDictionaryLookup,
        /// The dictionary the lookup scans — shared ownership, never
        /// copied.
        dictionary: std::sync::Arc<crate::reference::external_dictionary::ExternalDictionary>,
    },
    /// An indeterminate result: a column the scan reads is absent
    /// from the source dataset, or a dependency is indeterminate, so
    /// no truthful value exists. Consuming leaves skip their rows
    /// rather than evaluating a fabricated empty value.
    Indeterminate,
}

impl<'a> EvaluatedOperation<'a> {
    /// Shares one scalar result with row consumers without copying its
    /// payload.
    pub(crate) fn scalar(value: AggregateValue) -> Self {
        Self::Scalar(Arc::new(value))
    }

    /// The logical and source group keys of a grouped result.
    pub(crate) fn grouped_keys(&self) -> Option<(&[String], &GroupColumns)> {
        match self {
            Self::GroupedCount(grouped) => Some((grouped.key_names(), grouped.source_keys())),
            Self::GroupedDistinct(grouped) => Some((grouped.key_names(), grouped.source_keys())),
            Self::GroupedNumericDistinct { grouped, .. } => {
                Some((grouped.key_names(), grouped.source_keys()))
            }
            Self::GroupedExtrema(grouped) => Some((grouped.key_names(), grouped.source_keys())),
            Self::Scalar(_)
            | Self::Distinct(_)
            | Self::TextList(_)
            | Self::KeyedInt64(_)
            | Self::Dy { .. }
            | Self::RowList { .. }
            | Self::RowMapped(_)
            | Self::RowSplit(_)
            | Self::RowDictionary { .. }
            | Self::Indeterminate => None,
        }
    }

    /// Whether the result can materialize as a row-aligned projection.
    pub(crate) fn is_row_projectable(&self) -> bool {
        match self {
            Self::Scalar(_)
            | Self::GroupedCount(_)
            | Self::GroupedExtrema(_)
            | Self::KeyedInt64(_)
            | Self::Dy { .. }
            | Self::RowMapped(_)
            | Self::RowSplit(_)
            | Self::RowDictionary { .. } => true,
            Self::Distinct(_)
            | Self::TextList(_)
            | Self::GroupedDistinct(_)
            | Self::GroupedNumericDistinct { .. }
            | Self::RowList { .. }
            | Self::Indeterminate => false,
        }
    }
}

/// The evaluated `$id` results of one rule's operations DAG.
#[derive(Debug)]
pub(crate) struct OperationResults<'a> {
    values: HashMap<String, EvaluatedOperation<'a>>,
    dictionary_versions: HashSet<String>,
}

impl<'a> OperationResults<'a> {
    /// No evaluated operations — the metadata projections evaluate
    /// their check without any operation results at all.
    pub(crate) fn empty() -> Self {
        Self {
            values: HashMap::new(),
            dictionary_versions: HashSet::new(),
        }
    }

    /// The result bound to `id`, `$` included.
    pub(crate) fn get(&self, id: &str) -> Option<&EvaluatedOperation<'a>> {
        self.values.get(id)
    }

    /// The text of a successfully resolved external-dictionary version
    /// operation, distinguishing those scalar strings from unrelated
    /// aggregate text when a comparison needs version ordering.
    pub(crate) fn dictionary_version(&self, id: &str) -> Option<&str> {
        if !self.dictionary_versions.contains(id) {
            return None;
        }
        match self.get(id) {
            Some(EvaluatedOperation::Scalar(value)) => match value.value() {
                crate::OutputValue::Text(version) => Some(version.as_str()),
                _ => None,
            },
            _ => None,
        }
    }

    /// The mutable result bound to `id`, `$` included.
    pub(crate) fn get_mut(&mut self, id: &str) -> Option<&mut EvaluatedOperation<'a>> {
        self.values.get_mut(id)
    }

    /// The number of evaluated results.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.values.len()
    }

    /// Inserts a match-dependent operation recipe after the ordinary
    /// DAG evaluation. Joined `dy` values cannot be computed before
    /// the join projection fixes its input column positions.
    pub(crate) fn insert(&mut self, id: String, value: EvaluatedOperation<'a>) {
        self.values.insert(id, value);
    }
}

fn expansion_error(name: String) -> EvaluationError {
    EvaluationError::InvalidDefinition {
        reason: format!(
            "column operand {name:?} uses the `--` domain prefix but the source carries no domain"
        ),
    }
}

fn expand_source_name(name: String, domain: Option<&str>) -> Result<String, EvaluationError> {
    crate::core::name::expand_name(name, domain).map_err(expansion_error)
}

fn expand_source_filter(
    source: &TableSource,
    domain: Option<&str>,
) -> Result<Vec<(String, String)>, EvaluationError> {
    source
        .filter
        .iter()
        .map(|(name, value)| {
            expand_source_name(name.clone(), domain).map(|name| (name, value.clone()))
        })
        .collect()
}

fn expand_source_group(
    source: &TableSource,
    domain: Option<&str>,
) -> Result<Vec<String>, EvaluationError> {
    source
        .group
        .iter()
        .map(|name| expand_source_name(name.clone(), domain))
        .collect()
}

fn grouped_count_result<'a>(
    batches: &'a [RecordBatch],
    name: Option<&str>,
    source: &TableSource,
    target_entry: &crate::DatasetEntry<'_>,
    budget: &Budget,
    scan_rows: bool,
) -> Result<GroupedOperationResult<'a, i64>, EvaluationError> {
    let domain = source.domain.as_deref().or(target_entry.domain());
    let expanded_name = name
        .map(|name| expand_source_name(name.to_string(), domain))
        .transpose()?;
    let filter = expand_source_filter(source, domain)?;
    let group = expand_source_group(source, domain)?;
    let group_refs: Vec<&str> = group.iter().map(String::as_str).collect();
    let metadata = crate::check::engine::validate_table(batches)?;
    let bound = crate::operations::BoundGroupedCountBy::bind(
        &metadata,
        expanded_name.as_deref(),
        &group_refs,
        &filter,
        budget,
        true,
    )?;
    let values = bound.evaluate(if scan_rows { batches } else { &[] })?;
    let source_keys = bound.into_groups();
    Ok(GroupedOperationResult::new(
        values,
        source.group.clone(),
        source_keys,
        source
            .domain
            .as_deref()
            .is_some_and(|domain| Some(domain) != target_entry.domain()),
    ))
}

fn grouped_distinct_result<'a>(
    batches: &'a [RecordBatch],
    name: &str,
    source: &TableSource,
    target_entry: &crate::DatasetEntry<'_>,
    budget: &Budget,
) -> Result<EvaluatedOperation<'a>, EvaluationError> {
    let domain = source.domain.as_deref().or(target_entry.domain());
    let expanded_name = expand_source_name(name.to_string(), domain)?;
    let filter = expand_source_filter(source, domain)?;
    let group = expand_source_group(source, domain)?;
    let group_refs: Vec<&str> = group.iter().map(String::as_str).collect();
    let metadata = crate::check::engine::validate_table(batches)?;
    if let Some(&index) = metadata.name_to_index.get(&expanded_name) {
        let data_type = &metadata.field_types[index];
        let numeric = matches!(
            data_type,
            DataType::Int64 | DataType::Float32 | DataType::Float64
        ) || (matches!(data_type, DataType::Decimal128(_, _))
            && crate::core::decimal::supported_decimal128(data_type));
        if numeric {
            let source_keys = GroupColumns::bind(&metadata, &group_refs, budget)?;
            let values = crate::operations::grouped_numeric_distinct(
                batches,
                &metadata,
                index,
                &source_keys,
                &filter,
                budget,
            )?;
            return Ok(EvaluatedOperation::GroupedNumericDistinct {
                grouped: GroupedOperationResult::new(
                    values,
                    source.group.clone(),
                    source_keys,
                    source.domain.is_some(),
                ),
                data_type: data_type.clone(),
            });
        }
    }
    let bound = crate::operations::BoundGroupedDistinctBy::bind(
        &metadata,
        &expanded_name,
        &group_refs,
        filter,
        budget,
    )?;
    let values = bound.evaluate(batches, budget)?;
    let source_keys = bound.into_groups();
    Ok(EvaluatedOperation::GroupedDistinct(
        GroupedOperationResult::new(
            values,
            source.group.clone(),
            source_keys,
            source.domain.is_some(),
        ),
    ))
}

fn grouped_extrema_result<'a>(
    batches: &'a [RecordBatch],
    name: &str,
    source: &TableSource,
    target_entry: &crate::DatasetEntry<'_>,
    budget: &Budget,
    kind: crate::operations::ExtremaKind,
) -> Result<GroupedExtremaResult<'a>, EvaluationError> {
    let domain = source.domain.as_deref().or(target_entry.domain());
    let expanded_name = expand_source_name(name.to_string(), domain)?;
    let filter = expand_source_filter(source, domain)?;
    let group = expand_source_group(source, domain)?;
    let group_refs: Vec<&str> = group.iter().map(String::as_str).collect();
    let metadata = crate::check::engine::validate_table(batches)?;
    let bound = crate::operations::BoundGroupedExtrema::bind(
        &metadata,
        &expanded_name,
        &group_refs,
        &filter,
        budget,
        kind,
    )?;
    let data_type = bound.output_type();
    let missing = bound.empty_value();
    let values = bound.evaluate(batches)?;
    let source_keys = bound.into_groups();
    let grouped = GroupedOperationResult::new(
        values,
        source.group.clone(),
        source_keys,
        source.domain.is_some(),
    );
    Ok(GroupedExtremaResult::new(grouped, data_type, missing))
}

/// Resolves an external-dictionary version reference without touching table data.
pub(crate) fn resolve_dictionary_version(
    references: &crate::reference::define_xml::ReferenceData,
    dictionary_type: crate::ExternalDictionaryType,
    from_define: bool,
) -> Result<&str, EvaluationError> {
    if from_define {
        references
            .define()
            .ok_or_else(|| EvaluationError::MissingReference {
                reason: "the Define-XML document is not provided".to_string(),
            })
            .and_then(|define| {
                crate::operations::get_define_external_dictionary_version(define, dictionary_type)
            })
    } else {
        references
            .external_dictionary(dictionary_type)
            .ok_or_else(|| EvaluationError::MissingReference {
                reason: format!(
                    "the {} dictionary is not provided",
                    dictionary_type.as_str()
                ),
            })
            .and_then(crate::operations::get_external_dictionary_version)
    }
}

#[derive(Debug)]
pub(crate) struct OperationFailure<'r> {
    pub(crate) path: Option<&'r str>,
    pub(crate) error: EvaluationError,
}

/// Rule-type-specific inputs the ordinary target/source table arguments
/// cannot express. Each optional field is an input *capability*: `None`
/// means the evaluation rowspace does not provide that input at all,
/// while `Some` of an empty slice is a present-but-empty input. The
/// context is borrowed only for the duration of DAG production; results
/// own or borrow their data through the ordinary result lifetime instead.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct OperationInputContext<'input> {
    /// Scope-eligible per-dataset variable-length summary batches — the
    /// submission-global input of the `VariableLength` aggregates.
    variable_length_summaries: Option<&'input [RecordBatch]>,
    /// Selected physical field indices of the validated target table —
    /// the cell-lane input of `ProjectedValueLengthMax`.
    projected_value_length_fields: Option<&'input [usize]>,
    /// Whether the target dataset itself is absent rather than merely
    /// rowless.
    target_table_missing: bool,
}

impl<'input> OperationInputContext<'input> {
    /// No rule-type-specific input capabilities.
    pub(crate) fn empty() -> Self {
        Self::default()
    }

    /// Adds the submission-global variable-length summary input. The
    /// slice presence is the capability; whether a particular slice is
    /// well-formed input — including whether it carries enough schema
    /// information — remains the producer's validation contract.
    pub(crate) fn with_variable_length_summaries(mut self, batches: &'input [RecordBatch]) -> Self {
        self.variable_length_summaries = Some(batches);
        self
    }

    /// Marks the target table as absent. Only operations whose contract
    /// defines that input as indeterminate may consume this distinction.
    pub(crate) fn with_target_table_missing(mut self) -> Self {
        self.target_table_missing = true;
        self
    }

    /// Adds the selected submitted-cell field lanes. An empty slice
    /// remains a present capability: a selector may validly select no
    /// fields, unlike a rowspace that has no cell-lane input contract.
    pub(crate) fn with_projected_value_length_fields(mut self, fields: &'input [usize]) -> Self {
        self.projected_value_length_fields = Some(fields);
        self
    }
}

/// Evaluates the supported table operations in dependency order.
///
/// The shared validator is the semantic authority, so this function
/// treats malformed references or cycles as defensive definition
/// errors rather than re-reporting user-facing diagnostics. Among
/// ready operations declaration order is retained, but a forward `$id`
/// reference is evaluated after its producer independent of that
/// order.
pub(crate) fn evaluate_operations<'a, 'r>(
    operations: &'r [TypedOperation],
    target_batches: &'a [RecordBatch],
    source_tables: &HashMap<String, &'a [RecordBatch]>,
    entries: &[crate::DatasetEntry<'_>],
    target_entry: &crate::DatasetEntry<'_>,
    references: &'a crate::reference::define_xml::ReferenceData,
    budget: &Budget,
) -> Result<OperationResults<'a>, OperationFailure<'r>> {
    evaluate_operations_impl(
        operations,
        target_batches,
        source_tables,
        &OperationInputContext::empty(),
        entries,
        target_entry,
        references,
        budget,
        false,
    )
}

/// Evaluates the DAG with explicit rule-type-specific input capabilities.
/// Callers without such a rowspace use [`evaluate_operations`], whose empty
/// context keeps context-dependent operations honestly unsupported.
#[allow(clippy::too_many_arguments)]
pub(crate) fn evaluate_operations_with_context<'a, 'r>(
    operations: &'r [TypedOperation],
    target_batches: &'a [RecordBatch],
    source_tables: &HashMap<String, &'a [RecordBatch]>,
    input_context: &OperationInputContext<'_>,
    entries: &[crate::DatasetEntry<'_>],
    target_entry: &crate::DatasetEntry<'_>,
    references: &'a crate::reference::define_xml::ReferenceData,
    budget: &Budget,
) -> Result<OperationResults<'a>, OperationFailure<'r>> {
    evaluate_operations_impl(
        operations,
        target_batches,
        source_tables,
        input_context,
        entries,
        target_entry,
        references,
        budget,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn evaluate_operations_for_row_scan<'a, 'r>(
    operations: &'r [TypedOperation],
    target_batches: &'a [RecordBatch],
    source_tables: &HashMap<String, &'a [RecordBatch]>,
    entries: &[crate::DatasetEntry<'_>],
    target_entry: &crate::DatasetEntry<'_>,
    references: &'a crate::reference::define_xml::ReferenceData,
    budget: &Budget,
    target_has_no_rows: bool,
    target_table_missing: bool,
) -> Result<OperationResults<'a>, OperationFailure<'r>> {
    evaluate_operations_impl(
        operations,
        target_batches,
        source_tables,
        &if target_table_missing {
            OperationInputContext::empty().with_target_table_missing()
        } else {
            OperationInputContext::empty()
        },
        entries,
        target_entry,
        references,
        budget,
        target_has_no_rows,
    )
}

#[allow(clippy::too_many_arguments)]
fn evaluate_operations_impl<'a, 'r>(
    operations: &'r [TypedOperation],
    target_batches: &'a [RecordBatch],
    source_tables: &HashMap<String, &'a [RecordBatch]>,
    input_context: &OperationInputContext<'_>,
    entries: &[crate::DatasetEntry<'_>],
    target_entry: &crate::DatasetEntry<'_>,
    references: &'a crate::reference::define_xml::ReferenceData,
    budget: &Budget,
    target_has_no_rows: bool,
) -> Result<OperationResults<'a>, OperationFailure<'r>> {
    fn operand_values<'a>(
        operand: &'a ListOperand,
        results: &'a HashMap<String, EvaluatedOperation<'a>>,
    ) -> Result<&'a [String], EvaluationError> {
        match operand {
            ListOperand::Values(values) => Ok(values),
            ListOperand::Operation(id) => match results.get(id) {
                Some(EvaluatedOperation::TextList(list)) => Ok(list.values()),
                Some(EvaluatedOperation::Distinct(TypedDistinctValues::Text(values))) => {
                    Ok(values.values())
                }
                Some(EvaluatedOperation::Distinct(TypedDistinctValues::Numeric(_))) => {
                    Err(EvaluationError::InvalidDefinition {
                        reason: format!(
                            "operation id {id:?} is numeric and cannot feed a text list"
                        ),
                    })
                }
                Some(_) => Err(EvaluationError::InvalidDefinition {
                    reason: format!("operation id {id:?} cannot feed a text list"),
                }),
                None => Err(EvaluationError::InvalidDefinition {
                    reason: format!("operation id {id:?} is not defined before use"),
                }),
            },
        }
    }

    let table_for = |source: &TableSource| -> Result<&'a [RecordBatch], EvaluationError> {
        if let Some(name) = source.reference_name() {
            return references.table(name);
        }
        match &source.domain {
            None => Ok(target_batches),
            Some(domain) => source_tables.get(domain).copied().ok_or_else(|| {
                EvaluationError::MissingReference {
                    reason: format!(
                        "operation source table for domain {domain:?} was not provided"
                    ),
                }
            }),
        }
    };

    // Inventory-input problems surface as missing references until
    // the pipeline's diagnostic stage maps them onto report statuses.
    fn metadata_error(error: crate::MetadataInputError) -> EvaluationError {
        EvaluationError::MissingReference {
            reason: error.to_string(),
        }
    }

    let mut remaining: HashMap<usize, &TypedOperation> = operations.iter().enumerate().collect();
    let mut produced = std::collections::HashSet::new();
    let mut values = HashMap::with_capacity(operations.len());
    let mut dictionary_versions = HashSet::new();
    while !remaining.is_empty() {
        let mut progressed = false;
        let mut ready = Vec::new();
        for (&index, operation) in &remaining {
            if operation
                .kind
                .dependencies()
                .into_iter()
                .all(|dependency| produced.contains(dependency))
            {
                ready.push(index);
            }
        }
        ready.sort_unstable();
        for index in ready {
            let operation = remaining.remove(&index).expect("ready once");
            progressed = true;
            let mut evaluate = || -> Result<_, EvaluationError> {
                Ok(match &operation.kind {
                    OperationKind::Count { name, source } => {
                        let batches = table_for(source)?;
                        if source.is_grouped() {
                            EvaluatedOperation::GroupedCount(grouped_count_result(
                                batches,
                                name.as_deref(),
                                source,
                                target_entry,
                                budget,
                                !target_has_no_rows,
                            )?)
                        } else {
                            let domain = source.domain.as_deref().or(target_entry.domain());
                            let expanded_name = name
                                .clone()
                                .map(|name| expand_source_name(name, domain))
                                .transpose()?;
                            let filter = expand_source_filter(source, domain)?;
                            EvaluatedOperation::scalar(AggregateValue::from_owned_output(
                                crate::OutputValue::Int64(
                                    crate::operations::record_count_with_filter_mode(
                                        batches,
                                        expanded_name.as_deref(),
                                        filter,
                                        budget,
                                        true,
                                    )?,
                                ),
                                DataType::Int64,
                                budget,
                            )?)
                        }
                    }
                    OperationKind::Distinct { name, source } => {
                        let batches = table_for(source)?;
                        if source.is_grouped() {
                            grouped_distinct_result(batches, name, source, target_entry, budget)?
                        } else {
                            let domain = source.domain.as_deref().or(target_entry.domain());
                            let expanded_name = expand_source_name(name.clone(), domain)?;
                            let filter = expand_source_filter(source, domain)?;
                            EvaluatedOperation::Distinct(crate::operations::distinct_typed(
                                batches,
                                &expanded_name,
                                filter,
                                budget,
                            )?)
                        }
                    }
                    OperationKind::Min { name, source } => {
                        let batches = table_for(source)?;
                        if source.is_grouped() {
                            EvaluatedOperation::GroupedExtrema(grouped_extrema_result(
                                batches,
                                name,
                                source,
                                target_entry,
                                budget,
                                crate::operations::ExtremaKind::Min,
                            )?)
                        } else {
                            let domain = source.domain.as_deref().or(target_entry.domain());
                            let expanded_name = expand_source_name(name.clone(), domain)?;
                            let filter = expand_source_filter(source, domain)?;
                            EvaluatedOperation::scalar(crate::operations::rule_scalar_extrema(
                                batches,
                                &expanded_name,
                                filter,
                                budget,
                                crate::operations::ExtremaKind::Min,
                            )?)
                        }
                    }
                    OperationKind::Mean { name, source } => {
                        if source.is_grouped() {
                            return Err(EvaluationError::InvalidDefinition {
                                reason: "grouped mean is not in the adopted subset".to_string(),
                            });
                        }
                        let batches = table_for(source)?;
                        let domain = source.domain.as_deref().or(target_entry.domain());
                        let expanded_name = expand_source_name(name.clone(), domain)?;
                        let filter = expand_source_filter(source, domain)?;
                        EvaluatedOperation::scalar(crate::operations::rule_scalar_mean(
                            batches,
                            &expanded_name,
                            filter,
                            budget,
                        )?)
                    }
                    OperationKind::MinDate { name, source } => {
                        let batches = table_for(source)?;
                        if source.is_grouped() {
                            EvaluatedOperation::GroupedExtrema(grouped_extrema_result(
                                batches,
                                name,
                                source,
                                target_entry,
                                budget,
                                crate::operations::ExtremaKind::MinDate,
                            )?)
                        } else {
                            let domain = source.domain.as_deref().or(target_entry.domain());
                            let expanded_name = expand_source_name(name.clone(), domain)?;
                            let filter = expand_source_filter(source, domain)?;
                            EvaluatedOperation::scalar(crate::operations::rule_scalar_extrema(
                                batches,
                                &expanded_name,
                                filter,
                                budget,
                                crate::operations::ExtremaKind::MinDate,
                            )?)
                        }
                    }
                    OperationKind::MaxDate { name, source } => {
                        let batches = table_for(source)?;
                        if source.is_grouped() {
                            EvaluatedOperation::GroupedExtrema(grouped_extrema_result(
                                batches,
                                name,
                                source,
                                target_entry,
                                budget,
                                crate::operations::ExtremaKind::MaxDate,
                            )?)
                        } else {
                            let domain = source.domain.as_deref().or(target_entry.domain());
                            let expanded_name = expand_source_name(name.clone(), domain)?;
                            let filter = expand_source_filter(source, domain)?;
                            EvaluatedOperation::scalar(crate::operations::rule_scalar_extrema(
                                batches,
                                &expanded_name,
                                filter,
                                budget,
                                crate::operations::ExtremaKind::MaxDate,
                            )?)
                        }
                    }
                    OperationKind::Max(crate::rule::ir::MaxTarget::Column { name, source }) => {
                        let batches = table_for(source)?;
                        if source.is_grouped() {
                            EvaluatedOperation::GroupedExtrema(grouped_extrema_result(
                                batches,
                                name,
                                source,
                                target_entry,
                                budget,
                                crate::operations::ExtremaKind::Max,
                            )?)
                        } else {
                            let domain = source.domain.as_deref().or(target_entry.domain());
                            let expanded_name = expand_source_name(name.clone(), domain)?;
                            let filter = expand_source_filter(source, domain)?;
                            EvaluatedOperation::scalar(crate::operations::rule_scalar_extrema(
                                batches,
                                &expanded_name,
                                filter,
                                budget,
                                crate::operations::ExtremaKind::Max,
                            )?)
                        }
                    }
                    OperationKind::ExtractMetadata { attribute } => {
                        let data_type = match attribute {
                            crate::rule::ir::ExtractAttribute::DatasetName => DataType::LargeUtf8,
                            crate::rule::ir::ExtractAttribute::DatasetSize => DataType::Int64,
                        };
                        EvaluatedOperation::scalar(AggregateValue::from_owned_output(
                            crate::operations::extract_metadata(*target_entry, attribute.key())
                                .map_err(metadata_error)?,
                            data_type,
                            budget,
                        )?)
                    }
                    OperationKind::StudyDomains => EvaluatedOperation::TextList(
                        crate::operations::study_domains(entries, budget)
                            .map_err(metadata_error)?,
                    ),
                    OperationKind::DatasetNames => EvaluatedOperation::TextList(
                        crate::operations::dataset_names(entries, budget)
                            .map_err(metadata_error)?,
                    ),
                    OperationKind::ColumnOrder => {
                        // The schema is submission metadata, not a row
                        // scan. Prefer the entry's explicit schema;
                        // loaded batches remain the fallback for callers
                        // that supply table data without inventory schema
                        // metadata.
                        let batch_schema;
                        let schema = if let Some(schema) = target_entry.schema() {
                            schema
                        } else {
                            let Some(first) = target_batches.first() else {
                                return Err(EvaluationError::InvalidDefinition {
                                    reason: "the target dataset's Arrow schema was not provided"
                                        .to_string(),
                                });
                            };
                            batch_schema = first.schema();
                            batch_schema.as_ref()
                        };
                        EvaluatedOperation::TextList(
                            crate::operations::get_column_order_from_dataset(schema, budget)?,
                        )
                    }
                    OperationKind::Countries { codelist } => EvaluatedOperation::TextList(
                        crate::operations::get_countries(codelist.as_deref(), budget)?,
                    ),
                    OperationKind::DomainLabel
                    | OperationKind::DomainIsCustom
                    | OperationKind::RelatedDomainIsCustom => {
                        let resolution =
                            crate::reference::metadata::table_library(*target_entry, references)
                                .map_err(metadata_error)?;
                        let library = resolution.get().ok_or_else(|| {
                            EvaluationError::MissingReference {
                                reason: resolution.missing_message().unwrap_or_else(|| {
                                    "the rule requires a CDISC Library reference that was not provided"
                                        .to_string()
                                }),
                            }
                        })?;
                        if matches!(operation.kind, OperationKind::DomainLabel) {
                            let domain = target_entry
                                .domain()
                                .filter(|domain| !domain.is_empty())
                                .ok_or(
                                    crate::reference::metadata::MetadataInputError::MissingDomain,
                                )
                                .map_err(metadata_error)?;
                            let output = crate::operations::domain_label(library, domain)
                                .map_or(crate::OutputValue::Null, |label| {
                                    crate::OutputValue::Text(label.to_string())
                                });
                            EvaluatedOperation::scalar(AggregateValue::from_owned_output(
                                output,
                                DataType::LargeUtf8,
                                budget,
                            )?)
                        } else {
                            let related =
                                matches!(operation.kind, OperationKind::RelatedDomainIsCustom);
                            let domain = if related {
                                target_entry
                                    .parent_domain()
                                    .filter(|domain| !domain.is_empty())
                                    .ok_or(crate::reference::metadata::MetadataInputError::MissingParentDomain)
                                    .map_err(metadata_error)?
                            } else {
                                target_entry
                                    .domain()
                                    .filter(|domain| !domain.is_empty())
                                    .ok_or(crate::reference::metadata::MetadataInputError::MissingDomain)
                                    .map_err(metadata_error)?
                            };
                            EvaluatedOperation::scalar(AggregateValue::from_owned_output(
                                crate::OutputValue::Boolean(crate::operations::domain_is_custom(
                                    library, domain,
                                )),
                                DataType::Boolean,
                                budget,
                            )?)
                        }
                    }
                    OperationKind::VariableIsNull { name, source } => {
                        if source.domain.is_none() && input_context.target_table_missing {
                            EvaluatedOperation::Indeterminate
                        } else {
                            let batches = table_for(source)?;
                            let domain = source.domain.as_deref().or(target_entry.domain());
                            let expanded_name = expand_source_name(name.clone(), domain)?;
                            EvaluatedOperation::scalar(AggregateValue::from_owned_output(
                                crate::OutputValue::Boolean(crate::operations::variable_is_null(
                                    batches,
                                    &expanded_name,
                                )?),
                                DataType::Boolean,
                                budget,
                            )?)
                        }
                    }
                    OperationKind::VariableExists { name, domain } => {
                        let exists = match domain {
                            None => crate::operations::variable_exists(*target_entry, name)
                                .map_err(metadata_error)?,
                            Some(domain) => crate::operations::variable_exists_in_domain(entries, domain, name)
                                .map_err(metadata_error)?
                                .ok_or_else(|| EvaluationError::MissingReference {
                                    reason: format!("operation source domain {domain:?} did not resolve to a unique inventory dataset"),
                                })?,
                        };
                        EvaluatedOperation::scalar(AggregateValue::from_owned_output(
                            crate::OutputValue::Boolean(exists),
                            DataType::Boolean,
                            budget,
                        )?)
                    }
                    OperationKind::VariableCount { name } => {
                        EvaluatedOperation::scalar(AggregateValue::from_owned_output(
                            crate::OutputValue::Int64(
                                crate::operations::variable_count(
                                    entries,
                                    target_entry.domain(),
                                    name,
                                )
                                .map_err(metadata_error)?,
                            ),
                            DataType::Int64,
                            budget,
                        )?)
                    }
                    OperationKind::RowList(query) => {
                        query.preflight(references)?;
                        let metadata = crate::check::engine::validate_table(target_batches)?;
                        let key = expand_source_name(query.key.clone(), target_entry.domain())?;
                        let key_index = crate::operations::bind_string(&metadata, &key)?;
                        let values = crate::operations::collect_row_lists(
                            query,
                            key_index,
                            target_batches,
                            *target_entry,
                            Some(entries),
                            references,
                            budget,
                        )?;
                        EvaluatedOperation::RowList {
                            key,
                            values: Arc::new(values),
                        }
                    }
                    OperationKind::Map {
                        entries: map_entries,
                    } => {
                        // The input rows are the original target table
                        // itself; binding every key column before any
                        // scan makes a physically absent column row
                        // indeterminacy rather than a fabricated null.
                        let metadata = crate::check::engine::validate_table(target_batches)?;
                        let domain = target_entry.domain();
                        let mut expanded = Vec::with_capacity(map_entries.len());
                        for entry in map_entries {
                            let mut keys = Vec::with_capacity(entry.keys().len());
                            for (column, value) in entry.keys() {
                                keys.push((
                                    expand_source_name(column.clone(), domain)?,
                                    value.clone(),
                                ));
                            }
                            expanded.push(crate::operations::MapEntry::new(
                                keys,
                                entry.output().to_string(),
                            ));
                        }
                        EvaluatedOperation::RowMapped(crate::operations::bind_row_map(
                            &metadata, &expanded, budget,
                        )?)
                    }
                    OperationKind::SplitBy { name, delimiter } => {
                        // Like `map`, the rowspace is the original
                        // target table itself. Binding the physical
                        // input column before any scan makes a
                        // missing column row indeterminacy rather
                        // than a fabricated outer null on every row.
                        let metadata = crate::check::engine::validate_table(target_batches)?;
                        let name = expand_source_name(name.clone(), target_entry.domain())?;
                        EvaluatedOperation::RowSplit(crate::operations::bind_row_split(
                            &metadata, &name, delimiter, budget,
                        )?)
                    }
                    OperationKind::ValidExternalDictionaryCode(fields)
                    | OperationKind::ValidExternalDictionaryValue(fields) => {
                        // Like `map`/`split_by`, the rowspace is the
                        // original target table itself. The dictionary
                        // resolution and reference preflight are
                        // input-independent failures and precede the
                        // input column binding; a missing input column
                        // is row indeterminacy rather than a fabricated
                        // `false` on every row.
                        let target = if matches!(
                            &operation.kind,
                            OperationKind::ValidExternalDictionaryCode(_)
                        ) {
                            crate::reference::external_dictionary::LookupTarget::Code
                        } else {
                            crate::reference::external_dictionary::LookupTarget::Term
                        };
                        let dictionary = references
                            .external_dictionary_shared(fields.dictionary_type)
                            .ok_or_else(|| EvaluationError::MissingReference {
                                reason: format!(
                                    "no {} external dictionary was provided",
                                    fields.dictionary_type.as_str()
                                ),
                            })?;
                        let metadata = crate::check::engine::validate_table(target_batches)?;
                        let name = expand_source_name(fields.name.clone(), target_entry.domain())?;
                        let recipe = crate::operations::bind_row_dictionary(
                            &metadata,
                            &name,
                            &dictionary,
                            target,
                            fields.term_type.as_deref(),
                            fields.case_sensitive,
                            budget,
                        )?;
                        EvaluatedOperation::RowDictionary { recipe, dictionary }
                    }
                    OperationKind::CtList(query) => EvaluatedOperation::TextList(query.evaluate(
                        references,
                        budget,
                        Some(*target_entry),
                    )?),
                    OperationKind::CodelistTerms {
                        codelists,
                        level,
                        returntype,
                        package,
                    } => {
                        let body =
                            crate::operations::select_single_ct_body(package.as_ref(), references)?;
                        EvaluatedOperation::TextList(crate::operations::codelist_terms(
                            body,
                            codelists,
                            *level,
                            *returntype,
                            budget,
                        )?)
                    }
                    OperationKind::CodelistExtensible { codelist, package } => {
                        let body =
                            crate::operations::select_single_ct_body(package.as_ref(), references)?;
                        let extensible = crate::operations::codelist_extensible(body, codelist)?;
                        EvaluatedOperation::scalar(AggregateValue::from_owned_output(
                            extensible
                                .map_or(crate::OutputValue::Null, crate::OutputValue::Boolean),
                            DataType::Boolean,
                            budget,
                        )?)
                    }
                    OperationKind::LibraryList(query) => {
                        let resolution =
                            crate::reference::metadata::table_library(*target_entry, references)
                                .map_err(metadata_error)?;
                        let library = resolution.get().ok_or_else(|| {
                            EvaluationError::MissingReference {
                                reason: resolution.missing_message().unwrap_or_else(|| {
                                    "the rule requires a CDISC Library reference that was not provided"
                                        .to_string()
                                }),
                            }
                        })?;
                        EvaluatedOperation::TextList(
                            query
                                .evaluate(library, *target_entry, budget)
                                .map_err(metadata_error)?,
                        )
                    }
                    OperationKind::ExternalDictionaryVersion {
                        dictionary_type,
                        from_define,
                    } => {
                        let version =
                            resolve_dictionary_version(references, *dictionary_type, *from_define)?;
                        dictionary_versions.insert(operation.id.clone());
                        EvaluatedOperation::scalar(AggregateValue::from_owned_output(
                            crate::OutputValue::Text(version.to_string()),
                            DataType::LargeUtf8,
                            budget,
                        )?)
                    }
                    OperationKind::ValidDefineExternalDictionaryVersion { dictionary_type } => {
                        let declared =
                            resolve_dictionary_version(references, *dictionary_type, true)?;
                        let loaded =
                            resolve_dictionary_version(references, *dictionary_type, false)?;
                        EvaluatedOperation::scalar(AggregateValue::from_owned_output(
                            crate::OutputValue::Boolean(declared == loaded),
                            DataType::Boolean,
                            budget,
                        )?)
                    }
                    OperationKind::DefineExtensibleCodelists { codelists } => {
                        let define = references.define().ok_or_else(|| {
                            EvaluationError::MissingReference {
                                reason:
                                    "the rule requires a parsed Define-XML document that was not provided"
                                        .to_string(),
                            }
                        })?;
                        EvaluatedOperation::TextList(
                            crate::operations::define_extensible_codelists(
                                define, codelists, budget,
                            )?,
                        )
                    }
                    OperationKind::DefineExtendedTermsInCt { case_sensitive } => {
                        let define =
                        references
                            .define()
                            .ok_or_else(|| EvaluationError::MissingReference {
                                reason:
                                    "the rule requires a parsed Define-XML document that was not provided"
                                        .to_string(),
                            })?;
                        let (bodies, _permit) =
                            crate::operations::select_study_ct_bodies(references, budget)?;
                        EvaluatedOperation::TextList(
                            crate::operations::define_extended_terms_in_ct(
                                define,
                                &bodies,
                                *case_sensitive,
                                budget,
                            )?,
                        )
                    }
                    OperationKind::DefineVariableMetadata { name, attribute } => {
                        // `ItemGroupDef` resolution: an explicit
                        // `itemGroupOID` decides alone, otherwise the
                        // submission name matches case-insensitively. Lookup failures inside the
                        // provided document keep their structure so the
                        // pipeline's diagnostic stage can map them onto
                        // the distinct report codes.
                        let define = references.define().ok_or_else(|| {
                            EvaluationError::MissingReference {
                                reason:
                                    "the rule requires a Define-XML reference that was not provided"
                                        .to_string(),
                            }
                        })?;
                        let item_group_oid =
                            crate::reference::metadata::submission_item_group_oid(*target_entry)
                                .map_err(metadata_error)?;
                        let resolve_name = match item_group_oid {
                            Some(_) => "",
                            None => crate::reference::metadata::submission_name(*target_entry)
                                .map_err(metadata_error)?,
                        };
                        let dataset = match define.resolve_dataset(resolve_name, item_group_oid) {
                            crate::DatasetResolution::Unique(dataset) => dataset,
                            crate::DatasetResolution::Missing => {
                                return Err(EvaluationError::DefineLookup(
                                    crate::operations::DefineLookupError::DatasetNotFound,
                                ));
                            }
                            crate::DatasetResolution::Ambiguous => {
                                return Err(EvaluationError::DefineLookup(
                                    crate::operations::DefineLookupError::AmbiguousDataset,
                                ));
                            }
                        };
                        let expanded = expand_source_name(name.clone(), target_entry.domain())?;
                        let value = crate::operations::define_attribute(
                            define,
                            dataset,
                            &expanded,
                            attribute.key(),
                        )
                        .map_err(EvaluationError::DefineLookup)?;
                        let data_type =
                            if matches!(attribute, crate::rule::ir::DefineAttribute::IsCollected) {
                                DataType::Boolean
                            } else {
                                DataType::LargeUtf8
                            };
                        EvaluatedOperation::scalar(AggregateValue::from_owned_output(
                            value.into_output(),
                            data_type,
                            budget,
                        )?)
                    }
                    OperationKind::VariableLength(measure) => {
                        let summaries = input_context.variable_length_summaries.ok_or_else(|| {
                            EvaluationError::InvalidDefinition {
                                reason: format!(
                                    "operation id {:?} requires variable-length summary input, which this evaluation rowspace does not provide",
                                    operation.id
                                ),
                            }
                        })?;
                        EvaluatedOperation::KeyedInt64(
                            crate::operations::variable_lengths::aggregate_variable_lengths(
                                summaries, *measure, budget,
                            )?,
                        )
                    }
                    OperationKind::ProjectedValueLengthMax => {
                        let selected =
                            input_context
                                .projected_value_length_fields
                                .ok_or_else(|| EvaluationError::InvalidDefinition {
                                    reason: format!(
                                        "operation id {:?} requires selected submitted-cell field input, which this evaluation rowspace does not provide",
                                        operation.id
                                    ),
                                })?;
                        EvaluatedOperation::KeyedInt64(
                            crate::operations::variable_lengths::selected_variable_value_length_maxima(
                                target_batches,
                                selected,
                                budget,
                            )?,
                        )
                    }
                    OperationKind::Max(crate::rule::ir::MaxTarget::GroupedCount { count_id }) => {
                        // A grouped-count maximum binds no table: it reads
                        // the producer's per-key counts. An empty group map
                        // — a zero-row source — has no maximum and reports
                        // null.
                        let peak = match values.get(count_id) {
                            Some(EvaluatedOperation::GroupedCount(counts)) => {
                                counts.values().iter().map(|(_, count)| *count).max()
                            }
                            Some(_) => {
                                return Err(EvaluationError::InvalidDefinition {
                                    reason: format!(
                                        "operation id {count_id:?} is not a grouped count"
                                    ),
                                });
                            }
                            None => {
                                return Err(EvaluationError::InvalidDefinition {
                                    reason: format!(
                                        "operation id {count_id:?} is not defined before use"
                                    ),
                                });
                            }
                        };
                        let output = match peak {
                            Some(max) => crate::OutputValue::Int64(max),
                            None => crate::OutputValue::Null,
                        };
                        EvaluatedOperation::scalar(AggregateValue::from_owned_output(
                            output,
                            DataType::Int64,
                            budget,
                        )?)
                    }
                    OperationKind::Minus {
                        name,
                        subtract,
                        case_sensitive,
                    } => {
                        let left = operand_values(name, &values)?;
                        let right = operand_values(subtract, &values)?;
                        // No row can consume or project the list on a
                        // demonstrably empty scan; keep only a zero-cost
                        // placeholder after validating both operands.
                        let list = if target_has_no_rows {
                            crate::operations::StringList::copy(std::iter::empty(), budget)?
                        } else {
                            crate::operations::ordered_difference(
                                left.iter().map(String::as_str),
                                right.iter().map(String::as_str),
                                *case_sensitive,
                                budget,
                            )?
                        };
                        EvaluatedOperation::TextList(list)
                    }
                    OperationKind::Intersect {
                        name,
                        subtract,
                        case_sensitive,
                    } => {
                        let left = operand_values(name, &values)?;
                        let right = operand_values(subtract, &values)?;
                        // No row can consume or project the list on a
                        // demonstrably empty scan; keep only a zero-cost
                        // placeholder after validating both operands.
                        let list = if target_has_no_rows {
                            crate::operations::StringList::copy(std::iter::empty(), budget)?
                        } else {
                            crate::operations::ordered_intersection(
                                left.iter().map(String::as_str),
                                right.iter().map(String::as_str),
                                *case_sensitive,
                                budget,
                            )?
                        };
                        EvaluatedOperation::TextList(list)
                    }
                    OperationKind::Dy { .. } => {
                        return Err(EvaluationError::InvalidDefinition {
                            reason: format!(
                                "typed operation {:?} is not implemented in this evaluation slice",
                                operation.id
                            ),
                        });
                    }
                })
            };
            // Indeterminacy propagates through the dependency graph:
            // an operation reading an indeterminate result cannot
            // produce a truthful value itself. A scan over an absent
            // column is indeterminate rather than an error — the
            // consuming leaves skip their rows.
            let indeterminate_dependency =
                operation.kind.dependencies().into_iter().any(|dependency| {
                    matches!(
                        values.get(dependency),
                        Some(EvaluatedOperation::Indeterminate)
                    )
                });
            // Pipeline source resolution omits a domain-qualified table
            // only when that domain is entirely absent from the
            // submission inventory. Such a scan has no truthful value;
            // propagate the same indeterminacy as an absent scanned
            // column instead of stopping the whole rule.
            let table_source = operation.kind.table_source();
            let reads_reference_table =
                table_source.and_then(TableSource::reference_name).is_some();
            let missing_source_domain = !reads_reference_table
                && table_source
                    .and_then(|source| source.domain.as_ref())
                    .is_some_and(|domain| !source_tables.contains_key(domain));
            let value = if indeterminate_dependency || missing_source_domain {
                EvaluatedOperation::Indeterminate
            } else {
                match evaluate() {
                    Ok(value) => value,
                    // A missing user-data column is row indeterminacy.
                    // Context-backed canonical inputs are different: if
                    // their required key/measure column is absent, the
                    // rule-type input itself is corrupt and must remain
                    // an evaluation error rather than fabricating skips.
                    Err(EvaluationError::UnknownColumn { .. })
                        if !reads_reference_table
                            && !matches!(
                                &operation.kind,
                                OperationKind::VariableLength(_)
                                    | OperationKind::ProjectedValueLengthMax
                            ) =>
                    {
                        EvaluatedOperation::Indeterminate
                    }
                    Err(error) => {
                        return Err(OperationFailure {
                            path: Some(operation.path.as_str()),
                            error,
                        });
                    }
                }
            };
            produced.insert(operation.id.as_str());
            values.insert(operation.id.clone(), value);
        }
        if !progressed {
            return Err(OperationFailure {
                path: None,
                error: EvaluationError::InvalidDefinition {
                    reason: "operation dependencies do not form an acyclic graph".to_string(),
                },
            });
        }
    }
    Ok(OperationResults {
        values,
        dictionary_versions,
    })
}

#[cfg(test)]
pub(super) static EMPTY_REFERENCES: std::sync::LazyLock<crate::ReferenceData> =
    std::sync::LazyLock::new(crate::ReferenceData::new);

#[cfg(test)]
#[path = "operations_tests.rs"]
mod tests;
