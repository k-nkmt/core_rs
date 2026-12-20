//! Define-XML 2.0/2.1 parsing and dataset/variable resolution.
//!
//! The parser reads only the ODM and Define-XML structures needed for
//! rule evaluation; it is not a full XSD validator. Elements and
//! attributes are identified by namespace URI — any prefix is
//! accepted — DTD and entity declarations are rejected by the
//! underlying tokenizer, and standard character/entity escapes pass
//! through as text.
//!
//! A parsed [`DefineMetadata`] keeps two retained views of the
//! selected `MetaDataVersion`: the borrowed-shape `datasets`/`Oid`
//! indexes behind the resolution API, and cached Arrow projections —
//! [`DefineMetadata::dataset_table`] and
//! [`DefineMetadata::variable_table`] — materialized once at parse
//! time. All owned structures share one result reservation; every
//! projected Arrow buffer pins it, so clones and slices outliving the
//! metadata keep the bytes reserved. Duplicate-detection hash slots
//! are working memory.
//! Accounting is approximate and covers the retained values and Arrow
//! buffers — the borrowed `roxmltree` document itself is never cloned
//! and stays outside the engine's buffer accounting.

use crate::core::budget::{Budget, ResultPermit};
use crate::core::error::EvaluationError;
use crate::core::outcome::permit_owned_buffer;
use crate::core::scope::ScopeContext;
use crate::reference::external_dictionary::{ExternalDictionary, ExternalDictionaryType};
use crate::reference::library::{CtMetadata, CtPackageId, LibraryMetadata, standard_key};
use crate::reference::stf::StfMetadata;
use arrow_array::builder::{BooleanBuilder, StringBuilder};
use arrow_array::{ArrayRef, BooleanArray, RecordBatch, StringArray};
use arrow_buffer::{BooleanBuffer, NullBuffer, OffsetBuffer, ScalarBuffer};
use arrow_schema::{DataType, Field, Schema};
use roxmltree::{Document, Node, ParsingOptions};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;

const ODM_NS: &str = "http://www.cdisc.org/ns/odm/v1.3";
const DEF_20_NS: &str = "http://www.cdisc.org/ns/def/v2.0";
const DEF_21_NS: &str = "http://www.cdisc.org/ns/def/v2.1";

/// Rough per-structure accounting: one owned map entry or vector
/// element beyond the values it holds.
const HASH_ENTRY_BYTES: usize = 48;
const STRUCT_ENTRY_BYTES: usize = 64;

/// A Define-XML parsing or selection failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefineXmlError {
    reason: String,
}

impl DefineXmlError {
    fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }

    /// Human-readable reason.
    pub fn reason(&self) -> &str {
        &self.reason
    }
}

impl fmt::Display for DefineXmlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid Define-XML: {}", self.reason)
    }
}

impl std::error::Error for DefineXmlError {}

/// The Define-XML format version declared by the document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefineVersion {
    /// Define-XML 2.0.
    V2_0,
    /// Define-XML 2.1.
    V2_1,
}

impl DefineVersion {
    fn namespace(self) -> &'static str {
        match self {
            Self::V2_0 => DEF_20_NS,
            Self::V2_1 => DEF_21_NS,
        }
    }

    fn declaration(self) -> &'static str {
        match self {
            Self::V2_0 => "2.0",
            Self::V2_1 => "2.1",
        }
    }

    fn collected_type(self) -> &'static str {
        match self {
            Self::V2_0 => "CRF",
            Self::V2_1 => "Collected",
        }
    }
}

/// One variable definition inside an ItemGroup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefineVariable {
    oid: String,
    name: String,
    label: Option<String>,
    origin_type: Option<String>,
    source_type: Option<String>,
    is_collected: Option<bool>,
    role: Option<String>,
    has_no_data: Option<String>,
    key_sequence: Option<String>,
    codelist_oid: Option<String>,
    value_list_oid: Option<String>,
}

impl DefineVariable {
    /// `ItemDef.OID` referenced by the owning ItemGroup.
    pub fn oid(&self) -> &str {
        &self.oid
    }

    /// `ItemDef.Name`.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// First `Description/TranslatedText`, when present; an empty
    /// element reads `Some("")` while an absent one is `None`.
    pub fn label(&self) -> Option<&str> {
        self.label.as_deref()
    }

    /// First `Origin.Type` for the document's Define-XML version —
    /// a first `Origin` without `Type` is `None`, later `Origin`
    /// elements are ignored.
    pub fn origin_type(&self) -> Option<&str> {
        self.origin_type.as_deref()
    }

    /// `Source` attribute on the first namespaced `def:Origin`
    /// element — independent of `Type`; an absent `Origin` or
    /// `Source` is `None`, an explicit `Source=""` is `Some("")`.
    /// Later `Origin` elements are ignored.
    pub fn source_type(&self) -> Option<&str> {
        self.source_type.as_deref()
    }

    /// Collection state normalized across Define-XML 2.0 (`CRF`) and
    /// 2.1 (`Collected`); absent origin/type information is `None`.
    pub fn is_collected(&self) -> Option<bool> {
        self.is_collected
    }

    /// The unnamespaced `ItemRef.Role` text — `None` when absent;
    /// an explicit `Role=""` is `Some("")`.
    pub fn role(&self) -> Option<&str> {
        self.role.as_deref()
    }

    /// The namespaced `def:HasNoData` text verbatim — `None` when
    /// absent, `Some("")` for an explicit empty attribute; no
    /// interpretation is applied.
    pub fn has_no_data(&self) -> Option<&str> {
        self.has_no_data.as_deref()
    }

    /// The unnamespaced `ItemRef.KeySequence` text verbatim —
    /// `None` when absent, `Some("")` for an explicit empty
    /// attribute; no ordinal interpretation is applied at parse.
    pub fn key_sequence(&self) -> Option<&str> {
        self.key_sequence.as_deref()
    }

    /// The `CodeListOID` of the variable's first `CodeListRef`,
    /// retained even when no `CodeList` with that OID is declared.
    pub fn codelist_oid(&self) -> Option<&str> {
        self.codelist_oid.as_deref()
    }

    /// The `ValueListOID` of the variable's first
    /// `def:ValueListRef` — the value-level metadata list —
    /// retained even when no `def:ValueListDef` with that OID is
    /// declared.
    pub(crate) fn value_list_oid(&self) -> Option<&str> {
        self.value_list_oid.as_deref()
    }
}

/// One `CodeListItem`/`EnumeratedItem` term of a `CodeList`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefineCodelistItem {
    coded_value: String,
    ccode: Option<String>,
    extended: bool,
}

impl DefineCodelistItem {
    /// `CodedValue` — an explicit `""` is retained as `""`.
    pub fn coded_value(&self) -> &str {
        &self.coded_value
    }

    /// The NCI C-code — the first ODM `Alias` whose `Context` is
    /// exactly `nci:ExtCodeID`; `None` when absent.
    pub fn ccode(&self) -> Option<&str> {
        self.ccode.as_deref()
    }

    /// `def:ExtendedValue="Yes"` in the document's Define-XML
    /// namespace — the extension flag the CT lookup honors; any
    /// other spelling or an unnamespaced attribute is `false`.
    pub fn is_extended(&self) -> bool {
        self.extended
    }
}

/// One `CodeList` declaration — its OID index, optional NCI C-code,
/// and `CodeListItem`/`EnumeratedItem` terms in document order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefineCodelist {
    oid: String,
    name: Option<String>,
    ccode: Option<String>,
    items: Vec<DefineCodelistItem>,
}

impl DefineCodelist {
    /// `CodeList.OID`.
    pub fn oid(&self) -> &str {
        &self.oid
    }

    /// `CodeList.Name` — `None` when absent; an explicit `Name=""`
    /// is `Some("")`.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// The NCI C-code — the first ODM `Alias` whose `Context` is
    /// exactly `nci:ExtCodeID`; `None` when absent.
    pub fn ccode(&self) -> Option<&str> {
        self.ccode.as_deref()
    }

    /// `CodeListItem`/`EnumeratedItem` terms in document order.
    pub fn items(&self) -> &[DefineCodelistItem] {
        &self.items
    }
}

/// One `def:Standard` declaration of the selected `MetaDataVersion`.
/// Attribute text is retained verbatim; normalization happens only at
/// Library resolution time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefineStandard {
    oid: String,
    name: String,
    standard_type: Option<String>,
    version: Option<String>,
    publishing_set: Option<String>,
    status: Option<String>,
}

impl DefineStandard {
    /// `def:Standard.OID`.
    pub fn oid(&self) -> &str {
        &self.oid
    }

