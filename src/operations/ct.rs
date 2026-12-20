//! Standalone CDISC CT package queries shared by the rule
//! `Operations` binding and the direct API: the conditioned
//! codelist-attribute read (`get_codelist_attributes`) and the
//! valid package-date catalog (`valid_codelist_dates`). The caller
//! supplies the selected packages — an explicitly empty array
//! yields an empty list, never a default fetch — and matching is
//! exact: C-codes and submission values compare byte-for-byte, an
//! explicit null condition never equals a stored value, and
//! `Standard Type` folds ASCII case only.
//!
//! Every result is a [`StringList`] holding a result-set
//! reservation for its slots and payloads; the shared
//! [`ordered_difference`] machinery covers first-occurrence
//! deduplication and releases its working reservation on return.

use super::{StringList, minus_capacity, ordered_difference};
use std::mem::size_of;
use std::sync::Arc;

use crate::core::budget::{Budget, WorkingPermit};
use crate::core::error::EvaluationError;
use crate::reference::define_xml::ReferenceData;
use crate::reference::define_xml::{DefineCodelist, DefineMetadata};
use crate::reference::library::{
    CtCodelist, CtMetadata, CtPackageId, CtTerm, checked_add, checked_mul, parse_calendar_date,
};

fn invalid(reason: String) -> EvaluationError {
    EvaluationError::InvalidDefinition { reason }
}

/// The attribute `get_codelist_attributes` selects from each
/// matching codelist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CtAttribute {
    /// Every term's `submissionValue` — the `Term Signification`
    /// key.
    TermSignification,
    /// Every term's `conceptId` — the `Term CCODE` key.
    TermCcode,
    /// The codelist's own `conceptId` — the `Codelist Code` key,
    /// emitted even for a list with no terms.
    CodelistCode,
}

impl CtAttribute {
    /// Parses the declared `ct_attribute` name — the three exact
    /// upstream spellings only.
    ///
    /// # Errors
    ///
    /// [`EvaluationError::InvalidDefinition`] for any other name.
    pub fn parse(name: &str) -> Result<Self, EvaluationError> {
        match name {
            "Term Signification" => Ok(Self::TermSignification),
            "Term CCODE" => Ok(Self::TermCcode),
            "Codelist Code" => Ok(Self::CodelistCode),
            _ => Err(invalid(format!(
                "ct_attribute {name:?} is not an adopted value"
            ))),
        }
    }
}

/// One `ct_conditions` clause. `None` encodes the explicit null
/// literal — distinct from the key's absence — and a condition on a
/// non-nullable field never matches a null.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CtCondition {
    /// `Codelist Code` — the codelist's `conceptId`, exact match.
    CodelistCode(Option<String>),
    /// `Extensible` — the `"Yes"`/`"No"` text to a Boolean; the
    /// explicit null selects lists whose `extensible` is absent.
    Extensible(Option<bool>),
    /// `Standard Type` — the package's standard family, compared
    /// ASCII case-insensitively.
    StandardType(Option<String>),
}

impl CtCondition {
    /// Parses one condition map entry — `name` is the exact key and
    /// `value` `None` the explicit null literal.
    ///
    /// # Errors
    ///
    /// [`EvaluationError::InvalidDefinition`] for an unknown key or
    /// an `Extensible` text other than `"Yes"`/`"No"` — no implicit
    /// truthiness.
    pub fn parse(name: &str, value: Option<&str>) -> Result<Self, EvaluationError> {
        match name {
            "Codelist Code" => Ok(Self::CodelistCode(value.map(str::to_string))),
            "Extensible" => Ok(Self::Extensible(match value {
                None => None,
                Some("Yes") => Some(true),
                Some("No") => Some(false),
                Some(other) => {
                    return Err(invalid(format!(
                        "ct_conditions Extensible {other:?} is not 'Yes' or 'No'"
                    )));
                }
            })),
            "Standard Type" => Ok(Self::StandardType(value.map(str::to_string))),
            _ => Err(invalid(format!(
                "ct_conditions key {name:?} is not an adopted value"
            ))),
        }
    }

    /// Whether `package`'s `codelist` satisfies the clause.
    fn matches(&self, package: &CtMetadata, codelist: &CtCodelist) -> bool {
        match self {
            // A concept id is never null — the explicit null
            // condition matches nothing.
            CtCondition::CodelistCode(code) => code
                .as_ref()
                .is_some_and(|code| codelist.concept_id == *code),
            // `None` selects only an absent/null `extensible`.
            CtCondition::Extensible(expected) => codelist.extensible == *expected,
            CtCondition::StandardType(family) => family.as_ref().is_some_and(|family| {
                package
                    .package()
                    .standard_type()
                    .eq_ignore_ascii_case(family)
            }),
        }
    }
}

