//! `Scope.Use Case` applicability under a caller-declared standard
//! context.
//!
//! `Use Case` only constrains a TIG evaluation: the caller declares
//! the run's substandard through [`ScopeContext`], and each domain
//! token then applies to the pinned per-substandard domain lists.
//! The default context is non-TIG — `Use Case` never filters.

use crate::core::dataset::{DatasetEntry, DatasetKind};

/// `Dataset` enum literals from the pinned `CORE-base.json` that are
/// fixed pattern selectors, not plain exact names, together with the
/// guide's derived-property keywords (`SQ--`, `SPLIT DATASETS`,
/// `AP SPLIT DATASETS`). `ALL` is handled separately as the universal
/// marker.
pub(crate) const DERIVED_DOMAIN_SELECTORS: &[&str] = &[
    "AP SPLIT DATASETS",
    "AP--",
    "SPLIT DATASETS",
    "SQ--",
    "SUPP--",
];

/// The TIG substandard a [`ScopeContext::tig`] context declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TigSubstandard {
    /// `SDTM` — the TIG's SDTM substandard.
    Sdtm,
    /// `SEND` — the TIG's SEND substandard.
    Send,
    /// `ADaM` — the TIG's ADaM substandard.
    Adam,
    /// `CDaSH` — the TIG's CDaSH substandard.
    Cdash,
}

// Use-case domain tables transcribed from the MIT-licensed CDISC
// CORE rules engine (`cdisc-org/cdisc-rules-engine`,
// `cdisc_rules_engine/constants/use_cases.py` at `e4d5b736`,
// see THIRD_PARTY_NOTICES.yml).

/// `("SDTM", "INDH")` domains.
const SDTM_INDH: &[&str] = &[
    "AE", "CO", "CM", "DM", "DI", "DU", "DO", "DS", "EG", "EX", "EC", "FA", "IE", "LB", "MH", "PC",
    "PP", "DA", "DV", "QS", "RELREC", "RE", "SC", "SE", "SV", "SU", "EM", "TA", "TE", "TI", "TS",
    "TV", "VS",
];

/// `("SDTM", "PROD")` domains.
const SDTM_PROD: &[&str] = &["TO", "PD", "PT", "IT", "IN", "IQ", "ES"];

/// `("SEND", "NONCLIN")` domains.
const SEND_NONCLIN: &[&str] = &[
    "BW", "CV", "CL", "CO", "DD", "DM", "DI", "DU", "DS", "EG", "EX", "FW", "GT", "LB", "MA", "MI",
    "OM", "PM", "PK", "PP", "POOLDEF", "RELREC", "RELREF", "RE", "SC", "SE", "TA", "TE", "TF",
    "TX", "TS", "VS",
];

/// The evaluation's standard context for `Scope.Use Case`
/// applicability.
///
/// [`ScopeContext::default`] is a non-TIG context — `Use Case`
/// selectors never constrain. [`ScopeContext::tig`] declares a TIG
/// evaluation: the substandard and the dataset's `domain` then decide
/// applicability against the pinned use-case domain lists — ADaM
/// `ANALYSIS` covers every `AD`-prefixed domain. A dataset without a
/// `domain` belongs to no use-case list; a declared TIG context with
/// an unknown substandard leaves applicability undecidable.
#[derive(Debug, Default, Clone, Copy)]
pub struct ScopeContext {
    /// `None`: not a TIG run. `Some(None)`: TIG with an unknown
    /// substandard. `Some(Some(_))`: the declared substandard.
    tig: Option<Option<TigSubstandard>>,
}

impl ScopeContext {
    /// Declares a TIG evaluation context; `substandard` is `None`
    /// when the run's substandard is unknown.
    pub fn tig(substandard: Option<TigSubstandard>) -> Self {
        Self {
            tig: Some(substandard),
        }
    }

