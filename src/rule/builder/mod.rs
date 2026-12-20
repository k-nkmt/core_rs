//! Code-built rule definitions: [`Rule`] and [`Scope`] mirror the
//! YAML document's `Record Data` and `Domain Presence Check` shapes
//! — including a `Match Datasets` join — and share its evaluation
//! engine, scope decisions, and report types.

use crate::CtPackageId;
use crate::check::domain_presence::DomainCondition;
use crate::check::plan::Plan;
use crate::core::budget::Budget;
use crate::core::dataset::DatasetEntry;
use crate::matching::JoinType;
use crate::operations::variable_lengths::LengthMeasure;
use crate::operations::{
    CtAttribute, CtCondition, CtListQuery, LibraryListQuery, ListOperand, RowListKind, RowListQuery,
};
use crate::reference::define_xml::ReferenceData;
use crate::reference::external_dictionary::ExternalDictionaryType;
use crate::reference::metadata::MetadataRuleKind;
use crate::rule::SubmissionReport;
use crate::rule::ir::RuleTypeKind;
use crate::rule::ir::Sensitivity;
use arrow_array::RecordBatch;

mod typed;

/// `Classes` applicability for a code-built [`Rule`]: exactly one of
/// include/exclude, the way the YAML `Scope.Classes` mapping admits
/// one key.
#[derive(Clone)]
enum ClassSelector {
    /// `Classes.Include`.
    Include(Vec<String>),
    /// `Classes.Exclude`.
    Exclude(Vec<String>),
}

/// Class/domain applicability for a code-built [`Rule`].
///
/// `Scope::default()` applies to every dataset. Each `with_*`
/// builder consumes and returns the scope; the class selector is a
/// single slot, so the last `with_classes_include` or
/// `with_classes_exclude` call wins. Domain include and exclude are
/// independent lists, and the exclusion wins over the inclusion.
///
/// Selector names validate when the rule evaluates: class names come
/// from the pinned `Classes` enumeration, domain names from the
/// `Dataset` enumeration or the generated-name patterns, `ALL` is
/// valid only as the sole entry of its list, and an explicit empty
/// list is an error — except `Domains.Include` under
/// `include_split_datasets: true`, where it selects split datasets
/// only. The derived domain selectors `SUPP--`, `AP--`,
/// `SPLIT DATASETS`, and `AP SPLIT DATASETS` match the entry's
/// declared [`DatasetKind`](crate::DatasetKind); `SQ--` is the
/// guide's interchangeable spelling of `SUPP--`. `Use Case`
/// tokens come from the pinned four-name set and constrain only a
/// declared TIG evaluation context.
#[derive(Clone, Default)]
pub struct Scope {
    classes: Option<ClassSelector>,
    domains_include: Option<Vec<String>>,
    domains_exclude: Option<Vec<String>>,
    use_cases: Option<Vec<String>>,
    include_split_datasets: Option<bool>,
    subclasses_include: Option<Vec<String>>,
    subclasses_exclude: Option<Vec<String>>,
    data_structures_include: Option<Vec<String>>,
    data_structures_exclude: Option<Vec<String>>,
    datasets_include: Option<Vec<String>>,
    datasets_exclude: Option<Vec<String>>,
    dataset_or_domain_include: Option<Vec<String>>,
    dataset_or_domain_exclude: Option<Vec<String>>,
}

impl Scope {
    /// Applies the rule only to datasets of the named classes,
    /// replacing any earlier class selector.
    pub fn with_classes_include(mut self, names: Vec<String>) -> Self {
        self.classes = Some(ClassSelector::Include(names));
        self
    }

    /// Applies the rule to datasets of every class except the named
    /// ones, replacing any earlier class selector.
    pub fn with_classes_exclude(mut self, names: Vec<String>) -> Self {
        self.classes = Some(ClassSelector::Exclude(names));
        self
    }

    /// Applies the rule only to datasets in the named domains.
    pub fn with_domains_include(mut self, names: Vec<String>) -> Self {
        self.domains_include = Some(names);
        self
    }

    /// Applies the rule to datasets outside the named domains; the
    /// exclusion wins over [`Self::with_domains_include`].
    pub fn with_domains_exclude(mut self, names: Vec<String>) -> Self {
        self.domains_exclude = Some(names);
        self
    }

    /// Declares the `Use Case` tokens (`INDH`, `PROD`, `NONCLIN`,
    /// `ANALYSIS`) — a union of the conditions a TIG evaluation
    /// context checks against the dataset's `domain`.
    pub fn with_use_cases(mut self, names: Vec<String>) -> Self {
        self.use_cases = Some(names);
        self
    }

    /// The `include_split_datasets` flag on `Domains`: `true` widens
    /// the include selection by an explicit split kind — a missing
    /// or empty include then selects split datasets only — and
    /// `false` excludes declared split datasets.
    pub fn with_include_split_datasets(mut self, flag: bool) -> Self {
        self.include_split_datasets = Some(flag);
        self
    }

    /// Applies the rule only to datasets of the named subclasses.
    pub fn with_subclasses_include(mut self, names: Vec<String>) -> Self {
        self.subclasses_include = Some(names);
        self
    }

    /// Applies the rule to datasets outside the named subclasses;
    /// the exclusion wins over [`Self::with_subclasses_include`].
    pub fn with_subclasses_exclude(mut self, names: Vec<String>) -> Self {
        self.subclasses_exclude = Some(names);
        self
    }

    /// Applies the rule only to datasets of the named data
    /// structures, such as `SUBJECT LEVEL ANALYSIS DATASET`.
    pub fn with_data_structures_include(mut self, names: Vec<String>) -> Self {
        self.data_structures_include = Some(names);
        self
    }

    /// Applies the rule to datasets outside the named data
    /// structures; the exclusion wins over
    /// [`Self::with_data_structures_include`].
    pub fn with_data_structures_exclude(mut self, names: Vec<String>) -> Self {
        self.data_structures_exclude = Some(names);
        self
    }

    /// Applies the rule only to the named datasets — plain names
    /// match the dataset `name`, falling back to its `domain`, and
    /// the derived tokens match the declared kind.
    pub fn with_datasets_include(mut self, names: Vec<String>) -> Self {
        self.datasets_include = Some(names);
        self
    }

    /// Applies the rule to datasets outside the named ones; the
    /// exclusion wins over [`Self::with_datasets_include`].
    pub fn with_datasets_exclude(mut self, names: Vec<String>) -> Self {
        self.datasets_exclude = Some(names);
        self
    }

    /// Applies the rule only to datasets whose `name`, `domain`, or
    /// `item_group_oid` matches a named entry — derived tokens match
    /// the declared kind.
    pub fn with_dataset_or_domain_include(mut self, names: Vec<String>) -> Self {
        self.dataset_or_domain_include = Some(names);
        self
    }

    /// Applies the rule to datasets outside the named
    /// dataset-or-domain entries; the exclusion wins over
    /// [`Self::with_dataset_or_domain_include`].
    pub fn with_dataset_or_domain_exclude(mut self, names: Vec<String>) -> Self {
        self.dataset_or_domain_exclude = Some(names);
        self
    }
}

/// One `Match Datasets` item for a code-built [`Rule`]: the right
/// dataset's match name, the ordered `(left, right)` join key column
/// pairs, and the join type — the programmatic counterpart of a
/// `Match Datasets` sequence entry.
///
/// Validation happens at evaluation time, using the same rules as YAML.
/// A basic match names a specific dataset and supplies ordered join keys;
/// use [`BasicMatch::supplemental`] or [`BasicMatch::relrec`] for derived pairing.
#[derive(Clone)]
pub struct BasicMatch {
    name: String,
    keys: Vec<(String, String)>,
    join: JoinType,
    mode: BasicMatchMode,
}

/// The pairing shape a code-built [`BasicMatch`] declares.
#[derive(Clone)]
enum BasicMatchMode {
    /// An ordinary row-pair join.
    Basic,
    /// A `SUPP<domain>` supplemental qualifier pivot.
    Supplemental,
    /// A `RELREC` relationship pairing; the optional wildcard is the
    /// declared pattern or explicit counterpart restriction.
    Relrec { wildcard: Option<String> },
    /// One or more `Child` dataset pairings collapsed into the typed
    /// Child driver.
    Child { names: Vec<String> },
}

