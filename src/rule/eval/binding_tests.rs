use crate::rule::eval::operations::{
    EMPTY_REFERENCES, EvaluatedOperation, OperationResults, evaluate_operations,
};
use crate::rule::ir::{
    ComparisonLeaf, ComparisonOperand, MaxTarget, MembershipValues, NameRef, OperationKind,
    TableSource, TypedCheck, TypedOperation,
};
use arrow_array::{Array, ArrayRef, Int64Array, LargeStringArray, RecordBatch};
use arrow_buffer::Buffer;
use arrow_schema::{DataType, Field, Schema};
use std::collections::HashMap;
use std::mem::size_of;
use std::sync::Arc;

fn bind_check_for_batches<'a>(
    check: &TypedCheck,
    results: &'a OperationResults<'a>,
    batches: &[RecordBatch],
    budget: &crate::core::budget::Budget,
) -> Result<super::BoundCheck<'a>, super::CheckBindError> {
    bind_check_for_batches_in_domain(check, results, None, batches, budget)
}

fn bind_check_for_batches_in_domain<'a>(
    check: &TypedCheck,
    results: &'a OperationResults<'a>,
    domain: Option<&str>,
    batches: &[RecordBatch],
    budget: &crate::core::budget::Budget,
) -> Result<super::BoundCheck<'a>, super::CheckBindError> {
    let metadata = crate::check::engine::validate_table(batches).unwrap();
    super::bind_check(check, results, domain, &metadata, budget)
}

fn insert_boolean_scalar(
    results: &mut OperationResults<'_>,
    id: &str,
    value: Option<bool>,
    budget: &crate::core::budget::Budget,
) {
    let value = value.map_or(crate::OutputValue::Null, crate::OutputValue::Boolean);
    results.insert(
        id.to_string(),
        EvaluatedOperation::scalar(
            crate::operations::AggregateValue::from_owned_output(value, DataType::Boolean, budget)
                .unwrap(),
        ),
    );
}

fn empty_batches() -> Vec<RecordBatch> {
    vec![RecordBatch::new_empty(Arc::new(Schema::new(
        Vec::<Field>::new(),
    )))]
}

fn boolean_comparison(
    operator: crate::check::comparison::Operator,
    operand: ComparisonOperand,
) -> TypedCheck {
    TypedCheck::Comparison(ComparisonLeaf {
        operator,
        name: NameRef::Operation("$left".to_string()),
        operand,
        conversion: None,
    })
}

#[test]
fn row_invariant_boolean_literals_fold_with_null_absence_semantics() {
    use crate::check::comparison::Operator;
    use crate::core::outcome::RowOutcome;

    let budget = crate::core::budget::Budget::default();
    let batches = empty_batches();
    let cases = vec![
        (
            None,
            ComparisonOperand::Boolean(true),
            Operator::EqualTo,
            RowOutcome::Pass,
        ),
        (
            None,
            ComparisonOperand::Boolean(true),
            Operator::NotEqualTo,
            RowOutcome::Fail,
        ),
        (
            Some(true),
            ComparisonOperand::Text("True".to_string()),
            Operator::EqualTo,
            RowOutcome::Fail,
        ),
        (
            Some(true),
            ComparisonOperand::Text("False".to_string()),
            Operator::NotEqualTo,
            RowOutcome::Fail,
        ),
        (
            Some(false),
            ComparisonOperand::Text("False".to_string()),
            Operator::EqualTo,
            RowOutcome::Fail,
        ),
    ];
    for (actual, operand, operator, expected) in cases {
        let mut results = OperationResults::empty();
        insert_boolean_scalar(&mut results, "$left", actual, &budget);
        let check = boolean_comparison(operator, operand);
        let bound = bind_check_for_batches(&check, &results, &batches, &budget).unwrap();
        assert!(
            !bound.has_projections(),
            "the row-invariant comparison must not project"
        );
        let crate::check::plan::PlanNode::ConstantOutcome(outcome) = bound.plan().node() else {
            panic!("expected a constant outcome")
        };
        assert_eq!(*outcome, expected);
    }
}

#[test]
fn row_invariant_boolean_scalar_operations_fold_against_each_other() {
    use crate::check::comparison::Operator;
    use crate::core::outcome::RowOutcome;

    let budget = crate::core::budget::Budget::default();
    let batches = empty_batches();
    for (left, right, operator, expected) in [
        (Some(true), Some(true), Operator::EqualTo, RowOutcome::Fail),
        (Some(true), Some(false), Operator::EqualTo, RowOutcome::Pass),
        (
            Some(true),
            Some(false),
            Operator::NotEqualTo,
            RowOutcome::Fail,
        ),
        (None, Some(false), Operator::NotEqualTo, RowOutcome::Fail),
        (None, None, Operator::EqualTo, RowOutcome::Pass),
        (None, None, Operator::NotEqualTo, RowOutcome::Pass),
    ] {
        let mut results = OperationResults::empty();
        insert_boolean_scalar(&mut results, "$left", left, &budget);
        insert_boolean_scalar(&mut results, "$right", right, &budget);
        let check =
            boolean_comparison(operator, ComparisonOperand::Operation("$right".to_string()));
        let bound = bind_check_for_batches(&check, &results, &batches, &budget).unwrap();
        assert!(!bound.has_projections());
        let crate::check::plan::PlanNode::ConstantOutcome(outcome) = bound.plan().node() else {
            panic!("expected a constant outcome")
        };
        assert_eq!(*outcome, expected);
    }
}

#[test]
fn scalar_operation_binds_as_a_comparison_operand() {
    let schema = Arc::new(Schema::new(vec![Field::new("SEQ", DataType::Int64, true)]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![Arc::new(Int64Array::from(vec![10, 40, 20])) as ArrayRef],
        )
        .unwrap(),
    ];
    let operations = vec![TypedOperation {
        id: "$peak".to_string(),
        kind: OperationKind::Max(MaxTarget::Column {
            name: "SEQ".to_string(),
            source: TableSource::default(),
        }),
        path: "Operations[0]".to_string(),
    }];
    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &crate::core::budget::Budget::default(),
    )
    .unwrap();
    let check = TypedCheck::All(std::sync::Arc::new(vec![TypedCheck::Comparison(
        ComparisonLeaf {
            operator: crate::check::comparison::Operator::LessThan,
            name: NameRef::Column("SEQ".to_string()),
            operand: ComparisonOperand::Operation("$peak".to_string()),
            conversion: None,
        },
    )]));

    let bound = bind_check_for_batches(
        &check,
        &results,
        &batches,
        &crate::core::budget::Budget::default(),
    )
    .unwrap();
    let outcome = bound
        .plan()
        .collect(Some(&batches), &crate::core::budget::Budget::default())
        .unwrap();

    let tags: Vec<&str> = outcome
        .chunks()
        .iter()
        .flat_map(|chunk| chunk.iter().map(|tag| tag.unwrap()))
        .collect();
    assert_eq!(tags, ["fail", "pass", "fail"]);
    let Some(EvaluatedOperation::Scalar(peak)) = results.get("$peak") else {
        panic!("expected a scalar result");
    };
    assert_eq!(peak.value(), &crate::OutputValue::Int64(40));
}

#[test]
fn scalar_operation_in_the_tested_name_projects_beside_each_row() {
    let schema = Arc::new(Schema::new(vec![Field::new("SEQ", DataType::Int64, true)]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![Arc::new(Int64Array::from(vec![10, 40, 20])) as ArrayRef],
        )
        .unwrap(),
    ];
    let operations = vec![TypedOperation {
        id: "$count".to_string(),
        kind: OperationKind::Count {
            name: None,
            source: TableSource::default(),
        },
        path: "Operations[0]".to_string(),
    }];
    let budget = crate::core::budget::Budget::default();
    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    let check = TypedCheck::All(std::sync::Arc::new(vec![
        TypedCheck::Comparison(ComparisonLeaf {
            operator: crate::check::comparison::Operator::EqualTo,
            name: NameRef::Operation("$count".to_string()),
            operand: ComparisonOperand::Integer(3),
            conversion: None,
        }),
        TypedCheck::Comparison(ComparisonLeaf {
            operator: crate::check::comparison::Operator::GreaterThan,
            name: NameRef::Column("SEQ".to_string()),
            operand: ComparisonOperand::Integer(0),
            conversion: None,
        }),
    ]));

    let bound = bind_check_for_batches(
        &check,
        &results,
        &batches,
        &crate::core::budget::Budget::default(),
    )
    .unwrap();
    let projected = bound.project_batch(&batches[0], &budget).unwrap();
    let outcome = bound
        .plan()
        .collect(Some(std::slice::from_ref(projected.batch())), &budget)
        .unwrap();

    let tags: Vec<&str> = outcome
        .chunks()
        .iter()
        .flat_map(|chunk| chunk.iter().map(|tag| tag.unwrap()))
        .collect();
    assert_eq!(tags, ["fail", "fail", "fail"]);
}

#[test]
fn grouped_count_in_the_tested_name_projects_each_rows_group_value() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("SEQ", DataType::Int64, true),
    ]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("01"),
                    Some("01"),
                    Some("02"),
                ])) as ArrayRef,
                Arc::new(Int64Array::from(vec![1, 2, 1])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let mut source = TableSource::default();
    source.group = vec!["USUBJID".to_string()];
    let operations = vec![TypedOperation {
        id: "$counts".to_string(),
        kind: OperationKind::Count { name: None, source },
        path: "Operations[0]".to_string(),
    }];
    let budget = crate::core::budget::Budget::default();
    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    let check = TypedCheck::All(std::sync::Arc::new(vec![TypedCheck::Comparison(
        ComparisonLeaf {
            operator: crate::check::comparison::Operator::EqualTo,
            name: NameRef::Operation("$counts".to_string()),
            operand: ComparisonOperand::Integer(2),
            conversion: None,
        },
    )]));

    let bound = bind_check_for_batches(&check, &results, &batches, &budget).unwrap();
    let projected = bound.project_batch(&batches[0], &budget).unwrap();
    let outcome = bound
        .plan()
        .collect(Some(std::slice::from_ref(projected.batch())), &budget)
        .unwrap();

    let tags: Vec<&str> = outcome
        .chunks()
        .iter()
        .flat_map(|chunk| chunk.iter().map(|tag| tag.unwrap()))
        .collect();
    assert_eq!(tags, ["fail", "fail", "pass"]);
}

