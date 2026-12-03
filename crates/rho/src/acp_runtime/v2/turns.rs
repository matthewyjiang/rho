//! A v2 session's turns: each prompt, from its send to the `idle` state
//! that ends the foreground work it started, then the next turn the parent's
//! inbox holds.
//!
//! The prompt response only says the agent took the prompt. Work starts
//! with the session's `running` (or `requires_action`) state and ends with
//! its next `idle`; an `idle` before any work since the prompt, such as the
//! snapshot a session sends as it sets up, ends nothing. Updates of other
//! sessions, such as the agent's own subagents, are not followed here.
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
//! Once the prompted work is done, the run keeps the agent while its
//! background work may still report ([`Background`]): the turns the agent
//! starts on its own are the run's turns too, and the last one's reply is
//! the run's answer. A parent message meanwhile goes as the next turn.

use super::{
    ask_bridge::{self, AgentAsk},
    background::{Background, Expired, BACKGROUND_BUDGET},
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
    handshake::error,
    person::Person,
    policy::AcpAgentPolicy,
    turn::TurnClassification,
};
use crate::cli_runtime::{
    agent_event::{render::EventRenderer, AgentEvent},
    parent_messages::{Delivered, ParentMessage, ParentMessageInbox},
    status_sink::StatusSink,
    CliPrompt,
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
    /// No message is with the agent or waiting on it.
    fn is_ready_or_off(&self) -> bool {
        matches!(self, Self::Ready | Self::Off)
    }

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
    pub(super) prompt_results: &'a mut Option<ParentMessage>,
    /// The tools the run serves the agent, if it gets any.
    pub(super) served: Option<&'a Served>,
    /// Who answers what the agent asks a person; `None` when nobody
    /// attends the run.
    pub(super) person: Option<&'a Person>,
}

/// The channels the connection's handlers feed a session's turns.
pub(super) struct Incoming<'a> {
    pub(super) updates: &'a mut Updates,
    pub(super) asks: &'a mut mpsc::UnboundedReceiver<AgentAsk>,
    pub(super) events: &'a mut mpsc::UnboundedReceiver<AgentEvent>,
}

