//! Dataset-JSON v1.0/v1.1, NDJSON, and gzip-compressed NDJSON readers.

use crate::{
    DATASET_EVIDENCE_COLUMNS, DatasetFormat, DatasetHeader, DatasetInspection, DatasetRead,
    DatasetReadOptions, FileDatasetMetadata, ReadError,
};
use arrow_array::{
    ArrayRef, BooleanArray, Decimal128Array, Float32Array, Float64Array, Int64Array, RecordBatch,
    RecordBatchOptions, StringArray,
};
use arrow_schema::{DataType, Field, Schema, SchemaRef};
use flate2::read::MultiGzDecoder;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The default decompression ceiling for gzip Dataset-JSON input: 256 MiB.
///
/// A gzip stream expanding beyond this many bytes fails rather than allocating
/// the unbounded decompressed payload.
pub const DEFAULT_MAX_DECOMPRESSED_BYTES: usize = 256 * 1024 * 1024;

fn version_matches(version: &str, prefix: &str) -> bool {
    version == prefix
        || version
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('.'))
}

#[derive(Debug)]
struct ColumnSpec {
    name: String,
    label: Option<String>,
    length: Option<u64>,
    data_type: String,
    target_data_type: Option<String>,
}

#[derive(Debug)]
struct DatasetParts {
    records: u64,
    name: String,
    label: Option<String>,
    item_group_oid: Option<String>,
    study_oid: Option<String>,
    metadata_ref: Option<String>,
    columns: Vec<ColumnSpec>,
    rows: Vec<Vec<Value>>,
}

fn error(
    path: Option<&Path>,
    format: DatasetFormat,
    line: Option<usize>,
    row: Option<usize>,
    column: Option<String>,
    message: impl Into<String>,
) -> ReadError {
    let mut error =
        ReadError::positioned(path.map(PathBuf::from), format, None, row, column, message);
    error.location.line = line;
    error
}

fn row_error(
    path: Option<&Path>,
    format: DatasetFormat,
    row: usize,
    column: Option<String>,
    message: impl Into<String>,
) -> ReadError {
    let line = matches!(
        format,
        DatasetFormat::DatasetJsonV1_1Ndjson | DatasetFormat::DatasetJsonV1_1GzipNdjson
    )
    .then_some(row + 1);
    error(path, format, line, Some(row), column, message)
}

fn io_error(path: &Path, format: Option<DatasetFormat>, error: &std::io::Error) -> ReadError {
    let mut read_error = ReadError::io(Some(path.to_path_buf()), error);
    read_error.format = format;
    read_error
}

fn read_file(path: &Path, format: Option<DatasetFormat>) -> Result<Vec<u8>, ReadError> {
    std::fs::read(path).map_err(|error| io_error(path, format, &error))
}

fn utf8<'a>(
    bytes: &'a [u8],
    path: Option<&Path>,
    format: DatasetFormat,
) -> Result<&'a str, ReadError> {
    std::str::from_utf8(bytes).map_err(|utf8_error| {
        let mut error = error(
            path,
            format,
            None,
            None,
            None,
            format!("invalid UTF-8 in Dataset-JSON input: {utf8_error}"),
        );
        error.location.byte_offset = Some(utf8_error.valid_up_to() as u64);
        error
    })
}

fn parse_json(
    bytes: &[u8],
    path: Option<&Path>,
    format: DatasetFormat,
) -> Result<Value, ReadError> {
    let text = utf8(bytes, path, format)?;
    serde_json::from_str(text).map_err(|json_error| {
        error(
            path,
            format,
            Some(json_error.line()),
            None,
            None,
            format!("invalid JSON: {json_error}"),
        )
    })
}

fn object<'a>(
    value: &'a Value,
    path: Option<&Path>,
    format: DatasetFormat,
    what: &str,
) -> Result<&'a serde_json::Map<String, Value>, ReadError> {
    value.as_object().ok_or_else(|| {
        error(
            path,
            format,
            None,
            None,
            None,
            format!("{what} must be a JSON object"),
        )
    })
}

fn array<'a>(
    value: &'a Value,
    path: Option<&Path>,
    format: DatasetFormat,
    what: &str,
) -> Result<&'a [Value], ReadError> {
    value.as_array().map(Vec::as_slice).ok_or_else(|| {
        error(
            path,
            format,
            None,
            None,
            None,
            format!("{what} must be a JSON array"),
        )
    })
}

fn required<'a>(
    map: &'a serde_json::Map<String, Value>,
    key: &str,
    path: Option<&Path>,
    format: DatasetFormat,
    what: &str,
) -> Result<&'a Value, ReadError> {
    map.get(key).ok_or_else(|| {
        error(
            path,
            format,
            None,
            None,
            None,
            format!("missing required {what} attribute {key:?}"),
        )
    })
}

fn string_value(
    value: &Value,
    path: Option<&Path>,
    format: DatasetFormat,
    what: &str,
) -> Result<String, ReadError> {
    value.as_str().map(str::to_string).ok_or_else(|| {
        error(
            path,
            format,
            None,
            None,
            None,
            format!("{what} must be a JSON string"),
        )
    })
}

fn optional_string(
    map: &serde_json::Map<String, Value>,
    key: &str,
    path: Option<&Path>,
    format: DatasetFormat,
) -> Result<Option<String>, ReadError> {
    map.get(key)
        .map(|value| string_value(value, path, format, key))
        .transpose()
}

fn records_value(
    value: &Value,
    path: Option<&Path>,
    format: DatasetFormat,
) -> Result<u64, ReadError> {
    value.as_u64().ok_or_else(|| {
        error(
            path,
            format,
            None,
            None,
            None,
            "records must be a non-negative JSON integer",
        )
    })
}

