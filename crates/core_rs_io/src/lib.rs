//! Shared dataset-file readers producing Arrow tables and file-derived metadata,
//! plus submission discovery, inventory assembly, and file-derived scope attributes.
//!
//! XPT v5 and Dataset-JSON v1.0/v1.1 (JSON, NDJSON, and gzip DSJC) readers
//! share the same Arrow and metadata contract.
//!
//! XPT observation padding follows the transport format's 80-byte records.
//! Interior all-space rows are preserved when later non-space data makes them
//! distinguishable. A final all-space row beginning inside the final sub-80-byte
//! tail is indistinguishable from SAS record padding and is therefore read as
//! padding, matching the format's inherent ambiguity.

pub mod attributes;
mod dataset_json;
mod error;
pub mod submission;
mod xpt;

use arrow_array::RecordBatch;
use arrow_schema::SchemaRef;
pub(crate) use attributes::derive_dataset_attributes_from_strings;
pub use attributes::{
    AttributeDiagnostic, DerivedDatasetAttributes, attach_derived_schema_metadata,
    dataset_kind_str, derive_dataset_attributes,
};
pub use error::{ReadError, ReadLocation};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Dataset-JSON row-value conversion options.
///
/// XPT v5 has a fixed missing-value contract and intentionally ignores these
/// options. Dataset-JSON readers use them for exact empty strings only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DatasetReadOptions {
    /// Convert an exact JSON empty string (`""`) in string-like or decimal
    /// columns to Arrow null. Whitespace-only strings are preserved.
    pub empty_to_null: bool,
}

impl Default for DatasetReadOptions {
    fn default() -> Self {
        Self {
            empty_to_null: true,
        }
    }
}

/// The supported dataset file formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DatasetFormat {
    /// SAS XPORT transport format version 5 (`.xpt`).
    XptV5,
    /// Dataset-JSON v1.0 as a single JSON document (`.json`).
    DatasetJsonV1_0,
    /// Dataset-JSON v1.1 as a single JSON document (`.json`).
    DatasetJsonV1_1,
    /// Dataset-JSON v1.1 in NDJSON form (`.ndjson`).
    DatasetJsonV1_1Ndjson,
    /// Gzip-compressed Dataset-JSON v1.1 NDJSON (`.dsjc`).
    DatasetJsonV1_1GzipNdjson,
}

/// File-derived dataset metadata common to all readers.
#[derive(Debug, Clone, PartialEq)]
pub struct FileDatasetMetadata {
    /// The file path read, when the dataset came from a file rather than bytes.
    pub path: Option<PathBuf>,
    /// The file's base name, when known.
    pub file_name: Option<String>,
    /// The file size in bytes; the byte length of the source input.
    pub file_size: i64,
    /// Lowercase hex SHA-256 of the raw source bytes/file for full reads and
    /// inventory inspections; `None` for header-only reads.
    pub sha256: Option<String>,
    /// The detected dataset file format.
    pub format: DatasetFormat,
    /// The dataset name declared in the file.
    pub dataset_name: String,
    /// The dataset label declared in the file, when present and non-empty.
    pub dataset_label: Option<String>,
    /// The Dataset-JSON `itemGroupOID`, used to join Define-XML `ItemGroupDef`s.
    pub item_group_oid: Option<String>,
    /// The Dataset-JSON `studyOID`, when declared.
    pub study_oid: Option<String>,
    /// The Dataset-JSON `metaDataRef` metadata file reference, when declared.
    pub metadata_ref: Option<String>,
    /// The declared Dataset-JSON record count; always `None` for XPT.
    pub records: Option<u64>,
}

/// A metadata/schema-only dataset read.
#[derive(Debug, Clone)]
pub struct DatasetHeader {
    /// The file-derived dataset metadata.
    pub metadata: FileDatasetMetadata,
    /// The dataset's Arrow schema, including variable metadata.
    pub schema: SchemaRef,
}

pub(crate) const DATASET_EVIDENCE_COLUMNS: [&str; 4] = ["DOMAIN", "RDOMAIN", "STUDYID", "TSVCDVER"];

/// Lightweight single-pass file inspection used for submission inventory assembly.
#[derive(Debug, Clone)]
pub(crate) struct DatasetInspection {
    pub header: DatasetHeader,
    pub row_count: usize,
    pub strings: HashMap<String, Vec<String>>,
}

/// A complete dataset read.
///
/// `batches` always contains at least one batch. A typed zero-row dataset is
/// represented by `vec![RecordBatch::new_empty(schema)]`.
#[derive(Debug, Clone)]
pub struct DatasetRead {
    /// The file-derived dataset metadata.
    pub metadata: FileDatasetMetadata,
    /// The dataset's Arrow schema, including variable metadata.
    pub schema: SchemaRef,
    /// The row batches in file order; never empty.
    pub batches: Vec<RecordBatch>,
    /// The total number of data rows read.
    pub row_count: usize,
}

