//! Schema-independent validation and capability admission for the
//! typed rule IR.

use super::*;

/// Whether a result of type `signature` can feed a scalar-per-row
/// consumption site (a comparison operand or compared name). Scalar
/// results fold to constants, `RowAligned` results read per row, and
/// `Grouped` results project per row through the row's key — only a
/// whole-table collection cannot act as a per-row scalar.
fn feeds_row_value(signature: Signature) -> bool {
    matches!(
        (signature.grain, signature.value),
        (Grain::Scalar, _)
            | (
                Grain::Grouped,
                ValueType::Integer
                    | ValueType::Numeric
                    | ValueType::Text
                    | ValueType::Boolean
                    | ValueType::SchemaDependent
            )
            | (
                Grain::RowAligned,
                ValueType::Integer
                    | ValueType::Numeric
                    | ValueType::Text
                    | ValueType::Boolean
                    | ValueType::SchemaDependent
            )
    )
}

/// Whether a collection consumption site (membership sets, affix
/// candidates, emptiness over lists) accepts the result type. A
/// grouped element set feeds the same positions row-wise — each
/// row's key selects the set its cell tests against.
fn feeds_collection(signature: Signature) -> bool {
    matches!(
        (signature.grain, signature.value),
        (Grain::Set, ValueType::ElementSet)
            | (Grain::Set, ValueType::TextList)
            | (Grain::Grouped, ValueType::ElementSet)
    )
}

/// Whether a text-scalar consumption site (date operands, metadata
/// string operands, dictionary version filters) accepts the result.
/// Scalar text binds directly; grouped text resolves per row through
/// the row's key.
fn feeds_text_scalar(signature: Signature) -> bool {
    matches!(
        (signature.grain, signature.value),
        (Grain::Scalar, ValueType::Text | ValueType::SchemaDependent)
            | (Grain::Grouped, ValueType::Text | ValueType::SchemaDependent)
            | (
                Grain::RowAligned,
                ValueType::Text | ValueType::SchemaDependent
            )
    )
}

/// Whether a table-level text consumption site accepts the result.
/// Dictionary operands bind one constant scalar or grouped text value;
/// row-aligned text stays a row consumption instead.
fn feeds_constant_text_scalar(signature: Signature) -> bool {
    matches!(
        (signature.grain, signature.value),
        (Grain::Scalar, ValueType::Text | ValueType::SchemaDependent)
            | (Grain::Grouped, ValueType::Text | ValueType::SchemaDependent)
    )
}

fn validate_qualified_column(
    name: &str,
    path: &str,
    matches: &[TypedMatch],
    diagnostics: &mut Vec<DefinitionDiagnostic>,
) {
    let Some((qualifier, column)) = name.split_once('.') else {
        return;
    };
    if name == "define.xml" {
        return;
    }
    let valid = matches.iter().any(|spec| {
        spec.name == qualifier
            && (crate::core::name::name_form(column) == crate::core::name::NameForm::Plain
                || (matches!(spec.mode, MatchMode::Relrec { .. })
                    && ["**", "__"].iter().any(|marker| {
                        column.strip_prefix(marker).is_some_and(|suffix| {
                            !suffix.is_empty()
                                && suffix.len() <= 6
                                && suffix
                                    .bytes()
                                    .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
                        })
                    })))
    });
    if !valid {
        diagnostics.push(DefinitionDiagnostic::invalid(
            path,
            format!("{name:?} is not a valid qualified column for the declared Match Datasets"),
        ));
    }
}

/// A declared ID may have no signature when its YAML operator is not adopted.
type DefinitionSignatures<'a> = std::collections::HashMap<&'a str, Option<Signature>>;

/// Whether one Child item's explicit keys are implemented. The ordinary
/// pairing derives `USUBJID`; a SUPP schema lookup may instead declare
/// the three lookup attributes when the rule has the corresponding
/// referenced-domain row-list operation.
pub(crate) fn implemented_child_keys(
    name: &str,
    keys: &[crate::matching::KeyPair],
    operations: &[TypedOperation],
) -> bool {
    let subject_only = matches!(keys, [key] if key.left == "USUBJID" && key.right == "USUBJID");
    let schema_lookup_keys = name == "SUPP--"
        && keys.len() == 3
        && ["USUBJID", "IDVAR", "IDVARVAL"].iter().all(|expected| {
            keys.iter()
                .any(|pair| pair.left == *expected && pair.right == *expected)
        })
        && operations.iter().any(|operation| {
            matches!(&operation.kind, OperationKind::RowList(query) if matches!(&query.kind, crate::operations::RowListKind::ReferencedDomainVariables { child } if child == name))
        });
    subject_only || schema_lookup_keys
}

/// Validates a [`TypedRule`] in one place: operation id form and
/// uniqueness, reference definedness, dependency cycles, type and
/// granularity fitness at the consumption sites, and structural
/// invariants of the IR. Validation is schema-independent — column
/// existence and column-typed refinements belong to the
/// schema-resolution stage — and carries no shape allowlists: every
/// diagnostic names a reference, type, or structural inconsistency.
pub(crate) fn validate_typed_rule(rule: &TypedRule) -> Vec<DefinitionDiagnostic> {
    validate_typed_rule_with_unadopted(rule, &[])
}

pub(crate) fn validate_typed_rule_with_unadopted(
    rule: &TypedRule,
    unadopted: &[(String, String)],
) -> Vec<DefinitionDiagnostic> {
    let mut diagnostics = Vec::new();
    if rule.id.as_deref() == Some("") {
        diagnostics.push(DefinitionDiagnostic::invalid(
            "Core.Id",
            "Core.Id must not be empty",
        ));
    }
    validate_scope(&rule.scope, &mut diagnostics);
    validate_check_structure(&rule.check, &mut diagnostics);
    let mut signatures = DefinitionSignatures::default();
    for (id, path, signature) in rule
        .operations
        .iter()
        .map(|operation| {
            (
                operation.id.as_str(),
                operation.path.as_str(),
                Some(operation.signature()),
            )
        })
        .chain(
            unadopted
                .iter()
                .map(|(id, path)| (id.as_str(), path.as_str(), None)),
        )
    {
        if crate::core::name::name_form(id) != crate::core::name::NameForm::Dollar {
            diagnostics.push(DefinitionDiagnostic::invalid(
                format!("{path}.id"),
                format!("operation id {id:?} must match $[A-Za-z_][A-Za-z0-9_]*"),
            ));
        }
        if signatures.insert(id, signature).is_some() {
            diagnostics.push(DefinitionDiagnostic::invalid(
                format!("{path}.id"),
                format!("duplicate operation id {id:?}"),
            ));
        }
    }

    // Reference definedness and dependency edges, in one pass.
    for operation in &rule.operations {
        if let OperationKind::Minus { name, subtract, .. }
        | OperationKind::Intersect { name, subtract, .. } = &operation.kind
        {
            for (field, operand) in [("name", name), ("subtract", subtract)] {
                if let ListOperand::Operation(id) = operand {
                    let path = format!("{}.{field}", operation.path);
                    match signatures.get(id.as_str()) {
                        None => undefined(id, &path, &mut diagnostics),
                        Some(None) => {}
                        Some(Some(signature))
                            if matches!(
                                (signature.grain, signature.value),
                                (Grain::Set, ValueType::TextList | ValueType::ElementSet)
                            ) => {}
                        Some(Some(_)) => diagnostics.push(DefinitionDiagnostic::invalid(
                            path,
                            format!("operation id {id:?} is not a list result"),
                        )),
                    }
                }
            }
        } else if let OperationKind::Max(MaxTarget::GroupedCount { count_id }) = &operation.kind
            && !signatures.contains_key(count_id.as_str())
        {
            undefined(
                count_id,
                &format!("{}.name", operation.path),
                &mut diagnostics,
            );
        }
        if let OperationKind::Max(MaxTarget::GroupedCount { count_id }) = &operation.kind
            && let Some(count_operation) = rule
                .operations
                .iter()
                .find(|operation| operation.id == *count_id)
            && !matches!(
                &count_operation.kind,
                OperationKind::Count { source, .. } if source.is_grouped()
            )
        {
            diagnostics.push(DefinitionDiagnostic::invalid(
                format!("{}.name", operation.path),
                format!("operation id {count_id:?} is not a grouped record_count"),
            ));
        }
        validate_operation_inputs(operation, &signatures, &mut diagnostics);
    }
    diagnostics.extend(validate_cycles(rule));

    // Consumption-site type and granularity fitness.
    validate_check_references(
        &rule.check,
        "Check",
        rule.rule_type == RuleTypeKind::DomainPresence,
        &rule.matches,
        &signatures,
        &mut diagnostics,
    );
    // A supplemental pivot binds the series against the augmented
    // target schema. Other match modes and operations are not adopted.
    let supplemental_series = rule.rule_type == RuleTypeKind::RecordData
        && matches!(
            rule.matches.as_slice(),
            [TypedMatch {
                mode: MatchMode::Supplemental,
                ..
            }]
        );
    if rule
        .check
        .leaves()
        .any(|leaf| matches!(leaf, TypedCheck::Enumerated { .. }))
        && !rule.matches.is_empty()
        && !supplemental_series
    {
        diagnostics.push(DefinitionDiagnostic::unsupported(
            "Check",
            "enumerated column checks with non-SUPP Match Datasets are unsupported",
        ));
    }
    let mut output_names = std::collections::HashSet::new();
    for (index, output) in rule.output_variables.iter().enumerate() {
        if !output_names.insert(output) {
            diagnostics.push(DefinitionDiagnostic::invalid(
                format!("Outcome.Output Variables[{index}]"),
                format!("duplicate output variable {output:?}"),
            ));
        }
        if crate::core::name::name_form(output) == crate::core::name::NameForm::Dollar
            && !signatures.contains_key(output.as_str())
        {
            undefined(
                output,
                &format!("Outcome.Output Variables[{index}]"),
                &mut diagnostics,
            );
        }
        if rule.rule_type == RuleTypeKind::RecordData
            && rule.sensitivity == Sensitivity::Dataset
            && !rule.matches.is_empty()
            && matches!(
                signatures.get(output.as_str()),
                Some(Some(signature))
                    if matches!(signature.grain, Grain::Grouped | Grain::RowAligned)
            )
        {
            diagnostics.push(DefinitionDiagnostic::unsupported(
                format!("Outcome.Output Variables[{index}]"),
                "a grouped or row-aligned operation result cannot project in a matched Dataset finding",
            ));
        }
        validate_qualified_column(
            output,
            &format!("Outcome.Output Variables[{index}]"),
            &rule.matches,
            &mut diagnostics,
        );
    }
    if rule.matches.len() > 1
        && rule
            .matches
            .iter()
            .any(|spec| matches!(spec.mode, MatchMode::Child { .. }))
    {
        diagnostics.push(DefinitionDiagnostic {
            code: "unsupported_definition",
            path: "Match Datasets".to_string(),
            message: "mixing Child and non-Child matches is not supported".to_string(),
            position: None,
        });
    }
    if rule
        .matches
        .iter()
        .filter(|spec| !matches!(spec.mode, MatchMode::Child { .. }))
        .count()
        > 1
    {
        diagnostics.push(DefinitionDiagnostic {
            code: "unsupported_definition",
            path: "Match Datasets".to_string(),
            message: "multiple non-Child Match Datasets items are not supported".to_string(),
            position: None,
        });
    }
    for spec in &rule.matches {
        if let MatchMode::Child { names } = &spec.mode {
            let mut seen = std::collections::HashSet::new();
            for name in names {
                if !seen.insert(name) {
                    diagnostics.push(DefinitionDiagnostic {
                        code: "unsupported_definition",
                        path: format!("{}.Name", spec.path),
                        message: format!("duplicate Child match name {name:?}"),
                        position: None,
                    });
                    break;
                }
            }
        }
        let mut unsupported = |field: &str, message: &str| {
            diagnostics.push(DefinitionDiagnostic {
                code: "unsupported_definition",
                path: format!("{}.{field}", spec.path),
                message: message.to_string(),
                position: None,
            });
        };
        match &spec.mode {
            MatchMode::Basic
                if spec.name == "ALL"
                    || crate::core::scope::DERIVED_DOMAIN_SELECTORS
                        .contains(&spec.name.as_str())
                    || spec.name.starts_with("SQAP")
                    || spec.name.starts_with("SUPP")
                    || spec.name == "RELREC" =>
            {
                unsupported(
                    "Name",
                    "this name does not designate an ordinary match dataset",
                );
            }
            MatchMode::Supplemental if !matches!(spec.keys.as_slice(), [key] if key.left == "USUBJID" && key.right == "USUBJID") =>
            {
                unsupported(
                    "Keys",
                    "a supplemental pivot currently requires a single USUBJID key",
                );
            }
            MatchMode::Relrec { .. } if !spec.keys.is_empty() => {
                unsupported(
                    "Keys",
                    "RELREC derives its keys from the relationship table",
                );
            }
            MatchMode::Supplemental | MatchMode::Relrec { .. } if spec.join == JoinType::Left => {
                unsupported(
                    "Join Type",
                    "this pairing mode does not implement a left join",
                );
            }
            MatchMode::Child { names }
                if names
                    .iter()
                    .any(|name| !matches!(name.as_str(), "SUPP--" | "CO" | "RELREC")) =>
            {
                unsupported(
                    "Name",
                    "this dataset name does not have an implemented Child match",
                );
            }
            _ => {}
        }
        if let MatchMode::Relrec {
            wildcard: Some(wildcard),
        } = &spec.mode
            && !matches!(wildcard.as_str(), "" | "**" | "__")
        {
            match domain_item(wildcard) {
                Some(DomainItem::Name) => {}
                Some(_) => unsupported(
                    "Wildcard",
                    "a specific RELREC counterpart must name a single domain",
                ),
                None => diagnostics.push(DefinitionDiagnostic::invalid(
                    format!("{}.Wildcard", spec.path),
                    format!("{wildcard:?} is not a valid RELREC placeholder or domain name"),
                )),
            }
        }
        if !crate::core::scope::is_match_dataset_name(&spec.name)
            && !crate::core::scope::DERIVED_DOMAIN_SELECTORS.contains(&spec.name.as_str())
        {
            diagnostics.push(DefinitionDiagnostic::invalid(
                format!("{}.Name", spec.path),
                format!("{:?} is not a valid match name", spec.name),
            ));
        }
        if matches!(spec.mode, MatchMode::Child { .. })
            && !implemented_child_keys(&spec.name, &spec.keys, &rule.operations)
        {
            diagnostics.push(DefinitionDiagnostic {
                code: "unsupported_definition",
                path: format!("{}.Keys", spec.path),
                message: "the Child driver does not implement these explicit keys".to_string(),
                position: None,
            });
        }
        if matches!(spec.mode, MatchMode::Basic) && spec.keys.is_empty() {
            diagnostics.push(DefinitionDiagnostic {
                code: "unsupported_definition",
                path: format!("{}.Keys", spec.path),
                message: "an empty Keys list is not in the adopted subset".to_string(),
                position: None,
            });
        }
        if matches!(spec.mode, MatchMode::Basic) {
            let mut seen = std::collections::HashSet::new();
            for (index, pair) in spec.keys.iter().enumerate() {
                if !seen.insert((&pair.left, &pair.right)) {
                    diagnostics.push(DefinitionDiagnostic::invalid(
                        format!("{}.Keys[{index}]", spec.path),
                        format!(
                            "duplicate match key pair ({:?}, {:?})",
                            pair.left, pair.right
                        ),
                    ));
                }
                for (side, name) in [("Left", &pair.left), ("Right", &pair.right)] {
                    if !matches!(
                        crate::core::name::name_form(name),
                        crate::core::name::NameForm::Plain | crate::core::name::NameForm::Prefixed
                    ) {
                        diagnostics.push(DefinitionDiagnostic::invalid(
                            format!("{}.Keys[{index}].{side}", spec.path),
                            format!("match key {name:?} is not a canonical variable name"),
                        ));
                    }
                }
            }
        }
    }
    validate_reporting_shape(rule, &mut diagnostics);
    validate_rowspace_operation_alignment(rule, &mut diagnostics);
    validate_define_presence_shape(rule, &signatures, &mut diagnostics);
    validate_define_contents_shape(rule, &signatures, &mut diagnostics);
    validate_submitted_cell_shape(rule, &signatures, &mut diagnostics);
    if let Some(issue) = cell_vlm_capability_issue(rule) {
        diagnostics.push(issue);
    }
    if let Some(issue) = global_lengths_capability_issue(rule) {
        diagnostics.push(issue);
    }
    if let Some(issue) = cell_define_capability_issue(rule) {
        diagnostics.push(issue);
    }
    if let Some(issue) = cell_library_capability_issue(rule) {
        diagnostics.push(issue);
    }
    validate_metadata_output_names(rule, &mut diagnostics);
    if rule.rule_type == RuleTypeKind::RecordData {
        let mut names = Vec::new();
        typed_check_column_names(&rule.check, &mut names);
        if names.iter().any(|name| name == "dataset_label") {
            unsupported_shape(
                &mut diagnostics,
                "Check",
                "dataset_label is not projected by Record Data".to_string(),
            );
        }
    }
    validate_fixed_metadata_check(rule, &mut diagnostics);
    validate_user_outcome_shape(rule, &mut diagnostics);
    validate_stf_projection_names(rule, &mut diagnostics);
    validate_rule_wide_study_shape(rule, &mut diagnostics);
    diagnostics
}

