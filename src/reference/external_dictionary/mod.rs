//! External dictionary loading and lookup primitives.
//!
//! This module is intentionally independent of rule evaluation while the
//! dictionary readers are being built. A loaded dictionary owns its parsed
//! rows, immutable lookup indexes, and the working reservation covering
//! those indexes. Lookup methods scan one borrowed Arrow array at a time,
//! preserving the batch boundary and row order chosen by the caller.

mod check;
mod loading;
mod version;

pub(crate) use check::{DictionaryCheck, accepts_input_type, lookup_kind, validate_options};
pub(crate) use version::MeddraVersionCheck;
pub use version::MeddraVersionOperand;

use crate::check::date::calendar_date_for_full_iso;
use crate::check::string_checks::lowercase_bytes;
use crate::check::table_checks::decimal_key;
use crate::core::budget::{Budget, WorkingPermit};
use crate::core::decimal::supported_decimal128;
use crate::core::error::{CapacityResource, EvaluationError};
use crate::core::outcome::RowOutcome;
use arrow_array::{
    Array, Decimal128Array, Float32Array, Float64Array, Int8Array, Int16Array, Int32Array,
    Int64Array, LargeStringArray, StringArray, UInt8Array, UInt16Array, UInt32Array, UInt64Array,
};
use arrow_schema::DataType;
use chrono::NaiveDate;
use std::borrow::Cow;
use std::collections::HashMap;
use std::mem::size_of;

/// External dictionary families used by the published rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ExternalDictionaryType {
    /// FDA UNII records.
    Unii,
    /// MED-RT.
    Medrt,
    /// SNOMED CT RF2 description files.
    Snomed,
    /// MedDRA hierarchy files.
    Meddra,
    /// WHODrug B3/C3 CSV extracts.
    WhoDrug,
    /// LOINC.
    Loinc,
}

impl ExternalDictionaryType {
    /// The lowercase dictionary family name (`"unii"`, `"medrt"`,
    /// `"snomed"`, `"meddra"`, `"whodrug"`, `"loinc"`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unii => "unii",
            Self::Medrt => "medrt",
            Self::Snomed => "snomed",
            Self::Meddra => "meddra",
            Self::WhoDrug => "whodrug",
            Self::Loinc => "loinc",
        }
    }
}

impl std::str::FromStr for ExternalDictionaryType {
    type Err = EvaluationError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let normalized = text.to_ascii_lowercase();
        let dictionary_type = match normalized.as_str() {
            "unii" => Self::Unii,
            "medrt" => Self::Medrt,
            "snomed" => Self::Snomed,
            "meddra" => Self::Meddra,
            "whodrug" => Self::WhoDrug,
            "loinc" => Self::Loinc,
            _ => {
                return Err(EvaluationError::InvalidDefinition {
                    reason: format!(
                        "unknown dictionary type {text:?}; expected one of \
                         [\"unii\", \"medrt\", \"snomed\", \"meddra\", \
                         \"whodrug\", \"loinc\"]"
                    ),
                });
            }
        };
        Ok(dictionary_type)
    }
}

/// Which dictionary attribute a lookup compares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LookupTarget {
    /// The dictionary code.
    Code,
    /// A term candidate split from the dictionary term on commas and semicolons.
    Term,
    /// A WHODrug ATC hierarchy level name.
    Level,
}

/// The polarity of the published lookup operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LookupPolarity {
    /// The positive lookup: its condition holds when a value matches.
    Valid,
    /// The negative lookup: its condition holds when a value does not match.
    NotValid,
}

/// Cell-matching options shared by external-dictionary lookups.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LookupOptions {
    /// Whether both sides of a code or term comparison are Unicode-lowercased.
    pub case_insensitive: bool,
    /// The optional dictionary filter attribute, currently `term_type`,
    /// `status`, or `version` where the dictionary supports it.
    pub filter_attribute: Option<String>,
    /// The value paired with `filter_attribute`.
    pub filter_value: Option<String>,
}

/// A loaded immutable external dictionary.
pub struct ExternalDictionary {
    dictionary_type: ExternalDictionaryType,
    version: Option<String>,
    rows: Vec<DictionaryRow>,
    indexes: DictionaryIndexes,
    shape: DictionaryShape,
    _permit: WorkingPermit,
}