impl BasicMatch {
    /// `name` is the right dataset's match name, resolved against
    /// the submitted datasets' `name` attributes; `keys` are the
    /// ordered `(left, right)` column-name pairs both sides join on —
    /// equal names on both sides for the shared-key form; `join`
    /// selects [`JoinType::Inner`] or [`JoinType::Left`].
    pub fn new(name: impl Into<String>, keys: Vec<(String, String)>, join: JoinType) -> Self {
        Self {
            name: name.into(),
            keys,
            join,
            mode: BasicMatchMode::Basic,
        }
    }

    /// A `SUPP<domain>` supplemental qualifier pivot: `name` is the
    /// right dataset's inventory match name (for example `SUPPAA`),
    /// with the fixed `USUBJID` key pair and inner pairing of the YAML
    /// supplemental form.
    pub fn supplemental(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            keys: vec![("USUBJID".to_string(), "USUBJID".to_string())],
            join: JoinType::Inner,
            mode: BasicMatchMode::Supplemental,
        }
    }

    /// A `RELREC` relationship pairing. `wildcard` is the declared
    /// wildcard text: `None` or `Some("**")` for the default pattern,
    /// `Some("__")` for the explicit placeholder, or a concrete domain
    /// such as `Some("PC")` restricting the pairing to that
    /// counterpart. Keys and join type are derived by the pairing.
    pub fn relrec(wildcard: Option<String>) -> Self {
        Self {
            name: "RELREC".to_string(),
            keys: Vec::new(),
            join: JoinType::Inner,
            mode: BasicMatchMode::Relrec { wildcard },
        }
    }

    /// One or more `Child` dataset pairings. `names` are the declared
    /// child selectors (`SUPP--`, `RELREC`, or `CO`); `keys` are the
    /// explicit shared-key pairs the YAML form declares for the first
    /// child item. Ordinary Child pairings admit only the shared
    /// `USUBJID` key; a `SUPP--` schema lookup may instead declare
    /// `USUBJID`, `IDVAR`, and `IDVARVAL` beside its referenced-domain
    /// operation. Join type is derived by the Child driver.
    pub fn child(names: Vec<String>, keys: Vec<(String, String)>) -> Self {
        Self {
            name: names.first().cloned().unwrap_or_default(),
            keys,
            join: JoinType::Inner,
            mode: BasicMatchMode::Child { names },
        }
    }
}

/// The shape a [`RuleOperation`] carries — only the adopted
/// `Operations` operators, so the type expresses no unadopted
/// forms.
#[derive(Clone)]
enum OperationKind {
    /// A dictionary-version read resolved off `ReferenceData` —
    /// `from_define` selects the declared `ExternalCodeList`
    /// `Version` over the registered dictionary's distribution
    /// version.
    ExternalDictionaryVersion {
        dictionary_type: ExternalDictionaryType,
        from_define: bool,
    },
    /// `record_count` — an ungrouped scalar per-dataset count, or a
    /// grouped per-row count of each row's composite key group.
    RecordCount {
        /// The optional existence column restricting the count.
        name: Option<String>,
        /// The grouping key columns, in declaration order.
        group: Option<Vec<String>>,
    },
    /// `distinct` — an ungrouped set of collected values membership
    /// leaves reference by `$id`, or a grouped set per key that grouped
    /// containment leaves read through `name: $id`. A single key keeps
    /// the cross-table contract; two or more form a composite tuple
    /// key.
    Distinct {
        /// The collected column; required, like the YAML key.
        name: String,
        /// The grouping key columns, in declaration order.
        group: Option<Vec<String>>,
    },
    /// `min_date` — a scalar text result a date comparison operand
    /// or output variable binds by `$id`; `group` makes it a per-row
    /// aggregate like [`Self::RecordCount`].
    MinDate {
        /// The date column; required, like the YAML key.
        name: String,
        /// The grouping key columns, in declaration order.
        group: Option<Vec<String>>,
    },
    /// `max_date` — the [`Self::MinDate`] scan with the reversed
    /// comparison.
    MaxDate {
        /// The date column; required, like the YAML key.
        name: String,
        /// The grouping key columns, in declaration order.
        group: Option<Vec<String>>,
    },
    /// `min` — a numeric per-row aggregate over the named column's
    /// smallest value; `group` joins per key like [`Self::RecordCount`].
    Min {
        /// The aggregated `Int64`/`Float64` column.
        name: String,
        /// The grouping key columns, in declaration order.
        group: Option<Vec<String>>,
    },
    /// `mean` — the scalar arithmetic mean of the named column, always
    /// `Float64`. Grouped means are outside the adopted shape.
    Mean {
        /// The aggregated `Int64`/`Float64` column.
        name: String,
    },
    /// `max` — a typed per-row aggregate over the named column's
    /// largest value; `group` joins per key like
    /// [`Self::RecordCount`]. A `name` in `$`-form instead names an
    /// earlier grouped `record_count` whose largest group count the
    /// result reports — that shape reads no table.
    Max {
        /// The aggregated column, or a `$id` of an earlier grouped
        /// `record_count`.
        name: String,
        /// The grouping key columns, in declaration order.
        group: Option<Vec<String>>,
    },
    /// `dy` — the per-pair study-day difference of a target date
    /// column against the matched dataset's `RFSTDTC`, a joined
    /// `Int64` a comparison leaf operand or an output binds by
    /// `$id`. Adopted only inside a Basic `Match Datasets`
    /// pairing; `domain`, `filter`, and `group` do not apply.
    Dy {
        /// The target's date column; required, like the YAML key.
        name: String,
    },
    /// `minus` — a typed string list `Output Variables` may
    /// reference and list Check leaves read. `name`/`subtract` are
    /// [`ListOperand`]s — literal lists or `$id`s of earlier
    /// list-producing operations.
    Minus {
        /// The operand the difference starts from.
        name: ListOperand,
        /// The operand whose values are removed.
        subtract: ListOperand,
        /// `false` folds both sides through Unicode uppercase and
        /// reports the retained `name` values folded.
        case_sensitive: bool,
    },
    /// `intersect` — like [`Self::Minus`], keeping the `name` values
    /// that also appear in `subtract`, in `name`'s first-occurrence
    /// order; the surviving text is the matched `subtract` value's.
    Intersect {
        /// The operand whose values are kept.
        name: ListOperand,
        /// The operand whose membership is tested.
        subtract: ListOperand,
        /// `false` folds both sides through Unicode uppercase and
        /// reports the matched `subtract` values folded.
        case_sensitive: bool,
    },
    /// `study_domains` — the unique domains of the submitted
    /// datasets, in submission order.
    StudyDomains,
    /// `get_column_order_from_dataset` — the target dataset's
    /// declared column names, ASCII-uppercased in schema order.
    ColumnOrder,
    /// `get_countries` — the sorted `alpha_3` codes of the selected
    /// codelist; `None` selects the combined list.
    Countries {
        /// The codelist selector — `"ISO 3166"`, `"GENC"`, or
        /// `None`/anything else for the combined list.
        codelist: Option<String>,
    },
    /// `dataset_names` — the submitted dataset names in input order,
    /// read by a case-insensitive affix membership leaf or projected
    /// as a `StringList` output. Dataset Metadata Check only.
    DatasetNames,
    /// `extract_metadata` — a scalar read of one dataset attribute:
    /// `dataset_size` feeds a scalar comparison; `dataset_name`
    /// binds a symbolic `does_not_equal_string_part` operand or a
    /// text output.
    ExtractMetadata {
        /// The attribute to read — `dataset_name` or `dataset_size`.
        name: String,
    },
    /// `define_variable_metadata` — a per-variable Define-XML
    /// attribute read: the result is a row-invariant typed scalar.
    /// Boolean `is_collected` results feed scalar Boolean equality
    /// leaves; scalar and text-list operation results project through
    /// `Output Variables` where the rowspace supports them.
    DefineVariableMetadata {
        /// The Define variable name — plain or `--`-prefixed.
        name: String,
        /// The attribute to read — `define_variable_name`,
        /// `define_variable_label`, `define_variable_origin_type`,
        /// `define_variable_is_collected`, or `define_variable_ccode`.
        attribute_name: String,
    },
    /// `variable_exists` — a Boolean schema result a Domain Presence
    /// `variable_is_null` — whether every cell of the named column is missing.
    VariableIsNull {
        /// The scanned column.
        name: String,
    },
    /// `equal_to` leaf and output binds.
    VariableExists {
        /// The variable name — canonical or `--`-prefixed.
        name: String,
    },
    /// `variable_count` — a study-wide integer schema result a
    /// Dataset-sensitivity integer comparison leaf and output binds.
    VariableCount {
        /// The variable name — canonical or `--`-prefixed.
        name: String,
    },
    /// `domain_is_custom` — whether the target domain is absent from
    /// the loaded IG.
    DomainIsCustom,
    /// `related_domain_is_custom` — whether the target entry's parent
    /// domain is absent from the loaded IG.
    RelatedDomainIsCustom,
    /// `domain_label` — the target domain's IG label.
    DomainLabel,
    /// A CDISC Library list read resolved against the target domain
    /// and class.
    LibraryList(LibraryListQuery),
    /// A row-keyed list read whose key cell selects the membership
    /// list for each row.
    RowList(RowListQuery),
    /// A submission-wide variable-length aggregate.
    VariableLength(LengthMeasure),
    /// The per-variable measured maximum value length projected in a
    /// submitted-cell evaluation.
    ProjectedValueLengthMax,
    /// `define_extensible_codelists` — Define extended-term coded
    /// values in request/declaration order.
    DefineExtensibleCodelists {
        /// The requested codelist names, or a sole `ALL`.
        codelists: Vec<String>,
    },
    /// `define_extended_terms_in_ct` — extensible-codelist terms
    /// duplicating a selected CT package term.
    DefineExtendedTermsInCt {
        /// `false` folds Unicode case in the term comparison.
        case_sensitive: bool,
    },
    /// `valid_define_external_dictionary_version` — whether the
    /// Define-declared version exactly equals the loaded version.
    ValidDefineExternalDictionaryVersion {
        /// The dictionary family.
        dictionary_type: ExternalDictionaryType,
    },
    /// A CT list read — `get_codelist_attributes` or
    /// `valid_codelist_dates` — resolved against `ReferenceData`;
    /// the runtime's selected packages choose the version.
    CtList(CtListQuery),
    /// `codelist_terms` — the term or codelist values of the named
    /// codelists in one fixed CT package.
    CodelistTerms {
        /// The requested submission-value names.
        codelists: Vec<String>,
        /// `codelist` or `term`.
        level: crate::operations::CodelistLevel,
        /// `code` or `value`.
        returntype: crate::operations::CodelistReturnType,
        /// The fixed package id; `None` uses the caller's single
        /// provided package.
        package: Option<CtPackageId>,
    },
    /// `codelist_extensible` — whether the exactly named codelist of
    /// one fixed CT package is extensible.
    CodelistExtensible {
        /// The submission-value name, matched byte-for-byte.
        codelist: String,
        /// The fixed package id; `None` uses the caller's single
        /// provided package.
        package: Option<CtPackageId>,
    },
    /// `map` — one typed text value per original row from exact
    /// key-cell matching; a single keyless item is a constant
    /// assignment. Reads the original target table of a Match-less
    /// Record Data rule; `domain`/`filter` do not apply.
    Map {
        /// The lookup items in declaration order.
        entries: Vec<crate::operations::MapEntry>,
    },
    /// `split_by` — one typed text list per original row, splitting
    /// the input string cell byte-exactly on a nonempty literal
    /// delimiter. Reads the original target table of a Match-less
    /// Record Data rule; `domain`/`filter` do not apply.
    SplitBy {
        /// The physical input string column.
        name: String,
        /// The nonempty literal delimiter.
        delimiter: String,
    },
    /// `valid_external_dictionary_code` — one typed Boolean per
    /// original row, whether the input cell matches a dictionary
    /// code. Reads the original target table of a Match-less Record
    /// Data rule; `domain`/`filter` do not apply.
    ValidExternalDictionaryCode {
        /// The physical input column.
        name: String,
        /// The dictionary family.
        dictionary_type: ExternalDictionaryType,
        /// The MedDRA `dictionary_term_type` level.
        term_type: Option<String>,
        /// `false` folds Unicode case in the comparison.
        case_sensitive: bool,
    },
    /// `valid_external_dictionary_value` — the term lookup sharing
    /// the code lookup's row contract.
    ValidExternalDictionaryValue {
        /// The physical input column.
        name: String,
        /// The dictionary family.
        dictionary_type: ExternalDictionaryType,
        /// The MedDRA `dictionary_term_type` level.
        term_type: Option<String>,
        /// `false` folds Unicode case in the comparison.
        case_sensitive: bool,
    },
}

