//! The typed rule intermediate representation both rule entries compile to.
//!
//! YAML documents and code-built [`crate::Rule`]s compile to one
//! [`TypedRule`] so validation happens in exactly one place. The IR is
//! unbound: `--` prefixes and `$id` references stay symbolic until the
//! evaluation pipeline binds them into a [`crate::Plan`].

use crate::check::string_checks::RowListPredicate;
use crate::core::scope::{CLASS_NAMES, DomainItem, ScopeSpec, Selector, domain_item};
use crate::matching::JoinType;
use crate::operations::variable_lengths::LengthMeasure;
use crate::operations::{CtListQuery, LibraryListQuery, ListOperand, RowListQuery};
use crate::reference::external_dictionary::ExternalDictionaryType;
use arrow_array::{ArrayRef, Datum, Scalar};

mod validation;

pub(crate) use validation::*;

/// The adopted `Sensitivity` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sensitivity {
    /// One finding per failing row.
    Record,
    /// One finding for the whole dataset when any row fails.
    Dataset,
    /// One finding per `Grouping_Variables` key over the failing
    /// rows.
    Group,
    /// At most one finding for the whole submission.
    Study,
}

/// The granularity of an evaluated operation result — how many values
/// the result carries and what they align to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Grain {
    /// One value for the whole evaluation: a count, a scalar date
    /// aggregate, a schema Boolean, or a submission attribute.
    Scalar,
    /// One whole-table collection: a `distinct` set or an ordered
    /// string list (`minus`/`intersect`, inventory, Library, or CT
    /// reads).
    Set,
    /// One value per group key — a grouped count, set, or date
    /// aggregate, consumed row-wise through the row's key.
    Grouped,
    /// One value per evaluation row — a joined `dy`, a row-keyed
    /// list, or a projected variable-length result.
    RowAligned,
}

/// The value type of an evaluated operation result, independent of
/// which operator produced it. Consumers accept types, not producer
/// names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ValueType {
    /// An `Int64` value.
    Integer,
    /// An `Int64` or `Float64` value whose exact width is fixed at
    /// schema resolution.
    Numeric,
    /// A `Utf8` value — including date-carrying text, interpreted
    /// as a date only by date operands.
    Text,
    /// A Boolean value.
    Boolean,
    /// A scalar value whose type is the collected source column's
    /// type — text or numeric — fixed only at schema resolution.
    SchemaDependent,
    /// A set of collected column values — the element type (text or
    /// numeric) is fixed only once the source column's schema type
    /// is known, so consumers refine it at schema resolution.
    ElementSet,
    /// An ordered string list — membership, affix, and emptiness
    /// consumers read it like a text collection.
    TextList,
}

/// How a row-aligned operation result corresponds to consuming rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowspaceAlignment {
    /// Positional rows of a joined target/matched-reference pair.
    MatchedPairPositional,
    /// Rows carrying an exact, case-sensitive `variable_name` key.
    VariableNameKeyed,
    /// Rows carrying the key column declared by a row-list query.
    RowListKeyed,
    /// Positional rows of the original Match-less target table —
    /// the row at each batch position is the row the value describes.
    OriginalRowPositional,
}

/// The type an operation result carries: granularity times value
/// type, plus the rowspace correspondence for row-aligned results.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Signature {
    /// How many values the result carries and what they align to.
    pub(crate) grain: Grain,
    /// The element or scalar value type.
    pub(crate) value: ValueType,
    /// How a `RowAligned` result corresponds to consuming rows.
    pub(crate) alignment: Option<RowspaceAlignment>,
}

impl Signature {
    pub(crate) const fn new(grain: Grain, value: ValueType) -> Self {
        Self {
            grain,
            value,
            alignment: None,
        }
    }

    pub(crate) const fn row_aligned(value: ValueType, alignment: RowspaceAlignment) -> Self {
        Self {
            grain: Grain::RowAligned,
            value,
            alignment: Some(alignment),
        }
    }
}

/// The dataset-reading inputs shared by the table operations: which
/// dataset supplies the rows, which rows qualify, and which key
/// columns group the aggregate.
#[derive(Debug, Clone, Default)]
pub(crate) struct TableSource {
    /// A submitted domain or a named reference table. `None` reads the target.
    pub(crate) domain: Option<String>,
    /// `(column, value)` equality conditions, ANDed per row.
    pub(crate) filter: Vec<(String, String)>,
    /// The grouping key columns in declaration order — empty for an
    /// ungrouped (whole-table) result.
    pub(crate) group: Vec<String>,
}

impl TableSource {
    pub(crate) fn reference_name(&self) -> Option<&str> {
        self.domain
            .as_deref()
            .filter(|name| crate::reference::is_reference_table_name(name))
    }

    /// Whether the aggregate groups by at least one key.
    pub(crate) fn is_grouped(&self) -> bool {
        !self.group.is_empty()
    }
}

/// What a `max` operation aggregates.
#[derive(Debug, Clone)]
pub(crate) enum MaxTarget {
    /// The largest value of the named column over the source rows.
    Column {
        /// The aggregated column.
        name: String,
        /// The dataset-reading inputs.
        source: TableSource,
    },
    /// The largest group count of an earlier grouped `record_count`,
    /// referenced by its `$id` (`$` included) — reads no table.
    GroupedCount {
        /// The referenced grouped count operation id.
        count_id: String,
    },
}

