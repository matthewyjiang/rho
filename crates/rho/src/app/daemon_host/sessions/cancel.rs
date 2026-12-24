//! Cancelling the turn a session runs, for the cause its saved end names.

use super::{LoadedSession, TurnSlot};
use crate::app::session_runtime::CancelCause;

impl LoadedSession {
    /// Cancels the turn under way, if any, even one that has not begun its
    /// prompt yet.
    pub(super) fn cancel_turn(&self) {
        self.cancel_turn_for(&self.turn(), CancelCause::Stopped);
    }

    /// [`Self::cancel_turn`] for `cause`, with `turn`, the session's turn
    /// lock, held.
    pub(super) fn cancel_turn_for(&self, turn: &TurnSlot, cause: CancelCause) {
        // Both under the turn lock, which a prompt takes to start its turn,
        // so the handle's cancel cannot reach a turn started after this
        // cancel. Lock order: the turn lock, then the prompt gate's
        // slot inside `handle.cancel_for()`; nothing takes them the other way.
        turn.cancel.cancel();
        self.handle.cancel_for(cause);
    }
}
