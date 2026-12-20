//! YAML `Operations` decoding directly into typed operation IR.

use super::*;

fn operation_source(
    domain: &Option<String>,
    filter: &[(String, String)],
    group: &Option<Vec<String>>,
) -> TableSource {
    TableSource {
        domain: domain.clone(),
        filter: filter.to_vec(),
        group: group.clone().unwrap_or_default(),
    }
}

fn finish_operation(
    id: String,
    kind: OperationKind,
    name: Option<String>,
    domain: Option<String>,
    filter: Vec<(String, String)>,
    group: Option<Vec<String>>,
    path: String,
    invalid_define_attribute: Option<&str>,
    diagnostics: &mut Vec<DefinitionDiagnostic>,
) -> Option<TypedOperation> {
    let input_spec = kind.input_spec();
    let sourceless = kind.table_source().is_none();
    if sourceless && domain.is_some() && !input_spec.accepts_domain {
        diagnostics.push(invalid(
            format!("{path}.domain"),
            "this operation has no dataset source input",
        ));
    }
    if sourceless && !filter.is_empty() && !input_spec.accepts_filter {
        diagnostics.push(invalid(
            format!("{path}.filter"),
            "this operation has no row filter input",
        ));
    }
    if sourceless && group.is_some() && !input_spec.accepts_group {
        diagnostics.push(invalid(
            format!("{path}.group"),
            "this operation has no grouping input",
        ));
    }
    if matches!(kind, OperationKind::VariableExists { .. }) && group.is_some() {
        diagnostics.push(invalid(
            format!("{path}.group"),
            "variable_exists has no grouping input",
        ));
    }
    if matches!(kind, OperationKind::VariableExists { .. }) && !filter.is_empty() {
        diagnostics.push(invalid(
            format!("{path}.filter"),
            "variable_exists has no row filter input",
        ));
    }

    let needs_name = input_spec.requires_name;
    if let Some(attribute_name) = invalid_define_attribute {
        diagnostics.push(invalid(
            format!("{path}.attribute_name"),
            format!("Define variable attribute {attribute_name:?} is not defined"),
        ));
        return None;
    }
    if needs_name && name.is_none() {
        diagnostics.push(invalid(
            format!("{path}.name"),
            format!("operation id {id:?} requires a name"),
        ));
        return None;
    }
    if matches!(kind, OperationKind::ExtractMetadata { .. }) {
        let key = name.as_deref().expect("required name checked above");
        if ExtractAttribute::from_key(key).is_none() {
            diagnostics.push(invalid(
                format!("{path}.name"),
                format!("metadata attribute {key:?} is not defined"),
            ));
            return None;
        }
    }
    Some(TypedOperation { id, kind, path })
}

enum DecodedOperation {
    Adopted(Option<TypedOperation>, Vec<DefinitionDiagnostic>),
    Unadopted { id: String, path: String },
}

#[derive(Default)]
pub(super) struct DecodedOperations {
    pub(super) operations: Vec<TypedOperation>,
    pub(super) unadopted: Vec<(String, String)>,
    pub(super) diagnostics: Vec<DefinitionDiagnostic>,
}

