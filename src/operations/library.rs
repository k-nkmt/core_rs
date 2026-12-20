//! Standalone CDISC Library queries shared by the rule `Operations`
//! binding and the direct API: domain/custom-domain scalars,
//! class-filtered domain lists, expected/required/permissible variable
//! selection, model column ordering, and the label-referenced
//! attribute scan. Ordered outputs follow the library's `ordinal`
//! (ties keep declaration order); matching is exact — no folding or
//! trimming beyond the domain/class keys.
//!
//! Every list result is a [`StringList`] holding a result-set
//! reservation for its slots and payloads; working scratch covers
//! transient key normalization and the expanded-name dedup set, and
//! both release on drop or failure.

use super::{DISTINCT_ENTRY_OVERHEAD_BYTES, StringList, minus_capacity};
use crate::core::budget::{Budget, ResultPermit, WorkingPermit};
use crate::core::dataset::{DatasetEntry, DatasetKind};
use crate::core::error::{CapacityResource, EvaluationError};
use crate::reference::library::{
    LibraryClass, LibraryDomain, LibraryMetadata, LibraryVariable, observational_class,
    variable_class,
};
use crate::reference::metadata::MetadataInputError;
use arrow_schema::Schema;
use std::collections::HashSet;
use std::mem::size_of;

/// The missing-model error shared by every model-reading operation.
fn missing_model() -> EvaluationError {
    EvaluationError::MissingReference {
        reason: "the operation requires a CDISC Library model that was not provided".to_string(),
    }
}

fn invalid(reason: String) -> EvaluationError {
    EvaluationError::InvalidDefinition { reason }
}

/// An empty result carrying an empty reservation.
fn empty_result(budget: &Budget) -> Result<StringList, EvaluationError> {
    Ok(StringList {
        values: Vec::new(),
        _permit: budget.reserve_result_owned(0)?,
    })
}

/// `domain` is no standard IG domain — the custom-domain flag.
pub fn domain_is_custom(library: &LibraryMetadata, domain: &str) -> bool {
    library.ig().domain(domain).is_none()
}

/// The standard domain's declared label — `None` for a custom domain
/// or a `null`/missing label.
pub fn domain_label<'a>(library: &'a LibraryMetadata, domain: &str) -> Option<&'a str> {
    library
        .ig()
        .domain(domain)
        .and_then(|domain| domain.label.as_deref())
}

/// The IG's domain codes in ordinal order, filtered to the named
/// class when `domain_class` is supplied. The class resolves through
/// the canonical alias (`Special-Purpose` → `SPECIAL PURPOSE`); an
/// unknown class yields an empty list.
pub fn standard_domains(
    library: &LibraryMetadata,
    domain_class: Option<&str>,
    budget: &Budget,
) -> Result<StringList, EvaluationError> {
    let ig = library.ig();
    let selected = match domain_class {
        Some(name) => {
            // The canonicalization inside `class` is a transient
            // lookup key — covered by a scoped scratch.
            let _scratch = budget.reserve_working(name.len())?;
            match ig.class(name) {
                Some(class) => Some(class.name.as_str()),
                None => return empty_result(budget),
            }
        }
        None => None,
    };
    copy_results(
        ig.domains()
            .iter()
            .filter(|domain| selected.is_none_or(|class| domain.class == class))
            .map(|domain| domain.name.as_str()),
        budget,
    )
}

/// Whether the explicitly related parent domain is absent from the
/// standard IG domains.
pub fn related_domain_is_custom(library: &LibraryMetadata, parent_domain: &str) -> bool {
    domain_is_custom(library, parent_domain)
}

/// The IG's domain codes in ordinal order, filtered by an exact class
/// name when supplied. Unlike `standard_domains`, no class-name case or
/// alias normalization applies; an unknown class yields an empty list.
pub fn get_library_class_domains(
    library: &LibraryMetadata,
    domain_class: Option<&str>,
    budget: &Budget,
) -> Result<StringList, EvaluationError> {
    copy_results(
        library
            .ig()
            .domains()
            .iter()
            .filter(|domain| domain_class.is_none_or(|class| domain.class_name == class))
            .map(|domain| domain.name.as_str()),
        budget,
    )
}

