//! CDISC Library IG/model and CT package loading.
//!
//! `LibraryMetadata` normalizes one implementation-guide document and
//! an optional related model document into ordered class, domain, and
//! variable records with name indexes; `CtMetadata` normalizes one CT
//! package's codelists and terms the same way. Callers pass the JSON
//! bodies they fetched — the module performs no I/O, caching, or
//! version selection of its own. The normalized structures hold a
//! working reservation until dropped; the byte accounting is an
//! engine-managed estimate, not an allocator peak guarantee.

use crate::core::budget::{Budget, WorkingPermit};
use crate::core::error::{CapacityResource, EvaluationError};
use chrono::NaiveDate;
use std::mem::size_of;

/// Raw deserialization shapes mirroring the service JSON. Unknown
/// properties are ignored; a present-but-wrong-type or duplicated
/// known property is a serde error the caller maps to
/// `InvalidDefinition`.
mod raw {
    use serde::Deserialize;

    /// An `ordinal` in service JSON — a numeric text like `"2"` or a
    /// bare non-negative integer.
    #[derive(Debug, Deserialize, Eq, PartialEq)]
    #[serde(untagged)]
    pub(super) enum Ordinal {
        /// Numeric text.
        Text(String),
        /// A bare JSON integer.
        Integer(u32),
    }

    #[derive(Debug, Deserialize, Eq, PartialEq)]
    pub(super) struct Href {
        pub href: String,
    }

    #[derive(Debug, Deserialize, Eq, PartialEq)]
    pub(super) struct ParentClass {
        pub title: String,
    }

    /// `_links` at any level — only the components this module reads;
    /// every field is optional.
    #[derive(Debug, Deserialize, Eq, PartialEq)]
    pub(super) struct Links {
        #[serde(rename = "self", default)]
        pub self_link: Option<Href>,
        #[serde(default)]
        pub model: Option<Href>,
        #[serde(rename = "parentClass", default)]
        pub parent_class: Option<ParentClass>,
        #[serde(default)]
        pub codelist: Option<Vec<Href>>,
    }

    #[derive(Debug, Deserialize, Eq, PartialEq)]
    pub(super) struct Variable {
        pub name: String,
        pub ordinal: Ordinal,
        #[serde(default)]
        pub label: Option<String>,
        #[serde(rename = "simpleDatatype", default)]
        pub simple_datatype: Option<String>,
        #[serde(default)]
        pub role: Option<String>,
        #[serde(default)]
        pub core: Option<String>,
        #[serde(rename = "_links", default)]
        pub links: Option<Links>,
    }

    #[derive(Debug, Deserialize, Eq, PartialEq)]
    pub(super) struct Dataset {
        pub name: String,
        pub ordinal: Ordinal,
        #[serde(default)]
        pub label: Option<String>,
        #[serde(rename = "datasetVariables", default)]
        pub dataset_variables: Vec<Variable>,
        #[serde(rename = "_links", default)]
        pub links: Option<Links>,
    }

    #[derive(Debug, Deserialize)]
    pub(super) struct Class {
        pub name: String,
        pub ordinal: Ordinal,
        #[serde(default)]
        pub label: Option<String>,
        #[serde(default)]
        pub datasets: Vec<Dataset>,
        #[serde(rename = "classVariables", default)]
        pub class_variables: Vec<Variable>,
    }

    /// One IG or model document — `classes` is required (possibly
    /// empty); top-level `datasets` carries the flattened model form.
    #[derive(Debug, Deserialize)]
    pub(super) struct Standard {
        pub version: String,
        #[serde(default, alias = "standardType")]
        pub standard_type: Option<String>,
        #[serde(rename = "_links", default)]
        pub links: Option<Links>,
        pub classes: Vec<Class>,
        #[serde(default)]
        pub datasets: Vec<Dataset>,
    }

    #[derive(Debug, Deserialize)]
    pub(super) struct Term {
        #[serde(rename = "conceptId")]
        pub concept_id: String,
        #[serde(rename = "submissionValue")]
        pub submission_value: String,
        #[serde(default)]
        pub synonyms: Vec<String>,
    }

    #[derive(Debug, Deserialize)]
    pub(super) struct Codelist {
        #[serde(rename = "conceptId")]
        pub concept_id: String,
        #[serde(rename = "submissionValue")]
        pub submission_value: String,
        #[serde(default)]
        pub name: Option<String>,
        #[serde(default)]
        pub extensible: Option<String>,
        #[serde(default)]
        pub synonyms: Vec<String>,
        #[serde(default)]
        pub terms: Vec<Term>,
    }

    /// One CT package document — `codelists` is required.
    #[derive(Debug, Deserialize)]
    pub(super) struct CtPackage {
        #[serde(default)]
        pub version: Option<String>,
        #[serde(rename = "_links", default)]
        pub links: Option<Links>,
        pub codelists: Vec<Codelist>,
    }
}

fn invalid(path: &str, message: impl std::fmt::Display) -> EvaluationError {
    EvaluationError::InvalidDefinition {
        reason: format!("{path}: {message}"),
    }
}

/// A capacity failure where no byte counts apply — allocator-side
/// refusals and checked-arithmetic overflows report the saturated
/// sentinel like the operations module does.
fn capacity() -> EvaluationError {
    EvaluationError::CapacityExceeded {
        resource: CapacityResource::WorkingSet,
        needed: usize::MAX,
        limit: usize::MAX,
    }
}

pub(crate) fn checked_mul(a: usize, b: usize) -> Result<usize, EvaluationError> {
    a.checked_mul(b).ok_or_else(capacity)
}

pub(crate) fn checked_add(a: usize, b: usize) -> Result<usize, EvaluationError> {
    a.checked_add(b).ok_or_else(capacity)
}

