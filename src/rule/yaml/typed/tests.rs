use super::*;
use crate::check::membership::MembershipMode;
use crate::rule::ir::{Grain, Signature, ValueType, validate_typed_rule};

#[test]
fn operations_decode_to_typed_kinds_and_signatures() {
    let yaml = yaml_parts(
        "- name: A\n  operator: exists\n",
        "- id: $count\n  operator: record_count\n  domain: LB\n  filter:\n    A: x\n  group: [K]\n- id: $minus\n  operator: minus\n  name: [A]\n  subtract: $x\n  case_sensitive: false\n",
    );
    let load = parse_typed_rule(&yaml)
        .unwrap_or_else(|rejection| panic!("unexpected rejection: {}", rejection.reason.message));
    let count = &load.rule.operations[0];
    assert_eq!(
        count.signature(),
        Signature::new(Grain::Grouped, ValueType::Integer)
    );
    match &count.kind {
        OperationKind::Count { name, source } => {
            assert_eq!(name, &None);
            assert_eq!(source.group, ["K"]);
            assert_eq!(source.domain.as_deref(), Some("LB"));
        }
        other => panic!("unexpected operation kind: {other:?}"),
    }
    assert_eq!(load.rule.operations[1].kind.dependencies(), ["$x"]);
}

#[test]
fn sourceless_operations_reject_inputs_the_ir_cannot_represent() {
    let yaml = yaml_parts(
        "- name: A\n  operator: exists\n",
        "- id: $distinct\n  operator: distinct\n  name: A\n- id: $minus\n  operator: minus\n  name: [A]\n  subtract: $distinct\n  domain: TA\n  filter:\n    A: x\n  group: [K]\n",
    );
    let load = parse_typed_rule(&yaml)
        .unwrap_or_else(|rejection| panic!("unexpected rejection: {}", rejection.reason.message));
    for path in [
        "Operations[1].domain",
        "Operations[1].filter",
        "Operations[1].group",
    ] {
        assert!(
            load.diagnostics
                .iter()
                .any(|diagnostic| diagnostic.path == path),
            "missing {path} diagnostic in {:?}",
            load.diagnostics
        );
    }
}

#[test]
fn typed_operations_use_common_validation() {
    let converted = TypedOperation {
        id: "$bad".to_string(),
        kind: OperationKind::Distinct {
            name: "A".to_string(),
            source: TableSource {
                domain: Some("LB".to_string()),
                filter: vec![("A".to_string(), "x".to_string())],
                group: vec!["K".to_string()],
            },
        },
        path: "Operations[0]".to_string(),
    };
    let rule = crate::rule::ir::TypedRule {
        metadata: crate::rule::RuleMetadata::default(),
        id: None,
        message: "m".to_string(),
        rule_type: crate::rule::ir::RuleTypeKind::RecordData,
        sensitivity: crate::rule::ir::Sensitivity::Record,
        scope: crate::core::scope::ScopeSpec {
            classes: crate::core::scope::Selector::Any,
            ..crate::core::scope::ScopeSpec::unconstrained()
        },
        operations: vec![converted],
        check: TypedCheck::All(
            (vec![TypedCheck::Membership {
                name: NameRef::Column("A".to_string()),
                values: MembershipValues::Operation("$missing".to_string()),
                mode: MembershipMode::Whole {
                    negated: false,
                    case_insensitive: false,
                },
                literal: false,
            }])
            .into(),
        ),
        matches: Vec::new(),
        output_variables: Vec::new(),
        grouping: Vec::new(),
    };
    let diagnostics = validate_typed_rule(&rule);
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("undefined operation id")),
        "{diagnostics:?}"
    );
}
#[test]
fn logical_paths_resolve_to_yaml_positions() {
    let yaml = "Operations:\n  - id: $count\n    operator: count\nCheck:\n  all:\n    - equal_to:\n        name: $count\n        value: 1\n";
    let root = super::super::parse_document(yaml).unwrap_or_else(|_| panic!("valid yaml"));
    assert_eq!(position_at(&root, "Operations[0].id"), Some((2, 9)));
    assert_eq!(position_at(&root, "Operations[0].operator"), Some((3, 15)));
    assert_eq!(
        position_at(&root, "Check.all[0].equal_to.value"),
        Some((8, 16))
    );
    assert_eq!(position_at(&root, "Check.missing"), None);
    assert_eq!(position_at(&root, "Operations[x]"), None);
}

