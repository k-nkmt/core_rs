//! Evaluation outcome storage and result-buffer ownership.

use crate::core::budget::ResultPermit;
use crate::core::error::EvaluationError;
use arrow_array::StringArray;
use arrow_buffer::{Buffer, OffsetBuffer, ScalarBuffer};
use std::ptr::NonNull;
use std::sync::Arc;

/// Typed per-row judgment used inside the evaluation pipeline.
///
/// Evaluation leaves and boolean composition carry these typed values
/// directly. Only the public outcome boundary converts them into
/// `pass`/`fail`/`skip` tag bytes; pipeline-supplied `Int64` outcome
/// columns decode through [`TryFrom`] and reject null or unknown codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum RowOutcome {
    Pass = 0,
    Fail = 1,
    Skip = 2,
}

impl RowOutcome {
    /// The `Int64` code used at pipeline-supplied outcome-column boundaries.
    pub(crate) fn code(self) -> i64 {
        self as i64
    }

    /// The public tag bytes written into the outcome array.
    pub(crate) fn as_bytes(self) -> &'static [u8] {
        match self {
            RowOutcome::Pass => b"pass",
            RowOutcome::Fail => b"fail",
            RowOutcome::Skip => b"skip",
        }
    }
}

impl TryFrom<Option<i64>> for RowOutcome {
    type Error = EvaluationError;

    /// Decodes one pipeline value. Null and unknown codes mean the
    /// pipeline produced an undefined outcome, which is an error
    /// rather than a row result.
    fn try_from(value: Option<i64>) -> Result<Self, EvaluationError> {
        match value {
            Some(code) if code == RowOutcome::Pass.code() => Ok(RowOutcome::Pass),
            Some(code) if code == RowOutcome::Fail.code() => Ok(RowOutcome::Fail),
            Some(code) if code == RowOutcome::Skip.code() => Ok(RowOutcome::Skip),
            other => Err(EvaluationError::InvalidOutcome {
                reason: format!("outcome column contained invalid code {other:?}"),
            }),
        }
    }
}

/// Row-level evaluation results.
///
/// `chunks` holds one `Utf8` [`StringArray`] per evaluated span (or a
/// single empty array for empty input). Concatenating the chunks in
/// order reproduces the logical row order of the input. Each value is
/// one of `"pass"`, `"fail"`, or `"skip"`.
///
/// The underlying Arrow buffers own their result-capacity reservation:
/// cloning or slicing the arrays keeps the reservation alive until the
/// last view of those buffers is dropped.
pub struct Outcome {
    chunks: Vec<StringArray>,
    _slot_permit: Arc<ResultPermit>,
}

impl Outcome {
    pub(crate) fn new(chunks: Vec<StringArray>, slot_permit: Arc<ResultPermit>) -> Self {
        Self {
            chunks,
            _slot_permit: slot_permit,
        }
    }

    /// Returns the outcome chunks in logical row order.
    pub fn chunks(&self) -> &[StringArray] {
        &self.chunks
    }
}

/// Buffer owner tying an Arrow buffer's lifetime to a result permit.
/// The fields are never read; they exist so dropping the owner releases
/// the buffer allocation and the result reservation together.
#[allow(dead_code)]
struct ResultBufferOwner {
    buffer: Buffer,
    permit: Arc<ResultPermit>,
}

/// Re-wraps `buffer` so its allocation keeps `permit` alive.
///
/// Empty buffers carry no bytes and need no reservation, so they are
/// returned unchanged. `ResultBufferOwner` is `Send + Sync +
/// RefUnwindSafe`, so it satisfies `arrow_buffer::Allocation` via the
/// blanket impl.
pub(crate) fn permit_owned_buffer(buffer: Buffer, permit: &Arc<ResultPermit>) -> Buffer {
    if buffer.is_empty() {
        return buffer;
    }
    let ptr = NonNull::new(buffer.as_ptr() as *mut u8).expect("non-empty buffer has a pointer");
    let len = buffer.len();
    let owner = Arc::new(ResultBufferOwner {
        buffer,
        permit: permit.clone(),
    });
    // SAFETY: `ptr..ptr+len` is the visible region of `buffer`, which the
    // owner keeps alive for as long as the returned allocation lives.
    unsafe { Buffer::from_custom_allocation(ptr, len, owner) }
}

/// Builds a non-null `Utf8` [`StringArray`] from typed row outcomes.
///
/// Exactly `rows` outcomes are consumed and mapped to their public tag
/// bytes. They are written directly into the pre-reserved,
/// exact-capacity offset and value buffers — a decode error, a tag
/// count that does not match `rows`, or an undefined outcome produces
/// [`EvaluationError::InvalidOutcome`] before any buffer is published.
/// Each non-empty buffer holds a reference to `permit`, so clones and
/// slices of the array keep the reservation until the last view drops.
pub(crate) fn build_string_array(
    rows: usize,
    tags: impl Iterator<Item = Result<RowOutcome, EvaluationError>>,
    permit: &Arc<ResultPermit>,
) -> Result<StringArray, EvaluationError> {
    let mut offsets: Vec<i32> = Vec::with_capacity(rows + 1);
    let mut text: Vec<u8> = Vec::with_capacity(rows * 4);
    offsets.push(0);
    let mut seen = 0usize;
    for tag in tags {
        if seen >= rows {
            return Err(EvaluationError::InvalidOutcome {
                reason: format!("outcome column has more than {rows} rows"),
            });
        }
        text.extend_from_slice(tag?.as_bytes());
        offsets.push(text.len() as i32);
        seen += 1;
    }
    if seen != rows {
        return Err(EvaluationError::InvalidOutcome {
            reason: format!("outcome column has {seen} rows, expected {rows}"),
        });
    }
    let offsets_owned = permit_owned_buffer(Buffer::from_vec(offsets), permit);
    let text_owned = permit_owned_buffer(Buffer::from_vec(text), permit);
    Ok(StringArray::new(
        OffsetBuffer::new(ScalarBuffer::new(offsets_owned, 0, rows + 1)),
        text_owned,
        None,
    ))
}
