//! Row-keyed list queries — `get_codelist_attributes` whose
//! `version` names a dataset column and `label_referenced_variable_metadata`
//! whose `name` does: each row's key cell selects the lookup its
//! membership list comes from. A CT key falls back to the caller's
//! selected packages or the query's `ct_packages` when it registers
//! no loaded package; a label key resolves exactly (including an
//! empty label) and has no fallback.

use arrow_array::RecordBatch;
use std::collections::HashMap;
use std::fmt;
use std::mem::size_of;

use super::ct::CtListQuery;
use super::library::label_referenced_variable_metadata;
use super::{StringList, referenced_domain_variable_names, string_column};
use crate::check::table_checks::{checked_add, reserve_map_insert};
use crate::core::budget::{Budget, WorkingPermit};
use crate::core::dataset::DatasetEntry;
use crate::core::error::EvaluationError;
use crate::reference::define_xml::ReferenceData;
use crate::reference::metadata::MetadataInputError;

/// The row-keyed read behind a [`RowListQuery`].
#[derive(Debug, Clone)]
pub(crate) enum RowListKind {
    /// `get_codelist_attributes` under `version:` naming a dataset
    /// column — a cell registering a canonical publication date or
    /// full package id (ASCII case-insensitive) selects the
    /// matching loaded bodies; any other cell marks the row for
    /// the shared explicit-selection fallback.
    Ct(CtListQuery),
    /// `label_referenced_variable_metadata` — the `name` column's
    /// label cell picks the IG variables carrying that exact label
    /// and `attribute` is the adopted `role`/`name` read; every
    /// label cell resolves exactly and there is no fallback.
    LibraryLabel {
        /// `attribute_name` — `"role"` by default, `"name"`
        /// allowed.
        attribute: String,
    },
    /// `referenced_domain_variable_names` — the `name` (RDOMAIN)
    /// cell names the submitted domain whose declared variable
    /// names form the row's membership list; every key resolves
    /// exactly (an unmatched or empty domain is an empty list, the
    /// shared null-cell fallback) and `child` records the declared
    /// `domain:` selector — the `Child` match name this read pairs
    /// with — so definition gating can require the same selector.
    ReferencedDomainVariables {
        /// The declared `domain:` — `SUPP--`, `RELREC`, or `CO`.
        child: String,
    },
}

/// One row-keyed list operation: `key` is the dataset column whose
/// per-row cell picks the lookup and `kind` the read evaluated per
/// distinct key.
#[derive(Debug, Clone)]
pub(crate) struct RowListQuery {
    /// The declared key column name — `--`-prefixed where the rule
    /// wrote it.
    pub(crate) key: String,
    /// The keyed read.
    pub(crate) kind: RowListKind,
}

impl RowListQuery {
    /// The off-table preflight: a CT lookup needs at least one CT
    /// body or an explicit package selection to fall back to — a
    /// catalog is not a body. A label lookup needs the Library,
    /// which `require_library` reports as `missing_library` at the
    /// rule layer.
    ///
    /// # Errors
    ///
    /// [`EvaluationError::MissingReference`] when a CT read has no
    /// package provided and no explicit selection to fall back to.
    pub(crate) fn preflight(&self, references: &ReferenceData) -> Result<(), EvaluationError> {
        match &self.kind {
            RowListKind::Ct(CtListQuery::Attributes { packages, .. })
                if references.ct_packages().is_empty()
                    && references
                        .selected_ct_packages()
                        .or(packages.as_deref())
                        .is_none() =>
            {
                Err(EvaluationError::MissingReference {
                    reason: "no CT package was provided".to_owned(),
                })
            }
            _ => Ok(()),
        }
    }

