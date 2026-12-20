//! Shared helpers for public API integration tests.
#![allow(dead_code)]

use arrow_array::builder::{LargeListBuilder, LargeStringBuilder, ListBuilder, StringBuilder};
use arrow_array::{
    ArrayRef, Decimal128Array, Float32Array, Float64Array, Int64Array, LargeStringArray,
    RecordBatch, Scalar, StringArray,
};
use arrow_schema::{DataType, Field, Schema};
use core_rs::{
    CheckOutcome, Column, DatasetEntry, DatasetFinding, DefinePresenceReport, ExecutionStatus,
    GroupFinding, Operand, Outcome, Plan, RecordFinding, ReferenceData, RuleDiagnostic, RuleReport,
    StudyReport, SubmissionReport, VariableFinding, evaluate_rule_on_submission,
    evaluate_rule_on_submission_with_references,
};
use std::sync::Arc;

/// Owns a [`SubmissionReport`] and derefs to one selected dataset's
/// [`RuleReport`], keeping the batch alive for its reservations.
pub struct Selected {
    submission: SubmissionReport,
    index: usize,
}

impl std::ops::Deref for Selected {
    type Target = RuleReport;

    fn deref(&self) -> &Self::Target {
        &self.submission.reports()[self.index]
    }
}

/// Test-facing view of a one-entry evaluation. Valid submissions deref
/// to the selected per-entry [`RuleReport`]; definition-level rejects
/// have no per-entry report, so only `status` and `diagnostic` are
/// meaningful there.
pub enum TestReport {
    Selected(Selected),
    Batch(SubmissionReport),
}

impl std::ops::Deref for TestReport {
    type Target = RuleReport;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Selected(selected) => selected,
            Self::Batch(_) => panic!("a rejected definition has no per-entry report"),
        }
    }
}

impl TestReport {
    fn new(submission: SubmissionReport, id: &str) -> Self {
        if submission
            .reports()
            .iter()
            .any(|report| report.dataset_id() == id)
        {
            Self::Selected(select(submission, id))
        } else {
            Self::Batch(submission)
        }
    }

    pub fn status(&self) -> ExecutionStatus {
        match self {
            Self::Selected(selected) => selected.status(),
            Self::Batch(submission) => submission.status(),
        }
    }

    pub fn diagnostic(&self) -> Option<&RuleDiagnostic> {
        match self {
            Self::Selected(selected) => selected.diagnostic(),
            Self::Batch(submission) => submission.diagnostic(),
        }
    }

    pub fn rule_id(&self) -> Option<&str> {
        match self {
            Self::Selected(selected) => selected.rule_id(),
            Self::Batch(submission) => submission.rule_id(),
        }
    }

    pub fn outcome(&self) -> Option<CheckOutcome> {
        match self {
            Self::Selected(selected) => selected.outcome(),
            Self::Batch(_) => None,
        }
    }

    pub fn record_findings(&self) -> &[RecordFinding] {
        match self {
            Self::Selected(selected) => selected.record_findings(),
            Self::Batch(_) => &[],
        }
    }

    pub fn variable_findings(&self) -> &[VariableFinding] {
        match self {
            Self::Selected(selected) => selected.variable_findings(),
            Self::Batch(_) => &[],
        }
    }

    pub fn group_findings(&self) -> &[GroupFinding] {
        match self {
            Self::Selected(selected) => selected.group_findings(),
            Self::Batch(_) => &[],
        }
    }

    pub fn dataset_finding(&self) -> Option<&DatasetFinding> {
        match self {
            Self::Selected(selected) => selected.dataset_finding(),
            Self::Batch(_) => None,
        }
    }

    pub fn study(&self) -> Option<&StudyReport> {
        match self {
            Self::Selected(selected) => selected.submission.study(),
            Self::Batch(submission) => submission.study(),
        }
    }

    pub fn define_presence(&self) -> Option<&DefinePresenceReport> {
        match self {
            Self::Selected(selected) => selected.submission.define_presence(),
            Self::Batch(submission) => submission.define_presence(),
        }
    }
}

/// Selects `id`'s report out of a finished submission run.
pub fn select(submission: SubmissionReport, id: &str) -> Selected {
    let index = submission
        .reports()
        .iter()
        .position(|report| report.dataset_id() == id)
        .expect("a report for the selected dataset");
    Selected { submission, index }
}

