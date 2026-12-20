//! File-driven loading for external dictionaries.
//!
//! Records stream through a bounded `csv_core` reader whose scratch
//! buffers live under a working permit; every retained row, index
//! entry, and temporary collection is reserved before its bytes are
//! materialized.

use super::{
    DictionaryIndexes, DictionaryRow, DictionaryShape, ExternalDictionary, ExternalDictionaryType,
    MEDDRA_FILES, MEDDRA_TYPES, WhoDrugFormat, nullable_field, push_row, reserve_row,
};
use crate::core::budget::{Budget, WorkingPermit};
use crate::core::error::{CapacityResource, EvaluationError};
use csv_core::ReadRecordResult;
use std::collections::{HashMap, HashSet};
use std::iter::once;
use std::mem::size_of;

/// Rough per-entry accounting for file-name sets and the keyed
/// temporary maps built while parsing.
const ENTRY_BYTES: usize = 64;
/// Rough per-slot accounting for borrowed set entries (the join
/// scratch) — a hash slot, not the value bytes.
const SLOT_BYTES: usize = 48;

pub(super) fn load<N, C, I>(
    dictionary_type: ExternalDictionaryType,
    input_files: I,
    distribution_version: Option<&str>,
    budget: &Budget,
) -> Result<ExternalDictionary, EvaluationError>
where
    N: AsRef<str>,
    C: AsRef<[u8]>,
    I: IntoIterator<Item = (N, C)>,
{
    let mut permit = budget.reserve_working(0)?;
    let mut seen = HashSet::new();
    let mut files: Vec<(String, C)> = Vec::new();
    for (name, contents) in input_files {
        // The normalized name is retained twice — the duplicate set
        // and the staged file list — so both copies are reserved
        // before either clone exists. `replace` keeps the byte count.
        let raw = name.as_ref();
        permit.grow(
            raw.len()
                .checked_mul(2)
                .and_then(|bytes| bytes.checked_add(2 * ENTRY_BYTES))
                .ok_or_else(capacity)?,
        )?;
        let name = normalize_path(raw);
        if !seen.insert(name.clone()) {
            return Err(invalid(format!(
                "external dictionary input contains duplicate file name {name:?}"
            )));
        }
        files.push((name, contents));
    }

    let parsed = match dictionary_type {
        ExternalDictionaryType::Unii => load_unii(&files, &mut permit, budget)?,
        ExternalDictionaryType::Medrt => load_medrt(&files, &mut permit, budget)?,
        ExternalDictionaryType::Snomed => load_snomed(&files, &mut permit, budget)?,
        ExternalDictionaryType::Meddra => load_meddra(&files, &mut permit, budget)?,
        ExternalDictionaryType::WhoDrug => load_whodrug(&files, &mut permit, budget)?,
        ExternalDictionaryType::Loinc => {
            load_loinc(&files, distribution_version, &mut permit, budget)?
        }
    };
    let indexes = DictionaryIndexes::build(&parsed.rows, &mut permit, budget)?;
    Ok(ExternalDictionary {
        dictionary_type,
        version: parsed.version,
        rows: parsed.rows,
        indexes,
        shape: parsed.shape,
        _permit: permit,
    })
}

pub(super) struct ParsedDictionary {
    pub(super) version: Option<String>,
    pub(super) rows: Vec<DictionaryRow>,
    pub(super) shape: DictionaryShape,
}

fn load_unii<C: AsRef<[u8]>>(
    files: &[(String, C)],
    permit: &mut WorkingPermit,
    budget: &Budget,
) -> Result<ParsedDictionary, EvaluationError> {
    let candidates: Vec<_> = files
        .iter()
        .filter(|(name, _)| unii_version(file_name(name)).is_some())
        .collect();
    let file = match candidates.as_slice() {
        [] => {
            return Err(invalid(
                "the unii dictionary requires a UNII_Records_<version>.txt file",
            ));
        }
        [file] => *file,
        _ => {
            return Err(invalid(
                "the unii dictionary input contains multiple UNII records files",
            ));
        }
    };
    let name = file_name(&file.0);
    let version = unii_version(name).expect("candidate checked above");
    let mut records = DelimitedRecords::new(utf8(file)?, b'\t', name, budget)?;
    if records.next()?.is_none() {
        return Err(invalid(format!(
            "UNII records file {name:?} does not contain its header row"
        )));
    }
    let mut rows = Vec::new();
    let mut ordinal = 1usize;
    while let Some(record) = records.next()? {
        ordinal += 1;
        if record.len() < 2 {
            return Err(invalid(format!(
                "UNII records file {name:?} row {ordinal} has fewer than 2 columns"
            )));
        }
        let code = record.get(0).unwrap_or_default();
        let term = record.get(1).unwrap_or_default();
        let term = (!term.is_empty()).then_some(term);
        reserve_row(permit, once(code).chain(term), usize::from(term.is_some()))?;
        let mut row = DictionaryRow::new(
            nullable_field(code),
            term.map(str::to_owned).into_iter().collect(),
        );
        row.tag = None;
        push_row(&mut rows, row)?;
    }
    permit.grow(version.len())?;
    Ok(ParsedDictionary {
        version: Some(version.to_string()),
        rows,
        shape: DictionaryShape::Standard,
    })
}

