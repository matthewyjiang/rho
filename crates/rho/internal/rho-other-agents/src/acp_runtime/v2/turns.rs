//! A v2 session's turns: each prompt, from its send to the `idle` state
//! that ends the foreground work it started, then the next turn the parent's
//! inbox holds.
//!
//! The prompt response only says the agent took the prompt. Work starts
//! with the session's `running` (or `requires_action`) state and ends with
//! its next `idle`; an `idle` before any work since the prompt, such as the
//! snapshot a session sends as it sets up, ends nothing. The agent's own
//! subagents work under sessions of their own, which their runs record
//! ([`Children`]), and end nothing of the root's turn.
//!
//! The agent's answers to prompts are read in order with its updates
//! ([`Inbound`]), so a turn knows which `idle` came before an answer.
//!
//! A parent message that arrives while the turn works is steered into it
//! as another `session/prompt`: the agent inserts a prompt into the turn it
//! is busy with, answers once it did, and ends both with the turn's one
//! `idle` (claude-agent-acp 0.114.0, recorded in the attended wire check).
//! A steer the agent took only after that `idle` starts a turn of its own,
//! so an `idle` while a prompt is unanswered ends only the turn before it,
//! and the steer counts as the next turn however its answer and the new
//! turn's `running` are ordered. A steer the agent refuses goes as the next
//! turn.
//!
//! Once the prompted turn ended, the run ends as soon as two things hold,
//! in a turn the agent started on its own too: nothing of the agent's own
//! may still report, or its time is up ([`Background::until`]), and the
//! run's host owes no message ([`ParentMessageInbox::settled`]). The turns
//! the agent starts on its own are the run's turns too, and the last one's
//! reply is the run's answer. A parent message meanwhile goes as the next
//! turn, or is steered into the agent's own. One with the agent, or one it
//! refused, holds the run until it is taken: its turn is a prompted one.
//!
//! Two agent policies keep the run past a turn's end. An agent that asks
//! its question only after the turn that announced it went `idle` has the
//! run wait for the question, and the turn its answer starts
//! ([`Question`]). An agent whose cancel leaves the cancelled turn's work
//! running is sent one more prompt to stop it ([`after_cancel`]).

use super::{
    after_cancel,
    ask_bridge::{self, AgentAsk},
    background::Background,
    children::Children,
    compaction::Compactions,
    question::Question,
    setup,
    tool_calls::ToolCalls,
    updates,
    updates::TurnEnd,
    v1_options, Inbound, Updates,
};
use crate::acp_runtime::{
    agent_tools::Served,
    asks::{settle, Asker},
    connection,
    deciders::Deciders,
    driver::{render, DriverOutcome, CANCEL_DRAIN_BUDGET},
    handshake::{error, refused},
    person::Person,
    policy::AcpAgentPolicy,
    seen_options,
    turn::TurnClassification,
};
use crate::cli_runtime::{
    after_compaction::AfterCompaction,
    agent_event::{render::EventRenderer, AgentEvent},
    parent_messages::{Delivered, ParentMessage, ParentMessageInbox},
    status_sink::StatusSink,
    BackgroundWork, CliPrompt,
};
use agent_client_protocol::{
    v2::{schema as v2, ActiveSession},
    Agent, Error,
};
use futures_util::{stream::FuturesUnordered, StreamExt};
use rho_tools::cancellation::RunCancellation;
use std::{collections::HashSet, sync::Mutex};
use tokio::sync::mpsc;

/// Steering for one session: at most one parent message is with the agent
/// or waiting on it, so messages keep their order.
enum Steer {
    /// No inbox, or it closed.
    Off,
    /// Ready for the next parent message.
    Ready,
    /// Sent into the turn as a `session/prompt`, until the agent answers
    /// it. `late` once the turn it was sent into ended.
    InFlight { text: ParentMessage, late: bool },
    /// The agent refused it; it goes as the next turn.
    Refused(ParentMessage),
}

impl Steer {
    fn take_refused(&mut self) -> Option<ParentMessage> {
        match std::mem::replace(self, Self::Ready) {
            Self::Refused(text) => Some(text),
            other => {
                *self = other;
                None
            }
        }
    }

