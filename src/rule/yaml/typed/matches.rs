//! YAML `Match Datasets` decoding into typed match declarations.

use super::*;

fn decode_match_key_typed(decoder: &Decoder, node: &Node, path: &str) -> Result<KeyPair, Reject> {
    fn key_name(decoder: &Decoder, node: &Node, path: &str) -> Result<String, Reject> {
        let text = scalar_text(decoder, node, path)?;
        match name_form(&text) {
            NameForm::Plain | NameForm::Prefixed => Ok(text),
            _ => Err(Reject::at(
                path,
                format!("match key {text:?} is not a canonical variable name"),
                node.position(),
            )),
        }
    }

    match node {
        Node::Scalar(_) => {
            let name = key_name(decoder, node, path)?;
            Ok(KeyPair {
                left: name.clone(),
                right: name,
            })
        }
        Node::Mapping { entries, .. } => {
            let mut left = None;
            let mut right = None;
            for (key, value) in entries {
                let field_path = format!("{path}.{}", key.text);
                match key.text.as_str() {
                    "Left" => left = Some(key_name(decoder, value, &field_path)?),
                    "Right" => right = Some(key_name(decoder, value, &field_path)?),
                    other => {
                        return Err(Reject::at(
                            &field_path,
                            format!("unknown match key field {other:?}"),
                            value.position(),
                        ));
                    }
                }
            }
            match (left, right) {
                (Some(left), Some(right)) => Ok(KeyPair { left, right }),
                _ => Err(Reject {
                    message: "a match key mapping requires exactly Left and Right".to_string(),
                    path: Some(path.to_string()),
                    position: None,
                }),
            }
        }
        Node::Sequence { .. } => Err(Reject::at(
            path,
            "a match key must be a variable name or a Left/Right mapping",
            node.position(),
        )),
    }
}

struct ParsedMatchItem {
    name: String,
    keys: Vec<KeyPair>,
    join: JoinType,
    join_declared: bool,
    child: bool,
    wildcard: Option<String>,
    path: String,
}

fn decode_match_item_typed(
    decoder: &Decoder,
    item: &Node,
    index: usize,
) -> Result<(ParsedMatchItem, Vec<DefinitionDiagnostic>), Reject> {
    let item_path = format!("Match Datasets[{index}]");
    let map = decoder.as_mapping(item, &item_path)?;
    for (key, value) in map {
        if !crate::rule::yaml::KNOWN_MATCH_KEYS.contains(&key.text.as_str()) {
            return Err(Reject::at(
                &format!("{item_path}.{}", key.text),
                format!("unknown Match Datasets key {:?}", key.text),
                value.position(),
            ));
        }
    }
    let mut diagnostics = Vec::new();
    let name = required_text(decoder, map, "Name", &item_path)?;
    if !crate::core::scope::is_match_dataset_name(&name) {
        return Err(Reject::at(
            &format!("{item_path}.Name"),
            format!("{name:?} is not a valid match name"),
            item.position(),
        ));
    }
    let keys = match Decoder::entry(map, "Keys") {
        Some(node) => {
            let keys_path = format!("{item_path}.Keys");
            let items = decoder.as_sequence(node, &keys_path)?;
            let mut keys = Vec::with_capacity(items.len());
            for (key_index, key_item) in items.iter().enumerate() {
                keys.push(decode_match_key_typed(
                    decoder,
                    key_item,
                    &format!("{keys_path}[{key_index}]"),
                )?);
            }
            keys
        }
        None => Vec::new(),
    };
    let join = match Decoder::entry(map, "Join Type") {
        Some(node) => {
            let join_path = format!("{item_path}.Join Type");
            let text = scalar_text(decoder, node, &join_path)?;
            if text.eq_ignore_ascii_case("inner") {
                JoinType::Inner
            } else if text.eq_ignore_ascii_case("left") {
                JoinType::Left
            } else {
                return Err(Reject::at(
                    &join_path,
                    format!("join type {text:?} is not inner or left"),
                    node.position(),
                ));
            }
        }
        None => JoinType::Inner,
    };
    let child = match Decoder::entry(map, "Child") {
        Some(node) => decoder.plain_bool(node, &format!("{item_path}.Child"))?,
        None => false,
    };
    if let Some(node) = Decoder::entry(map, "Is Relationship") {
        let key_path = format!("{item_path}.Is Relationship");
        if decoder.plain_bool(node, &key_path)? {
            diagnostics.push(invalid(
                key_path,
                "Is Relationship has no typed IR representation",
            ));
        }
    }
    let wildcard = match Decoder::entry(map, "Wildcard") {
        Some(node) => Some(scalar_text(
            decoder,
            node,
            &format!("{item_path}.Wildcard"),
        )?),
        None => None,
    };
    if wildcard.is_some() && name != "RELREC" {
        diagnostics.push(invalid(
            format!("{item_path}.Wildcard"),
            "Wildcard has no typed input outside a RELREC match",
        ));
    }
    Ok((
        ParsedMatchItem {
            name,
            keys,
            join,
            join_declared: Decoder::entry(map, "Join Type").is_some(),
            child,
            wildcard,
            path: item_path,
        },
        diagnostics,
    ))
}