#[test]
fn grouped_date_extrema_operand_projects_through_composite_keys() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("STUDYID", DataType::Utf8, true),
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("DTC", DataType::Utf8, true),
    ]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("S1"),
                    Some("S1"),
                    Some("S2"),
                    Some("S2"),
                ])) as ArrayRef,
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("01"),
                    Some("01"),
                    Some("01"),
                    Some("01"),
                ])) as ArrayRef,
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("2024-01-05"),
                    Some("2024-01-03"),
                    Some("2024-02-07"),
                    Some("2024-02-05"),
                ])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let mut source = TableSource::default();
    source.group = vec!["STUDYID".to_string(), "USUBJID".to_string()];
    let operations = vec![TypedOperation {
        id: "$earliest".to_string(),
        kind: OperationKind::MinDate {
            name: "DTC".to_string(),
            source,
        },
        path: "Operations[0]".to_string(),
    }];
    let budget = crate::core::budget::Budget::default();
    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    let check = TypedCheck::All(std::sync::Arc::new(vec![TypedCheck::Comparison(
        ComparisonLeaf {
            operator: crate::check::comparison::Operator::EqualTo,
            name: NameRef::Column("DTC".to_string()),
            operand: ComparisonOperand::Operation("$earliest".to_string()),
            conversion: None,
        },
    )]));

    let bound = bind_check_for_batches(&check, &results, &batches, &budget).unwrap();
    let projected = bound.project_batch(&batches[0], &budget).unwrap();
    let outcome = bound
        .plan()
        .collect(Some(std::slice::from_ref(projected.batch())), &budget)
        .unwrap();

    let tags: Vec<&str> = outcome
        .chunks()
        .iter()
        .flat_map(|chunk| chunk.iter().map(|tag| tag.unwrap()))
        .collect();
    assert_eq!(tags, ["pass", "fail", "pass", "fail"]);
}

#[test]
fn cross_dataset_grouped_count_expands_prefixed_keys_on_both_sides() {
    let target_schema = Arc::new(Schema::new(vec![Field::new("SVSEQ", DataType::Utf8, true)]));
    let target_batches = vec![
        RecordBatch::try_new(
            target_schema,
            vec![Arc::new(arrow_array::StringArray::from(vec![
                Some("A"),
                Some("A"),
                Some("B"),
            ])) as ArrayRef],
        )
        .unwrap(),
    ];
    let source_schema = Arc::new(Schema::new(vec![Field::new("TVSEQ", DataType::Utf8, true)]));
    let source_batches = vec![
        RecordBatch::try_new(
            source_schema,
            vec![Arc::new(arrow_array::StringArray::from(vec![
                Some("A"),
                Some("A"),
                Some("B"),
            ])) as ArrayRef],
        )
        .unwrap(),
    ];
    let mut source = TableSource::default();
    source.domain = Some("TV".to_string());
    source.group = vec!["--SEQ".to_string()];
    let operations = vec![TypedOperation {
        id: "$counts".to_string(),
        kind: OperationKind::Count { name: None, source },
        path: "Operations[0]".to_string(),
    }];
    let mut sources = HashMap::new();
    sources.insert("TV".to_string(), &source_batches[..]);
    let budget = crate::core::budget::Budget::default();
    let results = evaluate_operations(
        &operations,
        &target_batches,
        &sources,
        &[],
        &crate::DatasetEntry::new("target").with_domain("SV"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    let check = TypedCheck::All(std::sync::Arc::new(vec![TypedCheck::Comparison(
        ComparisonLeaf {
            operator: crate::check::comparison::Operator::EqualTo,
            name: NameRef::Operation("$counts".to_string()),
            operand: ComparisonOperand::Integer(2),
            conversion: None,
        },
    )]));

    let bound =
        bind_check_for_batches_in_domain(&check, &results, Some("SV"), &target_batches, &budget)
            .unwrap();
    let projected = bound.project_batch(&target_batches[0], &budget).unwrap();
    let outcome = bound
        .plan()
        .collect(Some(std::slice::from_ref(projected.batch())), &budget)
        .unwrap();

    let tags: Vec<&str> = outcome
        .chunks()
        .iter()
        .flat_map(|chunk| chunk.iter().map(|tag| tag.unwrap()))
        .collect();
    assert_eq!(tags, ["fail", "fail", "pass"]);
}

#[test]
fn grouped_projection_rejects_incompatible_key_types_before_row_scanning() {
    let target_schema = Arc::new(Schema::new(vec![Field::new("SVSEQ", DataType::Utf8, true)]));
    let target_batches = vec![
        RecordBatch::try_new(
            target_schema,
            vec![Arc::new(arrow_array::StringArray::from(vec![Some("1")])) as ArrayRef],
        )
        .unwrap(),
    ];
    let source_schema = Arc::new(Schema::new(vec![Field::new(
        "TVSEQ",
        DataType::Int64,
        true,
    )]));
    let source_batches = vec![
        RecordBatch::try_new(
            source_schema,
            vec![Arc::new(Int64Array::from(Vec::<i64>::new())) as ArrayRef],
        )
        .unwrap(),
    ];
    let mut source = TableSource::default();
    source.domain = Some("TV".to_string());
    source.group = vec!["--SEQ".to_string()];
    let operations = vec![TypedOperation {
        id: "$counts".to_string(),
        kind: OperationKind::Count { name: None, source },
        path: "Operations[0]".to_string(),
    }];
    let mut sources = HashMap::new();
    sources.insert("TV".to_string(), &source_batches[..]);
    let budget = crate::core::budget::Budget::default();
    let results = evaluate_operations(
        &operations,
        &target_batches,
        &sources,
        &[],
        &crate::DatasetEntry::new("target").with_domain("SV"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    let check = TypedCheck::All(std::sync::Arc::new(vec![TypedCheck::Comparison(
        ComparisonLeaf {
            operator: crate::check::comparison::Operator::EqualTo,
            name: NameRef::Operation("$counts".to_string()),
            operand: ComparisonOperand::Integer(1),
            conversion: None,
        },
    )]));

    let error = match bind_check_for_batches_in_domain(
        &check,
        &results,
        Some("SV"),
        &target_batches,
        &budget,
    ) {
        Ok(_) => panic!("incompatible key types must reject binding"),
        Err(error) => error,
    };

    assert!(matches!(
        error,
        super::CheckBindError::Evaluation(
            crate::core::error::EvaluationError::IncompatibleTypes { .. }
        )
    ));
}

fn grouped_distinct_leaf(id: &str, value: &str) -> TypedCheck {
    TypedCheck::StringCheck(crate::check::string_checks::StringCheck::new(
        id.to_string(),
        crate::check::string_checks::StringPredicate::GroupedContainsOperation {
            case_insensitive: false,
            negated: true,
            value: value.to_string(),
        },
    ))
}

fn outcome_tags(
    bound: &super::BoundCheck<'_>,
    batch: &RecordBatch,
    budget: &crate::core::budget::Budget,
) -> Vec<String> {
    let outcome = bound
        .plan()
        .collect(Some(std::slice::from_ref(batch)), budget)
        .unwrap();
    outcome
        .chunks()
        .iter()
        .flat_map(|chunk| chunk.iter().map(|tag| tag.unwrap().to_string()))
        .collect()
}

#[test]
fn grouped_distinct_contains_tests_each_rows_group_set() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("STUDYID", DataType::Utf8, true),
        Field::new("TSPARMCD", DataType::Utf8, true),
    ]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("S1"),
                    Some("S1"),
                    Some("S2"),
                    Some("S2"),
                ])) as ArrayRef,
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("A"),
                    Some("B"),
                    Some("SSTDTC"),
                    Some("C"),
                ])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let mut source = TableSource::default();
    source.group = vec!["STUDYID".to_string()];
    let operations = vec![TypedOperation {
        id: "$sets".to_string(),
        kind: OperationKind::Distinct {
            name: "TSPARMCD".to_string(),
            source,
        },
        path: "Operations[0]".to_string(),
    }];
    let budget = crate::core::budget::Budget::default();
    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    // `does_not_contain` asserts containment: a row fails when its
    // group set lacks the literal.
    let check = TypedCheck::All(std::sync::Arc::new(vec![grouped_distinct_leaf(
        "$sets", "SSTDTC",
    )]));

    let bound = bind_check_for_batches(&check, &results, &batches, &budget).unwrap();

    assert_eq!(
        outcome_tags(&bound, &batches[0], &budget),
        ["fail", "fail", "pass", "pass"]
    );
}

#[test]
fn composite_grouped_distinct_matches_null_key_parts() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("EPOCH", DataType::Utf8, true),
        Field::new("DSDECOD", DataType::Utf8, true),
    ]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("A"),
                    None,
                    None,
                    Some("A"),
                ])) as ArrayRef,
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("BASE"),
                    Some("BASE"),
                    Some("FOLLOW"),
                    Some("FOLLOW"),
                ])) as ArrayRef,
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("X"),
                    Some("Y"),
                    Some("Z"),
                    Some("W"),
                ])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let mut source = TableSource::default();
    source.group = vec!["USUBJID".to_string(), "EPOCH".to_string()];
    let operations = vec![TypedOperation {
        id: "$sets".to_string(),
        kind: OperationKind::Distinct {
            name: "DSDECOD".to_string(),
            source,
        },
        path: "Operations[0]".to_string(),
    }];
    let budget = crate::core::budget::Budget::default();
    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    let check = TypedCheck::All(std::sync::Arc::new(vec![grouped_distinct_leaf(
        "$sets", "Y",
    )]));

    let bound = bind_check_for_batches(&check, &results, &batches, &budget).unwrap();

    // A null key part is a typed key part: the `(null, BASE)` row
    // matches the `(null, BASE)` group holding `Y`, while every
    // other tuple reads as the empty set.
    assert_eq!(
        outcome_tags(&bound, &batches[0], &budget),
        ["fail", "pass", "fail", "fail"]
    );
}