/// The codelists satisfying every clause — AND semantics including
/// repeated keys (conflicting values select nothing) — in supplied
/// package order, then document order.
fn matching_codelists<'a>(
    packages: &'a [&'a CtMetadata],
    conditions: &'a [CtCondition],
) -> impl Iterator<Item = (&'a CtMetadata, &'a CtCodelist)> + 'a {
    packages.iter().flat_map(move |package| {
        package
            .codelists()
            .iter()
            .filter(move |codelist| {
                conditions
                    .iter()
                    .all(|condition| condition.matches(package, codelist))
            })
            .map(move |codelist| (*package, codelist))
    })
}

/// The conditioned codelists bearing exactly `code` — the same
/// condition clauses and package order as [`matching_codelists`],
/// resolved through each package's normalized C-code index without
/// scanning terms of unrelated lists. `Clone` because callers scan
/// the match once for metadata and again for terms.
pub(crate) fn matching_codelists_for_code<'a>(
    packages: &'a [&'a CtMetadata],
    conditions: &'a [CtCondition],
    code: &'a str,
) -> impl Iterator<Item = &'a CtCodelist> + Clone + 'a {
    packages.iter().filter_map(move |package| {
        let list = package.codelist(code)?;
        conditions
            .iter()
            .all(|condition| condition.matches(package, list))
            .then_some(list)
    })
}

/// `get_codelist_attributes`: the selected attribute of every
/// codelist satisfying `conditions`, first occurrence deduplicated
/// across packages and lists. `TermSignification`/`TermCcode`
/// flatten every term of every matching list; `CodelistCode`
/// emits one value per matching list — including a list with no
/// terms.
///
/// # Errors
///
/// [`EvaluationError::CapacityExceeded`] when `budget` cannot cover
/// the dedup scratch or the result set.
pub fn get_codelist_attributes(
    packages: &[&CtMetadata],
    attribute: CtAttribute,
    conditions: &[CtCondition],
    budget: &Budget,
) -> Result<StringList, EvaluationError> {
    let lists = matching_codelists(packages, conditions);
    match attribute {
        CtAttribute::TermSignification => ordered_difference(
            lists.flat_map(|(_, codelist)| {
                codelist
                    .terms()
                    .iter()
                    .map(|term| term.submission_value.as_str())
            }),
            std::iter::empty(),
            true,
            budget,
        ),
        CtAttribute::TermCcode => ordered_difference(
            lists.flat_map(|(_, codelist)| {
                codelist.terms().iter().map(|term| term.concept_id.as_str())
            }),
            std::iter::empty(),
            true,
            budget,
        ),
        CtAttribute::CodelistCode => ordered_difference(
            lists.map(|(_, codelist)| codelist.concept_id.as_str()),
            std::iter::empty(),
            true,
            budget,
        ),
    }
}

/// The level a `codelist_terms` read projects — the upstream
/// `level` key's two adopted spellings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodelistLevel {
    /// One value per matching codelist itself.
    Codelist,
    /// Every term of every matching codelist.
    Term,
}

impl CodelistLevel {
    /// Parses the declared `level` name — the two exact upstream
    /// spellings only.
    ///
    /// # Errors
    ///
    /// [`EvaluationError::InvalidDefinition`] for any other name.
    pub fn parse(name: &str) -> Result<Self, EvaluationError> {
        match name {
            "codelist" => Ok(Self::Codelist),
            "term" => Ok(Self::Term),
            _ => Err(invalid(format!("level {name:?} is not an adopted value"))),
        }
    }
}

/// The value kind a `codelist_terms` read returns — the upstream
/// `returntype` key's two adopted spellings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodelistReturnType {
    /// NCI C-codes (`conceptId`).
    Code,
    /// CDISC submission values.
    Value,
}

impl CodelistReturnType {
    /// Parses the declared `returntype` name — the two exact
    /// upstream spellings only.
    ///
    /// # Errors
    ///
    /// [`EvaluationError::InvalidDefinition`] for any other name.
    pub fn parse(name: &str) -> Result<Self, EvaluationError> {
        match name {
            "code" => Ok(Self::Code),
            "value" => Ok(Self::Value),
            _ => Err(invalid(format!(
                "returntype {name:?} is not an adopted value"
            ))),
        }
    }
}

