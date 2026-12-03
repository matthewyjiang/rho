//! Finding the deferred tool output a client asks for
//! (`rho/session/tool_output`) in a feed: its buffered live events first,
//! which hold what only live events show, such as a `diff`'s whole files,
//! newest first, by the refs each kept when pushed, then its saved
//! transcript, which the lock is not held for.

use super::Feed;
use crate::app::session_events::{NewestTurns, Wanted};

impl Feed {
    /// Takes the wanted items the buffered events carry, and the
    /// transcript's turns to search after; `None` when the session defers
    /// nothing, as one an agent runtime runs, which holds no item a client
    /// could ask for.
    pub(in crate::app::daemon_host::sessions) fn find_tool_output(
        &self,
        wanted: &mut Wanted,
    ) -> Option<NewestTurns> {
        let state = self.state();
        if !state.defers() {
            return None;
        }
        for buffered in state.buffer.iter().rev() {
            if wanted.complete() {
                break;
            }
            wanted.find_listed(&buffered.event.event, &buffered.deferrables);
        }
        Some(state.transcript.newest_turns())
    }
}

#[cfg(test)]
#[path = "feed_tool_output_tests.rs"]
mod tests;
