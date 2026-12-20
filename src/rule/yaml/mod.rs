//! YAML rule-definition loading for the adopted Record Data and Domain
//! Presence Check subset.
//!
//! Parsing is staged: the `yaml-rust2` event stream is lowered into a
//! bounded node tree — source size and container depth are checked
//! before recursive descent, and anchors, aliases, explicit tags,
//! merge keys, duplicate keys, and extra documents are rejected during
//! the single event pass. A decoder then interprets the supported
//! shape against the vocabulary transcribed from the pinned schema
//! (`63985f2`); recognized-but-unimplemented capabilities are
//! accumulated as `unsupported` while malformed input wins with an
//! `error`, so a malformed sibling inside an unsupported construct is
//! still reported as a shape error.

use crate::check::comparison::Operator;
use crate::check::date::DateValidity;
use crate::check::membership::MembershipMode;
use crate::check::presence::PresenceOperator;
use crate::check::table_checks::{TableOperator, TableSetOperator};
use crate::core::scope::UseCase;
use crate::operations::ListOperand;
use std::collections::HashSet;
use yaml_rust2::parser::{Event, Parser, Tag};
use yaml_rust2::scanner::{Marker, ScanError, TScalarStyle};

mod typed;
#[cfg(test)]
pub(crate) use typed::parse_typed_rule;
pub(crate) use typed::parse_typed_rule_with_format;

/// The rule-definition grammar selected by the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RuleFormat {
    /// The pinned CDISC document grammar.
    Cdisc,
    /// The simplified custom-rule grammar.
    Custom,
}

/// Maximum accepted source size; checked before parsing.
const MAX_SOURCE_BYTES: usize = 256 * 1024;
/// Maximum simultaneously open containers, root mapping being depth 1.
const MAX_CONTAINER_DEPTH: usize = 96;

/// A reason the definition could not be adopted, with optional
/// definition path and 1-based source position.
pub(crate) struct Reject {
    pub(crate) message: String,
    pub(crate) path: Option<String>,
    pub(crate) position: Option<(usize, usize)>,
}

impl Reject {
    fn at(path: &str, message: impl Into<String>, position: (usize, usize)) -> Self {
        Self {
            message: message.into(),
            path: Some(path.to_string()),
            position: Some(position),
        }
    }

    fn syntax(error: &ScanError) -> Self {
        Self {
            message: format!("invalid YAML: {}", error.info()),
            path: None,
            position: Some((error.marker().line(), error.marker().col() + 1)),
        }
    }

    fn structural(message: impl Into<String>, mark: Option<Marker>) -> Self {
        Self {
            message: message.into(),
            path: None,
            position: mark.map(|m| (m.line(), m.col() + 1)),
        }
    }
}

/// One scalar value: cooked text plus whether it was written plain
/// (unquoted), which decides YAML type resolution.
#[derive(Debug, Clone)]
struct ScalarNode {
    text: String,
    plain: bool,
    line: usize,
    col: usize,
}

impl ScalarNode {
    fn position(&self) -> (usize, usize) {
        (self.line, self.col)
    }
}

#[derive(Debug, Clone)]
enum Node {
    Scalar(ScalarNode),
    Sequence {
        items: Vec<Node>,
        line: usize,
        col: usize,
    },
    Mapping {
        entries: Vec<(ScalarNode, Node)>,
        line: usize,
        col: usize,
    },
}

impl Node {
    fn position(&self) -> (usize, usize) {
        match self {
            Node::Scalar(scalar) => scalar.position(),
            Node::Sequence { line, col, .. } | Node::Mapping { line, col, .. } => (*line, *col),
        }
    }

    fn as_scalar(&self) -> Option<&ScalarNode> {
        match self {
            Node::Scalar(scalar) => Some(scalar),
            _ => None,
        }
    }

    fn as_mapping(&self) -> Option<&[(ScalarNode, Node)]> {
        match self {
            Node::Mapping { entries, .. } => Some(entries),
            _ => None,
        }
    }

    fn as_sequence(&self) -> Option<&[Node]> {
        match self {
            Node::Sequence { items, .. } => Some(items),
            _ => None,
        }
    }
}

struct Events<'a> {
    parser: Parser<std::str::Chars<'a>>,
}

impl<'a> Events<'a> {
    fn next(&mut self) -> Result<(Event, Marker), Reject> {
        self.parser.next_token().map_err(|e| Reject::syntax(&e))
    }

    /// Whether the next event matches `kind`, without consuming it.
    fn peek_is(&mut self, kind: impl Fn(&Event) -> bool) -> Result<bool, Reject> {
        self.parser
            .peek()
            .map(|(event, _)| kind(event))
            .map_err(|e| Reject::syntax(&e))
    }
}

fn reject_anchor_tag(anchor: usize, tag: &Option<Tag>, mark: Marker) -> Result<(), Reject> {
    if tag.is_some() {
        return Err(Reject::structural(
            "explicit YAML tags are not supported",
            Some(mark),
        ));
    }
    if anchor != 0 {
        return Err(Reject::structural(
            "YAML anchors are not supported",
            Some(mark),
        ));
    }
    Ok(())
}

fn parse_node(events: &mut Events<'_>, depth: usize) -> Result<Node, Reject> {
    let (event, mark) = events.next()?;
    match event {
        Event::Scalar(text, style, anchor, tag) => {
            reject_anchor_tag(anchor, &tag, mark)?;
            Ok(Node::Scalar(ScalarNode {
                text,
                plain: style == TScalarStyle::Plain,
                line: mark.line(),
                col: mark.col() + 1,
            }))
        }
        Event::SequenceStart(anchor, tag) => {
            reject_anchor_tag(anchor, &tag, mark)?;
            if depth > MAX_CONTAINER_DEPTH {
                return Err(Reject::structural(
                    format!("YAML nesting exceeds the limit of {MAX_CONTAINER_DEPTH}"),
                    Some(mark),
                ));
            }
            let mut items = Vec::new();
            while !events.peek_is(|e| matches!(e, Event::SequenceEnd))? {
                items.push(parse_node(events, depth + 1)?);
            }
            events.next()?;
            Ok(Node::Sequence {
                items,
                line: mark.line(),
                col: mark.col() + 1,
            })
        }
        Event::MappingStart(anchor, tag) => {
            reject_anchor_tag(anchor, &tag, mark)?;
            if depth > MAX_CONTAINER_DEPTH {
                return Err(Reject::structural(
                    format!("YAML nesting exceeds the limit of {MAX_CONTAINER_DEPTH}"),
                    Some(mark),
                ));
            }
            let mut entries = Vec::new();
            let mut seen: HashSet<String> = HashSet::new();
            while !events.peek_is(|e| matches!(e, Event::MappingEnd))? {
                let (key_event, key_mark) = events.next()?;
                let key = match key_event {
                    Event::Scalar(text, style, anchor, tag) => {
                        reject_anchor_tag(anchor, &tag, key_mark)?;
                        ScalarNode {
                            text,
                            plain: style == TScalarStyle::Plain,
                            line: key_mark.line(),
                            col: key_mark.col() + 1,
                        }
                    }
                    _ => {
                        return Err(Reject::structural(
                            "mapping keys must be scalars",
                            Some(key_mark),
                        ));
                    }
                };
                if key.plain && key.text == "<<" {
                    return Err(Reject::structural(
                        "YAML merge keys are not supported",
                        Some(key_mark),
                    ));
                }
                if !seen.insert(key.text.clone()) {
                    return Err(Reject::structural(
                        format!("duplicate mapping key {:?}", key.text),
                        Some(key_mark),
                    ));
                }
                let value = parse_node(events, depth + 1)?;
                entries.push((key, value));
            }
            events.next()?;
            Ok(Node::Mapping {
                entries,
                line: mark.line(),
                col: mark.col() + 1,
            })
        }
        Event::Alias(_) => Err(Reject::structural(
            "YAML aliases are not supported",
            Some(mark),
        )),
        other => Err(Reject::structural(
            format!("unexpected YAML event {other:?}"),
            Some(mark),
        )),
    }
}