    /// `def:Standard.Name`, verbatim.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// `def:Standard.Type`, verbatim when present.
    pub fn standard_type(&self) -> Option<&str> {
        self.standard_type.as_deref()
    }

    /// `def:Standard.Version`, verbatim when present.
    pub fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }

    /// `def:Standard.PublishingSet`, verbatim when present.
    pub fn publishing_set(&self) -> Option<&str> {
        self.publishing_set.as_deref()
    }

    /// `def:Standard.Status`, verbatim when present.
    pub fn status(&self) -> Option<&str> {
        self.status.as_deref()
    }
}

/// One `ItemGroupDef` and its resolved variables in document order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefineDataset {
    oid: String,
    name: String,
    has_no_data: bool,
    class: Option<String>,
    is_non_standard: Option<String>,
    standard_oid: Option<String>,
    variables: Vec<DefineVariable>,
    variable_by_name: HashMap<String, usize>,
}

impl DefineDataset {
    /// `ItemGroupDef.OID`.
    pub fn oid(&self) -> &str {
        &self.oid
    }

    /// `ItemGroupDef.Name`.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether `ItemGroupDef` declares `def:HasNoData="Yes"` — the
    /// dataset is defined but its data was not collected; any other
    /// text or an absent attribute reads `false`.
    pub fn has_no_data(&self) -> bool {
        self.has_no_data
    }

    /// The dataset's Define-XML class verbatim — a namespaced
    /// `def:Class` child's `Name` attribute when present, else the
    /// `def:Class` attribute's text; absent vs explicit `""`
    /// preserved, unnamespaced `Class` elements and attributes are
    /// ignored.
    pub fn class(&self) -> Option<&str> {
        self.class.as_deref()
    }

    /// `ItemGroupDef`'s `def:IsNonStandard` attribute verbatim —
    /// `Some("Yes")` marks a sponsor-defined dataset; an absent
    /// attribute is `None`, any other text is kept raw.
    pub fn is_non_standard(&self) -> Option<&str> {
        self.is_non_standard.as_deref()
    }

    /// `ItemGroupDef`'s `def:StandardOID` verbatim — `None` when
    /// absent, as Define-XML 2.0 documents normally are.
    pub fn standard_oid(&self) -> Option<&str> {
        self.standard_oid.as_deref()
    }

    /// Variables referenced by this dataset, in `ItemRef` order.
    pub fn variables(&self) -> &[DefineVariable] {
        &self.variables
    }

    /// Looks up a variable by exact `ItemDef.Name`.
    pub fn variable_named(&self, name: &str) -> Option<&DefineVariable> {
        self.variable_by_name
            .get(name)
            .map(|index| &self.variables[*index])
    }
}

/// One `ItemRef` row of a `def:ValueListDef` — the VLM item, its
/// first `def:WhereClauseRef`, and the item `ItemDef`'s first
/// `CodeListRef` resolved through the document's `ItemDef` index at
/// parse. Malformed rows retain their missing attributes as `None`
/// for the selected variable's evaluation to diagnose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DefineVlmItem {
    /// The ItemRef's `ItemOID` — `None` when the attribute is absent.
    pub(crate) item_oid: Option<String>,
    /// Whether an `ItemDef` with that OID is declared.
    pub(crate) item_exists: bool,
    /// The item ItemDef's `Name` — `None` when the item is
    /// undeclared or declares none. A supplemental `QVAL` list's
    /// keyed items contribute this name as a virtual parent key.
    pub(crate) name: Option<String>,
    /// The ItemRef's `KeySequence` verbatim — `None` when absent.
    /// Declared on a supplemental `QVAL` value list, it admits the
    /// item's name as a key of the parent dataset.
    pub(crate) key_sequence: Option<String>,
    /// The first `def:WhereClauseRef/@WhereClauseOID` — `None` when
    /// absent.
    pub(crate) where_clause_oid: Option<String>,
    /// The item ItemDef's first `CodeListRef/@CodeListOID` — `None`
    /// when the item is undeclared or declares none; a dangling
    /// reference is retained as written.
    pub(crate) codelist_oid: Option<String>,
}

/// One `RangeCheck` of a `def:WhereClauseDef` — the tested column
/// resolved to its `ItemDef.Name` at parse, the `Comparator`
/// verbatim, and the `CheckValue` texts in declaration order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DefineRangeCheck {
    /// The RangeCheck's `def:ItemOID` (an unnamespaced `ItemOID` is
    /// accepted as a fallback) — `None` when absent.
    pub(crate) item_oid: Option<String>,
    /// The referenced `ItemDef.Name` — `None` when `item_oid` is
    /// absent or names no declared `ItemDef`.
    pub(crate) column: Option<String>,
    /// The `Comparator` attribute verbatim — `None` when absent.
    pub(crate) comparator: Option<String>,
    /// The `CheckValue` element texts, XML-decoded — an explicit
    /// empty element decodes as `""`.
    pub(crate) values: Vec<String>,
}

/// Result of resolving a submission dataset against Define-XML.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DatasetResolution<'a> {
    /// Exactly one dataset definition matches.
    Unique(&'a DefineDataset),
    /// No dataset definition matches.
    Missing,
    /// Name-based resolution has more than one match.
    Ambiguous,
}

/// Parsed Define-XML metadata selected to one Study/MetaDataVersion.
///
/// The retained `datasets`/`Oid` indexes back the resolution API;
/// `dataset_table` and `variable_table` cache the Arrow projections
/// the rule evaluation consumes, built once during `from_xml`. The
/// result reservation covers the owned strings, indexes, and Arrow
/// buffers; every projected buffer holds the reservation, so it is
/// released only when the metadata and the last surviving buffer
/// clone or slice have all dropped.
pub struct DefineMetadata {
    version: DefineVersion,
    study_oid: String,
    metadata_version_oid: String,
    external_versions: HashMap<ExternalDictionaryType, Option<String>>,
    codelists: Vec<DefineCodelist>,
    codelist_by_oid: HashMap<String, usize>,
    /// `def:ValueListDef OID -> its ItemRef rows` — VLM lists a
    /// variable may reference through `def:ValueListRef`.
    value_lists: HashMap<String, Vec<DefineVlmItem>>,
    /// `def:WhereClauseDef OID -> its RangeCheck rows`.
    where_clauses: HashMap<String, Vec<DefineRangeCheck>>,
    datasets: Vec<DefineDataset>,
    group_by_oid: HashMap<String, usize>,
    group_by_name: HashMap<String, Option<usize>>,
    standards: Vec<DefineStandard>,
    standard_by_oid: HashMap<String, usize>,
    dataset_table: RecordBatch,
    variable_table: RecordBatch,
    _reservation: Arc<ResultPermit>,
}