/// Conservative serde parse overhead per JSON object, covering the
/// nested raw record shapes together.
const RAW_RECORD_OVERHEAD: usize = size_of::<raw::Standard>()
    + size_of::<raw::Class>()
    + size_of::<raw::Dataset>()
    + size_of::<raw::Variable>()
    + size_of::<raw::Links>()
    + size_of::<raw::CtPackage>()
    + size_of::<raw::Codelist>()
    + size_of::<raw::Term>();

/// The transient reservation covering the typed JSON parse — input
/// bytes doubled for serde's own buffers, a record estimate per
/// object, and a `String` header per quoted fragment.
fn scratch_bytes(json: &str) -> Result<usize, EvaluationError> {
    let bytes = json.as_bytes();
    let objects = bytes.iter().filter(|b| **b == b'{').count();
    let quoted = bytes.iter().filter(|b| **b == b'"').count();
    checked_add(
        checked_add(
            checked_mul(json.len(), 2)?,
            checked_mul(checked_mul(objects, 2)?, RAW_RECORD_OVERHEAD)?,
        )?,
        checked_mul(quoted, size_of::<String>())?,
    )
}

/// Charges `permit` for `n` slots of a `Vec<T>`.
fn reserve_slots<T>(permit: &mut WorkingPermit, n: usize) -> Result<(), EvaluationError> {
    permit.grow(checked_mul(n, size_of::<T>())?)
}

/// Charges `permit` for retained text payloads.
fn reserve_texts(permit: &mut WorkingPermit, bytes: usize) -> Result<(), EvaluationError> {
    permit.grow(bytes)
}

/// Sorts `items` by `ordinal` (stable — ties keep declaration
/// order) under a scratch reservation released when the sort's
/// merge buffer drops.
fn order_by_ordinal<T>(
    items: &mut [T],
    ordinal: impl FnMut(&T) -> u32,
    budget: &Budget,
) -> Result<(), EvaluationError> {
    let _scratch = budget.reserve_working(checked_mul(items.len(), size_of::<T>())?)?;
    items.sort_by_key(ordinal);
    Ok(())
}

/// Charges `permit` for taking ownership of a `Vec<String>` — its
/// slots plus each text payload — so the moved allocation stays
/// exactly what was reserved.
fn reserve_owned_strings(
    permit: &mut WorkingPermit,
    items: &Vec<String>,
) -> Result<(), EvaluationError> {
    reserve_slots::<String>(permit, items.capacity())?;
    for text in items {
        reserve_texts(permit, text.capacity())?;
    }
    Ok(())
}

/// Sum of `Option<String>` payload capacities — the moved allocation
/// stays exactly what was reserved.
fn option_capacity(value: &Option<String>) -> usize {
    value.as_ref().map_or(0, |text| text.capacity())
}

/// A required name/identifier is present and carries non-whitespace
/// content; the text itself is kept verbatim.
fn require_nonblank(text: &str, path: &str, key: &str) -> Result<(), EvaluationError> {
    if text.trim().is_empty() {
        return Err(invalid(path, format!("{key} must be a non-blank string")));
    }
    Ok(())
}

/// Positions of an `ordered` list sorted by a borrowed key — binary
/// search answers membership without copying keys into the index.
#[derive(Debug)]
struct NameIndex {
    positions: Vec<usize>,
}

impl NameIndex {
    fn build<T>(
        items: &[T],
        key: fn(&T) -> &str,
        path: &str,
        what: &str,
        permit: &mut WorkingPermit,
    ) -> Result<Self, EvaluationError> {
        reserve_slots::<usize>(permit, items.len())?;
        let mut positions: Vec<usize> = (0..items.len()).collect();
        positions.sort_unstable_by(|&a, &b| key(&items[a]).cmp(key(&items[b])));
        for pair in positions.windows(2) {
            if key(&items[pair[0]]) == key(&items[pair[1]]) {
                return Err(invalid(
                    path,
                    format!("duplicate {what} {:?}", key(&items[pair[0]])),
                ));
            }
        }
        Ok(Self { positions })
    }

    fn find<'a, T>(&self, items: &'a [T], key: fn(&T) -> &str, name: &str) -> Option<&'a T> {
        self.positions
            .binary_search_by(|&position| key(&items[position]).cmp(name))
            .ok()
            .map(|index| &items[self.positions[index]])
    }
}

/// The canonical class name — ASCII-uppercased with the service's
/// `Special-Purpose`/`Special-Purpose Datasets` spellings folded to
/// `SPECIAL PURPOSE`.
fn canonical_class_name(name: &str) -> String {
    match name.to_ascii_uppercase().as_str() {
        "SPECIAL-PURPOSE" | "SPECIAL-PURPOSE DATASETS" => "SPECIAL PURPOSE".to_string(),
        other => other.to_string(),
    }
}

/// Normalized dotted numeric version — `3-4` and `3.4` both read
/// `3.4`; each segment is digits-only with leading zeros dropped.
fn normalize_version(text: &str, path: &str) -> Result<String, EvaluationError> {
    let mut normalized = String::with_capacity(text.len());
    for (index, segment) in text.split(['.', '-']).enumerate() {
        if segment.is_empty() || !segment.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid(
                path,
                format!("version {text:?} is not a numeric version"),
            ));
        }
        segment
            .parse::<u32>()
            .map_err(|_| invalid(path, format!("version {text:?} segment overflows u32")))?;
        if index != 0 {
            normalized.push('.');
        }
        let digits = segment.trim_start_matches('0');
        normalized.push_str(if digits.is_empty() { "0" } else { digits });
    }
    Ok(normalized)
}

