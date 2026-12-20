//! Capacity accounting shared by evaluation and result ownership.
//!
//! A [`Budget`] tracks two byte pools: `working` for per-span conversion
//! and evaluation temporaries, and `result` for accumulated outcome
//! storage. Reservations are taken before the corresponding allocation
//! and released by RAII permits when the owner drops.

use crate::core::error::{CapacityResource, EvaluationError};
use std::sync::{Arc, Mutex};

/// Shared byte limits for working and result allocations.
///
/// `Budget::default()` (and `Budget::new(None, None)`) is unlimited.
/// Clones share limits and current reservations. Working reservations cover
/// engine-managed conversion and staging. Result reservations follow live
/// outcome buffers and rule findings. Allocator and process-wide peaks are
/// outside the guarantee.
#[derive(Clone)]
pub struct Budget {
    inner: Arc<BudgetInner>,
}

struct BudgetInner {
    working_limit: Option<usize>,
    result_limit: Option<usize>,
    usage: Mutex<Usage>,
}

#[derive(Default)]
struct Usage {
    working: usize,
    result: usize,
}

impl Budget {
    /// Creates a budget with optional byte limits for the working set
    /// and the accumulated result set.
    pub fn new(working_limit: Option<usize>, result_limit: Option<usize>) -> Self {
        Self {
            inner: Arc::new(BudgetInner {
                working_limit,
                result_limit,
                usage: Mutex::new(Usage::default()),
            }),
        }
    }

    /// Returns the currently reserved `(working, result)` bytes.
    pub fn usage(&self) -> (usize, usize) {
        let usage = self
            .inner
            .usage
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        (usage.working, usage.result)
    }

    pub(crate) fn reserve_working(&self, bytes: usize) -> Result<WorkingPermit, EvaluationError> {
        self.add(CapacityResource::WorkingSet, bytes)?;
        Ok(WorkingPermit {
            inner: self.inner.clone(),
            bytes,
        })
    }

    pub(crate) fn reserve_result(
        &self,
        bytes: usize,
    ) -> Result<Arc<ResultPermit>, EvaluationError> {
        Ok(Arc::new(self.reserve_result_owned(bytes)?))
    }

    /// Reserves result bytes as a non-shared guard for report
    /// collectors; combine with [`ResultPermit::grow`] for geometric
    /// capacity growth.
    pub(crate) fn reserve_result_owned(
        &self,
        bytes: usize,
    ) -> Result<ResultPermit, EvaluationError> {
        self.inner.add(CapacityResource::ResultSet, bytes)?;
        Ok(ResultPermit {
            inner: self.inner.clone(),
            bytes,
        })
    }

    fn add(&self, resource: CapacityResource, bytes: usize) -> Result<(), EvaluationError> {
        self.inner.add(resource, bytes)
    }
}

impl BudgetInner {
    fn add(&self, resource: CapacityResource, bytes: usize) -> Result<(), EvaluationError> {
        let mut usage = self.usage.lock().map_err(|_| EvaluationError::Backend {
            reason: "resource accounting lock poisoned".to_string(),
        })?;
        let (field, limit) = match resource {
            CapacityResource::WorkingSet => (&mut usage.working, self.working_limit),
            CapacityResource::ResultSet => (&mut usage.result, self.result_limit),
        };
        let needed = match field.checked_add(bytes) {
            Some(needed) => needed,
            None => {
                return Err(EvaluationError::CapacityExceeded {
                    resource,
                    needed: usize::MAX,
                    limit: limit.unwrap_or(usize::MAX),
                });
            }
        };
        if let Some(limit) = limit {
            if needed > limit {
                return Err(EvaluationError::CapacityExceeded {
                    resource,
                    needed,
                    limit,
                });
            }
        }
        *field = needed;
        Ok(())
    }
}

impl Default for Budget {
    fn default() -> Self {
        Self::new(None, None)
    }
}

/// RAII guard releasing a working-set reservation on drop.
pub(crate) struct WorkingPermit {
    inner: Arc<BudgetInner>,
    bytes: usize,
}

impl WorkingPermit {
    /// Extends this reservation by `additional` bytes, failing without
    /// changing usage when the limit would be exceeded.
    pub(crate) fn grow(&mut self, additional: usize) -> Result<(), EvaluationError> {
        self.inner.add(CapacityResource::WorkingSet, additional)?;
        self.bytes += additional;
        Ok(())
    }

    /// Moves `other`'s already-reserved bytes into this permit without
    /// changing total working usage. The source releases nothing on
    /// drop. This is ownership transfer, not an additional reservation:
    /// both permits must belong to the same budget.
    pub(crate) fn absorb(&mut self, mut other: WorkingPermit) {
        assert!(Arc::ptr_eq(&self.inner, &other.inner));
        self.bytes += other.bytes;
        other.bytes = 0;
    }
}

impl std::fmt::Debug for WorkingPermit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkingPermit")
            .field("bytes", &self.bytes)
            .finish()
    }
}

impl Drop for WorkingPermit {
    fn drop(&mut self) {
        release_working(&self.inner, self.bytes);
    }
}

/// RAII guard releasing a result-set reservation on drop. Shared through
/// `Arc` so Arrow buffer owners and `Outcome` slot storage can each hold
/// a reference; the reservation is released when the last holder drops.
pub(crate) struct ResultPermit {
    inner: Arc<BudgetInner>,
    bytes: usize,
}

impl ResultPermit {
    /// Transfers charges for retained data, releasing the expired allocation.
    pub(crate) fn absorb(&mut self, mut other: Self, expired: usize) {
        assert!(Arc::ptr_eq(&self.inner, &other.inner));
        assert!(expired <= other.bytes);
        self.bytes += other.bytes - expired;
        other.bytes = expired;
    }

    /// Extends this reservation by `additional` bytes, failing without
    /// changing usage when the limit would be exceeded.
    pub(crate) fn grow(&mut self, additional: usize) -> Result<(), EvaluationError> {
        self.inner.add(CapacityResource::ResultSet, additional)?;
        self.bytes += additional;
        Ok(())
    }
}

impl Drop for ResultPermit {
    fn drop(&mut self) {
        release_result(&self.inner, self.bytes);
    }
}

fn release_working(inner: &BudgetInner, bytes: usize) {
    if let Ok(mut usage) = inner.usage.lock() {
        usage.working = usage.working.saturating_sub(bytes);
    }
}

fn release_result(inner: &BudgetInner, bytes: usize) {
    if let Ok(mut usage) = inner.usage.lock() {
        usage.result = usage.result.saturating_sub(bytes);
    }
}

#[cfg(test)]
#[path = "budget_tests.rs"]
mod tests;
