//! A v2 session's turns: each prompt, from its send to the `idle` state
//! that ends the foreground work it started, then the next turn the parent's
//! inbox holds.
//!
//! The prompt response only says the agent took the prompt. Work starts
//! with the session's `running` (or `requires_action`) state and ends with
//! its next `idle`; an `idle` before any work since the prompt, such as the
//! snapshot a session sends as it sets up, ends nothing. Updates of other
//! sessions, such as the agent's own subagents, are not followed here.

use super::{setup, updates, updates::TurnEnd, v1_options};
use crate::acp_runtime::{
    driver::{render, DriverContext, DriverOutcome, CANCEL_DRAIN_BUDGET},
    handshake::error,
    policy::AcpAgentPolicy,
    turn::TurnClassification,
};
use crate::cli_runtime::{
    agent_event::{render::EventRenderer, AgentEvent},
    parent_messages::{Delivered, ParentMessageInbox},
    status_sink::StatusSink,
    stream_effect::{StatusPatch, StreamEffect},
};
use agent_client_protocol::{
    v2::{schema as v2, ActiveSession},
    Agent, Error,
};
use std::{collections::VecDeque, future::Future, pin::Pin, sync::Mutex};
use tokio::sync::mpsc;

/// The agent's answer to a prompt: that it took it, or why not.
type Ack = Pin<Box<dyn Future<Output = Result<v2::PromptResponse, Error>> + Send>>;

fn send(session: &ActiveSession<Agent>, prompt: Vec<v2::ContentBlock>) -> Ack {
    Box::pin(session.send_prompt_blocks(prompt).block_task())
}

pub(super) async fn run<P: AcpAgentPolicy>(
    session: &ActiveSession<Agent>,
    policy: &Mutex<P>,
    context: DriverContext<'_>,
    updates_rx: &mut mpsc::UnboundedReceiver<v2::UpdateSessionNotification>,
    events_rx: &mut mpsc::UnboundedReceiver<AgentEvent>,
) -> Result<DriverOutcome, Error> {
    let DriverContext {
        prompt,
        cancellation,
        inbox,
        renderer,
        sink,
        prompt_results,
        ..
    } = context;
    let session_id = session.session_id().to_string();
    sink.mark_running();
    let prompt_results = prompt_results.take();
    let first = match &prompt_results {
        // A block of their own, ahead of the prompt, so the agent reads
        // where they end and the person's text begins.
        Some(results) => vec![results.framed().into(), prompt.to_owned().into()],
        None => vec![prompt.to_owned().into()],
    };
    let mut ack = Some(send(session, first));
    for event in prompt_results
        .into_iter()
        .flat_map(|results| results.settle(Delivered::NextTurn))
    {
        sink.apply_effect(StreamEffect::Attachment(event));
    }
    // Recorded once the prompt is out, never before: a later turn resumes
    // the session this names.
    sink.apply_effect(StreamEffect::Status(StatusPatch {
        runtime_session_id: Some(session_id.clone()),
        ..StatusPatch::default()
    }));
    // What arrived while the session set up. A config update among it is
    // older than the options the fence checked last, and the latest list
    // wins, so it is not checked again.
    let mut queued: VecDeque<_> = std::iter::from_fn(|| updates_rx.try_recv().ok())
        .filter(|notification: &v2::UpdateSessionNotification| {
            !matches!(
                notification.update,
                v2::SessionUpdate::ConfigOptionUpdate(_)
            )
        })
        .collect();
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
                render(renderer, sink, AgentEvent::Notice("acp: session/cancel did not end the turn within shutdown grace budget 200 ms; terminating agent".into()));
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
            Some(notification) = async { match queued.pop_front() { Some(notification) => Some(notification), None => updates_rx.recv().await } } => {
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
                    update => {
                        show(&update, policy, renderer, sink);
                        continue;
                    }
                };
                let end = TurnEnd::of(idle.stop_reason.as_ref(), cancelled_by_us);
                while let Ok(event) = events_rx.try_recv() { render(renderer, sink, event); }
                if let Some(detail) = end.detail {
                    render(renderer, sink, AgentEvent::Notice(detail));
                }
                if let Some(reason) = end.reason {
                    render(renderer, sink, AgentEvent::TurnEnded(reason));
                }
                if end.classification == TurnClassification::Success {
                    // Atomic with sends: a racing message either becomes the
                    // next turn or is rejected.
                    if let Some(text) = inbox.as_mut().and_then(ParentMessageInbox::take_next_or_close) {
                        // The run's answer is the last turn's reply; the host keeps this one too.
                        sink.turn_replied(renderer.result_text());
                        ack = Some(send(session, vec![text.framed().into()]));
                        working = false;
                        for event in text.settle(Delivered::NextTurn) { sink.apply_effect(StreamEffect::Attachment(event)); }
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

/// Renders `update` as far as the v2 client shows it, with the status its
/// policy reads off it, such as a rate limit in a usage update's `_meta`.
fn show<P: AcpAgentPolicy>(
    update: &v2::SessionUpdate,
    policy: &Mutex<P>,
    renderer: &mut EventRenderer,
    sink: &mut StatusSink,
) {
    let update = match updates::rendered(update) {
        None => return,
        Some(Ok(update)) => update,
        Some(Err(source)) => {
            render(renderer, sink, AgentEvent::Notice(source.to_string()));
            return;
        }
    };
    let status = policy.lock().expect("ACP policy").status_effects(&update);
    for effect in status {
        sink.apply_effect(effect);
    }
    render(renderer, sink, AgentEvent::from(update));
}