fn load_medrt<C: AsRef<[u8]>>(
    files: &[(String, C)],
    permit: &mut WorkingPermit,
    budget: &Budget,
) -> Result<ParsedDictionary, EvaluationError> {
    let terminology = exact_file(files, "MEDRT.txt")?;
    let notes = exact_file(files, "MEDRT_Release_Notes.txt")?;
    let notes_text = utf8(notes)?;
    let first_line = notes_text
        .lines()
        .next()
        .ok_or_else(|| invalid("MEDRT_Release_Notes.txt does not contain a first line"))?;
    let (version, _) = first_line.split_once(" MED-RT ").ok_or_else(|| {
        invalid("MEDRT_Release_Notes.txt first line does not contain the MED-RT separator")
    })?;
    if version.is_empty() {
        return Err(invalid(
            "MEDRT_Release_Notes.txt first line has an empty distribution version",
        ));
    }

    let name = "MEDRT.txt";
    let mut records = DelimitedRecords::new(utf8(terminology)?, b'\t', name, budget)?;
    let mut rows = Vec::new();
    let mut ordinal = 0usize;
    while let Some(record) = records.next()? {
        ordinal += 1;
        if record.len() < 2 {
            return Err(invalid(format!(
                "MEDRT file {name:?} row {ordinal} has fewer than 2 columns"
            )));
        }
        let (term, tag) = split_medrt_term(record.get(0).unwrap_or_default());
        let code = record.get(1).unwrap_or_default();
        reserve_row(
            permit,
            once(code).chain(term).chain(tag),
            usize::from(term.is_some()),
        )?;
        let mut row = DictionaryRow::new(
            nullable_field(code),
            term.map(str::to_owned).into_iter().collect(),
        );
        row.tag = tag.map(str::to_string);
        push_row(&mut rows, row)?;
    }
    permit.grow(version.len())?;
    Ok(ParsedDictionary {
        version: Some(version.to_string()),
        rows,
        shape: DictionaryShape::Standard,
    })
}

/// Splits a MED-RT `term [tag]` cell into borrowed term and tag
/// slices; cells without the trailing bracket yield no term at all.
fn split_medrt_term(text: &str) -> (Option<&str>, Option<&str>) {
    if !text.ends_with(']') {
        return (None, None);
    }
    let Some(open) = text.find('[') else {
        return (None, None);
    };
    let term = text[..open].trim_end();
    let tag = &text[open + 1..text.len() - 1];
    (Some(term), Some(tag))
}

fn exact_file<'a, C: AsRef<[u8]>>(
    files: &'a [(String, C)],
    expected: &str,
) -> Result<&'a (String, C), EvaluationError> {
    let candidates: Vec<_> = files
        .iter()
        .filter(|(name, _)| file_name(name) == expected)
        .collect();
    match candidates.as_slice() {
        [] => Err(invalid(format!(
            "the external dictionary requires file {expected:?}"
        ))),
        [file] => Ok(*file),
        _ => Err(invalid(format!(
            "the external dictionary input contains multiple {expected:?} files"
        ))),
    }
}

