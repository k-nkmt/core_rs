use super::*;
use crate::operations::dataset_names;
use arrow_array::Array;
use std::collections::HashMap;

fn schema_metadata(pairs: &[(&str, &str)]) -> Schema {
    Schema::new(vec![Field::new("X", DataType::Utf8, true)]).with_metadata(
        pairs
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect::<HashMap<_, _>>(),
    )
}

fn variable_schema() -> Schema {
    Schema::new(vec![
        Field::new("A", DataType::Utf8, true)
            .with_metadata(HashMap::from([("label".to_string(), "".to_string())])),
        Field::new("B", DataType::Int64, true),
        Field::new("C", DataType::Utf8, true)
            .with_metadata(HashMap::from([("label".to_string(), "third".to_string())])),
    ])
}

fn string_column(batch: &RecordBatch, index: usize) -> &StringArray {
    batch
        .column(index)
        .as_any()
        .downcast_ref::<StringArray>()
        .unwrap()
}

fn int64_column(batch: &RecordBatch, index: usize) -> &Int64Array {
    batch
        .column(index)
        .as_any()
        .downcast_ref::<Int64Array>()
        .unwrap()
}

#[test]
fn dataset_names_uppercase_first_occurrence_and_missing() {
    let budget = Budget::default();
    let entries = [
        DatasetEntry::new("1").with_name("TS"),
        DatasetEntry::new("2").with_name("ae"),
        DatasetEntry::new("3").with_name("AE"),
        DatasetEntry::new("4").with_name("EC"),
        DatasetEntry::new("5").with_name("SUPPEC"),
    ];
    assert_eq!(
        dataset_names(&entries, &budget).unwrap().values(),
        ["TS", "AE", "EC", "SUPPEC"]
    );
    assert!(dataset_names(&[], &budget).unwrap().values().is_empty());
    assert_eq!(
        dataset_names(&[DatasetEntry::new("x")], &budget).unwrap_err(),
        MetadataInputError::MissingName
    );
    let schema = schema_metadata(&[("name", "lb")]);
    let fallback = [DatasetEntry::new("y").with_schema(&schema)];
    assert_eq!(dataset_names(&fallback, &budget).unwrap().values(), ["LB"]);
}

#[test]
fn dataset_names_hold_result_and_release_on_drop_or_failure() {
    let budget = Budget::default();
    let entries = [DatasetEntry::new("1").with_name("TS")];
    let names = dataset_names(&entries, &budget).unwrap();
    assert!(budget.usage().1 > 0);
    drop(names);
    assert_eq!(budget.usage(), (0, 0));
    assert!(dataset_names(&[DatasetEntry::new("x")], &budget).is_err());
    assert_eq!(budget.usage(), (0, 0));
    // Zero budgets reject a non-empty inventory but accept an
    // empty one.
    let zero = Budget::new(Some(0), Some(0));
    assert!(dataset_names(&entries, &zero).is_err());
    assert_eq!(zero.usage(), (0, 0));
    assert!(dataset_names(&[], &zero).unwrap().values().is_empty());
}

#[test]
fn dataset_names_releases_both_pools_mid_failure() {
    let budget = Budget::default();
    let entries = [
        DatasetEntry::new("1").with_name("TS"),
        DatasetEntry::new("2"),
    ];
    assert!(dataset_names(&entries, &budget).is_err());
    assert_eq!(budget.usage(), (0, 0));
}

#[test]
fn submission_name_sources_and_conflicts() {
    let schema = schema_metadata(&[("name", "AE")]);
    let only_schema = DatasetEntry::new("1").with_schema(&schema);
    assert_eq!(submission_name(only_schema).unwrap(), "AE");
    let only_explicit = DatasetEntry::new("2").with_name("ae");
    assert_eq!(submission_name(only_explicit).unwrap(), "ae");
    let agreeing = DatasetEntry::new("3").with_name("AE").with_schema(&schema);
    assert_eq!(submission_name(agreeing).unwrap(), "AE");
    let conflicting = DatasetEntry::new("4").with_name("ae").with_schema(&schema);
    assert_eq!(
        submission_name(conflicting).unwrap_err(),
        MetadataInputError::ConflictingAttribute("name")
    );
    let empty = DatasetEntry::new("5").with_name("");
    assert_eq!(submission_name(empty).unwrap(), "");
    assert_eq!(
        submission_name(DatasetEntry::new("6")).unwrap_err(),
        MetadataInputError::MissingName
    );
}

