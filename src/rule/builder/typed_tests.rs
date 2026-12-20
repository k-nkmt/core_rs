use super::*;
use crate::check::domain_presence::DomainCondition;
use crate::core::budget::Budget;
use crate::matching::JoinType;
use crate::operations::{NumericDistinctMembers, TypedDistinctValues, distinct_typed};
use crate::rule::ir::{Grain, RuleTypeKind, Signature, ValueType, validate_typed_rule};
use arrow_array::RecordBatch;
use arrow_schema::{DataType, Field, Schema};
use std::sync::Arc;

fn scalar_i64(value: i64) -> Scalar<ArrayRef> {
    Scalar::new(Arc::new(Int64Array::from(vec![value])) as ArrayRef)
}

fn scalar_text(value: &str) -> Scalar<ArrayRef> {
    Scalar::new(Arc::new(StringArray::from(vec![value])) as ArrayRef)
}

#[test]
fn record_rule_maps_operations_check_match_and_scope() {
    let operations = vec![
        RuleOperation::record_count("$count", None, None),
        RuleOperation::distinct("$visits", "VISITNUM", None).with_domain("TV"),
    ];
    let check = Plan::all([
        Plan::is_contained_by_operation("VISITNUM", "$visits", false),
        Plan::equal_to(
            Column::Name("$count".to_string()),
            Operand::Scalar(scalar_i64(2)),
        ),
    ]);
    let scope = Scope::default()
        .with_classes_include(vec!["ALL".to_string()])
        .with_domains_include(vec!["SV".to_string()])
        .with_use_cases(vec!["INDH".to_string()]);
    let rule = Rule::record_data(
        check,
        "visit is not known",
        crate::rule::ir::Sensitivity::Record,
    )
    .with_operations(operations)
    .with_basic_match(BasicMatch::new(
        "DM",
        vec![("USUBJID".to_string(), "USUBJID".to_string())],
        JoinType::Left,
    ))
    .with_scope(scope)
    .with_output_variables(vec!["$count".to_string()])
    .with_grouping_variables(vec!["USUBJID".to_string()])
    .with_id("CORE-TEST");

    let typed = rule.typed_rule().unwrap();
    assert_eq!(typed.id.as_deref(), Some("CORE-TEST"));
    assert!(matches!(typed.rule_type, RuleTypeKind::RecordData));
    assert_eq!(typed.operations.len(), 2);
    assert_eq!(
        typed.operations[0].signature(),
        Signature::new(Grain::Scalar, ValueType::Integer)
    );
    assert_eq!(
        typed.operations[1].signature(),
        Signature::new(Grain::Set, ValueType::ElementSet)
    );
    match &typed.operations[1].kind {
        OperationKind::Distinct { name, source } => {
            assert_eq!(name, "VISITNUM");
            assert_eq!(source.domain.as_deref(), Some("TV"));
        }
        other => panic!("unexpected operation kind: {other:?}"),
    }
    assert_eq!(typed.matches.len(), 1);
    assert!(matches!(typed.matches[0].mode, MatchMode::Basic));
    assert_eq!(typed.matches[0].join, JoinType::Left);
    assert_eq!(typed.matches[0].keys[0].left, "USUBJID");
    assert!(matches!(typed.scope.classes, Selector::Any));
    assert_eq!(typed.scope.use_cases.as_deref().map(<[_]>::len), Some(1));
    let mut references = typed.check.operation_references();
    references.sort_unstable();
    assert_eq!(references, ["$count", "$visits"]);
    assert!(
        validate_typed_rule(&typed).is_empty(),
        "unexpected validation diagnostics: {:?}",
        validate_typed_rule(&typed)
    );
}

#[test]
fn computed_numeric_membership_is_preserved_losslessly() {
    let schema = Arc::new(Schema::new(vec![Field::new(
        "VISITNUM",
        DataType::Int64,
        true,
    )]));
    let batch = RecordBatch::try_new(
        schema,
        vec![Arc::new(Int64Array::from(vec![
            Some((1i64 << 53) + 1),
            Some(0),
            None,
        ])) as ArrayRef],
    )
    .unwrap();
    let values = distinct_typed(&[batch], "VISITNUM", Vec::new(), &Budget::default()).unwrap();
    assert!(matches!(values, TypedDistinctValues::Numeric(_)));
    let check = Plan::all([Plan::is_not_contained_by_distinct("VISITNUM", values)]);
    let rule = Rule::record_data(
        check,
        "numeric member",
        crate::rule::ir::Sensitivity::Record,
    );

    let typed = rule.typed_rule().unwrap();
    let TypedCheck::All(children) = &typed.check else {
        panic!("expected an all root");
    };
    let TypedCheck::Membership { values, .. } = &children[0] else {
        panic!("expected a membership leaf");
    };
    let MembershipValues::Computed(MembershipList::Numeric(set)) = values else {
        panic!("expected computed numeric membership values: {values:?}");
    };
    let NumericDistinctMembers::Int64(values) = set.values() else {
        panic!("expected an Int64 distinct set");
    };
    assert_eq!(values, &[0, (1i64 << 53) + 1]);
}

