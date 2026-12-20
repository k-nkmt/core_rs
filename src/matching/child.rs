//! `Child: true` `Match Datasets` evaluation — not a join: the
//! target itself is the child dataset carrying `RDOMAIN`/`IDVAR`/
//! `IDVARVAL`, and the check asks whether each populated
//! `IDVARVAL` equals a cell of the column `IDVAR` names in a
//! same-study/subject row of the first declared `RDOMAIN` parent.
//! A missing referenced column, an undeclared `RDOMAIN`, or a blank
//! reference never fails; a known column with no equal parent cell —
//! including no parent row at all — fills the virtual Boolean
//! mismatch column the check reads. Findings report only the child
//! row's own coordinates; unrelated specs never add rows.

use std::collections::{HashMap, HashSet};
use std::mem::size_of;

use arrow_array::{Array, RecordBatch};
use arrow_schema::DataType;

use crate::check::engine::TableMetadata;
use crate::core::budget::WorkingPermit;
use crate::core::dataset::{DatasetEntry, DatasetKind};
use crate::core::error::EvaluationError;

use super::cells::{cell_text, resolve_dynamic, text_cell};

/// Virtual Boolean column a Child match emits for an `IDVARVAL` mismatch.
pub(crate) const CHILD_MISMATCH_COLUMN: &str = "__child_idvar_mismatch";

/// How one `IDVAR` value resolved against a parent's schema.
pub(crate) enum IdvarResolution {
    /// The parent's column index.
    Column(usize),
    /// No such column — the referenced-column-absent rows never
    /// compare, so they can never mismatch.
    Unknown,
    /// Case-insensitive ambiguity — the diagnostic applies.
    Ambiguous,
}

/// One parent dataset bound for comparison: its `(STUDYID,
/// USUBJID)` row index and the `IDVAR` values resolved against its
/// schema once.
pub(crate) struct Parent<'a> {
    /// `(study, subject)` → `(batch ordinal, row)` pairs in
    /// physical order across the parent's batches.
    index: HashMap<(&'a str, &'a str), Vec<(usize, usize)>>,
    /// `IDVAR` value → the resolution outcome for this parent.
    idvars: HashMap<String, IdvarResolution>,
    /// The loaded parent batches the row index points into.
    batches: &'a [RecordBatch],
}

/// Accounting convention: per map entry this covers the borrowed
/// key, the `Vec`/record slots, and hash-table control bytes — an
/// upper bound, since skipped rows still counted.
pub(crate) const INDEX_ENTRY_OVERHEAD: usize = 96;

/// Whether the target's declared attributes make `spec` its child
/// shape: `SUPP--` applies to a declared `Supplemental` kind, `CO`
/// and `RELREC` to the matching declared `domain`.
pub(crate) fn spec_applies(name: &str, target: DatasetEntry<'_>) -> Option<bool> {
    match name {
        "SUPP--" => target.kind().map(|kind| kind == DatasetKind::Supplemental),
        _ => target
            .domain()
            .filter(|domain| !domain.is_empty())
            .map(|domain| domain == name),
    }
}

/// Whether `entry` may be an `RDOMAIN` parent: a submitted dataset
/// whose declared domain matches, excluding the target itself and
/// the known derived kinds — supplemental and associated-persons
/// datasets are never parents; regular and split datasets are.
pub(crate) fn parent_candidate(entry: DatasetEntry<'_>, rdomain: &str, target_id: &str) -> bool {
    entry.id() != target_id
        && entry.domain() == Some(rdomain)
        && !matches!(
            entry.kind(),
            Some(DatasetKind::Supplemental)
                | Some(DatasetKind::AssociatedPersons)
                | Some(DatasetKind::AssociatedPersonsSplit)
        )
}

/// One parent column reference — `UnknownColumn` when absent.
fn column_ref(meta: &TableMetadata, name: &str) -> Result<usize, EvaluationError> {
    meta.name_to_index
        .get(name)
        .copied()
        .ok_or_else(|| EvaluationError::UnknownColumn {
            name: name.to_string(),
        })
}

/// The referenced `(RDOMAIN, IDVAR)` pairs across the child table:
/// only rows carrying a full `RDOMAIN`/`IDVAR`/`IDVARVAL` reference
/// compare, so only those pairs bind a parent — blank-reference
/// rows need none. `rdomains` lists each referenced domain in
/// first-appearance order. The pairs are owned — the parent loads
/// take `cache` mutably after the target's scan borrow ends.
pub(crate) fn needed_references(
    left: &[RecordBatch],
    rdomain_col: usize,
    idvar_col: usize,
    idvarval_col: usize,
    permit: &mut WorkingPermit,
) -> Result<(Vec<String>, HashSet<(String, String)>), EvaluationError> {
    let mut rdomains: Vec<String> = Vec::new();
    let mut rdomain_seen: HashSet<String> = HashSet::new();
    let mut idvar_pairs: HashSet<(String, String)> = HashSet::new();
    for batch in left {
        let rdomain = &**batch.column(rdomain_col);
        let idvar = &**batch.column(idvar_col);
        let idvarval = &**batch.column(idvarval_col);
        for row in 0..batch.num_rows() {
            let (Some(rdomain), Some(idvar), Some(_)) = (
                text_cell(rdomain, row)?,
                text_cell(idvar, row)?,
                text_cell(idvarval, row)?,
            ) else {
                continue;
            };
            if !rdomain_seen.contains(rdomain) {
                permit.grow(size_of::<String>() * 3 + rdomain.len() + INDEX_ENTRY_OVERHEAD)?;
                rdomain_seen.insert(rdomain.to_string());
                rdomains.push(rdomain.to_string());
            }
            if !idvar_pairs.contains(&(rdomain.to_string(), idvar.to_string())) {
                permit.grow(
                    size_of::<(String, String)>() * 3
                        + rdomain.len()
                        + idvar.len()
                        + INDEX_ENTRY_OVERHEAD,
                )?;
                idvar_pairs.insert((rdomain.to_string(), idvar.to_string()));
            }
        }
    }
    Ok((rdomains, idvar_pairs))
}

