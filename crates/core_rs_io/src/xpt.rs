//! SAS XPORT version 5 reader.

use crate::{
    DATASET_EVIDENCE_COLUMNS, DatasetFormat, DatasetHeader, DatasetInspection, DatasetRead,
    FileDatasetMetadata, ReadError,
};
use arrow_array::builder::{Float64Builder, StringBuilder};
use arrow_array::{ArrayRef, RecordBatch};
use arrow_schema::{DataType, Field, Schema, SchemaRef};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const CARD: usize = 80;
const LIBRARY_HEADER: &[u8; 80] =
    b"HEADER RECORD*******LIBRARY HEADER RECORD!!!!!!!000000000000000000000000000000  ";
const MEMBER_HEADER_140: &[u8; 80] =
    b"HEADER RECORD*******MEMBER  HEADER RECORD!!!!!!!000000000000000001600000000140  ";
const MEMBER_HEADER_136: &[u8; 80] =
    b"HEADER RECORD*******MEMBER  HEADER RECORD!!!!!!!000000000000000001600000000136  ";
const MEMBER_PREFIX: &[u8; 48] = b"HEADER RECORD*******MEMBER  HEADER RECORD!!!!!!!";
const DESCRIPTOR_HEADER: &[u8; 80] =
    b"HEADER RECORD*******DSCRPTR HEADER RECORD!!!!!!!000000000000000000000000000000  ";
const OBS_HEADER: &[u8; 80] =
    b"HEADER RECORD*******OBS     HEADER RECORD!!!!!!!000000000000000000000000000000  ";

const LIBRARY_HEADER_OFFSET: usize = 0;
const LIBRARY_INFO_1_OFFSET: usize = 80;
const LIBRARY_INFO_2_OFFSET: usize = 160;
const MEMBER_HEADER_OFFSET: usize = 240;
const DESCRIPTOR_HEADER_OFFSET: usize = 320;
const MEMBER_DATA_1_OFFSET: usize = 400;
const MEMBER_DATA_2_OFFSET: usize = 480;
const NAMESTR_HEADER_OFFSET: usize = 560;
const NAMESTR_DATA_OFFSET: usize = 640;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VariableType {
    Numeric,
    Character,
}

#[derive(Debug)]
struct Variable {
    name: String,
    label: String,
    length: usize,
    position: usize,
    variable_type: VariableType,
}

fn io_error(path: &Path, error: &std::io::Error) -> ReadError {
    let mut error = ReadError::io(Some(path.to_path_buf()), error);
    error.format = Some(DatasetFormat::XptV5);
    error
}

struct ParsedHeader {
    metadata: FileDatasetMetadata,
    schema: SchemaRef,
    variables: Vec<Variable>,
    row_width: usize,
    observations_offset: usize,
}

/// Reads an XPT v5 file from disk.
pub fn read_xpt_file(path: impl AsRef<Path>) -> Result<DatasetRead, ReadError> {
    let path = path.as_ref();
    let bytes = std::fs::read(path).map_err(|error| io_error(path, &error))?;
    read_xpt_bytes(&bytes, Some(path))
}

/// Reads XPT v5 metadata and schema from a file without decoding observations.
pub fn read_xpt_header_file(path: impl AsRef<Path>) -> Result<DatasetHeader, ReadError> {
    let path = path.as_ref();
    let bytes = std::fs::read(path).map_err(|error| io_error(path, &error))?;
    read_xpt_header_bytes(&bytes, Some(path))
}

/// Reads an XPT v5 byte buffer. `path`, when supplied, is diagnostic and
/// file-naming metadata only; `file_size` remains the input buffer length.
pub fn read_xpt_bytes(bytes: &[u8], path: Option<&Path>) -> Result<DatasetRead, ReadError> {
    let parsed = parse_header(bytes, path)?;
    let (batch, row_count) = decode_observations(bytes, &parsed, path)?;
    let mut metadata = parsed.metadata;
    metadata.records = Some(row_count as u64);
    metadata.sha256 = Some(core_rs::digest::sha256_hex(bytes));
    Ok(DatasetRead {
        metadata,
        schema: Arc::clone(&parsed.schema),
        batches: vec![batch],
        row_count,
    })
}