fn load_snomed<C: AsRef<[u8]>>(
    files: &[(String, C)],
    permit: &mut WorkingPermit,
    budget: &Budget,
) -> Result<ParsedDictionary, EvaluationError> {
    let mut candidates = Vec::new();
    let mut malformed = Vec::new();
    for file in files {
        let name = file_name(&file.0);
        match snomed_file_info(name) {
            Some(info) => candidates.push((file, info)),
            // A name carrying the recognized RF2 prefix but failing
            // the parse is a malformed dictionary file, not an
            // unrelated sidecar — it must fail rather than be skipped.
            None if is_snomed_file_candidate(name) => malformed.push(name),
            None => {}
        }
    }
    if let Some(name) = malformed.first() {
        return Err(invalid(format!(
            "the snomed dictionary input contains malformed RF2 file {name:?}"
        )));
    }
    if candidates.is_empty() {
        return Err(invalid(
            "the snomed dictionary requires a Full Description or TextDefinition RF2 file",
        ));
    }

    let first = candidates[0].1;
    let mut saw_description = false;
    let mut saw_text_definition = false;
    for (_, info) in &candidates {
        if (info.edition, info.language, info.package, info.version)
            != (first.edition, first.language, first.package, first.version)
        {
            return Err(invalid(
                "SNOMED RF2 files must share edition, language, package, and version",
            ));
        }
        let saw = if info.tag == "Description" {
            &mut saw_description
        } else {
            &mut saw_text_definition
        };
        if *saw {
            return Err(invalid(format!(
                "the snomed dictionary input contains multiple {} files",
                info.tag
            )));
        }
        *saw = true;
    }

    let mut rows = Vec::new();
    for (file, info) in candidates {
        let name = file_name(&file.0);
        let mut records = DelimitedRecords::new(utf8(file)?, b'\t', name, budget)?;
        let (id_column, term_column) = {
            let Some(header) = records.next()? else {
                return Err(invalid(format!(
                    "SNOMED RF2 file {name:?} does not contain its header row"
                )));
            };
            let id_column = header
                .fields()
                .position(|name| name == "id")
                .ok_or_else(|| {
                    invalid(format!(
                        "SNOMED RF2 file {name:?} does not contain the id column"
                    ))
                })?;
            let term_column = header
                .fields()
                .position(|name| name == "term")
                .ok_or_else(|| {
                    invalid(format!(
                        "SNOMED RF2 file {name:?} does not contain the term column"
                    ))
                })?;
            (id_column, term_column)
        };
        let required_len = id_column.max(term_column) + 1;
        // The seen-pair scratch is a separate working reservation —
        // it dies with the file, independent of the retained rows.
        let mut pair_scratch = budget.reserve_working(0)?;
        let mut seen_pairs: HashSet<(Option<String>, Option<String>)> = HashSet::new();
        let mut ordinal = 1usize;
        while let Some(record) = records.next()? {
            ordinal += 1;
            if record.len() < required_len {
                return Err(invalid(format!(
                    "SNOMED RF2 file {name:?} row {ordinal} lacks id or term"
                )));
            }
            let code = record.get(id_column).unwrap_or_default();
            let term = record.get(term_column).unwrap_or_default();
            // Probe under a per-row reservation that drops with the
            // clones; only a novel pair earns the persistent charge.
            let pair_bytes = code
                .len()
                .checked_add(term.len())
                .and_then(|bytes| bytes.checked_add(ENTRY_BYTES))
                .ok_or_else(capacity)?;
            let probe = budget.reserve_working(pair_bytes)?;
            let pair = (nullable_field(code), nullable_field(term));
            if seen_pairs.contains(&pair) {
                continue;
            }
            drop(probe);
            pair_scratch.grow(pair_bytes)?;
            seen_pairs.try_reserve(1).map_err(|_| capacity())?;
            seen_pairs.insert(pair);
            let term = (!term.is_empty()).then_some(term);
            reserve_row(
                permit,
                once(code).chain(term).chain(once(info.tag)),
                usize::from(term.is_some()),
            )?;
            let mut row = DictionaryRow::new(
                nullable_field(code),
                term.map(str::to_owned).into_iter().collect(),
            );
            row.tag = Some(info.tag.to_string());
            push_row(&mut rows, row)?;
        }
    }

    permit.grow(first.version.len())?;
    Ok(ParsedDictionary {
        version: Some(first.version.to_string()),
        rows,
        shape: DictionaryShape::Standard,
    })
}

#[derive(Debug, Clone, Copy)]
struct SnomedFileInfo<'a> {
    edition: u8,
    tag: &'a str,
    language: &'a str,
    package: &'a str,
    version: &'a str,
}

/// Whether a file name carries the recognized SNOMED RF2 prefix —
/// `sct<digit>_Description_Full-` or `sct<digit>_TextDefinition_Full-`
/// — even when the remainder is malformed. Such names are dictionary
/// candidates that must fail loudly, not silently ignored sidecars.
fn is_snomed_file_candidate(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("sct") else {
        return false;
    };
    if !rest
        .as_bytes()
        .first()
        .is_some_and(|byte| byte.is_ascii_digit())
    {
        return false;
    }
    let rest = &rest[1..];
    rest.starts_with("_Description_Full-") || rest.starts_with("_TextDefinition_Full-")
}

fn snomed_file_info(name: &str) -> Option<SnomedFileInfo<'_>> {
    let rest = name.strip_prefix("sct")?;
    let edition = rest.as_bytes().first().copied()?;
    if !edition.is_ascii_digit() {
        return None;
    }
    let rest = &rest[1..];
    let (tag, rest) = if let Some(rest) = rest.strip_prefix("_Description_Full-") {
        ("Description", rest)
    } else if let Some(rest) = rest.strip_prefix("_TextDefinition_Full-") {
        ("TextDefinition", rest)
    } else {
        return None;
    };
    // `get` keeps non-ASCII leading bytes — such as a UTF-8 language
    // suffix — from ever reaching a byte-indexed slice.
    let language = rest
        .get(..2)
        .filter(|language| language.bytes().all(|byte| byte.is_ascii_lowercase()))?;
    let rest = rest.get(2..)?.strip_prefix('_')?;
    let (package, version) = rest.split_once('_')?;
    if package.is_empty() || !package.bytes().all(|byte| byte.is_ascii_uppercase()) {
        return None;
    }
    let version = version.strip_suffix(".txt")?;
    if version.len() != 8 || !version.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some(SnomedFileInfo {
        edition: edition - b'0',
        tag,
        language,
        package,
        version,
    })
}

