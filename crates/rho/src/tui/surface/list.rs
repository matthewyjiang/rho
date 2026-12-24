//! What the person does in an `Items`: where they are, what is open, and
//! what each key asks. The data is `rho_a2ui`'s, which
//! says which rows show; drawing is `render::list`'s.
//!
//! A row is named by what it is, not by its place, so the cursor stays on
//! the same item or heading when the data changes around it.

use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rho_a2ui::{
    Action, DataModel, Group, Grouping, Items, ItemsSpec, Line, Pointer, Row, Scope, Standing,
    Surface, Unseen,
};

use super::focus::EditKey;
use crate::tui::line_editor::LineEditor;

mod keys;
mod menu;

pub(super) use keys::Outcome;
pub(super) use menu::{Menu, MenuLine};

/// One list on the person's screen.
pub(super) struct List {
    items: Box<Items>,
    cursor: Option<Place>,
    /// Where the cursor's row was, for when that row is gone.
    row: usize,
    mode: Mode,
    query: String,
    /// The answer sent for an item, and the question it answers.
    answered: HashMap<String, (String, String)>,
    /// Whether Enter does nothing until another key was pressed.
    disarmed: bool,
    /// Whether the keyboard is in the list, so that no row may move.
    held: bool,
    view: Arc<ListView>,
}

enum Mode {
    Browse,
    Search(LineEditor),
    Menu(usize),
}

/// What a row is, whatever its place.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Place {
    Heading(Group),
    Item(String),
    Asks,
}

/// A row of the list.
#[derive(Clone, Debug)]
pub(super) enum ListRow {
    Heading {
        group: Group,
        name: String,
        count: usize,
        standings: Vec<(Standing, usize)>,
        folded: bool,
    },
    Item {
        row: Arc<Row>,
        at: Option<usize>,
        open: bool,
        /// What its second line says.
        line: Vec<String>,
        sent: Option<String>,
    },
    Asks {
        folded: usize,
    },
}

/// A list as it stands, to draw. Two are equal when nothing happened in
/// between: comparing what they hold would read every row of both.
#[derive(Clone, Debug, Default)]
pub(super) struct ListView {
    revision: u64,
    pub(super) rows: Vec<ListRow>,
    pub(super) cursor: Option<usize>,
    pub(super) head: Head,
    pub(super) menu: Option<Menu>,
    /// Whether the layout lets a row open its agent.
    pub(super) opens_agents: bool,
}

/// What stands above the rows.
#[derive(Clone, Debug, Default)]
pub(super) struct Head {
    pub(super) total: usize,
    pub(super) shown: usize,
    pub(super) narrowed: bool,
    pub(super) searches: bool,
    pub(super) counts: Vec<(Standing, usize)>,
    pub(super) only: Option<Standing>,
    pub(super) query: String,
    /// The caret in the query, while it is typed.
    pub(super) caret: Option<usize>,
    /// What is picked, as `label: value`.
    pub(super) picked: Vec<String>,
    /// What the person grouped and ordered by, when it isn't the default.
    pub(super) grouping: Option<String>,
    pub(super) order: Option<String>,
    pub(super) unseen: Unseen,
}

impl PartialEq for ListView {
    fn eq(&self, other: &Self) -> bool {
        self.revision == other.revision
    }
}

impl List {
    /// The list `component` of `surface` is in `scope`, if it is one.
    pub(super) fn read(surface: &Surface, component: &str, scope: &Scope) -> Option<Self> {
        let spec = ItemsSpec::read(surface, component, scope).ok()?;
        let mut items = Box::new(Items::new(spec));
        let at = items.spec().list.clone();
        items.written(surface.data(), &at);
        let mut list = Self {
            items,
            cursor: None,
            row: 0,
            mode: Mode::Browse,
            query: String::new(),
            answered: HashMap::new(),
            disarmed: false,
            held: false,
            view: Arc::default(),
        };
        list.settle();
        Some(list)
    }

    /// Takes over what changed in the data: all of it, or what was
    /// `written`. Says no when the layout now says something else, and the
    /// list has to be read again.
    pub(super) fn update(
        &mut self,
        surface: &Surface,
        component: &str,
        scope: &Scope,
        written: Option<&[Pointer]>,
    ) -> bool {
        let Ok(spec) = ItemsSpec::read(surface, component, scope) else {
            return false;
        };
        if spec != *self.items.spec() {
            return false;
        }
        let data: &DataModel = surface.data();
        let whole = [spec.list];
        let mut touched = false;
        for path in written.unwrap_or(&whole) {
            touched |= self.items.written(data, path);
        }
        if !touched {
            return true;
        }
        let items = &self.items;
        self.answered.retain(|id, (_, question)| {
            let ask = items.row(id).and_then(|row| row.ask.as_ref());
            ask.is_some_and(|ask| ask.text == *question)
        });
        self.settle();
        true
    }

    /// Takes the keyboard back from a control that went away.
    pub(super) fn disarm(&mut self) {
        self.disarmed = true;
    }

    pub(super) fn view(&self) -> &Arc<ListView> {
        &self.view
    }

