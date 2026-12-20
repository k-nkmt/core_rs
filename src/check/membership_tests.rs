//! Internal tests for the membership leaf: fixed-list semantics over
//! named `Utf8`/`LargeUtf8` columns driven through [`Plan::collect`].
//!
//! Each case builds a small record batch, evaluates a
//! [`Plan::membership`] leaf, and reads the public outcome tags. Bind
//! errors are exercised on zero-row tables to show they fire before
//! any span runs.

use crate::check::membership::MembershipMode;
use crate::check::plan::{Column, Operand, Plan};
use crate::core::budget::Budget;
use crate::core::error::EvaluationError;
use arrow_array::builder::{
    Int64Builder, LargeListBuilder, LargeStringBuilder, ListBuilder, StringBuilder,
};
use arrow_array::{ArrayRef, Int64Array, LargeStringArray, RecordBatch, Scalar, StringArray};
use arrow_schema::{DataType, Field, Schema};
use std::sync::Arc;

const CELLS: [Option<&str>; 6] = [
    Some("Ab"),
    Some("AB"),
    Some("Ab "),
    Some("X"),
    Some(""),
    None,
];

fn batch(data_type: DataType, values: &[Option<&str>]) -> RecordBatch {
    let array: ArrayRef = match data_type {
        DataType::Utf8 => Arc::new(StringArray::from(values.to_vec())),
        DataType::LargeUtf8 => Arc::new(LargeStringArray::from(values.to_vec())),
        other => panic!("unsupported test column type {other}"),
    };
    RecordBatch::try_new(
        Arc::new(Schema::new(vec![Field::new("ARM", data_type, true)])),
        vec![array],
    )
    .unwrap()
}

fn tags(plan: &Plan, batches: &[RecordBatch]) -> Vec<String> {
    let outcome = plan.collect(Some(batches), &Budget::default()).unwrap();
    outcome
        .chunks()
        .iter()
        .flat_map(|chunk| chunk.iter().map(|value| value.unwrap().to_string()))
        .collect()
}

fn membership(negated: bool, case_insensitive: bool) -> Plan {
    Plan::membership(
        "ARM".to_string(),
        vec!["Ab".to_string(), "Ab".to_string(), "".to_string()],
        MembershipMode::Whole {
            negated,
            case_insensitive,
        },
    )
}

fn whole(negated: bool, case_insensitive: bool) -> MembershipMode {
    MembershipMode::Whole {
        negated,
        case_insensitive,
    }
}

fn expected(fail_rows: &[usize]) -> Vec<String> {
    (0..CELLS.len())
        .map(|row| {
            if fail_rows.contains(&row) {
                "fail".to_string()
            } else {
                "pass".to_string()
            }
        })
        .collect()
}

#[test]
fn is_contained_by_fails_only_on_exact_match() {
    let batches = vec![batch(DataType::Utf8, &CELLS)];
    assert_eq!(tags(&membership(false, false), &batches), expected(&[0]));
}

#[test]
fn is_not_contained_by_fails_only_off_list() {
    let batches = vec![batch(DataType::Utf8, &CELLS)];
    assert_eq!(
        tags(&membership(true, false), &batches),
        expected(&[1, 2, 3, 4, 5])
    );
}

#[test]
fn is_contained_by_case_insensitive_folds_ascii() {
    let batches = vec![batch(DataType::Utf8, &CELLS)];
    assert_eq!(tags(&membership(false, true), &batches), expected(&[0, 1]));
}

#[test]
fn is_not_contained_by_case_insensitive_folds_ascii() {
    let batches = vec![batch(DataType::Utf8, &CELLS)];
    assert_eq!(
        tags(&membership(true, true), &batches),
        expected(&[2, 3, 4, 5])
    );
}

#[test]
fn dollar_prefixed_literal_is_an_ordinary_value() {
    let batches = vec![batch(DataType::Utf8, &[Some("$KEEP"), Some("KEEP")])];
    let plan = Plan::membership(
        "ARM".to_string(),
        vec!["$KEEP".to_string()],
        whole(false, false),
    );
    assert_eq!(tags(&plan, &batches), ["fail", "pass"]);
}