/// One `Operations` item for a code-built [`Rule`]. A result has a
/// unique `$id` and can be referenced from a Check, another operation,
/// or an output where its result type and granularity fit. The same
/// definition validation applies to YAML and code-built rules.
#[derive(Clone)]
pub struct RuleOperation {
    id: String,
    kind: OperationKind,
    filter: Vec<(String, String)>,
    domain: Option<String>,
}

impl RuleOperation {
    /// The declared result id.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// A `record_count` operation: `id` is the `$`-prefixed result
    /// name a scalar count Check compares; `name` only validates the
    /// column's existence — its null cells still count (`None`
    /// counts every row). `group` is the ordered grouping columns:
    /// `None` leaves the count ungrouped, while `Some(keys)` makes each
    /// row report the size of its key tuple's group in the source.
    pub fn record_count(
        id: impl Into<String>,
        name: Option<String>,
        group: Option<Vec<String>>,
    ) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::RecordCount { name, group },
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `distinct` operation: `id` is the `$`-prefixed result name a
    /// membership leaf references through
    /// [`Plan::is_contained_by_operation`]; `name` is the collected
    /// column. `group` is the ordered grouping columns: `None`
    /// collects one ungrouped set, while `Some(keys)` collects a set
    /// per key tuple that grouped containment leaves read through
    /// `name: $id`. A single key keeps the cross-table contract
    /// — an explicit `domain` on a separate source, no filter; two or
    /// more keys form a composite group that may share the target table
    /// and carry `filter` via [`Self::with_domain`]/[`Self::with_filter`].
    pub fn distinct(
        id: impl Into<String>,
        name: impl Into<String>,
        group: Option<Vec<String>>,
    ) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::Distinct {
                name: name.into(),
                group,
            },
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `min_date` operation: `id` is the `$`-prefixed result name a
    /// date comparison operand or an `Output Variables` entry
    /// references; `name` is the date column the earliest complete
    /// local calendar date is taken from — `""` when no cell
    /// qualifies. With ordered grouping keys, each row receives the
    /// earliest date for its key tuple; `None` leaves it ungrouped.
    pub fn min_date(
        id: impl Into<String>,
        name: impl Into<String>,
        group: Option<Vec<String>>,
    ) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::MinDate {
                name: name.into(),
                group,
            },
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `max_date` operation — [`Self::min_date`] with the reversed
    /// comparison.
    pub fn max_date(
        id: impl Into<String>,
        name: impl Into<String>,
        group: Option<Vec<String>>,
    ) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::MaxDate {
                name: name.into(),
                group,
            },
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `min` operation over an `Int64`/`Float64` column. With ordered
    /// grouping keys, each row receives the smallest value for its key tuple;
    /// `None` leaves it ungrouped.
    pub fn min(id: impl Into<String>, name: impl Into<String>, group: Option<Vec<String>>) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::Min {
                name: name.into(),
                group,
            },
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A scalar `mean` operation over an `Int64`/`Float64` column. The
    /// result is always `Float64`; grouped means are outside the adopted shape.
    pub fn mean(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::Mean { name: name.into() },
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `max` operation: `id` is the `$`-prefixed result name a
    /// comparison leaf or an `Output Variables` entry references;
    /// `name` is the column whose largest value each row reports —
    /// text compares raw, and date text is kept as stored. A `name`
    /// in `$`-form instead names an earlier grouped `record_count`
    /// result, reporting the largest group count; that reference shape
    /// reads no table, so `domain`, `group`, and a nonempty `filter`
    /// are rejected during rule validation. Otherwise `group` is the ordered
    /// grouping columns: `None` leaves the aggregate ungrouped, while
    /// `Some(keys)` makes each row report the largest `name` value of
    /// its key tuple's group in the source.
    pub fn max(id: impl Into<String>, name: impl Into<String>, group: Option<Vec<String>>) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::Max {
                name: name.into(),
                group,
            },
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `dy` operation: `id` is the `$`-prefixed result name a
    /// comparison leaf operand or an `Output Variables` entry
    /// references; `name` is the target's date column whose joined
    /// difference from the matched dataset's `RFSTDTC` each pair
    /// reports. Adopted only beside a Basic `Match Datasets`
    /// pairing.
    pub fn dy(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::Dy { name: name.into() },
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `map` operation: `id` is the `$`-prefixed result name a
    /// comparison leaf or an `Output Variables` entry references.
    /// `entries` is the nonempty lookup: outside the single
    /// keyless-item constant assignment every item shares one nonempty
    /// key column set, string cells match exactly, duplicate
    /// conditions are a definition error, and unmatched tuples or
    /// null key cells produce a typed null. Key columns are physical
    /// names as written — including lowercase or dotted entity
    /// columns — except that a canonical `--NAME` expands against the
    /// target domain. Each original row
    /// receives one value in row order. Adopted only in a Match-less
    /// Record Data rule; `filter`/`domain` don't apply and flag
    /// `invalid` if set through [`Self::with_filter`]/[`Self::with_domain`].
    pub fn map(id: impl Into<String>, entries: Vec<crate::operations::MapEntry>) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::Map { entries },
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `split_by` operation: `id` is the `$`-prefixed result name a
    /// same-row `is_not_contained_by` leaf or an `Output Variables`
    /// entry references. `name` is the physical input string column;
    /// a canonical `--NAME` expands against the target domain.
    /// `delimiter` is a nonempty literal string matched byte-exactly —
    /// never as a regular expression — including when it contains
    /// multiple characters. Split order, duplicates, and empty
    /// elements are preserved; an empty input is `[""]`, and an input
    /// null is an outer null list. Each original row receives one
    /// list in row order. Adopted only in a Match-less Record Data
    /// rule; `filter`/`domain` don't apply and flag `invalid` if set
    /// through [`Self::with_filter`]/[`Self::with_domain`].
    pub fn split_by(
        id: impl Into<String>,
        name: impl Into<String>,
        delimiter: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::SplitBy {
                name: name.into(),
                delimiter: delimiter.into(),
            },
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `valid_external_dictionary_code` operation: `id` is the
    /// `$`-prefixed result name a Boolean equality leaf or an
    /// `Output Variables` entry references; `name` is the physical
    /// input column — a canonical `--NAME` expands against the target
    /// domain. Each original row reports whether its cell matches a
    /// code of the external dictionary supplied at evaluation;
    /// null, empty, and unmatched cells are `false`. MedDRA requires
    /// a `term_type` in `LLT`/`PT`/`HLT`/`HLGT`/`SOC`; every other
    /// family takes `None`. `case_sensitive: false` Unicode-lowercases
    /// both sides of the comparison. Adopted only in a Match-less
    /// Record Data rule; `filter`/`domain` don't apply and flag
    /// `invalid` if set through [`Self::with_filter`]/[`Self::with_domain`].
    pub fn valid_external_dictionary_code(
        id: impl Into<String>,
        name: impl Into<String>,
        dictionary_type: ExternalDictionaryType,
        term_type: Option<String>,
        case_sensitive: bool,
    ) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::ValidExternalDictionaryCode {
                name: name.into(),
                dictionary_type,
                term_type,
                case_sensitive,
            },
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `valid_external_dictionary_value` operation — the term
    /// lookup sharing [`Self::valid_external_dictionary_code`]'s
    /// contract. LOINC has no adopted term lookup.
    pub fn valid_external_dictionary_value(
        id: impl Into<String>,
        name: impl Into<String>,
        dictionary_type: ExternalDictionaryType,
        term_type: Option<String>,
        case_sensitive: bool,
    ) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::ValidExternalDictionaryValue {
                name: name.into(),
                dictionary_type,
                term_type,
                case_sensitive,
            },
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `minus` operation: `id` is the `$`-prefixed result name an
    /// `Output Variables` entry references or a list Check leaf
    /// reads. `name` is the literal string list the difference
    /// starts from (empty allowed — unlike `Check` list literals —
    /// and `$`-shaped items stay text); `subtract` is the `$id` of
    /// an earlier `distinct` that reads the evaluated dataset, whose
    /// values are removed. Matching is byte-exact and the result
    /// keeps `name`'s first-occurrence order. For operand lists or
    /// folded matching see [`Self::minus_lists`];
    /// `filter`/`domain` don't apply and flag `unsupported` if set
    /// through [`Self::with_filter`]/[`Self::with_domain`].
    pub fn minus(
        id: impl Into<String>,
        name: impl IntoIterator<Item = String>,
        subtract: impl Into<String>,
    ) -> Self {
        Self::minus_lists(
            id,
            ListOperand::Values(name.into_iter().collect()),
            ListOperand::Operation(subtract.into()),
            true,
        )
    }

    /// A `minus` operation over [`ListOperand`]s — literal lists or
    /// `$id`s of earlier list-producing operations (`distinct`,
    /// `minus`, `intersect`, `study_domains`,
    /// `get_column_order_from_dataset`, `get_countries`,
    /// `dataset_names`). `case_sensitive: false` folds both sides
    /// through Unicode uppercase and reports the retained `name`
    /// values folded.
    pub fn minus_lists(
        id: impl Into<String>,
        name: ListOperand,
        subtract: ListOperand,
        case_sensitive: bool,
    ) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::Minus {
                name,
                subtract,
                case_sensitive,
            },
            filter: Vec::new(),
            domain: None,
        }
    }

    /// An `intersect` operation: `id` is the `$`-prefixed result
    /// name; `name`/`subtract` are [`ListOperand`]s like
    /// [`Self::minus_lists`]. The result keeps the `name` values
    /// that also appear in `subtract`, in `name`'s first-occurrence
    /// order — the surviving text is the matched `subtract` value's
    /// (its fold under `case_sensitive: false`); each `subtract`
    /// value matches once.
    pub fn intersect(
        id: impl Into<String>,
        name: ListOperand,
        subtract: ListOperand,
        case_sensitive: bool,
    ) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::Intersect {
                name,
                subtract,
                case_sensitive,
            },
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `study_domains` operation: `id` is the `$`-prefixed result
    /// name — the unique domains of the submitted datasets, in
    /// submission order. A list Check leaf reads it or an `Output
    /// Variables` entry projects it as a `StringList`;
    /// `filter`/`domain` flag `unsupported` if set.
    pub fn study_domains(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::StudyDomains,
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `get_column_order_from_dataset` operation: `id` is the
    /// `$`-prefixed result name — the evaluated dataset's declared
    /// column names, ASCII-uppercased in schema order. A missing
    /// submission schema reports `missing_attribute` at evaluation.
    pub fn get_column_order_from_dataset(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::ColumnOrder,
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `get_countries` operation: `id` is the `$`-prefixed result
    /// name — the sorted `alpha_3` codes of the codelist `codelist`
    /// selects: `"ISO 3166"`, `"GENC"`, or `None`/anything else for
    /// the combined list.
    pub fn get_countries(id: impl Into<String>, codelist: Option<String>) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::Countries { codelist },
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `get_codelist_attributes` operation: `id` is the `$`-prefixed
    /// result name a membership leaf or an `Output Variables` entry
    /// references. Which package bodies the read uses is a reference
    /// choice — the runtime's selected CT packages decide the
    /// version — so the operation declares no selector itself.
    pub fn get_codelist_attributes(
        id: impl Into<String>,
        attribute: CtAttribute,
        conditions: Vec<CtCondition>,
    ) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::CtList(CtListQuery::Attributes {
                attribute,
                conditions,
                packages: None,
                version: None,
            }),
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `valid_codelist_dates` operation: `id` is the `$`-prefixed
    /// result name a membership leaf or output references;
    /// `package_types` is the explicit family list (`None` derives it
    /// from the Library IG product, an empty list yields an empty
    /// result). The published-date catalog is a reference input.
    pub fn valid_codelist_dates(id: impl Into<String>, package_types: Option<Vec<String>>) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::CtList(CtListQuery::ValidDates { package_types }),
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `codelist_terms` operation: `id` is the `$`-prefixed result
    /// name a membership leaf or an `Output Variables` entry
    /// references; `codelists` is the nonempty list of submission-value
    /// names (matched ASCII case-insensitively), `level` and
    /// `returntype` select one of the four adopted combinations, and
    /// `package` fixes the CT package — `None` requires the evaluation
    /// to provide exactly one. Source inputs do not apply.
    pub fn codelist_terms(
        id: impl Into<String>,
        codelists: Vec<String>,
        level: crate::operations::CodelistLevel,
        returntype: crate::operations::CodelistReturnType,
        package: Option<CtPackageId>,
    ) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::CodelistTerms {
                codelists,
                level,
                returntype,
                package,
            },
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `codelist_extensible` operation: `id` is the `$`-prefixed
    /// result name a Boolean equality leaf or output references;
    /// `codelist` is the submission-value name matched byte-for-byte.
    /// The result is `true`/`false`, or a typed null when the list's
    /// `extensible` attribute is absent. `package` fixes the CT
    /// package — `None` requires the evaluation to provide exactly
    /// one. Source inputs do not apply.
    pub fn codelist_extensible(
        id: impl Into<String>,
        codelist: impl Into<String>,
        package: Option<CtPackageId>,
    ) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::CodelistExtensible {
                codelist: codelist.into(),
                package,
            },
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `dataset_names` operation: `id` is the `$`-prefixed result
    /// name a case-insensitive prefix/suffix membership leaf reads —
    /// [`Plan::prefix_is_not_contained_by_operation`]/
    /// [`Plan::suffix_is_not_contained_by_operation`] — or an
    /// `Output Variables` entry projects as a `StringList`. Adopted
    /// only in a Dataset Metadata Check; `filter`/`domain` flag
    /// `unsupported` if set.
    pub fn dataset_names(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::DatasetNames,
            filter: Vec::new(),
            domain: None,
        }
    }

    /// An `extract_metadata` operation: `id` is the `$`-prefixed
    /// result name; `name` is the attribute to read —
    /// `"dataset_size"` yields a scalar count a comparison leaf in a
    /// Dataset Metadata Check reads, `"dataset_name"` yields text a
    /// symbolic [`Plan::does_not_equal_string_part`] operand or an
    /// `Output Variables` entry in a `Record`-sensitivity Record Data
    /// check reads. `filter`/`domain` flag `unsupported` if set.
    pub fn extract_metadata(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::ExtractMetadata { name: name.into() },
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `valid_define_external_dictionary_version` operation. The
    /// Boolean result is exact version equality; either missing side
    /// reports `missing_reference`.
    pub fn valid_define_external_dictionary_version(
        id: impl Into<String>,
        dictionary_type: ExternalDictionaryType,
    ) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::ValidDefineExternalDictionaryVersion { dictionary_type },
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `define_variable_metadata` operation: `id` is the
    /// `$`-prefixed result name, `name` the Define variable —
    /// canonical or `--`-prefixed — and `attribute_name` one of
    /// `"define_variable_name"`, `"define_variable_label"`,
    /// `"define_variable_origin_type"`, and
    /// `"define_variable_is_collected"`. The collected attribute
    /// binds a comparison leaf's `$id` name — `equal_to` against a
    /// `"True"`/`"False"` text — or an `Output Variables` entry; the
    /// text attributes are outputs only. Adopted only in a Value
    /// Check against Define XML Variable; `filter`/`domain` flag
    /// `unsupported` if set.
    /// `get_external_dictionary_version` — the distribution version
    /// of the registered `dictionary_type` dictionary. Resolved once
    /// per rule off `ReferenceData`, before any table load; a missing
    /// dictionary or version reports `missing_reference`. Adopted only
    /// in a Record Data rule at `Sensitivity: Record`.
    pub fn get_external_dictionary_version(
        id: impl Into<String>,
        dictionary_type: ExternalDictionaryType,
    ) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::ExternalDictionaryVersion {
                dictionary_type,
                from_define: false,
            },
            filter: Vec::new(),
            domain: None,
        }
    }

    /// `get_define_external_dictionary_version` — the
    /// `ExternalCodeList` `Version` the parsed Define-XML declares for
    /// `dictionary_type`. Same context and error contract as
    /// [`Self::get_external_dictionary_version`].
    pub fn get_define_external_dictionary_version(
        id: impl Into<String>,
        dictionary_type: ExternalDictionaryType,
    ) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::ExternalDictionaryVersion {
                dictionary_type,
                from_define: true,
            },
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `define_variable_metadata` operation: `id` is the
    /// `$`-prefixed result name, `name` the Define variable —
    /// canonical or `--`-prefixed — and `attribute_name` one of the
    /// four adopted attributes.
    pub fn define_variable_metadata(
        id: impl Into<String>,
        name: impl Into<String>,
        attribute_name: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::DefineVariableMetadata {
                name: name.into(),
                attribute_name: attribute_name.into(),
            },
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `domain_label` operation: the target domain's IG label as a
    /// nullable text scalar. Source inputs do not apply.
    pub fn domain_label(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::DomainLabel,
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `standard_domains` Library list operation, optionally
    /// restricted to one class.
    pub fn standard_domains(id: impl Into<String>, domain_class: Option<String>) -> Self {
        Self::library_list(id, LibraryListQuery::StandardDomains { domain_class })
    }

    /// A `get_library_class_domains` Library list operation, optionally
    /// restricted to one exact class name.
    pub fn get_library_class_domains(id: impl Into<String>, domain_class: Option<String>) -> Self {
        Self::library_list(id, LibraryListQuery::LibraryClassDomains { domain_class })
    }

    /// An `expected_variables` Library list operation.
    pub fn expected_variables(id: impl Into<String>) -> Self {
        Self::library_list(id, LibraryListQuery::ExpectedVariables)
    }

    /// A `required_variables` Library list operation.
    pub fn required_variables(id: impl Into<String>) -> Self {
        Self::library_list(id, LibraryListQuery::RequiredVariables)
    }

    /// A `permissible_variables` Library list operation.
    pub fn permissible_variables(id: impl Into<String>) -> Self {
        Self::library_list(id, LibraryListQuery::PermissibleVariables)
    }

    /// A `get_column_order_from_library` operation.
    pub fn get_column_order_from_library(id: impl Into<String>) -> Self {
        Self::library_list(id, LibraryListQuery::ColumnOrder)
    }

    /// A `get_model_column_order` operation.
    pub fn get_model_column_order(id: impl Into<String>) -> Self {
        Self::library_list(id, LibraryListQuery::ModelColumnOrder)
    }

    /// A `get_parent_model_column_order` operation.
    pub fn get_parent_model_column_order(id: impl Into<String>) -> Self {
        Self::library_list(id, LibraryListQuery::ParentModelColumnOrder)
    }

    /// A `variable_names` Library list operation over every IG domain.
    pub fn variable_names(id: impl Into<String>) -> Self {
        Self::library_list(id, LibraryListQuery::VariableNames)
    }

    /// A `get_dataset_filtered_variables` operation filtered by role
    /// and intersected with the target entry's schema.
    pub fn get_dataset_filtered_variables(
        id: impl Into<String>,
        key_value: impl Into<String>,
    ) -> Self {
        Self::library_list(
            id,
            LibraryListQuery::DatasetFilteredVariables {
                role: key_value.into(),
            },
        )
    }

    /// A `get_model_filtered_variables` operation filtered by role.
    pub fn get_model_filtered_variables(
        id: impl Into<String>,
        key_value: impl Into<String>,
    ) -> Self {
        Self::library_list(
            id,
            LibraryListQuery::ModelFilteredVariables {
                role: key_value.into(),
            },
        )
    }

    fn library_list(id: impl Into<String>, query: LibraryListQuery) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::LibraryList(query),
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A row-keyed `get_codelist_attributes` operation: each cell of
    /// `version_column` selects its CT membership list.
    pub fn row_codelist_attributes(
        id: impl Into<String>,
        attribute: CtAttribute,
        conditions: Vec<CtCondition>,
        version_column: impl Into<String>,
        packages: Option<Vec<CtPackageId>>,
    ) -> Self {
        Self::row_list(
            id,
            RowListQuery {
                key: version_column.into(),
                kind: RowListKind::Ct(CtListQuery::Attributes {
                    attribute,
                    conditions,
                    packages,
                    version: None,
                }),
            },
        )
    }

    /// A `label_referenced_variable_metadata` row-keyed Library read.
    /// `attribute` is `"role"` or `"name"`.
    pub fn label_referenced_variable_metadata(
        id: impl Into<String>,
        name: impl Into<String>,
        attribute: impl Into<String>,
    ) -> Self {
        Self::row_list(
            id,
            RowListQuery {
                key: name.into(),
                kind: RowListKind::LibraryLabel {
                    attribute: attribute.into(),
                },
            },
        )
    }

    /// A `referenced_domain_variable_names` row-keyed inventory read.
    /// `domain` is the child selector declared by the YAML form.
    pub fn referenced_domain_variable_names(
        id: impl Into<String>,
        name: impl Into<String>,
        domain: impl Into<String>,
    ) -> Self {
        Self::row_list(
            id,
            RowListQuery {
                key: name.into(),
                kind: RowListKind::ReferencedDomainVariables {
                    child: domain.into(),
                },
            },
        )
    }

    fn row_list(id: impl Into<String>, query: RowListQuery) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::RowList(query),
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `global_max_variable_length` operation.
    pub fn global_max_variable_length(id: impl Into<String>) -> Self {
        Self::variable_length(id, LengthMeasure::DeclaredMax)
    }

    /// A `global_min_variable_length` operation.
    pub fn global_min_variable_length(id: impl Into<String>) -> Self {
        Self::variable_length(id, LengthMeasure::DeclaredMin)
    }

    /// A `max_variable_value_length` operation.
    pub fn max_variable_value_length(id: impl Into<String>) -> Self {
        Self::variable_length(id, LengthMeasure::MeasuredMax)
    }

    fn variable_length(id: impl Into<String>, measure: LengthMeasure) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::VariableLength(measure),
            filter: Vec::new(),
            domain: None,
        }
    }

    /// The fixed projected per-variable measured maximum value length
    /// used by `Value Check with Variable Metadata` rules.
    pub fn projected_value_length_max(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::ProjectedValueLengthMax,
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `define_extensible_codelists` operation: `id` is the
    /// `$`-prefixed result name a membership leaf or output entry
    /// references.
    pub fn define_extensible_codelists(id: impl Into<String>, codelists: Vec<String>) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::DefineExtensibleCodelists { codelists },
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `define_extended_terms_in_ct` operation. `case_sensitive:
    /// false` folds Unicode case in the term comparison.
    pub fn define_extended_terms_in_ct(id: impl Into<String>, case_sensitive: bool) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::DefineExtendedTermsInCt { case_sensitive },
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `domain_is_custom` operation: `id` is the `$`-prefixed
    /// Boolean result name an `equal_to` comparison or an `Output
    /// Variables` entry references. The result is whether the target
    /// domain is absent from the loaded CDISC Library IG.
    pub fn domain_is_custom(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::DomainIsCustom,
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `related_domain_is_custom` operation: the result is whether
    /// the target entry's explicit parent domain is absent from the
    /// loaded CDISC Library IG. Source inputs do not apply.
    pub fn related_domain_is_custom(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::RelatedDomainIsCustom,
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `variable_exists` operation: `id` is the `$`-prefixed
    /// result name; `name` is the variable — canonical or
    /// `--`-prefixed — whose schema presence the Boolean result
    /// carries. A [`DomainCondition::operation_equals`] leaf and an
    /// `Output Variables` entry bind it in a Domain Presence rule;
    /// `domain` selects an explicit source dataset by domain, the
    /// A `variable_is_null` operation over the named column.
    pub fn variable_is_null(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::VariableIsNull { name: name.into() },
            filter: Vec::new(),
            domain: None,
        }
    }

    /// target otherwise.
    pub fn variable_exists(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::VariableExists { name: name.into() },
            filter: Vec::new(),
            domain: None,
        }
    }

    /// A `variable_count` operation: `id` is the `$`-prefixed result
    /// name; `name` is the variable — canonical or `--`-prefixed —
    /// whose declaration count across the submission's schemas the
    /// integer result carries. An Int64 comparison leaf and an
    /// `Output Variables` entry bind it in a Dataset-sensitivity
    /// Record Data rule; `filter`/`domain` flag `unsupported` if set.
    pub fn variable_count(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: OperationKind::VariableCount { name: name.into() },
            filter: Vec::new(),
            domain: None,
        }
    }

    /// The `domain` selector the source dataset resolves by; without
    /// it the operation reads the evaluated dataset. `ALL` and
    /// derived selectors are recognized but unsupported.
    pub fn with_domain(mut self, domain: impl Into<String>) -> Self {
        self.domain = Some(domain.into());
        self
    }

    /// `(column, value)` equality conditions ANDed per row — the
    /// `filter` counterpart. Empty values and `%`/`&`-suffixed
    /// wildcard forms are recognized but unsupported.
    pub fn with_filter(mut self, filter: Vec<(String, String)>) -> Self {
        self.filter = filter;
        self
    }
}

/// The check tree a [`Rule`] evaluates: a column-level `Plan` for
/// `Record Data`, or a [`DomainCondition`] over the dataset inventory
/// for `Domain Presence Check`.
#[derive(Clone)]
enum RuleCheck {
    Record(Plan),
    DomainPresence(DomainCondition),
}

/// A code-built rule: a Boolean check tree plus its finding
/// message, sensitivity, output variables, and scope — the
/// programmatic sibling of the YAML document, evaluating through the
/// same engine with the same [`SubmissionReport`] shape.
///
/// A `Record Data` rule's `check` holds comparison, presence,
/// regular-expression, string, date, enumerated-column,
/// whole-table, adjacent-row, and
/// fixed-list membership leaves under `all`/`any`/`not` groups, and
/// [`Rule::with_basic_match`] joins the evaluated table to a named
/// dataset; a `Domain Presence Check` rule's `check` is a
/// [`DomainCondition`] over the dataset inventory. Validation
/// happens at evaluation time, before any inventory
/// or table access: a shape violation reports `Error` and a
/// recognized-but-unsupported form `Unsupported` on the submission
/// report itself, with no per-dataset reports, and no table is ever
/// loaded for a rejected definition. Code diagnostics carry a
/// definition path but no source position.
#[derive(Clone)]
pub struct Rule {
    id: Option<String>,
    check: RuleCheck,
    /// The metadata projection this rule evaluates — `Some` for the
    /// [`Self::dataset_metadata`]/[`Self::variable_metadata`]
    /// constructors sharing the record-data shape, `None` otherwise.
    rule_type: RuleTypeKind,
    message: String,
    sensitivity: Sensitivity,
    output_variables: Vec<String>,
    scope: Scope,
    basic_match: Option<BasicMatch>,
    operations: Vec<RuleOperation>,
    /// The `Grouping_Variables` names in declaration order — read
    /// only under `Sensitivity: Group`; a Record rule accepts and
    /// ignores them.
    grouping: Vec<String>,
}

impl Rule {
    /// A `Record Data` rule. `check` is the Boolean check tree —
    /// `Plan::all`/`any`/`not` groups over comparison, presence,
    /// regular-expression, string, date, enumerated-column,
    /// whole-table, adjacent-row, fixed-list and
    /// operation-set membership leaves;
    /// `message` is the finding message; `sensitivity` the
    /// finding granularity. An empty fixed membership list is a
    /// definition error, matching YAML.
    pub fn record_data(check: Plan, message: impl Into<String>, sensitivity: Sensitivity) -> Self {
        Self {
            id: None,
            check: RuleCheck::Record(check),
            rule_type: RuleTypeKind::RecordData,
            message: message.into(),
            sensitivity,
            output_variables: Vec::new(),
            scope: Scope::default(),
            basic_match: None,
            operations: Vec::new(),
            grouping: Vec::new(),
        }
    }

