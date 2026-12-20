use super::*;

fn scope() -> ScopeSpec {
    ScopeSpec {
        classes: crate::core::scope::Selector::Any,
        domains_include: None,
        domains_exclude: None,
        use_cases: None,
        include_split_datasets: None,
        subclasses_include: None,
        subclasses_exclude: None,
        data_structures_include: None,
        data_structures_exclude: None,
        datasets_include: None,
        datasets_exclude: None,
        dataset_or_domain_include: None,
        dataset_or_domain_exclude: None,
        dataset_or_domain_include_split_datasets: None,
    }
}

fn count(id: &str) -> TypedOperation {
    TypedOperation {
        id: id.to_string(),
        kind: OperationKind::Count {
            name: None,
            source: TableSource::default(),
        },
        path: "Operations[0]".to_string(),
    }
}

fn distinct(id: &str, path: &str) -> TypedOperation {
    TypedOperation {
        id: id.to_string(),
        kind: OperationKind::Distinct {
            name: "VISITNUM".to_string(),
            source: TableSource::default(),
        },
        path: path.to_string(),
    }
}

fn rule(operations: Vec<TypedOperation>, check: TypedCheck) -> TypedRule {
    TypedRule {
        metadata: crate::rule::RuleMetadata::default(),
        id: None,
        message: "message".to_string(),
        rule_type: RuleTypeKind::RecordData,
        sensitivity: Sensitivity::Record,
        scope: scope(),
        operations,
        check,
        matches: Vec::new(),
        output_variables: Vec::new(),
        grouping: Vec::new(),
    }
}

fn count_comparison(id: &str) -> TypedCheck {
    TypedCheck::All(
        (vec![TypedCheck::Comparison(ComparisonLeaf {
            operator: crate::check::comparison::Operator::LessThan,
            name: NameRef::Operation(id.to_string()),
            operand: ComparisonOperand::Integer(1),
            conversion: None,
        })])
        .into(),
    )
}

#[test]
fn count_signature_is_scalar_integer() {
    let operation = count("$count");
    assert_eq!(
        operation.signature(),
        Signature::new(Grain::Scalar, ValueType::Integer)
    );
}

#[test]
fn grouped_count_signature_is_grouped_integer() {
    let operation = TypedOperation {
        id: "$count".to_string(),
        kind: OperationKind::Count {
            name: None,
            source: TableSource {
                domain: None,
                filter: Vec::new(),
                group: vec!["USUBJID".to_string()],
            },
        },
        path: "Operations[0]".to_string(),
    };
    assert_eq!(
        operation.signature(),
        Signature::new(Grain::Grouped, ValueType::Integer)
    );
}

#[test]
fn distinct_signature_is_set_elementset() {
    assert_eq!(
        distinct("$values", "Operations[0]").signature(),
        Signature::new(Grain::Set, ValueType::ElementSet)
    );
}

#[test]
fn list_operations_have_set_textlist_signature() {
    for kind in [
        OperationKind::StudyDomains,
        OperationKind::DatasetNames,
        OperationKind::ColumnOrder,
    ] {
        assert_eq!(
            kind.signature(),
            Signature::new(Grain::Set, ValueType::TextList)
        );
    }
}

#[test]
fn row_aligned_signatures_carry_their_rowspace_alignment() {
    assert_eq!(
        OperationKind::Dy {
            name: "EXSTDTC".to_string(),
        }
        .signature(),
        Signature::row_aligned(ValueType::Integer, RowspaceAlignment::MatchedPairPositional,)
    );
    for kind in [
        OperationKind::VariableLength(
            crate::operations::variable_lengths::LengthMeasure::DeclaredMax,
        ),
        OperationKind::ProjectedValueLengthMax,
    ] {
        assert_eq!(
            kind.signature(),
            Signature::row_aligned(ValueType::Integer, RowspaceAlignment::VariableNameKeyed)
        );
    }
    assert_eq!(
        OperationKind::RowList(crate::operations::RowListQuery {
            key: "RDOMAIN".to_string(),
            kind: crate::operations::RowListKind::LibraryLabel {
                attribute: "role".to_string(),
            },
        })
        .signature(),
        Signature::row_aligned(ValueType::TextList, RowspaceAlignment::RowListKeyed)
    );
}