/// Validates names against the fixed STF projection. `file_tag_name`
/// is the one projected check column and `study_id` the one adopted
/// output; other plain names cannot be input columns at all, while the
/// projected but unadopted `file_tag_name` output remains unsupported.
fn validate_stf_projection_names(rule: &TypedRule, diagnostics: &mut Vec<DefinitionDiagnostic>) {
    if rule.rule_type != RuleTypeKind::StfMetadata {
        return;
    }
    let mut names = Vec::new();
    typed_check_column_names(&rule.check, &mut names);
    for name in names {
        if name != "file_tag_name" && name != "define.xml" {
            diagnostics.push(DefinitionDiagnostic::invalid(
                "Check",
                format!("column {name:?} is not part of the STF metadata projection"),
            ));
        }
    }
    for (index, name) in rule.output_variables.iter().enumerate() {
        if name.starts_with('$') || name == "study_id" {
            continue;
        }
        let path = format!("Outcome.Output Variables[{index}]");
        if name == "file_tag_name" {
            diagnostics.push(DefinitionDiagnostic {
                code: "unsupported_definition",
                path,
                message: "the STF file_tag_name projection is not an adopted output".to_string(),
                position: None,
            });
        } else {
            diagnostics.push(DefinitionDiagnostic::invalid(
                path,
                format!("output variable {name:?} is not part of the STF metadata projection"),
            ));
        }
    }
}

/// Whether a rule-wide Study check is scoped to the whole submission.
fn submission_wide_scope(scope: &ScopeSpec) -> bool {
    let unconstrained =
        |selector: &Option<Selector>| matches!(selector, None | Some(Selector::Any));
    matches!(scope.classes, Selector::Any)
        && unconstrained(&scope.domains_include)
        && scope.domains_exclude.is_none()
        && scope.use_cases.is_none()
        && scope.include_split_datasets.is_none()
        && unconstrained(&scope.subclasses_include)
        && scope.subclasses_exclude.is_none()
        && unconstrained(&scope.data_structures_include)
        && scope.data_structures_exclude.is_none()
        && unconstrained(&scope.datasets_include)
        && scope.datasets_exclude.is_none()
        && unconstrained(&scope.dataset_or_domain_include)
        && scope.dataset_or_domain_exclude.is_none()
        && scope.dataset_or_domain_include_split_datasets.is_none()
}

fn unsupported_shape(
    diagnostics: &mut Vec<DefinitionDiagnostic>,
    path: impl Into<String>,
    message: impl Into<String>,
) {
    diagnostics.push(DefinitionDiagnostic::unsupported(path, message));
}

/// The required values of every `file_tag_name` `not_contains_all`
/// fixed-list leaf in one check leaf — empty when the leaf is not
/// such a collection test. The Study STF reason adaptation uses
/// this to recognize the required-file-tag decomposition without
/// constraining its Boolean arrangement.
pub(crate) fn file_tag_not_contains_all_values(leaf: &TypedCheck) -> Option<Vec<String>> {
    if let TypedCheck::TableCheck(crate::check::table_checks::WholeTableCheck::Set(set)) = leaf
        && set.operator == crate::check::table_checks::TableSetOperator::NotContainsAll
        && set.name == "file_tag_name"
        && let crate::check::table_checks::TableSetOperand::Values(values) = &set.right
    {
        return Some(values.iter().cloned().collect());
    }
    None
}

/// Whether an operation kind is intrinsically bound to a target
/// dataset — reading its rows, schema, or submission attributes —
/// rather than the submission inventory, the references, or earlier
/// results. The Study submission context has no target, so these
/// operations have no meaning there regardless of their inputs.
pub(crate) fn target_bound_operation(kind: &OperationKind) -> bool {
    kind.requirements().target_bound
}

/// One Study submission-context capability violation. Admission is
/// decided by type, grain, and dependency — never by conformance to
/// a fixed shape — so every issue names the missing semantic
/// capability: the target the operation or leaf would read, the row
/// identity a submission verdict does not have, or the projection
/// the rowspace does not carry.
pub(crate) struct StudyCapabilityIssue {
    /// `unsupported_definition` for meaningful-but-undefined shapes,
    /// `invalid_definition` for references outside the static
    /// rowspace vocabulary.
    pub(crate) code: &'static str,
    /// The logical definition path.
    pub(crate) path: String,
    /// The human-readable reason.
    pub(crate) message: String,
}

/// Whether one leaf reads row values of its evaluation table, given
/// the operation signatures in scope. Schema-existence tests,
/// whole-table constants folded at binding time, scalar operation
/// results, and ungrouped collections consumed wholesale are
/// row-independent; everything else scans rows.
pub(crate) fn leaf_reads_rows(
    leaf: &TypedCheck,
    signatures: &std::collections::HashMap<&str, Signature>,
) -> bool {
    /// Whether the referenced result is a per-evaluation constant —
    /// scalar grain, or a whole-table set/list the binder folds into
    /// a constant presence or membership.
    fn constant_grain(
        id: &str,
        signatures: &std::collections::HashMap<&str, Signature>,
        sets: bool,
    ) -> bool {
        match signatures.get(id) {
            Some(signature) => {
                signature.grain == Grain::Scalar || (sets && signature.grain == Grain::Set)
            }
            None => false,
        }
    }
    match leaf {
        TypedCheck::Comparison(leaf) => {
            let left_reads = match &leaf.name {
                NameRef::Column(_) => true,
                NameRef::Operation(id) => !constant_grain(id, signatures, false),
            };
            let right_reads = match &leaf.operand {
                ComparisonOperand::Column(_) => true,
                ComparisonOperand::Operation(id) => !constant_grain(id, signatures, false),
                _ => false,
            };
            left_reads || right_reads
        }
        TypedCheck::Presence { name, operator } => {
            use crate::check::presence::PresenceOperator;
            match operator {
                PresenceOperator::Exists | PresenceOperator::NotExists => false,
                PresenceOperator::Empty | PresenceOperator::NonEmpty => match name {
                    NameRef::Column(_) => true,
                    NameRef::Operation(id) => !constant_grain(id, signatures, true),
                },
            }
        }
        TypedCheck::Membership {
            name,
            values,
            literal,
            ..
        } => {
            if *literal {
                return match values {
                    MembershipValues::Fixed(_) | MembershipValues::Computed(_) => false,
                    MembershipValues::MetadataList(_) => true,
                    MembershipValues::Operation(id) => match signatures.get(id.as_str()) {
                        Some(signature) => signature.grain != Grain::Set,
                        None => true,
                    },
                };
            }
            let left_reads = match name {
                NameRef::Column(_) => true,
                NameRef::Operation(id) => !constant_grain(id, signatures, false),
            };
            let right_reads = match values {
                MembershipValues::Fixed(_) | MembershipValues::Computed(_) => false,
                MembershipValues::MetadataList(_) => true,
                MembershipValues::Operation(id) => match signatures.get(id.as_str()) {
                    Some(signature) => signature.grain != Grain::Set,
                    None => true,
                },
            };
            left_reads || right_reads
        }
        TypedCheck::Regex { name, .. } => match name {
            NameRef::Column(_) => true,
            NameRef::Operation(id) => !constant_grain(id, signatures, false),
        },
        TypedCheck::StringCheck(leaf) => match leaf.grouped_set_id() {
            Some(id) => {
                let grouped_collection = matches!(
                    signatures.get(id),
                    Some(Signature {
                        grain: Grain::Grouped,
                        value: ValueType::ElementSet,
                        ..
                    })
                );
                !constant_grain(id, signatures, true) && !grouped_collection
            }
            None => true,
        },
        _ => true,
    }
}

/// The capability issues of one Study submission rule — the
/// target-free operation inputs, the row-independent leaf grain,
/// the static rowspace column vocabulary, and the projectable
/// output grains. Empty for rules outside the two Study submission
/// forms; STF rules at other sensitivities carry only the
/// sensitivity rejection.
pub(crate) fn study_capability_issues(rule: &TypedRule) -> Vec<StudyCapabilityIssue> {
    fn unsupported(path: impl Into<String>, message: impl Into<String>) -> StudyCapabilityIssue {
        StudyCapabilityIssue {
            code: "unsupported_definition",
            path: path.into(),
            message: message.into(),
        }
    }
    fn invalid(path: impl Into<String>, message: impl Into<String>) -> StudyCapabilityIssue {
        StudyCapabilityIssue {
            code: "invalid_definition",
            path: path.into(),
            message: message.into(),
        }
    }

    let mut issues = Vec::new();
    if rule.rule_type == RuleTypeKind::StfMetadata && rule.sensitivity != Sensitivity::Study {
        issues.push(unsupported(
            "Sensitivity",
            "STF Metadata Check currently supports only Study reporting",
        ));
        return issues;
    }
    let study_record =
        rule.rule_type == RuleTypeKind::RecordData && rule.sensitivity == Sensitivity::Study;
    let study_stf =
        rule.rule_type == RuleTypeKind::StfMetadata && rule.sensitivity == Sensitivity::Study;
    if !study_record && !study_stf {
        return issues;
    }

    if !rule.matches.is_empty() {
        issues.push(unsupported(
            "Match Datasets",
            "a Study submission evaluation has no target dataset to match",
        ));
    }
    if !rule.grouping.is_empty() {
        issues.push(unsupported(
            "Grouping_Variables",
            "a Study submission finding is a single verdict with no row groups",
        ));
    }
    if !submission_wide_scope(&rule.scope) {
        issues.push(unsupported(
            "Scope",
            "a Study submission evaluation is scoped to the whole submission",
        ));
    }

    // Operations must be evaluable without a target: cross-dataset
    // sources with an explicit domain resolve from the inventory,
    // while target-relative (domain-less) table reads, target
    // metadata reads, and row-aligned results have no meaning in the
    // submission context.
    for operation in &rule.operations {
        if let Some(source) = operation.kind.table_source()
            && source.domain.is_none()
        {
            issues.push(unsupported(
                operation.path.clone(),
                "a Study operation cannot read the target dataset — the submission context                  has no target; declare an explicit source domain",
            ));
            continue;
        }
        if target_bound_operation(&operation.kind) {
            issues.push(unsupported(
                operation.path.clone(),
                "this operation reads target dataset inputs the submission context does not have",
            ));
            continue;
        }
        if operation.signature().grain == Grain::RowAligned {
            issues.push(unsupported(
                operation.path.clone(),
                "a row-aligned operation result has no rows to align with in a Study                  submission evaluation",
            ));
        }
    }

    // Leaf capability: the submission rowspace is table-unit only.
    // Row-value reads have no row identity to report, and the only
    // columns are the STF projection's `file_tag_name` and the
    // `define.xml` reference pseudo-column (existence tests only).
    let signatures: std::collections::HashMap<&str, Signature> = rule
        .operations
        .iter()
        .map(|operation| (operation.id.as_str(), operation.signature()))
        .collect();
    // Clone-free walk: the tree may share subtrees, keyed by identity.
    let mut seen = std::collections::HashSet::new();
    let mut stack: Vec<(&TypedCheck, String)> = vec![(&rule.check, "Check".to_string())];
    while let Some((check, path)) = stack.pop() {
        if !seen.insert(check.node_key()) {
            continue;
        }
        match check {
            TypedCheck::All(children) | TypedCheck::Any(children) => {
                let kind = if matches!(check, TypedCheck::All(_)) {
                    "all"
                } else {
                    "any"
                };
                for (index, child) in children.iter().enumerate().rev() {
                    stack.push((child, format!("{path}.{kind}[{index}]")));
                }
                continue;
            }
            TypedCheck::Not(child) => {
                stack.push((child, format!("{path}.not")));
                continue;
            }
            _ => {}
        }
        if let TypedCheck::TableCheck(table_check) = check {
            if study_record {
                issues.push(unsupported(
                    path.clone(),
                    "a Study Record Data rowspace carries no table data for a whole-table leaf",
                ));
            }
            if table_check
                .column_names()
                .iter()
                .any(|name| *name == "define.xml")
            {
                issues.push(unsupported(
                    path.clone(),
                    "the define.xml reference pseudo-column carries no values a whole-table                      leaf could read",
                ));
            }
            continue;
        }
        if leaf_reads_rows(check, &signatures) {
            issues.push(unsupported(
                path.clone(),
                "a Study submission evaluation has no row-addressable input — the leaf reads                  row values the single submission verdict cannot report",
            ));
            continue;
        }
        // Constant leaves still reference the static rowspace
        // vocabulary: `define.xml` only as an existence test,
        // `file_tag_name` only in the STF projection.
        let mut names = Vec::new();
        typed_check_column_names(check, &mut names);
        for name in names {
            if name == "define.xml" {
                let existence = matches!(
                    check,
                    TypedCheck::Presence {
                        operator: crate::check::presence::PresenceOperator::Exists
                            | crate::check::presence::PresenceOperator::NotExists,
                        ..
                    }
                );
                if !existence {
                    issues.push(unsupported(
                        path.clone(),
                        "define.xml is a reference input whose availability only existence                          operators test",
                    ));
                }
            } else if study_record {
                issues.push(invalid(
                    path.clone(),
                    format!("column {name:?} is not part of the Study submission rowspace"),
                ));
            }
        }
    }

    // Outputs project once per submission: operation results of
    // scalar or whole-table-set grain, plus the STF `study_id`
    // document constant. Grouped and row-aligned results key on rows
    // the submission verdict does not have; plain column names have
    // no rowspace rows to project.
    for (index, output) in rule.output_variables.iter().enumerate() {
        let path = format!("Outcome.Output Variables[{index}]");
        if output.starts_with('$') {
            if let Some(signature) = rule
                .operations
                .iter()
                .find(|operation| &operation.id == output)
                .map(|operation| operation.signature())
                && matches!(signature.grain, Grain::Grouped | Grain::RowAligned)
            {
                issues.push(unsupported(
                    path,
                    "a grouped or row-aligned operation result cannot project in a Study                      submission finding",
                ));
            }
        } else if study_record {
            issues.push(unsupported(
                path,
                "a Study Record Data finding projects operation results only — the rowspace                  has no columns",
            ));
        }
    }
    issues
}

