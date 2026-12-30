//! Element refs: the `ref_N` names `read_page` and `find` give a tab's
//! elements, which later calls pass back to act on one.
//!
//! A ref names a node of one document, the page's or a frame's, and keeps its
//! number for as long as the page's document does, so a second read names an
//! element as the first did. A new document's node ids can repeat the old
//! one's, since it may render in a new process, so an old ref must not reach a
//! new node: it goes stale with its document. A new page starts the numbering
//! over; a frame that navigates takes only its own refs with it.

use rho_browser::cdp::BackendNodeId;
use rho_browser::frames::DocumentId;
use std::collections::HashMap;

/// What a ref names.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct Element {
    pub(super) document: DocumentId,
    pub(super) node: BackendNodeId,
}

/// One tab's refs, for one document of its page.
#[derive(Debug, Default)]
pub(super) struct Refs {
    page: Option<DocumentId>,
    numbers: HashMap<Element, usize>,
    /// The element of each ref, by its number less one.
    elements: Vec<Element>,
}

/// A ref that names no element the tab shows now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StaleRef(pub(super) String);

impl std::fmt::Display for StaleRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} is stale or not found on the current page. Re-read the page to get fresh references.",
            self.0
        )
    }
}

impl Refs {
    /// Forgets every ref when the tab's page is no longer `page`.
    pub(super) fn follow(&mut self, page: &DocumentId) {
        if self.page.as_ref() != Some(page) {
            *self = Self {
                page: Some(page.clone()),
                ..Self::default()
            };
        }
    }

    /// The ref of `node` in `document`, giving it the next number the first
    /// time.
    pub(super) fn name(&mut self, document: &DocumentId, node: BackendNodeId) -> String {
        let element = Element {
            document: document.clone(),
            node,
        };
        let number = *self.numbers.entry(element).or_insert_with_key(|element| {
            self.elements.push(element.clone());
            self.elements.len()
        });
        format!("ref_{number}")
    }

    /// What `name`, such as `ref_3`, names. Its document may be gone since.
    pub(super) fn element(&self, name: &str) -> Result<&Element, StaleRef> {
        name.strip_prefix("ref_")
            .and_then(|number| number.parse::<usize>().ok()?.checked_sub(1))
            .and_then(|index| self.elements.get(index))
            .ok_or_else(|| StaleRef(name.to_owned()))
    }
}

#[cfg(test)]
#[path = "refs_tests.rs"]
mod tests;