/// The one codelist of `package` matching `name` under the
/// operation's comparison — ASCII case-insensitive for
/// `codelist_terms`, byte-exact for `codelist_extensible`.
///
/// # Errors
///
/// [`EvaluationError::MissingReference`] when no list matches;
/// [`EvaluationError::UnresolvedReference`] when several distinct
/// lists match under the comparison.
fn single_named_codelist<'a>(
    package: &'a CtMetadata,
    name: &str,
    case_insensitive: bool,
) -> Result<&'a CtCodelist, EvaluationError> {
    let mut matches = package.codelists().iter().filter(|codelist| {
        if case_insensitive {
            codelist.submission_value.eq_ignore_ascii_case(name)
        } else {
            codelist.submission_value == name
        }
    });
    let Some(first) = matches.next() else {
        return Err(EvaluationError::MissingReference {
            reason: format!(
                "codelist {name:?} is not in CT package {:?}",
                package.package_id()
            ),
        });
    };
    if matches.next().is_some() {
        return Err(EvaluationError::UnresolvedReference {
            reason: format!(
                "CT package {:?} carries several codelists named {name:?}",
                package.package_id()
            ),
        });
    }
    Ok(first)
}

/// `codelist_terms`: the term or codelist values of the named
/// codelists in one fixed package. Names are submission values
/// matched ASCII case-insensitively; the result keeps the request
/// order, each list's declaration order, and every duplicate value
/// — no deduplication. The four adopted combinations are `level`
/// `codelist`/`term` by `returntype` `code`/`value`: a codelist
/// level emits one value per list (empty-term lists included), a
/// term level flattens every term.
///
/// # Errors
///
/// [`EvaluationError::InvalidDefinition`] for an empty `codelists`
/// list; [`EvaluationError::MissingReference`] for a name no list
/// carries; [`EvaluationError::UnresolvedReference`] when several
/// lists share one name under the comparison;
/// [`EvaluationError::CapacityExceeded`] when `budget` cannot cover
/// the resolution scratch or the result set.
pub fn codelist_terms(
    package: &CtMetadata,
    codelists: &[String],
    level: CodelistLevel,
    returntype: CodelistReturnType,
    budget: &Budget,
) -> Result<StringList, EvaluationError> {
    if codelists.is_empty() {
        return Err(invalid(
            "the codelist_terms operation requires a non-empty codelists list".to_string(),
        ));
    }
    let _resolution =
        budget.reserve_working(checked_mul(codelists.len(), size_of::<&CtCodelist>())?)?;
    let mut lists = Vec::with_capacity(codelists.len());
    for name in codelists {
        lists.push(single_named_codelist(package, name, true)?);
    }
    fn pick_term<'a>(term: &'a CtTerm, returntype: CodelistReturnType) -> &'a str {
        match returntype {
            CodelistReturnType::Code => term.concept_id.as_str(),
            CodelistReturnType::Value => term.submission_value.as_str(),
        }
    }
    fn pick_list<'a>(codelist: &'a CtCodelist, returntype: CodelistReturnType) -> &'a str {
        match returntype {
            CodelistReturnType::Code => codelist.concept_id.as_str(),
            CodelistReturnType::Value => codelist.submission_value.as_str(),
        }
    }
    let mut count = 0usize;
    let mut bytes = 0usize;
    for list in &lists {
        match level {
            CodelistLevel::Codelist => {
                count = count.checked_add(1).ok_or_else(|| {
                    minus_capacity(crate::core::error::CapacityResource::ResultSet)
                })?;
                bytes = checked_add(bytes, pick_list(list, returntype).len())?;
            }
            CodelistLevel::Term => {
                for term in list.terms() {
                    count = count.checked_add(1).ok_or_else(|| {
                        minus_capacity(crate::core::error::CapacityResource::ResultSet)
                    })?;
                    bytes = checked_add(bytes, pick_term(term, returntype).len())?;
                }
            }
        }
    }
    let permit = budget.reserve_result_owned(
        count
            .checked_mul(size_of::<String>())
            .and_then(|slots| slots.checked_add(bytes))
            .ok_or_else(|| minus_capacity(crate::core::error::CapacityResource::ResultSet))?,
    )?;
    let mut values = Vec::with_capacity(count);
    for list in &lists {
        match level {
            CodelistLevel::Codelist => values.push(pick_list(list, returntype).to_owned()),
            CodelistLevel::Term => {
                for term in list.terms() {
                    values.push(pick_term(term, returntype).to_owned());
                }
            }
        }
    }
    Ok(StringList {
        values,
        _permit: permit,
    })
}

/// `codelist_extensible`: whether the named codelist of one fixed
/// package is extensible. The name is a submission value matched
/// byte-for-byte; the result is `Some` of the declared flag, or
/// `None` when the list's `extensible` attribute is absent — a
/// typed null, distinct from `false`.
///
/// # Errors
///
/// [`EvaluationError::MissingReference`] for a name no list
/// carries; [`EvaluationError::UnresolvedReference`] when several
/// lists share the exact name.
pub fn codelist_extensible(
    package: &CtMetadata,
    codelist: &str,
) -> Result<Option<bool>, EvaluationError> {
    Ok(single_named_codelist(package, codelist, false)?.extensible)
}