impl DefineMetadata {
    /// Parses UTF-8 XML text and selects one `Study`/`MetaDataVersion`.
    ///
    /// DTD and entity declarations are rejected by the tokenizer;
    /// standard entity escapes (`&amp;`, numeric references) are
    /// ordinary text. If the document has multiple
    /// Study/MetaDataVersion candidates, `study_oid` and
    /// `metadata_version_oid` must identify one candidate. Duplicated
    /// Study OIDs, MetaDataVersion OIDs within one Study, ItemDef
    /// OIDs, ItemGroupDef OIDs, ItemRefs, or variable names inside
    /// one ItemGroup are structural errors, as are missing or empty
    /// `OID`/`Name`/`ItemOID` attributes and a `DefineVersion`
    /// attribute that is absent, unnamespaced, or does not match the
    /// Define-XML namespace (`2.x` plus an optional numeric patch).
    pub fn from_xml(
        xml: &str,
        study_oid: Option<&str>,
        metadata_version_oid: Option<&str>,
        budget: &Budget,
    ) -> Result<Self, DefineXmlError> {
        let document = Document::parse_with_options(
            xml,
            ParsingOptions {
                allow_dtd: false,
                ..Default::default()
            },
        )
        .map_err(|error| match error {
            roxmltree::Error::DtdDetected => {
                DefineXmlError::new("DTD and entity declarations are not accepted")
            }
            _ => DefineXmlError::new(format!("XML syntax error: {error}")),
        })?;
        let root = document.root_element();
        if root.tag_name().name() != "ODM" || root.tag_name().namespace() != Some(ODM_NS) {
            return Err(DefineXmlError::new(
                "the root element is not an ODM 1.3 ODM element",
            ));
        }
        let version = detect_version(root)?;

        // Duplicate-detection scratch is working memory — hash slots
        // over borrowed `&str` keys, never a lowered copy of the
        // document.
        let mut dedup_entries = element_children(root, "Study").count();
        for study in element_children(root, "Study") {
            dedup_entries = dedup_entries
                .checked_add(element_children(study, "MetaDataVersion").count())
                .ok_or_else(capacity_error)?;
        }
        let mut scratch = budget
            .reserve_working(
                dedup_entries
                    .checked_mul(HASH_ENTRY_BYTES)
                    .ok_or_else(capacity_error)?,
            )
            .map_err(budget_error)?;

        // One walk keeps the duplicate/malformed diagnostics in
        // document order; only the requested match is retained.
        let mut candidate_count = 0usize;
        let mut matched = None;
        let mut ambiguous = false;
        let mut study_oids = HashSet::new();
        for study in element_children(root, "Study") {
            let study_oid_value = required_attr(study, "OID")?;
            if !study_oids.insert(study_oid_value) {
                return Err(DefineXmlError::new(format!(
                    "duplicate Study OID {study_oid_value:?}"
                )));
            }
            let mut mdv_oids = HashSet::new();
            for mdv in element_children(study, "MetaDataVersion") {
                let mdv_oid = required_attr(mdv, "OID")?;
                if !mdv_oids.insert(mdv_oid) {
                    return Err(DefineXmlError::new(format!(
                        "duplicate MetaDataVersion OID {mdv_oid:?} in Study {study_oid_value:?}"
                    )));
                }
                check_declared_version(mdv, version)?;
                candidate_count += 1;
                if study_oid.is_none_or(|expected| expected == study_oid_value)
                    && metadata_version_oid.is_none_or(|expected| expected == mdv_oid)
                {
                    if matched.is_some() {
                        ambiguous = true;
                    } else {
                        matched = Some((study_oid_value, mdv_oid, mdv));
                    }
                }
            }
        }
        if candidate_count == 0 {
            return Err(DefineXmlError::new(
                "no Study/MetaDataVersion candidate is present",
            ));
        }
        if ambiguous {
            return Err(DefineXmlError::new(
                "multiple Study/MetaDataVersion candidates match; select explicit OIDs",
            ));
        }
        let Some((study_oid_value, mdv_oid, mdv)) = matched else {
            return Err(DefineXmlError::new(
                "no Study/MetaDataVersion matches the requested OIDs",
            ));
        };

        // Scratch for the item/group/reference dedup sets — one hash
        // entry per consumed element.
        let item_def_count = element_children(mdv, "ItemDef").count();
        let group_count = element_children(mdv, "ItemGroupDef").count();
        let mut ref_count = 0usize;
        for group in element_children(mdv, "ItemGroupDef") {
            ref_count = ref_count
                .checked_add(element_children(group, "ItemRef").count())
                .ok_or_else(capacity_error)?;
        }
        scratch
            .grow(
                item_def_count
                    .checked_add(group_count)
                    .and_then(|entries| entries.checked_add(ref_count))
                    .and_then(|entries| entries.checked_mul(HASH_ENTRY_BYTES))
                    .ok_or_else(capacity_error)?,
            )
            .map_err(budget_error)?;

        let mut item_defs: HashMap<&str, Node> = HashMap::with_capacity(item_def_count);
        for item in element_children(mdv, "ItemDef") {
            let oid = required_attr(item, "OID")?;
            required_attr(item, "Name")?;
            if item_defs.insert(oid, item).is_some() {
                return Err(DefineXmlError::new(format!(
                    "duplicate ItemDef OID {oid:?}"
                )));
            }
        }

        // Retained structures are result memory, grown incrementally
        // before each owned string, index entry, or Arrow buffer is
        // materialized.
        let mut permit = budget
            .reserve_result_owned(STRUCT_ENTRY_BYTES)
            .map_err(budget_error)?;
        permit
            .grow(
                study_oid_value
                    .len()
                    .checked_add(mdv_oid.len())
                    .ok_or_else(capacity_error)?,
            )
            .map_err(budget_error)?;
        // The retained vector/hash slots for every group are
        // reserved up front — before the maps allocate — then each
        // group grows by its owned key bytes only.
        permit
            .grow(
                group_count
                    .checked_mul(STRUCT_ENTRY_BYTES + 3 * HASH_ENTRY_BYTES)
                    .ok_or_else(capacity_error)?,
            )
            .map_err(budget_error)?;

        // Define-XML 2.1 `def:Standards` declarations. Attribute text
        // is retained verbatim — including the upstream CDISC Pilot
        // `STDTMIG` spelling — while Library resolution normalizes a
        // copy. Define-XML 2.0 documents normally omit the container;
        // absence is therefore an empty list, not an error.
        let standard_count = def_children(mdv, "Standards", version)
            .map(|standards| def_children(standards, "Standard", version).count())
            .sum::<usize>();
        permit
            .grow(
                standard_count
                    .checked_mul(size_of::<DefineStandard>() + HASH_ENTRY_BYTES)
                    .ok_or_else(capacity_error)?,
            )
            .map_err(budget_error)?;
        let mut standards = Vec::with_capacity(standard_count);
        let mut standard_by_oid = HashMap::with_capacity(standard_count);
        for standards_node in def_children(mdv, "Standards", version) {
            for standard in def_children(standards_node, "Standard", version) {
                let oid = required_attr(standard, "OID")?;
                let name = required_attr(standard, "Name")?;
                let standard_type = standard.attribute("Type");
                let standard_version = standard.attribute("Version");
                let publishing_set = standard.attribute("PublishingSet");
                let status = standard.attribute("Status");
                permit
                    .grow(
                        oid.len()
                            .checked_mul(2)
                            .and_then(|bytes| bytes.checked_add(name.len()))
                            .and_then(|bytes| bytes.checked_add(standard_type.map_or(0, str::len)))
                            .and_then(|bytes| {
                                bytes.checked_add(standard_version.map_or(0, str::len))
                            })
                            .and_then(|bytes| bytes.checked_add(publishing_set.map_or(0, str::len)))
                            .and_then(|bytes| bytes.checked_add(status.map_or(0, str::len)))
                            .ok_or_else(capacity_error)?,
                    )
                    .map_err(budget_error)?;
                let index = standards.len();
                if standard_by_oid.insert(oid.to_string(), index).is_some() {
                    return Err(DefineXmlError::new(format!(
                        "duplicate Standard OID {oid:?}"
                    )));
                }
                standards.push(DefineStandard {
                    oid: oid.to_string(),
                    name: name.to_string(),
                    standard_type: standard_type.map(str::to_string),
                    version: standard_version.map(str::to_string),
                    publishing_set: publishing_set.map(str::to_string),
                    status: status.map(str::to_string),
                });
            }
        }

        // `CodeList` declarations normalize into the retained
        // codelist vector and OID index — slots precharged on the
        // element count before either allocates.
        let codelist_count = element_children(mdv, "CodeList").count();
        permit
            .grow(
                codelist_count
                    .checked_mul(size_of::<DefineCodelist>() + HASH_ENTRY_BYTES)
                    .ok_or_else(capacity_error)?,
            )
            .map_err(budget_error)?;

        // `CodeList/ExternalCodeList` declarations select the
        // distribution version each named external dictionary is
        // checked against; the first recognized `Dictionary`
        // occurrence wins even when its `Version` is absent or
        // empty, and unrecognized names are skipped. The same walk
        // retains each `CodeList` — a nonempty `OID` (a duplicate
        // is a structural error), an optional `Name`, its NCI
        // C-code alias, and its `CodeListItem`/`EnumeratedItem`
        // terms in document order.
        let mut external_versions: HashMap<ExternalDictionaryType, Option<String>> = HashMap::new();
        let mut codelists: Vec<DefineCodelist> = Vec::with_capacity(codelist_count);
        let mut codelist_by_oid: HashMap<String, usize> = HashMap::with_capacity(codelist_count);
        for codelist in element_children(mdv, "CodeList") {
            let codelist_oid = required_attr(codelist, "OID")?;
            let codelist_name = codelist.attribute("Name");
            let codelist_ccode = ext_code_id(codelist);
            let item_count = codelist_items(codelist).count();
            // The OID is retained twice — on the struct and as the
            // index key — and the term vector gets its exact slot
            // capacity before it allocates.
            permit
                .grow(
                    codelist_oid
                        .len()
                        .checked_mul(2)
                        .and_then(|bytes| bytes.checked_add(codelist_name.map_or(0, str::len)))
                        .and_then(|bytes| bytes.checked_add(codelist_ccode.map_or(0, str::len)))
                        .and_then(|bytes| {
                            item_count
                                .checked_mul(size_of::<DefineCodelistItem>())
                                .and_then(|slots| bytes.checked_add(slots))
                        })
                        .ok_or_else(capacity_error)?,
                )
                .map_err(budget_error)?;
            let mut items = Vec::with_capacity(item_count);
            for term in codelist_items(codelist) {
                let coded_value = term.attribute("CodedValue").ok_or_else(|| {
                    DefineXmlError::new(format!(
                        "{} is missing required attribute CodedValue",
                        term.tag_name().name()
                    ))
                })?;
                let item_ccode = ext_code_id(term);
                let item_bytes = coded_value
                    .len()
                    .checked_add(item_ccode.map_or(0, str::len))
                    .ok_or_else(capacity_error)?;
                permit.grow(item_bytes).map_err(budget_error)?;
                items.push(DefineCodelistItem {
                    coded_value: coded_value.to_string(),
                    ccode: item_ccode.map(str::to_string),
                    extended: term.attribute((version.namespace(), "ExtendedValue")) == Some("Yes"),
                });
            }
            let codelist_index = codelists.len();
            if codelist_by_oid
                .insert(codelist_oid.to_string(), codelist_index)
                .is_some()
            {
                return Err(DefineXmlError::new(format!(
                    "duplicate CodeList OID {codelist_oid:?}"
                )));
            }
            codelists.push(DefineCodelist {
                oid: codelist_oid.to_string(),
                name: codelist_name.map(str::to_string),
                ccode: codelist_ccode.map(str::to_string),
                items,
            });
            for external in element_children(codelist, "ExternalCodeList") {
                let Some(dictionary) = external.attribute("Dictionary") else {
                    continue;
                };
                let Ok(dictionary_type) = dictionary.parse::<ExternalDictionaryType>() else {
                    continue;
                };
                if external_versions.contains_key(&dictionary_type) {
                    continue;
                }
                let version_len = external.attribute("Version").map_or(0, str::len);
                permit
                    .grow(
                        HASH_ENTRY_BYTES
                            .checked_add(version_len)
                            .ok_or_else(capacity_error)?,
                    )
                    .map_err(budget_error)?;
                external_versions.insert(
                    dictionary_type,
                    external.attribute("Version").map(str::to_owned),
                );
            }
        }

        let mut datasets = Vec::with_capacity(group_count);
        let mut group_by_oid = HashMap::with_capacity(group_count);
        let mut group_by_name: HashMap<String, Option<usize>> = HashMap::with_capacity(group_count);
        for group in element_children(mdv, "ItemGroupDef") {
            let group_oid = required_attr(group, "OID")?;
            let name = required_attr(group, "Name")?;
            // The Define class: a namespaced `def:Class` child's
            // `Name` attribute wins over the `def:Class` attribute —
            // unnamespaced spellings are ignored, absent vs explicit
            // `""` preserved.
            let class = group
                .children()
                .find(|node| node.has_tag_name((version.namespace(), "Class")))
                .and_then(|node| node.attribute("Name"))
                .or_else(|| group.attribute((version.namespace(), "Class")));
            let is_non_standard = group.attribute((version.namespace(), "IsNonStandard"));
            let standard_oid = group.attribute((version.namespace(), "StandardOID"));
            // The OID is kept on the dataset and the OID index; the
            // name on the dataset and the case-folded name index.
            permit
                .grow(
                    group_oid
                        .len()
                        .checked_mul(2)
                        .and_then(|bytes| bytes.checked_add(2 * name.len()))
                        .and_then(|bytes| bytes.checked_add(class.map_or(0, str::len)))
                        .and_then(|bytes| bytes.checked_add(is_non_standard.map_or(0, str::len)))
                        .and_then(|bytes| bytes.checked_add(standard_oid.map_or(0, str::len)))
                        .ok_or_else(capacity_error)?,
                )
                .map_err(budget_error)?;
            let index = datasets.len();
            let mut variables = Vec::new();
            let mut variable_by_name = HashMap::new();
            let mut refs = HashSet::new();
            for item_ref in element_children(group, "ItemRef") {
                let item_oid = required_attr(item_ref, "ItemOID")?;
                if !refs.insert(item_oid) {
                    return Err(DefineXmlError::new(format!(
                        "duplicate ItemRef {item_oid:?} in ItemGroupDef {group_oid:?}"
                    )));
                }
                let Some(&item) = item_defs.get(item_oid) else {
                    return Err(DefineXmlError::new(format!(
                        "ItemGroupDef {group_oid:?} references missing ItemDef {item_oid:?}"
                    )));
                };
                let variable_oid = item.attribute("OID").unwrap_or_default();
                let variable_name = item.attribute("Name").unwrap_or_default();
                let label_node = label_node(item);
                let label_bytes = label_node.map_or(0, label_payload);
                let origin = origin_node(item, version);
                let origin_type = origin.and_then(|n| n.attribute("Type"));
                let source_type = origin.and_then(|n| n.attribute("Source"));
                // `Role` is an unnamespaced ItemRef attribute and
                // `HasNoData` a namespaced `def:` one — both kept
                // verbatim, absent vs explicit `""` preserved. The
                // `CodeListOID` comes from the ItemDef's first
                // `CodeListRef`; a missing target is retained as
                // declared — the projection maps it to null. The
                // `ValueListOID` likewise names the ItemDef's first
                // `def:ValueListRef`, with dangling OIDs left for the
                // VLM evaluation to diagnose.
                let role = item_ref.attribute("Role");
                let has_no_data = item_ref.attribute((version.namespace(), "HasNoData"));
                let key_sequence = item_ref.attribute("KeySequence");
                let codelist_oid = element_children(item, "CodeListRef")
                    .next()
                    .and_then(|node| node.attribute("CodeListOID"));
                let value_list_oid = def_children(item, "ValueListRef", version)
                    .next()
                    .and_then(|node| node.attribute("ValueListOID"));
                permit
                    .grow(
                        variable_oid
                            .len()
                            .checked_add(variable_name.len())
                            .and_then(|bytes| bytes.checked_add(variable_name.len()))
                            .and_then(|bytes| bytes.checked_add(label_bytes))
                            .and_then(|bytes| bytes.checked_add(origin_type.map_or(0, str::len)))
                            .and_then(|bytes| bytes.checked_add(source_type.map_or(0, str::len)))
                            .and_then(|bytes| bytes.checked_add(role.map_or(0, str::len)))
                            .and_then(|bytes| bytes.checked_add(has_no_data.map_or(0, str::len)))
                            .and_then(|bytes| bytes.checked_add(key_sequence.map_or(0, str::len)))
                            .and_then(|bytes| bytes.checked_add(codelist_oid.map_or(0, str::len)))
                            .and_then(|bytes| bytes.checked_add(value_list_oid.map_or(0, str::len)))
                            .and_then(|bytes| {
                                bytes.checked_add(
                                    STRUCT_ENTRY_BYTES.max(size_of::<DefineVariable>() * 2)
                                        + HASH_ENTRY_BYTES,
                                )
                            })
                            .ok_or_else(capacity_error)?,
                    )
                    .map_err(budget_error)?;
                if variable_by_name
                    .insert(variable_name.to_string(), variables.len())
                    .is_some()
                {
                    return Err(DefineXmlError::new(format!(
                        "duplicate variable name {variable_name:?} in ItemGroupDef {group_oid:?}"
                    )));
                }
                variables.push(DefineVariable {
                    oid: variable_oid.to_string(),
                    name: variable_name.to_string(),
                    label: label_node.map(concat_text),
                    origin_type: origin_type.map(str::to_string),
                    source_type: source_type.map(str::to_string),
                    is_collected: origin_type.map(|kind| kind == version.collected_type()),
                    role: role.map(str::to_string),
                    has_no_data: has_no_data.map(str::to_string),
                    key_sequence: key_sequence.map(str::to_owned),
                    codelist_oid: codelist_oid.map(str::to_string),
                    value_list_oid: value_list_oid.map(str::to_string),
                });
            }
            datasets.push(DefineDataset {
                oid: group_oid.to_string(),
                name: name.to_string(),
                // `def:HasNoData` on the ItemGroupDef — only the
                // exact `Yes` marks the dataset as not collected.
                has_no_data: group.attribute((version.namespace(), "HasNoData")) == Some("Yes"),
                class: class.map(str::to_owned),
                is_non_standard: is_non_standard.map(str::to_owned),
                standard_oid: standard_oid.map(str::to_owned),
                variables,
                variable_by_name,
            });
            if group_by_oid.insert(group_oid.to_string(), index).is_some() {
                return Err(DefineXmlError::new(format!(
                    "duplicate ItemGroupDef OID {group_oid:?}"
                )));
            }
            group_by_name
                .entry(name.to_ascii_uppercase())
                .and_modify(|slot| *slot = None)
                .or_insert(Some(index));
        }

        // Value-level metadata: the `def:ValueListDef` and
        // `def:WhereClauseDef` direct children of the selected
        // MetaDataVersion. Malformed rows — a missing `ItemOID` or
        // `Comparator`, a dangling `WhereClauseOID`/`ItemOID`, an
        // item without `CodeListRef` — are retained verbatim for the
        // selected variable's evaluation to diagnose; only a
        // duplicated outer OID is a structural error. Nothing here
        // aggregates an unrelated definition's values.
        let value_list_count = def_children(mdv, "ValueListDef", version).count();
        let where_clause_count = def_children(mdv, "WhereClauseDef", version).count();
        permit
            .grow(
                value_list_count
                    .checked_add(where_clause_count)
                    .and_then(|slots| slots.checked_mul(HASH_ENTRY_BYTES))
                    .ok_or_else(capacity_error)?,
            )
            .map_err(budget_error)?;
        let mut value_lists: HashMap<String, Vec<DefineVlmItem>> =
            HashMap::with_capacity(value_list_count);
        for list in def_children(mdv, "ValueListDef", version) {
            let oid = required_attr(list, "OID")?;
            permit.grow(oid.len()).map_err(budget_error)?;
            let item_count = element_children(list, "ItemRef").count();
            permit
                .grow(
                    item_count
                        .checked_mul(size_of::<DefineVlmItem>())
                        .ok_or_else(capacity_error)?,
                )
                .map_err(budget_error)?;
            let mut items = Vec::with_capacity(item_count);
            for item_ref in element_children(list, "ItemRef") {
                let item_oid = item_ref.attribute("ItemOID");
                // `KeySequence` on a value-list ItemRef admits the
                // item's `Name` as a supplemental virtual key of the
                // parent dataset — kept verbatim for the consumer.
                let key_sequence = item_ref.attribute("KeySequence");
                let where_clause_oid = def_children(item_ref, "WhereClauseRef", version)
                    .next()
                    .and_then(|node| node.attribute("WhereClauseOID"));
                let item = item_oid.and_then(|oid| item_defs.get(oid));
                let name = item.and_then(|item| item.attribute("Name"));
                let codelist_oid = item
                    .and_then(|item| element_children(*item, "CodeListRef").next())
                    .and_then(|node| node.attribute("CodeListOID"));
                permit
                    .grow(
                        item_oid
                            .map_or(0, str::len)
                            .checked_add(where_clause_oid.map_or(0, str::len))
                            .and_then(|bytes| bytes.checked_add(codelist_oid.map_or(0, str::len)))
                            .and_then(|bytes| bytes.checked_add(key_sequence.map_or(0, str::len)))
                            .and_then(|bytes| bytes.checked_add(name.map_or(0, str::len)))
                            .ok_or_else(capacity_error)?,
                    )
                    .map_err(budget_error)?;
                items.push(DefineVlmItem {
                    item_oid: item_oid.map(str::to_string),
                    item_exists: item.is_some(),
                    name: name.map(str::to_string),
                    key_sequence: key_sequence.map(str::to_string),
                    where_clause_oid: where_clause_oid.map(str::to_string),
                    codelist_oid: codelist_oid.map(str::to_string),
                });
            }
            if value_lists.insert(oid.to_string(), items).is_some() {
                return Err(DefineXmlError::new(format!(
                    "duplicate ValueListDef OID {oid:?}"
                )));
            }
        }
        let mut where_clauses: HashMap<String, Vec<DefineRangeCheck>> =
            HashMap::with_capacity(where_clause_count);
        for clause in def_children(mdv, "WhereClauseDef", version) {
            let oid = required_attr(clause, "OID")?;
            permit.grow(oid.len()).map_err(budget_error)?;
            let range_count = element_children(clause, "RangeCheck").count();
            permit
                .grow(
                    range_count
                        .checked_mul(size_of::<DefineRangeCheck>())
                        .ok_or_else(capacity_error)?,
                )
                .map_err(budget_error)?;
            let mut ranges = Vec::with_capacity(range_count);
            for range in element_children(clause, "RangeCheck") {
                // `def:ItemOID` is the namespaced attribute the ODM
                // extension declares; an unnamespaced `ItemOID` is
                // accepted as a fallback for documents that write it
                // plainly.
                let item_oid = range
                    .attribute((version.namespace(), "ItemOID"))
                    .or_else(|| range.attribute("ItemOID"));
                let column = item_oid
                    .and_then(|oid| item_defs.get(oid))
                    .and_then(|item| item.attribute("Name"));
                let comparator = range.attribute("Comparator");
                let check_values = || element_children(range, "CheckValue");
                let value_count = check_values().count();
                let value_bytes = check_values()
                    .try_fold(0usize, |acc, node| acc.checked_add(label_payload(node)))
                    .ok_or_else(capacity_error)?;
                permit
                    .grow(
                        item_oid
                            .map_or(0, str::len)
                            .checked_add(column.map_or(0, str::len))
                            .and_then(|bytes| bytes.checked_add(comparator.map_or(0, str::len)))
                            .and_then(|bytes| {
                                bytes.checked_add(value_count.checked_mul(size_of::<String>())?)
                            })
                            .and_then(|bytes| bytes.checked_add(value_bytes))
                            .ok_or_else(capacity_error)?,
                    )
                    .map_err(budget_error)?;
                let mut values = Vec::with_capacity(value_count);
                values.extend(check_values().map(concat_text));
                ranges.push(DefineRangeCheck {
                    item_oid: item_oid.map(str::to_string),
                    column: column.map(str::to_string),
                    comparator: comparator.map(str::to_string),
                    values,
                });
            }
            if where_clauses.insert(oid.to_string(), ranges).is_some() {
                return Err(DefineXmlError::new(format!(
                    "duplicate WhereClauseDef OID {oid:?}"
                )));
            }
        }

        // Per-string-column byte capacities — exact totals bounded by
        // the Utf8 offset width — then one reservation for all Arrow
        // buffers before any builder allocates.
        let mut ds_oid_bytes = 0usize;
        let mut ds_name_bytes = 0usize;
        let mut variable_rows = 0usize;
        let mut v_group_bytes = 0usize;
        let mut v_item_bytes = 0usize;
        let mut v_name_bytes = 0usize;
        let mut v_label_bytes = 0usize;
        let mut v_origin_bytes = 0usize;
        for dataset in &datasets {
            ds_oid_bytes = ds_oid_bytes
                .checked_add(dataset.oid.len())
                .ok_or_else(capacity_error)?;
            ds_name_bytes = ds_name_bytes
                .checked_add(dataset.name.len())
                .ok_or_else(capacity_error)?;
            for variable in &dataset.variables {
                variable_rows += 1;
                v_group_bytes = v_group_bytes
                    .checked_add(dataset.oid.len())
                    .ok_or_else(capacity_error)?;
                v_item_bytes = v_item_bytes
                    .checked_add(variable.oid.len())
                    .ok_or_else(capacity_error)?;
                v_name_bytes = v_name_bytes
                    .checked_add(variable.name.len())
                    .ok_or_else(capacity_error)?;
                v_label_bytes = v_label_bytes
                    .checked_add(variable.label.as_deref().map_or(0, str::len))
                    .ok_or_else(capacity_error)?;
                v_origin_bytes = v_origin_bytes
                    .checked_add(variable.origin_type.as_deref().map_or(0, str::len))
                    .ok_or_else(capacity_error)?;
            }
        }
        let dataset_rows = datasets.len();
        for bytes in [
            ds_oid_bytes,
            ds_name_bytes,
            v_group_bytes,
            v_item_bytes,
            v_name_bytes,
            v_label_bytes,
            v_origin_bytes,
        ] {
            if bytes > i32::MAX as usize {
                return Err(capacity_error());
            }
        }
        // Values plus the i32 offset buffer and a validity map.
        let utf8_bytes = |rows: usize, payload: usize| -> Option<usize> {
            rows.checked_add(1)
                .and_then(|slots| slots.checked_mul(size_of::<i32>()))
                .and_then(|offsets| payload.checked_add(offsets))
                .and_then(|bytes| bytes.checked_add(rows))
        };
        // The Boolean column's values and validity bitmaps plus the
        // two schemas.
        let mut buffer_bytes = variable_rows
            .checked_mul(2)
            .and_then(|bytes| bytes.checked_add(2 * STRUCT_ENTRY_BYTES))
            .ok_or_else(capacity_error)?;
        for (rows, payload) in [
            (dataset_rows, ds_oid_bytes),
            (dataset_rows, ds_name_bytes),
            (variable_rows, v_group_bytes),
            (variable_rows, v_item_bytes),
            (variable_rows, v_name_bytes),
            (variable_rows, v_label_bytes),
            (variable_rows, v_origin_bytes),
        ] {
            buffer_bytes = buffer_bytes
                .checked_add(utf8_bytes(rows, payload).ok_or_else(capacity_error)?)
                .ok_or_else(capacity_error)?;
        }
        permit.grow(buffer_bytes).map_err(budget_error)?;

        // One shared reservation covers the owned structures and the
        // projected buffers; every projected buffer pins it, so
        // clones and slices keep the bytes reserved even after the
        // metadata drops.
        let permit = Arc::new(permit);

        let dataset_table = build_dataset_table(&datasets, ds_oid_bytes, ds_name_bytes, &permit)?;
        let variable_table = build_variable_table(
            &datasets,
            variable_rows,
            v_group_bytes,
            v_item_bytes,
            v_name_bytes,
            v_label_bytes,
            v_origin_bytes,
            &permit,
        )?;

        Ok(Self {
            version,
            study_oid: study_oid_value.to_string(),
            metadata_version_oid: mdv_oid.to_string(),
            external_versions,
            codelists,
            codelist_by_oid,
            value_lists,
            where_clauses,
            datasets,
            group_by_oid,
            group_by_name,
            standards,
            standard_by_oid,
            dataset_table,
            variable_table,
            _reservation: permit,
        })
    }