fn load_meddra<C: AsRef<[u8]>>(
    files: &[(String, C)],
    permit: &mut WorkingPermit,
    budget: &Budget,
) -> Result<ParsedDictionary, EvaluationError> {
    let release = exact_file(files, "meddra_release.asc")?;
    let release_text = utf8(release)?.trim();
    let mut release_parts = release_text.split('$');
    let version = release_parts
        .next()
        .filter(|part| !part.is_empty())
        .ok_or_else(|| {
            invalid("meddra_release.asc does not contain a version as its first field")
        })?;
    let language = release_parts
        .next()
        .filter(|part| !part.is_empty())
        .ok_or_else(|| {
            invalid("meddra_release.asc does not contain a language as its second field")
        })?;

    let mut rows = Vec::new();
    let mut present_types = [false; 5];
    for (type_index, (term_type, file_name)) in MEDDRA_TYPES.iter().zip(MEDDRA_FILES).enumerate() {
        let Some(file) = optional_exact_file(files, file_name)? else {
            continue;
        };
        present_types[type_index] = true;
        let mut records = DelimitedRecords::new(utf8(file)?, b'$', file_name, budget)?;
        let mut ordinal = 0usize;
        while let Some(record) = records.next()? {
            ordinal += 1;
            if record.len() < 2 {
                return Err(invalid(format!(
                    "MedDRA file {file_name:?} row {ordinal} has fewer than 2 columns"
                )));
            }
            let code = record.get(0).unwrap_or_default();
            let term = record.get(1).unwrap_or_default();
            let term = (!term.is_empty()).then_some(term);
            reserve_row(
                permit,
                once(code).chain(term).chain(once(*term_type)),
                usize::from(term.is_some()),
            )?;
            let mut row = DictionaryRow::new(
                nullable_field(code),
                term.map(str::to_owned).into_iter().collect(),
            );
            row.term_type = Some((*term_type).to_string());
            push_row(&mut rows, row)?;
        }
    }

    permit.grow(
        version
            .len()
            .checked_add(language.len())
            .ok_or_else(capacity)?,
    )?;
    Ok(ParsedDictionary {
        version: Some(version.to_string()),
        rows,
        shape: DictionaryShape::Meddra { present_types },
    })
}

fn optional_exact_file<'a, C: AsRef<[u8]>>(
    files: &'a [(String, C)],
    expected: &str,
) -> Result<Option<&'a (String, C)>, EvaluationError> {
    let candidates: Vec<_> = files
        .iter()
        .filter(|(name, _)| file_name(name) == expected)
        .collect();
    match candidates.as_slice() {
        [] => Ok(None),
        [file] => Ok(Some(*file)),
        _ => Err(invalid(format!(
            "the external dictionary input contains multiple {expected:?} files"
        ))),
    }
}

