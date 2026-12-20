//! YAML `Check` decoding into typed check trees.

use super::*;

fn is_qualified_column_form(text: &str) -> bool {
    let Some((prefix, variable)) = text.split_once('.') else {
        return false;
    };
    if prefix == "RELREC" {
        for placeholder in ["**", "__"] {
            if let Some(suffix) = variable.strip_prefix(placeholder) {
                return !suffix.is_empty()
                    && suffix.len() <= 6
                    && suffix
                        .chars()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
            }
        }
    }
    !variable.contains('.')
        && name_form(prefix) == NameForm::Plain
        && matches!(name_form(variable), NameForm::Plain | NameForm::Prefixed)
}

fn decode_name_ref(decoder: &Decoder, node: &Node, path: &str) -> Result<NameRef, Reject> {
    let text = scalar_text(decoder, node, path)?;
    match name_form(&text) {
        NameForm::Plain | NameForm::Prefixed | NameForm::Dollar | NameForm::MetaVariable => {
            Ok(NameRef::classify(text))
        }
        NameForm::Invalid
            if text == "define.xml"
                || text == "file_tag_name"
                || is_qualified_column_form(&text) =>
        {
            Ok(NameRef::Column(text))
        }
        NameForm::Invalid => Err(Reject::at(
            path,
            format!("{text:?} is not a canonical variable name"),
            node.position(),
        )),
    }
}

fn decode_comparison_operand(
    decoder: &Decoder,
    node: &Node,
    path: &str,
    literal: bool,
) -> Result<ComparisonOperand, Reject> {
    let scalar = decoder.scalar(node, path)?;
    if scalar.plain {
        match classify_plain(&scalar.text) {
            ScalarKind::Null => {
                return Err(Reject::at(
                    path,
                    "a YAML null operand is invalid",
                    scalar.position(),
                ));
            }
            ScalarKind::Bool => {
                return Ok(ComparisonOperand::Boolean(
                    bool_value(scalar, path)
                        .map_err(|reject| Reject::at(path, reject.message, scalar.position()))?,
                ));
            }
            ScalarKind::Int => {
                let value = parse_yaml_int(&scalar.text).ok_or_else(|| {
                    Reject::at(
                        path,
                        "integer operands must fit the Int64 range",
                        scalar.position(),
                    )
                })?;
                return Ok(ComparisonOperand::Integer(value));
            }
            ScalarKind::Float => {
                let value = match scalar.text.as_str() {
                    ".inf" | ".Inf" | ".INF" | "+.inf" | "+.Inf" | "+.INF" => f64::INFINITY,
                    "-.inf" | "-.Inf" | "-.INF" => f64::NEG_INFINITY,
                    ".nan" | ".NaN" | ".NAN" => f64::NAN,
                    _ => scalar.text.parse::<f64>().map_err(|_| {
                        Reject::at(
                            path,
                            format!("{:?} is not a valid float", scalar.text),
                            scalar.position(),
                        )
                    })?,
                };
                if value.is_finite() {
                    return Ok(ComparisonOperand::DecimalLiteral {
                        text: scalar.text.clone(),
                        value,
                    });
                }
                return Ok(ComparisonOperand::Float(value));
            }
            ScalarKind::Str => {}
        }
    }
    if literal {
        return Ok(ComparisonOperand::Text(scalar.text.clone()));
    }
    match name_form(&scalar.text) {
        NameForm::Plain | NameForm::Prefixed | NameForm::MetaVariable => {
            Ok(ComparisonOperand::Column(scalar.text.clone()))
        }
        NameForm::Dollar => Ok(ComparisonOperand::Operation(scalar.text.clone())),
        NameForm::Invalid if is_qualified_column_form(&scalar.text) => {
            Ok(ComparisonOperand::Column(scalar.text.clone()))
        }
        NameForm::Invalid => Err(Reject::at(
            path,
            format!("{:?} is not a canonical variable name", scalar.text),
            scalar.position(),
        )),
    }
}

fn decode_membership_values(
    decoder: &mut Decoder,
    node: &Node,
    path: &str,
    literal: bool,
    metadata: Option<MetadataRuleKind>,
) -> Result<Option<MembershipValues>, Reject> {
    decoder.validate_value_shape(node, path)?;
    match node {
        Node::Sequence { items, .. } => {
            let message = match items.first() {
                Some(Node::Mapping { .. }) => Some("order-spec membership lists are not supported"),
                Some(Node::Scalar(first))
                    if first.plain
                        && matches!(
                            classify_plain(&first.text),
                            ScalarKind::Int | ScalarKind::Float
                        ) =>
                {
                    Some("numeric membership lists are not supported")
                }
                _ => None,
            };
            if let Some(message) = message {
                decoder.flag(path, message, node.position());
                return Ok(None);
            }
            let values = items
                .iter()
                .enumerate()
                .map(|(index, item)| scalar_text(decoder, item, &format!("{path}[{index}]")))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Some(MembershipValues::Fixed(values)))
        }
        Node::Scalar(scalar) if !literal && name_form(&scalar.text) == NameForm::Dollar => {
            Ok(Some(MembershipValues::Operation(scalar.text.clone())))
        }
        Node::Scalar(scalar)
            if !literal && metadata.is_some_and(|kind| kind.has_text_list_input(&scalar.text)) =>
        {
            Ok(Some(MembershipValues::MetadataList(scalar.text.clone())))
        }
        _ => Err(Reject::at(
            path,
            "a membership value must be a list or an unflagged operation reference",
            node.position(),
        )),
    }
}

/// Decodes the group-order leaves. `is_not_ordered_set` reads its
/// group columns from `value` — a column name or a nonempty list.
/// `target_is_not_sorted_by` reads group columns from `within` and
/// its strict sort spec from `value`: a nonempty list of
/// `{name, sort_order, null_position?}` mappings, plus an optional
/// capture `regex`. The IR represents only the strict incremental
/// form, so a missing or false `strict_incremental_ordering` is a
/// rejection rather than a silently changed meaning.
fn decode_order_leaf(
    decoder: &mut Decoder,
    map: &[(crate::rule::yaml::ScalarNode, Node)],
    _node: &Node,
    path: &str,
    operator: &str,
) -> Result<TypedCheck, Reject> {
    let sorted_by = matches!(operator, "target_is_sorted_by" | "target_is_not_sorted_by");
    let ordered_by = matches!(operator, "is_ordered_by" | "is_not_ordered_by");
    for (key, value) in map {
        let allowed = matches!(key.text.as_str(), "name" | "operator")
            || (ordered_by && key.text == "order")
            || (!sorted_by && !ordered_by && key.text == "value")
            || (sorted_by
                && matches!(
                    key.text.as_str(),
                    "value" | "within" | "regex" | "strict_incremental_ordering"
                ));
        if !allowed {
            return Err(Reject::at(
                &format!("{path}.{}", key.text),
                format!("order operator {operator:?} takes no {:?} key", key.text),
                value.position(),
            ));
        }
    }
    let name_node = decoder.required(map, "name", path)?;
    let name = decode_table_column_name(decoder, name_node, &format!("{path}.name"))?;
    if ordered_by {
        let order_path = format!("{path}.order");
        let order_node = decoder.required(map, "order", path)?;
        let text = scalar_text(decoder, order_node, &order_path)?;
        let descending = match text.as_str() {
            "asc" => false,
            "dsc" => true,
            _ => {
                return Err(Reject::at(
                    &order_path,
                    format!("{text:?} is not a row order"),
                    order_node.position(),
                ));
            }
        };
        return Ok(TypedCheck::TableCheck(WholeTableCheck::Order(OrderCheck {
            name,
            within: Vec::new(),
            mode: OrderMode::OrderedSet { descending },
            negated: operator == "is_not_ordered_by",
        })));
    }
    let group_key = if sorted_by { "within" } else { "value" };
    let group_node = decoder.required(map, group_key, path)?;
    let within = decode_order_columns(decoder, group_node, &format!("{path}.{group_key}"))?;
    if !sorted_by {
        return Ok(TypedCheck::TableCheck(WholeTableCheck::Order(OrderCheck {
            name,
            within,
            mode: OrderMode::OrderedSet { descending: false },
            negated: operator == "is_not_ordered_set",
        })));
    }
    let value_path = format!("{path}.value");
    let value_node = decoder.required(map, "value", path)?;
    let items = decoder.as_sequence(value_node, &value_path)?;
    if items.is_empty() {
        return Err(Reject::at(
            &value_path,
            "expected a non-empty sequence",
            value_node.position(),
        ));
    }
    let mut value = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let item_path = format!("{value_path}[{index}]");
        let entries = decoder.as_mapping(item, &item_path)?;
        let mut key_name = None;
        let mut descending = None;
        let mut nulls_first = false;
        for (key, entry) in entries {
            let entry_path = format!("{item_path}.{}", key.text);
            match key.text.as_str() {
                "name" => {
                    key_name = Some(decode_table_column_name(decoder, entry, &entry_path)?);
                }
                "sort_order" => {
                    let text = scalar_text(decoder, entry, &entry_path)?;
                    descending = Some(match text.as_str() {
                        "asc" => false,
                        "desc" => true,
                        _ => {
                            return Err(Reject::at(
                                &entry_path,
                                format!("{text:?} is not a sort order"),
                                entry.position(),
                            ));
                        }
                    });
                }
                "null_position" => {
                    let text = scalar_text(decoder, entry, &entry_path)?;
                    nulls_first = match text.as_str() {
                        "first" => true,
                        "last" => false,
                        _ => {
                            return Err(Reject::at(
                                &entry_path,
                                format!("{text:?} is not a null position"),
                                entry.position(),
                            ));
                        }
                    };
                }
                other => {
                    return Err(Reject::at(
                        &entry_path,
                        format!("unknown sort key {other:?}"),
                        entry.position(),
                    ));
                }
            }
        }
        let Some(key_name) = key_name else {
            return Err(Reject::at(
                &format!("{item_path}.name"),
                "required key \"name\" is missing",
                item.position(),
            ));
        };
        let Some(descending) = descending else {
            return Err(Reject::at(
                &format!("{item_path}.sort_order"),
                "required key \"sort_order\" is missing",
                item.position(),
            ));
        };
        value.push(SortKey {
            name: key_name,
            descending,
            nulls_first,
        });
    }
    let mut regex = None;
    if let Some(regex_node) = Decoder::entry(map, "regex") {
        let regex_path = format!("{path}.regex");
        let pattern_text = scalar_text(decoder, regex_node, &regex_path)?;
        let pattern = match Pattern::compile_search(&pattern_text) {
            Ok(pattern) => pattern,
            Err(PatternError::Invalid(message)) | Err(PatternError::Unsupported(message)) => {
                return Err(Reject::at(&regex_path, message, regex_node.position()));
            }
        };
        if !pattern.has_capture() {
            return Err(Reject::at(
                &regex_path,
                format!("a regular expression for {operator} must contain a capture group"),
                regex_node.position(),
            ));
        }
        regex = Some(Arc::new(pattern));
    }
    // Validate every operand above first so malformed shapes remain
    // errors; the boolean flag then selects strict or non-strict
    // evaluation, defaulting to the non-strict form when absent.
    let flag_path = format!("{path}.strict_incremental_ordering");
    let strict_flag = match Decoder::entry(map, "strict_incremental_ordering") {
        Some(flag_node) => bool_value(decoder.scalar(flag_node, &flag_path)?, &flag_path)
            .map_err(|reject| Reject::at(&flag_path, reject.message, flag_node.position()))?,
        None => false,
    };
    Ok(TypedCheck::TableCheck(WholeTableCheck::Order(OrderCheck {
        name,
        within,
        mode: OrderMode::TargetSortedBy {
            value,
            regex,
            strict_incremental_ordering: strict_flag,
        },
        negated: operator == "target_is_not_sorted_by",
    })))
}