/// Every variable declared in the IG, in IG domain order and each
/// domain's variable order, with `--` names expanded against their own
/// domain and later duplicate expanded names suppressed. Model-only
/// variables are not part of this list.
pub fn variable_names(
    library: &LibraryMetadata,
    budget: &Budget,
) -> Result<StringList, EvaluationError> {
    let mut collector = NameCollector::new(budget)?;
    for domain in library.ig().domains() {
        collector.visit(domain.variables(), domain.name.as_str(), |_, _| true)?;
    }
    Ok(collector.finish())
}

/// The target domain's variables whose `role` exactly equals
/// `key_value`, intersected with the submitted Arrow schema. Candidate
/// order and `--` expansion follow the IG-then-model selection shared
/// with the core variable lists: an IG variable shadows a same-named
/// model variable whether or not the IG variable satisfies the filter.
/// Only variables physically present in `schema` are returned, in
/// Library order rather than schema order.
pub fn get_dataset_filtered_variables(
    library: &LibraryMetadata,
    domain: &str,
    dataset_class: Option<&str>,
    schema: &Schema,
    key_name: &str,
    key_value: &str,
    budget: &Budget,
) -> Result<StringList, EvaluationError> {
    if key_name != "role" {
        return Err(invalid(format!(
            "unsupported key_name {key_name:?} — expected \"role\""
        )));
    }
    let mut schema_working = budget.reserve_working(0)?;
    let schema_bytes = schema.fields().iter().try_fold(0usize, |bytes, field| {
        bytes
            .checked_add(field.name().len())
            .and_then(|bytes| bytes.checked_add(DISTINCT_ENTRY_OVERHEAD_BYTES))
            .ok_or_else(|| minus_capacity(CapacityResource::WorkingSet))
    })?;
    schema_working.grow(schema_bytes)?;
    let mut present = HashSet::new();
    present
        .try_reserve(schema.fields().len())
        .map_err(|_| minus_capacity(CapacityResource::WorkingSet))?;
    for field in schema.fields() {
        present.insert(field.name().as_str());
    }

    let mut working = budget.reserve_working(0)?;
    let lookup = resolve(library, domain, dataset_class, &mut working)?;
    if lookup.ig_domain.is_none() && library.model().is_none() {
        return Err(missing_model());
    }
    let select = |variable: &LibraryVariable, expanded: &str| {
        variable.role.as_deref() == Some(key_value) && present.contains(expanded)
    };
    let mut collector = NameCollector::new(budget)?;
    if let Some(ig_domain) = lookup.ig_domain {
        collector.visit(ig_domain.variables(), &lookup.domain_upper, select)?;
    }
    if library.model().is_some() {
        let candidates = model_candidates(&lookup, &mut working)?;
        collector.visit(candidates, &lookup.domain_upper, select)?;
    }
    Ok(collector.finish())
}