fn load_whodrug<C: AsRef<[u8]>>(
    files: &[(String, C)],
    permit: &mut WorkingPermit,
    budget: &Budget,
) -> Result<ParsedDictionary, EvaluationError> {
    let version_file = exact_file(files, "Version.csv")?;
    // ATC entries and the link/name multimaps are parse-time working
    // memory held under one scratch permit that drops before the
    // retained indexes are built; the join borrows under a per-row
    // reservation.
    let mut scratch = budget.reserve_working(0)?;
    let version_text = {
        let mut records = DelimitedRecords::new(utf8(version_file)?, b',', "Version.csv", budget)?;
        let text = match records.next()?.and_then(|record| record.get(0)) {
            Some(text) if !text.is_empty() => text,
            _ => return Err(invalid("WHODrug Version.csv does not contain version text")),
        };
        scratch.grow(text.len())?;
        text.to_string()
    };
    let (product_type, format, version) = parse_whodrug_version(&version_text)?;

    let (atc_name, first_drug_name, second_drug_name, atc_index, id_index, name_index) =
        match format {
            WhoDrugFormat::B3 => ("INA.csv", "DDA.csv", "DD.csv", 4, 0, 11),
            WhoDrugFormat::C3 => ("ATC.csv", "ThG.csv", "MP.csv", 1, 4, 8),
        };
    let atc_file = exact_file(files, atc_name)?;
    let first_drug_file = optional_exact_file(files, first_drug_name)?;
    let second_drug_file = optional_exact_file(files, second_drug_name)?;

    let atc_entries = read_whodrug_atc(utf8(atc_file)?, atc_name, &mut scratch, budget)?;
    let links = first_drug_file
        .map(|file| {
            read_whodrug_multimap(
                utf8(file)?,
                first_drug_name,
                atc_index,
                id_index,
                &mut scratch,
                budget,
            )
        })
        .transpose()?;
    let names = second_drug_file
        .map(|file| {
            read_whodrug_multimap(
                utf8(file)?,
                second_drug_name,
                0,
                name_index,
                &mut scratch,
                budget,
            )
        })
        .transpose()?;

    // Borrowed code→text map: keys and values stay in `atc_entries`,
    // only map slots are charged.
    let mut code_to_text: HashMap<&str, &str> = HashMap::new();
    for entry in &atc_entries {
        if let (Some(code), Some(text)) = (entry.code.as_deref(), entry.text.as_deref()) {
            if !code_to_text.contains_key(code) {
                scratch.grow(ENTRY_BYTES)?;
                code_to_text.try_reserve(1).map_err(|_| capacity())?;
            }
            code_to_text.insert(code, text);
        }
    }

    let mut rows = Vec::new();
    for entry in atc_entries
        .iter()
        .filter(|entry| entry.level == "4" && entry.code.is_some())
    {
        let code = entry.code.as_deref().expect("filtered above");
        let mut levels: [Option<&str>; 4] = [None, None, None, None];
        for (slot, width) in [1usize, 3, 4, 5].into_iter().enumerate() {
            // Character-boundary prefixes without allocating: `width`
            // chars must exist, and `nth(width)` — when present —
            // starts the suffix.
            if code.char_indices().nth(width - 1).is_none() {
                continue;
            }
            let end = code
                .char_indices()
                .nth(width)
                .map_or(code.len(), |(index, _)| index);
            levels[slot] = code_to_text.get(&code[..end]).copied();
        }
        // Join links×names through borrowed terms under a scratch
        // reservation that dies with the row; each novel term reserves
        // its set slot before insertion and repeats dedup early.
        let mut join_scratch = budget.reserve_working(0)?;
        let mut unique: HashSet<&str> = HashSet::new();
        let mut terms: Vec<&str> = Vec::new();
        if let (Some(links), Some(names)) = (&links, &names) {
            if let Some(ids) = links.get(code) {
                for id in ids {
                    if let Some(drug_names) = names.get(id) {
                        for name in drug_names {
                            let name = name.as_str();
                            if !unique.contains(name) {
                                join_scratch.grow(
                                    SLOT_BYTES
                                        .checked_add(size_of::<&str>() * 2)
                                        .ok_or_else(capacity)?,
                                )?;
                                unique.try_reserve(1).map_err(|_| capacity())?;
                                terms.try_reserve(1).map_err(|_| capacity())?;
                                unique.insert(name);
                                terms.push(name);
                            }
                        }
                    }
                }
            }
        }
        reserve_row(
            permit,
            once(code)
                .chain(terms.iter().copied())
                .chain(levels.iter().flatten().copied()),
            terms.len(),
        )?;
        let mut row = DictionaryRow::new(
            Some(code.to_string()),
            terms.iter().map(|text| text.to_string()).collect(),
        );
        row.levels = levels.map(|level| level.map(str::to_string));
        push_row(&mut rows, row)?;
    }

    permit.grow(
        version
            .len()
            .checked_add(product_type.len())
            .ok_or_else(capacity)?,
    )?;
    Ok(ParsedDictionary {
        version: Some(version),
        rows,
        shape: DictionaryShape::WhoDrug {
            format,
            first_drug_file: first_drug_file.is_some(),
            second_drug_file: second_drug_file.is_some(),
        },
    })
}

struct WhoDrugAtcEntry {
    code: Option<String>,
    level: String,
    text: Option<String>,
}

fn read_whodrug_atc(
    text: &str,
    name: &str,
    scratch: &mut WorkingPermit,
    budget: &Budget,
) -> Result<Vec<WhoDrugAtcEntry>, EvaluationError> {
    let mut records = DelimitedRecords::new(text, b',', name, budget)?;
    let mut entries = Vec::new();
    let mut ordinal = 0usize;
    while let Some(record) = records.next()? {
        ordinal += 1;
        if record.len() < 3 {
            return Err(invalid(format!(
                "WHODrug file {name:?} row {ordinal} has fewer than 3 columns"
            )));
        }
        let code = record.get(0).unwrap_or_default().trim();
        let level = record.get(1).unwrap_or_default();
        let text = record.get(2).unwrap_or_default().trim();
        scratch.grow(
            ENTRY_BYTES
                .checked_add(code.len())
                .and_then(|bytes| bytes.checked_add(level.len()))
                .and_then(|bytes| bytes.checked_add(text.len()))
                .ok_or_else(capacity)?,
        )?;
        entries.try_reserve(1).map_err(|_| capacity())?;
        entries.push(WhoDrugAtcEntry {
            code: nullable_field(code),
            level: level.to_string(),
            text: nullable_field(text),
        });
    }
    Ok(entries)
}