/// One typed `Operations` item — the operator's required inputs
/// expressed structurally, so an input the operator does not read
/// has no field to occupy.
#[derive(Debug, Clone)]
pub(crate) enum OperationKind {
    /// `record_count` — the count of qualifying rows; a `name` column
    /// restricts to rows where it exists.
    Count {
        /// The optional existence column restricting the count.
        name: Option<String>,
        /// The dataset-reading inputs.
        source: TableSource,
    },
    /// `distinct` — the collected column's distinct values.
    Distinct {
        /// The collected column.
        name: String,
        /// The dataset-reading inputs.
        source: TableSource,
    },
    /// `min` — the smallest `Int64`/`Float64` value in the column,
    /// preserving the input type.
    Min {
        /// The numeric column.
        name: String,
        /// The dataset-reading inputs.
        source: TableSource,
    },
    /// `mean` — the arithmetic mean of an `Int64`/`Float64` column,
    /// always `Float64`.
    Mean {
        /// The numeric column.
        name: String,
        /// The dataset-reading inputs.
        source: TableSource,
    },
    /// `min_date` — the earliest complete local date in the column,
    /// as text.
    MinDate {
        /// The date column.
        name: String,
        /// The dataset-reading inputs.
        source: TableSource,
    },
    /// `max_date` — the [`Self::MinDate`] scan with the reversed
    /// comparison.
    MaxDate {
        /// The date column.
        name: String,
        /// The dataset-reading inputs.
        source: TableSource,
    },
    /// `max` — a typed extreme value over a column, or the largest
    /// group count of an earlier grouped `record_count`.
    Max(MaxTarget),
    /// `dy` — the per-pair `Int64` study-day difference of the
    /// target's date column against the matched dataset's `RFSTDTC`;
    /// the match supplies both sides.
    Dy {
        /// The target's date column.
        name: String,
    },
    /// `global_max_variable_length`/`global_min_variable_length`/
    /// `max_variable_value_length` — a submission-wide length
    /// aggregate projected beside each row of the global or cell
    /// evaluation.
    VariableLength(LengthMeasure),
    /// `max` over `variable_value_length` grouped by `variable_name`
    /// — the per-variable measured maximum in a submitted-cell
    /// evaluation.
    ProjectedValueLengthMax,
    /// `minus` — the `name` operand's values minus the `subtract`
    /// operand's, keeping first-occurrence order.
    Minus {
        /// The operand the difference starts from.
        name: ListOperand,
        /// The operand whose values are removed.
        subtract: ListOperand,
        /// `false` folds both sides through Unicode uppercase.
        case_sensitive: bool,
    },
    /// `intersect` — the `name` operand's values that also appear in
    /// `subtract`, in left first-occurrence order.
    Intersect {
        /// The operand whose values are kept.
        name: ListOperand,
        /// The operand whose membership is tested.
        subtract: ListOperand,
        /// `false` folds both sides through Unicode uppercase.
        case_sensitive: bool,
    },
    /// `study_domains` — the unique domains of the submitted
    /// datasets, in submission order.
    StudyDomains,
    /// `get_column_order_from_dataset` — the target dataset's
    /// declared column names in schema order.
    ColumnOrder,
    /// `get_countries` — the sorted `alpha_3` codes of the selected
    /// codelist; `None` selects the combined list.
    Countries {
        /// The codelist selector.
        codelist: Option<String>,
    },
    /// `dataset_names` — the submitted dataset names in input order.
    DatasetNames,
    /// `extract_metadata` — a scalar read of one dataset attribute.
    ExtractMetadata {
        /// The attribute read — `dataset_name` or `dataset_size`.
        attribute: ExtractAttribute,
    },
    /// `define_variable_metadata` — a per-variable Define-XML
    /// attribute read.
    DefineVariableMetadata {
        /// The Define variable name — plain or `--`-prefixed. The
        /// upstream documentation's name-less dictionary form is not
        /// adopted, and a metadata-column name selecting the variable
        /// per row is outside the adopted language, so one operation
        /// resolves one attribute value per dataset evaluation — an
        /// unconditional scalar.
        name: String,
        /// The attribute read.
        attribute: DefineAttribute,
    },
    /// `get_external_dictionary_version`/`get_define_external_dictionary_version`
    /// — the dictionary distribution version or the declared
    /// `ExternalCodeList` `Version`.
    ExternalDictionaryVersion {
        /// The dictionary family.
        dictionary_type: ExternalDictionaryType,
        /// `true` reads the Define-declared version.
        from_define: bool,
    },
    /// `valid_define_external_dictionary_version` — whether the
    /// Define-declared version exactly equals the loaded version.
    ValidDefineExternalDictionaryVersion {
        /// The dictionary family.
        dictionary_type: ExternalDictionaryType,
    },
    /// `variable_is_null` — whether every cell of one table column is
    /// missing.
    VariableIsNull {
        /// The scanned column.
        name: String,
        /// The dataset-reading inputs.
        source: TableSource,
    },
    /// `variable_exists` — whether the variable appears in the
    /// submission inventory for the selected domain.
    VariableExists {
        /// The variable name — canonical or `--`-prefixed.
        name: String,
        /// The explicit source domain — `None` reads the target.
        domain: Option<String>,
    },
    /// `variable_count` — how many submitted datasets carry the
    /// variable.
    VariableCount {
        /// The variable name — canonical or `--`-prefixed.
        name: String,
    },
    /// A CDISC Library list read resolved against the loaded
    /// Library.
    LibraryList(LibraryListQuery),
    /// `domain_label` — the target domain's IG label.
    DomainLabel,
    /// `domain_is_custom` — whether the target domain is absent from
    /// the loaded IG.
    DomainIsCustom,
    /// `related_domain_is_custom` — whether the target entry's explicit
    /// parent domain is absent from the loaded IG.
    RelatedDomainIsCustom,
    /// A CT list read resolved against `ReferenceData`.
    CtList(CtListQuery),
    /// `codelist_terms` — the term or codelist values of the named
    /// codelists in one fixed CT package, in request order with
    /// duplicates preserved.
    CodelistTerms {
        /// The requested submission-value names, matched ASCII
        /// case-insensitively.
        codelists: Vec<String>,
        /// `codelist` or `term`.
        level: crate::operations::CodelistLevel,
        /// `code` or `value`.
        returntype: crate::operations::CodelistReturnType,
        /// The declared `ct_packages` id — exactly one when present.
        package: Option<crate::CtPackageId>,
    },
    /// `codelist_extensible` — whether the exactly named codelist of
    /// one fixed CT package is extensible; a typed null when the
    /// list's `extensible` attribute is absent.
    CodelistExtensible {
        /// The submission-value name, matched byte-for-byte.
        codelist: String,
        /// The declared `ct_packages` id — exactly one when present.
        package: Option<crate::CtPackageId>,
    },
    /// `define_extensible_codelists` — the Define document's
    /// extended-term coded values in request/declaration order.
    DefineExtensibleCodelists {
        /// The requested codelist names, or a sole `ALL`.
        codelists: Vec<String>,
    },
    /// `define_extended_terms_in_ct` — the sorted, deduplicated
    /// `"<list name> (<list C-code>): <extension>"` strings for
    /// every Define extensible-codelist term duplicating a term of
    /// the selected CT packages. A study-level cross read of the
    /// Define document and the CT packages; the YAML surface carries
    /// only the optional `case_sensitive` flag.
    DefineExtendedTermsInCt {
        /// `false` folds Unicode case in the term comparison.
        case_sensitive: bool,
    },
    /// A row-keyed list read — each row's key cell selects its own
    /// membership list.
    RowList(RowListQuery),
    /// `map` — one typed text value per original row: the output of
    /// the item whose key conditions the row's string cells match
    /// exactly, a constant output for the single keyless-item form,
    /// or a typed null when no item matches or a key cell is null.
    /// The input rows are the original Match-less target table —
    /// there is no `domain`/`filter`/`group` input.
    Map {
        /// The lookup items in declaration order.
        entries: Vec<crate::operations::MapEntry>,
    },
    /// `split_by` — one typed text list per original row: the input
    /// string cell split byte-exactly on the nonempty literal
    /// delimiter, preserving split order, duplicates, and empty
    /// elements. The input rows are the original Match-less target
    /// table — there is no `domain`/`filter`/`group` input.
    SplitBy {
        /// The physical input string column.
        name: String,
        /// The nonempty literal delimiter.
        delimiter: String,
    },
    /// `valid_external_dictionary_code` — one typed Boolean per
    /// original row: whether the row's input cell matches a code of
    /// the external dictionary. The input rows are the original
    /// Match-less target table — there is no `domain`/`filter`/`group`
    /// input.
    ValidExternalDictionaryCode(DictionaryLookupFields),
    /// `valid_external_dictionary_value` — the term lookup sharing
    /// [`Self::ValidExternalDictionaryCode`]'s row contract.
    ValidExternalDictionaryValue(DictionaryLookupFields),
}

/// The shared inputs of the row-aligned external dictionary lookups.
#[derive(Debug, Clone)]
pub(crate) struct DictionaryLookupFields {
    /// The physical input column.
    pub(crate) name: String,
    /// The dictionary family.
    pub(crate) dictionary_type: ExternalDictionaryType,
    /// The MedDRA `dictionary_term_type` level — required for
    /// MedDRA, rejected for every other family.
    pub(crate) term_type: Option<String>,
    /// `false` Unicode-lowercases both sides of the comparison.
    pub(crate) case_sensitive: bool,
}