/// The library column order for `domain`: observational domains use
/// the model's logical order with IG metadata/extras merged in, while
/// domains without an observational model selection fall back to the
/// IG record's ordinal order. `--`-prefixed names expand against the
/// uppercase domain. An unknown domain yields an empty list.
pub fn get_column_order_from_library(
    library: &LibraryMetadata,
    domain: &str,
    budget: &Budget,
) -> Result<StringList, EvaluationError> {
    let mut working = budget.reserve_working(0)?;
    let mut lookup = resolve(library, domain, None, &mut working)?;
    let Some(ig_domain) = lookup.ig_domain else {
        return empty_result(budget);
    };
    let mut collector = NameCollector::new(budget)?;
    if lookup.selected.is_none() {
        collector.visit(ig_domain.variables(), &lookup.domain_upper, |_, _| true)?;
    } else {
        // For observational classes, generic identifiers/class variables/timing
        // supply the order; the IG supplies metadata and domain-specific extras.
        lookup.model_domain = None;
        let mut merged = model_candidates(&lookup, &mut working)?;
        let ig_variables = ig_domain.variables();
        let additional = ig_variables.len();
        working.grow(
            additional
                .checked_mul(size_of::<&LibraryVariable>())
                .ok_or_else(|| minus_capacity(CapacityResource::WorkingSet))?,
        )?;
        merged
            .try_reserve_exact(additional)
            .map_err(|_| minus_capacity(CapacityResource::WorkingSet))?;
        let domain = lookup.domain_upper.as_str();
        let same_name = |a: &str, b: &str| {
            a == b
                || match (a.strip_prefix("--"), b.strip_prefix("--")) {
                    (Some(suffix), None) => b.strip_prefix(domain) == Some(suffix),
                    (None, Some(suffix)) => a.strip_prefix(domain) == Some(suffix),
                    _ => false,
                }
        };
        for candidate in &mut merged {
            if let Some(variable) = ig_variables
                .iter()
                .find(|v| same_name(&v.name, &candidate.name))
            {
                *candidate = variable;
            }
        }
        for variable in ig_variables {
            if merged.iter().any(|v| same_name(&v.name, &variable.name)) {
                continue;
            }
            let index = match variable.role.as_deref() {
                Some("Identifier") => merged
                    .iter()
                    .filter(|v| v.role.as_deref() == Some("Identifier"))
                    .count(),
                Some("Timing") => merged.len(),
                _ => {
                    merged.len()
                        - merged
                            .iter()
                            .filter(|v| v.role.as_deref() == Some("Timing"))
                            .count()
                }
            };
            merged.insert(index, variable);
        }
        collector.visit(merged, domain, |_, _| true)?;
    }
    Ok(collector.finish())
}

/// The model's variable names in logical order for `domain`: the
/// same-domain model record's variables first, then — when the
/// resolved class is observational — `GENERAL OBSERVATIONS`
/// Identifiers, the selected class's variables (`FINDINGS ABOUT`
/// interleaved into `FINDINGS`), and `GENERAL OBSERVATIONS` Timing
/// roles, deduplicated by expanded name in first-occurrence order.
/// A missing model is [`EvaluationError::MissingReference`]; a
/// domain the model knows nothing about, or a non-observational
/// class without a model domain record, yields an empty list.
pub fn get_model_column_order(
    library: &LibraryMetadata,
    domain: &str,
    dataset_class: Option<&str>,
    budget: &Budget,
) -> Result<StringList, EvaluationError> {
    library.model().ok_or_else(missing_model)?;
    model_variable_list(library, domain, dataset_class, |_, _| true, budget)
}

/// [`get_model_column_order`]'s list filtered to variables whose
/// `role` exactly equals `key_value` — the only adopted filter key.
pub fn get_model_filtered_variables(
    library: &LibraryMetadata,
    domain: &str,
    dataset_class: Option<&str>,
    key_name: &str,
    key_value: &str,
    budget: &Budget,
) -> Result<StringList, EvaluationError> {
    if key_name != "role" {
        return Err(invalid(format!(
            "unsupported key_name {key_name:?} — expected \"role\""
        )));
    }
    library.model().ok_or_else(missing_model)?;
    model_variable_list(
        library,
        domain,
        dataset_class,
        |variable, _| variable.role.as_deref() == Some(key_value),
        budget,
    )
}

/// The parent domain's model column order — the standalone API takes
/// the parent explicitly; SUPP/SQ parent resolution is the rule
/// binding's job.
pub fn get_parent_model_column_order(
    library: &LibraryMetadata,
    parent_domain: &str,
    parent_class: Option<&str>,
    budget: &Budget,
) -> Result<StringList, EvaluationError> {
    get_model_column_order(library, parent_domain, parent_class, budget)
}

/// The variables with `core="Exp"` in the domain's IG record, then
/// any model candidates — IG variables suppress same-named model
/// candidates even when not selected. A missing model is
/// [`EvaluationError::MissingReference`] only when the IG has no
/// such domain; a custom domain with a model but no eligible class
/// yields an empty list.
pub fn expected_variables(
    library: &LibraryMetadata,
    domain: &str,
    dataset_class: Option<&str>,
    budget: &Budget,
) -> Result<StringList, EvaluationError> {
    core_selected_variables(
        library,
        domain,
        dataset_class,
        CoreSelection::Expected,
        budget,
    )
}