fn parse_columns(
    values: &[Value],
    path: Option<&Path>,
    format: DatasetFormat,
    v1_0: bool,
) -> Result<Vec<ColumnSpec>, ReadError> {
    let mut columns = Vec::with_capacity(values.len());
    let mut names = HashSet::with_capacity(values.len());
    for (index, value) in values.iter().enumerate() {
        let map = object(value, path, format, "column declaration")?;
        let name = string_value(
            required(map, "name", path, format, "column")?,
            path,
            format,
            "column name",
        )?;
        if name.is_empty() {
            return Err(error(
                path,
                format,
                None,
                None,
                None,
                format!(
                    "empty Dataset-JSON column name at declaration {}",
                    index + 1
                ),
            ));
        }
        if !names.insert(name.clone()) {
            return Err(error(
                path,
                format,
                None,
                None,
                Some(name.clone()),
                format!("duplicate Dataset-JSON column name {name:?}"),
            ));
        }
        let type_key = if v1_0 && !map.contains_key("dataType") {
            "type"
        } else {
            "dataType"
        };
        let data_type = string_value(
            required(map, type_key, path, format, "column")?,
            path,
            format,
            "column dataType",
        )?;
        if !matches!(
            data_type.as_str(),
            "integer"
                | "float"
                | "double"
                | "decimal"
                | "boolean"
                | "string"
                | "date"
                | "datetime"
                | "time"
                | "URI"
        ) {
            return Err(error(
                path,
                format,
                None,
                None,
                Some(name.clone()),
                format!("unsupported Dataset-JSON dataType {data_type:?} for column {name:?}"),
            ));
        }
        let label = optional_string(map, "label", path, format)?;
        let target_data_type = optional_string(map, "targetDataType", path, format)?;
        let length = match map.get("length") {
            None => None,
            Some(value) => {
                let length = value.as_u64().filter(|length| *length > 0).ok_or_else(|| {
                    error(
                        path,
                        format,
                        None,
                        None,
                        Some(name.clone()),
                        format!("length for column {name:?} must be a positive integer"),
                    )
                })?;
                Some(length)
            }
        };
        columns.push(ColumnSpec {
            name,
            label,
            length,
            data_type,
            target_data_type,
        });
    }
    Ok(columns)
}

fn validate_rows(
    rows_value: &[Value],
    expected_width: usize,
    records: u64,
    path: Option<&Path>,
    format: DatasetFormat,
) -> Result<Vec<Vec<Value>>, ReadError> {
    if rows_value.len() as u64 != records {
        return Err(error(
            path,
            format,
            None,
            None,
            None,
            format!(
                "Dataset-JSON records is {records} but {} data rows are present",
                rows_value.len()
            ),
        ));
    }
    let mut rows = Vec::with_capacity(rows_value.len());
    for (index, value) in rows_value.iter().enumerate() {
        let row_number = index + 1;
        let Some(row) = value.as_array() else {
            return Err(row_error(
                path,
                format,
                row_number,
                None,
                format!("Dataset-JSON data row {row_number} must be a JSON array"),
            ));
        };
        if row.len() != expected_width {
            return Err(error(
                path,
                format,
                None,
                Some(row_number),
                None,
                format!(
                    "Dataset-JSON row {row_number} has width {} but {expected_width} columns are declared",
                    row.len()
                ),
            ));
        }
        rows.push(row.to_vec());
    }
    Ok(rows)
}

fn parse_v11_object(
    root: &Value,
    rows_from_lines: Option<Vec<Vec<Value>>>,
    path: Option<&Path>,
    format: DatasetFormat,
    header_only: bool,
) -> Result<DatasetParts, ReadError> {
    let map = object(root, path, format, "Dataset-JSON v1.1 document")?;
    let version = string_value(
        required(map, "datasetJSONVersion", path, format, "document")?,
        path,
        format,
        "datasetJSONVersion",
    )?;
    if !version_matches(&version, "1.1") {
        return Err(error(
            path,
            format,
            None,
            None,
            None,
            format!("unsupported Dataset-JSON version {version:?} for v1.1 input"),
        ));
    }
    let records = records_value(
        required(map, "records", path, format, "dataset")?,
        path,
        format,
    )?;
    let column_values = array(
        required(map, "columns", path, format, "dataset")?,
        path,
        format,
        "columns",
    )?;
    let columns = parse_columns(column_values, path, format, false)?;
    let rows = if let Some(rows) = rows_from_lines {
        if !header_only && rows.len() as u64 != records {
            return Err(error(
                path,
                format,
                None,
                None,
                None,
                format!(
                    "Dataset-JSON records is {records} but {} data rows are present",
                    rows.len()
                ),
            ));
        }
        rows
    } else if header_only {
        Vec::new()
    } else {
        match map.get("rows") {
            Some(value) => validate_rows(
                array(value, path, format, "rows")?,
                columns.len(),
                records,
                path,
                format,
            )?,
            None if records == 0 => Vec::new(),
            None => {
                return Err(error(
                    path,
                    format,
                    None,
                    None,
                    None,
                    "missing required rows for a non-empty Dataset-JSON v1.1 dataset",
                ));
            }
        }
    };
    Ok(DatasetParts {
        records,
        name: string_value(
            required(map, "name", path, format, "dataset")?,
            path,
            format,
            "dataset name",
        )?,
        label: optional_string(map, "label", path, format)?,
        item_group_oid: optional_string(map, "itemGroupOID", path, format)?,
        study_oid: optional_string(map, "studyOID", path, format)?,
        metadata_ref: optional_string(map, "metaDataRef", path, format)?,
        columns,
        rows,
    })
}