/// Reads XPT v5 metadata and schema from a byte buffer without decoding observations.
pub fn read_xpt_header_bytes(
    bytes: &[u8],
    path: Option<&Path>,
) -> Result<DatasetHeader, ReadError> {
    let parsed = parse_header(bytes, path)?;
    Ok(DatasetHeader {
        metadata: parsed.metadata,
        schema: parsed.schema,
    })
}

fn error(path: Option<&Path>, byte_offset: usize, message: impl Into<String>) -> ReadError {
    ReadError::positioned(
        path.map(PathBuf::from),
        DatasetFormat::XptV5,
        Some(byte_offset as u64),
        None,
        None,
        message,
    )
}

fn positioned_error(
    path: Option<&Path>,
    byte_offset: usize,
    row: Option<usize>,
    column: Option<String>,
    message: impl Into<String>,
) -> ReadError {
    ReadError::positioned(
        path.map(PathBuf::from),
        DatasetFormat::XptV5,
        Some(byte_offset as u64),
        row,
        column,
        message,
    )
}

fn require(
    bytes: &[u8],
    offset: usize,
    len: usize,
    path: Option<&Path>,
    what: &str,
) -> Result<(), ReadError> {
    let end = offset
        .checked_add(len)
        .ok_or_else(|| error(path, offset, format!("{what} offset overflows")))?;
    if bytes.len() < end {
        return Err(error(
            path,
            bytes.len(),
            format!("truncated XPT v5 file while reading {what}"),
        ));
    }
    Ok(())
}

fn validate_card(
    bytes: &[u8],
    offset: usize,
    expected: &[u8; 80],
    path: Option<&Path>,
    what: &str,
) -> Result<(), ReadError> {
    require(bytes, offset, CARD, path, what)?;
    if &bytes[offset..offset + CARD] != expected {
        return Err(error(
            path,
            offset,
            format!("invalid XPT v5 {what} at byte offset {offset}"),
        ));
    }
    Ok(())
}

fn utf8_text(
    bytes: &[u8],
    absolute_offset: usize,
    path: Option<&Path>,
    what: &str,
    column: Option<&str>,
) -> Result<String, ReadError> {
    let text = std::str::from_utf8(bytes).map_err(|utf8_error| {
        positioned_error(
            path,
            absolute_offset + utf8_error.valid_up_to(),
            None,
            column.map(str::to_string),
            format!("invalid UTF-8 in XPT v5 {what}: {utf8_error}"),
        )
    })?;
    Ok(text.trim_end_matches(' ').to_string())
}

fn expect_bytes(
    bytes: &[u8],
    offset: usize,
    expected: &[u8],
    path: Option<&Path>,
    what: &str,
) -> Result<(), ReadError> {
    require(bytes, offset, expected.len(), path, what)?;
    if &bytes[offset..offset + expected.len()] != expected {
        return Err(error(
            path,
            offset,
            format!("invalid XPT v5 {what} at byte offset {offset}"),
        ));
    }
    Ok(())
}