/// Normalized lowercase ASCII product path — `sdtmig`, `sdtm`, or a
/// substandard path like `tig/sdtm`.
fn normalize_product(text: &str, path: &str) -> Result<String, EvaluationError> {
    let product = text.to_ascii_lowercase();
    if product.is_empty()
        || product.split('/').any(str::is_empty)
        || !product
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'/'))
    {
        return Err(invalid(
            path,
            format!("product {text:?} is not a usable product name"),
        ));
    }
    Ok(product)
}

/// Normalizes a Define-XML `def:Standard.Name` for registered-library
/// lookup. The upstream CDISC Pilot `STDTMIG` typo folds to `sdtmig`;
/// the retained Define text itself is never mutated.
pub(crate) fn normalize_standard_product(text: &str) -> Option<String> {
    let normalized = normalize_product(text.trim(), "def:Standard.Name").ok()?;
    Some(if normalized == "stdtmig" {
        "sdtmig".to_string()
    } else {
        normalized
    })
}

/// Normalizes a Define-XML `def:Standard.Version` for registered-
/// library lookup; malformed text simply cannot resolve.
pub(crate) fn normalize_standard_version(text: &str) -> Option<String> {
    normalize_version(text.trim(), "def:Standard.Version").ok()
}

/// The normalized registered-library key for one standard reference.
pub(crate) fn standard_key(product: &str, version: &str) -> Option<(String, String)> {
    Some((
        normalize_standard_product(product)?,
        normalize_standard_version(version)?,
    ))
}

/// The `(product, version)` an `.../mdr/<product>/<version>` link
/// identifies — absolute and relative hrefs alike, any query or
/// fragment stripped. The product may itself be a path (`tig/sdtm`).
fn parse_mdr_link(href: &str, path: &str) -> Result<(String, String), EvaluationError> {
    let body = href.split(['?', '#']).next().unwrap_or(href);
    let rest = if let Some(rest) = body.strip_prefix("mdr/") {
        rest
    } else {
        let Some((_, rest)) = body.rsplit_once("/mdr/") else {
            return Err(invalid(
                path,
                format!("link {href:?} is not an .../mdr/<product>/<version> path"),
            ));
        };
        rest
    };
    if let Some(tail) = rest.strip_prefix("integrated/tig/")
        && let Some((version, substandard)) = tail.split_once('/')
        && matches!(substandard, "sdtm" | "send" | "cdash" | "adam")
    {
        return Ok((
            format!("tig/{substandard}"),
            normalize_version(version, path)?,
        ));
    }
    let Some((product, version)) = rest.rsplit_once('/') else {
        return Err(invalid(
            path,
            format!("link {href:?} carries no product/version pair"),
        ));
    };
    let product = normalize_product(product, path)?;
    let version = normalize_version(version, path)?;
    Ok((product, version))
}

/// The last path component of a URI — codelist C-codes and CT
/// package ids alike; query and fragment stripped.
fn last_path_component(href: &str) -> &str {
    let body = href.split(['?', '#']).next().unwrap_or(href);
    body.rsplit('/').next().unwrap_or(body)
}

/// An exact `YYYY-MM-DD` calendar date — year `0000` and impossible
/// days rejected, no partial widths or times.
pub(crate) fn parse_calendar_date(text: &str) -> Option<()> {
    let bytes = text.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let digits = |range: std::ops::Range<usize>| -> Option<i64> {
        let segment = &text[range];
        segment
            .bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| segment.parse::<i64>().ok())
            .flatten()
    };
    let year = digits(0..4)?;
    let month = digits(5..7)? as u32;
    let day = digits(8..10)? as u32;
    if year < 1 {
        return None;
    }
    NaiveDate::from_ymd_opt(year as i32, month, day).map(|_| ())
}

/// One Library variable — `data_type` is the source document's
/// `simpleDatatype`; `codelist_codes` holds the referenced CT C-codes
/// in first-occurrence order.
#[derive(Debug)]
pub struct LibraryVariable {
    /// The variable name, verbatim (including `--` spellings).
    pub name: String,
    /// The declared `ordinal` as a non-negative integer.
    pub ordinal: u32,
    /// The variable label, absent for `null`/missing.
    pub label: Option<String>,
    /// The `simpleDatatype` (`"Char"`, `"Num"`, ...).
    pub data_type: Option<String>,
    /// The variable's role text.
    pub role: Option<String>,
    /// The variable's core classification (`"Req"`, `"Exp"`, ...).
    pub core: Option<String>,
    /// Referenced CT codelist codes, deduplicated in link order.
    pub codelist_codes: Vec<String>,
}

/// One standard domain — `name` is canonically uppercase, `class`
/// the canonical class name.
#[derive(Debug)]
pub struct LibraryDomain {
    /// The canonical uppercase domain name (`"DM"`).
    pub name: String,
    /// The canonical class this domain belongs to.
    pub class: String,
    /// The class name exactly as the source document declares it.
    pub(crate) class_name: String,
    /// The declared `ordinal` as a non-negative integer.
    pub ordinal: u32,
    /// The domain label, absent for `null`/missing.
    pub label: Option<String>,
    variables: Vec<LibraryVariable>,
    variables_index: NameIndex,
}

impl LibraryDomain {
    /// The domain's variables in `ordinal` order (ties keep the
    /// document order).
    pub fn variables(&self) -> &[LibraryVariable] {
        &self.variables
    }

    /// The variable named `name`, by exact byte match.
    pub fn variable(&self, name: &str) -> Option<&LibraryVariable> {
        self.variables_index
            .find(&self.variables, |variable| &variable.name, name)
    }
}