impl std::fmt::Debug for ExternalDictionary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExternalDictionary")
            .field("dictionary_type", &self.dictionary_type)
            .field("version", &self.version)
            .field("rows", &self.rows.len())
            .finish()
    }
}

impl ExternalDictionary {
    /// Loads one dictionary family from explicitly supplied `(file name,
    /// contents)` pairs. `distribution_version` is the caller-supplied LOINC
    /// distribution version and is ignored by dictionary families whose
    /// version is embedded in their files.
    pub fn from_files<N, C, I>(
        dictionary_type: ExternalDictionaryType,
        files: I,
        distribution_version: Option<&str>,
        budget: &Budget,
    ) -> Result<Self, EvaluationError>
    where
        N: AsRef<str>,
        C: AsRef<[u8]>,
        I: IntoIterator<Item = (N, C)>,
    {
        loading::load(dictionary_type, files, distribution_version, budget)
    }

    /// The family this dictionary was loaded as.
    pub fn dictionary_type(&self) -> ExternalDictionaryType {
        self.dictionary_type
    }

    /// The distribution version carried by the loaded files, when available.
    pub fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }

    /// Validates the lookup shape — the target and option/filter
    /// combination — and the provided dictionary's required files:
    /// a WHODrug term lookup needs both drug files and a MedDRA
    /// `term_type` filter needs the matching hierarchy file, both
    /// reported as `MissingReference` before any row is scanned. This
    /// runs even when every input cell would be null or `MULTIPLE`.
    pub(crate) fn preflight(
        &self,
        target: LookupTarget,
        options: &LookupOptions,
    ) -> Result<(), EvaluationError> {
        self.validate_lookup(target, options)?;
        self.validated_filter(options)?;
        if self.dictionary_type == ExternalDictionaryType::WhoDrug
            && target == LookupTarget::Term
            && let DictionaryShape::WhoDrug {
                first_drug_file,
                second_drug_file,
                format,
                ..
            } = &self.shape
            && !(*first_drug_file && *second_drug_file)
        {
            let (first, second) = format.drug_file_names();
            return Err(EvaluationError::MissingReference {
                reason: format!("WHODrug term lookup requires both {first}.csv and {second}.csv"),
            });
        }
        Ok(())
    }

    /// The [`Self::outcomes`] scan used by evaluation leaves.
    pub(crate) fn codes(
        &self,
        target: LookupTarget,
        polarity: LookupPolarity,
        array: &dyn Array,
        options: &LookupOptions,
        budget: &Budget,
    ) -> Result<Vec<RowOutcome>, EvaluationError> {
        self.lookup(target, polarity, array, options, budget, |outcome| outcome)
    }

    /// The polarity-free per-row match flags of one array scan —
    /// `true` exactly when the row's cell matches the dictionary
    /// under `options`. Null, empty, and unmatched cells are all
    /// `false`, distinct from the reference and input failures the
    /// scan reports as errors. Runs the same preflight as the
    /// outcome scan, so a zero-row array still surfaces a missing
    /// MedDRA hierarchy file or an unsupported filter before any
    /// row is read.
    pub(crate) fn matched(
        &self,
        target: LookupTarget,
        array: &dyn Array,
        options: &LookupOptions,
        budget: &Budget,
    ) -> Result<Vec<bool>, EvaluationError> {
        self.preflight(target, options)?;
        let filter = self.validated_filter(options)?;
        let mut matched = Vec::with_capacity(array.len());
        match target {
            LookupTarget::Code => {
                let cells = CodeCells::new(
                    array,
                    self.dictionary_type == ExternalDictionaryType::Meddra,
                )?;
                for row in 0..array.len() {
                    let hit = match cells.cell(row) {
                        Some(cell) if !cell.is_empty() => self.matches(
                            target,
                            cell.as_ref(),
                            options.case_insensitive,
                            filter,
                            budget,
                        )?,
                        _ => false,
                    };
                    matched.push(hit);
                }
            }
            LookupTarget::Term | LookupTarget::Level => {
                let cells = StringCells::new(array, target)?;
                for row in 0..array.len() {
                    let hit = match cells.cell(row) {
                        Some(cell) if !cell.is_empty() => {
                            self.matches(target, cell, options.case_insensitive, filter, budget)?
                        }
                        _ => false,
                    };
                    matched.push(hit);
                }
            }
        }
        Ok(matched)
    }

    fn lookup<T>(
        &self,
        target: LookupTarget,
        polarity: LookupPolarity,
        array: &dyn Array,
        options: &LookupOptions,
        budget: &Budget,
        encode: fn(RowOutcome) -> T,
    ) -> Result<Vec<T>, EvaluationError> {
        self.preflight(target, options)?;
        let filter = self.validated_filter(options)?;
        let mut outcomes = Vec::with_capacity(array.len());
        match target {
            LookupTarget::Code => {
                let cells = CodeCells::new(
                    array,
                    self.dictionary_type == ExternalDictionaryType::Meddra,
                )?;
                for row in 0..array.len() {
                    let matched = match cells.cell(row) {
                        Some(cell) => self.matches(
                            target,
                            cell.as_ref(),
                            options.case_insensitive,
                            filter,
                            budget,
                        )?,
                        None => false,
                    };
                    outcomes.push(encode(outcome(polarity, matched)));
                }
            }
            LookupTarget::Term | LookupTarget::Level => {
                let cells = StringCells::new(array, target)?;
                for row in 0..array.len() {
                    let matched = match cells.cell(row) {
                        Some(cell) => {
                            self.matches(target, cell, options.case_insensitive, filter, budget)?
                        }
                        None => false,
                    };
                    outcomes.push(encode(outcome(polarity, matched)));
                }
            }
        }
        Ok(outcomes)
    }

    fn validate_lookup(
        &self,
        target: LookupTarget,
        options: &LookupOptions,
    ) -> Result<(), EvaluationError> {
        match target {
            LookupTarget::Level if self.dictionary_type != ExternalDictionaryType::WhoDrug => {
                return Err(invalid(format!(
                    "level lookup is not supported for the {} dictionary",
                    self.dictionary_type.as_str()
                )));
            }
            LookupTarget::Term if self.dictionary_type == ExternalDictionaryType::Loinc => {
                return Err(invalid(
                    "term lookup is not supported for the loinc dictionary",
                ));
            }
            _ => {}
        }
        if target == LookupTarget::Level && options.case_insensitive {
            return Err(invalid(
                "case_insensitive is not supported for WHODrug level lookup",
            ));
        }
        Ok(())
    }

    fn validated_filter<'a>(
        &self,
        options: &'a LookupOptions,
    ) -> Result<Option<LookupFilter<'a>>, EvaluationError> {
        let (attribute, value) = match (&options.filter_attribute, &options.filter_value) {
            (None, None) => return Ok(None),
            (Some(attribute), Some(value)) => (attribute.as_str(), value.as_str()),
            _ => {
                return Err(invalid(
                    "filter_attribute and filter_value must be specified together",
                ));
            }
        };
        match attribute {
            "term_type" if self.dictionary_type == ExternalDictionaryType::Meddra => {
                if let DictionaryShape::Meddra { present_types, .. } = &self.shape {
                    if let Some(index) = meddra_type_index(value) {
                        if !present_types[index] {
                            return Err(EvaluationError::MissingReference {
                                reason: format!(
                                    "meddra term_type {value:?} requires missing file {}",
                                    meddra_file_name(index)
                                ),
                            });
                        }
                    }
                }
                Ok(Some(LookupFilter::TermType(value)))
            }
            "status" if self.dictionary_type == ExternalDictionaryType::Loinc => {
                Ok(Some(LookupFilter::Status(value)))
            }
            "version" if self.dictionary_type == ExternalDictionaryType::Loinc => {
                Ok(Some(LookupFilter::Version(value)))
            }
            _ => Err(invalid(format!(
                "filter attribute {attribute:?} is not supported for the {} dictionary",
                self.dictionary_type.as_str()
            ))),
        }
    }

    fn matches(
        &self,
        target: LookupTarget,
        cell: &str,
        case_insensitive: bool,
        filter: Option<LookupFilter<'_>>,
        budget: &Budget,
    ) -> Result<bool, EvaluationError> {
        if self.dictionary_type == ExternalDictionaryType::WhoDrug
            && matches!(target, LookupTarget::Code | LookupTarget::Term)
            && cell == "MULTIPLE"
        {
            return Ok(true);
        }
        let index = match target {
            LookupTarget::Code => &self.indexes.code,
            LookupTarget::Term => &self.indexes.term,
            LookupTarget::Level => &self.indexes.level,
        };
        let Some(row_indexes) = index.rows_for(cell, case_insensitive, budget)? else {
            return Ok(false);
        };
        Ok(row_indexes.iter().any(|row_index| {
            let row = &self.rows[*row_index];
            filter.is_none_or(|filter| filter.matches(row))
        }))
    }
}

