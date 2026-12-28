//! The runs turns read, until their sessions are saved with them.
//!
//! A run leaves the state file only then: one that left as a turn read it
//! would be lost with a Rho that is killed before the session is saved.

use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard, PoisonError},
};

use rho_protocol::SessionId;

use super::run::Run;

/// By the session whose turn under way was offered runs.
#[derive(Default)]
pub(super) struct Reading(Mutex<HashMap<SessionId, Turn>>);

#[derive(Default)]
struct Turn {
    /// Those it read that its session may not be saved with.
    runs: Vec<Run>,
    /// Whether the session was saved since the turn was last offered runs. It
    /// goes on once it accepts them, so that save may come before
    /// [`Reading::read`] and has them.
    saved: bool,
}

/// What a call of [`Reading`] returns is saved with its session: it is to
/// leave the state file.
impl Reading {
    fn turns(&self) -> MutexGuard<'_, HashMap<SessionId, Turn>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The turn of `session` is about to be offered runs.
    pub(super) fn offered(&self, session: &SessionId) {
        self.turns().entry(session.clone()).or_default().saved = false;
    }

    /// The turn of `session` read `runs`.
    pub(super) fn read(&self, session: &SessionId, mut runs: Vec<Run>) -> Vec<Run> {
        let mut turns = self.turns();
        let turn = turns.entry(session.clone()).or_default();
        if turn.saved {
            return runs;
        }
        turn.runs.append(&mut runs);
        runs
    }

    /// `session` was saved with all its turn read so far.
    pub(super) fn saved(&self, session: &SessionId) -> Vec<Run> {
        let mut turns = self.turns();
        let Some(turn) = turns.get_mut(session) else {
            return Vec::new();
        };
        turn.saved = true;
        std::mem::take(&mut turn.runs)
    }

    /// The turn of `session` ended. A save that failed changes nothing: the
    /// session has what the turn read.
    pub(super) fn ended(&self, session: &SessionId) -> Vec<Run> {
        let turn = self.turns().remove(session);
        turn.map(|turn| turn.runs).unwrap_or_default()
    }
}