/// Evaluates `yaml` against a one-entry submission and selects that
/// entry's report. The entry carries the same eager attributes the
/// former single-table test adapter supplied: optional domain/class
/// plus the first batch's schema for metadata rules.
pub fn evaluate_yaml_with_references<'a>(
    yaml: &str,
    id: &'a str,
    batches: &[RecordBatch],
    domain: impl Into<Option<&'a str>>,
    class: impl Into<Option<&'a str>>,
    references: &ReferenceData,
    budget: &core_rs::Budget,
) -> TestReport {
    let entry = DatasetEntry::new(id);
    let entry = match domain.into() {
        Some(domain) => entry.with_domain(domain),
        None => entry,
    };
    let entry = match class.into() {
        Some(class) => entry.with_class(class),
        None => entry,
    };
    let entry = match batches.first() {
        Some(batch) => entry.with_schema(batch.schema_ref().as_ref()),
        None => entry,
    };
    let submission =
        evaluate_rule_on_submission_with_references(yaml, &[entry], references, budget, |_| {
            Ok::<_, std::convert::Infallible>(Some(batches.to_vec()))
        })
        .unwrap_or_else(|never| match never {});
    TestReport::new(submission, id)
}

/// Evaluates `yaml` against one explicit entry whose schema is attached
/// by the caller when needed.
pub fn evaluate_yaml_entry_with_references<'a>(
    yaml: &str,
    entry: DatasetEntry<'a>,
    batches: &[RecordBatch],
    references: &ReferenceData,
    budget: &core_rs::Budget,
) -> TestReport {
    let id = entry.id().to_string();
    let submission =
        evaluate_rule_on_submission_with_references(yaml, &[entry], references, budget, |_| {
            Ok::<_, std::convert::Infallible>(Some(batches.to_vec()))
        })
        .unwrap_or_else(|never| match never {});
    TestReport::new(submission, &id)
}

/// Evaluates `yaml` against a one-entry submission without explicit
/// reference data.
pub fn evaluate_yaml<'a>(
    yaml: &str,
    id: &'a str,
    batches: &[RecordBatch],
    domain: impl Into<Option<&'a str>>,
    class: impl Into<Option<&'a str>>,
    budget: &core_rs::Budget,
) -> TestReport {
    evaluate_yaml_with_references(
        yaml,
        id,
        batches,
        domain,
        class,
        &ReferenceData::default(),
        budget,
    )
}

/// Evaluates `yaml` against a one-entry submission whose table is
/// supplied lazily. The returned report keeps the submission-level
/// shape: rejected definitions carry the batch diagnostic and no
/// per-entry reports.
pub fn evaluate_yaml_loader<'a, 'b, E>(
    yaml: &str,
    id: &'a str,
    domain: impl Into<Option<&'a str>>,
    class: impl Into<Option<&'a str>>,
    budget: &core_rs::Budget,
    load_batches: impl FnOnce() -> Result<&'b [RecordBatch], E>,
) -> Result<TestReport, E> {
    let entry = DatasetEntry::new(id);
    let entry = match domain.into() {
        Some(domain) => entry.with_domain(domain),
        None => entry,
    };
    let entry = match class.into() {
        Some(class) => entry.with_class(class),
        None => entry,
    };
    let mut load_batches = Some(load_batches);
    let submission = evaluate_rule_on_submission(yaml, &[entry], budget, move |requested| {
        debug_assert_eq!(requested, id);
        load_batches
            .take()
            .expect("the loader is called at most once")()
        .map(|batches| Some(batches.to_vec()))
    })?;
    Ok(TestReport::new(submission, id))
}

/// A `load_batches` closure that must never be called.
pub fn panic_batches() -> Result<&'static [RecordBatch], String> {
    panic!("the loader must not run on this path")
}

/// The Arrow type of a nullable string-list column.
pub fn string_list_data_type(large_list: bool, large_child: bool) -> DataType {
    let child_type = if large_child {
        DataType::LargeUtf8
    } else {
        DataType::Utf8
    };
    let child = Arc::new(Field::new("item", child_type, true));
    if large_list {
        DataType::LargeList(child)
    } else {
        DataType::List(child)
    }
}

