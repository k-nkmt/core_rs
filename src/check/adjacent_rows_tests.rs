use crate::check::adjacent_rows::{AdjacentRows, BoundAdjacentRows};
use crate::check::engine::validate_table;
use crate::core::budget::Budget;
use crate::core::error::{CapacityResource, EvaluationError};
use crate::core::outcome::RowOutcome::{self, Fail, Pass};
use arrow_array::{
    ArrayRef, BooleanArray, Float64Array, Int64Array, LargeStringArray, RecordBatch, StringArray,
};
use arrow_schema::{DataType, Field, Schema};
use std::mem::size_of;
use std::sync::Arc;

fn batch(columns: Vec<(&str, ArrayRef)>) -> RecordBatch {
    let (fields, arrays): (Vec<Field>, Vec<ArrayRef>) = columns
        .into_iter()
        .map(|(name, array)| (Field::new(name, array.data_type().clone(), true), array))
        .unzip();
    RecordBatch::try_new(Arc::new(Schema::new(fields)), arrays).unwrap()
}

fn utf8(values: &[Option<&str>]) -> ArrayRef {
    Arc::new(StringArray::from(values.to_vec()))
}

fn large_utf8(values: &[Option<&str>]) -> ArrayRef {
    Arc::new(LargeStringArray::from(values.to_vec()))
}

fn int64(values: &[Option<i64>]) -> ArrayRef {
    Arc::new(Int64Array::from(values.to_vec()))
}

fn float64(values: &[Option<f64>]) -> ArrayRef {
    Arc::new(Float64Array::from(values.to_vec()))
}

fn bind(adjacent: AdjacentRows<&'_ str>, batches: &[RecordBatch]) -> BoundAdjacentRows {
    let table = validate_table(batches).unwrap();
    adjacent
        .bind(&table.name_to_index, &table.field_types)
        .unwrap()
}

fn outcomes(adjacent: AdjacentRows<&'_ str>, batches: &[RecordBatch]) -> Vec<RowOutcome> {
    bind(adjacent, batches)
        .evaluate(batches, &Budget::default())
        .unwrap()
        .as_slice()
        .to_vec()
}

fn se_batch(
    usubjid: &[Option<&str>],
    sestdtc: &[Option<&str>],
    seendtc: &[Option<&str>],
) -> RecordBatch {
    batch(vec![
        ("USUBJID", utf8(usubjid)),
        ("SESTDTC", large_utf8(sestdtc)),
        ("SEENDTC", utf8(seendtc)),
    ])
}

fn se_batches() -> Vec<RecordBatch> {
    vec![
        se_batch(
            &[Some("A"), Some("B"), Some("A"), Some("C")],
            &[
                Some("2012-11-30"),
                Some("2013-01-01"),
                Some("2012-11-23"),
                Some("2012-01-01"),
            ],
            &[None, Some("2013-01-02"), Some("2012-11-29"), Some("")],
        ),
        se_batch(&[], &[], &[]),
        se_batch(
            &[Some("B"), Some("D"), Some("D"), Some("E"), Some("E")],
            &[
                Some("2012-12-31"),
                None,
                Some("2014-01-01"),
                Some("2015-01-01"),
                Some("2015-01-01"),
            ],
            &[Some(""), None, Some("2014-01-01"), None, Some("2015-01-01")],
        ),
    ]
}

fn se_next_corresponding<'a>() -> AdjacentRows<&'a str> {
    AdjacentRows::NextCorrespondingRecord {
        name: "SEENDTC",
        value: "SESTDTC",
        within: "USUBJID",
        ordering: "SESTDTC",
        negated: true,
    }
}

#[test]
fn next_corresponding_flags_spec_rows_across_batches() {
    let result = outcomes(se_next_corresponding(), &se_batches());
    assert_eq!(
        result,
        [Pass, Pass, Fail, Pass, Fail, Pass, Fail, Fail, Pass]
    );
}

#[test]
fn empty_within_flags_spec_rows_across_batches() {
    let result = outcomes(
        AdjacentRows::EmptyWithinExceptLastRow {
            name: "SEENDTC",
            value: "USUBJID",
            ordering: Some("SESTDTC"),
            negated: false,
        },
        &se_batches(),
    );
    assert_eq!(
        result,
        [Pass, Pass, Pass, Pass, Fail, Pass, Pass, Fail, Pass]
    );
}

#[test]
fn empty_within_without_ordering_uses_input_positions() {
    let result = outcomes(
        AdjacentRows::EmptyWithinExceptLastRow {
            name: "SEENDTC",
            value: "USUBJID",
            ordering: None,
            negated: false,
        },
        &se_batches(),
    );
    assert_eq!(
        result,
        [Fail, Pass, Pass, Pass, Pass, Fail, Pass, Fail, Pass]
    );
}

