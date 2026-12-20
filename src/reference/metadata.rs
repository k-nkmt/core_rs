//! Submission schema metadata projections used by metadata rules: every
//! attribute resolves lazily — an unread invalid or missing value cannot
//! fail evaluation.

use crate::check::engine;
use crate::core::budget::{Budget, WorkingPermit};
use crate::core::dataset::{DatasetEntry, DatasetKind};
use crate::core::error::{CapacityResource, EvaluationError};
use crate::reference::define_xml::{
    DatasetResolution, DefineDataset, DefineMetadata, ReferenceData,
};
use crate::reference::library::{
    LibraryClass, LibraryDomain, LibraryMetadata, LibraryVariable, normalize_standard_product,
    normalize_standard_version,
};
use arrow_array::builder::{BooleanBuilder, Int64Builder, ListBuilder, StringBuilder};
use arrow_array::{
    Array, ArrayRef, Int64Array, LargeStringArray, RecordBatch, StringArray, StringViewArray,
};
use arrow_schema::{DataType, Field, Schema};
use std::borrow::Cow;
use std::collections::HashSet;
use std::fmt;
use std::mem::size_of;
use std::sync::Arc;

/// A submission metadata input needed for evaluation is absent or
/// invalid, or its projection failed.
#[derive(Debug, Clone, PartialEq)]
pub enum MetadataInputError {
    /// A variable projection was requested but the entry carries no
    /// Arrow schema.
    MissingSchema,
    /// Neither the schema's `name` metadata nor the explicit name is
    /// present.
    MissingName,
    /// Neither the schema's `file_size` metadata nor the explicit
    /// byte size is present.
    MissingSize,
    /// A `--`-prefixed variable name needed the entry's domain and
    /// none was supplied.
    MissingDomain,
    /// A derived-dataset read needed the entry's `parent_domain` and
    /// none was supplied.
    MissingParentDomain,
    /// A supplied file size is not a non-negative decimal byte count:
    /// empty, signed, spaced, fractional, or beyond `i64`.
    InvalidSize,
    /// A supplied `itemGroupOID` — explicit or schema metadata — is
    /// empty: a supplied-but-empty OID is invalid, not absent.
    InvalidItemGroupOid,
    /// The explicit attribute and the schema metadata both exist but
    /// disagree; the payload names the attribute.
    ConflictingAttribute(&'static str),
    /// A direct metadata read named an attribute outside the fixed
    /// `dataset_name`/`dataset_size` set.
    UnknownAttribute(String),
    /// Capacity accounting or the Arrow backend failed while building
    /// a projection.
    Evaluation(EvaluationError),
}

impl fmt::Display for MetadataInputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingSchema => write!(f, "submission schema is missing"),
            Self::MissingName => {
                write!(f, "dataset name is missing from schema metadata and input")
            }
            Self::MissingSize => {
                write!(f, "file_size is missing from schema metadata and input")
            }
            Self::MissingDomain => {
                write!(
                    f,
                    "dataset domain is missing from schema metadata and input"
                )
            }
            Self::MissingParentDomain => {
                write!(f, "the dataset's parent domain was not provided")
            }
            Self::InvalidSize => {
                write!(f, "file_size is not a non-negative decimal byte count")
            }
            Self::InvalidItemGroupOid => {
                write!(f, "itemGroupOID must be non-empty UTF-8 text")
            }
            Self::ConflictingAttribute(attribute) => {
                write!(f, "explicit {attribute} conflicts with schema metadata")
            }
            Self::UnknownAttribute(name) => {
                write!(f, "unsupported metadata attribute {name:?}")
            }
            Self::Evaluation(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for MetadataInputError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Evaluation(error) => Some(error),
            _ => None,
        }
    }
}

impl From<EvaluationError> for MetadataInputError {
    fn from(error: EvaluationError) -> Self {
        Self::Evaluation(error)
    }
}

/// The dataset's submission name: the explicit name and the schema's
/// `name` metadata compared by exact text when both exist, either one
/// borrowed when only one does. An explicitly empty name is an
/// ordinary value; neither source yields [`MetadataInputError::MissingName`].
pub(crate) fn submission_name(entry: DatasetEntry<'_>) -> Result<&str, MetadataInputError> {
    let schema_name = entry
        .schema()
        .and_then(|schema| schema.metadata().get("name"))
        .map(String::as_str);
    match (entry.name(), schema_name) {
        (Some(explicit), Some(from_schema)) if explicit != from_schema => {
            Err(MetadataInputError::ConflictingAttribute("name"))
        }
        (Some(name), _) | (None, Some(name)) => Ok(name),
        (None, None) => Err(MetadataInputError::MissingName),
    }
}

/// The dataset's declared ItemGroup OID, used to resolve its
/// `ItemGroupDef` when evaluating against Define-XML: the explicit
/// [`DatasetEntry::with_item_group_oid`] and the schema's
/// `itemGroupOID` metadata are compared by exact text when both
/// exist, either one alone is borrowed as-is, and neither reports
/// `None`. A supplied-but-empty OID — explicit or schema metadata —
/// is [`MetadataInputError::InvalidItemGroupOid`], not absent.
pub(crate) fn submission_item_group_oid(
    entry: DatasetEntry<'_>,
) -> Result<Option<&str>, MetadataInputError> {
    let schema_oid = entry
        .schema()
        .and_then(|schema| schema.metadata().get("itemGroupOID"))
        .map(String::as_str);
    match (entry.item_group_oid(), schema_oid) {
        (Some(""), _) | (None, Some("")) => Err(MetadataInputError::InvalidItemGroupOid),
        (Some(explicit), Some(from_schema)) if explicit != from_schema => {
            Err(MetadataInputError::ConflictingAttribute("itemGroupOID"))
        }
        (Some(oid), _) | (None, Some(oid)) => Ok(Some(oid)),
        (None, None) => Ok(None),
    }
}

/// Resolves the entry's `ItemGroupDef` when one is unambiguously
/// available, without treating absence as a rule-input failure.
/// `itemGroupOID` conflicts and empty OIDs are hard metadata errors;
/// absent Define, an unavailable name, a missing match, and ambiguity
/// all mean no optional Define dataset was resolved. Rules that
/// require Define still use their strict resolution path.
pub(crate) fn optional_define_dataset<'a>(
    entry: DatasetEntry<'_>,
    references: &'a ReferenceData,
) -> Result<Option<&'a DefineDataset>, MetadataInputError> {
    let Some(define) = references.define() else {
        return Ok(None);
    };
    let item_group_oid = submission_item_group_oid(entry)?;
    let name = match item_group_oid {
        Some(_) => "",
        None => match submission_name(entry) {
            Ok(name) => name,
            Err(_) => return Ok(None),
        },
    };
    Ok(match define.resolve_dataset(name, item_group_oid) {
        DatasetResolution::Unique(dataset) => Some(dataset),
        DatasetResolution::Missing | DatasetResolution::Ambiguous => None,
    })
}

/// The Library a table resolves to after Define-XML 2.1
/// `def:StandardOID` selection, or the standardized absence shape.
#[derive(Debug, Clone)]
pub(crate) enum TableLibrary<'a> {
    /// The per-table IG, or the default library selected by the
    /// fallback rules.
    Resolved(&'a LibraryMetadata),
    /// No per-table IG applied and no default library was supplied.
    MissingDefault,
    /// The table referenced a normalized IG key that is not
    /// registered and no default library exists to fall back to.
    MissingReferenced {
        /// Normalized product key.
        product: String,
        /// Normalized version key.
        version: String,
    },
}

impl<'a> TableLibrary<'a> {
    /// The selected Library, when one exists.
    pub(crate) fn get(&self) -> Option<&'a LibraryMetadata> {
        match self {
            Self::Resolved(library) => Some(*library),
            Self::MissingDefault | Self::MissingReferenced { .. } => None,
        }
    }

    /// The `missing_library` diagnostic message for an absent
    /// selection. A referenced IG names its normalized key; the
    /// ordinary no-reference path keeps the established wording.
    pub(crate) fn missing_message(&self) -> Option<String> {
        match self {
            Self::Resolved(_) => None,
            Self::MissingDefault => Some(
                "the rule requires a CDISC Library reference that was not provided".to_string(),
            ),
            Self::MissingReferenced { product, version } => Some(format!(
                "the table references CDISC Library IG product {product:?} version {version:?}, which was not provided"
            )),
        }
    }
}

/// Resolves the Library for one table. A resolved Define dataset's
/// `def:StandardOID` selects a declared `Type="IG"` standard by its
/// normalized `(product, version)`; the default library is both a
/// registered candidate and the fallback when that key is absent.
/// Dangling, malformed, or non-IG declarations use the default.
pub(crate) fn table_library<'a>(
    entry: DatasetEntry<'_>,
    references: &'a ReferenceData,
) -> Result<TableLibrary<'a>, MetadataInputError> {
    let default = || match references.library() {
        Some(library) => TableLibrary::Resolved(library),
        None => TableLibrary::MissingDefault,
    };
    let Some(define) = references.define() else {
        return Ok(default());
    };
    let Some(dataset) = optional_define_dataset(entry, references)? else {
        return Ok(default());
    };
    let Some(standard) = dataset.standard_oid().and_then(|oid| define.standard(oid)) else {
        return Ok(default());
    };
    if !standard
        .standard_type()
        .is_some_and(|kind| kind.eq_ignore_ascii_case("IG"))
    {
        return Ok(default());
    }
    let Some(version) = standard.version() else {
        return Ok(default());
    };
    let (Some(product), Some(version)) = (
        normalize_standard_product(standard.name()),
        normalize_standard_version(version),
    ) else {
        return Ok(default());
    };
    if let Some(library) = references.library_for_standard(&product, &version) {
        return Ok(TableLibrary::Resolved(library));
    }
    if let Some(library) = references.library() {
        return Ok(TableLibrary::Resolved(library));
    }
    Ok(TableLibrary::MissingReferenced { product, version })
}