fn parse_header(bytes: &[u8], path: Option<&Path>) -> Result<ParsedHeader, ReadError> {
    if bytes.is_empty() {
        return Err(error(path, 0, "empty XPT v5 file"));
    }
    if bytes.len() % CARD != 0 {
        return Err(error(
            path,
            bytes.len(),
            format!(
                "invalid XPT v5 file length {}: length is not a multiple of 80 bytes",
                bytes.len()
            ),
        ));
    }

    validate_card(
        bytes,
        LIBRARY_HEADER_OFFSET,
        LIBRARY_HEADER,
        path,
        "library header",
    )?;
    require(
        bytes,
        LIBRARY_INFO_1_OFFSET,
        CARD * 2,
        path,
        "library information records",
    )?;
    expect_bytes(
        bytes,
        LIBRARY_INFO_1_OFFSET,
        b"SAS     ",
        path,
        "library information record",
    )?;
    expect_bytes(
        bytes,
        LIBRARY_INFO_1_OFFSET + 8,
        b"SAS     ",
        path,
        "library information record",
    )?;
    expect_bytes(
        bytes,
        LIBRARY_INFO_1_OFFSET + 16,
        b"SASLIB  ",
        path,
        "library information record",
    )?;
    if !bytes[LIBRARY_INFO_2_OFFSET + 16..LIBRARY_INFO_2_OFFSET + 80]
        .iter()
        .all(|byte| *byte == b' ')
    {
        return Err(error(
            path,
            LIBRARY_INFO_2_OFFSET,
            "invalid XPT v5 second library information record",
        ));
    }

    require(bytes, MEMBER_HEADER_OFFSET, CARD, path, "member header")?;
    let namestr_size =
        if &bytes[MEMBER_HEADER_OFFSET..MEMBER_HEADER_OFFSET + CARD] == MEMBER_HEADER_140 {
            140
        } else if &bytes[MEMBER_HEADER_OFFSET..MEMBER_HEADER_OFFSET + CARD] == MEMBER_HEADER_136 {
            136
        } else {
            return Err(error(
                path,
                MEMBER_HEADER_OFFSET,
                "invalid XPT v5 member header or unsupported NAMESTR size",
            ));
        };
    validate_card(
        bytes,
        DESCRIPTOR_HEADER_OFFSET,
        DESCRIPTOR_HEADER,
        path,
        "descriptor header",
    )?;

    require(
        bytes,
        MEMBER_DATA_1_OFFSET,
        CARD * 2,
        path,
        "member data records",
    )?;
    expect_bytes(
        bytes,
        MEMBER_DATA_1_OFFSET,
        b"SAS     ",
        path,
        "member data record",
    )?;
    expect_bytes(
        bytes,
        MEMBER_DATA_1_OFFSET + 16,
        b"SASDATA ",
        path,
        "member data record",
    )?;
    if !bytes[MEMBER_DATA_1_OFFSET + 40..MEMBER_DATA_1_OFFSET + 64]
        .iter()
        .all(|byte| *byte == b' ')
    {
        return Err(error(
            path,
            MEMBER_DATA_1_OFFSET + 40,
            "invalid XPT v5 first member data record padding",
        ));
    }
    if !bytes[MEMBER_DATA_2_OFFSET + 16..MEMBER_DATA_2_OFFSET + 32]
        .iter()
        .all(|byte| *byte == b' ')
    {
        return Err(error(
            path,
            MEMBER_DATA_2_OFFSET + 16,
            "invalid XPT v5 second member data record padding",
        ));
    }
    let dataset_type = &bytes[MEMBER_DATA_2_OFFSET + 72..MEMBER_DATA_2_OFFSET + 80];
    if ![
        b"    DATA".as_slice(),
        b"    VIEW".as_slice(),
        b"        ".as_slice(),
    ]
    .contains(&dataset_type)
    {
        return Err(error(
            path,
            MEMBER_DATA_2_OFFSET + 72,
            "invalid XPT v5 member data set type",
        ));
    }

    let dataset_name = utf8_text(
        &bytes[MEMBER_DATA_1_OFFSET + 8..MEMBER_DATA_1_OFFSET + 16],
        MEMBER_DATA_1_OFFSET + 8,
        path,
        "dataset name",
        None,
    )?;
    let dataset_label = utf8_text(
        &bytes[MEMBER_DATA_2_OFFSET + 32..MEMBER_DATA_2_OFFSET + 72],
        MEMBER_DATA_2_OFFSET + 32,
        path,
        "dataset label",
        None,
    )?;

    require(bytes, NAMESTR_HEADER_OFFSET, CARD, path, "NAMESTR header")?;
    expect_bytes(
        bytes,
        NAMESTR_HEADER_OFFSET,
        b"HEADER RECORD*******NAMESTR HEADER RECORD!!!!!!!000000",
        path,
        "NAMESTR header",
    )?;
    expect_bytes(
        bytes,
        NAMESTR_HEADER_OFFSET + 58,
        b"00000000000000000000  ",
        path,
        "NAMESTR header trailer",
    )?;
    let count_bytes = &bytes[NAMESTR_HEADER_OFFSET + 54..NAMESTR_HEADER_OFFSET + 58];
    if !count_bytes.iter().all(u8::is_ascii_digit) {
        return Err(error(
            path,
            NAMESTR_HEADER_OFFSET + 54,
            "invalid XPT v5 NAMESTR variable count",
        ));
    }
    let variable_count = std::str::from_utf8(count_bytes)
        .expect("ASCII digits are valid UTF-8")
        .parse::<usize>()
        .map_err(|_| {
            error(
                path,
                NAMESTR_HEADER_OFFSET + 54,
                "invalid XPT v5 NAMESTR variable count",
            )
        })?;

    let namestr_len = variable_count.checked_mul(namestr_size).ok_or_else(|| {
        error(
            path,
            NAMESTR_DATA_OFFSET,
            "XPT v5 NAMESTR byte count overflows",
        )
    })?;
    let padded_namestr_len = namestr_len
        .checked_add(CARD - 1)
        .map(|len| len / CARD * CARD)
        .ok_or_else(|| {
            error(
                path,
                NAMESTR_DATA_OFFSET,
                "XPT v5 NAMESTR padding length overflows",
            )
        })?;
    require(
        bytes,
        NAMESTR_DATA_OFFSET,
        padded_namestr_len,
        path,
        "NAMESTR records",
    )?;
    if !bytes[NAMESTR_DATA_OFFSET + namestr_len..NAMESTR_DATA_OFFSET + padded_namestr_len]
        .iter()
        .all(|byte| *byte == b' ')
    {
        return Err(error(
            path,
            NAMESTR_DATA_OFFSET + namestr_len,
            "invalid XPT v5 NAMESTR padding",
        ));
    }

    let mut variables = Vec::with_capacity(variable_count);
    let mut names = HashSet::with_capacity(variable_count);
    for index in 0..variable_count {
        let offset = NAMESTR_DATA_OFFSET + index * namestr_size;
        let record = &bytes[offset..offset + namestr_size];
        let ntype = i16::from_be_bytes([record[0], record[1]]);
        let length = i16::from_be_bytes([record[4], record[5]]);
        let name = utf8_text(&record[8..16], offset + 8, path, "variable name", None)?;
        if name.is_empty() {
            return Err(error(
                path,
                offset + 8,
                format!("empty XPT v5 variable name in NAMESTR record {}", index + 1),
            ));
        }
        if !names.insert(name.clone()) {
            return Err(positioned_error(
                path,
                offset + 8,
                None,
                Some(name.clone()),
                format!("duplicate XPT v5 variable name {name:?}"),
            ));
        }
        let label = utf8_text(
            &record[16..56],
            offset + 16,
            path,
            "variable label",
            Some(&name),
        )?;
        let variable_type = match ntype {
            1 => VariableType::Numeric,
            2 => VariableType::Character,
            other => {
                return Err(positioned_error(
                    path,
                    offset,
                    None,
                    Some(name.clone()),
                    format!("invalid XPT v5 variable type {other} for column {name:?}"),
                ));
            }
        };
        let valid_length = match variable_type {
            VariableType::Numeric => (2..=8).contains(&length),
            VariableType::Character => length >= 1,
        };
        if !valid_length {
            return Err(positioned_error(
                path,
                offset + 4,
                None,
                Some(name.clone()),
                format!("invalid XPT v5 length {length} for column {name:?}"),
            ));
        }
        let raw_position = i32::from_be_bytes([record[84], record[85], record[86], record[87]]);
        if raw_position < 0 {
            return Err(positioned_error(
                path,
                offset + 84,
                None,
                Some(name.clone()),
                format!("negative XPT v5 observation position for column {name:?}"),
            ));
        }
        variables.push(Variable {
            name,
            label,
            length: length as usize,
            position: raw_position as usize,
            variable_type,
        });
    }

    let mut spans: Vec<(usize, usize, &str)> = variables
        .iter()
        .map(|variable| {
            let end = variable
                .position
                .checked_add(variable.length)
                .ok_or_else(|| {
                    positioned_error(
                        path,
                        NAMESTR_DATA_OFFSET,
                        None,
                        Some(variable.name.clone()),
                        format!(
                            "XPT v5 observation position overflows for column {:?}",
                            variable.name
                        ),
                    )
                })?;
            Ok((variable.position, end, variable.name.as_str()))
        })
        .collect::<Result<_, ReadError>>()?;
    spans.sort_unstable_by_key(|span| span.0);
    let mut row_width = 0usize;
    let mut previous: Option<(usize, &str)> = None;
    for (start, end, name) in spans {
        if let Some((previous_end, previous_name)) = previous
            && start < previous_end
        {
            return Err(positioned_error(
                path,
                NAMESTR_DATA_OFFSET,
                None,
                Some(name.to_string()),
                format!(
                    "overlapping XPT v5 observation positions for columns {previous_name:?} and {name:?}"
                ),
            ));
        }
        row_width = row_width.max(end);
        previous = Some((end, name));
    }

    let observations_offset = NAMESTR_DATA_OFFSET + padded_namestr_len;
    validate_card(
        bytes,
        observations_offset,
        OBS_HEADER,
        path,
        "observation header",
    )?;

    let file_size = i64::try_from(bytes.len())
        .map_err(|_| error(path, 0, "XPT v5 file size does not fit in i64"))?;
    let file_name = path
        .and_then(Path::file_name)
        .map(|name| name.to_string_lossy().into_owned());

    let mut fields = Vec::with_capacity(variables.len());
    for variable in &variables {
        let data_type = match variable.variable_type {
            VariableType::Numeric => DataType::Float64,
            VariableType::Character => DataType::Utf8,
        };
        let mut metadata = HashMap::from([("length".to_string(), variable.length.to_string())]);
        if !variable.label.is_empty() {
            metadata.insert("label".to_string(), variable.label.clone());
        }
        fields.push(Field::new(&variable.name, data_type, true).with_metadata(metadata));
    }
    let mut schema_metadata = HashMap::from([
        ("name".to_string(), dataset_name.clone()),
        ("file_size".to_string(), file_size.to_string()),
    ]);
    if let Some(file_name) = &file_name {
        schema_metadata.insert("file_name".to_string(), file_name.clone());
    }
    if !dataset_label.is_empty() {
        schema_metadata.insert("label".to_string(), dataset_label.clone());
    }

    Ok(ParsedHeader {
        metadata: FileDatasetMetadata {
            path: path.map(PathBuf::from),
            file_name,
            file_size,
            sha256: None,
            format: DatasetFormat::XptV5,
            dataset_name,
            dataset_label: (!dataset_label.is_empty()).then_some(dataset_label),
            item_group_oid: None,
            study_oid: None,
            metadata_ref: None,
            records: None,
        },
        schema: Arc::new(Schema::new_with_metadata(fields, schema_metadata)),
        variables,
        row_width,
        observations_offset: observations_offset + CARD,
    })
}

