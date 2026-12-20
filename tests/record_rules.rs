//! record rules integration tests.

mod common;

#[path = "record_rules/aggregate_date_rules.rs"]
mod aggregate_date_rules;
#[path = "record_rules/composite_group_rules.rs"]
mod composite_group_rules;
#[path = "record_rules/custom_yaml.rs"]
mod custom_yaml;
#[path = "record_rules/decimal_output.rs"]
mod decimal_output;
#[path = "record_rules/group_findings.rs"]
mod group_findings;
#[path = "record_rules/grouped_distinct_rule.rs"]
mod grouped_distinct_rule;
#[path = "record_rules/grouped_record_count.rs"]
mod grouped_record_count;
#[path = "record_rules/max_rules.rs"]
mod max_rules;
#[path = "record_rules/ordered_list_rules.rs"]
mod ordered_list_rules;
#[path = "record_rules/published_numeric_output.rs"]
mod published_numeric_output;
#[path = "record_rules/referenced_domain_variable_names.rs"]
mod referenced_domain_variable_names;
#[path = "record_rules/rule.rs"]
mod rule;
#[path = "record_rules/rule_metadata.rs"]
mod rule_metadata;
#[path = "record_rules/scope_and_boolean_rules.rs"]
mod scope_and_boolean_rules;
#[path = "record_rules/user_outcome.rs"]
mod user_outcome;