fn parse_v10_object(
    root: &Value,
    path: Option<&Path>,
    format: DatasetFormat,
    header_only: bool,
) -> Result<DatasetParts, ReadError> {
    let map = object(root, path, format, "Dataset-JSON v1.0 document")?;
    let version = string_value(
        required(map, "datasetJSONVersion", path, format, "document")?,
        path,
        format,
        "datasetJSONVersion",
    )?;
    if !version_matches(&version, "1.0") {
        return Err(error(
            path,
            format,
            None,
            None,
            None,
            format!("unsupported Dataset-JSON version {version:?} for v1.0 input"),
        ));
    }
    let mut selected = None;
    let mut group_count = 0usize;
    for key in ["clinicalData", "referenceData"] {
        if let Some(container) = map.get(key) {
            let container_map = object(container, path, format, key)?;
            if let Some(groups_value) = container_map.get("itemGroupData") {
                let groups = object(groups_value, path, format, "itemGroupData")?;
                group_count += groups.len();
                if groups.len() == 1 {
                    selected = Some((key, container_map, groups.iter().next().unwrap()));
                }
            }
        }
    }
    if group_count == 0 {
        return Err(error(
            path,
            format,
            None,
            None,
            None,
            "Dataset-JSON v1.0 contains no clinicalData or referenceData item groups",
        ));
    }
    if group_count != 1 {
        return Err(error(
            path,
            format,
            None,
            None,
            None,
            format!("Dataset-JSON v1.0 must contain exactly one item group, found {group_count}"),
        ));
    }
    let (_, container, (item_group_oid, group_value)) = selected.expect("one item group selected");
    let group = object(group_value, path, format, "item group")?;
    let records = records_value(
        required(group, "records", path, format, "item group")?,
        path,
        format,
    )?;
    let item_values = array(
        required(group, "items", path, format, "item group")?,
        path,
        format,
        "items",
    )?;
    let declared = parse_columns(item_values, path, format, true)?;
    let raw_rows = if header_only {
        Vec::new()
    } else {
        let row_values = array(
            required(group, "itemData", path, format, "item group")?,
            path,
            format,
            "itemData",
        )?;
        validate_rows(row_values, declared.len(), records, path, format)?
    };

    let sequence_indexes: Vec<usize> = declared
        .iter()
        .enumerate()
        .filter_map(|(index, column)| {
            (column.name == "ITEMGROUPDATASEQ"
                || item_values[index].get("OID").and_then(Value::as_str)
                    == Some("ITEMGROUPDATASEQ"))
            .then_some(index)
        })
        .collect();
    let keep_indexes: Vec<usize> = (0..declared.len())
        .filter(|index| !sequence_indexes.contains(index))
        .collect();
    let mut columns = Vec::with_capacity(keep_indexes.len());
    let mut names = HashSet::with_capacity(keep_indexes.len());
    for index in &keep_indexes {
        if !names.insert(declared[*index].name.clone()) {
            return Err(error(
                path,
                format,
                None,
                None,
                Some(declared[*index].name.clone()),
                format!(
                    "duplicate Dataset-JSON column name {:?}",
                    declared[*index].name
                ),
            ));
        }
        columns.push(ColumnSpec {
            name: declared[*index].name.clone(),
            label: declared[*index].label.clone(),
            length: declared[*index].length,
            data_type: declared[*index].data_type.clone(),
            target_data_type: declared[*index].target_data_type.clone(),
        });
    }
    let mut rows = Vec::with_capacity(raw_rows.len());
    for (row_index, row) in raw_rows.iter().enumerate() {
        for index in &sequence_indexes {
            if !row[*index].is_null() && row[*index].as_i64().is_none() {
                return Err(row_error(
                    path,
                    format,
                    row_index + 1,
                    Some("ITEMGROUPDATASEQ".to_string()),
                    "ITEMGROUPDATASEQ cell must be an integer or null",
                ));
            }
        }
        rows.push(
            keep_indexes
                .iter()
                .map(|index| row[*index].clone())
                .collect(),
        );
    }

    Ok(DatasetParts {
        records,
        name: string_value(
            required(group, "name", path, format, "item group")?,
            path,
            format,
            "dataset name",
        )?,
        label: optional_string(group, "label", path, format)?,
        item_group_oid: Some(item_group_oid.clone()),
        study_oid: optional_string(container, "studyOID", path, format)?,
        metadata_ref: optional_string(container, "metaDataRef", path, format)?,
        columns,
        rows,
    })
}

#[derive(Clone, Copy)]
struct DecimalParts {
    negative: bool,
    integer_digits: usize,
    fraction_digits: usize,
}

fn parse_decimal_parts(text: &str) -> Option<(DecimalParts, String)> {
    if text.is_empty() || text != text.trim() {
        return None;
    }
    let (negative, unsigned) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    if unsigned.is_empty() {
        return None;
    }
    let (raw_integer, fraction) = match unsigned.split_once('.') {
        Some((integer, fraction)) => {
            if fraction.is_empty() || !fraction.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            if integer.is_empty() && fraction.is_empty() {
                return None;
            }
            (integer, fraction)
        }
        None => (unsigned, ""),
    };
    if raw_integer.contains(',') {
        let groups: Vec<&str> = raw_integer.split(',').collect();
        let valid = groups.len() >= 2
            && (1..=3).contains(&groups[0].len())
            && groups[0].bytes().all(|byte| byte.is_ascii_digit())
            && groups[1..]
                .iter()
                .all(|group| group.len() == 3 && group.bytes().all(|byte| byte.is_ascii_digit()));
        if !valid {
            return None;
        }
    } else if !raw_integer.is_empty() && !raw_integer.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    if raw_integer.is_empty() && fraction.is_empty() {
        return None;
    }
    let integer_owned;
    let integer = if raw_integer.contains(',') {
        integer_owned = raw_integer.replace(',', "");
        integer_owned.as_str()
    } else {
        raw_integer
    };
    let significant_integer = integer.trim_start_matches('0');
    Some((
        DecimalParts {
            negative,
            integer_digits: significant_integer.len(),
            fraction_digits: fraction.len(),
        },
        format!("{integer}.{fraction}"),
    ))
}