    /// Define-XML format version.
    pub fn version(&self) -> DefineVersion {
        self.version
    }

    /// The distribution version the selected `MetaDataVersion`
    /// declares for `dictionary_type` via a
    /// `CodeList/ExternalCodeList` element — `None` when the
    /// dictionary is not declared or its `Version` attribute is
    /// absent or empty.
    pub fn external_dictionary_version(
        &self,
        dictionary_type: ExternalDictionaryType,
    ) -> Option<&str> {
        self.external_versions
            .get(&dictionary_type)
            .and_then(Option::as_deref)
            .filter(|version| !version.is_empty())
    }

    /// Selected `Study.OID`.
    pub fn study_oid(&self) -> &str {
        &self.study_oid
    }

    /// Selected `MetaDataVersion.OID`.
    pub fn metadata_version_oid(&self) -> &str {
        &self.metadata_version_oid
    }

    /// Dataset definitions in document order.
    pub fn datasets(&self) -> &[DefineDataset] {
        &self.datasets
    }

    /// `CodeList` declarations in document order.
    pub fn codelists(&self) -> &[DefineCodelist] {
        &self.codelists
    }

    /// The `CodeList` with `OID` exactly `oid`, if declared.
    pub fn codelist(&self, oid: &str) -> Option<&DefineCodelist> {
        self.codelist_by_oid
            .get(oid)
            .map(|index| &self.codelists[*index])
    }