    /// A `Rule Type: Dataset Metadata Check` rule — `Sensitivity:
    /// Dataset` is fixed. `check` evaluates a one-row projection of
    /// the submitted dataset's metadata with columns `dataset_name`
    /// (`Utf8`, ASCII-uppercased) and `dataset_size` (`Int64`); a
    /// declared `record_count` feeds a scalar count Check over the
    /// target's rows. `message` is the finding message.
    pub fn dataset_metadata(check: Plan, message: impl Into<String>) -> Self {
        let mut rule = Self::record_data(check, message, Sensitivity::Dataset);
        rule.rule_type = RuleTypeKind::Metadata(MetadataRuleKind::Dataset);
        rule
    }

    /// A `Rule Type: Variable Metadata Check` rule. `check`
    /// evaluates one row per Arrow schema field with columns
    /// `variable_name` (`Utf8`), `variable_order_number` (`Int64`,
    /// 1-based), and `variable_label` (nullable `Utf8`). `message`
    /// is the finding message; `sensitivity` selects one finding per
    /// failing variable (`Record`) or a single dataset finding
    /// carrying every failing variable (`Dataset`).
    pub fn variable_metadata(
        check: Plan,
        message: impl Into<String>,
        sensitivity: Sensitivity,
    ) -> Self {
        let mut rule = Self::record_data(check, message, sensitivity);
        rule.rule_type = RuleTypeKind::Metadata(MetadataRuleKind::Variable);
        rule
    }