    /// Tells the parent of the message the agent has not taken, which no
    /// turn will carry now the run ends.
    fn drop_undelivered(&mut self, renderer: &mut EventRenderer, sink: &mut StatusSink) {
        match std::mem::replace(self, Self::Off) {
            Self::InFlight { text, .. } | Self::Refused(text) => {
                render(
                    renderer,
                    sink,
                    AgentEvent::Notice(text.undelivered_notice().into()),
                );
            }
            Self::Off | Self::Ready => {}
        }
    }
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
    pub(super) prompt_results: &'a mut Vec<ParentMessage>,
    pub(super) after_compaction: Option<&'a mut AfterCompaction>,
    /// The tools the run serves the agent, if it gets any.
    pub(super) served: Option<&'a Served>,
    /// Who answers what the agent asks a person; `None` when nobody
    /// attends the run.
    pub(super) person: Option<&'a Person>,
    pub(super) background_work: BackgroundWork,
}

/// The channels the connection's handlers feed a session's turns.
pub(super) struct Incoming<'a> {
    pub(super) updates: &'a mut Updates,
    pub(super) asks: &'a mut mpsc::UnboundedReceiver<AgentAsk>,
    pub(super) events: &'a mut mpsc::UnboundedReceiver<AgentEvent>,
}

/// Runs the session's turns until the run ends, recording the agent's own
/// subagents into `children`, which the caller ends with the run.
pub(super) async fn run<P: AcpAgentPolicy>(
    session: &ActiveSession<Agent>,
    policy: &Mutex<P>,
    context: Turns<'_>,
    incoming: Incoming<'_>,
    children: &mut Children<'_>,
) -> Result<DriverOutcome, Error> {
    let Turns {
        prompt,
        cancellation,
        inbox,
        renderer,
        sink,
        prompt_results,
        after_compaction,
        served,
        person,
        background_work,
    } = context;
    let Incoming {
        updates,
        asks: asks_rx,
        events: events_rx,
    } = incoming;
    let deciders = Deciders::new(policy, served);
    let mut tool_calls = ToolCalls::default();
    // Ids only, for the session lifetime, as on v1.
    let mut rejected = HashSet::new();
    // What the agent asked the person and waits on, answered as each settles.
    let mut pending_asks = FuturesUnordered::new();
    let session_id = session.session_id().to_string();
    sink.mark_running();
    updates.prompting();
    let mut compactions = Compactions::new(after_compaction);
    let prompt_results = std::mem::take(prompt_results);
    let first = connection::v2_blocks(connection::first_prompt(prompt, &prompt_results));
    updates.prompt(session, first)?;
    connection::prompt_sent(sink, prompt_results, &session_id);
    // A turn's own prompt is unanswered. At most one prompt is: a steer
    // goes only once the turn's prompt was answered, and the next turn's
    // only once no steer is in flight.
    let mut awaiting = true;
    let mut cancelled_by_us = false;
    let mut cancel_deadline = None;
    // Foreground work started since the last prompt was sent.
    let mut working = false;
    let mut background = Background::default();
    // The last turn's reply while a turn the agent started on its own runs:
    // the run's answer if that turn does not end well.
    let mut kept_reply: Option<String> = None;
    let mut question = Question::default();
    let mut steer = if inbox.is_some() {
        Steer::Ready
    } else {
        Steer::Off
    };
    loop {
        let own_until = match background_work {
            BackgroundWork::Await => background.until(),
            BackgroundWork::Leave => None,
        };
        let host_settled = inbox.as_ref().map(ParentMessageInbox::settled);
        // A prompt that starts the next turn is unanswered.
        let prompting = awaiting || matches!(steer, Steer::InFlight { late: true, .. });
        let questioning = question.deadline().is_some();
        tokio::select! {
            biased;
            _ = cancellation.cancelled(), if !cancelled_by_us => {
                session.cancel_active_work()?;
                cancelled_by_us = true;
                cancel_deadline = Some(tokio::time::Instant::now() + CANCEL_DRAIN_BUDGET);
                if let Some(inbox) = inbox.as_ref() { inbox.seal(); }
            }
            () = sleep_until(cancel_deadline) => {
                // With no work running, no `idle` is owed (the SDK's
                // `cancel_active_work`), so only work left running is news.
                if working {
                    render(renderer, sink, AgentEvent::Notice("acp: session/cancel did not end the turn within shutdown grace budget 200 ms; terminating agent".into()));
                }
                steer.drop_undelivered(renderer, sink);
                return Ok(DriverOutcome::stopped(renderer, Some(session_id)));
            }
            // A steer the agent refused goes once the turn ended.
            Some(text) = async { steer.take_refused() }, if !working && !awaiting && !questioning && !cancelled_by_us => {
                next_turn(session, updates, sink, renderer, text)?;
                awaiting = true;
            }
            // Nothing keeps the run any more.
            () = async {
                if let Some(until) = own_until { tokio::time::sleep_until(until).await; }
                if let Some(settled) = host_settled { settled.await; }
            }, if background.after_prompted() && matches!(steer, Steer::Off | Steer::Ready) && !awaiting && !questioning && !cancelled_by_us => {
                match finish(inbox, &mut steer, renderer, sink) {
                    // A message that came meanwhile goes as the next turn.
                    Some(text) if !working => {
                        next_turn(session, updates, sink, renderer, text)?;
                        awaiting = true;
                    }
                    Some(text) => {
                        updates.prompt(session, connection::v2_blocks(text.content()))?;
                        steer = Steer::InFlight { text, late: false };
                    }
                    None => {
                        if let Some(notice) = background.expired(tokio::time::Instant::now()) {
                            render(renderer, sink, AgentEvent::Notice(notice));
                        }
                        return Ok(kept(kept_reply, renderer, session_id));
                    }
                }
            }
            // The question waited on did not come, or no turn followed its
            // answer: the run goes on as after any turn.
            () = sleep_until(question.deadline()), if pending_asks.is_empty() && !cancelled_by_us => {
                render(renderer, sink, AgentEvent::Notice(question.expired()));
                background.idle(tokio::time::Instant::now());
            }
            text = async { inbox.as_mut().expect("steering needs an inbox").recv().await }, if matches!(steer, Steer::Ready) && (working || background.after_prompted()) && !awaiting && !cancelled_by_us => match text {
                // While the agent works on its own, it is steered as in any turn.
                Some(text) if working => {
                    updates.prompt(session, connection::v2_blocks(text.content()))?;
                    steer = Steer::InFlight { text, late: false };
                }
                Some(text) => {
                    next_turn(session, updates, sink, renderer, text)?;
                    awaiting = true;
                }
                None => steer = Steer::Off,
            },
            Some(ask) = asks_rx.recv() => {
                let asker = Asker { person, cancellation, cancelled_by_us };
                pending_asks.extend(ask_bridge::answer(ask, &deciders, asker, &mut rejected)?);
                question.heard(tokio::time::Instant::now());
            }
            Some(settled) = pending_asks.next() => {
                settle(settled, policy, &mut rejected)?;
                question.heard(tokio::time::Instant::now());
            }
            Some(inbound) = updates.next() => {
                let notification = match inbound {
                    Inbound::Update(notification) => *notification,
                    // Never reaches a turn: setup reads every answer it
                    // asked for ([`Updates::ask`]).
                    Inbound::Answered => continue,
                    Inbound::Took(took) => {
                        let taken = took.is_ok();
                        if taken { background.prompted(); }
                        if let Steer::InFlight { .. } = steer {
                            let Steer::InFlight { text, late } = std::mem::replace(&mut steer, Steer::Ready) else { unreachable!() };
                            match took {
                                Ok(_) if !late => connection::delivered(sink, text, Delivered::Steered),
                                // Taken after the turn it was sent into
                                // ended, it started a turn of its own.
                                Ok(_) => connection::delivered(sink, text, Delivered::NextTurn),
                                Err(_) if cancelled_by_us => render(renderer, sink, AgentEvent::Notice(text.undelivered_notice().into())),
                                Err(source) => {
                                    render(renderer, sink, AgentEvent::Notice(format!("acp: the agent refused a steering session/prompt: {source}; sending the message as the next turn")));
                                    if !late {
                                        steer = Steer::Refused(text);
                                    } else {
                                        // The turn it was sent into ended
                                        // waiting for it: it goes now.
                                        updates.prompt(session, connection::v2_blocks(text.content()))?;
                                        awaiting = true;
                                        connection::delivered(sink, text, Delivered::NextTurn);
                                    }
                                }
                            }
                            if taken { compactions.prompt_taken(); }
                            continue;
                        }
                        awaiting = false;
                        match took {
                            Ok(_) => compactions.prompt_taken(),
                            // A cancel can drop a prompt the agent had not taken yet.
                            Err(_) if cancelled_by_us => {
                                steer.drop_undelivered(renderer, sink);
                                return Ok(DriverOutcome::stopped(renderer, Some(session_id)));
                            }
                            Err(source) => return Err(refused("session/prompt", &source)),
                        }
                        continue;
                    }
                };
                if notification.session_id.to_string() != session_id {
                    if let Err(notice) = children.updated(notification, &rejected).await {
                        render(renderer, sink, AgentEvent::Notice(notice));
                    }
                    continue;
                }
                // What a served call drew goes first, as on v1.
                while let Ok(event) = events_rx.try_recv() { render(renderer, sink, event); }
                match &notification.update {
                    v2::SessionUpdate::StateUpdate(state) => background.observe(state),
                    v2::SessionUpdate::ToolCallUpdate(call) => {
                        background.tool_call(call);
                        compactions.tool_call(call, inbox.as_mut());
                    }
                    v2::SessionUpdate::AgentThoughtChunk(_) => compactions.went_on(inbox.as_mut()),
                    v2::SessionUpdate::AgentMessageChunk(chunk) => {
                        compactions.went_on(inbox.as_mut());
                        if working && chunk.meta.as_ref().is_some_and(|meta| policy.lock().expect("ACP policy").asks_after_turn(meta)) {
                            question.asked();
                        }
                    }
                    _ => {}
                }
                let idle = match notification.update {
                    v2::SessionUpdate::StateUpdate(v2::StateUpdate::Running(_) | v2::StateUpdate::RequiresAction(_)) => {
                        // A turn the agent started on its own, such as on the
                        // answer to its question, follows the last.
                        let answers = !working && question.turn_started();
                        if answers || (background.after_prompted() && !working && !prompting) {
                            sink.turn_replied(renderer.result_text());
                            kept_reply = Some(renderer.result_text().to_owned());
                        }
                        working = true;
                        continue;
                    }
                    v2::SessionUpdate::StateUpdate(v2::StateUpdate::Idle(idle)) if working => idle,
                    // Its background work changed while the run waits on it.
                    v2::SessionUpdate::StateUpdate(v2::StateUpdate::Idle(_)) if background.after_prompted() && !prompting => {
                        background.idle(tokio::time::Instant::now());
                        continue;
                    }
                    v2::SessionUpdate::SubagentUpdate(update) => {
                        children.announced(update, &session_id);
                        continue;
                    }
                    v2::SessionUpdate::CompactionUpdate(update) => {
                        if let Some(notice) = compactions.updated(update, inbox.as_mut()) {
                            render(renderer, sink, notice);
                        }
                        continue;
                    }
                    v2::SessionUpdate::SessionMessage(message) => {
                        if let Err(notice) = children.messaged(&message, &session_id).await {
                            render(renderer, sink, AgentEvent::Notice(notice));
                        }
                        continue;
                    }
                    v2::SessionUpdate::ConfigOptionUpdate(update) => {
                        let required = policy.lock().expect("ACP policy").session_mode();
                        let options = v1_options(&update.config_options);
                        setup::check_mode(&options, required.as_ref())?;
                        if let Some(model) = seen_options::current_model(&options) {
                            sink.runs_on(&model);
                        }
                        continue;
                    }
                    update => {
                        match updates::rendered(&update, &mut tool_calls) {
                            None => {}
                            Some(Ok(update)) => deciders.show(update, &rejected, renderer, sink),
                            Some(Err(source)) => render(renderer, sink, AgentEvent::Notice(source.to_string())),
                        }
                        continue;
                    }
                };
                let end = TurnEnd::of(idle.stop_reason.as_ref(), cancelled_by_us);
                while let Ok(event) = events_rx.try_recv() { render(renderer, sink, event); }
                render(renderer, sink, AgentEvent::TurnEnded(end.reason));
                working = false;
                // A turn the agent started on its own that did not end well
                // ends what the run kept it for, on the reply before it.
                if let (Some(reply), false) = (&kept_reply, end.classification == TurnClassification::Success || cancelled_by_us) {
                    render(renderer, sink, AgentEvent::Notice(format!("acp: a turn the agent started on its own ended {:?}; the run keeps the reply before it", end.classification)));
                    let reply = reply.clone();
                    steer.drop_undelivered(renderer, sink);
                    if let Some(inbox) = inbox.as_ref() { inbox.seal(); }
                    return Ok(kept(Some(reply), renderer, session_id));
                }
                kept_reply = None;
                if end.classification == TurnClassification::Success {
                    // A prompt still unanswered starts the next turn, as one
                    // the agent holds while a turn it started on its own runs.
                    if awaiting {
                        sink.turn_replied(renderer.result_text());
                        continue;
                    }
                    // A steer still unanswered starts the next turn.
                    if let Steer::InFlight { late, .. } = &mut steer {
                        *late = true;
                        sink.turn_replied(renderer.result_text());
                        continue;
                    }
                    // Reached only with no prompt of the run's unanswered:
                    // a turn such a prompt still owes supersedes the
                    // question, whose state that turn's `running` drops.
                    if question.turn_ended(tokio::time::Instant::now()) {
                        continue;
                    }
                    background.idle(tokio::time::Instant::now());
                    continue;
                }
                // It was waiting for a turn that will not come.
                let unanswered = usize::from(awaiting) + usize::from(matches!(steer, Steer::InFlight { .. }));
                steer.drop_undelivered(renderer, sink);
                if let Some(inbox) = inbox.as_ref() { inbox.seal(); }
                if cancelled_by_us {
                    let cleanup = policy.lock().expect("ACP policy").after_cancel();
                    if let Some(prompt) = cleanup {
                        let notice = after_cancel::clean_up(session, prompt, updates, unanswered).await?;
                        render(renderer, sink, AgentEvent::Notice(notice));
                    }
                }
                return Ok(DriverOutcome::ended(end.classification, renderer, session_id));
            }
            Some(event) = events_rx.recv() => render(renderer, sink, event),
            _ = session.connection().incoming_closed() => {
                steer.drop_undelivered(renderer, sink);
                // What the run kept the agent for is lost, not its answer.
                if background.after_prompted() && !prompting {
                    render(renderer, sink, AgentEvent::Notice("acp: the agent closed the connection while the run waited on its background work".into()));
                    return Ok(kept(kept_reply, renderer, session_id));
                }
                return Err(error("acp: connection closed before the turn ended"));
            }
        }
    }
}

