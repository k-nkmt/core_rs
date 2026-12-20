//! Internal tests for match-key binding and left/right row pairing.
//!
//! Cases drive [`BoundKeys::bind`], [`RightIndex::build`], and
//! [`RightIndex::match_batch`] directly on small record batches.
//! Expected pairs are written as explicit `(left, right)` global-row
//! literals; provenance, null and empty-key handling, case
//! sensitivity, join modes, and budget accounting are covered
//! separately.

use crate::check::engine::{self, EvaluationFailure};
use crate::check::plan::{Column, Operand, Plan};
use crate::check::presence::PresenceOperator;
use crate::core::budget::Budget;
use crate::core::error::{CapacityResource, EvaluationError};
use crate::core::origin::RowOrigin;
use crate::core::outcome::RowOutcome;
use crate::matching::{
    BoundKeys, GATHER_COLUMN_OVERHEAD, INDEX_ENTRY_OVERHEAD, JoinType, JoinedColumns, KeyCell,
    KeyPair, MatchedRow, RightIndex, for_each_span, take_source_outcome,
};
use arrow_array::{
    ArrayRef, BooleanArray, Decimal128Array, Float32Array, Float64Array, Int64Array,
    LargeStringArray, RecordBatch, Scalar, StringArray,
};
use arrow_schema::{DataType, Field, Schema};
use std::mem::size_of;
use std::sync::Arc;

fn batch(fields: Vec<Field>, columns: Vec<ArrayRef>) -> RecordBatch {
    RecordBatch::try_new(Arc::new(Schema::new(fields)), columns).unwrap()
}

fn string_column(data_type: &DataType, values: &[Option<&str>]) -> ArrayRef {
    match data_type {
        DataType::Utf8 => Arc::new(StringArray::from(values.to_vec())),
        DataType::LargeUtf8 => Arc::new(LargeStringArray::from(values.to_vec())),
        other => panic!("unsupported string test type {other}"),
    }
}

fn string_batch(name: &str, data_type: DataType, values: &[Option<&str>]) -> RecordBatch {
    batch(
        vec![Field::new(name, data_type.clone(), true)],
        vec![string_column(&data_type, values)],
    )
}

fn int_batch(name: &str, values: &[Option<i64>]) -> RecordBatch {
    batch(
        vec![Field::new(name, DataType::Int64, true)],
        vec![Arc::new(Int64Array::from(values.to_vec()))],
    )
}

fn zero_row(field: Field) -> RecordBatch {
    let array: ArrayRef = match field.data_type() {
        DataType::Utf8 => Arc::new(StringArray::from(Vec::<Option<&str>>::new())),
        DataType::Int64 => Arc::new(Int64Array::from(Vec::<i64>::new())),
        DataType::Float64 => Arc::new(Float64Array::from(Vec::<f64>::new())),
        DataType::Decimal128(precision, scale) => Arc::new(
            Decimal128Array::from(Vec::<Option<i128>>::new())
                .with_precision_and_scale(*precision, *scale)
                .unwrap(),
        ),
        other => panic!("unsupported test column type {other}"),
    };
    batch(vec![field], vec![array])
}

fn float32_batch(name: &str, values: &[Option<f32>]) -> RecordBatch {
    batch(
        vec![Field::new(name, DataType::Float32, true)],
        vec![Arc::new(Float32Array::from(values.to_vec()))],
    )
}

fn decimal_batch(name: &str, values: &[Option<i128>], precision: u8, scale: i8) -> RecordBatch {
    batch(
        vec![Field::new(
            name,
            DataType::Decimal128(precision, scale),
            true,
        )],
        vec![Arc::new(
            Decimal128Array::from(values.to_vec())
                .with_precision_and_scale(precision, scale)
                .unwrap(),
        )],
    )
}

fn key(left: &str, right: &str) -> KeyPair {
    KeyPair {
        left: left.to_string(),
        right: right.to_string(),
    }
}

fn bind(keys: &[KeyPair], left: &[RecordBatch], right: &[RecordBatch]) -> BoundKeys {
    BoundKeys::bind(
        keys,
        &engine::validate_table(left).unwrap(),
        &engine::validate_table(right).unwrap(),
    )
    .unwrap()
}

/// Runs `match_batch` over every left batch in order, tracking
/// `global_base`, and concatenates the emitted pairs.
fn join_rows(
    index: &RightIndex,
    keys: &BoundKeys,
    join: JoinType,
    left: &[RecordBatch],
    budget: &Budget,
) -> Vec<MatchedRow> {
    let mut rows = Vec::new();
    let mut global_base = 0;
    for (batch_ordinal, batch) in left.iter().enumerate() {
        let matched = index
            .match_batch(keys, join, batch, batch_ordinal, global_base, budget)
            .unwrap();
        rows.extend_from_slice(matched.rows());
        global_base += batch.num_rows();
    }
    rows
}

/// `(left global_row, right global_row)` for each emitted pair.
fn pairs(rows: &[MatchedRow]) -> Vec<(usize, Option<usize>)> {
    rows.iter()
        .map(|row| {
            (
                row.left.global_row,
                row.right.map(|origin| origin.global_row),
            )
        })
        .collect()
}

fn spec_tables() -> (Vec<RecordBatch>, Vec<RecordBatch>) {
    let left = vec![
        string_batch("K", DataType::Utf8, &[Some("A"), Some("B")]),
        string_batch("K", DataType::Utf8, &[]),
        string_batch("K", DataType::Utf8, &[Some("A"), None, Some("")]),
    ];
    let right = vec![
        string_batch("K", DataType::Utf8, &[Some("A")]),
        string_batch("K", DataType::Utf8, &[Some("C"), Some("A")]),
    ];
    (left, right)
}

#[test]
fn spec_example_inner_join() {
    let (left, right) = spec_tables();
    let keys = bind(&[key("K", "K")], &left, &right);
    let index = RightIndex::build(&keys, &right, &Budget::default()).unwrap();
    let rows = join_rows(&index, &keys, JoinType::Inner, &left, &Budget::default());
    assert_eq!(
        pairs(&rows),
        [(0, Some(0)), (0, Some(2)), (2, Some(0)), (2, Some(2))]
    );
    // The last pair carries full provenance on both sides.
    assert_eq!(
        rows[3],
        MatchedRow {
            left: RowOrigin {
                batch_ordinal: 2,
                row_in_batch: 0,
                global_row: 2,
            },
            right: Some(RowOrigin {
                batch_ordinal: 1,
                row_in_batch: 1,
                global_row: 2,
            }),
        }
    );
}

