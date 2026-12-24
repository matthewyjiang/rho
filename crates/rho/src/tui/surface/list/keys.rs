//! What each key does in a list.

use super::{
    menu::Pick, Action, EditKey, Grouping, Items, KeyCode, KeyEvent, KeyModifiers, LineEditor,
    List, ListRow, Mode, Scope,
};

/// How many rows a page moves by.
const PAGE: usize = 15;

/// A key as a list reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui::surface) enum ListKey {
    Up,
    Down,
    PageUp,
    PageDown,
    First,
    Last,
    Back,
    Into,
    Toggle,
    Enter,
    Next,
    Previous,
    Leave,
    Letter(char),
}

/// What a key asks of the rest of the TUI.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::tui::surface) enum Outcome {
    /// Nothing more.
    Done,
    /// The keyboard goes to the controls in the row, or past the list.
    Inside,
    /// The keyboard goes past the list.
    Out { forward: bool },
    /// The keyboard leaves the surface.
    Leave,
    /// The list sends `action` in the scope of an item.
    Send { scope: Scope, action: Box<Action> },
}

/// The list key `key` is, or `None` for a chord, which is the TUI's.
pub(in crate::tui::surface) fn key_of(key: KeyEvent) -> Option<ListKey> {
    let chord = key
        .modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
    Some(match key.code {
        KeyCode::BackTab => ListKey::Previous,
        _ if chord => return None,
        KeyCode::Up => ListKey::Up,
        KeyCode::Down => ListKey::Down,
        KeyCode::PageUp => ListKey::PageUp,
        KeyCode::PageDown => ListKey::PageDown,
        KeyCode::Home => ListKey::First,
        KeyCode::End => ListKey::Last,
        KeyCode::Left => ListKey::Back,
        KeyCode::Right => ListKey::Into,
        KeyCode::Char(' ') => ListKey::Toggle,
        KeyCode::Enter => ListKey::Enter,
        KeyCode::Tab => ListKey::Next,
        KeyCode::Esc => ListKey::Leave,
        KeyCode::Char(letter) => ListKey::Letter(letter),
        _ => return None,
    })
}

impl List {
    /// Does what `key` asks, or returns `None` for a key the list has no use
    /// for.
    pub(in crate::tui::surface) fn press(&mut self, key: KeyEvent) -> Option<Outcome> {
        let activates = matches!(key.code, KeyCode::Enter | KeyCode::Char(' '));
        self.disarmed &= activates;
        if self.disarmed {
            return Some(Outcome::Done);
        }
        let outcome = match &mut self.mode {
            Mode::Search(editor) => {
                match EditKey::apply(key, editor, |letter| !letter.is_control())? {
                    EditKey::Edited => self.search(),
                    EditKey::Done | EditKey::DoneThen(_) => self.mode = Mode::Browse,
                }
                Outcome::Done
            }
            Mode::Menu(_) => {
                self.pick(key_of(key)?);
                Outcome::Done
            }
            Mode::Browse => self.browse(key_of(key)?)?,
        };
        self.keep_place();
        self.settle();
        Some(outcome)
    }

    /// Adds pasted `text` to the search, if one is typed.
    pub(in crate::tui::surface) fn paste(&mut self, text: &str) {
        if let Mode::Search(editor) = &mut self.mode {
            editor.insert_text(&text.replace(char::is_control, " "));
            self.search();
            self.settle();
        }
    }

    fn search(&mut self) {
        if let Mode::Search(editor) = &self.mode {
            self.query = editor.value.clone();
            self.narrow(|items, query| items.search(query));
        }
    }

    /// Changes which items show, and starts again at the first.
    fn narrow(&mut self, change: impl FnOnce(&mut Items, &str)) {
        // The row left behind stays no longer.
        self.items.enter(None);
        change(&mut self.items, &self.query);
        self.cursor = None;
        self.row = 0;
        self.settle();
        self.keep_place();
    }

    fn pick(&mut self, key: ListKey) {
        let menu = self.view.menu.clone().unwrap_or_default();
        let at = match key {
            ListKey::Up | ListKey::Previous => menu.moved(-1),
            ListKey::Down | ListKey::Next => menu.moved(1),
            ListKey::PageUp => menu.moved(-(PAGE as isize)),
            ListKey::PageDown => menu.moved(PAGE as isize),
            ListKey::First => menu.moved(isize::MIN),
            ListKey::Last => menu.moved(isize::MAX),
            ListKey::Enter | ListKey::Toggle => {
                match menu.picked() {
                    Some(Pick::Standing(standing)) => self.narrow(|items, _| {
                        let only = (items.only() != Some(standing)).then_some(standing);
                        items.show_only(only);
                    }),
                    Some(Pick::Value(filter, value)) => {
                        self.narrow(|items, _| items.pick(filter, value.as_deref()));
                    }
                    None => {}
                }
                menu.at
            }
            ListKey::Letter('x') => {
                self.clear();
                menu.at
            }
            ListKey::Leave | ListKey::Letter('f') => {
                self.mode = Mode::Browse;
                return;
            }
            ListKey::Back | ListKey::Into | ListKey::Letter(_) => menu.at,
        };
        self.mode = Mode::Menu(at);
    }