/// Normalizes a Define class label into the canonical `Scope.Classes`
/// spelling without mutating the retained Define text.
fn normalize_define_class(raw: &str) -> String {
    let normalized = raw.trim().replace('-', " ").to_ascii_uppercase();
    if normalized == "SPECIAL PURPOSE DATASETS" {
        "SPECIAL PURPOSE".to_string()
    } else {
        normalized
    }
}

fn starts_with_ascii_case_insensitive(value: Option<&str>, prefix: &str) -> bool {
    value.is_some_and(|value| {
        value
            .get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
    })
}

/// The effective dataset class used by scope and all downstream
/// evaluators, resolved once in the engine. Explicit metadata wins;
/// absent explicit metadata resolves through Define-XML, then the
/// table's Library IG, then its linked model. Custom/sponsor datasets
/// absent from those references remain unset.
pub(crate) fn effective_dataset_class<'a>(
    entry: DatasetEntry<'a>,
    references: &ReferenceData,
) -> Result<Option<Cow<'a, str>>, MetadataInputError> {
    if let Some(class) = entry.class() {
        return Ok(Some(Cow::Borrowed(class)));
    }
    if references.define().is_none()
        && references.library().is_none()
        && references.additional_libraries().is_empty()
    {
        return Ok(None);
    }

    let define_dataset = optional_define_dataset(entry, references)?;
    if let Some(raw) = define_dataset.and_then(DefineDataset::class)
        && !raw.trim().is_empty()
    {
        return Ok(Some(Cow::Owned(normalize_define_class(raw))));
    }

    let table_library = table_library(entry, references)?;
    let Some(library) = table_library.get() else {
        return Ok(None);
    };
    let name = entry.name().or_else(|| {
        entry
            .schema()
            .and_then(|schema| schema.metadata().get("name"))
            .map(String::as_str)
    });
    let domain = entry.domain();
    let is_supp = matches!(entry.kind(), Some(DatasetKind::Supplemental))
        || starts_with_ascii_case_insensitive(name, "SUPP")
        || starts_with_ascii_case_insensitive(domain, "SUPP")
        || starts_with_ascii_case_insensitive(name, "SQ")
        || starts_with_ascii_case_insensitive(domain, "SQ");
    let is_ap = matches!(
        entry.kind(),
        Some(DatasetKind::AssociatedPersons | DatasetKind::AssociatedPersonsSplit)
    ) || (entry.parent_domain().is_some()
        && (starts_with_ascii_case_insensitive(name, "AP")
            || starts_with_ascii_case_insensitive(domain, "AP")));

    let ig = library.ig();
    let mut found = name.and_then(|name| ig.domain(name));
    if found.is_none() && is_supp {
        found = ig.domain("SUPPQUAL");
    }
    if found.is_none() {
        found = domain.and_then(|domain| ig.domain(domain));
    }
    if found.is_none()
        && let Some(model) = library.model()
    {
        found = name.and_then(|name| model.domain(name));
        if found.is_none() && is_supp {
            found = model.domain("SUPPQUAL");
        }
        if found.is_none() {
            found = domain.and_then(|domain| model.domain(domain));
        }
    }
    if found.is_none()
        && is_ap
        && let Some(parent) = entry.parent_domain()
    {
        found = ig.domain(parent);
        if found.is_none()
            && let Some(model) = library.model()
        {
            found = model.domain(parent);
        }
    }
    Ok(found.map(|domain| Cow::Owned(domain.class.clone())))
}

/// The dataset's byte size: the schema's `file_size` metadata parsed
/// as a non-negative decimal `i64`, or the explicit non-negative
/// size. Both sources must be individually valid and agree; an absent
/// pair yields [`MetadataInputError::MissingSize`], distinct from a
/// malformed or conflicting one.
pub(crate) fn submission_size(entry: DatasetEntry<'_>) -> Result<i64, MetadataInputError> {
    let schema_size = entry
        .schema()
        .and_then(|schema| schema.metadata().get("file_size"))
        .map(|text| parse_file_size(text.as_str()))
        .transpose()?;
    let explicit = match entry.file_size() {
        Some(size) if size < 0 => return Err(MetadataInputError::InvalidSize),
        other => other,
    };
    match (explicit, schema_size) {
        (Some(from_input), Some(from_schema)) if from_input != from_schema => {
            Err(MetadataInputError::ConflictingAttribute("file_size"))
        }
        (Some(size), _) | (None, Some(size)) => Ok(size),
        (None, None) => Err(MetadataInputError::MissingSize),
    }
}

/// Parses a non-negative decimal byte size.
fn parse_file_size(text: &str) -> Result<i64, MetadataInputError> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(MetadataInputError::InvalidSize);
    }
    text.parse::<i64>()
        .map_err(|_| MetadataInputError::InvalidSize)
}

/// A capacity failure inside a metadata projection: arithmetic
/// overflow carries no usable byte counts, so report the saturated
/// sentinel like the other allocation-refusal paths.
fn metadata_capacity() -> MetadataInputError {
    EvaluationError::CapacityExceeded {
        resource: CapacityResource::WorkingSet,
        needed: usize::MAX,
        limit: usize::MAX,
    }
    .into()
}

/// A `Utf8` value buffer wider than `i32::MAX` bytes cannot be built:
/// report the Arrow offset bound as a capacity limit.
fn utf8_bound(needed: usize) -> MetadataInputError {
    EvaluationError::CapacityExceeded {
        resource: CapacityResource::WorkingSet,
        needed,
        limit: i32::MAX as usize,
    }
    .into()
}

/// Fixed allowance for one output batch beyond accounted payload and
/// buffer bytes: the shared schema, its fields, the array data
/// structs, and the `RecordBatch` itself.
const OUTPUT_BATCH_OVERHEAD_BYTES: usize = 1024;

/// One-row dataset metadata projection: nullable `dataset_name`
/// (`Utf8`, ASCII-uppercased) and nullable `dataset_size` (`Int64`).
/// Only the attributes flagged by `need_name`/`need_size` are
/// resolved — an unneeded attribute is a typed null and is never
/// read, so its absence or invalidity cannot fail the call.
///
/// A conservative working reservation covering the uppercased copy,
/// the Arrow value/offset/validity buffers, and the output structs is
/// taken before any allocation and returned inside the permit so the
/// caller keeps the allocation accounted.
pub(crate) fn dataset_metadata_batch(
    entry: DatasetEntry<'_>,
    need_name: bool,
    need_size: bool,
    budget: &Budget,
) -> Result<(RecordBatch, WorkingPermit), MetadataInputError> {
    let name = need_name.then(|| submission_name(entry)).transpose()?;
    let size = need_size.then(|| submission_size(entry)).transpose()?;
    let payload = name.map_or(0, str::len);
    if payload > i32::MAX as usize {
        return Err(utf8_bound(payload));
    }
    let estimate = OUTPUT_BATCH_OVERHEAD_BYTES
        .checked_add(payload.checked_mul(2).ok_or_else(|| metadata_capacity())?)
        .and_then(|bytes| {
            bytes.checked_add(
                2 * size_of::<i32>() + // Utf8 offsets for one row
                1 + // name validity bitmap
                size_of::<i64>() + // Int64 value
                1, // size validity bitmap
            )
        })
        .ok_or_else(|| metadata_capacity())?;
    let permit = budget.reserve_working(estimate)?;
    let names = StringArray::from(vec![name.map(str::to_ascii_uppercase)]);
    let sizes = Int64Array::from(vec![size]);
    let out = Arc::new(Schema::new(vec![
        Field::new("dataset_name", DataType::Utf8, true),
        Field::new("dataset_size", DataType::Int64, true),
    ]));
    let batch = RecordBatch::try_new(
        out,
        vec![Arc::new(names) as ArrayRef, Arc::new(sizes) as ArrayRef],
    )
    .map_err(|error| EvaluationError::Backend {
        reason: error.to_string(),
    })?;
    Ok((batch, permit))
}

