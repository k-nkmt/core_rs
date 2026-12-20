//! The row-aligned external dictionary operations
//! `valid_external_dictionary_code` and
//! `valid_external_dictionary_value`: one typed Boolean per original
//! row reporting whether the row's single input cell matches a code
//! or term of the supplied external dictionary.
//!
//! The scan reuses the dictionary's own lookup machinery, so the
//! input type contract (`Utf8`/`LargeUtf8` everywhere, integer and
//! float cells comparing as decimal text only for a MedDRA code
//! lookup) and the WHODrug `MULTIPLE` match are exactly the leaf
//! contract. Null, empty, and unmatched cells are `false` — distinct
//! from the missing references and missing input columns that leave
//! no truthful value at all. The operation never changes the row
//! space: row count and order of each original batch are preserved
//! exactly, and no synthetic rows appear.

use crate::check::engine::{TableMetadata, validate_table};
use crate::check::table_checks::{checked_add, checked_mul};
use crate::core::budget::{Budget, WorkingPermit};
use crate::core::error::EvaluationError;
use crate::reference::define_xml::ReferenceData;
use crate::reference::external_dictionary::{
    ExternalDictionary, ExternalDictionaryType, LookupOptions, LookupTarget, accepts_input_type,
    meddra_term_types,
};
use arrow_array::{ArrayRef, BooleanArray, RecordBatch};
use arrow_buffer::Buffer;
use std::mem::size_of;
use std::sync::Arc;

/// The validated lookup options of one operation shape. MedDRA
/// requires a `dictionary_term_type` in `LLT`/`PT`/`HLT`/`HLGT`/`SOC`,
/// carried as the existing `term_type` filter; every other family
/// rejects the input, and a LOINC term lookup is outside the adopted
/// shapes. Definition validation reports the unsupported shapes as
/// `unsupported_definition` before evaluation, so the errors here are
/// the evaluation-time defense of the same contract.
pub(crate) fn dictionary_lookup_options(
    dictionary_type: ExternalDictionaryType,
    target: LookupTarget,
    term_type: Option<&str>,
    case_sensitive: bool,
) -> Result<LookupOptions, EvaluationError> {
    fn invalid(reason: impl Into<String>) -> EvaluationError {
        EvaluationError::InvalidDefinition {
            reason: reason.into(),
        }
    }
    if target == LookupTarget::Term && dictionary_type == ExternalDictionaryType::Loinc {
        return Err(invalid(
            "term lookup is not supported for the loinc dictionary".to_string(),
        ));
    }
    let (filter_attribute, filter_value) = match term_type {
        Some(term_type) => {
            if dictionary_type != ExternalDictionaryType::Meddra {
                return Err(invalid(format!(
                    "dictionary_term_type is not supported for the {} dictionary",
                    dictionary_type.as_str()
                )));
            }
            if !meddra_term_types().contains(&term_type) {
                return Err(invalid(format!(
                    "unknown meddra dictionary_term_type {term_type:?}; expected one of {:?}",
                    meddra_term_types()
                )));
            }
            (Some("term_type".to_string()), Some(term_type.to_string()))
        }
        None => {
            if dictionary_type == ExternalDictionaryType::Meddra {
                return Err(invalid(
                    "meddra lookups require a dictionary_term_type in \
                     [\"LLT\", \"PT\", \"HLT\", \"HLGT\", \"SOC\"]"
                        .to_string(),
                ));
            }
            (None, None)
        }
    };
    Ok(LookupOptions {
        case_insensitive: !case_sensitive,
        filter_attribute,
        filter_value,
    })
}

/// Resolves the operation's dictionary from `references` and runs the
/// reference-level preflight — the input-independent failures a rule
/// reports before any table is loaded or row scanned, including for
/// a zero-row input.
pub(crate) fn preflight_dictionary_lookup(
    references: &ReferenceData,
    dictionary_type: ExternalDictionaryType,
    target: LookupTarget,
    term_type: Option<&str>,
    case_sensitive: bool,
) -> Result<(), EvaluationError> {
    let dictionary = references
        .external_dictionary(dictionary_type)
        .ok_or_else(|| EvaluationError::MissingReference {
            reason: format!(
                "no {} external dictionary was provided",
                dictionary_type.as_str()
            ),
        })?;
    let options = dictionary_lookup_options(dictionary_type, target, term_type, case_sensitive)?;
    dictionary.preflight(target, &options)
}

