use super::*;
use crate::operations::ListOperand;
use crate::rule::ir::TableSource;
use arrow_array::{
    ArrayRef, Decimal128Array, Float32Array, Float64Array, Int32Array, Int64Array, RecordBatch,
    StringArray,
};
use arrow_schema::{DataType, Field, Schema};
use std::sync::Arc;

fn table() -> Vec<RecordBatch> {
    let schema = Arc::new(Schema::new(vec![
        Field::new("VISITNUM", DataType::Utf8, true),
        Field::new("SEQ", DataType::Int64, true),
    ]));
    RecordBatch::try_new(
        schema,
        vec![
            Arc::new(StringArray::from(vec![
                Some("1"),
                Some("2"),
                Some("2"),
                Some("3"),
            ])) as ArrayRef,
            Arc::new(Int64Array::from(vec![1, 2, 3, 4])) as ArrayRef,
        ],
    )
    .map(|batch| vec![batch])
    .unwrap()
}

fn operation(id: &str, kind: OperationKind) -> TypedOperation {
    TypedOperation {
        id: id.to_string(),
        kind,
        path: "Operations[0]".to_string(),
    }
}

fn distinct(id: &str) -> TypedOperation {
    operation(
        id,
        OperationKind::Distinct {
            name: "VISITNUM".to_string(),
            source: TableSource::default(),
        },
    )
}

#[test]
fn forward_operation_references_evaluate_in_dependency_order() {
    let operations = vec![
        operation(
            "$remaining",
            OperationKind::Minus {
                name: ListOperand::Operation("$visits".to_string()),
                subtract: ListOperand::Values(Arc::from(["1".to_string()])),
                case_sensitive: true,
            },
        ),
        distinct("$visits"),
        operation(
            "$count",
            OperationKind::Count {
                name: None,
                source: TableSource::default(),
            },
        ),
    ];

    let table = table();
    let results = evaluate_operations(
        &operations,
        &table,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &Budget::default(),
    )
    .unwrap();

    assert_eq!(results.len(), 3);
    let Some(EvaluatedOperation::TextList(list)) = results.get("$remaining") else {
        panic!("expected a text list result");
    };
    assert_eq!(list.values(), ["2", "3"]);
    let Some(EvaluatedOperation::Distinct(_)) = results.get("$visits") else {
        panic!("expected a distinct result");
    };
    let Some(EvaluatedOperation::Scalar(count)) = results.get("$count") else {
        panic!("expected a scalar count result");
    };
    assert_eq!(count.value(), &crate::OutputValue::Int64(4));
}

#[test]
fn intersect_consumes_a_forward_list_reference_case_insensitively() {
    let operations = vec![
        operation(
            "$both",
            OperationKind::Intersect {
                name: ListOperand::Values(Arc::from(["aa".to_string(), "BB".to_string()])),
                subtract: ListOperand::Operation("$right".to_string()),
                case_sensitive: false,
            },
        ),
        operation(
            "$right",
            OperationKind::Minus {
                name: ListOperand::Values(Arc::from(["AA".to_string(), "cc".to_string()])),
                subtract: ListOperand::Values(Arc::from(["cc".to_string()])),
                case_sensitive: true,
            },
        ),
    ];

    let table = table();
    let results = evaluate_operations(
        &operations,
        &table,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &Budget::default(),
    )
    .unwrap();

    let Some(EvaluatedOperation::TextList(list)) = results.get("$both") else {
        panic!("expected a text list result");
    };
    assert_eq!(list.values(), ["AA"]);
}
#[test]
fn distinct_reads_the_named_source_domain_instead_of_the_target() {
    let target_schema = Arc::new(Schema::new(vec![Field::new(
        "VISITNUM",
        DataType::Utf8,
        true,
    )]));
    let target = vec![
        RecordBatch::try_new(
            target_schema,
            vec![Arc::new(StringArray::from(vec![Some("target")])) as ArrayRef],
        )
        .unwrap(),
    ];
    let source_schema = Arc::new(Schema::new(vec![Field::new(
        "VISITNUM",
        DataType::Utf8,
        true,
    )]));
    let tv = vec![
        RecordBatch::try_new(
            source_schema,
            vec![Arc::new(StringArray::from(vec![Some("1"), Some("2"), Some("2")])) as ArrayRef],
        )
        .unwrap(),
    ];
    let mut sources = HashMap::new();
    sources.insert("TV".to_string(), &tv[..]);
    let mut typed = distinct("$visits");
    let OperationKind::Distinct { source, .. } = &mut typed.kind else {
        unreachable!()
    };
    source.domain = Some("TV".to_string());

    let results = evaluate_operations(
        &[typed],
        &target,
        &sources,
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &Budget::default(),
    )
    .expect("the source-domain distinct evaluates");

    let Some(EvaluatedOperation::Distinct(TypedDistinctValues::Text(values))) =
        results.get("$visits")
    else {
        panic!("expected a text distinct result");
    };
    assert_eq!(values.values(), ["1", "2"]);
}
#[test]
fn scalar_extrema_evaluate_against_the_resolved_source() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("DTC", DataType::Utf8, true),
        Field::new("SEQ", DataType::Int64, true),
    ]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(StringArray::from(vec![
                    Some("2024-03-15"),
                    Some("2024-01-05"),
                    Some("2024-06-20"),
                ])) as ArrayRef,
                Arc::new(Int64Array::from(vec![10, 40, 20])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let operations = vec![
        operation(
            "$min",
            OperationKind::MinDate {
                name: "DTC".to_string(),
                source: TableSource::default(),
            },
        ),
        operation(
            "$max",
            OperationKind::MaxDate {
                name: "DTC".to_string(),
                source: TableSource::default(),
            },
        ),
        operation(
            "$peak",
            OperationKind::Max(crate::rule::ir::MaxTarget::Column {
                name: "SEQ".to_string(),
                source: TableSource::default(),
            }),
        ),
    ];

    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &Budget::default(),
    )
    .unwrap();

    let scalar_text = |id: &str| {
        let Some(EvaluatedOperation::Scalar(value)) = results.get(id) else {
            panic!("expected a scalar result for {id}");
        };
        value.value()
    };
    assert_eq!(
        scalar_text("$min"),
        &crate::OutputValue::Text("2024-01-05".to_string())
    );
    assert_eq!(
        scalar_text("$max"),
        &crate::OutputValue::Text("2024-06-20".to_string())
    );
    assert_eq!(scalar_text("$peak"), &crate::OutputValue::Int64(40));
}
#[test]
fn empty_max_scalar_retains_the_projected_arrow_type() {
    let schema = Arc::new(Schema::new(vec![Field::new("SEQ", DataType::Int32, true)]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![Arc::new(Int32Array::from(Vec::<i32>::new())) as ArrayRef],
        )
        .unwrap(),
    ];
    let operations = vec![operation(
        "$peak",
        OperationKind::Max(crate::rule::ir::MaxTarget::Column {
            name: "SEQ".to_string(),
            source: TableSource::default(),
        }),
    )];

    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &Budget::default(),
    )
    .unwrap();

    let Some(EvaluatedOperation::Scalar(peak)) = results.get("$peak") else {
        panic!("expected a scalar result");
    };
    assert_eq!(peak.value(), &crate::OutputValue::Null);
    assert_eq!(peak.data_type(), &DataType::Int64);
}