    /// A `Rule Type: Variable Metadata Check against Define XML`
    /// rule — like [`Rule::variable_metadata`], except each variable
    /// row is left-joined to the dataset's Define-XML `ItemGroupDef`,
    /// adding `define_variable_name`, `define_variable_label`,
    /// `define_variable_origin_type` (nullable `Utf8`) and
    /// `define_variable_is_collected` (nullable `Boolean`) columns.
    /// `define_variable_source_type` (nullable `Utf8`) joins the
    /// `Source` attribute of the first namespaced `def:Origin` —
    /// independent of `Type`: an absent `Origin`/`Source` reads
    /// `null`, an explicit `Source=""` reads `""`, and a second
    /// `Origin` is ignored.
    /// Evaluation requires a [`ReferenceData`] carrying the parsed
    /// define — see
    /// [`Rule::evaluate_on_submission_with_references`]; the dataset
    /// is resolved by explicit/schema `itemGroupOID` first, then by
    /// case-insensitive name.
    pub fn variable_metadata_against_define(
        check: Plan,
        message: impl Into<String>,
        sensitivity: Sensitivity,
    ) -> Self {
        let mut rule = Self::record_data(check, message, sensitivity);
        rule.rule_type = RuleTypeKind::Metadata(MetadataRuleKind::VariableDefine);
        rule
    }

