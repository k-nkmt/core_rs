//! Dataset inventory: caller-supplied metadata for the submitted
//! datasets and reference resolution over it.
//!
//! [`DatasetEntry`] carries one dataset's identity plus optional
//! match/display attributes borrowed from the caller. [`Inventory`]
//! validates the submitted list against the target dataset — unique
//! IDs, the target listed, and no metadata conflicts — and resolves
//! datasets by match name or domain code. Resolution is metadata-only
//! and never touches table data.

use arrow_schema::Schema;
use std::collections::HashSet;
use std::fmt;

/// The submitted dataset's structural kind — declared by the
/// caller, never inferred from the name, file name, or domain.
/// `Scope.Domains` derived selectors and `include_split_datasets`
/// read it; an absent kind leaves derived applicability
/// undecidable rather than defaulting to [`DatasetKind::Regular`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DatasetKind {
    /// An ordinary dataset — an explicitly declared kind, still
    /// matched by domain code and name only.
    Regular,
    /// A `SUPP--` supplemental qualifiers dataset.
    Supplemental,
    /// An `AP--` associated persons dataset.
    AssociatedPersons,
    /// A `SPLIT DATASETS` member.
    Split,
    /// An `AP SPLIT DATASETS` member — an associated persons
    /// dataset that is also split.
    AssociatedPersonsSplit,
}

impl DatasetKind {
    /// Whether the kind is a split-dataset member — `Split` or
    /// `AssociatedPersonsSplit`.
    pub fn is_split(&self) -> bool {
        matches!(self, Self::Split | Self::AssociatedPersonsSplit)
    }
}

/// Metadata for one submitted dataset, borrowed from the caller.
///
/// `id` is required; every other attribute is optional and read only
/// by the consumers that need it — the domain code by `Scope.Domains`
/// and Domain Presence, the canonical class by `Scope.Classes`, and
/// the name by dataset match references and the `dataset_name`
/// metadata projection. The file name is display text returned
/// verbatim in dataset outputs. The Arrow schema and file size are
/// explicit inputs for metadata rules; their contents are validated
/// by the consumers that read them, not here. Empty strings are
/// ordinary values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DatasetEntry<'a> {
    id: &'a str,
    name: Option<&'a str>,
    domain: Option<&'a str>,
    class: Option<&'a str>,
    file_name: Option<&'a str>,
    schema: Option<&'a Schema>,
    file_size: Option<i64>,
    item_group_oid: Option<&'a str>,
    kind: Option<DatasetKind>,
    parent_domain: Option<&'a str>,
    subclass: Option<&'a str>,
    data_structure: Option<&'a str>,
}

impl<'a> DatasetEntry<'a> {
    /// Creates an entry with no name, domain, class, file name,
    /// schema, file size, kind, or parent domain.
    pub fn new(id: &'a str) -> Self {
        Self {
            id,
            name: None,
            domain: None,
            class: None,
            file_name: None,
            schema: None,
            file_size: None,
            item_group_oid: None,
            kind: None,
            parent_domain: None,
            subclass: None,
            data_structure: None,
        }
    }

    /// Sets the name used by `Match Datasets.Name` references and the
    /// `dataset_name` metadata projection.
    pub fn with_name(mut self, name: &'a str) -> Self {
        self.name = Some(name);
        self
    }

    /// Sets the domain code used by `Scope.Domains`, Domain Presence,
    /// and `--NAME` expansion on the target.
    pub fn with_domain(mut self, domain: &'a str) -> Self {
        self.domain = Some(domain);
        self
    }

    /// Sets the canonical class used by `Scope.Classes`, such as
    /// `FINDINGS`.
    pub fn with_class(mut self, class: &'a str) -> Self {
        self.class = Some(class);
        self
    }

    /// Sets the display file name returned verbatim in dataset
    /// outputs.
    pub fn with_file_name(mut self, file_name: &'a str) -> Self {
        self.file_name = Some(file_name);
        self
    }

    /// Sets the submitted Arrow schema supplying `name`/`file_size`
    /// metadata and variable attributes for metadata rules. Its
    /// metadata is validated by the consumer that reads it, not here.
    pub fn with_schema(mut self, schema: &'a Schema) -> Self {
        self.schema = Some(schema);
        self
    }

    /// Sets the explicit byte size used by metadata rules when the
    /// schema carries no `file_size`. A negative value is rejected by
    /// the consumer that reads it, not here.
    pub fn with_file_size(mut self, bytes: i64) -> Self {
        self.file_size = Some(bytes);
        self
    }

