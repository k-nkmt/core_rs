//! Conversion from the code-built [`Rule`] surface to the shared
//! typed rule IR.
//!
//! The adapter is deliberately thin: it preserves the authored
//! operations, symbolic `$id` references, scope, match declaration,
//! and check leaves in [`TypedRule`], rejecting only shapes the IR
//! cannot represent without changing meaning (for example Arrow-chunk
//! comparison columns or an operator input the operator has no typed
//! field for). Reference definedness, dependency cycles, and grain/type
//! fitness are the shared validator's responsibility, not duplicated
//! here.

use super::{
    BasicMatch, BasicMatchMode, ClassSelector, OperationKind as CodeOperationKind, Rule, RuleCheck,
    RuleOperation, Scope,
};
use crate::check::domain_presence::{DomainCondition, DomainNode};
use crate::check::membership::MembershipList;
use crate::check::plan::{Column, Operand, Plan, PlanNode};
use crate::core::name::{NameForm, name_form};
use crate::core::scope::{ScopeSpec, Selector};
use crate::rule::ir::{
    ComparisonLeaf, ComparisonOperand, DefineAttribute, DefinitionDiagnostic, ExtractAttribute,
    MatchMode, MaxTarget, MembershipValues, NameRef, OperationKind, TableSource, TypedCheck,
    TypedMatch, TypedOperation, TypedRule,
};
use arrow_array::{
    ArrayRef, BooleanArray, Datum, Float64Array, Int64Array, LargeStringArray, Scalar, StringArray,
};
use arrow_schema::DataType;
use std::collections::HashMap;

/// Converts `rule` to the shared typed IR. `Err` collects the
/// conversion-level definition diagnostics; a successfully converted
/// rule still has to pass `validate_typed_rule`.
pub(crate) fn convert(rule: &Rule) -> Result<TypedRule, Vec<DefinitionDiagnostic>> {
    let mut diagnostics = Vec::new();
    let operations: Vec<_> = rule
        .operations
        .iter()
        .enumerate()
        .filter_map(|(index, operation)| convert_operation(index, operation, &mut diagnostics))
        .collect();
    let check = match &rule.check {
        RuleCheck::Record(plan) => convert_plan_root(plan, &mut diagnostics),
        RuleCheck::DomainPresence(condition) => convert_domain_root(condition, &mut diagnostics),
    };
    let matches = rule
        .basic_match
        .as_ref()
        .map(convert_match)
        .into_iter()
        .collect();
    let scope = convert_scope(&rule.scope, &mut diagnostics);
    let rule_type = rule.rule_type;

    if !diagnostics.is_empty() {
        return Err(diagnostics);
    }
    let Some(check) = check else {
        return Err(vec![DefinitionDiagnostic::invalid(
            "Check",
            "the check tree could not be represented in the typed rule IR",
        )]);
    };
    let row_list_ids: std::collections::HashSet<&str> = operations
        .iter()
        .filter_map(|operation| {
            matches!(operation.kind, OperationKind::RowList(_)).then_some(operation.id.as_str())
        })
        .collect();
    let positional_list_ids = operations
        .iter()
        .filter_map(|operation| {
            matches!(operation.kind, OperationKind::SplitBy { .. }).then_some(operation.id.as_str())
        })
        .collect::<std::collections::HashSet<_>>();
    let check =
        crate::rule::ir::specialize_row_list_leaves(&check, &row_list_ids, &positional_list_ids);
    Ok(TypedRule {
        id: rule.id.clone(),
        message: rule.message.clone(),
        rule_type,
        sensitivity: rule.sensitivity,
        scope,
        operations,
        check,
        matches,
        output_variables: rule.output_variables.clone(),
        grouping: rule.grouping.clone(),
        metadata: crate::rule::RuleMetadata::default(),
    })
}

fn invalid(path: impl Into<String>, message: impl Into<String>) -> DefinitionDiagnostic {
    DefinitionDiagnostic::invalid(path, message)
}

fn invalid_name_reference(name: &str) -> bool {
    name.starts_with('$') && name_form(name) != NameForm::Dollar
}