    pub(super) fn items(&self) -> &Items {
        &self.items
    }

    /// Says whether the keyboard is in the list. While it is, new data
    /// moves no row. Returns whether that changed anything.
    pub(super) fn hold(&mut self, held: bool) -> bool {
        if self.held == held {
            return false;
        }
        self.held = held;
        if held {
            self.keep_place();
        } else {
            self.mode = Mode::Browse;
            self.items.leave();
        }
        self.settle();
        true
    }

    /// Marks the question of item `id` as answered.
    pub(super) fn answer(&mut self, id: &str, answer: String, question: String) {
        self.answered.insert(id.to_owned(), (answer, question));
        self.settle();
    }

    pub(super) fn clear_answers(&mut self) -> bool {
        let answered = !self.answered.is_empty();
        if answered {
            self.answered.clear();
            self.settle();
        }
        answered
    }

    /// Keeps the item under the cursor where it is, though the data or a
    /// filter drops it.
    fn keep_place(&mut self) {
        if !self.held {
            return;
        }
        if self.cursor.is_none() {
            let first = |row: &ListRow| !matches!(row, ListRow::Heading { .. });
            let at = self.view.rows.iter().position(first).unwrap_or(0);
            self.move_to(at);
        }
        let on = match &self.cursor {
            Some(Place::Item(id)) => Some(id.as_str()),
            Some(Place::Heading(_) | Place::Asks) | None => None,
        };
        self.items.enter(on);
    }

    fn move_to(&mut self, row: usize) {
        if let Some(there) = self.view.rows.get(row) {
            self.cursor = Some(place_of(there));
            self.row = row;
        }
    }

    /// Makes the view say what the list now is.
    fn settle(&mut self) {
        static REVISION: AtomicU64 = AtomicU64::new(1);
        let rows = self.rows();
        let find = |place: &Place| rows.iter().position(|row| place_of(row) == *place);
        let on = self.cursor.as_ref().and_then(find);
        let cursor = match (&self.cursor, on) {
            (None, _) => None,
            (Some(_), Some(on)) => Some(on),
            (Some(_), None) => rows.len().checked_sub(1).map(|last| self.row.min(last)),
        };
        let menu = match self.mode {
            Mode::Menu(at) => Some(Menu::of(&self.items, at)),
            Mode::Browse | Mode::Search(_) => None,
        };
        self.view = Arc::new(ListView {
            opens_agents: self.items.spec().open.is_some(),
            revision: REVISION.fetch_add(1, Ordering::Relaxed),
            head: self.head(),
            menu,
            cursor,
            rows,
        });
        if let Some(cursor) = cursor {
            self.move_to(cursor);
        }
    }

    fn rows(&self) -> Vec<ListRow> {
        let items = &self.items;
        let mut rows = Vec::new();
        let mut under = Group::Rest;
        for line in items.lines() {
            match line {
                Line::Heading {
                    group,
                    name,
                    count,
                    standings,
                    folded,
                } => {
                    under = group.clone();
                    rows.push(ListRow::Heading {
                        group,
                        name,
                        count,
                        standings,
                        folded,
                    });
                }
                Line::Asks { folded } => rows.push(ListRow::Asks { folded }),
                Line::Item { row, at, open } => {
                    let line = items.second_line(&row, &under);
                    let line = line.into_iter().map(str::to_owned).collect();
                    rows.push(ListRow::Item {
                        sent: self.answered.get(&row.id).map(|(answer, _)| answer.clone()),
                        row,
                        at,
                        open,
                        line,
                    });
                }
            }
        }
        rows
    }

    fn head(&self) -> Head {
        let items = &self.items;
        let counts = items.counts();
        let shown = items.shown();
        let groupings = items.groupings();
        let grouping = groupings
            .iter()
            .skip(1)
            .find(|(grouping, _)| *grouping == items.grouping())
            .map(|(_, label)| (*label).to_owned());
        let mut picked: Vec<String> = Vec::new();
        for (filter, label) in items.filters().enumerate() {
            let offers = items
                .offers(filter)
                .into_iter()
                .filter(|offer| offer.picked);
            let names: Vec<String> = offers.map(|offer| offer.name).collect();
            if !names.is_empty() {
                picked.push(format!("{label}: {}", names.join(", ")));
            }
        }
        Head {
            total: items.total(),
            shown,
            narrowed: items.is_narrowed(),
            searches: items.searches(),
            counts,
            only: items.only(),
            query: self.query.clone(),
            caret: match &self.mode {
                Mode::Search(editor) => Some(editor.cursor),
                Mode::Browse | Mode::Menu(_) => None,
            },
            picked,
            grouping,
            order: items
                .order()
                .and_then(|order| items.orders().nth(order))
                .map(str::to_owned),
            unseen: items.unseen(),
        }
    }
}

fn place_of(row: &ListRow) -> Place {
    match row {
        ListRow::Heading { group, .. } => Place::Heading(group.clone()),
        ListRow::Item { row, .. } => Place::Item(row.id.clone()),
        ListRow::Asks { .. } => Place::Asks,
    }
}

#[cfg(test)]
#[path = "list_tests.rs"]
mod tests;
