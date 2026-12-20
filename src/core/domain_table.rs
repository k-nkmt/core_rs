use std::collections::{HashMap, HashSet};
use std::mem::size_of;
use std::sync::Arc;

use arrow_array::{Array, Decimal128Array, RecordBatch, RecordBatchOptions, new_null_array};
use arrow_schema::{DataType, Field, Schema};

use super::budget::{ResultPermit, WorkingPermit};
use super::origin::RowOrigin;
use crate::{Budget, DatasetEntry, DatasetKind, EvaluationError};

fn invalid(reason: impl Into<String>) -> EvaluationError {
    EvaluationError::InvalidDefinition {
        reason: reason.into(),
    }
}

fn agree<'a>(
    value: &mut Option<&'a str>,
    declarations: impl IntoIterator<Item = &'a str>,
    attribute: &str,
) -> Result<(), EvaluationError> {
    for declared in declarations {
        if value.is_some_and(|value| value != declared) {
            return Err(invalid(format!("domain sources disagree on {attribute}")));
        }
        *value = Some(declared);
    }
    Ok(())
}

/// One evaluation table laid out as Arrow batches, with its physical sources.
pub struct DomainTable {
    batches: Vec<RecordBatch>,
    origins: DomainRows,
    _working: WorkingPermit,
}

impl DomainTable {
    /// The evaluation batches, in source and batch order.
    pub fn batches(&self) -> &[RecordBatch] {
        &self.batches
    }

    /// The zero-based input index and row position in that input.
    pub fn source_row(&self, origin: RowOrigin) -> Option<(usize, RowOrigin)> {
        self.origins.source_row(origin)
    }

    pub(crate) fn into_parts(self) -> (Vec<RecordBatch>, DomainRows, WorkingPermit) {
        (self.batches, self.origins, self._working)
    }
}

struct BatchOrigin {
    input: usize,
    batch: usize,
    first_row: usize,
    len: usize,
}

pub(crate) struct DomainRows {
    batches: Vec<BatchOrigin>,
    _permit: ResultPermit,
}

impl DomainRows {
    pub(crate) fn source_row(&self, origin: RowOrigin) -> Option<(usize, RowOrigin)> {
        let source = self.batches.get(origin.batch_ordinal)?;
        if origin.row_in_batch >= source.len {
            return None;
        }
        Some((
            source.input,
            RowOrigin {
                batch_ordinal: source.batch,
                row_in_batch: origin.row_in_batch,
                global_row: source.first_row + origin.row_in_batch,
            },
        ))
    }

    pub(crate) fn batches(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.batches.iter().map(|source| (source.input, source.len))
    }
}

