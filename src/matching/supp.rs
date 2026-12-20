//! `SUPP<domain>` `Match Datasets` evaluation — a left-preserving
//! qualifier pivot, not a row-pair join. `RDOMAIN`-matching qualifier
//! rows link to parent rows on `STUDYID`/`USUBJID` plus an optional
//! dynamic `IDVAR`/`IDVARVAL` pair; each qualifier name the Check or
//! the outputs consume projects as a virtual nullable `Utf8` column
//! holding the linked `QVAL`. Findings report the original parent
//! coordinates — no qualifier row pretends a unique right origin —
//! and an absent qualifier the Check guards with `not_exists`
//! reports the `Not in dataset` output text.

use std::collections::{HashMap, HashSet};
use std::mem::size_of;
use std::sync::Arc;

use arrow_array::builder::StringBuilder;
use arrow_array::{ArrayRef, RecordBatch};
use arrow_schema::DataType;

use super::cells::{cell_text, readable, resolve_dynamic, text_cell};
use crate::check::comparison::linking_text_equal;
use crate::check::engine::TableMetadata;
use crate::check::table_checks::{self, Cell, cell_at};
use crate::core::budget::{Budget, WorkingPermit};
use crate::core::error::EvaluationError;

/// The index key: study, subject, qualifier name.
type SuppKey<'a> = (&'a str, &'a str, &'a str);

/// One `RDOMAIN`-matching qualifier row's link state: the borrowed
/// `QVAL` and, for a record-level link, the resolved parent column
/// and required `IDVARVAL` text.
struct Qualifier<'a> {
    qval: Option<&'a str>,
    dynamic: Option<(usize, &'a str)>,
}

/// Why [`Supplemental::values`] cannot report a cell.
pub(crate) enum SuppValueError {
    /// A parent cell read failed — the engine diagnostic applies.
    Evaluation(EvaluationError),
    /// Linked qualifier rows carry differing `QVAL`s — no agreed
    /// representative exists.
    Ambiguous,
}

impl From<EvaluationError> for SuppValueError {
    fn from(error: EvaluationError) -> Self {
        Self::Evaluation(error)
    }
}

/// The bound supplemental table: a one-pass index of every
/// `RDOMAIN`-matching qualifier row keyed on `(STUDYID, USUBJID,
/// QNAM)` — sorted for binary search — plus the qualifier-name set,
/// the per-name `QVAL` payload bound, and the parent column indices
/// the link reads.
pub(crate) struct Supplemental<'a> {
    /// `(STUDYID, USUBJID, QNAM)` → qualifier rows from every batch,
    /// sorted by key for binary search.
    index: Vec<(SuppKey<'a>, Vec<Qualifier<'a>>)>,
    /// Every `QNAM` seen on an `RDOMAIN`-matching row — presence
    /// holds even when no row's keys link.
    names: HashSet<&'a str>,
    /// `QNAM` → longest `QVAL` seen — the projection's per-row
    /// payload bound.
    max_qval: HashMap<&'a str, usize>,
    /// Parent column indices the link reads.
    parent_study: usize,
    parent_subject: usize,
    /// A populated left `DOMAIN` must equal the declared parent
    /// domain; the column itself is optional.
    parent_domain_col: Option<usize>,
    parent_domain: String,
    /// The working reservation covering the index and name maps;
    /// declared last so the data it covers drops first.
    _permit: WorkingPermit,
}