#[test]
fn grouped_count_feeds_the_max_of_group_counts() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("ARM", DataType::Utf8, true),
        Field::new("SEQ", DataType::Int64, true),
    ]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(StringArray::from(vec![Some("A"), Some("A"), Some("B")])) as ArrayRef,
                Arc::new(Int64Array::from(vec![1, 2, 3])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let mut grouped_source = TableSource::default();
    grouped_source.group = vec!["ARM".to_string()];
    let operations = vec![
        operation(
            "$peak",
            OperationKind::Max(crate::rule::ir::MaxTarget::GroupedCount {
                count_id: "$counts".to_string(),
            }),
        ),
        operation(
            "$counts",
            OperationKind::Count {
                name: None,
                source: grouped_source.clone(),
            },
        ),
        operation(
            "$arms",
            OperationKind::Distinct {
                name: "ARM".to_string(),
                source: grouped_source,
            },
        ),
    ];

    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &Budget::default(),
    )
    .unwrap();

    let Some(EvaluatedOperation::GroupedCount(counts)) = results.get("$counts") else {
        panic!("expected a grouped count result");
    };
    use crate::operations::GroupKeyPart;
    assert_eq!(counts.values().get(&[GroupKeyPart::Text("A")]), Some(&2));
    assert_eq!(counts.values().get(&[GroupKeyPart::Text("B")]), Some(&1));

    let Some(EvaluatedOperation::Scalar(peak)) = results.get("$peak") else {
        panic!("expected a scalar max result");
    };
    assert_eq!(peak.value(), &crate::OutputValue::Int64(2));

    let Some(EvaluatedOperation::GroupedDistinct(arms)) = results.get("$arms") else {
        panic!("expected a grouped distinct result");
    };
    assert_eq!(
        arms.values()
            .get(&[GroupKeyPart::Text("A")])
            .map(Vec::as_slice),
        Some(&["A"][..])
    );
}
#[test]
fn grouped_operations_keep_distinct_numeric_values_and_source_order() {
    use crate::operations::GroupKeyPart;

    let batch = RecordBatch::try_from_iter([
        (
            "KEY",
            Arc::new(StringArray::from(vec![
                Some("A"),
                Some("A"),
                Some("A"),
                Some("A"),
                Some("B"),
                Some("B"),
            ])) as ArrayRef,
        ),
        (
            "INT",
            Arc::new(Int64Array::from(vec![
                Some(9007199254740993),
                Some(3),
                Some(9007199254740993),
                None,
                None,
                None,
            ])) as ArrayRef,
        ),
        (
            "FLOAT",
            Arc::new(Float64Array::from(vec![
                Some(2.5),
                Some(-0.0),
                Some(0.0),
                Some(f64::NAN),
                None,
                None,
            ])) as ArrayRef,
        ),
        (
            "FLAG",
            Arc::new(StringArray::from(vec![
                Some("Y"),
                Some("Y"),
                Some("Y"),
                Some("Y"),
                Some("Y"),
                Some("Y"),
            ])) as ArrayRef,
        ),
    ])
    .unwrap();
    let batches = vec![batch];
    let mut source = TableSource {
        filter: vec![("FLAG".to_string(), "Y".to_string())],
        group: vec!["KEY".to_string()],
        ..TableSource::default()
    };
    let operations = vec![
        operation(
            "$ints",
            OperationKind::Distinct {
                name: "INT".to_string(),
                source: source.clone(),
            },
        ),
        operation(
            "$floats",
            OperationKind::Distinct {
                name: "FLOAT".to_string(),
                source: source.clone(),
            },
        ),
        operation(
            "$filtered",
            OperationKind::Distinct {
                name: "INT".to_string(),
                source: {
                    source.filter = vec![("FLAG".to_string(), "never".to_string())];
                    source
                },
            },
        ),
    ];

    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &Budget::default(),
    )
    .unwrap();

    let a_key = [GroupKeyPart::Text("A")];
    let b_key = [GroupKeyPart::Text("B")];
    let Some(EvaluatedOperation::GroupedNumericDistinct { grouped, data_type }) =
        results.get("$ints")
    else {
        panic!("expected a grouped numeric distinct result");
    };
    assert_eq!(data_type, &DataType::Int64);
    let ints = grouped.values().get(&a_key).expect("group A");
    assert_eq!(ints.get(&NumericKey::Integer(9007199254740993)), Some(&0));
    assert_eq!(ints.get(&NumericKey::Integer(3)), Some(&1));
    assert_eq!(ints.len(), 2);
    assert!(grouped.values().get(&b_key).expect("group B").is_empty());

    let Some(EvaluatedOperation::GroupedNumericDistinct { grouped, data_type }) =
        results.get("$floats")
    else {
        panic!("expected a grouped numeric distinct result");
    };
    assert_eq!(data_type, &DataType::Float64);
    let floats = grouped.values().get(&a_key).expect("group A");
    assert_eq!(floats.get(&NumericKey::Float(2.5f64.to_bits())), Some(&0));
    assert_eq!(floats.get(&NumericKey::Integer(0)), Some(&1));
    assert_eq!(floats.len(), 2);
    assert!(grouped.values().get(&b_key).expect("group B").is_empty());

    let Some(EvaluatedOperation::GroupedNumericDistinct { grouped, .. }) = results.get("$filtered")
    else {
        panic!("expected a grouped numeric distinct result");
    };
    for key in [&a_key, &b_key] {
        assert!(
            grouped
                .values()
                .get(&key[..])
                .expect("the filtered aggregate retains every observed group")
                .is_empty()
        );
    }
}

#[test]
fn grouped_key_compatibility_admits_exact_numeric_domains_and_rejects_decimal_float() {
    fn keys(data_type: DataType) -> crate::operations::GroupColumns {
        let mut names = HashMap::new();
        names.insert("K".to_string(), 0);
        crate::operations::GroupColumns::bind_fields(
            &names,
            std::slice::from_ref(&data_type),
            &["K"],
            &Budget::default(),
        )
        .unwrap()
    }

    for (left, right) in [
        (DataType::Int64, DataType::Float32),
        (DataType::Float32, DataType::Float64),
        (DataType::Float64, DataType::Int64),
        (DataType::Decimal128(5, 2), DataType::Decimal128(38, 18)),
        (DataType::Decimal128(5, 2), DataType::Int64),
        (DataType::Int64, DataType::Decimal128(5, 2)),
    ] {
        keys(left.clone())
            .require_compatible(&keys(right.clone()))
            .unwrap_or_else(|error| panic!("{left} vs {right} must be compatible: {error}"));
    }

    for (left, right) in [
        (DataType::Decimal128(5, 2), DataType::Float32),
        (DataType::Decimal128(5, 2), DataType::Float64),
        (DataType::Float32, DataType::Decimal128(5, 2)),
        (DataType::Float64, DataType::Decimal128(5, 2)),
        (DataType::Utf8, DataType::Int64),
    ] {
        assert!(matches!(
            keys(left).require_compatible(&keys(right)),
            Err(EvaluationError::IncompatibleTypes { .. })
        ));
    }
}