#[test]
fn spec_example_left_join() {
    let (left, right) = spec_tables();
    let keys = bind(&[key("K", "K")], &left, &right);
    let index = RightIndex::build(&keys, &right, &Budget::default()).unwrap();
    let rows = join_rows(&index, &keys, JoinType::Left, &left, &Budget::default());
    assert_eq!(
        pairs(&rows),
        [
            (0, Some(0)),
            (0, Some(2)),
            (1, None),
            (2, Some(0)),
            (2, Some(2)),
            (3, None),
            (4, None),
        ]
    );
}

#[test]
fn empty_left_batch_yields_no_rows() {
    let (left, right) = spec_tables();
    let keys = bind(&[key("K", "K")], &left, &right);
    let index = RightIndex::build(&keys, &right, &Budget::default()).unwrap();
    for join in [JoinType::Inner, JoinType::Left] {
        let matched = index
            .match_batch(&keys, join, &left[1], 1, 2, &Budget::default())
            .unwrap();
        assert!(matched.rows().is_empty());
    }
}

#[test]
fn utf8_left_matches_large_utf8_right() {
    let left = vec![string_batch("K", DataType::Utf8, &[Some("A"), Some("B")])];
    let right = vec![string_batch("K", DataType::LargeUtf8, &[Some("A")])];
    let keys = bind(&[key("K", "K")], &left, &right);
    let index = RightIndex::build(&keys, &right, &Budget::default()).unwrap();
    let rows = join_rows(&index, &keys, JoinType::Inner, &left, &Budget::default());
    assert_eq!(pairs(&rows), [(0, Some(0))]);
}

#[test]
fn int64_keys_match() {
    let left = vec![int_batch("K", &[Some(7), Some(8), None])];
    let right = vec![int_batch("K", &[Some(8), Some(7)])];
    let keys = bind(&[key("K", "K")], &left, &right);
    let index = RightIndex::build(&keys, &right, &Budget::default()).unwrap();
    let rows = join_rows(&index, &keys, JoinType::Inner, &left, &Budget::default());
    assert_eq!(pairs(&rows), [(0, Some(1)), (1, Some(0))]);
}

fn bind_error(left: RecordBatch, right: RecordBatch, keys: &[KeyPair]) -> EvaluationError {
    BoundKeys::bind(
        keys,
        &engine::validate_table(&[left]).unwrap(),
        &engine::validate_table(&[right]).unwrap(),
    )
    .err()
    .unwrap()
}

#[test]
fn binary_numeric_keys_match_exactly_across_widths() {
    let left = vec![float32_batch(
        "K",
        &[Some(1.0), Some(0.1), Some(f32::NAN), None, Some(-0.0)],
    )];
    let right = vec![int_batch("K", &[Some(1), Some(0)])];
    let keys = bind(&[key("K", "K")], &left, &right);
    let index = RightIndex::build(&keys, &right, &Budget::default()).unwrap();
    let rows = join_rows(&index, &keys, JoinType::Inner, &left, &Budget::default());
    assert_eq!(pairs(&rows), [(0, Some(0)), (4, Some(1))]);

    let right = vec![batch(
        vec![Field::new("K", DataType::Float64, true)],
        vec![Arc::new(Float64Array::from(vec![Some(0.1)]))],
    )];
    let keys = bind(&[key("K", "K")], &left, &right);
    let index = RightIndex::build(&keys, &right, &Budget::default()).unwrap();
    let rows = join_rows(&index, &keys, JoinType::Inner, &left, &Budget::default());
    assert!(rows.is_empty(), "Float32 0.1 must not equal Float64 0.1");
}

#[test]
fn decimal_keys_match_exact_values_and_reject_binary_float() {
    let left = vec![decimal_batch(
        "K",
        &[Some(100), Some(120), Some(150), None],
        10,
        2,
    )];
    let right = vec![decimal_batch("K", &[Some(10), Some(12)], 10, 1)];
    let keys = bind(&[key("K", "K")], &left, &right);
    let index = RightIndex::build(&keys, &right, &Budget::default()).unwrap();
    let rows = join_rows(&index, &keys, JoinType::Inner, &left, &Budget::default());
    assert_eq!(pairs(&rows), [(0, Some(0)), (1, Some(1))]);

    let right_int = vec![int_batch("K", &[Some(1), Some(2)])];
    let keys = bind(&[key("K", "K")], &left, &right_int);
    let index = RightIndex::build(&keys, &right_int, &Budget::default()).unwrap();
    let rows = join_rows(&index, &keys, JoinType::Inner, &left, &Budget::default());
    assert_eq!(pairs(&rows), [(0, Some(0))]);

    let left_zero = zero_row(Field::new("K", DataType::Decimal128(10, 2), true));
    let right_zero = zero_row(Field::new("K", DataType::Float64, true));
    assert!(matches!(
        bind_error(left_zero, right_zero, &[key("K", "K")]),
        EvaluationError::IncompatibleTypes { .. }
    ));

    let unsupported_zero = zero_row(Field::new("K", DataType::Decimal128(2, -1), true));
    let int_zero = zero_row(Field::new("K", DataType::Int64, true));
    assert!(matches!(
        bind_error(unsupported_zero, int_zero, &[key("K", "K")]),
        EvaluationError::IncompatibleTypes { .. }
    ));
}

#[test]
fn text_vs_int64_key_is_incompatible_at_zero_rows() {
    let left = zero_row(Field::new("K", DataType::Utf8, true));
    let right = zero_row(Field::new("K", DataType::Int64, true));
    match bind_error(left, right, &[key("K", "K")]) {
        EvaluationError::IncompatibleTypes { reason } => {
            assert!(
                reason.contains("\"K\"") && reason.contains("Utf8") && reason.contains("Int64"),
                "reason names the columns and declared types: {reason}"
            );
        }
        other => panic!("expected IncompatibleTypes, got {other:?}"),
    }
}

#[test]
fn missing_columns_are_unknown_column_at_zero_rows() {
    let left = zero_row(Field::new("K", DataType::Utf8, true));
    let right = zero_row(Field::new("R", DataType::Utf8, true));
    let error = bind_error(left.clone(), right.clone(), &[key("MISSING", "R")]);
    assert!(
        matches!(error, EvaluationError::UnknownColumn { ref name } if name == "MISSING"),
        "expected UnknownColumn(MISSING), got {error:?}"
    );
    let error = bind_error(left, right, &[key("K", "GONE")]);
    assert!(
        matches!(error, EvaluationError::UnknownColumn { ref name } if name == "GONE"),
        "expected UnknownColumn(GONE), got {error:?}"
    );
}