/// The variables with `core="Req"` in the domain's IG record, then
/// model candidates — whose missing `core` falls back to the fixed
/// required set `STUDYID`/`USUBJID`/`DOMAIN` plus the expanded
/// `--SEQ`. An explicit `Perm`/`Exp` always wins over the fallback.
/// Same missing-model contract as [`expected_variables`].
pub fn required_variables(
    library: &LibraryMetadata,
    domain: &str,
    dataset_class: Option<&str>,
    budget: &Budget,
) -> Result<StringList, EvaluationError> {
    core_selected_variables(
        library,
        domain,
        dataset_class,
        CoreSelection::Required,
        budget,
    )
}

/// The variables with `core="Perm"` in the domain's IG record, then
/// model candidates, using the same candidate order, class selection,
/// `--` expansion, deduplication, and IG-over-model shadowing as
/// [`expected_variables`] and [`required_variables`]. A missing `core`
/// uses the CDISC default of permissible. Same missing-model contract
/// as [`expected_variables`].
pub fn permissible_variables(
    library: &LibraryMetadata,
    domain: &str,
    dataset_class: Option<&str>,
    budget: &Budget,
) -> Result<StringList, EvaluationError> {
    core_selected_variables(
        library,
        domain,
        dataset_class,
        CoreSelection::Permissible,
        budget,
    )
}

/// The `name` or `role` of every IG variable whose label exactly
/// equals `label` — all IG domains traversed in ordinal order,
/// repeats preserved. A missing label never matches; a selected
/// `role` that's absent contributes nothing.
pub fn label_referenced_variable_metadata(
    library: &LibraryMetadata,
    label: &str,
    attribute_name: &str,
    budget: &Budget,
) -> Result<StringList, EvaluationError> {
    if !matches!(attribute_name, "name" | "role") {
        return Err(invalid(format!(
            "unsupported attribute_name {attribute_name:?} — expected \"name\" or \"role\""
        )));
    }
    copy_results(
        library
            .ig()
            .domains()
            .iter()
            .flat_map(|domain| domain.variables())
            .filter(|variable| variable.label.as_deref() == Some(label))
            .filter_map(|variable| match attribute_name {
                "name" => Some(variable.name.as_str()),
                _ => variable.role.as_deref(),
            }),
        budget,
    )
}

/// The resolved lookup context for one operation: the matched
/// IG/model domain records, the observational class selection (the
/// model classes bound only when a class was selected), and the
/// retained uppercase domain used for `--` expansion.
struct Lookup<'a> {
    ig_domain: Option<&'a LibraryDomain>,
    model_domain: Option<&'a LibraryDomain>,
    selected: Option<&'a LibraryClass>,
    findings: Option<&'a LibraryClass>,
    generic: Option<&'a LibraryClass>,
    domain_upper: String,
}

/// Binds the domain and class records once per operation under
/// `working` — the domain's declared class wins the observational
/// selection (IG first, then model, then the caller's `dataset_class`).
fn resolve<'a>(
    library: &'a LibraryMetadata,
    domain: &str,
    dataset_class: Option<&str>,
    working: &mut WorkingPermit,
) -> Result<Lookup<'a>, EvaluationError> {
    let model = library.model();
    // Two transient domain-key normalizations, the retained
    // `domain_upper`, the class key, and the fixed
    // `FINDINGS`/`GENERAL OBSERVATIONS` lookups.
    working.grow(
        domain
            .len()
            .checked_mul(3)
            .and_then(|bytes| bytes.checked_add(dataset_class.map_or(0, str::len)))
            .and_then(|bytes| bytes.checked_add(64))
            .ok_or_else(|| minus_capacity(CapacityResource::WorkingSet))?,
    )?;
    let supplemental = crate::reference::library::is_supplemental_domain_code(domain);
    let ig_domain = library.ig().domain(domain).or_else(|| {
        supplemental
            .then(|| library.ig().domain("SUPPQUAL"))
            .flatten()
    });
    let model_domain = model.and_then(|model| {
        model
            .domain(domain)
            .or_else(|| supplemental.then(|| model.domain("SUPPQUAL")).flatten())
    });
    let class_name = observational_class(variable_class(ig_domain, model_domain, dataset_class));
    let selected = class_name.and_then(|name| model?.class(name));
    let findings = class_name
        .filter(|name| name.eq_ignore_ascii_case("FINDINGS ABOUT"))
        .and_then(|_| model?.class("FINDINGS"));
    let generic = class_name.and_then(|_| model?.class("GENERAL OBSERVATIONS"));
    let domain_upper = domain.to_ascii_uppercase();
    Ok(Lookup {
        ig_domain,
        model_domain,
        selected,
        findings,
        generic,
        domain_upper,
    })
}