#[test]
fn grouped_operations_carry_float32_and_decimal_numeric_keys() {
    let batch = RecordBatch::try_from_iter([
        (
            "KEY",
            Arc::new(StringArray::from(vec![
                Some("A"),
                Some("A"),
                Some("A"),
                Some("A"),
                Some("B"),
            ])) as ArrayRef,
        ),
        (
            "F32",
            Arc::new(Float32Array::from(vec![
                Some(0.1),
                Some(-0.0),
                Some(0.0),
                Some(f32::NAN),
                None,
            ])) as ArrayRef,
        ),
        (
            "DEC",
            Arc::new(
                Decimal128Array::from(vec![Some(120i128), Some(100), Some(120), None, None])
                    .with_precision_and_scale(5, 2)
                    .unwrap(),
            ) as ArrayRef,
        ),
    ])
    .unwrap();
    let batches = vec![batch];
    let source = TableSource {
        group: vec!["KEY".to_string()],
        ..TableSource::default()
    };
    let operations = vec![
        operation(
            "$float32s",
            OperationKind::Distinct {
                name: "F32".to_string(),
                source: source.clone(),
            },
        ),
        operation(
            "$decimals",
            OperationKind::Distinct {
                name: "DEC".to_string(),
                source,
            },
        ),
    ];

    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &Budget::default(),
    )
    .unwrap();
    let key = [crate::operations::GroupKeyPart::Text("A")];

    let Some(EvaluatedOperation::GroupedNumericDistinct { grouped, data_type }) =
        results.get("$float32s")
    else {
        panic!("expected a grouped Float32 distinct result");
    };
    assert_eq!(data_type, &DataType::Float32);
    let members = grouped.values().get(&key).expect("group A");
    let float32_key = NumericKey::Float32(0.1f32.to_bits());
    assert_eq!(members.get(&float32_key), Some(&0));
    assert_eq!(
        members.get(&NumericKey::Float(f64::from(0.1f32).to_bits())),
        Some(&0),
        "a widened Float32 key meets the exactly equal Float64 probe"
    );
    assert_eq!(
        members.get(&NumericKey::Float(0.1f64.to_bits())),
        None,
        "the narrower Float32 representation remains distinct"
    );
    assert_eq!(members.get(&NumericKey::Integer(0)), Some(&1));
    assert_eq!(members.len(), 2);
    assert_eq!(float32_key.as_f32(), 0.1f32);

    let Some(EvaluatedOperation::GroupedNumericDistinct { grouped, data_type }) =
        results.get("$decimals")
    else {
        panic!("expected a grouped Decimal128 distinct result");
    };
    assert_eq!(data_type, &DataType::Decimal128(5, 2));
    let members = grouped.values().get(&key).expect("group A");
    assert_eq!(members.get(&NumericKey::Decimal(12, 1)), Some(&0));
    assert_eq!(members.get(&NumericKey::Integer(1)), Some(&1));
    assert_eq!(members.len(), 2);
    assert_eq!(NumericKey::Decimal(12, 1).as_decimal(2).unwrap(), (120, 2));
    assert_eq!(NumericKey::Integer(1).as_decimal(2).unwrap(), (100, 2));
}

#[test]
fn column_order_reads_the_target_schema_and_countries_needs_no_table() {
    let table = table();
    let operations = vec![
        operation("$order", OperationKind::ColumnOrder),
        operation(
            "$countries",
            OperationKind::Countries {
                codelist: Some("ISO 3166".to_string()),
            },
        ),
    ];

    let results = evaluate_operations(
        &operations,
        &table,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &Budget::default(),
    )
    .unwrap();

    let Some(EvaluatedOperation::TextList(order)) = results.get("$order") else {
        panic!("expected a text list result");
    };
    assert_eq!(order.values(), ["VISITNUM", "SEQ"]);
    let Some(EvaluatedOperation::TextList(countries)) = results.get("$countries") else {
        panic!("expected a text list result");
    };
    assert!(countries.values().contains(&"JPN".to_string()));
    assert!(!countries.values().is_empty());
}

#[test]
fn inventory_operations_read_entries_not_tables() {
    let table = table();
    let dm = crate::DatasetEntry::new("dm.xpt")
        .with_name("dm")
        .with_domain("DM");
    let ae = crate::DatasetEntry::new("ae.xpt")
        .with_name("AE")
        .with_domain("AE");
    let dm2 = crate::DatasetEntry::new("dm2.xpt")
        .with_name("DM")
        .with_domain("DM");
    let entries = [dm, ae, dm2];
    let operations = vec![
        operation("$domains", OperationKind::StudyDomains),
        operation("$names", OperationKind::DatasetNames),
    ];

    let results = evaluate_operations(
        &operations,
        &table,
        &HashMap::new(),
        &entries,
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &Budget::default(),
    )
    .unwrap();

    let Some(EvaluatedOperation::TextList(domains)) = results.get("$domains") else {
        panic!("expected a text list result");
    };
    assert_eq!(domains.values(), ["DM", "AE"]);
    let Some(EvaluatedOperation::TextList(names)) = results.get("$names") else {
        panic!("expected a text list result");
    };
    assert_eq!(names.values(), ["DM", "AE"]);
}
#[test]
fn extract_metadata_reads_the_target_entry_attribute() {
    let table = table();
    let target_entry = crate::DatasetEntry::new("dm.xpt")
        .with_name("dm")
        .with_domain("DM")
        .with_file_size(4096);
    let operations = vec![
        operation(
            "$name",
            OperationKind::ExtractMetadata {
                attribute: crate::rule::ir::ExtractAttribute::DatasetName,
            },
        ),
        operation(
            "$size",
            OperationKind::ExtractMetadata {
                attribute: crate::rule::ir::ExtractAttribute::DatasetSize,
            },
        ),
    ];

    let results = evaluate_operations(
        &operations,
        &table,
        &HashMap::new(),
        &[],
        &target_entry,
        &EMPTY_REFERENCES,
        &Budget::default(),
    )
    .unwrap();

    let Some(EvaluatedOperation::Scalar(name)) = results.get("$name") else {
        panic!("expected a scalar result");
    };
    assert_eq!(name.value(), &crate::OutputValue::Text("DM".to_string()));
    let Some(EvaluatedOperation::Scalar(size)) = results.get("$size") else {
        panic!("expected a scalar result");
    };
    assert_eq!(size.value(), &crate::OutputValue::Int64(4096));
}

#[test]
fn row_list_ct_preflight_uses_the_supplied_references() {
    let operations = vec![operation(
        "$codes",
        OperationKind::RowList(crate::operations::RowListQuery {
            key: "VISITNUM".to_string(),
            kind: crate::operations::RowListKind::Ct(crate::operations::CtListQuery::Attributes {
                attribute: crate::operations::CtAttribute::TermCcode,
                conditions: Vec::new(),
                packages: None,
                version: None,
            }),
        }),
    )];

    let error = evaluate_operations(
        &operations,
        &table(),
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &Budget::default(),
    )
    .unwrap_err()
    .error;

    assert!(
        matches!(error, EvaluationError::MissingReference { .. }),
        "expected a missing-reference preflight error: {error}"
    );
}
const DOMAIN_TEST_IG: &str = r#"{
        "version": "3.2",
        "classes": [
            {
                "name": "Events",
                "ordinal": "1",
                "datasets": [
                    {
                        "name": "EC",
                        "ordinal": "1",
                        "label": "EC as collected",
                        "datasetVariables": []
                    }
                ]
            }
        ]
    }"#;