#[test]
fn submission_size_parses_decimal_and_rejects_malformed() {
    let zero = schema_metadata(&[("file_size", "0")]);
    assert_eq!(
        submission_size(DatasetEntry::new("1").with_schema(&zero)).unwrap(),
        0
    );
    let large = schema_metadata(&[("file_size", "5368709121")]);
    assert_eq!(
        submission_size(DatasetEntry::new("2").with_schema(&large)).unwrap(),
        5368709121
    );
    for text in ["+1", " 42", "4.2", "", "99999999999999999999"] {
        let schema = schema_metadata(&[("file_size", text)]);
        assert_eq!(
            submission_size(DatasetEntry::new("x").with_schema(&schema)).unwrap_err(),
            MetadataInputError::InvalidSize,
            "file_size {text:?}"
        );
    }
    let negative = DatasetEntry::new("3").with_file_size(-1);
    assert_eq!(
        submission_size(negative).unwrap_err(),
        MetadataInputError::InvalidSize
    );
    assert_eq!(
        submission_size(DatasetEntry::new("4")).unwrap_err(),
        MetadataInputError::MissingSize
    );
}

#[test]
fn submission_size_agreement_and_explicit_only() {
    let schema = schema_metadata(&[("file_size", "42")]);
    let agreeing = DatasetEntry::new("1")
        .with_file_size(42)
        .with_schema(&schema);
    assert_eq!(submission_size(agreeing).unwrap(), 42);
    let conflicting = DatasetEntry::new("2")
        .with_file_size(43)
        .with_schema(&schema);
    assert_eq!(
        submission_size(conflicting).unwrap_err(),
        MetadataInputError::ConflictingAttribute("file_size")
    );
    assert_eq!(
        submission_size(DatasetEntry::new("3").with_file_size(7)).unwrap(),
        7
    );
}

#[test]
fn dataset_metadata_batch_projects_needed_attributes_only() {
    let budget = Budget::default();
    let schema = schema_metadata(&[("name", "ae"), ("file_size", "42")]);
    let (batch, permit) = dataset_metadata_batch(
        DatasetEntry::new("1").with_schema(&schema),
        true,
        true,
        &budget,
    )
    .unwrap();
    assert_eq!(batch.num_rows(), 1);
    assert_eq!(string_column(&batch, 0).value(0), "AE");
    assert_eq!(int64_column(&batch, 1).value(0), 42);
    assert!(budget.usage().0 > 0);
    drop(permit);
    drop(batch);
    assert_eq!(budget.usage(), (0, 0));
}

#[test]
fn dataset_metadata_batch_explicit_only_and_unused_attributes() {
    let budget = Budget::default();
    // Explicit attributes only, no schema at all.
    let entry = DatasetEntry::new("1").with_name("ts").with_file_size(9);
    let (batch, _permit) = dataset_metadata_batch(entry, true, true, &budget).unwrap();
    assert_eq!(string_column(&batch, 0).value(0), "TS");
    assert_eq!(int64_column(&batch, 1).value(0), 9);
    // An invalid file_size is never read when size is unneeded.
    let bad = schema_metadata(&[("name", "ec"), ("file_size", "abc")]);
    let (batch, _permit) = dataset_metadata_batch(
        DatasetEntry::new("2").with_schema(&bad),
        true,
        false,
        &budget,
    )
    .unwrap();
    assert_eq!(string_column(&batch, 0).value(0), "EC");
    assert!(batch.column(1).is_null(0));
    // A missing name is never read when the name is unneeded.
    let (batch, _permit) =
        dataset_metadata_batch(DatasetEntry::new("3"), false, false, &budget).unwrap();
    assert!(batch.column(0).is_null(0));
    assert!(batch.column(1).is_null(0));
}

#[test]
fn variable_metadata_batch_preserves_order_and_label_nullness() {
    let budget = Budget::default();
    let schema = variable_schema();
    let (batch, permit) =
        variable_metadata_batch(DatasetEntry::new("1").with_schema(&schema), &budget).unwrap();
    assert_eq!(batch.num_rows(), 3);
    let names = string_column(&batch, 0);
    assert_eq!(names.value(0), "A");
    assert_eq!(names.value(1), "B");
    assert_eq!(names.value(2), "C");
    assert_eq!(int64_column(&batch, 1).values(), &[1, 2, 3]);
    let labels = string_column(&batch, 2);
    // Explicit empty label stays an empty string; absent is null.
    assert!(!labels.is_null(0));
    assert_eq!(labels.value(0), "");
    assert!(labels.is_null(1));
    assert_eq!(labels.value(2), "third");
    drop(permit);
    drop(batch);
    assert_eq!(budget.usage(), (0, 0));
}

#[test]
fn variable_metadata_batch_empty_schema_and_missing_schema() {
    let budget = Budget::default();
    let empty = Schema::empty();
    let (batch, _permit) =
        variable_metadata_batch(DatasetEntry::new("1").with_schema(&empty), &budget).unwrap();
    assert_eq!(batch.num_rows(), 0);
    assert_eq!(batch.num_columns(), 3);
    assert_eq!(
        variable_metadata_batch(DatasetEntry::new("2"), &budget).unwrap_err(),
        MetadataInputError::MissingSchema
    );
}