fn decimal_arrays(
    rows: &[Vec<Value>],
    column_index: usize,
    column: &str,
    path: Option<&Path>,
    format: DatasetFormat,
    options: &DatasetReadOptions,
) -> Result<(i8, Vec<Option<i128>>), ReadError> {
    let mut parsed = Vec::with_capacity(rows.len());
    let mut scale = 0usize;
    let mut max_integer_digits = 0usize;
    for (row_index, row) in rows.iter().enumerate() {
        match &row[column_index] {
            Value::Null => parsed.push(None),
            Value::String(text) if options.empty_to_null && text.is_empty() => parsed.push(None),
            Value::String(text) => {
                let Some((parts, normalized)) = parse_decimal_parts(text) else {
                    return Err(row_error(
                        path,
                        format,
                        row_index + 1,
                        Some(column.to_string()),
                        format!(
                            "invalid decimal string in column {column:?} at row {}",
                            row_index + 1
                        ),
                    ));
                };
                scale = scale.max(parts.fraction_digits);
                max_integer_digits = max_integer_digits.max(parts.integer_digits);
                parsed.push(Some((parts, normalized)));
            }
            _ => {
                return Err(row_error(
                    path,
                    format,
                    row_index + 1,
                    Some(column.to_string()),
                    format!(
                        "decimal column {column:?} requires a JSON string or null at row {}",
                        row_index + 1
                    ),
                ));
            }
        }
    }
    if scale > 38 || max_integer_digits + scale > 38 {
        let overflow_row = parsed
            .iter()
            .position(|value| {
                matches!(value, Some((parts, _)) if parts.fraction_digits > 38 || parts.integer_digits + scale > 38)
            })
            .map(|index| index + 1)
            .unwrap_or(1);
        return Err(row_error(
            path,
            format,
            overflow_row,
            Some(column.to_string()),
            format!("decimal column {column:?} exceeds Decimal128 precision 38"),
        ));
    }
    let mut values = Vec::with_capacity(parsed.len());
    for (row_index, value) in parsed.into_iter().enumerate() {
        let Some((parts, normalized)) = value else {
            values.push(None);
            continue;
        };
        let (integer, fraction) = normalized.split_once('.').unwrap();
        let mut digits = String::new();
        digits.push_str(integer);
        digits.push_str(fraction);
        for _ in parts.fraction_digits..scale {
            digits.push('0');
        }
        let digits = digits.trim_start_matches('0');
        let magnitude = if digits.is_empty() {
            0i128
        } else {
            digits.parse::<i128>().map_err(|_| {
                row_error(
                    path,
                    format,
                    row_index + 1,
                    Some(column.to_string()),
                    format!(
                        "decimal value in column {column:?} overflows Decimal128 at row {}",
                        row_index + 1
                    ),
                )
            })?
        };
        values.push(Some(if parts.negative {
            -magnitude
        } else {
            magnitude
        }));
    }
    Ok((scale as i8, values))
}

fn build_dataset(
    parts: DatasetParts,
    path: Option<&Path>,
    format: DatasetFormat,
    file_size: i64,
    header_only: bool,
    options: &DatasetReadOptions,
) -> Result<(FileDatasetMetadata, SchemaRef, Vec<ArrayRef>, usize), ReadError> {
    let mut decimal_values = HashMap::new();
    if !header_only {
        for (index, column) in parts
            .columns
            .iter()
            .enumerate()
            .filter(|(_, column)| column.data_type == "decimal")
        {
            let (scale, values) =
                decimal_arrays(&parts.rows, index, &column.name, path, format, options)?;
            decimal_values.insert(index, (scale, values));
        }
    }

    let mut fields = Vec::with_capacity(parts.columns.len());
    for (index, column) in parts.columns.iter().enumerate() {
        let data_type = match column.data_type.as_str() {
            "integer" => DataType::Int64,
            "float" => DataType::Float32,
            "double" => DataType::Float64,
            "decimal" => DataType::Decimal128(
                38,
                decimal_values
                    .get(&index)
                    .map(|(scale, _)| *scale)
                    .unwrap_or(0),
            ),
            "boolean" => DataType::Boolean,
            "string" | "date" | "datetime" | "time" | "URI" => DataType::Utf8,
            other => {
                return Err(error(
                    path,
                    format,
                    None,
                    None,
                    Some(column.name.clone()),
                    format!(
                        "unsupported Dataset-JSON dataType {other:?} for column {:?}",
                        column.name
                    ),
                ));
            }
        };
        let mut metadata = HashMap::new();
        if header_only && column.data_type == "decimal" {
            metadata.insert(
                core_rs::DATASET_JSON_HEADER_DECIMAL_SCALE_UNRESOLVED.to_string(),
                "true".to_string(),
            );
        }
        if let Some(label) = &column.label
            && !label.is_empty()
        {
            metadata.insert("label".to_string(), label.clone());
        }
        if let Some(length) = column.length {
            metadata.insert("length".to_string(), length.to_string());
        }
        if let Some(target) = &column.target_data_type {
            metadata.insert("targetDataType".to_string(), target.clone());
        }
        fields.push(Field::new(&column.name, data_type, true).with_metadata(metadata));
    }

    let file_name = path
        .and_then(Path::file_name)
        .map(|name| name.to_string_lossy().into_owned());
    let mut schema_metadata = HashMap::from([
        ("name".to_string(), parts.name.clone()),
        ("file_size".to_string(), file_size.to_string()),
    ]);
    if let Some(file_name) = &file_name {
        schema_metadata.insert("file_name".to_string(), file_name.clone());
    }
    if let Some(label) = &parts.label
        && !label.is_empty()
    {
        schema_metadata.insert("label".to_string(), label.clone());
    }
    for (key, value) in [
        ("itemGroupOID", &parts.item_group_oid),
        ("studyOID", &parts.study_oid),
        ("metaDataRef", &parts.metadata_ref),
    ] {
        if let Some(value) = value {
            schema_metadata.insert(key.to_string(), value.clone());
        }
    }
    let schema = Arc::new(Schema::new_with_metadata(fields, schema_metadata));

    let row_count = if header_only { 0 } else { parts.rows.len() };
    let mut arrays: Vec<ArrayRef> = Vec::with_capacity(parts.columns.len());
    for (index, column) in parts.columns.iter().enumerate() {
        let array: ArrayRef = match column.data_type.as_str() {
            "integer" => {
                let mut values = Vec::with_capacity(row_count);
                for (row_index, row) in parts.rows.iter().enumerate() {
                    values.push(match &row[index] {
                        Value::Null => None,
                        Value::Number(number) => number.as_i64().ok_or_else(|| row_error(path, format, row_index + 1, Some(column.name.clone()), format!("integer column {:?} requires an i64 integer or null at row {}", column.name, row_index + 1))).map(Some)?,
                        _ => return Err(row_error(path, format, row_index + 1, Some(column.name.clone()), format!("integer column {:?} requires an integer or null at row {}", column.name, row_index + 1))),
                    });
                }
                Arc::new(Int64Array::from(values))
            }
            "float" => {
                let mut values = Vec::with_capacity(row_count);
                for (row_index, row) in parts.rows.iter().enumerate() {
                    values.push(match &row[index] {
                        Value::Null => None,
                        Value::Number(number) => {
                            let value = number.as_f64().unwrap();
                            let value32 = value as f32;
                            if value.is_finite() && value32.is_finite() {
                                Some(value32)
                            } else {
                                return Err(row_error(
                                    path,
                                    format,
                                    row_index + 1,
                                    Some(column.name.clone()),
                                    format!(
                                        "float column {:?} is not finite as f32 at row {}",
                                        column.name,
                                        row_index + 1
                                    ),
                                ));
                            }
                        }
                        _ => {
                            return Err(row_error(
                                path,
                                format,
                                row_index + 1,
                                Some(column.name.clone()),
                                format!(
                                    "float column {:?} requires a number or null at row {}",
                                    column.name,
                                    row_index + 1
                                ),
                            ));
                        }
                    });
                }
                Arc::new(Float32Array::from(values))
            }
            "double" => {
                let mut values = Vec::with_capacity(row_count);
                for (row_index, row) in parts.rows.iter().enumerate() {
                    values.push(match &row[index] {
                        Value::Null => None,
                        Value::Number(number) => number.as_f64().filter(|value| value.is_finite()).ok_or_else(|| row_error(path, format, row_index + 1, Some(column.name.clone()), format!("double column {:?} requires a finite number or null at row {}", column.name, row_index + 1))).map(Some)?,
                        _ => return Err(row_error(path, format, row_index + 1, Some(column.name.clone()), format!("double column {:?} requires a number or null at row {}", column.name, row_index + 1))),
                    });
                }
                Arc::new(Float64Array::from(values))
            }
            "decimal" => {
                let (scale, values) = if header_only {
                    (0, Vec::new())
                } else {
                    decimal_values
                        .remove(&index)
                        .expect("decimal column scale and values are precomputed")
                };
                Arc::new(
                    Decimal128Array::from(values)
                        .with_precision_and_scale(38, scale)
                        .map_err(|arrow_error| {
                            error(
                                path,
                                format,
                                None,
                                None,
                                Some(column.name.clone()),
                                arrow_error.to_string(),
                            )
                        })?,
                )
            }
            "boolean" => {
                let mut values = Vec::with_capacity(row_count);
                for (row_index, row) in parts.rows.iter().enumerate() {
                    values.push(match &row[index] {
                        Value::Null => None,
                        Value::Bool(value) => Some(*value),
                        _ => {
                            return Err(row_error(
                                path,
                                format,
                                row_index + 1,
                                Some(column.name.clone()),
                                format!(
                                    "boolean column {:?} requires a boolean or null at row {}",
                                    column.name,
                                    row_index + 1
                                ),
                            ));
                        }
                    });
                }
                Arc::new(BooleanArray::from(values))
            }
            "string" | "date" | "datetime" | "time" | "URI" => {
                let mut values = Vec::with_capacity(row_count);
                for (row_index, row) in parts.rows.iter().enumerate() {
                    values.push(match &row[index] {
                        Value::Null => None,
                        Value::String(value) if options.empty_to_null && value.is_empty() => None,
                        Value::String(value) => Some(value.clone()),
                        _ => {
                            return Err(row_error(
                                path,
                                format,
                                row_index + 1,
                                Some(column.name.clone()),
                                format!(
                                    "string column {:?} requires a string or null at row {}",
                                    column.name,
                                    row_index + 1
                                ),
                            ));
                        }
                    });
                }
                Arc::new(StringArray::from(values))
            }
            other => {
                return Err(error(
                    path,
                    format,
                    None,
                    None,
                    Some(column.name.clone()),
                    format!("unsupported Dataset-JSON dataType {other:?}"),
                ));
            }
        };
        arrays.push(array);
    }

    Ok((
        FileDatasetMetadata {
            path: path.map(PathBuf::from),
            file_name,
            file_size,
            sha256: None,
            format,
            dataset_name: parts.name,
            dataset_label: parts.label,
            item_group_oid: parts.item_group_oid,
            study_oid: parts.study_oid,
            metadata_ref: parts.metadata_ref,
            records: Some(parts.records),
        },
        schema,
        arrays,
        row_count,
    ))
}