pub use dataset_json::{
    DEFAULT_MAX_DECOMPRESSED_BYTES, read_dataset_json_bytes, read_dataset_json_bytes_with_options,
    read_dataset_json_file, read_dataset_json_file_with_options, read_dataset_json_header_bytes,
    read_dataset_json_header_file, read_dsjc_bytes, read_dsjc_bytes_with_limit,
    read_dsjc_bytes_with_limit_and_options, read_dsjc_bytes_with_options, read_dsjc_file,
    read_dsjc_file_with_options, read_dsjc_header_bytes, read_dsjc_header_bytes_with_limit,
    read_dsjc_header_file, read_ndjson_bytes, read_ndjson_bytes_with_options, read_ndjson_file,
    read_ndjson_file_with_options, read_ndjson_header_bytes, read_ndjson_header_file,
};
pub use submission::{
    DatasetExclusionDiagnostic, SubmissionInput, SubmissionInputError, SubmissionInventory,
    SubmittedDataset,
};
pub use xpt::{read_xpt_bytes, read_xpt_file, read_xpt_header_bytes, read_xpt_header_file};

/// Reads a dataset file, dispatching on its extension.
pub fn read_dataset(path: impl AsRef<Path>) -> Result<DatasetRead, ReadError> {
    read_dataset_with_options(path, &DatasetReadOptions::default())
}

/// Reads a dataset file with conversion options, dispatching on its extension.
pub fn read_dataset_with_options(
    path: impl AsRef<Path>,
    options: &DatasetReadOptions,
) -> Result<DatasetRead, ReadError> {
    let path = path.as_ref();
    if let Some(extension) = path.extension() {
        if extension.eq_ignore_ascii_case("xpt") {
            return read_xpt_file(path);
        }
        if extension.eq_ignore_ascii_case("json") {
            return read_dataset_json_file_with_options(path, options);
        }
        if extension.eq_ignore_ascii_case("ndjson") {
            return read_ndjson_file_with_options(path, options);
        }
        if extension.eq_ignore_ascii_case("dsjc") {
            return read_dsjc_file_with_options(path, options);
        }
    }
    Err(ReadError::new(
        Some(path.to_path_buf()),
        None,
        None,
        format!("unsupported dataset file extension for {}", path.display()),
    ))
}

/// Reads dataset metadata and schema only, dispatching on the file extension.
pub fn read_dataset_header(path: impl AsRef<Path>) -> Result<DatasetHeader, ReadError> {
    read_dataset_header_with_options(path, &DatasetReadOptions::default())
}

/// Reads dataset metadata and schema only with conversion options.
pub fn read_dataset_header_with_options(
    path: impl AsRef<Path>,
    _options: &DatasetReadOptions,
) -> Result<DatasetHeader, ReadError> {
    let path = path.as_ref();
    if let Some(extension) = path.extension() {
        if extension.eq_ignore_ascii_case("xpt") {
            return read_xpt_header_file(path);
        }
        if extension.eq_ignore_ascii_case("json") {
            return read_dataset_json_header_file(path);
        }
        if extension.eq_ignore_ascii_case("ndjson") {
            return read_ndjson_header_file(path);
        }
        if extension.eq_ignore_ascii_case("dsjc") {
            return read_dsjc_header_file(path);
        }
    }
    Err(ReadError::new(
        Some(path.to_path_buf()),
        None,
        None,
        format!("unsupported dataset file extension for {}", path.display()),
    ))
}

/// Opens and inspects one dataset file at most once for metadata-only inventory assembly.
pub(crate) fn inspect_dataset_file(path: impl AsRef<Path>) -> Result<DatasetInspection, ReadError> {
    let path = path.as_ref();
    if let Some(extension) = path.extension() {
        if extension.eq_ignore_ascii_case("xpt") {
            return xpt::inspect_xpt_file(path);
        }
        if extension.eq_ignore_ascii_case("json") {
            return dataset_json::inspect_dataset_json_file(path, None);
        }
        if extension.eq_ignore_ascii_case("ndjson") {
            return dataset_json::inspect_dataset_json_file(
                path,
                Some(DatasetFormat::DatasetJsonV1_1Ndjson),
            );
        }
        if extension.eq_ignore_ascii_case("dsjc") {
            return dataset_json::inspect_dataset_json_file(
                path,
                Some(DatasetFormat::DatasetJsonV1_1GzipNdjson),
            );
        }
    }
    Err(ReadError::new(
        Some(path.to_path_buf()),
        None,
        None,
        format!("unsupported dataset file extension for {}", path.display()),
    ))
}