/// Validates the rule-wide Study shapes the typed pipeline admits.
/// Admission is capability-based — type, grain, and dependency —
/// never conformance to a fixed decomposition: every diagnostic
/// names the semantic input the submission context lacks. Names
/// outside the static STF projection stay plain invalid references.
fn validate_rule_wide_study_shape(rule: &TypedRule, diagnostics: &mut Vec<DefinitionDiagnostic>) {
    let study_record =
        rule.rule_type == RuleTypeKind::RecordData && rule.sensitivity == Sensitivity::Study;
    let study_stf =
        rule.rule_type == RuleTypeKind::StfMetadata && rule.sensitivity == Sensitivity::Study;
    if !study_record && !study_stf {
        validate_define_xml_leaf_context(&rule.check, diagnostics);
    }
    for issue in study_capability_issues(rule) {
        diagnostics.push(DefinitionDiagnostic {
            code: issue.code,
            path: issue.path,
            message: issue.message,
            position: None,
        });
    }
}

fn validate_define_xml_leaf_context(
    check: &TypedCheck,
    diagnostics: &mut Vec<DefinitionDiagnostic>,
) {
    let mut pending = vec![(check, "Check".to_string())];
    let mut seen = std::collections::HashSet::new();
    while let Some((check, path)) = pending.pop() {
        if !seen.insert(check.node_key()) {
            continue;
        }
        match check {
            TypedCheck::All(children) | TypedCheck::Any(children) => {
                let kind = if matches!(check, TypedCheck::All(_)) {
                    "all"
                } else {
                    "any"
                };
                for (index, child) in children.iter().enumerate().rev() {
                    pending.push((child, format!("{path}.{kind}[{index}]")));
                }
            }
            TypedCheck::Not(child) => pending.push((child, format!("{path}.not"))),
            TypedCheck::Presence {
                name: NameRef::Column(name),
                ..
            } if name == "define.xml" => {
                diagnostics.push(DefinitionDiagnostic::invalid(
                    format!("{path}.name"),
                    "define.xml is a Study reference input, not a dataset column",
                ));
            }
            _ => {}
        }
    }
}

/// Validates plain output names against each fixed metadata projection.
/// `$id` references are validated against the operation declarations
/// separately. `CellDefineVlm` is excluded because its adopted sibling
/// outputs are raw submitted fields rather than fixed projection names;
/// `DatasetContentsDefine` has its own domain-pattern output contract.
fn validate_metadata_output_names(rule: &TypedRule, diagnostics: &mut Vec<DefinitionDiagnostic>) {
    if rule.rule_type == RuleTypeKind::DomainPresence {
        for (index, name) in rule.output_variables.iter().enumerate() {
            if !name.starts_with('$') && !crate::core::scope::is_dataset_name(name) {
                diagnostics.push(DefinitionDiagnostic::invalid(
                    format!("Outcome.Output Variables[{index}]"),
                    format!("output variable {name:?} is not a domain name"),
                ));
            }
        }
        return;
    }
    let RuleTypeKind::Metadata(kind) = rule.rule_type else {
        return;
    };
    if matches!(
        kind,
        crate::reference::metadata::MetadataRuleKind::CellDefineVlm
            | crate::reference::metadata::MetadataRuleKind::DatasetContentsDefine
    ) {
        return;
    }
    let columns = crate::reference::metadata::metadata_columns(kind);
    for (index, name) in rule.output_variables.iter().enumerate() {
        if name.starts_with('$') || columns.contains(&name.as_str()) {
            continue;
        }
        diagnostics.push(DefinitionDiagnostic::invalid(
            format!("Outcome.Output Variables[{index}]"),
            format!("output variable {name:?} is not part of the {kind:?} metadata projection"),
        ));
    }
}

fn validate_fixed_metadata_check(rule: &TypedRule, diagnostics: &mut Vec<DefinitionDiagnostic>) {
    let RuleTypeKind::Metadata(
        kind @ (crate::reference::metadata::MetadataRuleKind::Dataset
        | crate::reference::metadata::MetadataRuleKind::Variable),
    ) = rule.rule_type
    else {
        return;
    };
    let columns = crate::reference::metadata::metadata_columns(kind);
    let mut names = Vec::new();
    typed_check_column_names(&rule.check, &mut names);
    let mut unsupported = |path: String, name: &str| {
        diagnostics.push(DefinitionDiagnostic {
            code: "unsupported_definition",
            path,
            message: format!("column {name:?} is not part of the {kind:?} metadata projection"),
            position: None,
        });
    };
    if let Some(name) = names.iter().find(|name| !columns.contains(&name.as_str())) {
        unsupported("Check".to_string(), name);
    }
    let replacement = TypedCheck::Presence {
        name: NameRef::Column(columns[0].to_string()),
        operator: crate::check::presence::PresenceOperator::Exists,
    };
    let rewritten;
    let preflight_check = if rule
        .check
        .leaves()
        .any(|leaf| matches!(leaf, TypedCheck::UserOutcome { .. }))
    {
        rewritten = rule.check.map_leaves(|leaf| match leaf {
            TypedCheck::UserOutcome { .. } => replacement.clone(),
            _ => leaf.clone(),
        });
        &rewritten
    } else {
        &rule.check
    };
    let table = crate::reference::metadata::static_metadata_table(kind);
    let results = crate::rule::eval::operations::OperationResults::empty();
    let budget = crate::Budget::default();
    if let Ok(bound) = crate::rule::eval::binding::bind_physical_check(
        &preflight_check,
        &results,
        None,
        &table,
        &budget,
        None,
    ) && let Err(failure) =
        crate::check::engine::TableEvaluator::new(bound.plan(), &table, &budget)
        && matches!(
            failure.error(),
            crate::EvaluationError::UnsupportedType { .. }
                | crate::EvaluationError::IncompatibleTypes { .. }
        )
    {
        diagnostics.push(DefinitionDiagnostic::invalid(
            "Check",
            failure.error().to_string(),
        ));
    }
}

/// Whether a result signature is the keyed integer capability the
/// submitted-cell rowspace can project through its exact `variable_name`
/// key. The producer is irrelevant; positional row alignment and keyed
/// collections do not satisfy this contract.
pub(crate) fn variable_name_keyed_integer(signature: Signature) -> bool {
    matches!(
        signature,
        Signature {
            grain: Grain::RowAligned,
            value: ValueType::Integer,
            alignment: Some(RowspaceAlignment::VariableNameKeyed),
        }
    )
}

/// Whether a node is in the adopted Group-form value-check language:
/// nested `all`/`any` comparison and emptiness leaves over the typed
/// length columns or keyed integer operation results. The
/// The Group form admits no `not` and never scans the raw value.
pub(crate) fn cell_variable_group_value_leaf_admitted(
    check: &TypedCheck,
    keyed_integer: &dyn Fn(&str) -> bool,
) -> bool {
    fn group_leaf_name(name: &NameRef, keyed_integer: &dyn Fn(&str) -> bool) -> bool {
        match name {
            NameRef::Column(name) => {
                matches!(name.as_str(), "variable_length" | "variable_value_length")
            }
            NameRef::Operation(id) => keyed_integer(id),
        }
    }
    fn walk(
        check: &TypedCheck,
        keyed_integer: &dyn Fn(&str) -> bool,
        memo: &mut std::collections::HashMap<(u8, *const ()), bool>,
    ) -> bool {
        if let Some(result) = memo.get(&check.node_key()) {
            return *result;
        }
        let result = match check {
            TypedCheck::All(children) | TypedCheck::Any(children) => children
                .iter()
                .all(|child| walk(child, keyed_integer, memo)),
            TypedCheck::Comparison(leaf) => {
                group_leaf_name(&leaf.name, keyed_integer)
                    && leaf.conversion.is_none()
                    && match &leaf.operand {
                        ComparisonOperand::Operation(id) => keyed_integer(id),
                        _ => true,
                    }
            }
            TypedCheck::Presence { name, operator } => {
                group_leaf_name(name, keyed_integer)
                    && matches!(
                        operator,
                        crate::check::presence::PresenceOperator::Empty
                            | crate::check::presence::PresenceOperator::NonEmpty
                    )
            }
            _ => false,
        };
        memo.insert(check.node_key(), result);
        result
    }
    walk(check, keyed_integer, &mut std::collections::HashMap::new())
}

/// Whether a leaf has per-row cell-projection semantics. Whole-table,
/// dictionary, row-list, collection, enumerated-column, and user
/// outcome leaves do not denote a predicate over one projected cell
/// row and therefore stay outside the submitted-cell vocabulary.
fn submitted_cell_leaf_family_admitted(check: &TypedCheck) -> bool {
    check.leaves().all(|leaf| {
        matches!(
            leaf,
            TypedCheck::Comparison(_)
                | TypedCheck::Presence { .. }
                | TypedCheck::Membership { .. }
                | TypedCheck::Regex { .. }
                | TypedCheck::StringCheck(_)
                | TypedCheck::Date(_)
        )
    })
}

/// Validates the submitted-cell check shapes at definition time. The
/// selector/value boundary is column-reference based rather than a
/// per-operator whitelist: schema-only subtrees select fields, every
/// row-value-bearing subtree scans cells. Rowspace-independent
/// operation results compose in either partition; keyed integer
/// results remain the Group form's keyed length capability.
fn validate_submitted_cell_shape(
    rule: &TypedRule,
    signatures: &DefinitionSignatures<'_>,
    diagnostics: &mut Vec<DefinitionDiagnostic>,
) {
    let RuleTypeKind::Metadata(kind) = rule.rule_type else {
        return;
    };
    if !matches!(
        kind,
        crate::reference::metadata::MetadataRuleKind::CellDatasetMetadata
            | crate::reference::metadata::MetadataRuleKind::CellVariableMetadata
    ) {
        return;
    }

    let dataset_kind = kind == crate::reference::metadata::MetadataRuleKind::CellDatasetMetadata;
    let type_name = if dataset_kind {
        "a Value Check with Dataset Metadata"
    } else {
        "a Value Check with Variable Metadata"
    };
    for (rejected, path) in [
        (!rule.matches.is_empty(), "Match Datasets"),
        (
            if dataset_kind {
                !matches!(rule.sensitivity, Sensitivity::Record | Sensitivity::Dataset)
            } else {
                !matches!(rule.sensitivity, Sensitivity::Record | Sensitivity::Group)
            },
            "Sensitivity",
        ),
    ] {
        if rejected {
            unsupported_shape(
                diagnostics,
                path,
                format!("{type_name} does not adopt this {path} shape"),
            );
            return;
        }
    }

    let columns = crate::reference::metadata::metadata_columns(kind);
    let mut names = Vec::new();
    typed_check_column_names(&rule.check, &mut names);
    if let Some(name) = names.iter().find(|name| !columns.contains(&name.as_str())) {
        unsupported_shape(
            diagnostics,
            "Check",
            format!("column {name:?} is not part of the {kind:?} metadata projection"),
        );
        return;
    }
    if !submitted_cell_leaf_family_admitted(&rule.check) {
        unsupported_shape(
            diagnostics,
            "Check",
            format!("{type_name} does not adopt this check leaf family"),
        );
        return;
    }

    let keyed_integer = |id: &str| {
        matches!(
            signatures.get(id),
            Some(Some(signature)) if variable_name_keyed_integer(*signature)
        )
    };
    let group_form = !dataset_kind && rule.sensitivity == Sensitivity::Group;
    let forced_group_value = |child: &TypedCheck| {
        group_form && cell_variable_group_value_leaf_admitted(child, &keyed_integer)
    };
    let partition = partition_submitted_cell_check(
        kind,
        &rule.check,
        &keyed_integer,
        Some(&forced_group_value),
    );

    if dataset_kind {
        if partition.values.is_empty() {
            unsupported_shape(
                diagnostics,
                "Check",
                "a Value Check with Dataset Metadata requires a value leaf",
            );
            return;
        }
        if rule.sensitivity == Sensitivity::Dataset
            && rule
                .output_variables
                .iter()
                .any(|name| name == "row_number")
        {
            unsupported_shape(
                diagnostics,
                "Outcome.Output Variables",
                "a Dataset-sensitivity cell finding does not adopt the per-row row_number output",
            );
        }
        return;
    }

    if group_form {
        if rule.grouping != ["variable_name".to_string()] {
            unsupported_shape(
                diagnostics,
                "Grouping_Variables",
                "a Group Value Check with Variable Metadata requires Grouping_Variables: [variable_name]",
            );
            return;
        }
        if partition.selectors.is_empty() || partition.values.is_empty() {
            unsupported_shape(
                diagnostics,
                "Check",
                "a Group Value Check with Variable Metadata requires schema selectors and value leaves",
            );
            return;
        }
        if partition
            .values
            .iter()
            .any(|child| !cell_variable_group_value_leaf_admitted(child, &keyed_integer))
        {
            unsupported_shape(
                diagnostics,
                "Check",
                "a Group Value Check with Variable Metadata does not scan raw variable_value cells",
            );
            return;
        }
    }

    if let Some(name) = rule.output_variables.iter().find(|name| {
        if !name.starts_with('$') {
            return false;
        }
        match signatures.get(name.as_str()) {
            Some(Some(signature)) => {
                let row_invariant = matches!(signature.grain, Grain::Scalar | Grain::Set);
                !(row_invariant || variable_name_keyed_integer(*signature))
            }
            _ => true,
        }
    }) {
        unsupported_shape(
            diagnostics,
            "Outcome.Output Variables",
            format!("output variable {name:?} cannot project in this metadata rowspace"),
        );
    }
}

/// Validates the fixed shape `Dataset Contents Check against Define XML`
/// adopts. Only the first unsupported capability is reported.
fn validate_define_contents_shape(
    rule: &TypedRule,
    signatures: &DefinitionSignatures<'_>,
    diagnostics: &mut Vec<DefinitionDiagnostic>,
) {
    if rule.rule_type
        != RuleTypeKind::Metadata(
            crate::reference::metadata::MetadataRuleKind::DatasetContentsDefine,
        )
    {
        return;
    }
    let mut unsupported = |path: &str| {
        diagnostics.push(DefinitionDiagnostic {
            code: "unsupported_definition",
            path: path.to_string(),
            message: format!(
                "Dataset Contents Check against Define XML does not adopt this {path} shape"
            ),
            position: None,
        });
    };
    if !matches!(rule.sensitivity, Sensitivity::Record | Sensitivity::Dataset) {
        unsupported("Sensitivity");
        return;
    }
    let operation_supported = if rule.sensitivity == Sensitivity::Record {
        rule.operations.is_empty()
    } else {
        true
    };
    if !operation_supported {
        unsupported("Operations");
        return;
    }
    if !rule.matches.is_empty() {
        unsupported("Match Datasets");
        return;
    }
    if !rule.grouping.is_empty() {
        unsupported("Grouping_Variables");
        return;
    }

    if rule.sensitivity == Sensitivity::Record {
        let mut names = Vec::new();
        typed_check_column_names(&rule.check, &mut names);
        let check_supported = names.iter().all(|name| {
            matches!(
                name.as_str(),
                "define_dataset_key_sequence" | "define_key_sequence_is_unique"
            )
        }) && define_contents_record_leaf_admitted(&rule.check);
        if !check_supported {
            unsupported("Check");
            return;
        }
        if rule.output_variables.iter().any(|name| {
            !matches!(
                name.as_str(),
                "define_dataset_key_sequence" | "define_key_sequence_is_unique"
            )
        }) {
            unsupported("Outcome.Output Variables");
        }
        return;
    }

    if !define_contents_dataset_leaf_admitted(&rule.check, signatures) {
        unsupported("Check");
        return;
    }
    if rule.output_variables.iter().any(|name| {
        !matches!(
            name.as_str(),
            "domain" | "DOMAIN" | "define_dataset_class" | "define_dataset_is_non_standard"
        ) && !crate::rule::term_columns::is_domain_pattern(name)
    }) {
        unsupported("Outcome.Output Variables");
    }
}