/// The single fixed package body the `codelist_terms`/
/// `codelist_extensible` rule binding reads: the operation's
/// declared `ct_packages` id when given — `MissingReference` when
/// no loaded body carries it — otherwise the caller's one provided
/// package. No package at all is `MissingReference`; several
/// provided packages without a declared id are
/// `UnresolvedReference`, since nothing decides one version.
pub(crate) fn select_single_ct_body<'a>(
    declared: Option<&CtPackageId>,
    references: &'a ReferenceData,
) -> Result<&'a CtMetadata, EvaluationError> {
    let loaded = references.ct_packages();
    if let Some(id) = declared {
        return loaded
            .iter()
            .find(|item| item.package() == id)
            .map(Arc::as_ref)
            .ok_or_else(|| missing_package(&id.canonical()));
    }
    match loaded {
        [] => Err(EvaluationError::MissingReference {
            reason: "no CT package was provided".to_owned(),
        }),
        [package] => Ok(Arc::as_ref(package)),
        _ => Err(EvaluationError::UnresolvedReference {
            reason: "several CT packages were provided; declare exactly one in ct_packages"
                .to_owned(),
        }),
    }
}

/// Maps the running standard to its CT family — the `*IG` product
/// names fold to their family; anything else is already a family
/// name and folds by case only.
fn default_family(standard: &str) -> String {
    let lowered = standard.to_ascii_lowercase();
    match lowered.as_str() {
        "sdtmig" => "sdtm".to_string(),
        "sendig" => "send".to_string(),
        "cdashig" => "cdash".to_string(),
        "adamig" => "adam".to_string(),
        _ => lowered,
    }
}

/// `valid_codelist_dates`: the deduplicated, chronologically sorted
/// publication dates of the packages whose family is selected —
/// `package_types` when given (an explicitly empty list selects
/// nothing), otherwise the running `standard` mapped to its family.
/// Dates are canonical `YYYY-MM-DD`, so the byte sort is
/// chronological.
///
/// # Errors
///
/// [`EvaluationError::MissingReference`] when neither a standard
/// nor package types are supplied;
/// [`EvaluationError::CapacityExceeded`] when `budget` cannot cover
/// the result set.
pub fn valid_codelist_dates(
    packages: &[CtPackageId],
    standard: Option<&str>,
    package_types: Option<&[String]>,
    budget: &Budget,
) -> Result<StringList, EvaluationError> {
    let families: Vec<String> = match package_types {
        Some(types) => types
            .iter()
            .map(|family| family.to_ascii_lowercase())
            .collect(),
        None => vec![default_family(standard.ok_or_else(|| {
            EvaluationError::MissingReference {
                reason:
                    "the valid_codelist_dates operation requires a standard or CT package types"
                        .to_string(),
            }
        })?)],
    };
    let mut result = ordered_difference(
        packages
            .iter()
            .filter(|package| {
                families
                    .iter()
                    .any(|family| package.standard_type().eq_ignore_ascii_case(family))
            })
            .map(|package| package.date()),
        std::iter::empty(),
        true,
        budget,
    )?;
    result.values.sort_unstable();
    Ok(result)
}

/// One extension term's test against one CT term — the upstream
/// `define_extended_terms_in_ct` matching: exact submission value,
/// each `;`-split/space-trimmed synonym part, or — when the term's
/// submission value itself carries `;` — every trimmed extension
/// subpart occurring as a *whole* trimmed submission subpart. `equal`
/// folds Unicode case only under case-insensitive matching.
fn matches_extension(term: &CtTerm, extension: &str, case_sensitive: bool) -> bool {
    let equal = |lhs: &str, rhs: &str| {
        if case_sensitive {
            lhs == rhs
        } else {
            lhs.chars()
                .flat_map(char::to_uppercase)
                .eq(rhs.chars().flat_map(char::to_uppercase))
        }
    };
    if equal(&term.submission_value, extension)
        || term
            .synonyms
            .iter()
            .flat_map(|synonym| synonym.split(';'))
            .any(|part| equal(part.trim_matches(' '), extension))
    {
        return true;
    }
    term.submission_value.contains(';')
        && extension.split(';').all(|part| {
            term.submission_value
                .split(';')
                .any(|candidate| equal(part.trim_matches(' '), candidate.trim_matches(' ')))
        })
}