fn outcome(polarity: LookupPolarity, matched: bool) -> RowOutcome {
    let condition_holds = match polarity {
        LookupPolarity::Valid => matched,
        LookupPolarity::NotValid => !matched,
    };
    if condition_holds {
        RowOutcome::Fail
    } else {
        RowOutcome::Pass
    }
}

fn invalid(reason: impl Into<String>) -> EvaluationError {
    EvaluationError::InvalidDefinition {
        reason: reason.into(),
    }
}

/// MedDRA release table in descending order — `(version, year, month,
/// day)` of each release.
const MEDDRA_RELEASES: &[(&str, i32, u32, u32)] = &[
    ("29.0", 2026, 3, 1),
    ("28.1", 2025, 9, 1),
    ("28.0", 2025, 3, 1),
    ("27.1", 2024, 9, 1),
    ("27.0", 2024, 3, 1),
    ("26.1", 2023, 9, 1),
    ("26.0", 2023, 3, 1),
    ("25.1", 2022, 9, 1),
    ("25.0", 2022, 3, 1),
    ("24.1", 2021, 9, 1),
    ("24.0", 2021, 3, 1),
    ("23.1", 2020, 9, 1),
];

/// Parses a study start date given as a complete ISO calendar date
/// with an optional ISO time (`2026-03-02` or `2026-03-02T00:30:00`),
/// keeping the supplied local calendar date. Empty, partial, or
/// malformed values are `IncompatibleTypes` naming the value.
pub(crate) fn parse_study_start_date(value: &str) -> Result<NaiveDate, EvaluationError> {
    calendar_date_for_full_iso(value).ok_or_else(|| EvaluationError::IncompatibleTypes {
        reason: format!("study start date {value:?} is not a complete ISO calendar date"),
    })
}