    /// `def:Standard` declarations in document order. Define-XML 2.0
    /// documents normally have none.
    pub fn standards(&self) -> &[DefineStandard] {
        &self.standards
    }

    /// The `def:Standard` with `OID` exactly `oid`, if declared.
    pub fn standard(&self, oid: &str) -> Option<&DefineStandard> {
        self.standard_by_oid
            .get(oid)
            .map(|index| &self.standards[*index])
    }

    /// The `def:ValueListDef` with `OID` exactly `oid` — its
    /// `ItemRef` rows in declaration order — if declared.
    pub(crate) fn value_list(&self, oid: &str) -> Option<&[DefineVlmItem]> {
        self.value_lists.get(oid).map(Vec::as_slice)
    }

    /// The `def:WhereClauseDef` with `OID` exactly `oid` — its
    /// `RangeCheck` rows in declaration order — if declared.
    pub(crate) fn where_clause(&self, oid: &str) -> Option<&[DefineRangeCheck]> {
        self.where_clauses.get(oid).map(Vec::as_slice)
    }

    /// The cached dataset projection: one row per `ItemGroupDef` in
    /// document order — `item_group_oid` (non-null `Utf8`) and
    /// `define_dataset_name` (non-null `Utf8`).
    pub fn dataset_table(&self) -> &RecordBatch {
        &self.dataset_table
    }