/// The model's candidate variables in the operation's logical order:
/// the same-domain record's variables, then `GENERAL OBSERVATIONS`
/// Identifiers, the selected class's variables (`FINDINGS ABOUT`
/// attributes win duplicates at their `FINDINGS` position, its
/// own-only variables inserted after `FINDINGS`'s first `--TEST`),
/// and `GENERAL OBSERVATIONS` Timing roles. Reserved as one vector
/// of slices — no copied data.
fn model_candidates<'a>(
    lookup: &Lookup<'a>,
    working: &mut WorkingPermit,
) -> Result<Vec<&'a LibraryVariable>, EvaluationError> {
    let slots = lookup
        .model_domain
        .map_or(0, |domain| domain.variables().len())
        .checked_add(lookup.selected.map_or(0, |class| class.variables().len()))
        .and_then(|n| n.checked_add(lookup.findings.map_or(0, |class| class.variables().len())))
        .and_then(|n| n.checked_add(lookup.generic.map_or(0, |class| class.variables().len())))
        .and_then(|n| n.checked_mul(size_of::<&LibraryVariable>()))
        .ok_or_else(|| minus_capacity(CapacityResource::WorkingSet))?;
    working.grow(slots)?;
    let mut candidates: Vec<&LibraryVariable> =
        Vec::with_capacity(slots / size_of::<&LibraryVariable>());
    if let Some(domain) = lookup.model_domain {
        candidates.extend(domain.variables());
    }
    if let Some(generic) = lookup.generic {
        candidates.extend(
            generic
                .variables()
                .iter()
                .filter(|variable| variable.role.as_deref() == Some("Identifier")),
        );
    }
    match (lookup.selected, lookup.findings) {
        (Some(selected), Some(findings)) => {
            // `FINDINGS ABOUT` interleaves into `FINDINGS`: its
            // same-named variable supplies the attributes at each
            // `FINDINGS` position, and its own-only variables append
            // right after `FINDINGS`'s `--TEST` (at the end when no
            // `--TEST` exists) — bounded slices, no segment vector.
            let vars = findings.variables();
            let split = vars
                .iter()
                .position(|variable| variable.name == "--TEST")
                .map_or(vars.len(), |index| index + 1);
            candidates.extend(
                vars[..split]
                    .iter()
                    .map(|variable| selected.variable(&variable.name).unwrap_or(variable)),
            );
            candidates.extend(
                selected
                    .variables()
                    .iter()
                    .filter(|variable| findings.variable(&variable.name).is_none()),
            );
            candidates.extend(
                vars[split..]
                    .iter()
                    .map(|variable| selected.variable(&variable.name).unwrap_or(variable)),
            );
        }
        (Some(selected), None) => candidates.extend(selected.variables()),
        _ => {}
    }
    if let Some(generic) = lookup.generic {
        candidates.extend(
            generic
                .variables()
                .iter()
                .filter(|variable| variable.role.as_deref() == Some("Timing")),
        );
    }
    Ok(candidates)
}

/// The shared collector: expands each candidate's `--` name against
/// `domain_upper`, deduplicates by expanded name — later duplicates
/// are suppressed even when `select` rejects them — and appends the
/// accepted names to `values`. The expansion key lives under a
/// scoped scratch reservation; the retained dedup set is covered by
/// `working`, the result slots and payloads by `result`.
struct NameCollector<'a> {
    seen: HashSet<String>,
    values: Vec<String>,
    budget: &'a Budget,
    working: WorkingPermit,
    result: ResultPermit,
}