fn finish_read(
    parts: DatasetParts,
    path: Option<&Path>,
    format: DatasetFormat,
    file_size: i64,
    options: &DatasetReadOptions,
) -> Result<DatasetRead, ReadError> {
    let (metadata, schema, arrays, row_count) =
        build_dataset(parts, path, format, file_size, false, options)?;
    let batch = if row_count == 0 {
        RecordBatch::new_empty(Arc::clone(&schema))
    } else {
        RecordBatch::try_new_with_options(
            Arc::clone(&schema),
            arrays,
            &RecordBatchOptions::new().with_row_count(Some(row_count)),
        )
        .map_err(|arrow_error| {
            error(
                path,
                format,
                None,
                None,
                None,
                format!("failed to build Dataset-JSON Arrow batch: {arrow_error}"),
            )
        })?
    };
    Ok(DatasetRead {
        metadata,
        schema,
        batches: vec![batch],
        row_count,
    })
}

fn finish_header(
    parts: DatasetParts,
    path: Option<&Path>,
    format: DatasetFormat,
    file_size: i64,
) -> Result<DatasetHeader, ReadError> {
    let (metadata, schema, _, _) = build_dataset(
        parts,
        path,
        format,
        file_size,
        true,
        &DatasetReadOptions::default(),
    )?;
    Ok(DatasetHeader { metadata, schema })
}

fn file_size(bytes: &[u8]) -> i64 {
    i64::try_from(bytes.len()).unwrap_or(i64::MAX)
}

fn parse_json_document(
    bytes: &[u8],
    path: Option<&Path>,
    header_only: bool,
) -> Result<(DatasetParts, DatasetFormat), ReadError> {
    let probe_format = DatasetFormat::DatasetJsonV1_1;
    let root = parse_json(bytes, path, probe_format).map_err(|mut error| {
        error.format = None;
        error
    })?;
    let version = root
        .get("datasetJSONVersion")
        .and_then(Value::as_str)
        .unwrap_or("");
    if version_matches(&version, "1.0") {
        let format = DatasetFormat::DatasetJsonV1_0;
        let parts = parse_v10_object(&root, path, format, header_only)?;
        Ok((parts, format))
    } else if version_matches(&version, "1.1") {
        let format = DatasetFormat::DatasetJsonV1_1;
        let mut parts = parse_v11_object(&root, None, path, format, header_only)?;
        if header_only {
            parts.rows.clear();
        }
        Ok((parts, format))
    } else {
        Err({
            let mut error = error(
                path,
                probe_format,
                None,
                None,
                None,
                format!("unknown or missing datasetJSONVersion {version:?}"),
            );
            error.format = None;
            error
        })
    }
}