#[test]
fn cross_dataset_grouped_distinct_expands_prefixed_keys() {
    let target_schema = Arc::new(Schema::new(vec![Field::new("SVSEQ", DataType::Utf8, true)]));
    let target_batches = vec![
        RecordBatch::try_new(
            target_schema,
            vec![Arc::new(arrow_array::StringArray::from(vec![
                Some("A"),
                Some("B"),
                Some("C"),
            ])) as ArrayRef],
        )
        .unwrap(),
    ];
    let source_schema = Arc::new(Schema::new(vec![
        Field::new("TVSEQ", DataType::Utf8, true),
        Field::new("TVTERM", DataType::Utf8, true),
    ]));
    let source_batches = vec![
        RecordBatch::try_new(
            source_schema,
            vec![
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("A"),
                    Some("A"),
                    Some("B"),
                ])) as ArrayRef,
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("X"),
                    Some("X"),
                    Some("Y"),
                ])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let mut source = TableSource::default();
    source.domain = Some("TV".to_string());
    source.group = vec!["--SEQ".to_string()];
    let operations = vec![TypedOperation {
        id: "$sets".to_string(),
        kind: OperationKind::Distinct {
            name: "TVTERM".to_string(),
            source,
        },
        path: "Operations[0]".to_string(),
    }];
    let mut sources = HashMap::new();
    sources.insert("TV".to_string(), &source_batches[..]);
    let budget = crate::core::budget::Budget::default();
    let results = evaluate_operations(
        &operations,
        &target_batches,
        &sources,
        &[],
        &crate::DatasetEntry::new("target").with_domain("SV"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    let check = TypedCheck::All(std::sync::Arc::new(vec![grouped_distinct_leaf(
        "$sets", "X",
    )]));

    let bound =
        bind_check_for_batches_in_domain(&check, &results, Some("SV"), &target_batches, &budget)
            .unwrap();

    // `A` holds `X` in its cross-dataset group; `B` does not, and
    // the unobserved key `C` reads as the empty set.
    assert_eq!(
        outcome_tags(&bound, &target_batches[0], &budget),
        ["pass", "fail", "fail"]
    );
}

#[test]
fn grouped_distinct_rejects_incompatible_key_types_before_row_scanning() {
    let target_schema = Arc::new(Schema::new(vec![Field::new("SVSEQ", DataType::Utf8, true)]));
    let target_batches = vec![
        RecordBatch::try_new(
            target_schema,
            vec![Arc::new(arrow_array::StringArray::from(vec![Some("1")])) as ArrayRef],
        )
        .unwrap(),
    ];
    let source_schema = Arc::new(Schema::new(vec![
        Field::new("TVSEQ", DataType::Int64, true),
        Field::new("TVTERM", DataType::Utf8, true),
    ]));
    let source_batches = vec![
        RecordBatch::try_new(
            source_schema,
            vec![
                Arc::new(Int64Array::from(Vec::<i64>::new())) as ArrayRef,
                Arc::new(arrow_array::StringArray::from(Vec::<&str>::new())) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let mut source = TableSource::default();
    source.domain = Some("TV".to_string());
    source.group = vec!["--SEQ".to_string()];
    let operations = vec![TypedOperation {
        id: "$sets".to_string(),
        kind: OperationKind::Distinct {
            name: "TVTERM".to_string(),
            source,
        },
        path: "Operations[0]".to_string(),
    }];
    let mut sources = HashMap::new();
    sources.insert("TV".to_string(), &source_batches[..]);
    let budget = crate::core::budget::Budget::default();
    let results = evaluate_operations(
        &operations,
        &target_batches,
        &sources,
        &[],
        &crate::DatasetEntry::new("target").with_domain("SV"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    let check = TypedCheck::All(std::sync::Arc::new(vec![grouped_distinct_leaf(
        "$sets", "X",
    )]));

    let error = match bind_check_for_batches_in_domain(
        &check,
        &results,
        Some("SV"),
        &target_batches,
        &budget,
    ) {
        Ok(_) => panic!("incompatible key types must reject binding"),
        Err(error) => error,
    };

    assert!(matches!(
        error,
        super::CheckBindError::Evaluation(
            crate::core::error::EvaluationError::IncompatibleTypes { .. }
        )
    ));
}

#[test]
fn ungrouped_distinct_contains_folds_to_a_constant_outcome() {
    let schema = Arc::new(Schema::new(vec![Field::new(
        "TSPARMCD",
        DataType::Utf8,
        true,
    )]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![Arc::new(arrow_array::StringArray::from(vec![Some("A"), Some("B")])) as ArrayRef],
        )
        .unwrap(),
    ];
    let operations = vec![TypedOperation {
        id: "$values".to_string(),
        kind: OperationKind::Distinct {
            name: "TSPARMCD".to_string(),
            source: TableSource::default(),
        },
        path: "Operations[0]".to_string(),
    }];
    let budget = crate::core::budget::Budget::default();
    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();

    // `does_not_contain` asserts containment of the fixed literal
    // in the whole-table set: present rows pass everywhere, an
    // absent literal fails everywhere — independent of row order.
    let present = TypedCheck::All(std::sync::Arc::new(vec![grouped_distinct_leaf(
        "$values", "A",
    )]));
    let bound = bind_check_for_batches(&present, &results, &batches, &budget).unwrap();
    assert_eq!(outcome_tags(&bound, &batches[0], &budget), ["pass", "pass"]);

    let absent = TypedCheck::All(std::sync::Arc::new(vec![grouped_distinct_leaf(
        "$values", "Z",
    )]));
    let bound = bind_check_for_batches(&absent, &results, &batches, &budget).unwrap();
    assert_eq!(outcome_tags(&bound, &batches[0], &budget), ["fail", "fail"]);
}

#[test]
fn text_list_contains_folds_to_a_constant_outcome() {
    let schema = Arc::new(Schema::new(vec![Field::new("A", DataType::Utf8, true)]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![Arc::new(arrow_array::StringArray::from(vec![Some("x"), Some("y")])) as ArrayRef],
        )
        .unwrap(),
    ];
    let operations = vec![TypedOperation {
        id: "$domains".to_string(),
        kind: OperationKind::StudyDomains,
        path: "Operations[0]".to_string(),
    }];
    let entries = [
        crate::DatasetEntry::new("dm.xpt").with_domain("DM"),
        crate::DatasetEntry::new("ae.xpt").with_domain("AE"),
    ];
    let budget = crate::core::budget::Budget::default();
    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &entries,
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();

    let present = TypedCheck::All(std::sync::Arc::new(vec![grouped_distinct_leaf(
        "$domains", "DM",
    )]));
    let bound = bind_check_for_batches(&present, &results, &batches, &budget).unwrap();
    assert_eq!(outcome_tags(&bound, &batches[0], &budget), ["pass", "pass"]);

    let absent = TypedCheck::All(std::sync::Arc::new(vec![grouped_distinct_leaf(
        "$domains", "PO",
    )]));
    let bound = bind_check_for_batches(&absent, &results, &batches, &budget).unwrap();
    assert_eq!(outcome_tags(&bound, &batches[0], &budget), ["fail", "fail"]);
}

#[test]
fn distinct_operation_binds_a_membership_leaf() {
    let schema = Arc::new(Schema::new(vec![Field::new(
        "VISITNUM",
        DataType::Utf8,
        true,
    )]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![Arc::new(arrow_array::StringArray::from(vec![
                Some("1"),
                Some("4"),
                Some("2"),
            ])) as ArrayRef],
        )
        .unwrap(),
    ];
    let mut source = TableSource::default();
    source.domain = Some("TV".to_string());
    let operations = vec![TypedOperation {
        id: "$visits".to_string(),
        kind: OperationKind::Distinct {
            name: "VISITNUM".to_string(),
            source,
        },
        path: "Operations[0]".to_string(),
    }];
    let source_schema = Arc::new(Schema::new(vec![Field::new(
        "VISITNUM",
        DataType::Utf8,
        true,
    )]));
    let source_batches = vec![
        RecordBatch::try_new(
            source_schema,
            vec![Arc::new(arrow_array::StringArray::from(vec![Some("1"), Some("2")])) as ArrayRef],
        )
        .unwrap(),
    ];
    let mut sources = HashMap::new();
    sources.insert("TV".to_string(), &source_batches[..]);
    let budget = crate::core::budget::Budget::default();
    let results = evaluate_operations(
        &operations,
        &batches,
        &sources,
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    let check = TypedCheck::All(std::sync::Arc::new(vec![TypedCheck::Membership {
        name: NameRef::Column("VISITNUM".to_string()),
        values: MembershipValues::Operation("$visits".to_string()),
        mode: crate::check::membership::MembershipMode::Whole {
            negated: false,
            case_insensitive: false,
        },
        literal: false,
    }]));

    let bound = bind_check_for_batches(&check, &results, &batches, &budget).unwrap();
    let outcome = bound.plan().collect(Some(&batches), &budget).unwrap();

    let tags: Vec<&str> = outcome
        .chunks()
        .iter()
        .flat_map(|chunk| chunk.iter().map(|tag| tag.unwrap()))
        .collect();
    assert_eq!(tags, ["fail", "pass", "fail"]);
}

#[test]
fn numeric_distinct_operation_binds_a_membership_leaf() {
    let schema = Arc::new(Schema::new(vec![Field::new("SEQ", DataType::Int64, true)]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![Arc::new(Int64Array::from(vec![1, 3, 2])) as ArrayRef],
        )
        .unwrap(),
    ];
    let mut source = TableSource::default();
    source.domain = Some("TV".to_string());
    let operations = vec![TypedOperation {
        id: "$nums".to_string(),
        kind: OperationKind::Distinct {
            name: "SEQ".to_string(),
            source,
        },
        path: "Operations[0]".to_string(),
    }];
    let source_schema = Arc::new(Schema::new(vec![Field::new("SEQ", DataType::Int64, true)]));
    let source_batches = vec![
        RecordBatch::try_new(
            source_schema,
            vec![Arc::new(Int64Array::from(vec![1, 2, 2])) as ArrayRef],
        )
        .unwrap(),
    ];
    let mut sources = HashMap::new();
    sources.insert("TV".to_string(), &source_batches[..]);
    let budget = crate::core::budget::Budget::default();
    let results = evaluate_operations(
        &operations,
        &batches,
        &sources,
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    let check = TypedCheck::All(std::sync::Arc::new(vec![TypedCheck::Membership {
        name: NameRef::Column("SEQ".to_string()),
        values: MembershipValues::Operation("$nums".to_string()),
        mode: crate::check::membership::MembershipMode::Whole {
            negated: false,
            case_insensitive: false,
        },
        literal: false,
    }]));

    let bound = bind_check_for_batches(&check, &results, &batches, &budget).unwrap();
    let outcome = bound.plan().collect(Some(&batches), &budget).unwrap();

    let tags: Vec<&str> = outcome
        .chunks()
        .iter()
        .flat_map(|chunk| chunk.iter().map(|tag| tag.unwrap()))
        .collect();
    assert_eq!(tags, ["fail", "pass", "fail"]);
}

#[test]
fn distinct_operation_presence_tests_collection_emptiness() {
    let schema = Arc::new(Schema::new(vec![Field::new("SEQ", DataType::Int64, true)]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![Arc::new(Int64Array::from(vec![1, 3, 2])) as ArrayRef],
        )
        .unwrap(),
    ];
    let mut source = TableSource::default();
    source.domain = Some("TV".to_string());
    let operations = vec![TypedOperation {
        id: "$nums".to_string(),
        kind: OperationKind::Distinct {
            name: "SEQ".to_string(),
            source,
        },
        path: "Operations[0]".to_string(),
    }];
    let source_schema = Arc::new(Schema::new(vec![Field::new("SEQ", DataType::Int64, true)]));
    let source_batches = vec![
        RecordBatch::try_new(
            source_schema,
            vec![Arc::new(Int64Array::from(vec![1, 2, 2])) as ArrayRef],
        )
        .unwrap(),
    ];
    let mut sources = HashMap::new();
    sources.insert("TV".to_string(), &source_batches[..]);
    let budget = crate::core::budget::Budget::default();
    let results = evaluate_operations(
        &operations,
        &batches,
        &sources,
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    let check = TypedCheck::All(std::sync::Arc::new(vec![TypedCheck::Presence {
        name: NameRef::Operation("$nums".to_string()),
        operator: crate::check::presence::PresenceOperator::NonEmpty,
    }]));

    let bound = bind_check_for_batches(&check, &results, &batches, &budget).unwrap();
    let outcome = bound.plan().collect(Some(&batches), &budget).unwrap();

    let tags: Vec<&str> = outcome
        .chunks()
        .iter()
        .flat_map(|chunk| chunk.iter().map(|tag| tag.unwrap()))
        .collect();
    assert_eq!(tags, ["fail", "fail", "fail"]);
}

#[test]
fn regex_leaf_binds_the_expanded_column() {
    let schema = Arc::new(Schema::new(vec![Field::new("VISIT", DataType::Utf8, true)]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![Arc::new(arrow_array::StringArray::from(vec![
                Some("AB1"),
                Some("A1"),
                Some("C"),
            ])) as ArrayRef],
        )
        .unwrap(),
    ];
    let budget = crate::core::budget::Budget::default();
    let results = evaluate_operations(
        &[],
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    let check = TypedCheck::All(std::sync::Arc::new(vec![TypedCheck::Regex {
        name: NameRef::Column("VISIT".to_string()),
        pattern: Arc::new(crate::check::regex::Pattern::compile("[A-Z][0-9]", false).unwrap()),
        target: crate::check::regex::Target::Whole,
        fails_on_match: true,
    }]));
    let bound = bind_check_for_batches(&check, &results, &batches, &budget).unwrap();
    let outcome = bound.plan().collect(Some(&batches), &budget).unwrap();

    let tags: Vec<&str> = outcome
        .chunks()
        .iter()
        .flat_map(|chunk| chunk.iter().map(|tag| tag.unwrap()))
        .collect();
    assert_eq!(tags, ["pass", "fail", "pass"]);
}

#[test]
fn plain_string_leaf_binds_the_expanded_column() {
    let schema = Arc::new(Schema::new(vec![Field::new(
        "SVTERM",
        DataType::Utf8,
        true,
    )]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![Arc::new(arrow_array::StringArray::from(vec![
                Some("ALPHA"),
                Some("BETA"),
                Some("ALPS"),
            ])) as ArrayRef],
        )
        .unwrap(),
    ];
    let budget = crate::core::budget::Budget::default();
    let results = evaluate_operations(
        &[],
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    // `starts_with` is the violation condition: rows whose cell
    // starts with the affix fail.
    let check = TypedCheck::All(std::sync::Arc::new(vec![TypedCheck::StringCheck(
        crate::check::string_checks::StringCheck::new(
            "--TERM".to_string(),
            crate::check::string_checks::StringPredicate::StartsWith("ALP".to_string()),
        ),
    )]));

    let bound =
        bind_check_for_batches_in_domain(&check, &results, Some("SV"), &batches, &budget).unwrap();

    assert_eq!(
        outcome_tags(&bound, &batches[0], &budget),
        ["fail", "pass", "fail"]
    );
}

#[test]
fn not_substring_of_binds_a_distinct_operation_candidate_set() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("FATESTCD", DataType::Utf8, true),
        Field::new("FATEST", DataType::Utf8, true),
    ]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("BMI"),
                    Some("WEIGHT"),
                    Some("XYZ"),
                ])) as ArrayRef,
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("Body Mass Index"),
                    Some("WEIGHT measurement"),
                    Some("Other"),
                ])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let operations = vec![TypedOperation {
        id: "$names".to_string(),
        kind: OperationKind::Distinct {
            name: "FATEST".to_string(),
            source: TableSource::default(),
        },
        path: "Operations[0]".to_string(),
    }];
    let budget = crate::core::budget::Budget::default();
    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    // `is_not_substring_of` fails a row whose cell — as a LIKE
    // pattern — appears inside no candidate string.
    let check = TypedCheck::All(std::sync::Arc::new(vec![TypedCheck::StringCheck(
        crate::check::string_checks::StringCheck::new(
            "FATESTCD".to_string(),
            crate::check::string_checks::StringPredicate::NotSubstringOf(
                crate::check::string_checks::SubstringCandidates::Operation("$names".to_string()),
            ),
        ),
    )]));

    let bound = bind_check_for_batches(&check, &results, &batches, &budget).unwrap();

    // `BMI` appears inside no collected test name, `WEIGHT`
    // appears inside "Weight" case-sensitively, `XYZ` inside none.
    assert_eq!(
        outcome_tags(&bound, &batches[0], &budget),
        ["fail", "pass", "fail"]
    );
}

#[test]
fn case_insensitive_leaf_binds_an_extract_metadata_operand() {
    let schema = Arc::new(Schema::new(vec![Field::new("LABEL", DataType::Utf8, true)]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![Arc::new(arrow_array::StringArray::from(vec![
                Some("dm"),
                Some("DM"),
                Some("xy"),
            ])) as ArrayRef],
        )
        .unwrap(),
    ];
    let operations = vec![TypedOperation {
        id: "$name".to_string(),
        kind: OperationKind::ExtractMetadata {
            attribute: crate::rule::ir::ExtractAttribute::DatasetName,
        },
        path: "Operations[0]".to_string(),
    }];
    let budget = crate::core::budget::Budget::default();
    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("dm.xpt")
            .with_name("dm")
            .with_domain("DM"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    // `not_equal_to_case_insensitive` fails a row whose cell
    // differs from the metadata operand, case ignored.
    let check = TypedCheck::All(std::sync::Arc::new(vec![TypedCheck::StringCheck(
        crate::check::string_checks::StringCheck::new(
            "LABEL".to_string(),
            crate::check::string_checks::StringPredicate::CaseInsensitive {
                negated: true,
                operand: crate::check::string_checks::StringOperand::Metadata("$name".to_string())
                    .into(),
            },
        ),
    )]));

    let bound = bind_check_for_batches(&check, &results, &batches, &budget).unwrap();

    // The dataset name evaluates to "DM"; "dm" and "DM" equal it
    // case-insensitively, "xy" does not.
    assert_eq!(
        outcome_tags(&bound, &batches[0], &budget),
        ["pass", "pass", "fail"]
    );
}

#[test]
fn date_leaf_binds_a_min_date_scalar_operand() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("STDTC", DataType::Utf8, true),
        Field::new("SRCDTC", DataType::Utf8, true),
    ]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("2020-01-01"),
                    Some("2023-06-01"),
                    Some("unparseable"),
                ])) as ArrayRef,
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("2021-01-01"),
                    Some("2021-01-01"),
                    Some("2021-01-01"),
                ])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let operations = vec![TypedOperation {
        id: "$min".to_string(),
        kind: OperationKind::MinDate {
            name: "SRCDTC".to_string(),
            source: TableSource::default(),
        },
        path: "Operations[0]".to_string(),
    }];
    let budget = crate::core::budget::Budget::default();
    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    // Rows whose date precedes the operand fail; unparseable
    // cells are incomparable and pass.
    let check = TypedCheck::Date(crate::check::date::DateCheck::comparison(
        "STDTC".to_string(),
        crate::check::comparison::Operator::LessThan,
        crate::check::date::DateComponent::Auto,
        crate::check::date::ParsedDateOperand::Column("$min".to_string()),
    ));

    let bound = bind_check_for_batches(&check, &results, &batches, &budget).unwrap();

    assert_eq!(
        outcome_tags(&bound, &batches[0], &budget),
        ["fail", "pass", "pass"]
    );
}