#[test]
fn low_working_budget_fails_and_usage_restores() {
    let schema = schema_metadata(&[("name", "ae"), ("file_size", "42")]);
    let entry = DatasetEntry::new("1").with_schema(&schema);
    let tight = Budget::new(Some(1), None);
    assert!(matches!(
        dataset_metadata_batch(entry, true, true, &tight),
        Err(MetadataInputError::Evaluation(
            EvaluationError::CapacityExceeded { .. }
        ))
    ));
    assert_eq!(tight.usage(), (0, 0));
    assert!(matches!(
        variable_metadata_batch(entry, &tight),
        Err(MetadataInputError::Evaluation(
            EvaluationError::CapacityExceeded { .. }
        ))
    ));
    assert_eq!(tight.usage(), (0, 0));
}

#[test]
fn extract_metadata_returns_typed_scalars() {
    let schema = schema_metadata(&[("name", "ae"), ("file_size", "42")]);
    let entry = DatasetEntry::new("x").with_schema(&schema);
    assert_eq!(
        crate::operations::extract_metadata(entry, "dataset_name").unwrap(),
        crate::OutputValue::Text("AE".to_string())
    );
    assert_eq!(
        crate::operations::extract_metadata(entry, "dataset_size").unwrap(),
        crate::OutputValue::Int64(42)
    );
    assert_eq!(
        crate::operations::extract_metadata(entry, "variable_name").unwrap_err(),
        MetadataInputError::UnknownAttribute("variable_name".to_string())
    );
}

/// A minimal IG whose only dataset record is `SUPPQUAL` under the
/// `Relationship` class, with the ten supplemental-qualifier
/// variables all typed `Char`.
const SUPPQUAL_IG_JSON: &str = r#"{
    "version": "3.4",
    "_links": {"self": {"href": "/mdr/sdtmig/3-4"}},
    "classes": [
        {
            "name": "Relationship",
            "ordinal": "1",
            "datasets": [
                {
                    "name": "SUPPQUAL",
                    "ordinal": "1",
                    "label": "Supplemental Qualifiers",
                    "datasetVariables": [
                        {"name": "STUDYID", "ordinal": "1", "simpleDatatype": "Char"},
                        {"name": "RDOMAIN", "ordinal": "2", "simpleDatatype": "Char"},
                        {"name": "USUBJID", "ordinal": "3", "simpleDatatype": "Char"},
                        {"name": "IDVAR", "ordinal": "4", "simpleDatatype": "Char"},
                        {"name": "IDVARVAL", "ordinal": "5", "simpleDatatype": "Char"},
                        {"name": "QNAM", "ordinal": "6", "simpleDatatype": "Char"},
                        {"name": "QLABEL", "ordinal": "7", "simpleDatatype": "Char"},
                        {"name": "QVAL", "ordinal": "8", "simpleDatatype": "Char"},
                        {"name": "QORIG", "ordinal": "9", "simpleDatatype": "Char"},
                        {"name": "QEVAL", "ordinal": "10", "simpleDatatype": "Char"}
                    ]
                }
            ]
        }
    ]
}"#;

#[test]
fn library_variable_metadata_resolves_supp_domains_through_suppqual() {
    let library = crate::LibraryMetadata::from_json(
        "sdtmig",
        "3.4",
        SUPPQUAL_IG_JSON,
        None,
        &Budget::default(),
    )
    .expect("the fixture parses");
    let schema = Arc::new(Schema::new(vec![
        Field::new("STUDYID", DataType::Utf8, true),
        Field::new("RDOMAIN", DataType::Utf8, true),
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("QNAM", DataType::Utf8, true),
        Field::new("QVAL", DataType::Utf8, true),
        Field::new("CUSTOMX", DataType::Utf8, true),
    ]));
    for domain in ["SUPPAE", "suppdm", "SQLB"] {
        let entry = DatasetEntry::new("x")
            .with_domain(domain)
            .with_schema(&schema);
        let (batch, _permit) = library_variable_metadata_batch(entry, &library, &Budget::default())
            .unwrap_or_else(|error| panic!("{domain}: {error}"));
        let type_index = batch
            .schema()
            .index_of("library_variable_data_type")
            .unwrap();
        let types = batch
            .column(type_index)
            .as_any()
            .downcast_ref::<StringArray>()
            .unwrap();
        for row in 0..5 {
            assert_eq!(
                types.value(row),
                "Char",
                "{domain} row {row} must resolve through SUPPQUAL"
            );
        }
        assert!(
            types.is_null(5),
            "{domain}: the custom variable must stay unresolved"
        );
    }
}