fn parse_document(yaml: &str) -> Result<Node, Reject> {
    if yaml.len() > MAX_SOURCE_BYTES {
        return Err(Reject::structural(
            format!(
                "rule definition exceeds the {} byte source limit",
                MAX_SOURCE_BYTES
            ),
            None,
        ));
    }
    let mut events = Events {
        parser: Parser::new_from_str(yaml),
    };
    let (event, _) = events.next()?;
    if !matches!(event, Event::StreamStart) {
        return Err(Reject::structural("expected a YAML stream", None));
    }
    let (event, mark) = events.next()?;
    match event {
        Event::StreamEnd => {
            return Err(Reject::structural("rule definition is empty", Some(mark)));
        }
        Event::DocumentStart => {}
        _ => {
            return Err(Reject::structural(
                "expected a single YAML document",
                Some(mark),
            ));
        }
    }
    let root = parse_node(&mut events, 1)?;
    let (event, mark) = events.next()?;
    if !matches!(event, Event::DocumentEnd) {
        return Err(Reject::structural("expected the document end", Some(mark)));
    }
    let (event, mark) = events.next()?;
    match event {
        Event::StreamEnd => Ok(root),
        Event::DocumentStart => Err(Reject::structural(
            "rule definition must be a single document",
            Some(mark),
        )),
        _ => Err(Reject::structural(
            "unexpected content after the document",
            Some(mark),
        )),
    }
}

/// Operator names declared by the pinned `Operator.json` `anyOf`
/// branches, sorted, plus the regex `_case_insensitive` variants and
/// the affix membership `_case_insensitive` variants: those are not
/// in the pinned `Operator.json` but are used by published rules and
/// documented by the pinned guide.
/// `is_not_substring_of` is likewise adopted beyond the pinned list —
/// the pinned schema has no reverse-substring form. The six
/// comparison operators, presence, fixed-list and affix membership,
/// and the regex operators are executed.
const KNOWN_OPERATORS: &[&str] = &[
    "additional_columns_empty",
    "additional_columns_not_empty",
    "conformant_value_data_type",
    "conformant_value_length",
    "contains",
    "contains_all",
    "contains_case_insensitive",
    "date_equal_to",
    "date_greater_than",
    "date_greater_than_or_equal_to",
    "date_less_than",
    "date_less_than_or_equal_to",
    "date_not_equal_to",
    "does_not_contain",
    "does_not_contain_case_insensitive",
    "does_not_equal_string_part",
    "does_not_have_next_corresponding_record",
    "does_not_reference_correct_codelist",
    "does_not_use_valid_codelist_terms",
    "empty",
    "empty_within_except_last_row",
    "ends_with",
    "equal_to",
    "equal_to_case_insensitive",
    "equals_string_part",
    "exists",
    "greater_than",
    "greater_than_or_equal_to",
    "has_different_values",
    "has_equal_length",
    "has_next_corresponding_record",
    "has_not_equal_length",
    "has_same_values",
    "inconsistent_enumerated_columns",
    "invalid_date",
    "invalid_date_interval",
    "invalid_duration",
    "is_complete_date",
    "is_contained_by",
    "is_contained_by_case_insensitive",
    "is_incomplete_date",
    "is_inconsistent_across_dataset",
    "is_not_contained_by",
    "is_not_contained_by_case_insensitive",
    "is_not_ordered_by",
    "is_not_latest_available_external_dictionary_version",
    "is_not_ordered_set",
    "is_not_ordered_subset_of",
    "is_not_substring_of",
    "is_not_unique_relationship",
    "is_not_unique_set",
    "is_not_valid_meddra_code_reference",
    "is_not_valid_meddra_term_reference",
    "is_not_valid_medrt_code_reference",
    "is_not_valid_medrt_term_reference",
    "is_not_valid_snomed_code_reference",
    "is_not_valid_snomed_term_reference",
    "is_not_valid_unii_code_reference",
    "is_not_valid_unii_term_reference",
    "is_not_valid_whodrug_code_reference",
    "is_not_valid_whodrug_level_reference",
    "is_not_valid_whodrug_term_reference",
    "is_not_title_case",
    "is_ordered_by",
    "is_ordered_set",
    "is_ordered_subset_of",
    "is_unique_relationship",
    "is_unique_set",
    "is_title_case",
    "is_valid_loinc_code_reference",
    "is_not_valid_loinc_code_reference",
    "less_than",
    "less_than_or_equal_to",
    "longer_than",
    "longer_than_or_equal_to",
    "matches_regex",
    "matches_regex_case_insensitive",
    "non_conformant_value_data_type",
    "non_conformant_value_length",
    "non_empty",
    "non_empty_within_except_last_row",
    "not_contains_all",
    "not_equal_to",
    "not_equal_to_case_insensitive",
    "not_exists",
    "not_in_enumerated_columns",
    "not_matches_regex",
    "not_matches_regex_case_insensitive",
    "not_prefix_matches_regex",
    "not_prefix_matches_regex_case_insensitive",
    "not_present_on_multiple_rows_within",
    "not_suffix_matches_regex",
    "not_suffix_matches_regex_case_insensitive",
    "prefix_equal_to",
    "prefix_is_contained_by",
    "prefix_is_contained_by_case_insensitive",
    "prefix_is_not_contained_by",
    "prefix_is_not_contained_by_case_insensitive",
    "prefix_matches_regex",
    "prefix_matches_regex_case_insensitive",
    "prefix_not_equal_to",
    "present_on_multiple_rows_within",
    "references_correct_codelist",
    "shares_at_least_one_element_with",
    "shares_exactly_one_element_with",
    "shares_no_elements_with",
    "shorter_than",
    "shorter_than_or_equal_to",
    "split_parts_have_equal_length",
    "split_parts_have_unequal_length",
    "starts_with",
    "suffix_equal_to",
    "suffix_is_contained_by",
    "suffix_is_contained_by_case_insensitive",
    "suffix_is_not_contained_by",
    "suffix_is_not_contained_by_case_insensitive",
    "suffix_matches_regex",
    "suffix_matches_regex_case_insensitive",
    "suffix_not_equal_to",
    "target_is_not_sorted_by",
    "target_is_sorted_by",
    "value_does_not_have_multiple_references",
    "value_has_multiple_references",
    "variable_metadata_equal_to",
    "variable_metadata_not_equal_to",
];