/// One standard class — `name` is the canonical uppercase form.
#[derive(Debug)]
pub struct LibraryClass {
    /// The canonical class name (`"SPECIAL PURPOSE"`, ...).
    pub name: String,
    /// The class name exactly as the source document declares it.
    pub(crate) class_name: String,
    /// The declared `ordinal` as a non-negative integer.
    pub ordinal: u32,
    /// The class label, absent for `null`/missing.
    pub label: Option<String>,
    variables: Vec<LibraryVariable>,
    variables_index: NameIndex,
}

impl LibraryClass {
    /// The class's variables in `ordinal` order (ties keep the
    /// document order).
    pub fn variables(&self) -> &[LibraryVariable] {
        &self.variables
    }

    /// The variable named `name`, by exact byte match.
    pub fn variable(&self, name: &str) -> Option<&LibraryVariable> {
        self.variables_index
            .find(&self.variables, |variable| &variable.name, name)
    }
}

/// One normalized standard document — the IG or the related model.
#[derive(Debug)]
pub struct LibraryStandard {
    product: String,
    version: String,
    classes: Vec<LibraryClass>,
    classes_index: NameIndex,
    domains: Vec<LibraryDomain>,
    domains_index: NameIndex,
}

impl LibraryStandard {
    /// The normalized lowercase product (`"sdtmig"`, `"sdtm"`).
    pub fn product(&self) -> &str {
        &self.product
    }

    /// The normalized dotted version (`"3.4"`).
    pub fn version(&self) -> &str {
        &self.version
    }

    /// Classes in `ordinal` order (ties keep the document order).
    pub fn classes(&self) -> &[LibraryClass] {
        &self.classes
    }

    /// Domains in `ordinal` order (ties keep the document order) —
    /// class-nested and root-level datasets flattened together.
    pub fn domains(&self) -> &[LibraryDomain] {
        &self.domains
    }

    /// The class named `name` — ASCII case and the
    /// `Special-Purpose`/`Special-Purpose Datasets` alias normalized.
    pub fn class(&self, name: &str) -> Option<&LibraryClass> {
        if name.trim().is_empty() {
            return None;
        }
        let canonical = canonical_class_name(name);
        self.classes_index
            .find(&self.classes, |class| &class.name, &canonical)
    }

    /// The domain named `name` — ASCII case normalized.
    pub fn domain(&self, name: &str) -> Option<&LibraryDomain> {
        if name.trim().is_empty() {
            return None;
        }
        let canonical = name.to_ascii_uppercase();
        self.domains_index
            .find(&self.domains, |domain| &domain.name, &canonical)
    }
}

/// The IG document and its optional related model, normalized and
/// indexed. Holds the working reservation covering both documents'
/// normalized storage until dropped.
#[derive(Debug)]
pub struct LibraryMetadata {
    ig: LibraryStandard,
    model: Option<LibraryStandard>,
    _permit: WorkingPermit,
}

impl LibraryMetadata {
    /// Parses `ig_json` as the product/version named by `product`
    /// and `version`, and `model_json` as the IG's `_links.model`
    /// target when supplied. The IG must declare its own identity
    /// consistently: a present `standard_type` or `_links.self.href`
    /// must match the explicit product and version, and the root
    /// `version` must normalize to the same value. A supplied model
    /// requires the IG's model link; the link's `<product>/<version>`
    /// identifies the model's identity, and the model document's own
    /// `version` (and `self` link when present) must agree with it.
    ///
    /// # Errors
    ///
    /// [`EvaluationError::InvalidDefinition`] for malformed JSON,
    /// missing required keys, blank names, wrong `ordinal` shapes,
    /// version or product mismatches, unresolvable class references,
    /// and duplicate normalized names; [`EvaluationError::CapacityExceeded`]
    /// when `budget` cannot cover the parse scratch or the retained
    /// normalized structures.
    pub fn from_json(
        product: &str,
        version: &str,
        ig_json: &str,
        model_json: Option<&str>,
        budget: &Budget,
    ) -> Result<Self, EvaluationError> {
        let path = "library";
        let mut permit = budget.reserve_working(0)?;
        // The parse scratch also covers the temporary normalized
        // argument strings, so a budget failure lands before any
        // allocation.
        let ig_scratch = budget.reserve_working(checked_add(
            checked_add(scratch_bytes(ig_json)?, product.len())?,
            version.len(),
        )?)?;
        let product = normalize_product(product, path)?;
        let version = normalize_version(version, path)?;

        let ig_raw: raw::Standard = serde_json::from_str(ig_json)
            .map_err(|error| invalid("ig", format!("invalid JSON: {error}")))?;

        let declared = normalize_version(&ig_raw.version, "ig.version")?;
        if declared != version {
            return Err(invalid(
                "ig.version",
                format!("document declares {declared:?}, expected {version:?}"),
            ));
        }
        if let Some(standard_type) = &ig_raw.standard_type {
            let declared_product = normalize_product(standard_type, "ig.standard_type")?;
            if declared_product != product {
                return Err(invalid(
                    "ig.standard_type",
                    format!("declares {declared_product:?}, expected {product:?}"),
                ));
            }
        }
        if let Some(href) = ig_raw
            .links
            .as_ref()
            .and_then(|links| links.self_link.as_ref())
        {
            let (link_product, link_version) = parse_mdr_link(&href.href, "ig._links.self")?;
            if link_product != product || link_version != version {
                return Err(invalid(
                    "ig._links.self",
                    format!(
                        "identifies {link_product}/{link_version}, expected {product}/{version}"
                    ),
                ));
            }
        }

        // Only the model identity is taken from the link up front —
        // the raw IG and the raw model never coexist, and each stays
        // covered by its scratch reservation until consumed.
        let model_identity = model_json
            .map(|_| {
                let Some(link) = ig_raw.links.as_ref().and_then(|links| links.model.as_ref())
                else {
                    return Err(invalid(
                        "ig._links",
                        "a model document was supplied but the IG carries no _links.model",
                    ));
                };
                parse_mdr_link(&link.href, "ig._links.model")
            })
            .transpose()?;

        let ig = build_standard(ig_raw, product, version, "ig", &mut permit, budget)?;
        drop(ig_scratch);

        let model = match (model_json, model_identity) {
            (Some(model_json), Some((model_product, model_version))) => {
                let _model_scratch = budget.reserve_working(scratch_bytes(model_json)?)?;
                let model: raw::Standard = serde_json::from_str(model_json)
                    .map_err(|error| invalid("model", format!("invalid JSON: {error}")))?;
                let declared = normalize_version(&model.version, "model.version")?;
                if declared != model_version {
                    return Err(invalid(
                        "model.version",
                        format!("document declares {declared:?}, link names {model_version:?}"),
                    ));
                }
                if let Some(standard_type) = &model.standard_type {
                    let declared_product = normalize_product(standard_type, "model.standard_type")?;
                    if declared_product != model_product {
                        return Err(invalid(
                            "model.standard_type",
                            format!("declares {declared_product:?}, link names {model_product:?}"),
                        ));
                    }
                }
                if let Some(href) = model
                    .links
                    .as_ref()
                    .and_then(|links| links.self_link.as_ref())
                {
                    let (link_product, link_version) =
                        parse_mdr_link(&href.href, "model._links.self")?;
                    if link_product != model_product || link_version != model_version {
                        return Err(invalid(
                            "model._links.self",
                            format!(
                                "identifies {link_product}/{link_version}, \
                                 expected {model_product}/{model_version}"
                            ),
                        ));
                    }
                }
                Some(build_standard(
                    model,
                    model_product,
                    model_version,
                    "model",
                    &mut permit,
                    budget,
                )?)
            }
            _ => None,
        };
        Ok(Self {
            ig,
            model,
            _permit: permit,
        })
    }