/// Reads a Dataset-JSON v1.0/v1.1 document from bytes with default conversion options.
///
/// `path` is attribution-only: it populates the returned metadata and error
/// positions without being read.
pub fn read_dataset_json_bytes(
    bytes: &[u8],
    path: Option<&Path>,
) -> Result<DatasetRead, ReadError> {
    read_dataset_json_bytes_with_options(bytes, path, &DatasetReadOptions::default())
}

/// Reads Dataset-JSON bytes with row-value conversion options.
pub fn read_dataset_json_bytes_with_options(
    bytes: &[u8],
    path: Option<&Path>,
    options: &DatasetReadOptions,
) -> Result<DatasetRead, ReadError> {
    let (parts, format) = parse_json_document(bytes, path, false)?;
    let mut read = finish_read(parts, path, format, file_size(bytes), options)?;
    read.metadata.sha256 = Some(core_rs::digest::sha256_hex(bytes));
    Ok(read)
}

/// Reads Dataset-JSON metadata and schema from bytes without decoding rows.
///
/// `path` is attribution-only: it populates the returned metadata and error
/// positions without being read.
pub fn read_dataset_json_header_bytes(
    bytes: &[u8],
    path: Option<&Path>,
) -> Result<DatasetHeader, ReadError> {
    let (parts, format) = parse_json_document(bytes, path, true)?;
    finish_header(parts, path, format, file_size(bytes))
}

/// Reads a Dataset-JSON v1.0/v1.1 document file with default conversion options.
pub fn read_dataset_json_file(path: impl AsRef<Path>) -> Result<DatasetRead, ReadError> {
    read_dataset_json_file_with_options(path, &DatasetReadOptions::default())
}

/// Reads a Dataset-JSON file with row-value conversion options.
pub fn read_dataset_json_file_with_options(
    path: impl AsRef<Path>,
    options: &DatasetReadOptions,
) -> Result<DatasetRead, ReadError> {
    let path = path.as_ref();
    let bytes = read_file(path, None)?;
    read_dataset_json_bytes_with_options(&bytes, Some(path), options)
}

/// Reads a Dataset-JSON file's metadata and schema without decoding rows.
pub fn read_dataset_json_header_file(path: impl AsRef<Path>) -> Result<DatasetHeader, ReadError> {
    let path = path.as_ref();
    let bytes = read_file(path, None)?;
    read_dataset_json_header_bytes(&bytes, Some(path))
}

fn parse_ndjson(
    bytes: &[u8],
    path: Option<&Path>,
    format: DatasetFormat,
    header_only: bool,
) -> Result<DatasetParts, ReadError> {
    let text = if header_only {
        let end = bytes
            .iter()
            .position(|byte| *byte == b'\n')
            .map(|index| index + 1)
            .unwrap_or(bytes.len());
        utf8(&bytes[..end], path, format)?
    } else {
        utf8(bytes, path, format)?
    };
    let mut lines = text.lines();
    let first = lines.next().ok_or_else(|| {
        error(
            path,
            format,
            Some(1),
            None,
            None,
            "empty Dataset-JSON NDJSON input",
        )
    })?;
    if first.is_empty() {
        return Err(error(
            path,
            format,
            Some(1),
            None,
            None,
            "empty NDJSON metadata line",
        ));
    }
    let root: Value = serde_json::from_str(first).map_err(|json_error| {
        error(
            path,
            format,
            Some(1),
            None,
            None,
            format!("invalid NDJSON metadata JSON: {json_error}"),
        )
    })?;
    if object(&root, path, format, "NDJSON metadata")?.contains_key("rows") {
        return Err(error(
            path,
            format,
            Some(1),
            None,
            None,
            "NDJSON metadata line must not contain rows",
        ));
    }
    if header_only {
        return parse_v11_object(&root, Some(Vec::new()), path, format, true).map_err(
            |mut error| {
                if error.location.line.is_none() {
                    error.location.line = Some(1);
                }
                error
            },
        );
    }
    let mut rows = Vec::new();
    for (line_index, line) in lines.enumerate() {
        let line_number = line_index + 2;
        let row_number = line_index + 1;
        if line.is_empty() {
            return Err(error(
                path,
                format,
                Some(line_number),
                Some(row_number),
                None,
                "empty NDJSON data line",
            ));
        }
        let value: Value = serde_json::from_str(line).map_err(|json_error| {
            error(
                path,
                format,
                Some(line_number),
                Some(row_number),
                None,
                format!("invalid NDJSON data row JSON: {json_error}"),
            )
        })?;
        let Some(row) = value.as_array() else {
            return Err(error(
                path,
                format,
                Some(line_number),
                Some(row_number),
                None,
                format!("NDJSON data row {row_number} must be a JSON array"),
            ));
        };
        rows.push(row.to_vec());
    }
    let parts = parse_v11_object(&root, Some(rows), path, format, false).map_err(|mut error| {
        if error.location.line.is_none() {
            error.location.line = Some(1);
        }
        error
    })?;
    for (index, row) in parts.rows.iter().enumerate() {
        if row.len() != parts.columns.len() {
            return Err(error(
                path,
                format,
                Some(index + 2),
                Some(index + 1),
                None,
                format!(
                    "Dataset-JSON row {} has width {} but {} columns are declared",
                    index + 1,
                    row.len(),
                    parts.columns.len()
                ),
            ));
        }
    }
    Ok(parts)
}

/// Reads Dataset-JSON v1.1 NDJSON bytes with default conversion options.
///
/// `path` is attribution-only: it populates the returned metadata and error
/// positions without being read.
pub fn read_ndjson_bytes(bytes: &[u8], path: Option<&Path>) -> Result<DatasetRead, ReadError> {
    read_ndjson_bytes_with_options(bytes, path, &DatasetReadOptions::default())
}

