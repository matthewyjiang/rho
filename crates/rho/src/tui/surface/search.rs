//! Search in a long vertical `List`. The agent writes a plain `List`; the
//! terminal adds the search, which hides rows and stays in this process.
//!
//! [`LongList`] is the list as the agent wrote it, part of the surface's
//! tree. A [`Search`] is what the reader typed, and [`Shown`] is what that
//! leaves of the list. The tree doesn't depend on the search, so typing
//! rebuilds none of it and a hidden row keeps everything it had.

use std::{
    collections::{hash_map::Entry, HashMap, HashSet},
    ops::Range,
    sync::Arc,
};

use rho_a2ui::{ChildRef, MessageProcessor, Resolved};

use super::{
    store::SurfaceStore,
    tree::{Align, Builder, Control, Node, Properties, SurfaceTree, Target, MAX_NODES},
};
use crate::tui::line_editor::LineEditor;
use rho_sessions::tools::ui::{surface_children, Components};

/// A list with this many rows gets a search. With one line per row, a title
/// and a frame, it no longer fits on a terminal of 24 lines and still fits
/// on one of 40.
const SEARCHED_FROM: usize = 20;

/// What each row of a list says, by the list's surface and component.
pub(super) type RowTexts = HashMap<(String, Target), Arc<[String]>>;

/// What the reader typed for one list, and the row they were at last.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Search {
    text: String,
    /// The caret, in characters from the start.
    cursor: usize,
    /// Whether it was typed in since the last update. A list that shrank keeps
    /// the field that long after it was cleared, under the reader's keyboard.
    edited: bool,
    /// `None` starts at the first row.
    reading: Option<Target>,
}

/// A `List` with a search.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct LongList {
    /// The search field's stop.
    pub(super) focus: usize,
    pub(super) align: Align,
    /// At least one.
    pub(super) rows: Vec<ListRow>,
    /// The rows after [`MAX_NODES`], which are neither drawn nor searched.
    pub(super) cut: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct ListRow {
    target: Target,
    pub(super) node: Node,
    /// Whether the agent put a divider between it and the row above.
    pub(super) divided: bool,
    /// The keyboard's stops in it.
    stops: Range<usize>,
    /// Its own stop, for a row without a control: the window follows the
    /// keyboard, so the keyboard has to reach every row.
    pub(super) focus: Option<usize>,
}

/// What the search leaves of one [`LongList`].
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Shown {
    pub(super) text: String,
    pub(super) cursor: usize,
    /// The rows that match, as indices into the list's, in its order.
    pub(super) rows: Vec<usize>,
    /// The row the window follows, an index into `rows`.
    pub(super) reading: Option<usize>,
}

impl Builder<'_> {
    /// The list of `children` with a search, or `None` if it gets none.
    pub(super) fn long_list(
        &mut self,
        target: &Target,
        children: &[ChildRef],
        align: Align,
        depth: usize,
    ) -> Option<Node> {
        let search = self.local.searches.get(target);
        // A list that shrinks during a search keeps the field typed into.
        let searched = search.is_some_and(|search| search.edited || !search.text.is_empty());
        if self.in_long_list || !searched && children.len() < SEARCHED_FROM {
            return None;
        }
        let components = Components::of(self.processor.surface(self.surface)?);
        let is_divider = |child: &ChildRef| components.kind(&child.id) == Some("Divider");
        let rows = children.iter().filter(|child| !is_divider(child)).count();
        // Nothing to search: no rows, or the surface is full before the first.
        let empty = rows == 0 || self.nodes == MAX_NODES;
        if empty || !searched && rows < SEARCHED_FROM || holds_input(&components, children) {
            return None;
        }
        self.in_long_list = true;
        let mut list = LongList {
            focus: self.focusable(target.clone(), Control::Search),
            align,
            rows: Vec::with_capacity(rows),
            cut: 0,
        };
        let mut divided = false;
        for child in children {
            if is_divider(child) {
                divided = true;
                continue;
            }
            if self.nodes == MAX_NODES {
                list.cut += 1;
                continue;
            }
            let first = self.focusables.len();
            let node = self.node(child, depth + 1);
            let target = Target {
                component: child.id.clone(),
                scope: child.scope.clone(),
            };
            let focus = (self.focusables.len() == first)
                .then(|| self.focusable(target.clone(), Control::Row));
            list.rows.push(ListRow {
                target,
                node,
                divided: std::mem::take(&mut divided),
                stops: first..self.focusables.len(),
                focus,
            });
        }
        self.in_long_list = false;
        self.lists.push(list);
        Some(Node::LongList(self.lists.len() - 1))
    }
}

/// Whether a row takes input, in closed content too: a search could hide a
/// question that is still open, or a field whose check fails.
fn holds_input(components: &Components<'_>, rows: &[ChildRef]) -> bool {
    let reached: HashSet<&str> = components.reached(rows.iter().map(|row| row.id.as_str()));
    reached.into_iter().any(|id| {
        matches!(
            components.kind(id),
            Some("TextField" | "DateTimeInput" | "ChoicePicker" | "CheckBox" | "Slider")
        )
    })
}

