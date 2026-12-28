//! What turns read of the news and runs kept on disk for their sessions,
//! until the sessions are saved with it.
//!
//! It leaves its own file only then: what left as a turn read it would be
//! lost with a Rho that is killed before the session is saved.

use std::{
    collections::HashMap,
    hash::Hash,
    sync::{Mutex, MutexGuard, PoisonError},
};

/// By the session whose turn under way was offered something.
pub(crate) struct Reading<Session, Item>(Mutex<HashMap<Session, Turn<Item>>>);

struct Turn<Item> {
    /// Those it read that its session may not be saved with.
    items: Vec<Item>,
    /// Whether the session was saved since the turn was last offered some. It
    /// goes on once it accepts them, so that save may come before
    /// [`Reading::read`] and has them.
    saved: bool,
}

impl<Session, Item> Default for Reading<Session, Item> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<Item> Default for Turn<Item> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            saved: false,
        }
    }
}

/// What a call of [`Reading`] returns is saved with its session: it is to
/// leave its own file.
impl<Session: Clone + Eq + Hash, Item> Reading<Session, Item> {
    fn turns(&self) -> MutexGuard<'_, HashMap<Session, Turn<Item>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The turn of `session` is about to be offered some.
    pub(crate) fn offered(&self, session: &Session) {
        self.turns().entry(session.clone()).or_default().saved = false;
    }

    /// The turn of `session` read `items`.
    pub(crate) fn read(&self, session: &Session, mut items: Vec<Item>) -> Vec<Item> {
        let mut turns = self.turns();
        let turn = turns.entry(session.clone()).or_default();
        if turn.saved {
            return items;
        }
        turn.items.append(&mut items);
        items
    }

    /// `session` was saved with all its turn read so far.
    pub(crate) fn saved(&self, session: &Session) -> Vec<Item> {
        let mut turns = self.turns();
        let Some(turn) = turns.get_mut(session) else {
            return Vec::new();
        };
        turn.saved = true;
        std::mem::take(&mut turn.items)
    }

    /// The turn of `session` ended. A save that failed changes nothing: the
    /// session has what the turn read.
    pub(crate) fn ended(&self, session: &Session) -> Vec<Item> {
        let turn = self.turns().remove(session);
        turn.map(|turn| turn.items).unwrap_or_default()
    }
}