/// A `valid_external_dictionary_code`/`valid_external_dictionary_value`
/// definition bound against one table's schema. Binding validates the
/// lookup shape, preflights the dictionary, and resolves the input
/// column before any row is scanned, so a zero-row table still
/// reports a missing reference, a missing column, or a mistyped
/// column. The recipe borrows nothing from the dictionary — the
/// evaluation path keeps the shared dictionary alive beside it.
#[derive(Debug)]
pub(crate) struct RowDictionaryLookup {
    /// The physical input column position.
    index: usize,
    /// The lookup target — code or term.
    target: LookupTarget,
    /// The cell-matching options, including the MedDRA `term_type`
    /// filter.
    options: LookupOptions,
    /// The reservation covering the owned option strings.
    _permit: WorkingPermit,
}

/// Binds one dictionary lookup against validated table metadata.
/// `name` is the final physical column name — the caller expands any
/// `--` prefix against the source domain first. Reference- and
/// filter-level failures precede column binding: they are
/// input-independent and surface even when the column is absent.
pub(crate) fn bind_row_dictionary(
    metadata: &TableMetadata,
    name: &str,
    dictionary: &ExternalDictionary,
    target: LookupTarget,
    term_type: Option<&str>,
    case_sensitive: bool,
    budget: &Budget,
) -> Result<RowDictionaryLookup, EvaluationError> {
    let options = dictionary_lookup_options(
        dictionary.dictionary_type(),
        target,
        term_type,
        case_sensitive,
    )?;
    dictionary.preflight(target, &options)?;
    let index = metadata.name_to_index.get(name).copied().ok_or_else(|| {
        EvaluationError::UnknownColumn {
            name: name.to_string(),
        }
    })?;
    let data_type = &metadata.field_types[index];
    if !accepts_input_type(dictionary.dictionary_type(), target, data_type) {
        return Err(EvaluationError::IncompatibleTypes {
            reason: format!(
                "external dictionary lookup column {name:?} declares unsupported type {data_type}"
            ),
        });
    }
    let strings = options
        .filter_attribute
        .as_deref()
        .map(str::len)
        .unwrap_or(0)
        + options.filter_value.as_deref().map(str::len).unwrap_or(0);
    let permit = budget.reserve_working(checked_add(
        size_of::<LookupOptions>() + 2 * size_of::<String>(),
        strings,
    )?)?;
    Ok(RowDictionaryLookup {
        index,
        target,
        options,
        _permit: permit,
    })
}

impl RowDictionaryLookup {
    /// The per-row match flags of one original batch in row order.
    fn scan(
        &self,
        batch: &RecordBatch,
        dictionary: &ExternalDictionary,
        budget: &Budget,
    ) -> Result<Vec<bool>, EvaluationError> {
        dictionary.matched(
            self.target,
            batch.column(self.index).as_ref(),
            &self.options,
            budget,
        )
    }

    /// The exact projected bytes of one batch: one `bool` per row in
    /// the scan vector, the Boolean values bitmap, and the array
    /// container/buffers — reserved before the scan allocates.
    pub(crate) fn projection_bytes(&self, batch: &RecordBatch) -> Result<usize, EvaluationError> {
        let rows = batch.num_rows();
        checked_add(
            checked_add(rows, rows.div_ceil(8))?,
            size_of::<BooleanArray>() + 2 * size_of::<Buffer>(),
        )
    }