fn convert_scope(scope: &Scope, diagnostics: &mut Vec<DefinitionDiagnostic>) -> ScopeSpec {
    fn selector(names: &[String], include: bool) -> Selector {
        if names.len() == 1 && names[0] == "ALL" {
            return if include {
                Selector::Any
            } else {
                Selector::Never
            };
        }
        if include {
            Selector::Include(names.to_vec())
        } else {
            Selector::Exclude(names.to_vec())
        }
    }
    let classes = match &scope.classes {
        None => Selector::Any,
        Some(ClassSelector::Include(names)) => selector(names, true),
        Some(ClassSelector::Exclude(names)) => selector(names, false),
    };
    let use_cases =
        scope.use_cases.as_ref().map(|names| {
            match crate::rule::yaml::parse_use_cases(
                names.iter().map(String::as_str),
                "Scope.Use Case",
                None,
            ) {
                Ok(cases) => cases,
                Err(reject) => {
                    diagnostics.push(invalid("Scope.Use Case", reject.message));
                    Vec::new()
                }
            }
        });
    ScopeSpec {
        classes,
        domains_include: scope
            .domains_include
            .as_ref()
            .map(|names| selector(names, true)),
        domains_exclude: scope
            .domains_exclude
            .as_ref()
            .map(|names| selector(names, false)),
        use_cases,
        include_split_datasets: scope.include_split_datasets,
        subclasses_include: scope
            .subclasses_include
            .as_ref()
            .map(|names| selector(names, true)),
        subclasses_exclude: scope
            .subclasses_exclude
            .as_ref()
            .map(|names| selector(names, false)),
        data_structures_include: scope
            .data_structures_include
            .as_ref()
            .map(|names| selector(names, true)),
        data_structures_exclude: scope
            .data_structures_exclude
            .as_ref()
            .map(|names| selector(names, false)),
        datasets_include: scope
            .datasets_include
            .as_ref()
            .map(|names| selector(names, true)),
        datasets_exclude: scope
            .datasets_exclude
            .as_ref()
            .map(|names| selector(names, false)),
        dataset_or_domain_include: scope
            .dataset_or_domain_include
            .as_ref()
            .map(|names| selector(names, true)),
        dataset_or_domain_exclude: scope
            .dataset_or_domain_exclude
            .as_ref()
            .map(|names| selector(names, false)),
        dataset_or_domain_include_split_datasets: None,
    }
}

fn convert_match(basic: &BasicMatch) -> TypedMatch {
    TypedMatch {
        name: basic.name.clone(),
        keys: basic
            .keys
            .iter()
            .map(|(left, right)| crate::matching::KeyPair {
                left: left.clone(),
                right: right.clone(),
            })
            .collect(),
        join: basic.join,
        mode: match &basic.mode {
            BasicMatchMode::Basic => MatchMode::Basic,
            BasicMatchMode::Supplemental => MatchMode::Supplemental,
            BasicMatchMode::Relrec { wildcard } => MatchMode::Relrec {
                wildcard: wildcard.clone(),
            },
            BasicMatchMode::Child { names } => MatchMode::Child {
                names: names.clone(),
            },
        },
        path: "Match Datasets[0]".to_string(),
    }
}

fn source(operation: &RuleOperation, group: Vec<String>) -> TableSource {
    TableSource {
        domain: operation.domain.clone(),
        filter: operation.filter.clone(),
        group,
    }
}

fn reject_source_inputs(
    operation: &RuleOperation,
    path: &str,
    diagnostics: &mut Vec<DefinitionDiagnostic>,
) {
    if operation.domain.is_some() {
        diagnostics.push(invalid(
            format!("{path}.domain"),
            "this operation has no dataset source input",
        ));
    }
    if !operation.filter.is_empty() {
        diagnostics.push(invalid(
            format!("{path}.filter"),
            "this operation has no row filter input",
        ));
    }
}

fn nonempty_group(
    group: &Option<Vec<String>>,
    path: &str,
    diagnostics: &mut Vec<DefinitionDiagnostic>,
) -> Vec<String> {
    let Some(group) = group else {
        return Vec::new();
    };
    if group.is_empty() {
        diagnostics.push(invalid(
            format!("{path}.group"),
            "group must be a non-empty sequence",
        ));
    }
    group.clone()
}

