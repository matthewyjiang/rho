//! Takes a session's subagent approvals and questions, with or without a turn.
//!
//! A subagent outlives the turn that started it and may ask long after, so
//! the session, not the turn, owns its subagents' input queue. One
//! watcher per loaded session, started as the session is added, opens each
//! ask as an input request of the session (`inputs`, [`Asker::Subagent`],
//! naming the subagent)
//! and gives the subagent whatever answer a client sends. No turn starts
//! and the model is not called: the subagent goes on with the answer, and
//! its result reaches the model as any other does.
//!
//! The watcher holds the session weakly and ends once the session is
//! dropped, which tells every subagent still asking that nobody will
//! answer.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, PoisonError, Weak},
    time::SystemTime,
};

use rho_protocol as wire;
use rho_sdk::{hooks::HookDispatcher, CancellationToken, SessionId};
use tokio::sync::{mpsc, oneshot};

use super::{inputs::Asker, LoadedSession, Sessions};
use rho_sessions::app::served_tools::ServedTools;
use rho_sessions::app::{
    session_runtime::{ApprovalId, SessionEvent, SessionRuntime, TurnControl},
    subagent_host_input::{OpenChildQuestions, SubagentHostInputRequest},
};

/// A session's side of its watcher.
pub(super) struct ChildInputs {
    /// The queue the session's subagents use, until the watcher takes it.
    asked: Mutex<Option<mpsc::Receiver<SubagentHostInputRequest>>>,
    /// Tells the session's hooks a question waits (#1721).
    hooks: HookDispatcher,
    /// Cancelled when the session is dropped.
    dropped: CancellationToken,
}

impl ChildInputs {
    /// Takes over the requests of the subagents of the session `runtime`
    /// runs, now and after any rebind, when a person can be asked.
    pub(super) fn of(runtime: &mut SessionRuntime) -> Option<Self> {
        let asked = runtime.host_takes_child_inputs()?;
        Some(Self {
            asked: Mutex::new(Some(asked)),
            hooks: runtime.hooks(),
            dropped: CancellationToken::new(),
        })
    }

    /// Takes over the requests of the subagents of the tools a session
    /// serves the agent of another runtime that runs it, `served`.
    pub(super) fn served(served: &mut ServedTools) -> Option<Self> {
        let asked = served.take_child_inputs()?;
        Some(Self {
            asked: Mutex::new(Some(asked)),
            hooks: served.hook_dispatcher(),
            dropped: CancellationToken::new(),
        })
    }
}

impl Drop for ChildInputs {
    fn drop(&mut self) {
        self.dropped.cancel();
    }
}

impl Sessions {
    /// Starts `session`'s watcher, if it takes its subagents' requests.
    /// Call once, as the session is added.
    pub(super) fn watch_child_inputs(&self, session: &Arc<LoadedSession>) {
        let Some(inputs) = &session.child_inputs else {
            return;
        };
        let Some(asked) = inputs
            .asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        else {
            return;
        };
        let watcher = take_inputs(
            Arc::downgrade(session),
            session.id.clone(),
            asked,
            inputs.hooks.clone(),
        );
        let dropped = inputs.dropped.clone();
        tokio::spawn(async move {
            tokio::select! {
                () = dropped.cancelled() => {}
                () = watcher => {}
            }
        });
    }
}

/// Opens each request arriving on `asked` as an input request of
/// `session`, and gives its subagent the answer, until the session is gone.
async fn take_inputs(
    session: Weak<LoadedSession>,
    id: SessionId,
    mut asked: mpsc::Receiver<SubagentHostInputRequest>,
    hooks: HookDispatcher,
) {
    // Where the session's input requests send the answers to these
    // requests, as a turn's go to the turn.
    let (control, mut answers) = mpsc::unbounded_channel();
    let mut open = OpenChildQuestions::default();
    // The children each number approvals from zero. Give them distinct
    // ids on this shared control channel, as a turn does for its tools.
    let mut next = 0;
    let mut approvals: BTreeMap<
        ApprovalId,
        oneshot::Sender<Result<rho_sdk::ApprovalDecision, String>>,
    > = BTreeMap::new();
    loop {
        tokio::select! {
            asked = asked.recv() => {
                let (Some(asked), Some(session)) = (asked, session.upgrade()) else {
                    return;
                };
                let asked = match asked {
                    SubagentHostInputRequest::Question(question) => question,
                    SubagentHostInputRequest::Approval { asker, request, response } => {
                        let id = ApprovalId::nth(next);
                        next += 1;
                        let ((), saved) = session.update_inputs(|inputs| {
                            inputs.open_child_approval(&control, id, &asker, request);
                        });
                        match saved {
                            Ok(()) => {
                                approvals.insert(id, response);
                            }
                            Err(message) => {
                                let _ = response.send(Err(message));
                            }
                        }
                        continue;
                    }
                };
                let asker = Asker::Subagent(asked.asker.wire());
                let (notice, request) = open.open(asked);
                session.feed.publish([wire::SessionEvent::Notice { text: notice }]);
                let event = SessionEvent::QuestionAsked {
                    id: request.id().clone(),
                    call_id: None,
                    request: request.clone(),
                };
                let ((), saved) = session.update_inputs(|inputs| {
                    inputs.note(asker, &control, &event, SystemTime::now());
                });
                if let Err(message) = saved {
                    open.fail(request.id(), message);
                    continue;
                }
                hooks.question_requested(&id, &request);
            }
            answer = answers.recv() => {
                let Some(session) = session.upgrade() else {
                    return;
                };
                match answer {
                    Some(TurnControl::AnswerQuestion { id, answer }) => {
                        if let Some(notice) = open.answer(&id, answer) {
                            session.feed.publish([wire::SessionEvent::Notice { text: notice }]);
                        }
                    }
                    Some(TurnControl::RespondApproval { id, decision }) => {
                        if let Some(reply) = approvals.remove(&id) {
                            let _ = reply.send(Ok(decision));
                        }
                    }
                    Some(
                        TurnControl::AnswerPlan { .. }
                        | TurnControl::AnswerSecret { .. }
                        | TurnControl::HostFailed { .. },
                    )
                    | None => {}
                }
            }
            abandoned = std::future::poll_fn(|cx| {
                for (id, reply) in &mut approvals {
                    if reply.poll_closed(cx).is_ready() {
                        return std::task::Poll::Ready(*id);
                    }
                }
                std::task::Poll::Pending
            }) => {
                approvals.remove(&abandoned);
                let Some(session) = session.upgrade() else {
                    return;
                };
                session.change_inputs(|inputs| inputs.withdraw_approval(&control, abandoned));
            }
            // Its subagent stopped waiting, as one the parent stopped does.
            abandoned = open.abandoned() => {
                let Some(session) = session.upgrade() else {
                    return;
                };
                session.change_inputs(|inputs| inputs.withdraw_question(&control, &abandoned));
            }
        }
    }
}