impl<'a> Supplemental<'a> {
    /// Binds the qualifier batches against the parent schema: the
    /// required `STUDYID`/`USUBJID`/`RDOMAIN` columns and text types
    /// preflight, distinct `IDVAR` values on `RDOMAIN`-matching rows
    /// resolve to parent columns once, and the row index builds in
    /// one pass.
    pub(crate) fn bind(
        parent_meta: &TableMetadata,
        parent_domain: &str,
        batches: &'a [RecordBatch],
        supp_meta: &TableMetadata,
        budget: &Budget,
    ) -> Result<Self, EvaluationError> {
        let column = |name: &str| {
            supp_meta.name_to_index.get(name).copied().ok_or_else(|| {
                EvaluationError::UnknownColumn {
                    name: name.to_string(),
                }
            })
        };
        let study_col = column("STUDYID")?;
        let subject_col = column("USUBJID")?;
        let rdomain_col = column("RDOMAIN")?;
        let qnam_col = supp_meta.name_to_index.get("QNAM").copied();
        let qval_col = supp_meta.name_to_index.get("QVAL").copied();
        let idvar_col = supp_meta.name_to_index.get("IDVAR").copied();
        let idvarval_col = supp_meta.name_to_index.get("IDVARVAL").copied();
        for index in [
            Some(study_col),
            Some(subject_col),
            Some(rdomain_col),
            qnam_col,
            qval_col,
            idvar_col,
            idvarval_col,
        ]
        .into_iter()
        .flatten()
        {
            let data_type = &supp_meta.field_types[index];
            if !matches!(data_type, DataType::Utf8 | DataType::LargeUtf8) {
                return Err(EvaluationError::UnsupportedType {
                    data_type: data_type.clone(),
                });
            }
        }
        let parent_study = parent_meta
            .name_to_index
            .get("STUDYID")
            .copied()
            .ok_or_else(|| EvaluationError::UnknownColumn {
                name: "STUDYID".to_string(),
            })?;
        let parent_subject = parent_meta
            .name_to_index
            .get("USUBJID")
            .copied()
            .ok_or_else(|| EvaluationError::UnknownColumn {
                name: "USUBJID".to_string(),
            })?;
        let parent_domain_col = parent_meta.name_to_index.get("DOMAIN").copied();
        for index in [parent_study, parent_subject]
            .into_iter()
            .chain(parent_domain_col)
        {
            let data_type = &parent_meta.field_types[index];
            if !readable(data_type) {
                return Err(EvaluationError::UnsupportedType {
                    data_type: data_type.clone(),
                });
            }
        }

        let mut permit = budget.reserve_working(0)?;

        // Distinct `IDVAR` values on `RDOMAIN`-matching rows resolve
        // to parent columns once — a value naming nothing fails the
        // bind before the row index builds.
        let mut dynamic_columns: HashMap<&'a str, usize> = HashMap::new();
        if let Some(idvar_col) = idvar_col {
            let mut seen: HashSet<&'a str> = HashSet::new();
            for batch in batches {
                let rdomain = &**batch.column(rdomain_col);
                let idvar = &**batch.column(idvar_col);
                for row in 0..batch.num_rows() {
                    if cell_at(rdomain, row, true)? != Cell::Text(parent_domain) {
                        continue;
                    }
                    if let Some(value) = text_cell(idvar, row)? {
                        if !seen.contains(value) {
                            // The `seen` slot plus the
                            // `dynamic_columns` entry it resolves into.
                            permit.grow(size_of::<&str>() * 3 + size_of::<usize>() + 128)?;
                            seen.insert(value);
                        }
                    }
                }
            }
            for value in seen {
                let index = resolve_dynamic(parent_meta, value)?;
                if !readable(&parent_meta.field_types[index]) {
                    return Err(EvaluationError::UnsupportedType {
                        data_type: parent_meta.field_types[index].clone(),
                    });
                }
                dynamic_columns.insert(value, index);
            }
        }

        // One pass builds the row index and the qualifier-name set:
        // every `RDOMAIN`-matching `QNAM` counts for presence even
        // when the row's keys never link.
        let mut by_key: HashMap<SuppKey<'a>, Vec<Qualifier<'a>>> = HashMap::new();
        let mut names: HashSet<&'a str> = HashSet::new();
        let mut max_qval: HashMap<&'a str, usize> = HashMap::new();
        for batch in batches {
            let rdomain = &**batch.column(rdomain_col);
            let study = &**batch.column(study_col);
            let subject = &**batch.column(subject_col);
            let qnam = qnam_col.map(|index| &**batch.column(index));
            let qval = qval_col.map(|index| &**batch.column(index));
            let idvar = idvar_col.map(|index| &**batch.column(index));
            let idvarval = idvarval_col.map(|index| &**batch.column(index));
            for row in 0..batch.num_rows() {
                if cell_at(rdomain, row, true)? != Cell::Text(parent_domain) {
                    continue;
                }
                let qnam_value = match qnam {
                    Some(column) => text_cell(column, row)?,
                    None => None,
                };
                let qval_value = match qval {
                    // `QVAL` keeps an injected `""` distinct from a
                    // null — an empty qualifier value is populated.
                    Some(column) => match cell_at(column, row, false)? {
                        Cell::Text(value) => Some(value),
                        Cell::Missing => None,
                        _ => {
                            unreachable!("a text-verified column reads only text or missing cells")
                        }
                    },
                    None => None,
                };
                if let Some(name) = qnam_value {
                    if !names.contains(name) {
                        // The `names` slot plus the `max_qval` entry.
                        permit.grow(size_of::<&str>() * 3 + size_of::<usize>() + 128)?;
                        names.insert(name);
                    }
                    if let Some(value) = qval_value {
                        let entry = max_qval.entry(name).or_insert(0);
                        *entry = (*entry).max(value.len());
                    }
                }
                let (Some(study_value), Some(subject_value), Some(name)) =
                    (text_cell(study, row)?, text_cell(subject, row)?, qnam_value)
                else {
                    continue;
                };
                let idvar_value = match idvar {
                    Some(column) => text_cell(column, row)?,
                    None => None,
                };
                let idvarval_value = match idvarval {
                    Some(column) => text_cell(column, row)?,
                    None => None,
                };
                // Both empty links subject-level; exactly one empty
                // never links.
                let dynamic = match (idvar_value, idvarval_value) {
                    (Some(name), Some(expected)) => Some((
                        *dynamic_columns
                            .get(name)
                            .expect("every collected IDVAR resolved above"),
                        expected,
                    )),
                    (None, None) => None,
                    _ => continue,
                };
                permit.grow(
                    size_of::<SuppKey<'a>>()
                        + size_of::<Vec<Qualifier>>()
                        + size_of::<Qualifier<'a>>()
                        + 64,
                )?;
                by_key
                    .entry((study_value, subject_value, name))
                    .or_default()
                    .push(Qualifier {
                        qval: qval_value,
                        dynamic,
                    });
            }
        }
        // The drained Vec's slots plus the sort's scratch space.
        permit.grow(table_checks::checked_mul(
            by_key.len(),
            size_of::<(SuppKey<'a>, Vec<Qualifier<'a>>)>() * 2,
        )?)?;
        let mut index: Vec<(SuppKey<'a>, Vec<Qualifier<'a>>)> = Vec::with_capacity(by_key.len());
        index.extend(by_key);
        index.sort_unstable_by(|left, right| left.0.cmp(&right.0));
        Ok(Self {
            index,
            names,
            max_qval,
            parent_study,
            parent_subject,
            parent_domain_col,
            parent_domain: parent_domain.to_string(),
            _permit: permit,
        })
    }