    /// The `Use Case` verdict for one dataset: `Applies` for a
    /// non-TIG context or an empty `cases` list, `Excluded` when the
    /// declared substandard's lists reject `domain` or the dataset's
    /// domain is missing at all, and `Unknown` only when the TIG
    /// run's substandard itself is undeclared.
    pub(crate) fn use_case_verdict(self, cases: &[UseCase], domain: Option<&str>) -> Verdict {
        let Some(substandard) = self.tig.filter(|_| !cases.is_empty()) else {
            return Verdict::Applies;
        };
        // A dataset without a resolvable domain belongs to no
        // use-case domain list under any substandard — the same
        // outcome a genuine nonmember domain reaches — so the absence
        // is decided before the substandard question even arises.
        let Some(domain) = domain.filter(|domain| !domain.is_empty()) else {
            return Verdict::Excluded;
        };
        let Some(substandard) = substandard else {
            return Verdict::Unknown;
        };
        if cases.iter().any(|case| match (substandard, case) {
            (TigSubstandard::Sdtm, UseCase::Indh) => SDTM_INDH.contains(&domain),
            (TigSubstandard::Sdtm, UseCase::Prod) => SDTM_PROD.contains(&domain),
            (TigSubstandard::Send, UseCase::Nonclin) => SEND_NONCLIN.contains(&domain),
            (TigSubstandard::Adam, UseCase::Analysis) => domain.starts_with("AD"),
            _ => false,
        }) {
            Verdict::Applies
        } else {
            Verdict::Excluded
        }
    }
}

/// One validated `Scope.Use Case` token.
#[derive(Debug, Clone, Copy)]
pub(crate) enum UseCase {
    /// `INDH`.
    Indh,
    /// `PROD`.
    Prod,
    /// `NONCLIN`.
    Nonclin,
    /// `ANALYSIS`.
    Analysis,
}

impl UseCase {
    /// Parses one use-case token; surrounding whitespace is ignored.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            "INDH" => Some(Self::Indh),
            "PROD" => Some(Self::Prod),
            "NONCLIN" => Some(Self::Nonclin),
            "ANALYSIS" => Some(Self::Analysis),
            _ => None,
        }
    }
}

/// One name-list scope selector with its direction.
#[derive(Debug, Clone)]
pub(crate) enum Selector {
    /// `Include: [ALL]` — always matches; the attribute is not needed.
    Any,
    /// `Exclude: [ALL]` — never matches; the attribute is not needed.
    Never,
    /// `Include: names` — matches when the attribute equals a name.
    Include(Vec<String>),
    /// `Exclude: names` — matches unless the attribute equals a name.
    Exclude(Vec<String>),
}

/// What a selector decided against the supplied attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// The dataset satisfies the selector.
    Applies,
    /// The selector definitely rejects the dataset.
    Excluded,
    /// Applicability cannot be decided because the TIG run's
    /// substandard is undeclared — the only undecidable input left:
    /// class and domain membership is total, so a missing dataset
    /// attribute is a nonmatch, never this verdict.
    Unknown,
}

impl Selector {
    /// Decides the selector against the dataset's declared class. An
    /// entry without a declared class simply has no class membership:
    /// a named class never matches it, so an `Include` selection
    /// excludes it and an `Exclude` selection never rejects it.
    pub(crate) fn class_verdict(&self, class: Option<&str>) -> Verdict {
        self.verdict_by(|name| {
            class.is_some_and(|class| {
                class == name || (class == "FINDINGS ABOUT" && name == "FINDINGS")
            })
        })
    }

    /// Decides a name list using the supplied lookup for each entry:
    /// `item` resolves each entry to a match or a nonmatch — a match
    /// short-circuits under the list's direction, otherwise the list
    /// default. Membership is total: an attribute the entry does not
    /// carry is a nonmatch, never an undecidable lookup, so a class
    /// or domain selector verdict is never `Unknown`.
    pub(crate) fn verdict_by(&self, mut item: impl FnMut(&str) -> bool) -> Verdict {
        let mut names_verdict = |names: &[String], include: bool| -> Verdict {
            for name in names {
                if item(name) {
                    return if include {
                        Verdict::Applies
                    } else {
                        Verdict::Excluded
                    };
                }
            }
            if include {
                Verdict::Excluded
            } else {
                Verdict::Applies
            }
        };
        match self {
            Selector::Any => Verdict::Applies,
            Selector::Never => Verdict::Excluded,
            Selector::Include(names) => names_verdict(names, true),
            Selector::Exclude(names) => names_verdict(names, false),
        }
    }
}

