use super::*;
use crate::core::budget::Budget;
use crate::rule::{DatasetContributor, DatasetOutputValue};
use std::sync::Arc;

fn origin(row: usize) -> crate::RowOrigin {
    crate::RowOrigin {
        batch_ordinal: 0,
        row_in_batch: row,
        global_row: row,
    }
}

fn output(rows: Vec<crate::RowOrigin>) -> DatasetOutputValue {
    DatasetOutputValue {
        name: Arc::from("variable_value"),
        value: String::new(),
        contributions: vec![DatasetContributor {
            value: Arc::from("OK"),
            rows,
            source_dataset_id: None,
        }],
        source_dataset_id: None,
    }
}

fn boundary_inputs() -> Vec<Vec<DatasetOutputValue>> {
    let first_rows = (0..65_536).map(origin).collect();
    let duplicate_and_new_rows = vec![origin(0), origin(65_536)];
    vec![
        vec![output(first_rows)],
        vec![output(duplicate_and_new_rows)],
    ]
}

fn merge_with_budget(
    budget: &Budget,
) -> Result<
    (
        Vec<DatasetOutputValue>,
        crate::core::budget::ResultPermit,
        WorkingPermit,
    ),
    (ExecutionStatus, RuleDiagnostic),
> {
    let mut result_permit = budget
        .reserve_result_owned(0)
        .map_err(|error| (status_of(&error), (&error).into()))?;
    let mut temp_permit = budget
        .reserve_working(0)
        .map_err(|error| (status_of(&error), (&error).into()))?;
    let merged =
        merge_cell_dataset_outputs(boundary_inputs(), &mut result_permit, &mut temp_permit)?;
    Ok((merged, result_permit, temp_permit))
}

#[test]
fn merge_uses_exact_row_capacity_at_a_power_of_two_boundary() {
    let budget = Budget::default();
    let (merged, result_permit, temp_permit) = merge_with_budget(&budget).unwrap();
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].value(), "OK");
    assert_eq!(merged[0].contributions().len(), 1);
    let rows = &merged[0].contributions()[0].rows;
    assert_eq!(rows.len(), 65_537);
    assert_eq!(rows.capacity(), rows.len());
    assert_eq!(rows[0].global_row, 0);
    assert_eq!(rows[65_536].global_row, 65_536);
    let result_bytes = budget.usage().1;
    assert!(result_bytes > 0);
    drop(merged);
    drop(result_permit);
    drop(temp_permit);
    assert_eq!(budget.usage(), (0, 0));

    let tight = Budget::new(None, Some(result_bytes));
    let (merged, result_permit, temp_permit) = merge_with_budget(&tight).unwrap();
    assert_eq!(merged[0].contributions()[0].rows.len(), 65_537);
    drop(merged);
    drop(result_permit);
    drop(temp_permit);
    assert_eq!(tight.usage(), (0, 0));

    let insufficient = Budget::new(None, Some(result_bytes - 1));
    let Err(error) = merge_with_budget(&insufficient) else {
        panic!("one byte short must fail")
    };
    assert!(
        error.1.message.contains("result set capacity exceeded"),
        "{:?}",
        error.1
    );
    assert_eq!(insufficient.usage(), (0, 0));
}
