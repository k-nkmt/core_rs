//! Domain Presence checks: metadata-only conditions over the dataset
//! inventory and projection of the output names a finding carries.
//!
//! A [`DomainCondition`] mirrors the Boolean composition used by
//! record checks — `all`, `any`, `not` — with two presence leaves:
//! `exists` holds when the inventory lists the domain, `not_exists`
//! when it does not. A submitted entry may carry no domain metadata,
//! so a condition is three-valued: `exists`/`not_exists` for a domain
//! no known entry lists is undecidable while any entry's domain is
//! unknown, and the groups propagate the unknown unless a definite
//! child dominates (`false` in `all`, `true` in `any`).
//! [`project_outputs`] turns the declared output names into
//! per-domain file references once a finding is certain.

use crate::core::dataset::{Inventory, Resolution};
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

/// The node behind a [`DomainCondition`].
#[derive(Debug)]
pub(crate) enum DomainNode {
    /// Holds when every child condition holds.
    All(Vec<DomainCondition>),
    /// Holds when at least one child condition holds.
    Any(Vec<DomainCondition>),
    /// Holds when the child condition does not hold.
    Not(DomainCondition),
    /// Holds when the inventory lists this domain.
    Exists(String),
    /// Holds when no inventory entry lists this domain.
    NotExists(String),
    /// Holds when the declared `variable_exists` operation `id`
    /// evaluated to `value`.
    OperationEquals {
        /// The `$id` result name, including the `$`.
        id: String,
        /// The Boolean the comparison requires.
        value: bool,
    },
}

/// A Domain Presence Check condition: `exists`/`not_exists` leaves
/// over domain names under `all`/`any`/`not` groups.
///
/// A leaf "holds" — i.e. would raise a finding — like the record
/// presence leaves: [`Self::exists`] holds when the inventory lists
/// the domain, [`Self::not_exists`] when it does not. [`Self::all`]
/// holds when every child holds, [`Self::any`] when some child holds,
/// and [`Self::not`] negates its child. Conditions are immutable and
/// share subtrees freely — `Clone` is cheap — so the same condition
/// may appear under several groups; group cardinality and the
/// Boolean depth limit are validated when the owning
/// [`Rule`](crate::Rule) evaluates, matching the YAML document.
#[derive(Clone)]
pub struct DomainCondition {
    node: Option<Arc<DomainNode>>,
}

impl DomainCondition {
    /// A leaf holding when the inventory lists domain `name`.
    pub fn exists(name: impl Into<String>) -> Self {
        Self {
            node: Some(Arc::new(DomainNode::Exists(name.into()))),
        }
    }

    /// A leaf holding when no inventory entry lists domain `name`.
    pub fn not_exists(name: impl Into<String>) -> Self {
        Self {
            node: Some(Arc::new(DomainNode::NotExists(name.into()))),
        }
    }

    /// A leaf holding when the declared `variable_exists` operation
    /// result `id` evaluated to `value`.
    pub fn operation_equals(id: impl Into<String>, value: bool) -> Self {
        Self {
            node: Some(Arc::new(DomainNode::OperationEquals {
                id: id.into(),
                value,
            })),
        }
    }

    /// A group holding when every child holds.
    pub fn all(children: impl IntoIterator<Item = Self>) -> Self {
        Self {
            node: Some(Arc::new(DomainNode::All(children.into_iter().collect()))),
        }
    }

    /// A group holding when at least one child holds.
    pub fn any(children: impl IntoIterator<Item = Self>) -> Self {
        Self {
            node: Some(Arc::new(DomainNode::Any(children.into_iter().collect()))),
        }
    }

    /// A group holding when `child` does not hold.
    pub fn not(child: Self) -> Self {
        Self {
            node: Some(Arc::new(DomainNode::Not(child))),
        }
    }

    /// Borrows the wrapped node. Always `Some` outside `Drop`.
    pub(crate) fn node(&self) -> &DomainNode {
        self.node
            .as_deref()
            .expect("a live condition always holds its node")
    }

    /// Node identity for memoized walks — shared subtrees are one
    /// entry.
    pub(crate) fn id(&self) -> *const DomainNode {
        Arc::as_ptr(
            self.node
                .as_ref()
                .expect("a live condition always holds its node"),
        )
    }

    /// The domain a `Sensitivity: Study` condition checks for —
    /// `Some` only when the whole condition is an `all` group of a
    /// single `not_exists` leaf, the published Study shape; `None`
    /// for every other tree.
    pub(crate) fn missing_study_domain(&self) -> Option<&str> {
        match self.node() {
            DomainNode::All(children) if children.len() == 1 => match children[0].node() {
                DomainNode::NotExists(domain) => Some(domain),
                _ => None,
            },
            _ => None,
        }
    }

    /// Whether this condition holds over `inventory` and the
    /// evaluated Boolean operation results `booleans`: `Some` is a
    /// definite verdict, `None` means a submitted entry without
    /// domain metadata leaves the condition undecidable. Shared
    /// subtrees evaluate once per call.
    pub(crate) fn holds(
        &self,
        inventory: &Inventory<'_>,
        booleans: &HashMap<String, (Option<bool>, &str)>,
    ) -> Option<bool> {
        let mut memo = HashMap::new();
        self.holds_memo(inventory, booleans, &mut memo)
    }