#[test]
fn minus_dependencies_follow_both_operands() {
    let kind = OperationKind::Minus {
        name: ListOperand::Operation("$left".to_string()),
        subtract: ListOperand::Values(std::sync::Arc::from(["A".to_string()])),
        case_sensitive: true,
    };
    assert_eq!(kind.dependencies(), vec!["$left"]);
}

#[test]
fn max_count_dependency_edges() {
    let kind = OperationKind::Max(MaxTarget::GroupedCount {
        count_id: "$counts".to_string(),
    });
    assert_eq!(kind.dependencies(), vec!["$counts"]);
}

#[test]
fn max_reference_requires_grouped_count_regardless_of_declaration_order() {
    let max = TypedOperation {
        id: "$max".to_string(),
        kind: OperationKind::Max(MaxTarget::GroupedCount {
            count_id: "$count".to_string(),
        }),
        path: "Operations[0]".to_string(),
    };
    let mut producer = count("$count");
    producer.path = "Operations[1]".to_string();
    let mut rule = rule(vec![max, producer], count_comparison("$max"));
    let diagnostics = validate_typed_rule(&rule);
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].code, "invalid_definition");
    assert_eq!(diagnostics[0].path, "Operations[0].name");
    let OperationKind::Count { source, .. } = &mut rule.operations[1].kind else {
        unreachable!();
    };
    source.group.push("USUBJID".to_string());
    assert!(validate_typed_rule(&rule).is_empty());
}

#[test]
fn comparison_references_are_collected() {
    let check = count_comparison("$count");
    assert_eq!(check.operation_references(), vec!["$count"]);
}

#[test]
fn date_left_operation_references_are_collected_and_validated() {
    let check = TypedCheck::All(std::sync::Arc::new(vec![TypedCheck::Date(
        crate::check::date::DateCheck::comparison(
            "$count".to_string(),
            crate::check::comparison::Operator::EqualTo,
            crate::check::date::DateComponent::Auto,
            crate::check::date::ParsedDateOperand::Column("DTC".to_string()),
        ),
    )]));
    assert_eq!(check.operation_references(), vec!["$count"]);

    let typed = rule(vec![count("$count")], check.clone());
    let diagnostics = validate_typed_rule(&typed);
    assert!(diagnostics.iter().any(|diagnostic| {
        diagnostic.code == "invalid_definition" && diagnostic.path == "Check.all[0].name"
    }));

    let undefined = rule(Vec::new(), check);
    let diagnostics = validate_typed_rule(&undefined);
    assert!(diagnostics.iter().any(|diagnostic| {
        diagnostic
            .message
            .contains("undefined operation id \"$count\"")
    }));
}

#[test]
fn valid_count_comparison_passes() {
    let rule = rule(vec![count("$count")], count_comparison("$count"));
    assert!(validate_typed_rule(&rule).is_empty());
}

#[test]
fn undefined_reference_is_reported() {
    let rule = rule(Vec::new(), count_comparison("$missing"));
    let diagnostics = validate_typed_rule(&rule);
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].code, "invalid_definition");
    assert!(diagnostics[0].message.contains("$missing"));
}

#[test]
fn duplicate_id_is_reported() {
    let mut second = count("$count");
    second.path = "Operations[1]".to_string();
    let rule = rule(vec![count("$count"), second], count_comparison("$count"));
    let diagnostics = validate_typed_rule(&rule);
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("duplicate operation id"))
    );
}

#[test]
fn malformed_id_is_reported() {
    let rule = rule(vec![count("count")], count_comparison("$count"));
    let diagnostics = validate_typed_rule(&rule);
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("must match $[A-Za-z_]"))
    );
}

