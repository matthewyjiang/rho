//! The saved rows that take over from a live stream on reset.
use super::{CallState, LiveEvents, MessageKey, Path, SavedTurn, SessionTools};
use crate::{
    app::session_events::ReplayTools,
    session::tree::{DisplayRowOrigin, ProjectedMessage},
};

impl LiveEvents {
    /// The rows of `rows`, the session's saved display rows, that this
    /// mapper has not replayed yet, as a turn of the saved transcript (see
    /// [`SavedTurn`]); `None` when no row is new, so nothing saved since the
    /// last replay.
    pub fn replay(
        &mut self,
        rows: &[ProjectedMessage],
        workspace: &Path,
        tools: SessionTools<'_>,
    ) -> Option<SavedTurn> {
        self.replayed_through = rows.iter().rev().find_map(|row| row.origin.clone());
        let from = std::mem::replace(&mut self.replayed_rows, rows.len());
        match rows.get(from..) {
            Some([]) => None,
            Some(new) => Some(SavedTurn::capture(
                new,
                workspace,
                tools,
                &mut self.replayed_ids,
            )),
            // Display rows only grow along a daemon session's branch.
            None => {
                tracing::warn!(target: "rho_coding_agent::app::session_events::live",
                    from,
                    rows = rows.len(),
                    "a session's saved rows shrank; its replay keeps the rows it had"
                );
                None
            }
        }
    }

    /// Forgets which saved rows were replayed, so the next [`Self::replay`]
    /// replays every row: the session's conversation moved to another
    /// branch of its tree, whose rows are not the ones replayed so far.
    pub fn forget_replayed(&mut self) {
        self.replayed_rows = 0;
        self.replayed_through = None;
        self.replayed_ids = Default::default();
        // Numbered again from the rows replayed next, as a fresh mapper's.
        self.call_ids = Default::default();
    }

    /// A request marks a safe split only when no earlier call, compaction or
    /// applied steer can still emit an event on the far side of it.
    pub fn next_reply(&self) -> Option<MessageKey> {
        if self.compaction.is_some()
            || !self.steers.all_shown()
            || self
                .announced
                .values()
                .any(|call| call.state != CallState::Finished)
        {
            return None;
        }
        self.messages.next_reply()
    }

    pub fn replayed_through(&self) -> Option<DisplayRowOrigin> {
        self.replayed_through.clone()
    }

    pub fn replay_step(&mut self, rows: &[ProjectedMessage], tools: &ReplayTools) -> SavedTurn {
        self.replayed_rows += rows.len();
        self.replayed_through = rows.last().and_then(|row| row.origin.clone());
        SavedTurn::render(
            rows,
            &self.workspace,
            tools,
            &mut self.replayed_ids,
            Vec::new(),
        )
    }
}