/// A column reference or nonempty ordered list of them — the
/// `value` of `is_not_ordered_set` and the `within` of
/// `target_is_not_sorted_by`.
fn decode_order_columns(decoder: &Decoder, node: &Node, path: &str) -> Result<Vec<String>, Reject> {
    match node {
        Node::Sequence { items, .. } => {
            if items.is_empty() {
                return Err(Reject::at(
                    path,
                    "expected a non-empty sequence",
                    node.position(),
                ));
            }
            let mut names = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                names.push(decode_table_column_name(
                    decoder,
                    item,
                    &format!("{path}[{index}]"),
                )?);
            }
            Ok(names)
        }
        _ => Ok(vec![decode_table_column_name(decoder, node, path)?]),
    }
}

fn decode_table_column_name(decoder: &Decoder, node: &Node, path: &str) -> Result<String, Reject> {
    let text = scalar_text(decoder, node, path)?;
    // `file_tag_name` is the STF metadata namespace name of the
    // `STF Metadata Check` file-tag leaves. The IR is unbound — the
    // leaf carries the name structurally and the binder resolves it
    // against the STF namespace rather than a dataset schema, so the
    // decoder accepts it alongside the canonical dataset forms.
    if matches!(
        name_form(&text),
        NameForm::Plain | NameForm::Prefixed | NameForm::MetaVariable
    ) || is_qualified_column_form(&text)
        || text == "file_tag_name"
    {
        Ok(text)
    } else {
        Err(Reject::at(
            path,
            format!("{text:?} is not a canonical variable name"),
            node.position(),
        ))
    }
}

/// One column-only operand of an adjacent-row leaf. A scalar with a
/// recognized operation/metavariable or match-qualified form is not a
/// malformed column name: the adjacent leaf has no typed consumer for
/// it, so it is flagged unsupported and the leaf is left unadopted.
fn decode_adjacent_column_name(
    decoder: &mut Decoder,
    node: &Node,
    path: &str,
) -> Result<Option<String>, Reject> {
    let text = scalar_text(decoder, node, path)?;
    match name_form(&text) {
        NameForm::Plain | NameForm::Prefixed => Ok(Some(text)),
        NameForm::Dollar | NameForm::MetaVariable => {
            decoder.flag(
                path,
                format!("name form {text:?} is not in the adopted subset"),
                node.position(),
            );
            Ok(None)
        }
        NameForm::Invalid if is_qualified_column_form(&text) => {
            decoder.flag(
                path,
                format!("name form {text:?} is not in the adopted subset"),
                node.position(),
            );
            Ok(None)
        }
        NameForm::Invalid => Err(Reject::at(
            path,
            format!("{text:?} is not a canonical variable name"),
            node.position(),
        )),
    }
}

fn decode_table_columns(decoder: &Decoder, node: &Node, path: &str) -> Result<Vec<String>, Reject> {
    match node {
        Node::Sequence { items, .. } => {
            let mut values = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                values.push(decode_table_column_name(
                    decoder,
                    item,
                    &format!("{path}[{index}]"),
                )?);
            }
            Ok(values)
        }
        Node::Scalar(_) => Ok(vec![decode_table_column_name(decoder, node, path)?]),
        Node::Mapping { .. } => Err(Reject::at(
            path,
            "table operand columns must be a name or sequence of names",
            node.position(),
        )),
    }
}

fn decode_table_leaf(
    decoder: &Decoder,
    map: &[(crate::rule::yaml::ScalarNode, Node)],
    path: &str,
    operator_name: &str,
    literal: bool,
) -> Result<Option<TypedCheck>, Reject> {
    let Some(mut operator) = table_operator(operator_name) else {
        return Ok(None);
    };
    if literal {
        return Err(Reject::at(
            &format!("{path}.value_is_literal"),
            format!("table operator {operator_name:?} takes no value_is_literal key"),
            map.first()
                .map(|(_, node)| node.position())
                .unwrap_or((0, 0)),
        ));
    }
    for (key, value) in map {
        let allowed = matches!(key.text.as_str(), "name" | "operator" | "value")
            || (matches!(operator, TableOperator::MultipleRowsWithin { .. })
                && key.text == "within")
            || (operator == TableOperator::InconsistentAcrossDataset
                && matches!(
                    key.text.as_str(),
                    "where_populated" | "where_populated_columns"
                ));
        if !allowed {
            return Err(Reject::at(
                &format!("{path}.{}", key.text),
                format!(
                    "table operator {operator_name:?} takes no {:?} key",
                    key.text
                ),
                value.position(),
            ));
        }
    }
    let name_node = decoder.required(map, "name", path)?;
    let name = decode_table_column_name(decoder, name_node, &format!("{path}.name"))?;
    if operator == TableOperator::InconsistentAcrossDataset {
        decoder.required(map, "value", &format!("{path}.value"))?;
    }
    let mut values = Vec::new();
    let value_present = Decoder::entry(map, "value").is_some();
    match Decoder::entry(map, "value") {
        Some(value_node) if matches!(operator, TableOperator::HasSameValues { .. }) => {
            return Err(Reject::at(
                &format!("{path}.value"),
                format!("table operator {operator_name:?} takes no value operand"),
                value_node.position(),
            ));
        }
        Some(value_node) if matches!(operator, TableOperator::MultipleRowsWithin { .. }) => {
            let value_path = format!("{path}.value");
            let scalar = decoder.scalar(value_node, &value_path)?;
            let parsed = if scalar.plain && classify_plain(&scalar.text) == ScalarKind::Int {
                parse_yaml_int(&scalar.text).filter(|parsed| *parsed >= 1)
            } else {
                None
            }
            .ok_or_else(|| {
                Reject::at(
                    &value_path,
                    "\"value\" must be a positive integer threshold",
                    value_node.position(),
                )
            })?;
            let TableOperator::MultipleRowsWithin { threshold, .. } = &mut operator else {
                unreachable!()
            };
            *threshold = parsed as u64;
        }
        Some(value_node) => {
            values = decode_table_columns(decoder, value_node, &format!("{path}.value"))?;
            if operator == TableOperator::InconsistentAcrossDataset && values.is_empty() {
                return Err(Reject::at(
                    &format!("{path}.value"),
                    "expected a non-empty sequence",
                    value_node.position(),
                ));
            }
        }
        None => {}
    }
    if values.is_empty()
        && (matches!(operator, TableOperator::UniqueRelationship { .. })
            || (matches!(operator, TableOperator::UniqueSet { .. }) && value_present))
    {
        return Err(Reject::at(
            &format!("{path}.value"),
            format!("table operator {operator_name:?} requires a non-empty key sequence"),
            map.first()
                .map(|(_, node)| node.position())
                .unwrap_or((0, 0)),
        ));
    }
    if matches!(operator, TableOperator::MultipleRowsWithin { .. }) {
        let within_node = decoder.required(map, "within", &format!("{path}.within"))?;
        values.push(decode_table_column_name(
            decoder,
            within_node,
            &format!("{path}.within"),
        )?);
    }
    let mut populated = false;
    let mut populated_columns = Vec::new();
    if operator == TableOperator::InconsistentAcrossDataset {
        if let Some(node) = Decoder::entry(map, "where_populated") {
            let key_path = format!("{path}.where_populated");
            populated = bool_value(decoder.scalar(node, &key_path)?, &key_path)?;
        }
        if let Some(node) = Decoder::entry(map, "where_populated_columns") {
            let columns_path = format!("{path}.where_populated_columns");
            match node {
                Node::Sequence { items, .. } if !items.is_empty() => {
                    populated_columns = decode_table_columns(decoder, node, &columns_path)?;
                }
                _ => {
                    return Err(Reject::at(
                        &columns_path,
                        "where_populated_columns must be a non-empty sequence",
                        node.position(),
                    ));
                }
            }
        }
    }
    Ok(Some(TypedCheck::TableCheck(WholeTableCheck::Columns(
        if operator == TableOperator::InconsistentAcrossDataset {
            ColumnsTableCheck::inconsistent(name, values, populated, populated_columns)
        } else {
            ColumnsTableCheck::new(operator, name, values)
        },
    ))))
}