    fn clear(&mut self) {
        self.query.clear();
        self.narrow(|items, _| items.clear());
    }

    fn browse(&mut self, key: ListKey) -> Option<Outcome> {
        let last = self.view.rows.len().saturating_sub(1);
        let at = self.row.min(last);
        match key {
            ListKey::Up if at == 0 => return Some(Outcome::Out { forward: false }),
            ListKey::Down if at == last => return Some(Outcome::Out { forward: true }),
            ListKey::Up => self.move_to(at - 1),
            ListKey::Down => self.move_to(at + 1),
            ListKey::PageUp => self.move_to(at.saturating_sub(PAGE)),
            ListKey::PageDown => self.move_to((at + PAGE).min(last)),
            ListKey::First => self.move_to(0),
            ListKey::Last => self.move_to(last),
            ListKey::Leave => return Some(Outcome::Leave),
            ListKey::Previous => return Some(Outcome::Out { forward: false }),
            ListKey::Next => return Some(Outcome::Inside),
            ListKey::Back => self.back(at),
            ListKey::Into => self.set_open(at, true),
            ListKey::Toggle => {
                let open = self.is_open(at);
                self.set_open(at, !open);
            }
            ListKey::Enter => {
                if let Some(send) = self.agent(at) {
                    return Some(send);
                }
                let open = self.is_open(at);
                self.set_open(at, !open);
            }
            ListKey::Letter(letter) => return self.letter(letter),
        }
        Some(Outcome::Done)
    }

    fn letter(&mut self, letter: char) -> Option<Outcome> {
        let items = &mut self.items;
        match letter {
            '/' if items.searches() => {
                self.mode = Mode::Search(LineEditor::new(self.query.clone()));
            }
            'f' => self.mode = Mode::Menu(0),
            'g' => {
                let all: Vec<Grouping> = items.groupings().iter().map(|by| by.0).collect();
                let now = all.iter().position(|by| *by == items.grouping());
                items.group_by(all[(now.unwrap_or(0) + 1) % all.len()]);
            }
            's' => {
                let orders = items.orders().count();
                let next = items.order().map_or(0, |order| order + 1);
                items.order_by((next < orders).then_some(next));
            }
            'n' => items.arrange(),
            'x' => self.clear(),
            _ => return None,
        }
        Some(Outcome::Done)
    }

    fn is_open(&self, at: usize) -> bool {
        match self.view.rows.get(at) {
            Some(ListRow::Heading { folded, .. }) => !folded,
            Some(ListRow::Item { open, .. }) => *open,
            Some(ListRow::Asks { folded }) => *folded == 0,
            None => false,
        }
    }

    fn set_open(&mut self, at: usize, open: bool) {
        let Some(row) = self.view.rows.get(at).cloned() else {
            return;
        };
        match row {
            ListRow::Heading { group, .. } => self.items.set_folded(&group, !open),
            ListRow::Item { row, .. } => {
                if self.items.spec().details.is_some() {
                    self.items.set_open(&row.id, open);
                }
            }
            ListRow::Asks { .. } => self.items.show_all_asks(open),
        }
    }

    /// Closes the row, or goes to its heading.
    fn back(&mut self, at: usize) {
        let rows = &self.view.rows;
        let closes = self.is_open(at) && !matches!(rows.get(at), Some(ListRow::Asks { .. }));
        if closes {
            self.set_open(at, false);
            return;
        }
        let heading = |row: &ListRow| matches!(row, ListRow::Heading { .. });
        let outer = rows[..at.min(rows.len())].iter().rposition(heading);
        if let Some(outer) = outer {
            self.move_to(outer);
        }
    }

    /// The event that opens the agent on the row, if it has one.
    fn agent(&self, at: usize) -> Option<Outcome> {
        let ListRow::Item {
            row, at: Some(at), ..
        } = self.view.rows.get(at)?
        else {
            return None;
        };
        row.agent.as_ref()?;
        Some(Outcome::Send {
            scope: self.items.scope(*at),
            action: Box::new(self.items.spec().open.clone()?),
        })
    }
}