impl<'a> NameCollector<'a> {
    fn new(budget: &'a Budget) -> Result<Self, EvaluationError> {
        Ok(Self {
            seen: HashSet::new(),
            values: Vec::new(),
            budget,
            working: budget.reserve_working(0)?,
            result: budget.reserve_result_owned(0)?,
        })
    }

    fn visit<'v>(
        &mut self,
        variables: impl IntoIterator<Item = &'v LibraryVariable>,
        domain_upper: &str,
        mut select: impl FnMut(&LibraryVariable, &str) -> bool,
    ) -> Result<(), EvaluationError> {
        for variable in variables {
            let len = match variable.name.strip_prefix("--") {
                Some(suffix) => domain_upper
                    .len()
                    .checked_add(suffix.len())
                    .ok_or_else(|| minus_capacity(CapacityResource::WorkingSet))?,
                None => variable.name.len(),
            };
            // The expansion key is transient scratch — released when
            // the iteration ends — while the retained dedup entry
            // and result payload charge their own permits.
            let _key_scratch = self.budget.reserve_working(len)?;
            let expanded = match variable.name.strip_prefix("--") {
                Some(suffix) => {
                    let mut expanded = String::with_capacity(domain_upper.len() + suffix.len());
                    expanded.push_str(domain_upper);
                    expanded.push_str(suffix);
                    expanded
                }
                None => variable.name.clone(),
            };
            if self.seen.contains(&expanded) {
                continue;
            }
            self.working.grow(
                len.checked_add(DISTINCT_ENTRY_OVERHEAD_BYTES)
                    .ok_or_else(|| minus_capacity(CapacityResource::WorkingSet))?,
            )?;
            self.seen
                .try_reserve(1)
                .map_err(|_| minus_capacity(CapacityResource::WorkingSet))?;
            if select(variable, &expanded) {
                if self.values.len() == self.values.capacity() {
                    let additional = self.values.capacity().max(4);
                    self.result.grow(
                        additional
                            .checked_mul(size_of::<String>())
                            .ok_or_else(|| minus_capacity(CapacityResource::ResultSet))?,
                    )?;
                    self.values
                        .try_reserve_exact(additional)
                        .map_err(|_| minus_capacity(CapacityResource::ResultSet))?;
                }
                self.result.grow(expanded.len())?;
                self.values.push(expanded.clone());
            }
            self.seen.insert(expanded);
        }
        Ok(())
    }

    fn finish(self) -> StringList {
        StringList {
            values: self.values,
            _permit: self.result,
        }
    }
}

/// Copies borrowed text into a `StringList` — count and payload sum
/// first, one exact reservation, then the copy.
fn copy_results<'a>(
    values: impl Iterator<Item = &'a str> + Clone,
    budget: &Budget,
) -> Result<StringList, EvaluationError> {
    let (count, bytes) = values
        .clone()
        .try_fold((0usize, 0usize), |(count, bytes), value| {
            bytes
                .checked_add(value.len())
                .map(|bytes| (count + 1, bytes))
                .ok_or_else(|| minus_capacity(CapacityResource::ResultSet))
        })?;
    let permit = budget.reserve_result_owned(
        count
            .checked_mul(size_of::<String>())
            .and_then(|slots| slots.checked_add(bytes))
            .ok_or_else(|| minus_capacity(CapacityResource::ResultSet))?,
    )?;
    let mut collected = Vec::with_capacity(count);
    for value in values {
        collected.push(value.to_owned());
    }
    Ok(StringList {
        values: collected,
        _permit: permit,
    })
}

/// `get_model_column_order`/`get_model_filtered_variables` shared
/// body: model candidates deduplicated by expanded name, then `select`.
fn model_variable_list(
    library: &LibraryMetadata,
    domain: &str,
    dataset_class: Option<&str>,
    select: impl Fn(&LibraryVariable, &str) -> bool,
    budget: &Budget,
) -> Result<StringList, EvaluationError> {
    let mut working = budget.reserve_working(0)?;
    let lookup = resolve(library, domain, dataset_class, &mut working)?;
    let candidates = model_candidates(&lookup, &mut working)?;
    let mut collector = NameCollector::new(budget)?;
    collector.visit(candidates, &lookup.domain_upper, select)?;
    Ok(collector.finish())
}

