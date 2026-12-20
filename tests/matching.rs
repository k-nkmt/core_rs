//! matching integration tests.

mod common;

#[path = "matching/basic_match.rs"]
mod basic_match;
#[path = "matching/child_matches.rs"]
mod child_matches;
#[path = "matching/matched_dy.rs"]
mod matched_dy;
#[path = "matching/relrec_matches.rs"]
mod relrec_matches;
#[path = "matching/supp_matches.rs"]
mod supp_matches;
#[path = "matching/trial_arm_order.rs"]
mod trial_arm_order;