/// Reads a `(key, value)` link file into a deduplicating multimap.
/// Repeated `(key, value)` rows are dropped before any clone — keys
/// are owned only when novel and values only when the pair is novel.
fn read_whodrug_multimap(
    text: &str,
    name: &str,
    key_index: usize,
    value_index: usize,
    scratch: &mut WorkingPermit,
    budget: &Budget,
) -> Result<HashMap<String, HashSet<String>>, EvaluationError> {
    let mut records = DelimitedRecords::new(text, b',', name, budget)?;
    let required_len = key_index.max(value_index) + 1;
    let mut map: HashMap<String, HashSet<String>> = HashMap::new();
    let mut ordinal = 0usize;
    while let Some(record) = records.next()? {
        ordinal += 1;
        if record.len() < required_len {
            return Err(invalid(format!(
                "WHODrug file {name:?} row {ordinal} has fewer than {required_len} columns"
            )));
        }
        let key = record.get(key_index).unwrap_or_default().trim();
        let value = record.get(value_index).unwrap_or_default().trim();
        if key.is_empty() || value.is_empty() {
            continue;
        }
        if map.get(key).is_some_and(|values| values.contains(value)) {
            continue;
        }
        let new_key = !map.contains_key(key);
        scratch.grow(
            ENTRY_BYTES
                .checked_add(value.len())
                .and_then(|bytes| {
                    if new_key {
                        bytes.checked_add(ENTRY_BYTES + key.len())
                    } else {
                        Some(bytes)
                    }
                })
                .ok_or_else(capacity)?,
        )?;
        match map.get_mut(key) {
            Some(values) => {
                values.try_reserve(1).map_err(|_| capacity())?;
                values.insert(value.to_string());
            }
            None => {
                map.try_reserve(1).map_err(|_| capacity())?;
                map.insert(key.to_string(), [value.to_string()].into_iter().collect());
            }
        }
    }
    Ok(map)
}

fn parse_whodrug_version(text: &str) -> Result<(String, WhoDrugFormat, String), EvaluationError> {
    let mut tokens = text.split_whitespace();
    let [
        Some(kind),
        Some(product_type),
        Some(format_text),
        Some(month_text),
        Some(day_field),
        Some(year_text),
    ] = std::array::from_fn(|_| tokens.next())
    else {
        return Err(invalid(format!(
            "WHODrug version text {text:?} does not match the expected format"
        )));
    };
    if kind != "WHODRUG" {
        return Err(invalid(format!(
            "WHODrug version text {text:?} does not match the expected format"
        )));
    }
    if product_type.is_empty()
        || !product_type
            .chars()
            .all(|character| character.is_alphanumeric() || character == '_')
    {
        return Err(invalid(format!(
            "WHODrug version text {text:?} has an invalid product type"
        )));
    }
    let format = match format_text {
        "B3" => WhoDrugFormat::B3,
        "C3" => WhoDrugFormat::C3,
        _ => {
            return Err(invalid(format!(
                "WHODrug version text {text:?} does not identify B3 or C3"
            )));
        }
    };
    let month = match month_text {
        "January" => 1,
        "February" => 2,
        "March" => 3,
        "April" => 4,
        "May" => 5,
        "June" => 6,
        "July" => 7,
        "August" => 8,
        "September" => 9,
        "October" => 10,
        "November" => 11,
        "December" => 12,
        _ => {
            return Err(invalid(format!(
                "WHODrug version text {text:?} has an unknown month"
            )));
        }
    };
    let day_text = day_field.strip_suffix(',').ok_or_else(|| {
        invalid(format!(
            "WHODrug version text {text:?} has an invalid release day"
        ))
    })?;
    if day_text.is_empty() || day_text.len() > 2 || !day_text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid(format!(
            "WHODrug version text {text:?} has an invalid release day"
        )));
    }
    let day: u32 = day_text.parse().map_err(|_| {
        invalid(format!(
            "WHODrug version text {text:?} has an invalid release day"
        ))
    })?;
    if year_text.len() != 4 || !year_text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid(format!(
            "WHODrug version text {text:?} has an invalid release year"
        )));
    }
    let year: i32 = year_text.parse().map_err(|_| {
        invalid(format!(
            "WHODrug version text {text:?} has an invalid release year"
        ))
    })?;
    chrono::NaiveDate::from_ymd_opt(year, month, day).ok_or_else(|| {
        invalid(format!(
            "WHODrug version text {text:?} has an invalid release date"
        ))
    })?;
    Ok((
        product_type.to_string(),
        format,
        format!("{year:04}{month:02}{day:02}"),
    ))
}