#[test]
fn large_utf8_column_scans_the_same() {
    let batches = vec![batch(DataType::LargeUtf8, &CELLS)];
    assert_eq!(tags(&membership(false, true), &batches), expected(&[0, 1]));
}

#[test]
fn multiple_batches_keep_row_order_and_skip_empty() {
    let batches = vec![
        batch(DataType::Utf8, &CELLS[..3]),
        batch(DataType::Utf8, &[]),
        batch(DataType::Utf8, &CELLS[3..]),
    ];
    assert_eq!(
        tags(&membership(true, false), &batches),
        expected(&[1, 2, 3, 4, 5])
    );
}

#[test]
fn case_insensitive_does_not_fold_non_ascii() {
    let batches = vec![batch(DataType::Utf8, &[Some("é")])];
    let plan = Plan::membership("ARM".to_string(), vec!["É".to_string()], whole(false, true));
    assert_eq!(tags(&plan, &batches), ["pass"]);
}

fn zero_row_batch(field: Field) -> Vec<RecordBatch> {
    let array: ArrayRef = match field.data_type() {
        DataType::Utf8 => Arc::new(StringArray::from(Vec::<Option<&str>>::new())),
        DataType::Int64 => Arc::new(Int64Array::from(Vec::<i64>::new())),
        other => panic!("unsupported test column type {other}"),
    };
    vec![RecordBatch::try_new(Arc::new(Schema::new(vec![field])), vec![array]).unwrap()]
}

#[test]
fn missing_column_rows_skip() {
    let batches = vec![batch(DataType::Utf8, &[Some("a"), Some("b")])];
    let plan = Plan::membership(
        "OTHER".to_string(),
        vec!["Ab".to_string()],
        whole(false, false),
    );
    assert_eq!(tags(&plan, &batches), ["skip", "skip"]);
}

#[test]
fn missing_column_is_not_an_error_at_zero_rows() {
    let batches = zero_row_batch(Field::new("ARM", DataType::Utf8, true));
    let plan = Plan::membership(
        "OTHER".to_string(),
        vec!["Ab".to_string()],
        whole(false, false),
    );
    plan.collect(Some(&batches), &Budget::default()).unwrap();
}

#[test]
fn non_string_column_is_incompatible_at_zero_rows() {
    let batches = zero_row_batch(Field::new("ARM", DataType::Int64, true));
    let plan = Plan::membership(
        "ARM".to_string(),
        vec!["Ab".to_string()],
        whole(false, false),
    );
    let error = plan
        .collect(Some(&batches), &Budget::default())
        .err()
        .unwrap();
    match error {
        EvaluationError::IncompatibleTypes { reason } => {
            assert!(
                reason.contains("\"ARM\""),
                "reason names the column: {reason}"
            );
        }
        other => panic!("expected IncompatibleTypes, got {other:?}"),
    }
}

#[test]
fn membership_composes_with_comparison() {
    let batches = vec![batch(DataType::Utf8, &CELLS)];
    let scalar = || {
        Operand::Scalar(Scalar::new(
            Arc::new(StringArray::from(vec![Some("Ab")])) as ArrayRef
        ))
    };
    let plan = Plan::all([
        membership(false, false),
        Plan::equal_to(Column::Name("ARM".to_string()), scalar()),
    ]);
    // Both children fail only on row 0: the membership leaf because
    // "Ab" is on the list, the comparison because "Ab" equals "Ab".
    // Every other row has at least one passing child, so it passes.
    assert_eq!(tags(&plan, &batches), expected(&[0]));
}

fn list_data_type(large_list: bool, child_type: DataType) -> DataType {
    let child = Arc::new(Field::new("item", child_type, true));
    if large_list {
        DataType::LargeList(child)
    } else {
        DataType::List(child)
    }
}