#[test]
fn date_leaf_binds_a_min_date_scalar_left_operand() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("STDTC", DataType::Utf8, true),
        Field::new("SRCDTC", DataType::Utf8, true),
    ]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("2020-01-01"),
                    Some("2023-06-01"),
                    Some("unparseable"),
                ])) as ArrayRef,
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("2021-01-01"),
                    Some("2021-01-01"),
                    Some("2021-01-01"),
                ])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let operations = vec![TypedOperation {
        id: "$min".to_string(),
        kind: OperationKind::MinDate {
            name: "SRCDTC".to_string(),
            source: TableSource::default(),
        },
        path: "Operations[0]".to_string(),
    }];
    let budget = crate::core::budget::Budget::default();
    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    let check = TypedCheck::Date(crate::check::date::DateCheck::comparison(
        "$min".to_string(),
        crate::check::comparison::Operator::LessThan,
        crate::check::date::DateComponent::Auto,
        crate::check::date::ParsedDateOperand::Column("STDTC".to_string()),
    ));

    let bound = bind_check_for_batches(&check, &results, &batches, &budget).unwrap();
    let projected = bound.project_batch(&batches[0], &budget).unwrap();

    assert_eq!(
        outcome_tags(&bound, projected.batch(), &budget),
        ["pass", "fail", "pass"]
    );
}

#[test]
fn date_leaf_empty_scalar_makes_rows_incomparable() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("STDTC", DataType::Utf8, true),
        Field::new("SRCDTC", DataType::Utf8, true),
    ]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("2020-01-01"),
                    Some("2023-06-01"),
                ])) as ArrayRef,
                Arc::new(arrow_array::StringArray::from(vec![Some(""), Some("")])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let operations = vec![TypedOperation {
        id: "$min".to_string(),
        kind: OperationKind::MinDate {
            name: "SRCDTC".to_string(),
            source: TableSource::default(),
        },
        path: "Operations[0]".to_string(),
    }];
    let budget = crate::core::budget::Budget::default();
    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    // The aggregate found no valid date, so the operand binds as
    // missing and every row is incomparable.
    let check = TypedCheck::Date(crate::check::date::DateCheck::comparison(
        "STDTC".to_string(),
        crate::check::comparison::Operator::LessThan,
        crate::check::date::DateComponent::Auto,
        crate::check::date::ParsedDateOperand::Column("$min".to_string()),
    ));

    let bound = bind_check_for_batches(&check, &results, &batches, &budget).unwrap();

    assert_eq!(outcome_tags(&bound, &batches[0], &budget), ["pass", "pass"]);
}

#[test]
fn date_validity_leaf_binds_the_expanded_column() {
    let schema = Arc::new(Schema::new(vec![Field::new("AEDTC", DataType::Utf8, true)]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![Arc::new(arrow_array::StringArray::from(vec![
                Some("2021-05-01"),
                Some("not-a-date"),
            ])) as ArrayRef],
        )
        .unwrap(),
    ];
    let budget = crate::core::budget::Budget::default();
    let results = evaluate_operations(
        &[],
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    let check = TypedCheck::Date(crate::check::date::DateCheck::validity(
        "--DTC".to_string(),
        crate::check::date::DateValidity::InvalidDate,
    ));

    let bound =
        bind_check_for_batches_in_domain(&check, &results, Some("AE"), &batches, &budget).unwrap();

    assert_eq!(outcome_tags(&bound, &batches[0], &budget), ["pass", "fail"]);
}

#[test]
fn enumerated_leaf_expands_the_series_base() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("AETERM1", DataType::Utf8, true),
        Field::new("AETERM2", DataType::Utf8, true),
    ]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("ALPHA"),
                    None,
                    Some("ALPHA"),
                ])) as ArrayRef,
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("ALPHA"),
                    Some("BETA"),
                    None,
                ])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let budget = crate::core::budget::Budget::default();
    let results = evaluate_operations(
        &[],
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    let check = TypedCheck::Enumerated {
        name: "--TERM".to_string(),
        predicate: crate::check::enumerated_columns::EnumeratedPredicate::Inconsistent,
    };

    let bound =
        bind_check_for_batches_in_domain(&check, &results, Some("AE"), &batches, &budget).unwrap();

    assert_eq!(
        outcome_tags(&bound, &batches[0], &budget),
        ["pass", "fail", "pass"]
    );
}

