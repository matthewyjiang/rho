//! What clients ask of a session's queue: to take a prompt, which may join
//! it, and to read or remove one message that waits.

use std::sync::Arc;

use rho_protocol::{
    CommandKind, ContentBlock, ErrorCode, QueueRemoval, RpcError, SessionCapability,
    SessionQueueReadResponse, SessionQueueRemoveResponse, TurnId,
};
use rho_sdk::SessionId;

use super::{Asker, Brought, CutOff, Message, Queue};
use crate::app::daemon_host::{
    jobs::SessionJob,
    sessions::{
        errors::being_deleted, mode_cap, reopen::parse_session, start::trust_mismatch, Entered,
        Hold, LoadedSession, SessionLimit, Sessions, TurnSlot,
    },
};
use rho_sessions::app::peer_sessions::PeerTurnEnd;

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
    /// later, but for a command, which its sender decides on again once it
    /// can run, and but for one that would wait behind the bot's work that
    /// is yet to begin. Refused when `limit`, its linked machine's, or its own grant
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
        if let Some(known) = self.check_prompt(session, turn, message)? {
            return Ok(known);
        }
        let work_waits = message.kept && self.work_waits_to_begin(session);
        let may_wait = message.kept && !session.lists_command(message) && !work_waits;
        // One that may wait does so for a setting too, which holds it when it
        // does not apply, and for what the bot is to answer before it.
        let waits = self.queue_due(session)
            || may_wait && (session.queue.settings_wait() || session.bot_goes_before(message));
        let started = admitted.and_then(|()| match waits {
            // What waits goes first.
            true => Err(busy()),
            false => self.start_prompt(session, turn, message, limit),
        });
        match started {
            Err(refused) if may_wait && is_busy(&refused) => {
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
            Err(refused) if work_waits && is_busy(&refused) => Err(RpcError::new(
                ErrorCode::SessionBusy,
                "the bot's work here has not started yet; send this once it has",
            )),
            started => started,
        }
    }

    /// Check for a previous receipt before applying rules for a new message.
    pub(super) fn check_prompt(
        &self,
        session: &LoadedSession,
        turn: &TurnSlot,
        message: &Message,
    ) -> Result<Option<Entered>, RpcError> {
        if let Some(sent) = turn.keys.sent_before(&message.key) {
            return Ok(Some(Entered::SentAgain(sent)));
        }
        if let Some(turn) = session.queue.waits_with(&message.key) {
            session.queue_sent_again(&turn, &message.owner);
            return Ok(Some(Entered::Queued {
                turn,
                sent_again: true,
            }));
        }
        if turn.hold == Some(Hold::Deleting) {
            return Err(being_deleted());
        }
        // Again as it starts: what the chat misses may change by then.
        session.check_chat_prompt(message.prompted_by(), message.has_nobody_there())?;
        Ok(None)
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
        if message.about.is_some()
            && (message.owner != super::Owner::Person
                || !matches!(session.bot, Some(rho_bot::BotSession::Chat(_))))
        {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "You can only reply or react in a bot's private chat.",
            ));
        }
        session.check_bot_place()?;
        // Before anything of the session changes: its job, its feed, and
        // the clients attached to it stay as they were. The bot's trusts no
        // project, whoever prompts it.
        let brought = message.brought.as_ref().filter(|_| session.bot.is_none());
        if let Some(Brought { environment, hooks }) = brought {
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

    pub(in crate::app::daemon_host) async fn send_now(
        &self,
        session: &rho_protocol::SessionId,
        turn: &TurnId,
    ) -> Result<rho_protocol::SessionQueueSendNowResponse, RpcError> {
        let id = parse_session(session)?;
        let loaded = self.loaded().get(&id).cloned();
        let requested = if let Some(session) = loaded {
            let _joining = session.queue.joining.lock().await;
            session.send_staged_now(turn)
        } else {
            false
        };
        Ok(rho_protocol::SessionQueueSendNowResponse::new(requested))
    }

    /// Takes message `turn` out of session `session`'s queue for `asker`,
    /// and back from the turn that is to read it, once that turn said that it
    /// has not.
    pub(in crate::app::daemon_host) async fn remove_queued(
        &self,
        session: &rho_protocol::SessionId,
        turn: &TurnId,
        asker: &Asker,
    ) -> Result<SessionQueueRemoveResponse, RpcError> {
        let id = parse_session(session)?;
        let Some(queue) = self.queues.existing(&id) else {
            return Ok(SessionQueueRemoveResponse::new(self.left_queue(&id, turn)));
        };
        let message = queue.read(turn, asker);
        let _joining = queue.joining.lock().await;
        if let Some(message) = &message {
            let session = self.loaded().get(&id).cloned();
            if let Some(session) = session {
                session.take_back(message).await?;
            }
        }
        let removed = self
            .change_queue_of(&id, &queue, |queue| queue.remove(turn, asker))
            .map_err(|error| {
                RpcError::new(
                    ErrorCode::InternalError,
                    format!("could not save the session's queue: {error}"),
                )
            })?;
        // One that removes its own knows.
        if let (Some(message), Some(QueueRemoval::Removed), Asker::Person) =
            (message, removed, asker)
        {
            self.tell_sender(&id, &message, PeerTurnEnd::Cancelled);
        }
        let removed = match removed {
            Some(QueueRemoval::NotFound) => Some(self.left_queue(&id, turn)),
            removed => removed,
        };
        removed.map(SessionQueueRemoveResponse::new).ok_or_else(|| {
            RpcError::new(
                ErrorCode::InvalidParams,
                "the message is not yours to remove",
            )
        })
    }

    /// What became of a message `turn` named that session `id`'s queue does
    /// not hold: whether it left for its turn.
    fn left_queue(&self, id: &SessionId, turn: &TurnId) -> QueueRemoval {
        let record = match self.jobs.session_job(id) {
            SessionJob::Busy(job) => self.jobs.get(&job),
            SessionJob::Last(job) => Some(*job),
            SessionJob::New => None,
        };
        match record.is_some_and(|record| record.queue_ran.contains(turn)) {
            true => QueueRemoval::Started,
            false => QueueRemoval::NotFound,
        }
    }

    /// Whether the daemon starts a turn for a message that waits in
    /// `session` by itself, as soon as it may: not while the turn a restart
    /// interrupted waits for its client, which a prompt goes before.
    pub(in crate::app::daemon_host::sessions) fn queue_due(&self, session: &LoadedSession) -> bool {
        session.queue.runs_on() && !self.restart_resumes.waits(&session.id)
    }

    /// Holds what waits in session `id`, for `problem` if there is one.
    pub(in crate::app::daemon_host::sessions) fn hold_queue_of(
        &self,
        id: &SessionId,
        problem: Option<String>,
    ) {
        let Some(queue) = self.queues.existing(id) else {
            return;
        };
        self.may_hold(id, || {
            self.change_queue_of(id, &queue, |queue| queue.hold(problem));
        });
    }

    /// Runs `change`, which may hold what waits in session `id`: a session
    /// that waited for the turn the last daemon's end cut off, which was to
    /// run on, hears it if so.
    pub(super) fn may_hold<T>(&self, id: &SessionId, change: impl FnOnce() -> T) -> T {
        let ran_on = self.queues.cut_off(id) == Some(CutOff::RunsOn);
        let changed = change();
        if ran_on && self.queues.cut_off(id) == Some(CutOff::Held) {
            if let SessionJob::Last(job) = self.jobs.session_job(id) {
                self.tell_starter_it_stays(&job.id);
            }
        }
        changed
    }

    /// Changes session `id`'s `queue`, telling its clients when it is
    /// loaded, and no turn starts meanwhile.
    pub(super) fn change_queue_of<T>(
        &self,
        id: &SessionId,
        queue: &Queue,
        change: impl FnOnce(&Queue) -> T,
    ) -> T {
        loop {
            let loaded = self.loaded().get(id).cloned();
            let Some(session) = loaded else {
                // It may wait for the disk, so no other session waits for it.
                let changed = change(queue);
                // Added meanwhile, it may have looked before the change.
                if let Some(session) = self.loaded().get(id).cloned() {
                    session.show_queue();
                    if let Some(wake) = &session.idle_wake {
                        wake.look_again();
                    }
                }
                return changed;
            };
            // `None` once an unload took it: it is not loaded any more.
            let turn = session.enter();
            if turn.is_some() {
                return session.change_queue(change);
            }
        }
    }
}