/// Variable metadata projection in Arrow schema order: non-null
/// `variable_name` (`Utf8`), non-null `variable_order_number`
/// (`Int64`, 1-based), and nullable `variable_label` (`Utf8`, from
/// field `label` metadata — an explicit empty label stays an empty
/// string, an absent one stays null). A schema with no fields yields
/// a typed zero-row batch.
///
/// Name and label payload bytes are summed separately and checked
/// against the `Utf8` `i32` offset bound before a working reservation
/// is taken; the returned permit keeps the buffers accounted.
pub(crate) fn variable_metadata_batch(
    entry: DatasetEntry<'_>,
    budget: &Budget,
) -> Result<(RecordBatch, WorkingPermit), MetadataInputError> {
    let schema = entry.schema().ok_or(MetadataInputError::MissingSchema)?;
    let fields = schema.fields();
    let mut name_bytes = 0usize;
    let mut label_bytes = 0usize;
    for field in fields.iter() {
        name_bytes = name_bytes
            .checked_add(field.name().len())
            .ok_or_else(|| metadata_capacity())?;
        if let Some(label) = field.metadata().get("label") {
            label_bytes = label_bytes
                .checked_add(label.len())
                .ok_or_else(|| metadata_capacity())?;
        }
    }
    if name_bytes > i32::MAX as usize {
        return Err(utf8_bound(name_bytes));
    }
    if label_bytes > i32::MAX as usize {
        return Err(utf8_bound(label_bytes));
    }
    let rows = fields.len();
    let count = i64::try_from(rows).map_err(|_| metadata_capacity())?;
    let estimate = OUTPUT_BATCH_OVERHEAD_BYTES
        .checked_add(name_bytes)
        .and_then(|bytes| bytes.checked_add(label_bytes))
        .and_then(|bytes| {
            // Two Utf8 offset buffers plus validity bitmaps.
            rows.checked_add(1)
                .and_then(|slots| slots.checked_mul(2 * size_of::<i32>()))
                .and_then(|offsets| bytes.checked_add(offsets))
        })
        .and_then(|bytes| {
            rows.checked_mul(2)
                .and_then(|validity| bytes.checked_add(validity))
        })
        .and_then(|bytes| {
            // Int64 values plus validity bitmap.
            rows.checked_mul(size_of::<i64>())
                .and_then(|values| bytes.checked_add(values))
                .and_then(|bytes| bytes.checked_add(rows))
        })
        .ok_or_else(|| metadata_capacity())?;
    let permit = budget.reserve_working(estimate)?;
    let mut names = StringBuilder::with_capacity(rows, name_bytes);
    let mut labels = StringBuilder::with_capacity(rows, label_bytes);
    for field in fields {
        names.append_value(field.name());
        labels.append_option(field.metadata().get("label"));
    }
    let orders = Int64Array::from_iter_values(1..=count);
    let out = Arc::new(Schema::new(vec![
        Field::new("variable_name", DataType::Utf8, false),
        Field::new("variable_order_number", DataType::Int64, false),
        Field::new("variable_label", DataType::Utf8, true),
    ]));
    let batch = RecordBatch::try_new(
        out,
        vec![
            Arc::new(names.finish()) as ArrayRef,
            Arc::new(orders) as ArrayRef,
            Arc::new(labels.finish()) as ArrayRef,
        ],
    )
    .map_err(|error| EvaluationError::Backend {
        reason: error.to_string(),
    })?;
    Ok((batch, permit))
}

/// The `Variable Metadata Check against Define XML` projection: the
/// submitted schema's variable rows in Arrow field order left-joined
/// to `define_dataset` by exact `ItemDef.Name` — the three
/// [`variable_metadata_batch`] columns, then `define_variable_name`,
/// `define_variable_label`, `define_variable_origin_type` (nullable
/// `Utf8`), `define_variable_is_collected` (nullable `Boolean`), and
/// `define_variable_source_type` (nullable `Utf8`). A submitted
/// variable with no Define counterpart keeps typed nulls in the five
/// Define columns.
///
/// The base batch's arrays are re-adopted, so the single returned
/// [`WorkingPermit`] — grown before any new allocation — covers both
/// the base projection and the appended buffers; it must outlive
/// `batch`.
pub(crate) fn define_variable_metadata_batch(
    entry: DatasetEntry<'_>,
    define_dataset: &DefineDataset,
    budget: &Budget,
) -> Result<(RecordBatch, WorkingPermit), MetadataInputError> {
    let (base, mut permit) = variable_metadata_batch(entry, budget)?;
    let names = base
        .column(0)
        .as_any()
        .downcast_ref::<StringArray>()
        .expect("variable_metadata_batch declares variable_name Utf8");
    let rows = base.num_rows();

    // First pass sizes each appended Utf8 column exactly — i32
    // bounded — then the Boolean/null buffers and batch structs are
    // added to the base reservation before the second pass builds.
    let mut utf8_bytes = [0usize; 4];
    for row in 0..rows {
        let Some(variable) = define_dataset.variable_named(names.value(row)) else {
            continue;
        };
        let entries = [
            Some(variable.name()),
            variable.label(),
            variable.origin_type(),
            variable.source_type(),
        ];
        for (total, text) in utf8_bytes.iter_mut().zip(entries) {
            *total = total
                .checked_add(text.map_or(0, str::len))
                .ok_or_else(metadata_capacity)?;
        }
    }
    let offsets = rows
        .checked_add(1)
        .and_then(|n| n.checked_mul(size_of::<i32>()))
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(metadata_capacity)?;
    let mut estimate = offsets
        .checked_add(5usize.checked_mul(rows).ok_or_else(metadata_capacity)?)
        .and_then(|b| b.checked_add(OUTPUT_BATCH_OVERHEAD_BYTES))
        .ok_or_else(metadata_capacity)?;
    for &bytes in &utf8_bytes {
        if bytes > i32::MAX as usize {
            return Err(utf8_bound(bytes));
        }
        estimate = estimate.checked_add(bytes).ok_or_else(metadata_capacity)?;
    }
    permit.grow(estimate)?;

    let mut def_names = StringBuilder::with_capacity(rows, utf8_bytes[0]);
    let mut def_labels = StringBuilder::with_capacity(rows, utf8_bytes[1]);
    let mut def_origins = StringBuilder::with_capacity(rows, utf8_bytes[2]);
    let mut def_sources = StringBuilder::with_capacity(rows, utf8_bytes[3]);
    let mut collected = BooleanBuilder::with_capacity(rows);
    for row in 0..rows {
        match define_dataset.variable_named(names.value(row)) {
            Some(variable) => {
                def_names.append_value(variable.name());
                def_labels.append_option(variable.label());
                def_origins.append_option(variable.origin_type());
                def_sources.append_option(variable.source_type());
                collected.append_option(variable.is_collected());
            }
            None => {
                def_names.append_null();
                def_labels.append_null();
                def_origins.append_null();
                def_sources.append_null();
                collected.append_null();
            }
        }
    }
    let mut fields = base.schema().fields().to_vec();
    fields.extend([
        Arc::new(Field::new("define_variable_name", DataType::Utf8, true)),
        Arc::new(Field::new("define_variable_label", DataType::Utf8, true)),
        Arc::new(Field::new(
            "define_variable_origin_type",
            DataType::Utf8,
            true,
        )),
        Arc::new(Field::new(
            "define_variable_is_collected",
            DataType::Boolean,
            true,
        )),
        Arc::new(Field::new(
            "define_variable_source_type",
            DataType::Utf8,
            true,
        )),
    ]);
    let mut columns = base.columns().to_vec();
    columns.extend([
        Arc::new(def_names.finish()) as ArrayRef,
        Arc::new(def_labels.finish()) as ArrayRef,
        Arc::new(def_origins.finish()) as ArrayRef,
        Arc::new(collected.finish()) as ArrayRef,
        Arc::new(def_sources.finish()) as ArrayRef,
    ]);
    let batch = RecordBatch::try_new(Arc::new(Schema::new(fields)), columns).map_err(|error| {
        EvaluationError::Backend {
            reason: error.to_string(),
        }
    })?;
    Ok((batch, permit))
}

/// The submitted Arrow dtype's library `Char`/`Num` reading — every
/// other type (dates, Booleans, nested) reports no type.
pub(crate) fn submitted_data_type(data_type: &DataType) -> Option<&'static str> {
    match data_type {
        DataType::Utf8 | DataType::LargeUtf8 | DataType::Utf8View => Some("Char"),
        other if other.is_numeric() => Some("Num"),
        _ => None,
    }
}

/// The class's own `name` variable, or its `--{suffix}` wildcard
/// when `name` carries the domain prefix.
/// The resolved Library lookup context the variable projections
/// build once per document — the IG and model domains plus the
/// observational class's `model_class`/`findings`/`generic`
/// fallbacks, the canonical `--` prefix, and a reusable wildcard
/// key buffer. The wildcard reservation covers the largest field
/// name plus the `--` prefix; `variable` reuses the buffer per
/// lookup.
pub(crate) struct LibraryVariableSource<'a> {
    ig_domain: Option<&'a LibraryDomain>,
    model_domain: Option<&'a LibraryDomain>,
    model_class: Option<&'a LibraryClass>,
    findings: Option<&'a LibraryClass>,
    generic: Option<&'a LibraryClass>,
    domain_upper: String,
    wildcard: String,
    _permit: WorkingPermit,
}