    /// The normalized implementation guide.
    pub fn ig(&self) -> &LibraryStandard {
        &self.ig
    }

    /// The normalized related model, when a model document was supplied.
    pub fn model(&self) -> Option<&LibraryStandard> {
        self.model.as_ref()
    }
}

/// Builds one normalized standard from a parsed document: classes
/// (with `classVariables`), class-nested datasets, and root-level
/// datasets whose `_links.parentClass.title` must resolve to a
/// declared class.
fn build_standard(
    raw: raw::Standard,
    product: String,
    version: String,
    path: &str,
    permit: &mut WorkingPermit,
    budget: &Budget,
) -> Result<LibraryStandard, EvaluationError> {
    reserve_slots::<LibraryClass>(permit, raw.classes.len())?;
    let mut classes = Vec::with_capacity(raw.classes.len());
    // (dataset, canonical class) pairs collected while classes
    // build — temporary storage covered by its own reservation
    // until the domain loop consumes it.
    let mut nested_count = raw.datasets.len();
    for class in &raw.classes {
        nested_count = checked_add(nested_count, class.datasets.len())?;
    }
    let mut nested_scratch = budget.reserve_working(checked_mul(
        nested_count,
        size_of::<(raw::Dataset, String, String, bool)>(),
    )?)?;
    let mut nested: Vec<(raw::Dataset, String, String, bool)> = Vec::with_capacity(nested_count);
    for (index, class) in raw.classes.into_iter().enumerate() {
        let class_path = format!("{path}.classes[{index}]");
        require_nonblank(&class.name, &class_path, "name")?;
        let raw_name = class.name.clone();
        let canonical = canonical_class_name(&class.name);
        nested_scratch.grow(checked_mul(
            checked_add(canonical.len(), raw_name.len())?,
            class.datasets.len(),
        )?)?;
        for dataset in class.datasets {
            nested.push((dataset, canonical.clone(), raw_name.clone(), false));
        }
        reserve_texts(
            permit,
            checked_add(
                checked_add(canonical.capacity(), raw_name.capacity())?,
                option_capacity(&class.label),
            )?,
        )?;
        let ordinal = ordinal_value(&class.ordinal, &class_path)?;
        let (variables, variables_index) = build_variables(
            class.class_variables,
            &format!("{class_path}.classVariables"),
            permit,
            budget,
        )?;
        classes.push(LibraryClass {
            name: canonical,
            class_name: raw_name,
            ordinal,
            label: class.label,
            variables,
            variables_index,
        });
    }
    order_by_ordinal(&mut classes, |class| class.ordinal, budget)?;
    let classes_index = NameIndex::build(&classes, |class| &class.name, path, "class", permit)?;
    let class_nested = nested.len();

    for (index, dataset) in raw.datasets.into_iter().enumerate() {
        let dataset_path = format!("{path}.datasets[{index}]");
        let title = dataset
            .links
            .as_ref()
            .and_then(|links| links.parent_class.as_ref())
            .map(|parent| parent.title.as_str());
        let Some(title) = title else {
            return Err(invalid(
                &dataset_path,
                "a root-level dataset carries no _links.parentClass.title",
            ));
        };
        require_nonblank(title, &dataset_path, "_links.parentClass.title")?;
        let canonical = canonical_class_name(title);
        let class = match classes_index.find(&classes, |class| &class.name, &canonical) {
            Some(class) => class,
            None => {
                let mut by_label = classes.iter().filter(|class| {
                    class
                        .label
                        .as_deref()
                        .is_some_and(|label| label.eq_ignore_ascii_case(title))
                });
                match (by_label.next(), by_label.next()) {
                    (Some(class), None) => class,
                    (None, _) => {
                        return Err(invalid(
                            &dataset_path,
                            format!("parent class {title:?} resolves to no declared class"),
                        ));
                    }
                    _ => {
                        return Err(invalid(
                            &dataset_path,
                            format!("parent class {title:?} matches multiple class labels"),
                        ));
                    }
                }
            }
        };
        // The model lists some datasets both under their class and
        // at the root; one identical pair collapses to the nested
        // occurrence.
        let href = dataset
            .links
            .as_ref()
            .and_then(|links| links.self_link.as_ref());
        if href.is_some_and(|link| !link.href.trim().is_empty())
            && let Some((_, _, _, mirrored)) =
                nested[..class_nested]
                    .iter_mut()
                    .find(|(entry, owner, _, mirrored)| {
                        !*mirrored && *owner == class.name && *entry == dataset
                    })
        {
            *mirrored = true;
            continue;
        }
        nested_scratch.grow(checked_add(class.name.len(), class.class_name.len())?)?;
        nested.push((dataset, class.name.clone(), class.class_name.clone(), false));
    }

    reserve_slots::<LibraryDomain>(permit, nested.len())?;
    let mut domains = Vec::with_capacity(nested.len());
    for (index, (dataset, class, class_name, _)) in nested.into_iter().enumerate() {
        let dataset_path = format!("{path}.domains[{index}]");
        require_nonblank(&dataset.name, &dataset_path, "name")?;
        let name = dataset.name.to_ascii_uppercase();
        reserve_texts(
            permit,
            checked_add(
                checked_add(
                    checked_add(name.capacity(), class.capacity())?,
                    class_name.capacity(),
                )?,
                option_capacity(&dataset.label),
            )?,
        )?;
        let ordinal = ordinal_value(&dataset.ordinal, &dataset_path)?;
        let (variables, variables_index) = build_variables(
            dataset.dataset_variables,
            &format!("{dataset_path}.datasetVariables"),
            permit,
            budget,
        )?;
        domains.push(LibraryDomain {
            name,
            class,
            class_name,
            ordinal,
            label: dataset.label,
            variables,
            variables_index,
        });
    }
    order_by_ordinal(&mut domains, |domain| domain.ordinal, budget)?;
    let domains_index = NameIndex::build(&domains, |domain| &domain.name, path, "domain", permit)?;

    reserve_texts(permit, checked_add(product.capacity(), version.capacity())?)?;
    Ok(LibraryStandard {
        product,
        version,
        classes,
        classes_index,
        domains,
        domains_index,
    })
}

