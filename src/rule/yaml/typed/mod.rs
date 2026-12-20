//! YAML decoding directly into the shared typed rule IR.
//!
//! YAML syntax and source positions are resolved here. The shared typed
//! validator checks the resulting definition before any input is loaded.

use super::{
    AdjacentKind, Decoder, KNOWN_OPERATION_KEYS, Node, Reject, ScalarKind, adjacent_operator,
    affix_membership_operator, bool_value, classify_plain, comparison_operator,
    date_comparison_operator, date_validity_operator, enumerated_operator, membership_operator,
    parse_document, parse_yaml_int, presence_operator, regex_operator, string_operator,
    string_value, table_operator, table_set_operator,
};
use crate::check::adjacent_rows::AdjacentRows;
use crate::check::comparison::{EqualityConversion, Operator};
use crate::check::date::{DateCheck, DateComponent, ParsedDate, ParsedDateOperand};
use crate::check::enumerated_columns::EnumeratedPredicate;
use crate::check::membership::{Affix, CaseFold, MembershipMode, SortedList};
use crate::check::order_checks::{OrderCheck, OrderMode, SortKey};
use crate::check::regex::{Pattern, PatternError, Target};
use crate::check::string_checks::{
    LengthOperand, StringCheck, StringOperand, StringPredicate, SubstringCandidates,
};
use crate::check::table_checks::{
    TableCheck as ColumnsTableCheck, TableOperator, TableSetCheck, TableSetOperand, WholeTableCheck,
};
use crate::core::name::{NameForm, name_form};
use crate::core::scope::Selector;
use crate::matching::{JoinType, KeyPair};
use crate::operations::variable_lengths::LengthMeasure;
use crate::operations::{CtAttribute, CtCondition, CtListQuery, FixedCtVersion};
use crate::reference::external_dictionary::{
    ExternalDictionaryType, LookupOptions, MeddraVersionOperand, lookup_kind, validate_options,
};
use crate::reference::library::CtPackageId;
use crate::reference::metadata::MetadataRuleKind;
use crate::rule::ir::MAX_CHECK_DEPTH;
use crate::rule::ir::{
    ComparisonLeaf, ComparisonOperand, DefineAttribute, DefinitionDiagnostic, ExtractAttribute,
    Grain, MatchMode, MaxTarget, MembershipValues, MetadataCollectionLeaf, NameRef, OperationKind,
    RuleTypeKind, Sensitivity, TableSource, TypedCheck, TypedMatch, TypedOperation, TypedRule,
    ValueType,
};
use std::sync::Arc;

mod check;
mod matches;
mod operations;
mod scope;

use check::decode_check_typed;
use matches::decode_matches_typed;
use operations::{DecodedOperations, decode_operations_typed};
use scope::decode_scope_typed;

fn invalid(path: impl Into<String>, message: impl Into<String>) -> DefinitionDiagnostic {
    DefinitionDiagnostic::invalid(path, message)
}

/// One token of a logical definition path. Keys are YAML mapping keys
/// (spaces included); indices select sequence items.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PathToken {
    Key(String),
    Index(usize),
}

/// Parses the adapter's logical path notation — `Operations[0].id`,
/// `Check.all[1].not.equal_to.value`, or `Outcome.Output
/// Variables[0]`. Keys never contain `.` or `[` in the rule schema.
fn path_tokens(path: &str) -> Option<Vec<PathToken>> {
    let mut tokens = Vec::new();
    for segment in path.split('.') {
        if segment.is_empty() {
            return None;
        }
        let mut rest = segment;
        if let Some(open) = rest.find('[') {
            let key = &rest[..open];
            if key.is_empty() {
                return None;
            }
            tokens.push(PathToken::Key(key.to_string()));
            rest = &rest[open..];
        } else {
            tokens.push(PathToken::Key(rest.to_string()));
            continue;
        }
        while !rest.is_empty() {
            let close = rest.find(']')?;
            if !rest.starts_with('[') || close == 1 {
                return None;
            }
            let index = rest[1..close].parse::<usize>().ok()?;
            tokens.push(PathToken::Index(index));
            rest = &rest[close + 1..];
        }
    }
    Some(tokens)
}

