//! The saved steps of a turn under way, replayed from their rows.

use super::{CallState, LiveEvents, SavedTurn, SessionTools};
use crate::session::tree::{DisplayRowOrigin, MessageKey, ProjectedMessage};

impl LiveEvents {
    /// The key of the reply to the model request about to go out, when what
    /// was shown so far is exactly what the turn's rows before that reply
    /// show. `None` for a run's first, whose turn a refusal may still take
    /// back, and while a call or compaction is open or a steer that applied
    /// is not shown yet.
    pub(crate) fn next_reply(&self) -> Option<MessageKey> {
        let settled = self.compaction.is_none()
            && self.steers.all_shown()
            && self
                .announced
                .values()
                .all(|call| call.state == CallState::Finished);
        settled.then(|| self.messages.next_reply()).flatten()
    }

    /// `rows`, the next ones after those replayed, as part of the saved
    /// transcript.
    pub(crate) fn replay_step(
        &mut self,
        rows: &[ProjectedMessage],
        tools: SessionTools<'_>,
    ) -> SavedTurn {
        let last = rows.iter().rev().find_map(|row| row.origin.clone());
        self.replayed_through = last.or(self.replayed_through.take());
        SavedTurn::capture(rows, &self.workspace, tools, &mut self.replayed_ids)
    }

    /// The last saved row replayed.
    pub(crate) fn replayed_through(&self) -> Option<&DisplayRowOrigin> {
        self.replayed_through.as_ref()
    }
}