    /// A `Rule Type: Variable Metadata Check against Library
    /// Metadata` rule — like [`Rule::variable_metadata`], except each
    /// variable row is resolved against the loaded CDISC Library,
    /// adding `variable_data_type` (the submitted dtype read as
    /// `Char`/`Num`), `library_variable_name`,
    /// `library_variable_label`, `library_variable_data_type`,
    /// `library_variable_role`, `library_variable_core` (nullable
    /// `Utf8`), and `library_variable_order_number` (nullable
    /// `Int64`) columns. A variable with no IG/model counterpart
    /// keeps typed nulls in the six library columns. Evaluation
    /// requires a [`ReferenceData`] carrying the loaded library — see
    /// [`Rule::evaluate_on_submission_with_references`]; the domain
    /// comes from the entry's explicit `domain` attribute or Arrow
    /// `domain` schema metadata.
    pub fn variable_metadata_against_library(
        check: Plan,
        message: impl Into<String>,
        sensitivity: Sensitivity,
    ) -> Self {
        let mut rule = Self::record_data(check, message, sensitivity);
        rule.rule_type = RuleTypeKind::Metadata(MetadataRuleKind::VariableLibrary);
        rule
    }

    /// A `Rule Type: Dataset Contents Check against Define XML` rule.
    /// `check` evaluates the dataset-contents projection shared with
    /// the YAML entry — submitted row values beside Define dataset and
    /// variable metadata, including the `--TERM`/`--TESTCD`/`--TRT`
    /// sentinel contract; `sensitivity` selects the row/group or
    /// dataset-level reporting shape. Evaluation requires a
    /// [`ReferenceData`] carrying the parsed define.
    pub fn dataset_contents_against_define(
        check: Plan,
        message: impl Into<String>,
        sensitivity: Sensitivity,
    ) -> Self {
        let mut rule = Self::record_data(check, message, sensitivity);
        rule.rule_type = RuleTypeKind::Metadata(MetadataRuleKind::DatasetContentsDefine);
        rule
    }

