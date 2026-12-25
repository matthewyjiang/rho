//! A session's saved transcript newest turn first, taken under the feed's
//! lock to render after it: a client reading deferred tool output
//! (`rho/session/tool_output`) mostly expands the calls it just saw.

use std::sync::Arc;

use rho_sdk::model::{ContentBlock, SemanticMessage};

use super::{turn_events, SavedTranscript, SavedTurn};
use crate::{
    app::session_events::{origins::replayed_origin, FeedEvent},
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
    /// another session, a trigger or Rho did, and none with images alone.
    pub(crate) fn person_messages(&self) -> impl Iterator<Item = String> + '_ {
        self.turns
            .iter()
            .rev()
            .flat_map(|turn| turn.rows.iter().rev())
            .filter_map(person_text)
    }
}

fn person_text(row: &ProjectedMessage) -> Option<String> {
    let message = row.message.semantic();
    let SemanticMessage::User(blocks) = &message else {
        return None;
    };
    if replayed_origin(&message, row.message_origin.as_ref()).is_some() {
        return None;
    }
    let text = text_of(blocks);
    (!text.trim().is_empty()).then_some(text)
}

/// The text of a person's message of `blocks`: its text blocks, a line
/// apart.
pub(crate) fn text_of(blocks: &[ContentBlock]) -> String {
    blocks
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text(text) => Some(text.as_str()),
            ContentBlock::Image(_) | ContentBlock::ToolCall(_) => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}