/// `define_extended_terms_in_ct`: the sorted, deduplicated
/// `"<list name> (<list C-code>): <extension>"` strings for every
/// Define `def:ExtendedValue="Yes"` term whose C-coded CT list —
/// in the provided packages only — holds a matching term. Matching
/// is `matches_extension`: exact submission value, a `;`-split and
/// space-trimmed synonym part, or the whole-subpart form for a
/// combined submission value. Blank coded values and codelists
/// lacking `Name` or an NCI `Alias` C-code contribute nothing.
/// Case-insensitive matching folds Unicode uppercase without
/// allocation; spaces trim ASCII `' '` only.
///
/// # Errors
///
/// [`EvaluationError::CapacityExceeded`] when `budget` cannot cover
/// the result set.
pub fn define_extended_terms_in_ct(
    define: &DefineMetadata,
    packages: &[&CtMetadata],
    case_sensitive: bool,
    budget: &Budget,
) -> Result<StringList, EvaluationError> {
    let mut values = Vec::new();
    let mut permit = budget.reserve_result_owned(0)?;
    for codelist in define.codelists() {
        let (Some(name), Some(code)) = (codelist.name(), codelist.ccode()) else {
            continue;
        };
        for item in codelist.items() {
            if !item.is_extended() || item.coded_value().is_empty() {
                continue;
            }
            let extension = item.coded_value();
            let matched = packages.iter().any(|package| {
                package.codelist(code).is_some_and(|list| {
                    list.terms()
                        .iter()
                        .any(|term| matches_extension(term, extension, case_sensitive))
                })
            });
            if !matched {
                continue;
            }
            // `" ("` + `"): "` — five literal bytes around the three
            // payloads — reserved before the formatting allocates.
            if values.len() == values.capacity() {
                let additional = values.capacity().max(4);
                permit.grow(checked_mul(size_of::<String>(), additional)?)?;
                values
                    .try_reserve_exact(additional)
                    .map_err(|_| minus_capacity(crate::core::error::CapacityResource::ResultSet))?;
            }
            let bytes = name
                .len()
                .checked_add(code.len())
                .and_then(|bytes| bytes.checked_add(extension.len()))
                .and_then(|bytes| bytes.checked_add(5))
                .ok_or_else(|| minus_capacity(crate::core::error::CapacityResource::ResultSet))?;
            permit.grow(bytes)?;
            values.push(format!("{name} ({code}): {extension}"));
        }
    }
    // Exact byte sort; duplicates stay conservatively charged until
    // the result drops.
    values.sort_unstable();
    values.dedup();
    Ok(StringList {
        values,
        _permit: permit,
    })
}

/// `define_extensible_codelists`: the `CodedValue`s of
/// `def:ExtendedValue="Yes"` terms in the Define document's named,
/// NCI-coded codelists. Names compare ASCII case-insensitively. A
/// sole `ALL` request walks every eligible codelist in document
/// order; named requests keep the request order, each list's
/// declaration order, and duplicate values. Empty coded values are
/// retained as values.
///
/// # Errors
///
/// [`EvaluationError::InvalidDefinition`] for an empty request or
/// `ALL` mixed with other names; [`EvaluationError::MissingReference`]
/// for a requested name without matching extended terms;
/// [`EvaluationError::UnresolvedReference`] when several eligible
/// codelists carry the same requested name;
/// [`EvaluationError::CapacityExceeded`] when `budget` cannot cover
/// the result set.
pub fn define_extensible_codelists(
    define: &DefineMetadata,
    codelists: &[String],
    budget: &Budget,
) -> Result<StringList, EvaluationError> {
    if codelists.is_empty() {
        return Err(invalid(
            "the define_extensible_codelists operation requires a non-empty codelists list"
                .to_string(),
        ));
    }
    let all_count = codelists
        .iter()
        .filter(|name| name.as_str() == "ALL")
        .count();
    if all_count > 0 && codelists.len() > 1 {
        return Err(invalid(
            "define_extensible_codelists does not accept ALL together with named codelists"
                .to_string(),
        ));
    }
    fn eligible(codelist: &&DefineCodelist) -> bool {
        codelist.name().is_some() && codelist.ccode().is_some()
    }
    let selection_capacity = if all_count == 1 {
        define.codelists().len()
    } else {
        codelists.len()
    };
    let _selection = budget.reserve_working(checked_mul(
        selection_capacity,
        size_of::<&DefineCodelist>(),
    )?)?;
    let mut selected = Vec::with_capacity(selection_capacity);
    if all_count == 1 {
        selected.extend(define.codelists().iter().filter(eligible));
    } else {
        for request in codelists {
            let mut matches = define
                .codelists()
                .iter()
                .filter(eligible)
                .filter(|codelist| {
                    codelist
                        .name()
                        .is_some_and(|name| name.eq_ignore_ascii_case(request))
                });
            let Some(codelist) = matches.next() else {
                return Err(EvaluationError::MissingReference {
                    reason: format!("Define-XML carries no named, NCI-coded codelist {request:?}"),
                });
            };
            if matches.next().is_some() {
                return Err(EvaluationError::UnresolvedReference {
                    reason: format!(
                        "Define-XML carries several named, NCI-coded codelists {request:?}"
                    ),
                });
            }
            if !codelist.items().iter().any(|item| item.is_extended()) {
                return Err(EvaluationError::MissingReference {
                    reason: format!("Define-XML codelist {request:?} declares no extended terms"),
                });
            }
            selected.push(codelist);
        }
    }
    let mut count = 0usize;
    let mut bytes = 0usize;
    for codelist in &selected {
        for item in codelist.items() {
            if !item.is_extended() {
                continue;
            }
            count = count
                .checked_add(1)
                .ok_or_else(|| minus_capacity(crate::core::error::CapacityResource::ResultSet))?;
            bytes = checked_add(bytes, item.coded_value().len())?;
        }
    }
    let permit = budget.reserve_result_owned(
        count
            .checked_mul(size_of::<String>())
            .and_then(|slots| slots.checked_add(bytes))
            .ok_or_else(|| minus_capacity(crate::core::error::CapacityResource::ResultSet))?,
    )?;
    let mut values = Vec::with_capacity(count);
    for codelist in &selected {
        for item in codelist.items() {
            if item.is_extended() {
                values.push(item.coded_value().to_owned());
            }
        }
    }
    Ok(StringList {
        values,
        _permit: permit,
    })
}