/// Whether a Record-form contents check avoids leaf kinds outside the
/// adopted projection interface.
fn define_contents_record_leaf_admitted(check: &TypedCheck) -> bool {
    check.all_leaves_admitted(|leaf| {
        !matches!(
            leaf,
            TypedCheck::TableCheck(_)
                | TypedCheck::Enumerated { .. }
                | TypedCheck::DictionaryCheck(_)
                | TypedCheck::MeddraVersion(_)
                | TypedCheck::RowList(_)
                | TypedCheck::MetadataCollection(_)
                | TypedCheck::Membership {
                    values: MembershipValues::Operation(_),
                    ..
                }
        )
    })
}

/// Whether a Dataset-form contents check uses only the exact admitted
/// Library-boolean, class-attribute, domain-pattern-presence, and
/// standard-domain-membership leaves.
fn define_contents_dataset_leaf_admitted(
    check: &TypedCheck,
    signatures: &DefinitionSignatures<'_>,
) -> bool {
    let text_collection = |id: &str| {
        matches!(
            signatures.get(id),
            Some(Some(Signature {
                grain: Grain::Set,
                value: ValueType::TextList | ValueType::ElementSet,
                ..
            }))
        )
    };
    let boolean_scalar = |id: &str| {
        matches!(
            signatures.get(id),
            Some(Some(Signature {
                grain: Grain::Scalar,
                value: ValueType::Boolean,
                ..
            }))
        )
    };
    check.all_leaves_admitted(|leaf| match leaf {
        TypedCheck::Comparison(ComparisonLeaf {
            name: NameRef::Operation(id),
            operator:
                crate::check::comparison::Operator::EqualTo
                | crate::check::comparison::Operator::NotEqualTo,
            operand,
            conversion: None,
        }) => {
            boolean_scalar(id)
                && match operand {
                    ComparisonOperand::Boolean(_) => true,
                    ComparisonOperand::Text(text) => matches!(text.as_str(), "True" | "False"),
                    _ => false,
                }
        }
        TypedCheck::Comparison(ComparisonLeaf {
            name: NameRef::Column(name),
            operator:
                crate::check::comparison::Operator::EqualTo
                | crate::check::comparison::Operator::NotEqualTo,
            operand: ComparisonOperand::Text(_),
            conversion: None,
        }) => matches!(
            name.as_str(),
            "define_dataset_class" | "define_dataset_is_non_standard"
        ),
        TypedCheck::Presence {
            name: NameRef::Column(name),
            operator: crate::check::presence::PresenceOperator::NotExists,
        } => crate::rule::term_columns::is_domain_pattern(name),
        TypedCheck::Membership {
            name: NameRef::Column(name),
            values: MembershipValues::Operation(id),
            mode:
                crate::check::membership::MembershipMode::Whole {
                    negated: false,
                    case_insensitive: false,
                },
            literal: false,
        } => name == "DOMAIN" && text_collection(id),
        _ => false,
    })
}

/// Validates the fixed shape `Domain Presence Check against Define XML`
/// adopts. Only the first unsupported definition field is reported, in
/// declaration order.
fn validate_define_presence_shape(
    rule: &TypedRule,
    signatures: &DefinitionSignatures<'_>,
    diagnostics: &mut Vec<DefinitionDiagnostic>,
) {
    if rule.rule_type
        != RuleTypeKind::Metadata(
            crate::reference::metadata::MetadataRuleKind::DomainPresenceDefine,
        )
    {
        return;
    }
    let mut unsupported = |path: &str| {
        diagnostics.push(DefinitionDiagnostic {
            code: "unsupported_definition",
            path: path.to_string(),
            message: format!(
                "Domain Presence Check against Define XML does not adopt this {path} shape"
            ),
            position: None,
        });
    };
    if rule.sensitivity != Sensitivity::Record {
        unsupported("Sensitivity");
        return;
    }
    let submission_wide = matches!(rule.scope.classes, Selector::Any)
        && matches!(rule.scope.domains_include, None | Some(Selector::Any))
        && rule.scope.domains_exclude.is_none()
        && rule.scope.use_cases.is_none()
        && rule.scope.include_split_datasets.is_none();
    if !submission_wide {
        unsupported("Scope");
        return;
    }
    for operation in &rule.operations {
        if let Some(source) = operation.kind.table_source()
            && source.domain.is_none()
        {
            unsupported("Operations");
            return;
        }
        if target_bound_operation(&operation.kind)
            || matches!(
                operation.signature().grain,
                Grain::Grouped | Grain::RowAligned
            )
        {
            unsupported("Operations");
            return;
        }
    }
    if !rule.matches.is_empty() {
        unsupported("Match Datasets");
        return;
    }
    if !rule.grouping.is_empty() {
        unsupported("Grouping_Variables");
        return;
    }
    if !define_presence_leaf_admitted(&rule.check, signatures) {
        unsupported("Check");
        return;
    }
    let output_supported = |output: &String| {
        if output.starts_with('$') {
            rule.operations
                .iter()
                .find(|operation| &operation.id == output)
                .map(|operation| {
                    matches!(
                        (operation.signature().grain, operation.signature().value),
                        (Grain::Scalar, _)
                            | (Grain::Set, ValueType::TextList)
                            | (Grain::Set, ValueType::ElementSet)
                    )
                })
                .unwrap_or(true)
        } else {
            crate::reference::metadata::metadata_columns(
                crate::reference::metadata::MetadataRuleKind::DomainPresenceDefine,
            )
            .contains(&output.as_str())
        }
    };
    if rule
        .output_variables
        .iter()
        .any(|output| !output_supported(output))
    {
        unsupported("Outcome.Output Variables");
    }
}

/// Whether a Define-presence check tree uses only the admitted leaves.
fn define_presence_leaf_admitted(
    check: &TypedCheck,
    signatures: &DefinitionSignatures<'_>,
) -> bool {
    let scalar_operation_type = |id: &str| match signatures.get(id) {
        Some(Some(Signature {
            grain: Grain::Scalar,
            value,
            ..
        })) => Some(*value),
        _ => None,
    };
    let collection_operation = |id: &str| {
        matches!(
            signatures.get(id),
            Some(Some(Signature {
                grain: Grain::Set,
                value: ValueType::TextList | ValueType::ElementSet,
                ..
            }))
        )
    };
    check.all_leaves_admitted(|leaf| match leaf {
        TypedCheck::Comparison(ComparisonLeaf {
            name: NameRef::Column(name),
            operator:
                crate::check::comparison::Operator::EqualTo
                | crate::check::comparison::Operator::NotEqualTo,
            operand,
            conversion: None,
        }) if name == "define_dataset_has_no_data" => match operand {
            ComparisonOperand::Boolean(_) => true,
            ComparisonOperand::Text(text) => matches!(text.as_str(), "True" | "False"),
            _ => false,
        },
        TypedCheck::Comparison(ComparisonLeaf {
            name: NameRef::Column(name),
            operator:
                crate::check::comparison::Operator::EqualTo
                | crate::check::comparison::Operator::NotEqualTo,
            operand: ComparisonOperand::Text(_),
            conversion: None,
        }) => name == "define_dataset_name",
        // Operation results are consumed by type and grain, not by
        // producer: scalar results feed scalar comparisons on this
        // fixed rowspace.
        TypedCheck::Comparison(comparison) => {
            let operation_driven = matches!(comparison.name, NameRef::Operation(_))
                || matches!(comparison.operand, ComparisonOperand::Operation(_));
            if !operation_driven {
                return false;
            }
            let fixed_text = |name: &str| matches!(name, "define_dataset_name" | "filename");
            let mut operation_types = Vec::new();
            let mut reads_fixed_text = false;
            let left = match &comparison.name {
                NameRef::Operation(id) => {
                    let value = scalar_operation_type(id);
                    operation_types.extend(value);
                    value.is_some()
                }
                NameRef::Column(name) => {
                    reads_fixed_text = fixed_text(name);
                    reads_fixed_text
                }
            };
            let right = match &comparison.operand {
                ComparisonOperand::Operation(id) => {
                    let value = scalar_operation_type(id);
                    operation_types.extend(value);
                    value.is_some()
                }
                ComparisonOperand::Column(name) => {
                    let fixed = fixed_text(name);
                    reads_fixed_text |= fixed;
                    fixed
                }
                _ => true,
            };
            // `define_dataset_name` and `filename` are known Utf8
            // columns in this fixed rowspace. Unlike a physical data
            // column, their type is not schema-resolution business, so
            // a non-text scalar cannot type-fit them at definition time.
            left && right
                && !(comparison.operator.is_ordering()
                    && (reads_fixed_text
                        || operation_types
                            .iter()
                            .any(|value| *value == ValueType::Text)))
                && (!reads_fixed_text
                    || operation_types
                        .iter()
                        .all(|value| *value == ValueType::Text))
        }
        TypedCheck::Presence {
            name: NameRef::Column(name),
            operator:
                crate::check::presence::PresenceOperator::Empty
                | crate::check::presence::PresenceOperator::NonEmpty,
        } => name == "filename",
        // A whole-evaluation text collection can feed a membership
        // test against either text column of the ItemGroupDef rows.
        TypedCheck::Membership {
            name: NameRef::Column(name),
            values: MembershipValues::Operation(id),
            literal: false,
            ..
        } => {
            matches!(name.as_str(), "define_dataset_name" | "filename") && collection_operation(id)
        }
        _ => false,
    })
}

/// The reporting-shape constraint: `Sensitivity` is the finding
/// collapse applied uniformly after evaluation, so it combines with
/// every rule type — except that collapsing per group is undefined
/// without the keys that define the groups. The upstream sensitivity
/// guide names `Grouping_Variables` the required input of the Group
/// form, and every published Group rule carries a non-empty list.
/// Only the Group form validates declared keys: they are checked for
/// canonical naming and duplication. Fixed metadata projections whose
/// columns are known at definition time also reject a key outside that
/// projection here; raw data-column availability remains a
/// schema-resolution concern. No
/// rule-type or operation-admission gates are introduced here.
/// The first capability violation of a `Value Check against Define XML
/// VLM`, in the same order the runtime admission inspects them.
pub(crate) fn cell_vlm_capability_issue(rule: &TypedRule) -> Option<DefinitionDiagnostic> {
    if rule.rule_type
        != RuleTypeKind::Metadata(crate::reference::metadata::MetadataRuleKind::CellDefineVlm)
    {
        return None;
    }
    let unsupported =
        |path: &str, message: String| Some(DefinitionDiagnostic::unsupported(path, message));
    for (rejected, path) in [
        (!rule.matches.is_empty(), "Match Datasets"),
        (!rule.grouping.is_empty(), "Grouping_Variables"),
        (!rule.operations.is_empty(), "Operations"),
        (rule.sensitivity != Sensitivity::Record, "Sensitivity"),
    ] {
        if rejected {
            return unsupported(
                path,
                format!("a Value Check against Define XML VLM does not adopt this {path} shape"),
            );
        }
    }
    if vlm_check_shape(&rule.check).is_none() {
        return unsupported(
            "Check",
            "a Value Check against Define XML VLM does not adopt this Check shape".to_string(),
        );
    }
    if let Some(name) = rule.output_variables.iter().find(|name| {
        !matches!(
            name.as_str(),
            "variable_name" | "variable_value" | "row_number" | "define_vlm_ccode"
        ) && !matches!(
            crate::core::name::name_form(name),
            crate::core::name::NameForm::Plain | crate::core::name::NameForm::Prefixed
        )
    }) {
        return unsupported(
            "Outcome.Output Variables",
            format!(
                "output variable {name:?} is not a metadata column of a Value Check against Define XML VLM"
            ),
        );
    }
    None
}

/// Returns the selected variable and root children of an adopted
/// `Value Check against Define XML VLM` check shape: exactly one
/// `variable_name equal_to <text literal>` selector, at least one
/// `define_vlm_ccode` `equal_to`/`not_equal_to` literal, and one or
/// more adopted sibling leaves, and nothing else.
pub(crate) fn vlm_check_shape(check: &TypedCheck) -> Option<(&str, &[TypedCheck])> {
    let comparison =
        |leaf: &ComparisonLeaf, name: &str, operators: &[crate::check::comparison::Operator]| {
            matches!(&leaf.name, NameRef::Column(column) if column == name)
                && operators.contains(&leaf.operator)
                && matches!(leaf.operand, ComparisonOperand::Text(_))
                && leaf.conversion.is_none()
        };
    let TypedCheck::All(children) = check else {
        return None;
    };
    let mut variable = None;
    let mut ccodes = 0usize;
    let mut siblings = 0usize;
    for child in children.iter() {
        match child {
            TypedCheck::Comparison(leaf)
                if comparison(
                    leaf,
                    "variable_name",
                    &[crate::check::comparison::Operator::EqualTo],
                ) =>
            {
                let ComparisonOperand::Text(text) = &leaf.operand else {
                    unreachable!("selector admission checks the operand")
                };
                if variable.replace(text.as_str()).is_some() {
                    return None;
                }
            }
            TypedCheck::Comparison(leaf)
                if comparison(
                    leaf,
                    "define_vlm_ccode",
                    [
                        crate::check::comparison::Operator::EqualTo,
                        crate::check::comparison::Operator::NotEqualTo,
                    ]
                    .as_slice(),
                ) =>
            {
                ccodes += 1;
            }
            child if vlm_sibling(child).is_some() => siblings += 1,
            _ => return None,
        }
    }
    (ccodes >= 1 && siblings >= 1).then_some((variable?, children.as_slice()))
}

/// One raw sibling column a VLM check reads through an adopted
/// presence leaf or literal text equality comparison.
pub(crate) fn vlm_sibling(check: &TypedCheck) -> Option<&str> {
    use crate::check::comparison::Operator;
    use crate::check::presence::PresenceOperator;
    let name = match check {
        TypedCheck::Presence {
            name: NameRef::Column(name),
            operator: PresenceOperator::Empty | PresenceOperator::NonEmpty,
        } => name,
        TypedCheck::Comparison(ComparisonLeaf {
            name: NameRef::Column(name),
            operator: Operator::EqualTo | Operator::NotEqualTo,
            operand: ComparisonOperand::Text(_),
            conversion: None,
        }) => name,
        _ => return None,
    };
    matches!(
        crate::core::name::name_form(name),
        crate::core::name::NameForm::Plain | crate::core::name::NameForm::Prefixed
    )
    .then_some(name.as_str())
}

