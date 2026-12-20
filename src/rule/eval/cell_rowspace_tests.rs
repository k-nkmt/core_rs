use super::*;
use crate::check::engine::TableMetadata;
use crate::check::plan::{Column, Operand, Plan};
use crate::rule::{CheckOutcome, ExecutionStatus, record_report};
use arrow_array::{ArrayRef, BooleanArray, Scalar, StringArray};
use arrow_schema::{DataType, Field, Schema};
use std::sync::Arc;

fn scalar(text: &str) -> Operand {
    Operand::Scalar(Scalar::new(
        Arc::new(StringArray::from(vec![Some(text)])) as ArrayRef
    ))
}

fn source_schema(value_type: DataType) -> Arc<Schema> {
    Arc::new(Schema::new(vec![
        Field::new("A", value_type.clone(), true),
        Field::new("B", value_type, true),
    ]))
}

fn text_batch(rows: &[(&str, &str)], schema: &Arc<Schema>) -> RecordBatch {
    RecordBatch::try_new(
        Arc::clone(schema),
        vec![
            Arc::new(StringArray::from(
                rows.iter().map(|row| Some(row.0)).collect::<Vec<_>>(),
            )) as ArrayRef,
            Arc::new(StringArray::from(
                rows.iter().map(|row| Some(row.1)).collect::<Vec<_>>(),
            )) as ArrayRef,
        ],
    )
    .unwrap()
}

fn projected_schema(value_type: DataType) -> SchemaRef {
    Arc::new(Schema::new(vec![
        Field::new("variable_name", DataType::Utf8, false),
        Field::new("variable_value", value_type, true),
        Field::new("row_number", DataType::Int64, false),
    ]))
}

fn metadata(schema: &SchemaRef) -> TableMetadata {
    TableMetadata {
        name_to_index: schema
            .fields()
            .iter()
            .enumerate()
            .map(|(index, field)| (field.name().clone(), index))
            .collect(),
        field_types: schema
            .fields()
            .iter()
            .map(|field| field.data_type().clone())
            .collect(),
    }
}

fn lane(scan_slot: usize, fanout_ordinal: usize, field_index: usize, name: &str) -> ScanLane<'_> {
    ScanLane {
        scan_slot,
        fanout_ordinal,
        field_index,
        variable_name: name,
    }
}

fn project_unit(
    unit: &ScanUnit<'_>,
    batch: &RecordBatch,
    schema: &SchemaRef,
    _: Option<&mut WorkingPermit>,
    budget: &Budget,
) -> Result<(RecordBatch, WorkingPermit), EvaluationError> {
    crate::rule::metadata_check::cell::project_column(
        batch.column(unit.lane.field_index).clone(),
        unit.lane.variable_name,
        unit.global_base,
        unit.rows,
        schema,
        budget,
    )
}

fn failing_name_plan(name: &str) -> Plan {
    Plan::equal_to(Column::Name("variable_name".to_string()), scalar(name))
}

