//! Column-name classification and domain-pattern expansion.
//!
//! Pure text handling shared by the YAML and code-built rule
//! adapters and by the projection layer: no `CheckSpec`, no
//! evaluation — a name maps to its pinned form, and a `--`-
//! prefixed pattern expands against the declared domain.

/// `MetaVariables.json` enum strings (pinned revision): names that
/// resolve against dataset/metadata context rather than data columns.
const META_VARIABLES: &[&str] = &[
    "dataset_label",
    "dataset_location",
    "dataset_name",
    "dataset_size",
    "define_dataset_class",
    "define_dataset_has_no_data",
    "define_dataset_is_non_standard",
    "define_dataset_key_sequence",
    "define_dataset_label",
    "define_dataset_location",
    "define_dataset_name",
    "define_dataset_structure",
    "define_key_sequence_is_unique",
    "define_variable_allowed_terms",
    "define_variable_ccode",
    "define_variable_codelist_coded_codes",
    "define_variable_codelist_coded_values",
    "define_variable_data_type",
    "define_variable_format",
    "define_variable_has_codelist",
    "define_variable_has_comment",
    "define_variable_has_no_data",
    "define_variable_is_collected",
    "define_variable_label",
    "define_variable_length",
    "define_variable_mandatory",
    "define_variable_name",
    "define_variable_order_number",
    "define_variable_origin_type",
    "define_variable_role",
    "define_variable_source_type",
    "define_vlm_allowed_terms",
    "define_vlm_ccode",
    "define_vlm_codelist_coded_values",
    "define_vlm_data_type",
    "define_vlm_format",
    "define_vlm_has_codelist",
    "define_vlm_has_comment",
    "define_vlm_has_no_data",
    "define_vlm_is_collected",
    "define_vlm_label",
    "define_vlm_length",
    "define_vlm_mandatory",
    "define_vlm_name",
    "define_vlm_order_number",
    "define_vlm_origin_type",
    "define_vlm_role",
    "define_vlm_size",
    "domain",
    "filename",
    "filter_by_dataset",
    "library_variable_ccode",
    "library_variable_ccode_values",
    "library_variable_codelist_value",
    "library_variable_core",
    "library_variable_data_type",
    "library_variable_label",
    "library_variable_name",
    "library_variable_order_number",
    "library_variable_role",
    "row_number",
    "variable_data_type",
    "variable_format",
    "variable_has_empty_values",
    "variable_is_empty",
    "variable_label",
    "variable_length",
    "variable_max_value_length",
    "variable_name",
    "variable_order_number",
    "variable_value",
    "variable_value_length",
];

/// How a textual name maps to the pinned `VariableName` /
/// `OperationResultId` / `MetaVariables` forms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NameForm {
    /// `[A-Z][A-Z0-9]{0,7}` — a plain canonical variable.
    Plain,
    /// `--[A-Z0-9]{1,6}` — domain-prefixed, resolved in Task 3.
    Prefixed,
    /// `$[A-Za-z_][A-Za-z0-9_]*` — an operation result reference.
    Dollar,
    /// A `MetaVariables.json` enum name resolving against
    /// dataset/metadata context rather than a data column.
    MetaVariable,
    /// Matches none of the schema's name forms.
    Invalid,
}

pub(crate) fn name_form(text: &str) -> NameForm {
    if let Some(rest) = text.strip_prefix("--") {
        if !rest.is_empty()
            && rest.len() <= 6
            && rest
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        {
            return NameForm::Prefixed;
        }
        return NameForm::Invalid;
    }
    if let Some(rest) = text.strip_prefix('$') {
        let mut chars = rest.chars();
        if chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return NameForm::Dollar;
        }
        return NameForm::Invalid;
    }
    if META_VARIABLES.contains(&text) {
        return NameForm::MetaVariable;
    }
    if !text.is_empty()
        && text.len() <= 8
        && text.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        && text
            .chars()
            .skip(1)
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    {
        return NameForm::Plain;
    }
    NameForm::Invalid
}

pub(crate) fn expand_name(name: String, domain: Option<&str>) -> Result<String, String> {
    match name
        .strip_prefix("--")
        .filter(|_| name_form(&name) == NameForm::Prefixed)
    {
        Some(rest) => domain.map(|domain| format!("{domain}{rest}")).ok_or(name),
        None => Ok(name),
    }
}