    /// Whether `name` is a qualifier the supplemental rows declare.
    pub(crate) fn contains(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    /// Qualifiers declared for this pivot's parent domain.
    pub(crate) fn names(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.names.iter().copied()
    }

    /// The projection's per-row payload bound for `name`.
    fn max_qval_len(&self, name: &str) -> usize {
        self.max_qval.get(name).copied().unwrap_or(0)
    }

    /// The linked `QVAL` for `name` on parent `row` — `None` when no
    /// qualifier row's keys link, an `Ambiguous` error when linked
    /// rows carry differing values.
    pub(super) fn values(
        &self,
        parent: &RecordBatch,
        row: usize,
        name: &str,
    ) -> Result<Option<&'a str>, SuppValueError> {
        let study = cell_text(&**parent.column(self.parent_study), row)?;
        let subject = cell_text(&**parent.column(self.parent_subject), row)?;
        let (Some(study), Some(subject)) = (study, subject) else {
            return Ok(None);
        };
        if let Some(index) = self.parent_domain_col {
            if let Some(domain) = cell_text(&**parent.column(index), row)? {
                if domain != self.parent_domain {
                    return Ok(None);
                }
            }
        }
        let key = (study.as_ref(), subject.as_ref(), name);
        let candidates = match self.index.binary_search_by(|(candidate, _)| {
            // Narrow the stored `'a` borrows to the query lifetime —
            // `Borrow` on tuples does not unify across lifetimes.
            let candidate: (&str, &str, &str) = *candidate;
            candidate.cmp(&key)
        }) {
            Ok(index) => &self.index[index].1,
            Err(_) => return Ok(None),
        };
        let mut result = None;
        for qualifier in candidates {
            let links = match &qualifier.dynamic {
                None => true,
                Some((column, expected)) => cell_text(&**parent.column(*column), row)?
                    .is_some_and(|value| linking_text_equal(&value, expected)),
            };
            if !links {
                continue;
            }
            match result {
                None => result = Some(qualifier.qval),
                Some(seen) if seen == qualifier.qval => {}
                Some(_) => return Err(SuppValueError::Ambiguous),
            }
        }
        Ok(result.unwrap_or(None))
    }

    /// Projects `name` as one nullable `Utf8` column aligned to
    /// `parent`'s rows — each cell the linked `QVAL` text, null when
    /// no qualifier row links or the qualifier carries no value. The
    /// reservation covers the offset/payload/validity buffers sized
    /// by the declared `QVAL` bound and is returned for the caller
    /// to hold while the column lives.
    pub(crate) fn project_column(
        &self,
        parent: &RecordBatch,
        name: &str,
        budget: &Budget,
    ) -> Result<(ArrayRef, WorkingPermit), SuppValueError> {
        let rows = parent.num_rows();
        let payload = table_checks::checked_mul(rows, self.max_qval_len(name))?;
        let permit = budget.reserve_working(utf8_bytes(rows, payload)?)?;
        let mut builder = StringBuilder::with_capacity(rows, payload);
        for row in 0..rows {
            builder.append_option(self.values(parent, row, name)?);
        }
        Ok((Arc::new(builder.finish()), permit))
    }
}

/// One projected Utf8 column's buffer requirement: `rows + 1`
/// `i32` offsets, `payload` content bytes, and the validity bitmap.
fn utf8_bytes(rows: usize, payload: usize) -> Result<usize, EvaluationError> {
    rows.checked_add(1)
        .and_then(|bytes| bytes.checked_mul(size_of::<i32>()))
        .and_then(|bytes| bytes.checked_add(payload))
        .and_then(|bytes| bytes.checked_add(rows.div_ceil(8)))
        .ok_or_else(table_checks::capacity)
}