#[test]
fn next_corresponding_edge_cases() {
    let rows: &[(Option<&str>, Option<&str>, Option<&str>, Option<&str>)] = &[
        (Some("x"), Some("2012-12-01"), Some(" "), Some("m")),
        (Some("x"), Some("2012-11-30"), Some(""), Some("r1")),
        (Some("x"), Some("2012-11-31"), Some(""), Some("")),
        (Some(""), Some("k"), Some("a"), Some("b")),
        (None, Some("k"), Some("p"), Some("r")),
        (None, Some("a"), Some("q"), Some("p")),
        (Some("w"), Some("a"), None, Some("s")),
        (Some("w"), Some("b"), None, None),
        (Some("y"), Some("a"), None, Some("u")),
        (Some("z"), Some("a"), Some(" "), Some("v9")),
        (Some("z"), Some("b"), Some(" "), Some(" ")),
        (Some("z"), Some("c"), Some("v"), Some("  ")),
    ];
    let batches = vec![batch(vec![
        ("G", utf8(&rows.iter().map(|row| row.0).collect::<Vec<_>>())),
        ("O", utf8(&rows.iter().map(|row| row.1).collect::<Vec<_>>())),
        ("N", utf8(&rows.iter().map(|row| row.2).collect::<Vec<_>>())),
        ("V", utf8(&rows.iter().map(|row| row.3).collect::<Vec<_>>())),
    ])];
    let result = outcomes(
        AdjacentRows::NextCorrespondingRecord {
            name: "N",
            value: "V",
            within: "G",
            ordering: "O",
            negated: true,
        },
        &batches,
    );
    assert_eq!(
        result,
        [
            Pass, Pass, Fail, Pass, Pass, Fail, Fail, Pass, Pass, Pass, Fail, Pass
        ]
    );
}

#[test]
fn empty_within_edge_cases() {
    let rows: &[(Option<&str>, Option<&str>, Option<&str>)] = &[
        (Some("a"), Some("1"), Some("")),
        (Some("a"), Some("2"), None),
        (None, Some("1"), Some("")),
        (None, Some("2"), Some("x")),
        (Some(""), Some("1"), Some("")),
        (Some("b"), Some("1"), Some(" ")),
        (Some("b"), Some("2"), Some("y")),
    ];
    let batches = vec![batch(vec![
        ("G", utf8(&rows.iter().map(|row| row.0).collect::<Vec<_>>())),
        ("O", utf8(&rows.iter().map(|row| row.1).collect::<Vec<_>>())),
        ("N", utf8(&rows.iter().map(|row| row.2).collect::<Vec<_>>())),
    ])];
    let result = outcomes(
        AdjacentRows::EmptyWithinExceptLastRow {
            name: "N",
            value: "G",
            ordering: Some("O"),
            negated: false,
        },
        &batches,
    );
    assert_eq!(result, [Fail, Pass, Fail, Pass, Pass, Pass, Pass]);
}

#[test]
fn next_corresponding_float_domains() {
    let rows: &[(Option<f64>, Option<f64>, Option<f64>, Option<f64>)] = &[
        (Some(1.0), Some(10.0), Some(5.0), Some(7.0)),
        (Some(1.0), Some(2.0), Some(7.0), Some(9.0)),
        (Some(1.0), None, Some(1.0), Some(9.0)),
        (Some(-0.0), Some(-0.0), Some(-0.0), Some(4.0)),
        (Some(0.0), Some(2.0), Some(3.0), Some(0.0)),
        (Some(0.0), Some(0.0), Some(4.0), Some(0.0)),
        (Some(f64::NAN), Some(1.0), Some(7.0), Some(1.0)),
        (None, Some(2.0), Some(8.0), Some(8.0)),
        (Some(3.0), Some(f64::NAN), Some(2.0), Some(5.0)),
        (Some(3.0), Some(1.0), Some(f64::NAN), Some(5.0)),
        (Some(4.0), Some(1.0), Some(0.0), Some(0.0)),
        (Some(5.0), Some(1.0), Some(1.0), Some(2.0)),
        (Some(5.0), Some(2.0), Some(9.0), Some(f64::NAN)),
    ];
    let batches = vec![batch(vec![
        (
            "G",
            float64(&rows.iter().map(|row| row.0).collect::<Vec<_>>()),
        ),
        (
            "O",
            float64(&rows.iter().map(|row| row.1).collect::<Vec<_>>()),
        ),
        (
            "N",
            float64(&rows.iter().map(|row| row.2).collect::<Vec<_>>()),
        ),
        (
            "V",
            float64(&rows.iter().map(|row| row.3).collect::<Vec<_>>()),
        ),
    ])];
    let result = outcomes(
        AdjacentRows::NextCorrespondingRecord {
            name: "N",
            value: "V",
            within: "G",
            ordering: "O",
            negated: true,
        },
        &batches,
    );
    assert_eq!(
        result,
        [
            Fail, Pass, Pass, Pass, Pass, Fail, Fail, Pass, Pass, Fail, Pass, Fail, Pass
        ]
    );
}