pub(super) fn decode_matches_typed(
    decoder: &Decoder,
    node: &Node,
    operations: &[TypedOperation],
) -> Result<(Vec<TypedMatch>, Vec<DefinitionDiagnostic>), Reject> {
    let items = decoder.as_sequence(node, "Match Datasets")?;
    if items.is_empty() {
        return Err(Reject::at(
            "Match Datasets",
            "Match Datasets must be a non-empty sequence of mappings",
            node.position(),
        ));
    }
    let mut diagnostics = Vec::new();
    let mut matches = Vec::new();
    let mut child_items = Vec::new();
    let mut child_names = std::collections::HashSet::new();
    for (index, item) in items.iter().enumerate() {
        let (parsed, item_diagnostics) = decode_match_item_typed(decoder, item, index)?;
        diagnostics.extend(item_diagnostics);
        if parsed.child {
            let mut unsupported = |field: &str, message: String| {
                diagnostics.push(DefinitionDiagnostic {
                    code: "unsupported_definition",
                    path: format!("{}.{field}", parsed.path),
                    message,
                    position: None,
                });
            };
            if !child_names.insert(parsed.name.clone()) {
                unsupported(
                    "Name",
                    format!("duplicate Child match name {:?}", parsed.name),
                );
            }
            if parsed.join_declared {
                unsupported(
                    "Join Type",
                    "Child matches derive the join type".to_string(),
                );
            }
            if parsed.wildcard.is_some() {
                unsupported(
                    "Wildcard",
                    "Child matches do not implement a wildcard".to_string(),
                );
            }
            if !crate::rule::ir::implemented_child_keys(&parsed.name, &parsed.keys, operations) {
                unsupported(
                    "Keys",
                    "the Child driver does not implement these explicit keys".to_string(),
                );
            }
            child_items.push(parsed);
            continue;
        }
        let mode = if parsed.name == "RELREC" {
            MatchMode::Relrec {
                wildcard: parsed.wildcard.clone(),
            }
        } else if parsed.name.starts_with("SUPP") && parsed.name != "SUPP--" {
            MatchMode::Supplemental
        } else {
            MatchMode::Basic
        };
        matches.push(TypedMatch {
            name: parsed.name,
            keys: parsed.keys,
            join: parsed.join,
            mode,
            path: parsed.path,
        });
    }
    if !child_items.is_empty() {
        let names = child_items
            .iter()
            .map(|item| item.name.clone())
            .collect::<Vec<_>>();
        let first = &child_items[0];
        matches.push(TypedMatch {
            name: first.name.clone(),
            keys: first.keys.clone(),
            join: first.join,
            mode: MatchMode::Child { names },
            path: "Match Datasets".to_string(),
        });
    }
    Ok((matches, diagnostics))
}