/// Resolves a validator logical path to the YAML node's position.
/// Missing or malformed positions stay `None`; the logical path
/// remains the stable diagnostic identity.
pub(crate) fn position_at(root: &super::Node, path: &str) -> Option<(usize, usize)> {
    let mut node = root;
    for token in path_tokens(path)? {
        match token {
            PathToken::Key(key) => {
                let entries = node.as_mapping()?;
                node = entries
                    .iter()
                    .find(|(candidate, _)| candidate.text == key)
                    .map(|(_, value)| value)?;
            }
            PathToken::Index(index) => {
                node = node.as_sequence()?.get(index)?;
            }
        }
    }
    Some(node.position())
}

/// Attaches YAML positions to validator diagnostics in place.
pub(crate) fn attach_positions(root: &super::Node, diagnostics: &mut [DefinitionDiagnostic]) {
    for diagnostic in diagnostics {
        diagnostic.position = position_at(root, &diagnostic.path);
    }
}

/// A YAML document compiled to the shared typed IR. `diagnostics`
/// are definition-time semantic diagnostics from conversion and the
/// common validator; YAML syntax and required-shape failures remain
/// the `Err` result.
#[derive(Debug)]
pub(crate) struct TypedRuleLoad {
    /// The compiled unbound rule.
    pub(crate) rule: TypedRule,
    /// Semantic diagnostics, with YAML positions attached where the
    /// logical path resolves into the document.
    pub(crate) diagnostics: Vec<DefinitionDiagnostic>,
}

/// A typed-YAML rejection after document parsing, carrying the
/// `Core.Id` that had already validated before the failing shape.
/// Syntax failures and errors before `Core` validation carry no ID.
pub(crate) struct TypedRuleRejection {
    /// The validated `Core.Id`, when decoding reached it successfully.
    pub(crate) rule_id: Option<String>,
    /// The syntax or shape rejection.
    pub(crate) reason: Reject,
    /// Whether the rejection is a recognized construct outside the adopted subset.
    pub(crate) unsupported: bool,
    /// Rule metadata captured before the rejection — the source digest
    /// always, the definition digest whenever the root mapping parsed.
    pub(crate) metadata: crate::rule::RuleMetadata,
}

impl std::fmt::Debug for TypedRuleRejection {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TypedRuleRejection")
            .field("rule_id", &self.rule_id)
            .field("message", &self.reason.message)
            .field("path", &self.reason.path)
            .field("position", &self.reason.position)
            .field("unsupported", &self.unsupported)
            .finish()
    }
}

fn scalar_text(decoder: &Decoder, node: &Node, path: &str) -> Result<String, Reject> {
    Ok(string_value(decoder.scalar(node, path)?, path)?.to_string())
}

fn required_text(
    decoder: &Decoder,
    map: &[(super::ScalarNode, Node)],
    key: &str,
    path: &str,
) -> Result<String, Reject> {
    let key_path = format!("{path}.{key}");
    scalar_text(decoder, decoder.required(map, key, path)?, &key_path)
}

