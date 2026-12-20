//! Resource-limit and result-lifetime guarantees of the public API.

use crate::common::*;
use arrow_array::Array;
use arrow_schema::DataType;
use core_rs::{Budget, CapacityResource, Column, EvaluationError, Operand, Plan};

fn two_column_plan() -> Plan {
    Plan::equal_to(
        Column::Name("A".to_string()),
        Operand::Column(Column::Name("B".to_string())),
    )
}

fn direct_plan() -> Plan {
    Plan::equal_to(
        Column::Chunks(vec![utf8(&[Some("a"), Some("b")])]),
        Operand::Column(Column::Chunks(vec![utf8(&[Some("a"), Some("c")])])),
    )
}

fn table_with_rows(rows_a: usize, rows_b: usize) -> Vec<arrow_array::RecordBatch> {
    let schema = schema(&[("A", DataType::Utf8, true), ("B", DataType::Utf8, true)]);
    let make = |rows: usize| {
        batch(
            schema.clone(),
            vec![
                ("A", utf8(&vec![Some("x"); rows])),
                ("B", utf8(&vec![Some("y"); rows])),
            ],
        )
    };
    vec![make(rows_a), make(rows_b)]
}

#[test]
fn zero_working_limit_fails_and_releases_everything() {
    let plan = direct_plan();
    let budget = Budget::new(Some(0), None);
    let result = plan.collect(None, &budget);
    assert!(matches!(
        result,
        Err(EvaluationError::CapacityExceeded {
            resource: CapacityResource::WorkingSet,
            ..
        })
    ));
    assert_eq!(budget.usage(), (0, 0));
}

#[test]
fn zero_result_limit_fails_and_releases_everything() {
    let plan = direct_plan();
    let budget = Budget::new(None, Some(0));
    let result = plan.collect(None, &budget);
    assert!(matches!(
        result,
        Err(EvaluationError::CapacityExceeded {
            resource: CapacityResource::ResultSet,
            ..
        })
    ));
    assert_eq!(budget.usage(), (0, 0));
}

/// A limit that fits one batch's conversion but not two held at once
/// proves per-batch working reservations are released.
#[test]
fn working_reservation_is_released_between_batches() {
    let table = table_with_rows(100, 100);
    // Measure one span's working requirement from the rejection at a
    // zero limit.
    let zero = Budget::new(Some(0), None);
    let Err(EvaluationError::CapacityExceeded { needed, .. }) =
        two_column_plan().collect(Some(&table), &zero)
    else {
        panic!("a zero working limit must be rejected");
    };
    // Two equal spans fit the per-span limit only if the first
    // reservation is released before the second one is taken.
    let budget = Budget::new(Some(needed), None);
    let outcome = two_column_plan().collect(Some(&table), &budget).unwrap();
    let (working, result) = budget.usage();
    assert_eq!(working, 0, "working reservations must be released");
    assert!(result > 0, "published outcome keeps its reservation");
    drop(outcome);
    assert_eq!(budget.usage(), (0, 0));
}

/// A failed later span must release its own working and partial result
/// reservations while an earlier, still-live result keeps its baseline.
#[test]
fn working_failure_on_later_batch_restores_baseline() {
    // Measure the working requirement of a 10-row span.
    let zero = Budget::new(Some(0), None);
    let Err(EvaluationError::CapacityExceeded { needed, .. }) =
        two_column_plan().collect(Some(&table_with_rows(10, 0)), &zero)
    else {
        panic!("a zero working limit must be rejected");
    };
    // The limit admits a 10-row span but rejects the 200-row second
    // batch's working reservation.
    let budget = Budget::new(Some(needed), None);
    let _first = two_column_plan()
        .collect(Some(&table_with_rows(10, 0)), &budget)
        .unwrap();
    let baseline = budget.usage();
    assert!(baseline.1 > 0);

    let result = two_column_plan().collect(Some(&table_with_rows(10, 200)), &budget);
    assert!(matches!(
        result,
        Err(EvaluationError::CapacityExceeded {
            resource: CapacityResource::WorkingSet,
            ..
        })
    ));
    assert_eq!(budget.usage(), baseline);
}

