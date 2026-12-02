//! Foreground ACP driver. All terminal writes remain in session::settle.

use super::{
    elicitation::AgentForm,
    handshake::{self, bounded, error, AgentFeatures, HANDSHAKE_STEP_BUDGET},
    permission::{choose_option, is_allowed, Asking, PermissionDecision},
    person::{Attendance, Person, PersonAnswer, PersonAsk},
    policy::AcpAgentPolicy,
    steering,
    turn::{classify_stop, TurnClassification},
    ExtensionAnswer,
};
use crate::cli_runtime::{
    agent_event::{render::EventRenderer, AgentEvent},
    parent_messages::{frame_parent_message, ParentMessageInbox},
    status_sink::StatusSink,
    stream_effect::{StatusPatch, StreamEffect},
};
use crate::{presentation::parent_message_card, run_artifacts::AttachmentEvent};
use agent_client_protocol::util::MatchDispatch;
use agent_client_protocol::{
    v1::schema::{
        CancelNotification, CreateElicitationRequest, CreateElicitationResponse, ElicitationAction,
        NewSessionRequest, NewSessionResponse, RequestPermissionOutcome, RequestPermissionRequest,
        RequestPermissionResponse, ResumeSessionRequest, ResumeSessionResponse,
        SessionNotification, SessionUpdate, ToolCallContent, ToolCallId, ToolCallStatus,
    },
    v1::{ActiveSession, SessionMessage, SessionSetup},
    Agent, Client, ConnectTo, Dispatch, Error, Handled, Protocol, Responder, UntypedMessage,
};
use futures_util::{stream::FuturesUnordered, StreamExt};
use rho_protocol::display::NotificationDelivery;
use rho_tools::cancellation::RunCancellation;
use serde_json::Value;
use std::{
    collections::HashSet,
    future::Future,
    path::Path,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::mpsc;

// Receipt: OwnedChild's 200 ms termination grace. A recorded ACP agent
// answered `session/cancel` with `stopReason: cancelled` in 4 ms (see the
// commit that removed the cursor runtime); share the existing shutdown budget
// before forcing termination, rather than leave a hung agent immortal after
// cancel.
pub(super) const CANCEL_DRAIN_BUDGET: Duration = Duration::from_millis(200);

pub(super) struct DriverOutcome {
    pub(super) classification: TurnClassification,
    pub(super) session_id: Option<String>,
    pub(super) result_text: String,
    pub(super) turns: u64,
}

impl DriverOutcome {
    fn stopped(renderer: &EventRenderer, session_id: Option<String>) -> Self {
        Self {
            classification: TurnClassification::Stopped,
            session_id,
            result_text: renderer.result_text().to_owned(),
            turns: renderer.turns(),
        }
    }
}

pub(super) fn render(renderer: &mut EventRenderer, sink: &mut StatusSink, event: AgentEvent) {
    for effect in renderer.render(event) {
        sink.apply_effect(effect);
    }
}

/// Generic over the responder's protocol marker: the connection's catch-all
/// hands over a v1 responder, a session's dispatch a raw one.
fn answer_extension<P: AcpAgentPolicy, Marker: Protocol>(
    policy: &Mutex<P>,
    request: UntypedMessage,
    responder: Responder<serde_json::Value, Marker>,
    events: &mpsc::UnboundedSender<AgentEvent>,
) -> Result<(), Error> {
    let answer = policy
        .lock()
        .expect("ACP policy")
        .answer_extension(&request.method, &request.params);
    match answer {
        Some(ExtensionAnswer {
            reply,
            events: presentation,
        }) => {
            responder.respond(reply)?;
            for event in presentation {
                let _ = events.send(event);
            }
            Ok(())
        }
        None => responder.respond_with_error(Error::method_not_found()),
    }
}

pub(super) struct DriverContext<'a> {
    pub(super) prompt: &'a str,
    pub(super) cwd: &'a Path,
    /// The agent's session to resume instead of starting one.
    pub(super) resume: Option<&'a str>,
    pub(super) cancellation: &'a RunCancellation,
    pub(super) inbox: &'a mut Option<ParentMessageInbox>,
    pub(super) renderer: &'a mut EventRenderer,
    pub(super) sink: &'a mut StatusSink,
    /// Who answers what the agent asks a person; `None` when nobody
    /// attends the run.
    pub(super) person: Option<&'a Person>,
}

