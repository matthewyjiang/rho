//! A prompt from session control waits for the queue file, not the runtime.

use std::{
    collections::HashSet,
    sync::{atomic::Ordering, Arc},
};

use rho_protocol::{ErrorCode, RpcError, SessionPromptAnswer};
use rho_sdk::SessionId;

use super::{
    busy,
    restart::{may_pass, pauses},
    Message, Owner, Queue,
};
use crate::app::daemon_host::jobs::{JobId, JobRecord, Keeping, SessionJob};
use crate::app::daemon_host::sessions::{
    reopen::{not_found, parse_session, saved_workspace},
    start::queued,
    Entered, FirstTurn, Hold, OpenWith, Sessions, TurnKind,
};
use rho_sessions::{app::session_commands::may_be_command, session::SessionPersistence};

impl Sessions {
    pub(in crate::app::daemon_host::sessions) async fn save_prompt(
        &self,
        target: &rho_protocol::SessionId,
        with: OpenWith,
        mut message: Message,
    ) -> Result<SessionPromptAnswer, RpcError> {
        let id = parse_session(target)?;
        let command = message.content.iter().any(|block| {
            matches!(block, rho_protocol::ContentBlock::Text { text } if may_be_command(text))
        });
        let answer = queued(message.turn.clone(), /*sent_again*/ false);
        loop {
            let loaded = self.loaded().get(&id).cloned();
            if let Some(session) = loaded {
                let Some(turn) = session.enter() else {
                    continue;
                };
                self.admits(&session, &turn, &message, /*limit*/ None)?;
                if let Some(known) = self.check_prompt(&session, &turn, &message)? {
                    drop(turn);
                    let turn = match known {
                        Entered::SentAgain(sent) => sent.id,
                        Entered::Queued { turn, .. } => {
                            self.go_on_interrupted(&session);
                            turn
                        }
                        Entered::Started(_) | Entered::BehindWakeWait => unreachable!(),
                    };
                    return Ok(queued(turn, /*sent_again*/ true));
                }
                Hold::admits_prompt(turn.hold)?;
                if self.work_waits_to_begin(&session) {
                    return Err(busy());
                }
                let running = turn.active.is_some() && turn.kind == TurnKind::Prompt;
                let from = message.prompter().and_then(|sender| sender.local());
                if running && (command || from == Some(&id)) {
                    return Err(busy());
                }
                // Reserve each unread reply until the turn charges it on read.
                if let Some(hop) = from.and_then(|from| self.hop(from, &session)) {
                    let waiting = session
                        .queue
                        .lock()
                        .waiting()
                        .filter(|earlier| earlier.owner == message.owner)
                        .count();
                    hop.check(&self.jobs, waiting)?;
                }
                message.steers = !command && session.queue.can_join();
                let steers = message.steers;
                let message = Arc::new(message);
                session.queue_message(&message).map_err(save_error)?;
                drop(turn);
                if steers {
                    self.jobs.wait_saved(&session.job);
                }
                self.go_on_interrupted(&session);
                return Ok(answer);
            }
            let workspace = saved_workspace(&id).await?;
            if let Some(cap) = with.grant.scope.max_mode {
                self.refuse_closed_above(&id, cap, /*limit*/ None)?;
            }
            let pending = self.pending(&id, &message);
            let queue = self.queues.of(&id, SessionPersistence::Saved);
            // The session is added under this too, so it stays unloaded and no
            // other prompt to it gets in between. Every other session goes on
            // while the disk takes the message.
            let joining = queue.joining.lock().await;
            // The stop waits for this, so a restart finds the message queued.
            let unloading = tokio::select! {
                biased;
                () = self.stopping.cancelled() => return Err(super::super::stopping()),
                unloading = self.unloading.read() => unloading,
            };
            {
                let loaded = self.loaded();
                // Deleted meanwhile, its queue is gone too.
                if loaded.contains_key(&id) || !self.queues.has(&id, &queue) {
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
                queue.admitting.store(true, Ordering::Release);
            }
            let open = !queue.runs_on() || self.restart_resumes.waits(&id);
            let saved = if let Some(turn) = queue.waits_with(&message.key) {
                queue.edit(|state| state.resume(&message.owner, &turn));
                Ok(queued(turn, /*sent_again*/ true))
            } else {
                message.steers = !command && queue.can_join();
                queue.enqueue(&Arc::new(message), pending).map(|()| answer)
            };
            queue.admitting.store(false, Ordering::Release);
            let answer = saved.map_err(save_error)?;
            // Deleted during the save, which may have come after its queue was
            // cleared.
            if !self.queues.has(&id, &queue) {
                queue.edit(|state| state.messages.clear());
                return Err(not_found(&id));
            }
            drop((joining, unloading));
            if open && queue.runs_on() {
                queue.open_for_prompt(id, with);
            }
            return Ok(answer);
        }
    }

    pub(in crate::app::daemon_host) fn queued_starts(&self) -> HashSet<SessionId> {
        self.queues
            .lock()
            .iter()
            .filter(|(_, queue)| {
                // Before its state, which has the message once this is unset.
                if queue.admitting.load(Ordering::Acquire) {
                    return true;
                }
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
    /// Do not pass an earlier message that needs its own turn.
    fn can_join(&self) -> bool {
        self.lock().waiting().all(|earlier| earlier.steers)
    }

    fn open_for_prompt(self: Arc<Self>, id: SessionId, with: OpenWith) {
        let Some(sessions) = self.sessions.upgrade() else {
            return;
        };
        tokio::spawn(async move {
            let target = rho_protocol::SessionId::new(id.as_str());
            for pause in pauses() {
                let error = match sessions.session(&target, &with, FirstTurn::Prompt).await {
                    Ok(opened) => {
                        opened.release_wake_for_prompt();
                        sessions.go_on_interrupted(&opened);
                        return;
                    }
                    Err(error) => error,
                };
                if error.error_code() == Some(ErrorCode::DaemonStopping) {
                    return;
                }
                let Some(pause) = pause.filter(|_| may_pass(&error)) else {
                    sessions.hold_queue_of(&id, Some(error.message));
                    return;
                };
                tracing::info!(target: "rho_coding_agent::app::daemon_host::sessions::queue::admission", session = %id, %error, ?pause, "could not open a session to run its queue; trying again");
                // Taken back, or held by a person, meanwhile.
                if !sessions.pause(pause).await || !self.runs_on() {
                    return;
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

#[cfg(test)]
#[path = "admission_tests.rs"]
mod tests;
