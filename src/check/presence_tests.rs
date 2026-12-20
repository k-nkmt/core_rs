//! Internal tests for list-valued presence leaves.

use crate::check::plan::Plan;
use crate::core::budget::Budget;
use arrow_array::builder::{LargeListBuilder, ListBuilder, StringBuilder};
use arrow_array::{ArrayRef, RecordBatch};
use arrow_schema::{DataType, Field, Schema};
use std::sync::Arc;

fn list_batch(rows: &[Option<Vec<Option<&str>>>], large: bool) -> RecordBatch {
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
    let array = if large {
        build!(LargeListBuilder::new(StringBuilder::new()))
    } else {
        build!(ListBuilder::new(StringBuilder::new()))
    };
    let child = Arc::new(Field::new("item", DataType::Utf8, true));
    let data_type = if large {
        DataType::LargeList(child)
    } else {
        DataType::List(child)
    };
    RecordBatch::try_new(
        Arc::new(Schema::new(vec![Field::new("CELL", data_type, true)])),
        vec![array],
    )
    .unwrap()
}

fn tags(plan: &Plan, batch: &RecordBatch) -> Vec<String> {
    let outcome = plan
        .collect(Some(std::slice::from_ref(batch)), &Budget::default())
        .unwrap();
    outcome
        .chunks()
        .iter()
        .flat_map(|chunk| chunk.iter().map(|value| value.unwrap().to_string()))
        .collect()
}

#[test]
fn empty_and_non_empty_scan_list_cells_by_outer_length() {
    let rows = vec![
        None,
        Some(vec![]),
        Some(vec![Some("")]),
        Some(vec![None]),
        Some(vec![Some("A")]),
    ];
    for large in [false, true] {
        let batch = list_batch(&rows, large);
        assert_eq!(
            tags(&Plan::empty("CELL"), &batch),
            ["fail", "fail", "pass", "pass", "pass"],
            "large={large}"
        );
        assert_eq!(
            tags(&Plan::non_empty("CELL"), &batch),
            ["pass", "pass", "fail", "fail", "fail"],
            "large={large}"
        );
    }
}
