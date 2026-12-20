//! `RELREC` + `Wildcard` match — relationship-table pairing, not a key join.
//!
//! Subject-level rows pair on (STUDYID, USUBJID, RELID); dataset-level
//! declarations pair on (STUDYID, RELID) within the same subject. Each
//! side's `IDVAR`/`IDVARVAL` selector gates the link; half-empty selectors
//! never link. Emitted pairs are distinct origins in left-then-right order.

use std::collections::{HashMap, HashSet};
use std::mem::size_of;

use arrow_array::{Array, RecordBatch};
use arrow_schema::DataType;

use crate::check::comparison::linking_text_equal;
use crate::check::engine::TableMetadata;
use crate::check::table_checks;
use crate::core::budget::{Budget, WorkingPermit};
use crate::core::error::EvaluationError;
use crate::core::origin::RowOrigin;
use crate::matching::{MatchedRow, MatchedRows};

use super::cells::{cell_text, readable, resolve_dynamic, text_cell};

/// A relation row's record selector bound against its side's schema:
/// the resolved column and the required cell text. `(None, None)` is
/// the subject-level link; `(Some, None)` links only through the
/// record-cell comparison with the opposite side's `(Some, None)`.
struct Link<'a> {
    /// Physical row number across all `RELREC` batches. A relation row
    /// whose domain equals both the left and right domains must not pair
    /// with itself.
    rel_row: usize,
    column: Option<usize>,
    value: Option<&'a str>,
}

/// One right-side table a `RELREC` match pairs against: `domain`
/// names the `RDOMAIN` value its relation rows carry, `meta`/`batches`
/// its schema and data. Dynamic `**`/`__` wildcards supply one
/// counterpart per domain [`relrec_counterpart_domains`] extracted;
/// an explicit `Wildcard` supplies exactly one.
pub(crate) struct RelrecCounterpart<'a> {
    pub(crate) domain: &'a str,
    pub(crate) meta: &'a TableMetadata,
    pub(crate) batches: &'a [RecordBatch],
}

/// One emitted pair of a multi-counterpart match: the pair and the
/// index of the right side (in `bind_many`'s declaration order) its
/// right origin belongs to — `MatchedRow.right` alone cannot tell
/// the tables apart.
pub(crate) struct RelrecMatchedRows {
    /// Distinct `(side, pair)` emissions in left order then side
    /// declaration order then physical right order.
    pub(crate) pairs: Vec<(usize, MatchedRow)>,
    _permit: WorkingPermit,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum RelationScope<'a> {
    Subject(&'a str),
    Dataset,
}

/// The bound `RELREC` pairing: relation rows split by `RDOMAIN` and
/// relation scope, every side's concrete right-table rows indexed by
/// `(STUDYID, USUBJID)`, and every dynamic `IDVAR` column resolved once
/// against its own side's schema.
pub(crate) struct RelrecLinks<'a> {
    /// `(STUDYID, relation scope)` → `(RELID, left selector)` for
    /// relation rows whose `RDOMAIN` is the left (target) domain, in row
    /// order. The scope is a populated subject or a dataset declaration.
    left_relations: HashMap<(&'a str, RelationScope<'a>), Vec<(&'a str, Link<'a>)>>,
    /// `(STUDYID, relation scope, RELID)` → `(side, right selector)` for
    /// relation rows whose `RDOMAIN` is a right domain, in row order.
    /// Subject-level and dataset-declaration scopes never mix.
    right_relations: HashMap<(&'a str, RelationScope<'a>, &'a str), Vec<(usize, Link<'a>)>>,
    /// Per side, concrete `(STUDYID, USUBJID)` → right-table rows, in
    /// physical order across all its batches.
    right_rows: Vec<HashMap<(&'a str, &'a str), Vec<RowOrigin>>>,
    /// The right batches dynamic selector cells read, per side.
    right: Vec<&'a [RecordBatch]>,
    /// Left `STUDYID`/`USUBJID` column indices.
    left_study: usize,
    left_subject: usize,
    /// The working reservation covering every map entry and row
    /// record; declared last so the data it covers drops first.
    _permit: WorkingPermit,
}

/// Accounting convention: per map entry this covers the borrowed key,
/// the `Vec`/record slots, and hash-table control bytes — an upper
/// bound, since rows skipped for missing keys still counted.
const INDEX_ENTRY_OVERHEAD: usize = 96;

