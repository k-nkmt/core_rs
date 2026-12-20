//! Plan depth limits: overly deep Boolean plans are rejected before
//! evaluation, and deep plan graphs are destroyed without recursion.
//! The crash regression runs in a child process so a stack overflow
//! fails the parent test instead of aborting the suite.

use crate::common::*;
use core_rs::{Budget, Column, EvaluationError, Plan};
use std::process::Command;

/// Environment marker distinguishing the child process spawned by
/// `deep_plan_child_process_regression`.
const CHILD_ENV: &str = "CORE_RS_DEPTH_CHILD";

/// Thread stack used for the deep-plan workload: 2 MiB matches the
/// reproduction setup from the depth-safety review.
const CHILD_STACK: usize = 2 * 1024 * 1024;

/// Wraps `plan` in `depth` `Plan::not` nodes.
fn not_chain(plan: Plan, depth: usize) -> Plan {
    (0..depth).fold(plan, |plan, _| Plan::not(plan))
}

/// Child-process workload: build, reject, and drop a 10,000-deep plan
/// on a bounded stack. Runs only under the marker environment
/// variable; a plain `cargo test` invocation returns immediately.
#[test]
fn deep_plan_child_workload() {
    if std::env::var_os(CHILD_ENV).is_none() {
        return;
    }
    let run = std::thread::Builder::new()
        .name("deep-plan".to_string())
        .stack_size(CHILD_STACK)
        .spawn(|| {
            let base = Plan::equal_to(Column::Chunks(vec![utf8(&[])]), scalar_utf8(Some("x")));
            let plan = not_chain(base, 10_000);
            let shared = plan.clone();
            // A result limit of zero would reject any reservation; the
            // depth error must be raised before reservations start.
            let budget = Budget::new(None, Some(0));
            assert!(matches!(
                plan.collect(None, &budget),
                Err(EvaluationError::InvalidDefinition { .. })
            ));
            assert_eq!(budget.usage(), (0, 0));
            // Dropping deep plans — including a shared clone — must
            // not recurse.
            drop(plan);
            drop(shared);

            // A shallow but wide plan evaluates and drops safely: 64
            // `not` wrappers of one shared comparison under `all`
            // (depth 2, width 64).
            let leaf = Plan::not_equal_to(
                Column::Chunks(vec![utf8(&[Some("x")])]),
                scalar_utf8(Some("y")),
            );
            let wide = Plan::all((0..64).map(|_| Plan::not(leaf.clone())));
            let outcome = wide.collect(None, &Budget::default()).unwrap();
            assert_eq!(tags(&outcome), ["pass"]);
            drop(outcome);
            drop(wide);
        })
        .expect("spawn deep-plan thread");
    run.join().expect("deep-plan workload panicked");
}

/// Parent side of the regression: a stack overflow inside the child
/// shows up as a non-zero exit status instead of crashing this suite.
#[test]
fn deep_plan_child_process_regression() {
    let output = Command::new(std::env::current_exe().expect("test executable"))
        .arg("deep_plan_child_workload")
        .arg("--exact")
        .arg("--nocapture")
        .env(CHILD_ENV, "1")
        .output()
        .expect("spawn child test process");
    assert!(
        output.status.success(),
        "deep-plan child failed: status {:?}\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// 32 Boolean nodes on a root-to-leaf path is accepted; 33 is rejected
/// before evaluation — on non-empty input, on valid zero-row input,
/// and ahead of any reservation.
#[test]
fn boolean_depth_boundary() {
    // 32 `not`s invert an even number of times, so the outcome equals
    // the bare comparison's [fail, pass].
    let plan = not_chain(
        Plan::equal_to(
            Column::Chunks(vec![utf8(&[Some("a"), Some("b")])]),
            scalar_utf8(Some("a")),
        ),
        32,
    );
    let outcome = plan.collect(None, &Budget::default()).unwrap();
    assert_eq!(tags(&outcome), ["fail", "pass"]);

    // 33 is one Boolean node over the limit.
    let plan = not_chain(
        Plan::equal_to(
            Column::Chunks(vec![utf8(&[Some("a")])]),
            scalar_utf8(Some("a")),
        ),
        33,
    );
    assert!(matches!(
        plan.collect(None, &Budget::default()),
        Err(EvaluationError::InvalidDefinition { .. })
    ));

    // The same check applies to a valid zero-row input, and it precedes
    // reservations: a zero result limit would fail first otherwise.
    let plan = not_chain(
        Plan::equal_to(Column::Chunks(vec![utf8(&[])]), scalar_utf8(Some("a"))),
        33,
    );
    let budget = Budget::new(None, Some(0));
    assert!(matches!(
        plan.collect(None, &budget),
        Err(EvaluationError::InvalidDefinition { .. })
    ));
    assert_eq!(budget.usage(), (0, 0));
}

/// A rejected plan changes nothing: reservations held by a live
/// outcome keep their baseline.
#[test]
fn rejected_depth_leaves_existing_reservations() {
    let budget = Budget::default();
    let live = Plan::equal_to(
        Column::Chunks(vec![utf8(&[Some("a")])]),
        scalar_utf8(Some("a")),
    )
    .collect(None, &budget)
    .unwrap();
    let baseline = budget.usage();
    assert!(baseline.1 > 0);

    let plan = not_chain(
        Plan::equal_to(
            Column::Chunks(vec![utf8(&[Some("x")])]),
            scalar_utf8(Some("x")),
        ),
        33,
    );
    assert!(matches!(
        plan.collect(None, &budget),
        Err(EvaluationError::InvalidDefinition { .. })
    ));
    assert_eq!(budget.usage(), baseline);
    drop(live);
}

/// A shared subtree is measured by its longest path: `x` fits when
/// reached directly, but through three extra `not`s its deepest leaf
/// exceeds the limit. `x` is listed last so the shallow path is
/// visited before the deeper one.
#[test]
fn shared_subtree_is_measured_by_its_longest_path() {
    let x = not_chain(
        Plan::equal_to(
            Column::Chunks(vec![utf8(&[Some("a")])]),
            scalar_utf8(Some("a")),
        ),
        30,
    );
    let deeper = not_chain(x.clone(), 3);
    let plan = Plan::all([deeper, x]);
    assert!(matches!(
        plan.collect(None, &Budget::default()),
        Err(EvaluationError::InvalidDefinition { .. })
    ));
}