/// Leaf keys declared by the pinned `Operator.json` properties, plus
/// `round_values`, which the guide documents although the pinned
/// schema omits it. Anything outside `name`/`operator`/`value`/
/// `value_is_literal` is unsupported in the adopted subset; `prefix`
/// and `suffix` are adopted only on the regex and affix-membership
/// operators that take them.
const KNOWN_LEAF_KEYS: &[&str] = &[
    "case_insensitive",
    "codelistcheck",
    "codelistlevel",
    "comparator",
    "context",
    "date_component",
    "filter_attribute",
    "filter_value",
    "metadata",
    "name",
    "negative",
    "operator",
    "order",
    "ordering",
    "prefix",
    "regex",
    "round_values",
    "separator",
    "strict_incremental_ordering",
    "suffix",
    "type_insensitive",
    "value",
    "value_is_literal",
    "value_is_reference",
    "within",
];

/// `Executability` enumeration from the pinned `CORE-base.json`.
const EXECUTABILITY_VALUES: &[&str] = &[
    "Fully Executable",
    "Not Executable",
    "Partially Executable",
    "Partially Executable - Possible Overreporting",
    "Partially Executable - Possible Underreporting",
];

/// Required-key signatures for pinned operators, grouped by the
/// `Operator.json` `required` arrays. `operator` itself is implied.
/// Used to check the examined shape of known-but-unsupported
/// operators without building a full schema validator.
fn operator_required(operator: &str) -> &'static [&'static str] {
    match operator {
        "from_outcome" => &["name"],
        "inconsistent_enumerated_columns" => &["name"],
        "not_in_enumerated_columns" => &["name", "value"],
        "invalid_duration" => &["negative"],
        "is_not_ordered_by" | "is_ordered_by" => &["order"],
        "not_present_on_multiple_rows_within" | "present_on_multiple_rows_within" => &["within"],
        "variable_metadata_equal_to" | "variable_metadata_not_equal_to" => &["metadata", "value"],
        "not_prefix_matches_regex"
        | "not_prefix_matches_regex_case_insensitive"
        | "prefix_equal_to"
        | "prefix_is_contained_by"
        | "prefix_is_contained_by_case_insensitive"
        | "prefix_is_not_contained_by"
        | "prefix_is_not_contained_by_case_insensitive"
        | "prefix_matches_regex"
        | "prefix_matches_regex_case_insensitive"
        | "prefix_not_equal_to" => &["prefix", "value"],
        "does_not_equal_string_part" | "equals_string_part" => &["regex", "value"],
        "not_suffix_matches_regex"
        | "not_suffix_matches_regex_case_insensitive"
        | "suffix_equal_to"
        | "suffix_is_contained_by"
        | "suffix_is_contained_by_case_insensitive"
        | "suffix_is_not_contained_by"
        | "suffix_is_not_contained_by_case_insensitive"
        | "suffix_matches_regex"
        | "suffix_matches_regex_case_insensitive"
        | "suffix_not_equal_to" => &["suffix", "value"],
        "target_is_not_sorted_by" | "target_is_sorted_by" => &["value", "within"],
        "does_not_use_valid_codelist_terms" => &["codelistcheck", "codelistlevel", "value"],
        "does_not_have_next_corresponding_record" | "has_next_corresponding_record" => {
            &["ordering", "value", "within"]
        }
        "is_not_latest_available_external_dictionary_version" => {
            &["external_dictionary_type", "version"]
        }
        // Pinned `["operator"]` group.
        "additional_columns_empty"
        | "additional_columns_not_empty"
        | "conformant_value_data_type"
        | "conformant_value_length"
        | "contains_all"
        | "empty"
        | "exists"
        | "has_different_values"
        | "has_equal_length"
        | "has_not_equal_length"
        | "has_same_values"
        | "invalid_date"
        | "invalid_date_interval"
        | "is_complete_date"
        | "is_incomplete_date"
        | "is_not_unique_set"
        | "is_unique_set"
        | "non_conformant_value_data_type"
        | "non_conformant_value_length"
        | "non_empty"
        | "not_contains_all"
        | "not_exists"
        | "is_valid_loinc_code_reference"
        | "is_not_valid_loinc_code_reference"
        | "is_not_valid_meddra_code_reference"
        | "is_not_valid_meddra_term_reference"
        | "is_not_valid_medrt_code_reference"
        | "is_not_valid_medrt_term_reference"
        | "is_not_valid_snomed_code_reference"
        | "is_not_valid_snomed_term_reference"
        | "is_not_valid_unii_code_reference"
        | "is_not_valid_unii_term_reference"
        | "is_not_valid_whodrug_code_reference"
        | "is_not_valid_whodrug_level_reference"
        | "is_not_valid_whodrug_term_reference" => &[],
        // Pinned `["operator", "value"]` group — the default.
        _ => &["value"],
    }
}

/// Required root keys in the adopted subset, after `Core` — `Core`
/// decodes first so its validated `Id` survives any later rejection.
const REQUIRED_ROOT_KEYS: &[&str] = &[
    "Authorities",
    "Check",
    "Description",
    "Executability",
    "Outcome",
    "Rule Type",
    "Scope",
    "Sensitivity",
];

/// Root keys recognized but not adopted.
/// `Match Datasets` item keys declared by the pinned
/// `Match_Datasets.json` schema and guide, sorted.
const KNOWN_MATCH_KEYS: &[&str] = &[
    "Child",
    "Is Relationship",
    "Join Type",
    "Keys",
    "Name",
    "Wildcard",
];

/// `Operations` item keys declared by the pinned `Operations.json`
/// schema and guide, sorted. The adopted keys (`domain`, `filter`,
/// `group`, `id`, `name`, `operator`) are decoded; every other
/// declared key is recognized but unsupported.
const KNOWN_OPERATION_KEYS: &[&str] = &[
    "attribute_name",
    "case_sensitive",
    "codelist",
    "codelists",
    "codelist_code",
    "ct_attribute",
    "ct_conditions",
    "ct_package_type",
    "ct_package_types",
    "ct_packages",
    "ct_version",
    "delimiter",
    "dictionary_term_type",
    "domain",
    "domain_class",
    "external_dictionary_type",
    "filter",
    "group",
    "group_aliases",
    "id",
    "key_name",
    "key_value",
    "map",
    "name",
    "operator",
    "regex",
    "level",
    "returntype",
    "source",
    "subtract",
    "term_code",
    "term_pref_term",
    "term_value",
    "use_rule_type_table",
    "value_is_reference",
    "version",
];