/// The negative MedDRA version outcome for one study start date: the
/// latest release not after `start` must equal `declared_version`.
/// A `None` or pre-23.1 start selects no release and fails.
pub(crate) fn meddra_version_outcome(
    start: Option<NaiveDate>,
    declared_version: &str,
) -> RowOutcome {
    let matched = start
        .and_then(|date| {
            MEDDRA_RELEASES
                .iter()
                .find(|&&(_, y, m, d)| {
                    NaiveDate::from_ymd_opt(y, m, d).is_some_and(|release| release <= date)
                })
                .map(|&(version, ..)| version)
        })
        .is_some_and(|version| version == declared_version);
    outcome(LookupPolarity::NotValid, matched)
}

#[derive(Clone, Copy)]
enum LookupFilter<'a> {
    TermType(&'a str),
    Status(&'a str),
    Version(&'a str),
}

impl LookupFilter<'_> {
    fn matches(self, row: &DictionaryRow) -> bool {
        match self {
            Self::TermType(value) => row.term_type.as_deref() == Some(value),
            Self::Status(value) => row.status.as_deref() == Some(value),
            Self::Version(limit) => row
                .row_version
                .as_deref()
                .is_some_and(|version| version_less_than_or_equal(version, limit)),
        }
    }
}

fn version_less_than_or_equal(left: &str, right: &str) -> bool {
    match (dotted_integer_parts(left), dotted_integer_parts(right)) {
        (Some(left), Some(right)) => {
            compare_dotted_parts(&left, &right) != std::cmp::Ordering::Greater
        }
        _ => left <= right,
    }
}

fn dotted_integer_parts(text: &str) -> Option<Vec<&str>> {
    let parts: Vec<&str> = text.split('.').collect();
    (!parts.is_empty()
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit())))
    .then_some(parts)
}