impl<'a> LibraryVariableSource<'a> {
    /// Domain/class resolution once per document: the IG domain's
    /// declared class wins the observational selection, then the
    /// model domain's, then the entry's explicit class. `GENERAL
    /// OBSERVATIONS` is the source class of the last-resort roles —
    /// it applies only when an observational class was selected.
    /// `max_name_bytes` sizes the reusable wildcard buffer.
    pub(crate) fn new(
        library: &'a LibraryMetadata,
        domain: &str,
        class: Option<&str>,
        max_name_bytes: usize,
        budget: &Budget,
    ) -> Result<Self, MetadataInputError> {
        let _permit = budget.reserve_working(
            max_name_bytes
                .checked_add(2)
                .and_then(|bytes| bytes.checked_add(2 * domain.len()))
                .and_then(|bytes| bytes.checked_add(class.map_or(0, str::len)))
                .and_then(|bytes| bytes.checked_add(32))
                .ok_or_else(metadata_capacity)?,
        )?;
        let model = library.model();
        let supplemental = crate::reference::library::is_supplemental_domain_code(domain);
        let ig_domain = library.ig().domain(domain).or_else(|| {
            supplemental
                .then(|| library.ig().domain("SUPPQUAL"))
                .flatten()
        });
        let model_domain = model.and_then(|model| {
            model
                .domain(domain)
                .or_else(|| supplemental.then(|| model.domain("SUPPQUAL")).flatten())
        });
        let class_name = crate::reference::library::variable_class(ig_domain, model_domain, class);
        let observational = crate::reference::library::observational_class(class_name);
        Ok(Self {
            ig_domain,
            model_domain,
            model_class: observational.and_then(|class| model?.class(class)),
            findings: observational
                .filter(|class| class.eq_ignore_ascii_case("FINDINGS ABOUT"))
                .and_then(|_| model?.class("FINDINGS")),
            generic: observational.and_then(|_| model?.class("GENERAL OBSERVATIONS")),
            domain_upper: domain.to_ascii_uppercase(),
            wildcard: String::with_capacity(max_name_bytes.checked_add(2).unwrap_or(usize::MAX)),
            _permit,
        })
    }

    /// One variable name's lookup precedence — the IG domain's
    /// record, then the model domain's, then the observational
    /// class's, then `FINDINGS` for a `FINDINGS ABOUT` class, then
    /// `GENERAL OBSERVATIONS` filtered to Identifier/Timing roles;
    /// each class lookup retries the name under the `--` wildcard.
    pub(crate) fn variable(&mut self, name: &str) -> Option<&'a LibraryVariable> {
        self.ig_domain
            .and_then(|domain| domain.variable(name))
            .or_else(|| self.model_domain.and_then(|domain| domain.variable(name)))
            .or_else(|| {
                self.model_class.and_then(|class| {
                    class_variable(class, name, &self.domain_upper, &mut self.wildcard)
                })
            })
            .or_else(|| {
                self.findings.and_then(|class| {
                    class_variable(class, name, &self.domain_upper, &mut self.wildcard)
                })
            })
            .or_else(|| {
                self.generic
                    .and_then(|class| {
                        class_variable(class, name, &self.domain_upper, &mut self.wildcard)
                    })
                    .filter(|variable| {
                        matches!(
                            variable.role.as_deref(),
                            Some("Identifier") | Some("Timing")
                        )
                    })
            })
    }
}

fn class_variable<'a>(
    class: &'a LibraryClass,
    name: &str,
    domain_upper: &str,
    wildcard: &mut String,
) -> Option<&'a LibraryVariable> {
    if let Some(variable) = class.variable(name) {
        return Some(variable);
    }
    let suffix = name
        .strip_prefix(domain_upper)
        .filter(|suffix| !suffix.is_empty())?;
    wildcard.clear();
    wildcard.push_str("--");
    wildcard.push_str(suffix);
    class.variable(wildcard)
}

/// The `Variable Metadata Check against Library Metadata` projection:
/// the submitted schema's variable rows in Arrow field order resolved
/// against the loaded CDISC Library — the [`variable_metadata_batch`]
/// columns plus `variable_data_type` (`Char`/`Num`/null) and the
/// `library_variable_*` columns. A wildcard match reports the submitted
/// `variable_name`, not the `--` placeholder; a variable with no library
/// counterpart keeps typed nulls (an ordinary miss, not an input failure).
///
/// The returned [`WorkingPermit`] covers both the base projection and the
/// appended buffers; it must outlive `batch`.
pub(crate) fn library_variable_metadata_batch(
    entry: DatasetEntry<'_>,
    library: &LibraryMetadata,
    budget: &Budget,
) -> Result<(RecordBatch, WorkingPermit), MetadataInputError> {
    let domain = entry
        .domain()
        .filter(|name| !name.is_empty())
        .ok_or(MetadataInputError::MissingDomain)?;
    let schema = entry.schema().ok_or(MetadataInputError::MissingSchema)?;
    let (base, mut permit) = variable_metadata_batch(entry, budget)?;
    let fields = schema.fields();
    let rows = base.num_rows();

    // The scratch reservation covers the per-field lookup vector;
    // the source's own reservation holds the reused `--` wildcard
    // key buffer and the domain/class key normalizations.
    let max_name = fields
        .iter()
        .map(|field| field.name().len())
        .max()
        .unwrap_or(0);
    let _lookup_scratch = budget.reserve_working(
        rows.checked_mul(size_of::<Option<&LibraryVariable>>())
            .ok_or_else(metadata_capacity)?,
    )?;
    let mut source = LibraryVariableSource::new(library, domain, entry.class(), max_name, budget)?;
    let mut lookups: Vec<Option<&LibraryVariable>> = Vec::with_capacity(rows);
    for field in fields.iter() {
        lookups.push(source.variable(field.name()));
    }

    // First pass sums each appended Utf8 column's payload exactly —
    // i32 bounded — then offsets, validity bitmaps, the Int64
    // values, and batch header grow the base reservation before the
    // second pass builds.
    let mut utf8_bytes = [0usize; 6];
    for (index, field) in fields.iter().enumerate() {
        let entries = [
            submitted_data_type(field.data_type()),
            lookups[index].map(|_| field.name().as_str()),
            lookups[index].and_then(|variable| variable.label.as_deref()),
            lookups[index].and_then(|variable| variable.data_type.as_deref()),
            lookups[index].and_then(|variable| variable.role.as_deref()),
            lookups[index].and_then(|variable| variable.core.as_deref()),
        ];
        for (total, text) in utf8_bytes.iter_mut().zip(entries) {
            *total = total
                .checked_add(text.map_or(0, str::len))
                .ok_or_else(metadata_capacity)?;
        }
    }
    let mut estimate = rows
        .checked_add(1)
        .and_then(|n| n.checked_mul(size_of::<i32>()))
        .and_then(|n| n.checked_mul(6)) // six Utf8 offset buffers
        .and_then(|b| {
            7usize
                .checked_mul(rows)
                .and_then(|validity| b.checked_add(validity))
        })
        .and_then(|b| {
            rows.checked_mul(size_of::<i64>())
                .and_then(|values| b.checked_add(values))
        })
        .and_then(|b| b.checked_add(OUTPUT_BATCH_OVERHEAD_BYTES))
        .ok_or_else(metadata_capacity)?;
    for &bytes in &utf8_bytes {
        if bytes > i32::MAX as usize {
            return Err(utf8_bound(bytes));
        }
        estimate = estimate.checked_add(bytes).ok_or_else(metadata_capacity)?;
    }
    permit.grow(estimate)?;

    let mut data_types = StringBuilder::with_capacity(rows, utf8_bytes[0]);
    let mut lib_names = StringBuilder::with_capacity(rows, utf8_bytes[1]);
    let mut lib_labels = StringBuilder::with_capacity(rows, utf8_bytes[2]);
    let mut lib_data_types = StringBuilder::with_capacity(rows, utf8_bytes[3]);
    let mut lib_roles = StringBuilder::with_capacity(rows, utf8_bytes[4]);
    let mut lib_cores = StringBuilder::with_capacity(rows, utf8_bytes[5]);
    let mut lib_ordinals = Int64Builder::with_capacity(rows);
    for (index, field) in fields.iter().enumerate() {
        data_types.append_option(submitted_data_type(field.data_type()));
        match lookups[index] {
            Some(variable) => {
                lib_names.append_value(field.name());
                lib_labels.append_option(variable.label.as_deref());
                lib_data_types.append_option(variable.data_type.as_deref());
                lib_roles.append_option(variable.role.as_deref());
                lib_cores.append_option(variable.core.as_deref());
                lib_ordinals.append_value(i64::from(variable.ordinal));
            }
            None => {
                lib_names.append_null();
                lib_labels.append_null();
                lib_data_types.append_null();
                lib_roles.append_null();
                lib_cores.append_null();
                lib_ordinals.append_null();
            }
        }
    }
    let mut out_fields = base.schema().fields().to_vec();
    out_fields.extend([
        Arc::new(Field::new("variable_data_type", DataType::Utf8, true)),
        Arc::new(Field::new("library_variable_name", DataType::Utf8, true)),
        Arc::new(Field::new("library_variable_label", DataType::Utf8, true)),
        Arc::new(Field::new(
            "library_variable_data_type",
            DataType::Utf8,
            true,
        )),
        Arc::new(Field::new("library_variable_role", DataType::Utf8, true)),
        Arc::new(Field::new("library_variable_core", DataType::Utf8, true)),
        Arc::new(Field::new(
            "library_variable_order_number",
            DataType::Int64,
            true,
        )),
    ]);
    let mut columns = base.columns().to_vec();
    columns.extend([
        Arc::new(data_types.finish()) as ArrayRef,
        Arc::new(lib_names.finish()) as ArrayRef,
        Arc::new(lib_labels.finish()) as ArrayRef,
        Arc::new(lib_data_types.finish()) as ArrayRef,
        Arc::new(lib_roles.finish()) as ArrayRef,
        Arc::new(lib_cores.finish()) as ArrayRef,
        Arc::new(lib_ordinals.finish()) as ArrayRef,
    ]);
    let batch =
        RecordBatch::try_new(Arc::new(Schema::new(out_fields)), columns).map_err(|error| {
            EvaluationError::Backend {
                reason: error.to_string(),
            }
        })?;
    Ok((batch, permit))
}

