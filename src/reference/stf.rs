//! ICH eCTD STF (`stf.xml`) metadata — the study identifier and the
//! declared file tags an `STF Metadata Check` rule references.
//!
//! The adopted shape is the published v2.2 STF: a `study` root in
//! the `http://www.ich.org/ectd` namespace with a `study-identifier`
//! `study-id`, and `file-tag` elements that are direct children of a
//! `doc-content` descendant — file tags attached elsewhere (for
//! example a stray `file-tag` under a `content-block`) are not part
//! of the submission's declared dataset tags.

use crate::core::budget::{Budget, ResultPermit};
use roxmltree::{Document, Node, ParsingOptions};
use std::collections::HashSet;
use std::fmt;
use std::mem::size_of;
use std::sync::Arc;

/// The eCTD STF namespace the root element must declare.
const ECTD_NS: &str = "http://www.ich.org/ectd";

/// Working-memory estimate per borrowed dedup slot — a `HashSet<&str>`
/// entry plus its hash table slack; slots never lower the document.
const HASH_ENTRY_BYTES: usize = 48;

/// A parsed `stf.xml`: the trimmed `study-id` and the distinct
/// `file-tag` names in first-declaration order.
pub struct StfMetadata {
    study_id: String,
    file_tags: Vec<String>,
    /// Keeps the owned copies charged while the metadata lives.
    _reservation: Arc<ResultPermit>,
}

impl StfMetadata {
    /// Parses UTF-8 STF XML text.
    ///
    /// An external `<!DOCTYPE ... SYSTEM "...">` declaration is
    /// accepted — the tokenizer parses its syntax but never reads the
    /// referenced DTD — while internal subsets (`[...]`), a second
    /// declaration, and any other prologue declaration are rejected
    /// before parsing. Unknown entities and malformed XML remain
    /// tokenizer errors. `study-id` must appear exactly once and be
    /// nonempty after trimming; `file-tag` names must be nonempty and
    /// deduplicate in first-declaration order.
    pub fn from_xml(xml: &str, budget: &Budget) -> Result<Self, StfXmlError> {
        check_prologue(xml)?;
        let document = Document::parse_with_options(
            xml,
            ParsingOptions {
                allow_dtd: true,
                ..Default::default()
            },
        )
        .map_err(|error| StfXmlError::new(format!("XML syntax error: {error}")))?;
        let root = document.root_element();
        if root.tag_name().name() != "study" || root.tag_name().namespace() != Some(ECTD_NS) {
            return Err(StfXmlError::new(
                "the root element is not an eCTD study element",
            ));
        }

        // `study-identifier` children of the study root; their
        // `study-id` children must produce exactly one nonempty value.
        let mut study_ids = element_children(root, "study-identifier")
            .flat_map(|identifier| element_children(identifier, "study-id"));
        let Some(study_id_node) = study_ids.next() else {
            return Err(StfXmlError::new(
                "expected exactly one study-id element, found 0",
            ));
        };
        if study_ids.next().is_some() {
            return Err(StfXmlError::new(
                "expected exactly one study-id element, found more than one",
            ));
        }
        let study_id = study_id_node.text().unwrap_or("").trim();
        if study_id.is_empty() {
            return Err(StfXmlError::new("the study-id element is empty"));
        }

        // `file-tag` elements that are direct children of a
        // `doc-content` descendant inside the study document.
        // Borrowed names dedup in document order; the dedup slots are
        // bounded working memory reserved before any owned copy.
        let file_tag_count = file_tag_elements(root).count();
        let _scratch = budget
            .reserve_working(
                file_tag_count
                    .checked_mul(HASH_ENTRY_BYTES)
                    .ok_or_else(capacity_error)?,
            )
            .map_err(budget_error)?;
        let mut seen: HashSet<&str> = HashSet::new();
        let mut names: Vec<&str> = Vec::new();
        for tag in file_tag_elements(root) {
            let name = tag.attribute("name").unwrap_or("");
            if name.is_empty() {
                return Err(StfXmlError::new(
                    "a file-tag element has no `name` attribute",
                ));
            }
            if seen.insert(name) {
                names.push(name);
            }
        }

        // Charge the retained copies once: the study id bytes plus
        // each tag's bytes and `String` slot, and the Vec overhead.
        let owned_bytes = names.iter().fold(
            size_of::<Vec<String>>().saturating_add(study_id.len()),
            |total, name| total.saturating_add(name.len() + size_of::<String>()),
        );
        let reservation = budget
            .reserve_result_owned(owned_bytes)
            .map_err(budget_error)?;
        Ok(Self {
            study_id: study_id.to_string(),
            file_tags: names.iter().map(|name| name.to_string()).collect(),
            _reservation: Arc::new(reservation),
        })
    }

    /// The trimmed `study-id` text.
    pub fn study_id(&self) -> &str {
        &self.study_id
    }