/// A fixed CT version declared on a rule operation — an exact
/// package id or a bare canonical date selecting every loaded
/// package published on it. A dataset column token is not a fixed
/// version; the rule decoder rejects that dynamic shape separately.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FixedCtVersion {
    Package(CtPackageId),
    Date(String),
}

impl FixedCtVersion {
    /// Parses `text` as an exact `...ct-YYYY-MM-DD` package id or a
    /// bare canonical calendar date.
    pub(crate) fn parse(text: &str) -> Result<Self, EvaluationError> {
        if let Ok(package) = CtPackageId::parse(text) {
            return Ok(Self::Package(package));
        }
        if parse_calendar_date(text).is_some() {
            return Ok(Self::Date(text.to_owned()));
        }
        Err(invalid(format!("unknown CT version {text:?}")))
    }
}

/// A rule-bound CT list query — the conditioned attribute
/// extraction over selected package bodies or the catalog date
/// list, resolved against [`ReferenceData`] rather than direct
/// arguments.
#[derive(Debug, Clone)]
pub(crate) enum CtListQuery {
    Attributes {
        attribute: CtAttribute,
        conditions: Vec<CtCondition>,
        /// `ct_packages` — explicit package ids, overridden by the
        /// runtime's selected packages when declared.
        packages: Option<Vec<CtPackageId>>,
        /// `version`/`ct_version` — one fixed package id or bare
        /// date, used only when no id selection is in play.
        version: Option<FixedCtVersion>,
    },
    ValidDates {
        package_types: Option<Vec<String>>,
    },
}

fn missing_package(text: &str) -> EvaluationError {
    EvaluationError::MissingReference {
        reason: format!("CT package {text:?} was not provided"),
    }
}

impl CtListQuery {
    /// Checks a table-independent query's reference selection without scanning terms.
    pub(crate) fn preflight(
        &self,
        references: &ReferenceData,
        budget: &Budget,
        target_entry: Option<crate::DatasetEntry<'_>>,
    ) -> Result<(), EvaluationError> {
        match self {
            Self::ValidDates { package_types } => {
                Self::date_catalog(references)?;
                if package_types.is_none() {
                    self.standard_product(references, target_entry)?;
                }
                Ok(())
            }
            Self::Attributes { .. } => self
                .evaluate_attribute_bodies(references, budget)
                .map(|_| ()),
        }
    }