/// The `extract_metadata` attributes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExtractAttribute {
    /// `dataset_name` — the submitted dataset's name.
    DatasetName,
    /// `dataset_size` — the submitted dataset's row count.
    DatasetSize,
}

impl ExtractAttribute {
    /// The attribute key spelling.
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::DatasetName => "dataset_name",
            Self::DatasetSize => "dataset_size",
        }
    }

    /// The attribute spelled `key`, if adopted.
    pub(crate) fn from_key(key: &str) -> Option<Self> {
        match key {
            "dataset_name" => Some(Self::DatasetName),
            "dataset_size" => Some(Self::DatasetSize),
            _ => None,
        }
    }
}

/// The `define_variable_metadata` attributes — the adopted
/// `define_variable_*` reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DefineAttribute {
    /// `define_variable_name` — the variable's Define name.
    Name,
    /// `define_variable_label` — the variable's Define label.
    Label,
    /// `define_variable_origin_type` — the first `def:Origin` `Type`.
    OriginType,
    /// `define_variable_is_collected` — the collection flag.
    IsCollected,
    /// `define_variable_ccode` — the referenced codelist's
    /// `nci:ExtCodeID`.
    Ccode,
}

impl DefineAttribute {
    /// The attribute key spelling.
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Name => "define_variable_name",
            Self::Label => "define_variable_label",
            Self::OriginType => "define_variable_origin_type",
            Self::IsCollected => "define_variable_is_collected",
            Self::Ccode => "define_variable_ccode",
        }
    }

    /// The attribute spelled `key`, if adopted.
    pub(crate) fn from_key(key: &str) -> Option<Self> {
        Some(match key {
            "define_variable_name" => Self::Name,
            "define_variable_label" => Self::Label,
            "define_variable_origin_type" => Self::OriginType,
            "define_variable_is_collected" => Self::IsCollected,
            "define_variable_ccode" => Self::Ccode,
            _ => return None,
        })
    }
}

/// The generic YAML input keys an operation accepts. Operator-specific
/// keys remain decoded by the YAML adapter; this spec covers only the
/// shared `domain`, `filter`, `group`, and `name` surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OperationInputSpec {
    /// Whether the operation accepts the shared `domain` input.
    pub(crate) accepts_domain: bool,
    /// Whether the operation accepts the shared row `filter` input.
    pub(crate) accepts_filter: bool,
    /// Whether the operation accepts the shared `group` input.
    pub(crate) accepts_group: bool,
    /// Whether the generic operation surface requires `name`.
    pub(crate) requires_name: bool,
}

/// The target/table inputs an operation requires, independent of the
/// rule type consuming it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OperationRequirements {
    /// Intrinsically reads target dataset metadata/schema/attributes
    /// and therefore cannot run in a target-less Study context.
    pub(crate) target_bound: bool,
    /// Reads target dataset rows — a domain-less table source or a
    /// row-aligned operation result.
    pub(crate) reads_target_rows: bool,
    /// Reads the target table only when explicit inventory schema is
    /// absent (`ColumnOrder`).
    pub(crate) reads_target_schema_fallback: bool,
    /// Reads any table: target rows, an explicit source/reference
    /// table, a row-aligned input, or the column-order schema fallback.
    pub(crate) reads_any_table: bool,
}

impl OperationRequirements {
    /// Whether evaluation needs the physical table of `target`.
    pub(crate) fn needs_target_table(self, target: &crate::DatasetEntry<'_>) -> bool {
        self.reads_target_rows || (self.reads_target_schema_fallback && target.schema().is_none())
    }
}

impl OperationKind {
    /// The generic input keys this operation accepts.
    pub(crate) fn input_spec(&self) -> OperationInputSpec {
        fn spec(
            accepts_domain: bool,
            accepts_filter: bool,
            accepts_group: bool,
            requires_name: bool,
        ) -> OperationInputSpec {
            OperationInputSpec {
                accepts_domain,
                accepts_filter,
                accepts_group,
                requires_name,
            }
        }
        match self {
            Self::Count { .. } => spec(true, true, true, false),
            Self::Distinct { .. }
            | Self::Min { .. }
            | Self::Mean { .. }
            | Self::MinDate { .. }
            | Self::MaxDate { .. }
            | Self::Max(MaxTarget::Column { .. }) => spec(true, true, true, true),
            Self::Dy { .. } => spec(false, false, false, true),
            Self::VariableLength(_) | Self::ProjectedValueLengthMax => {
                spec(false, false, false, false)
            }
            Self::Minus { .. }
            | Self::Intersect { .. }
            | Self::StudyDomains
            | Self::ColumnOrder
            | Self::Countries { .. }
            | Self::DatasetNames
            | Self::LibraryList(_)
            | Self::DomainLabel
            | Self::DomainIsCustom
            | Self::RelatedDomainIsCustom
            | Self::CtList(_)
            | Self::CodelistTerms { .. }
            | Self::CodelistExtensible { .. }
            | Self::DefineExtensibleCodelists { .. }
            | Self::DefineExtendedTermsInCt { .. }
            | Self::RowList(_)
            | Self::Map { .. } => spec(false, false, false, false),
            Self::ExtractMetadata { .. } => spec(false, false, false, true),
            Self::DefineVariableMetadata { .. } => spec(false, false, false, true),
            Self::ExternalDictionaryVersion { .. }
            | Self::ValidDefineExternalDictionaryVersion { .. } => spec(false, false, false, false),
            Self::VariableIsNull { .. } => spec(true, false, false, true),
            Self::VariableExists { .. } => spec(true, false, false, true),
            Self::VariableCount { .. } => spec(false, false, false, true),
            Self::Max(MaxTarget::GroupedCount { .. }) => spec(false, false, false, false),
            Self::SplitBy { .. } => spec(false, false, false, true),
            Self::ValidExternalDictionaryCode(_) | Self::ValidExternalDictionaryValue(_) => {
                spec(false, false, false, true)
            }
        }
    }

    /// The target/table input requirements of this operation.
    pub(crate) fn requirements(&self) -> OperationRequirements {
        fn requirements(
            target_bound: bool,
            reads_target_rows: bool,
            reads_target_schema_fallback: bool,
            reads_any_table: bool,
        ) -> OperationRequirements {
            OperationRequirements {
                target_bound,
                reads_target_rows,
                reads_target_schema_fallback,
                reads_any_table,
            }
        }
        match self {
            Self::Count { source, .. }
            | Self::Distinct { source, .. }
            | Self::Min { source, .. }
            | Self::Mean { source, .. }
            | Self::MinDate { source, .. }
            | Self::MaxDate { source, .. }
            | Self::VariableIsNull { source, .. } => {
                requirements(false, source.domain.is_none(), false, true)
            }
            Self::Max(MaxTarget::Column { source, .. }) => {
                requirements(false, source.domain.is_none(), false, true)
            }
            Self::Max(MaxTarget::GroupedCount { .. }) => requirements(false, false, false, false),
            Self::Dy { .. }
            | Self::VariableLength(_)
            | Self::ProjectedValueLengthMax
            | Self::RowList(_)
            | Self::Map { .. }
            | Self::SplitBy { .. }
            | Self::ValidExternalDictionaryCode(_)
            | Self::ValidExternalDictionaryValue(_) => requirements(false, true, false, true),
            Self::Minus { .. }
            | Self::Intersect { .. }
            | Self::StudyDomains
            | Self::Countries { .. }
            | Self::DatasetNames
            | Self::CtList(_)
            | Self::CodelistTerms { .. }
            | Self::CodelistExtensible { .. }
            | Self::DefineExtensibleCodelists { .. }
            | Self::DefineExtendedTermsInCt { .. }
            | Self::ExternalDictionaryVersion { .. }
            | Self::ValidDefineExternalDictionaryVersion { .. } => {
                requirements(false, false, false, false)
            }
            Self::ColumnOrder => requirements(true, false, true, true),
            Self::ExtractMetadata { .. }
            | Self::DefineVariableMetadata { .. }
            | Self::VariableCount { .. }
            | Self::DomainLabel
            | Self::DomainIsCustom
            | Self::RelatedDomainIsCustom => requirements(true, false, false, false),
            Self::VariableExists { domain, .. } => {
                requirements(domain.is_none(), false, false, false)
            }
            Self::LibraryList(query) => requirements(
                !matches!(
                    query,
                    crate::operations::LibraryListQuery::StandardDomains { .. }
                        | crate::operations::LibraryListQuery::LibraryClassDomains { .. }
                ),
                false,
                false,
                false,
            ),
        }
    }