/// The adopted `Operations` item keys.
/// Operator names declared by the pinned `Operations.json` `anyOf`
/// `const` alternatives, sorted. `record_count` and `distinct` are
/// adopted; the rest are recognized but unsupported while their `id`
/// still counts as defined.
pub(crate) const KNOWN_OPERATION_OPERATORS: &[&str] = &[
    "codelist_extensible",
    "codelist_terms",
    "dataset_names",
    "define_extensible_codelists",
    "define_variable_metadata",
    "distinct",
    "domain_is_custom",
    "domain_label",
    "dy",
    "expected_variables",
    "extract_metadata",
    "get_codelist_attributes",
    "get_column_order_from_dataset",
    "get_column_order_from_library",
    "get_countries",
    "get_dataset_filtered_variables",
    "get_library_class_domains",
    "get_define_external_dictionary_version",
    "get_external_dictionary_version",
    "get_model_column_order",
    "get_model_filtered_variables",
    "get_parent_model_column_order",
    "global_max_variable_length",
    "global_min_variable_length",
    "intersect",
    "label_referenced_variable_metadata",
    "map",
    "max",
    "max_date",
    "max_variable_value_length",
    "mean",
    "min",
    "min_date",
    "minus",
    "name_referenced_variable_metadata",
    "permissible_variables",
    "record_count",
    "referenced_domain_variable_names",
    "related_domain_is_custom",
    "required_variables",
    "split_by",
    "standard_domains",
    "study_domains",
    "valid_codelist_dates",
    "valid_define_external_dictionary_version",
    "valid_external_dictionary_code",
    "valid_external_dictionary_code_term_pair",
    "valid_external_dictionary_value",
    "valid_meddra_code_references",
    "valid_meddra_code_term_pairs",
    "valid_meddra_term_references",
    "valid_whodrug_references",
    "variable_count",
    "variable_exists",
    "variable_is_null",
    "variable_library_metadata",
    "variable_names",
    "variable_value_count",
    "whodrug_code_hierarchy",
];

/// YAML 1.2 core-schema resolution for plain scalars.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScalarKind {
    Null,
    Bool,
    Int,
    Float,
    Str,
}

fn classify_plain(text: &str) -> ScalarKind {
    match text {
        "" | "~" | "null" | "Null" | "NULL" => ScalarKind::Null,
        "true" | "True" | "TRUE" | "false" | "False" | "FALSE" => ScalarKind::Bool,
        ".inf" | "-.inf" | "+.inf" | ".Inf" | "-.Inf" | "+.Inf" | ".INF" | "-.INF" | "+.INF"
        | ".nan" | ".NaN" | ".NAN" => ScalarKind::Float,
        _ => {
            if is_yaml_int(text) {
                ScalarKind::Int
            } else if is_yaml_float(text) {
                ScalarKind::Float
            } else {
                ScalarKind::Str
            }
        }
    }
}

/// YAML 1.2 core integers: signed decimal, `0x` hex, `0o` octal.
fn is_yaml_int(text: &str) -> bool {
    if let Some(hex) = text.strip_prefix("0x") {
        return !hex.is_empty() && hex.chars().all(|c| c.is_ascii_hexdigit());
    }
    if let Some(oct) = text.strip_prefix("0o") {
        return !oct.is_empty() && oct.chars().all(|c| ('0'..='7').contains(&c));
    }
    let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
    !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())
}

fn parse_yaml_int(text: &str) -> Option<i64> {
    if let Some(hex) = text.strip_prefix("0x") {
        return i64::from_str_radix(hex, 16).ok();
    }
    if let Some(oct) = text.strip_prefix("0o") {
        return i64::from_str_radix(oct, 8).ok();
    }
    text.parse::<i64>().ok()
}

/// YAML 1.2 core floats: decimal mantissa with optional fraction and
/// exponent. Only reached when `is_yaml_int` is false.
fn is_yaml_float(text: &str) -> bool {
    let rest = text.strip_prefix(['-', '+']).unwrap_or(text);
    let (mantissa, exponent) = match rest.find(['e', 'E']) {
        Some(index) => (&rest[..index], Some(&rest[index + 1..])),
        None => (rest, None),
    };
    if let Some(exp) = exponent {
        let digits = exp.strip_prefix(['-', '+']).unwrap_or(exp);
        if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
            return false;
        }
    }
    match mantissa.split_once('.') {
        Some((whole, fraction)) => {
            // Both sides must be ASCII digits: `ABC.1` is text, and
            // a bare `.` is not a number.
            whole.bytes().all(|b| b.is_ascii_digit())
                && fraction.bytes().all(|b| b.is_ascii_digit())
                && !(whole.is_empty() && fraction.is_empty())
        }
        // A bare "1e5" mantissa is a float only when an exponent
        // follows; `is_yaml_int` already handled pure digits.
        None => {
            exponent.is_some()
                && !mantissa.is_empty()
                && mantissa.chars().all(|c| c.is_ascii_digit())
        }
    }
}

/// Whether a scalar is a YAML boolean: plain `true`/`false` spellings
/// only; anything else is an error.
fn bool_value<'a>(scalar: &'a ScalarNode, path: &str) -> Result<bool, Reject> {
    if scalar.plain {
        match scalar.text.as_str() {
            "true" | "True" | "TRUE" => return Ok(true),
            "false" | "False" | "FALSE" => return Ok(false),
            _ => {}
        }
    }
    Err(Reject::at(
        path,
        format!("{:?} is not a boolean", scalar.text),
        (0, 0),
    ))
}

/// Whether a scalar is a usable string: non-plain scalars are always
/// strings; plain scalars only when they do not resolve to another
/// YAML core type.
fn string_value<'a>(scalar: &'a ScalarNode, path: &str) -> Result<&'a str, Reject> {
    if !scalar.plain || classify_plain(&scalar.text) == ScalarKind::Str {
        return Ok(&scalar.text);
    }
    Err(Reject::at(path, "expected a string", scalar.position()))
}

/// Root keys participating in the executable definition digest.
const DEFINITION_ROOT_KEYS: &[&str] = &[
    "Check",
    "Grouping_Variables",
    "Match Datasets",
    "Operations",
    "Outcome",
    "Rule Type",
    "Scope",
    "Sensitivity",
];

fn canonical_scalar(scalar: &ScalarNode) -> serde_json::Value {
    use serde_json::Value;
    if !scalar.plain {
        return Value::String(scalar.text.clone());
    }
    match classify_plain(&scalar.text) {
        ScalarKind::Null => Value::Null,
        ScalarKind::Bool => Value::Bool(matches!(scalar.text.as_str(), "true" | "True" | "TRUE")),
        ScalarKind::Int => match parse_yaml_int(&scalar.text) {
            Some(value) => Value::Number(value.into()),
            None => Value::String(scalar.text.clone()),
        },
        ScalarKind::Float => match scalar.text.parse::<f64>() {
            Ok(value) => serde_json::Number::from_f64(value)
                .map(Value::Number)
                .unwrap_or_else(|| Value::String(scalar.text.clone())),
            Err(_) => Value::String(scalar.text.clone()),
        },
        ScalarKind::Str => Value::String(scalar.text.clone()),
    }
}

