//! Row provenance shared by evaluation components and rule findings.

/// The physical origin of a finding row: which batch it came from and
/// where it sits. `batch_ordinal` counts every supplied batch —
/// including empty ones, which never produce findings; `global_row`
/// counts rows across all batches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowOrigin {
    /// Zero-based ordinal of the source batch.
    pub batch_ordinal: usize,
    /// Zero-based row index inside the source batch.
    pub row_in_batch: usize,
    /// Zero-based row index across all batches in order.
    pub global_row: usize,
}