fn compare_dotted_parts(left: &[&str], right: &[&str]) -> std::cmp::Ordering {
    for (left, right) in left.iter().zip(right) {
        let ordering = compare_integer_text(left, right);
        if ordering != std::cmp::Ordering::Equal {
            return ordering;
        }
    }
    left.len().cmp(&right.len())
}

fn compare_integer_text(left: &str, right: &str) -> std::cmp::Ordering {
    let left = left.trim_start_matches('0');
    let right = right.trim_start_matches('0');
    left.len().cmp(&right.len()).then_with(|| left.cmp(right))
}

const ROW_OVERHEAD_BYTES: usize = 160;
const INDEX_ENTRY_OVERHEAD_BYTES: usize = 96;
const INDEX_ROW_REFERENCE_BYTES: usize = 16;

#[derive(Debug)]
pub(super) struct DictionaryRow {
    pub(super) code: Option<String>,
    pub(super) terms: Vec<String>,
    pub(super) tag: Option<String>,
    pub(super) term_type: Option<String>,
    pub(super) status: Option<String>,
    pub(super) row_version: Option<String>,
    pub(super) levels: [Option<String>; 4],
}

impl DictionaryRow {
    pub(super) fn new(code: Option<String>, terms: Vec<String>) -> Self {
        Self {
            code,
            terms,
            tag: None,
            term_type: None,
            status: None,
            row_version: None,
            levels: [None, None, None, None],
        }
    }
}

#[derive(Debug)]
pub(super) enum DictionaryShape {
    Standard,
    Meddra {
        present_types: [bool; 5],
    },
    WhoDrug {
        format: WhoDrugFormat,
        first_drug_file: bool,
        second_drug_file: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WhoDrugFormat {
    B3,
    C3,
}

impl WhoDrugFormat {
    fn drug_file_names(self) -> (&'static str, &'static str) {
        match self {
            Self::B3 => ("DDA", "DD"),
            Self::C3 => ("ThG", "MP"),
        }
    }
}

const MEDDRA_TYPES: [&str; 5] = ["LLT", "PT", "HLT", "HLGT", "SOC"];
const MEDDRA_FILES: [&str; 5] = ["llt.asc", "pt.asc", "hlt.asc", "hlgt.asc", "soc.asc"];

/// The adopted MedDRA `dictionary_term_type` levels, byte-exact.
pub(crate) fn meddra_term_types() -> &'static [&'static str] {
    &MEDDRA_TYPES
}

fn meddra_type_index(term_type: &str) -> Option<usize> {
    MEDDRA_TYPES.iter().position(|known| *known == term_type)
}

fn meddra_file_name(index: usize) -> &'static str {
    MEDDRA_FILES[index]
}

#[derive(Debug, Default)]
pub(super) struct DictionaryIndexes {
    code: TextIndex,
    term: TextIndex,
    level: TextIndex,
}

impl DictionaryIndexes {
    pub(super) fn build(
        rows: &[DictionaryRow],
        permit: &mut WorkingPermit,
        budget: &Budget,
    ) -> Result<Self, EvaluationError> {
        let mut indexes = Self::default();
        for (row_index, row) in rows.iter().enumerate() {
            if let Some(code) = &row.code {
                indexes.code.insert(code, row_index, permit, budget)?;
            }
            for term in &row.terms {
                for candidate in term.split(|character| character == ',' || character == ';') {
                    indexes
                        .term
                        .insert(candidate.trim_matches(' '), row_index, permit, budget)?;
                }
            }
            for level in row.levels.iter().flatten() {
                indexes.level.insert(level, row_index, permit, budget)?;
            }
        }
        Ok(indexes)
    }
}

#[derive(Debug, Default)]
struct TextIndex {
    exact: HashMap<String, Vec<usize>>,
    insensitive: HashMap<String, Vec<usize>>,
}

impl TextIndex {
    fn insert(
        &mut self,
        key: &str,
        row_index: usize,
        permit: &mut WorkingPermit,
        budget: &Budget,
    ) -> Result<(), EvaluationError> {
        insert_key(&mut self.exact, key, row_index, permit)?;
        let _fold = budget.reserve_working(lowercase_bytes(key.len())?)?;
        let folded = key.to_lowercase();
        insert_key_with_len(
            &mut self.insensitive,
            &folded,
            folded.len(),
            row_index,
            permit,
        )
    }

