//! Cancelling the turn a session runs, for the cause its saved end names, and
//! ending one that still waits for the session's runtime.

use std::sync::Arc;

use rho_protocol::{RpcError, SessionCancelParams, SessionCancelResponse, TurnId, TurnOutcome};
use rho_sdk::{CancellationToken, SessionId};
use tokio::sync::OwnedMutexGuard;

use super::{
    super::jobs::TurnEnd,
    engine::Engine,
    held_context::UnsentContext,
    inputs::Inputs,
    queued::Queued,
    reopen::parse_session,
    turn::{DaemonView, TurnInput},
    LoadedSession, Sessions, TurnSlot,
};
use rho_sessions::app::session_runtime::CancelCause;

/// A turn's place in the queue on its session's runtime.
type Place = Queued<Option<Engine>>;

/// Waits for the runtime a turn queued for at `place`, which is free once the
/// session's last turn recorded its end and the settings changes counted
/// before this turn started applied (see `configure`). The turn locks it for
/// as long as it runs and releases it only after its end is recorded, so the
/// daemon's stop, which waits for the lock, finds every turn it waited for
/// recorded. A `cancel` meanwhile gives the place back instead, for
/// [`end_waiting`]; once the daemon is `stopping`, the stop ends the turn.
pub(super) async fn runtime_unless_cancelled(
    place: Place,
    cancel: &CancellationToken,
    stopping: &CancellationToken,
) -> Result<OwnedMutexGuard<Option<Engine>>, Place> {
    let cancelled = async {
        cancel.cancelled().await;
        if stopping.is_cancelled() {
            std::future::pending().await
        }
    };
    place.acquire_unless(cancelled).await
}

/// Ends the turn of `input`, which `view` shows, cancelled while it still
/// waited at `place` for the runtime: it saved nothing and ran nothing. Its
/// context goes back to the session for the next prompt.
pub(super) fn end_waiting(place: Place, view: DaemonView, input: TurnInput) -> TurnEnd {
    let session = Arc::clone(&view.session);
    if let TurnInput::Prompt { input, .. } = input {
        drop(UnsentContext::take(&session, input.context));
    }
    view.end(Some(TurnOutcome::Cancelled), TurnEnd::Cancelled);
    // Only now: the daemon's stop may be next in line, and takes the runtime
    // as a sign that the end is recorded.
    drop(place);
    TurnEnd::Cancelled
}

impl Sessions {
    /// Stops a session for a client: cancels its turn, if one is under way,
    /// even one that has not begun its prompt yet, and holds the messages
    /// that wait, also in a session that is not loaded. One for a turn that
    /// is not under way any more does nothing: what waited behind it runs.
    pub(in crate::app::daemon_host) async fn cancel(
        &self,
        params: SessionCancelParams,
    ) -> Result<SessionCancelResponse, RpcError> {
        let SessionCancelParams {
            session: id, turn, ..
        } = params;
        let mut session = self.loaded_session(&id).await?;
        if session.is_none() && turn.is_none() {
            let id = parse_session(&id)?;
            self.stop_closed(&id);
            // A load meanwhile may have started its first message.
            session = self.loaded().get(&id).cloned();
        }
        if let Some(session) = session {
            session.stop(turn.as_ref());
        }
        Ok(SessionCancelResponse {})
    }

    /// Stops session `id`, which is not loaded: holds the messages that wait,
    /// and has a turn that waits to go on stay as it is, as while a switch
    /// that cut it short reopens the session.
    pub(super) fn stop_closed(&self, id: &SessionId) {
        self.hold_queue_of(id, /*problem*/ None);
        self.stays_cut(id);
    }
}

impl LoadedSession {
    /// Holds what waits, then cancels the turn under way, in one step under
    /// the turn lock, so a message sent from here on is one sent after the
    /// stop. Does nothing when `only` names a turn that is not the one under
    /// way.
    fn stop(self: &Arc<Self>, only: Option<&TurnId>) {
        let mut turn = self.turn();
        if only.is_some() && turn.active.as_ref() != only {
            return;
        }
        self.stop_under(&mut turn);
    }

    /// Stops the session as a client does, and has the results of its work
    /// wait for its next turn ([`Self::hold_wake`]): in one step, as a turn
    /// that started in between would end that hold.
    pub(super) fn stop_and_hold_wake(self: &Arc<Self>) {
        let mut turn = self.turn();
        self.hold_wake_under(&turn);
        self.stop_under(&mut turn);
        drop(turn);
        self.give_up_waking();
    }

    /// Holds what waits and cancels the turn under way, with `turn`, the
    /// session's turn lock, held.
    fn stop_under(self: &Arc<Self>, turn: &mut TurnSlot) {
        turn.stopped = true;
        self.hold_queue();
        self.cancel_turn_for(turn, CancelCause::Stopped);
        self.change_inputs(Inputs::cancel_child_approvals);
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

#[cfg(test)]
#[path = "cancel_tests.rs"]
mod tests;