pub(super) async fn run<P: AcpAgentPolicy>(
    transport: impl ConnectTo<Client> + 'static,
    policy: P,
    context: DriverContext<'_>,
) -> Result<DriverOutcome, String> {
    let DriverContext {
        prompt,
        cwd,
        resume,
        cancellation,
        inbox,
        renderer,
        sink,
        person,
    } = context;
    let attendance = match person {
        Some(_) => Attendance::Attended,
        None => Attendance::Unattended,
    };
    // Reborrow so a post-connection cancel outcome can still render.
    let (session_renderer, session_sink) = (&mut *renderer, &mut *sink);
    let policy = Arc::new(Mutex::new(policy));
    let extension_policy = Arc::clone(&policy);
    let (events_tx, mut events_rx) = mpsc::unbounded_channel();
    let extension_tx = events_tx.clone();
    let outcome = Client.v1()
        .name("rho")
        .on_receive_request(async move |request: UntypedMessage, responder, _cx| {
            // Static handlers run BEFORE ActiveSession's dynamic handler.
            // Decline all session-scoped requests so permissions and scoped
            // extensions arrive through read_update, never this catch-all.
            if request.params.get("sessionId").and_then(serde_json::Value::as_str).is_some() {
                return Ok(Handled::No { message: (request, responder), retry: false });
            }
            answer_extension(&extension_policy, request, responder, &extension_tx)?;
            Ok(Handled::Yes)
        }, agent_client_protocol::on_receive_request!())
        .connect_with(transport, async move |cx| {
            let (renderer, sink) = (session_renderer, session_sink);
            let features = tokio::select! {
                biased;
                _ = cancellation.cancelled() => return Ok(DriverOutcome::stopped(renderer, None)),
                result = handshake::initialize(&cx, &policy, attendance) => result?,
            };
            let session_meta = policy.lock().expect("ACP policy").session_meta();
            // Only startup is bounded: once the session exists, turns have
            // no deadline.
            let (session, response) = match resume {
                None => {
                    let SessionSetup { session, response, .. } = tokio::select! {
                        biased;
                        _ = cancellation.cancelled() => return Ok(DriverOutcome::stopped(renderer, None)),
                        setup = bounded(
                            "session/new",
                            cx.build_session_from(NewSessionRequest::new(cwd.to_path_buf()).meta(session_meta))
                                .block_task()
                                .start_session(),
                        ) => setup?,
                    };
                    (session, SetUpBy::New(response))
                }
                Some(_) if !features.resume => {
                    return Err(error("acp: the agent cannot resume its session: it does not advertise sessionCapabilities.resume"));
                }
                Some(id) => {
                    let SessionSetup { session, response, .. } = tokio::select! {
                        biased;
                        _ = cancellation.cancelled() => return Ok(DriverOutcome::stopped(renderer, None)),
                        setup = bounded(
                            "session/resume",
                            cx.resume_session_from(ResumeSessionRequest::new(id.to_owned(), cwd.to_path_buf()).meta(session_meta))
                                .block_task()
                                .start_session(),
                        ) => setup?,
                    };
                    (session, SetUpBy::Resume(response))
                }
            };
            tokio::select! {
                biased;
                // Before its prompt: the agent's session never got the
                // instructions, so nothing resumes it (see `turns`).
                _ = cancellation.cancelled() => return Ok(DriverOutcome::stopped(renderer, None)),
                result = async {
                    handshake::require_mode(&session, response.set_up(), &policy).await?;
                    handshake::require_config(&session, response.set_up(), &policy).await
                } => result?,
            }
            turns(session, &policy, features, DriverContext { prompt, cwd, resume, cancellation, inbox, renderer, sink, person }, &events_tx, &mut events_rx).await
        }).await;
    match outcome {
        Ok(outcome) => Ok(outcome),
        // Local cancellation is authoritative on every path, not only when a
        // stop reason arrives: an agent that closes stdio, or a failed
        // session/cancel send, still settles as Stopped. Keep the diagnostic.
        Err(source) if cancellation.is_cancelled() => {
            render(
                renderer,
                sink,
                AgentEvent::Notice(format!("acp: after cancellation: {source}")),
            );
            Ok(DriverOutcome::stopped(renderer, None))
        }
        Err(source) => Err(format!("acp: {source}")),
    }
}

/// The answer to the request that set the session up.
enum SetUpBy {
    New(NewSessionResponse),
    Resume(ResumeSessionResponse),
}

impl SetUpBy {
    fn set_up(&self) -> handshake::SetUp<'_> {
        match self {
            Self::New(response) => response.into(),
            Self::Resume(response) => response.into(),
        }
    }
}