    /// The result type this operation produces. A grouped source
    /// lifts the aggregate grains from `Scalar`/`Set` to `Grouped`;
    /// operations reading no table keep their declared grain.
    pub(crate) fn signature(&self) -> Signature {
        match self {
            Self::Count { source, .. } => {
                if source.is_grouped() {
                    Signature::new(Grain::Grouped, ValueType::Integer)
                } else {
                    Signature::new(Grain::Scalar, ValueType::Integer)
                }
            }
            Self::Distinct { source, .. } => {
                if source.is_grouped() {
                    Signature::new(Grain::Grouped, ValueType::ElementSet)
                } else {
                    Signature::new(Grain::Set, ValueType::ElementSet)
                }
            }
            Self::Min { source, .. } => {
                if source.is_grouped() {
                    Signature::new(Grain::Grouped, ValueType::Numeric)
                } else {
                    Signature::new(Grain::Scalar, ValueType::Numeric)
                }
            }
            Self::Mean { .. } => Signature::new(Grain::Scalar, ValueType::Numeric),
            Self::MinDate { source, .. } | Self::MaxDate { source, .. } => {
                if source.is_grouped() {
                    Signature::new(Grain::Grouped, ValueType::Text)
                } else {
                    Signature::new(Grain::Scalar, ValueType::Text)
                }
            }
            Self::Max(MaxTarget::Column { source, .. }) => {
                // The extreme value carries the collected column's
                // type — text or numeric — fixed only at schema
                // resolution; consumers treat it like the column's
                // own values.
                if source.is_grouped() {
                    Signature::new(Grain::Grouped, ValueType::SchemaDependent)
                } else {
                    Signature::new(Grain::Scalar, ValueType::SchemaDependent)
                }
            }
            Self::Max(MaxTarget::GroupedCount { .. }) => {
                Signature::new(Grain::Scalar, ValueType::Integer)
            }
            Self::Dy { .. } => {
                Signature::row_aligned(ValueType::Integer, RowspaceAlignment::MatchedPairPositional)
            }
            Self::VariableLength(_) | Self::ProjectedValueLengthMax => {
                Signature::row_aligned(ValueType::Integer, RowspaceAlignment::VariableNameKeyed)
            }
            Self::Minus { .. }
            | Self::Intersect { .. }
            | Self::StudyDomains
            | Self::ColumnOrder
            | Self::Countries { .. }
            | Self::DatasetNames
            | Self::LibraryList(_)
            | Self::CtList(_)
            | Self::CodelistTerms { .. }
            | Self::DefineExtensibleCodelists { .. }
            | Self::DefineExtendedTermsInCt { .. } => {
                Signature::new(Grain::Set, ValueType::TextList)
            }
            Self::ExtractMetadata {
                attribute: ExtractAttribute::DatasetName,
            } => Signature::new(Grain::Scalar, ValueType::Text),
            Self::ExtractMetadata {
                attribute: ExtractAttribute::DatasetSize,
            } => Signature::new(Grain::Scalar, ValueType::Integer),
            Self::DefineVariableMetadata { attribute, .. } => {
                // The canonical variable name resolves to one
                // attribute value per dataset evaluation — the grain
                // is unconditionally scalar.
                let value = if matches!(attribute, DefineAttribute::IsCollected) {
                    ValueType::Boolean
                } else {
                    ValueType::Text
                };
                Signature::new(Grain::Scalar, value)
            }
            Self::ExternalDictionaryVersion { .. } => {
                Signature::new(Grain::Scalar, ValueType::Text)
            }
            Self::VariableExists { .. }
            | Self::ValidDefineExternalDictionaryVersion { .. }
            | Self::VariableIsNull { .. }
            | Self::DomainIsCustom
            | Self::RelatedDomainIsCustom
            | Self::CodelistExtensible { .. } => Signature::new(Grain::Scalar, ValueType::Boolean),
            Self::VariableCount { .. } => Signature::new(Grain::Scalar, ValueType::Integer),
            Self::DomainLabel => Signature::new(Grain::Scalar, ValueType::Text),
            Self::RowList(_) => {
                Signature::row_aligned(ValueType::TextList, RowspaceAlignment::RowListKeyed)
            }
            Self::Map { .. } => {
                Signature::row_aligned(ValueType::Text, RowspaceAlignment::OriginalRowPositional)
            }
            Self::SplitBy { .. } => Signature::row_aligned(
                ValueType::TextList,
                RowspaceAlignment::OriginalRowPositional,
            ),
            Self::ValidExternalDictionaryCode { .. }
            | Self::ValidExternalDictionaryValue { .. } => {
                Signature::row_aligned(ValueType::Boolean, RowspaceAlignment::OriginalRowPositional)
            }
        }
    }

    /// The table-reading source of the operation kinds evaluated through
    /// `rule::eval::operations::evaluate_operations`. Operations whose
    /// inputs are references, inventory metadata, or earlier results
    /// have no table source.
    pub(crate) fn table_source(&self) -> Option<&TableSource> {
        match self {
            Self::Count { source, .. }
            | Self::Distinct { source, .. }
            | Self::Min { source, .. }
            | Self::Mean { source, .. }
            | Self::VariableIsNull { source, .. }
            | Self::MinDate { source, .. }
            | Self::MaxDate { source, .. }
            | Self::Max(MaxTarget::Column { source, .. }) => Some(source),
            Self::Max(MaxTarget::GroupedCount { .. })
            | Self::Dy { .. }
            | Self::VariableLength(_)
            | Self::ProjectedValueLengthMax
            | Self::Minus { .. }
            | Self::Intersect { .. }
            | Self::StudyDomains
            | Self::ColumnOrder
            | Self::Countries { .. }
            | Self::DatasetNames
            | Self::ExtractMetadata { .. }
            | Self::DefineVariableMetadata { .. }
            | Self::ExternalDictionaryVersion { .. }
            | Self::ValidDefineExternalDictionaryVersion { .. }
            | Self::VariableExists { .. }
            | Self::VariableCount { .. }
            | Self::LibraryList(_)
            | Self::DomainLabel
            | Self::DomainIsCustom
            | Self::RelatedDomainIsCustom
            | Self::CtList(_)
            | Self::CodelistTerms { .. }
            | Self::CodelistExtensible { .. }
            | Self::DefineExtensibleCodelists { .. }
            | Self::DefineExtendedTermsInCt { .. }
            | Self::RowList(_)
            | Self::Map { .. }
            | Self::SplitBy { .. }
            | Self::ValidExternalDictionaryCode(_)
            | Self::ValidExternalDictionaryValue(_) => None,
        }
    }