    fn rows_for(
        &self,
        key: &str,
        case_insensitive: bool,
        budget: &Budget,
    ) -> Result<Option<&[usize]>, EvaluationError> {
        if case_insensitive {
            let _permit = budget.reserve_working(lowercase_bytes(key.len())?)?;
            let folded = key.to_lowercase();
            Ok(self.insensitive.get(folded.as_str()).map(Vec::as_slice))
        } else {
            Ok(self.exact.get(key).map(Vec::as_slice))
        }
    }
}

fn insert_key(
    map: &mut HashMap<String, Vec<usize>>,
    key: &str,
    row_index: usize,
    permit: &mut WorkingPermit,
) -> Result<(), EvaluationError> {
    insert_key_with_len(map, key, key.len(), row_index, permit)
}

fn insert_key_with_len(
    map: &mut HashMap<String, Vec<usize>>,
    key: &str,
    key_len: usize,
    row_index: usize,
    permit: &mut WorkingPermit,
) -> Result<(), EvaluationError> {
    permit.grow(INDEX_ROW_REFERENCE_BYTES)?;
    if let Some(rows) = map.get_mut(key) {
        rows.push(row_index);
        return Ok(());
    }
    permit.grow(key_len + INDEX_ENTRY_OVERHEAD_BYTES)?;
    map.insert(key.to_string(), vec![row_index]);
    Ok(())
}

/// Charges the retained cost of one dictionary row before any of its
/// owned strings or the term vector is materialized: the row
/// overhead, one `String` slot per term, and every supplied field's
/// content bytes — each addend checked. `fields` are the borrowed
/// texts about to be copied.
pub(super) fn reserve_row<'a>(
    permit: &mut WorkingPermit,
    fields: impl IntoIterator<Item = &'a str>,
    term_count: usize,
) -> Result<(), EvaluationError> {
    let bytes = fields
        .into_iter()
        .try_fold(ROW_OVERHEAD_BYTES, |total, field| {
            total.checked_add(field.len())
        })
        .and_then(|bytes| {
            term_count
                .checked_mul(size_of::<String>())
                .map(|s| bytes + s)
        })
        .ok_or_else(|| EvaluationError::CapacityExceeded {
            resource: CapacityResource::WorkingSet,
            needed: usize::MAX,
            limit: usize::MAX,
        })?;
    permit.grow(bytes)
}

/// Appends one already-charged row — only the vector slot itself is
/// reserved here; `reserve_row` must have charged the row's contents.
pub(super) fn push_row(
    rows: &mut Vec<DictionaryRow>,
    row: DictionaryRow,
) -> Result<(), EvaluationError> {
    rows.try_reserve(1)
        .map_err(|_| EvaluationError::CapacityExceeded {
            resource: CapacityResource::WorkingSet,
            needed: usize::MAX,
            limit: usize::MAX,
        })?;
    rows.push(row);
    Ok(())
}

pub(super) fn nullable_field(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_string())
}

enum StringCells<'a> {
    Utf8(&'a StringArray),
    LargeUtf8(&'a LargeStringArray),
}

impl<'a> StringCells<'a> {
    fn new(array: &'a dyn Array, target: LookupTarget) -> Result<Self, EvaluationError> {
        let label = match target {
            LookupTarget::Term => "term",
            LookupTarget::Level => "level",
            LookupTarget::Code => unreachable!("codes use the wider string/numeric domain"),
        };
        match array.data_type() {
            DataType::Utf8 => Ok(Self::Utf8(downcast(array)?)),
            DataType::LargeUtf8 => Ok(Self::LargeUtf8(downcast(array)?)),
            other => Err(EvaluationError::IncompatibleTypes {
                reason: format!(
                    "external dictionary {label} column declares unsupported type {other}"
                ),
            }),
        }
    }

    fn cell(&self, row: usize) -> Option<&'a str> {
        match self {
            Self::Utf8(array) => (!array.is_null(row)).then(|| array.value(row)),
            Self::LargeUtf8(array) => (!array.is_null(row)).then(|| array.value(row)),
        }
    }
}