/// How long a turn that has ended waits on a steer still in flight. Same
/// 10 s as each ACP setup request; claude-agent-acp answers a steer after one
/// queue check, without waiting on the model.
const STEER_REPLY_BUDGET: std::time::Duration = HANDSHAKE_STEP_BUDGET;

type SteerReply = Pin<Box<dyn Future<Output = Result<Value, Error>> + Send>>;

/// Steering for one session. It takes one parent message at a time from the
/// inbox while a turn runs. A message the agent does not inject waits for the
/// next turn, ahead of anything still queued, and pauses steering to keep the
/// order.
enum Steering {
    /// The agent does not steer, or the inbox closed.
    Off,
    /// Ready for the next parent message.
    Idle,
    /// A `_session/steering` request in flight, with the text it carries.
    InFlight(String, SteerReply),
    /// Declined while Rho's prompt was still running, so the agent had not
    /// queued its turn yet. Steered again on the turn's next output, or sent
    /// as the next turn if the turn ends first.
    Held(String),
    /// The steer failed; sent as the next turn.
    Declined(String),
}

impl Steering {
    fn take_in_flight(&mut self) -> Option<(String, SteerReply)> {
        match std::mem::replace(self, Self::Idle) {
            Self::InFlight(text, reply) => Some((text, reply)),
            other => {
                *self = other;
                None
            }
        }
    }

    fn take_held(&mut self) -> Option<String> {
        match std::mem::replace(self, Self::Idle) {
            Self::Held(text) => Some(text),
            other => {
                *self = other;
                None
            }
        }
    }

    fn take_declined(&mut self) -> Option<String> {
        match std::mem::replace(self, Self::Idle) {
            Self::Held(text) | Self::Declined(text) => Some(text),
            other => {
                *self = other;
                None
            }
        }
    }
}