#[test]
fn strings_match_exactly_case_and_whitespace() {
    let left = vec![string_batch(
        "K",
        DataType::Utf8,
        &[Some("a"), Some("A "), Some("A")],
    )];
    let right = vec![string_batch("K", DataType::Utf8, &[Some("A")])];
    let keys = bind(&[key("K", "K")], &left, &right);
    let index = RightIndex::build(&keys, &right, &Budget::default()).unwrap();
    let rows = join_rows(&index, &keys, JoinType::Left, &left, &Budget::default());
    assert_eq!(pairs(&rows), [(0, None), (1, None), (2, Some(0))]);
}

fn composite_tables() -> (Vec<RecordBatch>, Vec<RecordBatch>) {
    let fields = || {
        vec![
            Field::new("USUBJID", DataType::Utf8, true),
            Field::new("REFID", DataType::Utf8, true),
        ]
    };
    let left = vec![batch(
        fields(),
        vec![
            string_column(&DataType::Utf8, &[Some("S1"), Some("S2"), Some("S3")]),
            string_column(&DataType::Utf8, &[Some("R1"), Some("R2"), Some("R2")]),
        ],
    )];
    let right = vec![batch(
        vec![
            Field::new("USUBJID", DataType::Utf8, true),
            Field::new("BSREFID", DataType::Utf8, true),
        ],
        vec![
            string_column(&DataType::Utf8, &[Some("S1"), Some("S2")]),
            string_column(&DataType::Utf8, &[Some("R2"), Some("R2")]),
        ],
    )];
    (left, right)
}

fn composite_keys() -> Vec<KeyPair> {
    vec![key("USUBJID", "USUBJID"), key("REFID", "BSREFID")]
}

#[test]
fn composite_keys_require_every_cell() {
    let (left, right) = composite_tables();
    let keys = bind(&composite_keys(), &left, &right);
    let index = RightIndex::build(&keys, &right, &Budget::default()).unwrap();
    // Left row 0 matches right row 0 on USUBJID only; row 1 matches
    // right row 1 on both keys; row 2 matches neither.
    let rows = join_rows(&index, &keys, JoinType::Inner, &left, &Budget::default());
    assert_eq!(pairs(&rows), [(1, Some(1))]);
    let rows = join_rows(&index, &keys, JoinType::Left, &left, &Budget::default());
    assert_eq!(pairs(&rows), [(0, None), (1, Some(1)), (2, None)]);
}

#[test]
fn composite_key_with_null_or_empty_cell_never_matches() {
    let fields = || {
        vec![
            Field::new("USUBJID", DataType::Utf8, true),
            Field::new("REFID", DataType::Utf8, true),
        ]
    };
    let left = vec![batch(
        fields(),
        vec![
            string_column(&DataType::Utf8, &[Some("S1"), Some("S1"), Some("S1")]),
            string_column(&DataType::Utf8, &[None, Some(""), Some("R1")]),
        ],
    )];
    let right = vec![batch(
        vec![
            Field::new("USUBJID", DataType::Utf8, true),
            Field::new("BSREFID", DataType::Utf8, true),
        ],
        vec![
            string_column(&DataType::Utf8, &[Some("S1")]),
            string_column(&DataType::Utf8, &[Some("R1")]),
        ],
    )];
    let keys = bind(&composite_keys(), &left, &right);
    let index = RightIndex::build(&keys, &right, &Budget::default()).unwrap();
    // Rows 0 and 1 share the first key but carry a null/empty second
    // cell; only row 2 matches.
    let rows = join_rows(&index, &keys, JoinType::Left, &left, &Budget::default());
    assert_eq!(pairs(&rows), [(0, None), (1, None), (2, Some(0))]);
}

#[test]
fn zero_row_right_table() {
    let left = vec![string_batch("K", DataType::Utf8, &[Some("A"), Some("B")])];
    let right = vec![zero_row(Field::new("K", DataType::Utf8, true))];
    let keys = bind(&[key("K", "K")], &left, &right);
    let index = RightIndex::build(&keys, &right, &Budget::default()).unwrap();
    let rows = join_rows(&index, &keys, JoinType::Inner, &left, &Budget::default());
    assert!(rows.is_empty());
    let rows = join_rows(&index, &keys, JoinType::Left, &left, &Budget::default());
    assert_eq!(pairs(&rows), [(0, None), (1, None)]);
}

#[test]
fn duplicate_key_pair_is_invalid() {
    let left = vec![zero_row(Field::new("K", DataType::Utf8, true))];
    let right = vec![zero_row(Field::new("K", DataType::Utf8, true))];
    let error = bind_error(
        left[0].clone(),
        right[0].clone(),
        &[key("K", "K"), key("K", "K")],
    );
    match error {
        EvaluationError::InvalidDefinition { reason } => {
            assert!(reason.contains("\"K\""), "reason names the pair: {reason}");
        }
        other => panic!("expected InvalidDefinition, got {other:?}"),
    }
}

#[test]
fn empty_key_list_is_invalid() {
    let left = vec![zero_row(Field::new("K", DataType::Utf8, true))];
    let right = vec![zero_row(Field::new("K", DataType::Utf8, true))];
    let error = bind_error(left[0].clone(), right[0].clone(), &[]);
    match error {
        EvaluationError::InvalidDefinition { reason } => {
            assert!(
                reason.contains("at least one key"),
                "reason explains the requirement: {reason}"
            );
        }
        other => panic!("expected InvalidDefinition, got {other:?}"),
    }
}

/// The documented upper bound `RightIndex::build` reserves for `rows`
/// right-table rows under `pairs` key pairs.
fn index_reservation(rows: usize, pairs: usize) -> usize {
    rows * (pairs * size_of::<KeyCell>() + size_of::<RowOrigin>() + INDEX_ENTRY_OVERHEAD)
}

fn duplicate_key_tables() -> (Vec<RecordBatch>, Vec<RecordBatch>) {
    let left = vec![string_batch(
        "K",
        DataType::Utf8,
        &[Some("A"), Some("A"), Some("A")],
    )];
    let right = vec![string_batch(
        "K",
        DataType::Utf8,
        &[Some("A"), Some("A"), Some("A")],
    )];
    (left, right)
}

#[test]
fn index_reservation_rejects_small_working_limit() {
    let (left, right) = duplicate_key_tables();
    let keys = bind(&[key("K", "K")], &left, &right);
    let budget = Budget::new(Some(index_reservation(3, 1) - 1), None);
    let error = RightIndex::build(&keys, &right, &budget).err().unwrap();
    assert!(
        matches!(
            error,
            EvaluationError::CapacityExceeded {
                resource: CapacityResource::WorkingSet,
                ..
            }
        ),
        "expected WorkingSet capacity error, got {error:?}"
    );
    assert_eq!(budget.usage(), (0, 0));
}

