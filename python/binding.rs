use arrow_array::ffi::FFI_ArrowSchema;
use arrow_array::ffi_stream::{ArrowArrayStreamReader, FFI_ArrowArrayStream};
use arrow_array::{
    ArrayRef, Float64Array, Int64Array, RecordBatch, RecordBatchIterator, RecordBatchOptions,
    RecordBatchReader, Scalar, StructArray,
};
use arrow_schema::{Field, Schema};
use core_rs::{
    BasicMatch, Budget, CheckOutcome, Column, CtMetadata, CtTerm, DatasetEntry, DatasetFinding,
    DatasetKind, DateComponent, DateOperand, DefineMetadata, DefineVersion, DomainCondition,
    DomainResult, EqualityConversion, EvaluationError, ExecutionStatus, ExternalDictionary,
    ExternalDictionaryType, JoinType, LengthOperand, LibraryMetadata, LibraryVariable, ListOperand,
    LookupOptions, MeddraVersionOperand, Operand, Outcome, OutputValue, Plan, RecordFinding,
    ReferenceData, RowOrigin, Rule, RuleDiagnostic, RuleOperation, Scope, ScopeContext,
    Sensitivity, SortKey, StringOperand, SubmissionReport, TigSubstandard, VariableFinding,
    evaluate_custom_rule_on_submission, evaluate_rule_on_submission_with_references,
};
use pyo3::exceptions::{PyOSError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyCapsule, PyCapsuleMethods, PyDict, PyList, PyString, PyTuple};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

#[pymodule]
fn _core_rs(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(_evaluate_rule, module)?)?;
    module.add_function(wrap_pyfunction!(_read_dataset, module)?)?;
    module.add_function(wrap_pyfunction!(_domain_table, module)?)?;
    module.add_function(wrap_pyfunction!(_comparison, module)?)?;
    module.add_function(wrap_pyfunction!(_presence, module)?)?;
    module.add_function(wrap_pyfunction!(_from_outcome, module)?)?;
    module.add_function(wrap_pyfunction!(_regex, module)?)?;
    module.add_function(wrap_pyfunction!(_membership, module)?)?;
    module.add_function(wrap_pyfunction!(_membership_set, module)?)?;
    module.add_function(wrap_pyfunction!(_membership_distinct, module)?)?;
    module.add_function(wrap_pyfunction!(_membership_distinct_array, module)?)?;
    module.add_function(wrap_pyfunction!(_string, module)?)?;
    module.add_function(wrap_pyfunction!(_grouped_contains, module)?)?;
    module.add_function(wrap_pyfunction!(_grouped_contains_operation, module)?)?;
    module.add_function(wrap_pyfunction!(_contains_operation_list, module)?)?;
    module.add_function(wrap_pyfunction!(_date, module)?)?;
    module.add_function(wrap_pyfunction!(_enumerated, module)?)?;
    module.add_function(wrap_pyfunction!(_table, module)?)?;
    module.add_function(wrap_pyfunction!(_table_set, module)?)?;
    module.add_function(wrap_pyfunction!(_adjacent, module)?)?;
    module.add_function(wrap_pyfunction!(_order, module)?)?;
    module.add_function(wrap_pyfunction!(_ordered_by, module)?)?;
    module.add_function(wrap_pyfunction!(_count, module)?)?;
    module.add_function(wrap_pyfunction!(_distinct, module)?)?;
    module.add_function(wrap_pyfunction!(_grouped_distinct, module)?)?;
    module.add_function(wrap_pyfunction!(_minus, module)?)?;
    module.add_function(wrap_pyfunction!(_dataset_names, module)?)?;
    module.add_function(wrap_pyfunction!(_extract_metadata, module)?)?;
    module.add_function(wrap_pyfunction!(_define_variable_metadata, module)?)?;
    module.add_function(wrap_pyfunction!(_variable_exists, module)?)?;
    module.add_function(wrap_pyfunction!(_variable_is_null, module)?)?;
    module.add_function(wrap_pyfunction!(_variable_count, module)?)?;
    module.add_function(wrap_pyfunction!(_referenced_domain_variable_names, module)?)?;
    module.add_function(wrap_pyfunction!(_study_domains, module)?)?;
    module.add_function(wrap_pyfunction!(_get_column_order_from_dataset, module)?)?;
    module.add_function(wrap_pyfunction!(_intersect, module)?)?;
    module.add_function(wrap_pyfunction!(_library_domain, module)?)?;
    module.add_function(wrap_pyfunction!(_library_list, module)?)?;
    module.add_function(wrap_pyfunction!(_codelist_attributes, module)?)?;
    module.add_function(wrap_pyfunction!(_codelist_terms, module)?)?;
    module.add_function(wrap_pyfunction!(_codelist_extensible, module)?)?;
    module.add_function(wrap_pyfunction!(_define_extended_terms_in_ct, module)?)?;
    module.add_function(wrap_pyfunction!(_define_extensible_codelists, module)?)?;
    module.add_function(wrap_pyfunction!(
        _valid_define_external_dictionary_version,
        module
    )?)?;
    module.add_function(wrap_pyfunction!(_valid_codelist_dates, module)?)?;
    module.add_function(wrap_pyfunction!(_get_countries, module)?)?;
    module.add_function(wrap_pyfunction!(_min_date, module)?)?;
    module.add_function(wrap_pyfunction!(_max_date, module)?)?;
    module.add_function(wrap_pyfunction!(_max, module)?)?;
    module.add_function(wrap_pyfunction!(_min, module)?)?;
    module.add_function(wrap_pyfunction!(_mean, module)?)?;
    module.add_function(wrap_pyfunction!(_dy, module)?)?;
    module.add_function(wrap_pyfunction!(_map, module)?)?;
    module.add_function(wrap_pyfunction!(_split_by, module)?)?;
    module.add_function(wrap_pyfunction!(_valid_external_dictionary_code, module)?)?;
    module.add_function(wrap_pyfunction!(_valid_external_dictionary_value, module)?)?;
    module.add_function(wrap_pyfunction!(_get_dataset_filtered_variables, module)?)?;
    module.add_function(wrap_pyfunction!(_related_domain_is_custom, module)?)?;
    module.add_function(wrap_pyfunction!(_global_max_variable_length, module)?)?;
    module.add_function(wrap_pyfunction!(_global_min_variable_length, module)?)?;
    module.add_function(wrap_pyfunction!(_max_variable_value_length, module)?)?;
    module.add_function(wrap_pyfunction!(_grouped_record_count_by, module)?)?;
    module.add_function(wrap_pyfunction!(_grouped_distinct_by, module)?)?;
    module.add_function(wrap_pyfunction!(_grouped_min_date_by, module)?)?;
    module.add_function(wrap_pyfunction!(_grouped_max_date_by, module)?)?;
    module.add_function(wrap_pyfunction!(_grouped_max_by, module)?)?;
    module.add_function(wrap_pyfunction!(_grouped_min_by, module)?)?;
    module.add_function(wrap_pyfunction!(_get_external_dictionary_version, module)?)?;
    module.add_function(wrap_pyfunction!(
        _get_define_external_dictionary_version,
        module
    )?)?;
    module.add_function(wrap_pyfunction!(_dictionary_check, module)?)?;
    module.add_function(wrap_pyfunction!(_meddra_version, module)?)?;
    module.add_function(wrap_pyfunction!(_all, module)?)?;
    module.add_function(wrap_pyfunction!(_any, module)?)?;
    module.add_function(wrap_pyfunction!(_not, module)?)?;
    module.add_function(wrap_pyfunction!(_evaluate_built, module)?)?;
    module.add_class::<CheckPlan>()?;
    module.add_class::<DomainCheck>()?;
    module.add_class::<BuiltScope>()?;
    module.add_class::<BuiltMatch>()?;
    module.add_class::<BuiltOperation>()?;
    module.add_class::<BuiltRule>()?;
    module.add_class::<PyDefineMetadata>()?;
    module.add_class::<PyStfMetadata>()?;
    module.add_class::<PyLibraryMetadata>()?;
    module.add_class::<PyCtMetadata>()?;
    module.add_class::<PyExternalDictionary>()?;
    module.add_class::<PyScopeContext>()?;
    module.add_class::<PyReferenceData>()
}

/// One dataset inventory item: `(dataset_id, name, domain,
/// dataset_class, file_name, schema)`. The schema is the metadata-only
/// `pyarrow.Schema` view the adapter built — fields plus recognized
/// top-level and `label` attributes, never row buffers.
type EntryTuple = (
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Py<PyAny>,
);

type DomainBatchSource = (usize, usize, usize);

#[pyfunction]
#[pyo3(signature = (entries, tables, domain=None, dataset_class=None))]
fn _domain_table<'py>(
    py: Python<'py>,
    entries: Vec<EntryTuple>,
    tables: Py<PyDict>,
    domain: Option<&str>,
    dataset_class: Option<&str>,
) -> PyResult<(Bound<'py, PyAny>, Vec<DomainBatchSource>)> {
    let schemas = entries
        .iter()
        .map(|entry| import_schema(entry.5.bind(py)))
        .collect::<PyResult<Vec<_>>>()?;
    let inputs = entries
        .iter()
        .zip(&schemas)
        .map(|(entry, schema)| {
            schema_dataset_attrs(dataset_entry(entry).with_schema(schema), schema)
        })
        .collect::<PyResult<Vec<_>>>()?;
    let batches = entries
        .iter()
        .map(|entry| {
            fetch_batches(py, &tables, &entry.0)?
                .ok_or_else(|| PyValueError::new_err("domain source was not provided"))
        })
        .collect::<PyResult<Vec<_>>>()?;
    let sources: Vec<_> = inputs
        .iter()
        .zip(&batches)
        .map(|(entry, batches)| (entry, batches.as_slice()))
        .collect();
    let budget = Budget::default();
    let table = core_rs::domain_table(&sources, domain, dataset_class, &budget)
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    let mut positions = Vec::new();
    let mut end = 0;
    for (batch_ordinal, batch) in table.batches().iter().enumerate() {
        if batch.num_rows() == 0 {
            continue;
        }
        let (input, row) = table
            .source_row(RowOrigin {
                batch_ordinal,
                row_in_batch: 0,
                global_row: end,
            })
            .expect("a populated domain batch has an input origin");
        end += batch.num_rows();
        positions.push((end, input, row.global_row));
    }
    let reader: Box<dyn RecordBatchReader + Send> = Box::new(RecordBatchIterator::new(
        table.batches().iter().cloned().map(Ok).collect::<Vec<_>>(),
        table.batches()[0].schema(),
    ));
    let capsule = PyCapsule::new(
        py,
        FFI_ArrowArrayStream::new(reader),
        Some(c"arrow_array_stream".into()),
    )?;
    let table = PyModule::import(py, "pyarrow")?
        .getattr("RecordBatchReader")?
        .call_method1("_import_from_c_capsule", (capsule,))?
        .call_method0("read_all")?;
    Ok((table, positions))
}

fn read_error_py(error: core_rs_io::ReadError) -> PyErr {
    let io = error.message.starts_with("I/O error:");
    let text = error.to_string();
    if io {
        PyOSError::new_err(text)
    } else {
        PyValueError::new_err(text)
    }
}

#[pyfunction]
#[pyo3(signature = (path, empty_to_null=true))]
fn _read_dataset<'py>(
    py: Python<'py>,
    path: PathBuf,
    empty_to_null: bool,
) -> PyResult<Bound<'py, PyAny>> {
    let (schema, batches) = py.detach(|| -> Result<_, PyErr> {
        let options = core_rs_io::DatasetReadOptions { empty_to_null };
        let read = core_rs_io::read_dataset_with_options(&path, &options).map_err(read_error_py)?;
        let derived = core_rs_io::derive_dataset_attributes(&read);
        let schema = core_rs_io::attach_derived_schema_metadata(&read.schema, &derived);
        let mut batches = Vec::with_capacity(read.batches.len());
        for batch in &read.batches {
            let batch = if batch.num_rows() == 0 {
                RecordBatch::new_empty(Arc::clone(&schema))
            } else {
                RecordBatch::try_new_with_options(
                    Arc::clone(&schema),
                    batch.columns().to_vec(),
                    &RecordBatchOptions::new().with_row_count(Some(batch.num_rows())),
                )
                .map_err(|error| PyValueError::new_err(error.to_string()))?
            };
            batches.push(batch);
        }
        Ok((schema, batches))
    })?;
    let reader: Box<dyn RecordBatchReader + Send> = Box::new(RecordBatchIterator::new(
        batches.into_iter().map(Ok).collect::<Vec<_>>(),
        schema,
    ));
    let capsule = PyCapsule::new(
        py,
        FFI_ArrowArrayStream::new(reader),
        Some(c"arrow_array_stream".into()),
    )?;
    Ok(PyModule::import(py, "pyarrow")?
        .getattr("RecordBatchReader")?
        .call_method1("_import_from_c_capsule", (capsule,))?
        .call_method0("read_all")?)
}

/// Fetches and imports one dataset's table through the caller's
/// tables mapping: a missing key or a `None` value declares the table
/// unavailable, matching the `Ok(None)` loader contract.
fn fetch_batches(
    py: Python<'_>,
    tables: &Py<PyDict>,
    dataset_id: &str,
) -> PyResult<Option<Vec<RecordBatch>>> {
    let Some(table) = tables.bind(py).get_item(dataset_id)? else {
        return Ok(None);
    };
    if table.is_none() {
        return Ok(None);
    }
    import_stripped(&table).map(Some)
}

fn unwrap_pyarrow_table<'py>(
    py: Python<'py>,
    pyarrow: &Bound<'py, PyModule>,
    table: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let pa_table = pyarrow.getattr("Table")?;
    if table.is_instance(&pa_table)? {
        return Ok(table.clone());
    }
    let core_rs_mod = PyModule::import(py, "core_rs")?;
    if table.is_instance(&core_rs_mod.getattr("DomainTable")?)? {
        let inner = table.getattr("table")?;
        if inner.is_instance(&pa_table)? {
            return Ok(inner);
        }
    }
    Err(PyTypeError::new_err(
        "table must be a pyarrow.Table or DomainTable",
    ))
}

fn import_table(py: Python<'_>, table: &Bound<'_, PyAny>) -> PyResult<Vec<RecordBatch>> {
    let pyarrow = PyModule::import(py, "pyarrow")?;
    let table = unwrap_pyarrow_table(py, &pyarrow, table)?;
    import_stripped(&table)
}

/// Imports an Arrow table after dropping its top-level schema metadata
/// on the exported view: the adapter already decoded the recognized
/// attributes, and the FFI schema conversion decodes every remaining
/// entry — including keys the engine never reads — which would abort
/// the import on non-UTF-8 bytes. On a nonempty schema
/// `replace_schema_metadata` shares the buffers, so the caller's
/// table is untouched.
fn import_stripped(table: &Bound<'_, PyAny>) -> PyResult<Vec<RecordBatch>> {
    if table.getattr("num_columns")?.extract::<usize>()? == 0 {
        // Replacing a zero-column table's metadata would drop its rows.
        let batches = table.call_method0("to_batches")?.cast_into::<PyList>()?;
        let mut imported = Vec::with_capacity(batches.len().max(1));
        for batch in batches.iter() {
            let row_count = batch.getattr("num_rows")?.extract::<usize>()?;
            imported.push(RecordBatch::from(StructArray::new_empty_fields(
                row_count, None,
            )));
        }
        if imported.is_empty() {
            imported.push(RecordBatch::from(StructArray::new_empty_fields(0, None)));
        }
        return Ok(imported);
    }
    let stripped = table.call_method0("replace_schema_metadata")?;
    import_batches(&stripped)
}

/// Imports a check table with only its UTF-8 domain metadata, if present.
fn import_check_batches(table: &Bound<'_, PyAny>) -> PyResult<Vec<RecordBatch>> {
    let batches = import_stripped(table)?;
    let metadata = table.getattr("schema")?.getattr("metadata")?;
    if metadata.is_none() {
        return Ok(batches);
    }
    let Some(raw) = metadata
        .cast::<PyDict>()?
        .get_item(PyBytes::new(table.py(), b"domain"))?
    else {
        return Ok(batches);
    };
    let Ok(domain) = std::str::from_utf8(raw.cast::<PyBytes>()?.as_bytes()) else {
        return Ok(batches);
    };
    let schema = Arc::new(
        batches[0]
            .schema_ref()
            .as_ref()
            .clone()
            .with_metadata(HashMap::from([("domain".to_string(), domain.to_string())])),
    );
    batches
        .into_iter()
        .map(|batch| {
            batch
                .with_schema(schema.clone())
                .map_err(|error| PyValueError::new_err(error.to_string()))
        })
        .collect()
}

/// Imports a `pyarrow.Schema` through the C Data Interface schema
/// capsule. The adapter's metadata-only schema carries fields and
/// recognized attributes with no record batches attached.
fn import_schema(schema: &Bound<'_, PyAny>) -> PyResult<Schema> {
    let capsule = schema
        .call_method0("__arrow_c_schema__")?
        .cast_into::<PyCapsule>()?;
    let pointer = capsule.pointer_checked(Some(c"arrow_schema"))?;
    // The PyArrow capsule supplies a live C schema owned by the
    // capsule; the borrow ends with the `try_from` conversion, which
    // copies out the layout and leaves the capsule's release hook
    // intact.
    let ffi = unsafe { &*pointer.cast::<FFI_ArrowSchema>().as_ptr() };
    Schema::try_from(ffi)
        .map_err(|error| PyValueError::new_err(format!("cannot import Arrow schema: {error}")))
}

/// Imports a submitted schema for metadata checks. When a field
/// dtype the C schema conversion cannot represent (e.g.
/// `list_view`) fails the import, an attributes-only fallback keeps
/// every field's name, order, nullability, and `label` metadata
/// with each type reported as null — the fallback's types never
/// feed a projection: a table check cannot load an unrepresentable
/// dtype anyway, so the field-list pledge comparison is the only
/// place they can surface.
fn import_metadata_schema(schema: &Bound<'_, PyAny>) -> PyResult<Schema> {
    match import_schema(schema) {
        Ok(schema) => Ok(schema),
        Err(original) => {
            let fallback = schema
                .py()
                .import("core_rs._operations")?
                .getattr("_null_typed_schema")?
                .call1((schema,))?;
            import_schema(&fallback).map_err(|_| original)
        }
    }
}

fn dataset_entry((id, name, domain, class, file_name, _schema): &EntryTuple) -> DatasetEntry<'_> {
    let mut entry = DatasetEntry::new(id);
    if let Some(name) = name {
        entry = entry.with_name(name);
    }
    if let Some(domain) = domain {
        entry = entry.with_domain(domain);
    }
    if let Some(class) = class {
        entry = entry.with_class(class);
    }
    if let Some(file_name) = file_name {
        entry = entry.with_file_name(file_name);
    }
    entry
}

/// Applies the derived-scope attributes the metadata-only schema
/// carries: `dataset_kind` maps to a [`DatasetKind`] — an unknown
/// value is a `ValueError` before any data — and `parent_domain`
/// binds verbatim. An absent attribute stays `None`; nothing is
/// guessed from the name, file name, or domain.
fn schema_dataset_attrs<'a>(
    mut entry: DatasetEntry<'a>,
    schema: &'a Schema,
) -> PyResult<DatasetEntry<'a>> {
    let metadata = schema.metadata();
    if let Some(kind) = metadata.get("dataset_kind") {
        let kind = match kind.as_str() {
            "regular" => DatasetKind::Regular,
            "supplemental" => DatasetKind::Supplemental,
            "associated_persons" => DatasetKind::AssociatedPersons,
            "split" => DatasetKind::Split,
            "associated_persons_split" => DatasetKind::AssociatedPersonsSplit,
            other => {
                return Err(PyValueError::new_err(format!(
                    "invalid dataset_kind schema metadata {other:?}"
                )));
            }
        };
        entry = entry.with_kind(kind);
    }
    if let Some(parent) = metadata.get("parent_domain") {
        entry = entry.with_parent_domain(parent);
    }
    if let Some(oid) = metadata.get("itemGroupOID") {
        if !oid.is_empty() {
            entry = entry.with_item_group_oid(oid);
        }
    }
    if let Some(subclass) = metadata.get("subclass") {
        entry = entry.with_subclass(subclass);
    }
    if let Some(data_structure) = metadata.get("data_structure") {
        entry = entry.with_data_structure(data_structure);
    }
    Ok(entry)
}

/// The rule being evaluated: YAML text or a code-built definition —
/// both enter the same engine through the same loader cache.
enum RuleSource<'a> {
    Yaml(&'a str, bool),
    Built(&'a Rule),
}

/// Evaluates `rule` over the submitted entries. `tables` maps each
/// entry's internal id to its `pyarrow.Table`, fetched lazily through
/// the shared loader cache.
fn evaluate<'py>(
    py: Python<'py>,
    rule: RuleSource<'_>,
    entries: Vec<EntryTuple>,
    tables: Py<PyDict>,
    references: Option<&PyReferenceData>,
    include_match_origins: bool,
) -> PyResult<Bound<'py, PyDict>> {
    // The metadata schema keeps field identity even when a dtype
    // the C schema conversion cannot represent falls back to a
    // null-typed stand-in — ordinary rules are unaffected because
    // the batch stream enforces the definition/scope-before-import
    // ordering itself, and a genuinely unloadable table fails there.
    let schemas: Vec<Schema> = entries
        .iter()
        .map(|entry| import_metadata_schema(entry.5.bind(py)))
        .collect::<PyResult<_>>()?;
    let dataset_entries: Vec<DatasetEntry<'_>> = entries
        .iter()
        .zip(&schemas)
        .map(|(item, schema)| schema_dataset_attrs(dataset_entry(item).with_schema(schema), schema))
        .collect::<PyResult<_>>()?;
    // Imported batches are cached outside `detach` so the buffers
    // outlive each import and release after reattaching to Python.
    let references = references.map_or_else(ReferenceData::default, |refs| refs.inner.clone());
    let mut cache: HashMap<String, Vec<RecordBatch>> = HashMap::new();
    let report = py.detach(|| -> Result<SubmissionReport, PyErr> {
        let references = &references;
        let load_table = |dataset_id: &str| {
            if let Some(batches) = cache.get(dataset_id) {
                return Ok::<_, PyErr>(Some(batches.clone()));
            }
            let batches = Python::attach(|py| fetch_batches(py, &tables, dataset_id))?;
            if let Some(batches) = &batches {
                cache.insert(dataset_id.to_string(), batches.clone());
            }
            Ok(batches)
        };
        match rule {
            RuleSource::Yaml(yaml, custom) if custom => evaluate_custom_rule_on_submission(
                yaml,
                &dataset_entries,
                references,
                &Budget::default(),
                load_table,
            ),
            RuleSource::Yaml(yaml, _) => evaluate_rule_on_submission_with_references(
                yaml,
                &dataset_entries,
                references,
                &Budget::default(),
                load_table,
            ),
            RuleSource::Built(rule) => rule.evaluate_on_submission_with_references(
                &dataset_entries,
                references,
                &Budget::default(),
                load_table,
            ),
        }
    })?;
    let result = result_dict(py, &report, &entries)?;
    if include_match_origins {
        // Private evidence for fixture comparison, outside the public result shape.
        let mut origins = Vec::new();
        for (target_index, entry) in report.reports().iter().enumerate() {
            for (finding_index, finding) in entry.record_findings().iter().enumerate() {
                if let Some((id, origin)) = finding.matched_origin() {
                    let (source_index, origin) = source_row(&report, id, origin)?;
                    origins.push((
                        target_index,
                        finding_index,
                        source_index,
                        origin.global_row + 1,
                    ));
                }
            }
        }
        result.set_item("_matched_record_origins", origins)?;
    }
    Ok(result)
}

