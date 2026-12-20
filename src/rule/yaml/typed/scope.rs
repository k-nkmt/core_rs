//! YAML `Scope` decoding into the shared scope specification.

use super::*;

fn raw_selector(
    decoder: &Decoder,
    node: &Node,
    path: &str,
    include: bool,
) -> Result<Selector, Reject> {
    let names = raw_string_sequence(decoder, node, path)?;
    Ok(
        match (names.first().map(String::as_str), names.len(), include) {
            (Some("ALL"), 1, true) => Selector::Any,
            (Some("ALL"), 1, false) => Selector::Never,
            (_, _, true) => Selector::Include(names),
            (_, _, false) => Selector::Exclude(names),
        },
    )
}

/// The shared adjunct mapping shape: `Include` and/or `Exclude`
/// name lists, plus the plain `include_split_datasets` boolean the
/// dataset-or-domain selector shares with `Domains`.
fn decode_adjunct(
    decoder: &Decoder,
    node: &Node,
    path: &str,
    split_flag: bool,
) -> Result<(Option<Selector>, Option<Selector>, Option<bool>), Reject> {
    let mut include = None;
    let mut exclude = None;
    let mut split = None;
    for (key, value) in decoder.as_mapping(node, path)? {
        let key_path = format!("{path}.{}", key.text);
        match key.text.as_str() {
            "Include" => {
                include = Some(raw_selector(decoder, value, &key_path, true)?);
            }
            "Exclude" => {
                exclude = Some(raw_selector(decoder, value, &key_path, false)?);
            }
            "include_split_datasets" if split_flag => {
                split = Some(decoder.plain_bool(value, &key_path)?);
            }
            other => {
                return Err(Reject::at(
                    &key_path,
                    format!("unknown scope selector key {other:?}"),
                    value.position(),
                ));
            }
        }
    }
    Ok((include, exclude, split))
}

