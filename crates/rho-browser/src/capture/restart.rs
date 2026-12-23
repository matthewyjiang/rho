//! When to restart `Network` in a session, so that a page left open does not
//! grow the browser without limit.
//!
//! With `Network` on, the browser keeps something of every request until the
//! page navigates: 2.2 KB each, still there after a garbage collection
//! (chrome-headless-shell 158, over 10,000 requests of 2 KB on one page).
//! A navigation lets go of it: over 30 pages of 300 requests in one tab, the
//! renderer grew by 3 to 4 MB with `Network` on and off alike (two runs, with
//! a garbage collection before each sample). So does turning `Network` off
//! and on again, which also loses the bodies kept so far. Requests under way
//! report on, their ends too, but what happens between the two commands goes
//! unseen, so a restart waits for a moment without any.

use crate::cdp::SessionId;
use std::collections::HashMap;

/// After how many requests of one page, frame or worker its `Network`
/// restarts, once none is under way: 4 MB of the browser's memory, as much as
/// the bodies it keeps.
pub const RESTART_AFTER: usize = 2_000;

/// After how many it restarts whatever is under way, as on a page that holds
/// a stream open: twice [`RESTART_AFTER`], and so twice its memory.
pub const RESTART_AT_LATEST: usize = 2 * RESTART_AFTER;

/// Counts the requests of a tab's sessions towards their next restarts.
#[derive(Debug, Default)]
pub(super) struct Restarts {
    /// How many began in each session since its last restart or document.
    begun: HashMap<SessionId, usize>,
    /// The browser's ids of the requests under way, and the session each was
    /// last seen in: one may begin in a page's and end in its worker's.
    under_way: HashMap<String, SessionId>,
}

impl Restarts {
    pub(super) fn began(&mut self, request: &str, session: &SessionId) {
        *self.begun.entry(session.clone()).or_default() += 1;
        self.under_way.insert(request.to_owned(), session.clone());
    }

    /// `session` goes on with a request, which another may have begun.
    pub(super) fn went_on(&mut self, request: &str, session: &SessionId) {
        if let Some(held) = self.under_way.get_mut(request) {
            *held = session.clone();
        }
    }

    pub(super) fn ended(&mut self, request: &str) {
        self.under_way.remove(request);
    }

    /// `session` shows a new document, and the browser let go of what it
    /// kept for the one before.
    pub(super) fn new_document(&mut self, session: &SessionId) {
        self.begun.remove(session);
    }

    pub(super) fn is_due(&self, session: &SessionId) -> bool {
        let begun = self.begun.get(session).copied().unwrap_or(0);
        begun >= RESTART_AT_LATEST
            || (begun >= RESTART_AFTER && !self.under_way.values().any(|held| held == session))
    }

    /// `session` restarted, or ended.
    pub(super) fn restarted(&mut self, session: &SessionId) {
        self.begun.remove(session);
    }

    /// Forgets the requests under way in `session` but `kept`, since their
    /// ends may go unseen and would then hold up every restart. Returns them.
    pub(super) fn forget_under_way(
        &mut self,
        session: &SessionId,
        kept: Option<&str>,
    ) -> Vec<String> {
        let mut forgotten = Vec::new();
        self.under_way.retain(|id, held| {
            let is_kept = held != session || Some(id.as_str()) == kept;
            if !is_kept {
                forgotten.push(id.clone());
            }
            is_kept
        });
        forgotten
    }
}

#[cfg(test)]
#[path = "restart_tests.rs"]
mod tests;