async fn turns<P: AcpAgentPolicy>(
    mut session: ActiveSession<'_, Agent>,
    policy: &Mutex<P>,
    features: AgentFeatures,
    context: DriverContext<'_>,
    events_tx: &mpsc::UnboundedSender<AgentEvent>,
    events_rx: &mut mpsc::UnboundedReceiver<AgentEvent>,
) -> Result<DriverOutcome, Error> {
    let DriverContext {
        prompt,
        cancellation,
        inbox,
        renderer,
        sink,
        person,
        ..
    } = context;
    let session_id = session.session_id().to_string();
    sink.mark_running();
    session.send_prompt(prompt)?;
    // Recorded once the prompt is out, never before: a new session's first
    // prompt carries the agent's instructions, and a later turn resumes the
    // session this names without them.
    sink.apply_effect(StreamEffect::Status(StatusPatch {
        runtime_session_id: Some(session_id.clone()),
        ..StatusPatch::default()
    }));
    let connection = session.connection().clone();
    let mut cancelled_by_us = false;
    let mut cancel_deadline = None;
    let mut tracking = UpdateTracking::default();
    // What the agent asked the person and waits on, answered as each settles.
    let mut asks = FuturesUnordered::new();
    let mut steering = if features.steering && inbox.is_some() {
        Steering::Idle
    } else {
        Steering::Off
    };
    loop {
        tokio::select! {
            biased;
            _ = cancellation.cancelled(), if !cancelled_by_us => {
                connection.send_notification(CancelNotification::new(session.session_id().clone()))?;
                cancelled_by_us = true;
                cancel_deadline = Some(tokio::time::Instant::now() + CANCEL_DRAIN_BUDGET);
                if let Some(inbox) = inbox.as_ref() { inbox.seal(); }
            }
            _ = async { match cancel_deadline { Some(deadline) => tokio::time::sleep_until(deadline).await, None => std::future::pending().await } } => {
                render(renderer, sink, AgentEvent::Notice("acp: session/cancel response exceeded shutdown grace budget 200 ms; terminating agent".into()));
                return Ok(DriverOutcome::stopped(renderer, Some(session_id)));
            }
            reply = async { match &mut steering { Steering::InFlight(_, reply) => reply.as_mut().await, _ => std::future::pending().await } }, if matches!(steering, Steering::InFlight(..)) => {
                if let Some((text, _)) = steering.take_in_flight() {
                    steering = settle_steer(text, reply, renderer, sink);
                    if matches!(steering, Steering::Held(_)) {
                        // Retry only after output that follows the decline.
                        tracking.turn_live = false;
                    }
                }
            }
            text = async { inbox.as_mut().expect("steering needs an inbox").recv().await }, if matches!(steering, Steering::Idle) && tracking.turn_live && !cancelled_by_us => match text {
                Some(text) => {
                    let request = steering::request(session.session_id(), &frame_parent_message(&text))?;
                    steering = Steering::InFlight(text, Box::pin(connection.send_request(request).block_task()));
                }
                None => steering = Steering::Off,
            },
            message = session.read_update() => match message? {
                SessionMessage::Message(dispatch) => {
                    let asking = Asker { person, cancellation, cancelled_by_us };
                    asks.extend(dispatch_update(dispatch.into_raw(), policy, renderer, sink, &mut tracking, asking, events_tx).await?);
                    if tracking.turn_live && !cancelled_by_us {
                        if let Some(text) = steering.take_held() {
                            let request = steering::request(session.session_id(), &frame_parent_message(&text))?;
                            steering = Steering::InFlight(text, Box::pin(connection.send_request(request).block_task()));
                        }
                    }
                }
                SessionMessage::PromptResponse(response) => {
                    let stop = response?.stop_reason;
                    let classification = classify_stop(&stop, cancelled_by_us);
                    // A steer racing the end of a successful turn is settled
                    // first, so a declined message still becomes the next
                    // turn. Any other ending sends no next turn, so it does not
                    // wait. A cancel during the wait stops the run instead.
                    let mut cancelled_while_settling = false;
                    if let Some((text, reply)) = steering.take_in_flight() {
                        if classification == TurnClassification::Success {
                            tokio::select! {
                                biased;
                                _ = cancellation.cancelled() => cancelled_while_settling = true,
                                reply = tokio::time::timeout(STEER_REPLY_BUDGET, reply) => {
                                    let reply = reply.unwrap_or_else(|_| Err(error(format!("{} reply exceeded budget {} s", steering::METHOD, STEER_REPLY_BUDGET.as_secs()))));
                                    steering = settle_steer(text, reply, renderer, sink);
                                }
                            }
                        }
                    }
                    while let Ok(event) = events_rx.try_recv() { render(renderer, sink, event); }
                    render(renderer, sink, AgentEvent::TurnEnded(stop));
                    if cancelled_while_settling {
                        if let Some(inbox) = inbox.as_ref() { inbox.seal(); }
                        return Ok(DriverOutcome::stopped(renderer, Some(session_id)));
                    }
                    // classify_stop already reports Stopped once we cancelled.
                    if classification == TurnClassification::Success {
                        // Atomic with sends: a racing message either becomes
                        // the next turn (port stays open) or is rejected.
                        if let Some(text) = steering.take_declined().or_else(|| inbox.as_mut().and_then(ParentMessageInbox::take_next_or_close)) {
                            session.send_prompt(frame_parent_message(&text))?;
                            tracking.turn_live = false;
                            sink.apply_effect(StreamEffect::Attachment(AttachmentEvent::Message(Box::new(parent_message_card(text, NotificationDelivery::Queued, "sent as the next agent turn".into())))));
                            continue;
                        }
                    } else if steering.take_declined().is_some() {
                        // It was waiting for a next turn that will not come.
                        render(renderer, sink, AgentEvent::Notice("acp: a parent message was not delivered: the run ended before its next turn".into()));
                    }
                    if let Some(inbox) = inbox.as_ref() { inbox.seal(); }
                    return Ok(DriverOutcome { classification, session_id: Some(session_id), result_text: renderer.result_text().to_owned(), turns: renderer.turns() });
                }
                _ => return Err(error("acp: unhandled session message")),
            },
            Some(settled) = asks.next() => settle_ask(settled, policy, &mut tracking)?,
            Some(event) = events_rx.recv() => render(renderer, sink, event),
            _ = connection.incoming_closed() => return Err(error("acp: connection closed before session/prompt response")),
        }
    }
}

/// Journal an injected message, or keep it for the next turn.
fn settle_steer(
    text: String,
    reply: Result<Value, Error>,
    renderer: &mut EventRenderer,
    sink: &mut StatusSink,
) -> Steering {
    match reply.as_ref().map(steering::delivery) {
        Ok(steering::Delivery::Injected) => {
            sink.apply_effect(StreamEffect::Attachment(AttachmentEvent::Message(
                Box::new(parent_message_card(
                    text,
                    NotificationDelivery::Received,
                    "steered into the running turn".into(),
                )),
            )));
            Steering::Idle
        }
        Ok(steering::Delivery::NextTurn) => Steering::Held(text),
        Err(source) => {
            render(
                renderer,
                sink,
                AgentEvent::Notice(format!(
                    "acp: {}: {source}; sending the message as the next turn",
                    steering::METHOD
                )),
            );
            Steering::Declined(text)
        }
    }
}