/// Two lanes repeat the same global base in each non-empty batch;
/// the empty middle batch still counts toward batch ordinals and
/// the later base. Findings return row-major with canonical lane
/// order for equal rows.
#[test]
fn scan_units_keep_batch_and_global_coordinates_across_empty_batches() {
    let source_schema = source_schema(DataType::Utf8);
    let batches = vec![
        text_batch(&[("a0", "b0"), ("a1", "b1")], &source_schema),
        text_batch(&[], &source_schema),
        text_batch(&[("a2", "b2")], &source_schema),
    ];
    let projected = projected_schema(DataType::Utf8);
    let projected_schemas = vec![projected.clone(), projected.clone()];
    let metadatas = vec![metadata(&projected), metadata(&projected)];
    let plans = vec![
        Plan::non_empty("variable_name"),
        Plan::non_empty("variable_name"),
    ];
    let budget = Budget::default();
    let mut evaluators = plans
        .iter()
        .zip(&metadatas)
        .map(|(plan, metadata)| {
            engine::TableEvaluator::new(plan, metadata, &budget)
                .map_err(EvaluationFailure::into_error)
                .unwrap()
        })
        .collect::<Vec<_>>();
    let output_names = vec!["variable_name".to_string()];
    let configs = vec![
        vec![ResolvedOutput::Column(0)],
        vec![ResolvedOutput::Column(0)],
    ];
    let lanes = [lane(0, 0, 0, "A"), lane(1, 0, 1, "B")];
    let mut collector =
        FindingCollector::new("DS", "message", &output_names, Vec::new(), None, &budget).unwrap();
    let mut calls = Vec::new();
    scan_cell_rowspace(
        &batches,
        || lanes.iter().copied(),
        &mut evaluators,
        &configs,
        &projected_schemas,
        &budget,
        &mut collector,
        |_, _, _| Ok(ScanUnitPreparation::ScanUnmasked),
        |unit, batch, schema, _, budget| {
            calls.push((
                unit.lane.scan_slot,
                unit.batch_ordinal,
                unit.global_base,
                unit.rows,
            ));
            project_unit(unit, batch, schema, None, budget)
        },
    )
    .unwrap();

    assert_eq!(
        calls,
        vec![(0, 0, 0, 2), (1, 0, 0, 2), (0, 2, 2, 1), (1, 2, 2, 1)]
    );
    let report = record_report(None, "DS", collector);
    let findings = report.record_findings();
    assert_eq!(findings.len(), 6);
    assert_eq!(
        findings
            .iter()
            .map(|finding| (
                finding.origin().batch_ordinal,
                finding.origin().row_in_batch,
                finding.origin().global_row,
                finding.variable_name().unwrap().to_string(),
            ))
            .collect::<Vec<_>>(),
        vec![
            (0, 0, 0, "A".to_string()),
            (0, 0, 0, "B".to_string()),
            (0, 1, 1, "A".to_string()),
            (0, 1, 1, "B".to_string()),
            (2, 0, 2, "A".to_string()),
            (2, 0, 2, "B".to_string()),
        ]
    );
}

/// A scan over only zero-row batches never invokes projection and
/// therefore keeps the empty-input skip rather than scanning a
/// synthetic row.
#[test]
fn zero_row_batches_do_not_scan() {
    let source_schema = source_schema(DataType::Utf8);
    let batches = vec![
        text_batch(&[], &source_schema),
        text_batch(&[], &source_schema),
    ];
    let projected = projected_schema(DataType::Utf8);
    let projected_schemas = vec![projected.clone()];
    let metadatas = vec![metadata(&projected)];
    let plans = vec![Plan::non_empty("variable_name")];
    let budget = Budget::default();
    let mut evaluators = vec![
        engine::TableEvaluator::new(&plans[0], &metadatas[0], &budget)
            .map_err(EvaluationFailure::into_error)
            .unwrap(),
    ];
    let output_names: Vec<String> = Vec::new();
    let configs = vec![Vec::new()];
    let lanes = [lane(0, 0, 0, "A")];
    let mut collector =
        FindingCollector::new("DS", "message", &output_names, Vec::new(), None, &budget).unwrap();
    let mut calls = 0usize;
    scan_cell_rowspace(
        &batches,
        || lanes.iter().copied(),
        &mut evaluators,
        &configs,
        &projected_schemas,
        &budget,
        &mut collector,
        |_, _, _| Ok(ScanUnitPreparation::ScanUnmasked),
        |unit, batch, schema, _, budget| {
            calls += 1;
            project_unit(unit, batch, schema, None, budget)
        },
    )
    .unwrap();
    assert_eq!(calls, 0);
    let report = record_report(None, "DS", collector);
    assert_eq!(report.outcome(), Some(CheckOutcome::Skip));
    assert_eq!(
        report.diagnostic().map(|diagnostic| diagnostic.code),
        Some("empty_input")
    );
    assert!(report.record_findings().is_empty());
}