    /// The `$id`s of earlier operations this item reads — every
    /// dependency edge of the evaluation DAG, in deterministic order.
    pub(crate) fn dependencies(&self) -> Vec<&str> {
        fn operand_id(operand: &ListOperand) -> Option<&str> {
            match operand {
                ListOperand::Operation(id) => Some(id.as_str()),
                ListOperand::Values(_) => None,
            }
        }
        match self {
            Self::Max(MaxTarget::GroupedCount { count_id }) => vec![count_id.as_str()],
            Self::Minus { name, subtract, .. } | Self::Intersect { name, subtract, .. } => {
                [operand_id(name), operand_id(subtract)]
                    .into_iter()
                    .flatten()
                    .collect()
            }
            Self::Count { .. }
            | Self::Distinct { .. }
            | Self::Min { .. }
            | Self::Mean { .. }
            | Self::MinDate { .. }
            | Self::MaxDate { .. }
            | Self::Max(MaxTarget::Column { .. })
            | Self::Dy { .. }
            | Self::VariableLength(_)
            | Self::ProjectedValueLengthMax
            | Self::StudyDomains
            | Self::ColumnOrder
            | Self::Countries { .. }
            | Self::DatasetNames
            | Self::ExtractMetadata { .. }
            | Self::DefineVariableMetadata { .. }
            | Self::ExternalDictionaryVersion { .. }
            | Self::ValidDefineExternalDictionaryVersion { .. }
            | Self::VariableIsNull { .. }
            | Self::VariableExists { .. }
            | Self::VariableCount { .. }
            | Self::LibraryList(_)
            | Self::DomainLabel
            | Self::DomainIsCustom
            | Self::RelatedDomainIsCustom
            | Self::CtList(_)
            | Self::CodelistTerms { .. }
            | Self::CodelistExtensible { .. }
            | Self::DefineExtensibleCodelists { .. }
            | Self::DefineExtendedTermsInCt { .. }
            | Self::RowList(_)
            | Self::Map { .. }
            | Self::SplitBy { .. }
            | Self::ValidExternalDictionaryCode(_)
            | Self::ValidExternalDictionaryValue(_) => Vec::new(),
        }
    }
}

/// One typed `Operations` item: the `$id` the result binds to and
/// the operator's typed inputs.
#[derive(Debug, Clone)]
pub(crate) struct TypedOperation {
    /// The `$id` result name, including the `$`.
    pub(crate) id: String,
    /// The operator and its inputs.
    pub(crate) kind: OperationKind,
    /// The item's logical definition path — `Operations[i]` — for
    /// diagnostics shared between both entries.
    pub(crate) path: String,
}

impl TypedOperation {
    /// The result type the item produces.
    pub(crate) fn signature(&self) -> Signature {
        self.kind.signature()
    }
}

/// A leaf `name` position: either a dataset column or a `$id`
/// operation reference. Column names are unexpanded — they may still
/// carry the `--` domain prefix resolved against the target at
/// binding time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NameRef {
    /// A canonical or `--`-prefixed column name.
    Column(String),
    /// A `$id` operation result reference, `$` included.
    Operation(String),
}

impl NameRef {
    /// Classifies a decoded name: `$`-form names are operation
    /// references, anything else a column. Metavariable and invalid
    /// forms stay columns here — the adapter reports them.
    pub(crate) fn classify(name: impl Into<String>) -> Self {
        let name = name.into();
        if crate::core::name::name_form(&name) == crate::core::name::NameForm::Dollar {
            Self::Operation(name)
        } else {
            Self::Column(name)
        }
    }

    /// The referenced operation id, when the name is one.
    pub(crate) fn operation(&self) -> Option<&str> {
        match self {
            Self::Operation(id) => Some(id),
            Self::Column(_) => None,
        }
    }
}

/// The right-hand side of a comparison leaf.
#[derive(Debug, Clone)]
pub(crate) enum ComparisonOperand {
    /// Another column, compared positionally.
    Column(String),
    /// A `$id` operation result reference, `$` included.
    Operation(String),
    /// A text literal.
    Text(String),
    /// An integer literal.
    Integer(i64),
    /// A floating-point literal whose exact decimal/exponent spelling
    /// came from YAML and can still become a Decimal128 literal.
    DecimalLiteral { text: String, value: f64 },
    /// A floating-point literal supplied as an already typed binary
    /// value, or a YAML non-finite spelling retained for diagnosis.
    Float(f64),
    /// A Boolean literal — the `domain_is_custom`/`variable_exists`
    /// comparison form.
    Boolean(bool),
    /// A typed scalar that cannot normalize to one of the literal
    /// variants without losing information — a typed null, a
    /// value-carrying Float32 or Decimal128 scalar, or an unsupported
    /// Arrow type. The code-built adapter preserves the original
    /// one-element datum; validation accepts the supported numeric
    /// forms and rejects the rest before schema resolution.
    EscapedScalar(Scalar<ArrayRef>),
}

/// A comparison leaf: the operator, the tested `name`, the compared
/// operand, and the optional `type_insensitive` conversion.
#[derive(Debug, Clone)]
pub(crate) struct ComparisonLeaf {
    /// The comparison operator.
    pub(crate) operator: crate::check::comparison::Operator,
    /// The tested column or `$id` result.
    pub(crate) name: NameRef,
    /// The compared operand.
    pub(crate) operand: ComparisonOperand,
    /// The `type_insensitive` conversion — `None` for an ordinary
    /// comparison.
    pub(crate) conversion: Option<crate::check::comparison::EqualityConversion>,
}

/// The values a membership leaf tests against.
#[derive(Debug, Clone)]
pub(crate) enum MembershipValues {
    /// A fixed literal list.
    Fixed(Vec<String>),
    /// A `$id` operation result — a `distinct` set or a list result,
    /// `$` included.
    Operation(String),
    /// A text list supplied by the rule type's metadata projection.
    MetadataList(String),
    /// A computed set baked into a code-built leaf, preserved in its
    /// typed representation rather than decomposed into text.
    Computed(crate::check::membership::MembershipList),
}

/// A row-keyed list leaf: the predicate consumes the row's resolved
/// list — see [`crate::check::string_checks::RowListPredicate`].
#[derive(Debug, Clone)]
pub(crate) struct RowListLeaf {
    /// The row-keyed list operation id, `$` included.
    pub(crate) id: String,
    /// The predicate applied per row.
    pub(crate) mode: crate::check::string_checks::RowListPredicate,
    /// The membership cell's column — `None` for `non_empty`.
    pub(crate) name: Option<String>,
}

/// A whole-schema collection leaf: a set/ordering comparison between
/// the evaluation table's own name list or an earlier list result on
/// the left, and an earlier list result on the right.
#[derive(Debug, Clone)]
pub(crate) struct MetadataCollectionLeaf {
    /// The collection operator.
    pub(crate) operator: crate::check::table_checks::TableSetOperator,
    /// `None` — the evaluation schema's field names; `Some(id)` — an
    /// earlier list operation result, `$` included.
    pub(crate) left: Option<String>,
    /// The earlier list operation result id, `$` included.
    pub(crate) right: String,
}

