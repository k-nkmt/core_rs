//! submission rules integration tests.

mod common;

#[path = "submission_rules/domain_presence.rs"]
mod domain_presence;
#[path = "submission_rules/stf_rules.rs"]
mod stf_rules;
#[path = "submission_rules/study_findings.rs"]
mod study_findings;
#[path = "submission_rules/study_reference_rules.rs"]
mod study_reference_rules;
#[path = "submission_rules/study_submission_composition.rs"]
mod study_submission_composition;
#[path = "submission_rules/submission.rs"]
mod submission;