/// Scan slots switch independently of canonical lane order. The
/// repeated fan-out lane keeps its position after stable row
/// ordering, and each lane uses its slot's schema, evaluator, and
/// output configuration.
#[test]
fn scan_slots_switch_and_same_rows_keep_canonical_lane_order() {
    let source_schema = source_schema(DataType::Utf8);
    let batches = vec![text_batch(&[("a", "b")], &source_schema)];
    let slot0_schema = projected_schema(DataType::Utf8);
    let slot1_schema = projected_schema(DataType::Utf8);
    let projected_schemas = vec![slot0_schema.clone(), slot1_schema.clone()];
    let metadatas = vec![metadata(&slot0_schema), metadata(&slot1_schema)];
    let plans = vec![failing_name_plan("A"), failing_name_plan("B")];
    let budget = Budget::default();
    let mut evaluators = plans
        .iter()
        .zip(&metadatas)
        .map(|(plan, metadata)| {
            engine::TableEvaluator::new(plan, metadata, &budget)
                .map_err(EvaluationFailure::into_error)
                .unwrap()
        })
        .collect::<Vec<_>>();
    let output_names = vec!["slot".to_string()];
    let configs = vec![
        vec![ResolvedOutput::Text(Some("slot0"))],
        vec![ResolvedOutput::Text(Some("slot1"))],
    ];
    let lanes = [lane(1, 0, 1, "B"), lane(0, 0, 0, "A"), lane(1, 1, 1, "B")];
    let mut collector =
        FindingCollector::new("DS", "message", &output_names, Vec::new(), None, &budget).unwrap();
    let mut calls = Vec::new();
    scan_cell_rowspace(
        &batches,
        || lanes.iter().copied(),
        &mut evaluators,
        &configs,
        &projected_schemas,
        &budget,
        &mut collector,
        |_, _, _| Ok(ScanUnitPreparation::ScanUnmasked),
        |unit, batch, schema, _, budget| {
            calls.push((
                unit.lane.scan_slot,
                unit.lane.fanout_ordinal,
                Arc::as_ptr(schema) as usize,
            ));
            project_unit(unit, batch, schema, None, budget)
        },
    )
    .unwrap();

    assert_eq!(
        calls,
        vec![
            (1, 0, Arc::as_ptr(&slot1_schema) as usize),
            (0, 0, Arc::as_ptr(&slot0_schema) as usize),
            (1, 1, Arc::as_ptr(&slot1_schema) as usize),
        ]
    );
    let report = record_report(None, "DS", collector);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(
        report
            .record_findings()
            .iter()
            .map(|finding| match finding.values()[0].value() {
                crate::OutputValue::Text(text) => text.as_str(),
                other => panic!("unexpected slot output: {other:?}"),
            })
            .collect::<Vec<_>>(),
        vec!["slot1", "slot0", "slot1"]
    );
}

/// The terminal unit decision is caller-owned: a skipped lane does
/// not project or evaluate at all, while the following lane still
/// scans in canonical order.
#[test]
fn skipped_units_do_not_project_or_evaluate() {
    let source_schema = source_schema(DataType::Utf8);
    let batches = vec![text_batch(&[("a", "b")], &source_schema)];
    let projected = projected_schema(DataType::Utf8);
    let projected_schemas = vec![projected.clone(), projected.clone()];
    let metadatas = vec![metadata(&projected), metadata(&projected)];
    let plans = vec![failing_name_plan("A"), failing_name_plan("B")];
    let budget = Budget::default();
    let mut evaluators = plans
        .iter()
        .zip(&metadatas)
        .map(|(plan, metadata)| {
            engine::TableEvaluator::new(plan, metadata, &budget)
                .map_err(EvaluationFailure::into_error)
                .unwrap()
        })
        .collect::<Vec<_>>();
    let output_names = vec!["slot".to_string()];
    let configs = vec![
        vec![ResolvedOutput::Text(Some("slot0"))],
        vec![ResolvedOutput::Text(Some("slot1"))],
    ];
    let lanes = [lane(0, 0, 0, "A"), lane(1, 0, 1, "B")];
    let mut collector =
        FindingCollector::new("DS", "message", &output_names, Vec::new(), None, &budget).unwrap();
    let mut projected = Vec::new();
    scan_cell_rowspace(
        &batches,
        || lanes.iter().copied(),
        &mut evaluators,
        &configs,
        &projected_schemas,
        &budget,
        &mut collector,
        |unit, _, _| {
            Ok(if unit.lane.scan_slot == 0 {
                ScanUnitPreparation::Skip
            } else {
                ScanUnitPreparation::ScanUnmasked
            })
        },
        |unit, batch, schema, _, budget| {
            projected.push(unit.lane.scan_slot);
            project_unit(unit, batch, schema, None, budget)
        },
    )
    .unwrap();

    assert_eq!(projected, vec![1]);
    let report = record_report(None, "DS", collector);
    assert_eq!(report.record_findings().len(), 1);
    assert_eq!(
        report.record_findings()[0].values()[0].value(),
        &crate::OutputValue::Text("slot1".to_string())
    );
}