/// The unbound typed check tree both entries compile to. Boolean
/// groups mirror the source nesting; leaves carry symbolic `$id`
/// references and unexpanded column names until the evaluation
/// pipeline binds them into a [`crate::Plan`].
#[derive(Debug, Clone)]
pub(crate) enum TypedCheck {
    /// Every child holds.
    All(std::sync::Arc<Vec<TypedCheck>>),
    /// At least one child holds.
    Any(std::sync::Arc<Vec<TypedCheck>>),
    /// The child does not hold.
    Not(std::sync::Arc<TypedCheck>),
    /// A validation-only placeholder for an unadopted YAML leaf.
    Unadopted,
    /// A scalar/column comparison leaf.
    Comparison(ComparisonLeaf),
    /// An existence/emptiness leaf.
    Presence {
        /// The tested column or `$id` result.
        name: NameRef,
        /// The presence operator.
        operator: crate::check::presence::PresenceOperator,
    },
    /// A membership leaf over a fixed list or an operation result.
    Membership {
        /// The tested column — or, under a set-left mode, the operand.
        name: NameRef,
        /// The tested values.
        values: MembershipValues,
        /// Whole-cell, affix, or set-left membership.
        mode: crate::check::membership::MembershipMode,
        /// A set-left leaf's `value_is_literal`: `name` is fixed text
        /// rather than a column.
        literal: bool,
    },
    /// A regular-expression leaf.
    Regex {
        /// The tested column or `$id` operation result.
        name: NameRef,
        /// The compiled pattern.
        pattern: std::sync::Arc<crate::check::regex::Pattern>,
        /// What the pattern matches against.
        target: crate::check::regex::Target,
        /// Whether a match fails the leaf.
        fails_on_match: bool,
    },
    /// A string predicate leaf — internally symbolic: containment
    /// operands may reference `$id` results.
    StringCheck(crate::check::string_checks::StringCheck),
    /// A date comparison leaf — operands may reference `$id` results.
    Date(crate::check::date::DateCheck),
    /// An external-dictionary leaf.
    DictionaryCheck(crate::reference::external_dictionary::DictionaryCheck),
    /// A MedDRA version leaf.
    MeddraVersion(crate::reference::external_dictionary::MeddraVersionCheck),
    /// A whole-table leaf — uniqueness, ordering, multi-row
    /// presence.
    TableCheck(crate::check::table_checks::WholeTableCheck),
    /// An enumerated-column leaf.
    Enumerated {
        /// The base column name.
        name: String,
        /// The enumerated predicate.
        predicate: crate::check::enumerated_columns::EnumeratedPredicate,
    },
    /// A row-keyed list leaf.
    RowList(RowListLeaf),
    /// A whole-schema collection leaf.
    MetadataCollection(MetadataCollectionLeaf),
    /// A user-authored per-row outcome column.
    UserOutcome {
        /// The unqualified or `--`-prefixed column carrying exact
        /// lowercase `pass`/`fail`/`skip` tags.
        name: String,
    },
}

impl TypedCheck {
    /// Whether the tree is rooted at a Boolean group — the shape the
    /// rule language's root `Check` requires.
    pub(crate) fn is_group_rooted(&self) -> bool {
        matches!(self, Self::All(_) | Self::Any(_) | Self::Not(_))
    }

    /// Stable identity of this node within one typed check DAG. The
    /// leading tag keeps a `not` group's child allocation from aliasing
    /// the group node itself.
    pub(crate) fn node_key(&self) -> (u8, *const ()) {
        match self {
            Self::All(children) => (0, std::sync::Arc::as_ptr(children).cast()),
            Self::Any(children) => (1, std::sync::Arc::as_ptr(children).cast()),
            Self::Not(child) => (2, std::sync::Arc::as_ptr(child).cast()),
            _ => (3, std::ptr::from_ref(self).cast()),
        }
    }

    /// Every leaf in first-occurrence order, expanding shared Boolean
    /// groups only once.
    pub(crate) fn leaves(&self) -> impl Iterator<Item = &Self> {
        let mut stack = vec![self];
        let mut seen = std::collections::HashSet::new();
        std::iter::from_fn(move || {
            while let Some(check) = stack.pop() {
                if !seen.insert(check.node_key()) {
                    continue;
                }
                match check {
                    Self::All(children) | Self::Any(children) => {
                        stack.extend(children.iter().rev());
                    }
                    Self::Not(child) => stack.push(child.as_ref()),
                    _ => return Some(check),
                }
            }
            None
        })
    }

    /// Whether every leaf in the DAG satisfies `admit`, expanding
    /// shared Boolean groups only once. Boolean semantics are uniform
    /// here: `all`, `any`, and `not` are structural containers for the
    /// admission check.
    pub(crate) fn all_leaves_admitted(&self, admit: impl FnMut(&TypedCheck) -> bool) -> bool {
        self.leaves().all(admit)
    }

    /// Rebuilds the DAG with each leaf replaced by `rewrite`. Shared
    /// input groups are mapped once and their mapped result is shared
    /// again in the output.
    pub(crate) fn map_leaves(
        &self,
        mut rewrite: impl FnMut(&TypedCheck) -> TypedCheck,
    ) -> TypedCheck {
        fn walk(
            check: &TypedCheck,
            rewrite: &mut dyn FnMut(&TypedCheck) -> TypedCheck,
            memo: &mut std::collections::HashMap<(u8, *const ()), TypedCheck>,
        ) -> TypedCheck {
            let key = check.node_key();
            if let Some(mapped) = memo.get(&key) {
                return mapped.clone();
            }
            let mapped = match check {
                TypedCheck::All(children) => TypedCheck::All(std::sync::Arc::new(
                    children
                        .iter()
                        .map(|child| walk(child, rewrite, memo))
                        .collect::<Vec<_>>(),
                )),
                TypedCheck::Any(children) => TypedCheck::Any(std::sync::Arc::new(
                    children
                        .iter()
                        .map(|child| walk(child, rewrite, memo))
                        .collect::<Vec<_>>(),
                )),
                TypedCheck::Not(child) => {
                    TypedCheck::Not(std::sync::Arc::new(walk(child, rewrite, memo)))
                }
                leaf => rewrite(leaf),
            };
            memo.insert(key, mapped.clone());
            mapped
        }
        walk(self, &mut rewrite, &mut std::collections::HashMap::new())
    }

