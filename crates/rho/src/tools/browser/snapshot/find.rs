//! Finding elements of a page and its frames by a description.

use super::{is_interactive, role, write_element, Document, Inside, Kind, Page, Unread};
use crate::tools::browser::refs::Refs;
use rho_browser::cdp::accessibility::AxNode;

/// Up to `limit` elements of `documents`, the page's first, that match
/// `query`, best first, each with its ref in `refs`. Every word of the query
/// counts: one found in an element's role, name or value scores a point, and a
/// role also answers to its plain names, so "search field" finds a
/// `searchbox`. Of equal matches the page's own come first, so that a frame
/// cannot crowd them out.
pub(in super::super) fn find(
    documents: &[Document],
    query: &str,
    limit: usize,
    refs: &mut Refs,
) -> Vec<String> {
    let words: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty() && !STOP_WORDS.contains(word))
        .map(str::to_lowercase)
        .collect();
    if words.is_empty() {
        return Vec::new();
    }
    let mut matches: Vec<((usize, bool, bool), &Document, &AxNode)> = elements(documents)
        .into_iter()
        .filter_map(|(at, node)| {
            let haystack = haystack(node);
            let score = words
                .iter()
                .filter(|word| haystack.contains(word.as_str()))
                .count();
            let rank = (score, /*the page's own*/ at == 0, is_interactive(node));
            (score > 0).then_some((rank, &documents[at], node))
        })
        .collect();
    // Stable, so equal ones stay in page order.
    matches.sort_by_key(|(rank, _, _)| std::cmp::Reverse(*rank));
    matches
        .into_iter()
        .take(limit)
        .map(|(_, document, node)| {
            let inner = match document.inside(node) {
                Some(Inside::Document(inner)) => documents[*inner].site.as_ref(),
                _ => None,
            };
            let site = match (inner, &document.site) {
                (Some(site), _) => site.of_frame(),
                (None, Some(site)) => site.within(),
                (None, None) => String::new(),
            };
            let mut line = String::new();
            write_element(&mut line, node, 0, &site, &document.id, refs);
            line.pop();
            line
        })
        .collect()
}

/// Every element of the page and of the frames that show in it, each with its
/// document's index: the page's own first, in page order.
fn elements(documents: &[Document]) -> Vec<(usize, &AxNode)> {
    let mut elements = Vec::new();
    let mut reached = vec![0];
    let mut next = 0;
    while let Some(&at) = reached.get(next) {
        let document = &documents[at];
        for index in Page::new(document).document_order() {
            let node = &document.tree[index];
            if matches!(document.kind(node, /*start*/ false), Kind::Element) {
                elements.push((at, node));
                if let Some(Inside::Document(inner)) = document.inside(node) {
                    reached.push(*inner);
                }
            }
        }
        next += 1;
    }
    elements
}

/// The frames in `documents` that could not be read.
pub(in super::super) fn unread(documents: &[Document], refs: &mut Refs) -> Unread {
    let mut unread = Unread::default();
    for (at, node) in elements(documents) {
        let document = &documents[at];
        if let (Some(owner), Some(Inside::Unread(why))) =
            (node.backend_dom_node_id, document.inside(node))
        {
            unread.add(refs.name(&document.id, owner), why);
        }
    }
    unread
}

const STOP_WORDS: [&str; 11] = [
    "a", "an", "the", "to", "for", "of", "on", "in", "with", "and", "or",
];

fn haystack(node: &AxNode) -> String {
    let role = role(node);
    let mut haystack = format!("{role} {} ", role_aliases(role));
    for value in [&node.name, &node.value, &node.description]
        .into_iter()
        .flatten()
    {
        if let Some(text) = value.as_str() {
            haystack.push_str(text);
            haystack.push(' ');
        }
    }
    haystack.to_lowercase()
}

/// Plain names a request may use for a role.
fn role_aliases(role: &str) -> &'static str {
    match role {
        "textbox" | "searchbox" | "combobox" => "field input box text search",
        "checkbox" | "switch" => "check box toggle",
        "radio" => "option choice",
        "img" | "image" => "image picture",
        "heading" => "title header",
        "navigation" => "nav menu",
        "listbox" => "list select dropdown",
        _ => "",
    }
}
