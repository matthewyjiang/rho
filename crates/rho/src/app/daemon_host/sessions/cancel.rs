//! Cancelling the turn a session runs, for the cause its saved end names.

use rho_protocol::{RpcError, SessionCancelParams, SessionCancelResponse};

use super::{reopen::parse_session, LoadedSession, Sessions, TurnSlot};
use crate::app::session_runtime::CancelCause;

impl Sessions {
    /// Stops a session for a client: cancels its turn, if one is under way,
    /// even one that has not begun its prompt yet, and holds the messages
    /// that wait, also in a session that is not loaded.
    pub(in crate::app::daemon_host) async fn cancel(
        &self,
        params: SessionCancelParams,
    ) -> Result<SessionCancelResponse, RpcError> {
        let mut session = self.loaded_session(&params.session).await?;
        if session.is_none() {
            let id = parse_session(&params.session)?;
            self.hold_queue_of(&id, /*problem*/ None);
            // A load meanwhile may have started its first message.
            session = self.loaded().get(&id).cloned();
        }
        if let Some(session) = session {
            session.stop();
        }
        Ok(SessionCancelResponse {})
    }
}

impl LoadedSession {
    /// Holds what waits, then cancels the turn under way, in one step under
    /// the turn lock, so a message sent from here on is one sent after the
    /// stop.
    fn stop(&self) {
        let mut turn = self.turn();
        turn.stopped = true;
        self.hold_queue();
        self.cancel_turn_for(&turn, CancelCause::Stopped);
    }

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