#[test]
fn next_corresponding_int64_orders_numerically() {
    let batches = vec![batch(vec![
        ("G", int64(&[Some(1), Some(1)])),
        ("O", int64(&[Some(10), Some(2)])),
        ("N", int64(&[Some(3), Some(5)])),
        ("V", int64(&[Some(9), Some(3)])),
    ])];
    let result = outcomes(
        AdjacentRows::NextCorrespondingRecord {
            name: "N",
            value: "V",
            within: "G",
            ordering: "O",
            negated: true,
        },
        &batches,
    );
    assert_eq!(result, [Pass, Fail]);
}

#[test]
fn empty_within_accepts_mixed_domains_and_numeric_zero_is_present() {
    let batches = vec![batch(vec![
        ("G", int64(&[Some(1), Some(1), Some(1), Some(2)])),
        ("O", int64(&[Some(1), Some(2), Some(3), Some(1)])),
        ("N", float64(&[Some(0.0), Some(f64::NAN), Some(-0.0), None])),
    ])];
    let result = outcomes(
        AdjacentRows::EmptyWithinExceptLastRow {
            name: "N",
            value: "G",
            ordering: Some("O"),
            negated: false,
        },
        &batches,
    );
    assert_eq!(result, [Pass, Fail, Pass, Pass]);
}

#[test]
fn bind_errors_fire_on_typed_zero_row_tables() {
    let batches = vec![se_batch(&[], &[], &[])];
    let table = validate_table(&batches).unwrap();
    let error = AdjacentRows::NextCorrespondingRecord {
        name: "SEENDTC",
        value: "SESTDTC",
        within: "OTHER",
        ordering: "SESTDTC",
        negated: true,
    }
    .bind(&table.name_to_index, &table.field_types)
    .unwrap_err();
    assert!(matches!(
        error,
        EvaluationError::UnknownColumn { ref name } if name == "OTHER"
    ));
    let error = AdjacentRows::NextCorrespondingRecord {
        name: "SEENDTC",
        value: "SESTDTC",
        within: "USUBJID",
        ordering: "OTHER",
        negated: true,
    }
    .bind(&table.name_to_index, &table.field_types)
    .unwrap_err();
    assert!(matches!(
        error,
        EvaluationError::UnknownColumn { ref name } if name == "OTHER"
    ));
    let error = AdjacentRows::EmptyWithinExceptLastRow {
        name: "SEENDTC",
        value: "OTHER",
        ordering: None,
        negated: false,
    }
    .bind(&table.name_to_index, &table.field_types)
    .unwrap_err();
    assert!(matches!(
        error,
        EvaluationError::UnknownColumn { ref name } if name == "OTHER"
    ));
}

#[test]
fn unsupported_column_type_fails_at_zero_rows() {
    let batches = vec![batch(vec![
        ("G", utf8(&[])),
        ("O", utf8(&[])),
        ("N", utf8(&[])),
        (
            "V",
            Arc::new(BooleanArray::from(Vec::<Option<bool>>::new())) as ArrayRef,
        ),
    ])];
    let table = validate_table(&batches).unwrap();
    let error = AdjacentRows::NextCorrespondingRecord {
        name: "N",
        value: "V",
        within: "G",
        ordering: "O",
        negated: true,
    }
    .bind(&table.name_to_index, &table.field_types)
    .unwrap_err();
    assert!(matches!(
        error,
        EvaluationError::UnsupportedType {
            data_type: DataType::Boolean
        }
    ));
    let error = AdjacentRows::EmptyWithinExceptLastRow {
        name: "N",
        value: "V",
        ordering: None,
        negated: false,
    }
    .bind(&table.name_to_index, &table.field_types)
    .unwrap_err();
    assert!(matches!(
        error,
        EvaluationError::UnsupportedType {
            data_type: DataType::Boolean
        }
    ));
}