fn decode_table_set_leaf(
    decoder: &Decoder,
    map: &[(crate::rule::yaml::ScalarNode, Node)],
    path: &str,
    operator_name: &str,
    literal: bool,
) -> Result<Option<TypedCheck>, Reject> {
    let Some(operator) = table_set_operator(operator_name) else {
        return Ok(None);
    };
    for (key, value) in map {
        if !matches!(
            key.text.as_str(),
            "name" | "operator" | "value" | "value_is_literal"
        ) {
            return Err(Reject::at(
                &format!("{path}.{}", key.text),
                format!(
                    "table set operator {operator_name:?} takes no {:?} key",
                    key.text
                ),
                value.position(),
            ));
        }
    }
    let name_node = decoder.required(map, "name", path)?;
    let name_path = format!("{path}.name");
    let raw_name = scalar_text(decoder, name_node, &name_path)?;
    let value_node = decoder.required(map, "value", path)?;
    let value_path = format!("{path}.value");
    // A collection leaf — the whole-schema set/ordering test of a
    // Variable Metadata Check: `variable_name` or a `$id` name
    // against a scalar `$id` value, decoded before the column path
    // so the `$`-forms are not read as column references. The IR is
    // unbound and the shape is syntactic, so no rule-type gate
    // applies here.
    if !literal
        && let Node::Scalar(scalar) = value_node
        && (raw_name == "variable_name" || name_form(&raw_name) == NameForm::Dollar)
    {
        let right = string_value(scalar, &value_path)?;
        if name_form(right) == NameForm::Dollar {
            let left = (raw_name != "variable_name").then_some(raw_name);
            return Ok(Some(TypedCheck::MetadataCollection(
                MetadataCollectionLeaf {
                    operator,
                    left,
                    right: right.to_string(),
                },
            )));
        }
    }
    let name = decode_table_column_name(decoder, name_node, &name_path)?;
    let right = match value_node {
        Node::Sequence { items, .. } => {
            let mut values = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                values.push(scalar_text(
                    decoder,
                    item,
                    &format!("{value_path}[{index}]"),
                )?);
            }
            TableSetOperand::Values(values.into())
        }
        Node::Scalar(scalar) => {
            let text = string_value(scalar, &value_path)?;
            if matches!(
                operator,
                crate::check::table_checks::TableSetOperator::NotContainsAll
                    | crate::check::table_checks::TableSetOperator::ContainsAll
            ) || literal
            {
                return Err(Reject::at(
                    &value_path,
                    format!("operator {operator_name:?} requires a list of strings"),
                    value_node.position(),
                ));
            }
            if name_form(text) == NameForm::Dollar {
                return Err(Reject::at(
                    &value_path,
                    "operation-valued table set operands are not yet represented in the typed IR",
                    value_node.position(),
                ));
            }
            if matches!(
                name_form(text),
                NameForm::Plain | NameForm::Prefixed | NameForm::MetaVariable
            ) || is_qualified_column_form(text)
            {
                TableSetOperand::Column(text.to_string())
            } else {
                return Err(Reject::at(
                    &value_path,
                    format!("{text:?} is not a canonical variable name"),
                    value_node.position(),
                ));
            }
        }
        Node::Mapping { .. } => {
            return Err(Reject::at(
                &value_path,
                format!("operator {operator_name:?} requires a list or column operand"),
                value_node.position(),
            ));
        }
    };
    Ok(Some(TypedCheck::TableCheck(WholeTableCheck::Set(
        TableSetCheck {
            operator,
            name,
            right,
        },
    ))))
}

fn decode_positive_width(
    decoder: &Decoder,
    node: &Node,
    width_path: &str,
    key: &str,
) -> Result<usize, Reject> {
    let scalar = decoder.scalar(node, width_path)?;
    let width = (scalar.plain && classify_plain(&scalar.text) == ScalarKind::Int)
        .then(|| parse_yaml_int(&scalar.text))
        .flatten()
        .and_then(|value| usize::try_from(value).ok())
        .and_then(|width| crate::check::string_checks::positive_width(width).ok());
    width.ok_or_else(|| {
        Reject::at(
            width_path,
            format!("{key} must be a positive integer"),
            node.position(),
        )
    })
}

/// [`decode_string_operand`] lenient about plain numeric scalars: a
/// converted string-part operand reads every scalar by spelling, so
/// `value: 123` is the literal text `"123"` rather than a type error.
fn decode_string_operand_lenient(
    decoder: &Decoder,
    node: &Node,
    path: &str,
    literal: bool,
) -> Result<StringOperand, Reject> {
    let scalar = decoder.scalar(node, path)?;
    if literal || (scalar.plain && classify_plain(&scalar.text) != ScalarKind::Str) {
        return Ok(StringOperand::Literal(scalar.text.clone()));
    }
    decode_string_operand(decoder, node, path, literal)
}

fn decode_string_operand(
    decoder: &Decoder,
    node: &Node,
    path: &str,
    literal: bool,
) -> Result<StringOperand, Reject> {
    let scalar = decoder.scalar(node, path)?;
    let text = string_value(scalar, path)?;
    if literal {
        return Ok(StringOperand::Literal(text.to_string()));
    }
    match name_form(text) {
        NameForm::Dollar => Ok(StringOperand::Metadata(text.to_string())),
        NameForm::Plain | NameForm::Prefixed | NameForm::MetaVariable => {
            Ok(StringOperand::Column(text.to_string()))
        }
        NameForm::Invalid if is_qualified_column_form(text) => {
            Ok(StringOperand::Column(text.to_string()))
        }
        NameForm::Invalid => Ok(StringOperand::Literal(text.to_string())),
    }
}

/// The operand of the case-insensitive equality leaves. Canonical
/// column operands stay implemented; reference-shaped and metavariable
/// text is recognized but outside the adopted subset, while arbitrary
/// unflagged noncanonical text is malformed rather than a silent
/// literal. `value_is_literal: true` is the one literal-text form.
fn decode_case_insensitive_operand(
    decoder: &mut Decoder,
    node: &Node,
    path: &str,
    literal: bool,
) -> Result<Option<StringOperand>, Reject> {
    let scalar = decoder.scalar(node, path)?;
    let text = string_value(scalar, path)?;
    if literal {
        return Ok(Some(StringOperand::Literal(text.to_string())));
    }
    match name_form(text) {
        NameForm::Dollar => Ok(Some(StringOperand::Metadata(text.to_string()))),
        NameForm::MetaVariable => {
            decoder.flag(
                path,
                format!("operand reference {text:?} is not in the adopted subset"),
                node.position(),
            );
            Ok(None)
        }
        NameForm::Plain | NameForm::Prefixed => Ok(Some(StringOperand::Column(text.to_string()))),
        NameForm::Invalid if is_qualified_column_form(text) => {
            Ok(Some(StringOperand::Column(text.to_string())))
        }
        NameForm::Invalid => Err(Reject::at(
            path,
            format!("{text:?} is not a canonical variable name"),
            node.position(),
        )),
    }
}

