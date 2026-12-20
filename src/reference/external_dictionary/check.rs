//! The per-row dictionary leaf — a column lookup against one external
//! dictionary supplied through `ReferenceData`.

use super::{
    ExternalDictionary, ExternalDictionaryType, LookupOptions, LookupPolarity, LookupTarget,
};
use crate::core::budget::Budget;
use crate::core::decimal::supported_decimal128;
use crate::core::error::EvaluationError;
use crate::core::outcome::RowOutcome;
use crate::reference::define_xml::ReferenceData;
use arrow_array::Array;
use arrow_schema::DataType;

/// Maps an adopted dictionary operator name to its lookup kind. The
/// thirteen operators: `is_not_valid_{family}_{code|term}_reference`
/// for `unii`/`medrt`/`snomed`/`meddra`/`whodrug`,
/// `is_not_valid_whodrug_level_reference`, and both polarities of
/// `is_{not_}valid_loinc_code_reference`.
pub(crate) fn lookup_kind(
    operator: &str,
) -> Option<(ExternalDictionaryType, LookupTarget, LookupPolarity)> {
    use ExternalDictionaryType::*;
    use LookupPolarity::*;
    use LookupTarget::*;
    let kind = match operator {
        "is_not_valid_unii_code_reference" => (Unii, Code, NotValid),
        "is_not_valid_unii_term_reference" => (Unii, Term, NotValid),
        "is_not_valid_medrt_code_reference" => (Medrt, Code, NotValid),
        "is_not_valid_medrt_term_reference" => (Medrt, Term, NotValid),
        "is_not_valid_snomed_code_reference" => (Snomed, Code, NotValid),
        "is_not_valid_snomed_term_reference" => (Snomed, Term, NotValid),
        "is_not_valid_meddra_code_reference" => (Meddra, Code, NotValid),
        "is_not_valid_meddra_term_reference" => (Meddra, Term, NotValid),
        "is_not_valid_whodrug_code_reference" => (WhoDrug, Code, NotValid),
        "is_not_valid_whodrug_term_reference" => (WhoDrug, Term, NotValid),
        "is_not_valid_whodrug_level_reference" => (WhoDrug, Level, NotValid),
        "is_valid_loinc_code_reference" => (Loinc, Code, Valid),
        "is_not_valid_loinc_code_reference" => (Loinc, Code, NotValid),
        _ => return None,
    };
    Some(kind)
}

/// The definition-time validation of a filter/option combination a
/// [`DictionaryCheck`] carries: `filter_attribute` and `filter_value`
/// pair up, `term_type` is MedDRA-only, `status`/`version` are
/// LOINC-only, and `case_insensitive` is rejected for a WHODrug
/// level lookup. `filter_value` is a literal at this stage — a
/// symbolic `$id` bound is flagged unsupported by the caller.
pub(crate) fn validate_options(
    dictionary_type: ExternalDictionaryType,
    target: LookupTarget,
    options: &LookupOptions,
) -> Result<(), EvaluationError> {
    if target == LookupTarget::Level && options.case_insensitive {
        return Err(EvaluationError::InvalidDefinition {
            reason: "case_insensitive is not supported for WHODrug level lookup".to_string(),
        });
    }
    match (&options.filter_attribute, &options.filter_value) {
        (None, None) => Ok(()),
        (Some(attribute), Some(_)) => {
            let adopted = match attribute.as_str() {
                "term_type" => dictionary_type == ExternalDictionaryType::Meddra,
                "status" | "version" => dictionary_type == ExternalDictionaryType::Loinc,
                _ => false,
            };
            if adopted {
                Ok(())
            } else {
                Err(EvaluationError::InvalidDefinition {
                    reason: format!(
                        "filter attribute {attribute:?} is not supported for the {} dictionary",
                        dictionary_type.as_str()
                    ),
                })
            }
        }
        _ => Err(EvaluationError::InvalidDefinition {
            reason: "filter_attribute and filter_value must be specified together".to_string(),
        }),
    }
}

/// The input column type contract of one lookup shape:
/// `Utf8`/`LargeUtf8` for every lookup; integers, floats, and
/// supported `Decimal128` only for a MedDRA code lookup, whose cells
/// compare as decimal text.
pub(crate) fn accepts_input_type(
    dictionary_type: ExternalDictionaryType,
    target: LookupTarget,
    data_type: &DataType,
) -> bool {
    match data_type {
        DataType::Utf8 | DataType::LargeUtf8 => true,
        _ => {
            dictionary_type == ExternalDictionaryType::Meddra
                && target == LookupTarget::Code
                && (matches!(
                    data_type,
                    DataType::Int8
                        | DataType::Int16
                        | DataType::Int32
                        | DataType::Int64
                        | DataType::UInt8
                        | DataType::UInt16
                        | DataType::UInt32
                        | DataType::UInt64
                        | DataType::Float32
                        | DataType::Float64
                ) || supported_decimal128(data_type))
        }
    }
}