/// Whether one side's record cell satisfies a populated
/// `IDVAR`/`IDVARVAL` selector: the cell reads as text and links
/// numerically or exactly.
fn populated_cell_equal(
    column: &dyn Array,
    row: usize,
    expected: &str,
) -> Result<bool, EvaluationError> {
    Ok(cell_text(column, row)?.is_some_and(|value| linking_text_equal(&value, expected)))
}

/// Whether one `(left relation, right relation)` edge links the
/// `(left, right)` record pair: subject-level on both empty
/// selectors, the populated selector's cell equality on one
/// subject-level side, both populated selectors' equality, the
/// named-record-cell comparison when both name columns but give no
/// values — and never on any other half-empty shape.
fn edge_links(
    left_batch: &RecordBatch,
    left_row: usize,
    right_batch: &RecordBatch,
    right_row: usize,
    left: &Link<'_>,
    right: &Link<'_>,
) -> Result<bool, EvaluationError> {
    match (left.column, left.value, right.column, right.value) {
        (None, None, None, None) => Ok(true),
        (Some(column), Some(expected), None, None) => {
            populated_cell_equal(&**left_batch.column(column), left_row, expected)
        }
        (None, None, Some(column), Some(expected)) => {
            populated_cell_equal(&**right_batch.column(column), right_row, expected)
        }
        (Some(left_col), Some(left_val), Some(right_col), Some(right_val)) => Ok(
            populated_cell_equal(&**left_batch.column(left_col), left_row, left_val)?
                && populated_cell_equal(&**right_batch.column(right_col), right_row, right_val)?,
        ),
        (Some(left_col), None, Some(right_col), None) => {
            match (
                cell_text(&**left_batch.column(left_col), left_row)?,
                cell_text(&**right_batch.column(right_col), right_row)?,
            ) {
                (Some(left), Some(right)) => Ok(linking_text_equal(&left, &right)),
                _ => Ok(false),
            }
        }
        _ => Ok(false),
    }
}

/// Resolves the six mandatory `RELREC` columns and preflights them
/// as text — shared by [`relrec_counterpart_domains`] and
/// [`RelrecLinks::bind_many`] so both reads see the same typed
/// columns even on zero-row inputs.
fn rel_columns(meta: &TableMetadata) -> Result<[usize; 6], EvaluationError> {
    let column = |name: &str| {
        meta.name_to_index
            .get(name)
            .copied()
            .ok_or_else(|| EvaluationError::UnknownColumn {
                name: name.to_string(),
            })
    };
    let columns = [
        column("STUDYID")?,
        column("USUBJID")?,
        column("RELID")?,
        column("RDOMAIN")?,
        column("IDVAR")?,
        column("IDVARVAL")?,
    ];
    for &index in &columns {
        let data_type = &meta.field_types[index];
        if !matches!(data_type, DataType::Utf8 | DataType::LargeUtf8) {
            return Err(EvaluationError::UnsupportedType {
                data_type: data_type.clone(),
            });
        }
    }
    Ok(columns)
}

fn reltype_column(meta: &TableMetadata) -> Option<usize> {
    meta.name_to_index.get("RELTYPE").copied().filter(|&index| {
        matches!(
            meta.field_types[index],
            DataType::Utf8 | DataType::LargeUtf8
        )
    })
}

fn relation_scope<'a>(
    batch: &'a RecordBatch,
    row: usize,
    subject: usize,
    reltype: Option<usize>,
    idvar: usize,
    idvarval: usize,
) -> Result<Option<RelationScope<'a>>, EvaluationError> {
    if let Some(subject) = text_cell(batch.column(subject).as_ref(), row)? {
        return Ok(Some(RelationScope::Subject(subject)));
    }
    let selector = text_cell(batch.column(idvar).as_ref(), row)?.is_some();
    let exact_value = text_cell(batch.column(idvarval).as_ref(), row)?.is_some();
    let reltype_text = match reltype {
        Some(reltype) => text_cell(batch.column(reltype).as_ref(), row)?,
        None => None,
    };
    let declared_group = matches!(reltype_text, Some("ONE" | "MANY")) && !exact_value;
    if selector && (exact_value || declared_group) {
        Ok(Some(RelationScope::Dataset))
    } else {
        Ok(None)
    }
}