/// `Classes` and `Domains` applicability from `Scope`. `Domains`
/// entries are validated independently; `Exclude` wins over
/// `Include`, and an empty `Domains` mapping filters nothing.
#[derive(Debug, Clone)]
pub(crate) struct ScopeSpec {
    /// The `Classes` selector; the pinned shape admits exactly one of
    /// `Include`/`Exclude`.
    pub(crate) classes: Selector,
    /// `Domains.Include`; `None` when the key is absent or `Domains`
    /// is empty.
    pub(crate) domains_include: Option<Selector>,
    /// `Domains.Exclude`, which wins over `Include`.
    pub(crate) domains_exclude: Option<Selector>,
    /// The validated `Use Case` tokens. `None` means the key is
    /// absent; `Some` preserves an explicitly written list, including
    /// an empty one the common validator rejects.
    pub(crate) use_cases: Option<Vec<UseCase>>,
    /// `Domains.include_split_datasets` — `Some(true)` widens
    /// `Include` by OR over a known split kind (a missing/empty
    /// `Include` then selects only splits), `Some(false)` excludes
    /// known splits, and `None` keeps the key absent.
    pub(crate) include_split_datasets: Option<bool>,
    /// `Subclasses.Include`; `None` when the key is absent.
    pub(crate) subclasses_include: Option<Selector>,
    /// `Subclasses.Exclude`, which wins over `Include`.
    pub(crate) subclasses_exclude: Option<Selector>,
    /// `Data Structures.Include`; `None` when the key is absent.
    pub(crate) data_structures_include: Option<Selector>,
    /// `Data Structures.Exclude`, which wins over `Include`.
    pub(crate) data_structures_exclude: Option<Selector>,
    /// `Datasets.Include`; `None` when the key is absent.
    pub(crate) datasets_include: Option<Selector>,
    /// `Datasets.Exclude`, which wins over `Include`.
    pub(crate) datasets_exclude: Option<Selector>,
    /// `Dataset or Domain or Item Group.Include`; `None` when the
    /// key is absent.
    pub(crate) dataset_or_domain_include: Option<Selector>,
    /// `Dataset or Domain or Item Group.Exclude`, which wins over
    /// `Include`.
    pub(crate) dataset_or_domain_exclude: Option<Selector>,
    /// `Dataset or Domain or Item Group.include_split_datasets` —
    /// the same split semantics as
    /// [`ScopeSpec::include_split_datasets`], scoped to the
    /// dataset-or-domain selector.
    pub(crate) dataset_or_domain_include_split_datasets: Option<bool>,
}

impl ScopeSpec {
    /// An unconstrained scope: every dataset applies.
    #[cfg(test)]
    pub(crate) fn unconstrained() -> Self {
        Self {
            classes: Selector::Any,
            domains_include: None,
            domains_exclude: None,
            use_cases: None,
            include_split_datasets: None,
            subclasses_include: None,
            subclasses_exclude: None,
            data_structures_include: None,
            data_structures_exclude: None,
            datasets_include: None,
            datasets_exclude: None,
            dataset_or_domain_include: None,
            dataset_or_domain_exclude: None,
            dataset_or_domain_include_split_datasets: None,
        }
    }

    pub(crate) fn selects_split_files(&self) -> bool {
        let split_named = |selector: &Selector| match selector {
            Selector::Include(names) | Selector::Exclude(names) => names
                .iter()
                .any(|name| matches!(name.as_str(), "SPLIT DATASETS" | "AP SPLIT DATASETS")),
            Selector::Any | Selector::Never => false,
        };
        self.include_split_datasets.is_some()
            || self.dataset_or_domain_include_split_datasets.is_some()
            || self
                .domains_include
                .iter()
                .chain(self.domains_exclude.iter())
                .chain(self.datasets_include.iter())
                .chain(self.datasets_exclude.iter())
                .chain(self.dataset_or_domain_include.iter())
                .chain(self.dataset_or_domain_exclude.iter())
                .any(split_named)
    }