#[test]
fn attach_positions_preserves_unresolvable_paths() {
    let yaml = "Check:\n  all:\n    - equal_to:\n        name: A\n        value: 1\n";
    let root = super::super::parse_document(yaml).unwrap_or_else(|_| panic!("valid yaml"));
    let mut diagnostics = vec![
        DefinitionDiagnostic::invalid("Check.all[0].equal_to.value", "test"),
        DefinitionDiagnostic::invalid("Outcome.Output Variables[0]", "test"),
    ];
    attach_positions(&root, &mut diagnostics);
    assert_eq!(diagnostics[0].position, Some((5, 16)));
    assert_eq!(diagnostics[1].position, None);
}
#[test]
fn typed_yaml_parses_grouped_count_record_rule() {
    let yaml =
        include_str!("../../../../tests/fixtures/grouped_record_count/grouped_count_check.yaml");
    let load = parse_typed_rule(yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    assert_eq!(load.rule.id.as_deref(), Some("SYNTH-GRC-001"));
    assert_eq!(load.rule.rule_type, RuleTypeKind::RecordData);
    assert_eq!(load.rule.sensitivity, Sensitivity::Record);
    assert_eq!(load.rule.operations.len(), 1);
    assert!(
        load.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        load.diagnostics
    );
}

#[test]
fn typed_yaml_rejects_malformed_operation_group_keys() {
    let template =
        include_str!("../../../../tests/fixtures/grouped_record_count/grouped_count_check.yaml");
    for (group, expected) in [
        ("[]", "Operations[0].group"),
        ("[BAD-NAME]", "Operations[0].group[0]"),
        ("[USUBJID, USUBJID]", "Operations[0].group[1]"),
    ] {
        let yaml = template.replacen(
            "    group:\n      - TSGRPID\n",
            &format!("    group: {group}\n"),
            1,
        );
        match parse_typed_rule(&yaml) {
            Err(reject) => {
                assert!(
                    !reject.unsupported,
                    "unexpected unsupported rejection: {} at {:?}",
                    reject.reason.message, reject.reason.path
                );
                assert_eq!(reject.reason.path.as_deref(), Some(expected));
            }
            Ok(load) => {
                assert!(
                    load.diagnostics.iter().any(|diagnostic| {
                        diagnostic.code == "invalid_definition" && diagnostic.path == expected
                    }),
                    "missing {expected} diagnostic in {:?}",
                    load.diagnostics
                );
            }
        }
    }
}

#[test]
fn typed_yaml_requires_whole_table_operands() {
    let template =
        include_str!("../../../../tests/fixtures/grouped_record_count/grouped_count_check.yaml");
    let (prefix, body) = template.split_once("Check:\n").unwrap();
    let (_, rest) = body.split_once("\nCore:").unwrap();
    for (operator, operand, extra) in [
        ("is_inconsistent_across_dataset", "value", ""),
        (
            "is_inconsistent_across_dataset",
            "value",
            "      value: []\n",
        ),
        ("present_on_multiple_rows_within", "within", ""),
        ("not_present_on_multiple_rows_within", "within", ""),
    ] {
        let yaml = format!(
            "{prefix}Check:\n  all:\n    - name: USUBJID\n      operator: {operator}\n{extra}Core:{rest}"
        );
        let reject = parse_typed_rule(&yaml)
            .err()
            .expect("required operand should be rejected");
        assert_eq!(
            reject.reason.path.as_deref(),
            Some(format!("Check.all[0].{operand}").as_str())
        );
    }
}

#[test]
fn typed_yaml_validation_uses_logical_paths_and_positions() {
    let yaml =
        include_str!("../../../../tests/fixtures/grouped_record_count/grouped_count_check.yaml")
            .replace("name: $STYPE_INTERVENTIONAL", "name: $MISSING");
    let load = parse_typed_rule(&yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    let diagnostic = load
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.message.contains("$MISSING"))
        .expect("undefined reference diagnostic");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert_eq!(diagnostic.path, "Check.all[1].name");
    assert!(diagnostic.position.is_some(), "{diagnostic:?}");
}

#[test]
fn typed_yaml_preserves_duplicate_ids_for_common_validation() {
    let yaml = include_str!("../../../../tests/fixtures/grouped_record_count/grouped_count_check.yaml")
            .replace("Operations:\n  - filter:", "Operations:\n  - filter:")
            .replace(
                "  - filter:\n      TSPARMCD: STYPE\n      TSVAL: INTERVENTIONAL\n    group:\n      - TSGRPID\n    id: $STYPE_INTERVENTIONAL\n    operator: record_count",
                "  - id: $STYPE_INTERVENTIONAL\n    operator: record_count\n  - filter:\n      TSPARMCD: STYPE\n      TSVAL: INTERVENTIONAL\n    group:\n      - TSGRPID\n    id: $STYPE_INTERVENTIONAL\n    operator: record_count",
            );
    let load = parse_typed_rule(&yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    let duplicate = load
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.message.contains("duplicate operation id"))
        .expect("duplicate diagnostic");
    assert_eq!(duplicate.path, "Operations[1].id");
    assert!(duplicate.position.is_some(), "{duplicate:?}");
}
#[test]
fn typed_yaml_rejects_invalid_use_case_at_the_scalar_path() {
    for use_case in ["\"\"", "BOGUS"] {
        let yaml = include_str!(
            "../../../../tests/fixtures/grouped_record_count/grouped_count_check.yaml"
        )
        .replace(
            "  Domains:\n    Include:\n      - TS",
            &format!("  Domains:\n    Include:\n      - TS\n  Use Case: {use_case}"),
        );
        let rejection = parse_typed_rule(&yaml)
            .expect_err("an invalid Use Case must reject during YAML decoding");
        assert!(!rejection.unsupported);
        assert_eq!(rejection.reason.path.as_deref(), Some("Scope.Use Case"));
        assert!(rejection.reason.position.is_some());
    }
}

#[test]
fn typed_yaml_unrepresented_operation_keys_are_not_dropped() {
    let yaml =
        include_str!("../../../../tests/fixtures/grouped_record_count/grouped_count_check.yaml")
            .replace(
                "    operator: record_count",
                "    operator: record_count\n    codelist: TEST",
            );
    let load = parse_typed_rule(&yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    let diagnostic = load
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.path == "Operations[0].codelist")
        .expect("unrepresented key diagnostic");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert!(diagnostic.position.is_some(), "{diagnostic:?}");
}

#[test]
fn typed_yaml_unrepresented_scope_alternative_is_not_widened() {
    let yaml = include_str!(
        "../../../../tests/fixtures/grouped_record_count/grouped_count_check.yaml"
    )
    .replace(
        "  Classes:\n    Include:\n      - TRIAL DESIGN\n  Domains:\n    Include:\n      - TS",
        "  Entities:\n    Include:\n      - Ts\n    Exclude:\n      - Ta",
    );
    let rejection = parse_typed_rule(&yaml).expect_err("an unadopted scope cannot be widened");
    assert!(rejection.unsupported);
    assert_eq!(rejection.reason.path.as_deref(), Some("Scope.Entities"));
    assert!(rejection.reason.position.is_some());
}

/// `Data Structures` is adopted: it decodes into the scope selectors
/// — alone or combined with `Domains` in the ADaM shape — instead of
/// rejecting as unsupported.
#[test]
fn typed_yaml_decodes_data_structures_scope() {
    let yaml = include_str!(
        "../../../../tests/fixtures/grouped_record_count/grouped_count_check.yaml"
    )
    .replace(
        "  Classes:\n    Include:\n      - TRIAL DESIGN\n  Domains:\n    Include:\n      - TS",
        "  Data Structures:\n    Include:\n      - ALL\n  Domains:\n    Include:\n      - TS",
    );
    let load = parse_typed_rule(&yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    assert!(matches!(
        load.rule.scope.data_structures_include,
        Some(crate::core::scope::Selector::Any)
    ));
    assert!(matches!(
        load.rule.scope.domains_include,
        Some(crate::core::scope::Selector::Include(_))
    ));
    assert!(matches!(
        load.rule.scope.classes,
        crate::core::scope::Selector::Any
    ));
}
#[test]
fn typed_yaml_decodes_basic_match_without_shape_validation() {
    let yaml = include_str!("../../../../tests/fixtures/grouped_record_count/grouped_count_check.yaml").replace(
            "Operations:\n",
            "Match Datasets:\n  - Keys:\n      - USUBJID\n    Name: DM\n    Join Type: Left\nOperations:\n",
        );
    let load = parse_typed_rule(&yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    assert_eq!(load.rule.matches.len(), 1);
    let matched = &load.rule.matches[0];
    assert_eq!(matched.name, "DM");
    assert!(matches!(matched.mode, MatchMode::Basic));
    assert!(matches!(matched.join, JoinType::Left));
    assert_eq!(matched.keys[0].left, "USUBJID");
}

#[test]
fn typed_yaml_rejects_duplicate_match_key_pair() {
    let base = include_str!("../../../../tests/fixtures/grouped_record_count/grouped_count_check.yaml").replace(
            "Operations:\n",
            "Match Datasets:\n  - Keys:\n      - USUBJID\n    Name: DM\n    Join Type: Left\nOperations:\n",
        );
    let yaml = base.replace("      - USUBJID\n", "      - USUBJID\n      - USUBJID\n");
    let load = parse_typed_rule(&yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    let diagnostic = load
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.path == "Match Datasets[0].Keys[1]")
        .expect("duplicate match key diagnostic");
    assert_eq!(diagnostic.code, "invalid_definition");
    assert!(diagnostic.position.is_some());
}

#[test]
fn typed_yaml_qualified_columns_require_the_declared_match() {
    let template =
        include_str!("../../../../tests/fixtures/grouped_record_count/grouped_count_check.yaml");
    let (prefix, body) = template.split_once("Check:\n").unwrap();
    let (_, rest) = body.split_once("\nCore:").unwrap();
    for (value, literal, expected) in [
        ("DM.DTHDTC", "", false),
        ("XX.DTHDTC", "", true),
        ("XX.DTHDTC", "      value_is_literal: true\n", false),
    ] {
        let yaml = format!(
                "{prefix}Check:\n  all:\n    - name: TSVAL\n      operator: equal_to\n      value: {value}\n{literal}Core:{rest}"
            )
            .replacen(
                "Operations:\n",
                "Match Datasets:\n  - Name: DM\n    Keys: [USUBJID]\nOperations:\n",
                1,
            );
        let load =
            parse_typed_rule(&yaml).unwrap_or_else(|reject| panic!("{}", reject.reason.message));
        let diagnostic = load.diagnostics.iter().find(|diagnostic| {
            diagnostic.path == "Check.all[0].value" && diagnostic.code == "invalid_definition"
        });
        assert_eq!(diagnostic.is_some(), expected, "{value} with {literal:?}");
        if let Some(diagnostic) = diagnostic {
            assert!(diagnostic.position.is_some());
        }
    }
}

#[test]
fn typed_yaml_groups_child_match_specs() {
    let yaml = include_str!("../../../../tests/fixtures/grouped_record_count/grouped_count_check.yaml").replace(
            "Operations:\n",
            "Match Datasets:\n  - Child: true\n    Keys:\n      - USUBJID\n    Name: RELREC\nOperations:\n",
        );
    let load = parse_typed_rule(&yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    assert_eq!(load.rule.matches.len(), 1);
    assert!(matches!(
        &load.rule.matches[0].mode,
        MatchMode::Child { names } if names == &["RELREC".to_string()]
    ));
}
#[test]
fn typed_yaml_parses_study_day_rule_with_match_and_date_validity() {
    let yaml = include_str!("../../../../tests/fixtures/composed/dy_computation_check.yaml");
    let load = parse_typed_rule(yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    assert_eq!(load.rule.id.as_deref(), Some("SYNTH-COMP-001"));
    assert_eq!(load.rule.operations.len(), 1);
    assert_eq!(load.rule.matches.len(), 1);
    assert!(matches!(
        &load.rule.operations[0].kind,
        OperationKind::Dy { .. }
    ));
    assert!(
        load.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        load.diagnostics
    );
}
#[test]
fn typed_yaml_parses_grouped_distinct_contains_rule() {
    let yaml = include_str!("../../../../tests/fixtures/composed/ts_tdigrp_conditional.yaml");
    let load = parse_typed_rule(yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    assert_eq!(load.rule.id.as_deref(), Some("SYNTH-COMP-011"));
    assert_eq!(load.rule.operations.len(), 3);
    assert!(
        load.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        load.diagnostics
    );
}

#[test]
fn typed_yaml_rejects_unflagged_grouped_contains_operand() {
    let yaml = include_str!("../../../../tests/fixtures/composed/ts_tdigrp_conditional.yaml")
        .replace("      value_is_literal: true\n", "");
    let rejection =
        parse_typed_rule(&yaml).expect_err("a grouped collection requires a literal member");
    assert!(rejection.unsupported);
    assert_eq!(rejection.reason.path.as_deref(), Some("Check.all[1].value"));
}
#[test]
fn typed_yaml_parses_supported_fixture_slice() {
    let fixtures: &[(&str, &str)] = &[
        (
            "SYNTH-COMP-002",
            include_str!("../../../../tests/fixtures/composed/stdy_computation_check.yaml"),
        ),
        (
            "SYNTH-COMP-003",
            include_str!("../../../../tests/fixtures/composed/endy_computation_check.yaml"),
        ),
        (
            "SYNTH-COMP-004",
            include_str!("../../../../tests/fixtures/composed/dm_domain_presence.yaml"),
        ),
        (
            "SYNTH-COMP-006",
            include_str!("../../../../tests/fixtures/composed/ppcat_relrec_consistency.yaml"),
        ),
        (
            "SYNTH-COMP-009",
            include_str!("../../../../tests/fixtures/composed/death_flag_ae_consistency.yaml"),
        ),
        (
            "SYNTH-COMP-012",
            include_str!("../../../../tests/fixtures/composed/define_document_presence.yaml"),
        ),
        (
            "SYNTH-COMP-013",
            include_str!("../../../../tests/fixtures/composed/ts_domain_presence.yaml"),
        ),
        (
            "SYNTH-COMP-015",
            include_str!("../../../../tests/fixtures/composed/ti_ietestcd_uniqueness.yaml"),
        ),
        (
            "SYNTH-DATE-001",
            include_str!("../../../../tests/fixtures/date/iso_date_format.yaml"),
        ),
        (
            "SYNTH-DATE-002",
            include_str!("../../../../tests/fixtures/date/date_ordering_check.yaml"),
        ),
        (
            "SYNTH-GRC-002",
            include_str!(
                "../../../../tests/fixtures/grouped_record_count/death_record_presence.yaml"
            ),
        ),
        (
            "SYNTH-GRC-003",
            include_str!(
                "../../../../tests/fixtures/grouped_record_count/conditional_parameter_presence.yaml"
            ),
        ),
        (
            "SYNTH-STR-001",
            include_str!(
                "../../../../tests/fixtures/string_comparisons/case_insensitive_comparison.yaml"
            ),
        ),
        (
            "SYNTH-SUB-001",
            include_str!("../../../../tests/fixtures/submitted_value/submitted_value_length.yaml"),
        ),
    ];
    for (id, yaml) in fixtures {
        let load = parse_typed_rule(yaml).unwrap_or_else(|reject| {
            panic!(
                "{id}: unexpected rejection: {} at {:?} {:?}",
                reject.reason.message, reject.reason.path, reject.reason.position
            )
        });
        assert_eq!(load.rule.id.as_deref(), Some(*id));
        assert!(
            load.diagnostics.is_empty(),
            "{id}: unexpected diagnostics: {:?}",
            load.diagnostics
        );
    }
}
#[test]
fn typed_yaml_parses_table_check_fixture_slice() {
    let fixtures: &[(&str, &str)] = &[
        (
            "SYNTH-UNQ-001",
            include_str!(
                "../../../../tests/fixtures/uniqueness_and_groups/unique_within_group.yaml"
            ),
        ),
        (
            "SYNTH-UNQ-002",
            include_str!(
                "../../../../tests/fixtures/uniqueness_and_groups/one_to_one_relationship.yaml"
            ),
        ),
        (
            "SYNTH-UNQ-003",
            include_str!(
                "../../../../tests/fixtures/uniqueness_and_groups/multirow_uniqueness.yaml"
            ),
        ),
        (
            "SYNTH-UNQ-004",
            include_str!(
                "../../../../tests/fixtures/uniqueness_and_groups/constant_column_value.yaml"
            ),
        ),
        (
            "SYNTH-UNQ-005",
            include_str!("../../../../tests/fixtures/uniqueness_and_groups/consistent_coding.yaml"),
        ),
        (
            "SYNTH-TSM-001",
            include_str!("../../../../tests/fixtures/ts_minus/required_parameters_minus.yaml"),
        ),
        (
            "SYNTH-TSM-002",
            include_str!("../../../../tests/fixtures/ts_minus/qt_parameters_minus.yaml"),
        ),
    ];
    for (id, yaml) in fixtures {
        let load = parse_typed_rule(yaml).unwrap_or_else(|reject| {
            panic!(
                "{id}: unexpected rejection: {} at {:?} {:?}",
                reject.reason.message, reject.reason.path, reject.reason.position
            )
        });
        assert_eq!(load.rule.id.as_deref(), Some(*id));
        assert!(
            load.diagnostics.is_empty(),
            "{id}: unexpected diagnostics: {:?}",
            load.diagnostics
        );
    }
}
#[test]
fn typed_yaml_parses_referenced_domain_variable_fixture_slice() {
    let fixtures: &[(&str, &str)] = &[
        (
            "SYNTH-COMP-005",
            include_str!("../../../../tests/fixtures/composed/supp_idvar_reference_check.yaml"),
        ),
        (
            "SYNTH-COMP-007",
            include_str!("../../../../tests/fixtures/composed/relrec_idvar_reference_check.yaml"),
        ),
        (
            "SYNTH-COMP-008",
            include_str!("../../../../tests/fixtures/composed/co_idvar_reference_check.yaml"),
        ),
    ];
    for (id, yaml) in fixtures {
        let load = parse_typed_rule(yaml).unwrap_or_else(|reject| {
            panic!(
                "{id}: unexpected rejection: {} at {:?} {:?}",
                reject.reason.message, reject.reason.path, reject.reason.position
            )
        });
        assert_eq!(load.rule.id.as_deref(), Some(*id));
        assert!(matches!(
            load.rule.operations[0].kind,
            OperationKind::RowList(_)
        ));
        assert!(
            load.diagnostics.is_empty(),
            "{id}: unexpected diagnostics: {:?}",
            load.diagnostics
        );
    }
}
#[test]
fn typed_yaml_parses_global_variable_length_fixture() {
    let yaml = include_str!(
        "../../../../tests/fixtures/global_variable_length/global_variable_length.yaml"
    );
    let load = parse_typed_rule(yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    assert_eq!(load.rule.id.as_deref(), Some("SYNTH-GVL-001"));
    assert_eq!(load.rule.operations.len(), 4);
    assert!(matches!(
        load.rule.operations[0].kind,
        OperationKind::VariableLength(LengthMeasure::MeasuredMax)
    ));
    assert!(
        load.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        load.diagnostics
    );
}
#[test]
fn typed_yaml_parses_duration_and_interval_fixture_slice() {
    let fixtures: &[(&str, &str)] = &[
        (
            "SYNTH-DUR-001",
            include_str!(
                "../../../../tests/fixtures/duration_and_interval/positive_duration_format.yaml"
            ),
        ),
        (
            "SYNTH-DUR-002",
            include_str!(
                "../../../../tests/fixtures/duration_and_interval/evaluation_interval_format.yaml"
            ),
        ),
    ];
    for (id, yaml) in fixtures {
        let load = parse_typed_rule(yaml).unwrap_or_else(|reject| {
            panic!(
                "{id}: unexpected rejection: {} at {:?} {:?}",
                reject.reason.message, reject.reason.path, reject.reason.position
            )
        });
        assert_eq!(load.rule.id.as_deref(), Some(*id));
        assert!(
            load.diagnostics.is_empty(),
            "{id}: unexpected diagnostics: {:?}",
            load.diagnostics
        );
    }
}
#[test]
fn typed_yaml_parses_regex_date_fixture() {
    let yaml = include_str!("../../../../tests/fixtures/date/death_date_consistency.yaml");
    let load = parse_typed_rule(yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    assert_eq!(load.rule.id.as_deref(), Some("SYNTH-DATE-003"));
    assert!(
        load.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        load.diagnostics
    );
}
#[test]
fn typed_yaml_parses_enumerated_columns_fixture() {
    let yaml = include_str!(
        "../../../../tests/fixtures/enumerated_columns/enumerated_column_consistency.yaml"
    );
    let load = parse_typed_rule(yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    assert_eq!(load.rule.id.as_deref(), Some("SYNTH-ENUM-001"));
    assert!(
        load.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        load.diagnostics
    );
}
#[test]
fn typed_yaml_parses_standard_domains_fixture() {
    let yaml = include_str!("../../../../tests/fixtures/composed/trial_design_presence.yaml");
    let load = parse_typed_rule(yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    assert_eq!(load.rule.id.as_deref(), Some("SYNTH-COMP-010"));
    assert!(
        load.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        load.diagnostics
    );
}
#[test]
fn typed_yaml_parses_define_extended_terms_fixture() {
    let yaml =
        include_str!("../../../../tests/fixtures/composed/define_extended_term_duplicates.yaml");
    let load = parse_typed_rule(yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    assert_eq!(load.rule.id.as_deref(), Some("SYNTH-COMP-017"));
    assert_eq!(load.rule.sensitivity, Sensitivity::Study);
    assert_eq!(load.rule.operations.len(), 1);
    assert!(matches!(
        load.rule.operations[0].kind,
        OperationKind::DefineExtendedTermsInCt {
            case_sensitive: true
        }
    ));
    assert_eq!(
        load.rule.operations[0].signature(),
        Signature::new(Grain::Set, ValueType::TextList)
    );
    assert!(
        load.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        load.diagnostics
    );
}
#[test]
fn typed_yaml_define_extended_terms_carries_case_insensitive_override() {
    let yaml =
        include_str!("../../../../tests/fixtures/composed/define_extended_term_duplicates.yaml")
            .replace(
                "    operator: define_extended_terms_in_ct",
                "    operator: define_extended_terms_in_ct\n    case_sensitive: false",
            );
    let load = parse_typed_rule(&yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    assert!(matches!(
        load.rule.operations[0].kind,
        OperationKind::DefineExtendedTermsInCt {
            case_sensitive: false
        }
    ));
    assert!(
        load.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        load.diagnostics
    );
}
/// A minimal valid document with the leaf lines of `check` under
/// `Check.all` and the item lines of `operations` under
/// `Operations`, both verbatim — indentation included.
fn yaml_parts(check: &str, operations: &str) -> String {
    let mut document =
        String::from("Authorities:\n  - Organization: CDISC\n    Standards: []\nCheck:\n  all:\n");
    for line in check.lines() {
        document.push_str("    ");
        document.push_str(line);
        document.push('\n');
    }
    if !operations.is_empty() {
        document.push_str("Operations:\n");
        for line in operations.lines() {
            document.push_str("  ");
            document.push_str(line);
            document.push('\n');
        }
    }
    document.push_str(
        "Core:\n  Id: CORE-009999\n  Status: Published\n  Version: '1'\n\
             Description: test\n\
             Executability: Fully Executable\n\
             Outcome:\n  Message: test\n\
             Rule Type: Record Data\n\
             Scope:\n  Classes:\n    Include:\n      - ALL\n  Domains:\n    Include:\n      - ALL\n\
             Sensitivity: Record\n",
    );
    document
}

#[test]
fn typed_yaml_distinguishes_unadopted_operators_from_malformed_checks() {
    let yaml = yaml_parts(
        "- name: A\n  operator: conformant_value_data_type\n  value:\n    - x\n",
        "",
    );
    let rejection = parse_typed_rule(&yaml)
        .expect_err("a valid known-but-unadopted operator must be unsupported");
    assert!(rejection.unsupported, "{:?}", rejection.reason.message);
    assert_eq!(rejection.rule_id.as_deref(), Some("CORE-009999"));
    assert_eq!(
        rejection.reason.path.as_deref(),
        Some("Check.all[0].operator")
    );
    assert!(rejection.reason.position.is_some());

    let yaml = yaml_parts(
        "- operator: conformant_value_data_type\n- name: A\n  operator: bogus_operator\n  value: x\n",
        "",
    );
    let rejection =
        parse_typed_rule(&yaml).expect_err("an unknown operator must reject as malformed");
    assert!(!rejection.unsupported, "{:?}", rejection.reason.message);
    assert_eq!(
        rejection.reason.path.as_deref(),
        Some("Check.all[1].operator")
    );

    let yaml = yaml_parts(
        "- name: bad name\n  operator: conformant_value_data_type\n",
        "",
    );
    let rejection = parse_typed_rule(&yaml)
        .expect_err("an invalid name on an unadopted operator must reject as malformed");
    assert!(!rejection.unsupported, "{:?}", rejection.reason.message);
    assert_eq!(rejection.reason.path.as_deref(), Some("Check.all[0].name"));

    let yaml = yaml_parts(
        "- operator: conformant_value_data_type\n  value: null\n",
        "",
    );
    let rejection = parse_typed_rule(&yaml)
        .expect_err("a null value on an unadopted operator must reject as malformed");
    assert!(!rejection.unsupported, "{:?}", rejection.reason.message);
    assert_eq!(rejection.reason.path.as_deref(), Some("Check.all[0].value"));

    let yaml = yaml_parts(
        "- not:\n    name: A\n    operator: conformant_value_data_type\n",
        "",
    );
    let rejection =
        parse_typed_rule(&yaml).expect_err("a nested unadopted operator must be unsupported");
    assert!(rejection.unsupported, "{:?}", rejection.reason.message);
    assert_eq!(
        rejection.reason.path.as_deref(),
        Some("Check.all[0].not.operator")
    );
}

#[test]
fn typed_yaml_presence_operand_flags_are_not_ignored() {
    for (options, unsupported, key) in [
        ("  value_is_literal: true\n", false, "value_is_literal"),
        ("  value_is_reference: true\n", true, "value_is_reference"),
        ("  value_is_reference: false\n", false, "value_is_reference"),
    ] {
        let yaml = yaml_parts(&format!("- name: A\n  operator: exists\n{options}"), "");
        let rejection = parse_typed_rule(&yaml).expect_err("a presence flag must not be ignored");
        let path = format!("Check.all[0].{key}");
        assert_eq!(rejection.reason.path.as_deref(), Some(path.as_str()));
        assert_eq!(rejection.unsupported, unsupported);
        assert!(rejection.reason.position.is_some());
    }
}

#[test]
fn typed_yaml_domain_presence_rejects_reserved_domain_name() {
    let yaml = yaml_parts("- name: --MB\n  operator: not_exists\n", "")
        .replace("Rule Type: Record Data", "Rule Type: Domain Presence Check")
        .replace("Sensitivity: Record", "Sensitivity: Dataset");
    let load = parse_typed_rule(&yaml).unwrap_or_else(|rejection| {
        panic!(
            "unexpected rejection: {} at {:?}",
            rejection.reason.message, rejection.reason.path
        )
    });
    assert_eq!(load.diagnostics.len(), 1, "{:?}", load.diagnostics);
    let diagnostic = &load.diagnostics[0];
    assert_eq!(diagnostic.code, "unsupported_definition");
    assert_eq!(diagnostic.path, "Check.all[0].name");
    assert!(diagnostic.position.is_some());
}

#[test]
fn t07_review_unadopted_check_does_not_hide_definition_errors() {
    let unadopted = "- name: A\n  operator: conformant_value_data_type\n  value: [x]\n";
    for (check, operations, path, message) in [
        (
            format!("{unadopted}- name: $missing\n  operator: non_empty\n"),
            "",
            "Check.all[1]",
            "$missing",
        ),
        (
            format!(
                "- not:\n    name: A\n    operator: conformant_value_data_type\n    value: [x]\n- name: $missing\n  operator: non_empty\n"
            ),
            "",
            "Check.all[1]",
            "$missing",
        ),
        (
            unadopted.to_string(),
            "- id: $count\n  operator: record_count\n- id: $count\n  operator: record_count\n",
            "Operations[1].id",
            "duplicate operation id",
        ),
    ] {
        let rejection = parse_typed_rule(&yaml_parts(&check, operations))
            .expect_err("the definition is invalid");
        assert!(!rejection.unsupported);
        assert_eq!(rejection.rule_id.as_deref(), Some("CORE-009999"));
        assert_eq!(rejection.reason.path.as_deref(), Some(path));
        assert!(rejection.reason.message.contains(message));
        assert!(rejection.reason.position.is_some());
    }
}

#[test]
fn t07_duration_interval_unadopted_operands_keep_exact_paths() {
    let operations = "- id: $dtc\n  operator: min_date\n  name: DTC\n";
    for (leaf, path) in [
        (
            "- name: $dtc\n  operator: invalid_duration\n  negative: false\n",
            "Check.all[0].name",
        ),
        (
            "- name: $dtc\n  operator: invalid_date_interval\n",
            "Check.all[0].name",
        ),
        (
            "- name: DTC\n  operator: invalid_date_interval\n  value: false\n",
            "Check.all[0].value",
        ),
        (
            "- name: DTC\n  operator: invalid_date_interval\n  negative: false\n",
            "Check.all[0].negative",
        ),
        (
            "- name: DTC\n  operator: invalid_date_interval\n  date_component: year\n",
            "Check.all[0].date_component",
        ),
        (
            "- name: DTC\n  operator: invalid_date_interval\n  value_is_literal: true\n",
            "Check.all[0].value_is_literal",
        ),
    ] {
        let rejection = parse_typed_rule(&yaml_parts(leaf, operations))
            .expect_err("the valid-but-unadopted operand must reject");
        assert!(rejection.unsupported, "{leaf}");
        assert_eq!(rejection.reason.path.as_deref(), Some(path), "{leaf}");
    }

    for (leaf, path) in [
        (
            "- name: $missing\n  operator: invalid_date_interval\n",
            "Check.all[0].name",
        ),
        (
            "- name: DTC\n  operator: invalid_date_interval\n  date_component: decade\n",
            "Check.all[0].date_component",
        ),
        (
            "- name: DTC\n  operator: invalid_date_interval\n  negative: 'false'\n",
            "Check.all[0].negative",
        ),
    ] {
        let rejection = parse_typed_rule(&yaml_parts(leaf, operations))
            .expect_err("the malformed operand must reject");
        assert!(!rejection.unsupported, "{leaf}");
        assert_eq!(rejection.reason.path.as_deref(), Some(path), "{leaf}");
    }
}

#[test]
fn t07_unflagged_grouped_membership_is_unsupported_after_reference_validation() {
    let grouped = "- id: $ds\n  operator: distinct\n  name: DSDECOD\n  group: [USUBJID]\n";
    let leaf = "- name: $ds\n  operator: does_not_contain\n  value: DEATH\n";
    let rejection = parse_typed_rule(&yaml_parts(leaf, grouped))
        .expect_err("the unflagged operand is valid but unadopted");
    assert!(rejection.unsupported);
    assert_eq!(rejection.reason.path.as_deref(), Some("Check.all[0].value"));

    for (operations, id) in [
        (grouped, "$missing"),
        ("- id: $count\n  operator: record_count\n", "$count"),
    ] {
        let leaf = format!("- name: {id}\n  operator: does_not_contain\n  value: DEATH\n");
        let rejection = parse_typed_rule(&yaml_parts(&leaf, operations))
            .expect_err("a bad operation reference must reject");
        assert!(!rejection.unsupported, "{id}");
        assert_eq!(
            rejection.reason.path.as_deref(),
            Some("Check.all[0].name"),
            "{id}"
        );
    }
}

#[test]
fn t07_enumerated_operations_are_admitted_and_count_empty_filter_is_unsupported() {
    let enumerated = "- name: TSVAL\n  operator: inconsistent_enumerated_columns\n";
    let with_operation = yaml_parts(enumerated, "- id: $count\n  operator: record_count\n");
    let load = parse_typed_rule(&with_operation)
        .unwrap_or_else(|rejection| panic!("unexpected rejection: {}", rejection.reason.message));
    assert!(!load.diagnostics.iter().any(|diagnostic| {
        diagnostic.code == "unsupported_definition" && diagnostic.path == "Check"
    }));

    let with_match = yaml_parts(enumerated, "").replace(
        "Outcome:\n",
        "Match Datasets:\n  - Keys: [USUBJID]\n    Name: DM\nOutcome:\n",
    );
    let load = parse_typed_rule(&with_match)
        .unwrap_or_else(|rejection| panic!("unexpected rejection: {}", rejection.reason.message));
    assert!(load.diagnostics.iter().any(|diagnostic| {
        diagnostic.code == "unsupported_definition" && diagnostic.path == "Check"
    }));

    let count_filter = yaml_parts(
        "- name: A\n  operator: exists\n",
        "- id: $count\n  operator: record_count\n  filter:\n    A: ''\n",
    );
    let load = parse_typed_rule(&count_filter)
        .unwrap_or_else(|rejection| panic!("unexpected rejection: {}", rejection.reason.message));
    assert!(load.diagnostics.iter().any(|diagnostic| {
        diagnostic.code == "unsupported_definition" && diagnostic.path == "Operations[0].filter.A"
    }));

    let distinct_filter = yaml_parts(
        "- name: A\n  operator: exists\n",
        "- id: $set\n  operator: distinct\n  name: A\n  filter:\n    A: ''\n",
    );
    let load = parse_typed_rule(&distinct_filter)
        .unwrap_or_else(|rejection| panic!("unexpected rejection: {}", rejection.reason.message));
    assert!(
        load.diagnostics.is_empty(),
        "adopted empty exact-match distinct filter must not change: {:?}",
        load.diagnostics
    );
}

#[test]
fn typed_yaml_preserves_validated_rule_id_on_rejection() {
    let yaml = yaml_parts("- name: A\n  operator: exists\n", "");

    let rejection = parse_typed_rule(&yaml.replace("Message: test", "Message: null"))
        .expect_err("a null outcome message must reject");
    assert_eq!(rejection.rule_id.as_deref(), Some("CORE-009999"));
    assert_eq!(rejection.reason.path.as_deref(), Some("Outcome.Message"));
    let (line, column) = rejection
        .reason
        .position
        .expect("the scalar rejection carries a position");
    assert!(line > 0);
    assert!(column > 0);

    let rejection = parse_typed_rule(&yaml.replace("Outcome:\n  Message: test\n", ""))
        .expect_err("a missing required root key must reject");
    assert_eq!(rejection.rule_id.as_deref(), Some("CORE-009999"));

    let rejection = parse_typed_rule(&yaml.replace("Id: CORE-009999", "Id: null"))
        .expect_err("a null Core.Id must reject");
    assert_eq!(rejection.rule_id, None);
    assert_eq!(rejection.reason.path.as_deref(), Some("Core.Id"));

    let rejection = parse_typed_rule("[").expect_err("malformed YAML must reject");
    assert_eq!(rejection.rule_id, None);
}

#[test]
fn typed_yaml_decodes_codelist_attributes_operation() {
    let yaml = yaml_parts(
        "- name: PPORRESU\n  operator: is_not_contained_by\n  value: $PKUNIT\n",
        "- ct_attribute: Term Signification\n  id: $PKUNIT\n  operator: get_codelist_attributes\n  name: PKUNIT\n  ct_conditions:\n    - Codelist Code: C85494\n",
    );
    let load = parse_typed_rule(&yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    assert_eq!(load.rule.operations.len(), 1);
    assert!(
        matches!(
            &load.rule.operations[0].kind,
            OperationKind::CtList(CtListQuery::Attributes { .. })
        ),
        "expected a CT attributes query: {:?}",
        load.rule.operations[0].kind
    );
    assert!(
        load.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        load.diagnostics
    );
}

#[test]
fn typed_yaml_decodes_row_keyed_codelist_attributes() {
    let yaml = yaml_parts(
        "- name: PPORRESU\n  operator: is_not_contained_by\n  value: $PKUNIT\n",
        "- ct_attribute: Term Signification\n  id: $PKUNIT\n  operator: get_codelist_attributes\n  version: TSVCDVER\n",
    );
    let load = parse_typed_rule(&yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    assert!(
        matches!(&load.rule.operations[0].kind, OperationKind::RowList(_)),
        "expected a row-keyed read: {:?}",
        load.rule.operations[0].kind
    );
    // The row-keyed id specializes the case-sensitive membership
    // leaf into a row-list leaf.
    let TypedCheck::All(children) = &load.rule.check else {
        panic!("expected root group");
    };
    assert!(
        matches!(&children[0], TypedCheck::RowList(_)),
        "expected a row-list leaf: {:?}",
        children[0]
    );
    assert!(
        load.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        load.diagnostics
    );
}

#[test]
fn typed_yaml_decodes_valid_codelist_dates() {
    let yaml = yaml_parts(
        "- name: TSVCDVER\n  operator: is_not_contained_by\n  value: $valid_dates\n",
        "- ct_package_types:\n    - SDTM\n  id: $valid_dates\n  operator: valid_codelist_dates\n",
    );
    let load = parse_typed_rule(&yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    assert!(
        matches!(
            &load.rule.operations[0].kind,
            OperationKind::CtList(CtListQuery::ValidDates { .. })
        ),
        "expected a valid-dates query: {:?}",
        load.rule.operations[0].kind
    );
    assert!(
        load.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        load.diagnostics
    );
}

#[test]
fn typed_yaml_rejects_ambiguous_ct_version_selectors() {
    let yaml = yaml_parts(
        "- name: PPORRESU\n  operator: is_not_contained_by\n  value: $PKUNIT\n",
        "- ct_attribute: Term Signification\n  id: $PKUNIT\n  operator: get_codelist_attributes\n  version: 2024-09-27\n  ct_version: 2024-09-27\n",
    );
    let reject = parse_typed_rule(&yaml).expect_err("combined selectors must reject");
    assert!(
        reject.reason.message.contains("cannot combine"),
        "unexpected message: {}",
        reject.reason.message
    );
}

#[test]
fn typed_yaml_rejects_ct_packages_with_fixed_version() {
    let yaml = yaml_parts(
        "- name: PPORRESU\n  operator: is_not_contained_by\n  value: $PKUNIT\n",
        "- ct_attribute: Term Signification\n  id: $PKUNIT\n  operator: get_codelist_attributes\n  version: 2024-09-27\n  ct_packages:\n    - sdtmct-2024-09-27\n",
    );
    let reject = parse_typed_rule(&yaml).expect_err("combined selectors must reject");
    assert!(
        reject.reason.message.contains("cannot combine"),
        "unexpected message: {}",
        reject.reason.message
    );
}

#[test]
fn typed_yaml_decodes_library_list_operations() {
    for (operator, check_kind) in [
        ("expected_variables", "ExpectedVariables"),
        ("required_variables", "RequiredVariables"),
        ("permissible_variables", "PermissibleVariables"),
        ("get_column_order_from_library", "ColumnOrder"),
        ("get_model_column_order", "ModelColumnOrder"),
        ("get_parent_model_column_order", "ParentModelColumnOrder"),
    ] {
        let yaml = yaml_parts(
            "- name: $vars\n  operator: non_empty\n",
            &format!("- id: $vars\n  operator: {operator}\n"),
        );
        let load = parse_typed_rule(&yaml).unwrap_or_else(|reject| {
            panic!(
                "{operator}: unexpected rejection: {} at {:?} {:?}",
                reject.reason.message, reject.reason.path, reject.reason.position
            )
        });
        assert!(
            matches!(&load.rule.operations[0].kind, OperationKind::LibraryList(_)),
            "{operator}: expected a Library list query, {check_kind} variant"
        );
        assert!(
            load.diagnostics.is_empty(),
            "{operator}: unexpected diagnostics: {:?}",
            load.diagnostics
        );
    }
}

#[test]
fn typed_yaml_decodes_model_filtered_variables() {
    let yaml = yaml_parts(
        "- name: $vars\n  operator: non_empty\n",
        "- id: $vars\n  operator: get_model_filtered_variables\n  key_name: role\n  key_value: Result Qualifier\n",
    );
    let load = parse_typed_rule(&yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    assert!(
        matches!(
            &load.rule.operations[0].kind,
            OperationKind::LibraryList(
                crate::operations::LibraryListQuery::ModelFilteredVariables { .. }
            )
        ),
        "expected a filtered-variables query: {:?}",
        load.rule.operations[0].kind
    );
    assert!(
        load.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        load.diagnostics
    );
}

#[test]
fn typed_yaml_decodes_get_countries() {
    let yaml = yaml_parts(
        "- name: ISO3166\n  operator: is_not_contained_by\n  value: $countries\n",
        "- id: $countries\n  operator: get_countries\n  attribute_name: alpha_3\n",
    );
    let load = parse_typed_rule(&yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    assert!(
        matches!(
            &load.rule.operations[0].kind,
            OperationKind::Countries { codelist: None }
        ),
        "expected a countries read: {:?}",
        load.rule.operations[0].kind
    );
    assert!(
        load.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        load.diagnostics
    );
}

#[test]
fn typed_yaml_countries_diagnoses_unrepresented_attribute() {
    let yaml = yaml_parts(
        "- name: ISO3166\n  operator: is_not_contained_by\n  value: $countries\n",
        "- id: $countries\n  operator: get_countries\n  attribute_name: alpha_2\n",
    );
    let load = parse_typed_rule(&yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    assert!(
        load.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("not represented")),
        "expected a representation diagnostic: {:?}",
        load.diagnostics
    );
}

#[test]
fn typed_yaml_decodes_meddra_version_leaf() {
    let yaml = yaml_parts(
        "- name: AESTDTC\n  operator: is_not_latest_available_external_dictionary_version\n  external_dictionary_type: meddra\n  version: $meddra_version\n",
        "- id: $meddra_version\n  operator: get_define_external_dictionary_version\n  external_dictionary_type: meddra\n",
    );
    let load = parse_typed_rule(&yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    let TypedCheck::All(children) = &load.rule.check else {
        panic!("expected root group");
    };
    assert!(
        matches!(&children[0], TypedCheck::MeddraVersion(_)),
        "expected a MedDRA version leaf: {:?}",
        children[0]
    );
    assert!(
        load.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        load.diagnostics
    );
}

#[test]
fn typed_yaml_decodes_meddra_literal_and_column_versions() {
    for (version, literal) in [("'29.0'", true), ("AESTDTC", false)] {
        let literal_key = if literal {
            "  value_is_literal: true\n"
        } else {
            ""
        };
        let yaml = yaml_parts(
            &format!(
                "- name: AESTDTC\n  operator: is_not_latest_available_external_dictionary_version\n  external_dictionary_type: meddra\n  version: {version}\n{literal_key}"
            ),
            "",
        );
        let load = parse_typed_rule(&yaml).unwrap_or_else(|reject| {
            panic!(
                "{version}: unexpected rejection: {} at {:?} {:?}",
                reject.reason.message, reject.reason.path, reject.reason.position
            )
        });
        assert!(
            load.diagnostics.is_empty(),
            "{version}: unexpected diagnostics: {:?}",
            load.diagnostics
        );
    }
}

#[test]
fn typed_yaml_rejects_non_meddra_version_leaf() {
    let yaml = yaml_parts(
        "- name: AESTDTC\n  operator: is_not_latest_available_external_dictionary_version\n  external_dictionary_type: whodrug\n  version: '29.0'\n  value_is_literal: true\n",
        "",
    );
    let reject = parse_typed_rule(&yaml).expect_err("non-MedDRA family must reject");
    assert!(
        reject.reason.message.contains("not represented"),
        "unexpected message: {}",
        reject.reason.message
    );
}

#[test]
fn typed_yaml_meddra_operation_version_validates_definedness() {
    let yaml = yaml_parts(
        "- name: AESTDTC\n  operator: is_not_latest_available_external_dictionary_version\n  external_dictionary_type: meddra\n  version: $missing\n",
        "",
    );
    let load = parse_typed_rule(&yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    assert!(
        load.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("undefined operation id")),
        "expected an undefined-reference diagnostic: {:?}",
        load.diagnostics
    );
}

#[test]
fn typed_yaml_decodes_metadata_collection_leaf() {
    // `variable_name` against an ordered Library column list —
    // the Variable Metadata Check ordering assertion.
    let yaml = yaml_parts(
        "- name: variable_name\n  operator: is_not_ordered_subset_of\n  value: $order\n",
        "- id: $order\n  operator: get_column_order_from_library\n",
    );
    let load = parse_typed_rule(&yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    let TypedCheck::All(children) = &load.rule.check else {
        panic!("expected root group");
    };
    let TypedCheck::MetadataCollection(leaf) = &children[0] else {
        panic!("expected a collection leaf: {:?}", children[0]);
    };
    assert_eq!(leaf.left, None);
    assert_eq!(leaf.right, "$order");
    assert!(
        load.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        load.diagnostics
    );
}

#[test]
fn typed_yaml_decodes_collection_leaf_with_list_left() {
    let yaml = yaml_parts(
        "- name: $submitted\n  operator: shares_no_elements_with\n  value: $dropped\n",
        "- id: $submitted\n  operator: dataset_names\n- id: $dropped\n  operator: dataset_names\n",
    );
    let load = parse_typed_rule(&yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    let TypedCheck::All(children) = &load.rule.check else {
        panic!("expected root group");
    };
    let TypedCheck::MetadataCollection(leaf) = &children[0] else {
        panic!("expected a collection leaf: {:?}", children[0]);
    };
    assert_eq!(leaf.left.as_deref(), Some("$submitted"));
    assert!(
        load.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        load.diagnostics
    );
}

#[test]
fn typed_yaml_collection_operands_validate_type_fitness() {
    // A record_count result is not a text list — the collection
    // leaf cannot consume it.
    let yaml = yaml_parts(
        "- name: variable_name\n  operator: is_not_ordered_subset_of\n  value: $count\n",
        "- id: $count\n  operator: record_count\n",
    );
    let load = parse_typed_rule(&yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    assert!(
        load.diagnostics.iter().any(|diagnostic| diagnostic
            .message
            .contains("collection leaf cannot consume")),
        "expected a fitness diagnostic: {:?}",
        load.diagnostics
    );
}

#[test]
fn typed_yaml_decodes_dictionary_lookup_leaf() {
    let yaml = yaml_parts(
        "- name: AEPTCD\n  operator: is_not_valid_meddra_code_reference\n",
        "",
    );
    let load = parse_typed_rule(&yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    let TypedCheck::All(children) = &load.rule.check else {
        panic!("expected root group");
    };
    assert!(
        matches!(&children[0], TypedCheck::DictionaryCheck(_)),
        "expected a dictionary leaf: {:?}",
        children[0]
    );
    assert!(
        load.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        load.diagnostics
    );
}

#[test]
fn typed_yaml_decodes_dictionary_filters() {
    let yaml = yaml_parts(
        "- name: AELLT\n  operator: is_not_valid_meddra_term_reference\n  case_insensitive: true\n  filter_attribute: term_type\n  filter_value: LLT\n",
        "",
    );
    let load = parse_typed_rule(&yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    assert!(
        load.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        load.diagnostics
    );
}

#[test]
fn typed_yaml_decodes_loinc_symbolic_version_filter() {
    let yaml = yaml_parts(
        "- name: LBLOINC\n  operator: is_not_valid_loinc_code_reference\n  filter_attribute: version\n  filter_value: $loinc_version\n",
        "- id: $loinc_version\n  operator: get_external_dictionary_version\n  external_dictionary_type: loinc\n",
    );
    let load = parse_typed_rule(&yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    let TypedCheck::All(children) = &load.rule.check else {
        panic!("expected root group");
    };
    let TypedCheck::DictionaryCheck(check) = &children[0] else {
        panic!("expected a dictionary leaf: {:?}", children[0]);
    };
    assert_eq!(check.operation_id(), Some("$loinc_version"));
    assert!(
        load.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        load.diagnostics
    );
}

#[test]
fn typed_yaml_rejects_inapplicable_dictionary_filter() {
    // `term_type` is MedDRA-only — the option validation is a
    // definition error, not a diagnostic.
    let yaml = yaml_parts(
        "- name: AELLT\n  operator: is_not_valid_unii_term_reference\n  filter_attribute: term_type\n  filter_value: LLT\n",
        "",
    );
    let reject = parse_typed_rule(&yaml).expect_err("an inapplicable filter must reject");
    assert!(
        reject.reason.message.contains("not supported"),
        "unexpected message: {}",
        reject.reason.message
    );
}

fn yaml_parts_with_scope(check: &str, operations: &str, classes: &str) -> String {
    let mut document =
        String::from("Authorities:\n  - Organization: CDISC\n    Standards: []\nCheck:\n  all:\n");
    for line in check.lines() {
        document.push_str("    ");
        document.push_str(line);
        document.push('\n');
    }
    if !operations.is_empty() {
        document.push_str("Operations:\n");
        for line in operations.lines() {
            document.push_str("  ");
            document.push_str(line);
            document.push('\n');
        }
    }
    document.push_str(
        "Core:\n  Id: CORE-009999\n  Status: Published\n  Version: '1'\n\
             Description: test\n\
             Executability: Fully Executable\n\
             Outcome:\n  Message: test\n\
             Rule Type: Record Data\n\
             Scope:\n",
    );
    document.push_str(classes);
    document.push_str("  Domains:\n    Include:\n      - ALL\n");
    document.push_str("Sensitivity: Record\n");
    document
}

/// The diagnostic-parity assertion of T03: the same invalid rule
/// expressed through the YAML adapter and the code-built adapter
/// produces the same validation diagnostics — the logical path,
/// the code, and the message agree, with only the YAML side
/// carrying a source position.
fn parity(yaml: &str, code_rule: &crate::rule::builder::Rule) {
    let yaml_load = parse_typed_rule(yaml).unwrap_or_else(|reject| {
        panic!(
            "the YAML rule must convert: {} at {:?}",
            reject.reason.message, reject.reason.path
        )
    });
    let code_validation = match code_rule.typed_rule() {
        Ok(_) => panic!("the code-built parity rule must be invalid"),
        Err(diagnostics) => diagnostics,
    };
    // The YAML entry's diagnostics are the load's — conversion is
    // clean for these rules, so they are exactly the validation
    // diagnostics with positions attached.
    let yaml_validation = &yaml_load.diagnostics;
    let yaml_triples: Vec<_> = yaml_validation
        .iter()
        .map(|diagnostic| {
            (
                diagnostic.code,
                diagnostic.path.clone(),
                diagnostic.message.clone(),
            )
        })
        .collect();
    let code_triples: Vec<_> = code_validation
        .iter()
        .map(|diagnostic| {
            (
                diagnostic.code,
                diagnostic.path.clone(),
                diagnostic.message.clone(),
            )
        })
        .collect();
    assert_eq!(
        yaml_triples, code_triples,
        "the two entries must report identical validation diagnostics"
    );
    assert!(
        yaml_validation.iter().all(|d| d.position.is_some()),
        "YAML diagnostics carry positions: {yaml_validation:?}"
    );
    assert!(
        code_validation.iter().all(|d| d.position.is_none()),
        "code-built diagnostics carry no positions: {code_validation:?}"
    );
}

#[test]
fn diagnostic_parity_undefined_operation_reference() {
    let yaml = yaml_parts(
        "- name: VISITNUM\n  operator: is_not_contained_by\n  value: $missing\n",
        "",
    );
    let code_rule = crate::rule::builder::Rule::record_data(
        crate::check::plan::Plan::all([crate::check::plan::Plan::is_contained_by_operation(
            "VISITNUM", "$missing", false,
        )]),
        "visit is not known",
        crate::rule::ir::Sensitivity::Record,
    );
    parity(&yaml, &code_rule);
}

#[test]
fn diagnostic_parity_wildcard_filter() {
    let yaml = yaml_parts(
        "- name: $count\n  operator: greater_than\n  value: 0\n",
        "- id: $count\n  operator: record_count\n  filter:\n    QNAM: RACE%\n",
    );
    let load = parse_typed_rule(&yaml).unwrap_or_else(|reject| {
        panic!(
            "the YAML rule must convert: {} at {:?}",
            reject.reason.message, reject.reason.path
        )
    });
    assert_eq!(load.diagnostics.len(), 1, "{:?}", load.diagnostics);
    assert_eq!(load.diagnostics[0].code, "unsupported_definition");
    assert_eq!(load.diagnostics[0].path, "Operations[0].filter.QNAM");
    assert!(load.diagnostics[0].position.is_some());

    let scalar =
        std::sync::Arc::new(arrow_array::Int64Array::from(vec![0])) as arrow_array::ArrayRef;
    let code_rule = crate::rule::builder::Rule::record_data(
        crate::check::plan::Plan::all([crate::check::plan::Plan::greater_than(
            crate::check::plan::Column::Name("$count".to_string()),
            crate::check::plan::Operand::Scalar(arrow_array::Scalar::new(scalar)),
        )]),
        "test",
        crate::rule::ir::Sensitivity::Record,
    )
    .with_operations(vec![
        crate::rule::builder::RuleOperation::record_count("$count", None, None)
            .with_filter(vec![("QNAM".to_string(), "RACE%".to_string())]),
    ]);
    parity(&yaml, &code_rule);
}

#[test]
fn diagnostic_parity_type_fitness_violation() {
    // A scalar count cannot feed a membership leaf — the same
    // fitness violation in both entries.
    let yaml = yaml_parts(
        "- name: VISITNUM\n  operator: is_not_contained_by\n  value: $count\n",
        "- id: $count\n  operator: record_count\n",
    );
    let code_rule = crate::rule::builder::Rule::record_data(
        crate::check::plan::Plan::all([crate::check::plan::Plan::is_contained_by_operation(
            "VISITNUM", "$count", false,
        )]),
        "visit is not known",
        crate::rule::ir::Sensitivity::Record,
    )
    .with_operations(vec![crate::rule::builder::RuleOperation::record_count(
        "$count", None, None,
    )]);
    parity(&yaml, &code_rule);
}

#[test]
fn diagnostic_parity_duplicate_operation_id() {
    let yaml = yaml_parts(
        "- name: $count\n  operator: non_empty\n",
        "- id: $count\n  operator: record_count\n- id: $count\n  operator: record_count\n",
    );
    let code_rule = crate::rule::builder::Rule::record_data(
        crate::check::plan::Plan::all([crate::check::plan::Plan::non_empty("$count")]),
        "count is missing",
        crate::rule::ir::Sensitivity::Record,
    )
    .with_operations(vec![
        crate::rule::builder::RuleOperation::record_count("$count", None, None),
        crate::rule::builder::RuleOperation::record_count("$count", None, None),
    ]);
    parity(&yaml, &code_rule);
}

#[test]
fn diagnostic_parity_scope_violation() {
    // `ALL` must stand alone in the include list.
    let yaml = yaml_parts_with_scope(
        "- name: ARM\n  operator: exists\n",
        "",
        "  Classes:\n    Include:\n      - ALL\n      - FINDINGS\n",
    );
    let code_rule = crate::rule::builder::Rule::record_data(
        crate::check::plan::Plan::all([crate::check::plan::Plan::exists("ARM")]),
        "arm is missing",
        crate::rule::ir::Sensitivity::Record,
    )
    .with_scope(
        crate::rule::builder::Scope::default()
            .with_classes_include(vec!["ALL".to_string(), "FINDINGS".to_string()]),
    );
    parity(&yaml, &code_rule);
}

#[test]
fn typed_yaml_converts_every_fixture() {
    // Every checked-in rule fixture converts into typed IR: the
    // self-authored synthetic fixtures exercise valid published-rule
    // shapes, so a rejection or a validation diagnostic is a decode
    // gap, never an intended outcome.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut failures = Vec::new();
    let mut converted = 0;
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("fixture directory") {
            let entry = entry.expect("directory entry");
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let Some(extension) = path.extension() else {
                continue;
            };
            if extension != "yml" && extension != "yaml" {
                continue;
            }
            let yaml = std::fs::read_to_string(&path).expect("readable fixture");
            match parse_typed_rule(&yaml) {
                Ok(load) if load.diagnostics.is_empty() => converted += 1,
                Ok(load) => failures.push(format!(
                    "{}: diagnostics {:?}",
                    path.display(),
                    load.diagnostics
                )),
                Err(reject) => failures.push(format!(
                    "{}: rejected {} at {:?}",
                    path.display(),
                    reject.reason.message,
                    reject.reason.path
                )),
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{converted} converted, {} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert!(
        converted > 30,
        "expected the fixture corpus, got {converted}"
    );
}

#[test]
fn typed_yaml_parses_stf_fixture() {
    let yaml = include_str!("../../../../tests/fixtures/composed/stf_file_tag_presence.yaml");
    let load = parse_typed_rule(yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    assert_eq!(load.rule.rule_type, RuleTypeKind::StfMetadata);
    assert!(matches!(load.rule.sensitivity, Sensitivity::Study));
    let TypedCheck::Any(children) = &load.rule.check else {
        panic!("expected the `any` root group: {:?}", load.rule.check);
    };
    assert_eq!(children.len(), 2);
    for child in children.iter() {
        let TypedCheck::TableCheck(WholeTableCheck::Set(leaf)) = child else {
            panic!("expected a file-tag table-set leaf: {child:?}");
        };
        assert_eq!(leaf.name, "file_tag_name");
        assert!(
            matches!(leaf.right, TableSetOperand::Values(_)),
            "expected literal tag values: {:?}",
            leaf.right
        );
    }
    assert!(
        load.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        load.diagnostics
    );
}

#[test]
fn typed_yaml_parses_order_set_fixture() {
    let yaml = include_str!("../../../../tests/fixtures/composed/taetord_order_consistency.yaml");
    let load = parse_typed_rule(yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    assert_eq!(load.rule.id.as_deref(), Some("SYNTH-COMP-014"));
    assert!(
        load.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        load.diagnostics
    );
}

#[test]
fn typed_yaml_decodes_strict_order_leaf() {
    let yaml = minimal_yaml(
        "  - name: TAETORD\n    operator: target_is_not_sorted_by\n    strict_incremental_ordering: true\n    within:\n      - USUBJID\n    value:\n      - name: TAETORD\n        sort_order: asc\n        null_position: first\n",
    );
    let load = parse_typed_rule(&yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    assert!(
        load.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        load.diagnostics
    );
    let TypedCheck::All(children) = &load.rule.check else {
        panic!("expected root group");
    };
    assert!(
        matches!(&children[0], TypedCheck::TableCheck(_)),
        "expected a table leaf: {:?}",
        children[0]
    );
}

#[test]
fn typed_yaml_decodes_non_strict_order_leaf_by_default() {
    let yaml = minimal_yaml(
        "  - name: TAETORD\n    operator: target_is_not_sorted_by\n    within:\n      - USUBJID\n    value:\n      - name: TAETORD\n        sort_order: asc\n",
    );
    let load = parse_typed_rule(&yaml)
        .unwrap_or_else(|reject| panic!("unexpected rejection: {}", reject.reason.message));
    let TypedCheck::All(children) = &load.rule.check else {
        panic!("expected an all group");
    };
    let TypedCheck::TableCheck(WholeTableCheck::Order(order)) = &children[0] else {
        panic!("expected an order leaf");
    };
    assert!(matches!(
        order.mode,
        OrderMode::TargetSortedBy {
            strict_incremental_ordering: false,
            ..
        }
    ));
}

#[test]
fn typed_yaml_parses_label_row_list_fixture() {
    let yaml = include_str!("../../../../tests/fixtures/composed/testcd_role_consistency.yaml");
    let load = parse_typed_rule(yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    assert_eq!(load.rule.id.as_deref(), Some("SYNTH-COMP-018"));
    assert_eq!(load.rule.operations.len(), 2);
    for operation in &load.rule.operations {
        assert!(
            matches!(operation.kind, OperationKind::RowList(_)),
            "expected row-list operations: {:?}",
            operation.kind
        );
    }
    let row_list_leaves = count_row_list_leaves(&load.rule.check);
    assert_eq!(
        row_list_leaves, 6,
        "expected five contains leaves and one substring leaf, got {row_list_leaves}"
    );
    assert!(
        load.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        load.diagnostics
    );
}

fn minimal_yaml(check: &str) -> String {
    format!(
        "Authorities:\n\
             \x20 - Organization: CDISC\n\
             \x20   Standards: []\n\
             Check:\n\
             \x20 all:\n\
             {check}\n\
             Core:\n\
             \x20 Id: CORE-009999\n\
             \x20 Status: Published\n\
             \x20 Version: '1'\n\
             Description: test\n\
             Executability: Fully Executable\n\
             Outcome:\n\
             \x20 Message: test\n\
             Rule Type: Record Data\n\
             Scope:\n\
             \x20 Classes:\n\
             \x20   Include:\n\
             \x20     - ALL\n\
             \x20 Domains:\n\
             \x20   Include:\n\
             \x20     - ALL\n\
             Sensitivity: Record\n"
    )
}

#[test]
fn typed_yaml_decodes_string_part_leaf() {
    let yaml = minimal_yaml(
        "  - name: USUBJID\n    operator: does_not_equal_string_part\n    regex: '^([A-Z]+)-'\n    value: STUDYID\n",
    );
    let load = parse_typed_rule(&yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    let TypedCheck::All(children) = &load.rule.check else {
        panic!("expected root group");
    };
    let TypedCheck::StringCheck(check) = &children[0] else {
        panic!("expected a string leaf: {:?}", children[0]);
    };
    // Successful decode is itself the behavior: the operator was
    // a hard rejection before this slice.
    assert_eq!(check.name(), "USUBJID");
}

#[test]
fn typed_yaml_decodes_fixed_list_substring_leaf() {
    let yaml = minimal_yaml(
        "  - name: FATESTCD\n    operator: is_not_substring_of\n    value:\n      - RACE\n      - ETHNIC\n",
    );
    let load = parse_typed_rule(&yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    assert!(
        load.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        load.diagnostics
    );
    let TypedCheck::All(children) = &load.rule.check else {
        panic!("expected root group");
    };
    assert!(
        matches!(&children[0], TypedCheck::StringCheck(_)),
        "expected a string leaf: {:?}",
        children[0]
    );
}

#[test]
fn typed_yaml_substring_operation_reference_validates_definedness() {
    let yaml = minimal_yaml(
        "  - name: FATESTCD\n    operator: is_not_substring_of\n    value: $missing\n",
    );
    let load = parse_typed_rule(&yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    assert!(
        load.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("undefined operation id")),
        "expected an undefined-reference diagnostic: {:?}",
        load.diagnostics
    );
}

fn count_row_list_leaves(check: &TypedCheck) -> usize {
    match check {
        TypedCheck::All(children) | TypedCheck::Any(children) => {
            children.iter().map(count_row_list_leaves).sum()
        }
        TypedCheck::Not(child) => count_row_list_leaves(child),
        TypedCheck::RowList(_) => 1,
        _ => 0,
    }
}

#[test]
fn typed_yaml_define_extended_terms_diagnoses_inputs_it_cannot_represent() {
    let yaml =
        include_str!("../../../../tests/fixtures/composed/define_extended_term_duplicates.yaml")
            .replace(
                "    operator: define_extended_terms_in_ct",
                "    operator: define_extended_terms_in_ct\n    name: GEN\n    domain: DM",
            );
    let load = parse_typed_rule(&yaml).unwrap_or_else(|reject| {
        panic!(
            "unexpected rejection: {} at {:?} {:?}",
            reject.reason.message, reject.reason.path, reject.reason.position
        )
    });
    let messages: Vec<&str> = load
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.message.as_str())
        .collect();
    assert!(
        messages
            .iter()
            .any(|message| message.contains("has no name input")),
        "expected a name diagnostic: {messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|message| message.contains("no dataset source input")),
        "expected a domain diagnostic: {messages:?}"
    );
}

#[test]
fn mean_group_remains_an_unsupported_definition_in_yaml_and_typed_rules() {
    let yaml = yaml_parts(
        "- name: $mean\n  operator: greater_than\n  value: 0\n",
        "- id: $mean\n  operator: mean\n  name: A\n  group: [K]\n",
    );
    let load = parse_typed_rule(&yaml)
        .unwrap_or_else(|rejection| panic!("unexpected rejection: {}", rejection.reason.message));
    let matching: Vec<_> = load
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.path == "Operations[0].group")
        .collect();
    assert_eq!(matching.len(), 1, "{:?}", load.diagnostics);
    assert_eq!(matching[0].code, "unsupported_definition");
    assert_eq!(
        matching[0].message,
        "grouped mean is not in the adopted subset"
    );

    let typed = typed_rule_with_operation(OperationKind::Mean {
        name: "A".to_string(),
        source: TableSource {
            domain: None,
            filter: Vec::new(),
            group: vec!["K".to_string()],
        },
    });
    let diagnostics = validate_typed_rule(&typed);
    let matching: Vec<_> = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.path == "Operations[0].group")
        .collect();
    assert_eq!(matching.len(), 1, "{diagnostics:?}");
    assert_eq!(matching[0].code, "unsupported_definition");
    assert_eq!(
        matching[0].message,
        "grouped mean is not in the adopted subset"
    );
}

fn typed_rule_with_operation(kind: OperationKind) -> TypedRule {
    TypedRule {
        metadata: crate::rule::RuleMetadata::default(),
        id: None,
        message: "m".to_string(),
        rule_type: RuleTypeKind::RecordData,
        sensitivity: Sensitivity::Record,
        scope: crate::core::scope::ScopeSpec {
            classes: crate::core::scope::Selector::Any,
            ..crate::core::scope::ScopeSpec::unconstrained()
        },
        operations: vec![TypedOperation {
            id: "$operation".to_string(),
            kind,
            path: "Operations[0]".to_string(),
        }],
        check: TypedCheck::Presence {
            name: NameRef::Column("A".to_string()),
            operator: crate::check::presence::PresenceOperator::Exists,
        },
        matches: Vec::new(),
        output_variables: Vec::new(),
        grouping: Vec::new(),
    }
}

#[test]
fn variable_is_null_accepts_domain_and_emits_single_input_diagnostics() {
    let check = "- name: $null\n  operator: equal_to\n  value: true\n";
    let yaml = yaml_parts(
        check,
        "- id: $null\n  operator: variable_is_null\n  name: A\n  domain: DM\n",
    );
    let load = parse_typed_rule(&yaml)
        .unwrap_or_else(|rejection| panic!("unexpected rejection: {}", rejection.reason.message));
    assert!(
        load.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        load.diagnostics
    );
    let OperationKind::VariableIsNull { source, .. } = &load.rule.operations[0].kind else {
        panic!("unexpected operation kind");
    };
    assert_eq!(source.domain.as_deref(), Some("DM"));

    let yaml = yaml_parts(
        check,
        "- id: $null\n  operator: variable_is_null\n  name: A\n  filter:\n    A: x\n  group: [K]\n",
    );
    let load = parse_typed_rule(&yaml)
        .unwrap_or_else(|rejection| panic!("unexpected rejection: {}", rejection.reason.message));
    for path in ["Operations[0].filter", "Operations[0].group"] {
        let matching = load
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.path == path)
            .count();
        assert_eq!(matching, 1, "{path} diagnostics: {:?}", load.diagnostics);
    }
}

#[test]
fn string_operand_positions_validate_exact_operation_signatures() {
    let operations = concat!(
        "- id: $distinct\n  operator: distinct\n  name: A\n",
        "- id: $mapped\n  operator: map\n  map:\n    - A: x\n      output: text\n",
        "- id: $count\n  operator: record_count\n",
        "- id: $extracted\n  operator: extract_metadata\n  name: dataset_name\n",
    );
    for (check, expected_path) in [
        (
            "- name: A\n  operator: prefix_not_equal_to\n  prefix: 2\n  value: $distinct\n",
            "Check.all[0].value",
        ),
        (
            "- name: A\n  operator: suffix_equal_to\n  suffix: 2\n  value: $distinct\n",
            "Check.all[0].value",
        ),
        (
            "- name: A\n  operator: equal_to_case_insensitive\n  value: $distinct\n",
            "Check.all[0].value",
        ),
        (
            "- name: A\n  operator: does_not_equal_string_part\n  regex: (.*)\n  value: $distinct\n",
            "Check.all[0].value",
        ),
        (
            "- name: $mapped\n  operator: contains\n  value: $distinct\n",
            "Check.all[0].value",
        ),
        (
            "- name: A\n  operator: is_not_substring_of\n  value: $mapped\n",
            "Check.all[0].value",
        ),
        (
            "- name: A\n  operator: is_not_substring_of\n  value: $extracted\n",
            "Check.all[0].value",
        ),
        (
            "- name: $count\n  operator: contains\n  value: x\n  value_is_literal: true\n",
            "Check.all[0].name",
        ),
    ] {
        let yaml = yaml_parts(check, operations);
        let load = parse_typed_rule(&yaml).unwrap_or_else(|rejection| {
            panic!(
                "unexpected rejection for {check}: {}",
                rejection.reason.message
            )
        });
        assert!(
            load.diagnostics.iter().any(|diagnostic| {
                diagnostic.code == "invalid_definition" && diagnostic.path == expected_path
            }),
            "missing {expected_path} invalid_definition for {check}: {:?}",
            load.diagnostics
        );
    }
}