#[test]
fn domain_presence_maps_inventory_leaves_and_boolean_operation_comparisons() {
    let condition = DomainCondition::all([
        DomainCondition::not_exists("AE"),
        DomainCondition::operation_equals("$ae_exists", true),
    ]);
    let rule = Rule::domain_presence(condition, "AE is missing").with_operations(vec![
        RuleOperation::variable_exists("$ae_exists", "AEDECOD"),
    ]);

    let typed = rule.typed_rule().unwrap();
    assert!(matches!(typed.rule_type, RuleTypeKind::DomainPresence));
    let TypedCheck::All(children) = &typed.check else {
        panic!("expected an all root");
    };
    assert!(matches!(
        children[0],
        TypedCheck::Presence {
            operator: crate::check::presence::PresenceOperator::NotExists,
            ..
        }
    ));
    let TypedCheck::Comparison(comparison) = &children[1] else {
        panic!("expected a Boolean operation comparison");
    };
    assert!(matches!(comparison.name, NameRef::Operation(ref id) if id == "$ae_exists"));
    assert!(matches!(
        comparison.operand,
        ComparisonOperand::Boolean(true)
    ));
    assert!(validate_typed_rule(&typed).is_empty());
}

#[test]
fn conversion_collects_unrepresentable_inputs_without_moving_validation_here() {
    let chunks = vec![Arc::new(Int64Array::from(vec![1])) as ArrayRef];
    let check = Plan::all([Plan::equal_to(
        Column::Chunks(chunks),
        Operand::Scalar(scalar_i64(1)),
    )]);
    let rule = Rule::record_data(check, "bad", crate::rule::ir::Sensitivity::Record)
        .with_operations(vec![
            RuleOperation::extract_metadata("$metadata", "bogus"),
            RuleOperation::study_domains("$domains").with_domain("AE"),
        ])
        .with_scope(Scope::default().with_use_cases(vec!["BOGUS".to_string()]));

    let diagnostics = rule.typed_rule().unwrap_err();
    let rendered: Vec<_> = diagnostics
        .iter()
        .map(|diagnostic| (diagnostic.path.as_str(), diagnostic.message.as_str()))
        .collect();
    assert!(
        rendered
            .iter()
            .any(|(path, message)| *path == "Check" && message.contains("Arrow chunks")),
        "missing chunk diagnostic: {rendered:?}"
    );
    assert!(
        rendered
            .iter()
            .any(|(path, _)| *path == "Operations[0].name"),
        "missing metadata attribute diagnostic: {rendered:?}"
    );
    assert!(
        rendered
            .iter()
            .any(|(path, _)| *path == "Operations[1].domain"),
        "missing source-input diagnostic: {rendered:?}"
    );
    assert!(
        rendered.iter().any(|(path, _)| *path == "Scope.Use Case"),
        "missing use-case diagnostic: {rendered:?}"
    );
    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| diagnostic.code == "invalid_definition")
    );
}

#[test]
fn missing_constructors_map_to_their_match_and_operation_modes() {
    let check = Plan::all([Plan::equal_to(
        Column::Name("$custom".to_string()),
        Operand::Scalar(Scalar::new(
            Arc::new(BooleanArray::from(vec![true])) as ArrayRef
        )),
    )]);
    let rule = Rule::record_data(
        check,
        "custom domain",
        crate::rule::ir::Sensitivity::Dataset,
    )
    .with_operations(vec![RuleOperation::domain_is_custom("$custom")])
    .with_basic_match(BasicMatch::relrec(Some("PC".to_string())));

    let typed = rule.typed_rule().unwrap();
    assert!(matches!(
        typed.operations[0].kind,
        OperationKind::DomainIsCustom
    ));
    assert!(matches!(
        typed.matches[0].mode,
        MatchMode::Relrec {
            wildcard: Some(ref wildcard)
        } if wildcard == "PC"
    ));
    assert!(validate_typed_rule(&typed).is_empty());

    let rule = rule.with_basic_match(BasicMatch::supplemental("SUPPAA"));
    let typed = rule.typed_rule().unwrap();
    assert!(matches!(typed.matches[0].mode, MatchMode::Supplemental));
    assert_eq!(typed.matches[0].name, "SUPPAA");
    assert_eq!(typed.matches[0].keys.len(), 1);
    assert_eq!(typed.matches[0].keys[0].left, "USUBJID");
}