    /// The cached variable projection: one row per referenced
    /// `ItemDef` in each `ItemGroupDef`'s document order followed by
    /// its direct `ItemRef` order — `item_group_oid` and `item_oid`
    /// (non-null `Utf8`), `define_variable_name` (non-null `Utf8`),
    /// `define_variable_label` and `define_variable_origin_type`
    /// (nullable `Utf8`), and `define_variable_is_collected`
    /// (nullable `Boolean`).
    pub fn variable_table(&self) -> &RecordBatch {
        &self.variable_table
    }

    /// Resolves a submission dataset. An explicit ItemGroup OID wins;
    /// otherwise `ItemGroupDef.Name` is compared ASCII
    /// case-insensitively and several same-named datasets are
    /// [`DatasetResolution::Ambiguous`].
    pub fn resolve_dataset<'a>(
        &'a self,
        name: &str,
        item_group_oid: Option<&str>,
    ) -> DatasetResolution<'a> {
        if let Some(oid) = item_group_oid {
            return self
                .group_by_oid
                .get(oid)
                .map_or(DatasetResolution::Missing, |index| {
                    DatasetResolution::Unique(&self.datasets[*index])
                });
        }
        match self.group_by_name.get(&name.to_ascii_uppercase()) {
            Some(Some(index)) => DatasetResolution::Unique(&self.datasets[*index]),
            Some(None) => DatasetResolution::Ambiguous,
            None => DatasetResolution::Missing,
        }
    }
}

impl std::fmt::Debug for DefineMetadata {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DefineMetadata")
            .field("version", &self.version)
            .field("study_oid", &self.study_oid)
            .field("metadata_version_oid", &self.metadata_version_oid)
            .field("codelists", &self.codelists)
            .field("datasets", &self.datasets)
            .finish_non_exhaustive()
    }
}

fn element_children<'a>(
    node: Node<'a, 'a>,
    name: &'static str,
) -> impl Iterator<Item = Node<'a, 'a>> {
    node.children().filter(move |child| {
        child.is_element()
            && child.tag_name().name() == name
            && child.tag_name().namespace() == Some(ODM_NS)
    })
}

/// Element children named `name` in the document's Define-XML
/// namespace (`def:`) — `ValueListRef`, `ValueListDef`,
/// `WhereClauseRef`, `WhereClauseDef`, `Origin`, `HasNoData`.
fn def_children<'a>(
    node: Node<'a, 'a>,
    name: &'static str,
    version: DefineVersion,
) -> impl Iterator<Item = Node<'a, 'a>> {
    node.children().filter(move |child| {
        child.is_element()
            && child.tag_name().name() == name
            && child.tag_name().namespace() == Some(version.namespace())
    })
}

/// The `CodeListItem`/`EnumeratedItem` term children of a
/// `CodeList`, in document order — the two recognized ODM names.
fn codelist_items<'a>(codelist: Node<'a, 'a>) -> impl Iterator<Item = Node<'a, 'a>> {
    codelist.children().filter(|child| {
        child.is_element()
            && matches!(child.tag_name().name(), "CodeListItem" | "EnumeratedItem")
            && child.tag_name().namespace() == Some(ODM_NS)
    })
}

/// The NCI C-code of a `CodeList` or a term — the first ODM `Alias`
/// child whose `Context` is exactly `nci:ExtCodeID`; aliases with
/// any other context, and later same-context aliases, are ignored.
fn ext_code_id<'a>(node: Node<'a, 'a>) -> Option<&'a str> {
    element_children(node, "Alias")
        .find(|alias| alias.attribute("Context") == Some("nci:ExtCodeID"))
        .and_then(|alias| alias.attribute("Name"))
}

/// A required attribute — absent or empty text both read as missing.
fn required_attr<'a>(node: Node<'a, 'a>, name: &str) -> Result<&'a str, DefineXmlError> {
    match node.attribute(name) {
        Some(text) if !text.is_empty() => Ok(text),
        _ => Err(DefineXmlError::new(format!(
            "{} is missing required attribute {name}",
            node.tag_name().name()
        ))),
    }
}

/// The first `Description/TranslatedText` element — presence decides
/// `Some`/`None`, not the text content.
fn label_node<'a>(item: Node<'a, 'a>) -> Option<Node<'a, 'a>> {
    element_children(item, "Description")
        .next()
        .and_then(|description| element_children(description, "TranslatedText").next())
}

/// Total bytes of a `TranslatedText` element's immediate text nodes.
fn label_payload(node: Node<'_, '_>) -> usize {
    node.children()
        .filter(|child| child.is_text())
        .map(|child| child.text().map_or(0, str::len))
        .sum()
}

/// A `TranslatedText` element's immediate text nodes concatenated —
/// text split by comments or CDATA sections joins in document order.
fn concat_text(node: Node<'_, '_>) -> String {
    node.children()
        .filter(|child| child.is_text())
        .filter_map(|child| child.text())
        .collect()
}