/// Whether every cell of `array` is empty for the
/// `variable_is_empty` flag: null or empty text for the adopted
/// string types, null-only for every other type — numeric `0` and
/// `false` are data, never empty.
fn column_all_empty(array: &dyn Array) -> bool {
    match array.data_type() {
        DataType::Utf8 => array
            .as_any()
            .downcast_ref::<StringArray>()
            .expect("Utf8 array")
            .iter()
            .all(|cell| cell.is_none_or(str::is_empty)),
        DataType::LargeUtf8 => array
            .as_any()
            .downcast_ref::<LargeStringArray>()
            .expect("LargeUtf8 array")
            .iter()
            .all(|cell| cell.is_none_or(str::is_empty)),
        DataType::Utf8View => array
            .as_any()
            .downcast_ref::<StringViewArray>()
            .expect("Utf8View array")
            .iter()
            .all(|cell| cell.is_none_or(str::is_empty)),
        _ => array.null_count() == array.len(),
    }
}

/// The `Variable Metadata Check against Define XML and Library
/// Metadata` projection: one row per variable either side expects —
/// the submitted schema's fields first in Arrow order, then the
/// `ItemGroupDef`'s Define-only names. Union rows carry the
/// [`library_variable_metadata_batch`] columns, the `define_variable_*`
/// columns, `variable_is_empty`, and the internal
/// `__variable_identity`/`__submitted_variable` columns (not declarable
/// by a Check or Output).
///
/// Define-only rows keep `variable_name`/`variable_order_number` and
/// `variable_is_empty` null. For a submitted column `variable_is_empty`
/// is `true` only when every cell is null or empty text; non-text types
/// count nulls only (numeric zero and `false` are data). A missing body
/// never becomes empty rows — the caller resolves `contents` first.
#[allow(clippy::too_many_lines)]
pub(crate) fn variable_define_library_batch(
    entry: DatasetEntry<'_>,
    define_dataset: &DefineDataset,
    library: &LibraryMetadata,
    contents: Option<&[RecordBatch]>,
    budget: &Budget,
) -> Result<(RecordBatch, WorkingPermit), MetadataInputError> {
    let schema = entry.schema().ok_or(MetadataInputError::MissingSchema)?;
    let submitted = schema.fields().len();

    // Duplicate submitted Arrow names would silently first-win the
    // `__variable_identity` join — reject them before projecting.
    let _seen_scratch = budget.reserve_working(
        crate::check::table_checks::map_bytes::<&str, ()>(submitted)?,
    )?;
    let mut seen = HashSet::with_capacity(submitted);
    for field in schema.fields() {
        if !seen.insert(field.name().as_str()) {
            return Err(MetadataInputError::Evaluation(
                EvaluationError::AmbiguousColumn {
                    name: field.name().clone(),
                },
            ));
        }
    }

    // The union schema keeps submitted fields first and appends one
    // nullable `Null` field per Define-only ItemRef name — enough
    // for the Library projection to place the row without
    // inheriting any submitted attributes. Size the field vector's
    // slots and every generated field's `Arc`/`Field`/name payload
    // over the borrowed Define iterator first, then reserve before
    // anything is allocated.
    let extras = || {
        define_dataset
            .variables()
            .iter()
            .filter(|variable| !seen.contains(variable.name()))
    };
    let extra_count = extras().count();
    let union_bytes = submitted
        .checked_add(extra_count)
        .and_then(|count| count.checked_mul(size_of::<Arc<Field>>()))
        .and_then(|slots| {
            extras().try_fold(slots, |bytes, variable| {
                size_of::<Field>()
                    .checked_add(variable.name().len())
                    .and_then(|field| field.checked_add(2 * size_of::<usize>()))
                    .and_then(|field| bytes.checked_add(field))
            })
        })
        .ok_or_else(metadata_capacity)?;
    let _union_scratch = budget.reserve_working(union_bytes)?;
    let mut union_fields = Vec::with_capacity(submitted + extra_count);
    union_fields.extend(schema.fields().iter().cloned());
    for variable in define_dataset.variables() {
        if seen.contains(variable.name()) {
            continue;
        }
        union_fields.push(Arc::new(Field::new(variable.name(), DataType::Null, true)));
    }
    let union = Schema::new(union_fields);
    let mut union_entry = DatasetEntry::new(entry.id()).with_schema(&union);
    if let Some(domain) = entry.domain() {
        union_entry = union_entry.with_domain(domain);
    }
    if let Some(class) = entry.class() {
        union_entry = union_entry.with_class(class);
    }
    let (base, mut permit) = library_variable_metadata_batch(union_entry, library, budget)?;
    let rows = base.num_rows();
    let names = base
        .column(0)
        .as_any()
        .downcast_ref::<StringArray>()
        .expect("variable_metadata_batch declares variable_name Utf8");

    // `variable_is_empty` reads the loaded table only when supplied;
    // a supplied table must carry the submitted schema's declared
    // field list — schema-level metadata may differ on external
    // sources.
    let mut empty: Option<Vec<bool>> = None;
    if let Some(batches) = contents {
        crate::check::engine::validate_table(batches).map_err(MetadataInputError::Evaluation)?;
        if !crate::check::engine::declared_schema_matches(batches[0].schema().as_ref(), schema) {
            return Err(MetadataInputError::Evaluation(
                EvaluationError::InvalidDefinition {
                    reason:
                        "the dataset table's field list does not match the submitted Arrow schema"
                            .to_string(),
                },
            ));
        }
        let _empty_scratch = budget.reserve_working(submitted)?;
        let mut flags = Vec::with_capacity(submitted);
        for index in 0..submitted {
            flags.push(
                batches
                    .iter()
                    .all(|batch| column_all_empty(batch.column(index).as_ref())),
            );
        }
        empty = Some(flags);
    }

    // First pass sizes the rebuilt `variable_name` payload and the
    // five appended Define Utf8 columns exactly — i32 bounded — then
    // offset/validity buffers, the Boolean bitmaps, the Int64
    // values, and batch header grow the base reservation.
    let mut utf8_bytes = [0usize; 6];
    let mut rebuilt_name_bytes = 0usize;
    for row in 0..rows {
        if row < submitted {
            rebuilt_name_bytes = rebuilt_name_bytes
                .checked_add(names.value(row).len())
                .ok_or_else(metadata_capacity)?;
        }
        let Some(variable) = define_dataset.variable_named(names.value(row)) else {
            continue;
        };
        let entries = [
            Some(variable.name()),
            variable.label(),
            variable.origin_type(),
            variable.role(),
            variable.has_no_data(),
        ];
        for (total, text) in utf8_bytes.iter_mut().zip(entries) {
            *total = total
                .checked_add(text.map_or(0, str::len))
                .ok_or_else(metadata_capacity)?;
        }
    }
    utf8_bytes[5] = rebuilt_name_bytes;
    let offsets = rows
        .checked_add(1)
        .and_then(|n| n.checked_mul(size_of::<i32>()))
        .and_then(|n| n.checked_mul(6))
        .ok_or_else(metadata_capacity)?;
    let mut estimate = 8usize
        .checked_mul(rows)
        .and_then(|bitmaps| offsets.checked_add(bitmaps))
        .and_then(|bytes| {
            rows.checked_mul(size_of::<i64>())
                .and_then(|values| bytes.checked_add(values))
                .and_then(|bytes| bytes.checked_add(rows))
        })
        .and_then(|bytes| bytes.checked_add(OUTPUT_BATCH_OVERHEAD_BYTES))
        .ok_or_else(metadata_capacity)?;
    for &bytes in &utf8_bytes {
        if bytes > i32::MAX as usize {
            return Err(utf8_bound(bytes));
        }
        estimate = estimate.checked_add(bytes).ok_or_else(metadata_capacity)?;
    }
    permit.grow(estimate)?;

    // `variable_name`/`variable_order_number` carry the submitted
    // rows' values and null for the appended Define-only rows; the
    // union names stay authoritative on `__variable_identity`.
    let mut rebuilt_names = StringBuilder::with_capacity(rows, rebuilt_name_bytes);
    let mut rebuilt_orders = Int64Builder::with_capacity(rows);
    let mut def_names = StringBuilder::with_capacity(rows, utf8_bytes[0]);
    let mut def_labels = StringBuilder::with_capacity(rows, utf8_bytes[1]);
    let mut def_origins = StringBuilder::with_capacity(rows, utf8_bytes[2]);
    let mut def_roles = StringBuilder::with_capacity(rows, utf8_bytes[3]);
    let mut def_has_no_data = StringBuilder::with_capacity(rows, utf8_bytes[4]);
    let mut collected = BooleanBuilder::with_capacity(rows);
    let mut is_empty = BooleanBuilder::with_capacity(rows);
    let mut submitted_flag = BooleanBuilder::with_capacity(rows);
    for row in 0..rows {
        submitted_flag.append_value(row < submitted);
        if row < submitted {
            rebuilt_names.append_value(names.value(row));
            rebuilt_orders.append_value(i64::try_from(row + 1).map_err(|_| metadata_capacity())?);
            match &empty {
                Some(flags) => is_empty.append_value(flags[row]),
                None => is_empty.append_null(),
            }
        } else {
            rebuilt_names.append_null();
            rebuilt_orders.append_null();
            is_empty.append_null();
        }
        match define_dataset.variable_named(names.value(row)) {
            Some(variable) => {
                def_names.append_value(variable.name());
                def_labels.append_option(variable.label());
                def_origins.append_option(variable.origin_type());
                collected.append_option(variable.is_collected());
                def_roles.append_option(variable.role());
                def_has_no_data.append_option(variable.has_no_data());
            }
            None => {
                def_names.append_null();
                def_labels.append_null();
                def_origins.append_null();
                collected.append_null();
                def_roles.append_null();
                def_has_no_data.append_null();
            }
        }
    }
    let mut out_fields = base.schema().fields().to_vec();
    out_fields[0] = Arc::new(Field::new("variable_name", DataType::Utf8, true));
    out_fields[1] = Arc::new(Field::new("variable_order_number", DataType::Int64, true));
    out_fields.extend([
        Arc::new(Field::new("define_variable_name", DataType::Utf8, true)),
        Arc::new(Field::new("define_variable_label", DataType::Utf8, true)),
        Arc::new(Field::new(
            "define_variable_origin_type",
            DataType::Utf8,
            true,
        )),
        Arc::new(Field::new(
            "define_variable_is_collected",
            DataType::Boolean,
            true,
        )),
        Arc::new(Field::new("define_variable_role", DataType::Utf8, true)),
        Arc::new(Field::new(
            "define_variable_has_no_data",
            DataType::Utf8,
            true,
        )),
        Arc::new(Field::new("variable_is_empty", DataType::Boolean, true)),
        Arc::new(Field::new("__variable_identity", DataType::Utf8, false)),
        Arc::new(Field::new("__submitted_variable", DataType::Boolean, false)),
    ]);
    // `__variable_identity` shares the base projection's names
    // array, captured before the submitted-only rebuild replaces
    // `columns[0]`.
    let identity = Arc::clone(base.column(0));
    let mut columns = base.columns().to_vec();
    columns[0] = Arc::new(rebuilt_names.finish()) as ArrayRef;
    columns[1] = Arc::new(rebuilt_orders.finish()) as ArrayRef;
    columns.extend([
        Arc::new(def_names.finish()) as ArrayRef,
        Arc::new(def_labels.finish()) as ArrayRef,
        Arc::new(def_origins.finish()) as ArrayRef,
        Arc::new(collected.finish()) as ArrayRef,
        Arc::new(def_roles.finish()) as ArrayRef,
        Arc::new(def_has_no_data.finish()) as ArrayRef,
        Arc::new(is_empty.finish()) as ArrayRef,
        identity,
        Arc::new(submitted_flag.finish()) as ArrayRef,
    ]);
    let batch =
        RecordBatch::try_new(Arc::new(Schema::new(out_fields)), columns).map_err(|error| {
            EvaluationError::Backend {
                reason: error.to_string(),
            }
        })?;
    Ok((batch, permit))
}