/// Sleeps until `deadline`, or forever without one.
async fn sleep_until(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

/// Sends `text` as the next turn. The reply of the turn that ended is the
/// host's too; the run's answer will be the last turn's.
fn next_turn(
    session: &ActiveSession<Agent>,
    updates: &Updates,
    sink: &mut StatusSink,
    renderer: &EventRenderer,
    text: ParentMessage,
) -> Result<(), Error> {
    sink.turn_replied(renderer.result_text());
    updates.prompt(session, connection::v2_blocks(text.content()))?;
    connection::delivered(sink, text, Delivered::NextTurn);
    Ok(())
}

/// The run's work is done: the parent message that came meanwhile, which
/// goes as the next turn, or `None` once the inbox is closed and the run
/// ends. Atomic with sends: a racing message is taken or rejected.
fn finish(
    inbox: &mut Option<ParentMessageInbox>,
    steer: &mut Steer,
    renderer: &mut EventRenderer,
    sink: &mut StatusSink,
) -> Option<ParentMessage> {
    if let Some(text) = inbox
        .as_mut()
        .and_then(ParentMessageInbox::take_next_or_close)
    {
        return Some(text);
    }
    steer.drop_undelivered(renderer, sink);
    if let Some(inbox) = inbox.as_ref() {
        inbox.seal();
    }
    None
}

/// The run's outcome once it stops keeping the agent: the reply before a
/// turn the agent started on its own that is cut short, else the last.
fn kept(kept_reply: Option<String>, renderer: &EventRenderer, session_id: String) -> DriverOutcome {
    let mut outcome = DriverOutcome::ended(TurnClassification::Success, renderer, session_id);
    if let Some(reply) = kept_reply {
        outcome.result_text = reply;
    }
    outcome
}
