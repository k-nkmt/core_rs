//! Categorized errors returned by plan evaluation.

use arrow_schema::DataType;
use std::fmt;

/// Which engine-managed resource pool a capacity error refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapacityResource {
    /// Working memory reserved while converting and evaluating a span.
    WorkingSet,
    /// Memory reserved for accumulated outcome buffers and slots.
    ResultSet,
}

/// Errors produced while preparing or evaluating a [`crate::Plan`].
///
/// Every variant maps to a distinct failure category so callers can
/// distinguish definition problems from runtime capacity problems.
#[derive(Debug, Clone, PartialEq)]
pub enum EvaluationError {
    /// A [`crate::Column::Name`] did not resolve to a field in the table.
    UnknownColumn {
        /// The unresolved column name.
        name: String,
    },
    /// The table schema contains more than one field with the same name.
    AmbiguousColumn {
        /// The duplicated column name.
        name: String,
    },
    /// The plan or input is structurally invalid (empty groups, empty
    /// chunk lists, length-one violations, mode mixing, ...).
    InvalidDefinition {
        /// Human-readable reason.
        reason: String,
    },
    /// An Arrow data type outside the supported comparison domains
    /// (UTF-8 string family or `Int64`) was declared.
    UnsupportedType {
        /// The offending declared data type.
        data_type: DataType,
    },
    /// Two operands do not share a comparison domain, or chunks inside
    /// one column declare different Arrow types.
    IncompatibleTypes {
        /// Human-readable reason.
        reason: String,
    },
    /// Row counts or standalone row domains do not line up.
    RowAlignment {
        /// Human-readable reason.
        reason: String,
    },
    /// Numeric input or intermediate arithmetic cannot produce a
    /// representable result.
    Arithmetic {
        /// Human-readable reason.
        reason: String,
    },
    /// A `Budget` limit would be exceeded by a reservation.
    CapacityExceeded {
        /// Which resource pool rejected the reservation.
        resource: CapacityResource,
        /// Bytes the reservation would have required.
        needed: usize,
        /// The configured limit for that pool.
        limit: usize,
    },
    /// The evaluation pipeline produced an outcome value that is not a
    /// valid `pass`/`fail`/`skip` tag, or produced a wrong row count.
    InvalidOutcome {
        /// Human-readable reason.
        reason: String,
    },
    /// An internal backend reported a failure.
    Backend {
        /// Human-readable reason.
        reason: String,
    },
    /// A dataset or table attribute required for evaluation — such as
    /// the domain used to expand a `--NAME` operand — was not provided.
    MissingAttribute {
        /// Human-readable reason.
        reason: String,
    },
    /// A rule references input data that was not provided — a missing
    /// Define-XML document, external dictionary, or a required file
    /// inside a provided dictionary.
    MissingReference {
        /// Human-readable reason.
        reason: String,
    },
    /// A reference input was provided but the lookup is ambiguous —
    /// several provided packages or same-named entries satisfy the
    /// selection, so no single resolution is truthful. Distinct from
    /// [`Self::MissingReference`]: the input exists, it just does not
    /// decide one answer.
    UnresolvedReference {
        /// Human-readable reason.
        reason: String,
    },
    /// A lookup inside a provided Define-XML document failed — the
    /// dataset, variable, or referenced codelist could not be
    /// resolved. Distinct from [`Self::MissingReference`]: the
    /// document itself was supplied, but the submitted data does not
    /// correspond to its declarations.
    DefineLookup(crate::operations::DefineLookupError),
}

impl fmt::Display for CapacityResource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CapacityResource::WorkingSet => write!(f, "working set"),
            CapacityResource::ResultSet => write!(f, "result set"),
        }
    }
}

impl fmt::Display for EvaluationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EvaluationError::UnknownColumn { name } => {
                write!(f, "unknown column: {name:?}")
            }
            EvaluationError::AmbiguousColumn { name } => {
                write!(f, "ambiguous column: {name:?}")
            }
            EvaluationError::InvalidDefinition { reason } => {
                write!(f, "invalid definition: {reason}")
            }
            EvaluationError::UnsupportedType { data_type } => {
                write!(f, "unsupported type: {data_type}")
            }
            EvaluationError::IncompatibleTypes { reason } => {
                write!(f, "incompatible types: {reason}")
            }
            EvaluationError::RowAlignment { reason } => {
                write!(f, "row alignment: {reason}")
            }
            EvaluationError::Arithmetic { reason } => {
                write!(f, "arithmetic error: {reason}")
            }
            EvaluationError::CapacityExceeded {
                resource,
                needed,
                limit,
            } => write!(
                f,
                "{resource} capacity exceeded: needed {needed} bytes, limit {limit} bytes"
            ),
            EvaluationError::InvalidOutcome { reason } => {
                write!(f, "invalid outcome: {reason}")
            }
            EvaluationError::Backend { reason } => {
                write!(f, "backend error: {reason}")
            }
            EvaluationError::MissingAttribute { reason } => {
                write!(f, "missing attribute: {reason}")
            }
            EvaluationError::MissingReference { reason } => {
                write!(f, "missing reference: {reason}")
            }
            EvaluationError::UnresolvedReference { reason } => {
                write!(f, "unresolved reference: {reason}")
            }
            EvaluationError::DefineLookup(error) => {
                write!(f, "define lookup: {error}")
            }
        }
    }
}

impl std::error::Error for EvaluationError {}