/// What the driver keeps from one session's updates.
#[derive(Default)]
struct UpdateTracking {
    /// Ids only, for the session lifetime: duplicate completed snapshots must
    /// not turn a previously rejected tool back into a successful card.
    rejected: HashSet<ToolCallId>,
    /// The current prompt's turn has produced output since it was sent, or
    /// since the last too-early steer. An agent queues a turn only after its
    /// own setup, which can itself send updates (claude-agent-acp publishes an
    /// open task plan first), and declines a steer that arrives before with
    /// `promptRequired`; [`Steering::Held`] retries it.
    turn_live: bool,
}

/// Output only a running turn produces. Session-level updates (commands,
/// modes, config, session info) can arrive before the agent has queued it.
fn is_turn_content(update: &SessionUpdate) -> bool {
    match update {
        SessionUpdate::UserMessageChunk(_)
        | SessionUpdate::AgentMessageChunk(_)
        | SessionUpdate::AgentThoughtChunk(_)
        | SessionUpdate::ToolCall(_)
        | SessionUpdate::ToolCallUpdate(_)
        | SessionUpdate::Plan(_)
        | SessionUpdate::UsageUpdate(_) => true,
        SessionUpdate::AvailableCommandsUpdate(_)
        | SessionUpdate::CurrentModeUpdate(_)
        | SessionUpdate::ConfigOptionUpdate(_)
        | SessionUpdate::SessionInfoUpdate(_) => false,
        _ => false,
    }
}

/// Who a session's asks go to while one update is dispatched.
#[derive(Clone, Copy)]
struct Asker<'a> {
    person: Option<&'a Person>,
    cancellation: &'a RunCancellation,
    /// The turn is being cancelled: every ask is answered `cancelled`.
    cancelled_by_us: bool,
}

/// An ask put to the person, settled once they answer, the run stops, or
/// the ask is withdrawn.
type PendingAsk<'a> = Pin<Box<dyn Future<Output = SettledAsk> + Send + 'a>>;

/// An ask the person settled, with the request it answers.
struct SettledAsk {
    reply: AskReply,
    /// `None` when nobody answers any more.
    answer: Option<PersonAnswer>,
}

enum AskReply {
    Permission {
        responder: Responder<RequestPermissionResponse>,
        request: Box<RequestPermissionRequest>,
        asking: Asking,
    },
    Form {
        responder: Responder<CreateElicitationResponse>,
        form: AgentForm,
    },
}

impl<'a> Asker<'a> {
    /// `ask` put to `person`, settled as `reply` once they answer.
    fn put(self, person: &Person, ask: PersonAsk, reply: AskReply) -> PendingAsk<'a> {
        let answer = person.ask(ask);
        let cancellation = self.cancellation;
        Box::pin(async move {
            let answer = tokio::select! {
                biased;
                // A stopped run takes no answer; the agent hears `cancelled`.
                _ = cancellation.cancelled() => None,
                answer = answer => answer,
            };
            SettledAsk { reply, answer }
        })
    }
}

/// Answers the agent's request the person settled. A plan they approved
/// first moves the policy to the mode the agent leaves plan mode for, so
/// the agent's switch to it keeps the run.
fn settle_ask<P: AcpAgentPolicy>(
    settled: SettledAsk,
    policy: &Mutex<P>,
    tracking: &mut UpdateTracking,
) -> Result<(), Error> {
    let SettledAsk { reply, answer } = settled;
    match reply {
        AskReply::Permission {
            responder,
            request,
            asking,
        } => {
            let outcome = match answer {
                Some(PersonAnswer::Allow) => {
                    let approved = match asking {
                        Asking::Tool => true,
                        Asking::PlanExit => policy.lock().expect("ACP policy").leave_plan(),
                    };
                    let decision = match approved {
                        true => PermissionDecision::AllowOnce,
                        false => PermissionDecision::Reject,
                    };
                    choose_option(decision, &request.options)
                }
                Some(PersonAnswer::Deny | PersonAnswer::Form(_)) => {
                    choose_option(PermissionDecision::Reject, &request.options)
                }
                None => RequestPermissionOutcome::Cancelled,
            };
            if !is_allowed(&outcome, &request.options) {
                tracking
                    .rejected
                    .insert(request.tool_call.tool_call_id.clone());
            }
            responder.respond(RequestPermissionResponse::new(outcome))
        }
        AskReply::Form { responder, form } => responder.respond(form.response(answer)),
    }
}

