use crate::DatasetFormat;
use std::fmt;
use std::path::PathBuf;

/// The optional byte, line, row, and column position of a read failure.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReadLocation {
    /// The zero-based byte offset of the failure, when known.
    pub byte_offset: Option<u64>,
    /// The one-based line of the failure, when the format has lines.
    pub line: Option<usize>,
    /// The one-based data row of the failure, when known.
    pub row: Option<usize>,
    /// The column of the failure, when known.
    pub column: Option<String>,
}

/// A dataset file read failure with the best available source position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadError {
    /// The file path being read, when the input came from a file.
    pub path: Option<PathBuf>,
    /// The detected dataset format, when reading progressed past detection.
    pub format: Option<DatasetFormat>,
    /// The best available source position of the failure.
    pub location: ReadLocation,
    /// The human-readable failure description.
    pub message: String,
}

impl ReadError {
    pub(crate) fn new(
        path: Option<PathBuf>,
        format: Option<DatasetFormat>,
        byte_offset: Option<u64>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            path,
            format,
            location: ReadLocation {
                byte_offset,
                line: None,
                row: None,
                column: None,
            },
            message: message.into(),
        }
    }

    pub(crate) fn positioned(
        path: Option<PathBuf>,
        format: DatasetFormat,
        byte_offset: Option<u64>,
        row: Option<usize>,
        column: Option<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            path,
            format: Some(format),
            location: ReadLocation {
                byte_offset,
                line: None,
                row,
                column,
            },
            message: message.into(),
        }
    }

    pub(crate) fn io(path: Option<PathBuf>, error: &std::io::Error) -> Self {
        Self::new(path, None, None, format!("I/O error: {error}"))
    }
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)?;
        let mut parts = Vec::new();
        if let Some(path) = &self.path {
            parts.push(format!("path {}", path.display()));
        }
        if let Some(format) = self.format {
            parts.push(format!("format {format:?}"));
        }
        if let Some(offset) = self.location.byte_offset {
            parts.push(format!("byte offset {offset}"));
        }
        if let Some(line) = self.location.line {
            parts.push(format!("line {line}"));
        }
        if let Some(row) = self.location.row {
            parts.push(format!("row {row}"));
        }
        if let Some(column) = &self.location.column {
            parts.push(format!("column {column:?}"));
        }
        if !parts.is_empty() {
            write!(f, " ({})", parts.join(", "))?;
        }
        Ok(())
    }
}

impl std::error::Error for ReadError {}