#[test]
fn expansion_reservation_rejects_small_working_limit() {
    let (left, right) = duplicate_key_tables();
    let keys = bind(&[key("K", "K")], &left, &right);
    let index_bytes = index_reservation(3, 1);
    // Room for the index but not for all 3 x 3 = 9 expanded pairs.
    let limit = index_bytes + 9 * size_of::<MatchedRow>() - 1;
    let budget = Budget::new(Some(limit), None);
    let index = RightIndex::build(&keys, &right, &budget).unwrap();
    let error = index
        .match_batch(&keys, JoinType::Inner, &left[0], 0, 0, &budget)
        .err()
        .unwrap();
    assert!(
        matches!(
            error,
            EvaluationError::CapacityExceeded {
                resource: CapacityResource::WorkingSet,
                ..
            }
        ),
        "expected WorkingSet capacity error, got {error:?}"
    );
    assert_eq!(budget.usage(), (index_bytes, 0));
    drop(index);
    assert_eq!(budget.usage(), (0, 0));
}

#[test]
fn default_budget_expands_all_pairs_and_releases() {
    let (left, right) = duplicate_key_tables();
    let keys = bind(&[key("K", "K")], &left, &right);
    let budget = Budget::default();
    let index = RightIndex::build(&keys, &right, &budget).unwrap();
    let matched = index
        .match_batch(&keys, JoinType::Inner, &left[0], 0, 0, &budget)
        .unwrap();
    assert_eq!(matched.rows().len(), 9);
    assert!(budget.usage().0 > 0);
    drop(matched);
    drop(index);
    assert_eq!(budget.usage(), (0, 0));
}

// ---------------------------------------------------------------------------
// JoinedColumns projection, gather, and the streaming driver
// ---------------------------------------------------------------------------

fn resolve(
    right_name: &str,
    left: &[RecordBatch],
    right: &[RecordBatch],
    names: &[&str],
) -> Result<JoinedColumns, EvaluationError> {
    JoinedColumns::resolve(
        right_name,
        &engine::validate_table(left).unwrap(),
        &engine::validate_table(right).unwrap(),
        names,
    )
}

fn s(values: &[Option<&str>]) -> Vec<Option<String>> {
    values
        .iter()
        .map(|value| value.map(|text| text.to_string()))
        .collect()
}

fn strings(batch: &RecordBatch, name: &str) -> Vec<Option<String>> {
    let index = batch.schema().index_of(name).unwrap();
    batch
        .column(index)
        .as_any()
        .downcast_ref::<StringArray>()
        .unwrap()
        .iter()
        .map(|value| value.map(|text| text.to_string()))
        .collect()
}

fn ints(batch: &RecordBatch, name: &str) -> Vec<Option<i64>> {
    let index = batch.schema().index_of(name).unwrap();
    batch
        .column(index)
        .as_any()
        .downcast_ref::<Int64Array>()
        .unwrap()
        .iter()
        .collect()
}

/// Gathers one joined batch per non-empty left-batch span, in order.
fn gather_all(
    columns: &JoinedColumns,
    index: &RightIndex,
    keys: &BoundKeys,
    join: JoinType,
    left: &[RecordBatch],
    right: &[RecordBatch],
    budget: &Budget,
) -> Vec<RecordBatch> {
    let mut batches = Vec::new();
    let mut global_base = 0;
    for (ordinal, batch) in left.iter().enumerate() {
        let matched = index
            .match_batch(keys, join, batch, ordinal, global_base, budget)
            .unwrap();
        if !matched.rows().is_empty() {
            let right_views = columns.bind_right(right, budget).unwrap();
            batches.push(
                columns
                    .gather(batch, &right_views, matched.rows(), budget)
                    .unwrap()
                    .batch()
                    .clone(),
            );
        }
        global_base += batch.num_rows();
    }
    batches
}

/// The task-1 left table; the right table gains a `V` text column and
/// an `N` Int64 column alongside the `K` key.
fn joined_spec_tables() -> (Vec<RecordBatch>, Vec<RecordBatch>) {
    let left = spec_tables().0;
    let fields = || {
        vec![
            Field::new("K", DataType::Utf8, true),
            Field::new("V", DataType::Utf8, true),
            Field::new("N", DataType::Int64, true),
        ]
    };
    let right = vec![
        batch(
            fields(),
            vec![
                string_column(&DataType::Utf8, &[Some("A")]),
                string_column(&DataType::Utf8, &[Some("v0")]),
                Arc::new(Int64Array::from(vec![Some(10)])),
            ],
        ),
        batch(
            fields(),
            vec![
                string_column(&DataType::Utf8, &[Some("C"), Some("A")]),
                string_column(&DataType::Utf8, &[Some("v1"), Some("v2")]),
                Arc::new(Int64Array::from(vec![Some(11), Some(12)])),
            ],
        ),
    ];
    (left, right)
}

#[test]
fn left_join_gathers_values_and_nulls() {
    let (left, right) = joined_spec_tables();
    let keys = bind(&[key("K", "K")], &left, &right);
    let columns = resolve("R", &left, &right, &["K", "R.V", "N"]).unwrap();
    let index = RightIndex::build(&keys, &right, &Budget::default()).unwrap();
    let batches = gather_all(
        &columns,
        &index,
        &keys,
        JoinType::Left,
        &left,
        &right,
        &Budget::default(),
    );
    assert_eq!(batches.len(), 2, "the empty left batch gathers nothing");

    // Span 1 (left batch 0): pairs (0,0), (0,2), (1, unmatched).
    assert_eq!(batches[0].num_rows(), 3);
    assert_eq!(
        strings(&batches[0], "K"),
        s(&[Some("A"), Some("A"), Some("B")])
    );
    assert_eq!(
        strings(&batches[0], "R.V"),
        s(&[Some("v0"), Some("v2"), None])
    );
    assert_eq!(ints(&batches[0], "N"), [Some(10), Some(12), None]);

    // Span 2 (left batch 2): (2,0), (2,2), (3, unmatched), (4, unmatched).
    assert_eq!(batches[1].num_rows(), 4);
    assert_eq!(
        strings(&batches[1], "K"),
        s(&[Some("A"), Some("A"), None, Some("")])
    );
    assert_eq!(
        strings(&batches[1], "R.V"),
        s(&[Some("v0"), Some("v2"), None, None])
    );
    assert_eq!(ints(&batches[1], "N"), [Some(10), Some(12), None, None]);

    // Gathered columns keep their declared types.
    let schema = batches[0].schema();
    assert_eq!(
        schema.field_with_name("R.V").unwrap().data_type(),
        &DataType::Utf8
    );
    assert_eq!(
        schema.field_with_name("N").unwrap().data_type(),
        &DataType::Int64
    );
}

