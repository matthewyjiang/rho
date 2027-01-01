//! The order of the list, and which entries of a family show. Pure.

use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
};

use super::nodes::Node;
use crate::tui::session_states::SessionState;

/// A listed row: an entry and how it hangs in its family.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Row {
    /// Its place among the entries.
    pub(super) node: usize,
    /// How many shown rows lead to it: 0 for one nothing listed started.
    pub(super) depth: usize,
    pub(super) heading: Option<super::dock::Group>,
    /// How many others it and those it started, started in turn.
    pub(super) children: usize,
    pub(super) unfolded: bool,
    /// Whether no other row at its depth follows in its family.
    pub(super) last: bool,
    /// Whether the filter found it, rather than one of its family.
    pub(super) matches: bool,
}

/// The rows of `nodes`: each family where its starter goes, or first when
/// one of it needs the person; newest first among equals. What a session
/// started is folded under it unless its key is in `unfolded`, but for one
/// that needs the person, or that `filter` finds. The one with the key
/// `kept` shows in any case.
pub(super) fn rows(
    nodes: &[Node],
    unfolded: &HashSet<String>,
    filter: &str,
    kept: Option<&str>,
) -> Vec<Row> {
    let words: Vec<String> = filter
        .to_lowercase()
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    let mut families = Families::of(nodes);
    let matches: Vec<bool> = nodes
        .iter()
        .map(|node| kept == Some(&node.key) || words.iter().all(|word| node.search.contains(word)))
        .collect();
    let mut roots = Vec::new();
    for root in std::mem::take(&mut families.roots) {
        let members = families.members(root);
        if !members.iter().any(|&member| matches[member]) {
            continue;
        }
        let asks = members
            .iter()
            .any(|&member| nodes[member].state == SessionState::NeedsYou);
        let state = if asks {
            SessionState::NeedsYou
        } else {
            nodes[root].state
        };
        let group = if asks && nodes[root].talk.is_none() {
            super::dock::Group::NeedsYou
        } else {
            nodes[root].group()
        };
        let queued = state == SessionState::Queued;
        roots.push((group, queued, Reverse(nodes[root].since), state, root));
    }
    roots.sort();
    let mut shown = Shown {
        nodes,
        families: &families,
        unfolded,
        matches: &matches,
        filtered: !words.is_empty(),
        kept,
        rows: Vec::new(),
    };
    let mut previous = None;
    for (group, _, _, _, root) in roots {
        let index = shown.rows.len();
        shown.add(root, 0, /*starter_unfolded*/ true);
        if previous != Some(group) {
            shown.rows[index].heading = Some(group);
            previous = Some(group);
        }
    }
    let mut rows = shown.rows;
    mark_last(&mut rows);
    rows
}

/// Who started whom.
struct Families {
    roots: Vec<usize>,
    /// In list order.
    children: HashMap<usize, Vec<usize>>,
}

impl Families {
    fn of(nodes: &[Node]) -> Self {
        let at: HashMap<&str, usize> = nodes
            .iter()
            .enumerate()
            .map(|(at, node)| (node.key.as_str(), at))
            .collect();
        let parent = |node: usize| {
            nodes[node]
                .parent
                .as_deref()
                .and_then(|key| at.get(key).copied())
        };
        let mut families = Self {
            roots: Vec::new(),
            children: HashMap::new(),
        };
        for node in 0..nodes.len() {
            // Two that name each other as their starter would show nowhere:
            // the walk up from either comes back to it.
            let mut up = parent(node);
            let mut steps = 0;
            while let Some(at) = up.filter(|&at| at != node && steps < nodes.len()) {
                up = parent(at);
                steps += 1;
            }
            match parent(node).filter(|_| up.is_none()) {
                Some(parent) => families.children.entry(parent).or_default().push(node),
                None => families.roots.push(node),
            }
        }
        for children in families.children.values_mut() {
            children.sort_by_key(|&child| (nodes[child].state, Reverse(nodes[child].since), child));
        }
        families
    }

    fn children(&self, node: usize) -> &[usize] {
        self.children.get(&node).map_or(&[], Vec::as_slice)
    }

    /// `node` and all that came of it.
    fn members(&self, node: usize) -> Vec<usize> {
        let mut members = vec![node];
        let mut next = 0;
        while let Some(&member) = members.get(next) {
            members.extend(self.children(member));
            next += 1;
        }
        members
    }
}

struct Shown<'a> {
    nodes: &'a [Node],
    families: &'a Families,
    unfolded: &'a HashSet<String>,
    matches: &'a [bool],
    filtered: bool,
    kept: Option<&'a str>,
    rows: Vec<Row>,
}

impl Shown<'_> {
    /// Adds `node` if it shows, then what it started, `depth` shown rows
    /// down.
    fn add(&mut self, node: usize, depth: usize, starter_unfolded: bool) {
        let entry = &self.nodes[node];
        let unfolded = self.unfolded.contains(&entry.key);
        let open = if entry.talk.is_some() {
            !self.filtered
        } else {
            starter_unfolded
        };
        let shows = depth == 0
            || open
            || entry.state == SessionState::NeedsYou
            || self.kept == Some(&entry.key)
            || (self.filtered && self.matches[node]);
        if shows {
            self.rows.push(Row {
                node,
                depth,
                heading: None,
                children: self.families.members(node).len() - 1,
                unfolded,
                last: true,
                matches: self.matches[node],
            });
        }
        let depth = if shows { depth + 1 } else { depth };
        for &child in self.families.children(node) {
            self.add(child, depth, unfolded && shows);
        }
    }
}

fn mark_last(rows: &mut [Row]) {
    // Whether a row at each depth follows, as seen from the end.
    let mut follows: Vec<bool> = Vec::new();
    for row in rows.iter_mut().rev() {
        follows.resize(follows.len().max(row.depth + 1), false);
        row.last = !follows[row.depth];
        follows[row.depth] = true;
        // Deeper rows after this one hang under it, not beside those before.
        follows.truncate(row.depth + 1);
    }
}

#[cfg(test)]
#[path = "rows_tests.rs"]
mod tests;