fn decode_check_leaf(
    decoder: &mut Decoder,
    map: &[(crate::rule::yaml::ScalarNode, Node)],
    node: &Node,
    path: &str,
    metadata: Option<MetadataRuleKind>,
    operations: &[TypedOperation],
    format: super::super::RuleFormat,
) -> Result<Option<TypedCheck>, Reject> {
    let operator = required_text(decoder, map, "operator", path)?;
    let literal = match Decoder::entry(map, "value_is_literal") {
        Some(node) => {
            decoder.require_true(node, &format!("{path}.value_is_literal"))?;
            true
        }
        None => false,
    };
    // `value_is_literal` and `value_is_reference` are schema-pinned keys
    // consumed here: the literal flag already drives operand decoding,
    // and the reference flag rewrites exactly the Child-match
    // `IDVARVAL`/`IDVAR` comparison leaf into the virtual mismatch
    // column's presence test — any other use is not adoptable. Both
    // are filtered out of the operator key validation below.
    let value_is_reference = match Decoder::entry(map, "value_is_reference") {
        Some(node) => {
            decoder.require_true(node, &format!("{path}.value_is_reference"))?;
            true
        }
        None => false,
    };
    let original_map = map;
    let filtered: Vec<(crate::rule::yaml::ScalarNode, Node)> = map
        .iter()
        .filter(|(key, _)| !matches!(key.text.as_str(), "value_is_literal" | "value_is_reference"))
        .cloned()
        .collect();
    let map = &filtered[..];
    if operator == "from_outcome" {
        // The outcome-column leaf is a simplified-YAML extension. In
        // the CDISC grammar it is recognized only enough to report the
        // operator itself as unsupported; in particular the leaf name
        // is user-chosen physical text rather than a canonical CDISC
        // variable name.
        for (key, value) in original_map {
            let key_path = format!("{path}.{}", key.text);
            match key.text.as_str() {
                "name" => {
                    decoder.scalar(value, &key_path)?;
                }
                "value" => decoder.validate_value_shape(value, &key_path)?,
                "operator" | "value_is_literal" | "value_is_reference" => {}
                "type_insensitive" => decoder.require_true(value, &key_path)?,
                key if crate::rule::yaml::KNOWN_LEAF_KEYS.contains(&key) => {
                    decoder.scalar(value, &key_path)?;
                }
                other => {
                    return Err(Reject::at(
                        &key_path,
                        format!("unknown leaf key {other:?}"),
                        value.position(),
                    ));
                }
            }
        }
        if format == super::super::RuleFormat::Custom {
            let name_node = decoder.required(map, "name", path)?;
            let name = scalar_text(decoder, name_node, &format!("{path}.name"))?;
            for (key, value) in original_map {
                if !matches!(key.text.as_str(), "name" | "operator") {
                    return Err(Reject::at(
                        &format!("{path}.{}", key.text),
                        format!("operator {operator:?} takes only name and operator"),
                        value.position(),
                    ));
                }
            }
            if name.is_empty() || name.starts_with('$') || name.contains('.') {
                return Err(Reject::at(
                    &format!("{path}.name"),
                    format!(
                        "user outcome column {name:?} must be an unqualified column name, not an operation reference or qualified column"
                    ),
                    name_node.position(),
                ));
            }
            return Ok(Some(TypedCheck::UserOutcome { name }));
        }
        decoder.required(map, "name", path)?;
        let operator_position = Decoder::entry(map, "operator")
            .map(Node::position)
            .unwrap_or_else(|| node.position());
        decoder.flag(
            &format!("{path}.operator"),
            format!("operator {operator:?} is not supported in CDISC-format rules"),
            operator_position,
        );
        return Ok(None);
    }
    if let Some(enumerated_kind) = enumerated_operator(&operator) {
        let takes_value = matches!(enumerated_kind, crate::rule::yaml::EnumeratedKind::NotIn);
        if !takes_value {
            for operand_key in ["value", "value_is_literal"] {
                if let Some(value) = Decoder::entry(original_map, operand_key) {
                    return Err(Reject::at(
                        &format!("{path}.{operand_key}"),
                        format!("enumerated operator {operator:?} takes no {operand_key:?} key"),
                        value.position(),
                    ));
                }
            }
        }
        for (key, value) in map {
            if key.text == "regex" {
                let key_path = format!("{path}.regex");
                scalar_text(decoder, value, &key_path)?;
                decoder.flag(
                    &key_path,
                    "enumerated regex selection is not in the adopted subset",
                    value.position(),
                );
                continue;
            }
            if key.text == "case_insensitive" {
                let key_path = format!("{path}.case_insensitive");
                bool_value(decoder.scalar(value, &key_path)?, &key_path)
                    .map_err(|reject| Reject::at(&key_path, reject.message, value.position()))?;
                decoder.flag(
                    &key_path,
                    "enumerated case-insensitive selection is not in the adopted subset",
                    value.position(),
                );
                continue;
            }
            let allowed = matches!(key.text.as_str(), "name" | "operator")
                || (takes_value && key.text == "value");
            if !allowed {
                return Err(Reject::at(
                    &format!("{path}.{}", key.text),
                    format!(
                        "enumerated operator {operator:?} takes no {:?} key",
                        key.text
                    ),
                    value.position(),
                ));
            }
        }
        let name_node = decoder.required(map, "name", path)?;
        let name_path = format!("{path}.name");
        let name_text = scalar_text(decoder, name_node, &name_path)?;
        if !matches!(name_form(&name_text), NameForm::Plain | NameForm::Prefixed) {
            return Err(Reject::at(
                &name_path,
                format!("{name_text:?} is not a canonical variable name"),
                name_node.position(),
            ));
        }
        let predicate = match enumerated_kind {
            crate::rule::yaml::EnumeratedKind::Inconsistent => EnumeratedPredicate::Inconsistent,
            crate::rule::yaml::EnumeratedKind::NotIn => {
                let value_node = decoder.required(map, "value", path)?;
                let value_path = format!("{path}.value");
                let text = scalar_text(decoder, value_node, &value_path)?;
                if !literal {
                    match name_form(&text) {
                        NameForm::Plain
                        | NameForm::Prefixed
                        | NameForm::Dollar
                        | NameForm::MetaVariable => {
                            decoder.flag(
                                &value_path,
                                "an unflagged enumerated membership operand is not in the adopted subset",
                                value_node.position(),
                            );
                            return Ok(None);
                        }
                        NameForm::Invalid if is_qualified_column_form(&text) => {
                            decoder.flag(
                                &value_path,
                                "an unflagged enumerated membership operand is not in the adopted subset",
                                value_node.position(),
                            );
                            return Ok(None);
                        }
                        NameForm::Invalid => {
                            return Err(Reject::at(
                                &value_path,
                                format!("{text:?} is not a canonical variable name"),
                                value_node.position(),
                            ));
                        }
                    }
                }
                EnumeratedPredicate::NotIn(text)
            }
        };
        return Ok(Some(TypedCheck::Enumerated {
            name: name_text,
            predicate,
        }));
    }
    if let Some(table) = decode_table_leaf(decoder, map, path, &operator, literal)? {
        return Ok(Some(table));
    }
    if let Some(table_set) = decode_table_set_leaf(decoder, map, path, &operator, literal)? {
        return Ok(Some(table_set));
    }
    if matches!(
        operator.as_str(),
        "is_ordered_set"
            | "is_not_ordered_set"
            | "is_ordered_by"
            | "is_not_ordered_by"
            | "target_is_sorted_by"
            | "target_is_not_sorted_by"
    ) {
        return decode_order_leaf(decoder, map, node, path, &operator).map(Some);
    }
    if let Some(string_op) = string_operator(&operator) {
        if value_is_reference {
            decoder.flag(
                &format!("{path}.value_is_reference"),
                format!("string operator {operator:?} does not support value_is_reference"),
                node.position(),
            );
        }
        let string_part = matches!(
            string_op,
            crate::rule::yaml::StringOperator::NotEqualStringPart
                | crate::rule::yaml::StringOperator::EqualStringPart
        );
        for (key, value) in map {
            if key.text == "type_insensitive" {
                if string_part {
                    continue;
                }
                let key_path = format!("{path}.type_insensitive");
                decoder.require_true(value, &key_path)?;
                decoder.flag(
                    &key_path,
                    format!("string operator {operator:?} does not support type_insensitive"),
                    value.position(),
                );
                continue;
            }
            let split = matches!(
                string_op,
                crate::rule::yaml::StringOperator::SplitPartsEqualLength
                    | crate::rule::yaml::StringOperator::SplitPartsUnequalLength
            );
            let title = matches!(
                string_op,
                crate::rule::yaml::StringOperator::IsTitleCase
                    | crate::rule::yaml::StringOperator::IsNotTitleCase
            );
            let allowed = matches!(key.text.as_str(), "name" | "operator")
                || (matches!(key.text.as_str(), "value" | "value_is_literal") && !split && !title)
                || (split && key.text.as_str() == "separator")
                || (matches!(
                    string_op,
                    crate::rule::yaml::StringOperator::PrefixNotEqual
                        | crate::rule::yaml::StringOperator::PrefixEqual
                ) && key.text == "prefix")
                || (matches!(
                    string_op,
                    crate::rule::yaml::StringOperator::SuffixEqual
                        | crate::rule::yaml::StringOperator::SuffixNotEqual
                ) && key.text == "suffix")
                || (matches!(
                    string_op,
                    crate::rule::yaml::StringOperator::NotEqualStringPart
                        | crate::rule::yaml::StringOperator::EqualStringPart
                ) && key.text == "regex");
            if !allowed {
                return Err(Reject::at(
                    &format!("{path}.{}", key.text),
                    format!("string operator {operator:?} takes no {:?} key", key.text),
                    value.position(),
                ));
            }
        }
        let name_path = format!("{path}.name");
        let name_node = decoder.required(map, "name", &name_path)?;
        let name_ref = decode_name_ref(decoder, name_node, &name_path)?;
        let name_text = match &name_ref {
            NameRef::Column(name) | NameRef::Operation(name) => name.clone(),
        };
        if matches!(
            string_op,
            crate::rule::yaml::StringOperator::IsTitleCase
                | crate::rule::yaml::StringOperator::IsNotTitleCase
                | crate::rule::yaml::StringOperator::SplitPartsEqualLength
                | crate::rule::yaml::StringOperator::SplitPartsUnequalLength
        ) {
            if let Some(flag) = Decoder::entry(original_map, "value_is_literal") {
                return Err(Reject::at(
                    &format!("{path}.value_is_literal"),
                    format!("string operator {operator:?} takes no \"value_is_literal\" key"),
                    flag.position(),
                ));
            }
        }
        if matches!(
            string_op,
            crate::rule::yaml::StringOperator::IsTitleCase
                | crate::rule::yaml::StringOperator::IsNotTitleCase
        ) {
            let predicate = StringPredicate::TitleCase {
                negated: matches!(string_op, crate::rule::yaml::StringOperator::IsNotTitleCase),
            };
            return Ok(Some(TypedCheck::StringCheck(StringCheck::new(
                name_text, predicate,
            ))));
        }
        if matches!(
            string_op,
            crate::rule::yaml::StringOperator::SplitPartsEqualLength
                | crate::rule::yaml::StringOperator::SplitPartsUnequalLength
        ) {
            let separator_path = format!("{path}.separator");
            let separator = match crate::rule::yaml::Decoder::entry(map, "separator") {
                Some(node) => {
                    let scalar = decoder.scalar(node, &separator_path)?;
                    let text = string_value(scalar, &separator_path)?;
                    if text.is_empty() {
                        return Err(Reject::at(
                            &separator_path,
                            "the split separator must be non-empty",
                            node.position(),
                        ));
                    }
                    text.to_string()
                }
                None => "/".to_string(),
            };
            let predicate = StringPredicate::SplitPartsLength {
                separator,
                negated: matches!(
                    string_op,
                    crate::rule::yaml::StringOperator::SplitPartsUnequalLength
                ),
            };
            return Ok(Some(TypedCheck::StringCheck(StringCheck::new(
                name_text, predicate,
            ))));
        }
        let value_path = format!("{path}.value");
        let value_node = decoder.required(map, "value", &value_path)?;
        // `is_not_substring_of` alone adopts a sequence operand: a
        // fixed candidate list, decoded before the scalar extraction
        // every other string operator requires.
        if matches!(
            string_op,
            crate::rule::yaml::StringOperator::IsNotSubstringOf
        ) && let Node::Sequence { items, .. } = value_node
        {
            if items.is_empty() {
                return Err(Reject::at(
                    &value_path,
                    "an empty operand list matches more than one schema alternative",
                    value_node.position(),
                ));
            }
            let mut values = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                values.push(scalar_text(
                    decoder,
                    item,
                    &format!("{value_path}[{index}]"),
                )?);
            }
            let predicate = StringPredicate::NotSubstringOf(SubstringCandidates::Values(Arc::new(
                SortedList::new(values, CaseFold::Sensitive, None),
            )));
            return Ok(Some(TypedCheck::StringCheck(StringCheck::new(
                name_text, predicate,
            ))));
        }
        let scalar = decoder.scalar(value_node, &value_path)?;
        let predicate = match string_op {
            crate::rule::yaml::StringOperator::IsTitleCase
            | crate::rule::yaml::StringOperator::IsNotTitleCase => {
                unreachable!("title-case leaves return before the operand match")
            }
            crate::rule::yaml::StringOperator::SplitPartsEqualLength
            | crate::rule::yaml::StringOperator::SplitPartsUnequalLength => {
                unreachable!("split-parts leaves return before the operand match")
            }
            crate::rule::yaml::StringOperator::StartsWith => {
                let text = string_value(scalar, &value_path)?;
                if !literal && name_form(text) == NameForm::Dollar {
                    decoder.flag(
                        &value_path,
                        format!("operand reference {text:?} is not in the adopted subset"),
                        value_node.position(),
                    );
                    return Ok(None);
                }
                StringPredicate::StartsWith(text.to_string())
            }
            crate::rule::yaml::StringOperator::EndsWith => {
                StringPredicate::EndsWith(string_value(scalar, &value_path)?.to_string())
            }
            crate::rule::yaml::StringOperator::LongerThan
            | crate::rule::yaml::StringOperator::LongerThanOrEqualTo
            | crate::rule::yaml::StringOperator::ShorterThan
            | crate::rule::yaml::StringOperator::ShorterThanOrEqualTo => {
                if !literal && name_form(&scalar.text) == NameForm::Dollar {
                    decoder.flag(
                        &value_path,
                        format!(
                            "operand reference {:?} is not in the adopted length-operator subset",
                            scalar.text
                        ),
                        value_node.position(),
                    );
                    return Ok(None);
                }
                let value = if scalar.plain && classify_plain(&scalar.text) == ScalarKind::Int {
                    parse_yaml_int(&scalar.text).filter(|value| *value >= 0)
                } else {
                    None
                }
                .ok_or_else(|| {
                    Reject::at(
                        &value_path,
                        format!("string operator {operator:?} requires a non-negative integer"),
                        value_node.position(),
                    )
                })? as u64;
                match string_op {
                    crate::rule::yaml::StringOperator::LongerThan => {
                        StringPredicate::LongerThan(value)
                    }
                    crate::rule::yaml::StringOperator::LongerThanOrEqualTo => {
                        StringPredicate::LongerThanOrEqualTo(value)
                    }
                    crate::rule::yaml::StringOperator::ShorterThan => {
                        StringPredicate::ShorterThan(value)
                    }
                    _ => StringPredicate::ShorterThanOrEqualTo(value),
                }
            }
            crate::rule::yaml::StringOperator::EqualToCaseInsensitive
            | crate::rule::yaml::StringOperator::NotEqualToCaseInsensitive => {
                let Some(operand) =
                    decode_case_insensitive_operand(decoder, value_node, &value_path, literal)?
                else {
                    return Ok(None);
                };
                StringPredicate::CaseInsensitive {
                    negated: matches!(
                        string_op,
                        crate::rule::yaml::StringOperator::NotEqualToCaseInsensitive
                    ),
                    operand: operand.into(),
                }
            }
            crate::rule::yaml::StringOperator::EqualLength
            | crate::rule::yaml::StringOperator::NotEqualLength => {
                let operand = if scalar.plain
                    && classify_plain(&scalar.text) == ScalarKind::Int
                    && parse_yaml_int(&scalar.text).is_some_and(|value| value >= 0)
                {
                    LengthOperand::Threshold(parse_yaml_int(&scalar.text).expect("checked") as u64)
                } else {
                    let text = string_value(scalar, &value_path)?;
                    if literal {
                        if name_form(text) == NameForm::Dollar
                            || classify_plain(text) != ScalarKind::Str
                        {
                            return Err(Reject::at(
                                &value_path,
                                "the length operator requires a column or non-negative integer",
                                value_node.position(),
                            ));
                        }
                        decoder.flag(
                            &value_path,
                            "a literal text length operand is not in the adopted subset",
                            value_node.position(),
                        );
                        return Ok(None);
                    }
                    match name_form(text) {
                        NameForm::Dollar | NameForm::MetaVariable => {
                            decoder.flag(
                                &value_path,
                                format!(
                                    "operand reference {text:?} is not in the adopted length-operator subset"
                                ),
                                value_node.position(),
                            );
                            return Ok(None);
                        }
                        NameForm::Plain | NameForm::Prefixed => {
                            LengthOperand::Column(text.to_string())
                        }
                        NameForm::Invalid if is_qualified_column_form(text) => {
                            LengthOperand::Column(text.to_string())
                        }
                        NameForm::Invalid => {
                            return Err(Reject::at(
                                &value_path,
                                "the length operator requires a column or non-negative integer",
                                value_node.position(),
                            ));
                        }
                    }
                };
                StringPredicate::EqualLength {
                    negated: matches!(string_op, crate::rule::yaml::StringOperator::NotEqualLength),
                    operand,
                }
            }
            crate::rule::yaml::StringOperator::PrefixEqual
            | crate::rule::yaml::StringOperator::PrefixNotEqual
            | crate::rule::yaml::StringOperator::SuffixEqual
            | crate::rule::yaml::StringOperator::SuffixNotEqual => {
                let width_key = if matches!(
                    string_op,
                    crate::rule::yaml::StringOperator::PrefixEqual
                        | crate::rule::yaml::StringOperator::PrefixNotEqual
                ) {
                    "prefix"
                } else {
                    "suffix"
                };
                let width_path = format!("{path}.{width_key}");
                let width_node = decoder.required(map, width_key, &width_path)?;
                let width = decode_positive_width(decoder, width_node, &width_path, width_key)?;
                let operand = decode_string_operand(decoder, value_node, &value_path, literal)?;
                let negated = matches!(
                    string_op,
                    crate::rule::yaml::StringOperator::PrefixNotEqual
                        | crate::rule::yaml::StringOperator::SuffixNotEqual
                );
                if width_key == "prefix" {
                    StringPredicate::Prefix {
                        width,
                        negated,
                        operand: operand.into(),
                    }
                } else {
                    StringPredicate::Suffix {
                        width,
                        negated,
                        operand: operand.into(),
                    }
                }
            }
            crate::rule::yaml::StringOperator::Contains
            | crate::rule::yaml::StringOperator::DoesNotContain
            | crate::rule::yaml::StringOperator::ContainsCaseInsensitive
            | crate::rule::yaml::StringOperator::DoesNotContainCaseInsensitive => {
                let negated = matches!(
                    string_op,
                    crate::rule::yaml::StringOperator::DoesNotContain
                        | crate::rule::yaml::StringOperator::DoesNotContainCaseInsensitive
                );
                let case_insensitive = matches!(
                    string_op,
                    crate::rule::yaml::StringOperator::ContainsCaseInsensitive
                        | crate::rule::yaml::StringOperator::DoesNotContainCaseInsensitive
                );
                if let NameRef::Operation(id) = &name_ref {
                    let value = string_value(scalar, &value_path)?.to_string();
                    if operations.iter().any(|operation| {
                        operation.id == *id
                            && matches!(
                                (operation.signature().grain, operation.signature().value),
                                (Grain::Set, ValueType::TextList | ValueType::ElementSet)
                            )
                    }) {
                        let name = if literal {
                            NameRef::Column(value)
                        } else {
                            match decode_name_ref(decoder, value_node, &value_path)? {
                                name @ NameRef::Column(_) => name,
                                NameRef::Operation(_) => {
                                    return Err(Reject::at(
                                        &value_path,
                                        "set-left containment requires a column or a flagged literal value",
                                        value_node.position(),
                                    ));
                                }
                            }
                        };
                        return Ok(Some(TypedCheck::Membership {
                            name,
                            values: MembershipValues::Operation(id.clone()),
                            mode: MembershipMode::CollectionContains {
                                negated,
                                case_insensitive,
                            },
                            literal,
                        }));
                    }
                    if operations.iter().any(|operation| {
                        operation.id == *id
                            && matches!(
                                (operation.signature().grain, operation.signature().value),
                                (
                                    Grain::Scalar | Grain::Grouped | Grain::RowAligned,
                                    ValueType::Text | ValueType::SchemaDependent
                                )
                            )
                    }) {
                        return Ok(Some(TypedCheck::StringCheck(StringCheck::new(
                            name_text,
                            StringPredicate::contains(
                                decode_string_operand(decoder, value_node, &value_path, literal)?,
                                negated,
                                case_insensitive,
                            ),
                        ))));
                    }
                    if !literal {
                        // The upstream grouped-containment form adopts only
                        // `value_is_literal: true`. An unflagged canonical
                        // operand is valid YAML but unadopted; keep the
                        // grouped operation reference in the leaf so an
                        // undefined or wrong-kind id remains an invalid
                        // definition and takes precedence over this flag.
                        let valid_operand = matches!(
                            name_form(&value),
                            NameForm::Plain
                                | NameForm::Prefixed
                                | NameForm::Dollar
                                | NameForm::MetaVariable
                        ) || is_qualified_column_form(&value);
                        if !valid_operand {
                            return Err(Reject::at(
                                &value_path,
                                format!("{value:?} is not a canonical variable name"),
                                value_node.position(),
                            ));
                        }
                        decoder.flag(
                            &value_path,
                            "an unflagged grouped membership operand is not in the adopted subset",
                            value_node.position(),
                        );
                    }
                    StringPredicate::GroupedContainsOperation {
                        negated,
                        case_insensitive,
                        value,
                    }
                } else {
                    if !literal && name_form(&scalar.text) == NameForm::Dollar {
                        let Some(operation) = operations
                            .iter()
                            .find(|operation| operation.id == scalar.text)
                        else {
                            return Err(Reject::at(
                                &value_path,
                                format!("undefined operation id {:?}", scalar.text),
                                value_node.position(),
                            ));
                        };
                        let signature = operation.signature();
                        if matches!(
                            (signature.grain, signature.value),
                            (
                                Grain::Scalar | Grain::Grouped | Grain::RowAligned,
                                ValueType::Text | ValueType::SchemaDependent
                            )
                        ) {
                            return Ok(Some(TypedCheck::StringCheck(StringCheck::new(
                                name_text,
                                StringPredicate::contains(
                                    StringOperand::Metadata(scalar.text.clone()),
                                    negated,
                                    case_insensitive,
                                ),
                            ))));
                        }
                        if matches!(
                            (signature.grain, signature.value),
                            (Grain::Set, ValueType::ElementSet | ValueType::TextList)
                        ) {
                            decoder.flag(
                                &value_path,
                                "an operation-valued containment operand with the column on the left is not in the adopted subset",
                                value_node.position(),
                            );
                            return Ok(None);
                        }
                        return Err(Reject::at(
                            &value_path,
                            format!(
                                "operation id {:?} has {:?} {:?} results, which a string containment operand cannot consume",
                                scalar.text, signature.grain, signature.value
                            ),
                            value_node.position(),
                        ));
                    }
                    StringPredicate::contains(
                        decode_string_operand(decoder, value_node, &value_path, literal)?,
                        negated,
                        case_insensitive,
                    )
                }
            }
            crate::rule::yaml::StringOperator::EqualStringPart
            | crate::rule::yaml::StringOperator::NotEqualStringPart => {
                let regex_path = format!("{path}.regex");
                let regex_node = decoder.required(map, "regex", &regex_path)?;
                let scalar = decoder.scalar(regex_node, &regex_path)?;
                let pattern_text = string_value(scalar, &regex_path)?;
                let conversion = match Decoder::entry(map, "type_insensitive") {
                    Some(flag) => {
                        let flag_path = format!("{path}.type_insensitive");
                        let scalar = decoder.scalar(flag, &flag_path)?;
                        if scalar.text == "numeric" {
                            Some(crate::EqualityConversion::Numeric)
                        } else {
                            decoder.require_true(flag, &flag_path)?;
                            Some(crate::EqualityConversion::Text)
                        }
                    }
                    None => None,
                };
                let operand = if conversion.is_some() {
                    decode_string_operand_lenient(decoder, value_node, &value_path, literal)?
                } else {
                    decode_string_operand(decoder, value_node, &value_path, literal)?
                };
                let pattern = match Pattern::compile_search(pattern_text) {
                    Ok(pattern) => Arc::new(pattern),
                    Err(PatternError::Invalid(message)) => {
                        return Err(Reject::at(&regex_path, message, regex_node.position()));
                    }
                    Err(PatternError::Unsupported(message)) => {
                        decoder.flag(&regex_path, message, regex_node.position());
                        return Ok(None);
                    }
                };
                StringPredicate::StringPart {
                    pattern,
                    negated: matches!(
                        string_op,
                        crate::rule::yaml::StringOperator::NotEqualStringPart
                    ),
                    operand: operand.into(),
                    conversion,
                }
            }
            crate::rule::yaml::StringOperator::IsNotSubstringOf => {
                if !literal && name_form(&scalar.text) == NameForm::Dollar {
                    StringPredicate::NotSubstringOf(SubstringCandidates::Operation(
                        scalar.text.clone(),
                    ))
                } else {
                    StringPredicate::NotSubstringOf(SubstringCandidates::Scalar(
                        decode_string_operand(decoder, value_node, &value_path, literal)?,
                    ))
                }
            }
        };
        return Ok(Some(TypedCheck::StringCheck(StringCheck::new(
            name_text, predicate,
        ))));
    }
    if let Some((target_kind, fails_on_match, case_insensitive)) = regex_operator(&operator) {
        let width_key = match target_kind {
            crate::rule::yaml::TargetKind::Whole => None,
            crate::rule::yaml::TargetKind::Prefix => Some("prefix"),
            crate::rule::yaml::TargetKind::Suffix => Some("suffix"),
        };
        for (key, value) in map {
            if key.text == "type_insensitive" {
                let key_path = format!("{path}.type_insensitive");
                decoder.require_true(value, &key_path)?;
                decoder.flag(
                    &key_path,
                    format!("regex operator {operator:?} does not support type_insensitive"),
                    value.position(),
                );
                continue;
            }
            let allowed = matches!(key.text.as_str(), "name" | "operator" | "value")
                || width_key.is_some_and(|expected| key.text == expected);
            if !allowed {
                return Err(Reject::at(
                    &format!("{path}.{}", key.text),
                    format!("regex operator {operator:?} takes no {:?} key", key.text),
                    value.position(),
                ));
            }
        }
        let width = width_key
            .map(|key| {
                let width_node = decoder.required(map, key, path)?;
                decode_positive_width(decoder, width_node, &format!("{path}.{key}"), key)
            })
            .transpose()?;
        let name_node = decoder.required(map, "name", path)?;
        let name = decode_name_ref(decoder, name_node, &format!("{path}.name"))?;
        let value_node = decoder.required(map, "value", path)?;
        let value_path = format!("{path}.value");
        let pattern_text = scalar_text(decoder, value_node, &value_path)?;
        let target = match target_kind {
            crate::rule::yaml::TargetKind::Whole => Target::Whole,
            crate::rule::yaml::TargetKind::Prefix => Target::Prefix(width.expect("checked above")),
            crate::rule::yaml::TargetKind::Suffix => Target::Suffix(width.expect("checked above")),
        };
        let compiled = Pattern::compile_leaf(&pattern_text, case_insensitive, target);
        let pattern = match compiled {
            Ok(pattern) => Arc::new(pattern),
            Err(PatternError::Invalid(message)) => {
                return Err(Reject::at(&value_path, message, value_node.position()));
            }
            Err(PatternError::Unsupported(message)) => {
                decoder.flag(&value_path, message, value_node.position());
                return Ok(None);
            }
        };
        return Ok(Some(TypedCheck::Regex {
            name,
            pattern,
            target,
            fails_on_match,
        }));
    }
    if let Some((dictionary_type, target, _)) = lookup_kind(&operator) {
        for (key, value) in map {
            if !matches!(
                key.text.as_str(),
                "name" | "operator" | "case_insensitive" | "filter_attribute" | "filter_value"
            ) {
                return Err(Reject::at(
                    &format!("{path}.{}", key.text),
                    format!(
                        "dictionary lookup operator {operator:?} takes no {:?} key",
                        key.text
                    ),
                    value.position(),
                ));
            }
        }
        let case_insensitive = match Decoder::entry(map, "case_insensitive") {
            Some(node) => {
                let key_path = format!("{path}.case_insensitive");
                bool_value(decoder.scalar(node, &key_path)?, &key_path)
                    .map_err(|reject| Reject::at(&key_path, reject.message, node.position()))?
            }
            None => false,
        };
        let filter_attribute = match Decoder::entry(map, "filter_attribute") {
            Some(node) => {
                let key_path = format!("{path}.filter_attribute");
                Some(scalar_text(decoder, node, &key_path)?)
            }
            None => None,
        };
        let mut filter_id = None;
        let filter_value = match Decoder::entry(map, "filter_value") {
            Some(node) => {
                let key_path = format!("{path}.filter_value");
                let text = scalar_text(decoder, node, &key_path)?;
                if !literal && name_form(&text) == NameForm::Dollar {
                    // A symbolic `$id` filter — the version operation
                    // reference, bound at evaluation. It stands in as
                    // the paired value for the option-shape
                    // validation; definedness and scalar fitness are
                    // the common validator's.
                    filter_id = Some(text.clone());
                    Some(text)
                } else {
                    Some(text)
                }
            }
            None => None,
        };
        let options = LookupOptions {
            case_insensitive,
            filter_attribute,
            filter_value,
        };
        let operator_node = decoder.required(map, "operator", path)?;
        validate_options(dictionary_type, target, &options).map_err(|error| {
            Reject::at(
                &format!("{path}.operator"),
                error.to_string(),
                operator_node.position(),
            )
        })?;
        let name_node = decoder.required(map, "name", path)?;
        let name = decode_table_column_name(decoder, name_node, &format!("{path}.name"))?;
        let check =
            crate::reference::external_dictionary::DictionaryCheck::new(name, &operator, options)
                .map_err(|error| {
                Reject::at(
                    &format!("{path}.operator"),
                    error.to_string(),
                    operator_node.position(),
                )
            })?;
        let check = match filter_id {
            Some(id) => {
                let value_node = Decoder::entry(map, "filter_value").expect("decoded above");
                check.with_filter_id(id).map_err(|error| {
                    Reject::at(
                        &format!("{path}.filter_value"),
                        error.to_string(),
                        value_node.position(),
                    )
                })?
            }
            None => check,
        };
        return Ok(Some(TypedCheck::DictionaryCheck(check)));
    }
    if operator == "is_not_latest_available_external_dictionary_version" {
        for (key, value) in map {
            let allowed = matches!(
                key.text.as_str(),
                "name" | "operator" | "external_dictionary_type" | "version" | "value_is_literal"
            );
            if !allowed {
                return Err(Reject::at(
                    &format!("{path}.{}", key.text),
                    format!("MedDRA version leaf takes no {:?} key", key.text),
                    value.position(),
                ));
            }
        }
        let type_node = decoder.required(map, "external_dictionary_type", path)?;
        let type_path = format!("{path}.external_dictionary_type");
        let type_text = scalar_text(decoder, type_node, &type_path)?;
        let dictionary_type = type_text
            .parse::<ExternalDictionaryType>()
            .map_err(|error| Reject::at(&type_path, error.to_string(), type_node.position()))?;
        if dictionary_type != ExternalDictionaryType::Meddra {
            // The leaf's release-date comparison is MedDRA-specific;
            // another family has no typed representation.
            return Err(Reject::at(
                &type_path,
                format!(
                    "external_dictionary_type {type_text:?} is not represented in the typed IR"
                ),
                type_node.position(),
            ));
        }
        let version_node = decoder.required(map, "version", path)?;
        let version_path = format!("{path}.version");
        let version_scalar = decoder.scalar(version_node, &version_path)?;
        let version_text = string_value(version_scalar, &version_path)?;
        let operand = if literal {
            // `value_is_literal: true` pins the version as text even
            // when it spells a `$id` reference.
            MeddraVersionOperand::Literal(version_text.to_string())
        } else if name_form(version_text) == NameForm::Dollar {
            MeddraVersionOperand::Operation(version_text.to_string())
        } else if matches!(
            name_form(version_text),
            NameForm::Plain | NameForm::Prefixed | NameForm::MetaVariable
        ) || is_qualified_column_form(version_text)
        {
            MeddraVersionOperand::Column(version_text.to_string())
        } else {
            return Err(Reject::at(
                &version_path,
                format!("{version_text:?} is not a canonical variable name"),
                version_node.position(),
            ));
        };
        let name_node = decoder.required(map, "name", path)?;
        let name = match decode_name_ref(decoder, name_node, &format!("{path}.name"))? {
            NameRef::Column(name) => name,
            NameRef::Operation(_) => {
                return Err(Reject::at(
                    &format!("{path}.name"),
                    "a MedDRA version leaf requires a column name",
                    name_node.position(),
                ));
            }
        };
        let check = crate::reference::external_dictionary::MeddraVersionCheck::new(name, operand)
            .map_err(|error| {
            Reject::at(&version_path, error.to_string(), version_node.position())
        })?;
        return Ok(Some(TypedCheck::MeddraVersion(check)));
    }
    if matches!(
        operator.as_str(),
        "invalid_duration" | "invalid_date_interval"
    ) {
        for (key, value) in map {
            let allowed = matches!(key.text.as_str(), "name" | "operator" | "value")
                || (operator == "invalid_duration" && key.text == "negative")
                || (operator == "invalid_date_interval" && key.text == "negative")
                || key.text == "date_component";
            if !allowed {
                return Err(Reject::at(
                    &format!("{path}.{}", key.text),
                    format!("date operator {operator:?} takes no {:?} key", key.text),
                    value.position(),
                ));
            }
        }
        if let Some(flag_node) = Decoder::entry(original_map, "value_is_literal") {
            decoder.flag(
                &format!("{path}.value_is_literal"),
                "value_is_literal is not in the adopted duration/interval subset",
                flag_node.position(),
            );
        }
        if let Some(component_node) = Decoder::entry(map, "date_component") {
            let component_path = format!("{path}.date_component");
            let text = scalar_text(decoder, component_node, &component_path)?;
            if matches!(
                text.as_str(),
                "year" | "month" | "day" | "hour" | "minute" | "second" | "microsecond"
            ) {
                decoder.flag(
                    &component_path,
                    "date_component is not in the adopted duration/interval subset",
                    component_node.position(),
                );
            } else {
                return Err(Reject::at(
                    &component_path,
                    format!("invalid date_component value {text:?}"),
                    component_node.position(),
                ));
            }
        }
        if let Some(value_node) = Decoder::entry(map, "value") {
            let value_path = format!("{path}.value");
            let flag = bool_value(decoder.scalar(value_node, &value_path)?, &value_path)
                .map_err(|reject| Reject::at(&value_path, reject.message, value_node.position()))?;
            if !flag {
                decoder.flag(
                    &value_path,
                    "a false duration/interval value operand is not in the adopted subset",
                    value_node.position(),
                );
            }
        }
        let negative = if operator == "invalid_duration" {
            let node = decoder.required(map, "negative", path)?;
            let key_path = format!("{path}.negative");
            bool_value(decoder.scalar(node, &key_path)?, &key_path)
                .map_err(|reject| Reject::at(&key_path, reject.message, node.position()))?
        } else if let Some(node) = Decoder::entry(map, "negative") {
            let key_path = format!("{path}.negative");
            bool_value(decoder.scalar(node, &key_path)?, &key_path)
                .map_err(|reject| Reject::at(&key_path, reject.message, node.position()))?;
            decoder.flag(
                &key_path,
                "negative is not in the adopted date-interval subset",
                node.position(),
            );
            false
        } else {
            false
        };
        let name_node = decoder.required(map, "name", path)?;
        let name_path = format!("{path}.name");
        let name = match decode_name_ref(decoder, name_node, &name_path)? {
            NameRef::Column(name) => name,
            NameRef::Operation(id) => {
                // The reference form is valid under the pinned schema but
                // unadopted here. Keep it in the typed leaf so the shared
                // validator's undefined/wrong-kind `invalid_definition`
                // still wins over this unsupported flag.
                decoder.flag(
                    &name_path,
                    format!("name form {id:?} is not in the adopted subset"),
                    name_node.position(),
                );
                id
            }
        };
        let validity = if operator == "invalid_duration" {
            crate::check::date::DateValidity::InvalidDuration { negative }
        } else {
            crate::check::date::DateValidity::InvalidDateInterval
        };
        return Ok(Some(TypedCheck::Date(DateCheck::validity(name, validity))));
    }
    if let Some(validity) = date_validity_operator(&operator) {
        for (key, value) in map {
            if !matches!(key.text.as_str(), "name" | "operator") {
                return Err(Reject::at(
                    &format!("{path}.{}", key.text),
                    format!("date operator {operator:?} takes no {:?} key", key.text),
                    value.position(),
                ));
            }
        }
        let name_node = decoder.required(map, "name", path)?;
        let name_path = format!("{path}.name");
        let name = match decode_name_ref(decoder, name_node, &name_path)? {
            NameRef::Column(name) => name,
            NameRef::Operation(id) => {
                decoder.flag(
                    &name_path,
                    format!("name form {id:?} is not in the adopted subset"),
                    name_node.position(),
                );
                return Ok(None);
            }
        };
        return Ok(Some(TypedCheck::Date(DateCheck::validity(name, validity))));
    }
    if let Some(date_operator) = date_comparison_operator(&operator) {
        for (key, value) in map {
            if !matches!(
                key.text.as_str(),
                "name" | "operator" | "value" | "value_is_literal" | "date_component"
            ) {
                return Err(Reject::at(
                    &format!("{path}.{}", key.text),
                    format!("date operator {operator:?} takes no {:?} key", key.text),
                    value.position(),
                ));
            }
        }
        let component = match Decoder::entry(map, "date_component") {
            Some(node) => {
                let key_path = format!("{path}.date_component");
                let text = scalar_text(decoder, node, &key_path)?;
                DateComponent::from_name(&text).ok_or_else(|| {
                    Reject::at(
                        &key_path,
                        format!("invalid date_component value {text:?}"),
                        node.position(),
                    )
                })?
            }
            None => DateComponent::Auto,
        };
        let name_node = decoder.required(map, "name", path)?;
        let name = match decode_name_ref(decoder, name_node, &format!("{path}.name"))? {
            NameRef::Column(name) | NameRef::Operation(name) => name,
        };
        let value_node = decoder.required(map, "value", path)?;
        let value_path = format!("{path}.value");
        let scalar = decoder.scalar(value_node, &value_path)?;
        let text = string_value(scalar, &value_path)?;
        let operand = if matches!(name_form(text), NameForm::Dollar) && literal {
            // A literal flag would make the reference spelling ordinary
            // text; that reference-shaped form is recognized upstream
            // but has no adopted date meaning. Flag it before literal
            // date parsing so the unsupported verdict is not rewritten
            // as a malformed ISO date.
            decoder.flag(
                &value_path,
                format!("operand reference {text:?} is not in the adopted subset"),
                value_node.position(),
            );
            return Ok(None);
        } else if literal {
            ParsedDateOperand::Literal(ParsedDate::parse(text).ok_or_else(|| {
                Reject::at(
                    &value_path,
                    format!("{text:?} is not a valid ISO 8601 date"),
                    value_node.position(),
                )
            })?)
        } else {
            match name_form(text) {
                NameForm::Plain | NameForm::Prefixed | NameForm::MetaVariable => {
                    ParsedDateOperand::Column(text.to_string())
                }
                NameForm::Dollar => ParsedDateOperand::Column(text.to_string()),
                NameForm::Invalid if is_qualified_column_form(text) => {
                    ParsedDateOperand::Column(text.to_string())
                }
                NameForm::Invalid => {
                    if ParsedDate::parse(text).is_some() {
                        // YAML date literals are canonical ISO text
                        // even without a literal flag.
                        ParsedDateOperand::Literal(ParsedDate::parse(text).expect("checked above"))
                    } else {
                        return Err(Reject::at(
                            &value_path,
                            format!("{text:?} is not a canonical variable name or valid date"),
                            value_node.position(),
                        ));
                    }
                }
            }
        };
        return Ok(Some(TypedCheck::Date(DateCheck::comparison(
            name,
            date_operator,
            component,
            operand,
        ))));
    }
    if let Some(comparison_operator) = comparison_operator(&operator) {
        for (key, value) in map {
            if !matches!(
                key.text.as_str(),
                "name" | "operator" | "value" | "value_is_literal" | "type_insensitive"
            ) {
                return Err(Reject::at(
                    &format!("{path}.{}", key.text),
                    format!(
                        "comparison operator {operator:?} takes no {:?} key",
                        key.text
                    ),
                    value.position(),
                ));
            }
        }
        let conversion = match Decoder::entry(map, "type_insensitive") {
            Some(node) => {
                let key_path = format!("{path}.type_insensitive");
                let scalar = decoder.scalar(node, &key_path)?;
                if scalar.text == "numeric" {
                    Some(EqualityConversion::Numeric)
                } else {
                    decoder.require_true(node, &key_path)?;
                    Some(EqualityConversion::Text)
                }
            }
            None => None,
        };
        let name_node = decoder.required(map, "name", path)?;
        let name = decode_name_ref(decoder, name_node, &format!("{path}.name"))?;
        let value_node = decoder.required(map, "value", path)?;
        let value_path = format!("{path}.value");
        if matches!(value_node, Node::Sequence { .. }) {
            decoder.validate_value_shape(value_node, &value_path)?;
            decoder.flag(
                &value_path,
                "a list operand is not supported by scalar comparison",
                value_node.position(),
            );
            return Ok(None);
        }
        let operand = decode_comparison_operand(decoder, value_node, &value_path, literal)?;
        if value_is_reference {
            // The Child-match reference leaf adopts only
            // `IDVARVAL not_equal_to IDVAR` under text-insensitive
            // equality: it rewrites to the virtual mismatch column the
            // Child evaluation fills per row. Anything else carrying
            // the flag has no defined meaning.
            let adopted = decoder.has_child_match
                && comparison_operator == Operator::NotEqualTo
                && matches!(&name, NameRef::Column(column) if column == "IDVARVAL")
                && matches!(&operand, ComparisonOperand::Column(column) if column == "IDVAR")
                && conversion == Some(EqualityConversion::Text);
            if !adopted {
                let flag = Decoder::entry(original_map, "value_is_reference")
                    .expect("the flag was parsed above");
                decoder.flag(
                    &format!("{path}.value_is_reference"),
                    "value_is_reference requires a Child match and IDVARVAL not_equal_to IDVAR with type_insensitive: true",
                    flag.position(),
                );
                return Ok(None);
            }
            return Ok(Some(TypedCheck::Comparison(ComparisonLeaf {
                operator: Operator::EqualTo,
                name: NameRef::Column(crate::matching::child::CHILD_MISMATCH_COLUMN.to_string()),
                operand: ComparisonOperand::Boolean(true),
                conversion: None,
            })));
        }
        return Ok(Some(TypedCheck::Comparison(ComparisonLeaf {
            operator: comparison_operator,
            name,
            operand,
            conversion,
        })));
    }
    if let Some(presence) = presence_operator(&operator) {
        for (key, value) in original_map {
            if !matches!(
                key.text.as_str(),
                "name" | "operator" | "value_is_reference"
            ) {
                return Err(Reject::at(
                    &format!("{path}.{}", key.text),
                    format!("presence operator {operator:?} takes no {:?} key", key.text),
                    value.position(),
                ));
            }
        }
        let name_node = decoder.required(map, "name", path)?;
        let name = decode_name_ref(decoder, name_node, &format!("{path}.name"))?;
        if let Some(value) = Decoder::entry(original_map, "value_is_reference") {
            decoder.flag(
                &format!("{path}.value_is_reference"),
                "value_is_reference is not in the adopted subset for presence checks",
                value.position(),
            );
            return Ok(None);
        }
        return Ok(Some(TypedCheck::Presence {
            name,
            operator: presence,
        }));
    }
    if let Some(kind) = adjacent_operator(&operator) {
        for (key, value) in map {
            let allowed = matches!(
                key.text.as_str(),
                "name" | "operator" | "value" | "ordering" | "order" | "within"
            );
            if !allowed {
                return Err(Reject::at(
                    &format!("{path}.{}", key.text),
                    format!("adjacent operator {operator:?} takes no {:?} key", key.text),
                    value.position(),
                ));
            }
        }
        let mut adopted = true;
        if literal {
            let flag_node = Decoder::entry(original_map, "value_is_literal")
                .expect("the literal flag was decoded before filtering");
            decoder.flag(
                &format!("{path}.value_is_literal"),
                "leaf key \"value_is_literal\" is not in the adopted subset",
                flag_node.position(),
            );
            adopted = false;
        }
        if let Some(order_node) = Decoder::entry(map, "order") {
            // `order` is recognized upstream syntax but is not the
            // adopted `ordering` operand. It still must be scalar —
            // malformed shapes stay errors and win over the flag.
            let order_path = format!("{path}.order");
            decoder.scalar(order_node, &order_path)?;
            decoder.flag(
                &order_path,
                "leaf key \"order\" is not in the adopted subset",
                order_node.position(),
            );
            adopted = false;
        }
        let name_node = decoder.required(map, "name", path)?;
        let name = decode_adjacent_column_name(decoder, name_node, &format!("{path}.name"))?;
        let value_node = decoder.required(map, "value", path)?;
        let value = decode_adjacent_column_name(decoder, value_node, &format!("{path}.value"))?;
        let ordering = match Decoder::entry(map, "ordering") {
            Some(ordering_node) => Some(decode_adjacent_column_name(
                decoder,
                ordering_node,
                &format!("{path}.ordering"),
            )?),
            None => None,
        };
        let within = match Decoder::entry(map, "within") {
            Some(within_node) => {
                let within_path = format!("{path}.within");
                match kind {
                    AdjacentKind::Next => Some(decode_adjacent_column_name(
                        decoder,
                        within_node,
                        &within_path,
                    )?),
                    AdjacentKind::Empty => {
                        // The key is recognized but unadopted on this
                        // operator. Validate the scalar shape before
                        // recording it so a sequence/mapping remains
                        // malformed rather than unsupported.
                        decoder.scalar(within_node, &within_path)?;
                        decoder.flag(
                            &within_path,
                            format!("operator {operator:?} takes no \"within\" key"),
                            within_node.position(),
                        );
                        adopted = false;
                        None
                    }
                }
            }
            None => None,
        };
        if matches!(kind, AdjacentKind::Next) {
            if within.is_none() {
                decoder.required(map, "within", path)?;
            }
            if ordering.is_none() {
                return Err(Reject::at(
                    path,
                    format!("adjacent operator {operator:?} requires an \"ordering\" key"),
                    node.position(),
                ));
            }
        }
        if !adopted {
            return Ok(None);
        }
        let adjacent = match kind {
            AdjacentKind::Next => {
                let ordering = ordering.expect("required above");
                match (name, value, within, ordering) {
                    (Some(name), Some(value), Some(Some(within)), Some(ordering)) => {
                        AdjacentRows::NextCorrespondingRecord {
                            name,
                            value,
                            within,
                            ordering,
                            negated: operator == "does_not_have_next_corresponding_record",
                        }
                    }
                    _ => return Ok(None),
                }
            }
            AdjacentKind::Empty => match (name, value, ordering) {
                (Some(name), Some(value), ordering) => {
                    let ordering = match ordering {
                        Some(ordering) => ordering,
                        None => None,
                    };
                    AdjacentRows::EmptyWithinExceptLastRow {
                        name,
                        value,
                        ordering,
                        negated: operator == "non_empty_within_except_last_row",
                    }
                }
                _ => return Ok(None),
            },
        };
        return Ok(Some(TypedCheck::TableCheck(WholeTableCheck::Adjacent(
            adjacent,
        ))));
    }
    if let Some((width_key, negated, case_insensitive)) = affix_membership_operator(&operator) {
        for (key, value) in map {
            if !matches!(
                key.text.as_str(),
                "name" | "operator" | "value" | "value_is_literal" | "prefix" | "suffix"
            ) || (matches!(key.text.as_str(), "prefix" | "suffix") && key.text != *width_key)
            {
                return Err(Reject::at(
                    &format!("{path}.{}", key.text),
                    format!(
                        "affix membership operator {operator:?} takes no {:?} key",
                        key.text
                    ),
                    value.position(),
                ));
            }
        }
        let width_path = format!("{path}.{width_key}");
        let width_node = decoder.required(map, width_key, &width_path)?;
        let width = decode_positive_width(decoder, width_node, &width_path, width_key)?;
        let affix = if width_key == "prefix" {
            Affix::Prefix(width)
        } else {
            Affix::Suffix(width)
        };
        let name_node = decoder.required(map, "name", path)?;
        let name = decode_name_ref(decoder, name_node, &format!("{path}.name"))?;
        let value_node = decoder.required(map, "value", path)?;
        let Some(values) = decode_membership_values(
            decoder,
            value_node,
            &format!("{path}.value"),
            literal,
            metadata,
        )?
        else {
            return Ok(None);
        };
        return Ok(Some(TypedCheck::Membership {
            name,
            values,
            mode: MembershipMode::Affix {
                affix,
                negated,
                case_insensitive,
            },
            literal: false,
        }));
    }
    if let Some(mode) = membership_operator(&operator) {
        for (key, value) in map {
            if !matches!(
                key.text.as_str(),
                "name" | "operator" | "value" | "value_is_literal"
            ) {
                return Err(Reject::at(
                    &format!("{path}.{}", key.text),
                    format!(
                        "membership operator {operator:?} takes no {:?} key",
                        key.text
                    ),
                    value.position(),
                ));
            }
        }
        let name_node = decoder.required(map, "name", path)?;
        let name = decode_name_ref(decoder, name_node, &format!("{path}.name"))?;
        let value_node = decoder.required(map, "value", path)?;
        let Some(values) = decode_membership_values(
            decoder,
            value_node,
            &format!("{path}.value"),
            literal,
            metadata,
        )?
        else {
            return Ok(None);
        };
        return Ok(Some(TypedCheck::Membership {
            name,
            values,
            mode,
            literal: false,
        }));
    }
    let operator_path = format!("{path}.operator");
    if !crate::rule::yaml::KNOWN_OPERATORS.contains(&operator.as_str()) {
        return Err(Reject::at(
            &operator_path,
            format!("unknown operator {operator:?}"),
            node.position(),
        ));
    }
    for (key, value) in original_map {
        let key_path = format!("{path}.{}", key.text);
        match key.text.as_str() {
            "name" => {
                decode_name_ref(decoder, value, &key_path)?;
            }
            "value" => decoder.validate_value_shape(value, &key_path)?,
            "operator" | "value_is_literal" | "value_is_reference" => {}
            "type_insensitive" => decoder.require_true(value, &key_path)?,
            key if crate::rule::yaml::KNOWN_LEAF_KEYS.contains(&key) => {
                decoder.scalar(value, &key_path)?;
            }
            other => {
                return Err(Reject::at(
                    &key_path,
                    format!("unknown leaf key {other:?}"),
                    value.position(),
                ));
            }
        }
    }
    for required in crate::rule::yaml::operator_required(&operator) {
        decoder.required(original_map, required, path)?;
    }
    decoder.flag(
        &operator_path,
        format!("operator {operator:?} is not in the adopted subset"),
        node.position(),
    );
    Ok(None)
}