/// Inspects metadata, fixed-width row integrity, row count, and scope evidence in one pass.
pub(crate) fn inspect_xpt_file(path: &Path) -> Result<DatasetInspection, ReadError> {
    let bytes = std::fs::read(path).map_err(|error| io_error(path, &error))?;
    let mut parsed = parse_header(&bytes, Some(path))?;
    parsed.metadata.sha256 = Some(core_rs::digest::sha256_hex(&bytes));
    detect_second_member(&bytes, parsed.observations_offset, Some(path))?;
    let observations = &bytes[parsed.observations_offset..];
    let mut values: HashMap<String, Vec<String>> = DATASET_EVIDENCE_COLUMNS
        .iter()
        .filter(|name| {
            parsed.variables.iter().any(|variable| {
                variable.variable_type == VariableType::Character && variable.name == **name
            })
        })
        .map(|name| ((*name).to_string(), Vec::new()))
        .collect();
    if observations.is_empty() || parsed.row_width == 0 {
        if parsed.row_width == 0 && !observations.is_empty() {
            return Err(error(
                Some(path),
                parsed.observations_offset,
                "XPT v5 observation data is present for a zero-width row",
            ));
        }
        let mut metadata = parsed.metadata;
        metadata.records = Some(0);
        return Ok(DatasetInspection {
            header: DatasetHeader {
                metadata,
                schema: parsed.schema,
            },
            row_count: 0,
            strings: values,
        });
    }

    // Every character column is UTF-8 validated in this single pass so
    // inventory inspection certifies full decodability; distinct values are
    // only retained for the scope-evidence columns.
    let targets: Vec<(&Variable, bool)> = parsed
        .variables
        .iter()
        .filter(|variable| variable.variable_type == VariableType::Character)
        .map(|variable| {
            (
                variable,
                DATASET_EVIDENCE_COLUMNS
                    .iter()
                    .any(|name| *name == variable.name),
            )
        })
        .collect();
    let mut row_count = 0usize;
    let mut row_start = 0usize;
    while row_start + parsed.row_width <= observations.len() {
        let remaining = observations.len() - row_start;
        if remaining < CARD && observations[row_start..].iter().all(|byte| *byte == b' ') {
            break;
        }
        for (variable, is_evidence) in &targets {
            let start = row_start + variable.position;
            let end = start + variable.length;
            let cell = &observations[start..end];
            let absolute_offset = parsed.observations_offset + start;
            let text = std::str::from_utf8(cell).map_err(|utf8_error| {
                positioned_error(
                    Some(path),
                    absolute_offset + utf8_error.valid_up_to(),
                    Some(row_count + 1),
                    Some(variable.name.clone()),
                    format!("invalid UTF-8 in XPT v5 character value: {utf8_error}"),
                )
            })?;
            if !is_evidence {
                continue;
            }
            let value = text.trim_end_matches(' ');
            if !value.is_empty() {
                let values = values.entry(variable.name.clone()).or_default();
                if !values.iter().any(|seen| seen == value) {
                    values.push(value.to_string());
                }
            }
        }
        row_count += 1;
        row_start += parsed.row_width;
    }
    let tail = &observations[row_start..];
    if !tail.is_empty() && !(tail.len() < CARD && tail.iter().all(|byte| *byte == b' ')) {
        let non_space = tail.iter().position(|byte| *byte != b' ').unwrap_or(0);
        return Err(error(
            Some(path),
            parsed.observations_offset + row_start + non_space,
            format!(
                "truncated or corrupt XPT v5 observation tail: {} bytes remain after row {}",
                tail.len(),
                row_count
            ),
        ));
    }
    let mut metadata = parsed.metadata;
    metadata.records = Some(row_count as u64);
    Ok(DatasetInspection {
        header: DatasetHeader {
            metadata,
            schema: parsed.schema,
        },
        row_count,
        strings: values,
    })
}