/// Evaluates one YAML rule — see [`evaluate`].
#[pyfunction]
#[pyo3(signature = (rule_yaml, entries, tables, references=None, include_match_origins=false, format="cdisc"))]
fn _evaluate_rule<'py>(
    py: Python<'py>,
    rule_yaml: &str,
    entries: Vec<EntryTuple>,
    tables: Py<PyDict>,
    references: Option<&PyReferenceData>,
    include_match_origins: bool,
    format: &str,
) -> PyResult<Bound<'py, PyDict>> {
    let custom = match format {
        "cdisc" => false,
        "custom" => true,
        other => {
            return Err(PyValueError::new_err(format!(
                "format must be 'cdisc' or 'custom', got {other:?}"
            )));
        }
    };
    evaluate(
        py,
        RuleSource::Yaml(rule_yaml, custom),
        entries,
        tables,
        references,
        include_match_origins,
    )
}

/// Evaluates a code-built [`BuiltRule`] — see [`evaluate`].
#[pyfunction]
#[pyo3(signature = (rule, entries, tables, references=None))]
fn _evaluate_built<'py>(
    py: Python<'py>,
    rule: &BuiltRule,
    entries: Vec<EntryTuple>,
    tables: Py<PyDict>,
    references: Option<&PyReferenceData>,
) -> PyResult<Bound<'py, PyDict>> {
    evaluate(
        py,
        RuleSource::Built(&rule.inner),
        entries,
        tables,
        references,
        false,
    )
}

/// A parsed Define-XML document — the reference a `Variable
/// Metadata Check against Define XML` rule joins each dataset's
/// variables against. Parse once, reuse across evaluations.
#[pyclass(frozen, name = "DefineMetadata", module = "core_rs._core_rs")]
struct PyDefineMetadata {
    inner: Arc<DefineMetadata>,
}

#[pymethods]
impl PyDefineMetadata {
    /// Parses `xml`, selecting the `MetaDataVersion` by the optional
    /// `study_oid`/`metadata_version_oid` selectors; an ambiguous or
    /// absent match raises `ValueError`.
    #[staticmethod]
    #[pyo3(signature = (xml, *, study_oid=None, metadata_version_oid=None))]
    fn from_xml(
        py: Python<'_>,
        xml: &str,
        study_oid: Option<&str>,
        metadata_version_oid: Option<&str>,
    ) -> PyResult<Self> {
        let inner = py
            .detach(|| {
                DefineMetadata::from_xml(xml, study_oid, metadata_version_oid, &Budget::default())
            })
            .map_err(|error| PyValueError::new_err(error.to_string()))?;
        Ok(Self {
            inner: Arc::new(inner),
        })
    }

    /// The declared Define-XML version — `"2.0"` or `"2.1"`.
    #[getter]
    fn version(&self) -> &'static str {
        match self.inner.version() {
            DefineVersion::V2_0 => "2.0",
            DefineVersion::V2_1 => "2.1",
        }
    }

    /// The selected `Study` OID.
    #[getter]
    fn study_oid(&self) -> &str {
        self.inner.study_oid()
    }

    /// The selected `MetaDataVersion` OID.
    #[getter]
    fn metadata_version_oid(&self) -> &str {
        self.inner.metadata_version_oid()
    }
}

/// A parsed STF document (`stf.xml`) — the study identifier and the
/// declared `file-tag` names an `STF Metadata Check` rule requires.
/// Parse once, reuse across evaluations.
#[pyclass(frozen, name = "StfMetadata", module = "core_rs._core_rs")]
struct PyStfMetadata {
    inner: Arc<core_rs::StfMetadata>,
}

#[pymethods]
impl PyStfMetadata {
    /// Parses `xml`; a malformed document or an unaccepted DOCTYPE
    /// shape raises `ValueError`.
    #[staticmethod]
    fn from_xml(py: Python<'_>, xml: &str) -> PyResult<Self> {
        let inner = py
            .detach(|| core_rs::StfMetadata::from_xml(xml, &Budget::default()))
            .map_err(|error| PyValueError::new_err(error.to_string()))?;
        Ok(Self {
            inner: Arc::new(inner),
        })
    }

    /// The trimmed `study-id` text.
    #[getter]
    fn study_id(&self) -> &str {
        self.inner.study_id()
    }

    /// The distinct `file-tag` names in first-declaration order.
    #[getter]
    fn file_tags(&self) -> Vec<String> {
        self.inner.file_tags().to_vec()
    }
}

/// A normalized CDISC Library IG document and its optional related
/// model — ordered classes, domains, and variables with name
/// indexes. Parse once, reuse across evaluations; holds the working
/// reservation covering its normalized storage.
#[pyclass(frozen, name = "LibraryMetadata", module = "core_rs._core_rs")]
struct PyLibraryMetadata {
    inner: Arc<LibraryMetadata>,
}

fn library_variable_dict<'py>(
    py: Python<'py>,
    variable: &LibraryVariable,
) -> PyResult<Bound<'py, PyDict>> {
    let dict = PyDict::new(py);
    dict.set_item("name", &variable.name)?;
    dict.set_item("ordinal", variable.ordinal)?;
    dict.set_item("label", &variable.label)?;
    dict.set_item("data_type", &variable.data_type)?;
    dict.set_item("role", &variable.role)?;
    dict.set_item("core", &variable.core)?;
    dict.set_item("codelist_codes", PyList::new(py, &variable.codelist_codes)?)?;
    Ok(dict)
}

fn ct_term_dict<'py>(py: Python<'py>, term: &CtTerm) -> PyResult<Bound<'py, PyDict>> {
    let dict = PyDict::new(py);
    dict.set_item("concept_id", &term.concept_id)?;
    dict.set_item("submission_value", &term.submission_value)?;
    dict.set_item("synonyms", PyList::new(py, &term.synonyms)?)?;
    Ok(dict)
}

#[pymethods]
impl PyLibraryMetadata {
    /// Parses `ig_json` as product `product` at version `version`
    /// (dashed or dotted segments normalize — `"3-4"` and `"3.4"`
    /// agree), with `model_json` as the IG's `_links.model` target
    /// when given. Malformed documents and identity mismatches raise
    /// `ValueError`.
    #[staticmethod]
    #[pyo3(signature = (product, version, ig_json, *, model_json=None))]
    fn from_json(
        py: Python<'_>,
        product: &str,
        version: &str,
        ig_json: &str,
        model_json: Option<&str>,
    ) -> PyResult<Self> {
        let inner = py
            .detach(|| {
                LibraryMetadata::from_json(
                    product,
                    version,
                    ig_json,
                    model_json,
                    &Budget::default(),
                )
            })
            .map_err(|error| PyValueError::new_err(error.to_string()))?;
        Ok(Self {
            inner: Arc::new(inner),
        })
    }

    /// The normalized lowercase IG product — `"sdtmig"`.
    #[getter]
    fn product(&self) -> &str {
        self.inner.ig().product()
    }

    /// The normalized dotted IG version — `"3.4"`.
    #[getter]
    fn version(&self) -> &str {
        self.inner.ig().version()
    }

    /// The related model's normalized version, or `None` when no
    /// model document was supplied.
    #[getter]
    fn model_version(&self) -> Option<&str> {
        self.inner.model().map(|model| model.version())
    }

    /// The IG variable `name` under domain `domain` — a dict with
    /// `name`, `ordinal`, `label`, `data_type`, `role`, `core`, and
    /// `codelist_codes` — or `None`. `domain` matches
    /// case-insensitively; `name` matches exactly.
    fn variable<'py>(
        &self,
        py: Python<'py>,
        domain: &str,
        name: &str,
    ) -> PyResult<Option<Bound<'py, PyDict>>> {
        self.inner
            .ig()
            .domain(domain)
            .and_then(|domain| domain.variable(name))
            .map(|variable| library_variable_dict(py, variable))
            .transpose()
    }
}

/// A normalized CDISC CT package — ordered codelists and terms with
/// concept-id and submission-value indexes. Parse once, reuse across
/// evaluations; holds the working reservation covering its
/// normalized storage.
#[pyclass(frozen, name = "CtMetadata", module = "core_rs._core_rs")]
struct PyCtMetadata {
    inner: Arc<CtMetadata>,
}

#[pymethods]
impl PyCtMetadata {
    /// Parses `json` as CT package `package_id`
    /// (`"<family>ct-<YYYY-MM-DD>"`, any case). Malformed documents,
    /// malformed ids, and declared-identity mismatches raise
    /// `ValueError`.
    #[staticmethod]
    fn from_json(py: Python<'_>, package_id: &str, json: &str) -> PyResult<Self> {
        let inner = py
            .detach(|| CtMetadata::from_json(package_id, json, &Budget::default()))
            .map_err(|error| PyValueError::new_err(error.to_string()))?;
        Ok(Self {
            inner: Arc::new(inner),
        })
    }

    /// The canonical package id — `"sdtmct-2025-03-28"`.
    #[getter]
    fn package_id(&self) -> &str {
        self.inner.package_id()
    }

    /// The lowercase standard family — `"sdtm"`.
    #[getter]
    fn standard_type(&self) -> &str {
        self.inner.package().standard_type()
    }

    /// The `YYYY-MM-DD` publication date.
    #[getter]
    fn date(&self) -> &str {
        self.inner.package().date()
    }

    /// The codelist with C-code `code` — a dict with `concept_id`,
    /// `submission_value`, `name`, `extensible`, and `synonyms` — or
    /// `None`.
    fn codelist<'py>(&self, py: Python<'py>, code: &str) -> PyResult<Option<Bound<'py, PyDict>>> {
        self.inner
            .codelist(code)
            .map(|codelist| {
                let dict = PyDict::new(py);
                dict.set_item("concept_id", &codelist.concept_id)?;
                dict.set_item("submission_value", &codelist.submission_value)?;
                dict.set_item("name", &codelist.name)?;
                dict.set_item("extensible", codelist.extensible)?;
                dict.set_item("synonyms", PyList::new(py, &codelist.synonyms)?)?;
                Ok(dict)
            })
            .transpose()
    }

    /// The term with submission value `value` in the codelist with
    /// C-code `code` — a dict with `concept_id`, `submission_value`,
    /// and `synonyms` — or `None`.
    fn term<'py>(
        &self,
        py: Python<'py>,
        code: &str,
        value: &str,
    ) -> PyResult<Option<Bound<'py, PyDict>>> {
        self.inner
            .codelist(code)
            .and_then(|codelist| codelist.term_by_submission_value(value))
            .map(|term| ct_term_dict(py, term))
            .transpose()
    }
}

/// One loaded immutable external dictionary — built from in-memory
/// files once, shared across evaluations and `ReferenceData` sets.
/// No filesystem access: the caller supplies every file's name and
/// contents.
#[pyclass(frozen, name = "ExternalDictionary", module = "core_rs._core_rs")]
struct PyExternalDictionary {
    inner: Arc<ExternalDictionary>,
}

#[pymethods]
impl PyExternalDictionary {
    /// Loads the dictionary family `dictionary_type` (one of
    /// `"unii"`, `"medrt"`, `"snomed"`, `"meddra"`, `"whodrug"`,
    /// `"loinc"`, any ASCII case) from `files`, an iterable of
    /// `(file_name, contents)` pairs where contents is `str` —
    /// encoded as UTF-8 — or `bytes`. `distribution_version`
    /// overrides the version carried by the files. Unknown family or
    /// malformed/required-missing files raise `ValueError`; a
    /// non-iterable or wrongly shaped item raises `TypeError`.
    #[staticmethod]
    #[pyo3(signature = (dictionary_type, files, *, distribution_version=None))]
    fn from_files(
        py: Python<'_>,
        dictionary_type: &str,
        files: &Bound<'_, PyAny>,
        distribution_version: Option<&str>,
    ) -> PyResult<Self> {
        let dictionary_type: ExternalDictionaryType = dictionary_type
            .parse()
            .map_err(|error: EvaluationError| PyValueError::new_err(error.to_string()))?;
        let mut contents: Vec<(String, Vec<u8>)> = Vec::new();
        for item in files.try_iter()? {
            let (name, body): (String, Bound<'_, PyAny>) = item?.extract()?;
            let bytes = if let Ok(text) = body.extract::<String>() {
                text.into_bytes()
            } else if let Ok(bytes) = body.cast::<PyBytes>() {
                bytes.as_bytes().to_vec()
            } else {
                return Err(PyTypeError::new_err("file contents must be str or bytes"));
            };
            contents.push((name, bytes));
        }
        let inner = py
            .detach(|| {
                ExternalDictionary::from_files(
                    dictionary_type,
                    contents.iter().map(|(name, bytes)| (name, bytes)),
                    distribution_version,
                    &Budget::default(),
                )
            })
            .map_err(|error| PyValueError::new_err(error.to_string()))?;
        Ok(Self {
            inner: Arc::new(inner),
        })
    }

    /// The dictionary family name, lowercase — `"unii"`, `"medrt"`,
    /// `"snomed"`, `"meddra"`, `"whodrug"`, or `"loinc"`.
    #[getter]
    fn dictionary_type(&self) -> &'static str {
        self.inner.dictionary_type().as_str()
    }

    /// The distribution version carried by the loaded files, when available.
    #[getter]
    fn version(&self) -> Option<&str> {
        self.inner.version()
    }
}

/// The evaluation's standard context for `Scope.Use Case`
/// applicability. `ScopeContext()` is a non-TIG context — `Use
/// Case` selectors never constrain; `ScopeContext.tig("sdtm")`
/// declares a TIG evaluation whose substandard and each dataset's
/// `domain` decide applicability against the pinned use-case
/// domain lists.
#[pyclass(frozen, name = "ScopeContext", module = "core_rs._core_rs")]
struct PyScopeContext {
    inner: ScopeContext,
}

#[pymethods]
impl PyScopeContext {
    /// A non-TIG context — the default.
    #[new]
    fn new() -> Self {
        Self {
            inner: ScopeContext::default(),
        }
    }

    /// A TIG context: `substandard` is one of `"sdtm"`, `"send"`,
    /// `"adam"`, or `"cdash"` (any case) or `None` for a declared
    /// TIG run with an unknown substandard. An unrecognized value
    /// raises `ValueError`.
    #[staticmethod]
    #[pyo3(signature = (substandard=None))]
    fn tig(substandard: Option<&str>) -> PyResult<Self> {
        let substandard = substandard
            .map(|text| {
                Ok(match text.to_ascii_uppercase().as_str() {
                    "SDTM" => TigSubstandard::Sdtm,
                    "SEND" => TigSubstandard::Send,
                    "ADAM" => TigSubstandard::Adam,
                    "CDASH" => TigSubstandard::Cdash,
                    _ => {
                        return Err(PyValueError::new_err(format!(
                            "unsupported TIG substandard {text:?}: \
                             expected 'sdtm', 'send', 'adam', or 'cdash'"
                        )));
                    }
                })
            })
            .transpose()?;
        Ok(Self {
            inner: ScopeContext::tig(substandard),
        })
    }
}

/// Caller-supplied reference inputs for rule evaluation — the
/// Define-XML document a `Variable Metadata Check against Define
/// XML` rule requires, the external dictionaries a dictionary
/// lookup Check requires, and the `ScopeContext` a `Use Case`
/// scope consults. One value can be shared across evaluations; it
/// carries no evaluation state.
#[pyclass(frozen, name = "ReferenceData", module = "core_rs._core_rs")]
struct PyReferenceData {
    inner: ReferenceData,
}

#[pymethods]
impl PyReferenceData {
    /// An empty reference set, or one carrying `define`, `library`,
    /// `additional_libraries`, `stf`, `external_dictionaries`,
    /// `scope_context`, `ct_packages`, `ct_catalog`,
    /// `selected_ct_packages`, and/or `tables` (a dict of lowercase
    /// names to `pyarrow.Table` instances). A repeated dictionary
    /// family, CT package id, or normalized Library `(product,
    /// version)` raises `ValueError`, as does a malformed catalog or
    /// selection id.
    #[new]
    #[pyo3(signature = (*, define=None, external_dictionaries=None, scope_context=None, library=None, additional_libraries=None, stf=None, ct_packages=None, ct_catalog=None, selected_ct_packages=None, tables=None))]
    fn new(
        define: Option<&PyDefineMetadata>,
        external_dictionaries: Option<Vec<Py<PyExternalDictionary>>>,
        scope_context: Option<&PyScopeContext>,
        library: Option<&PyLibraryMetadata>,
        additional_libraries: Option<Vec<Py<PyLibraryMetadata>>>,
        stf: Option<&PyStfMetadata>,
        ct_packages: Option<Vec<Py<PyCtMetadata>>>,
        ct_catalog: Option<Vec<String>>,
        selected_ct_packages: Option<Vec<String>>,
        tables: Option<&Bound<'_, PyDict>>,
        py: Python<'_>,
    ) -> PyResult<Self> {
        let mut inner = ReferenceData::new();
        if let Some(define) = define {
            inner = inner.with_define(Arc::clone(&define.inner));
        }
        if let Some(library) = library {
            inner = inner.with_library(Arc::clone(&library.inner));
        }
        if let Some(libraries) = additional_libraries {
            for library in libraries {
                let library = library.borrow(py);
                inner = inner
                    .with_additional_library(Arc::clone(&library.inner))
                    .map_err(|error| PyValueError::new_err(error.to_string()))?;
            }
        }
        if let Some(stf) = stf {
            inner = inner.with_stf(Arc::clone(&stf.inner));
        }
        if let Some(dictionaries) = external_dictionaries {
            for dictionary in dictionaries {
                let dictionary = dictionary.borrow(py);
                inner = inner
                    .with_external_dictionary(Arc::clone(&dictionary.inner))
                    .map_err(|error| PyValueError::new_err(error.to_string()))?;
            }
        }
        if let Some(packages) = ct_packages {
            for package in packages {
                let package = package.borrow(py);
                inner = inner
                    .with_ct_package(Arc::clone(&package.inner))
                    .map_err(|error| PyValueError::new_err(error.to_string()))?;
            }
        }
        if let Some(ids) = ct_catalog {
            inner = inner.with_ct_catalog(
                ids.iter()
                    .map(|id| core_rs::CtPackageId::parse(id))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|error| PyValueError::new_err(error.to_string()))?,
            );
        }
        if let Some(ids) = selected_ct_packages {
            inner = inner.with_selected_ct_packages(
                ids.iter()
                    .map(|id| core_rs::CtPackageId::parse(id))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|error| PyValueError::new_err(error.to_string()))?,
            );
        }
        if let Some(scope_context) = scope_context {
            inner = inner.with_scope_context(scope_context.inner);
        }
        if let Some(tables) = tables {
            for (name, table) in tables.iter() {
                inner = inner
                    .with_table(name.extract::<String>()?, import_table(py, &table)?)
                    .map_err(|error| PyValueError::new_err(error.to_string()))?;
            }
        }
        Ok(Self { inner })
    }
}

/// Class/domain applicability carried by a [`BuiltRule`]; the public
/// `core_rs.Scope` wrapper builds this. Selector names validate at
/// evaluation time, not here.
#[pyclass(frozen, name = "_Scope", module = "core_rs._core_rs")]
struct BuiltScope {
    inner: Scope,
}

#[pymethods]
impl BuiltScope {
    #[new]
    #[pyo3(signature = (*, classes_include=None, classes_exclude=None, domains_include=None, domains_exclude=None, use_cases=None, include_split_datasets=None, subclasses_include=None, subclasses_exclude=None, data_structures_include=None, data_structures_exclude=None, datasets_include=None, datasets_exclude=None, dataset_or_domain_include=None, dataset_or_domain_exclude=None))]
    fn new(
        classes_include: Option<Vec<String>>,
        classes_exclude: Option<Vec<String>>,
        domains_include: Option<Vec<String>>,
        domains_exclude: Option<Vec<String>>,
        use_cases: Option<Vec<String>>,
        include_split_datasets: Option<bool>,
        subclasses_include: Option<Vec<String>>,
        subclasses_exclude: Option<Vec<String>>,
        data_structures_include: Option<Vec<String>>,
        data_structures_exclude: Option<Vec<String>>,
        datasets_include: Option<Vec<String>>,
        datasets_exclude: Option<Vec<String>>,
        dataset_or_domain_include: Option<Vec<String>>,
        dataset_or_domain_exclude: Option<Vec<String>>,
    ) -> PyResult<Self> {
        if classes_include.is_some() && classes_exclude.is_some() {
            return Err(PyValueError::new_err(
                "accepts either classes_include or classes_exclude, not both",
            ));
        }
        let mut scope = Scope::default();
        if let Some(names) = classes_include {
            scope = scope.with_classes_include(names);
        }
        if let Some(names) = classes_exclude {
            scope = scope.with_classes_exclude(names);
        }
        if let Some(names) = domains_include {
            scope = scope.with_domains_include(names);
        }
        if let Some(names) = domains_exclude {
            scope = scope.with_domains_exclude(names);
        }
        if let Some(names) = use_cases {
            scope = scope.with_use_cases(names);
        }
        if let Some(flag) = include_split_datasets {
            scope = scope.with_include_split_datasets(flag);
        }
        if let Some(names) = subclasses_include {
            scope = scope.with_subclasses_include(names);
        }
        if let Some(names) = subclasses_exclude {
            scope = scope.with_subclasses_exclude(names);
        }
        if let Some(names) = data_structures_include {
            scope = scope.with_data_structures_include(names);
        }
        if let Some(names) = data_structures_exclude {
            scope = scope.with_data_structures_exclude(names);
        }
        if let Some(names) = datasets_include {
            scope = scope.with_datasets_include(names);
        }
        if let Some(names) = datasets_exclude {
            scope = scope.with_datasets_exclude(names);
        }
        if let Some(names) = dataset_or_domain_include {
            scope = scope.with_dataset_or_domain_include(names);
        }
        if let Some(names) = dataset_or_domain_exclude {
            scope = scope.with_dataset_or_domain_exclude(names);
        }
        Ok(Self { inner: scope })
    }
}

/// A `Match Datasets` item for a code-built rule; the public
/// `core_rs.BasicMatch` wrapper validates the key shapes before
/// constructing this.
#[pyclass(frozen, name = "_Match", module = "core_rs._core_rs")]
struct BuiltMatch {
    inner: BasicMatch,
}