/// An inapplicable row is rewritten before the collector. Even
/// though the evaluator fails the row and `variable_value` has a
/// type the cell collector cannot output, no finding allocation or
/// output typecheck occurs and the scan passes.
#[test]
fn inapplicable_rows_force_pass_before_collection() {
    let report = masked_row_report(RowApplicability::Inapplicable);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Pass));
    assert!(report.record_findings().is_empty());
}

fn masked_row_report(applicability: RowApplicability) -> crate::RuleReport {
    let schema = Arc::new(Schema::new(vec![Field::new("A", DataType::Boolean, true)]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![Arc::new(BooleanArray::from(vec![Some(true)])) as ArrayRef],
        )
        .unwrap(),
    ];
    let projected = projected_schema(DataType::Boolean);
    let projected_schemas = vec![projected.clone()];
    let metadatas = vec![metadata(&projected)];
    let plans = vec![failing_name_plan("A")];
    let budget = Budget::default();
    let mut evaluators = vec![
        engine::TableEvaluator::new(&plans[0], &metadatas[0], &budget)
            .map_err(EvaluationFailure::into_error)
            .unwrap(),
    ];
    let output_names = vec!["variable_value".to_string()];
    let configs = vec![vec![ResolvedOutput::Column(1)]];
    let lanes = [lane(0, 0, 0, "A")];
    let mut collector =
        FindingCollector::new("DS", "message", &output_names, Vec::new(), None, &budget).unwrap();
    scan_cell_rowspace(
        &batches,
        || lanes.iter().copied(),
        &mut evaluators,
        &configs,
        &projected_schemas,
        &budget,
        &mut collector,
        |_, _, budget| {
            let permit = budget.reserve_working(size_of::<RowApplicability>())?;
            Ok(ScanUnitPreparation::ScanMasked(ScanApplicability::new(
                vec![applicability],
                permit,
            )))
        },
        project_unit,
    )
    .unwrap();
    record_report(None, "DS", collector)
}

/// The row sort's scratch is working memory: exactly one finding
/// slot per finding is reserved before the merge buffer
/// allocates — one byte below rejects before any finding moves —
/// and the reservation is released when the sort completes.
#[test]
fn row_sort_scratch_is_reserved_exactly_and_released() {
    let schema = source_schema(DataType::Utf8);
    let batches = vec![text_batch(
        &[("a0", "b0"), ("a1", "b1"), ("a2", "b2")],
        &schema,
    )];
    let projected = projected_schema(DataType::Utf8);
    let projected_schemas = vec![projected.clone()];
    let metadatas = vec![metadata(&projected)];
    let plans = vec![failing_name_plan("A")];
    let scan_budget = Budget::default();
    let mut evaluators = vec![
        engine::TableEvaluator::new(&plans[0], &metadatas[0], &scan_budget)
            .map_err(EvaluationFailure::into_error)
            .unwrap(),
    ];
    let output_names = vec!["variable_name".to_string()];
    let configs = vec![vec![ResolvedOutput::Column(0)]];
    let lanes = [lane(0, 0, 0, "A")];
    let mut collector = FindingCollector::new(
        "DS",
        "message",
        &output_names,
        Vec::new(),
        None,
        &scan_budget,
    )
    .unwrap();
    scan_cell_rowspace(
        &batches,
        || lanes.iter().copied(),
        &mut evaluators,
        &configs,
        &projected_schemas,
        &scan_budget,
        &mut collector,
        |_, _, _| Ok(ScanUnitPreparation::ScanUnmasked),
        project_unit,
    )
    .unwrap();
    let mut findings = std::mem::take(&mut collector.findings);
    assert!(findings.len() > 1);
    let scratch = findings.len() * size_of::<RecordFinding>();

    let exact = Budget::new(Some(scratch), None);
    sort_findings_by_row(&mut findings, &exact).unwrap();
    assert_eq!(exact.usage().0, 0);

    let below = Budget::new(Some(scratch - 1), None);
    assert!(matches!(
        sort_findings_by_row(&mut findings, &below),
        Err(EvaluationError::CapacityExceeded { .. })
    ));
    assert_eq!(below.usage().0, 0);

    // Fewer than two findings are already ordered and reserve
    // nothing even under a zero working budget.
    let one = Budget::new(Some(0), None);
    sort_findings_by_row(&mut findings[..1], &one).unwrap();
}
