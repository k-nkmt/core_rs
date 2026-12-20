//! Internal tests for Domain Presence: three-valued Boolean `holds`
//! semantics over the inventory and output projection of domain names
//! into file references.

use crate::check::domain_presence::{
    DomainCondition, DomainFile, DomainOutput, ProjectionError, project_output,
};
use crate::core::dataset::{DatasetEntry, Inventory};
use std::collections::HashMap;

/// The projection helper's per-name walk — the evaluator projects
/// names one at a time since `$id` outputs interleave with domains.
fn project_outputs<'n, 'a>(
    names: &'n [String],
    inventory: &Inventory<'a>,
) -> Result<Vec<DomainOutput<'n, 'a>>, ProjectionError> {
    names
        .iter()
        .enumerate()
        .map(|(index, name)| project_output(name, index, inventory))
        .collect()
}

fn inventory<'a>(entries: &'a [DatasetEntry<'a>]) -> Inventory<'a> {
    Inventory::from_entries(entries).unwrap()
}

/// The CORE-900001 shape: `all(exists("MS"), not_exists("MB"))`.
fn core_188() -> DomainCondition {
    DomainCondition::all(vec![
        DomainCondition::exists("MS"),
        DomainCondition::not_exists("MB"),
    ])
}

/// An entry whose domain is irrelevant to the condition under test.
fn unrelated() -> DatasetEntry<'static> {
    DatasetEntry::new("t").with_domain("XX")
}

#[test]
fn core_188_holds_only_when_ms_present_and_mb_absent() {
    // MS only: holds.
    let entries = [unrelated(), DatasetEntry::new("ms").with_domain("MS")];
    assert_eq!(
        core_188().holds(&inventory(&entries), &HashMap::new()),
        Some(true)
    );

    // MS and MB: does not hold.
    let entries = [
        unrelated(),
        DatasetEntry::new("ms").with_domain("MS"),
        DatasetEntry::new("mb").with_domain("MB"),
    ];
    assert_eq!(
        core_188().holds(&inventory(&entries), &HashMap::new()),
        Some(false)
    );

    // MB only: does not hold.
    let entries = [unrelated(), DatasetEntry::new("mb").with_domain("MB")];
    assert_eq!(
        core_188().holds(&inventory(&entries), &HashMap::new()),
        Some(false)
    );
}

#[test]
fn boolean_group_semantics() {
    let entries = [unrelated(), DatasetEntry::new("ms").with_domain("MS")];
    let inventory = inventory(&entries);
    let ms = || DomainCondition::exists("MS");
    let mb = || DomainCondition::exists("MB");

    assert_eq!(
        DomainCondition::all(vec![ms(), DomainCondition::not(mb())])
            .holds(&inventory, &HashMap::new()),
        Some(true)
    );
    assert_eq!(
        DomainCondition::all(vec![ms(), mb()]).holds(&inventory, &HashMap::new()),
        Some(false)
    );
    assert_eq!(
        DomainCondition::any(vec![ms(), mb()]).holds(&inventory, &HashMap::new()),
        Some(true)
    );
    assert_eq!(
        DomainCondition::any(vec![mb(), mb()]).holds(&inventory, &HashMap::new()),
        Some(false)
    );
    assert_eq!(
        DomainCondition::not(mb()).holds(&inventory, &HashMap::new()),
        Some(true)
    );
    assert_eq!(
        DomainCondition::not(ms()).holds(&inventory, &HashMap::new()),
        Some(false)
    );
    assert_eq!(
        DomainCondition::not_exists("MB").holds(&inventory, &HashMap::new()),
        Some(true)
    );
    assert_eq!(
        DomainCondition::not_exists("MS").holds(&inventory, &HashMap::new()),
        Some(false)
    );
}

#[test]
fn null_boolean_operation_is_a_definite_equality_nonmatch() {
    let entries = [unrelated()];
    let inventory = inventory(&entries);
    let mut booleans = HashMap::new();
    booleans.insert("$flag".to_string(), (None, ""));

    assert_eq!(
        DomainCondition::operation_equals("$flag", true).holds(&inventory, &booleans),
        Some(false)
    );
    assert_eq!(
        DomainCondition::operation_equals("$flag", false).holds(&inventory, &booleans),
        Some(false)
    );

    booleans.insert("$flag".to_string(), (Some(true), ""));
    assert_eq!(
        DomainCondition::operation_equals("$flag", true).holds(&inventory, &booleans),
        Some(true)
    );
}