fn convert_operation(
    index: usize,
    operation: &RuleOperation,
    diagnostics: &mut Vec<DefinitionDiagnostic>,
) -> Option<TypedOperation> {
    let path = format!("Operations[{index}]");
    let kind = match &operation.kind {
        CodeOperationKind::RecordCount { name, group } => OperationKind::Count {
            name: name.clone(),
            source: source(operation, nonempty_group(group, &path, diagnostics)),
        },
        CodeOperationKind::Distinct { name, group } => OperationKind::Distinct {
            name: name.clone(),
            source: source(operation, nonempty_group(group, &path, diagnostics)),
        },
        CodeOperationKind::VariableIsNull { name } => OperationKind::VariableIsNull {
            name: name.clone(),
            source: source(operation, Vec::new()),
        },
        CodeOperationKind::Min { name, group } => OperationKind::Min {
            name: name.clone(),
            source: source(operation, nonempty_group(group, &path, diagnostics)),
        },
        CodeOperationKind::Mean { name } => OperationKind::Mean {
            name: name.clone(),
            source: source(operation, Vec::new()),
        },
        CodeOperationKind::MinDate { name, group } => OperationKind::MinDate {
            name: name.clone(),
            source: source(operation, nonempty_group(group, &path, diagnostics)),
        },
        CodeOperationKind::MaxDate { name, group } => OperationKind::MaxDate {
            name: name.clone(),
            source: source(operation, nonempty_group(group, &path, diagnostics)),
        },
        CodeOperationKind::Max { name, group } => {
            if name_form(name) == NameForm::Dollar {
                if group.is_some() {
                    diagnostics.push(invalid(
                        format!("{path}.group"),
                        "a previous-count max has no grouping input",
                    ));
                }
                reject_source_inputs(operation, &path, diagnostics);
                OperationKind::Max(MaxTarget::GroupedCount {
                    count_id: name.clone(),
                })
            } else {
                OperationKind::Max(MaxTarget::Column {
                    name: name.clone(),
                    source: source(operation, nonempty_group(group, &path, diagnostics)),
                })
            }
        }
        CodeOperationKind::Dy { name } => {
            reject_source_inputs(operation, &path, diagnostics);
            OperationKind::Dy { name: name.clone() }
        }
        CodeOperationKind::Minus {
            name,
            subtract,
            case_sensitive,
        } => {
            reject_source_inputs(operation, &path, diagnostics);
            OperationKind::Minus {
                name: name.clone(),
                subtract: subtract.clone(),
                case_sensitive: *case_sensitive,
            }
        }
        CodeOperationKind::Intersect {
            name,
            subtract,
            case_sensitive,
        } => {
            reject_source_inputs(operation, &path, diagnostics);
            OperationKind::Intersect {
                name: name.clone(),
                subtract: subtract.clone(),
                case_sensitive: *case_sensitive,
            }
        }
        CodeOperationKind::StudyDomains => {
            reject_source_inputs(operation, &path, diagnostics);
            OperationKind::StudyDomains
        }
        CodeOperationKind::ColumnOrder => {
            reject_source_inputs(operation, &path, diagnostics);
            OperationKind::ColumnOrder
        }
        CodeOperationKind::Countries { codelist } => {
            reject_source_inputs(operation, &path, diagnostics);
            OperationKind::Countries {
                codelist: codelist.clone(),
            }
        }
        CodeOperationKind::DatasetNames => {
            reject_source_inputs(operation, &path, diagnostics);
            OperationKind::DatasetNames
        }
        CodeOperationKind::ExtractMetadata { name } => {
            reject_source_inputs(operation, &path, diagnostics);
            let Some(attribute) = ExtractAttribute::from_key(name) else {
                diagnostics.push(invalid(
                    format!("{path}.name"),
                    format!("metadata attribute {name:?} is not defined"),
                ));
                return None;
            };
            OperationKind::ExtractMetadata { attribute }
        }
        CodeOperationKind::DefineVariableMetadata {
            name,
            attribute_name,
        } => {
            reject_source_inputs(operation, &path, diagnostics);
            let Some(attribute) = DefineAttribute::from_key(attribute_name) else {
                diagnostics.push(invalid(
                    format!("{path}.attribute_name"),
                    format!("Define variable attribute {attribute_name:?} is not defined"),
                ));
                return None;
            };
            OperationKind::DefineVariableMetadata {
                name: name.clone(),
                attribute,
            }
        }
        CodeOperationKind::ExternalDictionaryVersion {
            dictionary_type,
            from_define,
        } => {
            reject_source_inputs(operation, &path, diagnostics);
            OperationKind::ExternalDictionaryVersion {
                dictionary_type: *dictionary_type,
                from_define: *from_define,
            }
        }
        CodeOperationKind::VariableExists { name } => {
            if !operation.filter.is_empty() {
                diagnostics.push(invalid(
                    format!("{path}.filter"),
                    "variable_exists has no row filter input",
                ));
            }
            OperationKind::VariableExists {
                name: name.clone(),
                domain: operation.domain.clone(),
            }
        }
        CodeOperationKind::VariableCount { name } => {
            reject_source_inputs(operation, &path, diagnostics);
            OperationKind::VariableCount { name: name.clone() }
        }
        CodeOperationKind::DomainIsCustom => {
            reject_source_inputs(operation, &path, diagnostics);
            OperationKind::DomainIsCustom
        }
        CodeOperationKind::RelatedDomainIsCustom => {
            reject_source_inputs(operation, &path, diagnostics);
            OperationKind::RelatedDomainIsCustom
        }
        CodeOperationKind::DomainLabel => {
            reject_source_inputs(operation, &path, diagnostics);
            OperationKind::DomainLabel
        }
        CodeOperationKind::LibraryList(query) => {
            reject_source_inputs(operation, &path, diagnostics);
            OperationKind::LibraryList(query.clone())
        }
        CodeOperationKind::RowList(query) => {
            reject_source_inputs(operation, &path, diagnostics);
            if let crate::operations::RowListKind::LibraryLabel { attribute } = &query.kind
                && !matches!(attribute.as_str(), "role" | "name")
            {
                diagnostics.push(invalid(
                    format!("{path}.attribute_name"),
                    format!(
                        "unsupported attribute_name {attribute:?} — expected \"role\" or \"name\""
                    ),
                ));
            }
            OperationKind::RowList(query.clone())
        }
        CodeOperationKind::VariableLength(measure) => {
            reject_source_inputs(operation, &path, diagnostics);
            OperationKind::VariableLength(*measure)
        }
        CodeOperationKind::ProjectedValueLengthMax => {
            reject_source_inputs(operation, &path, diagnostics);
            OperationKind::ProjectedValueLengthMax
        }
        CodeOperationKind::DefineExtensibleCodelists { codelists } => {
            reject_source_inputs(operation, &path, diagnostics);
            OperationKind::DefineExtensibleCodelists {
                codelists: codelists.clone(),
            }
        }
        CodeOperationKind::DefineExtendedTermsInCt { case_sensitive } => {
            reject_source_inputs(operation, &path, diagnostics);
            OperationKind::DefineExtendedTermsInCt {
                case_sensitive: *case_sensitive,
            }
        }
        CodeOperationKind::ValidDefineExternalDictionaryVersion { dictionary_type } => {
            reject_source_inputs(operation, &path, diagnostics);
            OperationKind::ValidDefineExternalDictionaryVersion {
                dictionary_type: *dictionary_type,
            }
        }
        CodeOperationKind::CtList(query) => {
            reject_source_inputs(operation, &path, diagnostics);
            OperationKind::CtList(query.clone())
        }
        CodeOperationKind::CodelistTerms {
            codelists,
            level,
            returntype,
            package,
        } => {
            reject_source_inputs(operation, &path, diagnostics);
            OperationKind::CodelistTerms {
                codelists: codelists.clone(),
                level: *level,
                returntype: *returntype,
                package: package.clone(),
            }
        }
        CodeOperationKind::CodelistExtensible { codelist, package } => {
            reject_source_inputs(operation, &path, diagnostics);
            OperationKind::CodelistExtensible {
                codelist: codelist.clone(),
                package: package.clone(),
            }
        }
        CodeOperationKind::Map { entries } => {
            reject_source_inputs(operation, &path, diagnostics);
            OperationKind::Map {
                entries: entries.clone(),
            }
        }
        CodeOperationKind::SplitBy { name, delimiter } => {
            reject_source_inputs(operation, &path, diagnostics);
            OperationKind::SplitBy {
                name: name.clone(),
                delimiter: delimiter.clone(),
            }
        }
        CodeOperationKind::ValidExternalDictionaryCode {
            name,
            dictionary_type,
            term_type,
            case_sensitive,
        }
        | CodeOperationKind::ValidExternalDictionaryValue {
            name,
            dictionary_type,
            term_type,
            case_sensitive,
        } => {
            reject_source_inputs(operation, &path, diagnostics);
            let fields = crate::rule::ir::DictionaryLookupFields {
                name: name.clone(),
                dictionary_type: *dictionary_type,
                term_type: term_type.clone(),
                case_sensitive: *case_sensitive,
            };
            if matches!(
                &operation.kind,
                CodeOperationKind::ValidExternalDictionaryCode { .. }
            ) {
                OperationKind::ValidExternalDictionaryCode(fields)
            } else {
                OperationKind::ValidExternalDictionaryValue(fields)
            }
        }
    };
    Some(TypedOperation {
        id: operation.id.clone(),
        kind,
        path,
    })
}