fn loinc_leaf(name: &str) -> crate::reference::external_dictionary::DictionaryCheck {
    crate::reference::external_dictionary::DictionaryCheck::new(
        name.to_string(),
        "is_valid_loinc_code_reference",
        crate::reference::external_dictionary::LookupOptions {
            case_insensitive: false,
            filter_attribute: Some("version".to_string()),
            filter_value: Some("$ver".to_string()),
        },
    )
    .unwrap()
}

fn text_batch() -> (Vec<RecordBatch>, crate::core::budget::Budget) {
    let schema = Arc::new(Schema::new(vec![Field::new(
        "LBTESTCD",
        DataType::Utf8,
        true,
    )]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![Arc::new(arrow_array::StringArray::from(vec![Some("1001-1")])) as ArrayRef],
        )
        .unwrap(),
    ];
    (batches, crate::core::budget::Budget::default())
}

#[test]
fn dictionary_leaf_binds_a_symbolic_version_filter() {
    let (batches, budget) = text_batch();
    let operations = vec![TypedOperation {
        id: "$ver".to_string(),
        kind: OperationKind::ExtractMetadata {
            attribute: crate::rule::ir::ExtractAttribute::DatasetName,
        },
        path: "Operations[0]".to_string(),
    }];
    let entry = crate::DatasetEntry::new("dm.xpt")
        .with_name("dm")
        .with_domain("DM");
    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &[],
        &entry,
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    let leaf = loinc_leaf("--TESTCD")
        .with_filter_id("$ver".to_string())
        .unwrap();
    let check = TypedCheck::DictionaryCheck(leaf);

    let bound = bind_check_for_batches_in_domain(&check, &results, Some("LB"), &batches, &budget);

    assert!(bound.is_ok(), "binding failed: {:?}", bound.err());
}

#[test]
fn dictionary_version_scalars_compare_numerically_without_erasing_text() {
    let (batches, budget) = text_batch();
    let xml = r#"<?xml version="1.0"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S"><MetaDataVersion OID="M" def:DefineVersion="2.1.0">
    <ItemGroupDef OID="IG.LB" Name="LB"/>
    <CodeList OID="C"><ExternalCodeList Dictionary="LOINC" Version="2.10"/></CodeList>
  </MetaDataVersion></Study>
</ODM>"#;
    let define = crate::DefineMetadata::from_xml(xml, None, None, &budget)
        .expect("the fixture define parses");
    let dictionary = crate::ExternalDictionary::from_files(
        crate::ExternalDictionaryType::Loinc,
        [(
            "Loinc.csv",
            r#"LOINC_NUM,COMPONENT,STATUS,VersionLastChanged
"100-1","ROW","ACTIVE","2.9"
"#,
        )],
        Some("2.9"),
        &budget,
    )
    .expect("the LOINC fixture loads");
    let references = crate::reference::define_xml::ReferenceData::new()
        .with_define(define)
        .with_external_dictionary(dictionary)
        .expect("one dictionary per family");
    let operations = vec![
        TypedOperation {
            id: "$define".to_string(),
            kind: OperationKind::ExternalDictionaryVersion {
                dictionary_type: crate::ExternalDictionaryType::Loinc,
                from_define: true,
            },
            path: "Operations[0]".to_string(),
        },
        TypedOperation {
            id: "$distribution".to_string(),
            kind: OperationKind::ExternalDictionaryVersion {
                dictionary_type: crate::ExternalDictionaryType::Loinc,
                from_define: false,
            },
            path: "Operations[1]".to_string(),
        },
    ];
    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("lb.xpt").with_domain("LB"),
        &references,
        &budget,
    )
    .unwrap();
    assert_eq!(results.dictionary_version("$define"), Some("2.10"));
    assert_eq!(results.dictionary_version("$distribution"), Some("2.9"));

    for (left, right, tags) in [
        ("$define", "$distribution", ["pass"]),
        ("$distribution", "$define", ["fail"]),
    ] {
        let check = TypedCheck::Comparison(ComparisonLeaf {
            operator: crate::check::comparison::Operator::GreaterThan,
            name: NameRef::Operation(left.to_string()),
            operand: ComparisonOperand::Operation(right.to_string()),
            conversion: None,
        });
        let bound = bind_check_for_batches(&check, &results, &batches, &budget).unwrap();
        assert_eq!(outcome_tags(&bound, &batches[0], &budget), tags);
        assert_eq!(bound.projection_position("$define"), None);
        assert_eq!(bound.projection_position("$distribution"), None);
    }
}

#[test]
fn dictionary_leaf_rejects_an_undefined_filter_id() {
    let (batches, budget) = text_batch();
    let results = evaluate_operations(
        &[],
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    let leaf = loinc_leaf("LBTESTCD")
        .with_filter_id("$missing".to_string())
        .unwrap();
    let check = TypedCheck::DictionaryCheck(leaf);

    let bound = bind_check_for_batches(&check, &results, &batches, &budget);

    match bound {
        Err(super::CheckBindError::Evaluation(error)) => {
            assert!(format!("{error}").contains("not defined before use"))
        }
        Err(super::CheckBindError::InvalidVersion(text)) => {
            panic!("unexpected invalid version: {text}")
        }
        Ok(_) => panic!("an undefined filter id must not bind"),
    }
}

#[test]
fn meddra_version_leaf_binds_a_symbolic_version() {
    let (batches, budget) = text_batch();
    let operations = vec![TypedOperation {
        id: "$ver".to_string(),
        kind: OperationKind::ExtractMetadata {
            attribute: crate::rule::ir::ExtractAttribute::DatasetName,
        },
        path: "Operations[0]".to_string(),
    }];
    let entry = crate::DatasetEntry::new("dm.xpt")
        .with_name("dm")
        .with_domain("DM");
    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &[],
        &entry,
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    let leaf = crate::reference::external_dictionary::MeddraVersionCheck::new(
        "LBTESTCD".to_string(),
        crate::reference::external_dictionary::MeddraVersionOperand::Operation("$ver".to_string()),
    )
    .unwrap();
    let check = TypedCheck::MeddraVersion(leaf);

    let bound = bind_check_for_batches(&check, &results, &batches, &budget);

    assert!(bound.is_ok(), "binding failed: {:?}", bound.err());
}

#[test]
fn table_leaf_binds_whole_table_checks() {
    let schema = Arc::new(Schema::new(vec![Field::new("K", DataType::Utf8, true)]));
    let batches = vec![
        RecordBatch::try_new(
            schema.clone(),
            vec![Arc::new(arrow_array::StringArray::from(vec![Some("a"), Some("x")])) as ArrayRef],
        )
        .unwrap(),
        RecordBatch::try_new(
            schema,
            vec![Arc::new(arrow_array::StringArray::from(vec![Some("a")])) as ArrayRef],
        )
        .unwrap(),
    ];
    let budget = crate::core::budget::Budget::default();
    let results = evaluate_operations(
        &[],
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    let check = TypedCheck::All(std::sync::Arc::new(vec![TypedCheck::TableCheck(
        crate::check::table_checks::WholeTableCheck::Columns(
            crate::check::table_checks::TableCheck::new(
                crate::check::table_checks::TableOperator::UniqueSet { negated: true },
                "K".to_string(),
                Vec::new(),
            ),
        ),
    )]));

    let bound = bind_check_for_batches(&check, &results, &batches, &budget).unwrap();
    let outcome = bound.plan().collect(Some(&batches), &budget).unwrap();

    let tags: Vec<&str> = outcome
        .chunks()
        .iter()
        .flat_map(|chunk| chunk.iter().map(|tag| tag.unwrap()))
        .collect();
    assert_eq!(tags, ["fail", "pass", "fail"]);
}

#[test]
fn row_list_operation_existence_does_not_inspect_row_values() {
    let schema = Arc::new(Schema::new(vec![Field::new(
        "RDOMAIN",
        DataType::Utf8,
        true,
    )]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![Arc::new(arrow_array::StringArray::from(vec![Some("AE")])) as ArrayRef],
        )
        .unwrap(),
    ];
    let operations = vec![TypedOperation {
        id: "$rdomain_variables".to_string(),
        kind: OperationKind::RowList(crate::operations::RowListQuery {
            key: "RDOMAIN".to_string(),
            kind: crate::operations::RowListKind::ReferencedDomainVariables {
                child: "CO".to_string(),
            },
        }),
        path: "Operations[0]".to_string(),
    }];
    let budget = crate::core::budget::Budget::default();
    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    let presence = |operator| {
        TypedCheck::All(
            (vec![TypedCheck::Presence {
                name: NameRef::Operation("$rdomain_variables".to_string()),
                operator,
            }])
            .into(),
        )
    };

    let exists = bind_check_for_batches(
        &presence(crate::check::presence::PresenceOperator::Exists),
        &results,
        &batches,
        &budget,
    )
    .unwrap();
    let not_exists = bind_check_for_batches(
        &presence(crate::check::presence::PresenceOperator::NotExists),
        &results,
        &batches,
        &budget,
    )
    .unwrap();

    assert_eq!(outcome_tags(&exists, &batches[0], &budget), ["fail"]);
    assert_eq!(outcome_tags(&not_exists, &batches[0], &budget), ["pass"]);
}

#[test]
fn row_list_leaf_binds_row_keyed_membership_lists() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("RDOMAIN", DataType::Utf8, true),
        Field::new("IDVAR", DataType::Utf8, true),
    ]));
    let batches = vec![
        RecordBatch::try_new(
            schema.clone(),
            vec![
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("AE"),
                    Some("AE"),
                    Some("CM"),
                    None,
                    Some("AE"),
                    Some("AE"),
                ])) as ArrayRef,
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("USUBJID"),
                    Some("NOTVAR"),
                    Some("CMSEQ"),
                    Some("USUBJID"),
                    Some(""),
                    None,
                ])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let ae_schema = Schema::new(vec![
        Field::new("STUDYID", DataType::Utf8, true),
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("AESEQ", DataType::Int64, true),
    ]);
    let cm_schema = Schema::new(vec![Field::new("CMSEQ", DataType::Int64, true)]);
    let entries = vec![
        crate::DatasetEntry::new("co.xpt")
            .with_domain("CO")
            .with_schema(schema.as_ref()),
        crate::DatasetEntry::new("ae.xpt")
            .with_domain("AE")
            .with_schema(&ae_schema),
        crate::DatasetEntry::new("cm.xpt")
            .with_domain("CM")
            .with_schema(&cm_schema),
    ];
    let operations = vec![TypedOperation {
        id: "$rdomain_variables".to_string(),
        kind: OperationKind::RowList(crate::operations::RowListQuery {
            key: "RDOMAIN".to_string(),
            kind: crate::operations::RowListKind::ReferencedDomainVariables {
                child: "CO".to_string(),
            },
        }),
        path: "Operations[0]".to_string(),
    }];
    let budget = crate::core::budget::Budget::default();
    let references = crate::reference::define_xml::ReferenceData::new();
    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &entries,
        &entries[0],
        &references,
        &budget,
    )
    .unwrap();
    let check = TypedCheck::RowList(crate::rule::ir::RowListLeaf {
        id: "$rdomain_variables".to_string(),
        mode: crate::check::string_checks::RowListPredicate::NotContainedBy,
        name: Some("IDVAR".to_string()),
    });

    let bound = bind_check_for_batches(&check, &results, &batches, &budget).unwrap();

    assert_eq!(
        outcome_tags(&bound, &batches[0], &budget),
        ["pass", "fail", "pass", "fail", "fail", "fail"]
    );
    for (operator, tags) in [
        (
            crate::check::presence::PresenceOperator::NonEmpty,
            ["fail", "fail", "fail", "pass", "fail", "fail"],
        ),
        (
            crate::check::presence::PresenceOperator::Empty,
            ["pass", "pass", "pass", "fail", "pass", "pass"],
        ),
    ] {
        let mut check = TypedCheck::Presence {
            name: NameRef::Operation("$rdomain_variables".to_string()),
            operator,
        };
        for _ in 0..crate::rule::ir::MAX_CHECK_DEPTH {
            check = TypedCheck::All(std::sync::Arc::new(vec![check]));
        }
        let bound = bind_check_for_batches(&check, &results, &batches, &budget).unwrap();
        assert_eq!(outcome_tags(&bound, &batches[0], &budget), tags);
    }
}