/// Binds one parent table: the required text `STUDYID`/`USUBJID`
/// key columns, the `(study, subject)` row index in physical order,
/// and each `IDVAR` value this domain's child rows use resolved
/// once against the parent schema — a missing name is `Unknown`,
/// a case-insensitive ambiguity `Ambiguous`.
pub(crate) fn bind_parent<'a>(
    batches: &'a [RecordBatch],
    meta: &TableMetadata,
    idvars_needed: &HashSet<&str>,
    permit: &mut WorkingPermit,
) -> Result<Parent<'a>, EvaluationError> {
    let study = column_ref(meta, "STUDYID")?;
    let subject = column_ref(meta, "USUBJID")?;
    for index in [study, subject] {
        let data_type = &meta.field_types[index];
        if !matches!(data_type, DataType::Utf8 | DataType::LargeUtf8) {
            return Err(EvaluationError::UnsupportedType {
                data_type: data_type.clone(),
            });
        }
    }
    let mut index: HashMap<(&'a str, &'a str), Vec<(usize, usize)>> = HashMap::new();
    for (batch_ordinal, batch) in batches.iter().enumerate() {
        let study = &**batch.column(study);
        let subject = &**batch.column(subject);
        for row in 0..batch.num_rows() {
            let (Some(study), Some(subject)) = (text_cell(study, row)?, text_cell(subject, row)?)
            else {
                continue;
            };
            permit.grow(
                size_of::<(&'a str, &'a str)>() * 3
                    + size_of::<Vec<(usize, usize)>>()
                    + size_of::<(usize, usize)>()
                    + INDEX_ENTRY_OVERHEAD,
            )?;
            index
                .entry((study, subject))
                .or_default()
                .push((batch_ordinal, row));
        }
    }
    let mut idvars: HashMap<String, IdvarResolution> = HashMap::new();
    for &idvar in idvars_needed {
        permit.grow(
            size_of::<String>() * 3
                + idvar.len()
                + size_of::<IdvarResolution>()
                + INDEX_ENTRY_OVERHEAD,
        )?;
        idvars.insert(
            idvar.to_string(),
            match resolve_dynamic(meta, idvar) {
                Ok(index) => IdvarResolution::Column(index),
                Err(EvaluationError::AmbiguousColumn { .. }) => IdvarResolution::Ambiguous,
                Err(_) => IdvarResolution::Unknown,
            },
        );
    }
    Ok(Parent {
        index,
        idvars,
        batches,
    })
}

/// Whether one child row's reference mismatches: a fully populated
/// `RDOMAIN`/`IDVAR`/`IDVARVAL` with a declared parent and a known
/// referenced column compares against every same-study/subject
/// parent cell — no equal cell, including no parent rows at all, is
/// a mismatch. Anything else never compares.
pub(crate) fn child_mismatch(
    columns: (&dyn Array, &dyn Array, &dyn Array, &dyn Array, &dyn Array),
    row: usize,
    parents: &[Parent<'_>],
    parent_slots: &HashMap<String, usize>,
) -> Result<bool, EvaluationError> {
    let (rdomain, idvar, idvarval, study, subject) = columns;
    let (Some(rdomain), Some(idvar), Some(idvarval)) = (
        text_cell(rdomain, row)?,
        text_cell(idvar, row)?,
        text_cell(idvarval, row)?,
    ) else {
        return Ok(false);
    };
    let Some(&slot) = parent_slots.get(rdomain) else {
        return Ok(false);
    };
    let parent = &parents[slot];
    let column = match parent.idvars.get(idvar) {
        Some(IdvarResolution::Column(column)) => *column,
        Some(IdvarResolution::Ambiguous) => {
            return Err(EvaluationError::AmbiguousColumn {
                name: idvar.to_string(),
            });
        }
        Some(IdvarResolution::Unknown) | None => return Ok(false),
    };
    let linked = match (text_cell(study, row)?, text_cell(subject, row)?) {
        (Some(study), Some(subject)) => parent.index.get(&(study, subject)),
        _ => None,
    };
    let Some(candidates) = linked else {
        // A known referenced column with no same-subject parent
        // row is a dangling reference — the value matches nothing.
        return Ok(true);
    };
    for &(batch_ordinal, parent_row) in candidates {
        if cell_text(&**parent.batches[batch_ordinal].column(column), parent_row)?.as_deref()
            == Some(idvarval)
        {
            return Ok(false);
        }
    }
    Ok(true)
}