fn convert_plan_root(
    plan: &Plan,
    diagnostics: &mut Vec<DefinitionDiagnostic>,
) -> Option<TypedCheck> {
    if let Err(error) = plan.validate_depth() {
        diagnostics.push(invalid("Check", error.to_string()));
        return None;
    }
    let mut memo = HashMap::new();
    convert_plan(plan, &mut memo, diagnostics)
}

fn convert_plan(
    plan: &Plan,
    memo: &mut HashMap<*const PlanNode, Option<TypedCheck>>,
    diagnostics: &mut Vec<DefinitionDiagnostic>,
) -> Option<TypedCheck> {
    if let Some(converted) = memo.get(&plan.id()) {
        return converted.clone();
    }
    let converted = match plan.node() {
        PlanNode::Boolean(boolean) => {
            let children: Option<Vec<_>> = boolean
                .children()
                .iter()
                .map(|child| convert_plan(child, memo, diagnostics))
                .collect();
            children.map(|children| match boolean.kind() {
                crate::check::boolean::BooleanKind::All => {
                    TypedCheck::All(std::sync::Arc::new(children))
                }
                crate::check::boolean::BooleanKind::Any => {
                    TypedCheck::Any(std::sync::Arc::new(children))
                }
                crate::check::boolean::BooleanKind::Not => TypedCheck::Not(std::sync::Arc::new(
                    children
                        .into_iter()
                        .next()
                        .expect("a not node holds one child"),
                )),
            })
        }
        PlanNode::Comparison(comparison) => {
            convert_comparison(comparison, diagnostics).map(TypedCheck::Comparison)
        }
        PlanNode::Presence(presence) => {
            let name = convert_name(presence.name(), "Check", diagnostics)?;
            Some(TypedCheck::Presence {
                name,
                operator: presence.operator(),
            })
        }
        PlanNode::Membership(membership) => {
            let name = convert_name(membership.name(), "Check", diagnostics)?;
            let values = if membership.is_computed() {
                MembershipValues::Computed(membership.list().clone())
            } else {
                match membership.list() {
                    MembershipList::Text(list) => MembershipValues::Fixed(list.values().to_vec()),
                    MembershipList::Numeric(_) => {
                        diagnostics.push(invalid(
                            "Check",
                            "a numeric membership leaf is always computed",
                        ));
                        return None;
                    }
                }
            };
            Some(TypedCheck::Membership {
                name,
                values,
                mode: membership.mode(),
                literal: false,
            })
        }
        PlanNode::OperationSet(set) => {
            if invalid_name_reference(&set.id) {
                diagnostics.push(invalid(
                    "Check",
                    format!(
                        "operation id {:?} must match $[A-Za-z_][A-Za-z0-9_]*",
                        set.id
                    ),
                ));
                return None;
            }
            let name = if set.literal {
                NameRef::Column(set.name.clone())
            } else {
                convert_name(&set.name, "Check", diagnostics)?
            };
            Some(TypedCheck::Membership {
                name,
                values: MembershipValues::Operation(set.id.clone()),
                mode: set.mode,
                literal: set.literal,
            })
        }
        PlanNode::Regex(regex) => Some(TypedCheck::Regex {
            name: convert_name(regex.name(), "Check", diagnostics)?,
            pattern: regex.pattern().clone(),
            target: regex.target(),
            fails_on_match: regex.fails_on_match(),
        }),
        PlanNode::StringCheck(check) => {
            convert_string_check(check, diagnostics).map(TypedCheck::StringCheck)
        }
        PlanNode::Date(check) => Some(TypedCheck::Date(check.clone())),
        PlanNode::TableCheck(check) => Some(TypedCheck::TableCheck(check.clone())),
        PlanNode::Enumerated(check) => Some(TypedCheck::Enumerated {
            name: check.name().to_string(),
            predicate: check.predicate().clone(),
        }),
        PlanNode::DictionaryCheck(check) => Some(TypedCheck::DictionaryCheck(check.clone())),
        PlanNode::MeddraVersion(check) => Some(TypedCheck::MeddraVersion(check.clone())),
        PlanNode::UserOutcome(name) => {
            if name.is_empty() || name.starts_with('$') || name.contains('.') {
                diagnostics.push(invalid(
                    "Check",
                    format!(
                        "user outcome column {name:?} must be an unqualified column name, not an operation reference or qualified column"
                    ),
                ));
                None
            } else {
                Some(TypedCheck::UserOutcome { name: name.clone() })
            }
        }
        PlanNode::OutcomeColumn(_) | PlanNode::ConstantOutcome(_) => {
            diagnostics.push(invalid(
                "Check",
                "a precomputed outcome is a bound evaluation node, not a rule-language leaf",
            ));
            None
        }
    };
    memo.insert(plan.id(), converted.clone());
    converted
}