    /// The standard product `valid_codelist_dates` reads — the
    /// target table's Define-selected IG when a target exists,
    /// otherwise the default library.
    fn standard_product<'a>(
        &self,
        references: &'a ReferenceData,
        target_entry: Option<crate::DatasetEntry<'_>>,
    ) -> Result<&'a str, EvaluationError> {
        let resolution =
            match target_entry {
                Some(entry) => crate::reference::metadata::table_library(entry, references)
                    .map_err(|error| EvaluationError::MissingReference {
                        reason: error.to_string(),
                    })?,
                None => match references.library() {
                    Some(library) => crate::reference::metadata::TableLibrary::Resolved(library),
                    None => crate::reference::metadata::TableLibrary::MissingDefault,
                },
            };
        resolution
            .get()
            .map(|library| library.ig().product())
            .ok_or_else(|| EvaluationError::MissingReference {
                reason: match &resolution {
                    crate::reference::metadata::TableLibrary::MissingReferenced { .. } => {
                        resolution
                            .missing_message()
                            .expect("a missing reference has a message")
                    }
                    _ => {
                        "the valid_codelist_dates operation requires a standard or CT package types"
                            .to_string()
                    }
                },
            })
    }

    fn date_catalog(references: &ReferenceData) -> Result<&[CtPackageId], EvaluationError> {
        references
            .ct_catalog()
            .ok_or_else(|| EvaluationError::MissingReference {
                reason: "a CT package ID catalog was not provided".to_owned(),
            })
    }

    /// Resolves the declared selection against `references` and
    /// evaluates the query. Selection precedence is the runtime's
    /// selected package ids, then the operation's `ct_packages`,
    /// then its fixed `version`, then every loaded body; any missing
    /// requested package is `MissingReference`, never a fallback.
    /// The catalog feeds `valid_codelist_dates` only — it never
    /// rescues a missing body.
    pub(crate) fn evaluate(
        &self,
        references: &ReferenceData,
        budget: &Budget,
        target_entry: Option<crate::DatasetEntry<'_>>,
    ) -> Result<StringList, EvaluationError> {
        match self {
            Self::ValidDates { package_types } => {
                let catalog = Self::date_catalog(references)?;
                let standard = if package_types.is_none() {
                    Some(self.standard_product(references, target_entry)?)
                } else {
                    None
                };
                valid_codelist_dates(catalog, standard, package_types.as_deref(), budget)
            }
            Self::Attributes {
                attribute,
                conditions,
                packages,
                version,
            } => attributes_with_selection(
                *attribute,
                conditions,
                references.selected_ct_packages().or(packages.as_deref()),
                version.as_ref(),
                references,
                budget,
            ),
        }
    }

    /// The bodies an `Attributes` query resolves under the same
    /// precedence as [`evaluate`][Self::evaluate] — for callers
    /// that scan the conditioned codelists themselves (the Value
    /// Check against Library Metadata projection) rather than
    /// collecting one attribute.
    ///
    /// # Errors
    ///
    /// [`EvaluationError::MissingReference`] for an unloaded selected
    /// package or no CT input at all.
    pub(crate) fn evaluate_attribute_bodies<'a>(
        &self,
        references: &'a ReferenceData,
        budget: &Budget,
    ) -> Result<(Vec<&'a CtMetadata>, WorkingPermit), EvaluationError> {
        let Self::Attributes {
            packages, version, ..
        } = self
        else {
            return Err(EvaluationError::InvalidDefinition {
                reason: "evaluate_attribute_bodies requires a get_codelist_attributes query"
                    .to_string(),
            });
        };
        select_attribute_bodies(
            references.selected_ct_packages().or(packages.as_deref()),
            version.as_ref(),
            references,
            budget,
        )
    }

    /// Evaluates the query for one row's version cell, returning a
    /// result only when the cell names a registered package — the
    /// exact publication date or a full package id compared without
    /// allocation through [`CtPackageId::matches_version`]. `None`
    /// when no loaded package registers the key (the caller falls
    /// back to the explicit selection).
    ///
    /// # Errors
    ///
    /// Capacity errors only — a missing package reports `None`, not
    /// an error.
    pub(crate) fn evaluate_for_row_key(
        &self,
        key: &str,
        references: &ReferenceData,
        budget: &Budget,
    ) -> Result<Option<StringList>, EvaluationError> {
        match self {
            Self::Attributes {
                attribute,
                conditions,
                ..
            } => {
                let loaded = references.ct_packages();
                if !loaded
                    .iter()
                    .any(|item| item.package().matches_version(key))
                {
                    return Ok(None);
                }
                let _refs_permit =
                    budget.reserve_working(checked_mul(loaded.len(), size_of::<&CtMetadata>())?)?;
                let selected: Vec<&CtMetadata> = loaded
                    .iter()
                    .filter(|item| item.package().matches_version(key))
                    .map(Arc::as_ref)
                    .collect();
                get_codelist_attributes(&selected, *attribute, conditions, budget).map(Some)
            }
            Self::ValidDates { .. } => {
                unreachable!("a row-keyed query only wraps get_codelist_attributes")
            }
        }
    }

    /// The shared fallback result for rows whose version cell did
    /// not register — the caller's selected CT packages or the
    /// query's `ct_packages`; `None` when neither exists (never
    /// defaulting to every loaded package).
    ///
    /// # Errors
    ///
    /// [`EvaluationError::MissingReference`] when the selection
    /// names a package with no loaded body.
    pub(crate) fn evaluate_row_fallback(
        &self,
        references: &ReferenceData,
        budget: &Budget,
    ) -> Result<Option<StringList>, EvaluationError> {
        match self {
            Self::Attributes {
                attribute,
                conditions,
                packages,
                ..
            } => {
                let ids = references.selected_ct_packages().or(packages.as_deref());
                match ids {
                    Some(ids) => attributes_with_selection(
                        *attribute,
                        conditions,
                        Some(ids),
                        None,
                        references,
                        budget,
                    )
                    .map(Some),
                    None => Ok(None),
                }
            }
            Self::ValidDates { .. } => {
                unreachable!("a row-keyed query only wraps get_codelist_attributes")
            }
        }
    }
}

