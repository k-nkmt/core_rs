use super::*;
use crate::check::engine::TableMetadata;
use arrow_schema::{DataType, Field, Schema};

fn table(columns: &[&str]) -> TableMetadata {
    let schema = Schema::new(
        columns
            .iter()
            .map(|name| Field::new(*name, DataType::Utf8, true))
            .collect::<Vec<Field>>(),
    );
    TableMetadata {
        name_to_index: schema
            .fields()
            .iter()
            .enumerate()
            .map(|(index, field)| (field.name().clone(), index))
            .collect(),
        field_types: schema
            .fields()
            .iter()
            .map(|field| field.data_type().clone())
            .collect(),
    }
}

/// `--TERM`, `--TESTCD`, and `--TRT` share one expansion and one
/// presence contract: the declared domain drives the column name
/// and the raw schema decides existence.
#[test]
fn patterns_expand_and_read_raw_presence() {
    let table = table(&["STUDYID", "AETERM", "AETRT", "DOMAIN"]);
    for pattern in ["--TERM", "--TESTCD", "--TRT"] {
        assert!(is_domain_pattern(pattern));
        let expanded = expanded_column(pattern, Some("AE")).unwrap();
        assert_eq!(expanded, format!("AE{}", &pattern[2..]));
        assert_eq!(
            column_present(&table, &expanded),
            matches!(pattern, "--TERM" | "--TRT")
        );
    }
}

/// A pattern without a declared domain fails expansion; a plain
/// column name passes through unchanged.
#[test]
fn expansion_requires_a_domain_only_for_patterns() {
    assert_eq!(expanded_column("--TERM", None), Err("--TERM".to_string()));
    assert_eq!(expanded_column("STUDYID", None), Ok("STUDYID".to_string()));
    assert!(!is_domain_pattern("STUDYID"));
    assert_eq!(ABSENT_COLUMN_TEXT, "Not in dataset");
}