/// Define Item metadata projection for `Define Item Metadata Check
/// against Library Metadata`: one row per `ItemGroupDef` `ItemRef` in
/// declaration order, built schema-only — a synthetic schema of
/// `Null`-typed Define-variable fields feeds the shared Library
/// projection, whose `library_variable_*` columns carry over while the
/// Define Item columns replace the submitted-side ones.
/// `define_variable_ccode` projects null for a dangling or C-code-less
/// codelist; `define_variable_codelist_coded_codes` lists the C-coded
/// terms in normalized order (empty codes kept, no dedup) and projects
/// an empty list, not null, when none exist.
pub(crate) fn define_item_library_batch(
    entry: DatasetEntry<'_>,
    define: &DefineMetadata,
    define_dataset: &DefineDataset,
    library: &LibraryMetadata,
    budget: &Budget,
) -> Result<(RecordBatch, WorkingPermit), MetadataInputError> {
    let variables = define_dataset.variables();
    let rows = variables.len();

    // The synthetic schema — one `Null` field per ItemRef name in
    // declaration order — reserved before it is allocated. Its
    // fields feed the Library lookup only; they never reach the
    // output.
    let schema_bytes = rows
        .checked_mul(size_of::<Arc<Field>>())
        .and_then(|slots| {
            variables.iter().try_fold(slots, |bytes, variable| {
                size_of::<Field>()
                    .checked_add(variable.name().len())
                    .and_then(|field| field.checked_add(2 * size_of::<usize>()))
                    .and_then(|field| bytes.checked_add(field))
            })
        })
        .ok_or_else(metadata_capacity)?;
    let _schema_scratch = budget.reserve_working(schema_bytes)?;
    let mut schema_fields = Vec::with_capacity(rows);
    for variable in variables {
        schema_fields.push(Field::new(variable.name(), DataType::Null, true));
    }
    let schema = Schema::new(schema_fields);
    let mut scoped = DatasetEntry::new(entry.id()).with_schema(&schema);
    if let Some(domain) = entry.domain() {
        scoped = scoped.with_domain(domain);
    }
    if let Some(class) = entry.class() {
        scoped = scoped.with_class(class);
    }
    let (base, permit) = library_variable_metadata_batch(scoped, library, budget)?;
    build_define_item_batch(define, define_dataset, Some(base), permit)
}

/// Define Item metadata projection for `Define Item Metadata
/// Check`: one row per `ItemGroupDef` `ItemRef` in declaration
/// order, built schema-only — the entry needs no Arrow schema,
/// table body, or Library. The eight Define columns match the
/// Library-joined projection; the ninth,
/// `define_variable_codelist_coded_values`, joins the referenced
/// CodeList's `CodedValue`s with `,` and no spaces in declaration
/// order — duplicate and empty tokens kept, no alias names — while
/// a missing `CodeListRef` or unknown target projects null and a
/// present codelist with zero terms projects the explicit empty
/// string.
pub(crate) fn define_item_batch(
    define: &DefineMetadata,
    define_dataset: &DefineDataset,
    budget: &Budget,
) -> Result<(RecordBatch, WorkingPermit), MetadataInputError> {
    // No shared base contributes rows — the projection grows from a
    // zero working reservation.
    let permit = budget.reserve_working(0)?;
    build_define_item_batch(define, define_dataset, None, permit)
}