/// The distinct `RDOMAIN` values on relation rows sharing a relation key
/// with a `left_domain` row — `(STUDYID, USUBJID, RELID)` for subject-level
/// rows or `(STUDYID, RELID)` for dataset declarations — the counterpart
/// domains a dynamic `**`/`__` wildcard must supply, in
/// first-seen order. Rows missing a relation key or naming the left
/// domain itself never contribute a candidate, so unrelated rows'
/// `RDOMAIN`s do not pick a counterpart. The six `RELREC` columns
/// preflight as text exactly like [`RelrecLinks::bind_many`].
pub(crate) fn relrec_counterpart_domains<'a>(
    rel: &'a [RecordBatch],
    rel_meta: &TableMetadata,
    left_domain: &str,
) -> Result<Vec<&'a str>, EvaluationError> {
    let [
        study_col,
        subject_col,
        relid_col,
        rdomain_col,
        idvar_col,
        idvarval_col,
    ] = rel_columns(rel_meta)?;
    let reltype = reltype_column(rel_meta);
    // First pass collects the relations a left-domain row
    // participates in; second pass collects every other domain on
    // those relations, regardless of row order.
    let mut left_keys: std::collections::HashSet<(&'a str, RelationScope<'a>, &'a str)> =
        std::collections::HashSet::new();
    for batch in rel {
        let study = &**batch.column(study_col);
        let relid = &**batch.column(relid_col);
        let rdomain = &**batch.column(rdomain_col);
        for row in 0..batch.num_rows() {
            let (Some(study), Some(scope), Some(relid)) = (
                text_cell(study, row)?,
                relation_scope(batch, row, subject_col, reltype, idvar_col, idvarval_col)?,
                text_cell(relid, row)?,
            ) else {
                continue;
            };
            if text_cell(rdomain, row)? == Some(left_domain) {
                left_keys.insert((study, scope, relid));
            }
        }
    }
    let mut domains = Vec::new();
    for batch in rel {
        let study = &**batch.column(study_col);
        let relid = &**batch.column(relid_col);
        let rdomain = &**batch.column(rdomain_col);
        for row in 0..batch.num_rows() {
            let (Some(study), Some(scope), Some(relid), Some(domain)) = (
                text_cell(study, row)?,
                relation_scope(batch, row, subject_col, reltype, idvar_col, idvarval_col)?,
                text_cell(relid, row)?,
                text_cell(rdomain, row)?,
            ) else {
                continue;
            };
            if domain != left_domain
                && left_keys.contains(&(study, scope, relid))
                && !domains.contains(&domain)
            {
                domains.push(domain);
            }
        }
    }
    Ok(domains)
}

/// Whether `RELREC` contains at least one relation key shared by the
/// left and right domains through distinct physical rows. This is the
/// metadata-only existence fact needed when an explicit wildcard
/// dataset is absent from the submission inventory; it performs no
/// `IDVAR` resolution and never inspects either data table.
pub(crate) fn has_relrec_relation(
    rel: &[RecordBatch],
    rel_meta: &TableMetadata,
    left_domain: &str,
    right_domain: &str,
) -> Result<bool, EvaluationError> {
    let [
        study_col,
        subject_col,
        relid_col,
        rdomain_col,
        idvar_col,
        idvarval_col,
    ] = rel_columns(rel_meta)?;
    let reltype = reltype_column(rel_meta);

    #[derive(Default)]
    struct RelationRows {
        left_count: usize,
        first_left_row: usize,
        right_count: usize,
        first_right_row: usize,
    }

    let mut rows_by_key = HashMap::new();
    let mut rel_row = 0usize;
    for batch in rel {
        let study = &**batch.column(study_col);
        let relid = &**batch.column(relid_col);
        let rdomain = &**batch.column(rdomain_col);
        for row in 0..batch.num_rows() {
            let current_row = rel_row;
            rel_row = table_checks::checked_add(rel_row, 1)?;
            let (Some(study), Some(scope), Some(relid), Some(domain)) = (
                text_cell(study, row)?,
                relation_scope(batch, row, subject_col, reltype, idvar_col, idvarval_col)?,
                text_cell(relid, row)?,
                text_cell(rdomain, row)?,
            ) else {
                continue;
            };
            let is_left = domain == left_domain;
            let is_right = domain == right_domain;
            if !is_left && !is_right {
                continue;
            }
            let rows: &mut RelationRows = rows_by_key.entry((study, scope, relid)).or_default();
            if is_left {
                rows.left_count = table_checks::checked_add(rows.left_count, 1)?;
                if rows.left_count == 1 {
                    rows.first_left_row = current_row;
                }
            }
            if is_right {
                rows.right_count = table_checks::checked_add(rows.right_count, 1)?;
                if rows.right_count == 1 {
                    rows.first_right_row = current_row;
                }
            }
        }
    }
    Ok(rows_by_key.values().any(|rows| {
        rows.left_count > 0
            && rows.right_count > 0
            && (rows.left_count > 1
                || rows.right_count > 1
                || rows.first_left_row != rows.first_right_row)
    }))
}