    /// The dataset identity supplied by the caller.
    pub fn id(&self) -> &'a str {
        self.id
    }

    /// The name supplied via [`DatasetEntry::with_name`] — used by
    /// match references and the `dataset_name` metadata projection.
    pub fn name(&self) -> Option<&'a str> {
        self.name
    }

    /// The domain code supplied via [`DatasetEntry::with_domain`].
    pub fn domain(&self) -> Option<&'a str> {
        self.domain
    }

    /// The canonical class supplied via [`DatasetEntry::with_class`].
    pub fn class(&self) -> Option<&'a str> {
        self.class
    }

    /// The display file name supplied via
    /// [`DatasetEntry::with_file_name`].
    pub fn file_name(&self) -> Option<&'a str> {
        self.file_name
    }

    /// The Arrow schema supplied via [`DatasetEntry::with_schema`].
    pub fn schema(&self) -> Option<&'a Schema> {
        self.schema
    }

    /// The explicit byte size supplied via
    /// [`DatasetEntry::with_file_size`].
    pub fn file_size(&self) -> Option<i64> {
        self.file_size
    }

    /// Sets the ItemGroup OID used to resolve the dataset's
    /// `ItemGroupDef` when evaluating against Define-XML.
    pub fn with_item_group_oid(mut self, oid: &'a str) -> Self {
        self.item_group_oid = Some(oid);
        self
    }

    /// The ItemGroup OID supplied via
    /// [`DatasetEntry::with_item_group_oid`].
    pub fn item_group_oid(&self) -> Option<&'a str> {
        self.item_group_oid
    }

    /// Sets the structural kind the derived `Scope.Domains`
    /// selectors and `include_split_datasets` read.
    pub fn with_kind(mut self, kind: DatasetKind) -> Self {
        self.kind = Some(kind);
        self
    }

    /// The structural kind supplied via [`DatasetEntry::with_kind`].
    pub fn kind(&self) -> Option<DatasetKind> {
        self.kind
    }

    /// Sets the domain of the parent dataset a derived kind
    /// supplements or splits from — the domain derived-scope
    /// consumers resolve through [`DatasetEntry::context_domain`].
    pub fn with_parent_domain(mut self, domain: &'a str) -> Self {
        self.parent_domain = Some(domain);
        self
    }

    /// The parent domain supplied via
    /// [`DatasetEntry::with_parent_domain`].
    pub fn parent_domain(&self) -> Option<&'a str> {
        self.parent_domain
    }

    /// Sets the subclass `Scope.Subclasses` matches, such as
    /// `ADVERSE EVENT` or `TIME-TO-EVENT`.
    pub fn with_subclass(mut self, subclass: &'a str) -> Self {
        self.subclass = Some(subclass);
        self
    }

    /// The subclass supplied via [`DatasetEntry::with_subclass`].
    pub fn subclass(&self) -> Option<&'a str> {
        self.subclass
    }

    /// Sets the data structure `Scope.Data Structures` matches, such
    /// as `SUBJECT LEVEL ANALYSIS DATASET` or
    /// `OCCURRENCE DATA STRUCTURE`.
    pub fn with_data_structure(mut self, data_structure: &'a str) -> Self {
        self.data_structure = Some(data_structure);
        self
    }

    /// The data structure supplied via
    /// [`DatasetEntry::with_data_structure`].
    pub fn data_structure(&self) -> Option<&'a str> {
        self.data_structure
    }

    /// The domain the derived-scope consumers resolve:
    /// `parent_domain` when the entry declares a derived kind —
    /// `Supplemental`, `AssociatedPersons`, `Split`, or
    /// `AssociatedPersonsSplit` — else `domain`. A declared derived
    /// kind without a usable `parent_domain` reports absent here —
    /// never a fallback to `domain`; an empty parent counts as
    /// absent on this path only. Domain matching, `--NAME`
    /// expansion, and every other consumer still read `domain`.
    pub fn context_domain(&self) -> Option<&'a str> {
        match self.kind {
            Some(DatasetKind::Regular) | None => self.domain,
            Some(_) => self.parent_domain.filter(|domain| !domain.is_empty()),
        }
    }
}

/// A validated view over the submitted dataset list: unique IDs, no
/// designated target. All lookups are order-independent.
#[derive(Debug)]
pub(crate) struct Inventory<'a> {
    entries: &'a [DatasetEntry<'a>],
    groups: Option<&'a super::domain_table::DomainGroups>,
    domains: &'a [DatasetEntry<'a>],
    domain_errors: &'a [Option<&'a crate::EvaluationError>],
}