    /// Every `$id` the tree references, in first-occurrence order —
    /// the check-side dependency edges of the evaluation DAG.
    pub(crate) fn operation_references(&self) -> Vec<&str> {
        let mut references = Vec::new();
        let mut stack = vec![self];
        let mut seen = std::collections::HashSet::new();
        while let Some(check) = stack.pop() {
            if !seen.insert(check.node_key()) {
                continue;
            }
            match check {
                Self::All(children) | Self::Any(children) => {
                    stack.extend(children.iter());
                }
                Self::Not(child) => stack.push(child),
                Self::Comparison(leaf) => {
                    if let Some(id) = leaf.name.operation() {
                        references.push(id);
                    }
                    if let ComparisonOperand::Operation(id) = &leaf.operand {
                        references.push(id.as_str());
                    }
                }
                Self::Presence { name, .. } => {
                    if let Some(id) = name.operation() {
                        references.push(id);
                    }
                }
                Self::Membership { name, values, .. } => {
                    if let Some(id) = name.operation() {
                        references.push(id);
                    }
                    if let MembershipValues::Operation(id) = values {
                        references.push(id.as_str());
                    }
                }
                Self::Regex { name, .. } => {
                    if let Some(id) = name.operation() {
                        references.push(id);
                    }
                }
                Self::RowList(leaf) => references.push(leaf.id.as_str()),
                Self::MetadataCollection(leaf) => {
                    if let Some(left) = &leaf.left {
                        references.push(left.as_str());
                    }
                    references.push(leaf.right.as_str());
                }
                Self::StringCheck(check) => {
                    references.extend(check.operation_ids());
                    if check.grouped_set_id().is_none() && check.name().starts_with('$') {
                        references.push(check.name());
                    }
                }
                Self::Date(check) => references.extend(check.operation_ids()),
                Self::DictionaryCheck(check) => {
                    if let Some(id) = check.operation_id() {
                        references.push(id);
                    }
                }
                Self::MeddraVersion(check) => {
                    if let Some(id) = check.operation_id() {
                        references.push(id);
                    }
                }
                Self::Unadopted
                | Self::TableCheck(_)
                | Self::Enumerated { .. }
                | Self::UserOutcome { .. } => {}
            }
        }
        references
    }
}

/// One adopted `Match Datasets` item — how the target pairs with
/// another dataset before evaluation.
#[derive(Debug, Clone)]
pub(crate) struct TypedMatch {
    /// The right dataset's inventory match name.
    pub(crate) name: String,
    /// `(left, right)` key pairs in declaration order — empty for the
    /// `RELREC` forms, which pair through the relationship table.
    pub(crate) keys: Vec<crate::matching::KeyPair>,
    /// How unmatched left rows are treated.
    pub(crate) join: JoinType,
    /// The pairing shape.
    pub(crate) mode: MatchMode,
    /// The item's logical definition path — `Match Datasets[i]` —
    /// for diagnostics shared between both entries.
    pub(crate) path: String,
}

/// The pairing shape of a [`TypedMatch`].
#[derive(Debug, Clone)]
pub(crate) enum MatchMode {
    /// The ordinary join shape.
    Basic,
    /// The `SUPP<domain>` supplemental qualifier pivot.
    Supplemental,
    /// The `RELREC` relationship pairing. `wildcard` is the explicit
    /// counterpart restriction: `None`/`"**"` for the default
    /// pattern, `"__"` for the explicit placeholder, or a concrete
    /// domain like `"PC"` restricting the pairing to that
    /// counterpart.
    Relrec {
        /// The declared wildcard text, if any.
        wildcard: Option<String>,
    },
    /// One or several `Child: true` specs naming `SUPP--`, `CO`, or
    /// `RELREC` — the first applicable one deciding the target's
    /// child shape.
    Child {
        /// The declared spec names, unique and in authored order.
        names: Vec<String>,
    },
}

/// What the rule evaluates — the record space the check reads.
/// `Rule Type` in the rule language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RuleTypeKind {
    /// `Record Data` — the submitted dataset's rows.
    RecordData,
    /// `Domain Presence Check` — the submission's dataset inventory.
    DomainPresence,
    /// `STF Metadata Check` — the parsed STF document, once per
    /// submission.
    StfMetadata,
    /// A submission-metadata projection — one of the fifteen metadata
    /// rule types.
    Metadata(crate::reference::metadata::MetadataRuleKind),
}

/// The typed rule both entries compile to: the unbound check tree,
/// the typed operations it reads, the dataset pairing, and the
/// reporting shape — plus every logical definition path diagnostics
/// need, shared between YAML and code-built rules.
#[derive(Debug, Clone)]
pub(crate) struct TypedRule {
    /// The rule id reported on findings — `None` when undeclared.
    pub(crate) id: Option<String>,
    /// The finding message.
    pub(crate) message: String,
    /// What the rule evaluates.
    pub(crate) rule_type: RuleTypeKind,
    /// The finding granularity.
    pub(crate) sensitivity: Sensitivity,
    /// The target selection.
    pub(crate) scope: ScopeSpec,
    /// The typed `Operations` items in declaration order.
    pub(crate) operations: Vec<TypedOperation>,
    /// The unbound check tree.
    pub(crate) check: TypedCheck,
    /// The adopted `Match Datasets` items.
    pub(crate) matches: Vec<TypedMatch>,
    /// The ordered `Output Variables` names — column names or `$id`
    /// references.
    pub(crate) output_variables: Vec<String>,
    /// The `Grouping_Variables` names in declaration order.
    pub(crate) grouping: Vec<String>,
    /// Rule metadata captured alongside the definition — populated
    /// for YAML-authored rules, defaulted for code-built rules.
    pub(crate) metadata: crate::rule::RuleMetadata,
}

impl TypedRule {
    /// Whether an operation reads referenced-domain schemas from the
    /// submission inventory. This schema lookup is not a row-pairing
    /// match, even when the authored rule also carries a Child spec.
    pub(crate) fn reads_referenced_domain_schemas(&self) -> bool {
        self.operations.iter().any(|operation| {
            matches!(
                &operation.kind,
                OperationKind::RowList(query)
                    if matches!(
                        query.kind,
                        crate::operations::RowListKind::ReferencedDomainVariables { .. }
                    )
            )
        })
    }
}

/// The schema-field columns a submitted-cell rule's selector subtree
/// may read. These values are invariant within one physical field; the
/// row-value columns vary cell by cell and therefore cannot select
/// fields.
pub(crate) fn submitted_cell_schema_columns(
    kind: crate::reference::metadata::MetadataRuleKind,
) -> &'static [&'static str] {
    match kind {
        crate::reference::metadata::MetadataRuleKind::CellDatasetMetadata => {
            &["variable_name", "dataset_name"]
        }
        crate::reference::metadata::MetadataRuleKind::CellVariableMetadata => {
            &["variable_name", "variable_data_type", "variable_length"]
        }
        _ => &[],
    }
}

/// The cell-varying columns of a submitted-cell projection. Any
/// subtree referencing one belongs to the value scan rather than the
/// schema-field selection.
pub(crate) fn submitted_cell_row_value_columns(
    kind: crate::reference::metadata::MetadataRuleKind,
) -> &'static [&'static str] {
    match kind {
        crate::reference::metadata::MetadataRuleKind::CellDatasetMetadata => {
            &["variable_value", "row_number"]
        }
        crate::reference::metadata::MetadataRuleKind::CellVariableMetadata => {
            &["variable_value", "variable_value_length", "row_number"]
        }
        _ => &[],
    }
}

/// Whether a submitted-cell subtree is a schema-field selector: it
/// references at least one schema-only column, no row-value column,
/// and no keyed row-aligned operation. Scalar and set operation
/// results may still feed the selector's operands.
pub(crate) fn submitted_cell_selector_subtree(
    kind: crate::reference::metadata::MetadataRuleKind,
    check: &TypedCheck,
    keyed_operation: &dyn Fn(&str) -> bool,
) -> bool {
    let mut names = Vec::new();
    typed_check_column_names(check, &mut names);
    let schema = submitted_cell_schema_columns(kind);
    let row_values = submitted_cell_row_value_columns(kind);
    names.iter().any(|name| schema.contains(&name.as_str()))
        && !names.iter().any(|name| row_values.contains(&name.as_str()))
        && !check
            .operation_references()
            .into_iter()
            .any(|id| keyed_operation(id))
}