fn grouped_date_setup() -> (
    Vec<RecordBatch>,
    Vec<TypedOperation>,
    crate::core::budget::Budget,
) {
    // The scan filter admits only `2024-01-10` rows, so subject
    // `03` — whose one date never matches — forms no group while
    // `01` and `02` group around their matching rows.
    let schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("DTC", DataType::Utf8, true),
    ]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("01"),
                    Some("01"),
                    Some("02"),
                    Some("03"),
                ])) as ArrayRef,
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("2024-01-10"),
                    Some("2024-01-05"),
                    Some("2024-01-10"),
                    Some("2024-03-10"),
                ])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let mut source = TableSource::default();
    source.group = vec!["USUBJID".to_string()];
    source.filter = vec![("DTC".to_string(), "2024-01-10".to_string())];
    let operations = vec![TypedOperation {
        id: "$latest".to_string(),
        kind: OperationKind::MaxDate {
            name: "DTC".to_string(),
            source,
        },
        path: "Operations[0]".to_string(),
    }];
    (batches, operations, crate::core::budget::Budget::default())
}

#[test]
fn grouped_date_extrema_binds_as_a_per_row_date_operand() {
    let (batches, operations, budget) = grouped_date_setup();
    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    // Rows whose date is before their own group's latest fail:
    // the earlier January row of subject `01` only. Subject `03`
    // has no group — the absent key projects an empty text, an
    // incomparable missing date, so the row passes.
    let check = TypedCheck::Date(crate::check::date::DateCheck::comparison(
        "DTC".to_string(),
        crate::check::comparison::Operator::LessThan,
        crate::check::date::DateComponent::Auto,
        crate::check::date::ParsedDateOperand::Column("$latest".to_string()),
    ));

    let bound = bind_check_for_batches(&check, &results, &batches, &budget).unwrap();
    let projected = bound.project_batch(&batches[0], &budget).unwrap();
    let outcome = bound
        .plan()
        .collect(Some(std::slice::from_ref(projected.batch())), &budget)
        .unwrap();
    let tags: Vec<&str> = outcome
        .chunks()
        .iter()
        .flat_map(|chunk| chunk.iter().map(|tag| tag.unwrap()))
        .collect();
    assert_eq!(tags, ["pass", "fail", "pass", "pass"]);
}

#[test]
fn grouped_extrema_presence_scans_each_rows_projected_value() {
    let (batches, operations, budget) = grouped_date_setup();
    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    // `empty` fails where the row's own group has no date — only
    // subject `03`, whose key is absent from every group. A
    // whole-map constant fold cannot express this row dependence.
    let check = TypedCheck::Presence {
        name: NameRef::Operation("$latest".to_string()),
        operator: crate::check::presence::PresenceOperator::Empty,
    };

    let bound = bind_check_for_batches(&check, &results, &batches, &budget).unwrap();
    let projected = bound.project_batch(&batches[0], &budget).unwrap();
    let outcome = bound
        .plan()
        .collect(Some(std::slice::from_ref(projected.batch())), &budget)
        .unwrap();
    let tags: Vec<&str> = outcome
        .chunks()
        .iter()
        .flat_map(|chunk| chunk.iter().map(|tag| tag.unwrap()))
        .collect();
    assert_eq!(tags, ["pass", "pass", "pass", "fail"]);

    // `non_empty` inverts the same per-row reading.
    let check = TypedCheck::Presence {
        name: NameRef::Operation("$latest".to_string()),
        operator: crate::check::presence::PresenceOperator::NonEmpty,
    };
    let bound = bind_check_for_batches(&check, &results, &batches, &budget).unwrap();
    let projected = bound.project_batch(&batches[0], &budget).unwrap();
    let outcome = bound
        .plan()
        .collect(Some(std::slice::from_ref(projected.batch())), &budget)
        .unwrap();
    let tags: Vec<&str> = outcome
        .chunks()
        .iter()
        .flat_map(|chunk| chunk.iter().map(|tag| tag.unwrap()))
        .collect();
    assert_eq!(tags, ["fail", "fail", "fail", "pass"]);
}

#[test]
fn grouped_count_presence_treats_zero_as_populated() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("DTC", DataType::Utf8, true),
    ]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("01"),
                    Some("02"),
                    Some("03"),
                ])) as ArrayRef,
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("2024-01-10"),
                    Some("2024-02-10"),
                    Some("2024-03-10"),
                ])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let mut source = TableSource::default();
    source.group = vec!["USUBJID".to_string()];
    // The count groups the source on a filter only subject `01`
    // rows meet, so `02`/`03` project the absent-key zero.
    source.filter = vec![("DTC".to_string(), "2024-01-10".to_string())];
    let operations = vec![TypedOperation {
        id: "$count".to_string(),
        kind: OperationKind::Count { name: None, source },
        path: "Operations[0]".to_string(),
    }];
    let budget = crate::core::budget::Budget::default();
    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    let check = TypedCheck::Presence {
        name: NameRef::Operation("$count".to_string()),
        operator: crate::check::presence::PresenceOperator::Empty,
    };

    let bound = bind_check_for_batches(&check, &results, &batches, &budget).unwrap();
    let projected = bound.project_batch(&batches[0], &budget).unwrap();
    let outcome = bound
        .plan()
        .collect(Some(std::slice::from_ref(projected.batch())), &budget)
        .unwrap();
    let tags: Vec<&str> = outcome
        .chunks()
        .iter()
        .flat_map(|chunk| chunk.iter().map(|tag| tag.unwrap()))
        .collect();
    assert_eq!(tags, ["pass", "pass", "pass"]);
}

#[test]
fn grouped_text_binds_as_a_string_metadata_operand_column() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("DTC", DataType::Utf8, true),
    ]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("01"),
                    Some("01"),
                    Some("02"),
                ])) as ArrayRef,
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("2024-01-10"),
                    Some("2024-01-05"),
                    Some("2024-02-10"),
                ])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let mut source = TableSource::default();
    source.group = vec!["USUBJID".to_string()];
    let operations = vec![TypedOperation {
        id: "$latest".to_string(),
        kind: OperationKind::MaxDate {
            name: "DTC".to_string(),
            source,
        },
        path: "Operations[0]".to_string(),
    }];
    let budget = crate::core::budget::Budget::default();
    let results = evaluate_operations(
        &operations,
        &batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    // `not_equal_to_case_insensitive` reads each row's own group
    // value as the operand: the second row differs from its
    // group's maximum and fails; the other two match it.
    let check = TypedCheck::StringCheck(crate::check::string_checks::StringCheck::new(
        "DTC".to_string(),
        crate::check::string_checks::StringPredicate::CaseInsensitive {
            negated: true,
            operand: crate::StringOperand::Metadata("$latest".to_string()).into(),
        },
    ));

    let bound = bind_check_for_batches(&check, &results, &batches, &budget).unwrap();
    let projected = bound.project_batch(&batches[0], &budget).unwrap();
    let outcome = bound
        .plan()
        .collect(Some(std::slice::from_ref(projected.batch())), &budget)
        .unwrap();
    let tags: Vec<&str> = outcome
        .chunks()
        .iter()
        .flat_map(|chunk| chunk.iter().map(|tag| tag.unwrap()))
        .collect();
    assert_eq!(tags, ["pass", "fail", "pass"]);
}

fn keyed_int64_results(
    entries: &[(&str, Option<i64>)],
    budget: &crate::core::budget::Budget,
) -> OperationResults<'static> {
    let values =
        crate::operations::VariableLengthValues::from_keyed_entries_for_tests(entries, budget)
            .unwrap();
    let mut results = OperationResults::empty();
    results.insert(
        "$lengths".to_string(),
        EvaluatedOperation::KeyedInt64(values),
    );
    results
}

fn keyed_fixture_results(budget: &crate::core::budget::Budget) -> OperationResults<'static> {
    keyed_int64_results(
        &[
            ("ZERO", Some(0)),
            ("NULLISH", None),
            ("", Some(7)),
            ("mixed", Some(11)),
        ],
        budget,
    )
}

fn keyed_comparison_check(operand: ComparisonOperand) -> TypedCheck {
    TypedCheck::Comparison(ComparisonLeaf {
        operator: crate::check::comparison::Operator::EqualTo,
        name: NameRef::Operation("$lengths".to_string()),
        operand,
        conversion: None,
    })
}

fn keyed_rowspace_batches() -> Vec<RecordBatch> {
    let schema = Arc::new(Schema::new(vec![Field::new(
        "variable_name",
        DataType::Utf8,
        true,
    )]));
    vec![
        RecordBatch::try_new(
            schema.clone(),
            vec![Arc::new(arrow_array::StringArray::from(vec![
                Some("ZERO"),
                Some("NULLISH"),
                Some("ABSENT"),
                None,
                Some(""),
                Some("MIXED"),
            ])) as ArrayRef],
        )
        .unwrap(),
        RecordBatch::try_new(
            schema,
            vec![Arc::new(arrow_array::StringArray::from(vec![
                Some("mixed"),
                Some("ZERO"),
                Some(""),
                Some("NULLISH"),
            ])) as ArrayRef],
        )
        .unwrap(),
    ]
}

fn int64_cells(array: &ArrayRef) -> Vec<Option<i64>> {
    let values = array.as_any().downcast_ref::<Int64Array>().unwrap();
    (0..values.len())
        .map(|row| {
            if values.is_null(row) {
                None
            } else {
                Some(values.value(row))
            }
        })
        .collect()
}