#[test]
fn dependency_cycle_is_reported() {
    let cyclic = TypedOperation {
        id: "$a".to_string(),
        kind: OperationKind::Max(MaxTarget::GroupedCount {
            count_id: "$a".to_string(),
        }),
        path: "Operations[0]".to_string(),
    };
    let rule = rule(
        vec![cyclic],
        TypedCheck::All(
            (vec![TypedCheck::Presence {
                name: NameRef::Column("USUBJID".to_string()),
                operator: crate::check::presence::PresenceOperator::NonEmpty,
            }])
            .into(),
        ),
    );
    let diagnostics = validate_typed_rule(&rule);
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("depends on itself"))
    );
}

#[test]
fn order_independent_forward_reference_passes() {
    // `minus` references a later-declared list — the DAG, not the
    // declaration order, decides evaluation order.
    let minus = TypedOperation {
        id: "$difference".to_string(),
        kind: OperationKind::Minus {
            name: ListOperand::Operation("$domains".to_string()),
            subtract: ListOperand::Values(std::sync::Arc::from(["AE".to_string()])),
            case_sensitive: true,
        },
        path: "Operations[0]".to_string(),
    };
    let domains = TypedOperation {
        id: "$domains".to_string(),
        kind: OperationKind::StudyDomains,
        path: "Operations[1]".to_string(),
    };
    let check = TypedCheck::All(std::sync::Arc::new(vec![TypedCheck::Presence {
        name: NameRef::Operation("$difference".to_string()),
        operator: crate::check::presence::PresenceOperator::NonEmpty,
    }]));
    let rule = rule(vec![minus, domains], check);
    assert!(validate_typed_rule(&rule).is_empty());
}

fn define_metadata(id: &str, name: &str, attribute: DefineAttribute) -> TypedOperation {
    TypedOperation {
        id: id.to_string(),
        kind: OperationKind::DefineVariableMetadata {
            name: name.to_string(),
            attribute,
        },
        path: "Operations[0]".to_string(),
    }
}

fn comparison(
    id: &str,
    operand: ComparisonOperand,
    conversion: Option<crate::check::comparison::EqualityConversion>,
) -> TypedCheck {
    TypedCheck::All(
        (vec![TypedCheck::Comparison(ComparisonLeaf {
            operator: crate::check::comparison::Operator::EqualTo,
            name: NameRef::Operation(id.to_string()),
            operand,
            conversion,
        })])
        .into(),
    )
}

#[test]
fn noncanonical_define_variable_metadata_name_is_rejected() {
    for name in ["$other", "variable_name", "aes--durg", ""] {
        let rule = rule(
            vec![define_metadata(
                "$collected",
                name,
                DefineAttribute::IsCollected,
            )],
            comparison("$collected", ComparisonOperand::Boolean(false), None),
        );
        let diagnostics = validate_typed_rule(&rule);
        assert!(
            diagnostics.iter().any(|diagnostic| diagnostic
                .message
                .contains("not a canonical plain or `--`-prefixed variable name")),
            "name {name:?} should be rejected: {diagnostics:?}"
        );
    }
}

#[test]
fn canonical_define_variable_metadata_names_pass() {
    for name in ["AEDUR", "--DUR"] {
        let rule = rule(
            vec![define_metadata(
                "$collected",
                name,
                DefineAttribute::IsCollected,
            )],
            comparison("$collected", ComparisonOperand::Boolean(false), None),
        );
        assert!(
            validate_typed_rule(&rule).is_empty(),
            "name {name:?} should pass"
        );
    }
}

#[test]
fn boolean_result_compared_with_flag_spelling_passes() {
    // CORE-900001's shape: the Boolean `is_collected` result
    // compares equal to the legacy flag column's text spelling.
    let rule = rule(
        vec![define_metadata(
            "$collected",
            "--DUR",
            DefineAttribute::IsCollected,
        )],
        comparison(
            "$collected",
            ComparisonOperand::Text("False".to_string()),
            None,
        ),
    );
    assert!(validate_typed_rule(&rule).is_empty());
}