fn canonical_node(node: &Node) -> serde_json::Value {
    use serde_json::Value;
    match node {
        Node::Scalar(scalar) => canonical_scalar(scalar),
        Node::Sequence { items, .. } => Value::Array(items.iter().map(canonical_node).collect()),
        Node::Mapping { entries, .. } => {
            let map: std::collections::BTreeMap<String, Value> = entries
                .iter()
                .map(|(key, value)| (key.text.clone(), canonical_node(value)))
                .collect();
            serde_json::to_value(map).unwrap_or(Value::Null)
        }
    }
}

/// The definition digest over the canonicalized executable root keys,
/// computed as soon as the root mapping parses so later rejections
/// still carry it.
fn definition_sha256(root: &Node) -> Option<String> {
    let entries = root.as_mapping()?;
    let map: std::collections::BTreeMap<String, serde_json::Value> = entries
        .iter()
        .filter(|(key, _)| DEFINITION_ROOT_KEYS.contains(&key.text.as_str()))
        .map(|(key, value)| (key.text.clone(), canonical_node(value)))
        .collect();
    if map.is_empty() {
        return None;
    }
    let bytes = serde_json::to_vec(&map).ok()?;
    Some(crate::digest::sha256_hex(&bytes))
}

/// The decoded, adopted definition: everything evaluation needs and
/// nothing else.
#[derive(Default)]
struct Decoder {
    has_child_match: bool,
    /// First recognized-but-unsupported construct, in document order.
    unsupported: Option<Reject>,
    /// `Core.Id` once validated; kept outside the definition so a
    /// later rejection still reports it.
    rule_id: Option<String>,
    /// Rule metadata captured while decoding: digests plus the
    /// `Core`/`Executability`/`Authorities` content.
    metadata: crate::rule::RuleMetadata,
}

impl Decoder {
    fn flag(&mut self, path: &str, message: impl Into<String>, position: (usize, usize)) {
        if self.unsupported.is_none() {
            self.unsupported = Some(Reject {
                message: message.into(),
                path: Some(path.to_string()),
                position: Some(position),
            });
        }
    }