fn load_loinc<C: AsRef<[u8]>>(
    files: &[(String, C)],
    distribution_version: Option<&str>,
    permit: &mut WorkingPermit,
    budget: &Budget,
) -> Result<ParsedDictionary, EvaluationError> {
    let candidates: Vec<_> = files
        .iter()
        .filter(|(name, _)| is_loinc_csv_name(name))
        .collect();
    let file = match candidates.as_slice() {
        [] => {
            return Err(invalid(
                "the loinc dictionary requires Loinc.csv or LoincTable/Loinc.csv",
            ));
        }
        [file] => *file,
        _ => {
            return Err(invalid(
                "the loinc dictionary input contains multiple Loinc.csv files",
            ));
        }
    };
    let name = &file.0;
    let mut records = DelimitedRecords::new(utf8(file)?, b',', name, budget)?;
    let (code_column, term_column, status_column, version_column) = {
        let Some(header) = records.next()? else {
            return Err(invalid("Loinc.csv does not contain its header row"));
        };
        let column = |name: &str| {
            header
                .fields()
                .position(|column| column == name)
                .ok_or_else(|| invalid(format!("Loinc.csv does not contain the {name} column")))
        };
        (
            column("LOINC_NUM")?,
            column("COMPONENT")?,
            column("STATUS")?,
            column("VersionLastChanged")?,
        )
    };
    let required_len = [code_column, term_column, status_column, version_column]
        .into_iter()
        .max()
        .expect("four columns")
        + 1;

    let mut rows = Vec::new();
    let mut ordinal = 1usize;
    while let Some(record) = records.next()? {
        ordinal += 1;
        if record.len() < required_len {
            return Err(invalid(format!(
                "Loinc.csv row {ordinal} lacks a required column"
            )));
        }
        let code = record.get(code_column).unwrap_or_default();
        let term = record.get(term_column).unwrap_or_default();
        let status = record.get(status_column).unwrap_or_default();
        let row_version = record.get(version_column).unwrap_or_default();
        let term = (!term.is_empty()).then_some(term);
        reserve_row(
            permit,
            once(code)
                .chain(term)
                .chain(once(status))
                .chain(once(row_version)),
            usize::from(term.is_some()),
        )?;
        let mut row = DictionaryRow::new(
            nullable_field(code),
            term.map(str::to_owned).into_iter().collect(),
        );
        row.status = nullable_field(status);
        row.row_version = nullable_field(row_version);
        push_row(&mut rows, row)?;
    }

    if let Some(version) = distribution_version {
        if version.is_empty() {
            return Err(invalid(
                "the explicit LOINC distribution version must not be empty",
            ));
        }
    }
    let mut report_versions = HashSet::new();
    let mut report_scratch = budget.reserve_working(0)?;
    for (name, _) in files {
        let base = file_name(name);
        if base.starts_with("Loinc_") && base.ends_with("_DifferenceReport.pdf") {
            let version = dotted_version_in_name(base).ok_or_else(|| {
                invalid(format!(
                    "LOINC difference report file {base:?} does not contain a dotted version"
                ))
            })?;
            report_scratch.grow(
                version
                    .len()
                    .checked_add(ENTRY_BYTES)
                    .ok_or_else(capacity)?,
            )?;
            report_versions.insert(version.to_string());
        }
    }
    if report_versions.len() > 1 {
        return Err(invalid(
            "the loinc dictionary input contains conflicting difference report versions",
        ));
    }
    let report_version = report_versions.iter().next().cloned();
    if let (Some(explicit), Some(report)) = (distribution_version, report_version.as_deref()) {
        if explicit != report {
            return Err(invalid(
                "the explicit LOINC distribution version conflicts with the difference report",
            ));
        }
    }

    let stored = distribution_version.map(str::to_string).or(report_version);
    if let Some(version) = &stored {
        permit.grow(version.len())?;
    }
    Ok(ParsedDictionary {
        version: stored,
        rows,
        shape: DictionaryShape::Standard,
    })
}

fn is_loinc_csv_name(path: &str) -> bool {
    path == "Loinc.csv" || path == "LoincTable/Loinc.csv" || path.ends_with("/LoincTable/Loinc.csv")
}

fn dotted_version_in_name(name: &str) -> Option<&str> {
    let bytes = name.as_bytes();
    for start in 0..bytes.len() {
        if !bytes[start].is_ascii_digit() {
            continue;
        }
        let mut end = start;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        let mut dots = 0;
        loop {
            if end >= bytes.len() || bytes[end] != b'.' {
                break;
            }
            let digit_start = end + 1;
            let mut digit_end = digit_start;
            while digit_end < bytes.len() && bytes[digit_end].is_ascii_digit() {
                digit_end += 1;
            }
            if digit_end == digit_start {
                break;
            }
            dots += 1;
            end = digit_end;
        }
        if dots > 0 {
            return Some(&name[start..end]);
        }
    }
    None
}

fn unii_version(name: &str) -> Option<&str> {
    let version = name.strip_prefix("UNII_Records_")?.strip_suffix(".txt")?;
    (!version.is_empty()).then_some(version)
}

