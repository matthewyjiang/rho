//! A session's saved transcript newest turn first, taken under the feed's
//! lock to render after it: a client reading deferred tool output
//! (`rho/session/tool_output`) mostly expands the calls it just saw.

use std::sync::Arc;

use super::{turn_events, SavedTranscript, SavedTurn};
use crate::app::session_events::FeedEvent;

/// A transcript's turns, newest first.
pub(crate) struct NewestTurns(Vec<Arc<SavedTurn>>);

impl SavedTranscript {
    /// The turns, to render without the feed's lock.
    pub(crate) fn newest_turns(&self) -> NewestTurns {
        NewestTurns(self.turns.iter().rev().cloned().collect())
    }
}

impl NewestTurns {
    /// The turns' events, rendered a turn at a time as taken: the newest
    /// turn's first, each turn's in order.
    pub(crate) fn events(self) -> impl Iterator<Item = FeedEvent> {
        self.0.into_iter().flat_map(turn_events)
    }
}
