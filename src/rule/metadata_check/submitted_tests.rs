use super::*;
use arrow_array::{Int64Array, LargeStringArray, StringArray};
use std::collections::HashMap;

/// A nullable field carrying `length` metadata when given.
fn field(name: &str, data_type: DataType, length: Option<&str>) -> Field {
    let field = Field::new(name, data_type, true);
    match length {
        Some(length) => {
            field.with_metadata(HashMap::from([("length".to_string(), length.to_string())]))
        }
        None => field,
    }
}

/// A two-batch source exercising declared vs missing lengths,
/// a numeric column, all-null vs empty text, and a multi-byte
/// cell — `AETERM`, `AESEQ` (`Num`), `AEOTH`, `AEALL`,
/// `AEEMP`.
fn source() -> (Arc<Schema>, Vec<RecordBatch>) {
    let schema = Arc::new(Schema::new(vec![
        field("AETERM", DataType::Utf8, Some("10")),
        field("AESEQ", DataType::Int64, Some("5")),
        field("AEOTH", DataType::LargeUtf8, None),
        field("AEALL", DataType::Utf8, Some("0")),
        field("AEEMP", DataType::Utf8View, None),
    ]));
    let batches = vec![
        RecordBatch::try_new(
            schema.clone(),
            vec![
                Arc::new(StringArray::from(vec![Some("RASH"), None])),
                Arc::new(Int64Array::from(vec![Some(1), Some(2)])),
                Arc::new(LargeStringArray::from(vec![Some(""), Some("fever")])),
                Arc::new(StringArray::from(vec![None::<&str>, None])),
                Arc::new(arrow_array::StringViewArray::from(vec![Some(""), Some("")])),
            ],
        )
        .expect("test batch"),
        RecordBatch::try_new(
            schema.clone(),
            vec![
                Arc::new(StringArray::from(vec![Some(
                    "\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}",
                )])),
                Arc::new(Int64Array::from(vec![Some(3)])),
                Arc::new(LargeStringArray::from(vec![Some("ab")])),
                Arc::new(StringArray::from(vec![None::<&str>])),
                Arc::new(arrow_array::StringViewArray::from(vec![Some("")])),
            ],
        )
        .expect("test batch"),
    ];
    (schema, batches)
}

fn text(batch: &RecordBatch, column: usize, row: usize) -> Option<String> {
    let array = batch
        .column(column)
        .as_any()
        .downcast_ref::<StringArray>()
        .expect("a Utf8 summary column");
    (!array.is_null(row)).then(|| array.value(row).to_string())
}

fn integer(batch: &RecordBatch, column: usize, row: usize) -> Option<i64> {
    let array = batch
        .column(column)
        .as_any()
        .downcast_ref::<Int64Array>()
        .expect("an Int64 summary column");
    (!array.is_null(row)).then(|| array.value(row))
}

#[test]
fn projects_schema_ordered_summary_rows() {
    let (_schema, batches) = source();
    let summary =
        project_variable_lengths(DatasetEntry::new("ae.xpt"), &batches, &Budget::default())
            .expect("the projection succeeds")
            .expect("a non-empty table summarizes");
    assert_eq!(summary.dataset_id, "ae.xpt");
    let batch = &summary.batch;
    assert_eq!(batch.num_rows(), 5);
    assert_eq!(
        batch
            .schema()
            .fields()
            .iter()
            .map(|field| field.name().as_str())
            .collect::<Vec<_>>(),
        [
            "variable_name",
            "variable_data_type",
            "variable_length",
            "variable_max_value_length"
        ]
    );
    for (row, (name, data_type, length, maximum)) in [
        ("AETERM", Some("Char"), Some(10), Some(5)),
        ("AESEQ", Some("Num"), Some(5), None),
        ("AEOTH", Some("Char"), None, Some(5)),
        ("AEALL", Some("Char"), Some(0), None),
        ("AEEMP", Some("Char"), None, Some(0)),
    ]
    .iter()
    .enumerate()
    {
        assert_eq!(text(batch, 0, row).as_deref(), Some(*name));
        assert_eq!(text(batch, 1, row).as_deref(), *data_type);
        assert_eq!(integer(batch, 2, row), *length);
        assert_eq!(integer(batch, 3, row), *maximum);
    }
}