fn ap_model_column_order(
    library: &LibraryMetadata,
    parent: &str,
    budget: &Budget,
) -> Result<StringList, EvaluationError> {
    let model = library.model().ok_or_else(missing_model)?;
    let mut working = budget.reserve_working(0)?;
    let lookup = resolve(library, parent, None, &mut working)?;
    let candidates = model_candidates(&lookup, &mut working)?;
    let mut collector = NameCollector::new(budget)?;
    collector.visit(candidates, &lookup.domain_upper, |_, _| true)?;
    working.grow("Associated Persons".len())?;
    if let Some(class) = model.class("Associated Persons") {
        collector.visit(class.variables(), "AP", |_, _| true)?;
    }
    Ok(collector.finish())
}

/// The core value a core-selected variable list accepts.
#[derive(Debug, Clone, Copy)]
enum CoreSelection {
    /// `core="Exp"`.
    Expected,
    /// `core="Req"`, including the missing-core model fallback set.
    Required,
    /// `core="Perm"`, including the CDISC default that a variable
    /// without `core` is permissible.
    Permissible,
}

impl CoreSelection {
    fn core(self) -> &'static str {
        match self {
            Self::Expected => "Exp",
            Self::Required => "Req",
            Self::Permissible => "Perm",
        }
    }
}

/// `expected_variables`/`required_variables`/`permissible_variables`
/// shared body — IG candidates first, then model candidates. Each
/// selects its exact `core` value on both; `permissible` also applies
/// the CDISC missing-core default, while `required` alone adds its
/// narrower missing-core fallback set on model candidates.
fn core_selected_variables(
    library: &LibraryMetadata,
    domain: &str,
    dataset_class: Option<&str>,
    selection: CoreSelection,
    budget: &Budget,
) -> Result<StringList, EvaluationError> {
    let mut working = budget.reserve_working(0)?;
    let lookup = resolve(library, domain, dataset_class, &mut working)?;
    if lookup.ig_domain.is_none() && library.model().is_none() {
        return Err(missing_model());
    }
    let mut collector = NameCollector::new(budget)?;
    if let Some(ig_domain) = lookup.ig_domain {
        let domain_upper = lookup.domain_upper.as_str();
        collector.visit(ig_domain.variables(), domain_upper, |variable, _| {
            variable.core.as_deref() == Some(selection.core())
                || (variable.core.is_none() && matches!(selection, CoreSelection::Permissible))
        })?;
    }
    if library.model().is_some() {
        let candidates = model_candidates(&lookup, &mut working)?;
        let domain_upper = lookup.domain_upper.as_str();
        collector.visit(
            candidates,
            domain_upper,
            |variable, expanded| match variable.core.as_deref() {
                Some(core) => core == selection.core(),
                None => {
                    matches!(selection, CoreSelection::Permissible)
                        || (matches!(selection, CoreSelection::Required)
                            && (matches!(expanded, "STUDYID" | "USUBJID" | "DOMAIN")
                                || expanded.strip_prefix(domain_upper) == Some("SEQ")))
                }
            },
        )?;
    }
    Ok(collector.finish())
}

