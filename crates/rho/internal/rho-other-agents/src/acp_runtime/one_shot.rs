//! One ACP prompt with no run artifacts, for Rho's internal agents (advisor).
//!
//! Delegated runs go through [`super::run_session`], which owns the run
//! directory and the status contract. A one-shot keeps nothing: it spawns the
//! agent, opens one session with the policy's setup, sends one prompt, and
//! streams the answer to `on_progress`. Spawn, the mode fence, cost, and
//! stop-reason handling are shared with delegated runs; stderr is kept as a
//! bounded tail for failure text.

use super::{
    driver::CANCEL_DRAIN_BUDGET,
    handshake::{self, error},
    latest_options::LatestOptions,
    permission::choose_option,
    person::Attendance,
    policy::{AcpAgentPolicy, NestedAgents},
    reopen::{self, Replay},
    session::spawn_agent,
    transport::child_transport,
    turn::classify_stop,
    ExtensionAnswer,
};
use crate::{
    ambient::Ambient,
    cli_runtime::{agent_event::render::usd_cost, StderrTail},
    runtime_options::RuntimeOptions,
};
use agent_client_protocol::{
    util::MatchDispatch,
    v1::schema::{
        CancelNotification, ContentBlock, NewSessionRequest, RequestPermissionRequest,
        RequestPermissionResponse, SessionNotification, SessionUpdate,
    },
    v1::{self, SessionMessage, SessionSetup},
    Client, ConnectTo, Error, Handled, UntypedMessage,
};
use rho_sdk::CancellationToken;
use std::{path::Path, process::Stdio, sync::Mutex};