#[test]
fn library_domain_scalars_read_the_target_domain() {
    let library = crate::LibraryMetadata::from_json(
        "sdtmig",
        "3-2",
        DOMAIN_TEST_IG,
        None,
        &Budget::default(),
    )
    .unwrap();
    let references = crate::reference::define_xml::ReferenceData::new().with_library(library);
    let operations = vec![
        operation("$label", OperationKind::DomainLabel),
        operation("$custom", OperationKind::DomainIsCustom),
    ];
    let target_entry = crate::DatasetEntry::new("ec.xpt").with_domain("EC");

    let table = table();
    let results = evaluate_operations(
        &operations,
        &table,
        &HashMap::new(),
        &[],
        &target_entry,
        &references,
        &Budget::default(),
    )
    .unwrap();

    let Some(EvaluatedOperation::Scalar(label)) = results.get("$label") else {
        panic!("expected a scalar result");
    };
    assert_eq!(
        label.value(),
        &crate::OutputValue::Text("EC as collected".to_string())
    );
    let Some(EvaluatedOperation::Scalar(custom)) = results.get("$custom") else {
        panic!("expected a scalar result");
    };
    assert_eq!(custom.value(), &crate::OutputValue::Boolean(false));
}
#[test]
fn schema_inventory_scalars_read_entries_and_source_domains() {
    let ae_schema = Schema::new(vec![
        Field::new("STUDYID", DataType::Utf8, true),
        Field::new("AETERM", DataType::Utf8, true),
    ]);
    let cm_schema = Schema::new(vec![
        Field::new("STUDYID", DataType::Utf8, true),
        Field::new("CMTERM", DataType::Utf8, true),
    ]);
    let ae = crate::DatasetEntry::new("ae.xpt")
        .with_name("AE")
        .with_domain("AE")
        .with_schema(&ae_schema);
    let cm = crate::DatasetEntry::new("cm.xpt")
        .with_name("CM")
        .with_domain("CM")
        .with_schema(&cm_schema);
    let entries = [ae, cm];
    let operations = vec![
        operation(
            "$target_term",
            OperationKind::VariableExists {
                name: "--TERM".to_string(),
                domain: None,
            },
        ),
        operation(
            "$cm_ae_term",
            OperationKind::VariableExists {
                name: "AETERM".to_string(),
                domain: Some("CM".to_string()),
            },
        ),
        operation(
            "$term_count",
            OperationKind::VariableCount {
                name: "--TERM".to_string(),
            },
        ),
    ];

    let table = table();
    let results = evaluate_operations(
        &operations,
        &table,
        &HashMap::new(),
        &entries,
        &entries[0],
        &EMPTY_REFERENCES,
        &Budget::default(),
    )
    .unwrap();

    let Some(EvaluatedOperation::Scalar(target_term)) = results.get("$target_term") else {
        panic!("expected a scalar result");
    };
    assert_eq!(target_term.value(), &crate::OutputValue::Boolean(true));
    let Some(EvaluatedOperation::Scalar(cm_ae_term)) = results.get("$cm_ae_term") else {
        panic!("expected a scalar result");
    };
    assert_eq!(cm_ae_term.value(), &crate::OutputValue::Boolean(false));
    let Some(EvaluatedOperation::Scalar(term_count)) = results.get("$term_count") else {
        panic!("expected a scalar result");
    };
    assert_eq!(term_count.value(), &crate::OutputValue::Int64(2));
}

const CT_FIXTURE: &str = r#"{
        "version": "2024-09-27",
        "codelists": [
            {
                "conceptId": "C22222",
                "submissionValue": "NVTESTCD",
                "extensible": "false",
                "terms": [
                    {"conceptId": "C1", "submissionValue": "INTP"},
                    {"conceptId": "C2", "submissionValue": "ORD"}
                ]
            }
        ]
    }"#;

fn ct_package() -> Arc<crate::reference::library::CtMetadata> {
    Arc::new(
        crate::reference::library::CtMetadata::from_json(
            "sdtmct-2024-09-27",
            CT_FIXTURE,
            &Budget::default(),
        )
        .unwrap(),
    )
}

const LIST_IG: &str = r#"{
        "version": "3.2",
        "classes": [
            {
                "name": "Special-Purpose",
                "ordinal": "1",
                "datasets": [
                    {
                        "name": "DM",
                        "ordinal": "1",
                        "label": "Demographics",
                        "datasetVariables": [
                            {"name": "USUBJID", "ordinal": "1"},
                            {"name": "SEX", "ordinal": "2", "core": "Req"},
                            {"name": "RACE", "ordinal": "3", "core": "Exp"}
                        ]
                    }
                ]
            }
        ]
    }"#;

fn list_library() -> crate::LibraryMetadata {
    crate::LibraryMetadata::from_json("sdtmig", "3-2", LIST_IG, None, &Budget::default()).unwrap()
}

const DEFINE_FIXTURE: &str = r#"<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
<Study OID="S1"><MetaDataVersion OID="MDV.1" def:DefineVersion="2.1">
<ItemGroupDef OID="IG.AE" Name="AE">
  <ItemRef ItemOID="IT.AETERM" Mandatory="No" OrderNumber="1"/>
</ItemGroupDef>
<ItemDef OID="IT.AETERM" Name="AETERM" DataType="text">
  <CodeListRef CodeListOID="CL.NVTESTCD"/>
</ItemDef>
<CodeList OID="CL.NVTESTCD" Name="Nervous System Test Code" DataType="text">
  <EnumeratedItem CodedValue="INTP" OrderNumber="1" def:ExtendedValue="Yes"/>
  <EnumeratedItem CodedValue="MISSINGX" OrderNumber="2" def:ExtendedValue="Yes"/>
  <Alias Context="nci:ExtCodeID" Name="C22222"/>
</CodeList>
<CodeList OID="CL.EXT">
  <ExternalCodeList Dictionary="UNII" Version="2024-06-01"/>
</CodeList>
</MetaDataVersion></Study></ODM>"#;

fn define_fixture() -> crate::reference::define_xml::DefineMetadata {
    crate::reference::define_xml::DefineMetadata::from_xml(
        DEFINE_FIXTURE,
        None,
        None,
        &Budget::default(),
    )
    .unwrap()
}

#[test]
fn ct_lists_read_the_loaded_packages() {
    let operations = vec![operation(
        "$codes",
        OperationKind::CtList(crate::operations::CtListQuery::Attributes {
            attribute: crate::operations::CtAttribute::TermCcode,
            conditions: Vec::new(),
            packages: None,
            version: None,
        }),
    )];
    let references = crate::reference::define_xml::ReferenceData::new()
        .with_ct_package(ct_package())
        .unwrap();

    let table = table();
    let results = evaluate_operations(
        &operations,
        &table,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &references,
        &Budget::default(),
    )
    .unwrap();

    let Some(EvaluatedOperation::TextList(codes)) = results.get("$codes") else {
        panic!("expected a text list result");
    };
    assert_eq!(codes.values(), ["C1", "C2"]);
}