/// The rule-`Operations` binding of a Library list query: which of
/// the adopted list operators the item declared. `evaluate` reads
/// the same index as the standalone functions over the entry's
/// declared domain and class — a missing domain is a metadata input
/// failure, not an evaluation error.
#[derive(Debug, Clone)]
pub(crate) enum LibraryListQuery {
    /// `standard_domains` — the one query reading the IG without a
    /// target domain.
    StandardDomains { domain_class: Option<String> },
    /// `expected_variables`.
    ExpectedVariables,
    /// `required_variables`.
    RequiredVariables,
    /// `permissible_variables`.
    PermissibleVariables,
    /// `variable_names` — every variable declared in the IG.
    VariableNames,
    /// `get_dataset_filtered_variables` — `key_name` is `role`.
    DatasetFilteredVariables { role: String },
    /// `get_library_class_domains` — exact class matching over the IG.
    LibraryClassDomains { domain_class: Option<String> },
    /// `get_column_order_from_library`.
    ColumnOrder,
    /// `get_model_column_order`.
    ModelColumnOrder,
    /// `get_parent_model_column_order` — resolves the entry's
    /// `parent_domain` instead of `domain`.
    ParentModelColumnOrder,
    /// `get_model_filtered_variables` — `key_name` is `role`.
    ModelFilteredVariables { role: String },
}

impl LibraryListQuery {
    /// Evaluates the query for `entry`'s declared domain and class —
    /// the entry itself supplies `dataset_class`. `StandardDomains`
    /// is not domain-bound and `ParentModelColumnOrder` resolves
    /// `parent_domain`: neither requires the entry's `domain`
    /// attribute.
    pub(crate) fn evaluate(
        &self,
        library: &LibraryMetadata,
        entry: DatasetEntry<'_>,
        budget: &Budget,
    ) -> Result<StringList, MetadataInputError> {
        if let Self::StandardDomains { domain_class } = self {
            return standard_domains(library, domain_class.as_deref(), budget)
                .map_err(MetadataInputError::Evaluation);
        }
        if matches!(self, Self::VariableNames) {
            return variable_names(library, budget).map_err(MetadataInputError::Evaluation);
        }
        if let Self::LibraryClassDomains { domain_class } = self {
            return get_library_class_domains(library, domain_class.as_deref(), budget)
                .map_err(MetadataInputError::Evaluation);
        }
        // The parent read resolves the entry's `parent_domain` — the
        // `None` class is intentional: the parent IG/model class
        // lookup keys on the parent code, never the child's declared
        // class.
        if matches!(self, Self::ParentModelColumnOrder) {
            let parent = entry
                .parent_domain()
                .filter(|domain| !domain.is_empty())
                .ok_or(MetadataInputError::MissingParentDomain)?;
            return get_parent_model_column_order(library, parent, None, budget)
                .map_err(MetadataInputError::Evaluation);
        }
        let domain = entry
            .domain()
            .filter(|domain| !domain.is_empty())
            .ok_or(MetadataInputError::MissingDomain)?;
        match self {
            Self::ExpectedVariables => expected_variables(library, domain, entry.class(), budget),
            Self::RequiredVariables => required_variables(library, domain, entry.class(), budget),
            Self::PermissibleVariables => {
                permissible_variables(library, domain, entry.class(), budget)
            }
            Self::VariableNames | Self::LibraryClassDomains { .. } => {
                unreachable!("handled before domain resolution")
            }
            Self::DatasetFilteredVariables { role } => {
                let schema = entry.schema().ok_or(MetadataInputError::MissingSchema)?;
                get_dataset_filtered_variables(
                    library,
                    domain,
                    entry.class(),
                    schema,
                    "role",
                    role,
                    budget,
                )
            }
            Self::ColumnOrder => get_column_order_from_library(library, domain, budget),
            Self::ModelColumnOrder => {
                if matches!(
                    entry.kind(),
                    Some(DatasetKind::AssociatedPersons | DatasetKind::AssociatedPersonsSplit)
                ) {
                    let parent = entry
                        .parent_domain()
                        .filter(|domain| !domain.is_empty())
                        .ok_or(MetadataInputError::MissingParentDomain)?;
                    return ap_model_column_order(library, parent, budget)
                        .map_err(MetadataInputError::Evaluation);
                }
                get_model_column_order(library, domain, entry.class(), budget)
            }
            Self::ModelFilteredVariables { role } => {
                get_model_filtered_variables(library, domain, entry.class(), "role", role, budget)
            }
            Self::StandardDomains { .. } | Self::ParentModelColumnOrder => {
                unreachable!("returned above")
            }
        }
        .map_err(MetadataInputError::Evaluation)
    }
}

#[cfg(test)]
#[path = "library_tests.rs"]
mod tests;