#[test]
fn int64_and_float64_are_incompatible_at_zero_rows() {
    let batches = vec![batch(vec![
        ("G", utf8(&[])),
        ("O", utf8(&[])),
        ("N", int64(&[])),
        ("V", float64(&[])),
    ])];
    let table = validate_table(&batches).unwrap();
    let error = AdjacentRows::NextCorrespondingRecord {
        name: "N",
        value: "V",
        within: "G",
        ordering: "O",
        negated: true,
    }
    .bind(&table.name_to_index, &table.field_types)
    .unwrap_err();
    assert!(matches!(error, EvaluationError::IncompatibleTypes { .. }));
}

#[test]
fn valid_empty_table_returns_empty_with_zero_budget() {
    let batches = vec![se_batch(&[], &[], &[]), se_batch(&[], &[], &[])];
    let bound = bind(se_next_corresponding(), &batches);
    let result = bound
        .evaluate(&batches, &Budget::new(Some(0), Some(0)))
        .unwrap();
    assert!(result.as_slice().is_empty());
    assert_eq!(result.batch(0), Some(&[][..]));
    assert_eq!(result.batch(1), Some(&[][..]));
    assert_eq!(result.batch(2), None);
    assert_eq!(result.batch(usize::MAX), None);
}

#[test]
fn working_budget_rejects_records_then_outcomes() {
    let batches = se_batches();
    let bound = bind(se_next_corresponding(), &batches);

    let zero = Budget::new(Some(0), None);
    let error = bound.evaluate(&batches, &zero).unwrap_err();
    let EvaluationError::CapacityExceeded {
        resource,
        needed,
        limit,
    } = error
    else {
        panic!("expected CapacityExceeded, got {error:?}")
    };
    assert_eq!((resource, limit), (CapacityResource::WorkingSet, 0));
    assert_eq!(zero.usage(), (0, 0));

    let partial = Budget::new(Some(needed), None);
    let error = bound.evaluate(&batches, &partial).unwrap_err();
    let EvaluationError::CapacityExceeded {
        resource,
        needed: second_needed,
        limit,
    } = error
    else {
        panic!("expected CapacityExceeded, got {error:?}")
    };
    assert_eq!(resource, CapacityResource::WorkingSet);
    assert_eq!(limit, needed);
    assert!(second_needed > limit);
    assert_eq!(partial.usage(), (0, 0));
}

#[test]
fn outcome_reservation_lives_with_the_result() {
    let batches = se_batches();
    let budget = Budget::default();
    let bound = bind(se_next_corresponding(), &batches);
    let result = bound.evaluate(&batches, &budget).unwrap();
    assert_eq!(
        budget.usage(),
        (9 * size_of::<RowOutcome>() + 4 * size_of::<usize>(), 0)
    );
    assert_eq!(result.as_slice().len(), 9);
    drop(result);
    assert_eq!(budget.usage(), (0, 0));
}

#[test]
fn offset_slots_are_reserved_before_allocation() {
    let mut batches = vec![se_batch(&[], &[], &[]); 100];
    batches.push(se_batch(
        &[Some("A"), Some("A")],
        &[Some("1"), Some("2")],
        &[Some("x"), None],
    ));
    let bound = bind(se_next_corresponding(), &batches);

    let zero = Budget::new(Some(0), None);
    let error = bound.evaluate(&batches, &zero).unwrap_err();
    let EvaluationError::CapacityExceeded {
        needed: record_bytes,
        ..
    } = error
    else {
        panic!("expected CapacityExceeded, got {error:?}")
    };

    let outcome_bytes = 2 * size_of::<RowOutcome>();
    let without_offsets = Budget::new(Some(record_bytes + outcome_bytes), None);
    let error = bound.evaluate(&batches, &without_offsets).unwrap_err();
    let EvaluationError::CapacityExceeded {
        resource,
        needed,
        limit,
    } = error
    else {
        panic!("expected CapacityExceeded, got {error:?}")
    };
    assert_eq!(
        (resource, limit),
        (CapacityResource::WorkingSet, record_bytes + outcome_bytes)
    );
    assert!(needed > limit);
    assert_eq!(without_offsets.usage(), (0, 0));

    let report = bound.evaluate(&batches, &Budget::default()).unwrap();
    assert_eq!(report.batch(100), Some(&[Fail, Pass][..]));
    assert_eq!(report.batch(0), Some(&[][..]));
    assert_eq!(report.batch(99), Some(&[][..]));
    assert_eq!(report.batch(101), None);
}

impl super::AdjacentOutcomes {
    pub(crate) fn as_slice(&self) -> &[RowOutcome] {
        &self.outcomes
    }
}