/// Builds the `ordinal`-sorted variable list plus its name index.
fn build_variables(
    raw: Vec<raw::Variable>,
    path: &str,
    permit: &mut WorkingPermit,
    budget: &Budget,
) -> Result<(Vec<LibraryVariable>, NameIndex), EvaluationError> {
    reserve_slots::<LibraryVariable>(permit, raw.len())?;
    let mut variables = Vec::with_capacity(raw.len());
    for (index, variable) in raw.into_iter().enumerate() {
        let variable_path = format!("{path}[{index}]");
        require_nonblank(&variable.name, &variable_path, "name")?;
        let ordinal = ordinal_value(&variable.ordinal, &variable_path)?;

        let mut codes: Vec<String> = Vec::new();
        if let Some(links) = &variable.links {
            if let Some(codelists) = &links.codelist {
                reserve_slots::<String>(permit, codelists.len())?;
                codes = Vec::with_capacity(codelists.len());
                for link in codelists {
                    let code = last_path_component(&link.href);
                    require_nonblank(code, &variable_path, "_links.codelist.href")?;
                    if !codes.iter().any(|present| present == code) {
                        reserve_texts(permit, code.len())?;
                        codes.push(code.to_owned());
                    }
                }
            }
        }

        reserve_texts(
            permit,
            checked_add(
                checked_add(
                    checked_add(
                        checked_add(variable.name.capacity(), option_capacity(&variable.label))?,
                        option_capacity(&variable.simple_datatype),
                    )?,
                    option_capacity(&variable.role),
                )?,
                option_capacity(&variable.core),
            )?,
        )?;
        variables.push(LibraryVariable {
            name: variable.name,
            ordinal,
            label: variable.label,
            data_type: variable.simple_datatype,
            role: variable.role,
            core: variable.core,
            codelist_codes: codes,
        });
    }
    order_by_ordinal(&mut variables, |variable| variable.ordinal, budget)?;
    let index = NameIndex::build(
        &variables,
        |variable| &variable.name,
        path,
        "variable",
        permit,
    )?;
    Ok((variables, index))
}

/// The `ordinal` as `u32` — a digit string or a bare integer.
fn ordinal_value(ordinal: &raw::Ordinal, path: &str) -> Result<u32, EvaluationError> {
    match ordinal {
        raw::Ordinal::Integer(value) => Ok(*value),
        raw::Ordinal::Text(text) => {
            if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
                return Err(invalid(
                    path,
                    format!("ordinal {text:?} is not a non-negative integer"),
                ));
            }
            text.parse::<u32>()
                .map_err(|_| invalid(path, format!("ordinal {text:?} overflows u32")))
        }
    }
}

/// A normalized CT package identifier — the lowercase standard
/// family and the `YYYY-MM-DD` publication date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CtPackageId {
    standard_type: String,
    date: String,
}