    /// The combined `Domains` verdict. Exact items compare against
    /// `domain`; derived selector items compare `kind` — a missing
    /// kind or domain simply never matches, so the verdict is total:
    /// only `Applies` or `Excluded`, never `Unknown`.
    pub(crate) fn domains_verdict(&self, target: DatasetEntry<'_>) -> Verdict {
        let item = |name: &str| -> bool {
            // `SQ--` is the upstream guide's interchangeable spelling
            // of `SUPP--` — both match supplemental datasets. The
            // authored token stays distinct in validation;
            // resolution adopts the alias here.
            if name == "SQ--" {
                return target
                    .kind()
                    .is_some_and(|kind| DerivedDomain::Supplemental.matches(kind));
            }
            match DerivedDomain::from_token(name) {
                Some(derived) => target.kind().is_some_and(|kind| derived.matches(kind)),
                None => target.domain().is_some_and(|domain| domain == name),
            }
        };
        let base = self.domains_include.as_ref().map_or(
            if self.include_split_datasets == Some(true) {
                Verdict::Excluded
            } else {
                Verdict::Applies
            },
            |selector| selector.verdict_by(&item),
        );
        let include = match self.include_split_datasets {
            Some(true) if target.kind().is_some_and(|kind| kind.is_split()) => Verdict::Applies,
            _ => base,
        };
        let exclude = self
            .domains_exclude
            .as_ref()
            .map_or(Verdict::Applies, |selector| selector.verdict_by(&item));
        // `include_split_datasets: false` is its own constraint —
        // excluded on a known split; a missing kind is not a known
        // split, so the flag neither selects nor excludes it.
        let flag = match self.include_split_datasets {
            Some(false) if target.kind().is_some_and(|kind| kind.is_split()) => Verdict::Excluded,
            _ => Verdict::Applies,
        };
        // Every input verdict is total, so only a definite exclusion
        // rejects; anything else applies.
        if include == Verdict::Excluded || exclude == Verdict::Excluded || flag == Verdict::Excluded
        {
            Verdict::Excluded
        } else {
            Verdict::Applies
        }
    }

    /// The combined `Subclasses` verdict: exact membership in the
    /// entry's declared subclass. A missing subclass never matches a
    /// named entry — total, like every other selector.
    pub(crate) fn subclasses_verdict(&self, target: DatasetEntry<'_>) -> Verdict {
        combine_selectors(
            self.subclasses_include.as_ref(),
            self.subclasses_exclude.as_ref(),
            |name| target.subclass().is_some_and(|subclass| subclass == name),
        )
    }

    /// The combined `Data Structures` verdict: exact membership in
    /// the entry's declared data structure.
    pub(crate) fn data_structures_verdict(&self, target: DatasetEntry<'_>) -> Verdict {
        combine_selectors(
            self.data_structures_include.as_ref(),
            self.data_structures_exclude.as_ref(),
            |name| {
                target
                    .data_structure()
                    .is_some_and(|data_structure| data_structure == name)
            },
        )
    }

    /// The combined `Datasets` verdict: derived tokens match the
    /// declared kind; plain names match the dataset `name`, falling
    /// back to its `domain` when no name is declared.
    pub(crate) fn datasets_verdict(&self, target: DatasetEntry<'_>) -> Verdict {
        combine_selectors(
            self.datasets_include.as_ref(),
            self.datasets_exclude.as_ref(),
            |name| derived_or(name, &target) || dataset_name_matches(&target, name),
        )
    }