/// Builds a string-list column, preserving outer nulls, empty lists,
/// empty string members, and null members.
pub fn string_list(
    rows: &[Option<Vec<Option<&str>>>],
    large_list: bool,
    large_child: bool,
) -> ArrayRef {
    macro_rules! build {
        ($builder:expr) => {{
            let mut builder = $builder;
            for row in rows {
                match row {
                    Some(values) => builder.append_value(values.iter().copied()),
                    None => builder.append_null(),
                }
            }
            Arc::new(builder.finish()) as ArrayRef
        }};
    }
    match (large_list, large_child) {
        (false, false) => build!(ListBuilder::new(StringBuilder::new())),
        (false, true) => build!(ListBuilder::new(LargeStringBuilder::new())),
        (true, false) => build!(LargeListBuilder::new(StringBuilder::new())),
        (true, true) => build!(LargeListBuilder::new(LargeStringBuilder::new())),
    }
}

pub fn utf8(values: &[Option<&str>]) -> ArrayRef {
    Arc::new(StringArray::from(values.to_vec()))
}

pub fn large_utf8(values: &[Option<&str>]) -> ArrayRef {
    Arc::new(LargeStringArray::from(values.to_vec()))
}

pub fn int64(values: &[Option<i64>]) -> ArrayRef {
    Arc::new(Int64Array::from(values.to_vec()))
}

pub fn float32(values: &[Option<f32>]) -> ArrayRef {
    Arc::new(Float32Array::from(values.to_vec()))
}

pub fn float64(values: &[Option<f64>]) -> ArrayRef {
    Arc::new(Float64Array::from(values.to_vec()))
}

pub fn decimal128(values: &[Option<i128>], precision: u8, scale: i8) -> ArrayRef {
    Arc::new(
        Decimal128Array::from(values.to_vec())
            .with_precision_and_scale(precision, scale)
            .expect("test decimal precision and scale must be valid"),
    )
}

/// A length-one string scalar operand (`None` produces a typed null).
pub fn scalar_utf8(value: Option<&str>) -> Operand {
    Operand::Scalar(Scalar::new(utf8(&[value])))
}

/// A length-one `LargeUtf8` scalar operand.
pub fn scalar_large_utf8(value: Option<&str>) -> Operand {
    Operand::Scalar(Scalar::new(large_utf8(&[value])))
}

/// A length-one `Int64` scalar operand (`None` produces a typed null).
pub fn scalar_int64(value: Option<i64>) -> Operand {
    Operand::Scalar(Scalar::new(int64(&[value])))
}

/// A length-one `Float32` scalar operand (`None` produces a typed null).
pub fn scalar_float32(value: Option<f32>) -> Operand {
    Operand::Scalar(Scalar::new(float32(&[value])))
}

/// A length-one `Float64` scalar operand (`None` produces a typed null).
pub fn scalar_float64(value: Option<f64>) -> Operand {
    Operand::Scalar(Scalar::new(float64(&[value])))
}

/// A length-one `Decimal128` scalar operand (`None` produces a typed null).
pub fn scalar_decimal128(value: Option<i128>, precision: u8, scale: i8) -> Operand {
    Operand::Scalar(Scalar::new(decimal128(&[value], precision, scale)))
}

/// Builds a schema from `(name, type, nullable)` triples.
pub fn schema(fields: &[(&str, DataType, bool)]) -> Arc<Schema> {
    Arc::new(Schema::new(
        fields
            .iter()
            .map(|(name, data_type, nullable)| Field::new(*name, data_type.clone(), *nullable))
            .collect::<Vec<_>>(),
    ))
}

/// Builds one record batch from named columns matching `schema`.
pub fn batch(schema: Arc<Schema>, columns: Vec<(&str, ArrayRef)>) -> RecordBatch {
    let arrays: Vec<ArrayRef> = columns.into_iter().map(|(_, array)| array).collect();
    RecordBatch::try_new(schema, arrays).expect("test batch must be valid")
}

/// Builds a table with a single batch.
pub fn table(schema: Arc<Schema>, columns: Vec<(&str, ArrayRef)>) -> Vec<RecordBatch> {
    vec![batch(schema, columns)]
}

/// Flattens all outcome chunks into one tag sequence.
pub fn tags(outcome: &Outcome) -> Vec<String> {
    outcome
        .chunks()
        .iter()
        .flat_map(|chunk| chunk.iter().map(|value| value.unwrap().to_string()))
        .collect()
}

/// Builds a named-column plan for `equal_to`.
pub fn eq_name(left: &str, right: &str) -> Plan {
    Plan::equal_to(
        Column::Name(left.to_string()),
        Operand::Column(Column::Name(right.to_string())),
    )
}