/// What the agent is doing, for a live progress card.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum OneShotProgress<'a> {
    Thinking,
    /// The answer so far.
    Answer(&'a str),
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct OneShotAnswer {
    pub(crate) text: String,
    /// Session spend the agent reported, in US dollars.
    pub(crate) cost_usd: Option<f64>,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum OneShotError {
    #[error("cancelled")]
    Cancelled,
    #[error("{0}")]
    Failed(String),
}

/// Spawn the policy's agent in `environment` and ask it `prompt` once, in
/// the plan's cwd: in its own session `resume`, or in a new one.
///
/// There is no run directory, so the policy must be complete as constructed:
/// `prepare` is not called.
pub(crate) async fn run_one_shot<P: AcpAgentPolicy>(
    policy: P,
    resume: Option<&str>,
    prompt: &str,
    environment: &Ambient,
    cancellation: &CancellationToken,
    on_progress: impl FnMut(OneShotProgress<'_>) + Send,
) -> Result<OneShotAnswer, OneShotError> {
    let program = policy.label().program;
    let executable = policy
        .resolve_executable(environment)
        .map_err(OneShotError::Failed)?;
    let plan = policy.spawn_plan().map_err(OneShotError::Failed)?;
    let cwd = plan.cwd.clone();
    let (mut child, stdin, stdout) = spawn_agent(
        program,
        &executable,
        plan,
        Stdio::piped(),
        /*before_spawn*/ None,
        environment,
    )
    .map_err(OneShotError::Failed)?;
    let stderr = tokio::spawn(StderrTail::capture(child.stderr()));
    let outcome = converse(
        child_transport(stdin, stdout, program),
        policy,
        resume,
        prompt,
        &cwd,
        cancellation,
        on_progress,
    )
    .await;
    // Agents keep serving after a turn; the answer is complete, so end it.
    child.terminate().await;
    let tail = stderr.await.map(StderrTail::finish).unwrap_or_default();
    outcome.map_err(|failure: OneShotError| match failure {
        OneShotError::Failed(detail) if !tail.trim().is_empty() => {
            OneShotError::Failed(format!("{detail}: {}", tail.trim()))
        }
        other => other,
    })
}

/// The protocol half of [`run_one_shot`], over any transport.
pub(super) async fn converse<P: AcpAgentPolicy>(
    transport: impl ConnectTo<Client> + 'static,
    policy: P,
    resume: Option<&str>,
    prompt: &str,
    cwd: &Path,
    cancellation: &CancellationToken,
    mut on_progress: impl FnMut(OneShotProgress<'_>) + Send,
) -> Result<OneShotAnswer, OneShotError> {
    let policy = Mutex::new(policy);
    let latest = LatestOptions::new(resume);
    let heard = latest.clone();
    let replay = Replay::default();
    let replayed = replay.clone();
    let outcome = Client
        .v1()
        .name("rho")
        .on_receive_dispatch(
            async move |message: v1::Dispatch, _cx| {
                heard.hear(&message);
                if replayed.drops(&message) {
                    return Ok(Handled::Yes);
                }
                Ok(Handled::No {
                    message,
                    retry: false,
                })
            },
            agent_client_protocol::on_receive_dispatch!(),
        )
        .connect_with(transport, async |cx| {
            let features = tokio::select! {
                biased;
                () = cancellation.cancelled() => return Ok(None),
                result = handshake::initialize(&cx, &policy, Attendance::Unattended, /*adapter*/ None) => result?,
            };
            // Setup can be cancelled and is bounded like a delegated run's;
            // once the session exists, the loop below owns cancellation.
            let opened = async {
                let Some(id) = resume else {
                    let meta = policy
                        .lock()
                        .expect("ACP policy")
                        .session_meta(NestedAgents::Off);
                    let request = NewSessionRequest::new(cwd.to_path_buf()).meta(meta);
                    let SessionSetup { session, response, .. } =
                        handshake::new_session(&cx, request, &policy, &features).await?;
                    return Ok((session, response.into()));
                };
                let how = features
                    .reopen
                    .ok_or_else(|| error("acp: the agent cannot reopen its session"))?;
                reopen::reopen(&cx, how, id, (cwd, Vec::new()), Vec::new(), &policy, &replay)
                    .await?
                    .map_err(|refused| handshake::refused(how.method(), &refused))
            };
            let (mut session, set_up) = tokio::select! {
                biased;
                () = cancellation.cancelled() => return Ok(None),
                opened = opened => opened?,
            };
            tokio::select! {
                biased;
                () = cancellation.cancelled() => return Ok(None),
                result = async {
                    handshake::require_mode(&session, &set_up, &policy).await?;
                    // A one-shot run sets only its policy's choices, so none
                    // is left out.
                    handshake::require_config(&session, &latest, &policy, &RuntimeOptions::default()).await
                } => { result?; }
            }
                    session.send_prompt(prompt)?;
                    let mut answer = OneShotAnswer::default();
                    loop {
                        let message = tokio::select! {
                            biased;
                            () = cancellation.cancelled() => {
                                session.connection().send_notification(CancelNotification::new(session.session_id().clone()))?;
                                // Give the agent the delegated runs' shutdown
                                // grace to stop the turn before the process ends.
                                let _ = tokio::time::timeout(CANCEL_DRAIN_BUDGET, async {
                                    while !matches!(session.read_update().await, Ok(SessionMessage::PromptResponse(_)) | Err(_)) {}
                                })
                                .await;
                                return Ok(None);
                            }
                            message = session.read_update() => message?,
                        };
                        match message {
                            SessionMessage::Message(dispatch) => {
                                answer_update(dispatch.into_raw(), &policy, &mut answer, &mut on_progress).await?;
                            }
                            SessionMessage::PromptResponse(response) => {
                                let stop = response?.stop_reason;
                                let turn = classify_stop(&stop, /*cancelled_by_us*/ false);
                                return match turn.failure_detail() {
                                    None => Ok(Some(answer)),
                                    Some(detail) => Err(error(detail)),
                                };
                            }
                            _ => return Err(error("acp: unhandled session message")),
                        }
                    }
        })
        .await;
    match outcome {
        Ok(Some(answer)) => Ok(answer),
        Ok(None) => Err(OneShotError::Cancelled),
        Err(_) if cancellation.is_cancelled() => Err(OneShotError::Cancelled),
        Err(source) => Err(OneShotError::Failed(super::connection::failure(&source))),
    }
}

async fn answer_update<P: AcpAgentPolicy>(
    dispatch: agent_client_protocol::Dispatch,
    policy: &Mutex<P>,
    answer: &mut OneShotAnswer,
    on_progress: &mut (impl FnMut(OneShotProgress<'_>) + Send),
) -> Result<(), Error> {
    MatchDispatch::new(dispatch)
        .if_notification(async |notification: SessionNotification| {
            let (update, required_mode) = {
                let policy = policy.lock().expect("ACP policy");
                (notification.update, policy.session_mode())
            };
            handshake::check_mode_update(&update, required_mode.as_ref())?;
            match update {
                SessionUpdate::AgentMessageChunk(chunk) => {
                    if let ContentBlock::Text(text) = chunk.content {
                        answer.text.push_str(&text.text);
                        on_progress(OneShotProgress::Answer(&answer.text));
                    }
                }
                SessionUpdate::AgentThoughtChunk(_) => on_progress(OneShotProgress::Thinking),
                SessionUpdate::UsageUpdate(usage) => {
                    if let Some(Ok(amount)) = usage.cost.as_ref().map(usd_cost) {
                        answer.cost_usd = Some(amount);
                    }
                }
                _ => {}
            }
            Ok(())
        })
        .await
        .if_request(async |request: RequestPermissionRequest, responder| {
            let decision = policy
                .lock()
                .expect("ACP policy")
                .decide_permission(&request);
            responder.respond(RequestPermissionResponse::new(choose_option(
                decision,
                &request.options,
            )))
        })
        .await
        .if_request(async |request: UntypedMessage, responder| {
            // No transcript to present into: only the reply is used.
            let answer = policy
                .lock()
                .expect("ACP policy")
                .answer_extension(&request.method, &request.params);
            match answer {
                Some(ExtensionAnswer { reply, .. }) => responder.respond(reply),
                None => responder.respond_with_error(Error::method_not_found()),
            }
        })
        .await
        .otherwise_ignore()
}

#[cfg(test)]
#[path = "one_shot_tests.rs"]
mod tests;