fn decode_operation_item(
    decoder: &mut Decoder,
    item: &Node,
    index: usize,
) -> Result<DecodedOperation, Reject> {
    let item_path = format!("Operations[{index}]");
    let map = decoder.as_mapping(item, &item_path)?;
    for (key, value) in map {
        if !KNOWN_OPERATION_KEYS.contains(&key.text.as_str()) {
            return Err(Reject::at(
                &format!("{item_path}.{}", key.text),
                format!("unknown Operations key {:?}", key.text),
                value.position(),
            ));
        }
    }
    let id = required_text(decoder, map, "id", &item_path)?;
    let operator = required_text(decoder, map, "operator", &item_path)?;
    if let Some(node) = Decoder::entry(map, "group_aliases") {
        let path = format!("{item_path}.group_aliases");
        raw_string_sequence(decoder, node, &path)?;
        decoder.flag(
            &path,
            "group_aliases is not in the adopted subset",
            node.position(),
        );
    }

    // Shared keys are syntactically valid under the pinned operations
    // schema even when the operator has no typed input for them. The
    // spec preserves them so conversion can diagnose rather than drop
    // that authored input.
    let binary_list_operation = matches!(operator.as_str(), "minus" | "intersect");
    let mut name = match Decoder::entry(map, "name") {
        Some(node) if !binary_list_operation => {
            Some(scalar_text(decoder, node, &format!("{item_path}.name"))?)
        }
        _ => None,
    };
    let mut domain = match Decoder::entry(map, "domain") {
        Some(node) => Some(scalar_text(decoder, node, &format!("{item_path}.domain"))?),
        None => None,
    };
    let filter = match Decoder::entry(map, "filter") {
        Some(node) => raw_filter(decoder, node, &format!("{item_path}.filter"))?,
        None => Vec::new(),
    };
    let mut group = match Decoder::entry(map, "group") {
        Some(node) => {
            let path = format!("{item_path}.group");
            let keys = raw_string_sequence(decoder, node, &path)?;
            if keys.is_empty() {
                return Err(Reject::at(
                    &path,
                    "group must be a non-empty sequence",
                    node.position(),
                ));
            }
            if !(operator == "max"
                && name.as_deref() == Some("variable_value_length")
                && keys == ["variable_name"]
                && Decoder::entry(map, "use_rule_type_table").is_some())
            {
                let mut diagnostics = Vec::new();
                crate::rule::ir::validate_operation_group_keys(&keys, &item_path, &mut diagnostics);
                if let Some(diagnostic) = diagnostics.into_iter().next() {
                    let member_path = diagnostic
                        .path
                        .strip_prefix(item_path.as_str())
                        .and_then(|path| path.strip_prefix('.'))
                        .expect("relative group path");
                    return Err(Reject::at(
                        &diagnostic.path,
                        diagnostic.message,
                        position_at(item, member_path).unwrap_or(node.position()),
                    ));
                }
            }
            Some(keys)
        }
        None => None,
    };

    let use_rule_type_table = match Decoder::entry(map, "use_rule_type_table") {
        Some(node) => {
            let path = format!("{item_path}.use_rule_type_table");
            Some(bool_value(decoder.scalar(node, &path)?, &path)?)
        }
        None => None,
    };
    let source_key = match Decoder::entry(map, "source") {
        Some(node) => Some(scalar_text(decoder, node, &format!("{item_path}.source"))?),
        None => None,
    };
    let level = match Decoder::entry(map, "level") {
        Some(node) => Some(scalar_text(decoder, node, &format!("{item_path}.level"))?),
        None => None,
    };
    let projected_value_length_max = operator == "max"
        && use_rule_type_table == Some(true)
        && name.as_deref() == Some("variable_value_length")
        && group.as_deref() == Some(&["variable_name".to_string()])
        && domain.is_none()
        && filter.is_empty();
    if projected_value_length_max {
        // The dedicated typed operation itself denotes this exact
        // projected fold; the YAML keys are its pinned surface form
        // rather than independent inputs.
        name = None;
        group = None;
    }
    let pinned_variable_length_name = match operator.as_str() {
        "global_max_variable_length"
        | "global_min_variable_length"
        | "max_variable_value_length" => Some("variable_name"),
        _ => None,
    };
    let mut pinned_name_diagnostic = None;
    if let Some(expected) = pinned_variable_length_name {
        match name.as_deref() {
            None => {
                return Err(Reject {
                    message: "required key \"name\" is missing".to_string(),
                    path: Some(item_path.clone()),
                    position: None,
                });
            }
            Some(actual) if actual != expected => {
                pinned_name_diagnostic = Some(format!(
                    "a {operator} name must be {expected}, got {actual:?}"
                ));
            }
            _ => {}
        }
        name = None;
    } else if operator == "domain_label" && name.is_some() {
        if name.as_deref() != Some("domain_label") {
            pinned_name_diagnostic = Some(format!(
                "a domain_label name must be domain_label, got {:?}",
                name.as_deref().expect("checked above")
            ));
        }
        name = None;
    } else if operator == "domain_is_custom" && name.is_some() {
        pinned_name_diagnostic = Some("domain_is_custom has no name input".to_string());
        name = None;
    } else if operator == "define_extended_terms_in_ct" && name.is_some() {
        pinned_name_diagnostic = Some("define_extended_terms_in_ct has no name input".to_string());
        name = None;
    } else if operator == "define_extensible_codelists" && name.is_some() {
        pinned_name_diagnostic = Some("define_extensible_codelists has no name input".to_string());
        name = None;
    } else if operator == "map" && name.is_some() {
        pinned_name_diagnostic = Some("map has no name input".to_string());
        name = None;
    }

    let mut diagnostics = Vec::new();
    let mut invalid_define_attribute = None;
    let kind = match operator.as_str() {
        "record_count" => OperationKind::Count {
            name: name.clone(),
            source: operation_source(&domain, &filter, &group),
        },
        "distinct" => OperationKind::Distinct {
            name: name.clone().unwrap_or_default(),
            source: operation_source(&domain, &filter, &group),
        },
        "variable_is_null" => {
            let evaluation_source =
                source_key.as_deref() == Some("evaluation") || use_rule_type_table == Some(true);
            let conflicting_source = (source_key.as_deref() == Some("submission")
                && use_rule_type_table == Some(true))
                || (source_key.as_deref() == Some("evaluation")
                    && use_rule_type_table == Some(false));
            if conflicting_source {
                diagnostics.push(invalid(
                    format!("{item_path}.use_rule_type_table"),
                    "source and use_rule_type_table select different tables",
                ));
            } else if evaluation_source {
                diagnostics.push(DefinitionDiagnostic::unsupported(
                    format!("{item_path}.source"),
                    "variable_is_null over the evaluation table is not in the adopted subset",
                ));
            }
            if let Some(source) = source_key.as_deref()
                && !matches!(source, "submission" | "evaluation")
            {
                diagnostics.push(invalid(
                    format!("{item_path}.source"),
                    format!("unknown variable_is_null source {source:?}"),
                ));
            }
            match level.as_deref() {
                None => {}
                Some("row") => diagnostics.push(DefinitionDiagnostic::unsupported(
                    format!("{item_path}.level"),
                    "row-level variable_is_null is not in the adopted subset",
                )),
                Some(value) => diagnostics.push(invalid(
                    format!("{item_path}.level"),
                    format!("unknown variable_is_null level {value:?}"),
                )),
            }
            OperationKind::VariableIsNull {
                name: name.clone().unwrap_or_default(),
                source: operation_source(&domain, &filter, &group),
            }
        }
        "min" => OperationKind::Min {
            name: name.clone().unwrap_or_default(),
            source: operation_source(&domain, &filter, &group),
        },
        "mean" => OperationKind::Mean {
            name: name.clone().unwrap_or_default(),
            source: operation_source(&domain, &filter, &group),
        },
        "min_date" => OperationKind::MinDate {
            name: name.clone().unwrap_or_default(),
            source: operation_source(&domain, &filter, &group),
        },
        "max_date" => OperationKind::MaxDate {
            name: name.clone().unwrap_or_default(),
            source: operation_source(&domain, &filter, &group),
        },
        "max" if projected_value_length_max => OperationKind::ProjectedValueLengthMax,
        "max" => {
            let previous_count = name
                .as_deref()
                .filter(|text| name_form(text) == NameForm::Dollar)
                .map(str::to_string);
            if let Some(count_id) = previous_count {
                OperationKind::Max(MaxTarget::GroupedCount { count_id })
            } else {
                OperationKind::Max(MaxTarget::Column {
                    name: name.clone().unwrap_or_default(),
                    source: operation_source(&domain, &filter, &group),
                })
            }
        }
        "dy" => OperationKind::Dy {
            name: name.clone().unwrap_or_default(),
        },
        "minus" | "intersect" => {
            let name_node = decoder.required(map, "name", &item_path)?;
            let subtract_node = decoder.required(map, "subtract", &item_path)?;
            let name = decoder.decode_list_operand(
                name_node,
                &format!("{item_path}.name"),
                operator == "intersect",
            )?;
            let subtract = decoder.decode_list_operand(
                subtract_node,
                &format!("{item_path}.subtract"),
                operator == "intersect",
            )?;
            let case_sensitive = match Decoder::entry(map, "case_sensitive") {
                Some(node) => {
                    let path = format!("{item_path}.case_sensitive");
                    bool_value(decoder.scalar(node, &path)?, &path)?
                }
                None => true,
            };
            if operator == "minus" {
                OperationKind::Minus {
                    name,
                    subtract,
                    case_sensitive,
                }
            } else {
                OperationKind::Intersect {
                    name,
                    subtract,
                    case_sensitive,
                }
            }
        }
        "map" => {
            let map_path = format!("{item_path}.map");
            let map_node = decoder.required(map, "map", &item_path)?;
            let items = decoder.as_sequence(map_node, &map_path)?;
            let mut entries = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                let entry_path = format!("{map_path}[{index}]");
                let mapping = decoder.as_mapping(item, &entry_path)?;
                let mut keys = Vec::new();
                let mut output = None;
                for (key, value) in mapping {
                    let value_path = format!("{entry_path}.{}", key.text);
                    let text = scalar_text(decoder, value, &value_path)?;
                    if key.text == "output" {
                        output = Some(text);
                    } else {
                        keys.push((key.text.clone(), text));
                    }
                }
                let Some(output) = output else {
                    return Err(Reject {
                        message: "required key \"output\" is missing".to_string(),
                        path: Some(entry_path.clone()),
                        position: None,
                    });
                };
                entries.push(crate::operations::MapEntry::new(keys, output));
            }
            OperationKind::Map { entries }
        }
        "split_by" => {
            let delimiter = required_text(decoder, map, "delimiter", &item_path)?;
            OperationKind::SplitBy {
                name: name.clone().unwrap_or_default(),
                delimiter,
            }
        }
        "study_domains" => OperationKind::StudyDomains,
        "get_column_order_from_dataset" => OperationKind::ColumnOrder,
        "dataset_names" => OperationKind::DatasetNames,
        "extract_metadata" => OperationKind::ExtractMetadata {
            attribute: name
                .as_deref()
                .and_then(ExtractAttribute::from_key)
                .unwrap_or(ExtractAttribute::DatasetName),
        },
        "define_variable_metadata" => {
            let attribute_name = required_text(decoder, map, "attribute_name", &item_path)?;
            if DefineAttribute::from_key(&attribute_name).is_none() {
                invalid_define_attribute = Some(attribute_name.clone());
            }
            OperationKind::DefineVariableMetadata {
                name: name.clone().unwrap_or_default(),
                attribute: DefineAttribute::from_key(&attribute_name)
                    .unwrap_or(DefineAttribute::Name),
            }
        }
        "referenced_domain_variable_names" => {
            let key = name.clone().ok_or_else(|| Reject {
                message: "required key \"name\" is missing".to_string(),
                path: Some(item_path.clone()),
                position: None,
            })?;
            let child = domain.clone().ok_or_else(|| Reject {
                message: "required key \"domain\" is missing".to_string(),
                path: Some(item_path.clone()),
                position: None,
            })?;
            name = None;
            domain = None;
            OperationKind::RowList(crate::operations::RowListQuery {
                key,
                kind: crate::operations::RowListKind::ReferencedDomainVariables { child },
            })
        }
        "label_referenced_variable_metadata" => {
            let name_path = format!("{item_path}.name");
            let key = name.clone().ok_or_else(|| Reject {
                message: "required key \"name\" is missing".to_string(),
                path: Some(item_path.clone()),
                position: None,
            })?;
            if !matches!(name_form(&key), NameForm::Plain | NameForm::Prefixed) {
                return Err(Reject::at(
                    &name_path,
                    format!("Operations name {key:?} is not a dataset variable"),
                    item.position(),
                ));
            }
            name = None;
            let attribute = match Decoder::entry(map, "attribute_name") {
                Some(node) => {
                    let attribute_path = format!("{item_path}.attribute_name");
                    let text =
                        string_value(decoder.scalar(node, &attribute_path)?, &attribute_path)?;
                    if !matches!(text, "role" | "name") {
                        return Err(Reject::at(
                            &attribute_path,
                            format!(
                                "unsupported attribute_name {text:?} — expected \"role\" or \"name\""
                            ),
                            node.position(),
                        ));
                    }
                    text.to_string()
                }
                None => "role".to_string(),
            };
            OperationKind::RowList(crate::operations::RowListQuery {
                key,
                kind: crate::operations::RowListKind::LibraryLabel { attribute },
            })
        }
        "get_codelist_attributes" | "valid_codelist_dates" => {
            let attributes = operator == "get_codelist_attributes";
            // `name` labels the read in the upstream contract — the
            // operation selects nothing by it — so its value is
            // accepted and ignored, including a `$`-form id.
            name = None;
            if attributes {
                let attribute_path = format!("{item_path}.ct_attribute");
                let attribute_node = decoder.required(map, "ct_attribute", &item_path)?;
                let attribute_text = scalar_text(decoder, attribute_node, &attribute_path)?;
                let attribute = CtAttribute::parse(&attribute_text).map_err(|error| {
                    Reject::at(
                        &attribute_path,
                        error.to_string(),
                        attribute_node.position(),
                    )
                })?;
                let mut conditions = Vec::new();
                if let Some(node) = Decoder::entry(map, "ct_conditions") {
                    let conditions_path = format!("{item_path}.ct_conditions");
                    for (index, condition_item) in decoder
                        .as_sequence(node, &conditions_path)?
                        .iter()
                        .enumerate()
                    {
                        let condition_path = format!("{conditions_path}[{index}]");
                        let entries = match condition_item {
                            Node::Mapping { entries, .. } => entries,
                            _ => {
                                return Err(Reject::at(
                                    &condition_path,
                                    "a ct_conditions item must be a key/value map",
                                    condition_item.position(),
                                ));
                            }
                        };
                        for (key, value) in entries {
                            let value_path = format!("{condition_path}.{}", key.text);
                            let scalar = decoder.scalar(value, &value_path)?;
                            let condition_text = if scalar.plain
                                && classify_plain(&scalar.text) == ScalarKind::Null
                            {
                                None
                            } else {
                                Some(string_value(scalar, &value_path)?)
                            };
                            conditions.push(
                                CtCondition::parse(&key.text, condition_text).map_err(|error| {
                                    Reject::at(&value_path, error.to_string(), value.position())
                                })?,
                            );
                        }
                    }
                }
                let mut version = None;
                let mut dynamic_key = None;
                let version_entry = Decoder::entry(map, "version");
                let ct_version_entry = Decoder::entry(map, "ct_version");
                if version_entry.is_some() && ct_version_entry.is_some() {
                    return Err(Reject::at(
                        &format!("{item_path}.ct_version"),
                        "\"version\" and \"ct_version\" cannot combine",
                        ct_version_entry.map(Node::position).unwrap_or_default(),
                    ));
                }
                if let Some(node) = version_entry.or(ct_version_entry) {
                    let version_path = format!("{item_path}.version");
                    let version_text =
                        string_value(decoder.scalar(node, &version_path)?, &version_path)?;
                    match FixedCtVersion::parse(version_text) {
                        Ok(fixed) => version = Some(fixed),
                        Err(_)
                            if version_entry.is_some()
                                && matches!(
                                    name_form(version_text),
                                    NameForm::Plain | NameForm::Prefixed
                                ) =>
                        {
                            // A dataset-variable token — e.g.
                            // `TSVCDVER` — is the dynamic per-row
                            // version column.
                            dynamic_key = Some(version_text.to_string());
                        }
                        Err(error) => {
                            return Err(Reject::at(
                                &version_path,
                                error.to_string(),
                                node.position(),
                            ));
                        }
                    }
                }
                let mut packages = None;
                if let Some(node) = Decoder::entry(map, "ct_packages") {
                    let packages_path = format!("{item_path}.ct_packages");
                    let mut ids = Vec::new();
                    for (index, package_item) in decoder
                        .as_sequence(node, &packages_path)?
                        .iter()
                        .enumerate()
                    {
                        let id_path = format!("{packages_path}[{index}]");
                        let package_text =
                            string_value(decoder.scalar(package_item, &id_path)?, &id_path)?;
                        ids.push(CtPackageId::parse(package_text).map_err(|error| {
                            Reject::at(&id_path, error.to_string(), package_item.position())
                        })?);
                    }
                    packages = Some(ids);
                }
                if packages.is_some() && version.is_some() {
                    return Err(Reject::at(
                        &format!("{item_path}.ct_packages"),
                        "\"ct_packages\" and a fixed \"version\" cannot combine",
                        Decoder::entry(map, "ct_packages")
                            .map(Node::position)
                            .unwrap_or_default(),
                    ));
                }
                let query = CtListQuery::Attributes {
                    attribute,
                    conditions,
                    packages,
                    version,
                };
                match dynamic_key {
                    Some(key) => OperationKind::RowList(crate::operations::RowListQuery {
                        key,
                        kind: crate::operations::RowListKind::Ct(query),
                    }),
                    None => OperationKind::CtList(query),
                }
            } else {
                let mut package_types = None;
                if let Some(node) = Decoder::entry(map, "ct_package_types") {
                    let types_path = format!("{item_path}.ct_package_types");
                    let mut families = Vec::new();
                    for (index, type_item) in
                        decoder.as_sequence(node, &types_path)?.iter().enumerate()
                    {
                        let type_path = format!("{types_path}[{index}]");
                        families.push(
                            string_value(decoder.scalar(type_item, &type_path)?, &type_path)?
                                .to_string(),
                        );
                    }
                    package_types = Some(families);
                }
                OperationKind::CtList(CtListQuery::ValidDates { package_types })
            }
        }
        "codelist_terms" | "codelist_extensible" => {
            // `name` is not an input of the fixed-package reads — like
            // the conditioned attribute read, a declared one is a label
            // accepted and ignored.
            name = None;
            let row_shape_key = [
                "ct_package_type",
                "codelist_code",
                "term_code",
                "term_value",
                "term_pref_term",
                "version",
            ]
            .iter()
            .find_map(|key| Decoder::entry(map, key).map(|node| (*key, node.position())));
            if let Some((key, _position)) = row_shape_key {
                diagnostics.push(DefinitionDiagnostic::unsupported(
                    format!("{item_path}.{key}"),
                    format!("row-keyed {operator} is not in the adopted fixed-package subset"),
                ));
                // Decode a placeholder fixed operation so validation can
                // report the unsupported shape rather than cascading into
                // missing fixed-form keys.
                if operator == "codelist_terms" {
                    OperationKind::CodelistTerms {
                        codelists: vec!["__unsupported_row_shape__".to_string()],
                        level: crate::operations::CodelistLevel::Term,
                        returntype: crate::operations::CodelistReturnType::Value,
                        package: None,
                    }
                } else {
                    OperationKind::CodelistExtensible {
                        codelist: "__unsupported_row_shape__".to_string(),
                        package: None,
                    }
                }
            } else {
                let mut package = None;
                if let Some(node) = Decoder::entry(map, "ct_packages") {
                    let packages_path = format!("{item_path}.ct_packages");
                    let mut ids = Vec::new();
                    for (index, package_item) in decoder
                        .as_sequence(node, &packages_path)?
                        .iter()
                        .enumerate()
                    {
                        let id_path = format!("{packages_path}[{index}]");
                        let package_text =
                            string_value(decoder.scalar(package_item, &id_path)?, &id_path)?;
                        ids.push(CtPackageId::parse(package_text).map_err(|error| {
                            Reject::at(&id_path, error.to_string(), package_item.position())
                        })?);
                    }
                    if ids.len() != 1 {
                        return Err(Reject::at(
                            &packages_path,
                            format!(
                                "ct_packages declares exactly one package id for {operator}, got {}",
                                ids.len()
                            ),
                            node.position(),
                        ));
                    }
                    package = ids.into_iter().next();
                }
                if operator == "codelist_terms" {
                    let codelists_path = format!("{item_path}.codelists");
                    let codelists_node = decoder.required(map, "codelists", &item_path)?;
                    let mut codelists = Vec::new();
                    for (index, codelist_item) in decoder
                        .as_sequence(codelists_node, &codelists_path)?
                        .iter()
                        .enumerate()
                    {
                        let codelist_path = format!("{codelists_path}[{index}]");
                        codelists.push(
                            string_value(
                                decoder.scalar(codelist_item, &codelist_path)?,
                                &codelist_path,
                            )?
                            .to_string(),
                        );
                    }
                    if codelists.is_empty() {
                        return Err(Reject::at(
                            &codelists_path,
                            "codelists must be a non-empty sequence",
                            codelists_node.position(),
                        ));
                    }
                    let level_text = level.clone().ok_or_else(|| Reject {
                        message: "required key \"level\" is missing".to_string(),
                        path: Some(item_path.clone()),
                        position: None,
                    })?;
                    let level_position = Decoder::entry(map, "level")
                        .map(Node::position)
                        .unwrap_or_default();
                    let level =
                        crate::operations::CodelistLevel::parse(&level_text).map_err(|error| {
                            Reject::at(
                                &format!("{item_path}.level"),
                                error.to_string(),
                                level_position,
                            )
                        })?;
                    let returntype_path = format!("{item_path}.returntype");
                    let returntype_node = decoder.required(map, "returntype", &item_path)?;
                    let returntype_text = scalar_text(decoder, returntype_node, &returntype_path)?;
                    if returntype_text == "pref_term" {
                        diagnostics.push(DefinitionDiagnostic::unsupported(
                            returntype_path.clone(),
                            "codelist_terms returntype pref_term is not in the adopted subset",
                        ));
                    }
                    let returntype = if returntype_text == "pref_term" {
                        crate::operations::CodelistReturnType::Value
                    } else {
                        crate::operations::CodelistReturnType::parse(&returntype_text).map_err(
                            |error| {
                                Reject::at(
                                    &returntype_path,
                                    error.to_string(),
                                    returntype_node.position(),
                                )
                            },
                        )?
                    };
                    OperationKind::CodelistTerms {
                        codelists,
                        level,
                        returntype,
                        package,
                    }
                } else {
                    let codelist = required_text(decoder, map, "codelist", &item_path)?;
                    OperationKind::CodelistExtensible { codelist, package }
                }
            }
        }
        "get_external_dictionary_version"
        | "get_define_external_dictionary_version"
        | "valid_define_external_dictionary_version" => {
            let text = required_text(decoder, map, "external_dictionary_type", &item_path)?;
            let dictionary_type = text.parse().map_err(|_| {
                Reject::at(
                    &format!("{item_path}.external_dictionary_type"),
                    format!("unknown dictionary type {text:?}"),
                    item.position(),
                )
            })?;
            if operator == "valid_define_external_dictionary_version" {
                OperationKind::ValidDefineExternalDictionaryVersion { dictionary_type }
            } else {
                OperationKind::ExternalDictionaryVersion {
                    dictionary_type,
                    from_define: operator == "get_define_external_dictionary_version",
                }
            }
        }
        "valid_external_dictionary_code" | "valid_external_dictionary_value" => {
            let type_path = format!("{item_path}.external_dictionary_type");
            let text = required_text(decoder, map, "external_dictionary_type", &item_path)?;
            let dictionary_type = text.parse().map_err(|_| {
                Reject::at(
                    &type_path,
                    format!("unknown dictionary type {text:?}"),
                    item.position(),
                )
            })?;
            let term_type = match Decoder::entry(map, "dictionary_term_type") {
                Some(node) => {
                    let path = format!("{item_path}.dictionary_term_type");
                    Some(scalar_text(decoder, node, &path)?)
                }
                None => None,
            };
            let case_sensitive = match Decoder::entry(map, "case_sensitive") {
                Some(node) => {
                    let path = format!("{item_path}.case_sensitive");
                    bool_value(decoder.scalar(node, &path)?, &path)?
                }
                None => true,
            };
            let fields = crate::rule::ir::DictionaryLookupFields {
                name: name.clone().unwrap_or_default(),
                dictionary_type,
                term_type,
                case_sensitive,
            };
            if operator == "valid_external_dictionary_code" {
                OperationKind::ValidExternalDictionaryCode(fields)
            } else {
                OperationKind::ValidExternalDictionaryValue(fields)
            }
        }
        "variable_exists" => OperationKind::VariableExists {
            name: name.clone().unwrap_or_default(),
            domain: domain.clone(),
        },
        "variable_count" => OperationKind::VariableCount {
            name: name.clone().unwrap_or_default(),
        },
        "global_max_variable_length" => OperationKind::VariableLength(LengthMeasure::DeclaredMax),
        "global_min_variable_length" => OperationKind::VariableLength(LengthMeasure::DeclaredMin),
        "max_variable_value_length" => OperationKind::VariableLength(LengthMeasure::MeasuredMax),
        "standard_domains" => {
            let domain_class = match Decoder::entry(map, "domain_class") {
                Some(node) => Some(scalar_text(
                    decoder,
                    node,
                    &format!("{item_path}.domain_class"),
                )?),
                None => None,
            };
            OperationKind::LibraryList(crate::operations::LibraryListQuery::StandardDomains {
                domain_class,
            })
        }
        "expected_variables" => {
            OperationKind::LibraryList(crate::operations::LibraryListQuery::ExpectedVariables)
        }
        "required_variables" => {
            OperationKind::LibraryList(crate::operations::LibraryListQuery::RequiredVariables)
        }
        "permissible_variables" => {
            OperationKind::LibraryList(crate::operations::LibraryListQuery::PermissibleVariables)
        }
        "variable_names" => {
            OperationKind::LibraryList(crate::operations::LibraryListQuery::VariableNames)
        }
        "get_library_class_domains" => {
            let domain_class = match Decoder::entry(map, "domain_class") {
                Some(node) => Some(scalar_text(
                    decoder,
                    node,
                    &format!("{item_path}.domain_class"),
                )?),
                None => None,
            };
            OperationKind::LibraryList(crate::operations::LibraryListQuery::LibraryClassDomains {
                domain_class,
            })
        }
        "get_dataset_filtered_variables" => {
            let key_name_path = format!("{item_path}.key_name");
            let key_name_node = decoder.required(map, "key_name", &item_path)?;
            let key_name = scalar_text(decoder, key_name_node, &key_name_path)?;
            if key_name != "role" {
                diagnostics.push(invalid(
                    key_name_path,
                    format!(
                        "get_dataset_filtered_variables key_name {key_name:?} is not represented in the typed IR"
                    ),
                ));
            }
            let key_value_path = format!("{item_path}.key_value");
            let key_value_node = decoder.required(map, "key_value", &item_path)?;
            let key_value = scalar_text(decoder, key_value_node, &key_value_path)?;
            OperationKind::LibraryList(
                crate::operations::LibraryListQuery::DatasetFilteredVariables { role: key_value },
            )
        }
        "get_column_order_from_library" => {
            OperationKind::LibraryList(crate::operations::LibraryListQuery::ColumnOrder)
        }
        "get_model_column_order" => {
            OperationKind::LibraryList(crate::operations::LibraryListQuery::ModelColumnOrder)
        }
        "get_parent_model_column_order" => {
            OperationKind::LibraryList(crate::operations::LibraryListQuery::ParentModelColumnOrder)
        }
        "get_model_filtered_variables" => {
            let key_name_path = format!("{item_path}.key_name");
            let key_name_node = decoder.required(map, "key_name", &item_path)?;
            let key_name = scalar_text(decoder, key_name_node, &key_name_path)?;
            if key_name != "role" {
                diagnostics.push(invalid(
                    key_name_path,
                    format!(
                        "get_model_filtered_variables key_name {key_name:?} is not represented in the typed IR"
                    ),
                ));
            }
            let key_value_path = format!("{item_path}.key_value");
            let key_value_node = decoder.required(map, "key_value", &item_path)?;
            let key_value = scalar_text(decoder, key_value_node, &key_value_path)?;
            OperationKind::LibraryList(
                crate::operations::LibraryListQuery::ModelFilteredVariables { role: key_value },
            )
        }
        "get_countries" => {
            let attribute_path = format!("{item_path}.attribute_name");
            let attribute_node = decoder.required(map, "attribute_name", &item_path)?;
            let attribute = scalar_text(decoder, attribute_node, &attribute_path)?;
            if attribute != "alpha_3" {
                diagnostics.push(invalid(
                    attribute_path,
                    format!(
                        "get_countries attribute {attribute:?} is not represented in the typed IR"
                    ),
                ));
            }
            let codelist = match Decoder::entry(map, "codelist") {
                Some(node) => {
                    let codelist_path = format!("{item_path}.codelist");
                    Some(scalar_text(decoder, node, &codelist_path)?)
                }
                None => None,
            };
            OperationKind::Countries { codelist }
        }
        "domain_label" => OperationKind::DomainLabel,
        "domain_is_custom" => OperationKind::DomainIsCustom,
        "related_domain_is_custom" => OperationKind::RelatedDomainIsCustom,
        "define_extensible_codelists" => {
            let codelists_path = format!("{item_path}.codelists");
            let codelists_node = decoder.required(map, "codelists", &item_path)?;
            let mut codelists = Vec::new();
            for (index, codelist_item) in decoder
                .as_sequence(codelists_node, &codelists_path)?
                .iter()
                .enumerate()
            {
                let codelist_path = format!("{codelists_path}[{index}]");
                codelists.push(
                    string_value(
                        decoder.scalar(codelist_item, &codelist_path)?,
                        &codelist_path,
                    )?
                    .to_string(),
                );
            }
            OperationKind::DefineExtensibleCodelists { codelists }
        }
        "define_extended_terms_in_ct" => {
            let case_sensitive = match Decoder::entry(map, "case_sensitive") {
                Some(node) => {
                    let path = format!("{item_path}.case_sensitive");
                    bool_value(decoder.scalar(node, &path)?, &path)?
                }
                None => true,
            };
            OperationKind::DefineExtendedTermsInCt { case_sensitive }
        }
        other if crate::rule::yaml::KNOWN_OPERATION_OPERATORS.contains(&other) => {
            if other == "variable_value_count" {
                let operand = decoder.required(map, "name", &item_path)?;
                let path = format!("{item_path}.name");
                let name = scalar_text(decoder, operand, &path)?;
                if !matches!(name_form(&name), NameForm::Plain | NameForm::Prefixed) {
                    return Err(Reject::at(
                        &path,
                        "expected a canonical variable name",
                        operand.position(),
                    ));
                }
            }
            let operator_node = decoder.required(map, "operator", &item_path)?;
            decoder.flag(
                &format!("{item_path}.operator"),
                format!("operation {other:?} is not in the adopted subset"),
                operator_node.position(),
            );
            return Ok(DecodedOperation::Unadopted {
                id,
                path: item_path,
            });
        }
        other => {
            let operator_node = decoder.required(map, "operator", &item_path)?;
            return Err(Reject::at(
                &format!("{item_path}.operator"),
                format!("unknown operation operator {other:?}"),
                operator_node.position(),
            ));
        }
    };

    if let Some(message) = pinned_name_diagnostic {
        diagnostics.push(invalid(format!("{item_path}.name"), message));
    }
    if operator == "max" && use_rule_type_table == Some(true) && !projected_value_length_max {
        diagnostics.push(DefinitionDiagnostic::unsupported(
            format!("{item_path}.use_rule_type_table"),
            "use_rule_type_table: true is adopted only for max over variable_value_length grouped by variable_name",
        ));
    }
    let binary = matches!(operator.as_str(), "minus" | "intersect");
    for (key, _) in map {
        let consumed = matches!(
            key.text.as_str(),
            "id" | "operator" | "name" | "domain" | "filter" | "group" | "group_aliases"
        ) || (binary && matches!(key.text.as_str(), "subtract" | "case_sensitive"))
            || (operator == "define_extended_terms_in_ct" && key.text == "case_sensitive")
            || (operator == "define_extensible_codelists" && key.text == "codelists")
            || (operator == "max" && key.text == "use_rule_type_table")
            || (operator == "map" && key.text == "map")
            || (operator == "split_by" && key.text == "delimiter")
            || (operator == "variable_is_null"
                && matches!(
                    key.text.as_str(),
                    "source" | "use_rule_type_table" | "level"
                ))
            || (matches!(
                operator.as_str(),
                "define_variable_metadata" | "label_referenced_variable_metadata" | "get_countries"
            ) && key.text == "attribute_name")
            || (matches!(
                operator.as_str(),
                "standard_domains" | "get_library_class_domains"
            ) && key.text == "domain_class")
            || (operator == "get_codelist_attributes"
                && matches!(
                    key.text.as_str(),
                    "ct_attribute" | "ct_conditions" | "ct_packages" | "version" | "ct_version"
                ))
            || (operator == "valid_codelist_dates" && key.text == "ct_package_types")
            || (operator == "codelist_terms"
                && matches!(
                    key.text.as_str(),
                    "codelists" | "level" | "returntype" | "ct_packages"
                ))
            || (operator == "codelist_extensible"
                && matches!(key.text.as_str(), "codelist" | "ct_packages"))
            || (matches!(operator.as_str(), "codelist_terms" | "codelist_extensible")
                && matches!(
                    key.text.as_str(),
                    "ct_package_type"
                        | "codelist_code"
                        | "term_code"
                        | "term_value"
                        | "term_pref_term"
                        | "version"
                ))
            || (matches!(
                operator.as_str(),
                "get_model_filtered_variables" | "get_dataset_filtered_variables"
            ) && matches!(key.text.as_str(), "key_name" | "key_value"))
            || (operator == "get_countries" && key.text == "codelist")
            || (matches!(
                operator.as_str(),
                "get_external_dictionary_version"
                    | "get_define_external_dictionary_version"
                    | "valid_define_external_dictionary_version"
            ) && key.text == "external_dictionary_type")
            || (matches!(
                operator.as_str(),
                "valid_external_dictionary_code" | "valid_external_dictionary_value"
            ) && matches!(
                key.text.as_str(),
                "external_dictionary_type" | "dictionary_term_type" | "case_sensitive"
            ));
        if !consumed {
            diagnostics.push(invalid(
                format!("{item_path}.{}", key.text),
                format!(
                    "Operations key {:?} has no typed input for operator {operator:?}",
                    key.text
                ),
            ));
        }
    }

    // Required-name shape is syntax, not type fitness. `record_count`
    // is the one supported operator whose `name` is optional;
    // sourceless inventory/schema operators pin or ignore `name` in
    // their own semantic contracts, so a missing key stays absent.
    if matches!(
        operator.as_str(),
        "distinct"
            | "min"
            | "mean"
            | "min_date"
            | "max_date"
            | "max"
            | "dy"
            | "extract_metadata"
            | "split_by"
            | "valid_external_dictionary_code"
            | "valid_external_dictionary_value"
    ) && name.is_none()
        && !projected_value_length_max
    {
        return Err(Reject {
            message: "required key \"name\" is missing".to_string(),
            path: Some(item_path),
            position: None,
        });
    }

    let operation = finish_operation(
        id,
        kind,
        name,
        domain,
        filter,
        group,
        item_path,
        invalid_define_attribute.as_deref(),
        &mut diagnostics,
    );
    Ok(DecodedOperation::Adopted(operation, diagnostics))
}

pub(super) fn decode_operations_typed(
    decoder: &mut Decoder,
    node: &Node,
) -> Result<DecodedOperations, Reject> {
    let items = decoder.as_sequence(node, "Operations")?;
    if items.is_empty() {
        return Err(Reject::at(
            "Operations",
            "Operations must be a non-empty sequence of mappings",
            node.position(),
        ));
    }
    let mut decoded = DecodedOperations::default();
    for (index, item) in items.iter().enumerate() {
        match decode_operation_item(decoder, item, index)? {
            DecodedOperation::Adopted(operation, item_diagnostics) => {
                decoded.diagnostics.extend(item_diagnostics);
                if let Some(operation) = operation {
                    decoded.operations.push(operation);
                }
            }
            DecodedOperation::Unadopted { id, path } => {
                decoded.unadopted.push((id, path));
            }
        }
    }
    Ok(decoded)
}