impl CtPackageId {
    /// Parses `<family>ct-<YYYY-MM-DD>` — the family is ASCII
    /// alphanumerics and interior dashes, any case; the date must be
    /// a real calendar date in the exact ten-byte form.
    ///
    /// # Errors
    ///
    /// [`EvaluationError::InvalidDefinition`] when the shape or the
    /// date is malformed.
    pub fn parse(package_id: &str) -> Result<Self, EvaluationError> {
        let lowered = package_id.to_ascii_lowercase();
        let Some((family, date)) = lowered.rsplit_once("ct-") else {
            return Err(invalid(
                "package_id",
                format!("{package_id:?} is not <family>ct-<YYYY-MM-DD>"),
            ));
        };
        if family.is_empty()
            || family.starts_with('-')
            || family.ends_with('-')
            || family.contains("--")
            || !family
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(invalid(
                "package_id",
                format!("{package_id:?} has a malformed family"),
            ));
        }
        if parse_calendar_date(date).is_none() {
            return Err(invalid(
                "package_id",
                format!("{package_id:?} has a malformed date"),
            ));
        }
        Ok(Self {
            standard_type: family.to_string(),
            date: date.to_string(),
        })
    }

    /// The lowercase standard family — `"sdtm"` for
    /// `sdtmct-2025-03-28`.
    pub fn standard_type(&self) -> &str {
        &self.standard_type
    }

    /// The `YYYY-MM-DD` publication date.
    pub fn date(&self) -> &str {
        &self.date
    }

    /// The canonical `<family>ct-<date>` spelling.
    pub(crate) fn canonical(&self) -> String {
        format!("{}ct-{}", self.standard_type, self.date)
    }

    /// Whether a row's version cell names this package — the exact
    /// publication date, or the full `<family>ct-<date>` id with the
    /// family and `ct-` compared ASCII-insensitively. Borrowed match
    /// only — no allocation per cell or package.
    pub(crate) fn matches_version(&self, key: &str) -> bool {
        if self.date() == key {
            return true;
        }
        let Some(prefix) = key.strip_suffix(self.date()) else {
            return false;
        };
        let Some((family, suffix)) = prefix.split_at_checked(self.standard_type().len()) else {
            return false;
        };
        family.eq_ignore_ascii_case(self.standard_type()) && suffix.eq_ignore_ascii_case("ct-")
    }
}

/// One CT term — a codelist entry.
#[derive(Debug)]
pub struct CtTerm {
    /// The term's NCI C-code.
    pub concept_id: String,
    /// The CDISC submission value.
    pub submission_value: String,
    /// Synonym texts in declaration order.
    pub synonyms: Vec<String>,
}

/// One CT codelist with declaration-order terms and both lookup
/// indexes. `terms` may be absent or empty — the list itself is kept.
#[derive(Debug)]
pub struct CtCodelist {
    /// The codelist's NCI C-code.
    pub concept_id: String,
    /// The codelist's submission value (the CDISC list name).
    pub submission_value: String,
    /// The display name, absent for `null`/missing.
    pub name: Option<String>,
    /// Extensibility — `true`/`false`, absent for `null`/missing.
    pub extensible: Option<bool>,
    /// Codelist synonyms in declaration order.
    pub synonyms: Vec<String>,
    terms: Vec<CtTerm>,
    terms_by_code: NameIndex,
    terms_by_submission: NameIndex,
}

impl CtCodelist {
    /// The terms in declaration order.
    pub fn terms(&self) -> &[CtTerm] {
        &self.terms
    }

    /// The term with C-code `code`, by exact match.
    pub fn term_by_code(&self, code: &str) -> Option<&CtTerm> {
        self.terms_by_code
            .find(&self.terms, |term| &term.concept_id, code)
    }

    /// The term with submission value `value`, by exact match.
    pub fn term_by_submission_value(&self, value: &str) -> Option<&CtTerm> {
        self.terms_by_submission
            .find(&self.terms, |term| &term.submission_value, value)
    }
}

/// One normalized CT package — ordered codelists with a C-code
/// index, holding the working reservation covering its normalized
/// storage until dropped.
#[derive(Debug)]
pub struct CtMetadata {
    package: CtPackageId,
    package_id: String,
    codelists: Vec<CtCodelist>,
    codelists_index: NameIndex,
    _permit: WorkingPermit,
}