/// The first `Origin` element in the document's Define-XML
/// namespace. A first `Origin` without `Type` yields `None` — later
/// `Origin` elements are never consulted.
fn origin_node<'a>(item: Node<'a, 'a>, version: DefineVersion) -> Option<Node<'a, 'a>> {
    item.children().find(|child| {
        child.is_element()
            && child.tag_name().name() == "Origin"
            && child.tag_name().namespace() == Some(version.namespace())
    })
}

fn detect_version(root: Node<'_, '_>) -> Result<DefineVersion, DefineXmlError> {
    let mut found = None;
    for node in root.descendants() {
        if let Some(namespace) = node.tag_name().namespace() {
            let version = match namespace {
                DEF_20_NS => Some(DefineVersion::V2_0),
                DEF_21_NS => Some(DefineVersion::V2_1),
                _ => None,
            };
            if let Some(version) = version {
                if let Some(existing) = found {
                    if existing != version {
                        return Err(DefineXmlError::new(
                            "mixed Define-XML 2.0 and 2.1 namespaces",
                        ));
                    }
                } else {
                    found = Some(version);
                }
            }
        }
        for attribute in node.attributes() {
            if let Some(namespace) = attribute.namespace() {
                let version = match namespace {
                    DEF_20_NS => Some(DefineVersion::V2_0),
                    DEF_21_NS => Some(DefineVersion::V2_1),
                    _ => None,
                };
                if let Some(version) = version {
                    if let Some(existing) = found {
                        if existing != version {
                            return Err(DefineXmlError::new(
                                "mixed Define-XML 2.0 and 2.1 namespaces",
                            ));
                        }
                    } else {
                        found = Some(version);
                    }
                }
            }
        }
    }
    found.ok_or_else(|| DefineXmlError::new("no Define-XML 2.0 or 2.1 namespace is present"))
}

/// The namespaced `def:DefineVersion` attribute is required and its
/// text must be the namespace's `2.x` version with an optional
/// nonempty numeric patch: `2.1` and `2.1.0` are accepted while
/// `2.1.bad`, `2.1.`, and `2.1.0.1` are not.
fn check_declared_version(mdv: Node<'_, '_>, version: DefineVersion) -> Result<(), DefineXmlError> {
    let Some(attribute) = mdv.attributes().find(|attribute| {
        attribute.name() == "DefineVersion" && attribute.namespace() == Some(version.namespace())
    }) else {
        return Err(DefineXmlError::new(
            "MetaDataVersion is missing the namespaced DefineVersion attribute",
        ));
    };
    let text = attribute.value();
    let (major, minor) = version
        .declaration()
        .split_once('.')
        .expect("the declaration is a major.minor pair");
    let mut parts = text.split('.');
    let valid = parts.next() == Some(major)
        && parts.next() == Some(minor)
        && parts
            .next()
            .is_none_or(|patch| !patch.is_empty() && patch.bytes().all(|b| b.is_ascii_digit()))
        && parts.next().is_none();
    if !valid {
        return Err(DefineXmlError::new(format!(
            "def:DefineVersion {text:?} does not match the Define-XML namespace"
        )));
    }
    Ok(())
}

fn dataset_table_schema() -> Arc<Schema> {
    Arc::new(Schema::new(vec![
        Field::new("item_group_oid", DataType::Utf8, false),
        Field::new("define_dataset_name", DataType::Utf8, false),
    ]))
}

fn variable_table_schema() -> Arc<Schema> {
    Arc::new(Schema::new(vec![
        Field::new("item_group_oid", DataType::Utf8, false),
        Field::new("item_oid", DataType::Utf8, false),
        Field::new("define_variable_name", DataType::Utf8, false),
        Field::new("define_variable_label", DataType::Utf8, true),
        Field::new("define_variable_origin_type", DataType::Utf8, true),
        Field::new("define_variable_is_collected", DataType::Boolean, true),
    ]))
}

/// Re-wraps a `BooleanBuffer`'s allocation so clones and slices keep
/// `permit` — and the reserved bytes it accounts — alive.
fn pin_bits(bits: BooleanBuffer, permit: &Arc<ResultPermit>) -> BooleanBuffer {
    let (offset, len) = (bits.offset(), bits.len());
    BooleanBuffer::new(permit_owned_buffer(bits.into_inner(), permit), offset, len)
}

/// Re-wraps a `StringArray`'s offset, payload, and validity buffers
/// so every buffer keeps `permit` alive; empty buffers pass through.
fn pin_string(array: StringArray, permit: &Arc<ResultPermit>) -> StringArray {
    let (offsets, data, nulls) = array.into_parts();
    let scalar_len = offsets.len();
    let offsets = OffsetBuffer::new(ScalarBuffer::new(
        permit_owned_buffer(offsets.into_inner().into_inner(), permit),
        0,
        scalar_len,
    ));
    StringArray::new(
        offsets,
        permit_owned_buffer(data, permit),
        nulls.map(|null| NullBuffer::new(pin_bits(null.into_inner(), permit))),
    )
}

/// Re-wraps a `BooleanArray`'s value and validity bitmaps so every
/// buffer keeps `permit` alive; empty buffers pass through.
fn pin_boolean(array: BooleanArray, permit: &Arc<ResultPermit>) -> BooleanArray {
    let (values, nulls) = array.into_parts();
    BooleanArray::new(
        pin_bits(values, permit),
        nulls.map(|null| NullBuffer::new(pin_bits(null.into_inner(), permit))),
    )
}

fn build_dataset_table(
    datasets: &[DefineDataset],
    oid_bytes: usize,
    name_bytes: usize,
    permit: &Arc<ResultPermit>,
) -> Result<RecordBatch, DefineXmlError> {
    let mut oids = StringBuilder::with_capacity(datasets.len(), oid_bytes);
    let mut names = StringBuilder::with_capacity(datasets.len(), name_bytes);
    for dataset in datasets {
        oids.append_value(&dataset.oid);
        names.append_value(&dataset.name);
    }
    RecordBatch::try_new(
        dataset_table_schema(),
        vec![
            Arc::new(pin_string(oids.finish(), permit)) as ArrayRef,
            Arc::new(pin_string(names.finish(), permit)) as ArrayRef,
        ],
    )
    .map_err(|error| DefineXmlError::new(format!("dataset projection error: {error}")))
}

fn build_variable_table(
    datasets: &[DefineDataset],
    rows: usize,
    group_bytes: usize,
    item_bytes: usize,
    name_bytes: usize,
    label_bytes: usize,
    origin_bytes: usize,
    permit: &Arc<ResultPermit>,
) -> Result<RecordBatch, DefineXmlError> {
    let mut groups = StringBuilder::with_capacity(rows, group_bytes);
    let mut items = StringBuilder::with_capacity(rows, item_bytes);
    let mut names = StringBuilder::with_capacity(rows, name_bytes);
    let mut labels = StringBuilder::with_capacity(rows, label_bytes);
    let mut origins = StringBuilder::with_capacity(rows, origin_bytes);
    let mut collected = BooleanBuilder::with_capacity(rows);
    for dataset in datasets {
        for variable in &dataset.variables {
            groups.append_value(&dataset.oid);
            items.append_value(&variable.oid);
            names.append_value(&variable.name);
            labels.append_option(variable.label.as_deref());
            origins.append_option(variable.origin_type.as_deref());
            collected.append_option(variable.is_collected);
        }
    }
    RecordBatch::try_new(
        variable_table_schema(),
        vec![
            Arc::new(pin_string(groups.finish(), permit)) as ArrayRef,
            Arc::new(pin_string(items.finish(), permit)) as ArrayRef,
            Arc::new(pin_string(names.finish(), permit)) as ArrayRef,
            Arc::new(pin_string(labels.finish(), permit)) as ArrayRef,
            Arc::new(pin_string(origins.finish(), permit)) as ArrayRef,
            Arc::new(pin_boolean(collected.finish(), permit)) as ArrayRef,
        ],
    )
    .map_err(|error| DefineXmlError::new(format!("variable projection error: {error}")))
}

fn capacity_error() -> DefineXmlError {
    DefineXmlError::new("Define-XML metadata exceeds the supported capacity bound")
}

fn budget_error(error: impl fmt::Display) -> DefineXmlError {
    DefineXmlError::new(error.to_string())
}

