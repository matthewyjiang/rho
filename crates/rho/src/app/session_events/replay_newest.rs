//! A session's saved transcript newest turn first, taken under the feed's
//! lock to render after it: a client reading deferred tool output
//! (`rho/session/tool_output`) mostly expands the calls it just saw.

use std::sync::Arc;

use super::{turn_events, SavedTranscript, SavedTurn};
use crate::{
    app::{
        prompt_content::text_of,
        session_events::{origins::persons_blocks, FeedEvent},
    },
    session::tree::ProjectedMessage,
};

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

impl SavedTranscript {
    /// The text of each message the person wrote, newest first: none
    /// another session, a trigger or Rho did, no shell command's output, and
    /// none with images alone.
    pub(crate) fn person_messages(&self) -> impl Iterator<Item = String> + '_ {
        self.turns
            .iter()
            .rev()
            .flat_map(|turn| turn.rows.iter().rev())
            .filter_map(person_text)
    }
}

fn person_text(row: &ProjectedMessage) -> Option<String> {
    let text = text_of(persons_blocks(row)?);
    (!text.trim().is_empty()).then_some(text)
}