#[test]
fn ct_lists_without_a_package_are_missing_references() {
    let operations = vec![operation(
        "$codes",
        OperationKind::CtList(crate::operations::CtListQuery::Attributes {
            attribute: crate::operations::CtAttribute::TermCcode,
            conditions: Vec::new(),
            packages: None,
            version: None,
        }),
    )];

    let error = evaluate_operations(
        &operations,
        &table(),
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &Budget::default(),
    )
    .unwrap_err()
    .error;

    assert!(
        matches!(error, EvaluationError::MissingReference { .. }),
        "expected a missing-reference error: {error}"
    );
}

#[test]
fn library_lists_read_the_target_entry_domain() {
    let references =
        crate::reference::define_xml::ReferenceData::new().with_library(list_library());
    let operations = vec![
        operation(
            "$order",
            OperationKind::LibraryList(crate::operations::LibraryListQuery::ColumnOrder),
        ),
        operation(
            "$required",
            OperationKind::LibraryList(crate::operations::LibraryListQuery::RequiredVariables),
        ),
    ];
    let target_entry = crate::DatasetEntry::new("dm.xpt").with_domain("DM");

    let table = table();
    let results = evaluate_operations(
        &operations,
        &table,
        &HashMap::new(),
        &[],
        &target_entry,
        &references,
        &Budget::default(),
    )
    .unwrap();

    let Some(EvaluatedOperation::TextList(order)) = results.get("$order") else {
        panic!("expected a text list result");
    };
    assert_eq!(order.values(), ["USUBJID", "SEX", "RACE"]);
    let Some(EvaluatedOperation::TextList(required)) = results.get("$required") else {
        panic!("expected a text list result");
    };
    assert_eq!(required.values(), ["SEX"]);
}

#[test]
fn library_lists_without_a_library_are_missing_references() {
    let operations = vec![operation(
        "$order",
        OperationKind::LibraryList(crate::operations::LibraryListQuery::ColumnOrder),
    )];

    let error = evaluate_operations(
        &operations,
        &table(),
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("dm.xpt").with_domain("DM"),
        &EMPTY_REFERENCES,
        &Budget::default(),
    )
    .unwrap_err()
    .error;

    assert!(
        matches!(error, EvaluationError::MissingReference { .. }),
        "expected a missing-reference error: {error}"
    );
}

fn unii_dictionary() -> crate::ExternalDictionary {
    crate::ExternalDictionary::from_files(
        crate::ExternalDictionaryType::Unii,
        [(
            "UNII_Records_10Apr2026.txt",
            "UNII\tDisplay Name\tRN\n0001H6R5H1\tCEROUS SALICYLATE\t526-17-0\n",
        )]
        .into_iter(),
        None,
        &Budget::default(),
    )
    .unwrap()
}

#[test]
fn external_dictionary_versions_read_the_distribution_and_define() {
    let references = crate::reference::define_xml::ReferenceData::new()
        .with_external_dictionary(unii_dictionary())
        .unwrap()
        .with_define(define_fixture());
    let operations = vec![
        operation(
            "$distribution",
            OperationKind::ExternalDictionaryVersion {
                dictionary_type: crate::ExternalDictionaryType::Unii,
                from_define: false,
            },
        ),
        operation(
            "$declared",
            OperationKind::ExternalDictionaryVersion {
                dictionary_type: crate::ExternalDictionaryType::Unii,
                from_define: true,
            },
        ),
    ];

    let table = table();
    let results = evaluate_operations(
        &operations,
        &table,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &references,
        &Budget::default(),
    )
    .unwrap();

    let Some(EvaluatedOperation::Scalar(distribution)) = results.get("$distribution") else {
        panic!("expected a scalar result");
    };
    assert_eq!(
        distribution.value(),
        &crate::OutputValue::Text("10Apr2026".to_string())
    );
    let Some(EvaluatedOperation::Scalar(declared)) = results.get("$declared") else {
        panic!("expected a scalar result");
    };
    assert_eq!(
        declared.value(),
        &crate::OutputValue::Text("2024-06-01".to_string())
    );
}

#[test]
fn external_dictionary_versions_without_input_are_missing_references() {
    for from_define in [false, true] {
        let operations = vec![operation(
            "$version",
            OperationKind::ExternalDictionaryVersion {
                dictionary_type: crate::ExternalDictionaryType::Unii,
                from_define,
            },
        )];

        let error = evaluate_operations(
            &operations,
            &table(),
            &HashMap::new(),
            &[],
            &crate::DatasetEntry::new("target"),
            &EMPTY_REFERENCES,
            &Budget::default(),
        )
        .unwrap_err()
        .error;

        assert!(
            matches!(error, EvaluationError::MissingReference { .. }),
            "expected a missing-reference error: {error}"
        );
    }
}

#[test]
fn define_extended_terms_in_ct_collects_matching_extensions() {
    let references = crate::reference::define_xml::ReferenceData::new()
        .with_define(define_fixture())
        .with_ct_package(ct_package())
        .unwrap();
    let operations = vec![operation(
        "$extensions",
        OperationKind::DefineExtendedTermsInCt {
            case_sensitive: true,
        },
    )];

    let table = table();
    let results = evaluate_operations(
        &operations,
        &table,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &references,
        &Budget::default(),
    )
    .unwrap();

    let Some(EvaluatedOperation::TextList(extensions)) = results.get("$extensions") else {
        panic!("expected a text list result");
    };
    assert_eq!(
        extensions.values(),
        ["Nervous System Test Code (C22222): INTP"]
    );
}

#[test]
fn define_extended_terms_without_a_define_is_a_missing_reference() {
    let references = crate::reference::define_xml::ReferenceData::new()
        .with_ct_package(ct_package())
        .unwrap();
    let operations = vec![operation(
        "$extensions",
        OperationKind::DefineExtendedTermsInCt {
            case_sensitive: true,
        },
    )];

    let error = evaluate_operations(
        &operations,
        &table(),
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &references,
        &Budget::default(),
    )
    .unwrap_err()
    .error;

    assert!(
        matches!(error, EvaluationError::MissingReference { .. }),
        "expected a missing-reference error: {error}"
    );
}

const DEFINE_ATTRIBUTE_FIXTURE: &str = r#"<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
<Study OID="S1"><MetaDataVersion OID="MDV.1" def:DefineVersion="2.1">
<ItemGroupDef OID="IG.AE" Name="AE">
  <ItemRef ItemOID="IT.AETERM" Mandatory="No" OrderNumber="1"/>
  <ItemRef ItemOID="IT.AESEQ" Mandatory="No" OrderNumber="2"/>
  <ItemRef ItemOID="IT.AESEV" Mandatory="No" OrderNumber="3"/>
</ItemGroupDef>
<ItemDef OID="IT.AETERM" Name="AETERM" DataType="text">
  <Description><TranslatedText>Adverse Event Term</TranslatedText></Description>
  <def:Origin Type="Collected"/>
  <CodeListRef CodeListOID="CL.NVTESTCD"/>
</ItemDef>
<ItemDef OID="IT.AESEQ" Name="AESEQ" DataType="integer"/>
<ItemDef OID="IT.AESEV" Name="AESEV" DataType="text">
  <CodeListRef CodeListOID="CL.MISSING"/>
</ItemDef>
<CodeList OID="CL.NVTESTCD" Name="Nervous System Test Code" DataType="text">
  <EnumeratedItem CodedValue="INTP" OrderNumber="1"/>
  <Alias Context="nci:ExtCodeID" Name="C22222"/>