/// Shared Define Item projection: one row per `group`'s `ItemRef`
/// in declaration order carrying the eight Define-XML attribute
/// columns. `library_base` is the six-column tail of the Library
/// variable projection when the rule joins the Library (`Some`),
/// or `None` for the Define-only projection, which appends the
/// joined `define_variable_codelist_coded_values` column instead.
fn build_define_item_batch(
    define: &DefineMetadata,
    group: &DefineDataset,
    library_base: Option<RecordBatch>,
    mut permit: WorkingPermit,
) -> Result<(RecordBatch, WorkingPermit), MetadataInputError> {
    let variables = group.variables();
    let rows = variables.len();
    let joined_values = library_base.is_none();

    // First pass sizes the six Utf8 Define columns' payloads and the
    // list child elements exactly — i32-bounded text — plus the
    // joined coded-values payload and its widest row.
    let mut utf8_bytes = [0usize; 6];
    let mut code_count = 0usize;
    let mut codes_bytes = 0usize;
    let mut joined_bytes = 0usize;
    let mut max_joined_row = 0usize;
    let grow = |total: &mut usize, len: usize| -> Result<(), MetadataInputError> {
        *total = total.checked_add(len).ok_or_else(metadata_capacity)?;
        Ok(())
    };
    for variable in variables {
        grow(&mut utf8_bytes[0], variable.name().len())?;
        grow(&mut utf8_bytes[1], variable.label().map_or(0, str::len))?;
        grow(
            &mut utf8_bytes[2],
            variable.origin_type().map_or(0, str::len),
        )?;
        grow(&mut utf8_bytes[3], variable.role().map_or(0, str::len))?;
        grow(
            &mut utf8_bytes[4],
            variable.has_no_data().map_or(0, str::len),
        )?;
        let codelist = variable.codelist_oid().and_then(|oid| define.codelist(oid));
        if let Some(codelist) = codelist {
            grow(&mut utf8_bytes[5], codelist.ccode().map_or(0, str::len))?;
            let mut row_bytes = 0usize;
            for item in codelist.items() {
                if let Some(code) = item.ccode() {
                    code_count = code_count.checked_add(1).ok_or_else(metadata_capacity)?;
                    grow(&mut codes_bytes, code.len())?;
                }
                if joined_values {
                    grow(&mut row_bytes, item.coded_value().len())?;
                }
            }
            if joined_values {
                grow(&mut row_bytes, codelist.items().len().saturating_sub(1))?;
                grow(&mut joined_bytes, row_bytes)?;
                if row_bytes > max_joined_row {
                    max_joined_row = row_bytes;
                }
            }
        }
    }
    // Output fields: the eight Define columns plus the joined
    // coded-values column (Define-only) or the six borrowed Library
    // columns; buffers are the Utf8 offsets/validity/payload, the
    // Boolean bitmap, and the list's outer offsets/validity plus its
    // child string array.
    let utf8_columns = if joined_values { 7 } else { 6 };
    let field_count: usize = if joined_values { 9 } else { 14 };
    let utf8_offsets = rows
        .checked_add(1)
        .and_then(|count| count.checked_mul(size_of::<i32>()))
        .and_then(|offsets| offsets.checked_mul(utf8_columns))
        .ok_or_else(metadata_capacity)?;
    let list_offsets = rows
        .checked_add(1)
        .and_then(|count| count.checked_mul(size_of::<i32>()))
        .ok_or_else(metadata_capacity)?;
    let child_offsets = code_count
        .checked_add(1)
        .and_then(|count| count.checked_mul(size_of::<i32>()))
        .ok_or_else(metadata_capacity)?;
    let bitmaps = rows
        .checked_add(8)
        .and_then(|count| count.checked_mul(utf8_columns + 3))
        .ok_or_else(metadata_capacity)?; // utf8 + bool + list outer + child
    let mut estimate = OUTPUT_BATCH_OVERHEAD_BYTES
        .checked_add(utf8_offsets)
        .and_then(|bytes| bytes.checked_add(list_offsets))
        .and_then(|bytes| bytes.checked_add(child_offsets))
        .and_then(|bytes| bytes.checked_add(bitmaps))
        .and_then(|bytes| bytes.checked_add(codes_bytes))
        .and_then(|bytes| bytes.checked_add(joined_bytes))
        .and_then(|bytes| {
            field_count
                .checked_mul(size_of::<Arc<Field>>() + size_of::<Field>())
                .and_then(|fields| bytes.checked_add(fields))
        })
        .ok_or_else(metadata_capacity)?;
    for &bytes in &utf8_bytes {
        if bytes > i32::MAX as usize {
            return Err(utf8_bound(bytes));
        }
        estimate = estimate.checked_add(bytes).ok_or_else(metadata_capacity)?;
    }
    // The list's child offsets and the joined payload are
    // i32-bounded like the Utf8 columns — bounded before the
    // builders allocate.
    if joined_bytes > i32::MAX as usize {
        return Err(utf8_bound(joined_bytes));
    }
    if code_count > i32::MAX as usize || codes_bytes > i32::MAX as usize {
        return Err(utf8_bound(code_count.max(codes_bytes)));
    }
    permit.grow(estimate)?;
    // The join scratch holds one row's joined values at a time —
    // reserved before its `String` allocates.
    permit.grow(max_joined_row)?;

    let mut names = StringBuilder::with_capacity(rows, utf8_bytes[0]);
    let mut labels = StringBuilder::with_capacity(rows, utf8_bytes[1]);
    let mut origins = StringBuilder::with_capacity(rows, utf8_bytes[2]);
    let mut collected = BooleanBuilder::with_capacity(rows);
    let mut roles = StringBuilder::with_capacity(rows, utf8_bytes[3]);
    let mut has_no_data = StringBuilder::with_capacity(rows, utf8_bytes[4]);
    let mut ccodes = StringBuilder::with_capacity(rows, utf8_bytes[5]);
    let mut coded_codes =
        ListBuilder::with_capacity(StringBuilder::with_capacity(code_count, codes_bytes), rows);
    let mut joined_builder =
        joined_values.then(|| StringBuilder::with_capacity(rows, joined_bytes));
    let mut joined = String::with_capacity(max_joined_row);
    for variable in variables {
        names.append_value(variable.name());
        match variable.label() {
            Some(label) => labels.append_value(label),
            None => labels.append_null(),
        }
        match variable.origin_type() {
            Some(origin) => origins.append_value(origin),
            None => origins.append_null(),
        }
        match variable.is_collected() {
            Some(flag) => collected.append_value(flag),
            None => collected.append_null(),
        }
        match variable.role() {
            Some(role) => roles.append_value(role),
            None => roles.append_null(),
        }
        match variable.has_no_data() {
            Some(text) => has_no_data.append_value(text),
            None => has_no_data.append_null(),
        }
        let codelist = variable.codelist_oid().and_then(|oid| define.codelist(oid));
        match codelist {
            Some(codelist) => {
                match codelist.ccode() {
                    Some(ccode) => ccodes.append_value(ccode),
                    None => ccodes.append_null(),
                }
                for item in codelist.items() {
                    if let Some(code) = item.ccode() {
                        coded_codes.values().append_value(code);
                    }
                }
                coded_codes.append(true);
                if let Some(builder) = joined_builder.as_mut() {
                    joined.clear();
                    for (index, item) in codelist.items().iter().enumerate() {
                        if index > 0 {
                            joined.push(',');
                        }
                        joined.push_str(item.coded_value());
                    }
                    builder.append_value(&joined);
                }
            }
            None => {
                ccodes.append_null();
                coded_codes.append(false);
                if let Some(builder) = joined_builder.as_mut() {
                    builder.append_null();
                }
            }
        }
    }

    let mut out_fields: Vec<Arc<Field>> = vec![
        Arc::new(Field::new("define_variable_name", DataType::Utf8, false)),
        Arc::new(Field::new("define_variable_label", DataType::Utf8, true)),
        Arc::new(Field::new(
            "define_variable_origin_type",
            DataType::Utf8,
            true,
        )),
        Arc::new(Field::new(
            "define_variable_is_collected",
            DataType::Boolean,
            true,
        )),
        Arc::new(Field::new("define_variable_role", DataType::Utf8, true)),
        Arc::new(Field::new(
            "define_variable_has_no_data",
            DataType::Utf8,
            true,
        )),
        Arc::new(Field::new("define_variable_ccode", DataType::Utf8, true)),
        Arc::new(Field::new(
            "define_variable_codelist_coded_codes",
            DataType::List(Arc::new(Field::new("item", DataType::Utf8, true))),
            true,
        )),
    ];
    let mut columns: Vec<ArrayRef> = vec![
        Arc::new(names.finish()) as ArrayRef,
        Arc::new(labels.finish()) as ArrayRef,
        Arc::new(origins.finish()) as ArrayRef,
        Arc::new(collected.finish()) as ArrayRef,
        Arc::new(roles.finish()) as ArrayRef,
        Arc::new(has_no_data.finish()) as ArrayRef,
        Arc::new(ccodes.finish()) as ArrayRef,
        Arc::new(coded_codes.finish()) as ArrayRef,
    ];
    if let Some(base) = &library_base {
        // Columns 4.. of the Library projection are the six
        // `library_variable_*` attributes — borrowed as shared
        // arrays; their field Arcs carry the canonical output names.
        out_fields.extend(base.schema().fields()[4..].iter().cloned());
        columns.extend(base.columns()[4..].iter().cloned());
    } else {
        out_fields.push(Arc::new(Field::new(
            "define_variable_codelist_coded_values",
            DataType::Utf8,
            true,
        )));
        columns.push(Arc::new(
            joined_builder
                .expect("the Define-only projection built its join builder")
                .finish(),
        ) as ArrayRef);
    }
    let batch =
        RecordBatch::try_new(Arc::new(Schema::new(out_fields)), columns).map_err(|error| {
            EvaluationError::Backend {
                reason: error.to_string(),
            }
        })?;
    Ok((batch, permit))
}

#[cfg(test)]
#[path = "metadata_tests.rs"]
mod tests;