    /// A `Rule Type: Value Check against Define XML Variable` rule —
    /// `Sensitivity: Record` is fixed. `check` evaluates one row per
    /// submitted cell against a projected `variable_name` (`Utf8`),
    /// `variable_value` (the raw column's dtype), and `row_number`
    /// (`Int64`); statically scalar Boolean operation results declared
    /// through [`Self::with_operations`] feed the typed equality
    /// leaves. Evaluation requires a [`ReferenceData`] carrying the
    /// parsed define — see
    /// [`Rule::evaluate_on_submission_with_references`]. `message`
    /// is the finding message.
    pub fn value_against_define_variable(check: Plan, message: impl Into<String>) -> Self {
        let mut rule = Self::record_data(check, message, Sensitivity::Record);
        rule.rule_type = RuleTypeKind::Metadata(MetadataRuleKind::CellDefine);
        rule
    }

    fn metadata_rule(
        kind: MetadataRuleKind,
        check: Plan,
        message: impl Into<String>,
        sensitivity: Sensitivity,
    ) -> Self {
        let mut rule = Self::record_data(check, message, sensitivity);
        rule.rule_type = RuleTypeKind::Metadata(kind);
        rule
    }

    /// A `Variable Metadata Check against Define XML and Library
    /// Metadata` rule.
    pub fn variable_metadata_against_define_library(
        check: Plan,
        message: impl Into<String>,
        sensitivity: Sensitivity,
    ) -> Self {
        Self::metadata_rule(
            MetadataRuleKind::VariableDefineLibrary,
            check,
            message,
            sensitivity,
        )
    }

    /// A `Define Item Metadata Check` rule.
    pub fn define_item_metadata(
        check: Plan,
        message: impl Into<String>,
        sensitivity: Sensitivity,
    ) -> Self {
        Self::metadata_rule(MetadataRuleKind::DefineItem, check, message, sensitivity)
    }

    /// A `Define Item Metadata Check against Library Metadata` rule.
    pub fn define_item_metadata_against_library(
        check: Plan,
        message: impl Into<String>,
        sensitivity: Sensitivity,
    ) -> Self {
        Self::metadata_rule(
            MetadataRuleKind::DefineItemLibrary,
            check,
            message,
            sensitivity,
        )
    }

    /// A `Value Check against Library Metadata` rule — `Sensitivity:
    /// Record` is fixed.
    pub fn value_against_library_metadata(check: Plan, message: impl Into<String>) -> Self {
        Self::metadata_rule(
            MetadataRuleKind::CellLibrary,
            check,
            message,
            Sensitivity::Record,
        )
    }

    /// A `Value Check with Dataset Metadata` rule.
    pub fn value_with_dataset_metadata(
        check: Plan,
        message: impl Into<String>,
        sensitivity: Sensitivity,
    ) -> Self {
        Self::metadata_rule(
            MetadataRuleKind::CellDatasetMetadata,
            check,
            message,
            sensitivity,
        )
    }