#[test]
fn boolean_result_compared_with_other_text_is_rejected() {
    let rule = rule(
        vec![define_metadata(
            "$collected",
            "--DUR",
            DefineAttribute::IsCollected,
        )],
        comparison(
            "$collected",
            ComparisonOperand::Text("yes".to_string()),
            None,
        ),
    );
    let diagnostics = validate_typed_rule(&rule);
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("do not type-fit")),
        "{diagnostics:?}"
    );
}

#[test]
fn integer_result_compared_with_text_is_rejected() {
    let rule = rule(
        vec![count("$count")],
        comparison("$count", ComparisonOperand::Text("5".to_string()), None),
    );
    let diagnostics = validate_typed_rule(&rule);
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("do not type-fit")),
        "{diagnostics:?}"
    );
}

#[test]
fn numeric_equality_accepts_finite_float_literals() {
    for value in [1.0, 1.5, 9223372036854775808.0] {
        let exact_rule = rule(
            vec![count("$count")],
            comparison("$count", ComparisonOperand::Float(value), None),
        );
        assert!(
            validate_typed_rule(&exact_rule).is_empty(),
            "value: {value}"
        );
    }
}

#[test]
fn type_insensitive_conversion_opts_out_of_fitness() {
    let rule = rule(
        vec![count("$count")],
        comparison(
            "$count",
            ComparisonOperand::Text("5".to_string()),
            Some(crate::check::comparison::EqualityConversion::Numeric),
        ),
    );
    assert!(validate_typed_rule(&rule).is_empty());
}

#[test]
fn group_sensitivity_requires_grouping_variables() {
    let mut rule = rule(vec![count("$count")], count_comparison("$count"));
    rule.sensitivity = Sensitivity::Group;
    let diagnostics = validate_typed_rule(&rule);
    assert!(
        diagnostics.iter().any(|diagnostic| diagnostic
            .message
            .contains("requires a nonempty Grouping_Variables")),
        "{diagnostics:?}"
    );

    rule.grouping = vec!["USUBJID".to_string()];
    assert!(validate_typed_rule(&rule).is_empty());
}

#[test]
fn non_group_sensitivity_combinations_pass() {
    // Record and Dataset remain orthogonal reporting choices.
    // Study Record Data is a closed reference-check family:
    // arbitrary table-reading operations there are valid rule
    // language but not an adopted definition shape.
    for sensitivity in [Sensitivity::Record, Sensitivity::Dataset] {
        let mut rule = rule(vec![count("$count")], count_comparison("$count"));
        rule.sensitivity = sensitivity;
        assert!(
            validate_typed_rule(&rule).is_empty(),
            "{sensitivity:?} should pass"
        );
        rule.grouping = vec!["USUBJID".to_string()];
        assert!(
            validate_typed_rule(&rule).is_empty(),
            "{sensitivity:?} with grouping keys should pass"
        );
    }

    let mut study = rule(vec![count("$count")], count_comparison("$count"));
    study.sensitivity = Sensitivity::Study;
    assert!(
        validate_typed_rule(&study)
            .iter()
            .any(|diagnostic| diagnostic.code == "unsupported_definition")
    );
}

#[test]
fn flag_spelling_compared_with_text_result_passes_as_text() {
    // The spelling stays an ordinary text literal against
    // text-valued results — no Boolean coercion applies.
    let label = TypedOperation {
        id: "$label".to_string(),
        kind: OperationKind::DomainLabel,
        path: "Operations[0]".to_string(),
    };
    let rule = rule(
        vec![label],
        comparison("$label", ComparisonOperand::Text("True".to_string()), None),
    );
    assert!(validate_typed_rule(&rule).is_empty());
}

#[test]
fn set_in_scalar_comparison_is_rejected() {
    // A whole-table collection cannot feed a scalar comparison.
    let rule = rule(
        vec![distinct("$values", "Operations[0]")],
        count_comparison("$values"),
    );
    let diagnostics = validate_typed_rule(&rule);
    assert!(diagnostics.iter().any(|diagnostic| {
        diagnostic
            .message
            .contains("cannot feed a scalar comparison")
    }));
}