#[pymethods]
impl BuiltMatch {
    #[new]
    #[pyo3(signature = (name, keys, join))]
    fn new(name: String, keys: Vec<(String, String)>, join: &str) -> PyResult<Self> {
        let join = match join.to_ascii_lowercase().as_str() {
            "inner" => JoinType::Inner,
            "left" => JoinType::Left,
            _ => {
                return Err(PyValueError::new_err(format!(
                    "unsupported join {join:?}: expected 'inner' or 'left'"
                )));
            }
        };
        Ok(Self {
            inner: BasicMatch::new(name, keys, join),
        })
    }

    /// A `RELREC` relationship pairing. `wildcard` is `None`/`"**"`
    /// for the default pattern, `"__"` for the explicit placeholder,
    /// or a concrete domain restricting the pairing.
    #[staticmethod]
    #[pyo3(signature = (*, wildcard=None))]
    fn relrec(wildcard: Option<String>) -> Self {
        Self {
            inner: BasicMatch::relrec(wildcard),
        }
    }

    /// A `SUPP<domain>` supplemental qualifier pivot with the fixed
    /// `USUBJID` key pair.
    #[staticmethod]
    fn supplemental(name: String) -> Self {
        Self {
            inner: BasicMatch::supplemental(name),
        }
    }

    /// One or more Child dataset pairings.
    #[staticmethod]
    fn child(names: Vec<String>, keys: Vec<(String, String)>) -> Self {
        Self {
            inner: BasicMatch::child(names, keys),
        }
    }
}

/// An immutable operation declaration returned by `core_rs.operations`.
#[pyclass(frozen, name = "OperationRef", module = "core_rs.operations")]
struct BuiltOperation {
    inner: RuleOperation,
}

#[pymethods]
impl BuiltOperation {
    #[getter]
    fn id(&self) -> &str {
        self.inner.id()
    }

    /// A `record_count` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_record_count", signature = (id, name=None, domain=None, filter=None, group=None))]
    fn record_count(
        id: String,
        name: Option<String>,
        domain: Option<String>,
        filter: Option<Vec<(String, String)>>,
        group: Option<Vec<String>>,
    ) -> Self {
        let mut operation = RuleOperation::record_count(id, name, group);
        if let Some(domain) = domain {
            operation = operation.with_domain(domain);
        }
        if let Some(filter) = filter {
            operation = operation.with_filter(filter);
        }
        Self { inner: operation }
    }

    /// A `distinct` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_distinct", signature = (id, name, domain=None, filter=None, group=None))]
    fn distinct(
        id: String,
        name: String,
        domain: Option<String>,
        filter: Option<Vec<(String, String)>>,
        group: Option<Vec<String>>,
    ) -> Self {
        let mut operation = RuleOperation::distinct(id, name, group);
        if let Some(domain) = domain {
            operation = operation.with_domain(domain);
        }
        if let Some(filter) = filter {
            operation = operation.with_filter(filter);
        }
        Self { inner: operation }
    }

    /// A `min_date` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_min_date", signature = (id, name, domain=None, filter=None, group=None))]
    fn min_date(
        id: String,
        name: String,
        domain: Option<String>,
        filter: Option<Vec<(String, String)>>,
        group: Option<Vec<String>>,
    ) -> Self {
        let mut operation = RuleOperation::min_date(id, name, group);
        if let Some(domain) = domain {
            operation = operation.with_domain(domain);
        }
        if let Some(filter) = filter {
            operation = operation.with_filter(filter);
        }
        Self { inner: operation }
    }

    /// A `max_date` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_max_date", signature = (id, name, domain=None, filter=None, group=None))]
    fn max_date(
        id: String,
        name: String,
        domain: Option<String>,
        filter: Option<Vec<(String, String)>>,
        group: Option<Vec<String>>,
    ) -> Self {
        let mut operation = RuleOperation::max_date(id, name, group);
        if let Some(domain) = domain {
            operation = operation.with_domain(domain);
        }
        if let Some(filter) = filter {
            operation = operation.with_filter(filter);
        }
        Self { inner: operation }
    }

    /// A `min` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_min", signature = (id, name, domain=None, filter=None, group=None))]
    fn min(
        id: String,
        name: String,
        domain: Option<String>,
        filter: Option<Vec<(String, String)>>,
        group: Option<Vec<String>>,
    ) -> Self {
        let mut operation = RuleOperation::min(id, name, group);
        if let Some(domain) = domain {
            operation = operation.with_domain(domain);
        }
        if let Some(filter) = filter {
            operation = operation.with_filter(filter);
        }
        Self { inner: operation }
    }

    /// A scalar `mean` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_mean", signature = (id, name, domain=None, filter=None))]
    fn mean(
        id: String,
        name: String,
        domain: Option<String>,
        filter: Option<Vec<(String, String)>>,
    ) -> Self {
        let mut operation = RuleOperation::mean(id, name);
        if let Some(domain) = domain {
            operation = operation.with_domain(domain);
        }
        if let Some(filter) = filter {
            operation = operation.with_filter(filter);
        }
        Self { inner: operation }
    }

    /// A `max` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_max", signature = (id, name, domain=None, filter=None, group=None))]
    fn max(
        id: String,
        name: String,
        domain: Option<String>,
        filter: Option<Vec<(String, String)>>,
        group: Option<Vec<String>>,
    ) -> Self {
        let mut operation = RuleOperation::max(id, name, group);
        if let Some(domain) = domain {
            operation = operation.with_domain(domain);
        }
        if let Some(filter) = filter {
            operation = operation.with_filter(filter);
        }
        Self { inner: operation }
    }

    /// A `minus` operation over `ListOperand`s.
    #[staticmethod]
    #[pyo3(name = "_minus", signature = (id, name, subtract, case_sensitive=true))]
    fn minus_lists(
        id: String,
        name: &Bound<'_, PyAny>,
        subtract: &Bound<'_, PyAny>,
        case_sensitive: bool,
    ) -> PyResult<Self> {
        Ok(Self {
            inner: RuleOperation::minus_lists(
                id,
                list_operand(name)?,
                list_operand(subtract)?,
                case_sensitive,
            ),
        })
    }

    /// An `intersect` operation over `ListOperand`s.
    #[staticmethod]
    #[pyo3(name = "_intersect", signature = (id, name, subtract, case_sensitive=true))]
    fn intersect(
        id: String,
        name: &Bound<'_, PyAny>,
        subtract: &Bound<'_, PyAny>,
        case_sensitive: bool,
    ) -> PyResult<Self> {
        Ok(Self {
            inner: RuleOperation::intersect(
                id,
                list_operand(name)?,
                list_operand(subtract)?,
                case_sensitive,
            ),
        })
    }

    /// A `dy` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_dy")]
    fn dy(id: String, name: String) -> Self {
        Self {
            inner: RuleOperation::dy(id, name),
        }
    }

    /// A `study_domains` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_study_domains")]
    fn study_domains(id: String) -> Self {
        Self {
            inner: RuleOperation::study_domains(id),
        }
    }

    /// A `get_column_order_from_dataset` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_get_column_order_from_dataset")]
    fn get_column_order_from_dataset(id: String) -> Self {
        Self {
            inner: RuleOperation::get_column_order_from_dataset(id),
        }
    }

    /// A `get_countries` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_get_countries", signature = (id, codelist=None))]
    fn get_countries(id: String, codelist: Option<String>) -> Self {
        Self {
            inner: RuleOperation::get_countries(id, codelist),
        }
    }

    /// A `get_codelist_attributes` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_get_codelist_attributes", signature = (id, ct_attribute, ct_conditions))]
    fn get_codelist_attributes(
        id: String,
        ct_attribute: String,
        ct_conditions: Vec<(String, Option<String>)>,
    ) -> PyResult<Self> {
        let attribute = core_rs::operations::CtAttribute::parse(&ct_attribute)
            .map_err(|error| PyValueError::new_err(error.to_string()))?;
        let conditions = ct_conditions
            .iter()
            .map(|(name, value)| {
                core_rs::operations::CtCondition::parse(name, value.as_deref())
                    .map_err(|error| PyValueError::new_err(error.to_string()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            inner: RuleOperation::get_codelist_attributes(id, attribute, conditions),
        })
    }

    /// A `valid_codelist_dates` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_valid_codelist_dates", signature = (id, ct_package_types=None))]
    fn valid_codelist_dates(id: String, ct_package_types: Option<Vec<String>>) -> Self {
        Self {
            inner: RuleOperation::valid_codelist_dates(id, ct_package_types),
        }
    }

    /// A `codelist_terms` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_codelist_terms", signature = (id, codelists, level, returntype, ct_package=None))]
    fn codelist_terms(
        id: String,
        codelists: Vec<String>,
        level: &str,
        returntype: &str,
        ct_package: Option<String>,
    ) -> PyResult<Self> {
        let level = core_rs::operations::CodelistLevel::parse(level)
            .map_err(|error| PyValueError::new_err(error.to_string()))?;
        let returntype = core_rs::operations::CodelistReturnType::parse(returntype)
            .map_err(|error| PyValueError::new_err(error.to_string()))?;
        let package = ct_package
            .as_deref()
            .map(core_rs::CtPackageId::parse)
            .transpose()
            .map_err(|error| PyValueError::new_err(error.to_string()))?;
        Ok(Self {
            inner: RuleOperation::codelist_terms(id, codelists, level, returntype, package),
        })
    }

    /// A `codelist_extensible` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_codelist_extensible", signature = (id, codelist, ct_package=None))]
    fn codelist_extensible(
        id: String,
        codelist: String,
        ct_package: Option<String>,
    ) -> PyResult<Self> {
        let package = ct_package
            .as_deref()
            .map(core_rs::CtPackageId::parse)
            .transpose()
            .map_err(|error| PyValueError::new_err(error.to_string()))?;
        Ok(Self {
            inner: RuleOperation::codelist_extensible(id, codelist, package),
        })
    }

    /// A `dataset_names` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_dataset_names")]
    fn dataset_names(id: String) -> Self {
        Self {
            inner: RuleOperation::dataset_names(id),
        }
    }

    /// An `extract_metadata` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_extract_metadata")]
    fn extract_metadata(id: String, name: String) -> Self {
        Self {
            inner: RuleOperation::extract_metadata(id, name),
        }
    }

    /// A `define_variable_metadata` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_define_variable_metadata", signature = (id, *, name, attribute_name))]
    fn define_variable_metadata(id: String, name: String, attribute_name: String) -> Self {
        Self {
            inner: RuleOperation::define_variable_metadata(id, name, attribute_name),
        }
    }

    /// A `domain_is_custom` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_domain_is_custom")]
    fn domain_is_custom(id: String) -> Self {
        Self {
            inner: RuleOperation::domain_is_custom(id),
        }
    }

    /// A `domain_label` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_domain_label")]
    fn domain_label(id: String) -> Self {
        Self {
            inner: RuleOperation::domain_label(id),
        }
    }

    /// A `standard_domains` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_standard_domains", signature = (id, domain_class=None))]
    fn standard_domains(id: String, domain_class: Option<String>) -> Self {
        Self {
            inner: RuleOperation::standard_domains(id, domain_class),
        }
    }

    /// A `get_library_class_domains` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_get_library_class_domains", signature = (id, domain_class=None))]
    fn get_library_class_domains(id: String, domain_class: Option<String>) -> Self {
        Self {
            inner: RuleOperation::get_library_class_domains(id, domain_class),
        }
    }

    /// An `expected_variables` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_expected_variables")]
    fn expected_variables(id: String) -> Self {
        Self {
            inner: RuleOperation::expected_variables(id),
        }
    }

    /// A `required_variables` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_required_variables")]
    fn required_variables(id: String) -> Self {
        Self {
            inner: RuleOperation::required_variables(id),
        }
    }

    /// A `permissible_variables` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_permissible_variables")]
    fn permissible_variables(id: String) -> Self {
        Self {
            inner: RuleOperation::permissible_variables(id),
        }
    }

    /// A `get_column_order_from_library` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_get_column_order_from_library")]
    fn get_column_order_from_library(id: String) -> Self {
        Self {
            inner: RuleOperation::get_column_order_from_library(id),
        }
    }

    /// A `get_model_column_order` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_get_model_column_order")]
    fn get_model_column_order(id: String) -> Self {
        Self {
            inner: RuleOperation::get_model_column_order(id),
        }
    }

    /// A `get_parent_model_column_order` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_get_parent_model_column_order")]
    fn get_parent_model_column_order(id: String) -> Self {
        Self {
            inner: RuleOperation::get_parent_model_column_order(id),
        }
    }

    /// A `variable_names` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_variable_names")]
    fn variable_names(id: String) -> Self {
        Self {
            inner: RuleOperation::variable_names(id),
        }
    }

    /// A `related_domain_is_custom` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_related_domain_is_custom")]
    fn related_domain_is_custom(id: String) -> Self {
        Self {
            inner: RuleOperation::related_domain_is_custom(id),
        }
    }

    /// A `get_dataset_filtered_variables` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_get_dataset_filtered_variables", signature = (id, key_value))]
    fn get_dataset_filtered_variables_declaration(id: String, key_value: String) -> Self {
        Self {
            inner: RuleOperation::get_dataset_filtered_variables(id, key_value),
        }
    }

    /// A `get_model_filtered_variables` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_get_model_filtered_variables", signature = (id, key_value))]
    fn get_model_filtered_variables(id: String, key_value: String) -> Self {
        Self {
            inner: RuleOperation::get_model_filtered_variables(id, key_value),
        }
    }

    /// A row-keyed `get_codelist_attributes` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_row_codelist_attributes", signature = (id, ct_attribute, ct_conditions, version_column, ct_packages=None))]
    fn row_codelist_attributes(
        id: String,
        ct_attribute: String,
        ct_conditions: Vec<(String, Option<String>)>,
        version_column: String,
        ct_packages: Option<Vec<String>>,
    ) -> PyResult<Self> {
        let attribute = core_rs::operations::CtAttribute::parse(&ct_attribute)
            .map_err(|error| PyValueError::new_err(error.to_string()))?;
        let conditions = ct_conditions
            .iter()
            .map(|(name, value)| {
                core_rs::operations::CtCondition::parse(name, value.as_deref())
                    .map_err(|error| PyValueError::new_err(error.to_string()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            inner: RuleOperation::row_codelist_attributes(
                id,
                attribute,
                conditions,
                version_column,
                ct_packages
                    .as_deref()
                    .map(|ids| {
                        ids.iter()
                            .map(|id| core_rs::CtPackageId::parse(id))
                            .collect::<Result<Vec<_>, _>>()
                    })
                    .transpose()
                    .map_err(|error| PyValueError::new_err(error.to_string()))?,
            ),
        })
    }

    /// A `label_referenced_variable_metadata` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_label_referenced_variable_metadata", signature = (id, name, attribute))]
    fn label_referenced_variable_metadata(id: String, name: String, attribute: String) -> Self {
        Self {
            inner: RuleOperation::label_referenced_variable_metadata(id, name, attribute),
        }
    }

    /// A `referenced_domain_variable_names` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_referenced_domain_variable_names_operation", signature = (id, name, domain))]
    fn referenced_domain_variable_names_operation(
        id: String,
        name: String,
        domain: String,
    ) -> Self {
        Self {
            inner: RuleOperation::referenced_domain_variable_names(id, name, domain),
        }
    }

    /// A `global_max_variable_length` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_global_max_variable_length_operation")]
    fn global_max_variable_length_operation(id: String) -> Self {
        Self {
            inner: RuleOperation::global_max_variable_length(id),
        }
    }

    /// A `global_min_variable_length` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_global_min_variable_length_operation")]
    fn global_min_variable_length_operation(id: String) -> Self {
        Self {
            inner: RuleOperation::global_min_variable_length(id),
        }
    }

    /// A `max_variable_value_length` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_max_variable_value_length_operation")]
    fn max_variable_value_length_operation(id: String) -> Self {
        Self {
            inner: RuleOperation::max_variable_value_length(id),
        }
    }

    /// A projected `max_variable_value_length` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_projected_value_length_max")]
    fn projected_value_length_max(id: String) -> Self {
        Self {
            inner: RuleOperation::projected_value_length_max(id),
        }
    }

    /// A `valid_define_external_dictionary_version` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_valid_define_external_dictionary_version_operation")]
    fn valid_define_external_dictionary_version_operation(
        id: String,
        external_dictionary_type: &str,
    ) -> PyResult<Self> {
        let dictionary_type = external_dictionary_type
            .parse()
            .map_err(|_| PyValueError::new_err("unknown external dictionary type"))?;
        Ok(Self {
            inner: RuleOperation::valid_define_external_dictionary_version(id, dictionary_type),
        })
    }

    /// A `define_extensible_codelists` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_define_extensible_codelists_operation")]
    fn define_extensible_codelists_operation(id: String, codelists: Vec<String>) -> Self {
        Self {
            inner: RuleOperation::define_extensible_codelists(id, codelists),
        }
    }

    /// A `define_extended_terms_in_ct` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_define_extended_terms_in_ct_operation", signature = (id, case_sensitive=true))]
    fn define_extended_terms_in_ct_operation(id: String, case_sensitive: bool) -> Self {
        Self {
            inner: RuleOperation::define_extended_terms_in_ct(id, case_sensitive),
        }
    }

    /// A `variable_is_null` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_variable_is_null", signature = (id, name, domain=None))]
    fn variable_is_null(id: String, name: String, domain: Option<String>) -> Self {
        let mut operation = RuleOperation::variable_is_null(id, name);
        if let Some(domain) = domain {
            operation = operation.with_domain(domain);
        }
        Self { inner: operation }
    }

    /// A `map` operation declaration. `entries` are the upstream
    /// mapping dicts: column-name keys with their exact-match values
    /// plus the required `output` text.
    #[staticmethod]
    #[pyo3(name = "_map", signature = (id, entries))]
    fn map_declaration(id: String, entries: Vec<HashMap<String, String>>) -> PyResult<Self> {
        Ok(Self {
            inner: RuleOperation::map(id, map_entries(entries)?),
        })
    }

    /// A `split_by` operation declaration: the physical string column
    /// `name` split byte-exactly on the nonempty literal `delimiter`.
    #[staticmethod]
    #[pyo3(name = "_split_by", signature = (id, *, name, delimiter))]
    fn split_by_declaration(id: String, name: String, delimiter: String) -> Self {
        Self {
            inner: RuleOperation::split_by(id, name, delimiter),
        }
    }

    /// A `valid_external_dictionary_code` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_valid_external_dictionary_code_operation", signature = (id, *, name, external_dictionary_type, dictionary_term_type=None, case_sensitive=true))]
    fn valid_external_dictionary_code_operation(
        id: String,
        name: String,
        external_dictionary_type: &str,
        dictionary_term_type: Option<String>,
        case_sensitive: bool,
    ) -> PyResult<Self> {
        let dictionary_type: ExternalDictionaryType = external_dictionary_type
            .parse()
            .map_err(|error: EvaluationError| PyValueError::new_err(error.to_string()))?;
        Ok(Self {
            inner: RuleOperation::valid_external_dictionary_code(
                id,
                name,
                dictionary_type,
                dictionary_term_type,
                case_sensitive,
            ),
        })
    }

    /// A `valid_external_dictionary_value` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_valid_external_dictionary_value_operation", signature = (id, *, name, external_dictionary_type, dictionary_term_type=None, case_sensitive=true))]
    fn valid_external_dictionary_value_operation(
        id: String,
        name: String,
        external_dictionary_type: &str,
        dictionary_term_type: Option<String>,
        case_sensitive: bool,
    ) -> PyResult<Self> {
        let dictionary_type: ExternalDictionaryType = external_dictionary_type
            .parse()
            .map_err(|error: EvaluationError| PyValueError::new_err(error.to_string()))?;
        Ok(Self {
            inner: RuleOperation::valid_external_dictionary_value(
                id,
                name,
                dictionary_type,
                dictionary_term_type,
                case_sensitive,
            ),
        })
    }

    /// A `variable_exists` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_variable_exists", signature = (id, name, domain=None))]
    fn variable_exists(id: String, name: String, domain: Option<String>) -> Self {
        let mut operation = RuleOperation::variable_exists(id, name);
        if let Some(domain) = domain {
            operation = operation.with_domain(domain);
        }
        Self { inner: operation }
    }

    /// A `variable_count` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_variable_count")]
    fn variable_count(id: String, name: String) -> Self {
        Self {
            inner: RuleOperation::variable_count(id, name),
        }
    }

    /// A `get_external_dictionary_version` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_get_external_dictionary_version", signature = (id, *, external_dictionary_type))]
    fn get_external_dictionary_version(
        id: String,
        external_dictionary_type: &str,
    ) -> PyResult<Self> {
        let dictionary_type: ExternalDictionaryType = external_dictionary_type
            .parse()
            .map_err(|error: EvaluationError| PyValueError::new_err(error.to_string()))?;
        Ok(Self {
            inner: RuleOperation::get_external_dictionary_version(id, dictionary_type),
        })
    }

    /// A `get_define_external_dictionary_version` operation declaration.
    #[staticmethod]
    #[pyo3(name = "_get_define_external_dictionary_version", signature = (id, *, external_dictionary_type))]
    fn get_define_external_dictionary_version(
        id: String,
        external_dictionary_type: &str,
    ) -> PyResult<Self> {
        let dictionary_type: ExternalDictionaryType = external_dictionary_type
            .parse()
            .map_err(|error: EvaluationError| PyValueError::new_err(error.to_string()))?;
        Ok(Self {
            inner: RuleOperation::get_define_external_dictionary_version(id, dictionary_type),
        })
    }
}

/// A code-built `Record Data` or `Domain Presence Check` rule; the
/// public `core_rs.Rule` wrapper builds and evaluates this through
/// `_evaluate_built`.
#[pyclass(frozen, name = "_Rule", module = "core_rs._core_rs")]
struct BuiltRule {
    inner: Rule,
}

#[pymethods]
impl BuiltRule {
    /// Build a Record Data rule from a `Plan` check tree. `metadata`
    /// selects the metadata rule constructor: `None` for Record Data,
    /// `"dataset"` for Dataset Metadata Check, `"variable"` for
    /// Variable Metadata Check, `"variable_define"` for Variable
    /// Metadata Check against Define XML, `"variable_library"` for
    /// Variable Metadata Check against Library Metadata,
    /// `"cell_define"` for Value Check against Define XML Variable.
    /// The definition is validated at evaluation time.
    #[staticmethod]
    #[pyo3(signature = (*, check, message, sensitivity, output_variables=None, rule_id=None, scope=None, basic_match=None, operations=None, metadata=None, grouping_variables=None))]
    fn record_data(
        check: &CheckPlan,
        message: &str,
        sensitivity: &str,
        output_variables: Option<Vec<String>>,
        rule_id: Option<&str>,
        scope: Option<&BuiltScope>,
        basic_match: Option<&BuiltMatch>,
        operations: Option<Vec<PyRef<'_, BuiltOperation>>>,
        metadata: Option<&str>,
        grouping_variables: Option<Vec<String>>,
    ) -> PyResult<Self> {
        let sensitivity = match sensitivity {
            "record" => Sensitivity::Record,
            "dataset" => Sensitivity::Dataset,
            "group" => Sensitivity::Group,
            "study" => Sensitivity::Study,
            _ => {
                return Err(PyValueError::new_err(format!(
                    "unsupported sensitivity {sensitivity:?}: \
                     expected 'record', 'dataset', 'group', or 'study'"
                )));
            }
        };
        let mut rule = match metadata {
            None => Rule::record_data(check.plan.clone(), message, sensitivity),
            Some("dataset") => Rule::dataset_metadata(check.plan.clone(), message),
            Some("variable") => Rule::variable_metadata(check.plan.clone(), message, sensitivity),
            Some("variable_define") => {
                Rule::variable_metadata_against_define(check.plan.clone(), message, sensitivity)
            }
            Some("variable_library") => {
                Rule::variable_metadata_against_library(check.plan.clone(), message, sensitivity)
            }
            Some("cell_define") => Rule::value_against_define_variable(check.plan.clone(), message),
            Some("dataset_contents_define") => {
                Rule::dataset_contents_against_define(check.plan.clone(), message, sensitivity)
            }
            Some("variable_define_library") => Rule::variable_metadata_against_define_library(
                check.plan.clone(),
                message,
                sensitivity,
            ),
            Some("define_item") => {
                Rule::define_item_metadata(check.plan.clone(), message, sensitivity)
            }
            Some("define_item_library") => {
                Rule::define_item_metadata_against_library(check.plan.clone(), message, sensitivity)
            }
            Some("cell_library") => {
                Rule::value_against_library_metadata(check.plan.clone(), message)
            }
            Some("cell_dataset_metadata") => {
                Rule::value_with_dataset_metadata(check.plan.clone(), message, sensitivity)
            }
            Some("cell_variable_metadata") => {
                Rule::value_with_variable_metadata(check.plan.clone(), message, sensitivity)
            }
            Some("cell_define_vlm") => Rule::value_against_define_vlm(check.plan.clone(), message),
            Some("domain_presence_define") => {
                Rule::domain_presence_against_define(check.plan.clone(), message)
            }
            Some("global_variable_length") => {
                Rule::global_value_with_variable_metadata(check.plan.clone(), message)
            }
            Some("stf") => Rule::stf_metadata(check.plan.clone(), message),
            Some(other) => {
                return Err(PyValueError::new_err(format!(
                    "unsupported metadata kind {other:?}: expected a recognized metadata kind"
                )));
            }
        }
        .with_output_variables(output_variables.unwrap_or_default());
        if let Some(id) = rule_id {
            rule = rule.with_id(id);
        }
        if let Some(scope) = scope {
            rule = rule.with_scope(scope.inner.clone());
        }
        if let Some(basic_match) = basic_match {
            rule = rule.with_basic_match(basic_match.inner.clone());
        }
        if let Some(operations) = operations {
            rule = rule.with_operations(
                operations
                    .iter()
                    .map(|operation| operation.inner.clone())
                    .collect(),
            );
        }
        if let Some(grouping_variables) = grouping_variables {
            rule = rule.with_grouping_variables(grouping_variables);
        }
        Ok(Self { inner: rule })
    }

    /// Build a `Domain Presence Check` rule from a `DomainCondition`
    /// tree — `sensitivity` is `"dataset"` (default) or `"study"`.
    /// A `"study"` rule decides its `all`/`not_exists` check once
    /// over the whole submission inventory. The definition is
    /// validated at evaluation time.
    #[staticmethod]
    #[pyo3(signature = (*, check, message, sensitivity="dataset", output_variables=None, rule_id=None, scope=None, operations=None))]
    fn domain_presence(
        check: &DomainCheck,
        message: &str,
        sensitivity: &str,
        output_variables: Option<Vec<String>>,
        rule_id: Option<&str>,
        scope: Option<&BuiltScope>,
        operations: Option<Vec<PyRef<'_, BuiltOperation>>>,
    ) -> PyResult<Self> {
        let mut rule = match sensitivity {
            "dataset" => Rule::domain_presence(check.condition.clone(), message),
            "study" => Rule::domain_presence_study(check.condition.clone(), message),
            _ => {
                return Err(PyValueError::new_err(format!(
                    "unsupported sensitivity {sensitivity:?}: \
                     expected 'dataset' or 'study'"
                )));
            }
        }
        .with_output_variables(output_variables.unwrap_or_default());
        if let Some(id) = rule_id {
            rule = rule.with_id(id);
        }
        if let Some(scope) = scope {
            rule = rule.with_scope(scope.inner.clone());
        }
        if let Some(operations) = operations {
            rule = rule.with_operations(
                operations
                    .iter()
                    .map(|operation| operation.inner.clone())
                    .collect(),
            );
        }
        Ok(Self { inner: rule })
    }
}

/// An immutable, composable check plan backed by `core_rs::Plan`.
/// Instances come from the `Operator` and `BooleanLogic` factories only.
#[pyclass(frozen, name = "Plan", module = "core_rs._core_rs")]
struct CheckPlan {
    plan: Plan,
}

#[pymethods]
impl CheckPlan {
    /// Evaluate against a `pyarrow.Table` or `DomainTable`, returning a
    /// Utf8 `ChunkedArray` with one `pass`/`fail`/`skip` tag per logical
    /// row. A `--NAME` column uses the table's `domain` schema metadata.
    /// A required domain that is missing, empty, or not UTF-8 raises
    /// `ValueError`.
    #[pyo3(signature = (table, *, references=None))]
    fn collect<'py>(
        &self,
        py: Python<'py>,
        table: Py<PyAny>,
        references: Option<&PyReferenceData>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let pyarrow = PyModule::import(py, "pyarrow")?;
        let bound = unwrap_pyarrow_table(py, &pyarrow, table.bind(py))?;
        // Imported buffers release at the end of this method while the
        // GIL is still held; the engine runs detached.
        let batches = import_check_batches(&bound)?;
        let outcome = match references {
            Some(references) => py
                .detach(|| {
                    self.plan.collect_with_references(
                        Some(&batches),
                        &references.inner,
                        &Budget::default(),
                    )
                })
                .map_err(|error| PyValueError::new_err(error.to_string()))?,
            None => py
                .detach(|| self.plan.collect(Some(&batches), &Budget::default()))
                .map_err(|error| PyValueError::new_err(error.to_string()))?,
        };
        export_outcome(py, &pyarrow, outcome)
    }

    /// Evaluate against a `pyarrow.Schema`'s variable rows resolved
    /// through `library` (a `LibraryMetadata`), returning a Utf8
    /// `ChunkedArray` with one `pass`/`fail`/`skip` tag per field.
    /// `domain` selects the IG/model domain; `dataset_class` feeds
    /// the observational-class fallback when no domain document
    /// declares a class. A missing domain or an unreadable schema
    /// raises `ValueError`.
    #[pyo3(signature = (schema, *, domain, library, dataset_class=None))]
    fn collect_library_variables<'py>(
        &self,
        py: Python<'py>,
        schema: &Bound<'py, PyAny>,
        domain: &str,
        library: &PyLibraryMetadata,
        dataset_class: Option<&str>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let pyarrow = PyModule::import(py, "pyarrow")?;
        if !schema.is_instance(&pyarrow.getattr("Schema")?)? {
            return Err(PyTypeError::new_err("schema must be a pyarrow.Schema"));
        }
        let schema = import_metadata_schema(schema)?;
        let library = Arc::clone(&library.inner);
        let outcome = py
            .detach(|| {
                self.plan.collect_library_variables(
                    &schema,
                    domain,
                    dataset_class,
                    &library,
                    &Budget::default(),
                )
            })
            .map_err(|error| PyValueError::new_err(error.to_string()))?;
        export_outcome(py, &pyarrow, outcome)
    }
}

/// Exports a finished `Outcome` as a Utf8 `ChunkedArray` — one
/// `RecordBatch` per chunk through the Arrow C Stream interface.
fn export_outcome<'py>(
    py: Python<'py>,
    pyarrow: &Bound<'py, PyModule>,
    outcome: Outcome,
) -> PyResult<Bound<'py, PyAny>> {
    // `collect` always yields at least one chunk, so the first
    // inferred schema describes every batch.
    let iter: Vec<_> = outcome
        .chunks()
        .iter()
        .map(|chunk| {
            let array: ArrayRef = Arc::new(chunk.clone());
            RecordBatch::try_from_iter([("outcome", array)])
        })
        .collect();
    let schema = iter[0]
        .as_ref()
        .map_err(|error| PyValueError::new_err(error.to_string()))?
        .schema();
    let reader: Box<dyn RecordBatchReader + Send> =
        Box::new(RecordBatchIterator::new(iter, schema));
    let capsule = PyCapsule::new(
        py,
        FFI_ArrowArrayStream::new(reader),
        Some(c"arrow_array_stream".into()),
    )?;
    let stream_reader = pyarrow
        .getattr("RecordBatchReader")?
        .call_method1("_import_from_c_capsule", (capsule,))?;
    stream_reader
        .call_method0("read_all")?
        .call_method1("column", (0,))
}

