//! operations integration tests.

mod common;

#[path = "operations/composite_group_operations.rs"]
mod composite_group_operations;
#[path = "operations/ct_operations.rs"]
mod ct_operations;
#[path = "operations/define_ct_operations.rs"]
mod define_ct_operations;
#[path = "operations/dictionary_row_operations.rs"]
mod dictionary_row_operations;
#[path = "operations/library_operations.rs"]
mod library_operations;

#[path = "operations/map_operations.rs"]
mod map_operations;
#[path = "operations/operations.rs"]
mod operations;
#[path = "operations/rowaligned_consumption.rs"]
mod rowaligned_consumption;
#[path = "operations/scalar_aggregates.rs"]
mod scalar_aggregates;
#[path = "operations/schema_operations.rs"]
mod schema_operations;
#[path = "operations/split_by_operations.rs"]
mod split_by_operations;
#[path = "operations/standalone_operations.rs"]
mod standalone_operations;
#[path = "operations/variable_length_operations.rs"]
mod variable_length_operations;
