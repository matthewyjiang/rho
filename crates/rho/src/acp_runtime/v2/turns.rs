//! A v2 session's turns: each prompt, from its send to the `idle` state
//! that ends the foreground work it started, then the next turn the parent's
//! inbox holds.
//!
//! The prompt response only says the agent took the prompt. Work starts
//! with the session's `running` (or `requires_action`) state and ends with
//! its next `idle`; an `idle` before any work since the prompt, such as the
//! snapshot a session sends as it sets up, ends nothing. Updates of other
//! sessions, such as the agent's own subagents, are not followed here.

use super::{setup, tool_calls::ToolCalls, updates, updates::TurnEnd, v1_options, Updates};
use crate::acp_runtime::{
    agent_tools::Served,
    connection,
    driver::{render, Deciders, DriverOutcome, CANCEL_DRAIN_BUDGET},
    handshake::error,
    policy::AcpAgentPolicy,
    turn::TurnClassification,
};
use crate::cli_runtime::{
    agent_event::{render::EventRenderer, AgentEvent},
    parent_messages::{ParentMessage, ParentMessageInbox},
    status_sink::StatusSink,
    CliPrompt,
};
use agent_client_protocol::{
    v1::schema as v1,
    v2::{schema as v2, ActiveSession},
    Agent, Error,
};
use rho_tools::cancellation::RunCancellation;
use std::{future::Future, pin::Pin, sync::Mutex};
use tokio::sync::mpsc;

/// The agent's answer to a prompt: that it took it, or why not.
type Ack = Pin<Box<dyn Future<Output = Result<v2::PromptResponse, Error>> + Send>>;

fn send(session: &ActiveSession<Agent>, prompt: Vec<v2::ContentBlock>) -> Ack {
    Box::pin(session.send_prompt_blocks(prompt).block_task())
}

/// What a v2 session's turns read and write: the parts of a
/// [`DriverContext`] that outlive the session's setup.
///
/// [`DriverContext`]: crate::acp_runtime::driver::DriverContext
pub(super) struct Turns<'a> {
    pub(super) prompt: &'a CliPrompt,
    pub(super) cancellation: &'a RunCancellation,
    pub(super) inbox: &'a mut Option<ParentMessageInbox>,
    pub(super) renderer: &'a mut EventRenderer,
    pub(super) sink: &'a mut StatusSink,
    pub(super) prompt_results: &'a mut Option<ParentMessage>,
    /// The tools the run serves the agent, if it gets any.
    pub(super) served: Option<&'a Served>,
}