#[test]
fn for_each_span_skips_empty_left_batches() {
    let (left, right) = joined_spec_tables();
    let keys = bind(&[key("K", "K")], &left, &right);
    let columns = resolve("R", &left, &right, &["K", "R.V", "N"]).unwrap();
    let index = RightIndex::build(&keys, &right, &Budget::default()).unwrap();
    let mut counts = Vec::new();
    for_each_span::<EvaluationError>(
        &index,
        &keys,
        JoinType::Left,
        &columns,
        &left,
        &right,
        &Budget::default(),
        |span| {
            counts.push(span.batch.num_rows());
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(counts, [3, 4]);
}

/// Same-name tables: left VISITNUM/VISITDY against right "TV"
/// VISITNUM/VISITDY/TVONLY, one match per left row.
fn same_name_tables() -> (Vec<RecordBatch>, Vec<RecordBatch>) {
    let fields = || {
        vec![
            Field::new("VISITNUM", DataType::Utf8, true),
            Field::new("VISITDY", DataType::Utf8, true),
        ]
    };
    let left = vec![batch(
        fields(),
        vec![
            string_column(&DataType::Utf8, &[Some("1"), Some("2")]),
            string_column(&DataType::Utf8, &[Some("d1"), Some("d2")]),
        ],
    )];
    let right = vec![batch(
        vec![
            Field::new("VISITNUM", DataType::Utf8, true),
            Field::new("VISITDY", DataType::Utf8, true),
            Field::new("TVONLY", DataType::Utf8, true),
        ],
        vec![
            string_column(&DataType::Utf8, &[Some("1"), Some("2")]),
            string_column(&DataType::Utf8, &[Some("d1"), Some("x")]),
            string_column(&DataType::Utf8, &[Some("t1"), Some("t2")]),
        ],
    )];
    (left, right)
}

#[test]
fn qualified_names_pick_their_side() {
    let (left, right) = same_name_tables();
    let keys = bind(&[key("VISITNUM", "VISITNUM")], &left, &right);
    let columns = resolve(
        "TV",
        &left,
        &right,
        &["VISITDY", "TV.VISITDY", "TVONLY", "NOPE"],
    )
    .unwrap();
    assert!(!columns.metadata().name_to_index.contains_key("NOPE"));

    let index = RightIndex::build(&keys, &right, &Budget::default()).unwrap();
    let batches = gather_all(
        &columns,
        &index,
        &keys,
        JoinType::Inner,
        &left,
        &right,
        &Budget::default(),
    );
    assert_eq!(batches.len(), 1);
    assert_eq!(
        strings(&batches[0], "VISITDY"),
        s(&[Some("d1"), Some("d2")])
    );
    assert_eq!(
        strings(&batches[0], "TV.VISITDY"),
        s(&[Some("d1"), Some("x")])
    );
    assert_eq!(strings(&batches[0], "TVONLY"), s(&[Some("t1"), Some("t2")]));
}

#[test]
fn left_literal_qualified_name_is_ambiguous() {
    let left = vec![batch(
        vec![Field::new("TV.VISITDY", DataType::Utf8, true)],
        vec![string_column(&DataType::Utf8, &[Some("x")])],
    )];
    let right = vec![string_batch("VISITDY", DataType::Utf8, &[Some("y")])];
    let error = resolve("TV", &left, &right, &["TV.VISITDY"]).err().unwrap();
    assert!(
        matches!(error, EvaluationError::AmbiguousColumn { ref name } if name == "TV.VISITDY"),
        "expected AmbiguousColumn(TV.VISITDY), got {error:?}"
    );
}

#[test]
fn unsupported_projected_type_is_incompatible() {
    let left = vec![batch(
        vec![
            Field::new("K", DataType::Utf8, true),
            Field::new("FLAG", DataType::Boolean, true),
        ],
        vec![
            string_column(&DataType::Utf8, &[Some("A")]),
            Arc::new(BooleanArray::from(vec![Some(true)])),
        ],
    )];
    let right = vec![string_batch("K", DataType::Utf8, &[Some("A")])];
    // The same table resolves fine when FLAG is not requested.
    assert!(resolve("R", &left, &right, &["K"]).is_ok());
    match resolve("R", &left, &right, &["FLAG"]).err().unwrap() {
        EvaluationError::IncompatibleTypes { reason } => {
            assert!(
                reason.contains("\"FLAG\"") && reason.contains("Boolean"),
                "reason names the column and its type: {reason}"
            );
        }
        other => panic!("expected IncompatibleTypes, got {other:?}"),
    }
}

#[test]
fn check_engine_evaluates_gathered_batch() {
    let (left, right) = same_name_tables();
    let keys = bind(&[key("VISITNUM", "VISITNUM")], &left, &right);
    let columns = resolve("TV", &left, &right, &["VISITDY", "TV.VISITDY"]).unwrap();
    let index = RightIndex::build(&keys, &right, &Budget::default()).unwrap();
    let matched = index
        .match_batch(&keys, JoinType::Inner, &left[0], 0, 0, &Budget::default())
        .unwrap();
    let right_views = columns.bind_right(&right, &Budget::default()).unwrap();
    let joined = columns
        .gather(&left[0], &right_views, matched.rows(), &Budget::default())
        .unwrap();

    let plan = Plan::not_equal_to(
        Column::Name("VISITDY".to_string()),
        Operand::Column(Column::Name("TV.VISITDY".to_string())),
    );
    let outcome = plan
        .collect(
            Some(std::slice::from_ref(joined.batch())),
            &Budget::default(),
        )
        .unwrap();
    let tags: Vec<String> = outcome
        .chunks()
        .iter()
        .flat_map(|chunk| chunk.iter().map(|value| value.unwrap().to_string()))
        .collect();
    // Row 0 keeps "d1" on both sides (not_equal does not hold); row 1
    // compares left "d2" with right "x".
    assert_eq!(tags, ["pass", "fail"]);
}

fn scalar(text: &str) -> Operand {
    Operand::Scalar(Scalar::new(
        Arc::new(StringArray::from(vec![Some(text)])) as ArrayRef
    ))
}

/// CORE-900001 shape: DM joined to SS on USUBJID; the Check requires
/// `SSSTRESC == "DEAD"` together with `DTHFL != "Y"`.
fn core_8_tables() -> (Vec<RecordBatch>, Vec<RecordBatch>) {
    let left = vec![batch(
        vec![
            Field::new("USUBJID", DataType::Utf8, true),
            Field::new("DTHFL", DataType::Utf8, true),
        ],
        vec![
            string_column(
                &DataType::Utf8,
                &[Some("A"), Some("B"), Some("C"), Some("D")],
            ),
            string_column(&DataType::Utf8, &[None, Some("N"), Some("Y"), Some("N")]),
        ],
    )];
    let right = vec![batch(
        vec![
            Field::new("USUBJID", DataType::Utf8, true),
            Field::new("SSTESTCD", DataType::Utf8, true),
            Field::new("SSSTRESC", DataType::Utf8, true),
        ],
        vec![
            string_column(
                &DataType::Utf8,
                &[Some("A"), Some("B"), Some("C"), Some("D")],
            ),
            string_column(
                &DataType::Utf8,
                &[Some("DEATH"), Some("DEATH"), Some("DEATH"), Some("DEATH")],
            ),
            string_column(
                &DataType::Utf8,
                &[Some("DEAD"), Some("DEAD"), Some("DEAD"), Some("ALIVE")],
            ),
        ],
    )];
    (left, right)
}

#[test]
fn through_for_each_span() {
    let (left, right) = core_8_tables();
    let keys = bind(&[key("USUBJID", "USUBJID")], &left, &right);
    let columns = resolve("SS", &left, &right, &["SSSTRESC", "DTHFL", "SSTESTCD"]).unwrap();
    let index = RightIndex::build(&keys, &right, &Budget::default()).unwrap();
    let plan = Plan::all([
        Plan::equal_to(Column::Name("SSSTRESC".to_string()), scalar("DEAD")),
        Plan::not_equal_to(Column::Name("DTHFL".to_string()), scalar("Y")),
    ]);

    let mut fails: Vec<MatchedRow> = Vec::new();
    let mut cells: Vec<(Option<String>, Option<String>, Option<String>)> = Vec::new();
    for_each_span(
        &index,
        &keys,
        JoinType::Inner,
        &columns,
        &left,
        &right,
        &Budget::default(),
        |span| -> Result<(), EvaluationFailure> {
            let mut outcomes = Vec::new();
            engine::evaluate_table(
                &plan,
                std::slice::from_ref(span.batch),
                columns.metadata(),
                &Budget::default(),
                &mut |_context, tags| {
                    for tag in tags {
                        outcomes.push(tag?);
                    }
                    Ok(())
                },
            )?;
            for (row, outcome) in outcomes.iter().enumerate() {
                if *outcome == RowOutcome::Fail {
                    fails.push(span.rows[row]);
                    cells.push((
                        strings(span.batch, "DTHFL")[row].clone(),
                        strings(span.batch, "SSTESTCD")[row].clone(),
                        strings(span.batch, "SSSTRESC")[row].clone(),
                    ));
                }
            }
            Ok(())
        },
    )
    .map_err(EvaluationFailure::into_error)
    .unwrap();

    // Exactly rows A and B fail: C passes on DTHFL == "Y", D on
    // SSSTRESC == "ALIVE".
    assert_eq!(
        fails,
        [
            MatchedRow {
                left: RowOrigin {
                    batch_ordinal: 0,
                    row_in_batch: 0,
                    global_row: 0,
                },
                right: Some(RowOrigin {
                    batch_ordinal: 0,
                    row_in_batch: 0,
                    global_row: 0,
                }),
            },
            MatchedRow {
                left: RowOrigin {
                    batch_ordinal: 0,
                    row_in_batch: 1,
                    global_row: 1,
                },
                right: Some(RowOrigin {
                    batch_ordinal: 0,
                    row_in_batch: 1,
                    global_row: 1,
                }),
            },
        ]
    );
    assert_eq!(
        cells,
        [
            (None, Some("DEATH".to_string()), Some("DEAD".to_string())),
            (
                Some("N".to_string()),
                Some("DEATH".to_string()),
                Some("DEAD".to_string())
            ),
        ]
    );
}

#[test]
fn zero_projected_columns_still_emit_per_pair() {
    let (left, right) = joined_spec_tables();
    let keys = bind(&[key("K", "K")], &left, &right);
    let columns = resolve("R", &left, &right, &[]).unwrap();
    let index = RightIndex::build(&keys, &right, &Budget::default()).unwrap();
    let matched = index
        .match_batch(&keys, JoinType::Left, &left[0], 0, 0, &Budget::default())
        .unwrap();
    let right_views = columns.bind_right(&right, &Budget::default()).unwrap();
    let joined = columns
        .gather(&left[0], &right_views, matched.rows(), &Budget::default())
        .unwrap();
    assert_eq!(joined.batch().num_columns(), 0);
    assert_eq!(joined.batch().num_rows(), 3);

    let plan = Plan::presence("X".to_string(), PresenceOperator::NotExists);
    let outcome = plan
        .collect(
            Some(std::slice::from_ref(joined.batch())),
            &Budget::default(),
        )
        .unwrap();
    let tags: Vec<String> = outcome
        .chunks()
        .iter()
        .flat_map(|chunk| chunk.iter().map(|value| value.unwrap().to_string()))
        .collect();
    assert_eq!(tags, ["fail", "fail", "fail"]);
}

#[test]
fn empty_batch_preflight_resolves_and_reports() {
    let (left, right) = joined_spec_tables();
    let columns = resolve("R", &left, &right, &["K", "R.V", "N"]).unwrap();
    let empty = columns.empty_batch();
    assert_eq!(empty.num_rows(), 0);
    let schema = empty.schema();
    assert_eq!(
        schema.field_with_name("K").unwrap().data_type(),
        &DataType::Utf8
    );
    assert_eq!(
        schema.field_with_name("R.V").unwrap().data_type(),
        &DataType::Utf8
    );
    assert_eq!(
        schema.field_with_name("N").unwrap().data_type(),
        &DataType::Int64
    );

    // A comparison reading an absent column is not a preflight error:
    // the rows skip — empty here — and collection succeeds.
    let plan = Plan::equal_to(Column::Name("MISSING".to_string()), scalar("x"));
    let outcome = plan
        .collect(Some(std::slice::from_ref(&empty)), &Budget::default())
        .unwrap();
    assert_eq!(
        outcome
            .chunks()
            .iter()
            .flat_map(|chunk| chunk.iter())
            .count(),
        0
    );
}

/// The documented per-column reservation `gather` computes for a Utf8
/// column: overhead + bitmap + offsets + payload.
fn utf8_gather_reservation(count: usize, payload: usize) -> usize {
    let align = |n: usize| (n + 63) & !63;
    GATHER_COLUMN_OVERHEAD + align(count.div_ceil(8)) + align((count + 1) * 4) + align(payload)
}

#[test]
fn gather_reservation_rejects_after_match_rows() {
    let (left, right) = duplicate_key_tables();
    let keys = bind(&[key("K", "K")], &left, &right);
    let columns = resolve("R", &left, &right, &["K"]).unwrap();
    let index_bytes = index_reservation(3, 1);
    let match_bytes = 9 * size_of::<MatchedRow>();
    let gather_bytes = utf8_gather_reservation(9, 9);
    let budget = Budget::new(Some(index_bytes + match_bytes + gather_bytes - 1), None);

    let index = RightIndex::build(&keys, &right, &budget).unwrap();
    let error = for_each_span::<EvaluationError>(
        &index,
        &keys,
        JoinType::Inner,
        &columns,
        &left,
        &right,
        &budget,
        |_| Ok(()),
    )
    .err()
    .unwrap();
    assert!(
        matches!(
            error,
            EvaluationError::CapacityExceeded {
                resource: CapacityResource::WorkingSet,
                ..
            }
        ),
        "expected WorkingSet capacity error, got {error:?}"
    );
    assert_eq!(budget.usage(), (index_bytes, 0));
    drop(index);
    assert_eq!(budget.usage(), (0, 0));

    // The same inputs re-evaluate successfully with an unlimited
    // budget.
    let index = RightIndex::build(&keys, &right, &Budget::default()).unwrap();
    let mut counts = Vec::new();
    for_each_span::<EvaluationError>(
        &index,
        &keys,
        JoinType::Inner,
        &columns,
        &left,
        &right,
        &Budget::default(),
        |span| {
            counts.push(span.batch.num_rows());
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(counts, [9]);
}

#[test]
fn later_span_failure_releases_reservations() {
    let left = vec![
        string_batch("K", DataType::Utf8, &[Some("A")]),
        string_batch("K", DataType::Utf8, &[Some("A"), Some("A")]),
    ];
    let right = vec![string_batch(
        "K",
        DataType::Utf8,
        &[Some("A"), Some("A"), Some("A")],
    )];
    let keys = bind(&[key("K", "K")], &left, &right);
    let columns = resolve("R", &left, &right, &["K"]).unwrap();
    let index_bytes = index_reservation(3, 1);
    // Span 1 (3 pairs) fits; span 2's gather (6 pairs) does not.
    let limit = index_bytes + 6 * size_of::<MatchedRow>() + utf8_gather_reservation(6, 6) - 1;
    let budget = Budget::new(Some(limit), None);

    let index = RightIndex::build(&keys, &right, &budget).unwrap();
    let mut calls = 0;
    let error = for_each_span::<EvaluationError>(
        &index,
        &keys,
        JoinType::Inner,
        &columns,
        &left,
        &right,
        &budget,
        |_| {
            calls += 1;
            Ok(())
        },
    )
    .err()
    .unwrap();
    assert!(
        matches!(
            error,
            EvaluationError::CapacityExceeded {
                resource: CapacityResource::WorkingSet,
                ..
            }
        ),
        "expected WorkingSet capacity error, got {error:?}"
    );
    assert_eq!(calls, 1);
    assert_eq!(budget.usage(), (index_bytes, 0));
    drop(index);
    assert_eq!(budget.usage(), (0, 0));
}

#[test]
fn reservations_are_live_during_the_callback() {
    let (left, right) = duplicate_key_tables();
    let keys = bind(&[key("K", "K")], &left, &right);
    let columns = resolve("R", &left, &right, &["K"]).unwrap();
    let budget = Budget::default();
    let index = RightIndex::build(&keys, &right, &budget).unwrap();
    let mut inside = 0;
    for_each_span::<EvaluationError>(
        &index,
        &keys,
        JoinType::Inner,
        &columns,
        &left,
        &right,
        &budget,
        |_| {
            inside = budget.usage().0;
            Ok(())
        },
    )
    .unwrap();
    assert!(inside > 0);
    drop(index);
    assert_eq!(budget.usage(), (0, 0));
}

/// Right views bound once serve every left batch: the shared bind
/// gathers the same pairs and values as per-batch binding, holds its
/// working reservation for the join's lifetime, and releases it on
/// drop. A rejected bind leaves no reservation.
#[test]
fn right_views_bound_once_cover_all_left_batches() {
    let (left, right) = joined_spec_tables();
    let keys = bind(&[key("K", "K")], &left, &right);
    let columns = resolve("R", &left, &right, &["K", "R.V", "N"]).unwrap();
    let index = RightIndex::build(&keys, &right, &Budget::default()).unwrap();
    let budget = Budget::default();

    // Baseline: right views rebound per left batch inside `gather_all`.
    let baseline = gather_all(
        &columns,
        &index,
        &keys,
        JoinType::Left,
        &left,
        &right,
        &budget,
    );

    // One shared bind covers both left batches.
    let right_views = columns.bind_right(&right, &budget).unwrap();
    assert!(
        budget.usage().0 > 0,
        "bound right views hold a working reservation"
    );
    let mut shared = Vec::new();
    let mut global_base = 0;
    for (ordinal, batch) in left.iter().enumerate() {
        let matched = index
            .match_batch(&keys, JoinType::Left, batch, ordinal, global_base, &budget)
            .unwrap();
        global_base += batch.num_rows();
        if matched.rows().is_empty() {
            continue;
        }
        shared.push(
            columns
                .gather(batch, &right_views, matched.rows(), &budget)
                .unwrap()
                .batch()
                .clone(),
        );
    }
    assert_eq!(baseline.len(), shared.len());
    for (before, after) in baseline.iter().zip(&shared) {
        assert_eq!(strings(before, "K"), strings(after, "K"));
        assert_eq!(strings(before, "R.V"), strings(after, "R.V"));
        assert_eq!(ints(before, "N"), ints(after, "N"));
    }
    drop(shared);
    drop(right_views);
    assert_eq!(budget.usage().0, 0, "the right-view reservation releases");

    // A zero working limit rejects the bind and retains nothing.
    let zero = Budget::new(Some(0), None);
    assert!(columns.bind_right(&right, &zero).is_err());
    assert_eq!(zero.usage(), (0, 0));
}

/// `take_source_outcome` rebases a per-row result on the pair's
/// origin: `None` is `Skip`, `Constant` answers every row, per-batch
/// outcomes index by `(batch_ordinal, row_in_batch)`, and a missing
/// position is `RowAlignment`.
#[test]
fn take_source_outcome_rebases_per_origin() {
    use crate::check::table_checks::{TableLeafOutcomes, WholeTableOutcomes};

    let origin = |batch_ordinal, row_in_batch| RowOrigin {
        batch_ordinal,
        row_in_batch,
        global_row: 0,
    };
    let outcomes = WholeTableOutcomes::Columns(TableLeafOutcomes::unchecked(vec![
        vec![RowOutcome::Pass, RowOutcome::Fail],
        vec![RowOutcome::Fail],
    ]));
    assert_eq!(
        take_source_outcome(&outcomes, Some(origin(0, 1))).unwrap(),
        RowOutcome::Fail
    );
    assert_eq!(
        take_source_outcome(&outcomes, Some(origin(1, 0))).unwrap(),
        RowOutcome::Fail
    );
    assert_eq!(
        take_source_outcome(&outcomes, None).unwrap(),
        RowOutcome::Skip
    );
    assert!(matches!(
        take_source_outcome(&outcomes, Some(origin(1, 5))),
        Err(EvaluationError::RowAlignment { .. })
    ));
    assert!(matches!(
        take_source_outcome(&outcomes, Some(origin(3, 0))),
        Err(EvaluationError::RowAlignment { .. })
    ));

    let constant = WholeTableOutcomes::Constant(RowOutcome::Fail);
    assert_eq!(
        take_source_outcome(&constant, Some(origin(9, 9))).unwrap(),
        RowOutcome::Fail
    );
    assert_eq!(
        take_source_outcome(&constant, None).unwrap(),
        RowOutcome::Skip
    );
}

#[test]
fn gather_decimal_projection_preserves_values_and_charges_16_bytes_per_row() {
    let key_type = DataType::Decimal128(10, 0);
    let value_type = DataType::Decimal128(10, 2);
    let key_array = |values: Vec<Option<i128>>, precision: u8, scale: i8| -> ArrayRef {
        Arc::new(
            Decimal128Array::from(values)
                .with_precision_and_scale(precision, scale)
                .unwrap(),
        )
    };
    let left = vec![batch(
        vec![Field::new("K", key_type.clone(), true)],
        vec![key_array(vec![Some(1)], 10, 0)],
    )];
    let right = vec![batch(
        vec![
            Field::new("K", key_type, true),
            Field::new("D", value_type.clone(), true),
        ],
        vec![
            key_array(vec![Some(1); 5], 10, 0),
            key_array(vec![Some(100), Some(120), None, Some(0), Some(-150)], 10, 2),
        ],
    )];
    let keys = bind(&[key("K", "K")], &left, &right);
    let columns = resolve("R", &left, &right, &["R.D"]).unwrap();
    let index = RightIndex::build(&keys, &right, &Budget::default()).unwrap();
    let matched = index
        .match_batch(&keys, JoinType::Inner, &left[0], 0, 0, &Budget::default())
        .unwrap();
    assert_eq!(matched.rows().len(), 5);
    let right_views = columns.bind_right(&right, &Budget::default()).unwrap();

    let align = |n: usize| (n + 63) & !63;
    let decimal_reservation = GATHER_COLUMN_OVERHEAD + align(5usize.div_ceil(8)) + align(5 * 16);
    let eight_byte_reservation = GATHER_COLUMN_OVERHEAD + align(5usize.div_ceil(8)) + align(5 * 8);
    assert!(eight_byte_reservation < decimal_reservation);

    let tight = Budget::new(Some(decimal_reservation - 1), None);
    let error = columns
        .gather(&left[0], &right_views, matched.rows(), &tight)
        .err()
        .unwrap();
    assert!(matches!(
        error,
        EvaluationError::CapacityExceeded {
            resource: CapacityResource::WorkingSet,
            ..
        }
    ));
    assert_eq!(tight.usage(), (0, 0));

    let exact = Budget::new(Some(decimal_reservation), None);
    let joined = columns
        .gather(&left[0], &right_views, matched.rows(), &exact)
        .unwrap();
    let values = joined
        .batch()
        .column(0)
        .as_any()
        .downcast_ref::<Decimal128Array>()
        .unwrap()
        .iter()
        .collect::<Vec<_>>();
    assert_eq!(
        values,
        vec![Some(100), Some(120), None, Some(0), Some(-150)]
    );
    assert_eq!(joined.batch().schema().field(0).data_type(), &value_type);
}

#[test]
fn dynamic_link_text_uses_width_and_decimal_canonical_form() {
    let float32: ArrayRef = Arc::new(Float32Array::from(vec![Some(0.1), Some(1.0), Some(-0.0)]));
    let decimal: ArrayRef = Arc::new(
        Decimal128Array::from(vec![Some(120), Some(100), Some(0)])
            .with_precision_and_scale(10, 2)
            .unwrap(),
    );
    let render = |array: &ArrayRef, row: usize| {
        super::cells::cell_text(array.as_ref(), row)
            .unwrap()
            .map(|text| text.into_owned())
    };
    assert_eq!(render(&float32, 0).as_deref(), Some("0.1"));
    assert_eq!(render(&float32, 1).as_deref(), Some("1"));
    assert_eq!(render(&float32, 2).as_deref(), Some("0"));
    assert_eq!(render(&decimal, 0).as_deref(), Some("1.2"));
    assert_eq!(render(&decimal, 1).as_deref(), Some("1"));
    assert_eq!(render(&decimal, 2).as_deref(), Some("0"));
}

#[test]
fn child_numeric_reference_uses_canonical_exact_text() {
    fn child_case(idvarval: &str, numeric: ArrayRef) -> bool {
        let parent_batch = batch(
            vec![
                Field::new("STUDYID", DataType::Utf8, true),
                Field::new("USUBJID", DataType::Utf8, true),
                Field::new("AESEQ", numeric.data_type().clone(), true),
            ],
            vec![
                string_column(&DataType::Utf8, &[Some("S")]),
                string_column(&DataType::Utf8, &[Some("01")]),
                numeric,
            ],
        );
        let parents_input = vec![parent_batch];
        let meta = engine::validate_table(&parents_input).unwrap();
        let mut permit = Budget::default().reserve_working(0).unwrap();
        let parent = crate::matching::child::bind_parent(
            &parents_input,
            &meta,
            &["AESEQ"].into_iter().collect(),
            &mut permit,
        )
        .unwrap();
        let text = |value: &str| StringArray::from(vec![Some(value)]);
        let rdomain = text("AE");
        let idvar = text("AESEQ");
        let idvarval = text(idvarval);
        let study = text("S");
        let subject = text("01");
        let slots = [("AE".to_string(), 0)].into_iter().collect();
        crate::matching::child::child_mismatch(
            (
                &rdomain as &dyn arrow_array::Array,
                &idvar,
                &idvarval,
                &study,
                &subject,
            ),
            0,
            std::slice::from_ref(&parent),
            &slots,
        )
        .unwrap()
    }

    let float_one: ArrayRef = Arc::new(Float32Array::from(vec![Some(1.0)]));
    assert!(!child_case("1", float_one.clone()));
    assert!(child_case("01", float_one));

    let decimal_one: ArrayRef = Arc::new(
        Decimal128Array::from(vec![Some(100)])
            .with_precision_and_scale(10, 2)
            .unwrap(),
    );
    assert!(!child_case("1", decimal_one.clone()));
    assert!(child_case("01", decimal_one));
}