/// An immutable Domain Presence Check condition backed by
/// `core_rs::DomainCondition` — `exists`/`not_exists` leaves over
/// domain names under `all`/`any`/`not_` groups, composed for
/// `Rule.domain_presence`. Conditions are immutable and share
/// subtrees freely, so the same condition may appear under several
/// groups; group cardinality and the Boolean depth limit validate
/// when the owning rule evaluates, matching the YAML document.
#[pyclass(frozen, name = "DomainCondition", module = "core_rs._core_rs")]
struct DomainCheck {
    condition: DomainCondition,
}

#[pymethods]
impl DomainCheck {
    /// A leaf holding when the inventory lists domain ``name``.
    #[staticmethod]
    fn exists(name: &str) -> Self {
        Self {
            condition: DomainCondition::exists(name),
        }
    }

    /// A leaf holding when no inventory entry lists domain ``name``.
    #[staticmethod]
    fn not_exists(name: &str) -> Self {
        Self {
            condition: DomainCondition::not_exists(name),
        }
    }

    /// A leaf holding when the declared `variable_exists` operation
    /// result ``id`` — a `$id` string or `OperationRef` — evaluated to
    /// ``value``.
    #[staticmethod]
    fn operation_equals(id: &Bound<'_, PyAny>, value: bool) -> PyResult<Self> {
        let id = match id.extract::<PyRef<'_, BuiltOperation>>() {
            Ok(operation) => {
                let id = operation.inner.id();
                if !id.starts_with('$') {
                    return Err(PyValueError::new_err(format!(
                        "OperationRef id must start with '$', got {id:?}"
                    )));
                }
                id.to_owned()
            }
            Err(_) => id.extract::<String>()?,
        };
        Ok(Self {
            condition: DomainCondition::operation_equals(id, value),
        })
    }

    /// A group holding when every child holds.
    #[staticmethod]
    fn all(children: Vec<PyRef<'_, DomainCheck>>) -> Self {
        Self {
            condition: DomainCondition::all(children.iter().map(|child| child.condition.clone())),
        }
    }

    /// A group holding when at least one child holds.
    #[staticmethod]
    fn any(children: Vec<PyRef<'_, DomainCheck>>) -> Self {
        Self {
            condition: DomainCondition::any(children.iter().map(|child| child.condition.clone())),
        }
    }

    /// A group holding when ``child`` does not hold.
    #[staticmethod]
    #[pyo3(name = "not_")]
    fn not_(child: PyRef<'_, DomainCheck>) -> Self {
        Self {
            condition: DomainCondition::not(child.condition.clone()),
        }
    }
}

/// Builds a comparison leaf. `value_table` is a single-column,
/// single-row `pyarrow.Table` carrying one typed literal; exactly one of
/// `column`/`value_table` must be given (checked in Python first).
/// `conversion` is `None`, `"text"`, or `"numeric"` — the
/// `type_insensitive` shapes, adopted on the equality and ordering
/// comparisons.
#[pyfunction]
#[pyo3(signature = (operator, name, column, value_table, conversion=None))]
fn _comparison(
    py: Python<'_>,
    operator: &str,
    name: &str,
    column: Option<String>,
    value_table: Option<Py<PyAny>>,
    conversion: Option<&str>,
) -> PyResult<CheckPlan> {
    let operand = match (column, value_table) {
        (Some(column), None) => Operand::Column(Column::Name(column)),
        (None, Some(table)) => {
            let batches = import_batches(table.bind(py))?;
            let [batch] = batches.as_slice() else {
                return Err(PyValueError::new_err(
                    "literal table must hold exactly one batch",
                ));
            };
            if batch.num_columns() != 1 || batch.num_rows() != 1 {
                return Err(PyValueError::new_err(
                    "literal table must be a single column with exactly one row",
                ));
            }
            Operand::Scalar(Scalar::new(batch.column(0).clone()))
        }
        _ => {
            return Err(PyValueError::new_err(
                "exactly one of 'column' or 'value' is required",
            ));
        }
    };
    let conversion = match conversion {
        None => None,
        Some("text") => Some(EqualityConversion::Text),
        Some("numeric") => Some(EqualityConversion::Numeric),
        Some(other) => {
            return Err(PyValueError::new_err(format!(
                "unsupported conversion {other:?}"
            )));
        }
    };
    let left = Column::Name(name.to_string());
    let plan = match (operator, conversion) {
        ("equal_to", Some(conversion)) => Plan::equal_to_with_conversion(left, operand, conversion),
        ("not_equal_to", Some(conversion)) => {
            Plan::not_equal_to_with_conversion(left, operand, conversion)
        }
        ("less_than", Some(conversion)) => {
            Plan::less_than_with_conversion(left, operand, conversion)
        }
        ("less_than_or_equal_to", Some(conversion)) => {
            Plan::less_than_or_equal_to_with_conversion(left, operand, conversion)
        }
        ("greater_than", Some(conversion)) => {
            Plan::greater_than_with_conversion(left, operand, conversion)
        }
        ("greater_than_or_equal_to", Some(conversion)) => {
            Plan::greater_than_or_equal_to_with_conversion(left, operand, conversion)
        }
        (_, Some(_)) => {
            return Err(PyValueError::new_err(
                "type_insensitive is not adopted on this operator",
            ));
        }
        ("equal_to", None) => Plan::equal_to(left, operand),
        ("not_equal_to", None) => Plan::not_equal_to(left, operand),
        ("less_than", None) => Plan::less_than(left, operand),
        ("less_than_or_equal_to", None) => Plan::less_than_or_equal_to(left, operand),
        ("greater_than", None) => Plan::greater_than(left, operand),
        ("greater_than_or_equal_to", None) => Plan::greater_than_or_equal_to(left, operand),
        _ => {
            return Err(PyValueError::new_err(format!(
                "unsupported operator {operator:?}"
            )));
        }
    };
    Ok(CheckPlan { plan })
}

/// Builds a presence leaf on the named column. `exists`/`not_exists`
/// decide from the schema alone; `empty`/`non_empty` scan cell values
/// and make every row `skip` when the column is absent.
#[pyfunction]
fn _presence(operator: &str, name: &str) -> PyResult<CheckPlan> {
    let plan = match operator {
        "exists" => Plan::exists(name),
        "not_exists" => Plan::not_exists(name),
        "empty" => Plan::empty(name),
        "non_empty" => Plan::non_empty(name),
        _ => {
            return Err(PyValueError::new_err(format!(
                "unsupported operator {operator:?}"
            )));
        }
    };
    Ok(CheckPlan { plan })
}

/// Builds a user-computed outcome leaf reading exact lowercase
/// `pass`/`fail`/`skip` tags from the named UTF-8 column.
#[pyfunction]
fn _from_outcome(name: &str) -> CheckPlan {
    CheckPlan {
        plan: Plan::from_outcome(name),
    }
}

/// Builds a regex leaf on the named column. `width` is required by
/// the prefix/suffix operators and absent for the whole-cell ones; a
/// non-positive width or a malformed/unsupported pattern is a
/// `ValueError` raised at construction.
#[pyfunction]
#[pyo3(signature = (operator, name, pattern, width))]
fn _regex(operator: &str, name: &str, pattern: &str, width: Option<i64>) -> PyResult<CheckPlan> {
    let width = width
        .map(|width| {
            usize::try_from(width)
                .map_err(|_| PyValueError::new_err("the regex width must be a positive integer"))
        })
        .transpose()?;
    let plan = match (operator, width) {
        ("matches_regex", None) => Plan::matches_regex(name, pattern),
        ("not_matches_regex", None) => Plan::not_matches_regex(name, pattern),
        ("prefix_matches_regex", Some(width)) => Plan::prefix_matches_regex(name, pattern, width),
        ("not_prefix_matches_regex", Some(width)) => {
            Plan::not_prefix_matches_regex(name, pattern, width)
        }
        ("suffix_matches_regex", Some(width)) => Plan::suffix_matches_regex(name, pattern, width),
        ("not_suffix_matches_regex", Some(width)) => {
            Plan::not_suffix_matches_regex(name, pattern, width)
        }
        ("matches_regex_case_insensitive", None) => {
            Plan::matches_regex_case_insensitive(name, pattern)
        }
        ("not_prefix_matches_regex_case_insensitive", Some(width)) => {
            Plan::not_prefix_matches_regex_case_insensitive(name, pattern, width)
        }
        ("not_matches_regex_case_insensitive", None) => {
            Plan::not_matches_regex_case_insensitive(name, pattern)
        }
        ("prefix_matches_regex_case_insensitive", Some(width)) => {
            Plan::prefix_matches_regex_case_insensitive(name, pattern, width)
        }
        ("suffix_matches_regex_case_insensitive", Some(width)) => {
            Plan::suffix_matches_regex_case_insensitive(name, pattern, width)
        }
        ("not_suffix_matches_regex_case_insensitive", Some(width)) => {
            Plan::not_suffix_matches_regex_case_insensitive(name, pattern, width)
        }
        _ => {
            return Err(PyValueError::new_err(format!(
                "unsupported operator {operator:?}"
            )));
        }
    }
    .map_err(|error| PyValueError::new_err(error.to_string()))?;
    Ok(CheckPlan { plan })
}

/// Builds a membership leaf on the named column against the fixed
/// `values` list. `values` is a sequence of strings; the Python
/// wrapper already rejects a bare `str`/`bytes`.
#[pyfunction]
#[pyo3(signature = (operator, name, values, width=None))]
fn _membership(
    operator: &str,
    name: &str,
    values: Vec<String>,
    width: Option<usize>,
) -> PyResult<CheckPlan> {
    let required_width = || width.ok_or_else(|| PyValueError::new_err("a width is required"));
    let plan = match operator {
        "is_contained_by" => Plan::is_contained_by(name, values),
        "is_not_contained_by" => Plan::is_not_contained_by(name, values),
        "is_not_substring_of" => Plan::is_not_substring_of_values(name, values),
        "is_contained_by_case_insensitive" => Plan::is_contained_by_case_insensitive(name, values),
        "is_not_contained_by_case_insensitive" => {
            Plan::is_not_contained_by_case_insensitive(name, values)
        }
        "prefix_is_not_contained_by" => {
            Plan::prefix_is_not_contained_by(name, required_width()?, values)
                .map_err(|error| PyValueError::new_err(error.to_string()))?
        }
        "prefix_is_not_contained_by_case_insensitive" => {
            Plan::prefix_is_not_contained_by_case_insensitive(name, required_width()?, values)
                .map_err(|error| PyValueError::new_err(error.to_string()))?
        }
        "suffix_is_not_contained_by" => {
            Plan::suffix_is_not_contained_by(name, required_width()?, values)
                .map_err(|error| PyValueError::new_err(error.to_string()))?
        }
        "suffix_is_not_contained_by_case_insensitive" => {
            Plan::suffix_is_not_contained_by_case_insensitive(name, required_width()?, values)
                .map_err(|error| PyValueError::new_err(error.to_string()))?
        }
        "prefix_is_contained_by" => Plan::prefix_is_contained_by(name, required_width()?, values)
            .map_err(|error| PyValueError::new_err(error.to_string()))?,
        "prefix_is_contained_by_case_insensitive" => {
            Plan::prefix_is_contained_by_case_insensitive(name, required_width()?, values)
                .map_err(|error| PyValueError::new_err(error.to_string()))?
        }
        "suffix_is_contained_by" => Plan::suffix_is_contained_by(name, required_width()?, values)
            .map_err(|error| PyValueError::new_err(error.to_string()))?,
        "suffix_is_contained_by_case_insensitive" => {
            Plan::suffix_is_contained_by_case_insensitive(name, required_width()?, values)
                .map_err(|error| PyValueError::new_err(error.to_string()))?
        }
        _ => {
            return Err(PyValueError::new_err(format!(
                "unsupported operator {operator:?}"
            )));
        }
    };
    Ok(CheckPlan { plan })
}

/// Builds a membership leaf on the named column against the
/// `distinct` operation result `set_id` — the symbolic `value: $id`
/// form, usable only inside a rule. `width` is the affix width the
/// `prefix`/`suffix` operators take — required there.
#[pyfunction]
#[pyo3(signature = (operator, name, set_id, width=None))]
fn _membership_set(
    operator: &str,
    name: &str,
    set_id: &str,
    width: Option<usize>,
) -> PyResult<CheckPlan> {
    let required_width = || width.ok_or_else(|| PyValueError::new_err("a width is required"));
    let plan = match operator {
        "is_contained_by" => Plan::is_contained_by_operation(name, set_id, false),
        "is_not_contained_by" => Plan::is_not_contained_by_operation(name, set_id, false),
        "is_not_substring_of" => Plan::is_not_substring_of_operation(name, set_id),
        "is_contained_by_case_insensitive" => Plan::is_contained_by_operation(name, set_id, true),
        "is_not_contained_by_case_insensitive" => {
            Plan::is_not_contained_by_operation(name, set_id, true)
        }
        "prefix_is_not_contained_by" => {
            Plan::prefix_is_not_contained_by_operation(name, required_width()?, set_id, false)
                .map_err(|error| PyValueError::new_err(error.to_string()))?
        }
        "prefix_is_not_contained_by_case_insensitive" => {
            Plan::prefix_is_not_contained_by_operation(name, required_width()?, set_id, true)
                .map_err(|error| PyValueError::new_err(error.to_string()))?
        }
        "suffix_is_not_contained_by" => {
            Plan::suffix_is_not_contained_by_operation(name, required_width()?, set_id, false)
                .map_err(|error| PyValueError::new_err(error.to_string()))?
        }
        "suffix_is_not_contained_by_case_insensitive" => {
            Plan::suffix_is_not_contained_by_operation(name, required_width()?, set_id, true)
                .map_err(|error| PyValueError::new_err(error.to_string()))?
        }
        "prefix_is_contained_by" => {
            Plan::prefix_is_contained_by_operation(name, required_width()?, set_id, false)
                .map_err(|error| PyValueError::new_err(error.to_string()))?
        }
        "prefix_is_contained_by_case_insensitive" => {
            Plan::prefix_is_contained_by_operation(name, required_width()?, set_id, true)
                .map_err(|error| PyValueError::new_err(error.to_string()))?
        }
        "suffix_is_contained_by" => {
            Plan::suffix_is_contained_by_operation(name, required_width()?, set_id, false)
                .map_err(|error| PyValueError::new_err(error.to_string()))?
        }
        "suffix_is_contained_by_case_insensitive" => {
            Plan::suffix_is_contained_by_operation(name, required_width()?, set_id, true)
                .map_err(|error| PyValueError::new_err(error.to_string()))?
        }
        _ => {
            return Err(PyValueError::new_err(format!(
                "unsupported operator {operator:?}"
            )));
        }
    };
    Ok(CheckPlan { plan })
}

