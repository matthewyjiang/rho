//! What clients ask of a session's queue: to take a prompt, which may join
//! it, and to read or remove one message that waits.

use std::sync::Arc;

use rho_protocol::{
    ContentBlock, ErrorCode, QueueRemoval, RpcError, SessionCapability, SessionQueueReadResponse,
    SessionQueueRemoveResponse, TurnId,
};
use rho_sdk::SessionId;

use super::{Asker, Brought, Message, Queue};
use crate::app::daemon_host::sessions::{
    errors::being_deleted, mode_cap, reopen::parse_session, start::trust_mismatch, Entered, Hold,
    LoadedSession, SessionLimit, Sessions, TurnSlot,
};

/// The error a prompt answers in a session with a turn under way, or whose
/// queue is about to start one.
pub(in crate::app::daemon_host::sessions) fn busy() -> RpcError {
    RpcError::new(
        ErrorCode::SessionBusy,
        "session already has a turn in progress",
    )
}

impl Sessions {
    /// Starts `message`'s turn on `session`, whose turn lock `turn` is, or,
    /// when the session is busy and its client asked for that, keeps it for
    /// later. Refused when `limit`, its linked machine's, or its own grant
    /// does not reach the session.
    pub(in crate::app::daemon_host::sessions) fn take_prompt(
        &self,
        session: &LoadedSession,
        turn: &mut TurnSlot,
        message: &Arc<Message>,
        limit: Option<&SessionLimit>,
    ) -> Result<Entered, RpcError> {
        let is_busy = |error: &RpcError| error.error_code() == Some(ErrorCode::SessionBusy);
        let admitted = match self.admits(session, turn, message, limit) {
            Err(refused) if !is_busy(&refused) => return Err(refused),
            admitted => admitted,
        };
        if let Some(sent) = turn.keys.sent_before(&message.key) {
            return Ok(Entered::SentAgain(sent));
        }
        if let Some(turn) = session.queue.waits_with(&message.key) {
            return Ok(Entered::Queued {
                turn,
                sent_again: true,
            });
        }
        if turn.hold == Some(Hold::Deleting) {
            return Err(being_deleted());
        }
        let started = admitted.and_then(|()| match session.queue.runs_on() {
            // Those that wait go first.
            true => Err(busy()),
            false => self.start_prompt(session, turn, message, limit),
        });
        match started {
            Err(refused) if message.kept && is_busy(&refused) => {
                session.queue_message(message).map_err(|error| {
                    RpcError::new(
                        ErrorCode::InternalError,
                        format!("could not save the message: {error}"),
                    )
                })?;
                Ok(Entered::Queued {
                    turn: message.turn.clone(),
                    sent_again: false,
                })
            }
            started => started,
        }
    }

    /// Whether `message` may start a turn on `session`: checked as it is
    /// taken and again as its turn starts, since the session or its sender's
    /// rights may change while it waits.
    pub(super) fn admits(
        &self,
        session: &LoadedSession,
        turn: &TurnSlot,
        message: &Message,
        limit: Option<&SessionLimit>,
    ) -> Result<(), RpcError> {
        if message
            .content
            .iter()
            .any(|block| matches!(block, ContentBlock::Image { .. }))
        {
            session.require(SessionCapability::Attachments)?;
        }
        // Before anything of the session changes: its job, its feed, and
        // the clients attached to it stay as they were.
        if let Some(Brought { environment, hooks }) = &message.brought {
            if let Some(mismatch) = session.environment.trust_mismatch(environment, *hooks) {
                return Err(trust_mismatch(&mismatch));
            }
        }
        if let Some(limit) = limit {
            limit.admits_turn(session, turn)?;
        }
        // The most permissive mode the prompter's grant lets a session it
        // prompts run in, as a linked machine's line carries.
        match message.grant.scope.max_mode {
            Some(cap) => mode_cap::refuse_above(session, turn, cap),
            None => Ok(()),
        }
    }

    /// Message `turn` of session `session`'s queue in full, for `asker`.
    pub(in crate::app::daemon_host) fn read_queued(
        &self,
        session: &rho_protocol::SessionId,
        turn: &TurnId,
        asker: &Asker,
    ) -> Result<SessionQueueReadResponse, RpcError> {
        let id = parse_session(session)?;
        self.queues
            .existing(&id)
            .and_then(|queue| queue.read(turn, asker))
            .map(|message| SessionQueueReadResponse::new(message.content.clone()))
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::InvalidParams,
                    "no such message of yours waits in the session's queue",
                )
            })
    }

    /// Takes message `turn` out of session `session`'s queue for `asker`.
    pub(in crate::app::daemon_host) fn remove_queued(
        &self,
        session: &rho_protocol::SessionId,
        turn: &TurnId,
        asker: &Asker,
    ) -> Result<SessionQueueRemoveResponse, RpcError> {
        let id = parse_session(session)?;
        let Some(queue) = self.queues.existing(&id) else {
            return Ok(SessionQueueRemoveResponse::new(QueueRemoval::NotFound));
        };
        let removed = self
            .change_queue_of(&id, &queue, |queue| queue.remove(turn, asker))
            .map_err(|error| {
                RpcError::new(
                    ErrorCode::InternalError,
                    format!("could not save the session's queue: {error}"),
                )
            })?;
        removed.map(SessionQueueRemoveResponse::new).ok_or_else(|| {
            RpcError::new(
                ErrorCode::InvalidParams,
                "the message is not yours to remove",
            )
        })
    }

    /// Changes session `id`'s `queue`, telling its clients when it is
    /// loaded.
    pub(super) fn change_queue_of<T>(
        &self,
        id: &SessionId,
        queue: &Queue,
        change: impl FnOnce(&Queue) -> T,
    ) -> T {
        let loaded = self.loaded().get(id).cloned();
        match loaded {
            Some(session) => session.change_queue(change),
            None => change(queue),
        }
    }
}