</CodeList>
</MetaDataVersion></Study></ODM>"#;

fn define_attribute_fixture() -> crate::reference::define_xml::DefineMetadata {
    crate::reference::define_xml::DefineMetadata::from_xml(
        DEFINE_ATTRIBUTE_FIXTURE,
        None,
        None,
        &Budget::default(),
    )
    .unwrap()
}

fn define_metadata_operation(id: &str, name: &str, attribute: &str) -> TypedOperation {
    operation(
        id,
        OperationKind::DefineVariableMetadata {
            name: name.to_string(),
            attribute: crate::rule::ir::DefineAttribute::from_key(attribute).unwrap(),
        },
    )
}

#[test]
fn define_variable_metadata_reads_scalar_attributes() {
    let references =
        crate::reference::define_xml::ReferenceData::new().with_define(define_attribute_fixture());
    let operations = vec![
        define_metadata_operation("$label", "--TERM", "define_variable_label"),
        define_metadata_operation("$collected", "AETERM", "define_variable_is_collected"),
        define_metadata_operation("$ccode", "AETERM", "define_variable_ccode"),
        define_metadata_operation("$absent", "AESEQ", "define_variable_label"),
        define_metadata_operation("$uncollected", "AESEQ", "define_variable_is_collected"),
    ];
    let target_entry = crate::DatasetEntry::new("ae.xpt")
        .with_name("AE")
        .with_domain("AE");

    let table = table();
    let results = evaluate_operations(
        &operations,
        &table,
        &HashMap::new(),
        &[],
        &target_entry,
        &references,
        &Budget::default(),
    )
    .unwrap();

    let Some(EvaluatedOperation::Scalar(label)) = results.get("$label") else {
        panic!("expected a scalar result");
    };
    assert_eq!(
        label.value(),
        &crate::OutputValue::Text("Adverse Event Term".to_string())
    );
    let Some(EvaluatedOperation::Scalar(collected)) = results.get("$collected") else {
        panic!("expected a scalar result");
    };
    assert_eq!(collected.value(), &crate::OutputValue::Boolean(true));
    let Some(EvaluatedOperation::Scalar(ccode)) = results.get("$ccode") else {
        panic!("expected a scalar result");
    };
    assert_eq!(
        ccode.value(),
        &crate::OutputValue::Text("C22222".to_string())
    );
    // A declared-but-absent attribute is a typed null carrying
    // the attribute's type, not an error.
    let Some(EvaluatedOperation::Scalar(absent)) = results.get("$absent") else {
        panic!("expected a scalar result");
    };
    assert_eq!(absent.value(), &crate::OutputValue::Null);
    let Some(EvaluatedOperation::Scalar(uncollected)) = results.get("$uncollected") else {
        panic!("expected a scalar result");
    };
    assert_eq!(uncollected.value(), &crate::OutputValue::Null);
}

#[test]
fn define_variable_metadata_resolves_the_item_group_oid_first() {
    let references =
        crate::reference::define_xml::ReferenceData::new().with_define(define_attribute_fixture());
    let operations = vec![define_metadata_operation(
        "$name",
        "AETERM",
        "define_variable_name",
    )];
    // An explicit OID resolves alone — the submission name is
    // never read, so an absent name is not an error.
    let target_entry = crate::DatasetEntry::new("ae.xpt").with_item_group_oid("IG.AE");

    let table = table();
    let results = evaluate_operations(
        &operations,
        &table,
        &HashMap::new(),
        &[],
        &target_entry,
        &references,
        &Budget::default(),
    )
    .unwrap();

    let Some(EvaluatedOperation::Scalar(name)) = results.get("$name") else {
        panic!("expected a scalar result");
    };
    assert_eq!(
        name.value(),
        &crate::OutputValue::Text("AETERM".to_string())
    );
}

#[test]
fn define_variable_metadata_lookup_failures_keep_their_structure() {
    let references =
        crate::reference::define_xml::ReferenceData::new().with_define(define_attribute_fixture());
    let target_entry = crate::DatasetEntry::new("ae.xpt")
        .with_name("AE")
        .with_domain("AE");
    let cases: Vec<(TypedOperation, crate::operations::DefineLookupError)> = vec![
        (
            define_metadata_operation("$missing_variable", "AEDECOD", "define_variable_label"),
            crate::operations::DefineLookupError::VariableNotFound,
        ),
        (
            define_metadata_operation("$dangling", "AESEV", "define_variable_ccode"),
            crate::operations::DefineLookupError::CodeListNotFound,
        ),
    ];
    for (operation, expected) in cases {
        let operations = vec![operation];
        let error = evaluate_operations(
            &operations,
            &table(),
            &HashMap::new(),
            &[],
            &target_entry,
            &references,
            &Budget::default(),
        )
        .unwrap_err()
        .error;
        assert_eq!(error, EvaluationError::DefineLookup(expected));
    }

    // A dataset name no ItemGroupDef carries is a structured
    // dataset failure, distinct from the variable failures.
    let operations = vec![define_metadata_operation(
        "$label",
        "AETERM",
        "define_variable_label",
    )];
    let unknown_entry = crate::DatasetEntry::new("xx.xpt").with_name("XX");
    let error = evaluate_operations(
        &operations,
        &table(),
        &HashMap::new(),
        &[],
        &unknown_entry,
        &references,
        &Budget::default(),
    )
    .unwrap_err()
    .error;
    assert_eq!(
        error,
        EvaluationError::DefineLookup(crate::operations::DefineLookupError::DatasetNotFound)
    );

    // A missing Define document is a missing reference, not a
    // lookup failure inside one.
    let error = evaluate_operations(
        &operations,
        &table(),
        &HashMap::new(),
        &[],
        &target_entry,
        &EMPTY_REFERENCES,
        &Budget::default(),
    )
    .unwrap_err()
    .error;
    assert!(
        matches!(error, EvaluationError::MissingReference { .. }),
        "expected a missing-reference error: {error}"
    );
}

#[test]
fn keyed_length_operations_require_their_input_capabilities() {
    let target_entry = crate::DatasetEntry::new("dm.xpt");
    let references = crate::reference::define_xml::ReferenceData::new();
    let kinds = vec![
        OperationKind::VariableLength(
            crate::operations::variable_lengths::LengthMeasure::DeclaredMax,
        ),
        OperationKind::ProjectedValueLengthMax,
    ];
    for kind in kinds {
        let operations = vec![operation("$length", kind)];
        let error = evaluate_operations(
            &operations,
            &[],
            &HashMap::new(),
            &[],
            &target_entry,
            &references,
            &Budget::default(),
        )
        .unwrap_err()
        .error;
        let EvaluationError::InvalidDefinition { reason } = error else {
            panic!("expected a missing-context definition error: {error}");
        };
        assert!(
            reason.contains("requires") && reason.contains("evaluation rowspace"),
            "unexpected missing-context diagnostic: {reason}"
        );
    }
}