/// Builds a membership leaf on the named column against a computed
/// numeric `distinct` set — the direct-set form of a `value: $id`
/// membership leaf, with `values` standing in for the evaluated
/// result. `values` is a homogeneous list the Python wrapper already
/// split by kind: all `int` with `integer` true, all `float` with
/// `integer` false, and an empty list as an empty `Int64` set. The
/// list feeds a one-column Arrow batch through `distinct_typed`, so
/// the leaf tests the same typed set the operation produces — `NaN`
/// members drop out like the operation's `NaN` cells.
#[pyfunction]
#[pyo3(signature = (operator, name, values, integer))]
fn _membership_distinct(
    py: Python<'_>,
    operator: &str,
    name: &str,
    values: &Bound<'_, PyAny>,
    integer: bool,
) -> PyResult<CheckPlan> {
    let array: ArrayRef = if integer {
        Arc::new(Int64Array::from(values.extract::<Vec<i64>>()?))
    } else {
        Arc::new(Float64Array::from(values.extract::<Vec<f64>>()?))
    };
    let schema = Arc::new(Schema::new(vec![Field::new(
        "value",
        array.data_type().clone(),
        true,
    )]));
    let batch = RecordBatch::try_new(schema, vec![array])
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    let set = py
        .detach(|| {
            core_rs::operations::distinct_typed(&[batch], "value", Vec::new(), &Budget::default())
        })
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    let plan = match operator {
        "is_contained_by" => Plan::is_contained_by_distinct(name, set),
        "is_not_contained_by" => Plan::is_not_contained_by_distinct(name, set),
        _ => {
            return Err(PyValueError::new_err(format!(
                "unsupported operator {operator:?}"
            )));
        }
    };
    Ok(CheckPlan { plan })
}

/// Builds a numeric membership leaf from a typed one-column Arrow
/// array. The Python adapter validates the element type; routing the
/// array through `distinct_typed` gives the leaf exactly the same set
/// representation as a declared numeric distinct operation.
#[pyfunction]
fn _membership_distinct_array(
    py: Python<'_>,
    operator: &str,
    name: &str,
    table: &Bound<'_, PyAny>,
) -> PyResult<CheckPlan> {
    let batches = import_table(py, table)?;
    let set = py
        .detach(|| {
            core_rs::operations::distinct_typed(&batches, "value", Vec::new(), &Budget::default())
        })
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    let plan = match operator {
        "is_contained_by" => Plan::is_contained_by_distinct(name, set),
        "is_not_contained_by" => Plan::is_not_contained_by_distinct(name, set),
        _ => {
            return Err(PyValueError::new_err(format!(
                "unsupported operator {operator:?}"
            )));
        }
    };
    Ok(CheckPlan { plan })
}

/// Builds a string leaf on the named column. `column`/`value` are the
/// operator's right-hand side — the Python wrappers pass exactly one,
/// `value` being a `str` (affixes and ci literals) or an `int`
/// (length thresholds); `width` is the `prefix_not_equal_to` prefix or
/// `suffix_equal_to` suffix width and `regex` the
/// `does_not_equal_string_part` pattern. Wrong
/// shapes, a missing width/regex, and a negative or out-of-range
/// threshold are `ValueError`.
#[pyfunction]
#[pyo3(signature = (operator, name, column, value, width=None, regex=None, metadata_id=None, separator=None, conversion=None))]
fn _string(
    operator: &str,
    name: &str,
    column: Option<String>,
    value: Option<Bound<'_, PyAny>>,
    width: Option<usize>,
    regex: Option<&str>,
    metadata_id: Option<String>,
    separator: Option<&str>,
    conversion: Option<&str>,
) -> PyResult<CheckPlan> {
    let conversion = match conversion {
        None => None,
        Some("text") => Some(EqualityConversion::Text),
        Some("numeric") => Some(EqualityConversion::Numeric),
        Some(other) => {
            return Err(PyValueError::new_err(format!(
                "unsupported conversion {other:?}"
            )));
        }
    };
    if conversion.is_some()
        && operator != "equals_string_part"
        && operator != "does_not_equal_string_part"
    {
        return Err(PyValueError::new_err(
            "type_insensitive is adopted on the string-part operators only",
        ));
    }
    let shape_error = || PyValueError::new_err("exactly one of 'column' or 'value' is required");
    if metadata_id.is_some()
        && operator != "does_not_equal_string_part"
        && operator != "equals_string_part"
    {
        return Err(PyValueError::new_err(
            "a metadata_id operand is only supported by the string-part operators",
        ));
    }
    // The column-or-literal operand the string-operand arms share.
    let operand = |column: Option<String>, value: Option<Bound<'_, PyAny>>| match (column, value) {
        (Some(column), None) => Ok(StringOperand::Column(column)),
        (None, Some(value)) => value.extract::<String>().map(StringOperand::Literal),
        _ => Err(shape_error()),
    };
    let plan = match operator {
        "equal_to_case_insensitive" | "not_equal_to_case_insensitive" => {
            let operand = operand(column, value)?;
            if operator == "equal_to_case_insensitive" {
                Plan::equal_to_case_insensitive(name, operand)
            } else {
                Plan::not_equal_to_case_insensitive(name, operand)
            }
        }
        "prefix_not_equal_to" => Plan::prefix_not_equal_to(
            name,
            width.ok_or_else(|| PyValueError::new_err("a width is required"))?,
            operand(column, value)?,
        )
        .map_err(|error| PyValueError::new_err(error.to_string()))?,
        "prefix_equal_to" => Plan::prefix_equal_to(
            name,
            width.ok_or_else(|| PyValueError::new_err("a width is required"))?,
            operand(column, value)?,
        )
        .map_err(|error| PyValueError::new_err(error.to_string()))?,
        "suffix_not_equal_to" => Plan::suffix_not_equal_to(
            name,
            width.ok_or_else(|| PyValueError::new_err("a width is required"))?,
            operand(column, value)?,
        )
        .map_err(|error| PyValueError::new_err(error.to_string()))?,
        "suffix_equal_to" => Plan::suffix_equal_to(
            name,
            width.ok_or_else(|| PyValueError::new_err("a width is required"))?,
            operand(column, value)?,
        )
        .map_err(|error| PyValueError::new_err(error.to_string()))?,
        "does_not_equal_string_part" | "equals_string_part" => {
            // A `metadata_id` operand binds the `extract_metadata`
            // `dataset_name` result at rule evaluation; the wrapper
            // already enforces mutual exclusion with column/value.
            let operand = match metadata_id {
                Some(id) => {
                    if column.is_some() || value.is_some() {
                        return Err(shape_error());
                    }
                    StringOperand::Metadata(id)
                }
                None => operand(column, value)?,
            };
            let regex = regex.ok_or_else(|| PyValueError::new_err("a regex is required"))?;
            match (operator, conversion) {
                ("equals_string_part", Some(conversion)) => {
                    Plan::equals_string_part_with_conversion(name, regex, operand, conversion)
                }
                ("does_not_equal_string_part", Some(conversion)) => {
                    Plan::does_not_equal_string_part_with_conversion(
                        name, regex, operand, conversion,
                    )
                }
                ("equals_string_part", None) => Plan::equals_string_part(name, regex, operand),
                _ => Plan::does_not_equal_string_part(name, regex, operand),
            }
            .map_err(|error| PyValueError::new_err(error.to_string()))?
        }
        "is_title_case" | "is_not_title_case" => {
            if column.is_some() || value.is_some() || separator.is_some() {
                return Err(PyValueError::new_err(
                    "the title-case operators take no 'column', 'value', or 'separator'",
                ));
            }
            if operator == "is_title_case" {
                Plan::is_title_case(name)
            } else {
                Plan::is_not_title_case(name)
            }
        }
        "split_parts_have_equal_length" | "split_parts_have_unequal_length" => {
            if column.is_some() || value.is_some() {
                return Err(PyValueError::new_err(
                    "the split-parts operators take neither 'column' nor 'value'",
                ));
            }
            let separator = separator.unwrap_or("/");
            if operator == "split_parts_have_equal_length" {
                Plan::split_parts_have_equal_length(name, separator)
            } else {
                Plan::split_parts_have_unequal_length(name, separator)
            }
            .map_err(|error| PyValueError::new_err(error.to_string()))?
        }
        "starts_with" | "ends_with" => {
            let (None, Some(value)) = (column, value) else {
                return Err(shape_error());
            };
            let affix = value.extract::<String>()?;
            if operator == "starts_with" {
                Plan::starts_with(name, affix)
            } else {
                Plan::ends_with(name, affix)
            }
        }
        "longer_than" | "longer_than_or_equal_to" | "shorter_than" | "shorter_than_or_equal_to" => {
            let (None, Some(value)) = (column, value) else {
                return Err(shape_error());
            };
            let threshold = i64::try_from(value.extract::<i128>()?)
                .map_err(|_| PyValueError::new_err("the length threshold is out of range"))?;
            match operator {
                "longer_than" => Plan::longer_than(name, threshold),
                "longer_than_or_equal_to" => Plan::longer_than_or_equal_to(name, threshold),
                "shorter_than" => Plan::shorter_than(name, threshold),
                _ => Plan::shorter_than_or_equal_to(name, threshold),
            }
            .map_err(|error| PyValueError::new_err(error.to_string()))?
        }
        "has_equal_length" | "has_not_equal_length" => {
            let operand = match (column, value) {
                (Some(column), None) => LengthOperand::Column(column),
                (None, Some(value)) => LengthOperand::Threshold(
                    u64::try_from(value.extract::<i128>()?).map_err(|_| {
                        PyValueError::new_err("the length threshold must be a non-negative integer")
                    })?,
                ),
                _ => return Err(shape_error()),
            };
            if operator == "has_equal_length" {
                Plan::has_equal_length(name, operand)
            } else {
                Plan::has_not_equal_length(name, operand)
            }
            .map_err(|error| PyValueError::new_err(error.to_string()))?
        }
        "contains"
        | "does_not_contain"
        | "contains_case_insensitive"
        | "does_not_contain_case_insensitive"
        | "is_not_substring_of" => {
            let operand = if operator == "is_not_substring_of" {
                match (column, value) {
                    (Some(column), None) => StringOperand::Column(column),
                    (None, Some(value)) => StringOperand::Literal(value.extract::<String>()?),
                    _ => return Err(shape_error()),
                }
            } else {
                operand(column, value)?
            };
            match operator {
                "contains" => Plan::contains(name, operand),
                "does_not_contain" => Plan::does_not_contain(name, operand),
                "contains_case_insensitive" => Plan::contains_case_insensitive(name, operand),
                "does_not_contain_case_insensitive" => {
                    Plan::does_not_contain_case_insensitive(name, operand)
                }
                _ => Plan::is_not_substring_of(name, operand),
            }
        }
        _ => {
            return Err(PyValueError::new_err(format!(
                "unsupported operator {operator:?}"
            )));
        }
    };
    Ok(CheckPlan { plan })
}

/// Builds a date leaf on the named column. `column`/`value` form the
/// comparison operand — the Python wrappers pass exactly one, `value`
/// an ISO 8601 date literal — `date_component` the comparison
/// granularity, and `negative` the `invalid_duration` flag. Wrong
/// shapes, an invalid component, or a malformed literal are
/// `ValueError`.
#[pyfunction]
#[pyo3(signature = (operator, name, column, value, date_component, negative))]
fn _date(
    operator: &str,
    name: &str,
    column: Option<String>,
    value: Option<String>,
    date_component: Option<String>,
    negative: Option<bool>,
) -> PyResult<CheckPlan> {
    let factory: Option<fn(String, DateOperand, DateComponent) -> Result<Plan, EvaluationError>> =
        match operator {
            "date_equal_to" => Some(Plan::date_equal_to),
            "date_not_equal_to" => Some(Plan::date_not_equal_to),
            "date_greater_than" => Some(Plan::date_greater_than),
            "date_greater_than_or_equal_to" => Some(Plan::date_greater_than_or_equal_to),
            "date_less_than" => Some(Plan::date_less_than),
            "date_less_than_or_equal_to" => Some(Plan::date_less_than_or_equal_to),
            _ => None,
        };
    let plan = if let Some(factory) = factory {
        if negative.is_some() {
            return Err(PyValueError::new_err(
                "date comparison operators take no 'negative' flag",
            ));
        }
        let operand = match (column, value) {
            (Some(column), None) => DateOperand::Column(column),
            (None, Some(value)) => DateOperand::Literal(value),
            _ => {
                return Err(PyValueError::new_err(
                    "exactly one of 'column' or 'value' is required",
                ));
            }
        };
        let component = date_component
            .unwrap_or_else(|| "auto".to_string())
            .parse::<DateComponent>()
            .map_err(|error| PyValueError::new_err(error.to_string()))?;
        factory(name.to_owned(), operand, component)
            .map_err(|error| PyValueError::new_err(error.to_string()))?
    } else {
        if column.is_some() || value.is_some() || date_component.is_some() {
            return Err(PyValueError::new_err(
                "date validity operators take no operand",
            ));
        }
        match operator {
            "invalid_date" => Plan::invalid_date(name),
            "is_complete_date" => Plan::is_complete_date(name),
            "is_incomplete_date" => Plan::is_incomplete_date(name),
            "invalid_date_interval" => Plan::invalid_date_interval(name),
            "invalid_duration" => Plan::invalid_duration(
                name,
                negative.ok_or_else(|| {
                    PyValueError::new_err("invalid_duration requires a 'negative' flag")
                })?,
            ),
            _ if negative.is_some() => {
                return Err(PyValueError::new_err(
                    "only invalid_duration takes a 'negative' flag",
                ));
            }
            _ => {
                return Err(PyValueError::new_err(format!(
                    "unsupported operator {operator:?}"
                )));
            }
        }
    };
    Ok(CheckPlan { plan })
}

/// Builds an external-dictionary lookup leaf on column `name`.
/// `operator` is one of the thirteen lookup operators; the paired
/// `filter_attribute`/`filter_value` selects the dictionary-side
/// filter where the family supports one (`term_type` for MedDRA,
/// `status`/`version` for LOINC).
#[pyfunction]
#[pyo3(signature = (name, operator, *, case_insensitive=false, filter_attribute=None, filter_value=None, filter_id=None))]
fn _dictionary_check(
    name: &str,
    operator: &str,
    case_insensitive: bool,
    filter_attribute: Option<String>,
    filter_value: Option<String>,
    filter_id: Option<String>,
) -> PyResult<CheckPlan> {
    let plan = match filter_id {
        Some(filter_id) => {
            if case_insensitive || filter_attribute.is_some() || filter_value.is_some() {
                return Err(PyValueError::new_err(
                    "filter_id is exclusive with the literal filter options",
                ));
            }
            Plan::external_dictionary_with_version_filter(name, operator, filter_id)
        }
        None => Plan::external_dictionary(
            name,
            operator,
            LookupOptions {
                case_insensitive,
                filter_attribute,
                filter_value,
            },
        ),
    }
    .map_err(|error| PyValueError::new_err(error.to_string()))?;
    Ok(CheckPlan { plan })
}

/// Builds an `is_not_latest_available_external_dictionary_version`
/// leaf: `version` a literal text, `version_column` a per-row
/// column, or `version_id` a `$id` bound inside a rule — exactly one
/// is required.
#[pyfunction]
#[pyo3(signature = (name, *, version=None, version_column=None, version_id=None))]
fn _meddra_version(
    name: &str,
    version: Option<String>,
    version_column: Option<String>,
    version_id: Option<String>,
) -> PyResult<CheckPlan> {
    let operand = match (version, version_column, version_id) {
        (Some(version), None, None) => MeddraVersionOperand::Literal(version),
        (None, Some(column), None) => MeddraVersionOperand::Column(column),
        (None, None, Some(id)) => MeddraVersionOperand::Operation(id),
        _ => {
            return Err(PyValueError::new_err(
                "exactly one of version, version_column, or version_id is required",
            ));
        }
    };
    let plan = Plan::is_not_latest_available_external_dictionary_version(name, operand)
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    Ok(CheckPlan { plan })
}

/// Builds an enumerated-column leaf on the series base `name`.
/// `value` is the `not_in_enumerated_columns` literal; the Python
/// wrapper passes `None` for `inconsistent_enumerated_columns`.
#[pyfunction]
#[pyo3(signature = (operator, name, value))]
fn _enumerated(operator: &str, name: &str, value: Option<String>) -> PyResult<CheckPlan> {
    let plan = match (operator, value) {
        ("inconsistent_enumerated_columns", None) => Plan::inconsistent_enumerated_columns(name),
        ("not_in_enumerated_columns", Some(value)) => Plan::not_in_enumerated_columns(name, value),
        _ => {
            return Err(PyValueError::new_err(format!(
                "unsupported operator {operator:?} or operand shape"
            )));
        }
    };
    Ok(CheckPlan { plan })
}

#[pyfunction]
#[pyo3(signature = (operator, name, keys, within, threshold, where_populated, where_populated_columns))]
fn _table(
    operator: &str,
    name: &str,
    keys: Option<Vec<String>>,
    within: Option<String>,
    threshold: Option<i64>,
    where_populated: Option<bool>,
    where_populated_columns: Option<Vec<String>>,
) -> PyResult<CheckPlan> {
    let foreign = |what: &str| PyValueError::new_err(format!("{operator} takes no {what} operand"));
    let missing =
        |what: &str| PyValueError::new_err(format!("{operator} requires a {what} operand"));
    let plan = match operator {
        "is_unique_set"
        | "is_not_unique_set"
        | "is_unique_relationship"
        | "is_not_unique_relationship" => {
            if within.is_some()
                || threshold.is_some()
                || where_populated.is_some()
                || where_populated_columns.is_some()
            {
                return Err(foreign("grouping or filter"));
            }
            let keys = keys.unwrap_or_default();
            match operator {
                "is_unique_set" => Plan::is_unique_set(name, keys),
                "is_not_unique_set" => Plan::is_not_unique_set(name, keys),
                "is_unique_relationship" => Plan::is_unique_relationship(name, keys)
                    .map_err(|error| PyValueError::new_err(error.to_string()))?,
                _ => Plan::is_not_unique_relationship(name, keys)
                    .map_err(|error| PyValueError::new_err(error.to_string()))?,
            }
        }
        "present_on_multiple_rows_within" | "not_present_on_multiple_rows_within" => {
            if keys.is_some() || where_populated.is_some() || where_populated_columns.is_some() {
                return Err(foreign("key or filter"));
            }
            let within = within.ok_or_else(|| missing("'within'"))?;
            let threshold = threshold.ok_or_else(|| missing("'threshold'"))?;
            if operator == "present_on_multiple_rows_within" {
                Plan::present_on_multiple_rows_within(name, within, threshold)
            } else {
                Plan::not_present_on_multiple_rows_within(name, within, threshold)
            }
            .map_err(|error| PyValueError::new_err(error.to_string()))?
        }
        "has_same_values" | "has_different_values" => {
            if keys.is_some()
                || within.is_some()
                || threshold.is_some()
                || where_populated.is_some()
                || where_populated_columns.is_some()
            {
                return Err(foreign("extra"));
            }
            if operator == "has_different_values" {
                Plan::has_different_values(name)
            } else {
                Plan::has_same_values(name)
            }
        }
        "is_inconsistent_across_dataset" => {
            if within.is_some() || threshold.is_some() {
                return Err(foreign("grouping"));
            }
            Plan::is_inconsistent_across_dataset(
                name,
                keys.ok_or_else(|| missing("'keys'"))?,
                where_populated.unwrap_or(false),
                where_populated_columns,
            )
            .map_err(|error| PyValueError::new_err(error.to_string()))?
        }
        _ => {
            return Err(PyValueError::new_err(format!(
                "unsupported operator {operator:?}"
            )));
        }
    };
    Ok(CheckPlan { plan })
}

/// Builds a whole-table set/ordering leaf on the named column. The
/// Python wrappers pass exactly one of `values` (a fixed string
/// list) or `column` (the right-side column); `not_contains_all`
/// takes `values` only.
#[pyfunction]
#[pyo3(signature = (operator, name, values, column))]
fn _table_set(
    operator: &str,
    name: &str,
    values: Option<Vec<String>>,
    column: Option<String>,
) -> PyResult<CheckPlan> {
    let plan = match (operator, values, column) {
        ("not_contains_all", Some(values), None) => Plan::not_contains_all(name, values),
        ("shares_no_elements_with", Some(values), None) => {
            Plan::shares_no_elements_with(name, values)
        }
        ("shares_no_elements_with", None, Some(column)) => {
            Plan::shares_no_elements_with_column(name, column)
        }
        ("is_not_ordered_subset_of", Some(values), None) => {
            Plan::is_not_ordered_subset_of(name, values)
        }
        ("is_not_ordered_subset_of", None, Some(column)) => {
            Plan::is_not_ordered_subset_of_column(name, column)
        }
        ("contains_all", Some(values), None) => Plan::contains_all(name, values),
        ("shares_at_least_one_element_with", Some(values), None) => {
            Plan::shares_at_least_one_element_with(name, values)
        }
        ("shares_at_least_one_element_with", None, Some(column)) => {
            Plan::shares_at_least_one_element_with_column(name, column)
        }
        ("shares_exactly_one_element_with", Some(values), None) => {
            Plan::shares_exactly_one_element_with(name, values)
        }
        ("shares_exactly_one_element_with", None, Some(column)) => {
            Plan::shares_exactly_one_element_with_column(name, column)
        }
        ("is_ordered_subset_of", Some(values), None) => Plan::is_ordered_subset_of(name, values),
        ("is_ordered_subset_of", None, Some(column)) => {
            Plan::is_ordered_subset_of_column(name, column)
        }
        _ => {
            return Err(PyValueError::new_err(
                "unsupported operator or operand shape",
            ));
        }
    };
    Ok(CheckPlan { plan })
}

#[pyfunction]
#[pyo3(signature = (operator, name, value, within, ordering))]
fn _adjacent(
    operator: &str,
    name: &str,
    value: Option<String>,
    within: Option<String>,
    ordering: Option<String>,
) -> PyResult<CheckPlan> {
    let missing =
        |what: &str| PyValueError::new_err(format!("{operator} requires a {what} column"));
    let plan = match operator {
        "does_not_have_next_corresponding_record" => Plan::does_not_have_next_corresponding_record(
            name,
            value.ok_or_else(|| missing("'value'"))?,
            within.ok_or_else(|| missing("'within'"))?,
            ordering.ok_or_else(|| missing("'ordering'"))?,
        ),
        "has_next_corresponding_record" => Plan::has_next_corresponding_record(
            name,
            value.ok_or_else(|| missing("'value'"))?,
            within.ok_or_else(|| missing("'within'"))?,
            ordering.ok_or_else(|| missing("'ordering'"))?,
        ),
        "empty_within_except_last_row" | "non_empty_within_except_last_row" => {
            if value.is_some() {
                return Err(PyValueError::new_err(format!(
                    "{operator} takes no 'value' operand",
                )));
            }
            let within = within.ok_or_else(|| missing("'within'"))?;
            if operator == "empty_within_except_last_row" {
                Plan::empty_within_except_last_row(name, within, ordering)
            } else {
                Plan::non_empty_within_except_last_row(name, within, ordering)
            }
        }
        _ => {
            return Err(PyValueError::new_err(format!(
                "unsupported operator {operator:?}"
            )));
        }
    };
    Ok(CheckPlan { plan })
}