/// Decodes the representable scope syntax without discarding invalid
/// entries. Recognized selectors the IR cannot represent are validated
/// first and flagged unsupported rather than widening the target to ALL.
pub(super) fn decode_scope_typed(
    decoder: &mut Decoder,
    node: &Node,
) -> Result<(crate::core::scope::ScopeSpec, Vec<DefinitionDiagnostic>), Reject> {
    let path = "Scope";
    let map = decoder.as_mapping(node, path)?;
    let diagnostics = Vec::new();
    let mut classes = None;
    let mut domains_present = false;
    let mut domains_include = None;
    let mut domains_exclude = None;
    let mut include_split_datasets = None;
    let mut use_cases = None;
    let mut use_case_seen = false;
    let mut alternatives = 0usize;
    let mut data_structures_present = false;
    let mut data_structures_include = None;
    let mut data_structures_exclude = None;
    let mut subclasses_include = None;
    let mut subclasses_exclude = None;
    let mut datasets_include = None;
    let mut datasets_exclude = None;
    let mut dataset_or_domain_include = None;
    let mut dataset_or_domain_exclude = None;
    let mut dataset_or_domain_split = None;
    for (key, value) in map {
        let key_path = format!("{path}.{}", key.text);
        match key.text.as_str() {
            "Classes" => {
                let class_map = decoder.as_mapping(value, &key_path)?;
                if class_map.len() != 1 {
                    return Err(Reject::at(
                        &key_path,
                        "Classes must contain exactly one Include or Exclude key",
                        value.position(),
                    ));
                }
                let (direction, items) = &class_map[0];
                let include = match direction.text.as_str() {
                    "Include" => true,
                    "Exclude" => false,
                    other => {
                        return Err(Reject::at(
                            &format!("{key_path}.{other}"),
                            format!("unknown Classes key {other:?}"),
                            items.position(),
                        ));
                    }
                };
                classes = Some(raw_selector(
                    decoder,
                    items,
                    &format!("{key_path}.{}", direction.text),
                    include,
                )?);
            }
            "Domains" => {
                domains_present = true;
                let domain_map = decoder.as_mapping(value, &key_path)?;
                for (domain_key, domain_value) in domain_map {
                    let domain_key_path = format!("{key_path}.{}", domain_key.text);
                    match domain_key.text.as_str() {
                        "Include" => {
                            domains_include =
                                Some(raw_selector(decoder, domain_value, &domain_key_path, true)?);
                        }
                        "Exclude" => {
                            domains_exclude = Some(raw_selector(
                                decoder,
                                domain_value,
                                &domain_key_path,
                                false,
                            )?);
                        }
                        "include_split_datasets" => {
                            include_split_datasets =
                                Some(decoder.plain_bool(domain_value, &domain_key_path)?);
                        }
                        other => {
                            return Err(Reject::at(
                                &domain_key_path,
                                format!("unknown Domains key {other:?}"),
                                domain_value.position(),
                            ));
                        }
                    }
                }
            }
            "Use Case" | "Use_Case" => {
                if use_case_seen {
                    return Err(Reject::at(
                        &key_path,
                        "duplicate Use Case selector",
                        value.position(),
                    ));
                }
                use_case_seen = true;
                let text = scalar_text(decoder, value, &key_path)?;
                use_cases = Some(crate::rule::yaml::parse_use_cases(
                    text.split(','),
                    &key_path,
                    Some(value.position()),
                )?);
            }
            "Data Structures" => {
                data_structures_present = true;
                let (include, exclude, _) = decode_adjunct(decoder, value, &key_path, false)?;
                if include.is_none() && exclude.is_none() {
                    return Err(Reject::at(
                        &key_path,
                        "Data Structures requires Include or Exclude",
                        value.position(),
                    ));
                }
                data_structures_include = include;
                data_structures_exclude = exclude;
            }
            "Entities" => {
                decoder.decode_scope_alternative(value, &key_path)?;
                alternatives += 1;
                decoder.flag(
                    &key_path,
                    "scope selector is not in the adopted subset",
                    value.position(),
                );
            }
            "Subclasses" => {
                let (include, exclude, _) = decode_adjunct(decoder, value, &key_path, false)?;
                subclasses_include = include;
                subclasses_exclude = exclude;
            }
            "Datasets" => {
                let (include, exclude, _) = decode_adjunct(decoder, value, &key_path, false)?;
                datasets_include = include;
                datasets_exclude = exclude;
            }
            "Dataset or Domain or Item Group" => {
                let (include, exclude, split) = decode_adjunct(decoder, value, &key_path, true)?;
                dataset_or_domain_include = include;
                dataset_or_domain_exclude = exclude;
                dataset_or_domain_split = split;
            }
            other => {
                return Err(Reject::at(
                    &key_path,
                    format!("unknown Scope key {other:?}"),
                    value.position(),
                ));
            }
        }
    }
    let classes_pair = classes.is_some() && domains_present;
    let primaries = usize::from(classes_pair) + usize::from(data_structures_present) + alternatives;
    if classes.is_some() && !domains_present {
        return Err(Reject::at(
            path,
            "Classes and Domains are required together",
            node.position(),
        ));
    }
    if primaries != 1 {
        return Err(Reject::at(
            path,
            "Scope must select exactly one of Classes and Domains, Data Structures, or Entities",
            node.position(),
        ));
    }
    let (classes, domains_include) = if classes_pair {
        (classes.expect("checked above"), domains_include)
    } else {
        // A `Data Structures` scope — or the unsupported `Entities`
        // alternative, which already carries a conversion diagnostic
        // — has no class constraint; keep the neutral shape so
        // validation can report every inconsistency without silently
        // widening a representable partial scope.
        (Selector::Any, domains_include)
    };
    Ok((
        crate::core::scope::ScopeSpec {
            classes,
            domains_include,
            domains_exclude,
            use_cases,
            include_split_datasets,
            subclasses_include,
            subclasses_exclude,
            data_structures_include,
            data_structures_exclude,
            datasets_include,
            datasets_exclude,
            dataset_or_domain_include,
            dataset_or_domain_exclude,
            dataset_or_domain_include_split_datasets: dataset_or_domain_split,
        },
        diagnostics,
    ))
}