#[test]
fn variable_length_context_produces_a_keyed_result() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("variable_name", DataType::Utf8, true),
        Field::new("variable_length", DataType::Int64, true),
    ]));
    let summary = RecordBatch::try_new(
        schema,
        vec![
            Arc::new(StringArray::from(vec![
                Some("A"),
                Some("A"),
                Some("B"),
                Some(""),
                None,
            ])) as ArrayRef,
            Arc::new(Int64Array::from(vec![
                Some(3),
                Some(7),
                None,
                Some(99),
                Some(88),
            ])) as ArrayRef,
        ],
    )
    .unwrap();
    let summaries = vec![summary];
    let operations = vec![operation(
        "$declared_max",
        OperationKind::VariableLength(
            crate::operations::variable_lengths::LengthMeasure::DeclaredMax,
        ),
    )];
    let input_context = OperationInputContext::empty().with_variable_length_summaries(&summaries);
    let target_entry = crate::DatasetEntry::new("dm.xpt");

    let results = evaluate_operations_with_context(
        &operations,
        &[],
        &HashMap::new(),
        &input_context,
        &[],
        &target_entry,
        &EMPTY_REFERENCES,
        &Budget::default(),
    )
    .unwrap();

    let Some(EvaluatedOperation::KeyedInt64(values)) = results.get("$declared_max") else {
        panic!("expected a keyed integer result");
    };
    assert_eq!(values.get("A"), Some(Some(7)));
    assert_eq!(values.get("B"), Some(None));
    assert_eq!(values.get(""), None);
    assert_eq!(values.get("absent"), None);
}

#[test]
fn projected_value_length_context_produces_selected_lane_keys() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("TEXT", DataType::Utf8, true),
        Field::new("NUM", DataType::Int64, true),
        Field::new("UNSELECTED", DataType::Utf8, true),
    ]));
    let batch = RecordBatch::try_new(
        schema,
        vec![
            Arc::new(StringArray::from(vec![Some("abcd"), Some(""), None])) as ArrayRef,
            Arc::new(Int64Array::from(vec![1, 2, 3])) as ArrayRef,
            Arc::new(StringArray::from(vec![Some("much-longer"), None, None])) as ArrayRef,
        ],
    )
    .unwrap();
    let target = vec![batch];
    let selected = [0, 1];
    let operations = vec![operation("$max", OperationKind::ProjectedValueLengthMax)];
    let input_context =
        OperationInputContext::empty().with_projected_value_length_fields(&selected);
    let target_entry = crate::DatasetEntry::new("dm.xpt");

    let results = evaluate_operations_with_context(
        &operations,
        &target,
        &HashMap::new(),
        &input_context,
        &[],
        &target_entry,
        &EMPTY_REFERENCES,
        &Budget::default(),
    )
    .unwrap();

    let Some(EvaluatedOperation::KeyedInt64(values)) = results.get("$max") else {
        panic!("expected a keyed integer result");
    };
    assert_eq!(values.get("TEXT"), Some(Some(4)));
    assert_eq!(values.get("NUM"), Some(None));
    assert_eq!(values.get("UNSELECTED"), None);
}

#[test]
fn malformed_variable_length_input_stays_an_error() {
    let schema = Arc::new(Schema::new(vec![Field::new(
        "variable_name",
        DataType::Utf8,
        true,
    )]));
    let summary = RecordBatch::try_new(
        schema,
        vec![Arc::new(StringArray::from(vec![Some("A")])) as ArrayRef],
    )
    .unwrap();
    let summaries = vec![summary];
    let operations = vec![operation(
        "$declared_max",
        OperationKind::VariableLength(
            crate::operations::variable_lengths::LengthMeasure::DeclaredMax,
        ),
    )];
    let input_context = OperationInputContext::empty().with_variable_length_summaries(&summaries);
    let target_entry = crate::DatasetEntry::new("dm.xpt");

    let error = evaluate_operations_with_context(
        &operations,
        &[],
        &HashMap::new(),
        &input_context,
        &[],
        &target_entry,
        &EMPTY_REFERENCES,
        &Budget::default(),
    )
    .unwrap_err()
    .error;

    assert!(
        matches!(error, EvaluationError::UnknownColumn { .. }),
        "canonical input corruption must not downgrade to indeterminate: {error}"
    );
}

#[test]
fn empty_selected_lane_input_is_a_present_capability() {
    let target = table();
    let selected: [usize; 0] = [];
    let operations = vec![operation("$max", OperationKind::ProjectedValueLengthMax)];
    let input_context =
        OperationInputContext::empty().with_projected_value_length_fields(&selected);
    let target_entry = crate::DatasetEntry::new("dm.xpt");

    let results = evaluate_operations_with_context(
        &operations,
        &target,
        &HashMap::new(),
        &input_context,
        &[],
        &target_entry,
        &EMPTY_REFERENCES,
        &Budget::default(),
    )
    .unwrap();

    let Some(EvaluatedOperation::KeyedInt64(values)) = results.get("$max") else {
        panic!("expected a keyed integer result");
    };
    assert!(values.values().is_empty());
}

#[test]
fn numeric_min_evaluates_scalar_and_grouped_results() {
    use crate::operations::GroupKeyPart;

    let batch = RecordBatch::try_from_iter([
        (
            "KEY",
            Arc::new(StringArray::from(vec![
                Some("A"),
                Some("A"),
                Some("B"),
                Some("B"),
            ])) as ArrayRef,
        ),
        (
            "INT",
            Arc::new(Int64Array::from(vec![Some(3), Some(2), None, Some(10)])) as ArrayRef,
        ),
        (
            "FLOAT",
            Arc::new(Float64Array::from(vec![
                Some(3.5),
                Some(f64::NAN),
                Some(2.5),
                None,
            ])) as ArrayRef,
        ),
    ])
    .unwrap();
    let batches = vec![batch];
    let operations = vec![
        operation(
            "$min_int",
            OperationKind::Min {
                name: "INT".to_string(),
                source: TableSource::default(),
            },
        ),
        operation(
            "$min_float",
            OperationKind::Min {
                name: "FLOAT".to_string(),
                source: TableSource {
                    group: vec!["KEY".to_string()],
                    ..TableSource::default()
                },
            },
        ),
    ];

    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &Budget::default(),
    )
    .unwrap();

    let Some(EvaluatedOperation::Scalar(min_int)) = results.get("$min_int") else {
        panic!("expected a scalar minimum");
    };
    assert_eq!(min_int.value(), &crate::OutputValue::Int64(2));
    assert_eq!(min_int.data_type(), &DataType::Int64);

    let Some(EvaluatedOperation::GroupedExtrema(grouped)) = results.get("$min_float") else {
        panic!("expected a grouped minimum");
    };
    assert_eq!(grouped.data_type(), &DataType::Float64);
    assert_eq!(
        grouped.values().get(&[GroupKeyPart::Text("A")]),
        Some(&crate::OutputValue::Float64(3.5))
    );
    assert_eq!(
        grouped.values().get(&[GroupKeyPart::Text("B")]),
        Some(&crate::OutputValue::Float64(2.5))
    );
}