enum CodeCells<'a> {
    Utf8(&'a StringArray),
    LargeUtf8(&'a LargeStringArray),
    Int8(&'a Int8Array),
    Int16(&'a Int16Array),
    Int32(&'a Int32Array),
    Int64(&'a Int64Array),
    UInt8(&'a UInt8Array),
    UInt16(&'a UInt16Array),
    UInt32(&'a UInt32Array),
    UInt64(&'a UInt64Array),
    Float32(&'a Float32Array),
    Float64(&'a Float64Array),
    Decimal128(&'a Decimal128Array, i8),
}

impl<'a> CodeCells<'a> {
    fn new(array: &'a dyn Array, numeric: bool) -> Result<Self, EvaluationError> {
        match array.data_type() {
            DataType::Utf8 => Ok(Self::Utf8(downcast(array)?)),
            DataType::LargeUtf8 => Ok(Self::LargeUtf8(downcast(array)?)),
            DataType::Int8 if numeric => Ok(Self::Int8(downcast(array)?)),
            DataType::Int16 if numeric => Ok(Self::Int16(downcast(array)?)),
            DataType::Int32 if numeric => Ok(Self::Int32(downcast(array)?)),
            DataType::Int64 if numeric => Ok(Self::Int64(downcast(array)?)),
            DataType::UInt8 if numeric => Ok(Self::UInt8(downcast(array)?)),
            DataType::UInt16 if numeric => Ok(Self::UInt16(downcast(array)?)),
            DataType::UInt32 if numeric => Ok(Self::UInt32(downcast(array)?)),
            DataType::UInt64 if numeric => Ok(Self::UInt64(downcast(array)?)),
            DataType::Float32 if numeric => Ok(Self::Float32(downcast(array)?)),
            DataType::Float64 if numeric => Ok(Self::Float64(downcast(array)?)),
            DataType::Decimal128(_, scale)
                if numeric && supported_decimal128(array.data_type()) =>
            {
                Ok(Self::Decimal128(downcast(array)?, *scale))
            }
            other => Err(EvaluationError::IncompatibleTypes {
                reason: format!(
                    "external dictionary code column declares unsupported type {other}"
                ),
            }),
        }
    }

    fn cell(&self, row: usize) -> Option<Cow<'a, str>> {
        macro_rules! string {
            ($array:expr) => {
                if $array.is_null(row) {
                    None
                } else {
                    Some(Cow::Borrowed($array.value(row)))
                }
            };
        }
        macro_rules! integer {
            ($array:expr) => {
                if $array.is_null(row) {
                    None
                } else {
                    Some(Cow::Owned($array.value(row).to_string()))
                }
            };
        }
        match self {
            Self::Utf8(array) => string!(array),
            Self::LargeUtf8(array) => string!(array),
            Self::Int8(array) => integer!(array),
            Self::Int16(array) => integer!(array),
            Self::Int32(array) => integer!(array),
            Self::Int64(array) => integer!(array),
            Self::UInt8(array) => integer!(array),
            Self::UInt16(array) => integer!(array),
            Self::UInt32(array) => integer!(array),
            Self::UInt64(array) => integer!(array),
            Self::Float32(array) => {
                (!array.is_null(row)).then(|| integral_float_text(array.value(row) as f64))?
            }
            Self::Float64(array) => {
                (!array.is_null(row)).then(|| integral_float_text(array.value(row)))?
            }
            Self::Decimal128(array, scale) => {
                if array.is_null(row) {
                    None
                } else {
                    let (coefficient, scale) = decimal_key(array.value(row), *scale);
                    (scale == 0).then(|| Cow::Owned(coefficient.to_string()))
                }
            }
        }
    }
}

fn integral_float_text(value: f64) -> Option<Cow<'static, str>> {
    if !value.is_finite() || value.fract() != 0.0 {
        return None;
    }
    if value == 0.0 {
        return Some(Cow::Borrowed("0"));
    }
    Some(Cow::Owned(format!("{value:.0}")))
}

fn downcast<T: 'static>(array: &dyn Array) -> Result<&T, EvaluationError> {
    array
        .as_any()
        .downcast_ref::<T>()
        .ok_or_else(|| EvaluationError::Backend {
            reason: "external dictionary column has an unexpected array type".to_string(),
        })
}

#[cfg(test)]
mod tests;