/// Builds a group-order leaf on the named column. `value` selects the
/// strict form: `None` for `is_not_ordered_set` (`within` are the
/// group columns), a list of `(name, descending, nulls_first)` sort
/// keys for `target_is_not_sorted_by` — whose group columns are also
/// `within` and whose optional `regex` extracts the rank text.
#[pyfunction]
#[pyo3(signature = (operator, name, within, value, regex, strict_incremental_ordering))]
fn _order(
    operator: &str,
    name: &str,
    within: Vec<String>,
    value: Option<Vec<(String, bool, bool)>>,
    regex: Option<&str>,
    strict_incremental_ordering: bool,
) -> PyResult<CheckPlan> {
    let plan = if let Some(value) = value {
        let keys = value
            .into_iter()
            .map(|(name, descending, nulls_first)| SortKey {
                name,
                descending,
                nulls_first,
            })
            .collect();
        if operator == "target_is_sorted_by" {
            Plan::target_is_sorted_by(name, within, keys, regex, strict_incremental_ordering)
        } else {
            Plan::target_is_not_sorted_by(name, within, keys, regex, strict_incremental_ordering)
        }
    } else if operator == "is_ordered_set" {
        Plan::is_ordered_set(name, within)
    } else {
        Plan::is_not_ordered_set(name, within)
    }
    .map_err(|error| PyValueError::new_err(error.to_string()))?;
    Ok(CheckPlan { plan })
}

/// Builds a whole-table row-order leaf (`is_ordered_by` /
/// `is_not_ordered_by`) on the named column.
#[pyfunction]
#[pyo3(signature = (operator, name, descending))]
fn _ordered_by(operator: &str, name: &str, descending: bool) -> PyResult<CheckPlan> {
    let plan = if operator == "is_ordered_by" {
        Plan::is_ordered_by(name, descending)
    } else {
        Plan::is_not_ordered_by(name, descending)
    };
    Ok(CheckPlan { plan })
}

#[pyfunction]
#[pyo3(signature = (table, name, group, filter))]
fn _count<'py>(
    py: Python<'py>,
    table: &Bound<'py, PyAny>,
    name: Option<String>,
    group: Option<String>,
    filter: Vec<(String, String)>,
) -> PyResult<Bound<'py, PyAny>> {
    let batches = import_table(py, table)?;
    let failure = |error: EvaluationError| PyValueError::new_err(error.to_string());
    match group {
        None => {
            let count = py
                .detach(|| {
                    core_rs::operations::record_count(
                        &batches,
                        name.as_deref(),
                        filter,
                        &Budget::default(),
                    )
                })
                .map_err(failure)?;
            Ok(count.into_pyobject(py)?.into_any())
        }
        Some(group) => {
            let counts = py
                .detach(|| {
                    core_rs::operations::grouped_record_count(
                        &batches,
                        name.as_deref(),
                        &group,
                        filter,
                        &Budget::default(),
                    )
                })
                .map_err(failure)?;
            let result = PyDict::new(py);
            for (key, count) in counts.iter() {
                result.set_item(key, count)?;
            }
            Ok(result.into_any())
        }
    }
}

/// Builds a grouped `contains`/`does_not_contain` leaf on the named
/// key column against caller-owned group sets — the dict a
/// `_grouped_distinct` result produces. Membership is byte-exact;
/// `""` keys and values are ordinary members.
#[pyfunction]
fn _grouped_contains(
    name: &str,
    value: &str,
    grouped_values: HashMap<String, Vec<String>>,
    negated: bool,
    case_insensitive: bool,
) -> CheckPlan {
    let groups = Arc::new(core_rs::operations::GroupedDistinctValues::from_groups(
        grouped_values,
    ));
    CheckPlan {
        plan: match (negated, case_insensitive) {
            (false, false) => Plan::contains_grouped(name, value, groups),
            (true, false) => Plan::does_not_contain_grouped(name, value, groups),
            (false, true) => Plan::contains_case_insensitive_grouped(name, value, groups),
            (true, true) => Plan::does_not_contain_case_insensitive_grouped(name, value, groups),
        },
    }
}

/// A `minus`/`intersect` operand: a `list[str]` literal (a `$` inside
/// stays text) or a `$id` string naming an earlier operation's
/// list/set result.
fn list_operand(value: &Bound<'_, PyAny>) -> PyResult<ListOperand> {
    // A `str` extracts as `String`; a sequence of strings fails that
    // extraction and falls through to `Vec<String>` — a Python `str`
    // would otherwise iterate to single-character items.
    if let Ok(id) = value.extract::<String>() {
        if !id.starts_with('$') {
            return Err(PyValueError::new_err(format!(
                "a string list operand must be an operation $id, got {id:?}"
            )));
        }
        return Ok(ListOperand::Operation(id));
    }
    value
        .extract::<Vec<String>>()
        .map(|values| ListOperand::Values(values.into()))
        .map_err(|_| {
            PyValueError::new_err("a list operand must be a string list or an operation $id")
        })
}

/// Builds the symbolic set-left `contains`/`does_not_contain` leaf —
/// usable only inside a rule, testing whether the `set_id` list
/// contains `value`: a column name, or the fixed text itself when
/// `literal`.
#[pyfunction]
fn _contains_operation_list(
    set_id: &str,
    value: &str,
    literal: bool,
    negated: bool,
    case_insensitive: bool,
) -> PyResult<CheckPlan> {
    let operand = if literal {
        StringOperand::Literal(value.to_string())
    } else {
        StringOperand::Column(value.to_string())
    };
    let plan = match (negated, case_insensitive) {
        (false, false) => Plan::contains_operation_list(set_id, operand),
        (true, false) => Plan::does_not_contain_operation_list(set_id, operand),
        (false, true) => Plan::contains_case_insensitive_operation_list(set_id, operand),
        (true, true) => Plan::does_not_contain_case_insensitive_operation_list(set_id, operand),
    };
    plan.map(|plan| CheckPlan { plan })
        .map_err(|error| PyValueError::new_err(error.to_string()))
}

/// Builds the symbolic grouped `contains`/`does_not_contain` leaf —
/// the `name: $id` form usable only inside a rule, where the rule's
/// grouped `distinct` operation supplies the sets and the group-key
/// column.
#[pyfunction]
fn _grouped_contains_operation(
    set_id: &str,
    value: &str,
    negated: bool,
    case_insensitive: bool,
) -> CheckPlan {
    CheckPlan {
        plan: match (negated, case_insensitive) {
            (false, false) => Plan::contains_grouped_operation(set_id, value),
            (true, false) => Plan::does_not_contain_grouped_operation(set_id, value),
            (false, true) => Plan::contains_case_insensitive_grouped_operation(set_id, value),
            (true, true) => {
                Plan::does_not_contain_case_insensitive_grouped_operation(set_id, value)
            }
        },
    }
}

#[pyfunction]
#[pyo3(signature = (table, name, filter))]
fn _distinct<'py>(
    py: Python<'py>,
    table: &Bound<'py, PyAny>,
    name: String,
    filter: Vec<(String, String)>,
) -> PyResult<Bound<'py, PyList>> {
    let batches = import_table(py, table)?;
    let values = py
        .detach(|| core_rs::operations::distinct_typed(&batches, &name, filter, &Budget::default()))
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    match values {
        core_rs::operations::TypedDistinctValues::Text(values) => {
            Ok(PyList::new(py, values.values().iter().map(String::as_str))?)
        }
        core_rs::operations::TypedDistinctValues::Numeric(result) => match result.values() {
            core_rs::operations::NumericDistinctMembers::Int64(values) => {
                Ok(PyList::new(py, values.iter().copied())?)
            }
            core_rs::operations::NumericDistinctMembers::Float32(values) => {
                Ok(PyList::new(py, values.iter().copied())?)
            }
            core_rs::operations::NumericDistinctMembers::Float64(values) => {
                Ok(PyList::new(py, values.iter().copied())?)
            }
            core_rs::operations::NumericDistinctMembers::Decimal128(values, scale) => {
                let mut cells = Vec::with_capacity(values.len());
                for value in values {
                    cells.push(decimal128_py(py, *value, *scale)?);
                }
                Ok(PyList::new(py, cells)?)
            }
        },
    }
}

#[pyfunction]
fn _grouped_distinct<'py>(
    py: Python<'py>,
    table: &Bound<'py, PyAny>,
    name: String,
    group: String,
) -> PyResult<Bound<'py, PyDict>> {
    let batches = import_table(py, table)?;
    let groups = py
        .detach(|| {
            core_rs::operations::grouped_distinct(&batches, &name, &group, &Budget::default())
        })
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    let result = PyDict::new(py);
    for (key, values) in groups.iter() {
        result.set_item(key, PyList::new(py, values.iter().map(String::as_str))?)?;
    }
    Ok(result)
}

#[pyfunction]
fn _minus<'py>(
    py: Python<'py>,
    name: Vec<String>,
    subtract: Vec<String>,
) -> PyResult<Bound<'py, PyList>> {
    let values = py
        .detach(|| core_rs::operations::minus(&name, &subtract, &Budget::default()))
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    Ok(PyList::new(py, values.values().iter().map(String::as_str))?)
}

/// The distinct ASCII-uppercased dataset names across the submitted
/// entries, in first-occurrence order. `names` carries the
/// already-decoded `name` schema attribute per entry — positional
/// ids stand in for the dataset identity since the operation never
/// publishes them.
#[pyfunction]
fn _dataset_names(py: Python<'_>, names: Vec<Option<String>>) -> PyResult<Vec<String>> {
    let ids: Vec<String> = (0..names.len()).map(|index| index.to_string()).collect();
    let entries: Vec<DatasetEntry<'_>> = names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            let mut entry = DatasetEntry::new(&ids[index]);
            if let Some(name) = name {
                entry = entry.with_name(name);
            }
            entry
        })
        .collect();
    let values = py
        .detach(|| core_rs::operations::dataset_names(&entries, &Budget::default()))
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    Ok(values.values().to_vec())
}

/// Whether the imported metadata-only schema declares a field named
/// `name` — the `variable_exists` result; a `--`-prefixed name
/// expands against `domain`.
#[pyfunction]
fn _variable_exists(
    py: Python<'_>,
    schema: &Bound<'_, PyAny>,
    domain: Option<String>,
    name: &str,
) -> PyResult<bool> {
    let schema = import_metadata_schema(schema)?;
    let mut entry = DatasetEntry::new("dataset").with_schema(&schema);
    if let Some(domain) = &domain {
        entry = entry.with_domain(domain);
    }
    py.detach(|| core_rs::operations::variable_exists(entry, name))
        .map_err(|error| PyValueError::new_err(error.to_string()))
}

/// Whether every cell of `name` in the imported table is missing.
#[pyfunction]
fn _variable_is_null(py: Python<'_>, table: &Bound<'_, PyAny>, name: String) -> PyResult<bool> {
    let batches = import_table(py, table)?;
    py.detach(|| core_rs::operations::variable_is_null(&batches, &name))
        .map_err(|error| PyValueError::new_err(error.to_string()))
}

/// Converts the upstream `map` item dicts into typed entries:
/// `output` is the required result text, every other key a column
/// condition. Key order inside one item carries no meaning.
fn map_entries(
    entries: Vec<HashMap<String, String>>,
) -> PyResult<Vec<core_rs::operations::MapEntry>> {
    entries
        .into_iter()
        .map(|mut item| {
            let output = item
                .remove("output")
                .ok_or_else(|| PyValueError::new_err("a map item requires an \"output\" key"))?;
            let keys = item.into_iter().collect();
            Ok(core_rs::operations::MapEntry::new(keys, output))
        })
        .collect()
}

/// The per-row mapped outputs of the imported table — the standalone
/// `map` scan in original row order, `None` for unmatched tuples and
/// null key cells.
#[pyfunction]
#[pyo3(signature = (table, entries))]
fn _map(
    py: Python<'_>,
    table: &Bound<'_, PyAny>,
    entries: Vec<HashMap<String, String>>,
) -> PyResult<Vec<Option<String>>> {
    let batches = import_table(py, table)?;
    let entries = map_entries(entries)?;
    py.detach(|| core_rs::operations::map(&batches, &entries, &core_rs::Budget::default()))
        .map(|column| column.values().to_vec())
        .map_err(|error| PyValueError::new_err(error.to_string()))
}

/// The per-row split lists of the imported table — the standalone
/// `split_by` scan in original row order, `None` for input nulls.
#[pyfunction]
#[pyo3(signature = (table, name, delimiter))]
fn _split_by(
    py: Python<'_>,
    table: &Bound<'_, PyAny>,
    name: String,
    delimiter: String,
) -> PyResult<Vec<Option<Vec<String>>>> {
    let batches = import_table(py, table)?;
    py.detach(|| {
        core_rs::operations::split_by(&batches, &name, &delimiter, &core_rs::Budget::default())
    })
    .map(|column| column.values().to_vec())
    .map_err(|error| PyValueError::new_err(error.to_string()))
}

/// The per-row dictionary-code match flags of the imported table —
/// the standalone `valid_external_dictionary_code` scan in original
/// row order.
#[pyfunction]
#[pyo3(signature = (table, dictionary, name, dictionary_term_type, case_sensitive))]
fn _valid_external_dictionary_code(
    py: Python<'_>,
    table: &Bound<'_, PyAny>,
    dictionary: PyRef<'_, PyExternalDictionary>,
    name: String,
    dictionary_term_type: Option<String>,
    case_sensitive: bool,
) -> PyResult<Vec<bool>> {
    let batches = import_table(py, table)?;
    let dictionary = Arc::clone(&dictionary.inner);
    py.detach(|| {
        core_rs::operations::valid_external_dictionary_code(
            &batches,
            &name,
            &dictionary,
            dictionary_term_type.as_deref(),
            case_sensitive,
            &core_rs::Budget::default(),
        )
    })
    .map(|column| column.values().to_vec())
    .map_err(|error| PyValueError::new_err(error.to_string()))
}

/// The per-row dictionary-term match flags of the imported table —
/// the standalone `valid_external_dictionary_value` scan in original
/// row order.
#[pyfunction]
#[pyo3(signature = (table, dictionary, name, dictionary_term_type, case_sensitive))]
fn _valid_external_dictionary_value(
    py: Python<'_>,
    table: &Bound<'_, PyAny>,
    dictionary: PyRef<'_, PyExternalDictionary>,
    name: String,
    dictionary_term_type: Option<String>,
    case_sensitive: bool,
) -> PyResult<Vec<bool>> {
    let batches = import_table(py, table)?;
    let dictionary = Arc::clone(&dictionary.inner);
    py.detach(|| {
        core_rs::operations::valid_external_dictionary_value(
            &batches,
            &name,
            &dictionary,
            dictionary_term_type.as_deref(),
            case_sensitive,
            &core_rs::Budget::default(),
        )
    })
    .map(|column| column.values().to_vec())
    .map_err(|error| PyValueError::new_err(error.to_string()))
}

/// The number of listed entry schemas declaring `name` — the
/// `variable_count` result. `entries` carries the ordinary
/// `(id, name, domain, class, file_name, schema)` tuples with
/// metadata-only schemas; `target_domain` is the evaluated
/// dataset's domain.
#[pyfunction]
#[pyo3(signature = (entries, target_domain, name))]
fn _variable_count(
    py: Python<'_>,
    entries: Vec<EntryTuple>,
    target_domain: Option<String>,
    name: &str,
) -> PyResult<i64> {
    let schemas: Vec<Schema> = entries
        .iter()
        .map(|entry| import_metadata_schema(entry.5.bind(py)))
        .collect::<PyResult<_>>()?;
    let dataset_entries: Vec<DatasetEntry<'_>> = entries
        .iter()
        .zip(&schemas)
        .map(|(item, schema)| schema_dataset_attrs(dataset_entry(item).with_schema(schema), schema))
        .collect::<PyResult<_>>()?;
    py.detach(|| {
        core_rs::operations::variable_count(&dataset_entries, target_domain.as_deref(), name)
    })
    .map_err(|error| PyValueError::new_err(error.to_string()))
}

/// The submitted datasets' domain codes in first-appearance order —
/// the `study_domains` result. `domains` carries the
/// already-decoded `domain` schema attribute per entry — positional
/// ids stand in for the dataset identity since the operation never
/// publishes them.
#[pyfunction]
fn _study_domains(
    py: Python<'_>,
    domains: Vec<Option<String>>,
    schemas: Vec<Py<PyAny>>,
) -> PyResult<Vec<String>> {
    if schemas.len() != domains.len() {
        return Err(PyValueError::new_err(
            "domains and schemas must carry one item per table",
        ));
    }
    let schemas: Vec<Schema> = schemas
        .iter()
        .map(|schema| import_metadata_schema(schema.bind(py)))
        .collect::<PyResult<_>>()?;
    let ids: Vec<String> = (0..domains.len()).map(|index| index.to_string()).collect();
    let entries: Vec<DatasetEntry<'_>> = domains
        .iter()
        .enumerate()
        .zip(&schemas)
        .map(|((index, domain), schema)| {
            let mut entry = DatasetEntry::new(&ids[index]);
            if let Some(domain) = domain {
                entry = entry.with_domain(domain);
            }
            schema_dataset_attrs(entry, schema)
        })
        .collect::<PyResult<_>>()?;
    let values = py
        .detach(|| core_rs::operations::study_domains(&entries, &Budget::default()))
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    Ok(values.values().to_vec())
}

/// The referenced domain's declared variable names — the
/// `referenced_domain_variable_names` result over the submitted
/// entries: the first entry whose `domain` schema attribute matches
/// `domain` (ASCII case-insensitive) and carries a schema supplies
/// its uppercase field names; matching entries without a schema are
/// skipped, and a match with no usable schema errors.
#[pyfunction]
fn _referenced_domain_variable_names(
    py: Python<'_>,
    entries: Vec<EntryTuple>,
    domain: Option<String>,
) -> PyResult<Vec<String>> {
    let schemas: Vec<Schema> = entries
        .iter()
        .map(|entry| import_metadata_schema(entry.5.bind(py)))
        .collect::<PyResult<_>>()?;
    let dataset_entries: Vec<DatasetEntry<'_>> = entries
        .iter()
        .zip(&schemas)
        .map(|(item, schema)| schema_dataset_attrs(dataset_entry(item).with_schema(schema), schema))
        .collect::<PyResult<_>>()?;
    let values = py
        .detach(|| {
            core_rs::operations::referenced_domain_variable_names(
                &dataset_entries,
                domain.as_deref(),
                &Budget::default(),
            )
        })
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    Ok(values.values().to_vec())
}

/// The dataset's declared column names, ASCII-uppercased and in
/// schema order — the `get_column_order_from_dataset` result; a
/// zero-row table still reports its declared order.
#[pyfunction]
fn _get_column_order_from_dataset(
    py: Python<'_>,
    schema: &Bound<'_, PyAny>,
) -> PyResult<Vec<String>> {
    let schema = import_metadata_schema(schema)?;
    let values = py
        .detach(|| core_rs::operations::get_column_order_from_dataset(&schema, &Budget::default()))
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    Ok(values.values().to_vec())
}

/// The `name` values that also appear in `subtract`, in left
/// first-occurrence order — byte-exact or Unicode-case-folded, each
/// right value consumable once. Reads no table.
#[pyfunction]
fn _intersect(
    py: Python<'_>,
    name: Vec<Option<String>>,
    subtract: Vec<Option<String>>,
    case_sensitive: bool,
) -> PyResult<Vec<String>> {
    let left: Vec<Option<&str>> = name.iter().map(|value| value.as_deref()).collect();
    let right: Vec<Option<&str>> = subtract.iter().map(|value| value.as_deref()).collect();
    let values = py
        .detach(|| {
            core_rs::operations::intersect(&left, &right, case_sensitive, &Budget::default())
        })
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    Ok(values.values().to_vec())
}

/// The target domain's role-filtered Library variables intersected
/// with the imported metadata-only schema, in Library order.
#[pyfunction]
#[pyo3(signature = (library, schema, *, domain, dataset_class=None, key_value))]
fn _get_dataset_filtered_variables(
    py: Python<'_>,
    library: &PyLibraryMetadata,
    schema: &Bound<'_, PyAny>,
    domain: &str,
    dataset_class: Option<&str>,
    key_value: &str,
) -> PyResult<Vec<String>> {
    let schema = import_metadata_schema(schema)?;
    let library = Arc::clone(&library.inner);
    py.detach(|| {
        core_rs::operations::get_dataset_filtered_variables(
            &library,
            domain,
            dataset_class,
            &schema,
            "role",
            key_value,
            &Budget::default(),
        )
    })
    .map(|values| values.values().to_vec())
    .map_err(|error| PyValueError::new_err(error.to_string()))
}

/// Whether the explicitly related parent domain is absent from the IG.
#[pyfunction]
fn _related_domain_is_custom(library: &PyLibraryMetadata, parent_domain: &str) -> bool {
    core_rs::operations::related_domain_is_custom(&library.inner, parent_domain)
}

/// `(is_custom, label)` for the named IG domain — the two scalar
/// `domain_*` operations in one call.
#[pyfunction]
fn _library_domain(
    py: Python<'_>,
    library: &PyLibraryMetadata,
    domain: &str,
) -> (bool, Option<String>) {
    let library = &library.inner;
    py.detach(|| {
        (
            core_rs::operations::domain_is_custom(library, domain),
            core_rs::operations::domain_label(library, domain).map(str::to_string),
        )
    })
}