    /// A `Value Check with Variable Metadata` rule.
    pub fn value_with_variable_metadata(
        check: Plan,
        message: impl Into<String>,
        sensitivity: Sensitivity,
    ) -> Self {
        Self::metadata_rule(
            MetadataRuleKind::CellVariableMetadata,
            check,
            message,
            sensitivity,
        )
    }

    /// A `Value Check against Define XML VLM` rule — `Sensitivity:
    /// Record` is the adopted shape.
    pub fn value_against_define_vlm(check: Plan, message: impl Into<String>) -> Self {
        Self::metadata_rule(
            MetadataRuleKind::CellDefineVlm,
            check,
            message,
            Sensitivity::Record,
        )
    }

    /// A `Domain Presence Check against Define XML` rule —
    /// `Sensitivity: Record` is the adopted submission-wide shape.
    pub fn domain_presence_against_define(check: Plan, message: impl Into<String>) -> Self {
        Self::metadata_rule(
            MetadataRuleKind::DomainPresenceDefine,
            check,
            message,
            Sensitivity::Record,
        )
    }

    /// A `Global Value Check with Variable Metadata` rule —
    /// `Sensitivity: Group` is the adopted shape.
    pub fn global_value_with_variable_metadata(check: Plan, message: impl Into<String>) -> Self {
        Self::metadata_rule(
            MetadataRuleKind::GlobalVariableLength,
            check,
            message,
            Sensitivity::Group,
        )
    }

    /// An `STF Metadata Check` rule — `Sensitivity: Study` is fixed.
    pub fn stf_metadata(check: Plan, message: impl Into<String>) -> Self {
        let mut rule = Self::record_data(check, message, Sensitivity::Study);
        rule.rule_type = RuleTypeKind::StfMetadata;
        rule
    }

    /// A `Domain Presence Check` rule — `Sensitivity: Dataset` is
    /// fixed. `check` is the [`DomainCondition`] tree over domain
    /// names, evaluated against the dataset inventory without loading
    /// any table; like the YAML root `Check` it must be rooted at an
    /// `all`/`any`/`not` group, and leaf names must be canonical —
    /// `--`-prefixed, `$`, and metavariable forms are recognized but
    /// unsupported. `message` is the finding message.
    pub fn domain_presence(check: DomainCondition, message: impl Into<String>) -> Self {
        Self {
            id: None,
            check: RuleCheck::DomainPresence(check),
            rule_type: RuleTypeKind::DomainPresence,
            message: message.into(),
            sensitivity: Sensitivity::Dataset,
            output_variables: Vec::new(),
            scope: Scope::default(),
            basic_match: None,
            operations: Vec::new(),
            grouping: Vec::new(),
        }
    }

    /// A `Domain Presence Check` rule at `Sensitivity: Study` — one
    /// rule-wide condition decided once over the submission
    /// inventory, reporting at most one study finding beside an
    /// empty per-dataset report list. The adopted `check` is an
    /// `all` group of a single `DomainCondition::not_exists` leaf;
    /// `scope` is restricted to `Classes Include ALL` and `Domains
    /// Include ALL` plus an optional `use_cases` gate, and
    /// `operations`/`grouping`/`Match Datasets` are unsupported —
    /// the same shapes the YAML decoder admits.
    pub fn domain_presence_study(check: DomainCondition, message: impl Into<String>) -> Self {
        let mut rule = Self::domain_presence(check, message);
        rule.sensitivity = Sensitivity::Study;
        rule
    }

    /// The rule id reported on every finding — the `Core.Id`
    /// counterpart. An explicit empty id is a definition error.
    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Ordered output variable names — the `Outcome.Output Variables`
    /// counterpart: canonical or `--`-prefixed names, or the `$id` of
    /// a [`RuleOperation`] declared through [`Self::with_operations`]
    /// — a `record_count` id under a scalar count Check, a grouped
    /// count id the check references, or the string list produced by
    /// `minus`.
    pub fn with_output_variables(mut self, names: Vec<String>) -> Self {
        self.output_variables = names;
        self
    }

    /// Declares computed inputs for the rule's Check and output variables.
    /// Result references follow dependencies, not declaration order. An empty
    /// list declares no operations.
    pub fn with_operations(mut self, operations: Vec<RuleOperation>) -> Self {
        self.operations = operations;
        self
    }

    /// Sets the grouping key columns in declaration order. Group reporting
    /// requires at least one key. These keys are distinct from any grouping
    /// specified on an operation.
    pub fn with_grouping_variables(mut self, names: Vec<String>) -> Self {
        self.grouping = names;
        self
    }

    /// Class/domain applicability; the default scope applies to
    /// every dataset.
    pub fn with_scope(mut self, scope: Scope) -> Self {
        self.scope = scope;
        self
    }

    /// Declares how a target is paired with another submitted dataset. Basic
    /// joins use qualified names such as `DM.AGE` for right-side columns.
    /// For a cross-dataset match, evaluate against a submission inventory.
    pub fn with_basic_match(mut self, basic_match: BasicMatch) -> Self {
        self.basic_match = Some(basic_match);
        self
    }

    /// Evaluates the rule against every submitted dataset, with the
    /// same ordering, scope, and shared-table-cache behavior as
    /// [`evaluate_rule_on_submission`](crate::evaluate_rule_on_submission).
    ///
    /// # Errors
    ///
    /// Returns the loader's error unchanged; a rejected definition or
    /// inventory reports `Error`/`Unsupported` in the returned
    /// [`SubmissionReport`].
    pub fn evaluate_on_submission<E>(
        &self,
        entries: &[DatasetEntry<'_>],
        budget: &Budget,
        load_table: impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, E>,
    ) -> Result<SubmissionReport, E> {
        self.evaluate_on_submission_with_references(
            entries,
            &ReferenceData::default(),
            budget,
            load_table,
        )
    }

    /// Evaluates the rule against every submitted dataset with
    /// caller-supplied [`ReferenceData`] — the parsed Define-XML
    /// document a `Variable Metadata Check against Define XML` rule
    /// joins against. Behaves like [`Rule::evaluate_on_submission`]
    /// otherwise.
    ///
    /// # Errors
    ///
    /// Returns the loader's error unchanged; a rejected definition or
    /// inventory reports `Error`/`Unsupported` in the returned
    /// [`SubmissionReport`].
    pub fn evaluate_on_submission_with_references<E>(
        &self,
        entries: &[DatasetEntry<'_>],
        references: &ReferenceData,
        budget: &Budget,
        load_table: impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, E>,
    ) -> Result<SubmissionReport, E> {
        self.evaluate_for_entries(entries, references, budget, load_table)
    }

    /// Validates the definition, then enters the shared evaluation
    /// path — definition rejection reports before any inventory or
    /// loader access.
    fn evaluate_for_entries<E>(
        &self,
        entries: &[DatasetEntry<'_>],
        references: &ReferenceData,
        budget: &Budget,
        load_table: impl FnMut(&str) -> Result<Option<Vec<RecordBatch>>, E>,
    ) -> Result<SubmissionReport, E> {
        let rule = match self.typed_rule() {
            Ok(rule) => rule,
            Err(diagnostics) => {
                return Ok(crate::rule::reject_typed_diagnostics(
                    self.id.clone(),
                    diagnostics,
                    crate::rule::RuleMetadata::default(),
                )
                .expect("conversion errors carry a definition diagnostic"));
            }
        };
        crate::rule::evaluate_typed_for_entries(&rule, entries, references, budget, load_table)
    }

    /// Compiles and validates the code-built surface against the same
    /// typed definition rules as YAML.
    pub(crate) fn typed_rule(
        &self,
    ) -> Result<crate::rule::ir::TypedRule, Vec<crate::rule::ir::DefinitionDiagnostic>> {
        let rule = typed::convert(self)?;
        let diagnostics = crate::rule::ir::validate_typed_rule(&rule);
        if diagnostics.is_empty() {
            Ok(rule)
        } else {
            Err(diagnostics)
        }
    }
}