/// Rule-evaluation reference inputs: caller-supplied metadata a rule
/// may consult — the parsed Define-XML document a `Variable Metadata
/// Check against Define XML` joins against and the CDISC Library
/// metadata a `Variable Metadata Check against Library Metadata`
/// resolves variable attributes through. One value is built once
/// and shared by reference across evaluations; it carries no
/// evaluation state of its own.
#[derive(Debug, Default, Clone)]
pub struct ReferenceData {
    define: Option<Arc<DefineMetadata>>,
    library: Option<Arc<LibraryMetadata>>,
    additional_libraries: Vec<Arc<LibraryMetadata>>,
    stf: Option<Arc<StfMetadata>>,
    dictionaries: HashMap<ExternalDictionaryType, Arc<ExternalDictionary>>,
    ct_packages: Vec<Arc<CtMetadata>>,
    ct_catalog: Option<Arc<[CtPackageId]>>,
    selected_ct_packages: Option<Arc<[CtPackageId]>>,
    tables: HashMap<String, Arc<[RecordBatch]>>,
    scope_context: ScopeContext,
}

impl ReferenceData {
    /// An empty reference set.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a caller-supplied Arrow table under a lowercase identifier
    /// for table-reading rule operations. Use an empty batch with the
    /// desired schema to register a table with zero rows.
    ///
    /// # Errors
    ///
    /// Rejects invalid or repeated names and malformed batch sequences.
    pub fn with_table(
        mut self,
        name: impl Into<String>,
        batches: impl Into<Arc<[RecordBatch]>>,
    ) -> Result<Self, EvaluationError> {
        let name = name.into();
        if !crate::reference::is_reference_table_name(&name) {
            return Err(EvaluationError::InvalidDefinition {
                reason: format!("reference table name {name:?} must be a lowercase identifier"),
            });
        }
        match self.tables.entry(name) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                let batches = batches.into();
                crate::check::engine::validate_table(&batches)?;
                entry.insert(batches);
                Ok(self)
            }
            std::collections::hash_map::Entry::Occupied(entry) => {
                Err(EvaluationError::InvalidDefinition {
                    reason: format!("reference table {:?} is supplied twice", entry.key()),
                })
            }
        }
    }

    pub(crate) fn table(&self, name: &str) -> Result<&[RecordBatch], EvaluationError> {
        self.tables
            .get(name)
            .map(AsRef::as_ref)
            .ok_or_else(|| EvaluationError::MissingReference {
                reason: format!("reference table {name:?} was not provided"),
            })
    }

    /// Supplies the parsed Define-XML document.
    pub fn with_define(mut self, define: impl Into<Arc<DefineMetadata>>) -> Self {
        self.define = Some(define.into());
        self
    }

    /// Supplies the loaded CDISC Library metadata used when Define-XML
    /// is absent or a table declares no per-table IG.
    pub fn with_library(mut self, library: impl Into<Arc<LibraryMetadata>>) -> Self {
        self.library = Some(library.into());
        self
    }

    /// Registers one additional CDISC Library IG for Define-XML 2.1
    /// per-table `def:StandardOID` resolution. The normalized
    /// `(product, version)` key must be distinct from the default
    /// library and every additional library.
    ///
    /// # Errors
    ///
    /// [`EvaluationError::InvalidDefinition`] when the normalized key
    /// duplicates a registered library.
    pub fn with_additional_library(
        mut self,
        library: impl Into<Arc<LibraryMetadata>>,
    ) -> Result<Self, EvaluationError> {
        let library = library.into();
        let key = (
            library.ig().product().to_string(),
            library.ig().version().to_string(),
        );
        let duplicate = self
            .library
            .iter()
            .chain(self.additional_libraries.iter())
            .any(|registered| {
                registered.ig().product() == key.0 && registered.ig().version() == key.1
            });
        if duplicate {
            return Err(EvaluationError::InvalidDefinition {
                reason: format!(
                    "library metadata for product {:?} version {:?} is supplied twice",
                    key.0, key.1
                ),
            });
        }
        self.additional_libraries.push(library);
        Ok(self)
    }

    /// Supplies the parsed STF document (`stf.xml`) an
    /// `STF Metadata Check` rule references.
    pub fn with_stf(mut self, stf: impl Into<Arc<StfMetadata>>) -> Self {
        self.stf = Some(stf.into());
        self
    }

    /// Supplies one loaded CT package body. Registering the same
    /// package id twice is an `InvalidDefinition` error.
    pub fn with_ct_package(
        mut self,
        package: impl Into<Arc<CtMetadata>>,
    ) -> Result<Self, EvaluationError> {
        let package = package.into();
        if self
            .ct_packages
            .iter()
            .any(|item| item.package() == package.package())
        {
            return Err(EvaluationError::InvalidDefinition {
                reason: format!("CT package {:?} is supplied twice", package.package_id()),
            });
        }
        self.ct_packages.push(package);
        Ok(self)
    }

    /// Declares the CT package id catalog `valid_codelist_dates`
    /// reads — separate explicit data, never inferred from loaded
    /// bodies. `Some(empty)` stays distinct from `None`.
    pub fn with_ct_catalog(mut self, package_ids: Vec<CtPackageId>) -> Self {
        self.ct_catalog = Some(package_ids.into());
        self
    }

    /// Declares the CT package ids the rule evaluation selects —
    /// the runtime's version pick, overriding a rule's declared
    /// `ct_packages`/`version`.
    pub fn with_selected_ct_packages(mut self, package_ids: Vec<CtPackageId>) -> Self {
        self.selected_ct_packages = Some(package_ids.into());
        self
    }

    /// The loaded CT package bodies, in supplied order.
    pub fn ct_packages(&self) -> &[Arc<CtMetadata>] {
        &self.ct_packages
    }

    /// The declared package id catalog, when supplied.
    pub fn ct_catalog(&self) -> Option<&[CtPackageId]> {
        self.ct_catalog.as_deref()
    }

    /// The declared selected package ids, when supplied.
    pub fn selected_ct_packages(&self) -> Option<&[CtPackageId]> {
        self.selected_ct_packages.as_deref()
    }

    /// Supplies one loaded external dictionary. Registering the same
    /// dictionary family twice is an `InvalidDefinition` error.
    pub fn with_external_dictionary(
        mut self,
        dictionary: impl Into<Arc<ExternalDictionary>>,
    ) -> Result<Self, EvaluationError> {
        let dictionary = dictionary.into();
        match self.dictionaries.entry(dictionary.dictionary_type()) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(dictionary);
            }
            std::collections::hash_map::Entry::Occupied(entry) => {
                return Err(EvaluationError::InvalidDefinition {
                    reason: format!(
                        "the {} external dictionary is supplied twice",
                        entry.key().as_str()
                    ),
                });
            }
        }
        Ok(self)
    }

    /// Supplies the evaluation's [`ScopeContext`] — a TIG declaration
    /// for rules carrying `Scope.Use Case`. The default context is
    /// non-TIG: `Use Case` selectors never constrain applicability.
    pub fn with_scope_context(mut self, scope_context: ScopeContext) -> Self {
        self.scope_context = scope_context;
        self
    }

    /// The parsed Define-XML document, when supplied.
    pub fn define(&self) -> Option<&DefineMetadata> {
        self.define.as_deref()
    }

    /// The default loaded CDISC Library metadata, when supplied.
    pub fn library(&self) -> Option<&LibraryMetadata> {
        self.library.as_deref()
    }

    /// Additional registered Library IGs, in registration order.
    pub fn additional_libraries(&self) -> &[Arc<LibraryMetadata>] {
        &self.additional_libraries
    }

    /// Resolves a normalized `(product, version)` against the default
    /// and additional libraries. Define standard names use the
    /// registered-library normalization — ASCII case, numeric version
    /// separators, and the upstream `STDTMIG` typo included.
    pub fn library_for_standard(&self, product: &str, version: &str) -> Option<&LibraryMetadata> {
        let (product, version) = standard_key(product, version)?;
        self.library
            .iter()
            .chain(self.additional_libraries.iter())
            .map(Arc::as_ref)
            .find(|library| library.ig().product() == product && library.ig().version() == version)
    }

    /// The parsed STF document, when supplied.
    pub fn stf(&self) -> Option<&StfMetadata> {
        self.stf.as_deref()
    }

    /// The declared scope context — non-TIG unless
    /// [`Self::with_scope_context`] supplied one.
    pub fn scope_context(&self) -> ScopeContext {
        self.scope_context
    }

    /// The loaded external dictionary for `dictionary_type`, when supplied.
    pub fn external_dictionary(
        &self,
        dictionary_type: ExternalDictionaryType,
    ) -> Option<&ExternalDictionary> {
        self.dictionaries.get(&dictionary_type).map(Arc::as_ref)
    }

    /// The shared ownership of the loaded external dictionary for
    /// `dictionary_type` — row-aligned evaluation recipes clone this
    /// instead of borrowing the references for their whole lifetime.
    pub(crate) fn external_dictionary_shared(
        &self,
        dictionary_type: ExternalDictionaryType,
    ) -> Option<Arc<ExternalDictionary>> {
        self.dictionaries.get(&dictionary_type).map(Arc::clone)
    }
}