/// What `row` says, in lower case, with what it opens to: its texts, titles
/// and button labels, as written, and what its media are said to show.
fn row_text(processor: &MessageProcessor, surface: &str, row: &Target) -> String {
    let mut said = String::new();
    let mut pending = vec![(row.component.clone(), row.scope.clone())];
    // As many as a surface draws, should a row contain itself.
    for _ in 0..MAX_NODES {
        let Some((id, scope)) = pending.pop() else {
            break;
        };
        let Some(component) = processor.resolve(surface, &id, &scope) else {
            continue;
        };
        let mut say = |properties: &Properties<'_>| {
            for name in ["text", "title", "description"] {
                said.push_str(&properties.text(name));
                said.push('\n');
            }
        };
        say(&Properties(&component.properties));
        for property in component.properties.values() {
            if let Resolved::List(items) = property {
                for item in items {
                    if let Resolved::Object(tab) = item {
                        say(&Properties(tab));
                    }
                }
            }
            surface_children(property, &mut pending);
        }
    }
    said.to_lowercase()
}

impl SurfaceStore {
    /// What the reader's searches leave of the lists in `tree`.
    pub(super) fn searches(&self, surface: &str, tree: &SurfaceTree) -> Vec<Shown> {
        let shown = |list: &LongList| {
            let target = tree.search_target(list);
            let search = self.search(surface, target);
            let typed = search.text.to_lowercase();
            let words: Vec<&str> = typed.split_whitespace().collect();
            let rows: Vec<usize> = if words.is_empty() {
                (0..list.rows.len()).collect()
            } else {
                let texts = self.row_texts(surface, target, &list.rows);
                let matches = |text: &String| words.iter().all(|word| text.contains(word));
                (0..texts.len())
                    .filter(|&row| matches(&texts[row]))
                    .collect()
            };
            let reading = search.reading.and_then(|reading| {
                let is_it = |&row: &usize| list.rows[row].target == reading;
                rows.iter().position(is_it)
            });
            Shown {
                text: search.text,
                cursor: search.cursor,
                rows,
                reading,
            }
        };
        tree.lists.iter().map(shown).collect()
    }

    /// What each of `rows`, the rows of the list `target`, says.
    fn row_texts(&self, surface: &str, target: &Target, rows: &[ListRow]) -> Arc<[String]> {
        let read = || -> Arc<[String]> {
            let rows = rows.iter();
            rows.map(|row| row_text(&self.processor, surface, &row.target))
                .collect()
        };
        let mut kept = self.row_texts.borrow_mut();
        match kept.entry((surface.to_owned(), target.clone())) {
            Entry::Vacant(entry) => entry.insert(read()).clone(),
            Entry::Occupied(mut entry) => {
                // How many rows are cut off depends on what is open.
                if entry.get().len() != rows.len() {
                    entry.insert(read());
                }
                entry.get().clone()
            }
        }
    }

    fn search(&self, surface: &str, target: &Target) -> Search {
        let search = self.local.get(surface);
        search
            .and_then(|local| local.searches.get(target))
            .cloned()
            .unwrap_or_default()
    }

    fn set_search(&mut self, surface: &str, target: &Target, search: Search) {
        let local = self.local.entry(surface.to_owned()).or_default();
        local.searches.insert(target.clone(), search);
    }

    /// Whether something is typed in the search of `target`, a long list.
    pub(super) fn is_searched(&self, surface: &str, target: &Target) -> bool {
        !self.search(surface, target).text.is_empty()
    }

    /// Applies `edit` to the search of `target`, a long list, whose window
    /// goes to the first rows.
    pub(super) fn edit_search(
        &mut self,
        surface: &str,
        target: &Target,
        edit: impl FnOnce(&mut LineEditor),
    ) {
        let search = self.search(surface, target);
        let mut editor = LineEditor::new(search.text);
        editor.cursor = search.cursor;
        edit(&mut editor);
        let search = Search {
            text: editor.value,
            cursor: editor.cursor,
            edited: true,
            reading: None,
        };
        self.set_search(surface, target, search);
    }

    /// Remembers for the long lists in `tree` that the keyboard is on `stop`,
    /// so that a window stays where it is once the keyboard has left it.
    pub(super) fn follow_keyboard(&mut self, surface: &str, tree: &SurfaceTree, stop: usize) {
        for list in &tree.lists {
            let reading = if stop == list.focus {
                None
            } else if let Some(row) = list.row_of(stop) {
                Some(list.rows[row].target.clone())
            } else {
                continue;
            };
            let target = tree.search_target(list);
            let search = self.search(surface, target);
            self.set_search(surface, target, Search { reading, ..search });
        }
    }
}

impl Search {
    /// The agent updated the surface.
    pub(super) fn settle(&mut self) {
        self.edited = false;
    }
}

impl LongList {
    /// The row that has `stop`.
    pub(super) fn row_of(&self, stop: usize) -> Option<usize> {
        let row = self.rows.partition_point(|row| row.stops.end <= stop);
        self.rows.get(row)?.stops.contains(&stop).then_some(row)
    }
}

impl SurfaceTree {
    /// The component that `list` is.
    fn search_target(&self, list: &LongList) -> &Target {
        &self.focusables[list.focus].target
    }

    /// Whether `stop` is in a row that `searches` hide.
    pub(super) fn hides(&self, searches: &[Shown], stop: usize) -> bool {
        self.lists.iter().zip(searches).any(|(list, shown)| {
            let row = list.row_of(stop);
            row.is_some_and(|row| shown.rows.binary_search(&row).is_err())
        })
    }

    /// The stop after `stop`, or before it, that `searches` don't hide.
    pub(super) fn next_stop(&self, searches: &[Shown], stop: usize, forward: bool) -> usize {
        let stops = self.focusables.len();
        (1..stops)
            .map(|step| if forward { step } else { stops - step })
            .map(|step| (stop + step) % stops)
            .find(|&next| !self.hides(searches, next))
            .unwrap_or(stop)
    }
}

#[cfg(test)]
#[path = "search_tests.rs"]
mod tests;