/// A submitted entry without domain metadata makes an absent domain
/// undecidable — a match `name` or an unknown domain can hide the
/// domain under test, so nothing is confirmed absent.
#[test]
fn unknown_domain_entries_make_conditions_undecidable() {
    // "x" carries no domain; "other" is named MB but lists domain LB.
    let entries = [
        DatasetEntry::new("ms").with_domain("MS"),
        DatasetEntry::new("other").with_name("MB").with_domain("LB"),
        DatasetEntry::new("x"),
    ];
    let inventory = inventory(&entries);
    let ms = || DomainCondition::exists("MS");
    let mb = || DomainCondition::exists("MB");

    // A known match confirms presence even with unknown entries.
    assert_eq!(ms().holds(&inventory, &HashMap::new()), Some(true));
    // No confirmed presence: name "MB" and the domain-less "x" could
    // still list MB, so absence is undecidable.
    assert_eq!(mb().holds(&inventory, &HashMap::new()), None);
    assert_eq!(
        DomainCondition::not_exists("MB").holds(&inventory, &HashMap::new()),
        None
    );
    // Negation preserves the unknown.
    assert_eq!(
        DomainCondition::not(mb()).holds(&inventory, &HashMap::new()),
        None
    );
    // `all`: a definite false dominates the unknown.
    assert_eq!(
        DomainCondition::all(vec![DomainCondition::not(ms()), mb()])
            .holds(&inventory, &HashMap::new()),
        Some(false)
    );
    // `any`: a definite true dominates the unknown.
    assert_eq!(
        DomainCondition::any(vec![ms(), mb()]).holds(&inventory, &HashMap::new()),
        Some(true)
    );
    // With no dominating child the group stays undecidable.
    assert_eq!(
        DomainCondition::all(vec![ms(), mb()]).holds(&inventory, &HashMap::new()),
        None
    );
    assert_eq!(
        DomainCondition::any(vec![mb(), DomainCondition::not_exists("ZZ")])
            .holds(&inventory, &HashMap::new()),
        None
    );
}

#[test]
fn project_outputs_maps_domains_to_files() {
    let entries = [
        unrelated(),
        DatasetEntry::new("ms-id")
            .with_domain("MS")
            .with_file_name("ms.xpt"),
    ];
    let inventory = inventory(&entries);
    let names = vec!["MS".to_string(), "MB".to_string()];
    let outputs = project_outputs(&names, &inventory).unwrap();
    assert_eq!(
        outputs,
        vec![
            DomainOutput {
                name: "MS",
                file: Some(DomainFile {
                    file_name: "ms.xpt",
                    dataset_id: "ms-id",
                }),
            },
            DomainOutput {
                name: "MB",
                file: None,
            },
        ]
    );
}

#[test]
fn project_outputs_reports_unknown_domain_with_index() {
    let entries = [
        DatasetEntry::new("ms-id")
            .with_domain("MS")
            .with_file_name("ms.xpt"),
        DatasetEntry::new("x"),
    ];
    let inventory = inventory(&entries);
    let names = vec!["MS".to_string(), "MB".to_string()];
    assert_eq!(
        project_outputs(&names, &inventory),
        Err(ProjectionError::UnknownDomain {
            index: 1,
            domain: "MB".to_string(),
        })
    );
}

#[test]
fn project_outputs_reports_missing_file_name_with_index() {
    let entries = [
        unrelated(),
        DatasetEntry::new("ms-id").with_domain("MS"),
        DatasetEntry::new("mb-id")
            .with_domain("MB")
            .with_file_name("mb.xpt"),
    ];
    let inventory = inventory(&entries);
    // The earlier output succeeds but the error is still returned.
    let names = vec!["MB".to_string(), "MS".to_string()];
    assert_eq!(
        project_outputs(&names, &inventory),
        Err(ProjectionError::MissingFileName {
            index: 1,
            domain: "MS".to_string(),
            dataset_id: "ms-id".to_string(),
        })
    );
}

#[test]
fn project_outputs_reports_ambiguous_with_index() {
    let entries = [
        unrelated(),
        DatasetEntry::new("a").with_domain("MB"),
        DatasetEntry::new("b").with_domain("MB"),
    ];
    let inventory = inventory(&entries);
    let names = vec!["MS".to_string(), "MB".to_string()];
    assert_eq!(
        project_outputs(&names, &inventory),
        Err(ProjectionError::Ambiguous {
            index: 1,
            domain: "MB".to_string(),
        })
    );
}