/// The schema-field selector and row-value partitions of a
/// submitted-cell check. Root-`all` children partition individually;
/// any other root is atomic. A non-`all` selector root is both the
/// selector and the value condition, preserving the selector-only
/// replay semantics of the established cell scans.
pub(crate) struct SubmittedCellPartition<'a> {
    /// Selector subtrees, in root-child order.
    pub(crate) selectors: Vec<&'a TypedCheck>,
    /// Value subtrees, in root-child order.
    pub(crate) values: Vec<&'a TypedCheck>,
}

/// Partitions one submitted-cell check by physical column reference.
/// `forced_value` reserves sensitivity-specific value shapes (the
/// variable-metadata Group form's length/keyed comparisons) before
/// schema-reference classification.
pub(crate) fn partition_submitted_cell_check<'a>(
    kind: crate::reference::metadata::MetadataRuleKind,
    check: &'a TypedCheck,
    keyed_operation: &dyn Fn(&str) -> bool,
    forced_value: Option<&dyn Fn(&TypedCheck) -> bool>,
) -> SubmittedCellPartition<'a> {
    let mut partition = SubmittedCellPartition {
        selectors: Vec::new(),
        values: Vec::new(),
    };
    let selector = |child: &TypedCheck| {
        forced_value.is_none_or(|forced| !forced(child))
            && submitted_cell_selector_subtree(kind, child, keyed_operation)
    };
    if let TypedCheck::All(children) = check {
        for child in children.iter() {
            if selector(child) {
                partition.selectors.push(child);
            } else {
                partition.values.push(child);
            }
        }
    } else if selector(check) {
        partition.selectors.push(check);
        partition.values.push(check);
    } else {
        partition.values.push(check);
    }
    partition
}

/// Every schema column name the typed check tree reads: `$id`
/// references never name a column. Enumerated whole-schema leaves contribute no fixed
/// names — their series discovery runs on the evaluation schema
/// itself.
pub(crate) fn typed_check_column_names(check: &TypedCheck, names: &mut Vec<String>) {
    fn push(names: &mut Vec<String>, name: &str) {
        if !name.starts_with('$') {
            names.push(name.to_string());
        }
    }
    for check in check.leaves() {
        match check {
            TypedCheck::Comparison(leaf) => {
                if let NameRef::Column(name) = &leaf.name {
                    push(names, name);
                }
                if let ComparisonOperand::Column(name) = &leaf.operand {
                    push(names, name);
                }
            }
            TypedCheck::Presence { name, .. } => {
                if let NameRef::Column(name) = name {
                    push(names, name);
                }
            }
            TypedCheck::Membership {
                name,
                literal: false,
                ..
            } => {
                if let NameRef::Column(name) = name {
                    push(names, name);
                }
            }
            TypedCheck::Regex { name, .. } => {
                if let NameRef::Column(name) = name {
                    push(names, name);
                }
            }
            TypedCheck::StringCheck(check) => {
                push(names, check.name());
                if let Some(name) = check.operand_column() {
                    push(names, name);
                }
            }
            TypedCheck::Date(check) => {
                push(names, check.name());
                if let Some(name) = check.operand_column() {
                    push(names, name);
                }
            }
            TypedCheck::DictionaryCheck(check) => push(names, check.name()),
            TypedCheck::MeddraVersion(check) => {
                push(names, check.name());
                if let Some(name) = check.version_column() {
                    push(names, name);
                }
                if let Some(name) = check.applicability_column() {
                    push(names, name);
                }
            }
            TypedCheck::RowList(leaf) => {
                if let Some(name) = &leaf.name {
                    push(names, name);
                }
            }
            TypedCheck::TableCheck(check) => {
                for name in check.column_names() {
                    push(names, name);
                }
            }
            _ => {}
        }
    }
}

/// A definition-level diagnostic produced by the shared validator.
/// The `code` and `path` are identical for YAML and code-built
/// inputs of the same meaning; the YAML adapter alone resolves the
/// path to a line/column position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DefinitionDiagnostic {
    /// The diagnostic code — `invalid_definition` for every
    /// definition-time rejection the validator owns.
    pub(crate) code: &'static str,
    /// The logical definition path — `Operations[i].id`, `Check`,
    /// `Outcome.Output Variables[j]`, or nested check paths.
    pub(crate) path: String,
    /// The human-readable reason.
    pub(crate) message: String,
    /// YAML source line/column when an entry adapter can resolve the
    /// logical path; code-built rules have no source position.
    pub(crate) position: Option<(usize, usize)>,
}

impl DefinitionDiagnostic {
    pub(crate) fn invalid(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: "invalid_definition",
            path: path.into(),
            message: message.into(),
            position: None,
        }
    }

    pub(crate) fn unsupported(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: "unsupported_definition",
            path: path.into(),
            message: message.into(),
            position: None,
        }
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

/// Rewrites the generic membership/string forms that consume row-keyed
/// list operations into their row-aligned leaf form. Shared by the YAML
/// and code-built rule decoders after operation ids are known.
pub(crate) fn specialize_row_list_leaves(
    check: &TypedCheck,
    row_list_ids: &std::collections::HashSet<&str>,
    positional_list_ids: &std::collections::HashSet<&str>,
) -> TypedCheck {
    check.map_leaves(|leaf| match leaf {
        TypedCheck::Membership {
            name,
            values: MembershipValues::Operation(id),
            mode:
                crate::check::membership::MembershipMode::Whole {
                    negated,
                    case_insensitive: false,
                },
            literal: false,
        } if positional_list_ids.contains(id.as_str())
            || (*negated && row_list_ids.contains(id.as_str())) =>
        {
            let NameRef::Column(column) = name else {
                return leaf.clone();
            };
            TypedCheck::RowList(RowListLeaf {
                id: id.clone(),
                mode: if *negated {
                    RowListPredicate::NotContainedBy
                } else {
                    RowListPredicate::ContainedBy
                },
                name: Some(column.clone()),
            })
        }
        TypedCheck::StringCheck(string_check)
            if !string_check.name().starts_with('$')
                && string_check
                    .set_id()
                    .is_some_and(|id| row_list_ids.contains(id)) =>
        {
            let id = string_check.set_id().expect("matched above").to_string();
            TypedCheck::RowList(RowListLeaf {
                id,
                mode: RowListPredicate::NotSubstringOf,
                name: Some(string_check.name().to_string()),
            })
        }
        TypedCheck::StringCheck(string_check) => {
            let Some(id) = string_check.grouped_set_id() else {
                return leaf.clone();
            };
            let Some((negated, case_insensitive, value)) = string_check.grouped_contains_parts()
            else {
                return leaf.clone();
            };
            let positional = positional_list_ids.contains(id);
            if !positional && !(row_list_ids.contains(id) && !negated) {
                return leaf.clone();
            }
            TypedCheck::RowList(RowListLeaf {
                id: id.to_string(),
                mode: if negated {
                    RowListPredicate::DoesNotContain {
                        literal: value.to_string(),
                        case_insensitive,
                    }
                } else {
                    RowListPredicate::Contains {
                        literal: value.to_string(),
                        case_insensitive,
                    }
                },
                name: None,
            })
        }
        _ => leaf.clone(),
    })
}