/// The Library list operations in one dispatch — `operation`
/// is one of the public `Operations` method names and each wrapper
/// passes only the parameters its operation reads; an unknown name
/// or a missing parameter is a definition error.
#[pyfunction]
#[pyo3(signature = (library, operation, *, domain=None, dataset_class=None, domain_class=None, parent_domain=None, parent_class=None, key_name=None, key_value=None, label=None, attribute_name=None))]
fn _library_list(
    py: Python<'_>,
    library: &PyLibraryMetadata,
    operation: &str,
    domain: Option<&str>,
    dataset_class: Option<&str>,
    domain_class: Option<&str>,
    parent_domain: Option<&str>,
    parent_class: Option<&str>,
    key_name: Option<&str>,
    key_value: Option<&str>,
    label: Option<&str>,
    attribute_name: Option<&str>,
) -> PyResult<Vec<String>> {
    let library = Arc::clone(&library.inner);
    let values = py
        .detach(
            || -> Result<core_rs::operations::StringList, EvaluationError> {
                let budget = Budget::default();
                fn required<'a>(
                    value: Option<&'a str>,
                    operation: &str,
                    name: &str,
                ) -> Result<&'a str, EvaluationError> {
                    value.ok_or_else(|| EvaluationError::InvalidDefinition {
                        reason: format!("operation {operation:?} requires {name}"),
                    })
                }
                match operation {
                    "standard_domains" => {
                        core_rs::operations::standard_domains(&library, domain_class, &budget)
                    }
                    "variable_names" => core_rs::operations::variable_names(&library, &budget),
                    "get_library_class_domains" => core_rs::operations::get_library_class_domains(
                        &library,
                        domain_class,
                        &budget,
                    ),
                    "expected_variables" => core_rs::operations::expected_variables(
                        &library,
                        required(domain, operation, "domain")?,
                        dataset_class,
                        &budget,
                    ),
                    "required_variables" => core_rs::operations::required_variables(
                        &library,
                        required(domain, operation, "domain")?,
                        dataset_class,
                        &budget,
                    ),
                    "permissible_variables" => core_rs::operations::permissible_variables(
                        &library,
                        required(domain, operation, "domain")?,
                        dataset_class,
                        &budget,
                    ),
                    "get_column_order_from_library" => {
                        core_rs::operations::get_column_order_from_library(
                            &library,
                            required(domain, operation, "domain")?,
                            &budget,
                        )
                    }
                    "get_model_column_order" => core_rs::operations::get_model_column_order(
                        &library,
                        required(domain, operation, "domain")?,
                        dataset_class,
                        &budget,
                    ),
                    "get_model_filtered_variables" => {
                        core_rs::operations::get_model_filtered_variables(
                            &library,
                            required(domain, operation, "domain")?,
                            dataset_class,
                            required(key_name, operation, "key_name")?,
                            required(key_value, operation, "key_value")?,
                            &budget,
                        )
                    }
                    "get_parent_model_column_order" => {
                        core_rs::operations::get_parent_model_column_order(
                            &library,
                            required(parent_domain, operation, "parent_domain")?,
                            parent_class,
                            &budget,
                        )
                    }
                    "label_referenced_variable_metadata" => {
                        core_rs::operations::label_referenced_variable_metadata(
                            &library,
                            required(label, operation, "label")?,
                            attribute_name.unwrap_or("role"),
                            &budget,
                        )
                    }
                    other => Err(EvaluationError::InvalidDefinition {
                        reason: format!("unknown library operation {other:?}"),
                    }),
                }
            },
        )
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    Ok(values.values().to_vec())
}

/// The sorted `alpha_3` codes of the selected codelist — `None` or
/// an unrecognized name selects the combined ISO 3166 + GENC list.
/// Reads no table.
#[pyfunction]
fn _get_countries(py: Python<'_>, codelist: Option<String>) -> PyResult<Vec<String>> {
    let values = py
        .detach(|| core_rs::operations::get_countries(codelist.as_deref(), &Budget::default()))
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    Ok(values.values().to_vec())
}

/// `get_codelist_attributes` over already-loaded CT packages —
/// `conditions` is the flattened `(key, Option<value>)` list the
/// typed `CtCondition` parser consumes; a `ValueError` surfaces
/// definition and capacity failures.
#[pyfunction]
#[pyo3(signature = (packages, ct_attribute, conditions))]
fn _codelist_attributes(
    py: Python<'_>,
    packages: Vec<Py<PyCtMetadata>>,
    ct_attribute: &str,
    conditions: Vec<(String, Option<String>)>,
) -> PyResult<Vec<String>> {
    let packages: Vec<Arc<CtMetadata>> = packages
        .iter()
        .map(|package| package.borrow(py).inner.clone())
        .collect();
    let values = py
        .detach(
            || -> Result<core_rs::operations::StringList, EvaluationError> {
                let budget = Budget::default();
                let attribute = core_rs::operations::CtAttribute::parse(ct_attribute)?;
                let conditions = conditions
                    .iter()
                    .map(|(name, value)| {
                        core_rs::operations::CtCondition::parse(name, value.as_deref())
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let refs: Vec<&CtMetadata> = packages.iter().map(Arc::as_ref).collect();
                core_rs::operations::get_codelist_attributes(&refs, attribute, &conditions, &budget)
            },
        )
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    Ok(values.values().to_vec())
}

/// `define_extended_terms_in_ct` over a parsed Define-XML
/// document — the extension-flagged coded values whose C-coded CT
/// list carries a matching term in the provided packages only.
#[pyfunction]
#[pyo3(signature = (define, packages, *, case_sensitive=true))]
fn _define_extended_terms_in_ct(
    py: Python<'_>,
    define: PyRef<'_, PyDefineMetadata>,
    packages: Vec<Py<PyCtMetadata>>,
    case_sensitive: bool,
) -> PyResult<Vec<String>> {
    let packages: Vec<Arc<CtMetadata>> = packages
        .iter()
        .map(|package| package.borrow(py).inner.clone())
        .collect();
    let define = define.inner.clone();
    let values = py
        .detach(
            || -> Result<core_rs::operations::StringList, EvaluationError> {
                let refs: Vec<&CtMetadata> = packages.iter().map(Arc::as_ref).collect();
                core_rs::operations::define_extended_terms_in_ct(
                    &define,
                    &refs,
                    case_sensitive,
                    &Budget::default(),
                )
            },
        )
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    Ok(values.values().to_vec())
}

/// `define_extensible_codelists` over a parsed Define-XML
/// document — the extended-term coded values in request or document
/// order, duplicates preserved.
#[pyfunction]
fn _define_extensible_codelists(
    py: Python<'_>,
    define: PyRef<'_, PyDefineMetadata>,
    codelists: Vec<String>,
) -> PyResult<Vec<String>> {
    let define = define.inner.clone();
    let values = py
        .detach(
            || -> Result<core_rs::operations::StringList, EvaluationError> {
                core_rs::operations::define_extensible_codelists(
                    &define,
                    &codelists,
                    &Budget::default(),
                )
            },
        )
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    Ok(values.values().to_vec())
}

/// `valid_define_external_dictionary_version` — exact equality of
/// the Define-declared and loaded distribution versions.
#[pyfunction]
fn _valid_define_external_dictionary_version(
    define: PyRef<'_, PyDefineMetadata>,
    dictionary: PyRef<'_, PyExternalDictionary>,
) -> PyResult<bool> {
    core_rs::operations::valid_define_external_dictionary_version(&define.inner, &dictionary.inner)
        .map_err(|error| PyValueError::new_err(error.to_string()))
}

/// `codelist_terms` over one fixed package — the term or codelist
/// values of the named codelists in request order, duplicates
/// preserved.
#[pyfunction]
#[pyo3(signature = (package, codelists, level, returntype))]
fn _codelist_terms(
    py: Python<'_>,
    package: &PyCtMetadata,
    codelists: Vec<String>,
    level: &str,
    returntype: &str,
) -> PyResult<Vec<String>> {
    let package = package.inner.clone();
    let values = py
        .detach(
            || -> Result<core_rs::operations::StringList, EvaluationError> {
                let level = core_rs::operations::CodelistLevel::parse(level)?;
                let returntype = core_rs::operations::CodelistReturnType::parse(returntype)?;
                core_rs::operations::codelist_terms(
                    &package,
                    &codelists,
                    level,
                    returntype,
                    &Budget::default(),
                )
            },
        )
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    Ok(values.values().to_vec())
}

/// `codelist_extensible` over one fixed package — `true`/`false`,
/// or `None` when the list's `extensible` attribute is absent.
#[pyfunction]
fn _codelist_extensible(package: &PyCtMetadata, codelist: &str) -> PyResult<Option<bool>> {
    core_rs::operations::codelist_extensible(&package.inner, codelist)
        .map_err(|error| PyValueError::new_err(error.to_string()))
}

/// `valid_codelist_dates` over declared package ids — each id
/// parses through `CtPackageId::parse`; the caller's `standard`
/// selects the default family when `package_types` is absent.
#[pyfunction]
#[pyo3(signature = (package_ids, *, standard=None, package_types=None))]
fn _valid_codelist_dates(
    py: Python<'_>,
    package_ids: Vec<String>,
    standard: Option<&str>,
    package_types: Option<Vec<String>>,
) -> PyResult<Vec<String>> {
    let values = py
        .detach(
            || -> Result<core_rs::operations::StringList, EvaluationError> {
                let budget = Budget::default();
                let packages = package_ids
                    .iter()
                    .map(|id| core_rs::CtPackageId::parse(id))
                    .collect::<Result<Vec<_>, _>>()?;
                core_rs::operations::valid_codelist_dates(
                    &packages,
                    standard,
                    package_types.as_deref(),
                    &budget,
                )
            },
        )
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    Ok(values.values().to_vec())
}

/// The shared scalar table aggregate behind `_min_date`/`_max_date`/
/// `_max`: import the batches, run the Rust aggregation under the
/// default budget, and project the typed result cell.
fn scalar_aggregate<'py>(
    py: Python<'py>,
    table: &Bound<'py, PyAny>,
    name: String,
    filter: Vec<(String, String)>,
    aggregate: fn(
        &[RecordBatch],
        &str,
        Vec<(String, String)>,
        &Budget,
    ) -> Result<core_rs::operations::AggregateValue, EvaluationError>,
) -> PyResult<Bound<'py, PyAny>> {
    let batches = import_table(py, table)?;
    let result = py
        .detach(|| aggregate(&batches, &name, filter, &Budget::default()))
        .map_err(|error: EvaluationError| PyValueError::new_err(error.to_string()))?;
    output_cell(py, result.value())
}

/// The earliest complete local calendar date in `name` — `""` when
/// no cell qualifies.
#[pyfunction]
#[pyo3(signature = (table, name, filter))]
fn _min_date<'py>(
    py: Python<'py>,
    table: &Bound<'py, PyAny>,
    name: String,
    filter: Vec<(String, String)>,
) -> PyResult<Bound<'py, PyAny>> {
    scalar_aggregate(py, table, name, filter, core_rs::operations::min_date)
}

/// The latest complete local calendar date in `name` — `""` when no
/// cell qualifies.
#[pyfunction]
#[pyo3(signature = (table, name, filter))]
fn _max_date<'py>(
    py: Python<'py>,
    table: &Bound<'py, PyAny>,
    name: String,
    filter: Vec<(String, String)>,
) -> PyResult<Bound<'py, PyAny>> {
    scalar_aggregate(py, table, name, filter, core_rs::operations::max_date)
}

/// The greatest non-null value of `name` — a typed int/float/str
/// result, `None` when no cell qualifies.
#[pyfunction]
#[pyo3(signature = (table, name, filter))]
fn _max<'py>(
    py: Python<'py>,
    table: &Bound<'py, PyAny>,
    name: String,
    filter: Vec<(String, String)>,
) -> PyResult<Bound<'py, PyAny>> {
    scalar_aggregate(py, table, name, filter, core_rs::operations::max)
}

/// The smallest non-null `Int64`/`Float64` value of `name` — `None`
/// when no cell qualifies.
#[pyfunction]
#[pyo3(signature = (table, name, filter))]
fn _min<'py>(
    py: Python<'py>,
    table: &Bound<'py, PyAny>,
    name: String,
    filter: Vec<(String, String)>,
) -> PyResult<Bound<'py, PyAny>> {
    scalar_aggregate(py, table, name, filter, core_rs::operations::min)
}

/// The arithmetic mean of the non-null `Int64`/`Float64` values of
/// `name` — `None` when no cell qualifies.
#[pyfunction]
#[pyo3(signature = (table, name, filter))]
fn _mean<'py>(
    py: Python<'py>,
    table: &Bound<'py, PyAny>,
    name: String,
    filter: Vec<(String, String)>,
) -> PyResult<Bound<'py, PyAny>> {
    scalar_aggregate(py, table, name, filter, core_rs::operations::mean)
}

/// The study-day difference of two ISO date texts — `None` when
/// either is absent or fails strict validation. Reads no table.
#[pyfunction]
#[pyo3(signature = (target, reference))]
fn _dy(target: Option<&str>, reference: Option<&str>) -> Option<i64> {
    core_rs::operations::dy(target, reference)
}

/// The shared variable-length aggregation behind
/// `_global_max_variable_length`/`_global_min_variable_length`/
/// `_max_variable_value_length`: import the batches, run the Rust
/// scan under the default budget, and project the lexical dict of
/// `int`/`None` lengths.
fn variable_length_aggregate<'py>(
    py: Python<'py>,
    table: &Bound<'py, PyAny>,
    aggregate: fn(
        &[RecordBatch],
        &Budget,
    ) -> Result<core_rs::operations::VariableLengthValues, EvaluationError>,
) -> PyResult<Bound<'py, PyDict>> {
    let batches = import_table(py, table)?;
    let result = py
        .detach(|| aggregate(&batches, &Budget::default()))
        .map_err(|error: EvaluationError| PyValueError::new_err(error.to_string()))?;
    let dict = PyDict::new(py);
    for (name, length) in result.values() {
        dict.set_item(name, length)?;
    }
    Ok(dict)
}

/// The greatest declared `variable_length` per `variable_name` — a
/// dict of `int`/`None` in lexical name order.
#[pyfunction]
fn _global_max_variable_length<'py>(
    py: Python<'py>,
    table: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyDict>> {
    variable_length_aggregate(py, table, core_rs::operations::global_max_variable_length)
}

/// The smallest declared `variable_length` per `variable_name`.
#[pyfunction]
fn _global_min_variable_length<'py>(
    py: Python<'py>,
    table: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyDict>> {
    variable_length_aggregate(py, table, core_rs::operations::global_min_variable_length)
}

/// The greatest measured `variable_max_value_length` per
/// `variable_name`.
#[pyfunction]
fn _max_variable_value_length<'py>(
    py: Python<'py>,
    table: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyDict>> {
    variable_length_aggregate(py, table, core_rs::operations::max_variable_value_length)
}

/// One composite group key as a Python tuple — `str` for `Text`,
/// `int` for `Int64`, `None` for `Null`, in declared component
/// order.
fn group_key_tuple<'py>(
    py: Python<'py>,
    key: &[core_rs::operations::GroupKeyPart<'_>],
) -> PyResult<Bound<'py, PyTuple>> {
    let mut parts = Vec::with_capacity(key.len());
    for part in key {
        parts.push(match part {
            core_rs::operations::GroupKeyPart::Null => py.None().into_bound(py),
            core_rs::operations::GroupKeyPart::Text(text) => PyString::new(py, text).into_any(),
            core_rs::operations::GroupKeyPart::Int64(number) => {
                number.into_pyobject(py)?.into_any()
            }
            core_rs::operations::GroupKeyPart::Float32(number) => {
                number.into_pyobject(py)?.into_any()
            }
            core_rs::operations::GroupKeyPart::Float64(number) => {
                number.into_pyobject(py)?.into_any()
            }
            core_rs::operations::GroupKeyPart::Decimal128(coefficient, scale) => {
                decimal128_py(py, *coefficient, *scale)?
            }
        });
    }
    PyTuple::new(py, parts)
}

/// The shared `_by` grouped aggregation: import the batches, run the
/// Rust scan under the default budget, and project every observed
/// composite key as a tuple of `str`/numeric/`None` parts.
fn grouped_aggregate<'py, V: Send>(
    py: Python<'py>,
    table: &Bound<'py, PyAny>,
    group: Vec<String>,
    scan: impl for<'a> FnOnce(
        &'a [RecordBatch],
        &[&str],
        &Budget,
    ) -> Result<core_rs::operations::GroupedValues<'a, V>, EvaluationError>
    + Send,
    cell: impl Fn(Python<'py>, &V) -> PyResult<Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyDict>> {
    let batches = import_table(py, table)?;
    let keys: Vec<&str> = group.iter().map(String::as_str).collect();
    let grouped = py
        .detach(|| scan(&batches, &keys, &Budget::default()))
        .map_err(|error: EvaluationError| PyValueError::new_err(error.to_string()))?;
    let result = PyDict::new(py);
    for (key, value) in grouped.iter() {
        result.set_item(group_key_tuple(py, key)?, cell(py, value)?)?;
    }
    Ok(result)
}

/// The matching-row count per composite `group` key, keyed by tuple.
#[pyfunction]
#[pyo3(signature = (table, group, name, filter))]
fn _grouped_record_count_by<'py>(
    py: Python<'py>,
    table: &Bound<'py, PyAny>,
    group: Vec<String>,
    name: Option<String>,
    filter: Vec<(String, String)>,
) -> PyResult<Bound<'py, PyDict>> {
    grouped_aggregate(
        py,
        table,
        group,
        |batches, keys, budget| {
            core_rs::operations::grouped_record_count_by(
                batches,
                name.as_deref(),
                keys,
                filter,
                budget,
            )
        },
        |py, count| Ok(count.into_pyobject(py)?.into_any()),
    )
}

/// The sorted distinct non-null `name` values per composite `group`
/// key, keyed by tuple. Written out rather than through
/// `grouped_aggregate` because `Vec<&'a str>` ties the value type to
/// the batch borrow.
#[pyfunction]
#[pyo3(signature = (table, name, group, filter))]
fn _grouped_distinct_by<'py>(
    py: Python<'py>,
    table: &Bound<'py, PyAny>,
    name: String,
    group: Vec<String>,
    filter: Vec<(String, String)>,
) -> PyResult<Bound<'py, PyDict>> {
    let batches = import_table(py, table)?;
    let keys: Vec<&str> = group.iter().map(String::as_str).collect();
    let grouped = py
        .detach(|| {
            core_rs::operations::grouped_distinct_by(
                &batches,
                &name,
                &keys,
                filter,
                &Budget::default(),
            )
        })
        .map_err(|error: EvaluationError| PyValueError::new_err(error.to_string()))?;
    let result = PyDict::new(py);
    for (key, values) in grouped.iter() {
        result.set_item(
            group_key_tuple(py, key)?,
            PyList::new(py, values.iter().copied())?,
        )?;
    }
    Ok(result)
}

/// The shared `_by` extrema behind `_grouped_min_date_by`/
/// `_grouped_max_date_by`/`_grouped_max_by` — the `grouped_aggregate`
/// call with `output_cell` projecting each group's typed result.
fn grouped_extrema<'py>(
    py: Python<'py>,
    table: &Bound<'py, PyAny>,
    name: String,
    group: Vec<String>,
    filter: Vec<(String, String)>,
    aggregate: for<'a> fn(
        &'a [RecordBatch],
        &str,
        &[&str],
        Vec<(String, String)>,
        &Budget,
    ) -> Result<
        core_rs::operations::GroupedValues<'a, OutputValue>,
        EvaluationError,
    >,
) -> PyResult<Bound<'py, PyDict>> {
    grouped_aggregate(
        py,
        table,
        group,
        |batches, keys, budget| aggregate(batches, &name, keys, filter, budget),
        output_cell,
    )
}

/// The earliest complete local calendar date in `name` per composite
/// `group` key — `""` for a group with no qualifying cell.
#[pyfunction]
#[pyo3(signature = (table, name, group, filter))]
fn _grouped_min_date_by<'py>(
    py: Python<'py>,
    table: &Bound<'py, PyAny>,
    name: String,
    group: Vec<String>,
    filter: Vec<(String, String)>,
) -> PyResult<Bound<'py, PyDict>> {
    grouped_extrema(
        py,
        table,
        name,
        group,
        filter,
        core_rs::operations::grouped_min_date_by,
    )
}

/// The latest complete local calendar date in `name` per composite
/// `group` key — `""` for a group with no qualifying cell.
#[pyfunction]
#[pyo3(signature = (table, name, group, filter))]
fn _grouped_max_date_by<'py>(
    py: Python<'py>,
    table: &Bound<'py, PyAny>,
    name: String,
    group: Vec<String>,
    filter: Vec<(String, String)>,
) -> PyResult<Bound<'py, PyDict>> {
    grouped_extrema(
        py,
        table,
        name,
        group,
        filter,
        core_rs::operations::grouped_max_date_by,
    )
}

/// The greatest non-null value of `name` per composite `group` key —
/// a typed `str`/`int`/`float` cell, `None` for a group with no
/// competing value.
#[pyfunction]
#[pyo3(signature = (table, name, group, filter))]
fn _grouped_max_by<'py>(
    py: Python<'py>,
    table: &Bound<'py, PyAny>,
    name: String,
    group: Vec<String>,
    filter: Vec<(String, String)>,
) -> PyResult<Bound<'py, PyDict>> {
    grouped_extrema(
        py,
        table,
        name,
        group,
        filter,
        core_rs::operations::grouped_max_by,
    )
}

/// The smallest non-null `Int64`/`Float64` value of `name` per
/// composite `group` key — `None` for a group with no competing value.
#[pyfunction]
#[pyo3(signature = (table, name, group, filter))]
fn _grouped_min_by<'py>(
    py: Python<'py>,
    table: &Bound<'py, PyAny>,
    name: String,
    group: Vec<String>,
    filter: Vec<(String, String)>,
) -> PyResult<Bound<'py, PyDict>> {
    grouped_extrema(
        py,
        table,
        name,
        group,
        filter,
        core_rs::operations::grouped_min_by,
    )
}

/// One submission metadata attribute — `"dataset_name"` or
/// `"dataset_size"` — read off the imported metadata-only schema;
/// no table rows are materialized.
#[pyfunction]
fn _extract_metadata<'py>(
    py: Python<'py>,
    schema: &Bound<'py, PyAny>,
    name: &str,
) -> PyResult<Bound<'py, PyAny>> {
    let schema = import_schema(schema)?;
    let value = py
        .detach(|| {
            core_rs::operations::extract_metadata(
                DatasetEntry::new("dataset").with_schema(&schema),
                name,
            )
        })
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    output_cell(py, &value)
}

/// The distribution version carried by `dictionary` —
/// `ValueError` when the loaded dictionary has none.
#[pyfunction]
fn _get_external_dictionary_version(dictionary: &PyExternalDictionary) -> PyResult<String> {
    core_rs::operations::get_external_dictionary_version(&dictionary.inner)
        .map(str::to_string)
        .map_err(|error| PyValueError::new_err(error.to_string()))
}

/// The `ExternalCodeList` `Version` `define` declares for
/// `dictionary_type` — `ValueError` on an unknown family or no
/// declared non-empty version.
#[pyfunction]
#[pyo3(signature = (define, *, dictionary_type))]
fn _get_define_external_dictionary_version(
    define: &PyDefineMetadata,
    dictionary_type: &str,
) -> PyResult<String> {
    let dictionary_type: ExternalDictionaryType = dictionary_type
        .parse()
        .map_err(|error: EvaluationError| PyValueError::new_err(error.to_string()))?;
    core_rs::operations::get_define_external_dictionary_version(&define.inner, dictionary_type)
        .map(str::to_string)
        .map_err(|error| PyValueError::new_err(error.to_string()))
}

