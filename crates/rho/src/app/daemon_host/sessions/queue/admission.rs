//! A prompt from session control waits for the queue file, not the runtime.

use std::{collections::HashSet, sync::Arc};

use rho_protocol::{ErrorCode, RpcError, SessionPromptAnswer};
use rho_sdk::SessionId;

use super::{busy, Message, Owner, Place, Queue};
use crate::app::daemon_host::jobs::{JobId, JobRecord, Keeping, SessionJob};
use crate::{
    app::{
        daemon_host::sessions::{
            reopen::{parse_session, saved_workspace},
            start::queued,
            Entered, FirstTurn, Hold, OpenWith, SessionLimit, Sessions, TurnKind,
        },
        session_commands::may_be_command,
    },
    session::SessionPersistence,
};

impl Sessions {
    pub(in crate::app::daemon_host::sessions) async fn save_prompt(
        &self,
        target: &rho_protocol::SessionId,
        with: OpenWith,
        mut message: Message,
        limit: Option<&SessionLimit>,
    ) -> Result<SessionPromptAnswer, RpcError> {
        let id = parse_session(target)?;
        let answer = queued(message.turn.clone(), /*sent_again*/ false);
        loop {
            let loaded = self.loaded().get(&id).cloned();
            if let Some(session) = loaded {
                let Some(turn) = session.enter() else {
                    continue;
                };
                self.admits(&session, &turn, &message, limit)?;
                if let Some(known) = self.check_prompt(&session, &turn, &message)? {
                    let turn = match known {
                        Entered::SentAgain(sent) => sent.id,
                        Entered::Queued { turn, .. } => turn,
                        Entered::Started(_) | Entered::BehindWakeWait => unreachable!(),
                    };
                    return Ok(queued(turn, /*sent_again*/ true));
                }
                Hold::admits_prompt(turn.hold)?;
                if self.work_waits_to_begin(&session) {
                    return Err(busy());
                }
                if turn.active.is_some() && turn.kind == TurnKind::Prompt {
                    let command = message.content.iter().any(|block| {
                        matches!(block, rho_protocol::ContentBlock::Text { text } if may_be_command(text))
                    });
                    if command || message.prompter().and_then(|sender| sender.local()) == Some(&id)
                    {
                        return Err(busy());
                    }

                    // Never pass a message waiting to start its own turn.
                    message.steers = session.queue.lock().waiting().all(|earlier| earlier.steers);
                }
                // Reserve each unread reply until the turn charges it on read.
                if let Some(hop) = message
                    .prompter()
                    .and_then(|sender| sender.local())
                    .and_then(|from| self.hop(from, &session))
                {
                    let waiting = session
                        .queue
                        .lock()
                        .waiting()
                        .filter(|earlier| earlier.owner == message.owner)
                        .count();
                    hop.check(&self.jobs, waiting)?;
                }
                let steers = message.steers;
                session
                    .queue_message(&Arc::new(message))
                    .map_err(save_error)?;
                drop(turn);
                if steers {
                    self.jobs.wait_saved(&session.job);
                }
                session.look_at_queue();
                return Ok(answer);
            }
            let workspace = saved_workspace(&id).await?;
            if let Some(cap) = with.grant.scope.max_mode {
                self.refuse_closed_above(&id, cap, limit)?;
            }
            let loaded = self.loaded();
            if loaded.contains_key(&id) {
                continue;
            }
            self.refuse_when_stopping()?;
            // A catalog-only session needs its job now, not after MCP startup:
            // admission counts sessions in the job list. As on reopen, its
            // first use makes the job permanent.
            if matches!(self.jobs.session_job(&id), SessionJob::New) {
                self.jobs
                    .add(JobRecord {
                        keeping: Keeping::OnceUsed,
                        ..JobRecord::new_session(JobId::generate(), workspace, id.clone())
                    })
                    .map_err(|_| super::super::stopping())?;
            }
            let queue = self.queues.of(&id, SessionPersistence::Saved);
            if let Some(turn) = queue.waits_with(&message.key) {
                return Ok(queued(turn, /*sent_again*/ true));
            }
            let open = queue.is_empty();
            let message = Arc::new(message);
            queue.add(&message, Place::Last).map_err(save_error)?;
            drop(loaded);
            if open {
                queue.open_for_prompt(id, with);
            } else if let Some(sender) = message.prompter().filter(|_| message.owed) {
                let state = queue.lock();
                if state.held {
                    let problem = state.problem.clone();
                    drop(state);
                    self.tell_held_sender(&id, sender, problem.as_deref());
                }
            }
            return Ok(answer);
        }
    }

    pub(in crate::app::daemon_host) fn queued_starts(&self) -> HashSet<SessionId> {
        self.queues
            .lock()
            .iter()
            .filter(|(_, queue)| {
                let state = queue.lock();
                !state.held
                    && state
                        .waiting()
                        .any(|message| message.owner != Owner::Person)
            })
            .map(|(id, _)| id.clone())
            .collect()
    }
}

impl Queue {
    fn open_for_prompt(self: Arc<Self>, id: SessionId, with: OpenWith) {
        let Some(sessions) = self.sessions.upgrade() else {
            return;
        };
        tokio::spawn(async move {
            let target = rho_protocol::SessionId::new(id.as_str());
            match sessions.session(&target, &with, FirstTurn::Prompt).await {
                Ok(opened) => {
                    opened.release_wake_for_prompt();
                    opened.look_at_queue();
                }
                Err(error) if error.error_code() == Some(ErrorCode::DaemonStopping) => {}
                Err(error) => {
                    sessions.hold_queue_of(&id, Some(error.message));
                }
            }
        });
    }
}

fn save_error(error: std::io::Error) -> RpcError {
    RpcError::new(
        ErrorCode::InternalError,
        format!("could not save the message: {error}"),
    )
}