fn decode_rule_type_text(text: &str) -> Option<RuleTypeKind> {
    Some(match text {
        "Record Data" => RuleTypeKind::RecordData,
        "Domain Presence Check" => RuleTypeKind::DomainPresence,
        "STF Metadata Check" => RuleTypeKind::StfMetadata,
        "Dataset Metadata Check" => RuleTypeKind::Metadata(MetadataRuleKind::Dataset),
        "Variable Metadata Check" => RuleTypeKind::Metadata(MetadataRuleKind::Variable),
        "Variable Metadata Check against Define XML" => {
            RuleTypeKind::Metadata(MetadataRuleKind::VariableDefine)
        }
        "Variable Metadata Check against Library Metadata" => {
            RuleTypeKind::Metadata(MetadataRuleKind::VariableLibrary)
        }
        "Variable Metadata Check against Define XML and Library Metadata" => {
            RuleTypeKind::Metadata(MetadataRuleKind::VariableDefineLibrary)
        }
        "Define Item Metadata Check" => RuleTypeKind::Metadata(MetadataRuleKind::DefineItem),
        "Define Item Metadata Check against Library Metadata" => {
            RuleTypeKind::Metadata(MetadataRuleKind::DefineItemLibrary)
        }
        "Value Check against Define XML Variable" => {
            RuleTypeKind::Metadata(MetadataRuleKind::CellDefine)
        }
        "Value Check against Library Metadata" => {
            RuleTypeKind::Metadata(MetadataRuleKind::CellLibrary)
        }
        "Domain Presence Check against Define XML" => {
            RuleTypeKind::Metadata(MetadataRuleKind::DomainPresenceDefine)
        }
        "Dataset Contents Check against Define XML" => {
            RuleTypeKind::Metadata(MetadataRuleKind::DatasetContentsDefine)
        }
        "Value Check with Dataset Metadata" => {
            RuleTypeKind::Metadata(MetadataRuleKind::CellDatasetMetadata)
        }
        "Value Check with Variable Metadata" => {
            RuleTypeKind::Metadata(MetadataRuleKind::CellVariableMetadata)
        }
        "Value Check against Define XML VLM" => {
            RuleTypeKind::Metadata(MetadataRuleKind::CellDefineVlm)
        }
        "Global Value Check with Variable Metadata" => {
            RuleTypeKind::Metadata(MetadataRuleKind::GlobalVariableLength)
        }
        _ => return None,
    })
}

fn raw_string_sequence(decoder: &Decoder, node: &Node, path: &str) -> Result<Vec<String>, Reject> {
    let items = decoder.as_sequence(node, path)?;
    items
        .iter()
        .enumerate()
        .map(|(index, item)| scalar_text(decoder, item, &format!("{path}[{index}]")))
        .collect()
}

fn raw_filter(decoder: &Decoder, node: &Node, path: &str) -> Result<Vec<(String, String)>, Reject> {
    let entries = decoder.as_mapping(node, path)?;
    let mut filter = Vec::with_capacity(entries.len());
    for (key, value) in entries {
        let value_path = format!("{path}.{}", key.text);
        filter.push((key.text.clone(), scalar_text(decoder, value, &value_path)?));
    }
    Ok(filter)
}

fn decode_outcome_typed(decoder: &Decoder, node: &Node) -> Result<(String, Vec<String>), Reject> {
    let map = decoder.as_mapping(node, "Outcome")?;
    for (key, value) in map {
        if !matches!(key.text.as_str(), "Message" | "Output Variables") {
            return Err(Reject::at(
                &format!("Outcome.{}", key.text),
                format!("unknown Outcome key {:?}", key.text),
                value.position(),
            ));
        }
    }
    let message = required_text(decoder, map, "Message", "Outcome")?;
    let output_variables = match Decoder::entry(map, "Output Variables") {
        Some(node) => raw_string_sequence(decoder, node, "Outcome.Output Variables")?,
        None => Vec::new(),
    };
    Ok((message, output_variables))
}

/// Parses YAML into the typed IR using only document shape and scalar
/// typing at this layer. Reference definedness, dependency ordering,
/// type/granularity fitness, duplicate operation ids, and scope
/// consistency are diagnosed by [`validate_typed_rule`] afterward.
#[cfg(test)]
pub(crate) fn parse_typed_rule(yaml: &str) -> Result<TypedRuleLoad, TypedRuleRejection> {
    parse_typed_rule_with_format(yaml, super::RuleFormat::Cdisc)
}

