//! Starting the queue's next message, once nothing else goes first: a turn
//! under way, or one a restart interrupted. Results that wait start no turn
//! of their own while the queue runs on (see `idle_wake`): the message's
//! turn takes them.

use std::sync::Arc;

use rho_protocol::{methods::SESSION_PROMPT, ErrorCode, RpcError};
use rho_sdk::SessionId;

use super::{Message, Owner, Queue};
use crate::app::{
    bot::{Asker, BotSession},
    daemon_host::{
        jobs::{Delivered, SessionJob},
        mesh::limit_now,
        sessions::{
            peer_wake::receipt_on, Entered, LoadedSession, SessionLimit, Sessions, TurnSlot,
            TurnTask,
        },
    },
    mesh::addressed::Addressed,
    peer_sessions::{PeerTurnEnd, Receipt},
    prompt_content::Prompt,
};

/// What came of trying to start the next message.
enum Tried {
    Entered(Entered),
    /// Another turn, a delete, a setting or what the bot is to answer goes
    /// first; the queue is looked at again once it is over.
    Waits,
    /// The queue changed meanwhile.
    Changed,
    Refused(RpcError),
}

impl LoadedSession {
    /// Starts the queue's next message in a task of its own, if one may
    /// start. Call whenever what held it back may be over.
    pub(in crate::app::daemon_host::sessions) fn look_at_queue(self: &Arc<Self>) {
        self.queue.moved.notify_waiters();
        self.join_turn();
        self.run_what_waits();
    }

    /// As [`Self::look_at_queue`], for who waits for the queue to move.
    pub(in crate::app::daemon_host::sessions) fn run_what_waits(self: &Arc<Self>) {
        if self.queue.next().is_none() {
            return;
        }
        let Some(sessions) = self.queue.sessions.upgrade() else {
            return;
        };
        let session = Arc::clone(self);
        tokio::spawn(async move { sessions.run_queue(&session).await });
    }
}

impl Sessions {
    pub(super) async fn run_queue(&self, session: &Arc<LoadedSession>) {
        while let Some(message) = session.queue.next() {
            let limit = match limit_of(&message).await {
                Ok(limit) => limit,
                Err(error) => {
                    self.refuse(session, &message, &error);
                    continue;
                }
            };
            let prompt = match Prompt::parse(&message.content) {
                Ok(prompt) => prompt,
                Err(error) => {
                    let error = RpcError::new(ErrorCode::InvalidParams, error.to_string());
                    self.refuse(session, &message, &error);
                    continue;
                }
            };
            let tried = {
                let Some(mut turn) = session.enter() else {
                    return;
                };
                self.try_start(session, &mut turn, &message, limit.as_ref())
            };
            match tried {
                Tried::Entered(Entered::Started(turn)) => {
                    // A waiting chat message can be attended for hooks, but
                    // only a direct owner prompt may propose a Discord post.
                    let asker = match &session.bot {
                        Some(BotSession::Chat(_)) => Asker::Other,
                        Some(BotSession::Channel(_)) | None => {
                            message.asker(session, limit.as_ref())
                        }
                    };
                    TurnTask {
                        session: Arc::clone(session),
                        turn,
                        stopping: self.stopping.clone(),
                        pull_requests: self.pull_requests.at_turn_end(),
                    }
                    .spawn(prompt, message, asker);
                    return;
                }
                // It is in the conversation already.
                Tried::Entered(Entered::SentAgain(_) | Entered::Queued { .. }) => {
                    session.change_queue(|queue| queue.left(&message.turn));
                }
                Tried::Entered(Entered::BehindWakeWait) => drop(session.engine.lock().await),
                Tried::Changed => {}
                Tried::Waits => return,
                Tried::Refused(error) => self.refuse(session, &message, &error),
            }
        }
    }

    fn try_start(
        &self,
        session: &LoadedSession,
        turn: &mut TurnSlot,
        message: &Arc<Message>,
        limit: Option<&SessionLimit>,
    ) -> Tried {
        if self.stopping.is_cancelled()
            || self.restart_resumes.waits(&session.id)
            || session.queue.settings_wait()
        {
            return Tried::Waits;
        }
        let still_next = |next: Arc<Message>| Arc::ptr_eq(&next, message);
        if !session.queue.next().is_some_and(still_next) {
            return Tried::Changed;
        }
        if session.bot_goes_before(message) {
            return Tried::Waits;
        }
        if let Some(sent) = turn.keys.sent_before(&message.key) {
            return Tried::Entered(Entered::SentAgain(sent));
        }
        let started = self
            .admits(session, turn, message, limit)
            .and_then(|()| self.start_prompt(session, turn, message, limit));
        match started {
            Ok(entered) => Tried::Entered(entered),
            Err(error) => match error.error_code() {
                Some(ErrorCode::SessionBusy | ErrorCode::DaemonStopping) => Tried::Waits,
                _ => Tried::Refused(error),
            },
        }
    }