fn normalize_path(name: &str) -> String {
    name.replace('\\', "/")
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn utf8<'a, C: AsRef<[u8]>>(file: &'a (String, C)) -> Result<&'a str, EvaluationError> {
    std::str::from_utf8(file.1.as_ref()).map_err(|error| {
        invalid(format!(
            "external dictionary file {:?} is not valid UTF-8: {error}",
            file.0
        ))
    })
}

/// A bounded streaming delimited-file reader: `csv_core` drives the
/// parse — quoted fields, CRLF, and the leading BOM included — while
/// the dequoted byte buffer and field-end positions live in two
/// scratch vectors reserved under `scratch`. Each `next` borrows the
/// buffers, so a record is consumed before the following call.
struct DelimitedRecords<'a> {
    reader: csv_core::Reader,
    input: &'a [u8],
    name: &'a str,
    bytes: Vec<u8>,
    ends: Vec<usize>,
    scratch: WorkingPermit,
}

/// One parsed record borrowing the reader's buffers: the dequoted
/// text plus the end offset of each field within it.
struct DelimitedRecord<'a> {
    text: &'a str,
    ends: &'a [usize],
}

impl<'a> DelimitedRecords<'a> {
    fn new(
        text: &'a str,
        delimiter: u8,
        name: &'a str,
        budget: &Budget,
    ) -> Result<Self, EvaluationError> {
        let mut records = Self {
            reader: csv_core::ReaderBuilder::new().delimiter(delimiter).build(),
            input: text.as_bytes(),
            name,
            bytes: Vec::new(),
            ends: Vec::new(),
            scratch: budget.reserve_working(size_of::<csv_core::Reader>())?,
        };
        // Start small so trivially-sized files never trigger a
        // spurious capacity hit; growth doubles from here.
        records.grow_bytes()?;
        records.grow_ends()?;
        Ok(records)
    }

    /// Parses the next record. `InputEmpty` with an exhausted input
    /// retries per the `csv_core` contract — the reader advances its
    /// final transitions until it reports `End`. Buffer growth is
    /// reserved before the vectors reallocate.
    fn next(&mut self) -> Result<Option<DelimitedRecord<'_>>, EvaluationError> {
        let mut written = 0;
        let mut cols = 0;
        loop {
            let (result, eaten, chars, fields) = self.reader.read_record(
                self.input,
                &mut self.bytes[written..],
                &mut self.ends[cols..],
            );
            self.input = &self.input[eaten..];
            written += chars;
            cols += fields;
            match result {
                ReadRecordResult::Record => {
                    let text = std::str::from_utf8(&self.bytes[..written]).map_err(|_| {
                        invalid(format!(
                            "external dictionary file {:?} produced invalid field text",
                            self.name
                        ))
                    })?;
                    return Ok(Some(DelimitedRecord {
                        text,
                        ends: &self.ends[..cols],
                    }));
                }
                ReadRecordResult::End => return Ok(None),
                ReadRecordResult::InputEmpty => continue,
                ReadRecordResult::OutputFull => self.grow_bytes()?,
                ReadRecordResult::OutputEndsFull => self.grow_ends()?,
            }
        }
    }

    fn grow_bytes(&mut self) -> Result<(), EvaluationError> {
        let additional = self.bytes.len().max(64);
        self.scratch.grow(additional)?;
        self.bytes
            .try_reserve_exact(additional)
            .map_err(|_| capacity())?;
        self.bytes.resize(self.bytes.len() + additional, 0);
        Ok(())
    }

    fn grow_ends(&mut self) -> Result<(), EvaluationError> {
        let additional = self.ends.len().max(8);
        self.scratch.grow(
            additional
                .checked_mul(size_of::<usize>())
                .ok_or_else(capacity)?,
        )?;
        self.ends
            .try_reserve_exact(additional)
            .map_err(|_| capacity())?;
        self.ends.resize(self.ends.len() + additional, 0);
        Ok(())
    }
}

impl<'a> DelimitedRecord<'a> {
    /// The number of fields in this record.
    fn len(&self) -> usize {
        self.ends.len()
    }

    /// Field `index` — sliced between the previous end offset and
    /// this field's end, with a checked UTF-8 boundary. `None` when
    /// the index is out of range.
    fn get(&self, index: usize) -> Option<&'a str> {
        let end = *self.ends.get(index)?;
        let start = index
            .checked_sub(1)
            .map_or(0, |previous| self.ends[previous]);
        self.text.get(start..end)
    }

    /// Iterates the fields in order.
    fn fields(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.ends.iter().enumerate().map(|(index, &end)| {
            let start = index
                .checked_sub(1)
                .map_or(0, |previous| self.ends[previous]);
            &self.text[start..end]
        })
    }
}

fn capacity() -> EvaluationError {
    EvaluationError::CapacityExceeded {
        resource: CapacityResource::WorkingSet,
        needed: usize::MAX,
        limit: usize::MAX,
    }
}

fn invalid(reason: impl Into<String>) -> EvaluationError {
    EvaluationError::InvalidDefinition {
        reason: reason.into(),
    }
}