    fn entry<'a>(map: &'a [(ScalarNode, Node)], key: &str) -> Option<&'a Node> {
        map.iter()
            .find(|(k, _)| k.text == key)
            .map(|(_, value)| value)
    }

    fn as_mapping<'a>(
        &self,
        node: &'a Node,
        path: &str,
    ) -> Result<&'a [(ScalarNode, Node)], Reject> {
        let entries = node
            .as_mapping()
            .ok_or_else(|| Reject::at(path, "expected a mapping", node.position()))?;
        // Schema keys are strings: a plain `true`/`5` key is not the
        // same name as its quoted spelling.
        for (key, _) in entries {
            if key.plain && classify_plain(&key.text) != ScalarKind::Str {
                return Err(Reject::at(
                    path,
                    "mapping keys must be strings",
                    key.position(),
                ));
            }
        }
        Ok(entries)
    }

    fn as_sequence<'a>(&self, node: &'a Node, path: &str) -> Result<&'a [Node], Reject> {
        node.as_sequence()
            .ok_or_else(|| Reject::at(path, "expected a sequence", node.position()))
    }

    fn required<'a>(
        &self,
        map: &'a [(ScalarNode, Node)],
        key: &str,
        path: &str,
    ) -> Result<&'a Node, Reject> {
        Self::entry(map, key).ok_or_else(|| Reject {
            message: format!("required key {key:?} is missing"),
            path: Some(path.to_string()),
            position: None,
        })
    }

    fn scalar<'a>(&self, node: &'a Node, path: &str) -> Result<&'a ScalarNode, Reject> {
        node.as_scalar()
            .ok_or_else(|| Reject::at(path, "expected a scalar", node.position()))
    }

    fn decode_core(&mut self, node: &Node) -> Result<Option<String>, Reject> {
        let path = "Core";
        let map = self.as_mapping(node, path)?;
        for (key, value) in map {
            match key.text.as_str() {
                "Id" | "Status" | "Version" => {}
                other => {
                    return Err(Reject::at(
                        &format!("{path}.{}", key.text),
                        format!("unknown Core key {other:?}"),
                        value.position(),
                    ));
                }
            }
        }
        let version = string_value(
            self.scalar(self.required(map, "Version", path)?, "Core.Version")?,
            "Core.Version",
        )?;
        self.metadata.core_version = Some(version.to_string());
        if version != "1" {
            return Err(Reject::at(
                "Core.Version",
                format!("unsupported Core.Version {version:?}, expected \"1\""),
                node.position(),
            ));
        }
        let status = string_value(
            self.scalar(self.required(map, "Status", path)?, "Core.Status")?,
            "Core.Status",
        )?;
        self.metadata.core_status = Some(status.to_string());
        let id_node = Self::entry(map, "Id");
        match (status, id_node) {
            ("Published", _) => {
                let id = id_node.ok_or_else(|| {
                    Reject::at(
                        "Core.Id",
                        "Published rules require Core.Id",
                        node.position(),
                    )
                })?;
                let id = string_value(self.scalar(id, "Core.Id")?, "Core.Id")?;
                if !is_published_id(id) {
                    return Err(Reject::at(
                        "Core.Id",
                        format!("Published rule Id {id:?} does not match CORE-NNNNNN"),
                        node.position(),
                    ));
                }
                Ok(Some(id.to_string()))
            }
            ("Draft", Some(id_node)) => {
                let id = string_value(self.scalar(id_node, "Core.Id")?, "Core.Id")?;
                if id.is_empty() {
                    return Err(Reject::at(
                        "Core.Id",
                        "Core.Id must not be empty",
                        node.position(),
                    ));
                }
                Ok(Some(id.to_string()))
            }
            ("Draft", None) => {
                self.flag(
                    "Core.Id",
                    "Draft rules without Core.Id are not adopted",
                    node.position(),
                );
                Ok(None)
            }
            (other, _) => Err(Reject::at(
                "Core.Status",
                format!("unknown Core.Status {other:?}"),
                node.position(),
            )),
        }
    }

    fn decode_description(&mut self, node: &Node) -> Result<(), Reject> {
        string_value(self.scalar(node, "Description")?, "Description")?;
        Ok(())
    }

    fn decode_executability(&mut self, node: &Node) -> Result<(), Reject> {
        let value = string_value(self.scalar(node, "Executability")?, "Executability")?;
        self.metadata.executability = Some(value.to_string());
        if EXECUTABILITY_VALUES.contains(&value) {
            Ok(())
        } else {
            Err(Reject::at(
                "Executability",
                format!("unknown Executability {value:?}"),
                node.position(),
            ))
        }
    }

    fn decode_authorities(&mut self, node: &Node) -> Result<(), Reject> {
        let items = self.as_sequence(node, "Authorities")?;
        if items.is_empty() {
            return Err(Reject::at(
                "Authorities",
                "Authorities requires at least one entry",
                node.position(),
            ));
        }
        for (index, item) in items.iter().enumerate() {
            let map = self.as_mapping(item, &format!("Authorities[{index}]"))?;
            let scalar_field = |map: &[(ScalarNode, Node)], key: &str| {
                Decoder::entry(map, key)
                    .and_then(|node| node.as_scalar())
                    .filter(|scalar| {
                        !(scalar.plain && matches!(classify_plain(&scalar.text), ScalarKind::Null))
                    })
                    .map(|scalar| scalar.text.trim().to_string())
                    .filter(|text| !text.is_empty())
            };
            let organization = scalar_field(map, "Organization");
            let standards = Decoder::entry(map, "Standards").and_then(Node::as_sequence);
            let (Some(organization), Some(standards)) = (organization, standards) else {
                continue;
            };
            for standard in standards {
                let Some(standard_map) = standard.as_mapping() else {
                    continue;
                };
                let (Some(name), Some(version)) = (
                    scalar_field(standard_map, "Name"),
                    scalar_field(standard_map, "Version"),
                ) else {
                    continue;
                };
                let substandard = scalar_field(standard_map, "Substandard");
                let mut push = |rule_identifier_id, rule_identifier_version| {
                    self.metadata
                        .authorities
                        .push(crate::rule::RuleAuthorityReference {
                            organization: organization.clone(),
                            standard: name.clone(),
                            standard_version: version.clone(),
                            substandard: substandard.clone(),
                            rule_identifier_id,
                            rule_identifier_version,
                        });
                };
                let references = Decoder::entry(standard_map, "References")
                    .and_then(Node::as_sequence)
                    .filter(|references| !references.is_empty());
                match references {
                    Some(references) => {
                        for reference in references {
                            let identifier = reference
                                .as_mapping()
                                .and_then(|map| Decoder::entry(map, "Rule Identifier"))
                                .and_then(Node::as_mapping);
                            match identifier {
                                Some(identifier) => push(
                                    scalar_field(identifier, "Id"),
                                    scalar_field(identifier, "Version"),
                                ),
                                None => push(None, None),
                            }
                        }
                    }
                    None => push(None, None),
                }
            }
        }
        Ok(())
    }

    /// The fixed-schema shape of the recognized-but-unsupported
    /// `Entities` scope alternative: a mapping with `Include` and/or
    /// `Exclude`, each a nonempty list of strings matching the pinned
    /// `PascalCases` definition.
    fn decode_scope_alternative(&self, node: &Node, path: &str) -> Result<(), Reject> {
        let map = self.as_mapping(node, path)?;
        let kind = "Entities";
        if map.is_empty() {
            return Err(Reject::at(
                path,
                "Entities requires Include or Exclude",
                node.position(),
            ));
        }
        for (key, value) in map {
            let key_path = format!("{path}.{}", key.text);
            match key.text.as_str() {
                "Include" | "Exclude" => {}
                other => {
                    return Err(Reject::at(
                        &key_path,
                        format!("unknown {kind} key {other:?}"),
                        value.position(),
                    ));
                }
            }
            let items = self.as_sequence(value, &key_path)?;
            if items.is_empty() {
                return Err(Reject::at(
                    &key_path,
                    "an explicit empty entity list is invalid",
                    value.position(),
                ));
            }
            for (index, item) in items.iter().enumerate() {
                let item_path = format!("{key_path}[{index}]");
                let text = string_value(self.scalar(item, &item_path)?, &item_path)?;
                if !is_entity_name(text) {
                    return Err(Reject::at(
                        &item_path,
                        format!("{text:?} is not a valid {kind} name"),
                        item.position(),
                    ));
                }
            }
        }
        Ok(())
    }

    /// The pinned `const: true`/`enum: [true]` keys admit only a plain
    /// YAML boolean true.
    fn require_true(&self, node: &Node, path: &str) -> Result<(), Reject> {
        let scalar = self.scalar(node, path)?;
        if !scalar.plain || !matches!(scalar.text.as_str(), "true" | "True" | "TRUE") {
            return Err(Reject::at(
                path,
                "the value must be the boolean true",
                node.position(),
            ));
        }
        Ok(())
    }

    /// A plain YAML boolean — the adopted `include_split_datasets`
    /// shape accepts `true` or `false`; quoted or non-boolean values
    /// are shape errors.
    fn plain_bool(&self, node: &Node, path: &str) -> Result<bool, Reject> {
        let scalar = self.scalar(node, path)?;
        let value = if scalar.plain {
            match scalar.text.as_str() {
                "true" | "True" | "TRUE" => Some(true),
                "false" | "False" | "FALSE" => Some(false),
                _ => None,
            }
        } else {
            None
        };
        value.ok_or_else(|| Reject::at(path, "the value must be a plain boolean", node.position()))
    }

    /// A `minus`/`intersect` operand: a literal string sequence —
    /// `allow_null` omits null items, which never match — or a `$id`
    /// scalar naming an earlier operation's list/set result.
    /// `Err` for any other shape; the `$id` registry validates the
    /// reference next.
    fn decode_list_operand(
        &mut self,
        node: &Node,
        path: &str,
        allow_null: bool,
    ) -> Result<ListOperand, Reject> {
        match node {
            Node::Sequence { items, .. } => {
                let mut values = Vec::with_capacity(items.len());
                for (index, item) in items.iter().enumerate() {
                    let item_path = format!("{path}[{index}]");
                    let scalar = self.scalar(item, &item_path)?;
                    if allow_null
                        && scalar.plain
                        && classify_plain(&scalar.text) == ScalarKind::Null
                    {
                        continue;
                    }
                    values.push(string_value(scalar, &item_path)?.to_string());
                }
                Ok(ListOperand::Values(values.into()))
            }
            Node::Scalar(scalar) => Ok(ListOperand::Operation(
                string_value(scalar, path)?.to_string(),
            )),
            _ => Err(Reject::at(
                path,
                "a list operand must be a string list or a $id reference",
                node.position(),
            )),
        }
    }
    /// The minimal pinned `value` shape shared by every operator: a
    /// non-null scalar or a nonempty homogeneous list of numbers,
    /// strings, or order-spec mappings.
    pub(super) fn validate_value_shape(&self, node: &Node, path: &str) -> Result<(), Reject> {
        match node {
            Node::Mapping { .. } => Err(Reject::at(
                path,
                "a mapping is not a valid operand value",
                node.position(),
            )),
            Node::Scalar(scalar) => {
                if scalar.plain && classify_plain(&scalar.text) == ScalarKind::Null {
                    return Err(Reject::at(
                        path,
                        "a YAML null operand is invalid",
                        node.position(),
                    ));
                }
                Ok(())
            }
            Node::Sequence { items, .. } => {
                if items.is_empty() {
                    return Err(Reject::at(
                        path,
                        "an empty operand list matches more than one schema alternative",
                        node.position(),
                    ));
                }
                // Pinned list types: numbers, strings, or order-spec
                // objects — never mixed and never nested.
                let mut list_kind = "";
                for (index, item) in items.iter().enumerate() {
                    let item_path = format!("{path}[{index}]");
                    let kind = match item {
                        Node::Mapping { .. } => {
                            self.validate_order_spec(item, &item_path)?;
                            "objects"
                        }
                        Node::Sequence { .. } => {
                            return Err(Reject::at(
                                &item_path,
                                "nested lists are not valid operand items",
                                item.position(),
                            ));
                        }
                        Node::Scalar(item_scalar) => {
                            if !item_scalar.plain {
                                "string"
                            } else {
                                match classify_plain(&item_scalar.text) {
                                    ScalarKind::Int | ScalarKind::Float => "number",
                                    ScalarKind::Str => "string",
                                    other => {
                                        return Err(Reject::at(
                                            &item_path,
                                            format!(
                                                "a YAML {:?} scalar is not a valid list item",
                                                other
                                            ),
                                            item.position(),
                                        ));
                                    }
                                }
                            }
                        }
                    };
                    if list_kind.is_empty() {
                        list_kind = kind;
                    } else if list_kind != kind {
                        return Err(Reject::at(
                            &item_path,
                            "list items must share one scalar type",
                            item.position(),
                        ));
                    }
                }
                Ok(())
            }
        }
    }

    fn validate_order_spec(&self, node: &Node, path: &str) -> Result<(), Reject> {
        for (key, value) in self.as_mapping(node, path)? {
            let allowed: &[&str] = match key.text.as_str() {
                // The referenced Operations.id schema admits any string.
                "name" => &[],
                "null_position" => &["first", "last"],
                "order" => &["asc", "dsc"],
                _ => continue,
            };
            let key_path = format!("{path}.{}", key.text);
            let text = string_value(self.scalar(value, &key_path)?, &key_path)?;
            if !allowed.is_empty() && !allowed.contains(&text) {
                return Err(Reject::at(
                    &key_path,
                    format!(
                        "invalid {} value {text:?}; expected one of {allowed:?}",
                        key.text
                    ),
                    value.position(),
                ));
            }
        }
        Ok(())
    }
}