    /// The combined `Dataset or Domain or Item Group` verdict:
    /// derived tokens match the declared kind; plain names match the
    /// dataset `name`, `domain`, or `item_group_oid`. The split flag
    /// mirrors [`ScopeSpec::domains_verdict`]: `Some(true)` widens
    /// the include by a known split kind — a missing include then
    /// selects only splits — and `Some(false)` excludes known splits.
    pub(crate) fn dataset_or_domain_verdict(&self, target: DatasetEntry<'_>) -> Verdict {
        let item = |name: &str| {
            derived_or(name, &target)
                || target.name() == Some(name)
                || target.domain() == Some(name)
                || target.item_group_oid() == Some(name)
        };
        let base = self.dataset_or_domain_include.as_ref().map_or(
            if self.dataset_or_domain_include_split_datasets == Some(true) {
                Verdict::Excluded
            } else {
                Verdict::Applies
            },
            |selector| selector.verdict_by(item),
        );
        let include = match self.dataset_or_domain_include_split_datasets {
            Some(true) if target.kind().is_some_and(|kind| kind.is_split()) => Verdict::Applies,
            _ => base,
        };
        let exclude = self
            .dataset_or_domain_exclude
            .as_ref()
            .map_or(Verdict::Applies, |selector| selector.verdict_by(item));
        let flag = match self.dataset_or_domain_include_split_datasets {
            Some(false) if target.kind().is_some_and(|kind| kind.is_split()) => Verdict::Excluded,
            _ => Verdict::Applies,
        };
        if include == Verdict::Excluded || exclude == Verdict::Excluded || flag == Verdict::Excluded
        {
            Verdict::Excluded
        } else {
            Verdict::Applies
        }
    }
}

/// Include/exclude combination with no split widening: an absent
/// include applies, `Exclude` wins over `Include`.
fn combine_selectors(
    include: Option<&Selector>,
    exclude: Option<&Selector>,
    mut item: impl FnMut(&str) -> bool,
) -> Verdict {
    let include = include.map_or(Verdict::Applies, |selector| selector.verdict_by(&mut item));
    let exclude = exclude.map_or(Verdict::Applies, |selector| selector.verdict_by(&mut item));
    if include == Verdict::Excluded || exclude == Verdict::Excluded {
        Verdict::Excluded
    } else {
        Verdict::Applies
    }
}

/// Whether `name` is a derived token the entry's declared kind
/// satisfies — including the `SQ--` supplemental alias.
fn derived_or(name: &str, target: &DatasetEntry<'_>) -> bool {
    if name == "SQ--" {
        return target
            .kind()
            .is_some_and(|kind| DerivedDomain::Supplemental.matches(kind));
    }
    match DerivedDomain::from_token(name) {
        Some(derived) => target.kind().is_some_and(|kind| derived.matches(kind)),
        None => false,
    }
}

/// The `Datasets` plain-name match: the declared `name`, falling
/// back to `domain` when no name is declared.
fn dataset_name_matches(target: &DatasetEntry<'_>, name: &str) -> bool {
    if DerivedDomain::from_token(name).is_some() || name == "SQ--" {
        return false;
    }
    target.name().or_else(|| target.domain()) == Some(name)
}

/// One adopted derived domain selector — the exact `SUPP--`,
/// `AP--`, `SPLIT DATASETS`, or `AP SPLIT DATASETS` token matched
/// against the declared [`DatasetKind`].
#[derive(Debug, Clone, Copy)]
pub(crate) enum DerivedDomain {
    /// `SUPP--`.
    Supplemental,
    /// `AP--`.
    AssociatedPersons,
    /// `SPLIT DATASETS`.
    Split,
    /// `AP SPLIT DATASETS`.
    AssociatedPersonsSplit,
}

impl DerivedDomain {
    /// The adopted token `name` spells, or `None` for an exact name
    /// or an unsupported selector.
    pub(crate) fn from_token(name: &str) -> Option<Self> {
        Some(match name {
            "SUPP--" => Self::Supplemental,
            "AP--" => Self::AssociatedPersons,
            "SPLIT DATASETS" => Self::Split,
            "AP SPLIT DATASETS" => Self::AssociatedPersonsSplit,
            _ => return None,
        })
    }

    /// Whether `kind` is this selector's declared kind.
    pub(crate) fn matches(self, kind: DatasetKind) -> bool {
        matches!(
            (self, kind),
            (Self::Supplemental, DatasetKind::Supplemental)
                | (Self::AssociatedPersons, DatasetKind::AssociatedPersons)
                | (Self::Split, DatasetKind::Split)
                | (
                    Self::AssociatedPersonsSplit,
                    DatasetKind::AssociatedPersonsSplit
                )
        )
    }
}