/// Same baseline-preservation guarantee when the result pool rejects
/// the last span's reservation. Thresholds derive from the observed
/// usage of successful collects, not from internal estimates.
#[test]
fn result_failure_on_later_batch_restores_baseline() {
    // Public result usage for the pieces: one span and a two-span
    // collect on equal 10-row batches.
    let probe = Budget::default();
    let probe_live = two_column_plan()
        .collect(Some(&table_with_rows(10, 0)), &probe)
        .unwrap();
    let one_span = probe.usage().1;
    let probe_full = two_column_plan()
        .collect(Some(&table_with_rows(10, 10)), &probe)
        .unwrap();
    let two_span = probe.usage().1 - one_span;
    drop((probe_live, probe_full));

    // A live baseline plus one byte short of the full two-span
    // requirement: the last span's reservation must fail and unwind.
    let limit = one_span + two_span - 1;
    let budget = Budget::new(None, Some(limit));
    let _live = two_column_plan()
        .collect(Some(&table_with_rows(10, 0)), &budget)
        .unwrap();
    let baseline = budget.usage();
    assert_eq!(baseline.1, one_span);

    let result = two_column_plan().collect(Some(&table_with_rows(10, 10)), &budget);
    match result {
        Err(EvaluationError::CapacityExceeded {
            resource: CapacityResource::ResultSet,
            needed: reported,
            limit: reported_limit,
        }) => {
            assert_eq!(reported_limit, limit);
            assert_eq!(reported, baseline.1 + two_span);
        }
        Err(error) => panic!("expected result capacity error, got {error:?}"),
        Ok(_) => panic!("expected result capacity error, collect succeeded"),
    }
    assert_eq!(budget.usage(), baseline);

    // The same limit still admits a single-span collect.
    let _single = two_column_plan()
        .collect(Some(&table_with_rows(0, 10)), &budget)
        .unwrap();
}

/// Cloned and sliced Arrow views keep the result reservation alive
/// after the inputs and the `Outcome` are gone, until the last view is
/// dropped.
#[test]
fn cloned_and_sliced_views_pin_the_result_reservation() {
    let budget = Budget::default();
    let view = {
        let table = vec![batch(
            schema(&[("A", DataType::Utf8, true), ("B", DataType::Utf8, true)]),
            vec![
                ("A", utf8(&[Some("x"), Some("y"), Some("z"), Some("w")])),
                ("B", utf8(&[Some("x"), Some("a"), Some("z"), Some("b")])),
            ],
        )];
        let outcome = two_column_plan().collect(Some(&table), &budget).unwrap();
        let chunk = outcome.chunks()[0].clone();
        let view = chunk.slice(1, 3);
        drop(outcome);
        drop(chunk);
        // Only the sliced view survives; the buffers' reservation must
        // still be held.
        let (working, result) = budget.usage();
        assert_eq!(working, 0);
        assert!(result > 0);
        view
    };
    // The input table is gone; the view still reads its rows.
    assert_eq!(
        view.iter().collect::<Vec<_>>(),
        [Some("pass"), Some("fail"), Some("pass")]
    );

    // A raw ArrayData view also pins the reservation.
    let data = view.to_data();
    drop(view);
    let (working, result) = budget.usage();
    assert_eq!(working, 0);
    assert!(result > 0);
    drop(data);
    assert_eq!(budget.usage(), (0, 0));
}

/// An empty outcome still pins a non-zero reservation through its
/// offsets buffer until dropped.
#[test]
fn empty_outcome_pins_its_reservation() {
    let budget = Budget::default();
    let empty_table = vec![arrow_array::RecordBatch::new_empty(schema(&[
        ("A", DataType::Utf8, true),
        ("B", DataType::Utf8, true),
    ]))];
    let outcome = two_column_plan()
        .collect(Some(&empty_table), &budget)
        .unwrap();
    assert_eq!(outcome.chunks().len(), 1);
    assert_eq!(outcome.chunks()[0].len(), 0);
    let (_, result) = budget.usage();
    assert!(result > 0);
    drop(outcome);
    assert_eq!(budget.usage(), (0, 0));
}