fn convert_string_check(
    check: &crate::check::string_checks::StringCheck,
    diagnostics: &mut Vec<DefinitionDiagnostic>,
) -> Option<crate::check::string_checks::StringCheck> {
    let mut check = check.clone();
    if check.name().starts_with('$') && invalid_name_reference(check.name()) {
        diagnostics.push(invalid(
            "Check",
            format!(
                "operation id {:?} must match $[A-Za-z_][A-Za-z0-9_]*",
                check.name()
            ),
        ));
        return None;
    }
    if let Some(id) = check.promote_column_operation_ref()
        && invalid_name_reference(&id)
    {
        diagnostics.push(invalid(
            "Check",
            format!("operation id {id:?} must match $[A-Za-z_][A-Za-z0-9_]*"),
        ));
        return None;
    }
    Some(check)
}

fn convert_name(
    name: &str,
    path: &str,
    diagnostics: &mut Vec<DefinitionDiagnostic>,
) -> Option<NameRef> {
    if invalid_name_reference(name) {
        diagnostics.push(invalid(
            path,
            format!("operation id {name:?} must match $[A-Za-z_][A-Za-z0-9_]*"),
        ));
        return None;
    }
    Some(NameRef::classify(name))
}

fn convert_column(column: &Column, diagnostics: &mut Vec<DefinitionDiagnostic>) -> Option<NameRef> {
    match column {
        Column::Name(name) => convert_name(name, "Check", diagnostics),
        Column::Chunks(_) => {
            diagnostics.push(invalid(
                "Check",
                "a rule-language comparison names columns; standalone Arrow chunks cannot be represented",
            ));
            None
        }
    }
}