#[test]
fn scalar_in_membership_is_rejected() {
    let membership = TypedCheck::All(std::sync::Arc::new(vec![TypedCheck::Membership {
        name: NameRef::Column("VISITNUM".to_string()),
        values: MembershipValues::Operation("$count".to_string()),
        mode: crate::check::membership::MembershipMode::Whole {
            negated: false,
            case_insensitive: false,
        },
        literal: false,
    }]));
    let rule = rule(vec![count("$count")], membership);
    let diagnostics = validate_typed_rule(&rule);
    assert!(diagnostics.iter().any(|diagnostic| {
        diagnostic
            .message
            .contains("cannot consume as a collection")
    }));
}

#[test]
fn distinct_set_feeds_membership() {
    let membership = TypedCheck::All(std::sync::Arc::new(vec![TypedCheck::Membership {
        name: NameRef::Column("VISITNUM".to_string()),
        values: MembershipValues::Operation("$values".to_string()),
        mode: crate::check::membership::MembershipMode::Whole {
            negated: false,
            case_insensitive: false,
        },
        literal: false,
    }]));
    let rule = rule(vec![distinct("$values", "Operations[0]")], membership);
    assert!(validate_typed_rule(&rule).is_empty());
}

#[test]
fn leaf_rooted_check_is_rejected() {
    let leaf = TypedCheck::Presence {
        name: NameRef::Column("USUBJID".to_string()),
        operator: crate::check::presence::PresenceOperator::NonEmpty,
    };
    let rule = rule(vec![count("$count")], leaf);
    let diagnostics = validate_typed_rule(&rule);
    assert!(diagnostics.iter().any(|diagnostic| {
        diagnostic
            .message
            .contains("must be an all, any, or not group")
    }));
}

#[test]
fn empty_group_is_rejected() {
    let rule = rule(
        vec![count("$count")],
        TypedCheck::All(std::sync::Arc::new(Vec::new())),
    );
    let diagnostics = validate_typed_rule(&rule);
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("at least one child"))
    );
}

#[test]
fn deep_check_is_rejected_without_overflow() {
    let mut check = TypedCheck::All(std::sync::Arc::new(vec![TypedCheck::Presence {
        name: NameRef::Column("USUBJID".to_string()),
        operator: crate::check::presence::PresenceOperator::NonEmpty,
    }]));
    for _ in 0..40 {
        check = TypedCheck::Not(std::sync::Arc::new(check));
    }
    let rule = rule(vec![count("$count")], check);
    let diagnostics = validate_typed_rule(&rule);
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("maximum Boolean depth"))
    );
}

#[test]
fn shallow_check_passes_structure() {
    let mut check = TypedCheck::All(std::sync::Arc::new(vec![TypedCheck::Presence {
        name: NameRef::Column("USUBJID".to_string()),
        operator: crate::check::presence::PresenceOperator::NonEmpty,
    }]));
    for _ in 0..10 {
        check = TypedCheck::Not(std::sync::Arc::new(check));
    }
    let rule = rule(vec![count("$count")], check);
    assert!(
        !validate_typed_rule(&rule)
            .iter()
            .any(|diagnostic| diagnostic.message.contains("maximum Boolean depth"))
    );
}

#[test]
fn undefined_output_reference_is_reported() {
    let mut rule = rule(
        vec![count("$count")],
        TypedCheck::All(
            (vec![TypedCheck::Presence {
                name: NameRef::Column("USUBJID".to_string()),
                operator: crate::check::presence::PresenceOperator::NonEmpty,
            }])
            .into(),
        ),
    );
    rule.output_variables = vec!["$missing".to_string()];
    let diagnostics = validate_typed_rule(&rule);
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.path == "Outcome.Output Variables[0]")
    );
}
#[test]
fn invalid_scope_entries_are_reported_centrally() {
    let mut scoped = scope();
    scoped.classes =
        crate::core::scope::Selector::Include(vec!["FINDINGS".to_string(), "BOGUS".to_string()]);
    scoped.domains_include = Some(crate::core::scope::Selector::Include(vec![
        "ALL".to_string(),
        "AE".to_string(),
    ]));
    scoped.domains_exclude = Some(crate::core::scope::Selector::Exclude(Vec::new()));
    let mut typed = rule(Vec::new(), count_comparison("$missing"));
    typed.scope = scoped;
    let diagnostics = validate_typed_rule(&typed);
    assert!(
        diagnostics.iter().any(
            |diagnostic| diagnostic.path.starts_with("Scope.Classes.Include")
                && diagnostic.message.contains("BOGUS")
        ),
        "{diagnostics:?}"
    );
    assert!(
        diagnostics.iter().any(
            |diagnostic| diagnostic.path.starts_with("Scope.Domains.Include")
                && diagnostic.message.contains("sole domain")
        ),
        "{diagnostics:?}"
    );
    assert!(
        diagnostics.iter().any(
            |diagnostic| diagnostic.path.starts_with("Scope.Domains.Exclude")
                && diagnostic.message.contains("empty domain")
        ),
        "{diagnostics:?}"
    );
}