pub(super) async fn run<P: AcpAgentPolicy>(
    session: &ActiveSession<Agent>,
    policy: &Mutex<P>,
    context: Turns<'_>,
    updates: &mut Updates,
    events_rx: &mut mpsc::UnboundedReceiver<AgentEvent>,
) -> Result<DriverOutcome, Error> {
    let Turns {
        prompt,
        cancellation,
        inbox,
        renderer,
        sink,
        prompt_results,
        served,
    } = context;
    let deciders = Deciders { policy, served };
    let mut tool_calls = ToolCalls::default();
    let session_id = session.session_id().to_string();
    sink.mark_running();
    updates.prompting();
    let prompt_results = prompt_results.take();
    let first = connection::v2_blocks(connection::first_prompt(prompt, prompt_results.as_ref()));
    let mut ack = Some(send(session, first));
    connection::prompt_sent(sink, prompt_results, &session_id);
    let mut cancelled_by_us = false;
    let mut cancel_deadline = None;
    // Foreground work started since the last prompt was sent.
    let mut working = false;
    loop {
        tokio::select! {
            biased;
            _ = cancellation.cancelled(), if !cancelled_by_us => {
                session.cancel_active_work()?;
                cancelled_by_us = true;
                cancel_deadline = Some(tokio::time::Instant::now() + CANCEL_DRAIN_BUDGET);
                if let Some(inbox) = inbox.as_ref() { inbox.seal(); }
            }
            _ = async { match cancel_deadline { Some(deadline) => tokio::time::sleep_until(deadline).await, None => std::future::pending().await } } => {
                // With no work running, no `idle` is owed (the SDK's
                // `cancel_active_work`), so only work left running is news.
                if working {
                    render(renderer, sink, AgentEvent::Notice("acp: session/cancel did not end the turn within shutdown grace budget 200 ms; terminating agent".into()));
                }
                return Ok(DriverOutcome::stopped(renderer, Some(session_id)));
            }
            took = async { match ack.as_mut() { Some(ack) => ack.await, None => std::future::pending().await } } => {
                ack = None;
                match took {
                    Ok(_) => {}
                    // A cancel can drop a prompt the agent had not taken yet.
                    Err(_) if cancelled_by_us => return Ok(DriverOutcome::stopped(renderer, Some(session_id))),
                    Err(refused) => return Err(error(format!("acp: session/prompt: {refused}"))),
                }
            }
            Some(notification) = updates.next() => {
                if notification.session_id.to_string() != session_id {
                    continue;
                }
                // What a served call drew goes first, as on v1.
                while let Ok(event) = events_rx.try_recv() { render(renderer, sink, event); }
                let idle = match notification.update {
                    v2::SessionUpdate::StateUpdate(v2::StateUpdate::Running(_) | v2::StateUpdate::RequiresAction(_)) => {
                        working = true;
                        continue;
                    }
                    v2::SessionUpdate::StateUpdate(v2::StateUpdate::Idle(idle)) if working => idle,
                    v2::SessionUpdate::ConfigOptionUpdate(update) => {
                        let required = policy.lock().expect("ACP policy").session_mode();
                        setup::check_mode(&v1_options(&update.config_options), required.as_ref())?;
                        continue;
                    }
                    v2::SessionUpdate::ToolCallUpdate(call) => {
                        show(tool_calls.v1(&call), &deciders, renderer, sink);
                        continue;
                    }
                    update => {
                        match updates::rendered(&update) {
                            None => {}
                            Some(Ok(update)) => show(update, &deciders, renderer, sink),
                            Some(Err(source)) => render(renderer, sink, AgentEvent::Notice(source.to_string())),
                        }
                        continue;
                    }
                };
                let end = TurnEnd::of(idle.stop_reason.as_ref(), cancelled_by_us);
                while let Ok(event) = events_rx.try_recv() { render(renderer, sink, event); }
                render(renderer, sink, AgentEvent::TurnEnded(end.reason));
                if end.classification == TurnClassification::Success {
                    // Atomic with sends: a racing message either becomes the
                    // next turn or is rejected.
                    if let Some(text) = inbox.as_mut().and_then(ParentMessageInbox::take_next_or_close) {
                        // The run's answer is the last turn's reply; the host keeps this one too.
                        sink.turn_replied(renderer.result_text());
                        ack = Some(send(session, vec![text.framed().into()]));
                        working = false;
                        connection::delivered(sink, text);
                        continue;
                    }
                }
                if let Some(inbox) = inbox.as_ref() { inbox.seal(); }
                return Ok(DriverOutcome {
                    classification: end.classification,
                    session_id: Some(session_id),
                    result_text: renderer.result_text().to_owned(),
                    turns: renderer.turns(),
                });
            }
            Some(event) = events_rx.recv() => render(renderer, sink, event),
            _ = session.connection().incoming_closed() => return Err(error("acp: connection closed before the turn ended")),
        }
    }
}

/// Renders `update`, a v2 update in v1 form, with the status its policy
/// reads off it, such as a rate limit in a usage update's `_meta`. The run's
/// tools hear it first; a call of one of them draws its own card, so the
/// agent's is held back, as on v1.
fn show<P: AcpAgentPolicy>(
    update: v1::SessionUpdate,
    deciders: &Deciders<'_, P>,
    renderer: &mut EventRenderer,
    sink: &mut StatusSink,
) {
    let status = deciders
        .policy
        .lock()
        .expect("ACP policy")
        .status_effects(&update);
    for effect in status {
        sink.apply_effect(effect);
    }
    let served = deciders.hear(&update);
    let event = match update {
        v1::SessionUpdate::ToolCall(call) if served => AgentEvent::ServedToolCall(Box::new(call)),
        update => AgentEvent::from(update),
    };
    render(renderer, sink, event);
}