    /// Materializes the match flags of one original batch as a
    /// non-nullable `Boolean` column preserving the batch's row count
    /// and order exactly. The caller reserves
    /// [`Self::projection_bytes`] before calling.
    pub(crate) fn project(
        &self,
        batch: &RecordBatch,
        dictionary: &ExternalDictionary,
        budget: &Budget,
    ) -> Result<ArrayRef, EvaluationError> {
        let matched = self.scan(batch, dictionary, budget)?;
        Ok(Arc::new(BooleanArray::from(matched)) as ArrayRef)
    }
}

/// The per-original-row match flags of one table, concatenated in
/// batch order.
///
/// Obtained from [`valid_external_dictionary_code`] and
/// [`valid_external_dictionary_value`].
pub struct DictionaryMatchColumn {
    values: Vec<bool>,
    _permit: WorkingPermit,
}

impl DictionaryMatchColumn {
    /// The match flags in original row order — null, empty, and
    /// unmatched input cells are all `false`.
    pub fn values(&self) -> &[bool] {
        &self.values
    }
}

fn scan_table(
    batches: &[RecordBatch],
    name: &str,
    dictionary: &ExternalDictionary,
    target: LookupTarget,
    term_type: Option<&str>,
    case_sensitive: bool,
    budget: &Budget,
) -> Result<DictionaryMatchColumn, EvaluationError> {
    let metadata = validate_table(batches)?;
    let recipe = bind_row_dictionary(
        &metadata,
        name,
        dictionary,
        target,
        term_type,
        case_sensitive,
        budget,
    )?;
    let rows: usize = batches.iter().map(RecordBatch::num_rows).sum();
    let max_batch_rows = batches.iter().map(RecordBatch::num_rows).max().unwrap_or(0);
    let scan_bytes = checked_add(rows, max_batch_rows)?;
    let permit = budget.reserve_working(checked_mul(scan_bytes, size_of::<bool>())?)?;
    let mut values = Vec::with_capacity(rows);
    for batch in batches {
        values.extend(recipe.scan(batch, dictionary, budget)?);
    }
    Ok(DictionaryMatchColumn {
        values,
        _permit: permit,
    })
}

/// Evaluates `valid_external_dictionary_code` standalone: every row
/// of the caller's batches in order receives whether its physical
/// `name` cell matches a code of `dictionary`. MedDRA requires
/// `term_type` in `LLT`/`PT`/`HLT`/`HLGT`/`SOC`; the other families
/// take none. `case_sensitive` defaults to the exact match when
/// `true`; `false` Unicode-lowercases both sides. Null, empty, and
/// unmatched cells are `false` — a WHODrug `MULTIPLE` cell matches
/// like the leaf contract.
///
/// # Errors
///
/// Returns [`EvaluationError`] when the table shape is invalid, the
/// lookup shape violates the dictionary family's contract, the
/// dictionary misses files the lookup requires, the column is missing
/// or declares a type outside the input contract, or the reservation
/// exceeds `budget`'s limits.
pub fn valid_external_dictionary_code(
    batches: &[RecordBatch],
    name: &str,
    dictionary: &ExternalDictionary,
    term_type: Option<&str>,
    case_sensitive: bool,
    budget: &Budget,
) -> Result<DictionaryMatchColumn, EvaluationError> {
    scan_table(
        batches,
        name,
        dictionary,
        LookupTarget::Code,
        term_type,
        case_sensitive,
        budget,
    )
}

/// Evaluates `valid_external_dictionary_value` standalone — the term
/// lookup sharing [`valid_external_dictionary_code`]'s contract.
/// LOINC has no adopted term lookup.
///
/// # Errors
///
/// Returns [`EvaluationError`] under the same conditions as
/// [`valid_external_dictionary_code`].
pub fn valid_external_dictionary_value(
    batches: &[RecordBatch],
    name: &str,
    dictionary: &ExternalDictionary,
    term_type: Option<&str>,
    case_sensitive: bool,
    budget: &Budget,
) -> Result<DictionaryMatchColumn, EvaluationError> {
    scan_table(
        batches,
        name,
        dictionary,
        LookupTarget::Term,
        term_type,
        case_sensitive,
        budget,
    )
}