    /// Resolves one distinct key cell to its list: `Some(list)`
    /// registers the key — including an empty result; `None` marks
    /// the row for the shared fallback (an unregistered CT version
    /// — a label key always registers).
    ///
    /// # Errors
    ///
    /// [`EvaluationError::MissingReference`] when the Library is
    /// absent (the preflight reports it first), plus the keyed
    /// read's own errors.
    fn resolve_key(
        &self,
        key: &str,
        target_entry: DatasetEntry<'_>,
        entries: Option<&[DatasetEntry<'_>]>,
        references: &ReferenceData,
        budget: &Budget,
    ) -> Result<Option<StringList>, EvaluationError> {
        match &self.kind {
            RowListKind::Ct(query) => query.evaluate_for_row_key(key, references, budget),
            RowListKind::LibraryLabel { attribute } => {
                let resolution =
                    crate::reference::metadata::table_library(target_entry, references).map_err(
                        |error| EvaluationError::MissingReference {
                            reason: error.to_string(),
                        },
                    )?;
                let library =
                    resolution
                        .get()
                        .ok_or_else(|| EvaluationError::MissingReference {
                            reason: resolution.missing_message().unwrap_or_else(|| {
                                "the rule requires a CDISC Library reference that was not provided"
                                    .to_owned()
                            }),
                        })?;
                label_referenced_variable_metadata(library, key, attribute, budget).map(Some)
            }
            // The RDOMAIN cell selects the submitted domain whose
            // declared variables form the row's list — an unmatched
            // cell registers an empty list, never a fallback.
            RowListKind::ReferencedDomainVariables { .. } => {
                referenced_domain_variable_names(entries.unwrap_or(&[]), Some(key), budget)
                    .map(Some)
                    .map_err(|error| match error {
                        MetadataInputError::Evaluation(error) => error,
                        other => EvaluationError::MissingReference {
                            reason: other.to_string(),
                        },
                    })
            }
        }
    }

    /// The shared fallback — the CT package selection for
    /// unregistered versions; `None` for a label read (which has no
    /// fallback) or no explicit CT selection.
    fn row_fallback(
        &self,
        _entries: Option<&[DatasetEntry<'_>]>,
        references: &ReferenceData,
        budget: &Budget,
    ) -> Result<Option<StringList>, EvaluationError> {
        match &self.kind {
            RowListKind::Ct(query) => query.evaluate_row_fallback(references, budget),
            RowListKind::LibraryLabel { .. } => Ok(None),
            // A null RDOMAIN cell resolves an empty list — the
            // shared `None` fallback already reads empty, so no
            // dataset read runs at all.
            RowListKind::ReferencedDomainVariables { .. } => Ok(None),
        }
    }
}

/// The resolved per-key membership lists of one row-keyed query: a
/// `Some(list)` per registered key cell (`None` memoizing a key
/// that falls back), plus the single fallback result shared by
/// null cells and fallback keys — computed only when one occurred.
/// The permit retains the map's key text and entry overhead for
/// the result's lifetime.
pub(crate) struct RowLists {
    map: HashMap<String, Option<StringList>>,
    fallback: Option<StringList>,
    _permit: WorkingPermit,
}

impl fmt::Debug for RowLists {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RowLists")
            .field("keys", &self.map.len())
            .field("fallback", &self.fallback.is_some())
            .finish()
    }
}

impl RowLists {
    /// The row's membership list: a registered key returns its own
    /// resolved list (an empty one stays empty — no fallback); a
    /// fallback-memoized key or a null cell shares the fallback; an
    /// unobserved key resolves to nothing.
    pub(crate) fn get(&self, key: Option<&str>) -> &[String] {
        match key {
            Some(value) => match self.map.get(value) {
                Some(Some(list)) => list.values(),
                Some(None) => self.fallback.as_ref().map_or(&[], StringList::values),
                None => &[],
            },
            None => self.fallback.as_ref().map_or(&[], StringList::values),
        }
    }
}

/// Scans the key column at `key_index` once across `batches`,
/// resolving each distinct non-null key — including an empty one —
/// and, only when a null cell or a fallback key occurred, the
/// shared fallback once afterward.
///
/// # Errors
///
/// [`EvaluationError::MissingReference`] when a used fallback names
/// a package with no loaded body, and capacity errors.
pub(crate) fn collect_row_lists(
    query: &RowListQuery,
    key_index: usize,
    batches: &[RecordBatch],
    target_entry: DatasetEntry<'_>,
    entries: Option<&[DatasetEntry<'_>]>,
    references: &ReferenceData,
    budget: &Budget,
) -> Result<RowLists, EvaluationError> {
    // The map header and its `StringList` slots' Arc overhead
    // (strong + weak counts); `reserve_map_insert` reserves each
    // `(String, Option<StringList>)` slot and entry overhead, so
    // the grow below covers only the key text.
    let mut permit =
        budget.reserve_working(checked_add(size_of::<RowLists>(), 2 * size_of::<usize>())?)?;
    let mut map: HashMap<String, Option<StringList>> = HashMap::new();
    let mut needs_fallback = false;
    for batch in batches {
        let column = string_column(batch.column(key_index).as_ref())?;
        for row in 0..batch.num_rows() {
            match column.get(row) {
                Some(key) => {
                    if map.contains_key(key) {
                        continue;
                    }
                    permit.grow(key.len())?;
                    reserve_map_insert(&mut map, &mut permit)?;
                    let resolved =
                        query.resolve_key(key, target_entry, entries, references, budget)?;
                    if resolved.is_none() {
                        needs_fallback = true;
                    }
                    map.insert(key.to_owned(), resolved);
                }
                None => needs_fallback = true,
            }
        }
    }
    let fallback = if needs_fallback {
        query.row_fallback(entries, references, budget)?
    } else {
        None
    };
    Ok(RowLists {
        map,
        fallback,
        _permit: permit,
    })
}
