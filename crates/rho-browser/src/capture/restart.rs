//! When to restart `Network` in a session, so that a page left open does not
//! grow the browser without limit.
//!
//! With `Network` on, the browser keeps something of every request until the
//! page navigates: 2.2 KB each, still there after a garbage collection
//! (chrome-headless-shell 158, over 10,000 requests of 2 KB on one page).
//! Turning it off and on again lets go of that, and of the bodies
//! kept so far. Requests under way report on, their ends too, but what
//! happens between the two commands goes unseen, so a restart waits for a
//! moment without any.

use crate::Event;
use std::collections::HashSet;

/// After how many requests of a session its `Network` restarts, once none is
/// under way: 4 MB of the browser's memory, as much as the bodies it keeps.
pub const RESTART_AFTER: usize = 2_000;

/// After how many it restarts whatever is under way, as on a page that holds
/// a stream open: twice [`RESTART_AFTER`], and so twice its memory.
pub const RESTART_AT_LATEST: usize = 2 * RESTART_AFTER;

/// Counts a session's requests towards its next restart.
#[derive(Debug, Default)]
pub(super) struct Restarts {
    /// How many began since the last restart.
    begun: usize,
    /// The browser's ids of those under way.
    under_way: HashSet<String>,
}

impl Restarts {
    pub(super) fn event(&mut self, event: &Event) {
        let is_beginning = match event.method.as_str() {
            "Network.requestWillBeSent" | "Network.webSocketCreated" => true,
            "Network.loadingFinished" | "Network.loadingFailed" | "Network.webSocketClosed" => {
                false
            }
            _ => return,
        };
        let Some(id) = event.params["requestId"].as_str() else {
            return;
        };
        if is_beginning {
            self.begun += 1;
            self.under_way.insert(id.to_owned());
        } else {
            self.under_way.remove(id);
        }
    }

    /// Events were lost, maybe the ends of requests under way.
    pub(super) fn lagged(&mut self) {
        self.under_way.clear();
    }

    /// Whether to restart now.
    pub(super) fn is_due(&self) -> bool {
        self.begun >= RESTART_AT_LATEST
            || (self.begun >= RESTART_AFTER && self.under_way.is_empty())
    }

    /// `Network` restarted, and counting begins again. Forgets what is under
    /// way: a request whose end went unseen would hold up the next restart.
    pub(super) fn restarted(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
#[path = "restart_tests.rs"]
mod tests;