    /// `message` could not start for `error`: it stays and holds the rest, or
    /// leaves and its sender hears so (see [`super::Queue::refuse`]).
    fn refuse(&self, session: &LoadedSession, message: &Arc<Message>, error: &RpcError) {
        tracing::warn!(
            session = %session.id,
            turn = %message.turn,
            %error,
            "could not start a queued message"
        );
        let refuse = || session.change_queue(|queue| queue.refuse(message, error));
        if self.may_hold(&session.id, refuse) {
            let error = error.message.clone();
            self.tell_sender(&session.id, message, PeerTurnEnd::Failed { error });
        } else {
            self.tell_held_messages(&session.id, &session.queue);
        }
    }
}

impl Sessions {
    /// One notice per sender that is here to hear it. Drop the queue lock
    /// before looking up loaded sessions: a load takes them in reverse.
    pub(super) fn tell_held_messages(&self, id: &SessionId, queue: &Queue) {
        let (senders, problem) = {
            let state = queue.lock();
            if !state.held {
                return;
            }
            let senders: std::collections::HashSet<_> = state
                .waiting()
                .filter(|message| message.owed)
                .filter_map(|message| message.prompter().cloned())
                .collect();
            (senders, state.problem.clone())
        };
        for sender in senders {
            self.tell_held_sender(id, &sender, problem.as_deref());
        }
    }

    pub(super) fn tell_held_sender(
        &self,
        id: &SessionId,
        sender: &Addressed,
        problem: Option<&str>,
    ) {
        let loaded = self.loaded_at(sender);
        if let Some(inbox) = loaded.as_ref().and_then(|sender| sender.peer_wake.inbox()) {
            inbox.tell_queue_held(Addressed::Here(id.clone()), problem.map(str::to_owned));
        }
    }

    /// Tells the session here that sent `message`, if it waits to hear of
    /// its turn, that it never runs, ended as `end`.
    pub(super) fn tell_sender(&self, id: &SessionId, message: &Message, end: PeerTurnEnd) {
        let Some(sender) = message.prompter().filter(|_| message.owed) else {
            return;
        };
        let loaded = self.loaded_at(sender);
        let inbox = loaded.as_ref().and_then(|sender| sender.peer_wake.inbox());
        if let Some(inbox) = inbox {
            // The turn the last daemon's end cut off owes its end too, which
            // this tells in its place. Nothing else keeps the notice: a
            // sender that is not loaded finds the message gone.
            let cut_off = match self.jobs.session_job(id) {
                SessionJob::Last(job) => Some((job.id, job.turn)),
                SessionJob::Busy(_) | SessionJob::New => None,
            }
            .and_then(|(job, turn)| Some((job, turn?)))
            .filter(|(_, turn)| turn.key_digest.as_ref() == Some(&message.key));
            let receipt = match cut_off {
                Some((job, turn)) => {
                    let starter = sender.clone();
                    let turn = turn.id;
                    receipt_on(&self.jobs, job, Delivered::End { turn, starter })
                }
                None => Receipt::new(|| {}),
            };
            inbox.tell_ended(
                Addressed::Here(id.clone()),
                /*name*/ None,
                end,
                receipt,
            );
        }
    }
}

/// What the linked machine `message` came from may reach here now, if one
/// sent it.
pub(super) async fn limit_of(message: &Message) -> Result<Option<SessionLimit>, RpcError> {
    let machine = match &message.owner {
        Owner::Machine(machine) => machine,
        Owner::Session(Addressed::There(sender)) => &sender.machine,
        Owner::Session(Addressed::Here(_)) | Owner::Person | Owner::Agent | Owner::Bot => {
            return Ok(None)
        }
    };
    let mut limit = limit_now(machine, machine.as_str(), SESSION_PROMPT).await?;
    limit.sender = message.prompter().cloned();
    Ok(Some(limit))
}

#[cfg(test)]
#[path = "next_tests.rs"]
pub(super) mod tests;
