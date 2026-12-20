//! checks integration tests.

mod common;

#[path = "checks/adjacent_rows.rs"]
mod adjacent_rows;
#[path = "checks/affix_membership.rs"]
mod affix_membership;
#[path = "checks/boolean_equality.rs"]
mod boolean_equality;
#[path = "checks/comparisons.rs"]
mod comparisons;
#[path = "checks/converted_equality.rs"]
mod converted_equality;
#[path = "checks/date_checks.rs"]
mod date_checks;
#[path = "checks/duration_and_interval.rs"]
mod duration_and_interval;
#[path = "checks/enumerated_columns.rs"]
mod enumerated_columns;
#[path = "checks/idvar_visit.rs"]
mod idvar_visit;
#[path = "checks/literal_membership.rs"]
mod literal_membership;
#[path = "checks/numeric_comparison.rs"]
mod numeric_comparison;
#[path = "checks/order_checks.rs"]
mod order_checks;
#[path = "checks/regex_rule.rs"]
mod regex_rule;
#[path = "checks/standalone.rs"]
mod standalone;
#[path = "checks/string_checks.rs"]
mod string_checks;
#[path = "checks/string_comparisons.rs"]
mod string_comparisons;
#[path = "checks/string_complements.rs"]
mod string_complements;
#[path = "checks/string_containment.rs"]
mod string_containment;
#[path = "checks/substrings.rs"]
mod substrings;
#[path = "checks/suffix_equal_to.rs"]
mod suffix_equal_to;
#[path = "checks/table_complements.rs"]
mod table_complements;
#[path = "checks/table_sets.rs"]
mod table_sets;
#[path = "checks/ts_minus.rs"]
mod ts_minus;
#[path = "checks/uniqueness_and_groups.rs"]
mod uniqueness_and_groups;