fn string_list_array(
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

fn list_batch(
    rows: &[Option<Vec<Option<&str>>>],
    large_list: bool,
    large_child: bool,
) -> RecordBatch {
    let data_type = list_data_type(
        large_list,
        if large_child {
            DataType::LargeUtf8
        } else {
            DataType::Utf8
        },
    );
    RecordBatch::try_new(
        Arc::new(Schema::new(vec![Field::new("ARM", data_type, true)])),
        vec![string_list_array(rows, large_list, large_child)],
    )
    .unwrap()
}

fn list_tags(plan: &Plan, batch: &RecordBatch) -> Vec<String> {
    tags(plan, std::slice::from_ref(batch))
}

#[test]
fn whole_membership_scans_every_string_list_type_combination() {
    for large_list in [false, true] {
        for large_child in [false, true] {
            let rows = vec![
                None,
                Some(vec![]),
                Some(vec![Some("")]),
                Some(vec![None, Some("")]),
                Some(vec![Some("A"), Some("B")]),
                Some(vec![Some("A"), Some("X")]),
            ];
            let batch = list_batch(&rows, large_list, large_child);
            let plan = Plan::membership(
                "ARM".to_string(),
                vec!["A".to_string(), "B".to_string()],
                whole(true, false),
            );
            assert_eq!(
                list_tags(&plan, &batch),
                ["pass", "pass", "pass", "pass", "pass", "fail"],
                "large_list={large_list} large_child={large_child}"
            );

            let rows = vec![
                None,
                Some(vec![]),
                Some(vec![Some("")]),
                Some(vec![Some("X"), Some("Y")]),
                Some(vec![Some("X"), Some("A")]),
            ];
            let batch = list_batch(&rows, large_list, large_child);
            let plan = Plan::membership(
                "ARM".to_string(),
                vec!["A".to_string(), "B".to_string()],
                whole(false, false),
            );
            assert_eq!(
                list_tags(&plan, &batch),
                ["pass", "pass", "pass", "pass", "fail"],
                "large_list={large_list} large_child={large_child}"
            );
        }
    }
}

#[test]
fn case_insensitive_whole_membership_folds_list_members() {
    let batch = list_batch(
        &[Some(vec![Some("a")]), Some(vec![Some("X")])],
        false,
        false,
    );
    let values = vec!["A".to_string()];
    let positive = Plan::membership("ARM".to_string(), values.clone(), whole(false, true));
    assert_eq!(list_tags(&positive, &batch), ["fail", "pass"]);
    let negative = Plan::membership("ARM".to_string(), values, whole(true, true));
    assert_eq!(list_tags(&negative, &batch), ["pass", "fail"]);
}

fn zero_row_list_batch(data_type: DataType, array: ArrayRef) -> Vec<RecordBatch> {
    vec![
        RecordBatch::try_new(
            Arc::new(Schema::new(vec![Field::new("ARM", data_type, true)])),
            vec![array],
        )
        .unwrap(),
    ]
}

fn incompatible(plan: &Plan, batches: &[RecordBatch]) -> EvaluationError {
    plan.collect(Some(batches), &Budget::default())
        .err()
        .unwrap()
}

#[test]
fn affix_membership_rejects_string_list_columns_before_scanning() {
    let child_type = DataType::Utf8;
    let batches = zero_row_list_batch(
        list_data_type(false, child_type),
        string_list_array(&[], false, false),
    );
    let plan = Plan::prefix_is_not_contained_by("ARM", 1, vec!["A".to_string()]).unwrap();
    assert!(matches!(
        incompatible(&plan, &batches),
        EvaluationError::IncompatibleTypes { .. }
    ));
}

#[test]
fn whole_membership_rejects_non_string_list_children_before_scanning() {
    let mut builder = ListBuilder::new(Int64Builder::new());
    let array = Arc::new(builder.finish()) as ArrayRef;
    let batches = zero_row_list_batch(list_data_type(false, DataType::Int64), array);
    let plan = Plan::is_contained_by("ARM", vec!["A".to_string()]);
    assert!(matches!(
        incompatible(&plan, &batches),
        EvaluationError::IncompatibleTypes { .. }
    ));
}