/// Parses YAML in the explicitly selected rule grammar.
pub(crate) fn parse_typed_rule_with_format(
    yaml: &str,
    format: super::RuleFormat,
) -> Result<TypedRuleLoad, TypedRuleRejection> {
    let mut decoder = Decoder::default();
    decoder.metadata.source_sha256 = Some(crate::digest::sha256_hex(yaml.as_bytes()));
    let root = match parse_document(yaml) {
        Ok(root) => root,
        Err(reason) => {
            return Err(TypedRuleRejection {
                rule_id: None,
                reason,
                unsupported: false,
                metadata: decoder.metadata,
            });
        }
    };
    match decode_typed_root(&root, &mut decoder, format) {
        Ok(load) => match decoder.unsupported {
            Some(unsupported) => {
                let error = load
                    .diagnostics
                    .into_iter()
                    .find(|diagnostic| diagnostic.code == "invalid_definition");
                let (reason, unsupported) = match error {
                    Some(error) => (
                        Reject {
                            message: error.message,
                            path: Some(error.path),
                            position: error.position,
                        },
                        false,
                    ),
                    None => (unsupported, true),
                };
                Err(TypedRuleRejection {
                    rule_id: decoder.rule_id,
                    reason,
                    unsupported,
                    metadata: decoder.metadata,
                })
            }
            None => Ok(load),
        },
        Err(reason) => Err(TypedRuleRejection {
            rule_id: decoder.rule_id,
            reason,
            unsupported: false,
            metadata: decoder.metadata,
        }),
    }
}

