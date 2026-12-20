//! Internal tests for the dataset inventory: validation of the
//! submitted list and order-independent resolution by match name and
//! domain code.

use crate::core::dataset::{DatasetEntry, Inventory, InventoryError, Resolution};

#[test]
fn duplicate_id_is_an_error() {
    let entries = [DatasetEntry::new("a"), DatasetEntry::new("a")];
    let error = Inventory::from_entries(&entries).unwrap_err();
    assert_eq!(
        error,
        InventoryError::DuplicateId {
            id: "a".to_string()
        }
    );
    assert!(error.to_string().contains("\"a\""));
}

#[test]
fn name_and_domain_do_not_cross() {
    let entries = [
        DatasetEntry::new("t"),
        DatasetEntry::new("m").with_name("MB"),
    ];
    let inventory = Inventory::from_entries(&entries).unwrap();
    // A match name is never a domain, and a domain is never a name.
    assert_eq!(inventory.by_domain("MB"), Resolution::Missing);
    let entries = [
        DatasetEntry::new("t"),
        DatasetEntry::new("m").with_domain("MB"),
    ];
    let inventory = Inventory::from_entries(&entries).unwrap();
    assert_eq!(inventory.by_name("MB"), Resolution::Missing);
}

#[test]
fn resolution_distinguishes_missing_unique_ambiguous() {
    let entries = [
        DatasetEntry::new("t"),
        DatasetEntry::new("a").with_domain("MB"),
        DatasetEntry::new("b").with_domain("MB"),
        DatasetEntry::new("c").with_domain("MS"),
    ];
    let inventory = Inventory::from_entries(&entries).unwrap();
    assert_eq!(inventory.by_domain("LB"), Resolution::Missing);
    assert_eq!(
        inventory.by_domain("MS"),
        Resolution::Unique(DatasetEntry::new("c").with_domain("MS"))
    );
    assert_eq!(inventory.by_domain("MB"), Resolution::Ambiguous);
    assert!(inventory.has_domain("MB"));
    assert!(!inventory.has_domain("LB"));
}

#[test]
fn entries_without_the_field_never_match() {
    let entries = [
        DatasetEntry::new("t"),
        DatasetEntry::new("a"),
        DatasetEntry::new("b").with_name("MB"),
    ];
    let inventory = Inventory::from_entries(&entries).unwrap();
    assert_eq!(inventory.by_domain("MB"), Resolution::Missing);
    assert!(!inventory.has_domain("MB"));
}

#[test]
fn resolution_is_order_independent() {
    let pool = [
        DatasetEntry::new("t").with_domain("MB"),
        DatasetEntry::new("a").with_domain("MB"),
        DatasetEntry::new("b").with_domain("MS").with_name("MS"),
    ];
    for permutation in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let entries: Vec<_> = permutation.iter().map(|&i| pool[i]).collect();
        let inventory = Inventory::from_entries(&entries).unwrap();
        assert_eq!(inventory.by_domain("MB"), Resolution::Ambiguous);
        assert_eq!(
            inventory.by_domain("MS"),
            Resolution::Unique(DatasetEntry::new("b").with_domain("MS").with_name("MS"))
        );
        assert_eq!(inventory.by_name("MB"), Resolution::Missing);
        assert!(inventory.has_domain("MB"));
    }
}
