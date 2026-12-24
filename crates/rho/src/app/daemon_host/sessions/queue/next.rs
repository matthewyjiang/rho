//! Starting the queue's next message, once nothing else goes first: a turn
//! under way, or one a restart interrupted. Results that wait start no turn
//! of their own while the queue runs on (see `idle_wake`): the message's
//! turn takes them.

use std::sync::Arc;

use rho_protocol::{methods::SESSION_PROMPT, ErrorCode, RpcError};

use super::{Message, Owner};
use crate::app::{
    daemon_host::{
        mesh::limit_now,
        sessions::{Entered, LoadedSession, SessionLimit, Sessions, TurnSlot, TurnTask},
    },
    mesh::addressed::Addressed,
    prompt_content::Prompt,
};

/// What came of trying to start the next message.
enum Tried {
    Entered(Entered),
    /// Another turn, a delete or a change goes first; the queue is looked at
    /// again once it is over.
    Waits,
    /// The queue changed meanwhile.
    Changed,
    Refused(RpcError),
}

impl LoadedSession {
    /// Starts the queue's next message in a task of its own, if one may
    /// start. Call whenever what held it back may be over.
    pub(in crate::app::daemon_host::sessions) fn look_at_queue(self: &Arc<Self>) {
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
    async fn run_queue(&self, session: &Arc<LoadedSession>) {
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
                    TurnTask {
                        session: Arc::clone(session),
                        turn,
                        stopping: self.stopping.clone(),
                        pull_requests: self.pull_requests.service().clone(),
                    }
                    .spawn(prompt, message);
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
        if self.stopping.is_cancelled() || self.restart_resumes.waits(&session.id) {
            return Tried::Waits;
        }
        let still_next = |next: Arc<Message>| Arc::ptr_eq(&next, message);
        if !session.queue.next().is_some_and(still_next) {
            return Tried::Changed;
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

    /// `message` may not run any more, as `error` says. A person's stays, so
    /// nothing they wrote is lost, and holds the rest; a session's leaves.
    fn refuse(&self, session: &LoadedSession, message: &Message, error: &RpcError) {
        tracing::warn!(
            session = %session.id,
            turn = %message.turn,
            %error,
            "could not start a queued message"
        );
        session.change_queue(|queue| match &message.owner {
            Owner::Session(_) => {
                queue.left(&message.turn);
            }
            Owner::Person | Owner::Machine(_) | Owner::Agent => {
                queue.hold(Some(error.message.clone()));
            }
        });
    }
}

/// What the linked machine `message` came from may reach here now, if one
/// sent it.
async fn limit_of(message: &Message) -> Result<Option<SessionLimit>, RpcError> {
    let machine = match &message.owner {
        Owner::Machine(machine) => machine,
        Owner::Session(Addressed::There(sender)) => &sender.machine,
        Owner::Session(Addressed::Here(_)) | Owner::Person | Owner::Agent => return Ok(None),
    };
    let mut limit = limit_now(machine, machine.as_str(), SESSION_PROMPT).await?;
    limit.sender = message.prompter().cloned();
    Ok(Some(limit))
}