/// `Classes` enumeration from the pinned `CORE-base.json`.
pub(crate) const CLASS_NAMES: &[&str] = &[
    "ALL",
    "EVENTS",
    "FINDINGS",
    "FINDINGS ABOUT",
    "INTERVENTIONS",
    "RELATIONSHIP",
    "SPECIAL PURPOSE",
    "STUDY REFERENCE",
    "TRIAL DESIGN",
];

/// `Data Structures` item enumeration from the pinned
/// `CORE-base.json` `DataStructure` definition.
pub(crate) const DATA_STRUCTURE_NAMES: &[&str] = &[
    "ADAM OTHER",
    "ALL",
    "BASIC DATA STRUCTURE",
    "DEVICE LEVEL ANALYSIS DATASET",
    "MEDICAL DEVICE BASIC DATA STRUCTURE",
    "MEDICAL DEVICE OCCURRENCE DATA STRUCTURE",
    "OCCURRENCE DATA STRUCTURE",
    "SUBJECT LEVEL ANALYSIS DATASET",
];

/// `Subclasses` item enumeration from the pinned `CORE-base.json`.
pub(crate) const SUBCLASS_NAMES: &[&str] = &[
    "ADVERSE EVENT",
    "ALL",
    "MEDICAL DEVICE TIME-TO-EVENT",
    "NON-COMPARTMENTAL ANALYSIS",
    "TIME-TO-EVENT",
];

/// `Dataset` enum literals from the pinned `CORE-base.json`.
const DATASET_ENUM_NAMES: &[&str] = &[
    "ALL", "AP--", "APRELSUB", "POOLDEF", "RELREC", "RELREF", "RELSPEC", "RELSUB", "SUPP--",
];

/// Whether `text` is a dataset inventory name admitted by the pinned
/// schema: an enum literal, a generated two/four-letter uppercase
/// domain, or the corresponding `SUPP`/`SQAP` form.
pub(crate) fn is_dataset_name(text: &str) -> bool {
    if DATASET_ENUM_NAMES.contains(&text) {
        return true;
    }
    if (text.len() == 2 || text.len() == 4) && text.chars().all(|c| c.is_ascii_uppercase()) {
        return true;
    }
    if let Some(rest) = text.strip_prefix("SUPP") {
        return (rest.len() == 2 || rest.len() == 4)
            && !rest.is_empty()
            && rest.chars().all(|c| c.is_ascii_uppercase());
    }
    if let Some(rest) = text.strip_prefix("SQAP") {
        return rest.len() == 4 && rest.chars().all(|c| c.is_ascii_uppercase());
    }
    false
}

/// Match names can also identify a submitted split file by its name.
pub(crate) fn is_match_dataset_name(text: &str) -> bool {
    is_dataset_name(text)
        || ((3..=8).contains(&text.len())
            && text.as_bytes()[0].is_ascii_uppercase()
            && text
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit()))
}

/// Classifies one `Domains` selector item: `ALL`, a derived selector,
/// `SQ--`, an exact dataset name — or `None` for an invalid name.
pub(crate) fn domain_item(text: &str) -> Option<DomainItem> {
    if text == "ALL" {
        Some(DomainItem::Any)
    } else if DerivedDomain::from_token(text).is_some() {
        Some(DomainItem::Derived)
    } else if text == "SQ--" {
        Some(DomainItem::Sq)
    } else if is_dataset_name(text) {
        Some(DomainItem::Name)
    } else {
        None
    }
}

/// One validated `Domains` selector item.
pub(crate) enum DomainItem {
    /// `ALL` — the universal marker, valid only as the sole entry.
    Any,
    /// A derived selector (`AP--`, `SUPP--`, `SPLIT DATASETS`,
    /// `AP SPLIT DATASETS`) matched against the declared kind. The
    /// parsed token is not retained: validation only discriminates
    /// the variant, and resolution re-parses the authored spelling.
    Derived,
    /// `SQ--` — the upstream guide's interchangeable spelling of
    /// `SUPP--`; resolution adopts it as an alias.
    Sq,
    /// An exact name: an enum literal or the generated-name regex.
    /// The text itself is matched from the selector's own strings at
    /// resolution time, so it is not duplicated here.
    Name,
}

#[cfg(test)]
#[path = "scope_tests.rs"]
mod tests;
