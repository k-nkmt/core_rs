//! contracts integration tests.

mod common;

#[path = "contracts/derived_scope.rs"]
mod derived_scope;
#[path = "contracts/programmatic_rule.rs"]
mod programmatic_rule;
#[path = "contracts/scope_use_case.rs"]
mod scope_use_case;

#[path = "contracts/depth.rs"]
mod depth;
#[path = "contracts/errors.rs"]
mod errors;
#[path = "contracts/resources.rs"]
mod resources;