pub(super) async fn run<P: AcpAgentPolicy>(
    session: &ActiveSession<Agent>,
    policy: &Mutex<P>,
    context: Turns<'_>,
    incoming: Incoming<'_>,
) -> Result<DriverOutcome, Error> {
    let Turns {
        prompt,
        cancellation,
        inbox,
        renderer,
        sink,
        prompt_results,
        served,
        person,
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
    let prompt_results = prompt_results.take();
    let first = connection::v2_blocks(connection::first_prompt(prompt, prompt_results.as_ref()));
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
    // The prompted work is done: the run keeps the agent for its background
    // work ([`Background`]).
    let mut keeping = false;
    let mut steer = if inbox.is_some() {
        Steer::Ready
    } else {
        Steer::Off
    };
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
                steer.drop_undelivered(renderer, sink);
                return Ok(DriverOutcome::stopped(renderer, Some(session_id)));
            }
            _ = async { match background.deadline() { Some(deadline) => tokio::time::sleep_until(deadline).await, None => std::future::pending().await } }, if keeping && !cancelled_by_us => {
                if let Expired::Budget { still } = background.expired(tokio::time::Instant::now()) {
                    render(renderer, sink, AgentEvent::Notice(format!(
                        "acp: background work budget of {} min after the prompted turn is spent; stopping the agent with still running: {}",
                        BACKGROUND_BUDGET.as_secs() / 60,
                        still.join(", "),
                    )));
                }
                match finish(inbox, &mut steer, renderer, sink) {
                    Some(text) => {
                        next_turn(session, updates, sink, renderer, text)?;
                        (awaiting, keeping) = (true, false);
                        background.prompted();
                    },
                    None => return Ok(DriverOutcome::ended(TurnClassification::Success, renderer, session_id)),
                }
            }
            text = async { inbox.as_mut().expect("steering needs an inbox").recv().await }, if matches!(steer, Steer::Ready) && (working || keeping) && !awaiting && !cancelled_by_us => match text {
                // While the agent works on its own, it is steered as in any turn.
                Some(text) if working => {
                    updates.prompt(session, vec![text.framed().into()])?;
                    steer = Steer::InFlight { text, late: false };
                }
                Some(text) => {
                        next_turn(session, updates, sink, renderer, text)?;
                        (awaiting, keeping) = (true, false);
                        background.prompted();
                    },
                None => steer = Steer::Off,
            },
            Some(ask) = asks_rx.recv() => {
                let asker = Asker { person, cancellation, cancelled_by_us };
                pending_asks.extend(ask_bridge::answer(ask, &deciders, asker, &mut rejected)?);
            }
            Some(settled) = pending_asks.next() => settle(settled, policy, &mut rejected)?,
            Some(inbound) = updates.next() => {
                let notification = match inbound {
                    Inbound::Update(notification) => *notification,
                    Inbound::Took(took) => {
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
                                        updates.prompt(session, vec![text.framed().into()])?;
                                        awaiting = true;
                                        connection::delivered(sink, text, Delivered::NextTurn);
                                    }
                                }
                            }
                            continue;
                        }
                        awaiting = false;
                        match took {
                            Ok(_) => {}
                            // A cancel can drop a prompt the agent had not taken yet.
                            Err(_) if cancelled_by_us => {
                                steer.drop_undelivered(renderer, sink);
                                return Ok(DriverOutcome::stopped(renderer, Some(session_id)));
                            }
                            Err(refused) => return Err(error(format!("acp: session/prompt: {refused}"))),
                        }
                        continue;
                    }
                };
                if notification.session_id.to_string() != session_id {
                    continue;
                }
                // What a served call drew goes first, as on v1.
                while let Ok(event) = events_rx.try_recv() { render(renderer, sink, event); }
                if let v2::SessionUpdate::StateUpdate(state) = &notification.update {
                    background.observe(state);
                }
                let idle = match notification.update {
                    v2::SessionUpdate::StateUpdate(v2::StateUpdate::Running(_) | v2::StateUpdate::RequiresAction(_)) => {
                        // A turn the agent started on its own follows the last.
                        if keeping && !working {
                            sink.turn_replied(renderer.result_text());
                        }
                        working = true;
                        continue;
                    }
                    v2::SessionUpdate::StateUpdate(v2::StateUpdate::Idle(idle)) if working => idle,
                    // Its background work changed while the run waits on it.
                    v2::SessionUpdate::StateUpdate(v2::StateUpdate::Idle(_)) if keeping => {
                        if background.idle(tokio::time::Instant::now()).is_none() {
                            match finish(inbox, &mut steer, renderer, sink) {
                                Some(text) => {
                        next_turn(session, updates, sink, renderer, text)?;
                        (awaiting, keeping) = (true, false);
                        background.prompted();
                    },
                                None => return Ok(DriverOutcome::ended(TurnClassification::Success, renderer, session_id)),
                            }
                        }
                        continue;
                    }
                    v2::SessionUpdate::ConfigOptionUpdate(update) => {
                        let required = policy.lock().expect("ACP policy").session_mode();
                        setup::check_mode(&v1_options(&update.config_options), required.as_ref())?;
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
                if end.classification == TurnClassification::Success {
                    // A steer still unanswered starts the next turn.
                    if let Steer::InFlight { late, .. } = &mut steer {
                        *late = true;
                        sink.turn_replied(renderer.result_text());
                        continue;
                    }
                    if let Some(text) = steer.take_refused() {
                        next_turn(session, updates, sink, renderer, text)?;
                        (awaiting, keeping) = (true, false);
                        background.prompted();
                    }
                    // Its background work may still report: the agent's
                    // turns go on, and a parent message takes the inbox's arm.
                    else if steer.is_ready_or_off() && background.idle(tokio::time::Instant::now()).is_some() {
                        keeping = true;
                    } else {
                        match finish(inbox, &mut steer, renderer, sink) {
                            Some(text) => {
                        next_turn(session, updates, sink, renderer, text)?;
                        (awaiting, keeping) = (true, false);
                        background.prompted();
                    },
                            None => return Ok(DriverOutcome::ended(end.classification, renderer, session_id)),
                        }
                    }
                    continue;
                }
                // It was waiting for a turn that will not come.
                steer.drop_undelivered(renderer, sink);
                if let Some(inbox) = inbox.as_ref() { inbox.seal(); }
                return Ok(DriverOutcome::ended(end.classification, renderer, session_id));
            }
            Some(event) = events_rx.recv() => render(renderer, sink, event),
            _ = session.connection().incoming_closed() => {
                steer.drop_undelivered(renderer, sink);
                return Err(error("acp: connection closed before the turn ended"));
            }
        }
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
    updates.prompt(session, vec![text.framed().into()])?;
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