#[test]
fn keyed_int64_projects_exact_keys_row_wise_in_each_batch() {
    let budget = crate::core::budget::Budget::default();
    let results = keyed_fixture_results(&budget);
    let batches = keyed_rowspace_batches();
    let check = keyed_comparison_check(ComparisonOperand::Integer(0));
    let bound = bind_check_for_batches(&check, &results, &batches, &budget).unwrap();

    let first = bound.project_batch(&batches[0], &budget).unwrap();
    assert_eq!(first.batch().num_rows(), batches[0].num_rows());
    assert_eq!(first.batch().num_columns(), batches[0].num_columns() + 1);
    let field = first.batch().schema().field(1).clone();
    assert_eq!(field.name(), "$lengths");
    assert_eq!(field.data_type(), &DataType::Int64);
    assert!(field.is_nullable());
    assert_eq!(
        int64_cells(first.batch().column(1)),
        [
            Some(0),
            None,
            None,
            None,
            Some(7),
            // Case is exact: the map holds `mixed`, not `MIXED`.
            None,
        ]
    );

    let second = bound.project_batch(&batches[1], &budget).unwrap();
    assert_eq!(second.batch().num_rows(), batches[1].num_rows());
    assert_eq!(
        int64_cells(second.batch().column(1)),
        [Some(11), Some(0), Some(7), None]
    );
    assert!(!Arc::ptr_eq(
        first.batch().column(1),
        second.batch().column(1)
    ));
}

fn bind_keyed_rowspace(batches: &[RecordBatch]) -> Result<(), super::CheckBindError> {
    let budget = crate::core::budget::Budget::default();
    let results = keyed_fixture_results(&budget);
    let check = keyed_comparison_check(ComparisonOperand::Integer(0));
    bind_check_for_batches(&check, &results, batches, &budget).map(|_| ())
}

#[test]
fn keyed_int64_requires_a_text_variable_name_before_scanning() {
    let missing = vec![RecordBatch::new_empty(Arc::new(Schema::new(vec![
        Field::new("other_name", DataType::Utf8, true),
    ])))];
    assert!(matches!(
        bind_keyed_rowspace(&missing),
        Err(super::CheckBindError::Evaluation(
            crate::core::error::EvaluationError::UnknownColumn { .. }
        ))
    ));

    let mistyped = vec![RecordBatch::new_empty(Arc::new(Schema::new(vec![
        Field::new("variable_name", DataType::Int64, true),
    ])))];
    assert!(matches!(
        bind_keyed_rowspace(&mistyped),
        Err(super::CheckBindError::Evaluation(
            crate::core::error::EvaluationError::IncompatibleTypes { .. }
        ))
    ));

    let large_schema = Arc::new(Schema::new(vec![Field::new(
        "variable_name",
        DataType::LargeUtf8,
        true,
    )]));
    let large = vec![
        RecordBatch::try_new(
            large_schema,
            vec![Arc::new(LargeStringArray::from(vec![Some("ZERO")])) as ArrayRef],
        )
        .unwrap(),
    ];
    assert!(bind_keyed_rowspace(&large).is_ok());
}

#[test]
fn keyed_int64_output_projection_registers_once() {
    let budget = crate::core::budget::Budget::default();
    let results = keyed_fixture_results(&budget);
    let batches = keyed_rowspace_batches();
    let check = TypedCheck::Presence {
        name: NameRef::Column("variable_name".to_string()),
        operator: crate::check::presence::PresenceOperator::Exists,
    };
    let metadata = crate::check::engine::validate_table(&batches).unwrap();
    let mut bound = bind_check_for_batches(&check, &results, &batches, &budget).unwrap();
    assert_eq!(bound.projection_position("$lengths"), None);

    assert!(
        bound
            .project_output("$lengths", &results, None, &metadata, &budget)
            .unwrap()
    );
    assert_eq!(bound.projection_position("$lengths"), Some(0));
    // Output registration uses the same projection-position dedupe
    // as check consumption: a repeated reference appends no second array.
    assert!(
        bound
            .project_output("$lengths", &results, None, &metadata, &budget)
            .unwrap()
    );
    let projected = bound.project_batch(&batches[0], &budget).unwrap();
    assert_eq!(
        projected.batch().num_columns(),
        batches[0].num_columns() + 1
    );
    assert_eq!(int64_cells(projected.batch().column(1))[0], Some(0));
}

#[test]
fn repeated_keyed_int64_check_references_share_one_projection() {
    let budget = crate::core::budget::Budget::default();
    let results = keyed_fixture_results(&budget);
    let batches = keyed_rowspace_batches();
    let leaf = |operator, value| {
        TypedCheck::Comparison(ComparisonLeaf {
            operator,
            name: NameRef::Operation("$lengths".to_string()),
            operand: ComparisonOperand::Integer(value),
            conversion: None,
        })
    };
    let check = TypedCheck::All(
        vec![
            leaf(crate::check::comparison::Operator::EqualTo, 0),
            leaf(crate::check::comparison::Operator::GreaterThan, 6),
        ]
        .into(),
    );
    let bound = bind_check_for_batches(&check, &results, &batches, &budget).unwrap();

    assert_eq!(bound.projection_position("$lengths"), Some(0));
    let projected = bound.project_batch(&batches[0], &budget).unwrap();
    assert_eq!(
        projected.batch().num_columns(),
        batches[0].num_columns() + 1
    );
}

#[test]
fn keyed_int64_binds_as_a_row_wise_comparison_operand() {
    let budget = crate::core::budget::Budget::default();
    let results = keyed_int64_results(&[("A", Some(2)), ("B", Some(0))], &budget);
    let schema = Arc::new(Schema::new(vec![
        Field::new("variable_name", DataType::Utf8, true),
        Field::new("variable_length", DataType::Int64, true),
    ]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("A"),
                    Some("A"),
                    Some("B"),
                    Some("ABSENT"),
                ])) as ArrayRef,
                Arc::new(Int64Array::from(vec![Some(2), Some(1), Some(0), Some(2)])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let check = TypedCheck::Comparison(ComparisonLeaf {
        operator: crate::check::comparison::Operator::EqualTo,
        name: NameRef::Column("variable_length".to_string()),
        operand: ComparisonOperand::Operation("$lengths".to_string()),
        conversion: None,
    });
    let bound = bind_check_for_batches(&check, &results, &batches, &budget).unwrap();
    let projected = bound.project_batch(&batches[0], &budget).unwrap();

    assert_eq!(
        outcome_tags(&bound, projected.batch(), &budget),
        ["fail", "pass", "fail", "pass"]
    );
}

#[test]
fn keyed_int64_presence_scans_the_row_dependent_nullability() {
    let budget = crate::core::budget::Budget::default();
    let results = keyed_fixture_results(&budget);
    let batches = keyed_rowspace_batches();
    for (operator, expected) in [
        (
            crate::check::presence::PresenceOperator::Empty,
            ["pass", "fail", "fail", "fail", "pass", "fail"],
        ),
        (
            crate::check::presence::PresenceOperator::NonEmpty,
            ["fail", "pass", "pass", "pass", "fail", "pass"],
        ),
    ] {
        let check = TypedCheck::Presence {
            name: NameRef::Operation("$lengths".to_string()),
            operator,
        };
        let bound = bind_check_for_batches(&check, &results, &batches, &budget).unwrap();
        let projected = bound.project_batch(&batches[0], &budget).unwrap();
        assert_eq!(outcome_tags(&bound, projected.batch(), &budget), expected);
    }
}

#[test]
fn keyed_int64_accepts_an_exactly_integral_float_literal() {
    let budget = crate::core::budget::Budget::default();
    let results = keyed_fixture_results(&budget);
    let batches = keyed_rowspace_batches();
    let check = keyed_comparison_check(ComparisonOperand::Float(0.0));
    let bound = bind_check_for_batches(&check, &results, &batches, &budget).unwrap();
    let projected = bound.project_batch(&batches[0], &budget).unwrap();

    assert_eq!(
        outcome_tags(&bound, projected.batch(), &budget),
        ["fail", "pass", "pass", "pass", "pass", "pass"]
    );
}

#[test]
fn keyed_int64_projection_reserves_the_nullable_array_bytes() {
    let unlimited = crate::core::budget::Budget::default();
    let results = keyed_fixture_results(&unlimited);
    let batches = keyed_rowspace_batches();
    let check = keyed_comparison_check(ComparisonOperand::Integer(0));
    let bound = bind_check_for_batches(&check, &results, &batches, &unlimited).unwrap();
    let rows = batches[0].num_rows();
    let output_columns = batches[0].num_columns() + 1;
    // The projection is nullable even if a batch resolves every
    // key, so the independent expectation includes both the value
    // payload and the validity bitmap allowance.
    let expected = output_columns * size_of::<ArrayRef>()
        + size_of::<RecordBatch>()
        + size_of::<Schema>()
        + output_columns * size_of::<arrow_schema::FieldRef>()
        + rows * size_of::<i64>()
        + rows.div_ceil(8)
        + size_of::<Int64Array>()
        + 3 * size_of::<Buffer>()
        + size_of::<Field>()
        + "$lengths".len()
        + size_of::<String>()
        + 3 * size_of::<Buffer>();
    let measured = {
        let projected = bound.project_batch(&batches[0], &unlimited).unwrap();
        let reserved = unlimited.usage().0;
        assert_eq!(reserved, expected);
        drop(projected);
        reserved
    };
    assert_eq!(unlimited.usage().0, 0);

    let short = crate::core::budget::Budget::new(Some(measured - 1), None);
    let bound = bind_check_for_batches(&check, &results, &batches, &short).unwrap();
    assert!(matches!(
        bound.project_batch(&batches[0], &short),
        Err(crate::core::error::EvaluationError::CapacityExceeded { .. })
    ));
    assert_eq!(short.usage().0, 0);

    let exact = crate::core::budget::Budget::new(Some(measured), None);
    let bound = bind_check_for_batches(&check, &results, &batches, &exact).unwrap();
    let projected = bound.project_batch(&batches[0], &exact).unwrap();
    assert_eq!(exact.usage().0, measured);
    assert_eq!(projected.batch().num_rows(), batches[0].num_rows());
    drop(projected);
    assert_eq!(exact.usage().0, 0);
}

fn metadata_result<'a>(
    batches: &'a [RecordBatch],
    budget: &crate::core::budget::Budget,
) -> OperationResults<'a> {
    let operations = vec![TypedOperation {
        id: "$name".to_string(),
        kind: OperationKind::ExtractMetadata {
            attribute: crate::rule::ir::ExtractAttribute::DatasetName,
        },
        path: "Operations[0]".to_string(),
    }];
    evaluate_operations(
        &operations,
        batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("dm.xpt")
            .with_name("dm")
            .with_domain("DM"),
        &EMPTY_REFERENCES,
        budget,
    )
    .unwrap()
}

fn bind_string_metadata_operand<'a>(
    predicate: crate::check::string_checks::StringPredicate,
    results: &'a OperationResults<'a>,
    batches: &[RecordBatch],
    budget: &crate::core::budget::Budget,
) -> super::BoundCheck<'a> {
    let check = TypedCheck::All(std::sync::Arc::new(vec![TypedCheck::StringCheck(
        crate::check::string_checks::StringCheck::new("TEXT".to_string(), predicate),
    )]));
    bind_check_for_batches(&check, results, batches, budget).unwrap()
}