/// Whether one typed check node is an adopted `Global Value Check
/// with Variable Metadata` leaf: ordinary row-wise comparison,
/// presence, regex, date, and set-free string leaves under
/// `all`/`any`/`not` — rejecting table-wide, enumerated, dictionary,
/// row-list, collection, and set leaves.
pub(crate) fn global_length_leaf_admitted(check: &TypedCheck) -> bool {
    check.all_leaves_admitted(|leaf| match leaf {
        TypedCheck::Comparison(_)
        | TypedCheck::Presence { .. }
        | TypedCheck::Regex { .. }
        | TypedCheck::Date(_) => true,
        TypedCheck::StringCheck(check) => {
            check.set_id().is_none() && check.grouped_set_id().is_none()
        }
        _ => false,
    })
}

/// The fixed projection vocabulary of the global length summary —
/// beside the aggregate `$id` columns.
pub(crate) const GLOBAL_LENGTH_COLUMNS: [&str; 6] = [
    "variable_name",
    "variable_data_type",
    "variable_length",
    "variable_max_value_length",
    "dataset_name",
    "filter_by_dataset",
];

/// The first adoption boundary a `Global Value Check with Variable
/// Metadata` violates, if any — `(path, message)` for the per-entry
/// `Unsupported` diagnostic.
pub(crate) fn global_lengths_capability_issue(rule: &TypedRule) -> Option<DefinitionDiagnostic> {
    if rule.rule_type
        != RuleTypeKind::Metadata(
            crate::reference::metadata::MetadataRuleKind::GlobalVariableLength,
        )
    {
        return None;
    }
    let unsupported = |path: &'static str, what: &str| {
        Some(DefinitionDiagnostic::unsupported(
            path,
            format!("a Global Value Check with Variable Metadata does not adopt {what}"),
        ))
    };
    if !rule.matches.is_empty() {
        return unsupported("Match Datasets", "Match Datasets");
    }
    if rule.sensitivity != Sensitivity::Group {
        return unsupported("Sensitivity", "this Sensitivity");
    }
    // The grouping names are a required set — the declared order
    // only orders the projected key columns.
    let required = ["variable_name", "dataset_name", "filter_by_dataset"];
    if rule.grouping.len() != required.len()
        || required
            .iter()
            .any(|key| !rule.grouping.iter().any(|name| name == key))
    {
        return unsupported("Grouping_Variables", "these Grouping_Variables");
    }
    // Input capability: the cross-submission rowspace connects the
    // validated variable-length summaries. Operation declarations that
    // neither the Check nor the outputs consume never connect an input;
    // referenced non-measure operations have no meaningful input here
    // (in particular a target-bound `domain_label`), so they are an
    // explicit capability failure rather than a deferred DAG error.
    let mut referenced = std::collections::HashSet::new();
    referenced.extend(rule.check.operation_references());
    referenced.extend(
        rule.output_variables
            .iter()
            .filter(|name| name.starts_with('$'))
            .map(String::as_str),
    );
    for operation in &rule.operations {
        if !referenced.contains(operation.id.as_str()) {
            continue;
        }
        match &operation.kind {
            OperationKind::VariableLength(_) => {}
            OperationKind::DomainLabel => {
                return unsupported("Operations", "a target-domain operation input");
            }
            _ => return unsupported("Operations", "this operation input"),
        }
    }
    if !global_length_leaf_admitted(&rule.check) {
        return unsupported("Check", "this Check leaf");
    }
    let mut names = Vec::new();
    typed_check_column_names(&rule.check, &mut names);
    if let Some(name) = names
        .iter()
        .find(|name| !name.starts_with('$') && !GLOBAL_LENGTH_COLUMNS.contains(&name.as_str()))
    {
        return Some(DefinitionDiagnostic::invalid(
            "Check",
            format!(
                "column {name:?} is not a Global Value Check with Variable Metadata metadata column"
            ),
        ));
    }
    if let Some(name) = rule
        .output_variables
        .iter()
        .find(|name| !name.starts_with('$') && !GLOBAL_LENGTH_COLUMNS.contains(&name.as_str()))
    {
        return Some(DefinitionDiagnostic::invalid(
            "Outcome.Output Variables",
            format!(
                "output variable {name:?} is not a Global Value Check with Variable Metadata metadata column"
            ),
        ));
    }
    None
}

/// The first capability violation of a `Value Check against Define XML
/// Variable`, excluding input availability.
pub(crate) fn cell_define_capability_issue(rule: &TypedRule) -> Option<DefinitionDiagnostic> {
    if rule.rule_type
        != RuleTypeKind::Metadata(crate::reference::metadata::MetadataRuleKind::CellDefine)
    {
        return None;
    }
    let unsupported =
        |path: &str, message: String| Some(DefinitionDiagnostic::unsupported(path, message));
    for (rejected, path) in [
        (!rule.matches.is_empty(), "Match Datasets"),
        (rule.sensitivity != Sensitivity::Record, "Sensitivity"),
    ] {
        if rejected {
            return unsupported(
                path,
                format!(
                    "a Value Check against Define XML Variable does not adopt this {path} shape"
                ),
            );
        }
    }
    if !cell_define_leaf_admitted(&rule.check, rule) {
        return unsupported(
            "Check",
            "a Value Check against Define XML Variable does not adopt this Check shape".to_string(),
        );
    }
    if let Some(name) = rule.output_variables.iter().find(|name| {
        !matches!(
            name.as_str(),
            "variable_name" | "variable_value" | "row_number"
        ) && !crate::operations::DEFINE_VARIABLE_ATTRIBUTES.contains(&name.as_str())
            && !(name.starts_with('$')
                && rule
                    .operations
                    .iter()
                    .any(|operation| operation.id == name.as_str()))
    }) {
        return unsupported(
            "Outcome.Output Variables",
            format!(
                "output variable {name:?} is not an output of a Value Check against Define XML Variable"
            ),
        );
    }
    None
}

/// The first capability violation of a `Value Check against Library
/// Metadata`, excluding input availability.
pub(crate) fn cell_library_capability_issue(rule: &TypedRule) -> Option<DefinitionDiagnostic> {
    if rule.rule_type
        != RuleTypeKind::Metadata(crate::reference::metadata::MetadataRuleKind::CellLibrary)
    {
        return None;
    }
    let unsupported =
        |path: &str, message: String| Some(DefinitionDiagnostic::unsupported(path, message));
    if rule.operations.is_empty()
        || rule.operations.iter().any(|operation| {
            !matches!(
                operation.kind,
                OperationKind::CtList(crate::operations::CtListQuery::Attributes { .. })
            )
        })
    {
        return unsupported(
            "Operations",
            "Value Check against Library Metadata requires get_codelist_attributes operations"
                .to_string(),
        );
    }
    let check_ids = rule.check.operation_references();
    let operation = match (check_ids.split_first(), rule.operations.as_slice()) {
        (Some((id, rest)), operations) if rest.iter().all(|other| other == id) => {
            operations.iter().find(|operation| operation.id == *id)
        }
        (None, [operation]) => Some(operation),
        _ => None,
    };
    let Some(operation) = operation else {
        return unsupported(
            "Check",
            "the Library cell projection requires one unambiguous codelist selection".to_string(),
        );
    };
    let OperationKind::CtList(query) = &operation.kind else {
        return unsupported(
            "Operations",
            "a Value Check against Library Metadata does not adopt these Operations".to_string(),
        );
    };
    if !matches!(
        query,
        crate::operations::CtListQuery::Attributes {
            attribute: crate::operations::CtAttribute::CodelistCode,
            ..
        }
    ) {
        return unsupported(
            "Operations",
            "a Value Check against Library Metadata does not adopt these Operations".to_string(),
        );
    }
    for (rejected, path) in [
        (!rule.matches.is_empty(), "Match Datasets"),
        (rule.sensitivity != Sensitivity::Record, "Sensitivity"),
    ] {
        if rejected {
            return unsupported(
                path,
                format!("a Value Check against Library Metadata does not adopt this {path} shape"),
            );
        }
    }
    if !cell_library_leaf_admitted(&rule.check, &operation.id) {
        return unsupported(
            "Check",
            "a Value Check against Library Metadata does not adopt this Check shape".to_string(),
        );
    }
    if let Some(name) = rule.output_variables.iter().find(|name| {
        !matches!(
            name.as_str(),
            "variable_name"
                | "variable_value"
                | "row_number"
                | "library_variable_ccode"
                | "library_variable_codelist_value"
        )
    }) {
        return unsupported(
            "Outcome.Output Variables",
            format!(
                "output variable {name:?} is not an output of a Value Check against Library Metadata"
            ),
        );
    }
    None
}

/// Whether `id` statically produces a row-invariant Boolean scalar —
/// the one operation capability the fixed cell rowspace admits at a
/// scalar comparison position.
pub(crate) fn cell_define_boolean_scalar(rule: &TypedRule, id: &str) -> bool {
    rule.operations.iter().any(|operation| {
        operation.id == id
            && matches!(
                operation.signature(),
                Signature {
                    grain: Grain::Scalar,
                    value: ValueType::Boolean,
                    ..
                }
            )
    })
}

/// Whether the tree is the adopted `Value Check against Define XML
/// Variable` shape: nested `all`/`any`/`not` groups over literal-text
/// `variable_name` comparisons, `variable_name` string predicates
/// without a cross-column operand or set id, `variable_value`
/// emptiness/schema-presence leaves, and equality/inequality of a
/// statically scalar Boolean operation against a Boolean literal, an
/// exact BooleanText literal, or another statically scalar Boolean
/// operation. Admission is type- and grain-based, never producer-name
/// based; the whole tree scans row-wise with no selector split.
pub(crate) fn cell_define_leaf_admitted(check: &TypedCheck, rule: &TypedRule) -> bool {
    check.all_leaves_admitted(|leaf| match leaf {
        TypedCheck::Comparison(leaf) => {
            if leaf.conversion.is_some() {
                return false;
            }
            match &leaf.name {
                NameRef::Column(name) => {
                    name == "variable_name"
                        && matches!(
                            leaf.operator,
                            crate::check::comparison::Operator::EqualTo
                                | crate::check::comparison::Operator::NotEqualTo
                        )
                        && matches!(leaf.operand, ComparisonOperand::Text(_))
                }
                NameRef::Operation(id) => {
                    let boolean_operand = match &leaf.operand {
                        ComparisonOperand::Boolean(_) => true,
                        ComparisonOperand::Text(text) => {
                            matches!(text.as_str(), "True" | "False")
                        }
                        ComparisonOperand::Operation(right) => {
                            cell_define_boolean_scalar(rule, right)
                        }
                        _ => false,
                    };
                    matches!(
                        leaf.operator,
                        crate::check::comparison::Operator::EqualTo
                            | crate::check::comparison::Operator::NotEqualTo
                    ) && cell_define_boolean_scalar(rule, id)
                        && boolean_operand
                }
            }
        }
        TypedCheck::Presence { name, operator } => {
            matches!(name, NameRef::Column(column) if column == "variable_value")
                && matches!(
                    operator,
                    crate::check::presence::PresenceOperator::Empty
                        | crate::check::presence::PresenceOperator::NonEmpty
                        | crate::check::presence::PresenceOperator::Exists
                        | crate::check::presence::PresenceOperator::NotExists
                )
        }
        TypedCheck::StringCheck(check) => {
            check.name() == "variable_name"
                && check.operation_ids().is_empty()
                && check
                    .operand_column()
                    .is_none_or(|name| name == "variable_name")
        }
        _ => false,
    })
}

/// Whether the tree is the adopted `Value Check against Library
/// Metadata` shape: nested `all`/`any`/`not` groups over a `non_empty`
/// presence on `variable_value` or `library_variable_ccode_values`, a
/// non-negated case-sensitive whole membership of
/// `library_variable_ccode` against the single CT operation's id, and
/// a terms comparison against a text-list input of the projection.
pub(crate) fn cell_library_leaf_admitted(check: &TypedCheck, operation_id: &str) -> bool {
    let projection = crate::reference::metadata::MetadataRuleKind::CellLibrary;
    check.all_leaves_admitted(|leaf| match leaf {
        TypedCheck::Presence { name, operator } => {
            matches!(operator, crate::check::presence::PresenceOperator::NonEmpty)
                && matches!(
                    name,
                    NameRef::Column(column)
                        if column == "variable_value" || projection.has_text_list_input(column)
                )
        }
        TypedCheck::Membership {
            name,
            values,
            mode,
            literal: false,
        } => match (name, values, mode) {
            (
                NameRef::Column(column),
                MembershipValues::Operation(id),
                crate::check::membership::MembershipMode::Whole {
                    negated: false,
                    case_insensitive: false,
                },
            ) => column == "library_variable_ccode" && id == operation_id,
            (
                NameRef::Column(column),
                MembershipValues::MetadataList(input),
                crate::check::membership::MembershipMode::Whole {
                    case_insensitive: false,
                    ..
                },
            ) => column == "variable_value" && projection.has_text_list_input(input),
            _ => false,
        },
        TypedCheck::StringCheck(check) => {
            check.name() == "variable_value"
                && check
                    .substring_candidate_column()
                    .is_some_and(|name| projection.has_text_list_input(name))
        }
        _ => false,
    })
}

/// Validates that grouped and row-aligned operation results have a
/// meaningful correspondence in the rule's rowspace. Ordinary record
/// evaluation accepts grouped results and the positional matched-pair
/// alignment; fixed metadata rowspaces have no data-row keys unless
/// their specialized capability explicitly provides one.
pub(crate) fn rowspace_alignment_issues(rule: &TypedRule) -> Vec<DefinitionDiagnostic> {
    let mut diagnostics = Vec::new();
    let RuleTypeKind::Metadata(kind) = rule.rule_type else {
        for operation in &rule.operations {
            if matches!(
                operation.signature().alignment,
                Some(RowspaceAlignment::MatchedPairPositional)
            ) && (rule.rule_type != RuleTypeKind::RecordData || rule.matches.is_empty())
            {
                diagnostics.push(DefinitionDiagnostic::unsupported(
                    operation.path.clone(),
                    "a matched-pair row-aligned operation result requires Record Data with Match Datasets",
                ));
            }
            if matches!(
                operation.signature().alignment,
                Some(RowspaceAlignment::VariableNameKeyed | RowspaceAlignment::RowListKeyed)
            ) && rule.rule_type != RuleTypeKind::RecordData
            {
                diagnostics.push(DefinitionDiagnostic::unsupported(
                    operation.path.clone(),
                    "this row-aligned operation result has no key correspondence in the rule rowspace",
                ));
            }
            if matches!(
                operation.signature().alignment,
                Some(RowspaceAlignment::OriginalRowPositional)
            ) && (rule.rule_type != RuleTypeKind::RecordData || !rule.matches.is_empty())
            {
                diagnostics.push(DefinitionDiagnostic::unsupported(
                    operation.path.clone(),
                    "an original-row positional operation result requires Record Data without Match Datasets",
                ));
            }
        }
        return diagnostics;
    };

    if kind == crate::reference::metadata::MetadataRuleKind::GlobalVariableLength {
        return diagnostics;
    }
    if kind == crate::reference::metadata::MetadataRuleKind::CellVariableMetadata {
        for operation in &rule.operations {
            let signature = operation.signature();
            let admitted = matches!(signature.grain, Grain::Scalar | Grain::Set)
                || (matches!(operation.kind, OperationKind::ProjectedValueLengthMax)
                    && variable_name_keyed_integer(signature));
            if !admitted {
                diagnostics.push(DefinitionDiagnostic::unsupported(
                    operation.path.clone(),
                    "the operation result is aligned to data rows or groups, not this fixed metadata rowspace",
                ));
            }
        }
        return diagnostics;
    }
    for operation in &rule.operations {
        if matches!(
            operation.signature().grain,
            Grain::Grouped | Grain::RowAligned
        ) {
            diagnostics.push(DefinitionDiagnostic::unsupported(
                operation.path.clone(),
                "the operation result is aligned to data rows or groups, not this fixed metadata rowspace",
            ));
        }
    }
    diagnostics
}