#[test]
fn empty_domain_include_is_valid_only_with_split_dataset_opt_in() {
    let mut typed = rule(Vec::new(), count_comparison("$missing"));
    let mut scoped = scope();
    scoped.domains_include = Some(crate::core::scope::Selector::Include(Vec::new()));
    typed.scope = scoped.clone();
    assert!(
        validate_typed_rule(&typed)
            .iter()
            .any(|diagnostic| diagnostic.message.contains("empty domain"))
    );
    scoped.include_split_datasets = Some(true);
    typed.scope = scoped;
    assert!(
        !validate_typed_rule(&typed)
            .iter()
            .any(|diagnostic| diagnostic.message.contains("empty domain"))
    );
}

#[test]
fn explicit_empty_use_case_is_preserved_and_rejected_centrally() {
    let mut typed = rule(Vec::new(), count_comparison("$missing"));
    let mut scoped = scope();
    scoped.use_cases = Some(Vec::new());
    typed.scope = scoped;
    assert!(validate_typed_rule(&typed).iter().any(|diagnostic| {
        diagnostic.path == "Scope.Use Case" && diagnostic.message.contains("empty")
    }));
}

#[test]
fn escaped_comparison_literals_are_rejected_by_common_validation() {
    let scalar = Scalar::new(
        std::sync::Arc::new(arrow_array::Int64Array::from(vec![None::<i64>])) as ArrayRef,
    );
    let check = TypedCheck::All(std::sync::Arc::new(vec![TypedCheck::Comparison(
        ComparisonLeaf {
            operator: crate::check::comparison::Operator::EqualTo,
            name: NameRef::Column("A".to_string()),
            operand: ComparisonOperand::EscapedScalar(scalar),
            conversion: None,
        },
    )]));
    let diagnostics = validate_typed_rule(&rule(Vec::new(), check));
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("literal type")),
        "{diagnostics:?}"
    );
}
#[test]
fn presence_accepts_row_aligned_scalar_results() {
    let operation = TypedOperation {
        id: "$dy".to_string(),
        kind: OperationKind::Dy {
            name: "--DTC".to_string(),
        },
        path: "Operations[0]".to_string(),
    };
    let check = TypedCheck::All(std::sync::Arc::new(vec![TypedCheck::Presence {
        name: NameRef::Operation("$dy".to_string()),
        operator: crate::check::presence::PresenceOperator::Empty,
    }]));
    let mut rule = rule(vec![operation], check);
    let diagnostics = validate_typed_rule(&rule);
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.code == "unsupported_definition"
                && diagnostic.path == "Operations[0]"
                && diagnostic.message.contains("matched-pair row-aligned")
        }),
        "{diagnostics:?}"
    );
    rule.matches = vec![TypedMatch {
        name: "DM".into(),
        keys: vec![crate::matching::KeyPair {
            left: "USUBJID".into(),
            right: "USUBJID".into(),
        }],
        join: JoinType::Inner,
        mode: MatchMode::Basic,
        path: "Match Datasets[0]".into(),
    }];
    assert!(
        validate_typed_rule(&rule).is_empty(),
        "{:?}",
        validate_typed_rule(&rule)
    );
}