/// A named leaf comparing each row's cell against one external
/// dictionary — the `is_{not_}valid_*_reference` operators.
#[derive(Debug, Clone)]
pub(crate) struct DictionaryCheck {
    name: String,
    dictionary_type: ExternalDictionaryType,
    target: LookupTarget,
    polarity: LookupPolarity,
    options: LookupOptions,
    /// A symbolic `version` filter operand — the `$id` of a declared
    /// dictionary-version operation — bound to its literal before
    /// evaluation.
    filter_id: Option<String>,
}

impl DictionaryCheck {
    /// Builds the leaf for an adopted operator name. An unrecognized
    /// operator, an inapplicable filter, or `case_insensitive` on a
    /// WHODrug level lookup is `InvalidDefinition`.
    pub(crate) fn new(
        name: String,
        operator: &str,
        options: LookupOptions,
    ) -> Result<Self, EvaluationError> {
        let (dictionary_type, target, polarity) =
            lookup_kind(operator).ok_or_else(|| EvaluationError::InvalidDefinition {
                reason: format!("unknown dictionary operator {operator:?}"),
            })?;
        validate_options(dictionary_type, target, &options)?;
        Ok(Self {
            name,
            dictionary_type,
            target,
            polarity,
            options,
            filter_id: None,
        })
    }

    /// The `$id` of the symbolic `version` filter operand, when
    /// carried.
    #[allow(dead_code)] // consumed by the typed-rule IR validation
    pub(crate) fn operation_id(&self) -> Option<&str> {
        self.filter_id.as_deref()
    }

    /// Attaches a symbolic `version` filter — `id` is the `$id` of a
    /// declared LOINC dictionary-version operation. The invariant —
    /// LOINC code lookup with `filter_attribute: version` — is
    /// `InvalidDefinition` when violated.
    pub(crate) fn with_filter_id(mut self, id: String) -> Result<Self, EvaluationError> {
        if self.dictionary_type != ExternalDictionaryType::Loinc
            || self.options.filter_attribute.as_deref() != Some("version")
        {
            return Err(EvaluationError::InvalidDefinition {
                reason: "a symbolic dictionary filter is only a LOINC version filter".to_string(),
            });
        }
        self.options.filter_value = Some(id.clone());
        self.filter_id = Some(id);
        Ok(self)
    }

    /// Binds the symbolic filter to the evaluated operation text —
    /// `Ok(false)` when no `filter_id` is carried. A declared id with
    /// no resolved text is `MissingMetadata`-class failure surfaced by
    /// the caller; once bound the literal value stays verbatim.
    pub(crate) fn bind_filter<'a>(
        &mut self,
        text: impl FnOnce(&str) -> Option<&'a str>,
    ) -> Result<bool, String> {
        let Some(filter_id) = &self.filter_id else {
            return Ok(false);
        };
        let value = text(filter_id).ok_or_else(|| filter_id.clone())?;
        self.options.filter_value = Some(value.to_owned());
        self.filter_id = None;
        Ok(true)
    }

    /// Whether the leaf still carries an unbound symbolic filter — a
    /// direct `Plan::collect` path must reject it.
    pub(crate) fn is_symbolic(&self) -> bool {
        self.filter_id.is_some()
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn map_name<E>(
        &mut self,
        map: impl FnOnce(String) -> Result<String, E>,
    ) -> Result<(), E> {
        self.name = map(std::mem::take(&mut self.name))?;
        Ok(())
    }

    /// The dictionary this leaf looks up — `MissingReference` when
    /// `references` supplies none for the family or the supplied one
    /// lacks files the lookup needs. Runs the same preflight the
    /// scan runs, before any loader or batch read.
    pub(crate) fn resolve_reference<'a>(
        &self,
        references: &'a ReferenceData,
    ) -> Result<&'a ExternalDictionary, EvaluationError> {
        let dictionary = references
            .external_dictionary(self.dictionary_type)
            .ok_or_else(|| EvaluationError::MissingReference {
                reason: format!(
                    "no {} external dictionary was provided",
                    self.dictionary_type.as_str()
                ),
            })?;
        dictionary.preflight(self.target, &self.options)?;
        Ok(dictionary)
    }

    /// `Utf8`/`LargeUtf8` for every lookup; integers, floats, and
    /// supported `Decimal128` only for a MedDRA code lookup, whose
    /// cells compare as decimal text.
    pub(crate) fn accepts_type(&self, data_type: &DataType) -> bool {
        accepts_input_type(self.dictionary_type, self.target, data_type)
    }

    /// Scans `left` against `dictionary`, yielding one typed outcome
    /// per row. The dictionary is the one [`Self::resolve_reference`]
    /// returned — rows and indexes are never copied.
    pub(crate) fn codes(
        &self,
        left: &dyn Array,
        dictionary: &ExternalDictionary,
        budget: &Budget,
    ) -> Result<Vec<RowOutcome>, EvaluationError> {
        dictionary.codes(self.target, self.polarity, left, &self.options, budget)
    }
}