impl<'a> Inventory<'a> {
    /// Validates the submitted list on its own: unique IDs. Every
    /// entry already carries its own attributes.
    pub(crate) fn from_entries(entries: &'a [DatasetEntry<'a>]) -> Result<Self, InventoryError> {
        let mut seen = HashSet::with_capacity(entries.len());
        for entry in entries {
            if !seen.insert(entry.id) {
                return Err(InventoryError::DuplicateId {
                    id: entry.id.to_string(),
                });
            }
        }
        Ok(Self {
            entries,
            groups: None,
            domains: &[],
            domain_errors: &[],
        })
    }

    pub(crate) fn with_domains<'b>(
        &'b self,
        groups: &'b super::domain_table::DomainGroups,
        domains: &'b [DatasetEntry<'b>],
        domain_errors: &'b [Option<&'b crate::EvaluationError>],
    ) -> Inventory<'b> {
        Inventory {
            entries: self.entries,
            groups: Some(groups),
            domains,
            domain_errors,
        }
    }

    pub(crate) fn domain_target(&self, index: usize) -> Option<(usize, DatasetEntry<'a>)> {
        let groups = self.groups?;
        let group_id = groups.by_input[index]?;
        let group = &groups.groups[group_id];
        let representative = group.complete.unwrap_or(group.members[0]);
        Some((representative, self.domains[group_id]))
    }

    pub(crate) fn domain_group(&self, id: &str) -> Option<&super::domain_table::DomainGroup> {
        self.groups?.groups.iter().find(|group| group.id == id)
    }

    pub(crate) fn domain_error(&self, id: &str) -> Option<&crate::EvaluationError> {
        let index = self.domains.iter().position(|entry| entry.id() == id)?;
        self.domain_errors[index]
    }

    /// Every submitted entry in input order — including ones a
    /// rule's `Scope` excludes from evaluation. `dataset_names`
    /// reads the whole submission.
    pub(crate) fn entries(&self) -> &'a [DatasetEntry<'a>] {
        self.entries
    }

    /// Resolves an exact submitted name, then a known logical domain name.
    pub(crate) fn by_name(&self, name: &str) -> Resolution<'a> {
        match self.resolve(|entry| entry.name == Some(name)) {
            Resolution::Missing
                if self.entries.iter().any(|entry| {
                    entry.domain() == Some(name) && entry.kind().is_some_and(|kind| kind.is_split())
                }) =>
            {
                self.by_domain(name)
            }
            result => result,
        }
    }

    /// Resolves an exact domain code, treating its fragments as one entry.
    pub(crate) fn by_domain(&self, domain: &str) -> Resolution<'a> {
        if let Some(groups) = self.groups {
            let matching = self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| entry.domain() == Some(domain));
            let mut found = None;
            for (i, &entry) in matching {
                let candidate = groups.by_input[i].map_or(entry, |group| self.domains[group]);
                if found.is_some_and(|previous: DatasetEntry<'_>| previous.id() != candidate.id()) {
                    return Resolution::Ambiguous;
                }
                found = Some(candidate);
            }
            return found.map_or(Resolution::Missing, Resolution::Unique);
        }
        self.resolve(|entry| entry.domain == Some(domain))
    }

    /// Resolves a domain to a physical file for file name projections.
    pub(crate) fn by_domain_file(&self, domain: &str) -> Resolution<'a> {
        match self.by_domain(domain) {
            Resolution::Unique(entry) => match self.domain_group(entry.id()) {
                Some(group) => group.complete.map_or(Resolution::Ambiguous, |i| {
                    Resolution::Unique(self.entries[i])
                }),
                None => Resolution::Unique(entry),
            },
            result => result,
        }
    }

    /// Whether at least one entry lists `domain`. Ambiguity
    /// does not matter.
    pub(crate) fn has_domain(&self, domain: &str) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.domain == Some(domain))
    }

    /// Whether any entry carries no domain metadata, leaving
    /// domain absence undecidable.
    pub(crate) fn has_unknown_domain(&self) -> bool {
        self.entries.iter().any(|entry| entry.domain.is_none())
    }

    fn resolve(&self, matches: impl Fn(&DatasetEntry<'a>) -> bool) -> Resolution<'a> {
        let mut found = self.entries.iter().copied().filter(matches);
        match (found.next(), found.next()) {
            (None, _) => Resolution::Missing,
            (Some(entry), None) => Resolution::Unique(entry),
            (Some(_), Some(_)) => Resolution::Ambiguous,
        }
    }
}

/// The outcome of resolving an inventory key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Resolution<'a> {
    /// No entry matched.
    Missing,
    /// Exactly one entry matched; carries the listed entry.
    Unique(DatasetEntry<'a>),
    /// Two or more entries matched.
    Ambiguous,
}

/// Why an [`Inventory`] could not be validated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum InventoryError {
    /// A dataset ID appeared more than once in the submitted list.
    DuplicateId {
        /// The repeated ID.
        id: String,
    },
}

impl fmt::Display for InventoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateId { id } => {
                write!(
                    f,
                    "dataset ID {id:?} appears more than once in the inventory"
                )
            }
        }
    }
}

impl std::error::Error for InventoryError {}

#[cfg(test)]
#[path = "dataset_inventory_tests.rs"]
mod tests;