/// Resolves the `get_codelist_attributes` package selection — the
/// explicitly selected ids, a fixed `version`, or every loaded
/// package — then runs the direct query. `selected` wins over
/// `fixed`.
///
/// # Errors
///
/// [`EvaluationError::MissingReference`] for a requested package
/// with no loaded body and when no selection applies and no CT
/// package was loaded.
fn attributes_with_selection(
    attribute: CtAttribute,
    conditions: &[CtCondition],
    selected: Option<&[CtPackageId]>,
    fixed: Option<&FixedCtVersion>,
    references: &ReferenceData,
    budget: &Budget,
) -> Result<StringList, EvaluationError> {
    let (bodies, _permit) = select_attribute_bodies(selected, fixed, references, budget)?;
    get_codelist_attributes(&bodies, attribute, conditions, budget)
}

/// The package bodies an `Attributes` selection resolves, in
/// precedence order: an explicit id selection (runtime
/// `selected_ct_packages` first, then the operation's `ct_packages`)
/// — every id `MissingReference` when unloaded — then the fixed
/// `version` filter, then every loaded body. The returned permit
/// covers the reference vector itself.
/// The runtime-selected CT package bodies for a whole-submission
/// check: the declared `selected_ct_packages` selection — an
/// explicitly empty selection resolving no bodies — or every loaded
/// body when unselected. No loaded package at all (a catalog without
/// bodies included) is a missing reference, as is a selected id that
/// was never loaded.
pub(crate) fn select_study_ct_bodies<'a>(
    references: &'a ReferenceData,
    budget: &Budget,
) -> Result<(Vec<&'a CtMetadata>, WorkingPermit), EvaluationError> {
    if references.ct_packages().is_empty() {
        return Err(EvaluationError::MissingReference {
            reason: "no CT package was provided".to_owned(),
        });
    }
    select_attribute_bodies(references.selected_ct_packages(), None, references, budget)
}

fn select_attribute_bodies<'a>(
    selected: Option<&[CtPackageId]>,
    fixed: Option<&FixedCtVersion>,
    references: &'a ReferenceData,
    budget: &Budget,
) -> Result<(Vec<&'a CtMetadata>, WorkingPermit), EvaluationError> {
    let loaded = references.ct_packages();
    if let Some(ids) = selected {
        let permit = budget.reserve_working(checked_mul(ids.len(), size_of::<&CtMetadata>())?)?;
        let bodies = ids
            .iter()
            .map(|id| {
                loaded
                    .iter()
                    .find(|item| item.package() == id)
                    .map(Arc::as_ref)
                    .ok_or_else(|| missing_package(&id.canonical()))
            })
            .collect::<Result<_, _>>()?;
        return Ok((bodies, permit));
    }
    if let Some(version) = fixed {
        match version {
            FixedCtVersion::Package(id) => {
                let permit = budget.reserve_working(size_of::<&CtMetadata>())?;
                return Ok((
                    vec![
                        loaded
                            .iter()
                            .find(|item| item.package() == id)
                            .map(Arc::as_ref)
                            .ok_or_else(|| missing_package(&id.canonical()))?,
                    ],
                    permit,
                ));
            }
            FixedCtVersion::Date(date) => {
                let permit =
                    budget.reserve_working(checked_mul(loaded.len(), size_of::<&CtMetadata>())?)?;
                let bodies: Vec<&CtMetadata> = loaded
                    .iter()
                    .filter(|item| item.package().date() == date.as_str())
                    .map(Arc::as_ref)
                    .collect();
                if bodies.is_empty() {
                    return Err(EvaluationError::MissingReference {
                        reason: format!("no CT package with date {date:?} was provided"),
                    });
                }
                return Ok((bodies, permit));
            }
        }
    }
    if loaded.is_empty() {
        return Err(EvaluationError::MissingReference {
            reason: "no CT package was provided".to_owned(),
        });
    }
    let permit = budget.reserve_working(checked_mul(loaded.len(), size_of::<&CtMetadata>())?)?;
    Ok((loaded.iter().map(Arc::as_ref).collect(), permit))
}