/// Reads Dataset-JSON NDJSON bytes with row-value conversion options.
pub fn read_ndjson_bytes_with_options(
    bytes: &[u8],
    path: Option<&Path>,
    options: &DatasetReadOptions,
) -> Result<DatasetRead, ReadError> {
    let parts = parse_ndjson(bytes, path, DatasetFormat::DatasetJsonV1_1Ndjson, false)?;
    let mut read = finish_read(
        parts,
        path,
        DatasetFormat::DatasetJsonV1_1Ndjson,
        file_size(bytes),
        options,
    )?;
    read.metadata.sha256 = Some(core_rs::digest::sha256_hex(bytes));
    Ok(read)
}

/// Reads Dataset-JSON NDJSON metadata and schema without decoding rows.
///
/// Only the header lines are parsed; `path` is attribution-only.
pub fn read_ndjson_header_bytes(
    bytes: &[u8],
    path: Option<&Path>,
) -> Result<DatasetHeader, ReadError> {
    let parts = parse_ndjson(bytes, path, DatasetFormat::DatasetJsonV1_1Ndjson, true)?;
    finish_header(
        parts,
        path,
        DatasetFormat::DatasetJsonV1_1Ndjson,
        file_size(bytes),
    )
}

/// Reads a Dataset-JSON v1.1 NDJSON file with default conversion options.
pub fn read_ndjson_file(path: impl AsRef<Path>) -> Result<DatasetRead, ReadError> {
    read_ndjson_file_with_options(path, &DatasetReadOptions::default())
}

/// Reads a Dataset-JSON NDJSON file with row-value conversion options.
pub fn read_ndjson_file_with_options(
    path: impl AsRef<Path>,
    options: &DatasetReadOptions,
) -> Result<DatasetRead, ReadError> {
    let path = path.as_ref();
    let bytes = read_file(path, Some(DatasetFormat::DatasetJsonV1_1Ndjson))?;
    read_ndjson_bytes_with_options(&bytes, Some(path), options)
}

/// Reads a Dataset-JSON NDJSON file's metadata and schema without decoding rows.
pub fn read_ndjson_header_file(path: impl AsRef<Path>) -> Result<DatasetHeader, ReadError> {
    let path = path.as_ref();
    let bytes = read_file(path, Some(DatasetFormat::DatasetJsonV1_1Ndjson))?;
    read_ndjson_header_bytes(&bytes, Some(path))
}

fn collect_string_evidence(parts: &DatasetParts) -> HashMap<String, Vec<String>> {
    let mut values: HashMap<String, Vec<String>> = DATASET_EVIDENCE_COLUMNS
        .iter()
        .filter(|name| parts.columns.iter().any(|column| column.name == **name))
        .map(|name| ((*name).to_string(), Vec::new()))
        .collect();
    let indexes: Vec<(usize, &str)> = DATASET_EVIDENCE_COLUMNS
        .iter()
        .filter_map(|name| {
            parts
                .columns
                .iter()
                .position(|column| column.name == *name)
                .map(|index| (index, *name))
        })
        .collect();
    for row in &parts.rows {
        for (index, name) in &indexes {
            let Some(Value::String(value)) = row.get(*index) else {
                continue;
            };
            if value.is_empty() {
                continue;
            }
            let values = values.entry((*name).to_string()).or_default();
            if !values.iter().any(|seen| seen == value) {
                values.push(value.clone());
            }
        }
    }
    values
}

/// Inspects Dataset-JSON metadata, table integrity, row count, and scope evidence in one pass.
///
/// Row arrays, widths, and the declared record count are validated without building Arrow
/// arrays or converting cell values to their declared typed representation.
pub(crate) fn inspect_dataset_json_file(
    path: &Path,
    format: Option<DatasetFormat>,
) -> Result<DatasetInspection, ReadError> {
    let bytes = read_file(path, format)?;
    let (parts, actual_format) = match format {
        None => parse_json_document(&bytes, Some(path), false)?,
        Some(DatasetFormat::DatasetJsonV1_1Ndjson) => (
            parse_ndjson(
                &bytes,
                Some(path),
                DatasetFormat::DatasetJsonV1_1Ndjson,
                false,
            )?,
            DatasetFormat::DatasetJsonV1_1Ndjson,
        ),
        Some(DatasetFormat::DatasetJsonV1_1GzipNdjson) => {
            let decompressed = decompress_gzip(&bytes, Some(path), DEFAULT_MAX_DECOMPRESSED_BYTES)?;
            (
                read_dsjc_decompressed(&decompressed, Some(path), false)?,
                DatasetFormat::DatasetJsonV1_1GzipNdjson,
            )
        }
        Some(other) => unreachable!("unsupported Dataset-JSON inspection format {other:?}"),
    };
    let strings = collect_string_evidence(&parts);
    let row_count = parts.rows.len();
    let mut header = finish_header(parts, Some(path), actual_format, file_size(&bytes))?;
    header.metadata.sha256 = Some(core_rs::digest::sha256_hex(&bytes));
    Ok(DatasetInspection {
        header,
        row_count,
        strings,
    })
}

fn gzip_error(path: Option<&Path>, message: impl Into<String>) -> ReadError {
    error(
        path,
        DatasetFormat::DatasetJsonV1_1GzipNdjson,
        None,
        None,
        None,
        message,
    )
}

fn decompress_gzip(bytes: &[u8], path: Option<&Path>, max: usize) -> Result<Vec<u8>, ReadError> {
    let mut decoder = MultiGzDecoder::new(bytes).take(max as u64 + 1);
    let mut out = Vec::new();
    decoder.read_to_end(&mut out).map_err(|io_error| {
        gzip_error(
            path,
            format!("invalid or truncated gzip Dataset-JSON stream: {io_error}"),
        )
    })?;
    if out.len() > max {
        return Err(gzip_error(
            path,
            format!("decompressed Dataset-JSON size exceeds the {max} byte limit"),
        ));
    }
    Ok(out)
}