fn convert_comparison(
    comparison: &crate::check::comparison::Comparison,
    diagnostics: &mut Vec<DefinitionDiagnostic>,
) -> Option<ComparisonLeaf> {
    let name = convert_column(comparison.left(), diagnostics)?;
    let operand = match comparison.right() {
        Operand::Column(column) => {
            let name = convert_column(column, diagnostics)?;
            match name {
                NameRef::Column(name) => ComparisonOperand::Column(name),
                NameRef::Operation(id) => ComparisonOperand::Operation(id),
            }
        }
        Operand::Scalar(scalar) => convert_scalar(scalar),
    };
    Some(ComparisonLeaf {
        operator: comparison.operator(),
        name,
        operand,
        conversion: comparison.conversion(),
    })
}

fn convert_scalar(scalar: &Scalar<ArrayRef>) -> ComparisonOperand {
    let (array, _) = scalar.get();
    if array.is_null(0) {
        return ComparisonOperand::EscapedScalar(scalar.clone());
    }
    match array.data_type() {
        DataType::Utf8 => array
            .as_any()
            .downcast_ref::<StringArray>()
            .map(|values| ComparisonOperand::Text(values.value(0).to_string()))
            .unwrap_or_else(|| ComparisonOperand::EscapedScalar(scalar.clone())),
        DataType::LargeUtf8 => array
            .as_any()
            .downcast_ref::<LargeStringArray>()
            .map(|values| ComparisonOperand::Text(values.value(0).to_string()))
            .unwrap_or_else(|| ComparisonOperand::EscapedScalar(scalar.clone())),
        DataType::Int64 => array
            .as_any()
            .downcast_ref::<Int64Array>()
            .map(|values| ComparisonOperand::Integer(values.value(0)))
            .unwrap_or_else(|| ComparisonOperand::EscapedScalar(scalar.clone())),
        DataType::Float64 => array
            .as_any()
            .downcast_ref::<Float64Array>()
            .map(|values| ComparisonOperand::Float(values.value(0)))
            .unwrap_or_else(|| ComparisonOperand::EscapedScalar(scalar.clone())),
        DataType::Boolean => array
            .as_any()
            .downcast_ref::<BooleanArray>()
            .map(|values| ComparisonOperand::Boolean(values.value(0)))
            .unwrap_or_else(|| ComparisonOperand::EscapedScalar(scalar.clone())),
        _ => ComparisonOperand::EscapedScalar(scalar.clone()),
    }
}