    /// The distinct `file-tag` names in first-declaration order.
    pub fn file_tags(&self) -> &[String] {
        &self.file_tags
    }
}

impl fmt::Debug for StfMetadata {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StfMetadata")
            .field("study_id", &self.study_id)
            .field("file_tags", &self.file_tags)
            .finish()
    }
}

/// `file-tag` elements that are direct children of a `doc-content`
/// inside a `study-document` child of the root — preorder descent
/// keeps nested `doc-content` structures in document order, and a
/// `file-tag` attached anywhere else (a `content-block`, a
/// `study-identifier`, or a forged `doc-content` outside the study
/// document) is never a declared dataset tag.
fn file_tag_elements<'a>(root: Node<'a, 'a>) -> impl Iterator<Item = Node<'a, 'a>> {
    element_children(root, "study-document")
        .flat_map(|document| document.descendants())
        .filter(|node| {
            node.is_element()
                && node.tag_name().name() == "file-tag"
                && stf_qualified(node.tag_name().namespace())
                && node.parent().is_some_and(|parent| {
                    parent.is_element()
                        && parent.tag_name().name() == "doc-content"
                        && stf_qualified(parent.tag_name().namespace())
                })
        })
}

/// Element children named `name` — unqualified or in the eCTD
/// namespace.
fn element_children<'a>(
    node: Node<'a, 'a>,
    name: &'static str,
) -> impl Iterator<Item = Node<'a, 'a>> {
    node.children().filter(move |child| {
        child.is_element()
            && child.tag_name().name() == name
            && stf_qualified(child.tag_name().namespace())
    })
}

/// A descendant element qualifies when it is unqualified or carries
/// the eCTD namespace.
fn stf_qualified(namespace: Option<&str>) -> bool {
    namespace.is_none_or(|ns| ns == ECTD_NS)
}

/// Validates the prologue up to the root element: after an optional
/// BOM, whitespace, `<?...?>` processing instructions, and
/// `<!--...-->` comments may appear in any order around at most one
/// `<!DOCTYPE` declaration whose close scan tracks quotes and
/// rejects `[` outside them — an internal subset could declare
/// entities the tokenizer would then have to expand. A second or
/// malformed declaration is rejected. Anything that does not match
/// this shape is left for the tokenizer's own diagnostics.
fn check_prologue(xml: &str) -> Result<(), StfXmlError> {
    let bytes = xml.as_bytes();
    let mut pos = 0usize;
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        pos = 3;
    }
    let mut doctype_seen = false;
    loop {
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if pos >= bytes.len() {
            return Err(StfXmlError::new("the document has no root element"));
        }
        let rest = &xml[pos..];
        if rest.starts_with("<?") {
            let Some(end) = rest[2..].find("?>") else {
                return Err(StfXmlError::new("a processing instruction is not closed"));
            };
            pos += 2 + end + 2;
            continue;
        }
        if rest.starts_with("<!--") {
            let Some(end) = rest[4..].find("-->") else {
                return Err(StfXmlError::new("a comment is not closed"));
            };
            pos += 4 + end + 3;
            continue;
        }
        if rest.starts_with("<!DOCTYPE") {
            if doctype_seen {
                return Err(StfXmlError::new(
                    "a second DOCTYPE declaration is not accepted",
                ));
            }
            let declaration = &bytes[pos + "<!DOCTYPE".len()..];
            let mut quote = None;
            let mut index = 0usize;
            let mut closed = false;
            while index < declaration.len() {
                match declaration[index] {
                    byte @ (b'\'' | b'"') => {
                        if quote == Some(byte) {
                            quote = None;
                        } else if quote.is_none() {
                            quote = Some(byte);
                        }
                    }
                    b'[' if quote.is_none() => {
                        return Err(StfXmlError::new(
                            "DOCTYPE internal subsets are not accepted",
                        ));
                    }
                    b'>' if quote.is_none() => {
                        closed = true;
                        break;
                    }
                    _ => {}
                }
                index += 1;
            }
            if !closed {
                return Err(StfXmlError::new("the DOCTYPE declaration is not closed"));
            }
            pos += "<!DOCTYPE".len() + index + 1;
            doctype_seen = true;
            continue;
        }
        if rest.starts_with("<!") {
            return Err(StfXmlError::new(
                "a prologue declaration other than DOCTYPE is not accepted",
            ));
        }
        // Anything else — the root element start, or stray text the
        // tokenizer will diagnose itself — ends the prologue.
        return Ok(());
    }
}

fn capacity_error() -> StfXmlError {
    StfXmlError::new("the document is too large to process")
}

fn budget_error(error: impl fmt::Display) -> StfXmlError {
    StfXmlError::new(format!("budget exceeded: {error}"))
}

/// A malformed or unaccepted STF document — the message names the
/// first structural problem the parser found.
#[derive(Debug)]
pub struct StfXmlError {
    message: String,
}

impl StfXmlError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for StfXmlError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for StfXmlError {}