/// Maps an adopted comparison operator name to its operation.
fn comparison_operator(operator: &str) -> Option<Operator> {
    match operator {
        "equal_to" => Some(Operator::EqualTo),
        "not_equal_to" => Some(Operator::NotEqualTo),
        "less_than" => Some(Operator::LessThan),
        "less_than_or_equal_to" => Some(Operator::LessThanOrEqualTo),
        "greater_than" => Some(Operator::GreaterThan),
        "greater_than_or_equal_to" => Some(Operator::GreaterThanOrEqualTo),
        _ => None,
    }
}

/// Which part of each cell an adopted regex operator tests.
#[derive(Clone, Copy)]
enum TargetKind {
    Whole,
    Prefix,
    Suffix,
}

/// Maps an adopted regex operator name to its target part,
/// `fails_on_match` polarity, and case sensitivity. The
/// case-insensitive operators are not in the pinned `Operator.json`
/// but are used by published rules and the pinned guide.
fn regex_operator(operator: &str) -> Option<(TargetKind, bool, bool)> {
    let (kind, fails_on_match, case_insensitive) = match operator {
        "matches_regex" => (TargetKind::Whole, true, false),
        "not_matches_regex" => (TargetKind::Whole, false, false),
        "prefix_matches_regex" => (TargetKind::Prefix, true, false),
        "not_prefix_matches_regex" => (TargetKind::Prefix, false, false),
        "suffix_matches_regex" => (TargetKind::Suffix, true, false),
        "not_suffix_matches_regex" => (TargetKind::Suffix, false, false),
        "matches_regex_case_insensitive" => (TargetKind::Whole, true, true),
        "not_matches_regex_case_insensitive" => (TargetKind::Whole, false, true),
        "prefix_matches_regex_case_insensitive" => (TargetKind::Prefix, true, true),
        "not_prefix_matches_regex_case_insensitive" => (TargetKind::Prefix, false, true),
        "suffix_matches_regex_case_insensitive" => (TargetKind::Suffix, true, true),
        "not_suffix_matches_regex_case_insensitive" => (TargetKind::Suffix, false, true),
        _ => return None,
    };
    Some((kind, fails_on_match, case_insensitive))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StringOperator {
    StartsWith,
    EndsWith,
    LongerThan,
    LongerThanOrEqualTo,
    ShorterThan,
    ShorterThanOrEqualTo,
    EqualToCaseInsensitive,
    NotEqualToCaseInsensitive,
    EqualLength,
    NotEqualLength,
    PrefixEqual,
    PrefixNotEqual,
    SuffixEqual,
    SuffixNotEqual,
    EqualStringPart,
    NotEqualStringPart,
    Contains,
    DoesNotContain,
    ContainsCaseInsensitive,
    DoesNotContainCaseInsensitive,
    IsNotSubstringOf,
    IsTitleCase,
    IsNotTitleCase,
    SplitPartsEqualLength,
    SplitPartsUnequalLength,
}

fn string_operator(operator: &str) -> Option<StringOperator> {
    match operator {
        "starts_with" => Some(StringOperator::StartsWith),
        "ends_with" => Some(StringOperator::EndsWith),
        "longer_than" => Some(StringOperator::LongerThan),
        "longer_than_or_equal_to" => Some(StringOperator::LongerThanOrEqualTo),
        "shorter_than" => Some(StringOperator::ShorterThan),
        "shorter_than_or_equal_to" => Some(StringOperator::ShorterThanOrEqualTo),
        "equal_to_case_insensitive" => Some(StringOperator::EqualToCaseInsensitive),
        "not_equal_to_case_insensitive" => Some(StringOperator::NotEqualToCaseInsensitive),
        "has_equal_length" => Some(StringOperator::EqualLength),
        "has_not_equal_length" => Some(StringOperator::NotEqualLength),
        "prefix_equal_to" => Some(StringOperator::PrefixEqual),
        "prefix_not_equal_to" => Some(StringOperator::PrefixNotEqual),
        "suffix_equal_to" => Some(StringOperator::SuffixEqual),
        "suffix_not_equal_to" => Some(StringOperator::SuffixNotEqual),
        "equals_string_part" => Some(StringOperator::EqualStringPart),
        "does_not_equal_string_part" => Some(StringOperator::NotEqualStringPart),
        "contains" => Some(StringOperator::Contains),
        "does_not_contain" => Some(StringOperator::DoesNotContain),
        "contains_case_insensitive" => Some(StringOperator::ContainsCaseInsensitive),
        "does_not_contain_case_insensitive" => Some(StringOperator::DoesNotContainCaseInsensitive),
        "is_not_substring_of" => Some(StringOperator::IsNotSubstringOf),
        "is_title_case" => Some(StringOperator::IsTitleCase),
        "is_not_title_case" => Some(StringOperator::IsNotTitleCase),
        "split_parts_have_equal_length" => Some(StringOperator::SplitPartsEqualLength),
        "split_parts_have_unequal_length" => Some(StringOperator::SplitPartsUnequalLength),
        _ => None,
    }
}

fn date_validity_operator(operator: &str) -> Option<DateValidity> {
    match operator {
        "invalid_date" => Some(DateValidity::InvalidDate),
        "is_complete_date" => Some(DateValidity::IsCompleteDate),
        "is_incomplete_date" => Some(DateValidity::IsIncompleteDate),
        _ => None,
    }
}

fn date_comparison_operator(operator: &str) -> Option<Operator> {
    match operator {
        "date_equal_to" => Some(Operator::EqualTo),
        "date_not_equal_to" => Some(Operator::NotEqualTo),
        "date_greater_than" => Some(Operator::GreaterThan),
        "date_greater_than_or_equal_to" => Some(Operator::GreaterThanOrEqualTo),
        "date_less_than" => Some(Operator::LessThan),
        "date_less_than_or_equal_to" => Some(Operator::LessThanOrEqualTo),
        _ => None,
    }
}

/// Maps an adopted presence operator name to its operation.
fn presence_operator(operator: &str) -> Option<PresenceOperator> {
    match operator {
        "exists" => Some(PresenceOperator::Exists),
        "not_exists" => Some(PresenceOperator::NotExists),
        "empty" => Some(PresenceOperator::Empty),
        "non_empty" => Some(PresenceOperator::NonEmpty),
        _ => None,
    }
}

/// Maps an adopted whole-cell membership operator name to its mode.
fn membership_operator(operator: &str) -> Option<MembershipMode> {
    let (negated, case_insensitive) = match operator {
        "is_contained_by" => (false, false),
        "is_not_contained_by" => (true, false),
        "is_contained_by_case_insensitive" => (false, true),
        "is_not_contained_by_case_insensitive" => (true, true),
        _ => return None,
    };
    Some(MembershipMode::Whole {
        negated,
        case_insensitive,
    })
}

/// Maps an adopted affix-membership operator name to its width key
/// (`prefix` or `suffix`), `is_not_contained_by` complement polarity,
/// and case folding. The case-insensitive variants are not in the
/// pinned `Operator.json` but are used by published rules and the
/// pinned guide.
pub(crate) fn affix_membership_operator(operator: &str) -> Option<(&'static str, bool, bool)> {
    match operator {
        "prefix_is_contained_by" => Some(("prefix", false, false)),
        "prefix_is_contained_by_case_insensitive" => Some(("prefix", false, true)),
        "prefix_is_not_contained_by" => Some(("prefix", true, false)),
        "prefix_is_not_contained_by_case_insensitive" => Some(("prefix", true, true)),
        "suffix_is_contained_by" => Some(("suffix", false, false)),
        "suffix_is_contained_by_case_insensitive" => Some(("suffix", false, true)),
        "suffix_is_not_contained_by" => Some(("suffix", true, false)),
        "suffix_is_not_contained_by_case_insensitive" => Some(("suffix", true, true)),
        _ => None,
    }
}

fn table_operator(operator: &str) -> Option<TableOperator> {
    match operator {
        "has_same_values" => Some(TableOperator::HasSameValues { negated: false }),
        "has_different_values" => Some(TableOperator::HasSameValues { negated: true }),
        "is_inconsistent_across_dataset" => Some(TableOperator::InconsistentAcrossDataset),
        "present_on_multiple_rows_within" => Some(TableOperator::MultipleRowsWithin {
            threshold: 1,
            negated: false,
        }),
        "not_present_on_multiple_rows_within" => Some(TableOperator::MultipleRowsWithin {
            threshold: 1,
            negated: true,
        }),
        "is_unique_set" => Some(TableOperator::UniqueSet { negated: false }),
        "is_not_unique_set" => Some(TableOperator::UniqueSet { negated: true }),
        "is_unique_relationship" => Some(TableOperator::UniqueRelationship { negated: false }),
        "is_not_unique_relationship" => Some(TableOperator::UniqueRelationship { negated: true }),
        _ => None,
    }
}

/// Maps an adopted whole-table set/ordering operator name.
fn table_set_operator(operator: &str) -> Option<TableSetOperator> {
    match operator {
        "not_contains_all" => Some(TableSetOperator::NotContainsAll),
        "contains_all" => Some(TableSetOperator::ContainsAll),
        "shares_no_elements_with" => Some(TableSetOperator::SharesNoElementsWith),
        "shares_at_least_one_element_with" => Some(TableSetOperator::SharesAtLeastOneElementWith),
        "shares_exactly_one_element_with" => Some(TableSetOperator::SharesExactlyOneElementWith),
        "is_not_ordered_subset_of" => Some(TableSetOperator::IsNotOrderedSubsetOf),
        "is_ordered_subset_of" => Some(TableSetOperator::IsOrderedSubsetOf),
        _ => None,
    }
}

#[derive(Clone, Copy)]
pub(crate) enum AdjacentKind {
    Next,
    Empty,
}

pub(crate) fn adjacent_operator(operator: &str) -> Option<AdjacentKind> {
    match operator {
        "does_not_have_next_corresponding_record" | "has_next_corresponding_record" => {
            Some(AdjacentKind::Next)
        }
        "empty_within_except_last_row" | "non_empty_within_except_last_row" => {
            Some(AdjacentKind::Empty)
        }
        _ => None,
    }
}

#[derive(Clone, Copy)]
enum EnumeratedKind {
    Inconsistent,
    NotIn,
}

fn enumerated_operator(operator: &str) -> Option<EnumeratedKind> {
    match operator {
        "inconsistent_enumerated_columns" => Some(EnumeratedKind::Inconsistent),
        "not_in_enumerated_columns" => Some(EnumeratedKind::NotIn),
        _ => None,
    }
}

/// `Use Case` validation shared by the YAML `Scope` decoder and a
/// code-built [`Scope`](crate::Scope): every item is a known token
/// (surrounding whitespace is ignored), and an explicit empty list is
/// invalid — a missing input is bypassed, never a valid empty list.
pub(crate) fn parse_use_cases<'a>(
    items: impl IntoIterator<Item = &'a str>,
    path: &str,
    position: Option<(usize, usize)>,
) -> Result<Vec<UseCase>, Reject> {
    let reject = |message: String| Reject {
        message,
        path: Some(path.to_string()),
        position,
    };
    let cases = items
        .into_iter()
        .map(|item| {
            UseCase::parse(item).ok_or_else(|| {
                reject(format!(
                    "invalid Use Case {item:?}; expected INDH, PROD, NONCLIN, or ANALYSIS"
                ))
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    if cases.is_empty() {
        return Err(reject(
            "an explicit empty Use Case list is invalid".to_string(),
        ));
    }
    Ok(cases)
}

fn is_published_id(text: &str) -> bool {
    let Some(rest) = text.strip_prefix("CORE-") else {
        return false;
    };
    rest.len() == 6 && rest.chars().all(|c| c.is_ascii_digit())
}

/// The pinned `PascalCases` item pattern `^[A-Z]([a-z]+[A-Z]?)*$`: an
/// uppercase ASCII start, then ASCII letters only, with no two
/// adjacent uppercase — each group's optional capital is always
/// followed by a lowercase group or the end.
fn is_entity_name(text: &str) -> bool {
    let bytes = text.as_bytes();
    let Some((first, rest)) = bytes.split_first() else {
        return false;
    };
    first.is_ascii_uppercase()
        && rest.iter().all(|b| b.is_ascii_alphabetic())
        && !bytes
            .windows(2)
            .any(|w| w[0].is_ascii_uppercase() && w[1].is_ascii_uppercase())
}