impl<'a> RelrecLinks<'a> {
    /// Binds a single right side — the explicit `Wildcard: <domain>`
    /// form. Equivalent to [`RelrecLinks::bind_many`] with one
    /// counterpart.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn bind(
        left: &TableMetadata,
        right: &'a TableMetadata,
        rel: &'a [RecordBatch],
        rel_meta: &TableMetadata,
        right_batches: &'a [RecordBatch],
        left_domain: &'a str,
        right_domain: &'a str,
        budget: &Budget,
    ) -> Result<Self, EvaluationError> {
        Self::bind_many(
            left,
            rel,
            rel_meta,
            left_domain,
            &[RelrecCounterpart {
                domain: right_domain,
                meta: right,
                batches: right_batches,
            }],
            budget,
        )
    }

    /// Binds the `RELREC` batches against the left schema and every
    /// right side: the mandatory `STUDYID`/`USUBJID`/`RELID`/`RDOMAIN`/
    /// `IDVAR`/`IDVARVAL` columns and the sides' `STUDYID`/`USUBJID`
    /// preflight as text even with zero rows, every `IDVAR` on a
    /// relevant relation row resolves once to a readable column on
    /// its own side — an unresolvable name is
    /// [`EvaluationError::UnknownColumn`], never a silent broad join
    /// — and the index builds in a second pass.
    pub(crate) fn bind_many(
        left: &TableMetadata,
        rel: &'a [RecordBatch],
        rel_meta: &TableMetadata,
        left_domain: &str,
        sides: &[RelrecCounterpart<'a>],
        budget: &Budget,
    ) -> Result<Self, EvaluationError> {
        let column = |meta: &TableMetadata, name: &str| {
            meta.name_to_index
                .get(name)
                .copied()
                .ok_or_else(|| EvaluationError::UnknownColumn {
                    name: name.to_string(),
                })
        };
        let [
            rel_study,
            rel_subject,
            rel_relid,
            rel_rdomain,
            rel_idvar,
            rel_idvarval,
        ] = rel_columns(rel_meta)?;
        let reltype = reltype_column(rel_meta);
        let left_study = column(left, "STUDYID")?;
        let left_subject = column(left, "USUBJID")?;
        let mut right_keys = Vec::with_capacity(sides.len());
        for side in sides {
            right_keys.push((column(side.meta, "STUDYID")?, column(side.meta, "USUBJID")?));
        }
        for (meta, index) in [(left, left_study), (left, left_subject)]
            .into_iter()
            .chain(
                sides
                    .iter()
                    .zip(&right_keys)
                    .flat_map(|(side, &(study, subject))| {
                        [(side.meta, study), (side.meta, subject)]
                    }),
            )
        {
            let data_type = &meta.field_types[index];
            if !matches!(data_type, DataType::Utf8 | DataType::LargeUtf8) {
                return Err(EvaluationError::UnsupportedType {
                    data_type: data_type.clone(),
                });
            }
        }

        let mut permit = budget.reserve_working(0)?;

        type RelationKey<'a> = (&'a str, RelationScope<'a>, &'a str);

        // A relation key is active only when a left-domain row and a
        // right-side-domain row participate as distinct physical RELREC
        // rows. Rows without a relation scope never activate a key, and
        // unrelated RELIDs do not resolve their IDVAR columns. Counts
        // and first rows decide distinctness without a quadratic pair
        // scan: rows are unique within each side's list, so two rows on
        // either side always yield a distinct pair.
        #[derive(Default)]
        struct RelationRows {
            left_count: usize,
            first_left_row: usize,
            right_count: usize,
            first_right_row: usize,
        }
        let mut relation_rows: HashMap<RelationKey<'a>, RelationRows> = HashMap::new();
        let mut rel_row = 0usize;
        for batch in rel {
            let study = &**batch.column(rel_study);
            let relid = &**batch.column(rel_relid);
            let rdomain = &**batch.column(rel_rdomain);
            for row in 0..batch.num_rows() {
                let current_row = rel_row;
                rel_row = table_checks::checked_add(rel_row, 1)?;
                let (Some(study), Some(scope), Some(relid), Some(domain)) = (
                    text_cell(study, row)?,
                    relation_scope(batch, row, rel_subject, reltype, rel_idvar, rel_idvarval)?,
                    text_cell(relid, row)?,
                    text_cell(rdomain, row)?,
                ) else {
                    continue;
                };
                let is_left = domain == left_domain;
                let is_right = sides.iter().any(|side| side.domain == domain);
                if !is_left && !is_right {
                    continue;
                }
                let key = (study, scope, relid);
                if !relation_rows.contains_key(&key) {
                    permit.grow(
                        size_of::<RelationKey<'a>>()
                            + size_of::<RelationRows>()
                            + INDEX_ENTRY_OVERHEAD,
                    )?;
                    relation_rows.insert(key, RelationRows::default());
                }
                let rows = relation_rows
                    .get_mut(&key)
                    .expect("a relation key inserted above is present");
                if is_left {
                    rows.left_count = table_checks::checked_add(rows.left_count, 1)?;
                    if rows.left_count == 1 {
                        rows.first_left_row = current_row;
                    }
                }
                if is_right {
                    rows.right_count = table_checks::checked_add(rows.right_count, 1)?;
                    if rows.right_count == 1 {
                        rows.first_right_row = current_row;
                    }
                }
            }
        }
        let mut active_keys: HashSet<RelationKey<'a>> = HashSet::new();
        for (&key, rows) in &relation_rows {
            let active = rows.left_count > 0
                && rows.right_count > 0
                && (rows.left_count > 1
                    || rows.right_count > 1
                    || rows.first_left_row != rows.first_right_row);
            if active {
                permit.grow(size_of::<RelationKey<'a>>() + INDEX_ENTRY_OVERHEAD)?;
                active_keys.insert(key);
            }
        }

        // Distinct `IDVAR` values resolve once per side: a row whose
        // `RDOMAIN` is the left domain names a left column, a side's
        // domain names a column on that side; either is an error when
        // the name resolves to nothing readable. Only active relation
        // keys resolve, so unrelated RELIDs cannot stop evaluation.
        let mut left_columns: HashMap<&'a str, usize> = HashMap::new();
        let mut right_columns: Vec<HashMap<&'a str, usize>> = vec![HashMap::new(); sides.len()];
        let mut rel_row = 0usize;
        for batch in rel {
            let study = &**batch.column(rel_study);
            let relid = &**batch.column(rel_relid);
            let rdomain = &**batch.column(rel_rdomain);
            let idvar = &**batch.column(rel_idvar);
            for row in 0..batch.num_rows() {
                rel_row = table_checks::checked_add(rel_row, 1)?;
                let (Some(name), Some(domain), Some(study), Some(scope), Some(relid)) = (
                    text_cell(idvar, row)?,
                    text_cell(rdomain, row)?,
                    text_cell(study, row)?,
                    relation_scope(batch, row, rel_subject, reltype, rel_idvar, rel_idvarval)?,
                    text_cell(relid, row)?,
                ) else {
                    continue;
                };
                if !active_keys.contains(&(study, scope, relid)) {
                    continue;
                }
                if domain == left_domain && !left_columns.contains_key(name) {
                    let index = resolve_dynamic(left, name)?;
                    if !readable(&left.field_types[index]) {
                        return Err(EvaluationError::UnsupportedType {
                            data_type: left.field_types[index].clone(),
                        });
                    }
                    permit
                        .grow(size_of::<&str>() * 3 + size_of::<usize>() + INDEX_ENTRY_OVERHEAD)?;
                    left_columns.insert(name, index);
                }
                for (side, resolved) in sides.iter().zip(right_columns.iter_mut()) {
                    if domain != side.domain || resolved.contains_key(name) {
                        continue;
                    }
                    let index = resolve_dynamic(side.meta, name)?;
                    if !readable(&side.meta.field_types[index]) {
                        return Err(EvaluationError::UnsupportedType {
                            data_type: side.meta.field_types[index].clone(),
                        });
                    }
                    // The resolved map entry and its slot.
                    permit
                        .grow(size_of::<&str>() * 3 + size_of::<usize>() + INDEX_ENTRY_OVERHEAD)?;
                    resolved.insert(name, index);
                }
            }
        }

        // One pass splits the relation rows by `RDOMAIN`; rows
        // missing a pair key or naming an unrelated domain never
        // participate. A row whose `RDOMAIN` matches the left domain
        // and a side domain feeds both.
        let mut left_relations: HashMap<(&'a str, RelationScope<'a>), Vec<(&'a str, Link<'a>)>> =
            HashMap::new();
        let mut right_relations: HashMap<
            (&'a str, RelationScope<'a>, &'a str),
            Vec<(usize, Link<'a>)>,
        > = HashMap::new();
        let mut rel_row = 0usize;
        for batch in rel {
            let study = &**batch.column(rel_study);
            let relid = &**batch.column(rel_relid);
            let rdomain = &**batch.column(rel_rdomain);
            let idvar = &**batch.column(rel_idvar);
            let idvarval = &**batch.column(rel_idvarval);
            for row in 0..batch.num_rows() {
                let current_row = rel_row;
                rel_row = table_checks::checked_add(rel_row, 1)?;
                let (Some(study), Some(scope), Some(relid)) = (
                    text_cell(study, row)?,
                    relation_scope(batch, row, rel_subject, reltype, rel_idvar, rel_idvarval)?,
                    text_cell(relid, row)?,
                ) else {
                    continue;
                };
                if !active_keys.contains(&(study, scope, relid)) {
                    continue;
                }
                let domain = text_cell(rdomain, row)?;
                let idvar = text_cell(idvar, row)?;
                let idvarval = text_cell(idvarval, row)?;
                let link = |resolved: &HashMap<&'a str, usize>| Link {
                    rel_row: current_row,
                    column: idvar.map(|name| {
                        *resolved
                            .get(name)
                            .expect("every relevant IDVAR resolved above")
                    }),
                    value: idvarval,
                };
                if domain == Some(left_domain) {
                    permit.grow(
                        size_of::<(&'a str, RelationScope<'a>)>()
                            + size_of::<Vec<(&'a str, Link<'a>)>>()
                            + size_of::<(&'a str, Link<'a>)>()
                            + INDEX_ENTRY_OVERHEAD,
                    )?;
                    left_relations
                        .entry((study, scope))
                        .or_default()
                        .push((relid, link(&left_columns)));
                }
                for (index, side) in sides.iter().enumerate() {
                    if domain == Some(side.domain) {
                        permit.grow(
                            size_of::<(&'a str, RelationScope<'a>, &'a str)>()
                                + size_of::<Vec<(usize, Link<'a>)>>()
                                + size_of::<(usize, Link<'a>)>()
                                + INDEX_ENTRY_OVERHEAD,
                        )?;
                        right_relations
                            .entry((study, scope, relid))
                            .or_default()
                            .push((index, link(&right_columns[index])));
                    }
                }
            }
        }

        // Each side's right-table rows index by `(STUDYID, USUBJID)`
        // in physical order — the emission order for a left row's
        // candidates.
        let mut right_rows = Vec::with_capacity(sides.len());
        let mut right = Vec::with_capacity(sides.len());
        for (side, &(right_study, right_subject)) in sides.iter().zip(&right_keys) {
            let mut rows: HashMap<(&'a str, &'a str), Vec<RowOrigin>> = HashMap::new();
            let mut global_row = 0usize;
            for (batch_ordinal, batch) in side.batches.iter().enumerate() {
                let study = &**batch.column(right_study);
                let subject = &**batch.column(right_subject);
                for row in 0..batch.num_rows() {
                    if let (Some(study), Some(subject)) =
                        (text_cell(study, row)?, text_cell(subject, row)?)
                    {
                        permit.grow(
                            size_of::<(&'a str, &'a str)>()
                                + size_of::<Vec<RowOrigin>>()
                                + size_of::<RowOrigin>()
                                + INDEX_ENTRY_OVERHEAD,
                        )?;
                        rows.entry((study, subject)).or_default().push(RowOrigin {
                            batch_ordinal,
                            row_in_batch: row,
                            global_row,
                        });
                    }
                    global_row = table_checks::checked_add(global_row, 1)?;
                }
            }
            right_rows.push(rows);
            right.push(side.batches);
        }

        Ok(Self {
            left_relations,
            right_relations,
            right_rows,
            right,
            left_study,
            left_subject,
            _permit: permit,
        })
    }

    /// The distinct `(left, right)` pairs one left batch produces
    /// against the single bound side — the explicit-wildcard form.
    /// Each left row emits once per linked right origin, in physical
    /// right order — no pair repeats on duplicated relation tuples
    /// because a candidate is tested for *any* qualifying edge.
    pub(crate) fn match_batch(
        &self,
        left_batch: &'a RecordBatch,
        batch_ordinal: usize,
        global_base: usize,
        budget: &Budget,
    ) -> Result<MatchedRows, EvaluationError> {
        debug_assert_eq!(self.right.len(), 1, "match_batch binds one side");
        let matched = self.match_batch_many(left_batch, batch_ordinal, global_base, budget)?;
        Ok(MatchedRows::new(
            matched.pairs.into_iter().map(|(_, row)| row).collect(),
            matched._permit,
        ))
    }

    /// The distinct `(side, left, right)` emissions one left batch
    /// produces across every bound side: each left row emits once
    /// per linked right origin, side by side in declaration order,
    /// then in physical right order — no pair repeats on duplicated
    /// relation tuples because a candidate is tested for *any*
    /// qualifying edge.
    pub(crate) fn match_batch_many(
        &self,
        left_batch: &'a RecordBatch,
        batch_ordinal: usize,
        global_base: usize,
        budget: &Budget,
    ) -> Result<RelrecMatchedRows, EvaluationError> {
        let study_col = &**left_batch.column(self.left_study);
        let subject_col = &**left_batch.column(self.left_subject);
        let mut permit = budget.reserve_working(0)?;
        let mut pairs = Vec::new();
        for row in 0..left_batch.num_rows() {
            let (Some(study), Some(subject)) =
                (text_cell(study_col, row)?, text_cell(subject_col, row)?)
            else {
                continue;
            };
            let relations = [RelationScope::Subject(subject), RelationScope::Dataset]
                .map(|scope| (scope, self.left_relations.get(&(study, scope))));
            if relations.iter().all(|(_, links)| links.is_none()) {
                continue;
            }
            for (side, candidates) in self.right_rows.iter().enumerate() {
                let Some(candidates) = candidates.get(&(study, subject)) else {
                    continue;
                };
                for &origin in candidates {
                    let mut linked = false;
                    for (scope, links) in relations {
                        if let Some(links) = links {
                            if self
                                .pair_links(side, left_batch, row, links, study, scope, origin)?
                            {
                                linked = true;
                                break;
                            }
                        }
                    }
                    if linked {
                        permit.grow(size_of::<MatchedRow>())?;
                        pairs.push((
                            side,
                            MatchedRow {
                                left: RowOrigin {
                                    batch_ordinal,
                                    row_in_batch: row,
                                    global_row: table_checks::checked_add(global_base, row)?,
                                },
                                right: Some(origin),
                            },
                        ));
                    }
                }
            }
        }
        Ok(RelrecMatchedRows {
            pairs,
            _permit: permit,
        })
    }

    /// Whether any `(left, right)` relation edge sharing one
    /// `(study, relation scope, RELID)` links this record pair on `side`.
    fn pair_links(
        &self,
        side: usize,
        left_batch: &RecordBatch,
        left_row: usize,
        relations: &[(&'a str, Link<'a>)],
        study: &'a str,
        scope: RelationScope<'a>,
        right: RowOrigin,
    ) -> Result<bool, EvaluationError> {
        let right_batch = &self.right[side][right.batch_ordinal];
        for &(relid, ref left_link) in relations {
            let Some(right_links) = self.right_relations.get(&(study, scope, relid)) else {
                continue;
            };
            for &(link_side, ref right_link) in right_links {
                if link_side != side || left_link.rel_row == right_link.rel_row {
                    continue;
                }
                if edge_links(
                    left_batch,
                    left_row,
                    right_batch,
                    right.row_in_batch,
                    left_link,
                    right_link,
                )? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
#[path = "relrec_tests.rs"]
mod tests;