fn convert_domain_root(
    condition: &DomainCondition,
    diagnostics: &mut Vec<DefinitionDiagnostic>,
) -> Option<TypedCheck> {
    // Conversion is recursive below, so first bound the Boolean depth
    // iteratively; the shared validator applies the same limit as a
    // definition diagnostic after conversion.
    let mut deepest = HashMap::new();
    let mut worklist = vec![(condition.clone(), 0usize)];
    while let Some((node, ancestors)) = worklist.pop() {
        if deepest
            .get(&node.id())
            .is_some_and(|seen| *seen >= ancestors)
        {
            continue;
        }
        deepest.insert(node.id(), ancestors);
        let depth = ancestors + 1;
        if depth > crate::rule::ir::MAX_CHECK_DEPTH
            && matches!(
                node.node(),
                DomainNode::All(_) | DomainNode::Any(_) | DomainNode::Not(_)
            )
        {
            diagnostics.push(invalid(
                "Check",
                format!(
                    "the check tree exceeds the maximum Boolean depth of {}",
                    crate::rule::ir::MAX_CHECK_DEPTH
                ),
            ));
            return None;
        }
        match node.node() {
            DomainNode::All(children) | DomainNode::Any(children) => {
                worklist.extend(children.iter().map(|child| (child.clone(), depth)));
            }
            DomainNode::Not(child) => worklist.push((child.clone(), depth)),
            DomainNode::Exists(_)
            | DomainNode::NotExists(_)
            | DomainNode::OperationEquals { .. } => {}
        }
    }
    let mut memo = HashMap::new();
    convert_domain(condition, &mut memo)
}

fn convert_domain(
    condition: &DomainCondition,
    memo: &mut HashMap<*const DomainNode, TypedCheck>,
) -> Option<TypedCheck> {
    if let Some(converted) = memo.get(&condition.id()) {
        return Some(converted.clone());
    }
    let converted = match condition.node() {
        DomainNode::All(children) => TypedCheck::All(
            (children
                .iter()
                .filter_map(|child| convert_domain(child, memo))
                .collect::<Vec<_>>())
            .into(),
        ),
        DomainNode::Any(children) => TypedCheck::Any(
            (children
                .iter()
                .filter_map(|child| convert_domain(child, memo))
                .collect::<Vec<_>>())
            .into(),
        ),
        DomainNode::Not(child) => {
            TypedCheck::Not(std::sync::Arc::new(convert_domain(child, memo)?))
        }
        DomainNode::Exists(domain) => TypedCheck::Presence {
            name: NameRef::Column(domain.clone()),
            operator: crate::check::presence::PresenceOperator::Exists,
        },
        DomainNode::NotExists(domain) => TypedCheck::Presence {
            name: NameRef::Column(domain.clone()),
            operator: crate::check::presence::PresenceOperator::NotExists,
        },
        DomainNode::OperationEquals { id, value } => TypedCheck::Comparison(ComparisonLeaf {
            operator: crate::check::comparison::Operator::EqualTo,
            name: NameRef::Operation(id.clone()),
            operand: ComparisonOperand::Boolean(*value),
            conversion: None,
        }),
    };
    memo.insert(condition.id(), converted.clone());
    Some(converted)
}

#[cfg(test)]
#[path = "typed_tests.rs"]
mod tests;