/// One `define_variable_metadata` attribute read against a parsed
/// define — the standalone counterpart of the cell check's `$id`
/// results. `define_variable_name`/`label`/`origin_type` yield text,
/// `is_collected` a bool, and a declared-but-absent attribute `None`.
#[pyfunction]
fn _define_variable_metadata<'py>(
    py: Python<'py>,
    define: &PyDefineMetadata,
    dataset: &str,
    name: &str,
    attribute_name: &str,
) -> PyResult<Bound<'py, PyAny>> {
    let inner = Arc::clone(&define.inner);
    let value = py
        .detach(move || core_rs::define_variable_metadata(&inner, dataset, name, attribute_name))
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    output_cell(py, &value)
}

#[pyfunction]
fn _all(children: Vec<PyRef<'_, CheckPlan>>) -> CheckPlan {
    CheckPlan {
        plan: Plan::all(children.iter().map(|child| child.plan.clone())),
    }
}

#[pyfunction]
fn _any(children: Vec<PyRef<'_, CheckPlan>>) -> CheckPlan {
    CheckPlan {
        plan: Plan::any(children.iter().map(|child| child.plan.clone())),
    }
}

#[pyfunction]
fn _not(child: PyRef<'_, CheckPlan>) -> CheckPlan {
    CheckPlan {
        plan: Plan::not(child.plan.clone()),
    }
}

fn import_batches(table: &Bound<'_, PyAny>) -> PyResult<Vec<RecordBatch>> {
    let capsule = table
        .call_method0("__arrow_c_stream__")?
        .cast_into::<PyCapsule>()?;
    let pointer = capsule.pointer_checked(Some(c"arrow_array_stream"))?;
    // The PyArrow capsule supplies a live C stream. from_raw moves ownership
    // into the reader and leaves a released stream in the capsule.
    let reader = unsafe { ArrowArrayStreamReader::from_raw(pointer.cast().as_ptr()) }
        .map_err(|error| PyValueError::new_err(format!("cannot import Arrow stream: {error}")))?;
    let schema = reader.schema();
    let mut batches = reader.collect::<Result<Vec<_>, _>>().map_err(|error| {
        PyValueError::new_err(format!("cannot read Arrow record batch: {error}"))
    })?;
    if batches.is_empty() {
        batches.push(RecordBatch::new_empty(schema));
    }

    Ok(batches)
}

fn status_text(status: ExecutionStatus) -> &'static str {
    match status {
        ExecutionStatus::Succeeded => "succeeded",
        ExecutionStatus::Incomplete => "incomplete",
        ExecutionStatus::Unsupported => "unsupported",
        ExecutionStatus::Error => "error",
    }
}

/// Serializes physical and logical reports with their input attributes.
fn result_dict<'py>(
    py: Python<'py>,
    report: &SubmissionReport,
    entries: &[EntryTuple],
) -> PyResult<Bound<'py, PyDict>> {
    let result = PyDict::new(py);
    result.set_item("rule_id", report.rule_id())?;
    let sensitivity = report.sensitivity().map(|sensitivity| match sensitivity {
        Sensitivity::Record => "record",
        Sensitivity::Dataset => "dataset",
        Sensitivity::Group => "group",
        Sensitivity::Study => "study",
    });
    result.set_item("sensitivity", sensitivity)?;
    result.set_item("message", report.message())?;
    let status = match report.status() {
        ExecutionStatus::Succeeded => "accepted",
        ExecutionStatus::Unsupported => "unsupported",
        _ => "error",
    };
    result.set_item("status", status)?;
    let diagnostic = report
        .diagnostic()
        .map(|d| diagnostic_dict(py, d))
        .transpose()?;
    result.set_item("diagnostic", diagnostic)?;
    let metadata = report.rule_metadata();
    let metadata_dict = PyDict::new(py);
    metadata_dict.set_item("core_version", metadata.core_version.as_deref())?;
    metadata_dict.set_item("core_status", metadata.core_status.as_deref())?;
    metadata_dict.set_item("executability", metadata.executability.as_deref())?;
    let authorities = PyList::empty(py);
    for authority in &metadata.authorities {
        let entry = PyDict::new(py);
        entry.set_item("organization", authority.organization.as_str())?;
        entry.set_item("standard", authority.standard.as_str())?;
        entry.set_item("standard_version", authority.standard_version.as_str())?;
        entry.set_item("substandard", authority.substandard.as_deref())?;
        entry.set_item(
            "rule_identifier_id",
            authority.rule_identifier_id.as_deref(),
        )?;
        entry.set_item(
            "rule_identifier_version",
            authority.rule_identifier_version.as_deref(),
        )?;
        authorities.append(entry)?;
    }
    metadata_dict.set_item("authorities", authorities)?;
    metadata_dict.set_item("source_sha256", metadata.source_sha256.as_deref())?;
    metadata_dict.set_item("definition_sha256", metadata.definition_sha256.as_deref())?;
    result.set_item("rule_metadata", metadata_dict)?;
    let reports = PyList::empty(py);
    for entry_report in report.reports() {
        let id = entry_report.dataset_id();
        let logical = report.domain_result(id);
        let mut physical_index = None;
        let (name, domain, class, file_name) = if let Some(logical) = logical {
            (
                Some(logical.domain()),
                Some(logical.domain()),
                logical.dataset_class(),
                None,
            )
        } else {
            let index = input_index(id)?;
            physical_index = Some(index);
            let (_, name, domain, class, file_name, _) = &entries[index];
            (
                name.as_deref(),
                domain.as_deref(),
                class.as_deref(),
                file_name.as_deref(),
            )
        };
        let entry = entry_dict(py, entry_report, report, name, domain, class, file_name)?;
        if let Some(logical) = logical {
            entry.set_item("source_input_indices", logical.source_input_indices())?;
        } else {
            entry.set_item("source_input_index", physical_index)?;
        }
        reports.append(entry)?;
    }
    result.set_item("reports", reports)?;
    if let Some(presence) = report.define_presence() {
        result.set_item("define_presence", presence_dict(py, presence)?)?;
    }
    if let Some(study) = report.study() {
        result.set_item("study", study_dict(py, study, report)?)?;
    }
    Ok(result)
}

/// Serializes the rule-wide `Sensitivity: Study` result — the same
/// status/outcome/diagnostic shape as a per-dataset report, with at
/// most one study finding in place of the per-dataset list.
fn study_dict<'py>(
    py: Python<'py>,
    report: &core_rs::StudyReport,
    submission: &SubmissionReport,
) -> PyResult<Bound<'py, PyDict>> {
    let result = PyDict::new(py);
    result.set_item("status", status_text(report.status()))?;
    let outcome = report.outcome().map(|outcome| match outcome {
        CheckOutcome::Pass => "pass",
        CheckOutcome::Fail => "fail",
        CheckOutcome::Skip => "skip",
    });
    result.set_item("outcome", outcome)?;
    let diagnostic = report
        .diagnostic()
        .map(|d| diagnostic_dict(py, d))
        .transpose()?;
    result.set_item("diagnostic", diagnostic)?;
    let finding = report
        .finding()
        .map(|finding| {
            let entry = PyDict::new(py);
            entry.set_item("message", finding.message())?;
            let reason = PyDict::new(py);
            match finding.reason() {
                core_rs::StudyReason::MissingDomain(domain) => {
                    reason.set_item("code", "missing_domain")?;
                    reason.set_item("domain", domain)?;
                }
                core_rs::StudyReason::MissingStfFileTags(tags) => {
                    reason.set_item("code", "missing_stf_file_tags")?;
                    reason.set_item("tags", tags)?;
                }
                core_rs::StudyReason::MissingDefineXml => {
                    reason.set_item("code", "missing_define_xml")?;
                }
                core_rs::StudyReason::MissingTrialDesignDatasets(domains) => {
                    reason.set_item("code", "missing_trial_design_datasets")?;
                    reason.set_item("domains", PyList::new(py, domains.values())?)?;
                }
                core_rs::StudyReason::DuplicateExtendedTerms(terms) => {
                    reason.set_item("code", "duplicate_extended_terms")?;
                    reason.set_item("terms", PyList::new(py, terms.values())?)?;
                }
                core_rs::StudyReason::CheckFailed => {
                    reason.set_item("code", "check_failed")?;
                }
            }
            entry.set_item("reason", reason)?;
            let values = PyDict::new(py);
            for scalar in finding.values() {
                let value = PyDict::new(py);
                value.set_item("value", output_cell(py, scalar.value())?)?;
                set_source(&value, submission, scalar.source_dataset_id(), true)?;
                values.set_item(scalar.name(), value)?;
            }
            entry.set_item("values", values)?;
            Ok::<_, PyErr>(entry)
        })
        .transpose()?;
    result.set_item("finding", finding)?;
    Ok(result)
}

/// Serializes the rule-wide `Domain Presence Check against Define
/// XML` result — the same status/outcome/diagnostic shape as a
/// per-dataset report, with `ItemGroupDef` findings in place of
/// rows. `source_input_index` names the submitted dataset's input
/// position the way a joined-table output does.
fn presence_dict<'py>(
    py: Python<'py>,
    report: &core_rs::DefinePresenceReport,
) -> PyResult<Bound<'py, PyDict>> {
    let result = PyDict::new(py);
    result.set_item("status", status_text(report.status()))?;
    let outcome = report.outcome().map(|outcome| match outcome {
        CheckOutcome::Pass => "pass",
        CheckOutcome::Fail => "fail",
        CheckOutcome::Skip => "skip",
    });
    result.set_item("outcome", outcome)?;
    let diagnostic = report
        .diagnostic()
        .map(|d| diagnostic_dict(py, d))
        .transpose()?;
    result.set_item("diagnostic", diagnostic)?;
    let findings = PyList::empty(py);
    for finding in report.findings() {
        let entry = PyDict::new(py);
        entry.set_item("item_group_oid", finding.item_group_oid())?;
        entry.set_item("dataset_name", finding.dataset_name())?;
        let source_input_index = finding
            .submitted_dataset_id()
            .map(|id| {
                id.parse::<usize>().map_err(|_| {
                    PyValueError::new_err(format!(
                        "a presence finding names an unparseable source input {id:?}"
                    ))
                })
            })
            .transpose()?;
        entry.set_item("source_input_index", source_input_index)?;
        let values = PyDict::new(py);
        for output in finding.values() {
            values.set_item(output.name(), output_cell(py, output.value())?)?;
        }
        entry.set_item("values", values)?;
        findings.append(entry)?;
    }
    let finding_count = match outcome {
        Some("fail") => Some(findings.len()),
        Some("pass") => Some(0usize),
        _ => None,
    };
    result.set_item("finding_count", finding_count)?;
    result.set_item("findings", findings)?;
    Ok(result)
}

fn entry_dict<'py>(
    py: Python<'py>,
    report: &core_rs::RuleReport,
    submission: &SubmissionReport,
    name: Option<&str>,
    domain: Option<&str>,
    class: Option<&str>,
    file_name: Option<&str>,
) -> PyResult<Bound<'py, PyDict>> {
    let result = PyDict::new(py);
    result.set_item("name", name)?;
    result.set_item("domain", domain)?;
    result.set_item("dataset_class", class)?;
    result.set_item("file_name", file_name)?;
    result.set_item("status", status_text(report.status()))?;
    let outcome = report.outcome().map(|outcome| match outcome {
        CheckOutcome::Pass => "pass",
        CheckOutcome::Fail => "fail",
        CheckOutcome::Skip => "skip",
    });
    result.set_item("outcome", outcome)?;
    let diagnostic = report
        .diagnostic()
        .map(|d| diagnostic_dict(py, d))
        .transpose()?;
    result.set_item("diagnostic", diagnostic)?;
    let findings = PyList::empty(py);
    for finding in report.record_findings() {
        findings.append(record_dict(py, finding)?)?;
    }
    for finding in report.group_findings() {
        let group = PyDict::new(py);
        let key = PyDict::new(py);
        for output in finding.key() {
            key.set_item(output.name(), output_cell(py, output.value())?)?;
        }
        group.set_item("key", key)?;
        let contributors = PyList::empty(py);
        for contributor in finding.contributors() {
            let record = record_dict(py, contributor)?;
            if submission.domain_result(report.dataset_id()).is_some() {
                record.set_item("source_input_index", input_index(contributor.dataset_id())?)?;
            }
            contributors.append(record)?;
        }
        group.set_item("contributors", contributors)?;
        // A schema-projection group (the `Global Value Check with
        // Variable Metadata` summary) carries failed variables, not
        // rows — the key stays absent on ordinary groups.
        let variable_contributors = PyList::empty(py);
        for contributor in finding.variable_contributors() {
            variable_contributors.append(variable_dict(py, contributor)?)?;
        }
        if !variable_contributors.is_empty() {
            group.set_item("variable_contributors", variable_contributors)?;
        }
        findings.append(group)?;
    }
    for finding in report.variable_findings() {
        findings.append(variable_dict(py, finding)?)?;
    }
    if let Some(finding) = report.dataset_finding() {
        findings.append(dataset_dict(
            py,
            finding,
            report.matched_dataset_id(),
            submission,
        )?)?;
    }
    let finding_count = match outcome {
        Some("fail") => Some(findings.len()),
        Some("pass") => Some(0usize),
        _ => None,
    };
    result.set_item("finding_count", finding_count)?;
    result.set_item("findings", findings)?;
    Ok(result)
}

fn decimal128_py<'py>(
    py: Python<'py>,
    coefficient: i128,
    scale: i8,
) -> PyResult<Bound<'py, PyAny>> {
    let negative = coefficient.is_negative();
    let digits = coefficient.unsigned_abs().to_string();
    let scale =
        usize::try_from(scale).map_err(|_| PyValueError::new_err("invalid Decimal128 scale"))?;
    let mut text = String::new();
    if negative {
        text.push('-');
    }
    if scale == 0 {
        text.push_str(&digits);
    } else if digits.len() > scale {
        let split = digits.len() - scale;
        text.push_str(&digits[..split]);
        text.push('.');
        text.push_str(&digits[split..]);
    } else {
        text.push_str("0.");
        for _ in 0..scale - digits.len() {
            text.push('0');
        }
        text.push_str(&digits);
    }
    Ok(PyModule::import(py, "decimal")?
        .getattr("Decimal")?
        .call1((text,))?
        .into_any())
}

fn output_cell<'py>(py: Python<'py>, value: &OutputValue) -> PyResult<Bound<'py, PyAny>> {
    let result = match value {
        OutputValue::Text(text) => PyString::new(py, text).into_any(),
        OutputValue::Int64(number) => number.into_pyobject(py)?.into_any(),
        OutputValue::UInt64(number) => number.into_pyobject(py)?.into_any(),
        OutputValue::Float64(number) => number.into_pyobject(py)?.into_any(),
        OutputValue::Decimal128(coefficient, scale) => decimal128_py(py, *coefficient, *scale)?,
        OutputValue::Boolean(value) => (*value).into_pyobject(py)?.to_owned().into_any(),
        OutputValue::Null => py.None().into_bound(py),
        OutputValue::StringList(values) => {
            PyList::new(py, values.values().iter().map(String::as_str))?.into_any()
        }
        OutputValue::Int64List(values) => PyList::new(py, values.iter())?.into_any(),
        OutputValue::Float64List(values) => PyList::new(py, values.iter())?.into_any(),
        OutputValue::Decimal128List(values) => {
            let mut cells = Vec::with_capacity(values.len());
            for (coefficient, scale) in values {
                cells.push(decimal128_py(py, *coefficient, *scale)?);
            }
            PyList::new(py, cells)?.into_any()
        }
    };
    Ok(result)
}

/// Serializes one [`RecordFinding`]: the 1-based row number plus its
/// output cells — a cell check finding adds the scanned variable
/// name; ordinary findings keep the exact two-key shape.
fn record_dict<'py>(py: Python<'py>, finding: &RecordFinding) -> PyResult<Bound<'py, PyDict>> {
    let record = PyDict::new(py);
    record.set_item("row_number", finding.origin().global_row + 1)?;
    // A cell check reports the scanned variable; ordinary
    // findings keep the exact two-key shape.
    if let Some(name) = finding.variable_name() {
        record.set_item("variable_name", name)?;
    }
    let values = PyDict::new(py);
    for output in finding.values() {
        values.set_item(output.name(), output_cell(py, output.value())?)?;
    }
    record.set_item("values", values)?;
    Ok(record)
}

/// Serializes one [`VariableFinding`]: the variable name, its 1-based
/// schema position, and the output cells — the `Variable Metadata
/// Check` finding shape standing in for a row number.
fn variable_dict<'py>(py: Python<'py>, finding: &VariableFinding) -> PyResult<Bound<'py, PyDict>> {
    let result = PyDict::new(py);
    result.set_item("variable_name", finding.variable_name())?;
    result.set_item("variable_order_number", finding.variable_order_number())?;
    let values = PyDict::new(py);
    for output in finding.values() {
        values.set_item(output.name(), output_cell(py, output.value())?)?;
    }
    result.set_item("values", values)?;
    if let Some(origin) = finding.define_origin() {
        let provenance = PyDict::new(py);
        provenance.set_item("item_group_oid", origin.item_group_oid())?;
        provenance.set_item("item_oid", origin.item_oid())?;
        result.set_item("define_origin", provenance)?;
    }
    Ok(result)
}

fn input_index(id: &str) -> PyResult<usize> {
    id.parse()
        .map_err(|_| PyValueError::new_err(format!("unparseable source input {id:?}")))
}

fn source_row(
    report: &SubmissionReport,
    id: &str,
    origin: RowOrigin,
) -> PyResult<(usize, RowOrigin)> {
    if let Some(domain) = report.domain_result(id) {
        return domain
            .source_row(origin)
            .ok_or_else(|| PyValueError::new_err("domain row has no physical origin"));
    }
    Ok((input_index(id)?, origin))
}

fn physical_rows(domain: &DomainResult, rows: &[RowOrigin]) -> PyResult<Vec<(usize, usize)>> {
    rows.iter()
        .map(|&origin| {
            domain
                .source_row(origin)
                .map(|(input, row)| (input, row.global_row + 1))
                .ok_or_else(|| PyValueError::new_err("domain row has no physical origin"))
        })
        .collect()
}

fn set_source(
    value: &Bound<'_, PyDict>,
    report: &SubmissionReport,
    id: Option<&str>,
    include_null: bool,
) -> PyResult<()> {
    match id {
        Some(id) => {
            if let Some(domain) = report.domain_result(id) {
                value.set_item("source_domain", domain.domain())?;
                if include_null {
                    value.set_item("source_input_index", None::<usize>)?;
                }
            } else {
                value.set_item("source_input_index", input_index(id)?)?;
            }
        }
        None if include_null => value.set_item("source_input_index", None::<usize>)?,
        None => {}
    }
    Ok(())
}

fn dataset_dict<'py>(
    py: Python<'py>,
    finding: &DatasetFinding,
    matched_id: Option<&str>,
    report: &SubmissionReport,
) -> PyResult<Bound<'py, PyDict>> {
    let result = PyDict::new(py);
    let rows = PyList::empty(py);
    for row in finding.failing_rows() {
        rows.append(row.global_row + 1)?;
    }
    result.set_item("failing_row_numbers", rows)?;
    if let Some(domain) = report.domain_result(finding.dataset_id())
        && !finding.failing_rows().is_empty()
    {
        result.set_item(
            "failing_sources",
            physical_rows(domain, finding.failing_rows())?,
        )?;
    }
    let values = PyDict::new(py);
    for output in finding.values() {
        let value = PyDict::new(py);
        value.set_item("value", output.value())?;
        let contributions = PyList::empty(py);
        for contributor in output.contributions() {
            let entry = PyDict::new(py);
            entry.set_item("value", contributor.value())?;
            let rows = PyList::empty(py);
            for row in contributor.rows() {
                rows.append(row.global_row + 1)?;
            }
            entry.set_item("row_numbers", rows)?;
            if let Some(domain) = report.domain_result(
                contributor
                    .source_dataset_id()
                    .or(output.source_dataset_id())
                    .unwrap_or(finding.dataset_id()),
            ) && !contributor.rows().is_empty()
            {
                entry.set_item("source_rows", physical_rows(domain, contributor.rows())?)?;
            }
            set_source(&entry, report, contributor.source_dataset_id(), false)?;
            contributions.append(entry)?;
        }
        value.set_item("contributions", contributions)?;
        // A joined-table output names its source dataset's input
        // position; single-table outputs omit the key.
        set_source(&value, report, output.source_dataset_id(), false)?;
        values.set_item(output.name(), value)?;
    }
    for scalar in finding.scalar_values() {
        let value = PyDict::new(py);
        value.set_item("value", output_cell(py, scalar.value())?)?;
        set_source(&value, report, scalar.source_dataset_id(), true)?;
        values.set_item(scalar.name(), value)?;
    }
    result.set_item("values", values)?;
    if !finding.matched_rows().is_empty() {
        let matched = PyList::empty(py);
        let physical = PyList::empty(py);
        let logical_match = report.domain_result(finding.dataset_id()).is_some()
            || finding.matched_rows().iter().any(|pair| {
                pair.right_dataset_id()
                    .or(matched_id)
                    .is_some_and(|id| report.domain_result(id).is_some())
            });
        for pair in finding.matched_rows() {
            matched.append((
                pair.left().global_row + 1,
                pair.right().map(|row| row.global_row + 1),
            ))?;
            if logical_match {
                let (input, left) = source_row(report, finding.dataset_id(), pair.left())?;
                let right = pair
                    .right()
                    .zip(pair.right_dataset_id().or(matched_id))
                    .map(|(origin, id)| {
                        source_row(report, id, origin).map(|(i, row)| (i, row.global_row + 1))
                    })
                    .transpose()?;
                physical.append(((input, left.global_row + 1), right))?;
            }
        }
        result.set_item("matched_rows", matched)?;
        if logical_match {
            result.set_item("matched_sources", physical)?;
        } else if finding
            .matched_rows()
            .iter()
            .any(|pair| pair.right_dataset_id().is_some())
        {
            let indices = PyList::empty(py);
            for pair in finding.matched_rows() {
                let index = pair
                    .right_dataset_id()
                    .map(|id| {
                        id.parse::<usize>().map_err(|_| {
                            PyValueError::new_err(format!(
                                "a matched row names an unparseable source input {id:?}"
                            ))
                        })
                    })
                    .transpose()?;
                indices.append(index)?;
            }
            result.set_item("matched_input_indices", indices)?;
        }
    }
    if !finding.variable_findings().is_empty() {
        let variable_findings = PyList::empty(py);
        for variable in finding.variable_findings() {
            variable_findings.append(variable_dict(py, variable)?)?;
        }
        result.set_item("variable_findings", variable_findings)?;
    }
    Ok(result)
}

fn diagnostic_dict<'py>(
    py: Python<'py>,
    diagnostic: &RuleDiagnostic,
) -> PyResult<Bound<'py, PyDict>> {
    let result = PyDict::new(py);
    result.set_item("code", diagnostic.code)?;
    result.set_item("message", &diagnostic.message)?;
    result.set_item("path", diagnostic.path.as_deref())?;
    result.set_item("line", diagnostic.line)?;
    result.set_item("column", diagnostic.column)?;
    Ok(result)
}