fn decompress_gzip_header(
    bytes: &[u8],
    path: Option<&Path>,
    max: usize,
) -> Result<Vec<u8>, ReadError> {
    let mut decoder = MultiGzDecoder::new(bytes);
    let mut out = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        let read = decoder.read(&mut buffer).map_err(|io_error| {
            gzip_error(
                path,
                format!("invalid or truncated gzip Dataset-JSON stream: {io_error}"),
            )
        })?;
        if read == 0 {
            break;
        }
        let remaining = max.saturating_sub(out.len()) + 1;
        let take = read.min(remaining);
        out.extend_from_slice(&buffer[..take]);
        if let Some(newline) = out.iter().position(|byte| *byte == b'\n') {
            if newline + 1 > max {
                return Err(gzip_error(
                    path,
                    format!("decompressed Dataset-JSON size exceeds the {max} byte limit"),
                ));
            }
            out.truncate(newline + 1);
            break;
        }
        if out.len() > max {
            return Err(gzip_error(
                path,
                format!("decompressed Dataset-JSON size exceeds the {max} byte limit"),
            ));
        }
    }
    Ok(out)
}

fn read_dsjc_decompressed(
    decompressed: &[u8],
    path: Option<&Path>,
    header_only: bool,
) -> Result<DatasetParts, ReadError> {
    parse_ndjson(
        decompressed,
        path,
        DatasetFormat::DatasetJsonV1_1GzipNdjson,
        header_only,
    )
}

/// Reads gzip Dataset-JSON bytes with default conversion options.
///
/// The decompressed payload may not exceed `max_decompressed_bytes`. `path`
/// is attribution-only: it populates the returned metadata and error positions
/// without being read.
pub fn read_dsjc_bytes_with_limit(
    bytes: &[u8],
    path: Option<&Path>,
    max_decompressed_bytes: usize,
) -> Result<DatasetRead, ReadError> {
    read_dsjc_bytes_with_limit_and_options(
        bytes,
        path,
        max_decompressed_bytes,
        &DatasetReadOptions::default(),
    )
}

/// Reads gzip Dataset-JSON bytes with an explicit decompression limit and conversion options.
pub fn read_dsjc_bytes_with_limit_and_options(
    bytes: &[u8],
    path: Option<&Path>,
    max_decompressed_bytes: usize,
    options: &DatasetReadOptions,
) -> Result<DatasetRead, ReadError> {
    let decompressed = decompress_gzip(bytes, path, max_decompressed_bytes)?;
    let parts = read_dsjc_decompressed(&decompressed, path, false)?;
    let mut read = finish_read(
        parts,
        path,
        DatasetFormat::DatasetJsonV1_1GzipNdjson,
        file_size(bytes),
        options,
    )?;
    read.metadata.sha256 = Some(core_rs::digest::sha256_hex(bytes));
    Ok(read)
}

/// Reads gzip Dataset-JSON bytes with default conversion options and the
/// [`DEFAULT_MAX_DECOMPRESSED_BYTES`] decompression ceiling.
///
/// `path` is attribution-only: it populates the returned metadata and error
/// positions without being read.
pub fn read_dsjc_bytes(bytes: &[u8], path: Option<&Path>) -> Result<DatasetRead, ReadError> {
    read_dsjc_bytes_with_options(bytes, path, &DatasetReadOptions::default())
}

/// Reads gzip Dataset-JSON bytes with row-value conversion options.
pub fn read_dsjc_bytes_with_options(
    bytes: &[u8],
    path: Option<&Path>,
    options: &DatasetReadOptions,
) -> Result<DatasetRead, ReadError> {
    read_dsjc_bytes_with_limit_and_options(bytes, path, DEFAULT_MAX_DECOMPRESSED_BYTES, options)
}

/// Reads gzip Dataset-JSON metadata and schema without decoding rows.
///
/// The decompressed payload may not exceed `max_decompressed_bytes`. `path`
/// is attribution-only.
pub fn read_dsjc_header_bytes_with_limit(
    bytes: &[u8],
    path: Option<&Path>,
    max_decompressed_bytes: usize,
) -> Result<DatasetHeader, ReadError> {
    let decompressed = decompress_gzip_header(bytes, path, max_decompressed_bytes)?;
    let parts = read_dsjc_decompressed(&decompressed, path, true)?;
    finish_header(
        parts,
        path,
        DatasetFormat::DatasetJsonV1_1GzipNdjson,
        file_size(bytes),
    )
}

/// Reads gzip Dataset-JSON metadata and schema without decoding rows, using
/// the [`DEFAULT_MAX_DECOMPRESSED_BYTES`] decompression ceiling.
///
/// `path` is attribution-only.
pub fn read_dsjc_header_bytes(
    bytes: &[u8],
    path: Option<&Path>,
) -> Result<DatasetHeader, ReadError> {
    read_dsjc_header_bytes_with_limit(bytes, path, DEFAULT_MAX_DECOMPRESSED_BYTES)
}

/// Reads a gzip Dataset-JSON (`.dsjc`) file with default conversion options
/// and the [`DEFAULT_MAX_DECOMPRESSED_BYTES`] decompression ceiling.
pub fn read_dsjc_file(path: impl AsRef<Path>) -> Result<DatasetRead, ReadError> {
    read_dsjc_file_with_options(path, &DatasetReadOptions::default())
}

/// Reads a gzip Dataset-JSON file with row-value conversion options.
pub fn read_dsjc_file_with_options(
    path: impl AsRef<Path>,
    options: &DatasetReadOptions,
) -> Result<DatasetRead, ReadError> {
    let path = path.as_ref();
    let bytes = read_file(path, Some(DatasetFormat::DatasetJsonV1_1GzipNdjson))?;
    read_dsjc_bytes_with_options(&bytes, Some(path), options)
}

/// Reads a gzip Dataset-JSON file's metadata and schema without decoding
/// rows, using the [`DEFAULT_MAX_DECOMPRESSED_BYTES`] decompression ceiling.
pub fn read_dsjc_header_file(path: impl AsRef<Path>) -> Result<DatasetHeader, ReadError> {
    let path = path.as_ref();
    let bytes = read_file(path, Some(DatasetFormat::DatasetJsonV1_1GzipNdjson))?;
    read_dsjc_header_bytes(&bytes, Some(path))
}