#[test]
fn separate_sources_keep_their_own_rows() {
    // The same `AETERM` name in two datasets: each table
    // reports its own declared length and measured maximum —
    // T6 decides how the rows combine.
    let schema_a = Arc::new(Schema::new(vec![field(
        "AETERM",
        DataType::Utf8,
        Some("10"),
    )]));
    let schema_b = Arc::new(Schema::new(vec![field(
        "AETERM",
        DataType::Utf8,
        Some("20"),
    )]));
    let batches_a = vec![
        RecordBatch::try_new(
            schema_a,
            vec![Arc::new(StringArray::from(vec![Some("RASH")]))],
        )
        .expect("test batch"),
    ];
    let batches_b = vec![
        RecordBatch::try_new(schema_b, vec![Arc::new(StringArray::from(vec![Some("x")]))])
            .expect("test batch"),
    ];
    let summary_a =
        project_variable_lengths(DatasetEntry::new("ae.xpt"), &batches_a, &Budget::default())
            .expect("projection a")
            .expect("summary a");
    let summary_b =
        project_variable_lengths(DatasetEntry::new("lb.xpt"), &batches_b, &Budget::default())
            .expect("projection b")
            .expect("summary b");
    assert_eq!(summary_a.dataset_id, "ae.xpt");
    assert_eq!(summary_b.dataset_id, "lb.xpt");
    assert_eq!(integer(&summary_a.batch, 2, 0), Some(10));
    assert_eq!(integer(&summary_a.batch, 3, 0), Some(4));
    assert_eq!(integer(&summary_b.batch, 2, 0), Some(20));
    assert_eq!(integer(&summary_b.batch, 3, 0), Some(1));
}

#[test]
fn zero_row_and_zero_batch_inputs() {
    let (schema, _batches) = source();
    let empty = vec![
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(StringArray::from(Vec::<Option<&str>>::new())),
                Arc::new(Int64Array::from(Vec::<Option<i64>>::new())),
                Arc::new(LargeStringArray::from(Vec::<Option<&str>>::new())),
                Arc::new(StringArray::from(Vec::<Option<&str>>::new())),
                Arc::new(arrow_array::StringViewArray::from(
                    Vec::<Option<&str>>::new(),
                )),
            ],
        )
        .expect("test batch"),
    ];
    let summary = project_variable_lengths(DatasetEntry::new("ae.xpt"), &empty, &Budget::default())
        .expect("a zero-row table projects without error");
    assert!(summary.is_none());
    // An empty batch list is an engine error like every table input.
    let result = project_variable_lengths(DatasetEntry::new("ae.xpt"), &[], &Budget::default());
    assert!(matches!(result, Err(VariableLengthError::Evaluation(_))));
}

#[test]
fn pledged_schema_mismatch_errors() {
    let (_schema, batches) = source();
    let other = Schema::new(vec![Field::new("OTHER", DataType::Utf8, true)]);
    let result = project_variable_lengths(
        DatasetEntry::new("ae.xpt").with_schema(&other),
        &batches,
        &Budget::default(),
    );
    assert!(matches!(result, Err(VariableLengthError::SchemaMismatch)));
}

#[test]
fn malformed_declared_length_errors() {
    let schema = Arc::new(Schema::new(vec![field(
        "AETERM",
        DataType::Utf8,
        Some("oops"),
    )]));
    let batches = vec![
        RecordBatch::try_new(schema, vec![Arc::new(StringArray::from(vec![Some("x")]))])
            .expect("test batch"),
    ];
    let result =
        project_variable_lengths(DatasetEntry::new("ae.xpt"), &batches, &Budget::default());
    match result {
        Err(VariableLengthError::InvalidLength(diagnostic)) => {
            assert_eq!(diagnostic.code, "invalid_variable_length");
        }
        _ => panic!("a malformed length fails the projection"),
    }
}

#[test]
fn the_working_permit_lives_with_the_summary() {
    let budget = Budget::default();
    let (_schema, batches) = source();
    assert_eq!(budget.usage().0, 0);
    let summary = project_variable_lengths(DatasetEntry::new("ae.xpt"), &batches, &budget)
        .expect("the projection succeeds")
        .expect("a non-empty table summarizes");
    assert!(budget.usage().0 > 0);
    drop(summary);
    assert_eq!(budget.usage().0, 0);

    // A failed projection leaves nothing reserved.
    let schema = Arc::new(Schema::new(vec![field(
        "AETERM",
        DataType::Utf8,
        Some("x1"),
    )]));
    let bad = vec![
        RecordBatch::try_new(schema, vec![Arc::new(StringArray::from(vec![Some("y")]))])
            .expect("test batch"),
    ];
    assert!(project_variable_lengths(DatasetEntry::new("ae.xpt"), &bad, &budget).is_err());
    assert_eq!(budget.usage().0, 0);
}