fn validate_rowspace_operation_alignment(
    rule: &TypedRule,
    diagnostics: &mut Vec<DefinitionDiagnostic>,
) {
    diagnostics.extend(rowspace_alignment_issues(rule));
}

fn validate_reporting_shape(rule: &TypedRule, diagnostics: &mut Vec<DefinitionDiagnostic>) {
    if rule.sensitivity != Sensitivity::Group {
        return;
    }
    if rule.grouping.is_empty() {
        diagnostics.push(DefinitionDiagnostic::invalid(
            "Grouping_Variables".to_string(),
            "Sensitivity: Group requires a nonempty Grouping_Variables list".to_string(),
        ));
    }

    use crate::core::name::{NameForm, name_form};

    let mut seen = std::collections::HashSet::new();
    for (index, name) in rule.grouping.iter().enumerate() {
        let valid = matches!(
            name_form(name),
            NameForm::Plain | NameForm::Prefixed | NameForm::MetaVariable
        );
        if !valid {
            diagnostics.push(DefinitionDiagnostic::invalid(
                format!("Grouping_Variables[{index}]"),
                format!("{name:?} is not a canonical grouping column name"),
            ));
        } else if !seen.insert(name) {
            diagnostics.push(DefinitionDiagnostic::invalid(
                format!("Grouping_Variables[{index}]"),
                format!("duplicate grouping variable {name:?}"),
            ));
        } else if rule.rule_type
            == RuleTypeKind::Metadata(
                crate::reference::metadata::MetadataRuleKind::CellVariableMetadata,
            )
            && !crate::reference::metadata::metadata_columns(
                crate::reference::metadata::MetadataRuleKind::CellVariableMetadata,
            )
            .contains(&name.as_str())
        {
            diagnostics.push(DefinitionDiagnostic::invalid(
                format!("Grouping_Variables[{index}]"),
                format!(
                    "grouping variable {name:?} is not part of the CellVariableMetadata metadata projection"
                ),
            ));
        }
    }
}

/// Validates one operation's semantic input constraints — the forms
/// the IR types cannot enforce structurally. A variable reference
/// resolved through `--` expansion must be a canonical plain or
/// prefixed variable name: anything else (a `$id` indirection, a
/// metadata column selecting per row, free text) is outside the
/// adopted language, and the IR does not represent it.
pub(crate) fn validate_operation_group_keys(
    group: &[String],
    operation_path: &str,
    diagnostics: &mut Vec<DefinitionDiagnostic>,
) {
    let mut keys = std::collections::HashSet::new();
    for (index, key) in group.iter().enumerate() {
        let path = format!("{operation_path}.group[{index}]");
        if crate::core::name::name_form(key) == crate::core::name::NameForm::Dollar {
            continue;
        }
        if !matches!(
            crate::core::name::name_form(key),
            crate::core::name::NameForm::Plain | crate::core::name::NameForm::Prefixed
        ) {
            diagnostics.push(DefinitionDiagnostic::invalid(
                path,
                format!("group key {key:?} is not a canonical column name"),
            ));
        } else if !keys.insert(key) {
            diagnostics.push(DefinitionDiagnostic::invalid(
                path,
                format!("group key {key:?} is repeated"),
            ));
        }
    }
}

fn validate_operation_inputs(
    operation: &TypedOperation,
    signatures: &DefinitionSignatures<'_>,
    diagnostics: &mut Vec<DefinitionDiagnostic>,
) {
    fn domain_selector(domain: &str, path: String, diagnostics: &mut Vec<DefinitionDiagnostic>) {
        if domain == "ALL" || crate::core::scope::DERIVED_DOMAIN_SELECTORS.contains(&domain) {
            diagnostics.push(DefinitionDiagnostic::unsupported(
                path,
                "derived operation domain selectors are not in the adopted subset",
            ));
        } else if !crate::core::scope::is_dataset_name(domain) {
            diagnostics.push(DefinitionDiagnostic::invalid(
                path,
                format!("{domain:?} is not a valid domain name"),
            ));
        }
    }

    let reads_reference_table = operation
        .kind
        .table_source()
        .and_then(TableSource::reference_name)
        .is_some();
    let valid_column = |name: &str| {
        if reads_reference_table {
            !name.is_empty() && !name.starts_with('$') && !name.starts_with("--")
        } else {
            matches!(
                crate::core::name::name_form(name),
                crate::core::name::NameForm::Plain | crate::core::name::NameForm::Prefixed
            )
        }
    };
    if let Some(source) = operation.kind.table_source() {
        validate_operation_group_keys(&source.group, &operation.path, diagnostics);
        for (index, key) in source.group.iter().enumerate() {
            if crate::core::name::name_form(key) != crate::core::name::NameForm::Dollar {
                continue;
            }
            let path = format!("{}.group[{index}]", operation.path);
            if signatures.contains_key(key.as_str()) {
                diagnostics.push(DefinitionDiagnostic::unsupported(
                    path,
                    "an operation id is not an adopted dynamic group key",
                ));
            } else {
                undefined(key, &path, diagnostics);
            }
        }
        if let Some(domain) = &source.domain
            && !reads_reference_table
        {
            domain_selector(domain, format!("{}.domain", operation.path), diagnostics);
        }
        if reads_reference_table {
            for (index, key) in source.group.iter().enumerate() {
                if key.starts_with("--") {
                    diagnostics.push(DefinitionDiagnostic::invalid(
                        format!("{}.group[{index}]", operation.path),
                        "reference table group keys must use literal column names",
                    ));
                }
            }
        }
        let mut keys = std::collections::HashSet::new();
        for (key, value) in &source.filter {
            let value_path = format!("{}.filter.{key}", operation.path);
            if !valid_column(key) {
                diagnostics.push(DefinitionDiagnostic::invalid(
                    value_path.clone(),
                    format!("filter key {key:?} is not a canonical variable name"),
                ));
            }
            if !keys.insert(key) {
                diagnostics.push(DefinitionDiagnostic::invalid(
                    value_path.clone(),
                    format!("filter key {key:?} is repeated"),
                ));
            }
            if value.ends_with('%')
                || (value.ends_with('&')
                    && (!matches!(operation.kind, OperationKind::Count { .. }) || value == "&"))
            {
                diagnostics.push(DefinitionDiagnostic {
                    code: "unsupported_definition",
                    path: value_path.clone(),
                    message: "operation filter wildcard suffixes are not supported".to_string(),
                    position: None,
                });
            }
            if value.is_empty() && matches!(operation.kind, OperationKind::Count { .. }) {
                diagnostics.push(DefinitionDiagnostic::unsupported(
                    value_path,
                    "an empty record_count filter value is not in the adopted subset",
                ));
            }
        }
    }
    if let Some(source) = operation.kind.table_source() {
        let input_spec = operation.kind.input_spec();
        if !input_spec.accepts_filter && !source.filter.is_empty() {
            let message = if matches!(operation.kind, OperationKind::VariableIsNull { .. }) {
                "variable_is_null has no row filter input"
            } else {
                "this operation has no row filter input"
            };
            diagnostics.push(DefinitionDiagnostic::invalid(
                format!("{}.filter", operation.path),
                message.to_string(),
            ));
        }
        if !input_spec.accepts_group && !source.group.is_empty() {
            let message = if matches!(operation.kind, OperationKind::VariableIsNull { .. }) {
                "variable_is_null has no grouping input"
            } else {
                "this operation has no grouping input"
            };
            diagnostics.push(DefinitionDiagnostic::invalid(
                format!("{}.group", operation.path),
                message.to_string(),
            ));
        }
    }
    if let OperationKind::Mean { source, .. } = &operation.kind
        && !source.group.is_empty()
    {
        diagnostics.push(DefinitionDiagnostic::unsupported(
            format!("{}.group", operation.path),
            "grouped mean is not in the adopted subset",
        ));
    }

    if let OperationKind::SplitBy { delimiter, .. } = &operation.kind
        && delimiter.is_empty()
    {
        diagnostics.push(DefinitionDiagnostic::invalid(
            format!("{}.delimiter", operation.path),
            "split_by delimiter must not be empty",
        ));
    }
    if let OperationKind::ValidExternalDictionaryCode(fields)
    | OperationKind::ValidExternalDictionaryValue(fields) = &operation.kind
    {
        let meddra = fields.dictionary_type == ExternalDictionaryType::Meddra;
        match (meddra, &fields.term_type) {
            (true, None) => diagnostics.push(DefinitionDiagnostic::invalid(
                format!("{}.dictionary_term_type", operation.path),
                "meddra lookups require a dictionary_term_type in \
                 [\"LLT\", \"PT\", \"HLT\", \"HLGT\", \"SOC\"]",
            )),
            (true, Some(term_type))
                if !crate::reference::external_dictionary::meddra_term_types()
                    .contains(&term_type.as_str()) =>
            {
                diagnostics.push(DefinitionDiagnostic::invalid(
                    format!("{}.dictionary_term_type", operation.path),
                    format!(
                        "unknown meddra dictionary_term_type {term_type:?}; expected one of {:?}",
                        crate::reference::external_dictionary::meddra_term_types()
                    ),
                ));
            }
            (false, Some(_)) => diagnostics.push(DefinitionDiagnostic::unsupported(
                format!("{}.dictionary_term_type", operation.path),
                format!(
                    "dictionary_term_type is not supported for the {} dictionary",
                    fields.dictionary_type.as_str()
                ),
            )),
            _ => {}
        }
        if matches!(
            &operation.kind,
            OperationKind::ValidExternalDictionaryValue(_)
        ) && fields.dictionary_type == ExternalDictionaryType::Loinc
        {
            diagnostics.push(DefinitionDiagnostic::unsupported(
                format!("{}.operator", operation.path),
                "valid_external_dictionary_value is not supported for the loinc dictionary",
            ));
        }
    }
    if let OperationKind::CodelistTerms { codelists, .. } = &operation.kind
        && codelists.is_empty()
    {
        diagnostics.push(DefinitionDiagnostic::invalid(
            format!("{}.codelists", operation.path),
            "codelist_terms requires a non-empty codelists list",
        ));
    }
    if let OperationKind::DefineExtensibleCodelists { codelists } = &operation.kind {
        if codelists.is_empty() {
            diagnostics.push(DefinitionDiagnostic::invalid(
                format!("{}.codelists", operation.path),
                "define_extensible_codelists requires a non-empty codelists list",
            ));
        } else if codelists.len() > 1 && codelists.iter().any(|name| name == "ALL") {
            diagnostics.push(DefinitionDiagnostic::invalid(
                format!("{}.codelists", operation.path),
                "define_extensible_codelists does not accept ALL together with named codelists",
            ));
        }
    }
    if let OperationKind::CodelistExtensible { codelist, .. } = &operation.kind
        && codelist.is_empty()
    {
        diagnostics.push(DefinitionDiagnostic::invalid(
            format!("{}.codelist", operation.path),
            "codelist_extensible requires a non-empty codelist name",
        ));
    }
    if let OperationKind::Map { entries } = &operation.kind {
        for (entry_index, entry) in entries.iter().enumerate() {
            for (column, _) in entry.keys() {
                if crate::core::name::name_form(column) == crate::core::name::NameForm::Dollar
                    && signatures.contains_key(column.as_str())
                {
                    diagnostics.push(DefinitionDiagnostic::unsupported(
                        format!("{}.map[{entry_index}].{column}", operation.path),
                        "an operation id is not an adopted map key input",
                    ));
                }
            }
        }
        if let Err(error) = crate::operations::analyze_map_entries(entries) {
            use crate::operations::MapStructureError;
            let (index, message) = match &error {
                MapStructureError::EmptyEntries => (None, error.message()),
                MapStructureError::RepeatedKeyColumn { entry, .. }
                | MapStructureError::InconsistentKeyColumns { entry }
                | MapStructureError::DuplicateConditions { entry, .. } => {
                    (Some(*entry), error.message())
                }
            };
            let path = match index {
                Some(index) => format!("{}.map[{index}]", operation.path),
                None => format!("{}.map", operation.path),
            };
            diagnostics.push(DefinitionDiagnostic::invalid(path, message));
        }
    }
    if let OperationKind::VariableExists {
        domain: Some(domain),
        ..
    } = &operation.kind
    {
        domain_selector(domain, format!("{}.domain", operation.path), diagnostics);
    }

    let table_column = match &operation.kind {
        OperationKind::Count {
            name: Some(name), ..
        }
        | OperationKind::Distinct { name, .. }
        | OperationKind::Min { name, .. }
        | OperationKind::Mean { name, .. }
        | OperationKind::VariableIsNull { name, .. }
        | OperationKind::MinDate { name, .. }
        | OperationKind::MaxDate { name, .. }
        | OperationKind::Max(MaxTarget::Column { name, .. })
        | OperationKind::Dy { name }
        | OperationKind::SplitBy { name, .. } => Some(name.as_str()),
        OperationKind::ValidExternalDictionaryCode(fields)
        | OperationKind::ValidExternalDictionaryValue(fields) => Some(fields.name.as_str()),
        _ => None,
    };
    if let Some(name) = table_column
        && !valid_column(name)
    {
        diagnostics.push(DefinitionDiagnostic::invalid(
            format!("{}.name", operation.path),
            format!(
                "operation name {name:?} is not a canonical plain or `--`-prefixed variable name"
            ),
        ));
    }

    let name = match &operation.kind {
        OperationKind::DefineVariableMetadata { name, .. }
        | OperationKind::VariableExists { name, .. }
        | OperationKind::VariableCount { name } => Some(name),
        _ => None,
    };
    if let Some(name) = name
        && !matches!(
            crate::core::name::name_form(name),
            crate::core::name::NameForm::Plain | crate::core::name::NameForm::Prefixed
        )
    {
        diagnostics.push(DefinitionDiagnostic::invalid(
            format!("{}.name", operation.path),
            format!(
                "variable name {name:?} is not a canonical plain or `--`-prefixed variable name"
            ),
        ));
    }
}

/// The maximum Boolean (`all`/`any`/`not`) depth of a check tree —
/// the same limit the bound [`crate::Plan`] enforces, applied at
/// definition time so the binding walk cannot overflow the stack.
pub(crate) const MAX_CHECK_DEPTH: usize = 32;