/// Builds a table from sources already selected for one domain. Explicit domain
/// and class declarations may fill absent metadata; contradictory declarations
/// and incompatible Arrow types are rejected. Existing column buffers are shared.
pub fn domain_table(
    sources: &[(&DatasetEntry<'_>, &[RecordBatch])],
    domain: Option<&str>,
    dataset_class: Option<&str>,
    budget: &Budget,
) -> Result<DomainTable, EvaluationError> {
    domain_table_with_indices(
        sources
            .iter()
            .enumerate()
            .map(|(i, (entry, batches))| (i, *entry, *batches)),
        domain,
        dataset_class,
        budget,
    )
}

pub(crate) fn domain_table_with_indices<'a>(
    sources: impl Iterator<Item = (usize, &'a DatasetEntry<'a>, &'a [RecordBatch])> + Clone,
    mut domain: Option<&'a str>,
    mut dataset_class: Option<&'a str>,
    budget: &Budget,
) -> Result<DomainTable, EvaluationError> {
    let mut role = None;
    let mut working = budget.reserve_working(0)?;
    for (_, entry, batches) in sources.clone() {
        let first = batches
            .first()
            .ok_or_else(|| invalid("a domain source has no Arrow batches"))?;
        let schema = first.schema_ref();
        crate::check::engine::validate_table(batches)?;
        if let Some(declared) = entry.schema()
            && !crate::check::engine::declared_schema_matches(schema.as_ref(), declared)
        {
            return Err(invalid(format!(
                "source {:?} does not match its declared schema",
                entry.id()
            )));
        }
        for (name, value, declared) in [
            ("domain", &mut domain, entry.domain()),
            ("dataset_class", &mut dataset_class, entry.class()),
        ] {
            agree(
                value,
                declared
                    .into_iter()
                    .chain(schema.metadata().get(name).map(String::as_str)),
                name,
            )?;
        }
        if let Some(kind) = entry.kind() {
            let kind = match kind {
                DatasetKind::Regular | DatasetKind::Split => DatasetKind::Regular,
                DatasetKind::AssociatedPersons | DatasetKind::AssociatedPersonsSplit => {
                    DatasetKind::AssociatedPersons
                }
                DatasetKind::Supplemental => DatasetKind::Supplemental,
            };
            if role.is_some_and(|role| role != kind) {
                return Err(invalid("domain sources have different dataset roles"));
            }
            role = Some(kind);
        }
    }
    let fields = merge_fields(
        sources
            .clone()
            .map(|(_, _, batches)| batches[0].schema_ref().as_ref()),
        &mut working,
    )?;
    let metadata = [("domain", domain), ("dataset_class", dataset_class)]
        .into_iter()
        .filter_map(|(key, value)| Some((key.to_owned(), value?.to_owned())))
        .collect();
    let schema = Arc::new(Schema::new_with_metadata(fields, metadata));
    let mut batches = Vec::new();
    let mut origins = DomainRows {
        batches: Vec::new(),
        _permit: budget.reserve_result_owned(0)?,
    };
    for (input, _, source) in sources {
        let mut first_row = 0usize;
        for (ordinal, batch) in source.iter().enumerate() {
            working.grow(
                size_of::<RecordBatch>()
                    + schema.fields().len() * size_of::<arrow_array::ArrayRef>(),
            )?;
            origins._permit.grow(size_of::<BatchOrigin>())?;
            let arrays = schema
                .fields()
                .iter()
                .map(|field| {
                    if let Some(column) = batch.column_by_name(field.name()) {
                        if column.data_type() == field.data_type() {
                            return Ok(Arc::clone(column));
                        }
                        if let (
                            DataType::Decimal128(_, source_scale),
                            DataType::Decimal128(38, target_scale),
                        ) = (column.data_type(), field.data_type())
                        {
                            let source = column
                                .as_any()
                                .downcast_ref::<Decimal128Array>()
                                .ok_or_else(|| EvaluationError::IncompatibleTypes {
                                    reason: format!(
                                        "domain column {:?} is not a Decimal128 array",
                                        field.name()
                                    ),
                                })?;
                            let shift = u32::try_from(target_scale - source_scale).map_err(|_| {
                                EvaluationError::IncompatibleTypes {
                                    reason: format!(
                                        "domain column {:?} has incompatible Decimal128 scales",
                                        field.name()
                                    ),
                                }
                            })?;
                            let factor = 10_i128.checked_pow(shift).ok_or_else(|| {
                                EvaluationError::IncompatibleTypes {
                                    reason: format!(
                                        "domain column {:?} cannot be aligned to Decimal128(38, {target_scale})",
                                        field.name()
                                    ),
                                }
                            })?;
                            const MAX_DECIMAL128: i128 =
                                99_999_999_999_999_999_999_999_999_999_999_999_999_i128;
                            let mut values = Vec::with_capacity(source.len());
                            for row in 0..source.len() {
                                if source.is_null(row) {
                                    values.push(None);
                                    continue;
                                }
                                let value = source.value(row);
                                let rescaled = value.checked_mul(factor).filter(|rescaled| {
                                    rescaled.unsigned_abs() <= MAX_DECIMAL128 as u128
                                });
                                let Some(rescaled) = rescaled else {
                                    return Err(EvaluationError::IncompatibleTypes {
                                        reason: format!(
                                            "domain column {:?} overflows Decimal128(38, {target_scale}) during split scale alignment",
                                            field.name()
                                        ),
                                    });
                                };
                                values.push(Some(rescaled));
                            }
                            let aligned: Arc<dyn arrow_array::Array> = Arc::new(
                                Decimal128Array::from(values)
                                    .with_precision_and_scale(38, *target_scale)
                                    .map_err(|error| EvaluationError::IncompatibleTypes {
                                        reason: format!(
                                            "domain column {:?} cannot be aligned to Decimal128(38, {target_scale}): {error}",
                                            field.name()
                                        ),
                                    })?,
                            );
                            working.grow(aligned.get_buffer_memory_size())?;
                            return Ok(aligned);
                        }
                    }
                    let nulls = new_null_array(field.data_type(), batch.num_rows());
                    working.grow(nulls.get_buffer_memory_size())?;
                    Ok(nulls)
                })
                .collect::<Result<Vec<_>, EvaluationError>>()?;
            let options = RecordBatchOptions::new().with_row_count(Some(batch.num_rows()));
            batches.push(
                RecordBatch::try_new_with_options(Arc::clone(&schema), arrays, &options)
                    .map_err(|error| invalid(error.to_string()))?,
            );
            origins.batches.push(BatchOrigin {
                input,
                batch: ordinal,
                first_row,
                len: batch.num_rows(),
            });
            first_row = first_row
                .checked_add(batch.num_rows())
                .ok_or_else(|| invalid("source row count overflow"))?;
        }
    }
    Ok(DomainTable {
        batches,
        origins,
        _working: working,
    })
}

fn merge_fields<'a>(
    schemas: impl IntoIterator<Item = &'a Schema>,
    working: &mut WorkingPermit,
) -> Result<Vec<Field>, EvaluationError> {
    let mut fields: Vec<Field> = Vec::new();
    let mut columns = HashMap::new();
    let mut present_counts = Vec::new();
    let mut source_count = 0;
    for schema in schemas {
        for field in schema.fields() {
            if let Some(&index) = columns.get(field.name().as_str()) {
                let existing: &Field = &fields[index];
                if existing.data_type() == &DataType::Null {
                    fields[index] = existing
                        .clone()
                        .with_data_type(field.data_type().clone())
                        .with_nullable(true);
                } else if field.data_type() == &DataType::Null {
                    fields[index] = existing.clone().with_nullable(true);
                } else if let (
                    DataType::Decimal128(_, existing_scale),
                    DataType::Decimal128(_, incoming_scale),
                ) = (existing.data_type(), field.data_type())
                {
                    if !crate::core::decimal::supported_decimal128(existing.data_type())
                        || !crate::core::decimal::supported_decimal128(field.data_type())
                    {
                        return Err(EvaluationError::IncompatibleTypes {
                            reason: format!(
                                "domain column {:?} has incompatible source types",
                                field.name()
                            ),
                        });
                    }
                    let scale = (*existing_scale).max(*incoming_scale);
                    let nullable = existing.is_nullable() || field.is_nullable();
                    fields[index] = existing
                        .clone()
                        .with_data_type(DataType::Decimal128(38, scale))
                        .with_nullable(nullable);
                } else if existing.data_type() != field.data_type() {
                    return Err(EvaluationError::IncompatibleTypes {
                        reason: format!(
                            "domain column {:?} has incompatible source types",
                            field.name()
                        ),
                    });
                } else if field.is_nullable() && !existing.is_nullable() {
                    fields[index] = existing.clone().with_nullable(true);
                }
                present_counts[index] += 1;
            } else {
                working.grow(size_of::<Field>() + field.name().len() + size_of::<usize>() * 4)?;
                columns.insert(field.name().as_str(), fields.len());
                fields.push(field.as_ref().clone());
                present_counts.push(1);
            }
        }
        source_count += 1;
    }
    if source_count == 0 {
        return Err(invalid("domain_table requires at least one source"));
    }
    for (field, present) in fields.iter_mut().zip(present_counts) {
        if present != source_count && !field.is_nullable() {
            *field = field.clone().with_nullable(true);
        }
    }
    Ok(fields)
}

/// A physical inventory plus the entries which represent a split domain.
#[derive(Debug)]
pub(crate) struct DomainGroups {
    pub(crate) groups: Vec<DomainGroup>,
    pub(crate) by_input: Vec<Option<usize>>,
}

#[derive(Debug)]
pub(crate) struct DomainGroup {
    pub(crate) id: String,
    pub(crate) members: Vec<usize>,
    pub(crate) complete: Option<usize>,
}

impl DomainGroup {
    pub(crate) fn sources(&self) -> &[usize] {
        self.complete
            .as_ref()
            .map(std::slice::from_ref)
            .unwrap_or(&self.members)
    }

    pub(crate) fn dataset_class<'a>(
        &self,
        entries: &[DatasetEntry<'a>],
    ) -> Result<Option<&'a str>, EvaluationError> {
        let mut class = None;
        agree(
            &mut class,
            self.sources().iter().filter_map(|&i| entries[i].class()),
            "dataset_class",
        )?;
        Ok(class)
    }

    pub(crate) fn schema(
        &self,
        entries: &[DatasetEntry<'_>],
        working: &mut WorkingPermit,
    ) -> Result<Option<Schema>, EvaluationError> {
        let schemas = self
            .sources()
            .iter()
            .map(|&i| entries[i].schema())
            .collect::<Option<Vec<_>>>();
        schemas
            .map(|schemas| merge_fields(schemas, working).map(Schema::new))
            .transpose()
    }
}

impl DomainGroups {
    pub(crate) fn group_for_inputs(&self, inputs: &[usize]) -> Option<&DomainGroup> {
        let group = *self.by_input.get(*inputs.first()?)?.as_ref()?;
        inputs
            .iter()
            .all(|&i| self.by_input[i] == Some(group))
            .then(|| &self.groups[group])
    }

    pub(crate) fn new(entries: &[DatasetEntry<'_>]) -> Self {
        if !entries
            .iter()
            .any(|entry| entry.kind().is_some_and(|kind| kind.is_split()))
        {
            return Self {
                groups: Vec::new(),
                by_input: Vec::new(),
            };
        }
        let key = |entry: DatasetEntry<'_>| {
            let role = match entry.kind() {
                None | Some(DatasetKind::Regular | DatasetKind::Split) => false,
                Some(DatasetKind::AssociatedPersons | DatasetKind::AssociatedPersonsSplit) => true,
                Some(DatasetKind::Supplemental) => return None,
            };
            Some((entry.domain()?.to_owned(), role))
        };
        let mut candidates = HashMap::<_, Vec<usize>>::new();
        for (index, &entry) in entries.iter().enumerate() {
            if let Some(key) = key(entry) {
                candidates.entry(key).or_default().push(index);
            }
        }
        let mut by_input = vec![None; entries.len()];
        let mut groups = Vec::new();
        let mut used_ids: HashSet<String> =
            entries.iter().map(|entry| entry.id().to_owned()).collect();
        for (index, &entry) in entries.iter().enumerate() {
            if !entry.kind().is_some_and(|kind| kind.is_split()) || by_input[index].is_some() {
                continue;
            }
            let Some(key) = key(entry) else { continue };
            let Some(candidates) = candidates.remove(&key) else {
                continue;
            };
            let (mut members, complete): (Vec<_>, Vec<_>) = candidates
                .into_iter()
                .filter(|&i| {
                    entries[i].kind().is_some_and(|kind| kind.is_split())
                        || entries[i].name() == entries[i].domain()
                })
                .partition(|&i| entries[i].kind().is_some_and(|kind| kind.is_split()));
            // An explicitly supplied complete table and its fragments are alternative copies.
            let complete = match complete.as_slice() {
                [index] => Some(*index),
                _ => None,
            };
            if let Some(i) = complete {
                members.push(i);
                members.sort_unstable();
            }
            if members.len() < 2 {
                continue;
            }
            let mut id = format!("domain:{}", entry.id());
            while !used_ids.insert(id.clone()) {
                id.push(':');
            }
            for &i in &members {
                by_input[i] = Some(groups.len());
            }
            groups.push(DomainGroup {
                id,
                members,
                complete,
            });
        }
        Self { groups, by_input }
    }
}

#[cfg(test)]
#[path = "domain_table_tests.rs"]
mod tests;
