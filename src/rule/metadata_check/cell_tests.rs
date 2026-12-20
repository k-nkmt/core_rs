use super::*;
use arrow_array::{Array, StringArray};
use arrow_schema::{DataType, Field, Schema};

fn projected_schema() -> SchemaRef {
    Arc::new(Schema::new(vec![
        Field::new("variable_name", DataType::Utf8, false),
        Field::new("variable_value", DataType::Utf8, true),
        Field::new("row_number", DataType::Int64, false),
    ]))
}

/// The working reservation is the exact projected buffer total —
/// one byte below it rejects with `CapacityExceeded`, and the exact
/// bytes build the three fixed cell columns.
#[test]
fn project_column_reserves_exact_buffers() {
    let schema = projected_schema();
    let column: ArrayRef = Arc::new(StringArray::from(vec![Some("x"), None, Some("y")]));
    let project = |budget: &Budget| project_column(column.clone(), "AEDUR", 0, 3, &schema, budget);

    let budget = Budget::default();
    let (batch, permit) = project(&budget).unwrap();
    let needed = budget.usage().0;
    assert!(needed > 0);
    drop(permit);
    assert_eq!(batch.num_columns(), 3);
    let names = batch
        .column(0)
        .as_any()
        .downcast_ref::<StringArray>()
        .unwrap();
    for row in 0..3 {
        assert_eq!(names.value(row), "AEDUR");
    }
    let rows = batch
        .column(2)
        .as_any()
        .downcast_ref::<Int64Array>()
        .unwrap();
    assert_eq!(rows.iter().collect::<Vec<_>>(), [Some(1), Some(2), Some(3)]);
    drop(batch);

    let exact = Budget::new(Some(needed), None);
    assert!(project(&exact).is_ok());
    let below = Budget::new(Some(needed - 1), None);
    assert!(matches!(
        project(&below),
        Err(EvaluationError::CapacityExceeded { .. })
    ));
}

/// A repeated variable-name payload wider than one Utf8 column's
/// i32 bound fails before any builder or reservation.
#[test]
fn project_column_name_payload_overflow_rejects_before_allocating() {
    let schema = projected_schema();
    let column: ArrayRef = Arc::new(StringArray::from(vec![Some("x")]));
    let budget = Budget::default();
    let rows = i32::MAX as usize + 1;
    assert!(matches!(
        project_column(column, "A", 0, rows, &schema, &budget),
        Err(EvaluationError::CapacityExceeded { .. })
    ));
    assert_eq!(budget.usage().0, 0);
}