/// The fixed typed columns a metadata rule type's projection
/// carries — the `MetaVariables.json` names adopted in `Check` and
/// `Outcome` positions.
pub(crate) fn metadata_columns(kind: MetadataRuleKind) -> &'static [&'static str] {
    match kind {
        MetadataRuleKind::Dataset => &["dataset_name", "dataset_size"],
        MetadataRuleKind::Variable => &["variable_name", "variable_order_number", "variable_label"],
        MetadataRuleKind::VariableDefine => &[
            "variable_name",
            "variable_order_number",
            "variable_label",
            "define_variable_name",
            "define_variable_label",
            "define_variable_origin_type",
            "define_variable_is_collected",
            "define_variable_source_type",
        ],
        MetadataRuleKind::VariableLibrary => &[
            "variable_name",
            "variable_order_number",
            "variable_label",
            "variable_data_type",
            "library_variable_name",
            "library_variable_label",
            "library_variable_data_type",
            "library_variable_role",
            "library_variable_core",
            "library_variable_order_number",
        ],
        MetadataRuleKind::VariableDefineLibrary => &[
            "variable_name",
            "variable_order_number",
            "variable_label",
            "variable_data_type",
            "library_variable_name",
            "library_variable_label",
            "library_variable_data_type",
            "library_variable_role",
            "library_variable_core",
            "library_variable_order_number",
            "define_variable_name",
            "define_variable_label",
            "define_variable_origin_type",
            "define_variable_is_collected",
            "define_variable_role",
            "define_variable_has_no_data",
            "variable_is_empty",
        ],
        MetadataRuleKind::DefineItem => &[
            "define_variable_name",
            "define_variable_label",
            "define_variable_origin_type",
            "define_variable_is_collected",
            "define_variable_role",
            "define_variable_has_no_data",
            "define_variable_ccode",
            "define_variable_codelist_coded_codes",
            "define_variable_codelist_coded_values",
        ],
        MetadataRuleKind::DefineItemLibrary => &[
            "define_variable_name",
            "define_variable_label",
            "define_variable_origin_type",
            "define_variable_is_collected",
            "define_variable_role",
            "define_variable_has_no_data",
            "define_variable_ccode",
            "define_variable_codelist_coded_codes",
            "library_variable_name",
            "library_variable_label",
            "library_variable_data_type",
            "library_variable_role",
            "library_variable_core",
            "library_variable_order_number",
        ],
        MetadataRuleKind::CellDefine => &[
            "variable_name",
            "variable_value",
            "row_number",
            "define_variable_name",
            "define_variable_label",
            "define_variable_origin_type",
            "define_variable_is_collected",
            "define_variable_ccode",
        ],
        // `library_variable_ccode_values` binds a candidate list to
        // the check's operand at evaluation time — it never projects
        // a column and is not an adopted output.
        MetadataRuleKind::CellLibrary => &[
            "variable_name",
            "variable_value",
            "row_number",
            "library_variable_ccode",
            "library_variable_ccode_values",
            "library_variable_codelist_value",
        ],
        // The submission-presence flag the `filename` check binds
        // to is internal — `filename` itself stays the exposed
        // column and output name.
        MetadataRuleKind::DomainPresenceDefine => &[
            "define_dataset_name",
            "define_dataset_has_no_data",
            "filename",
        ],
        // The data rows themselves carry the ItemGroupDef's key
        // attributes at `Record` sensitivity — the ordered key column
        // names and whether the declared key tuple is unique — or the
        // dataset's domain attributes at `Dataset` sensitivity: the
        // `domain` output alias and the raw `DOMAIN`/`--TERM` columns
        // the check's membership and presence leaves read, plus the
        // group's class and non-standard declarations.
        MetadataRuleKind::DatasetContentsDefine => &[
            "define_dataset_key_sequence",
            "define_key_sequence_is_unique",
            "domain",
            "DOMAIN",
            "--TERM",
            "define_dataset_class",
            "define_dataset_is_non_standard",
        ],
        // The submitted cells of the selected fields — the scanned
        // variable, its raw value, the original 1-based row, and the
        // submission dataset's declared name (`dataset_name`
        // projects only when the check or outputs read it).
        MetadataRuleKind::CellDatasetMetadata => &[
            "variable_name",
            "variable_value",
            "row_number",
            "dataset_name",
        ],
        // The submitted cells of the datatype-selected fields — the
        // scanned variable, its raw value, the original 1-based
        // row, the submitted `Char`/`Num` type, the declared
        // `length` field metadata, and the cell's own character
        // count.
        MetadataRuleKind::CellVariableMetadata => &[
            "variable_name",
            "variable_value",
            "row_number",
            "variable_data_type",
            "variable_length",
            "variable_value_length",
        ],
        // The sibling columns a VLM check reads and outputs are raw
        // submitted fields borrowed into the projection — only the
        // four fixed columns validate by name here.
        MetadataRuleKind::CellDefineVlm => &[
            "variable_name",
            "variable_value",
            "row_number",
            "define_vlm_ccode",
        ],
        // The global length summary: one row per schema field of
        // each eligible dataset — the projected lengths plus the
        // source's declared `dataset_name` and the synthetic
        // `filter_by_dataset` partition (the `DatasetEntry` id).
        // The three `$id` operation columns append at evaluation.
        MetadataRuleKind::GlobalVariableLength => &[
            "variable_name",
            "variable_data_type",
            "variable_length",
            "variable_max_value_length",
            "dataset_name",
            "filter_by_dataset",
        ],
    }
}

/// The fixed projection schema as engine metadata — projection
/// order and the `Int64`/`Utf8` type each column carries — for the
/// definition-time operator/column type check.
pub(crate) fn static_metadata_table(kind: MetadataRuleKind) -> engine::TableMetadata {
    engine::TableMetadata {
        name_to_index: metadata_columns(kind)
            .iter()
            .enumerate()
            .map(|(index, name)| (name.to_string(), index))
            .collect(),
        field_types: metadata_columns(kind)
            .iter()
            .map(|name| match *name {
                "dataset_size"
                | "variable_order_number"
                | "library_variable_order_number"
                | "variable_length"
                | "variable_max_value_length"
                | "variable_value_length" => DataType::Int64,
                "define_variable_is_collected" | "variable_is_empty" => DataType::Boolean,
                "define_dataset_has_no_data" | "define_key_sequence_is_unique" => DataType::Boolean,
                "define_variable_codelist_coded_codes" => {
                    DataType::List(Arc::new(Field::new("item", DataType::Utf8, true)))
                }
                _ => DataType::Utf8,
            })
            .collect(),
    }
}

impl MetadataRuleKind {
    /// Named text-list inputs supplied by the evaluator for this projection.
    pub(crate) fn has_text_list_input(self, name: &str) -> bool {
        self == Self::CellLibrary && name == "library_variable_ccode_values"
    }
}

/// Which submission-metadata projection a `Metadata` rule type
/// evaluates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MetadataRuleKind {
    /// `Dataset Metadata Check`: one row of typed dataset attributes.
    Dataset,
    /// `Variable Metadata Check`: one row per Arrow schema field.
    Variable,
    /// `Variable Metadata Check against Define XML`: one row per
    /// Arrow schema field, joined to the dataset's Define-XML
    /// `ItemGroupDef` variables.
    VariableDefine,
    /// `Variable Metadata Check against Library Metadata`: one row
    /// per Arrow schema field, joined to the CDISC Library's IG/model
    /// variable attributes.
    VariableLibrary,
    /// `Variable Metadata Check against Define XML and Library
    /// Metadata`: one row per submitted-or-Define-expected variable,
    /// joined to both the CDISC Library attributes and the
    /// ItemGroupDef's Define-XML attributes, plus each submitted
    /// column's all-empty flag.
    VariableDefineLibrary,
    /// `Define Item Metadata Check`: one row per `ItemGroupDef`
    /// `ItemRef` in declaration order, carrying the variable's
    /// Define-XML attributes — including its CodeList's C-coded
    /// terms as a list and its coded values as a joined string.
    DefineItem,
    /// `Define Item Metadata Check against Library Metadata`: one
    /// row per `ItemGroupDef` `ItemRef` in declaration order,
    /// carrying the variable's Define-XML attributes — including its
    /// CodeList's C-coded terms as a list — resolved against the
    /// CDISC Library's variable records.
    DefineItemLibrary,
    /// `Value Check against Define XML Variable`: one row per
    /// submitted (cell, variable) pair, carrying `variable_value`
    /// and the variable's Define-XML attributes.
    CellDefine,
    /// `Value Check against Library Metadata`: one row per
    /// submitted (cell, variable) pair on CT-linked variables,
    /// carrying `variable_value` and the variable's single linked
    /// CT codelist — its C-code, conditioned term values, and
    /// submission value.
    CellLibrary,
    /// `Domain Presence Check against Define XML`: one row per
    /// `ItemGroupDef` in declaration order, carrying the dataset's
    /// Define-XML name, its `def:HasNoData` collection flag, and the
    /// submitted file name — evaluated once per submission against
    /// the validated inventory, never per dataset.
    DomainPresenceDefine,
    /// `Global Value Check with Variable Metadata`: one summary row
    /// per schema field of every scope-eligible dataset —
    /// `variable_name`, its submitted `variable_data_type`, the
    /// declared `variable_length`, the measured
    /// `variable_max_value_length`, plus the source's
    /// `dataset_name` and `filter_by_dataset` partition — each row
    /// carrying the submission-wide `variable_length`/`max_value`
    /// aggregates for its variable.
    GlobalVariableLength,
    /// `Dataset Contents Check against Define XML`: the submitted
    /// rows themselves, carrying the `ItemGroupDef`'s `KeySequence`
    /// attributes — the ordered key column names and whether the
    /// declared key tuple is unique across the table.
    DatasetContentsDefine,
    /// `Value Check with Dataset Metadata`: the submitted cells of
    /// the schema-selected fields, carrying the cell's variable and
    /// the submission dataset's name.
    CellDatasetMetadata,
    /// `Value Check with Variable Metadata`: the submitted cells of
    /// the datatype-selected fields, carrying the cell's variable,
    /// its declared type/length, and the value's own length.
    CellVariableMetadata,
    /// `Value Check against Define XML VLM`: the submitted cells of
    /// the where-clause-selected rows of one variable's VLM items,
    /// carrying the item's codelist C-code and the sibling columns
    /// the where clause reads.
    CellDefineVlm,
}