/// What the person is asked for `request`, as `asking` says.
fn person_ask(request: &RequestPermissionRequest, asking: Asking) -> PersonAsk {
    let call = &request.tool_call;
    let tool_call = call.tool_call_id.to_string();
    match asking {
        Asking::Tool => PersonAsk::Tool {
            tool_call,
            title: call
                .fields
                .title
                .clone()
                .unwrap_or_else(|| "a tool call".to_owned()),
        },
        Asking::PlanExit => PersonAsk::PlanExit {
            tool_call,
            plan: call
                .fields
                .raw_input
                .as_ref()
                .and_then(|input| input.get("plan"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        },
    }
}

/// Handles one session message, and returns what it asked the person,
/// which the turn waits on alongside its updates.
async fn dispatch_update<'a, P: AcpAgentPolicy>(
    dispatch: Dispatch,
    policy: &Mutex<P>,
    renderer: &mut EventRenderer,
    sink: &mut StatusSink,
    tracking: &mut UpdateTracking,
    asker: Asker<'a>,
    events: &mpsc::UnboundedSender<AgentEvent>,
) -> Result<Option<PendingAsk<'a>>, Error> {
    let cancelled_by_us = asker.cancelled_by_us;
    // At most one request per message; the closures below share it.
    let pending = Mutex::new(None);
    MatchDispatch::new(dispatch)
        .if_notification(async |notification: SessionNotification| {
            let (mut update, required_mode, status) = {
                let policy = policy.lock().expect("ACP policy");
                let status = policy.status_effects(&notification.update);
                (notification.update, policy.session_mode(), status)
            };
            for effect in status {
                sink.apply_effect(effect);
            }
            handshake::check_mode_update(&update, required_mode.as_ref())?;
            tracking.turn_live |= is_turn_content(&update);
            if let SessionUpdate::ToolCallUpdate(call) = &mut update {
                if call.fields.status == Some(ToolCallStatus::Completed)
                    && tracking.rejected.contains(&call.tool_call_id)
                {
                    call.fields.status = Some(ToolCallStatus::Failed);
                    call.fields.content = Some(vec![ToolCallContent::from(
                        "rejected by Rho permission policy",
                    )]);
                }
            }
            render(renderer, sink, AgentEvent::from(update));
            Ok(())
        })
        .await
        .if_request(async |request: RequestPermissionRequest, responder| {
            let decision = policy
                .lock()
                .expect("ACP policy")
                .decide_permission(&request);
            let outcome = match (decision, asker.person) {
                _ if cancelled_by_us => RequestPermissionOutcome::Cancelled,
                (PermissionDecision::AskPerson(asking), Some(person)) => {
                    let ask = person_ask(&request, asking);
                    let reply = AskReply::Permission {
                        responder,
                        request: Box::new(request),
                        asking,
                    };
                    *pending.lock().expect("pending ask") = Some(asker.put(person, ask, reply));
                    return Ok(());
                }
                // Nobody attends to ask: it fails closed.
                (
                    PermissionDecision::AskPerson(_)
                    | PermissionDecision::AllowOnce
                    | PermissionDecision::Reject,
                    _,
                ) => choose_option(decision, &request.options),
            };
            if !is_allowed(&outcome, &request.options) {
                tracking
                    .rejected
                    .insert(request.tool_call.tool_call_id.clone());
            }
            responder.respond(RequestPermissionResponse::new(outcome))
        })
        .await
        .if_request(async |request: CreateElicitationRequest, responder| {
            // Only a run a person attends advertised forms.
            let Some(person) = asker.person.filter(|_| !cancelled_by_us) else {
                return responder
                    .respond(CreateElicitationResponse::new(ElicitationAction::Cancel));
            };
            match AgentForm::of(&request) {
                Ok((form, ask)) => {
                    let reply = AskReply::Form { responder, form };
                    *pending.lock().expect("pending ask") = Some(asker.put(person, ask, reply));
                    Ok(())
                }
                Err(declined) => responder.respond(declined),
            }
        })
        .await
        .if_request(async |request: UntypedMessage, responder| {
            answer_extension(policy, request, responder, events)
        })
        .await
        .otherwise_ignore()?;
    Ok(pending.into_inner().expect("pending ask"))
}