impl CtMetadata {
    /// Parses `json` as CT package `package_id`
    /// (`<family>ct-<YYYY-MM-DD>`, any case). The caller's package id
    /// is authoritative: a present `version` must declare the same
    /// date (as `YYYY-MM-DD` or the same full package id), and a
    /// present `_links.self.href`'s last component must equal the
    /// canonical package id. `effectiveDate` is descriptive and is
    /// not compared against the package version — a publication
    /// offset is legitimate.
    ///
    /// # Errors
    ///
    /// [`EvaluationError::InvalidDefinition`] for malformed JSON or
    /// package ids, blank concept ids or submission values, an
    /// `extensible` text other than `true`/`false`, identity
    /// mismatches, and duplicate codelist C-codes or per-list term
    /// C-codes/submission values;
    /// [`EvaluationError::CapacityExceeded`] when `budget` cannot
    /// cover the parse scratch or retained structures.
    pub fn from_json(
        package_id: &str,
        json: &str,
        budget: &Budget,
    ) -> Result<Self, EvaluationError> {
        // Scratch covers the parse plus the temporary normalized
        // package strings, and stays live until the raw records are
        // consumed.
        let _scratch = budget.reserve_working(checked_add(
            scratch_bytes(json)?,
            checked_mul(package_id.len(), 3)?,
        )?)?;
        let package = CtPackageId::parse(package_id)?;
        let canonical = package.canonical();

        let raw: raw::CtPackage = serde_json::from_str(json)
            .map_err(|error| invalid("ct", format!("invalid JSON: {error}")))?;

        if let Some(version) = &raw.version {
            let matches = match CtPackageId::parse(version) {
                Ok(declared) => declared == package,
                Err(_) => *version == package.date(),
            };
            if !matches {
                return Err(invalid(
                    "ct.version",
                    format!("declares {version:?}, package id is {canonical:?}"),
                ));
            }
        }
        if let Some(href) = raw
            .links
            .as_ref()
            .and_then(|links| links.self_link.as_ref())
        {
            let last = last_path_component(&href.href);
            if CtPackageId::parse(last).ok().as_ref() != Some(&package) {
                return Err(invalid(
                    "ct._links.self",
                    format!("identifies {last:?}, expected {canonical:?}"),
                ));
            }
        }

        let mut permit = budget.reserve_working(0)?;
        reserve_slots::<CtCodelist>(&mut permit, raw.codelists.len())?;
        let mut codelists = Vec::with_capacity(raw.codelists.len());
        for (index, codelist) in raw.codelists.into_iter().enumerate() {
            let codelist_path = format!("ct.codelists[{index}]");
            require_nonblank(&codelist.concept_id, &codelist_path, "conceptId")?;
            require_nonblank(
                &codelist.submission_value,
                &codelist_path,
                "submissionValue",
            )?;
            let extensible = match codelist.extensible.as_deref() {
                None => None,
                Some(text) if text.eq_ignore_ascii_case("true") => Some(true),
                Some(text) if text.eq_ignore_ascii_case("false") => Some(false),
                Some(text) => {
                    return Err(invalid(
                        &codelist_path,
                        format!("extensible {text:?} is not 'true' or 'false'"),
                    ));
                }
            };
            reserve_slots::<CtTerm>(&mut permit, codelist.terms.len())?;
            reserve_owned_strings(&mut permit, &codelist.synonyms)?;
            let mut terms = Vec::with_capacity(codelist.terms.len());
            for (term_index, term) in codelist.terms.into_iter().enumerate() {
                let term_path = format!("{codelist_path}.terms[{term_index}]");
                require_nonblank(&term.concept_id, &term_path, "conceptId")?;
                require_nonblank(&term.submission_value, &term_path, "submissionValue")?;
                reserve_owned_strings(&mut permit, &term.synonyms)?;
                reserve_texts(
                    &mut permit,
                    checked_add(term.concept_id.capacity(), term.submission_value.capacity())?,
                )?;
                terms.push(CtTerm {
                    concept_id: term.concept_id,
                    submission_value: term.submission_value,
                    synonyms: term.synonyms,
                });
            }
            let terms_by_code = NameIndex::build(
                &terms,
                |term| &term.concept_id,
                &codelist_path,
                "term conceptId",
                &mut permit,
            )?;
            let terms_by_submission = NameIndex::build(
                &terms,
                |term| &term.submission_value,
                &codelist_path,
                "term submissionValue",
                &mut permit,
            )?;
            reserve_texts(
                &mut permit,
                checked_add(
                    checked_add(
                        codelist.concept_id.capacity(),
                        codelist.submission_value.capacity(),
                    )?,
                    option_capacity(&codelist.name),
                )?,
            )?;
            codelists.push(CtCodelist {
                concept_id: codelist.concept_id,
                submission_value: codelist.submission_value,
                name: codelist.name,
                extensible,
                synonyms: codelist.synonyms,
                terms,
                terms_by_code,
                terms_by_submission,
            });
        }
        let codelists_index = NameIndex::build(
            &codelists,
            |codelist| &codelist.concept_id,
            "ct.codelists",
            "codelist",
            &mut permit,
        )?;
        reserve_texts(
            &mut permit,
            checked_add(
                checked_add(canonical.capacity(), package.standard_type.capacity())?,
                package.date.capacity(),
            )?,
        )?;
        Ok(Self {
            package,
            package_id: canonical,
            codelists,
            codelists_index,
            _permit: permit,
        })
    }

    /// The canonical package id — `"sdtmct-2025-03-28"`.
    pub fn package_id(&self) -> &str {
        &self.package_id
    }

    /// The parsed package identifier.
    pub fn package(&self) -> &CtPackageId {
        &self.package
    }

    /// The codelists in declaration order.
    pub fn codelists(&self) -> &[CtCodelist] {
        &self.codelists
    }

    /// The codelist with C-code `code`, by exact match.
    pub fn codelist(&self, code: &str) -> Option<&CtCodelist> {
        self.codelists_index
            .find(&self.codelists, |codelist| &codelist.concept_id, code)
    }
}

/// The class name when it selects an observational class —
/// `FINDINGS`, `FINDINGS ABOUT`, `EVENTS`, or `INTERVENTIONS`,
/// matched ASCII case-insensitively. These are the classes whose
/// datasets adopt the model's class variables and the
/// `GENERAL OBSERVATIONS` Identifier/Timing roles; any other or
/// absent class selects nothing.
/// Whether `domain` is a supplemental-qualifier dataset code:
/// `SUPP*` or `SQ*` (ASCII case normalized). Supplemental datasets
/// have no library domain record of their own — their variables come
/// from the shared `SUPPQUAL` record.
pub(crate) fn is_supplemental_domain_code(domain: &str) -> bool {
    let bytes = domain.as_bytes();
    (bytes.len() > 4 && domain[..4].eq_ignore_ascii_case("SUPP"))
        || (bytes.len() > 2 && domain[..2].eq_ignore_ascii_case("SQ"))
}

pub(crate) fn observational_class(name: Option<&str>) -> Option<&str> {
    name.filter(|name| {
        ["FINDINGS", "FINDINGS ABOUT", "EVENTS", "INTERVENTIONS"]
            .iter()
            .any(|candidate| name.eq_ignore_ascii_case(candidate))
    })
}

/// The class a variable resolution belongs to: the IG domain's
/// declared class wins, then the model domain's, then the caller's
/// declared class.
pub(crate) fn variable_class<'a>(
    ig_domain: Option<&'a LibraryDomain>,
    model_domain: Option<&'a LibraryDomain>,
    declared: Option<&'a str>,
) -> Option<&'a str> {
    ig_domain
        .map(|domain| domain.class.as_str())
        .or_else(|| model_domain.map(|domain| domain.class.as_str()))
        .or(declared)
}