fn detect_second_member(
    bytes: &[u8],
    observations_offset: usize,
    path: Option<&Path>,
) -> Result<(), ReadError> {
    let observations = &bytes[observations_offset..];
    for relative in (0..observations.len()).step_by(CARD) {
        if relative + MEMBER_PREFIX.len() <= observations.len()
            && &observations[relative..relative + MEMBER_PREFIX.len()] == MEMBER_PREFIX
        {
            return Err(error(
                path,
                observations_offset + relative,
                format!(
                    "multi-dataset XPT v5 files are not supported: second member header at byte offset {}",
                    observations_offset + relative
                ),
            ));
        }
    }
    Ok(())
}

enum ColumnBuilder {
    Numeric(Float64Builder),
    Character(StringBuilder),
}

fn decode_observations(
    bytes: &[u8],
    parsed: &ParsedHeader,
    path: Option<&Path>,
) -> Result<(RecordBatch, usize), ReadError> {
    detect_second_member(bytes, parsed.observations_offset, path)?;
    let observations = &bytes[parsed.observations_offset..];
    if observations.is_empty() {
        return Ok((RecordBatch::new_empty(Arc::clone(&parsed.schema)), 0));
    }
    if parsed.row_width == 0 {
        return Err(error(
            path,
            parsed.observations_offset,
            "XPT v5 observation data is present for a zero-width row",
        ));
    }

    let mut builders: Vec<ColumnBuilder> = parsed
        .variables
        .iter()
        .map(|variable| {
            let rows = observations.len() / parsed.row_width + 1;
            match variable.variable_type {
                VariableType::Numeric => {
                    ColumnBuilder::Numeric(Float64Builder::with_capacity(rows))
                }
                VariableType::Character => ColumnBuilder::Character(StringBuilder::with_capacity(
                    rows,
                    rows.saturating_mul(variable.length),
                )),
            }
        })
        .collect();

    let mut row_start = 0usize;
    let mut row_count = 0usize;
    while row_start + parsed.row_width <= observations.len() {
        let remaining = observations.len() - row_start;
        if remaining < CARD && observations[row_start..].iter().all(|byte| *byte == b' ') {
            break;
        }
        let row_number = row_count + 1;
        for (variable, builder) in parsed.variables.iter().zip(builders.iter_mut()) {
            let start = row_start + variable.position;
            let end = start + variable.length;
            let cell = &observations[start..end];
            let absolute_offset = parsed.observations_offset + start;
            match (variable.variable_type, builder) {
                (VariableType::Numeric, ColumnBuilder::Numeric(builder)) => {
                    match ibm_to_ieee(cell).map_err(|message| {
                        positioned_error(
                            path,
                            absolute_offset,
                            Some(row_number),
                            Some(variable.name.clone()),
                            message,
                        )
                    })? {
                        Some(value) => builder.append_value(value),
                        None => builder.append_null(),
                    }
                }
                (VariableType::Character, ColumnBuilder::Character(builder)) => {
                    let text = std::str::from_utf8(cell).map_err(|utf8_error| {
                        positioned_error(
                            path,
                            absolute_offset + utf8_error.valid_up_to(),
                            Some(row_number),
                            Some(variable.name.clone()),
                            format!("invalid UTF-8 in XPT v5 character value: {utf8_error}"),
                        )
                    })?;
                    builder.append_value(text.trim_end_matches(' '));
                }
                _ => unreachable!("builders are constructed in variable order with matching types"),
            }
        }
        row_count += 1;
        row_start += parsed.row_width;
    }

    let tail = &observations[row_start..];
    if !tail.is_empty() && !(tail.len() < CARD && tail.iter().all(|byte| *byte == b' ')) {
        let non_space = tail.iter().position(|byte| *byte != b' ').unwrap_or(0);
        return Err(error(
            path,
            parsed.observations_offset + row_start + non_space,
            format!(
                "truncated or corrupt XPT v5 observation tail: {} bytes remain after row {}",
                tail.len(),
                row_count
            ),
        ));
    }

    let columns: Vec<ArrayRef> = builders
        .into_iter()
        .map(|builder| -> ArrayRef {
            match builder {
                ColumnBuilder::Numeric(mut builder) => Arc::new(builder.finish()),
                ColumnBuilder::Character(mut builder) => Arc::new(builder.finish()),
            }
        })
        .collect();
    let batch =
        RecordBatch::try_new(Arc::clone(&parsed.schema), columns).map_err(|arrow_error| {
            error(
                path,
                parsed.observations_offset,
                format!("failed to build XPT v5 Arrow batch: {arrow_error}"),
            )
        })?;
    Ok((batch, row_count))
}