fn projected_outcome_tags(
    bound: &super::BoundCheck<'_>,
    batch: &RecordBatch,
    budget: &crate::core::budget::Budget,
) -> Vec<String> {
    let projected = bound.project_batch(batch, budget).unwrap();
    let outcome = bound
        .plan()
        .collect(Some(std::slice::from_ref(projected.batch())), budget)
        .unwrap();
    outcome
        .chunks()
        .iter()
        .flat_map(|chunk| chunk.iter().map(|tag| tag.unwrap().to_string()))
        .collect()
}

fn one_text_batch(values: &[Option<&str>]) -> Vec<RecordBatch> {
    vec![
        RecordBatch::try_new(
            Arc::new(Schema::new(vec![Field::new("TEXT", DataType::Utf8, true)])),
            vec![Arc::new(arrow_array::StringArray::from(values.to_vec())) as ArrayRef],
        )
        .unwrap(),
    ]
}

#[test]
fn prefix_not_equal_binds_scalar_and_grouped_metadata_text_operands() {
    let budget = crate::core::budget::Budget::default();
    let batches = one_text_batch(&[Some("DMX"), Some("DZZ")]);
    let results = metadata_result(&batches, &budget);
    let bound = bind_string_metadata_operand(
        crate::check::string_checks::StringPredicate::Prefix {
            negated: true,
            width: 2,
            operand: crate::check::string_checks::StringOperand::Metadata("$name".to_string())
                .into(),
        },
        &results,
        &batches,
        &budget,
    );
    assert_eq!(
        projected_outcome_tags(&bound, &batches[0], &budget),
        ["pass", "fail"]
    );

    let schema = Arc::new(Schema::new(vec![
        Field::new("GRP", DataType::Utf8, true),
        Field::new("DTC", DataType::Utf8, true),
        Field::new("TEXT", DataType::Utf8, true),
    ]));
    let grouped_batches = vec![
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(arrow_array::StringArray::from(vec![Some("A"), Some("A")])) as ArrayRef,
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("2024-01-01"),
                    Some("2024-01-02"),
                ])) as ArrayRef,
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("2024-01-01X"),
                    Some("2024-01-02X"),
                ])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let mut source = TableSource::default();
    source.group = vec!["GRP".to_string()];
    let operations = vec![TypedOperation {
        id: "$earliest".to_string(),
        kind: OperationKind::MinDate {
            name: "DTC".to_string(),
            source,
        },
        path: "Operations[0]".to_string(),
    }];
    let results = evaluate_operations(
        &operations,
        &grouped_batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    let bound = bind_string_metadata_operand(
        crate::check::string_checks::StringPredicate::Prefix {
            negated: true,
            width: 10,
            operand: crate::check::string_checks::StringOperand::Metadata("$earliest".to_string())
                .into(),
        },
        &results,
        &grouped_batches,
        &budget,
    );
    assert_eq!(
        projected_outcome_tags(&bound, &grouped_batches[0], &budget),
        ["pass", "fail"]
    );
}

#[test]
fn suffix_equal_binds_scalar_and_grouped_metadata_text_operands() {
    let budget = crate::core::budget::Budget::default();
    let batches = one_text_batch(&[Some("XDM"), Some("XZZ")]);
    let results = metadata_result(&batches, &budget);
    let bound = bind_string_metadata_operand(
        crate::check::string_checks::StringPredicate::Suffix {
            negated: false,
            width: 2,
            operand: crate::check::string_checks::StringOperand::Metadata("$name".to_string())
                .into(),
        },
        &results,
        &batches,
        &budget,
    );
    assert_eq!(
        projected_outcome_tags(&bound, &batches[0], &budget),
        ["fail", "pass"]
    );

    let schema = Arc::new(Schema::new(vec![
        Field::new("GRP", DataType::Utf8, true),
        Field::new("DTC", DataType::Utf8, true),
        Field::new("TEXT", DataType::Utf8, true),
    ]));
    let grouped_batches = vec![
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(arrow_array::StringArray::from(vec![Some("A"), Some("A")])) as ArrayRef,
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("2024-01-01"),
                    Some("2024-01-02"),
                ])) as ArrayRef,
                Arc::new(arrow_array::StringArray::from(vec![
                    Some("X2024-01-01"),
                    Some("X2024-01-02"),
                ])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let mut source = TableSource::default();
    source.group = vec!["GRP".to_string()];
    let operations = vec![TypedOperation {
        id: "$earliest".to_string(),
        kind: OperationKind::MinDate {
            name: "DTC".to_string(),
            source,
        },
        path: "Operations[0]".to_string(),
    }];
    let results = evaluate_operations(
        &operations,
        &grouped_batches,
        &HashMap::new(),
        &[],
        &crate::DatasetEntry::new("target"),
        &EMPTY_REFERENCES,
        &budget,
    )
    .unwrap();
    let bound = bind_string_metadata_operand(
        crate::check::string_checks::StringPredicate::Suffix {
            negated: false,
            width: 10,
            operand: crate::check::string_checks::StringOperand::Metadata("$earliest".to_string())
                .into(),
        },
        &results,
        &grouped_batches,
        &budget,
    );
    assert_eq!(
        projected_outcome_tags(&bound, &grouped_batches[0], &budget),
        ["fail", "pass"]
    );
}

fn string_batch_with(values: Vec<Option<&str>>) -> Vec<RecordBatch> {
    let schema = Arc::new(Schema::new(vec![Field::new(
        "CELL",
        DataType::LargeUtf8,
        true,
    )]));
    vec![
        RecordBatch::try_new(
            schema,
            vec![Arc::new(LargeStringArray::from(values)) as ArrayRef],
        )
        .unwrap(),
    ]
}

fn string_batch() -> Vec<RecordBatch> {
    string_batch_with(vec![Some("xxneedlezz")])
}

fn insert_text_scalar(
    results: &mut OperationResults<'_>,
    id: &str,
    value: String,
    budget: &crate::core::budget::Budget,
) {
    results.insert(
        id.to_string(),
        EvaluatedOperation::scalar(
            crate::operations::AggregateValue::from_owned_output(
                crate::OutputValue::Text(value),
                DataType::LargeUtf8,
                budget,
            )
            .unwrap(),
        ),
    );
}

fn scalar_contains_check() -> TypedCheck {
    TypedCheck::StringCheck(crate::check::string_checks::StringCheck::new(
        "CELL".to_string(),
        crate::check::string_checks::StringPredicate::contains(
            crate::StringOperand::Metadata("$needle".to_string()),
            false,
            false,
        ),
    ))
}

#[test]
fn scalar_contains_needle_keeps_its_working_reservation_for_the_bound_plan() {
    let budget = crate::core::budget::Budget::default();
    let mut results = OperationResults::empty();
    let text = "needle".to_string();
    let text_bytes = text.len();
    insert_text_scalar(&mut results, "$needle", text, &budget);
    let empty_batches = string_batch_with(vec![None, Some("")]);
    let batches = string_batch();
    assert_eq!(budget.usage().0, text_bytes);
    let bound =
        bind_check_for_batches(&scalar_contains_check(), &results, &batches, &budget).unwrap();
    assert_eq!(
        budget.usage().0,
        text_bytes,
        "binding shares the scalar result and neither copies nor compiles its needle"
    );
    assert!(
        !bound.has_projections(),
        "a scalar containment leaf must not need a row projection"
    );
    // A scalar-only binding owns every result it uses through `Arc`.
    // Rebuilding the empty projection vector drops the test-only type-level
    // borrow of `results` without moving any borrowed projection value.
    let super::BoundCheck {
        plan,
        projections,
        guarded_absent_columns,
    } = bound;
    assert!(projections.is_empty());
    drop(projections);
    let bound = super::BoundCheck {
        plan,
        projections: Vec::new(),
        guarded_absent_columns,
    };
    drop(results);
    assert_eq!(
        budget.usage().0,
        text_bytes,
        "the shared scalar Arc keeps the operation result alive for the bound plan"
    );
    bound.plan().collect(Some(&empty_batches), &budget).unwrap();
    assert_eq!(
        budget.usage().0,
        text_bytes,
        "null and empty left cells must not compile the needle"
    );
    bound.plan().collect(Some(&batches), &budget).unwrap();
    assert!(
        budget.usage().0 > text_bytes,
        "the first non-empty left cell compiles the needle once and keeps its permit"
    );
    drop(bound);
    assert_eq!(budget.usage().0, 0);
}

#[test]
fn scalar_string_operands_share_the_operation_result_allocation() {
    let budget = crate::core::budget::Budget::default();
    let mut results = OperationResults::empty();
    let text = "needle".to_string();
    let text_bytes = text.len();
    insert_text_scalar(&mut results, "$needle", text, &budget);
    assert_eq!(budget.usage().0, text_bytes);
    let batches = one_text_batch(&[Some("needle")]);
    for predicate in [
        crate::check::string_checks::StringPredicate::CaseInsensitive {
            negated: false,
            operand: crate::StringOperand::Metadata("$needle".to_string()).into(),
        },
        crate::check::string_checks::StringPredicate::Prefix {
            negated: true,
            width: 2,
            operand: crate::StringOperand::Metadata("$needle".to_string()).into(),
        },
        crate::check::string_checks::StringPredicate::Suffix {
            negated: false,
            width: 2,
            operand: crate::StringOperand::Metadata("$needle".to_string()).into(),
        },
    ] {
        let bound = bind_string_metadata_operand(predicate, &results, &batches, &budget);
        assert_eq!(
            budget.usage().0,
            text_bytes,
            "binding a scalar string operand must not copy the operation result"
        );
        drop(bound);
        assert_eq!(budget.usage().0, text_bytes);
    }
    drop(results);
    assert_eq!(budget.usage().0, 0);
}

#[test]
fn scalar_contains_needle_reserves_before_allocating() {
    let setup_budget = crate::core::budget::Budget::default();
    let mut results = OperationResults::empty();
    insert_text_scalar(&mut results, "$needle", "a".repeat(2048), &setup_budget);
    let budget = crate::core::budget::Budget::new(Some(1024), None);
    let empty_batches = string_batch_with(vec![None, Some("")]);
    let batches = string_batch();
    let bound =
        bind_check_for_batches(&scalar_contains_check(), &results, &batches, &budget).unwrap();
    bound
        .plan()
        .collect(Some(&empty_batches), &budget)
        .expect("the tight budget still fits row evaluation without compiling the needle");
    assert_eq!(budget.usage(), (0, 0));
    let Err(error) = bound.plan().collect(Some(&batches), &budget) else {
        panic!("the tight working budget must reject the compiled needle")
    };
    assert!(
        matches!(
            error,
            crate::core::error::EvaluationError::CapacityExceeded {
                resource: crate::core::error::CapacityResource::WorkingSet,
                ..
            }
        ),
        "{error:?}"
    );
    drop(bound);
    assert_eq!(budget.usage(), (0, 0));
}