    fn holds_memo(
        &self,
        inventory: &Inventory<'_>,
        booleans: &HashMap<String, (Option<bool>, &str)>,
        memo: &mut HashMap<*const DomainNode, Option<bool>>,
    ) -> Option<bool> {
        if let Some(&holds) = memo.get(&self.id()) {
            return holds;
        }
        let holds = match self.node() {
            DomainNode::All(children) | DomainNode::Any(children) => {
                let is_all = matches!(self.node(), DomainNode::All(_));
                // `false` decides `all`, `true` decides `any`; an
                // undecidable child propagates only when no definite
                // verdict dominates.
                let mut undecidable = false;
                let mut verdict = None;
                for child in children {
                    match child.holds_memo(inventory, booleans, memo) {
                        Some(holds) if holds != is_all => {
                            verdict = Some(holds);
                            break;
                        }
                        Some(_) => {}
                        None => undecidable = true,
                    }
                }
                match verdict {
                    Some(holds) => Some(holds),
                    None if undecidable => None,
                    None => Some(is_all),
                }
            }
            DomainNode::Not(child) => child
                .holds_memo(inventory, booleans, memo)
                .map(|holds| !holds),
            DomainNode::Exists(domain) | DomainNode::NotExists(domain) => {
                let positive = matches!(self.node(), DomainNode::Exists(_));
                if inventory.has_domain(domain) {
                    Some(positive)
                } else if inventory.has_unknown_domain() {
                    None
                } else {
                    Some(!positive)
                }
            }
            DomainNode::OperationEquals { id, value } => {
                booleans.get(id).map(|(actual, _)| {
                    // A typed null is the absent Boolean value: equality
                    // never holds through an absent side. This is a
                    // definite false, not an undecidable inventory result.
                    actual.is_some_and(|actual| actual == *value)
                })
            }
        };
        memo.insert(self.id(), holds);
        holds
    }
}

impl fmt::Debug for DomainCondition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DomainCondition")
            .field("node", &self.id())
            .finish()
    }
}

impl Drop for DomainCondition {
    /// Releases the condition's node chain iteratively: dropping a
    /// deep tree through nested `Arc` drops would recurse once per
    /// level, so owned children are moved to a worklist before their
    /// parent is released.
    fn drop(&mut self) {
        let Some(node) = self.node.take() else {
            return;
        };
        let mut worklist = vec![node];
        while let Some(node) = worklist.pop() {
            let Some(node) = Arc::into_inner(node) else {
                continue;
            };
            let children = match node {
                DomainNode::All(children) | DomainNode::Any(children) => children,
                DomainNode::Not(child) => vec![child],
                DomainNode::Exists(_)
                | DomainNode::NotExists(_)
                | DomainNode::OperationEquals { .. } => Vec::new(),
            };
            for mut child in children {
                if let Some(arc) = child.node.take() {
                    worklist.push(arc);
                }
            }
        }
    }
}

/// One projected output: the declared name and, when the domain
/// resolves to a dataset, its file reference.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct DomainOutput<'n, 'a> {
    /// The declared output name — a domain code.
    pub(crate) name: &'n str,
    /// The resolved dataset file, or `None` (the native null) when no
    /// dataset lists this domain.
    pub(crate) file: Option<DomainFile<'a>>,
}

/// A dataset reference for a resolved output: the display file name
/// and the dataset ID it belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DomainFile<'a> {
    /// The display file name, verbatim.
    pub(crate) file_name: &'a str,
    /// The dataset ID of the resolved entry.
    pub(crate) dataset_id: &'a str,
}

/// Why the output names could not be projected.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ProjectionError {
    /// An output's domain matches no known entry, but a submitted
    /// entry has no domain metadata to decide it.
    UnknownDomain {
        /// The output's position in the declared name list.
        index: usize,
        /// The output name — the domain code.
        domain: String,
    },
    /// An output's domain matched more than one dataset.
    Ambiguous {
        /// The output's position in the declared name list.
        index: usize,
        /// The output name — the domain code.
        domain: String,
    },
    /// An output's domain resolved to a dataset with no file name.
    MissingFileName {
        /// The output's position in the declared name list.
        index: usize,
        /// The output name — the domain code.
        domain: String,
        /// The resolved dataset's ID.
        dataset_id: String,
    },
}

impl fmt::Display for ProjectionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownDomain { index, domain } => write!(
                f,
                "output {index} ({domain:?}) may match a submitted dataset that \
                 does not declare its domain"
            ),
            Self::Ambiguous { index, domain } => write!(
                f,
                "output {index} ({domain:?}) matches more than one dataset"
            ),
            Self::MissingFileName {
                index,
                domain,
                dataset_id,
            } => write!(
                f,
                "output {index} ({domain:?}) resolved to dataset {dataset_id:?} with no file name"
            ),
        }
    }
}

impl std::error::Error for ProjectionError {}

/// Projects one declared output name — a domain code — through the
/// inventory. A missing domain yields `file: None`; a unique match
/// yields the dataset's file name and ID; an ambiguous or
/// file-name-less match is the error.
pub(crate) fn project_output<'n, 'a>(
    name: &'n str,
    index: usize,
    inventory: &Inventory<'a>,
) -> Result<DomainOutput<'n, 'a>, ProjectionError> {
    match inventory.by_domain_file(name) {
        Resolution::Missing if inventory.has_unknown_domain() => {
            Err(ProjectionError::UnknownDomain {
                index,
                domain: name.to_string(),
            })
        }
        Resolution::Missing => Ok(DomainOutput { name, file: None }),
        Resolution::Unique(entry) => match entry.file_name() {
            Some(file_name) => Ok(DomainOutput {
                name,
                file: Some(DomainFile {
                    file_name,
                    dataset_id: entry.id(),
                }),
            }),
            None => Err(ProjectionError::MissingFileName {
                index,
                domain: name.to_string(),
                dataset_id: entry.id().to_string(),
            }),
        },
        Resolution::Ambiguous => Err(ProjectionError::Ambiguous {
            index,
            domain: name.to_string(),
        }),
    }
}

#[cfg(test)]
#[path = "domain_conditions_tests.rs"]
mod tests;