/// Validates the raw entries preserved in a scope selector. `ALL`
/// sole entries normalize to `Any`/`Never` before the IR, so an
/// `ALL` still present inside a list is necessarily non-canonical;
/// derived domain tokens, including `SQ--`, remain representable and
/// are not rejected as evaluation-shape allowlists here.
fn validate_scope(scope: &ScopeSpec, diagnostics: &mut Vec<DefinitionDiagnostic>) {
    if matches!(&scope.use_cases, Some(cases) if cases.is_empty()) {
        diagnostics.push(DefinitionDiagnostic::invalid(
            "Scope.Use Case".to_string(),
            "an explicit empty Use Case list is invalid",
        ));
    }

    fn class_names(selector: &Selector, path: &str, diagnostics: &mut Vec<DefinitionDiagnostic>) {
        let (names, direction) = match selector {
            Selector::Any | Selector::Never => return,
            Selector::Include(names) => (names, "Include"),
            Selector::Exclude(names) => (names, "Exclude"),
        };
        let path = format!("{path}.{direction}");
        if names.is_empty() {
            diagnostics.push(DefinitionDiagnostic::invalid(
                path.clone(),
                "an explicit empty class list is invalid",
            ));
        }
        for (index, name) in names.iter().enumerate() {
            if name == "ALL" {
                diagnostics.push(DefinitionDiagnostic::invalid(
                    path.clone(),
                    "ALL is valid only as the sole class entry",
                ));
            } else if !CLASS_NAMES.contains(&name.as_str()) {
                diagnostics.push(DefinitionDiagnostic::invalid(
                    format!("{path}[{index}]"),
                    format!("unknown class name {name:?}"),
                ));
            }
        }
    }

    fn domain_names(
        selector: &Selector,
        path: &str,
        include: bool,
        allow_empty: bool,
        diagnostics: &mut Vec<DefinitionDiagnostic>,
    ) {
        let (names, direction) = match selector {
            Selector::Any | Selector::Never => return,
            Selector::Include(names) => (names, "Include"),
            Selector::Exclude(names) => (names, "Exclude"),
        };
        let path = format!("{path}.{direction}");
        if names.is_empty() && !(include && allow_empty) {
            diagnostics.push(DefinitionDiagnostic::invalid(
                path.clone(),
                "an explicit empty domain list is invalid",
            ));
        }
        for (index, name) in names.iter().enumerate() {
            match domain_item(name) {
                Some(DomainItem::Any) => diagnostics.push(DefinitionDiagnostic::invalid(
                    path.clone(),
                    "ALL is valid only as the sole domain entry",
                )),
                Some(_) => {}
                None => diagnostics.push(DefinitionDiagnostic::invalid(
                    format!("{path}[{index}]"),
                    format!("{name:?} is not a valid domain name"),
                )),
            }
        }
    }

    fn enum_names(
        selector: &Selector,
        path: &str,
        valid: &[&str],
        kind: &str,
        diagnostics: &mut Vec<DefinitionDiagnostic>,
    ) {
        let (names, direction) = match selector {
            Selector::Any | Selector::Never => return,
            Selector::Include(names) => (names, "Include"),
            Selector::Exclude(names) => (names, "Exclude"),
        };
        let path = format!("{path}.{direction}");
        if names.is_empty() {
            diagnostics.push(DefinitionDiagnostic::invalid(
                path.clone(),
                format!("an explicit empty {kind} list is invalid"),
            ));
        }
        for (index, name) in names.iter().enumerate() {
            if name == "ALL" {
                diagnostics.push(DefinitionDiagnostic::invalid(
                    path.clone(),
                    format!("ALL is valid only as the sole {kind} entry"),
                ));
            } else if !valid.contains(&name.as_str()) {
                diagnostics.push(DefinitionDiagnostic::invalid(
                    format!("{path}[{index}]"),
                    format!("unknown {kind} name {name:?}"),
                ));
            }
        }
    }

    class_names(&scope.classes, "Scope.Classes", diagnostics);
    let allow_empty_include = scope.include_split_datasets == Some(true);
    if let Some(selector) = &scope.domains_include {
        domain_names(
            selector,
            "Scope.Domains",
            true,
            allow_empty_include,
            diagnostics,
        );
    }
    if let Some(selector) = &scope.domains_exclude {
        domain_names(selector, "Scope.Domains", false, false, diagnostics);
    }
    for (selector, path) in [
        (&scope.subclasses_include, "Scope.Subclasses"),
        (&scope.subclasses_exclude, "Scope.Subclasses"),
    ] {
        if let Some(selector) = selector {
            enum_names(
                selector,
                path,
                crate::core::scope::SUBCLASS_NAMES,
                "subclass",
                diagnostics,
            );
        }
    }
    for selector in [
        &scope.data_structures_include,
        &scope.data_structures_exclude,
    ]
    .into_iter()
    .flatten()
    {
        enum_names(
            selector,
            "Scope.Data Structures",
            crate::core::scope::DATA_STRUCTURE_NAMES,
            "data structure",
            diagnostics,
        );
    }
    for selector in [&scope.datasets_include, &scope.datasets_exclude]
        .into_iter()
        .flatten()
    {
        domain_names(selector, "Scope.Datasets", false, false, diagnostics);
    }
    let allow_empty_dataset_or_domain =
        scope.dataset_or_domain_include_split_datasets == Some(true);
    if let Some(selector) = &scope.dataset_or_domain_include {
        domain_names(
            selector,
            "Scope.Dataset or Domain or Item Group",
            true,
            allow_empty_dataset_or_domain,
            diagnostics,
        );
    }
    if let Some(selector) = &scope.dataset_or_domain_exclude {
        domain_names(
            selector,
            "Scope.Dataset or Domain or Item Group",
            false,
            false,
            diagnostics,
        );
    }
}

/// Structural invariants of the check tree: the root is a Boolean
/// group — the rule language's `Check` shape — and no root-to-leaf
/// path exceeds [`MAX_CHECK_DEPTH`] Boolean nodes. Iterative over
/// the tree so validation itself never overflows.
fn validate_check_structure(check: &TypedCheck, diagnostics: &mut Vec<DefinitionDiagnostic>) {
    if !check.is_group_rooted() {
        diagnostics.push(DefinitionDiagnostic::invalid(
            "Check",
            "the root Check must be an all, any, or not group",
        ));
    }
    let mut worklist: Vec<(&TypedCheck, usize)> = vec![(check, 0)];
    let mut deepest: std::collections::HashMap<(u8, *const ()), usize> =
        std::collections::HashMap::new();
    while let Some((node, ancestors)) = worklist.pop() {
        let key = node.node_key();
        if deepest.get(&key).is_some_and(|prior| *prior >= ancestors) {
            continue;
        }
        deepest.insert(key, ancestors);
        let is_group = matches!(
            node,
            TypedCheck::All(_) | TypedCheck::Any(_) | TypedCheck::Not(_)
        );
        let depth = ancestors + usize::from(is_group);
        if depth > MAX_CHECK_DEPTH {
            diagnostics.push(DefinitionDiagnostic::invalid(
                "Check",
                format!("the check tree exceeds the maximum Boolean depth of {MAX_CHECK_DEPTH}"),
            ));
            return;
        }
        let children: &[TypedCheck] = match node {
            TypedCheck::All(children) | TypedCheck::Any(children) => children,
            TypedCheck::Not(child) => std::slice::from_ref(child.as_ref()),
            _ => &[],
        };
        if children.is_empty() {
            if matches!(node, TypedCheck::All(_) | TypedCheck::Any(_)) {
                diagnostics.push(DefinitionDiagnostic::invalid(
                    "Check",
                    "a Boolean group must hold at least one child",
                ));
            }
            continue;
        }
        for child in children.iter() {
            worklist.push((child, depth));
        }
    }
}

/// Detects dependency cycles among the operations: the DAG the
/// evaluation order derives from must be acyclic. Uses iterative
/// depth-first search over the declared dependency edges.
fn validate_cycles(rule: &TypedRule) -> Vec<DefinitionDiagnostic> {
    use std::collections::{HashMap, HashSet};
    let edges: HashMap<&str, Vec<&str>> = rule
        .operations
        .iter()
        .map(|operation| (operation.id.as_str(), operation.kind.dependencies()))
        .collect();
    let mut diagnostics = Vec::new();
    let mut reported = HashSet::new();
    for operation in &rule.operations {
        // Iterative DFS with an explicit path stack — the operation
        // count is small, but the walk stays recursion-free.
        let mut stack: Vec<(&str, Vec<&str>)> = vec![(operation.id.as_str(), Vec::new())];
        let mut seen = HashSet::new();
        while let Some((id, path)) = stack.pop() {
            if id == operation.id.as_str() && !path.is_empty() {
                if reported.insert(operation.id.clone()) {
                    diagnostics.push(DefinitionDiagnostic::invalid(
                        operation.path.clone(),
                        format!("operation id {:?} depends on itself", operation.id),
                    ));
                }
                break;
            }
            if !seen.insert(id) {
                continue;
            }
            if let Some(dependencies) = edges.get(id) {
                for dependency in dependencies {
                    let mut next = path.clone();
                    next.push(id);
                    stack.push((dependency, next));
                }
            }
        }
    }
    diagnostics
}

/// Validates the check tree's operation references: definedness
/// everywhere, and grain/type fitness at the positions that constrain
/// it. `path` is the logical path of the tree's root.

/// Whether one typed node belongs to the inventory-presence leaf
/// subset: domain existence leaves and Boolean scalar operation
/// equality. Groups recurse; every other leaf remains well-formed rule
/// language but is outside the Domain Presence implementation.
fn domain_presence_node_admitted(
    check: &TypedCheck,
    signatures: &DefinitionSignatures<'_>,
) -> bool {
    match check {
        TypedCheck::All(_) | TypedCheck::Any(_) | TypedCheck::Not(_) => true,
        TypedCheck::Presence { name, operator } => {
            matches!(name, NameRef::Column(_))
                && matches!(
                    operator,
                    crate::check::presence::PresenceOperator::Exists
                        | crate::check::presence::PresenceOperator::NotExists
                )
        }
        TypedCheck::Comparison(leaf) => {
            if leaf.operator != crate::check::comparison::Operator::EqualTo
                || leaf.conversion.is_some()
            {
                return false;
            }
            let NameRef::Operation(id) = &leaf.name else {
                return false;
            };
            let boolean_scalar = matches!(
                signatures.get(id.as_str()),
                Some(Some(Signature {
                    grain: Grain::Scalar,
                    value: ValueType::Boolean,
                    ..
                }))
            );
            boolean_scalar
                && match &leaf.operand {
                    ComparisonOperand::Boolean(_) => true,
                    ComparisonOperand::Text(text) => text == "True" || text == "False",
                    _ => false,
                }
        }
        _ => false,
    }
}

/// Validates the evaluation contexts in which user-computed outcome
/// columns are adopted. The leaf reads original rows of the target
/// table, so it is limited to unmatched Record Data at the existing
/// row, dataset, and group reporting grains.
fn validate_user_outcome_shape(rule: &TypedRule, diagnostics: &mut Vec<DefinitionDiagnostic>) {
    if !rule
        .check
        .leaves()
        .any(|leaf| matches!(leaf, TypedCheck::UserOutcome { .. }))
    {
        return;
    }
    if rule.rule_type != RuleTypeKind::RecordData {
        diagnostics.push(DefinitionDiagnostic::unsupported(
            "Check",
            "user outcome columns are supported only for Record Data rules",
        ));
    }
    if !rule.matches.is_empty() {
        diagnostics.push(DefinitionDiagnostic::unsupported(
            "Match Datasets",
            "user outcome columns do not read rows joined through Match Datasets",
        ));
    }
    if rule.sensitivity == Sensitivity::Study {
        diagnostics.push(DefinitionDiagnostic::unsupported(
            "Sensitivity",
            "user outcome columns are row outcomes and cannot decide a Study finding",
        ));
    }
}

