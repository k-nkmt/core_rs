//! The unified typed-rule evaluation pipeline driver: operations
//! evaluation, whole-tree binding, row projection, scan, and
//! sensitivity reporting for one target dataset.

use crate::check::engine::validate_table;
use crate::core::budget::{Budget, WorkingPermit};
use crate::core::error::EvaluationError;
use crate::rule::eval::binding::{
    BoundCheck, CheckBindError, TableOutcomeColumns, bind_check, bind_check_with_absent_empty,
    bind_check_with_table_outcomes, bind_metadata_collection_check, bind_physical_check,
    bind_variable_metadata_check,
};
use crate::rule::eval::diagnostics::{check_bind_failure, failure_diagnostic};
use crate::rule::eval::operations::{
    EvaluatedOperation, OperationFailure, OperationInputContext, OperationResults,
    evaluate_operations, evaluate_operations_for_row_scan, evaluate_operations_with_context,
};
use crate::rule::ir::{
    ComparisonLeaf, ComparisonOperand, Grain, MembershipValues, NameRef, OperationKind,
    RuleTypeKind, Sensitivity, Signature, TableSource, TypedCheck, TypedOperation, TypedRule,
    ValueType, cell_variable_group_value_leaf_admitted, typed_check_column_names,
    variable_name_keyed_integer,
};
use crate::rule::{
    FindingCollector, ResolvedOutput, RuleReport, clone_scalar_output, engine_diagnostic,
    is_record_numeric_output, record_report, scalar_payload_bytes, status_of,
};
use crate::{CheckOutcome, ExecutionStatus, RuleDiagnostic};
use arrow_array::{ArrayRef, Int64Array, LargeStringArray, RecordBatch, StringArray};
use arrow_buffer::Buffer;
use arrow_schema::DataType;
use std::collections::{HashMap, HashSet};
use std::mem::size_of;
use std::sync::Arc;

mod cell;
mod dispatch;
mod domain_presence;
mod domains;
mod global_lengths;
mod matched;
mod metadata;
mod outputs;
mod record;
mod study;
use cell::*;
use dispatch::*;
use domain_presence::*;
use global_lengths::*;
use matched::*;
use metadata::*;
use outputs::*;
use record::*;
use study::*;

pub(crate) use dispatch::evaluate_target;
pub(crate) use domains::evaluate_with_domains;
pub(crate) use study::study_presence_condition;

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