fn decode_check_node(
    decoder: &mut Decoder,
    node: &Node,
    path: &str,
    depth: usize,
    metadata: Option<MetadataRuleKind>,
    operations: &[TypedOperation],
    format: super::super::RuleFormat,
) -> Result<TypedCheck, Reject> {
    let map = decoder.as_mapping(node, path)?;
    if map.len() == 1 && matches!(map[0].0.text.as_str(), "all" | "any" | "not") {
        return decode_check_group(decoder, node, path, depth, metadata, operations, format);
    }
    Ok(
        decode_check_leaf(decoder, map, node, path, metadata, operations, format)?
            .unwrap_or(TypedCheck::Unadopted),
    )
}

fn decode_check_group(
    decoder: &mut Decoder,
    node: &Node,
    path: &str,
    depth: usize,
    metadata: Option<MetadataRuleKind>,
    operations: &[TypedOperation],
    format: super::super::RuleFormat,
) -> Result<TypedCheck, Reject> {
    if depth > MAX_CHECK_DEPTH {
        return Err(Reject::at(
            path,
            format!(
                "Check exceeds the maximum Boolean depth of {}",
                MAX_CHECK_DEPTH
            ),
            node.position(),
        ));
    }
    let map = decoder.as_mapping(node, path)?;
    if map.len() != 1 {
        return Err(Reject::at(
            path,
            "a Boolean group must contain exactly one key",
            node.position(),
        ));
    }
    let (key, value) = &map[0];
    match key.text.as_str() {
        "all" | "any" => {
            let group_path = format!("{path}.{}", key.text);
            let items = decoder.as_sequence(value, &group_path)?;
            if items.is_empty() {
                return Err(Reject::at(
                    &group_path,
                    "a Boolean group requires at least one child",
                    value.position(),
                ));
            }
            let mut children = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                children.push(decode_check_node(
                    decoder,
                    item,
                    &format!("{group_path}[{index}]"),
                    depth + 1,
                    metadata,
                    operations,
                    format,
                )?);
            }
            Ok(if key.text == "all" {
                TypedCheck::All(std::sync::Arc::new(children))
            } else {
                TypedCheck::Any(std::sync::Arc::new(children))
            })
        }
        "not" => Ok(TypedCheck::Not(std::sync::Arc::new(decode_check_node(
            decoder,
            value,
            &format!("{path}.not"),
            depth + 1,
            metadata,
            operations,
            format,
        )?))),
        other => Err(Reject::at(
            &format!("{path}.{other}"),
            format!("unknown Check key {other:?}"),
            value.position(),
        )),
    }
}

pub(super) fn decode_check_typed(
    decoder: &mut Decoder,
    node: &Node,
    metadata: Option<MetadataRuleKind>,
    operations: &[TypedOperation],
    format: super::super::RuleFormat,
) -> Result<TypedCheck, Reject> {
    let map = decoder.as_mapping(node, "Check")?;
    if map.len() != 1 || !matches!(map[0].0.text.as_str(), "all" | "any" | "not") {
        return Err(Reject::at(
            "Check",
            "the root Check must be an all, any, or not group",
            node.position(),
        ));
    }
    decode_check_group(decoder, node, "Check", 1, metadata, operations, format)
}