fn validate_check_references(
    check: &TypedCheck,
    path: &str,
    domain_presence: bool,
    matches: &[TypedMatch],
    signatures: &DefinitionSignatures<'_>,
    diagnostics: &mut Vec<DefinitionDiagnostic>,
) {
    let mut stack: Vec<(&TypedCheck, String)> = vec![(check, path.to_string())];
    let mut seen = std::collections::HashSet::new();
    while let Some((check, path)) = stack.pop() {
        if !seen.insert(check.node_key()) {
            continue;
        }
        if domain_presence && !domain_presence_node_admitted(check, signatures) {
            diagnostics.push(DefinitionDiagnostic::unsupported(
                path.clone(),
                "Domain Presence Check does not adopt this leaf shape",
            ));
        }
        let mut validate_column = |name: &str, field: &str| {
            if name.contains('.') {
                validate_qualified_column(name, &format!("{path}.{field}"), matches, diagnostics);
            }
        };
        match check {
            TypedCheck::Comparison(leaf) => {
                if let NameRef::Column(name) = &leaf.name {
                    validate_column(name, "name");
                }
                if let ComparisonOperand::Column(name) = &leaf.operand {
                    validate_column(name, "value");
                }
            }
            TypedCheck::Presence {
                name: NameRef::Column(name),
                ..
            }
            | TypedCheck::Membership {
                name: NameRef::Column(name),
                literal: false,
                ..
            }
            | TypedCheck::Regex {
                name: NameRef::Column(name),
                ..
            } => validate_column(name, "name"),
            TypedCheck::StringCheck(leaf) => {
                validate_column(leaf.name(), "name");
                if let Some(name) = leaf.operand_column() {
                    validate_column(name, "value");
                }
            }
            TypedCheck::Date(leaf) => {
                validate_column(leaf.name(), "name");
                if let Some(name) = leaf.operand_column().filter(|name| !name.starts_with('$')) {
                    validate_column(name, "value");
                }
            }
            _ => {}
        }
        match check {
            TypedCheck::All(children) | TypedCheck::Any(children) => {
                for (index, child) in children.iter().enumerate().rev() {
                    let kind = if matches!(check, TypedCheck::All(_)) {
                        "all"
                    } else {
                        "any"
                    };
                    stack.push((child, format!("{path}.{kind}[{index}]")));
                }
            }
            TypedCheck::Not(child) => {
                stack.push((child, format!("{path}.not")));
            }
            TypedCheck::Comparison(leaf) => {
                if let ComparisonOperand::EscapedScalar(scalar) = &leaf.operand {
                    let (array, _) = scalar.get();
                    let value_carrying_numeric = !array.is_null(0)
                        && matches!(
                            array.data_type(),
                            arrow_schema::DataType::Float32 | arrow_schema::DataType::Decimal128(_, _)
                        );
                    if !value_carrying_numeric {
                        diagnostics.push(DefinitionDiagnostic::invalid(
                            format!("{path}.value"),
                            format!(
                                "comparison literal type {} is not supported",
                                array.data_type()
                            ),
                        ));
                    }
                }
                if let ComparisonOperand::Float(value) = &leaf.operand {
                    if !value.is_finite() {
                        diagnostics.push(DefinitionDiagnostic::unsupported(
                            format!("{path}.value"),
                            "a non-finite floating-point literal is not supported",
                        ));
                    }
                }
                if let Some(id) = leaf.name.operation() {
                    validate_scalar_reference(
                        id,
                        signatures,
                        &format!("{path}.name"),
                        diagnostics,
                    );
                }
                if let ComparisonOperand::Operation(id) = &leaf.operand {
                    validate_scalar_reference(
                        id,
                        signatures,
                        &format!("{path}.value"),
                        diagnostics,
                    );
                }
                validate_comparison_fitness(leaf, signatures, &path, diagnostics);
            }
            TypedCheck::Presence {
                name,
                operator:
                    crate::check::presence::PresenceOperator::Exists
                    | crate::check::presence::PresenceOperator::NotExists,
            } if domain_presence => {
                let name = match name {
                    NameRef::Column(name) | NameRef::Operation(name) => name,
                };
                let path = format!("{path}.name");
                match crate::core::name::name_form(name) {
                    crate::core::name::NameForm::Plain => {}
                    crate::core::name::NameForm::Invalid => {
                        diagnostics.push(DefinitionDiagnostic::invalid(
                            path,
                            format!("{name:?} is not a canonical variable name"),
                        ));
                    }
                    _ => diagnostics.push(DefinitionDiagnostic {
                        code: "unsupported_definition",
                        path,
                        message: format!("leaf name {name:?} must name a domain"),
                        position: None,
                    }),
                }
            }
            TypedCheck::Presence { name, .. } => {
                // Presence/emptiness is the generic observation every
                // operation grain supports: scalar and row-aligned
                // results test their projected value, collections
                // test the collection itself. Only definedness is a
                // reference error here.
                if let Some(id) = name.operation()
                    && !signatures.contains_key(id)
                {
                    undefined(id, &path, diagnostics);
                }
            }
            TypedCheck::Membership {
                name,
                values,
                literal,
                ..
            } => {
                if !literal && let NameRef::Operation(id) = name {
                    match signatures.get(id.as_str()) {
                        None => undefined(id, &format!("{path}.name"), diagnostics),
                        Some(None) => {}
                        Some(Some(signature))
                            if feeds_row_value(*signature)
                                || matches!(
                                    (signature.grain, signature.value),
                                    (Grain::RowAligned, ValueType::TextList)
                                ) => {}
                        Some(Some(signature)) => diagnostics.push(DefinitionDiagnostic::invalid(
                            format!("{path}.name"),
                            format!(
                                "operation id {id:?} has {:?} {:?} results, which cannot feed a membership value",
                                signature.grain, signature.value
                            ),
                        )),
                    }
                }
                if matches!(values, MembershipValues::Fixed(values) if values.is_empty()) {
                    diagnostics.push(DefinitionDiagnostic::invalid(
                        format!("{path}.value"),
                        "a membership value list must not be empty",
                    ));
                }
                if let MembershipValues::Operation(id) = values {
                    match signatures.get(id.as_str()) {
                        None => undefined(id, &format!("{path}.value"), diagnostics),
                        Some(None) => {}
                        Some(Some(signature)) if feeds_collection(*signature) => {}
                        Some(Some(signature)) => diagnostics.push(DefinitionDiagnostic::invalid(
                            path.clone(),
                            format!(
                                "operation id {id:?} has {:?} {:?} results, which a membership leaf cannot consume as a collection",
                                signature.grain, signature.value
                            ),
                        )),
                    }
                }
            }
            TypedCheck::RowList(leaf) => {
                match signatures.get(leaf.id.as_str()) {
                    None => undefined(&leaf.id, &path, diagnostics),
                    Some(None) => {}
                    Some(Some(signature))
                        if matches!(
                            (signature.grain, signature.value),
                            (Grain::RowAligned, ValueType::TextList)
                        ) => {}
                    Some(Some(signature)) => diagnostics.push(DefinitionDiagnostic::invalid(
                        path.clone(),
                        format!(
                            "operation id {:?} has {:?} {:?} results, which a row-keyed list leaf cannot consume",
                            leaf.id, signature.grain, signature.value
                        ),
                    )),
                }
            }
            TypedCheck::MetadataCollection(leaf) => {
                for id in [leaf.left.as_deref(), Some(leaf.right.as_str())]
                    .into_iter()
                    .flatten()
                {
                    match signatures.get(id) {
                        None => undefined(id, &path, diagnostics),
                        Some(None) => {}
                        Some(Some(signature))
                            if matches!(
                                (signature.grain, signature.value),
                                (Grain::Set, ValueType::TextList)
                            ) => {}
                        Some(Some(signature)) => diagnostics.push(DefinitionDiagnostic::invalid(
                            path.clone(),
                            format!(
                                "operation id {id:?} has {:?} {:?} results, which a collection leaf cannot consume",
                                signature.grain, signature.value
                            ),
                        )),
                    }
                }
            }
            TypedCheck::StringCheck(check) => {
                if check.grouped_set_id().is_none() && check.name().starts_with('$') {
                    validate_text_scalar_reference(
                        check.name(),
                        signatures,
                        &format!("{path}.name"),
                        diagnostics,
                    );
                }
                if check.has_empty_candidates() {
                    diagnostics.push(DefinitionDiagnostic::invalid(
                        format!("{path}.value"),
                        "a fixed substring candidate list must not be empty",
                    ));
                }
                if let Some(id) = check.grouped_set_id() {
                    validate_collection_reference(
                        id,
                        signatures,
                        &format!("{path}.name"),
                        diagnostics,
                    );
                }
                if let Some(id) = check.set_id() {
                    validate_exact_reference(
                        id,
                        signatures,
                        &format!("{path}.value"),
                        diagnostics,
                        |signature| {
                            matches!(
                                (signature.grain, signature.value),
                                (Grain::Set, ValueType::ElementSet | ValueType::TextList)
                            )
                        },
                        "a substring candidate set",
                    );
                }
                if let Some(id) = check.metadata_id() {
                    validate_text_scalar_reference(
                        id,
                        signatures,
                        &format!("{path}.value"),
                        diagnostics,
                    );
                }
            }
            TypedCheck::Date(check) => {
                for (id, field) in [
                    (check.name_operation_id(), "name"),
                    (check.operation_id(), "value"),
                ]
                .into_iter()
                .filter_map(|(id, field)| id.map(|id| (id, field)))
                {
                    validate_text_scalar_reference(
                        id,
                        signatures,
                        &format!("{path}.{field}"),
                        diagnostics,
                    );
                }
            }
            TypedCheck::DictionaryCheck(check) => {
                if let Some(id) = check.operation_id() {
                    validate_constant_text_scalar_reference(id, signatures, &path, diagnostics);
                }
            }
            TypedCheck::MeddraVersion(check) => {
                if let Some(id) = check.operation_id() {
                    validate_constant_text_scalar_reference(id, signatures, &path, diagnostics);
                }
            }
            TypedCheck::TableCheck(crate::check::table_checks::WholeTableCheck::Set(set)) => {
                if matches!(&set.right, crate::check::table_checks::TableSetOperand::Values(values) if values.is_empty())
                {
                    diagnostics.push(DefinitionDiagnostic::invalid(
                        format!("{path}.value"),
                        "a fixed set operand must not be empty",
                    ));
                }
            }
            TypedCheck::Enumerated { name, .. } => {
                if !matches!(
                    crate::core::name::name_form(name),
                    crate::core::name::NameForm::Plain | crate::core::name::NameForm::Prefixed
                ) {
                    diagnostics.push(DefinitionDiagnostic::invalid(
                        format!("{path}.name"),
                        format!(
                            "enumerated series name {name:?} is not a canonical plain or `--`-prefixed variable name"
                        ),
                    ));
                }
            }
            TypedCheck::UserOutcome { name } => {
                if name.is_empty() || name.starts_with('$') || name.contains('.') {
                    diagnostics.push(DefinitionDiagnostic::invalid(
                        format!("{path}.name"),
                        format!(
                            "user outcome column {name:?} must be an unqualified column name, not an operation reference or qualified column"
                        ),
                    ));
                }
            }
            TypedCheck::Regex { name, .. } => {
                if let Some(id) = name.operation() {
                    validate_text_scalar_reference(
                        id,
                        signatures,
                        &format!("{path}.name"),
                        diagnostics,
                    );
                }
            }
            TypedCheck::Unadopted | TypedCheck::TableCheck(_) => {}
        }
    }
}

fn undefined(id: &str, path: &str, diagnostics: &mut Vec<DefinitionDiagnostic>) {
    diagnostics.push(DefinitionDiagnostic::invalid(
        path.to_string(),
        format!("undefined operation id {id:?}"),
    ));
}

/// A scalar-per-row consumption site — comparisons and the metadata
/// operands of string leaves. Scalar results fold to constants,
/// `RowAligned` results read per row, `Grouped` results project per
/// row through the row's key; whole-table collections cannot feed
/// these positions.
fn validate_scalar_reference(
    id: &str,
    signatures: &DefinitionSignatures<'_>,
    path: &str,
    diagnostics: &mut Vec<DefinitionDiagnostic>,
) {
    match signatures.get(id) {
        None => undefined(id, path, diagnostics),
        Some(None) => {}
        Some(Some(signature)) if feeds_row_value(*signature) => {}
        Some(Some(signature)) => diagnostics.push(DefinitionDiagnostic::invalid(
            path.to_string(),
            format!(
                "operation id {id:?} has {:?} {:?} results, which cannot feed a scalar comparison",
                signature.grain, signature.value
            ),
        )),
    }
}

/// Validates one operand position against the exact result signature
/// that position consumes, ignoring unrelated positions that could use
/// the same operation id.
fn validate_exact_reference(
    id: &str,
    signatures: &DefinitionSignatures<'_>,
    path: &str,
    diagnostics: &mut Vec<DefinitionDiagnostic>,
    accepts: impl Fn(Signature) -> bool,
    consumer: &str,
) {
    match signatures.get(id) {
        None => undefined(id, path, diagnostics),
        Some(None) => {}
        Some(Some(signature)) if accepts(*signature) => {}
        Some(Some(signature)) => diagnostics.push(DefinitionDiagnostic::invalid(
            path.to_string(),
            format!(
                "operation id {id:?} has {:?} {:?} results, which {consumer} cannot consume",
                signature.grain, signature.value
            ),
        )),
    }
}

fn validate_collection_reference(
    id: &str,
    signatures: &DefinitionSignatures<'_>,
    path: &str,
    diagnostics: &mut Vec<DefinitionDiagnostic>,
) {
    validate_exact_reference(
        id,
        signatures,
        path,
        diagnostics,
        feeds_collection,
        "a grouped containment left operand",
    );
}

/// A text-scalar consumption site — dictionary version filters and
/// MedDRA version operands.
fn validate_text_scalar_reference(
    id: &str,
    signatures: &DefinitionSignatures<'_>,
    path: &str,
    diagnostics: &mut Vec<DefinitionDiagnostic>,
) {
    validate_text_reference(id, signatures, path, diagnostics, feeds_text_scalar);
}

fn validate_constant_text_scalar_reference(
    id: &str,
    signatures: &DefinitionSignatures<'_>,
    path: &str,
    diagnostics: &mut Vec<DefinitionDiagnostic>,
) {
    validate_text_reference(
        id,
        signatures,
        path,
        diagnostics,
        feeds_constant_text_scalar,
    );
}

fn validate_text_reference(
    id: &str,
    signatures: &DefinitionSignatures<'_>,
    path: &str,
    diagnostics: &mut Vec<DefinitionDiagnostic>,
    accepts: fn(Signature) -> bool,
) {
    match signatures.get(id) {
        None => undefined(id, path, diagnostics),
        Some(None) => {}
        Some(Some(signature)) if accepts(*signature) => {}
        Some(Some(signature)) => diagnostics.push(DefinitionDiagnostic::invalid(
            path.to_string(),
            format!(
                "operation id {id:?} has {:?} {:?} results, which a text operand cannot consume",
                signature.grain, signature.value
            ),
        )),
    }
}

/// The statically known type of one comparison side. Columns are
/// unknown — their types resolve at schema resolution — and an
/// `EscapedScalar` is reported on its own before fitness applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StaticSide {
    /// An integer literal or an `Integer`-valued operation result.
    Integer,
    /// A float literal.
    Float,
    /// A numeric operation result whose width is fixed at schema resolution.
    Numeric,
    /// A text literal or a `Text`-valued operation result.
    Text,
    /// A Boolean literal or a `Boolean`-valued operation result.
    Boolean,
    /// A text literal spelling `"True"`/`"False"` — text when the
    /// other side is text, coerced to Boolean at binding when the
    /// other side is Boolean. Only these exact spellings are
    /// recognized; case is significant.
    BooleanText,
    /// A collection-valued operation result (`ElementSet`/`TextList`)
    /// — never type-fits a scalar comparison side.
    Collection,
    /// Not statically knowable.
    Unknown,
}

impl StaticSide {
    /// The static side of an operation reference. An ill-grained or
    /// undefined reference is already reported by the scalar-reference
    /// validation, so it is unknown here rather than double-reported.
    fn operation(id: &str, signatures: &DefinitionSignatures<'_>) -> Self {
        let Some(Some(signature)) = signatures.get(id) else {
            return Self::Unknown;
        };
        if !feeds_row_value(*signature) {
            return Self::Unknown;
        }
        match signature.value {
            ValueType::Integer => Self::Integer,
            ValueType::Numeric => Self::Numeric,
            ValueType::Text => Self::Text,
            ValueType::Boolean => Self::Boolean,
            ValueType::SchemaDependent => Self::Unknown,
            ValueType::ElementSet | ValueType::TextList => Self::Collection,
        }
    }

    /// The fitness verdict — numeric values interoperate, a
    /// `"True"`/`"False"` literal fits both text and Boolean sides,
    /// and an unknown side defers to schema resolution.
    fn fits(self, other: Self) -> bool {
        use StaticSide::*;
        match (self, other) {
            (Unknown, _) | (_, Unknown) => true,
            (Integer, Float) | (Float, Integer) => true,
            (Numeric, Integer | Float | Numeric) | (Integer | Float, Numeric) => true,
            (BooleanText, Text | Boolean) | (Text | Boolean, BooleanText) => true,
            (one, another) => one == another,
        }
    }
}

impl std::fmt::Display for StaticSide {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            Self::Integer => "integer values",
            Self::Float => "a float literal",
            Self::Numeric => "numeric values",
            Self::Text => "text values",
            Self::Boolean => "Boolean values",
            Self::BooleanText => "a \"True\"/\"False\" text literal",
            Self::Collection => "collection values",
            Self::Unknown => "a statically unknown side",
        };
        f.write_str(text)
    }
}

/// The comparison sides' type fitness, judged only when both sides
/// are statically typed — column types are schema-resolution business.
/// A `type_insensitive` conversion is the author's explicit opt out of
/// typed comparison, so no fitness applies.
fn validate_comparison_fitness(
    leaf: &ComparisonLeaf,
    signatures: &DefinitionSignatures<'_>,
    path: &str,
    diagnostics: &mut Vec<DefinitionDiagnostic>,
) {
    let left = match &leaf.name {
        NameRef::Operation(id) => StaticSide::operation(id, signatures),
        NameRef::Column(_) => StaticSide::Unknown,
    };
    let right = match &leaf.operand {
        ComparisonOperand::Operation(id) => StaticSide::operation(id, signatures),
        ComparisonOperand::Text(text) if matches!(text.as_str(), "True" | "False") => {
            StaticSide::BooleanText
        }
        ComparisonOperand::Text(_) => StaticSide::Text,
        ComparisonOperand::Integer(_) => StaticSide::Integer,
        ComparisonOperand::DecimalLiteral { .. } | ComparisonOperand::Float(_) => StaticSide::Float,
        ComparisonOperand::Boolean(_) => StaticSide::Boolean,
        ComparisonOperand::Column(_) | ComparisonOperand::EscapedScalar(_) => StaticSide::Unknown,
    };
    let statically_boolean = matches!(left, StaticSide::Boolean)
        || matches!(right, StaticSide::Boolean)
        || (matches!(left, StaticSide::BooleanText) && matches!(right, StaticSide::Boolean))
        || (matches!(right, StaticSide::BooleanText) && matches!(left, StaticSide::Boolean));
    if statically_boolean && leaf.operator.is_ordering() {
        diagnostics.push(DefinitionDiagnostic::unsupported(
            format!("{path}.operator"),
            "ordering is not supported for Boolean comparisons",
        ));
    }
    if statically_boolean && leaf.conversion.is_some() {
        diagnostics.push(DefinitionDiagnostic::unsupported(
            format!("{path}.type_insensitive"),
            "type_insensitive is not supported for Boolean comparisons",
        ));
    }
    if leaf.conversion.is_some() {
        return;
    }
    let ordering_numeric_text = leaf.operator.is_ordering()
        && matches!(
            (left, right),
            (StaticSide::Text, StaticSide::Integer | StaticSide::Float)
                | (StaticSide::Integer | StaticSide::Float, StaticSide::Text)
        );
    if !ordering_numeric_text && !left.fits(right) {
        diagnostics.push(DefinitionDiagnostic::invalid(
            path.to_string(),
            format!("comparison sides do not type-fit: {left} vs {right}"),
        ));
    }
}