/// Converts an IBM System/360 hexadecimal floating-point value to IEEE 754.
/// `None` is a SAS ordinary or special missing value.
fn ibm_to_ieee(raw: &[u8]) -> Result<Option<f64>, String> {
    if raw.is_empty() || raw.len() > 8 {
        return Err(format!("invalid IBM floating-point width {}", raw.len()));
    }
    let mut bytes = [0u8; 8];
    bytes[..raw.len()].copy_from_slice(raw);

    if bytes[1..].iter().all(|byte| *byte == 0)
        && (bytes[0] == b'.' || bytes[0] == b'_' || bytes[0].is_ascii_uppercase())
    {
        return Ok(None);
    }

    let bits = u64::from_be_bytes(bytes);
    let negative = bits & 0x8000_0000_0000_0000 != 0;
    let exponent = ((bits >> 56) & 0x7f) as i32;
    let fraction = bits & 0x00ff_ffff_ffff_ffff;
    if fraction == 0 {
        if bits == 0 || bits == 0x8000_0000_0000_0000 {
            return Ok(Some(if negative { -0.0 } else { 0.0 }));
        }
        return Err(
            "invalid IBM floating-point zero: zero fraction with a non-zero exponent".to_string(),
        );
    }

    // IBM stores fraction * 16 ** (exponent - 64), where fraction is a
    // 56-bit binary fraction. Interpreting the fraction as an integer moves
    // the binary point 56 places; conversion of the integer to f64 rounds
    // to nearest-even once, and multiplication by a power of two is exact
    // for every value representable in this bounded format.
    let scale = 4 * (exponent - 64) - 56;
    let magnitude = (fraction as f64) * 2f64.powi(scale);
    if !magnitude.is_finite() {
        return Err("IBM floating-point value overflows IEEE 754".to_string());
    }
    Ok(Some(if negative { -magnitude } else { magnitude }))
}

#[cfg(test)]
#[path = "xpt_tests.rs"]
mod tests;
