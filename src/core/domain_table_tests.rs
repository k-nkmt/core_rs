use super::*;
use arrow_array::{ArrayRef, Decimal128Array, RecordBatch};
use arrow_schema::{DataType, Field, Schema};
use std::sync::Arc;

fn decimal_batch(scale: i8, values: Vec<Option<i128>>) -> RecordBatch {
    let schema = Arc::new(Schema::new(vec![Field::new(
        "AMOUNT",
        DataType::Decimal128(38, scale),
        true,
    )]));
    let array: ArrayRef = Arc::new(
        Decimal128Array::from(values)
            .with_precision_and_scale(38, scale)
            .unwrap(),
    );
    if array.len() == 0 {
        RecordBatch::new_empty(schema)
    } else {
        RecordBatch::try_new(schema, vec![array]).unwrap()
    }
}

#[test]
fn decimal128_split_scales_align_losslessly_including_zero_row_fragments() {
    let empty = decimal_batch(0, Vec::new());
    let scale1 = decimal_batch(1, vec![Some(12), None]);
    let scale3 = decimal_batch(3, vec![Some(1234)]);
    let empty_entry = DatasetEntry::new("empty");
    let scale1_entry = DatasetEntry::new("scale1");
    let scale3_entry = DatasetEntry::new("scale3");
    let table = domain_table(
        &[
            (&empty_entry, std::slice::from_ref(&empty)),
            (&scale1_entry, std::slice::from_ref(&scale1)),
            (&scale3_entry, std::slice::from_ref(&scale3)),
        ],
        Some("LB"),
        None,
        &Budget::default(),
    )
    .unwrap();
    let schema = table.batches()[0].schema();
    assert_eq!(schema.fields()[0].data_type(), &DataType::Decimal128(38, 3));
    let merged1 = table.batches()[1]
        .column(0)
        .as_any()
        .downcast_ref::<Decimal128Array>()
        .unwrap();
    assert_eq!(merged1.value(0), 1200);
    assert!(merged1.is_null(1));
    let merged3 = table.batches()[2]
        .column(0)
        .as_any()
        .downcast_ref::<Decimal128Array>()
        .unwrap();
    assert_eq!(merged3.value(0), 1234);
}

#[test]
fn decimal128_scale_alignment_reports_overflow_with_column_name() {
    let large = decimal_batch(0, vec![Some(99)]);
    let scale38 = decimal_batch(38, vec![Some(1)]);
    let large_entry = DatasetEntry::new("large");
    let scale38_entry = DatasetEntry::new("scale38");
    let error = domain_table(
        &[
            (&large_entry, std::slice::from_ref(&large)),
            (&scale38_entry, std::slice::from_ref(&scale38)),
        ],
        Some("LB"),
        None,
        &Budget::default(),
    )
    .err()
    .expect("decimal scale overflow must fail");
    let EvaluationError::IncompatibleTypes { reason } = error else {
        panic!("expected incompatible types");
    };
    assert!(reason.contains("AMOUNT"));
    assert!(reason.contains("overflows Decimal128(38, 38)"));
}