fn decode_typed_root(
    root: &Node,
    decoder: &mut Decoder,
    format: super::RuleFormat,
) -> Result<TypedRuleLoad, Reject> {
    let map = decoder.as_mapping(root, "")?;
    decoder.metadata.definition_sha256 = super::definition_sha256(root);
    for (key, value) in map {
        match key.text.as_str() {
            "Authorities" | "Check" | "Core" | "Description" | "Executability" | "Outcome"
            | "Rule Type" | "Scope" | "Sensitivity" | "Operations" | "Match Datasets"
            | "Grouping_Variables" => {}
            other => {
                return Err(Reject::at(
                    &key.text,
                    format!("unknown root key {other:?}"),
                    value.position(),
                ));
            }
        }
    }
    let custom = format == super::RuleFormat::Custom;
    if custom {
        decoder.rule_id = match Decoder::entry(map, "Core") {
            Some(node) => decoder.decode_core(node)?,
            None => None,
        };
        for key in ["Description", "Executability", "Authorities"] {
            if let Some(node) = Decoder::entry(map, key) {
                match key {
                    "Description" => decoder.decode_description(node)?,
                    "Executability" => decoder.decode_executability(node)?,
                    _ => decoder.decode_authorities(node)?,
                }
            }
        }
    } else {
        decoder.rule_id = decoder.decode_core(decoder.required(map, "Core", "")?)?;
        for required in super::REQUIRED_ROOT_KEYS {
            decoder.required(map, required, "")?;
        }
        decoder.decode_description(decoder.required(map, "Description", "")?)?;
        decoder.decode_executability(decoder.required(map, "Executability", "")?)?;
        decoder.decode_authorities(decoder.required(map, "Authorities", "")?)?;
    }

    let rule_type_text = match Decoder::entry(map, "Rule Type") {
        Some(node) => scalar_text(decoder, node, "Rule Type")?,
        None if custom => "Record Data".to_string(),
        None => unreachable!("CDISC required root keys are checked before decoding"),
    };
    let rule_type = decode_rule_type_text(&rule_type_text).ok_or_else(|| {
        Reject::at(
            "Rule Type",
            format!("unknown Rule Type {rule_type_text:?}"),
            Decoder::entry(map, "Rule Type")
                .map(Node::position)
                .unwrap_or((0, 0)),
        )
    })?;
    let sensitivity_text = match Decoder::entry(map, "Sensitivity") {
        Some(node) => scalar_text(decoder, node, "Sensitivity")?,
        None if custom && matches!(rule_type, RuleTypeKind::RecordData) => "Record".to_string(),
        None if custom => {
            return Err(Reject {
                message: "required key \"Sensitivity\" is missing".to_string(),
                path: Some("Sensitivity".to_string()),
                position: None,
            });
        }
        None => unreachable!("CDISC required root keys are checked before decoding"),
    };
    let sensitivity = match sensitivity_text.as_str() {
        "Record" => Sensitivity::Record,
        "Dataset" => Sensitivity::Dataset,
        "Group" => Sensitivity::Group,
        "Study" => Sensitivity::Study,
        _ => {
            return Err(Reject::at(
                "Sensitivity",
                format!("unknown Sensitivity {sensitivity_text:?}"),
                Decoder::entry(map, "Sensitivity")
                    .map(Node::position)
                    .unwrap_or((0, 0)),
            ));
        }
    };

    let DecodedOperations {
        operations,
        unadopted,
        mut diagnostics,
    } = match Decoder::entry(map, "Operations") {
        Some(node) => decode_operations_typed(decoder, node)?,
        None => DecodedOperations::default(),
    };
    let (matches, match_diagnostics) = match Decoder::entry(map, "Match Datasets") {
        Some(node) => decode_matches_typed(decoder, node, &operations)?,
        None => (Vec::new(), Vec::new()),
    };
    diagnostics.extend(match_diagnostics);
    decoder.has_child_match = matches
        .iter()
        .any(|spec| matches!(spec.mode, MatchMode::Child { .. }));
    let grouping = match Decoder::entry(map, "Grouping_Variables") {
        Some(node) => raw_string_sequence(decoder, node, "Grouping_Variables")?,
        None => Vec::new(),
    };
    let (message, output_variables) =
        decode_outcome_typed(decoder, decoder.required(map, "Outcome", "")?)?;
    let (scope, scope_diagnostics) = match Decoder::entry(map, "Scope") {
        Some(node) => decode_scope_typed(decoder, node)?,
        None if custom => (
            crate::core::scope::ScopeSpec {
                classes: Selector::Any,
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
            },
            Vec::new(),
        ),
        None => unreachable!("CDISC required root keys are checked before decoding"),
    };
    diagnostics.extend(scope_diagnostics);
    let check_node = decoder.required(map, "Check", "")?;
    let metadata_kind = match rule_type {
        RuleTypeKind::Metadata(kind) => Some(kind),
        _ => None,
    };
    let check = decode_check_typed(decoder, check_node, metadata_kind, &operations, format)?;

    let row_list_ids = operations
        .iter()
        .filter_map(|operation| {
            matches!(operation.kind, OperationKind::RowList(_)).then_some(operation.id.as_str())
        })
        .collect::<std::collections::HashSet<_>>();
    let positional_list_ids = operations
        .iter()
        .filter_map(|operation| {
            matches!(operation.kind, OperationKind::SplitBy { .. }).then_some(operation.id.as_str())
        })
        .collect::<std::collections::HashSet<_>>();
    let check =
        crate::rule::ir::specialize_row_list_leaves(&check, &row_list_ids, &positional_list_ids);
    let rule = TypedRule {
        id: decoder.rule_id.clone(),
        message,
        rule_type,
        sensitivity,
        scope,
        operations,
        check,
        matches,
        output_variables,
        grouping,
        metadata: decoder.metadata.clone(),
    };
    diagnostics.extend(crate::rule::ir::validate_typed_rule_with_unadopted(
        &rule, &unadopted,
    ));
    attach_positions(root, &mut diagnostics);
    Ok(TypedRuleLoad { rule, diagnostics })
}

#[cfg(test)]
mod tests;