#[test]
fn scalar_mean_evaluates_as_float64_numeric() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("V", DataType::Int64, true),
        Field::new("K", DataType::Utf8, true),
    ]));
    let batch = RecordBatch::try_new(
        schema,
        vec![
            Arc::new(Int64Array::from(vec![Some(2), Some(3), None])) as ArrayRef,
            Arc::new(StringArray::from(vec![Some("x"), Some("x"), None])) as ArrayRef,
        ],
    )
    .unwrap();
    let operations = vec![operation(
        "$mean",
        OperationKind::Mean {
            name: "V".to_string(),
            source: TableSource {
                filter: vec![("K".to_string(), "x".to_string())],
                ..TableSource::default()
            },
        },
    )];

    let batches = vec![batch];
    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &Budget::default(),
    )
    .unwrap();

    let Some(EvaluatedOperation::Scalar(mean)) = results.get("$mean") else {
        panic!("expected a scalar mean");
    };
    assert_eq!(mean.value(), &crate::OutputValue::Float64(2.5));
    assert_eq!(mean.data_type(), &DataType::Float64);
}

#[test]
fn empty_numeric_min_retains_the_projected_arrow_type() {
    let schema = Arc::new(Schema::new(vec![Field::new("V", DataType::Float64, true)]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![Arc::new(Float64Array::from(Vec::<f64>::new())) as ArrayRef],
        )
        .unwrap(),
    ];
    let operations = vec![operation(
        "$min",
        OperationKind::Min {
            name: "V".to_string(),
            source: TableSource::default(),
        },
    )];

    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &Budget::default(),
    )
    .unwrap();

    let Some(EvaluatedOperation::Scalar(minimum)) = results.get("$min") else {
        panic!("expected a scalar minimum");
    };
    assert_eq!(minimum.value(), &crate::OutputValue::Null);
    assert_eq!(minimum.data_type(), &DataType::Float64);
}

const MULTI_IG_DEFINE_XML: &str = r#"<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
<Study OID="S1"><MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
<def:Standards>
  <def:Standard OID="STD.1" Name="STDTMIG" Type="IG" Version="3.4"/>
  <def:Standard OID="STD.2" Name="SDTMIG-MD" Type="IG" Version="1.0"/>
</def:Standards>
<ItemGroupDef OID="IG.DM" Name="DM" def:StandardOID="STD.1"/>
<ItemGroupDef OID="IG.MD" Name="MD" def:StandardOID="STD.2"/>
</MetaDataVersion></Study></ODM>"#;

const MULTI_IG_SDTM_JSON: &str = r#"{
    "version": "3.4",
    "_links": {"self": {"href": "/mdr/sdtmig/3-4"}},
    "classes": [{
        "name": "Special-Purpose",
        "ordinal": "1",
        "datasets": [{
            "name": "DM",
            "ordinal": "1",
            "label": "Demographics",
            "datasetVariables": [{"name": "STUDYID", "ordinal": "1", "core": "Req"}]
        }]
    }]
}"#;

const MULTI_IG_MD_JSON: &str = r#"{
    "version": "1.0",
    "_links": {"self": {"href": "/mdr/sdtmig-md/1-0"}},
    "classes": [{
        "name": "Findings",
        "ordinal": "1",
        "datasets": [{
            "name": "MD",
            "ordinal": "1",
            "label": "Device Measurements",
            "datasetVariables": [
                {"name": "MDTEST", "ordinal": "1", "label": "Device Measurement", "core": "Req"},
                {"name": "MDORRES", "ordinal": "2", "label": "Device Result", "core": "Exp"}
            ]
        }]
    }]
}"#;

fn multi_ig_references() -> crate::reference::define_xml::ReferenceData {
    let define =
        crate::DefineMetadata::from_xml(MULTI_IG_DEFINE_XML, None, None, &Budget::default())
            .unwrap();
    let default = crate::LibraryMetadata::from_json(
        "sdtmig",
        "3.4",
        MULTI_IG_SDTM_JSON,
        None,
        &Budget::default(),
    )
    .unwrap();
    let additional = crate::LibraryMetadata::from_json(
        "sdtmig-md",
        "1.0",
        MULTI_IG_MD_JSON,
        None,
        &Budget::default(),
    )
    .unwrap();
    crate::reference::define_xml::ReferenceData::new()
        .with_define(define)
        .with_library(default)
        .with_additional_library(additional)
        .unwrap()
}

#[test]
fn library_operations_resolve_the_tables_define_selected_ig() {
    let references = multi_ig_references();
    let target = crate::DatasetEntry::new("md.xpt")
        .with_name("MD")
        .with_domain("MD")
        .with_class("FINDINGS");
    let schema = Arc::new(Schema::new(vec![Field::new(
        "VARLBL",
        DataType::Utf8,
        true,
    )]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![Arc::new(StringArray::from(vec![Some("Device Measurement")])) as ArrayRef],
        )
        .unwrap(),
    ];
    let operations = vec![
        operation("$label", OperationKind::DomainLabel),
        operation("$custom", OperationKind::DomainIsCustom),
        operation(
            "$required",
            OperationKind::LibraryList(crate::operations::LibraryListQuery::RequiredVariables),
        ),
        operation(
            "$order",
            OperationKind::LibraryList(crate::operations::LibraryListQuery::ColumnOrder),
        ),
        operation(
            "$by_label",
            OperationKind::RowList(crate::operations::RowListQuery {
                key: "VARLBL".to_string(),
                kind: crate::operations::RowListKind::LibraryLabel {
                    attribute: "name".to_string(),
                },
            }),
        ),
    ];
    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &[target],
        &target,
        &references,
        &Budget::default(),
    )
    .unwrap();

    let Some(EvaluatedOperation::Scalar(label)) = results.get("$label") else {
        panic!("domain_label must produce a scalar");
    };
    assert_eq!(
        label.value(),
        &crate::OutputValue::Text("Device Measurements".to_string())
    );
    let Some(EvaluatedOperation::Scalar(custom)) = results.get("$custom") else {
        panic!("domain_is_custom must produce a scalar");
    };
    assert_eq!(custom.value(), &crate::OutputValue::Boolean(false));
    let Some(EvaluatedOperation::TextList(required)) = results.get("$required") else {
        panic!("required_variables must produce a text list");
    };
    assert_eq!(required.values(), ["MDTEST"]);
    let Some(EvaluatedOperation::TextList(order)) = results.get("$order") else {
        panic!("get_column_order_from_library must produce a text list");
    };
    assert_eq!(order.values(), ["MDTEST", "MDORRES"]);
    let Some(EvaluatedOperation::RowList { values, .. }) = results.get("$by_label") else {
        panic!("label_referenced_variable_metadata must produce row lists");
    };
    assert_eq!(values.get(Some("Device Measurement")), ["MDTEST"]);
}

#[test]
fn valid_codelist_dates_uses_the_tables_define_selected_ig() {
    let references = multi_ig_references().with_ct_catalog(vec![
        crate::CtPackageId::parse("sdtmct-2024-01-01").unwrap(),
        crate::CtPackageId::parse("sdtmig-mdct-2024-02-01").unwrap(),
    ]);
    let query = crate::operations::CtListQuery::ValidDates {
        package_types: None,
    };
    let dm = crate::DatasetEntry::new("dm.xpt")
        .with_name("DM")
        .with_domain("DM");
    let md = crate::DatasetEntry::new("md.xpt")
        .with_name("MD")
        .with_domain("MD");
    let dm_dates = query
        .evaluate(&references, &Budget::default(), Some(dm))
        .unwrap();
    assert_eq!(dm_dates.values(), ["2024-01-01"]);
    let md_dates = query
        .evaluate(&references, &Budget::default(), Some(md))
        .unwrap();
    assert_eq!(md_dates.values(), ["2024-02-01"]);
}