#[test]
fn dataset_contents_constructor_maps_to_the_metadata_rule_kind() {
    let check = Plan::all([Plan::not_exists("--TERM")]);
    let rule = Rule::dataset_contents_against_define(
        check,
        "term is missing",
        crate::rule::ir::Sensitivity::Dataset,
    );
    let typed = convert(&rule).unwrap();
    assert!(matches!(
        typed.rule_type,
        RuleTypeKind::Metadata(crate::reference::metadata::MetadataRuleKind::DatasetContentsDefine)
    ));
    // Dataset-form operations are now optional: this fixed
    // metadata scan needs no operation when the check reads only
    // projection columns.
    let diagnostics = validate_typed_rule(&typed);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let typed =
        convert(&rule.with_operations(vec![RuleOperation::domain_is_custom("$custom")])).unwrap();
    let diagnostics = validate_typed_rule(&typed);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn code_built_variable_is_null_filter_is_one_validation_diagnostic() {
    let rule = Rule::record_data(
        Plan::all([Plan::exists("A")]),
        "m",
        crate::rule::ir::Sensitivity::Record,
    )
    .with_operations(vec![
        RuleOperation::variable_is_null("$null", "A")
            .with_filter(vec![("A".to_string(), "x".to_string())]),
    ]);
    let diagnostics = rule
        .typed_rule()
        .expect_err("the unsupported filter must fail validation");
    let matching: Vec<_> = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.path == "Operations[0].filter")
        .collect();
    assert_eq!(matching.len(), 1, "{diagnostics:?}");
    assert_eq!(matching[0].code, "invalid_definition");
    assert_eq!(
        matching[0].message,
        "variable_is_null has no row filter input"
    );
}

#[test]
fn grouped_record_count_converts_and_empty_group_is_invalid() {
    let rule = |group: Option<Vec<String>>| {
        Rule::record_data(
            Plan::equal_to(
                Column::Name("$count".to_string()),
                Operand::Scalar(scalar_i64(2)),
            ),
            "grouped",
            crate::rule::ir::Sensitivity::Record,
        )
        .with_operations(vec![RuleOperation::record_count("$count", None, group)])
    };

    let typed = convert(&rule(Some(vec!["USUBJID".to_string()]))).unwrap();
    match &typed.operations[0].kind {
        OperationKind::Count { name, source } => {
            assert_eq!(name, &None);
            assert_eq!(source.group, vec!["USUBJID".to_string()]);
        }
        other => panic!("unexpected operation kind: {other:?}"),
    }

    let diagnostics = convert(&rule(Some(Vec::new()))).unwrap_err();
    assert_eq!(diagnostics[0].code, "invalid_definition");
    assert_eq!(diagnostics[0].path, "Operations[0].group");
}

#[test]
fn scalar_literals_normalize_and_typed_nulls_escape() {
    assert!(matches!(
        convert_scalar(&scalar_text("abc")),
        ComparisonOperand::Text(ref text) if text == "abc"
    ));
    assert!(matches!(
        convert_scalar(&scalar_i64(7)),
        ComparisonOperand::Integer(7)
    ));
    assert!(matches!(
        convert_scalar(&Scalar::new(
            Arc::new(Float64Array::from(vec![1.5])) as ArrayRef
        )),
        ComparisonOperand::Float(value) if value == 1.5
    ));
    assert!(matches!(
        convert_scalar(&Scalar::new(
            Arc::new(BooleanArray::from(vec![true])) as ArrayRef
        )),
        ComparisonOperand::Boolean(true)
    ));
    assert!(matches!(
        convert_scalar(&Scalar::new(
            Arc::new(Int64Array::from(vec![None::<i64>])) as ArrayRef
        )),
        ComparisonOperand::EscapedScalar(_)
    ));
}
