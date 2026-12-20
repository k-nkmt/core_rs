//! File-derived dataset scope attributes shared by submission loaders.

use crate::{DatasetRead, FileDatasetMetadata};
use arrow_array::{Array, StringArray};
use arrow_schema::SchemaRef;
use core_rs::DatasetKind;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

/// A non-fatal ambiguity or contradiction found while deriving file attributes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttributeDiagnostic {
    /// The file the diagnostic applies to, when known.
    pub path: Option<PathBuf>,
    /// The attribute being derived, such as `domain` or `dataset_kind`.
    pub attribute: &'static str,
    /// The human-readable description of the ambiguity or contradiction.
    pub message: String,
}

/// Dataset scope attributes derived from a dataset file's name and ordinary row evidence.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DerivedDatasetAttributes {
    /// The derived domain code, when file evidence determines one.
    pub domain: Option<String>,
    /// The derived dataset kind, when file evidence determines one.
    pub dataset_kind: Option<DatasetKind>,
    /// The parent domain of a supplemental or split dataset, when derived.
    pub parent_domain: Option<String>,
    /// Non-fatal ambiguities or contradictions found during derivation.
    pub diagnostics: Vec<AttributeDiagnostic>,
}

/// The stable string representation of [`DatasetKind`] used in schema metadata.
pub fn dataset_kind_str(kind: DatasetKind) -> &'static str {
    match kind {
        DatasetKind::Regular => "regular",
        DatasetKind::Split => "split",
        DatasetKind::Supplemental => "supplemental",
        DatasetKind::AssociatedPersons => "associated_persons",
        DatasetKind::AssociatedPersonsSplit => "associated_persons_split",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ColumnEvidence {
    Absent,
    Unique(String),
    Multiple(Vec<String>),
}

fn evidence(mut values: Vec<String>) -> ColumnEvidence {
    match values.len() {
        0 => ColumnEvidence::Absent,
        1 => ColumnEvidence::Unique(values.pop().unwrap()),
        _ => ColumnEvidence::Multiple(values),
    }
}

fn string_evidence(read: &DatasetRead, name: &str) -> ColumnEvidence {
    let mut values = Vec::<String>::new();
    for batch in &read.batches {
        let Ok(index) = batch.schema().index_of(name) else {
            continue;
        };
        let Some(strings) = batch.column(index).as_any().downcast_ref::<StringArray>() else {
            continue;
        };
        for row in 0..strings.len() {
            if strings.is_null(row) {
                continue;
            }
            let value = strings.value(row);
            if value.is_empty() {
                continue;
            }
            if !values.iter().any(|seen| seen == value) {
                values.push(value.to_string());
            }
        }
    }
    evidence(values)
}

fn is_domain_code(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 2
        && bytes[0].is_ascii_uppercase()
        && (bytes[1].is_ascii_uppercase() || bytes[1].is_ascii_digit())
}

fn diagnostic(
    path: Option<PathBuf>,
    attribute: &'static str,
    message: impl Into<String>,
) -> AttributeDiagnostic {
    AttributeDiagnostic {
        path,
        attribute,
        message: message.into(),
    }
}

fn multiple_text(values: &[String]) -> String {
    values
        .iter()
        .map(|value| format!("{value:?}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Derives dataset scope attributes from pre-extracted string evidence.
pub(crate) fn derive_dataset_attributes_from_strings(
    metadata: &FileDatasetMetadata,
    schema: &SchemaRef,
    strings: &HashMap<String, Vec<String>>,
) -> DerivedDatasetAttributes {
    derive_dataset_attributes_with(metadata, schema, |name| {
        evidence(strings.get(name).cloned().unwrap_or_default())
    })
}

/// Derives dataset scope attributes from a complete dataset read without mutating Arrow data.
pub fn derive_dataset_attributes(read: &DatasetRead) -> DerivedDatasetAttributes {
    derive_dataset_attributes_with(&read.metadata, &read.schema, |name| {
        string_evidence(read, name)
    })
}

fn derive_dataset_attributes_with(
    metadata: &FileDatasetMetadata,
    schema: &SchemaRef,
    mut string_evidence: impl FnMut(&str) -> ColumnEvidence,
) -> DerivedDatasetAttributes {
    const KNOWN_RELATIONSHIP: [&str; 8] = [
        "APRELSPEC",
        "APRELSUB",
        "POOLDEF",
        "RELREC",
        "RELREF",
        "RELSPEC",
        "RELSUB",
        "SUPPQUAL",
    ];
    let mut derived = DerivedDatasetAttributes::default();
    let name_upper = metadata.dataset_name.trim().to_ascii_uppercase();

    if KNOWN_RELATIONSHIP.contains(&name_upper.as_str()) {
        derived.domain = Some(name_upper.clone());
        if matches!(name_upper.as_str(), "APRELSUB" | "APRELSPEC") {
            derived.dataset_kind = Some(DatasetKind::AssociatedPersons);
            derived.parent_domain = Some(name_upper[2..].to_string());
        } else {
            derived.dataset_kind = Some(DatasetKind::Regular);
        }
        return derived;
    }

    if (name_upper.starts_with("SUPP") || name_upper.starts_with("SQ"))
        && name_upper.len() > if name_upper.starts_with("SUPP") { 4 } else { 2 }
    {
        let prefix_len = if name_upper.starts_with("SUPP") { 4 } else { 2 };
        let suffix = &name_upper[prefix_len..];
        derived.domain = Some(name_upper.clone());
        derived.dataset_kind = Some(DatasetKind::Supplemental);
        match string_evidence("RDOMAIN") {
            ColumnEvidence::Unique(rdomain) => {
                let rdomain_upper = rdomain.trim().to_ascii_uppercase();
                let consistent = rdomain_upper == suffix
                    || (is_domain_code(&rdomain_upper)
                        && suffix.starts_with(&rdomain_upper)
                        && suffix[rdomain_upper.len()..]
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric()));
                if consistent {
                    derived.parent_domain = Some(rdomain_upper);
                } else {
                    derived.diagnostics.push(diagnostic(
                        metadata.path.clone(),
                        "RDOMAIN",
                        format!(
                            "supplemental dataset {name_upper:?} conflicts with RDOMAIN value {rdomain:?}"
                        ),
                    ));
                }
            }
            ColumnEvidence::Multiple(values) => {
                derived.diagnostics.push(diagnostic(
                    metadata.path.clone(),
                    "RDOMAIN",
                    format!(
                        "supplemental dataset {name_upper:?} has multiple RDOMAIN values: {}",
                        multiple_text(&values)
                    ),
                ));
            }
            ColumnEvidence::Absent => {
                if is_domain_code(suffix) {
                    derived.parent_domain = Some(suffix.to_string());
                }
            }
        }
        return derived;
    }

    let ap_parts = name_upper.strip_prefix("AP").and_then(|rest| {
        (schema.index_of("APID").is_ok()
            && rest.is_ascii()
            && (2..=4).contains(&rest.len())
            && is_domain_code(&rest[..2])
            && rest[2..].bytes().all(|byte| byte.is_ascii_alphanumeric()))
        .then(|| rest.split_at(2))
    });
    if let Some((base_parent, split_suffix)) = ap_parts {
        let kind = if split_suffix.is_empty() {
            DatasetKind::AssociatedPersons
        } else {
            DatasetKind::AssociatedPersonsSplit
        };
        let assign = |derived: &mut DerivedDatasetAttributes| {
            derived.domain = Some(format!("AP{base_parent}"));
            derived.parent_domain = Some(base_parent.to_string());
            derived.dataset_kind = Some(kind);
        };
        match string_evidence("DOMAIN") {
            ColumnEvidence::Absent => assign(&mut derived),
            ColumnEvidence::Unique(domain) => {
                let domain_upper = domain.trim().to_ascii_uppercase();
                if domain_upper == base_parent || domain_upper == format!("AP{base_parent}") {
                    assign(&mut derived);
                } else {
                    derived.diagnostics.push(diagnostic(
                        metadata.path.clone(),
                        "DOMAIN",
                        format!(
                            "associated persons dataset {name_upper:?} conflicts with DOMAIN value {domain:?}"
                        ),
                    ));
                }
            }
            ColumnEvidence::Multiple(values) => {
                derived.diagnostics.push(diagnostic(
                    metadata.path.clone(),
                    "DOMAIN",
                    format!(
                        "associated persons dataset {name_upper:?} has multiple DOMAIN values: {}",
                        multiple_text(&values)
                    ),
                ));
            }
        }
        return derived;
    }

    match string_evidence("DOMAIN") {
        ColumnEvidence::Unique(domain) => {
            let domain_upper = domain.trim().to_ascii_uppercase();
            if domain_upper == name_upper {
                derived.domain = Some(domain_upper);
                derived.dataset_kind = Some(DatasetKind::Regular);
            } else if domain_upper.len() == 2
                && is_domain_code(&domain_upper)
                && name_upper
                    .strip_prefix(&domain_upper)
                    .is_some_and(|suffix| {
                        !suffix.is_empty()
                            && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
                    })
                && schema.index_of("APID").is_err()
            {
                derived.domain = Some(domain_upper.clone());
                derived.dataset_kind = Some(DatasetKind::Split);
                derived.parent_domain = Some(domain_upper);
            } else {
                derived.diagnostics.push(diagnostic(
                    metadata.path.clone(),
                    "DOMAIN",
                    format!("dataset name {name_upper:?} conflicts with DOMAIN value {domain:?}"),
                ));
            }
        }
        ColumnEvidence::Multiple(values) => {
            derived.diagnostics.push(diagnostic(
                metadata.path.clone(),
                "DOMAIN",
                format!(
                    "dataset {name_upper:?} has multiple DOMAIN values: {}",
                    multiple_text(&values)
                ),
            ));
        }
        ColumnEvidence::Absent => {
            if is_domain_code(&name_upper) {
                derived.domain = Some(name_upper.clone());
                derived.dataset_kind = Some(DatasetKind::Regular);
            } else {
                derived.diagnostics.push(diagnostic(
                    metadata.path.clone(),
                    "DOMAIN",
                    format!(
                        "insufficient evidence to derive dataset attributes for {name_upper:?}: DOMAIN is absent or empty"
                    ),
                ));
            }
        }
    }
    derived
}

/// Returns a schema with derived scope metadata filled where the schema does not already set it.
pub fn attach_derived_schema_metadata(
    schema: &SchemaRef,
    derived: &DerivedDatasetAttributes,
) -> SchemaRef {
    let mut metadata = schema.metadata().clone();
    if !metadata.contains_key("domain")
        && let Some(domain) = &derived.domain
    {
        metadata.insert("domain".to_string(), domain.clone());
    }
    if !metadata.contains_key("dataset_kind")
        && let Some(kind) = derived.dataset_kind
    {
        metadata.insert(
            "dataset_kind".to_string(),
            dataset_kind_str(kind).to_string(),
        );
    }
    if !metadata.contains_key("parent_domain")
        && let Some(parent) = &derived.parent_domain
    {
        metadata.insert("parent_domain".to_string(), parent.clone());
    }
    Arc::new(arrow_schema::Schema::new_with_metadata(
        schema.fields().clone(),
        metadata,
    ))
}