impl LoadedSession {
    /// Under `joining`, so a withdrawal cannot race the check and signal.
    pub(in crate::app::daemon_host::sessions) fn send_staged_now(&self, turn: &TurnId) -> bool {
        let _slot = self.turn();
        let Some(processes) = self.native_processes() else {
            return false;
        };
        let state = self.queue.lock();
        let eligible = state
            .waiting()
            .any(|message| message.turn == *turn && state.can_send_now(message));
        eligible && processes.request_hand_over()
    }

    /// Whether `message` starts with a `/command` the session lists now, as
    /// [`session_commands::resolve`](rho_sessions::app::session_commands::resolve)
    /// finds it: after any context, and in either case. A `$skill` it
    /// mentions is part of a message like any other.
    fn lists_command(&self, message: &Message) -> bool {
        if message.about.is_some() {
            return false;
        }
        let mut said = message
            .content
            .iter()
            .filter(|block| !matches!(block, ContentBlock::Context { .. }));
        let Some(ContentBlock::Text { text }) = said.next() else {
            return false;
        };
        let Some(rest) = text.strip_prefix('/') else {
            return false;
        };
        let name = rest.split(char::is_whitespace).next().unwrap_or(rest);
        let commands = self.feed.options().commands;
        commands.iter().any(|command| {
            command.kind == CommandKind::Slash && command.name.eq_ignore_ascii_case(name)
        })
    }
}
