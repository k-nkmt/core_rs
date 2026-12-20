use super::*;

/// Absorbing a working permit transfers ownership of bytes the
/// budget already counts: usage neither increases while both
/// logical allocations live nor leaks when the combined owner drops.
#[test]
fn working_permit_absorb_transfers_without_double_counting() {
    let budget = Budget::default();
    let mut base = budget.reserve_working(10).unwrap();
    let projection = budget.reserve_working(20).unwrap();
    assert_eq!(budget.usage().0, 30);

    base.absorb(projection);
    assert_eq!(budget.usage().0, 30);
    drop(base);
    assert_eq!(budget.usage().0, 0);
}
