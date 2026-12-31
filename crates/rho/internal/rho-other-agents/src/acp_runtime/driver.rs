//! Foreground ACP driver. All terminal writes remain in session::settle.

use super::{
    agent_tools::{self, AgentTools, Served},
    asks::{self, Asker, PendingAsk, Reply},
    connection,
    deciders::Deciders,
    handshake::{self, error, AgentFeatures, HANDSHAKE_STEP_BUDGET},
    latest_options::LatestOptions,
    person::{Attendance, Person},
    policy::{AcpAgentPolicy, NestedAgents},
    reopen::{self, Replay},
    seen_options, steering,
    turn::{classify_stop, TurnClassification},
    ExtensionAnswer,
};
use crate::cli_runtime::{
    after_compaction::AfterCompaction,
    agent_event::{render::EventRenderer, AgentEvent},
    parent_messages::{Delivered, ParentMessage, ParentMessageInbox},
    status_sink::StatusSink,
    BackgroundWork, CliPrompt, PromptBlock,
};
use crate::runtime_options::RuntimeOptions;
use agent_client_protocol::util::MatchDispatch;
use agent_client_protocol::{
    v1::schema::{
        CancelNotification, CreateElicitationRequest, NewSessionRequest, PromptResponse,
        RequestPermissionRequest, SessionNotification, SessionUpdate, StopReason, ToolCallId,
    },
    v1::{self, ActiveSession, SessionMessage, SessionSetup},
    Agent, Client, ConnectTo, Dispatch, Error, Handled, Protocol, Responder, UntypedMessage,
};
use futures_util::{stream::FuturesUnordered, FutureExt, StreamExt};
use rho_tools::cancellation::RunCancellation;
use serde_json::Value;
use std::{
    collections::HashSet,
    future::Future,
    path::{Path, PathBuf},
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
    /// The run ended as its last turn did, with that turn's reply.
    pub(super) fn ended(
        classification: TurnClassification,
        renderer: &EventRenderer,
        session_id: String,
    ) -> Self {
        Self {
            classification,
            session_id: Some(session_id),
            result_text: renderer.result_text().to_owned(),
            turns: renderer.turns(),
        }
    }

    /// A run of a child the agent started on its own, ended as
    /// `classification`: it names no session, since the child's
    /// conversation is the agent's, which nobody resumes.
    pub(super) fn of_child(classification: TurnClassification, renderer: &EventRenderer) -> Self {
        Self {
            classification,
            session_id: None,
            result_text: renderer.result_text().to_owned(),
            turns: renderer.turns(),
        }
    }

    pub(super) fn stopped(renderer: &EventRenderer, session_id: Option<String>) -> Self {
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
/// hands over a v1 or v2 responder, a v1 session's dispatch a raw one.
pub(super) fn answer_extension<P: AcpAgentPolicy, Marker: Protocol>(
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
    pub(super) prompt: &'a CliPrompt,
    pub(super) cwd: &'a Path,
    /// The agent's session to reopen instead of starting one.
    pub(super) resume: Option<&'a str>,
    /// The directories beside `cwd` the session opens with
    /// ([`crate::cli_runtime::CliSessionOverrides::added_dirs`]).
    pub(super) added_dirs: &'a [PathBuf],
    pub(super) cancellation: &'a RunCancellation,
    pub(super) inbox: &'a mut Option<ParentMessageInbox>,
    pub(super) renderer: &'a mut EventRenderer,
    pub(super) sink: &'a mut StatusSink,
    /// Who answers what the agent asks a person; `None` when nobody
    /// attends the run.
    pub(super) person: Option<&'a Person>,
    /// Messages the first prompt carries, each a content block ahead of
    /// `prompt`, delivered once it is sent: the reminder owed after a
    /// compaction, and background results
    /// ([`crate::cli_runtime::CliSessionOverrides::prompt_results`]).
    /// Taken by the prompt that carries them, so an agent process that
    /// never prompted leaves them for the next.
    pub(super) prompt_results: &'a mut Vec<ParentMessage>,
    /// What the run tells the agent after it compacted its conversation,
    /// which only a v2 agent reports: a v1 run carries what an earlier run
    /// left owed.
    pub(super) after_compaction: Option<&'a mut AfterCompaction>,
    /// What the run does with work the agent leaves running (v2 only).
    pub(super) background_work: BackgroundWork,
    /// Who records the children the agent starts on its own (v2 only).
    pub(super) runtime_children: Option<Arc<dyn super::runtime_children::RuntimeChildren>>,
    /// Where to tell what the agent's `initialize` said; `None` for an
    /// agent that is no executable, as a test's channel.
    pub(super) adapter: Option<super::adapters::Adapter<'a>>,
    /// The options the run sets on the agent's session after the policy's
    /// ([`crate::cli_runtime::CliSessionOverrides::runtime_options`]).
    pub(super) runtime_options: &'a RuntimeOptions,
}

/// Runs one agent process's session to its end. `tools`, when set, are
/// served to the agent over the connection or a stdio bridge
/// ([`agent_tools`]).
pub(super) async fn run<P: AcpAgentPolicy>(
    transport: impl ConnectTo<Client> + 'static,
    policy: Arc<Mutex<P>>,
    context: DriverContext<'_>,
    tools: Option<Arc<dyn AgentTools>>,
) -> Result<DriverOutcome, String> {
    let DriverContext {
        prompt,
        cwd,
        resume,
        added_dirs,
        cancellation,
        inbox,
        renderer,
        sink,
        person,
        prompt_results,
        after_compaction,
        background_work,
        // A v1 agent reports no children of its own.
        runtime_children: _,
        adapter,
        runtime_options,
    } = context;
    let attendance = Attendance::for_forms(person);
    let (events_tx, mut events_rx) = mpsc::unbounded_channel();
    // The guard ends the server's calls however the run ends. Its calls
    // draw their cards through the run's events.
    let (served, _ends_calls) = tools
        .map(|tools| Served::new(tools, events_tx.clone()))
        .unzip();
    let mcp = served.clone();
    // Reborrow so a post-connection cancel outcome can still render.
    let (session_renderer, session_sink) = (&mut *renderer, &mut *sink);
    let extension_policy = Arc::clone(&policy);
    let extension_tx = events_tx.clone();
    let replay = Replay::default();
    let replayed = replay.clone();
    let latest = LatestOptions::new(resume);
    let is_new = resume.is_none();
    let (heard, heard_policy) = (latest.clone(), Arc::clone(&policy));
    let outcome = Client.v1()
        .name("rho")
        .on_receive_dispatch(async move |message: v1::Dispatch, _cx| {
            let told_options = heard.hear(&message);
            if let v1::Dispatch::Notification(told) = &message {
                let mut policy = heard_policy.lock().expect("ACP policy");
                policy.hear(told.method(), told.params());
            }
            if told_options && is_new {
                heard.with_current(|options| heard_policy.lock().expect("ACP policy").new_session_told(options));
            }
            if replayed.drops(&message) {
                return Ok(Handled::Yes);
            }
            Ok(Handled::No { message, retry: false })
        }, agent_client_protocol::on_receive_dispatch!())
        .on_receive_request(async move |request: UntypedMessage, responder, cx| {
            if request.method == agent_tools::MCP_MESSAGE {
                agent_tools::answer(mcp.as_ref(), request, responder, &cx.into_raw())?;
                return Ok(Handled::Yes);
            }
            // Static handlers run BEFORE ActiveSession's dynamic handler.
            // Decline session-scoped requests so permissions and forms arrive
            // through read_update, never this catch-all. An extension's
            // (`_…`) is answered here: an agent can wait on one while its
            // session sets up, when nothing reads the updates yet.
            let scoped = request.params.get("sessionId").and_then(Value::as_str).is_some();
            if scoped && !request.method.starts_with('_') {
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
                result = handshake::initialize(&cx, &policy, attendance, adapter) => result?,
            };
            if prompt.has_images() && !features.image {
                return Err(error(
                    "acp: the agent does not take image prompts: it does not advertise promptCapabilities.image",
                ));
            }
            let added_dirs = connection::added_dirs(added_dirs, features.added_dirs, "sessionCapabilities.additionalDirectories", &policy)?;
            let served = connection::serve(served.as_deref(), features.mcp_over_acp, "mcpCapabilities.acp", renderer, sink);
            let mcp_servers: Vec<_> = served.iter().map(|served| served.declaration()).collect();
            // Only startup is bounded: once the session exists, turns have
            // no deadline.
            let (session, set_up) = match resume {
                None => {
                    // A v1 agent reports no children it starts.
                    let meta = policy.lock().expect("ACP policy").session_meta(NestedAgents::Off);
                    let request = NewSessionRequest::new(cwd).meta(meta).additional_directories(added_dirs).mcp_servers(mcp_servers);
                    let SessionSetup { session, response, .. } = tokio::select! {
                        biased;
                        _ = cancellation.cancelled() => return Ok(DriverOutcome::stopped(renderer, None)),
                        setup = handshake::new_session(&cx, request, &policy, &features) => setup?,
                    };
                    (session, response.into())
                }
                Some(id) => {
                    let Some(how) = features.reopen else {
                        sink.conversation_not_restored();
                        return Err(error("acp: the agent cannot reopen its session: it advertises neither sessionCapabilities.resume (session/resume) nor loadSession (session/load)"));
                    };
                    let may_reopen = policy.lock().expect("ACP policy").may_reopen(id);
                    if let Err(why) = may_reopen {
                        sink.conversation_not_restored();
                        return Err(handshake::refusal(why));
                    }
                    let reopened = tokio::select! {
                        biased;
                        _ = cancellation.cancelled() => return Ok(DriverOutcome::stopped(renderer, None)),
                        reopened = reopen::reopen(&cx, how, id, (cwd, added_dirs), mcp_servers, &policy, &replay) => reopened?,
                    };
                    reopened.map_err(|refused| connection::reopen_refused(&policy, sink, how.method(), refused))?
                }
            };
            if let Some(served) = served {
                served.set_up(session.session_id().clone());
            }
            let left_out = tokio::select! {
                biased;
                // Before its prompt: nothing resumes a session that never
                // took one (see `turns`).
                _ = cancellation.cancelled() => return Ok(DriverOutcome::stopped(renderer, None)),
                result = async {
                    handshake::require_mode(&session, &set_up, &policy).await?;
                    handshake::require_config(&session, &latest, &policy, runtime_options).await
                } => result?,
            };
            if let Some(model) = latest.with_current(seen_options::current_model) {
                sink.runs_on(&model);
            }
            for option in left_out {
                let agent = policy.lock().expect("ACP policy").label().program;
                render(renderer, sink, AgentEvent::Notice(format!("{agent}: running without `{option}`, which its model does not take")));
            }
            let fenced = Fenced { policy: &policy, latest: &latest };
            turns(session, fenced, features, served, DriverContext { prompt, cwd, resume, /* sent already */ added_dirs: &[], cancellation, inbox, renderer, sink, person, prompt_results, after_compaction, background_work, runtime_children: None, /* initialized already */ adapter: None, runtime_options }, &events_tx, &mut events_rx).await
        }).await;
    connection::ended(outcome, cancellation, renderer, sink, |stopped| stopped)
}

/// How long a turn that has ended waits on a steer still in flight. Same
/// 10 s as each ACP setup request; claude-agent-acp answers a steer after one
/// queue check, without waiting on the model.
const STEER_REPLY_BUDGET: std::time::Duration = HANDSHAKE_STEP_BUDGET;

/// The run's policy, with the agent's select options it checks its fence
/// against.
struct Fenced<'a, P> {
    policy: &'a Mutex<P>,
    latest: &'a LatestOptions,
}

impl<P: AcpAgentPolicy> Fenced<'_, P> {
    /// Fails unless the agent runs `session` as the policy fences it.
    fn check(&self, session: &str) -> Result<(), Error> {
        self.latest
            .with_current(|options| {
                let policy = self.policy.lock().expect("ACP policy");
                policy.check_fence(session, options)
            })
            .map_err(handshake::refusal)
    }
}

type SteerReply = Pin<Box<dyn Future<Output = Result<Value, Error>> + Send>>;

/// Steers `session`'s running turn with `message`. The answer to a steer
/// that is a prompt may end the turn, so it resolves a poll after it
/// arrived: a loop that polls the session's updates first has then read all
/// that the agent sent before it.
fn send_steer(
    dialect: steering::Dialect,
    session: &ActiveSession<'_, Agent>,
    message: ParentMessage,
) -> Result<Steering, Error> {
    let request = dialect.request(session.session_id(), &message)?;
    let answer = session.connection().send_request(request).block_task();
    let reply = async move {
        let answer = answer.await;
        if dialect == steering::Dialect::Prompt {
            tokio::task::yield_now().await;
        }
        answer
    };
    Ok(Steering::InFlight(message, Box::pin(reply)))
}

/// A steer that joined the turn as the prompt whose answer ends it
/// ([`steering::Dialect::Prompt`]).
struct Joined {
    /// What it said, to send again should the agent refuse it before it did
    /// any work after taking it.
    content: Vec<PromptBlock>,
    reply: SteerReply,
}

/// The answer in `reply`, if there is one to wait for.
async fn answer_of(reply: Option<&mut SteerReply>) -> Result<Value, Error> {
    match reply {
        Some(reply) => reply.await,
        None => std::future::pending().await,
    }
}

/// Steering for one session. It takes one parent message at a time from the
/// inbox while a turn runs. A message the agent does not inject waits for the
/// next turn, ahead of anything still queued, and pauses steering to keep the
/// order.
enum Steering {
    /// The agent does not steer, or the inbox closed.
    Off,
    /// Ready for the next parent message.
    Idle,
    /// The steer request in flight, with the message it carries.
    InFlight(ParentMessage, SteerReply),
    /// In the agent's queue under this id, until it says what became of it.
    /// `None` when the agent never answered the steer, so it may be there.
    Queued(ParentMessage, Option<String>),
    /// Declined while Rho's prompt was still running, so the agent had not
    /// queued its turn yet. Steered again on the turn's next output, or sent
    /// as the next turn if the turn ends first.
    Held(ParentMessage),
    /// The steer failed; sent as the next turn.
    Declined(ParentMessage),
}

impl Steering {
    fn reply(&mut self) -> Option<&mut SteerReply> {
        match self {
            Self::InFlight(_, reply) => Some(reply),
            _ => None,
        }
    }

    fn take_in_flight(&mut self) -> Option<(ParentMessage, SteerReply)> {
        match std::mem::replace(self, Self::Idle) {
            Self::InFlight(text, reply) => Some((text, reply)),
            other => {
                *self = other;
                None
            }
        }
    }

    fn take_held(&mut self) -> Option<ParentMessage> {
        match std::mem::replace(self, Self::Idle) {
            Self::Held(text) => Some(text),
            other => {
                *self = other;
                None
            }
        }
    }

    /// Settles a queued message whose fate the agent told.
    fn settle_queued<P: AcpAgentPolicy>(&mut self, policy: &Mutex<P>, sink: &mut StatusSink) {
        let Self::Queued(_, Some(id)) = &*self else {
            return;
        };
        let Some(fate) = policy.lock().expect("ACP policy").steer_fate(id) else {
            return;
        };
        if let Self::Queued(text, _) = std::mem::replace(self, Self::Idle) {
            match fate {
                steering::Fate::Injected => connection::delivered(sink, text, Delivered::Steered),
                steering::Fate::Dropped => *self = Self::Declined(text),
            }
        }
    }

    /// Settles a message still in the agent's hands when its turn ended well:
    /// in the turn, or left for [`Self::take_declined`]. `true` when the run
    /// was cancelled meanwhile.
    async fn settle_ended<P: AcpAgentPolicy>(
        &mut self,
        dialect: steering::Dialect,
        session: &ActiveSession<'_, Agent>,
        policy: &Mutex<P>,
        cancellation: &RunCancellation,
        renderer: &mut EventRenderer,
        sink: &mut StatusSink,
    ) -> Result<bool, Error> {
        let budget = STEER_REPLY_BUDGET.as_secs();
        if let Some((text, reply)) = self.take_in_flight() {
            let reply = tokio::select! {
                biased;
                _ = cancellation.cancelled() => return Ok(true),
                reply = tokio::time::timeout(STEER_REPLY_BUDGET, reply) => reply,
            };
            *self = match (reply, dialect) {
                (Ok(reply), _) => settle_steer(dialect, text, reply, renderer, sink),
                // Taken back below.
                (Err(_), steering::Dialect::Queued) => Self::Queued(text, /*id*/ None),
                (Err(_), steering::Dialect::Answered | steering::Dialect::Prompt) => {
                    let late = error(format!(
                        "{} reply exceeded budget {budget} s",
                        dialect.method()
                    ));
                    settle_steer(dialect, text, Err(late), renderer, sink)
                }
            };
        }
        // The agent tells every fate before it ends the turn, so one still
        // queued then is taken back, to go out as the next turn once and not
        // in it a second time.
        self.settle_queued(policy, sink);
        if !matches!(self, Self::Queued(..)) {
            return Ok(false);
        }
        let clear = session
            .connection()
            .send_request(steering::clear(session.session_id())?)
            .block_task();
        let cleared = tokio::select! {
            biased;
            _ = cancellation.cancelled() => return Ok(true),
            cleared = tokio::time::timeout(STEER_REPLY_BUDGET, clear) => cleared,
        };
        let failed = match cleared {
            Ok(Ok(_)) => None,
            Ok(Err(source)) => Some(source.to_string()),
            Err(_) => Some(format!("no reply within budget {budget} s")),
        };
        if let Some(why) = failed {
            let notice = format!(
                "acp: {}: {why}; the agent may read the queued message twice",
                steering::CLEAR
            );
            render(renderer, sink, AgentEvent::Notice(notice));
        }
        self.settle_queued(policy, sink);
        Ok(false)
    }

    /// The message to send as the next turn, or that no turn will carry
    /// when the run ends here.
    fn take_declined(&mut self) -> Option<ParentMessage> {
        match std::mem::replace(self, Self::Idle) {
            Self::Held(text) | Self::Declined(text) | Self::Queued(text, _) => Some(text),
            other => {
                *self = other;
                None
            }
        }
    }
}

async fn turns<P: AcpAgentPolicy>(
    mut session: ActiveSession<'_, Agent>,
    fenced: Fenced<'_, P>,
    features: AgentFeatures,
    served: Option<&Served>,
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
        prompt_results,
        after_compaction,
        ..
    } = context;
    let policy = fenced.policy;
    let mut after_compaction = after_compaction;
    let session_id = session.session_id().to_string();
    fenced.check(&session_id)?;
    // Those named since the session's setup was answered come again as the
    // turn reads its updates.
    if let Some(commands) = fenced.latest.commands() {
        render(
            renderer,
            sink,
            SessionUpdate::AvailableCommandsUpdate(commands).into(),
        );
    }
    sink.mark_running();
    let prompt_results = std::mem::take(prompt_results);
    session.send_prompt_blocks(connection::v1_blocks(connection::first_prompt(
        prompt,
        &prompt_results,
    )))?;
    connection::prompt_sent(sink, prompt_results, &session_id);
    let connection = session.connection().clone();
    // A prompt of the run's is unanswered: its turn goes on. Between turns
    // the run ends as soon as its host owes no message
    // ([`ParentMessageInbox::settled`]).
    let mut awaiting = true;
    let mut cancelled_by_us = false;
    let mut cancel_deadline = None;
    let mut tracking = UpdateTracking::default();
    // What the agent asked the person and waits on, answered as each settles.
    let mut asks = FuturesUnordered::new();
    let dialect = features.steering.unwrap_or(steering::Dialect::Answered);
    let mut steering = if features.steering.is_some() && inbox.is_some() {
        Steering::Idle
    } else {
        Steering::Off
    };
    // `None` while the answer to the turn's own prompt ends it.
    let mut joined: Option<Joined> = None;
    loop {
        let takes_message = match awaiting {
            true => matches!(steering, Steering::Idle) && tracking.turn_live && !cancelled_by_us,
            false => inbox.is_some(),
        };
        let host_settled = inbox.as_ref().map(ParentMessageInbox::settled);
        // The answer to a steer that is a prompt is read after the turn's.
        let (steer_reply, steer_prompt) = match dialect {
            steering::Dialect::Answered | steering::Dialect::Queued => (steering.reply(), None),
            steering::Dialect::Prompt => (None, steering.reply()),
        };
        let response: Result<PromptResponse, Error> = tokio::select! {
            biased;
            _ = cancellation.cancelled(), if !awaiting => {
                if let Some(inbox) = inbox.as_ref() { inbox.seal(); }
                return Ok(DriverOutcome::stopped(renderer, Some(session_id)));
            }
            _ = cancellation.cancelled(), if !cancelled_by_us => {
                connection.send_notification(CancelNotification::new(session.session_id().clone()))?;
                cancelled_by_us = true;
                cancel_deadline = Some(tokio::time::Instant::now() + CANCEL_DRAIN_BUDGET);
                if let Some(inbox) = inbox.as_ref() { inbox.seal(); }
                continue;
            }
            _ = async { match cancel_deadline { Some(deadline) => tokio::time::sleep_until(deadline).await, None => std::future::pending().await } } => {
                render(renderer, sink, AgentEvent::Notice("acp: session/cancel response exceeded shutdown grace budget 200 ms; terminating agent".into()));
                return Ok(DriverOutcome::stopped(renderer, Some(session_id)));
            }
            reply = answer_of(steer_reply) => {
                if let Some((text, _)) = steering.take_in_flight() {
                    steering = settle_steer(dialect, text, reply, renderer, sink);
                    steering.settle_queued(policy, sink);
                    if matches!(steering, Steering::Held(_)) {
                        // Retry only after output that follows the decline.
                        tracking.turn_live = false;
                    }
                }
                continue;
            }
            // Nothing keeps the run any more.
            () = async { if let Some(settled) = host_settled { settled.await; } }, if !awaiting => {
                // Atomic with sends: a racing message either becomes the next
                // turn (port stays open) or is rejected.
                match inbox.as_mut().and_then(ParentMessageInbox::take_next_or_close) {
                    Some(text) => {
                        next_turn(&mut session, &mut tracking, sink, renderer, text)?;
                        awaiting = true;
                        continue;
                    }
                    None => return Ok(DriverOutcome::ended(TurnClassification::Success, renderer, session_id)),
                }
            }
            _ = connection.incoming_closed(), if !awaiting => {
                // What the run kept the agent for is lost, not its answer.
                render(renderer, sink, AgentEvent::Notice("acp: the agent closed the connection while the run waited on its background work".into()));
                if let Some(inbox) = inbox.as_ref() { inbox.seal(); }
                return Ok(DriverOutcome::ended(TurnClassification::Success, renderer, session_id));
            }
            message = session.read_update() => match message? {
                SessionMessage::Message(dispatch) => {
                    // What a served call drew before the agent heard its
                    // result goes first, so the agent's end of the call
                    // finds the call's card drawn. A call draws before it
                    // answers, and the agent ends the call only after the
                    // answer, so its cards are queued by the time this
                    // message is read.
                    while let Ok(event) = events_rx.try_recv() { render(renderer, sink, event); }
                    fenced.check(&session_id)?;
                    let asking = Asker { person, cancellation, cancelled_by_us };
                    asks.extend(dispatch_update(dispatch.into_raw(), &Deciders::new(policy, served), renderer, sink, &mut tracking, asking, events_tx).await?);
                    steering.settle_queued(policy, sink);
                    if tracking.turn_live && !cancelled_by_us {
                        if let Some(text) = steering.take_held() {
                            steering = send_steer(dialect, &session, text)?;
                        }
                    }
                    continue;
                }
                SessionMessage::PromptResponse(response) => response,
                _ => return Err(error("acp: unhandled session message")),
            },
            // After the updates, so a turn whose end is already in takes none.
            text = async { inbox.as_mut().expect("steering needs an inbox").recv().await }, if takes_message => {
                steering = match text {
                    Some(text) if !awaiting => {
                        next_turn(&mut session, &mut tracking, sink, renderer, text)?;
                        awaiting = true;
                        continue;
                    }
                    None if !awaiting => return Ok(DriverOutcome::ended(TurnClassification::Success, renderer, session_id)),
                    // Only a steer that is a prompt carries images, so others
                    // wait for the next turn's.
                    Some(text) if text.has_images() && !(features.image && dialect == steering::Dialect::Prompt) => Steering::Declined(text),
                    Some(text) => send_steer(dialect, &session, text)?,
                    None => Steering::Off,
                };
                continue;
            }
            answer = answer_of(joined.as_mut().map(|steer| &mut steer.reply)) => match (answer, joined.take()) {
                // The turn before had ended, and this one never began: the
                // message, shown already, goes out once more as the next.
                (Err(refused), Some(steer)) if !tracking.worked && !cancelled_by_us => {
                    while let Ok(event) = events_rx.try_recv() { render(renderer, sink, event); }
                    render(renderer, sink, declined_notice(dialect, &refused));
                    render(renderer, sink, AgentEvent::TurnEnded(Some(StopReason::EndTurn)));
                    sink.turn_replied(renderer.result_text());
                    session.send_prompt_blocks(connection::v1_blocks(steer.content))?;
                    tracking.turn_live = false;
                    continue;
                }
                (answer, _) => answer.and_then(|answer| serde_json::from_value(answer).map_err(Error::into_internal_error)),
            },
            // After the answers above: one that came before this one says that
            // the turn took the steer, below.
            reply = answer_of(steer_prompt) => {
                if let Some((text, _)) = steering.take_in_flight() {
                    steering = settle_steer(dialect, text, reply, renderer, sink);
                }
                continue;
            }
            Some(settled) = asks.next() => {
                asks::settle(settled, policy, &mut tracking.rejected)?;
                continue;
            }
            Some(event) = events_rx.recv() => {
                render(renderer, sink, event);
                continue;
            }
            _ = connection.incoming_closed() => return Err(error("acp: connection closed before session/prompt response")),
        };
        let response = response.map_err(|refused| connection::classified(policy, refused))?;
        let stop = response.stop_reason;
        if let Some(after) = after_compaction.as_mut() {
            after.prompt_taken();
        }
        let classification = classify_stop(&stop, cancelled_by_us);
        let steer_prompt = match dialect {
            steering::Dialect::Prompt => steering.take_in_flight(),
            steering::Dialect::Answered | steering::Dialect::Queued => None,
        };
        if let Some((text, mut reply)) = steer_prompt {
            // An answer that is in takes two polls (see `send_steer`).
            let answered = (&mut reply)
                .now_or_never()
                .or_else(|| (&mut reply).now_or_never());
            match (answered, stop) {
                (Some(Err(refused)), _) => {
                    steering = settle_steer(dialect, text, Err(refused), renderer, sink);
                }
                // The turn goes on in the steer it took, whose answer ends
                // it, also when the run was cancelled before this answer was
                // read. A steer sent just as the agent ended its turn looks
                // the same on the wire: it starts a turn of its own there,
                // which this one then shows as its rest.
                (answered @ Some(Ok(_)), _) | (answered @ None, StopReason::EndTurn) => {
                    let content = text.content();
                    connection::delivered(sink, text, Delivered::Steered);
                    let reply = match answered {
                        Some(answer) => Box::pin(std::future::ready(answer)),
                        None => reply,
                    };
                    joined = Some(Joined { content, reply });
                    tracking.worked = false;
                    continue;
                }
                // Cancelled or failed before the agent took it.
                (None, _) => steering = Steering::Declined(text),
            }
        }
        // A steer racing the end of a successful turn is settled first, so a
        // declined message still becomes the next turn. Any other ending
        // sends no next turn, so it does not wait. A cancel during the wait
        // stops the run instead.
        let cancelled_while_settling = classification == TurnClassification::Success
            && steering
                .settle_ended(dialect, &session, policy, cancellation, renderer, sink)
                .await?;
        while let Ok(event) = events_rx.try_recv() {
            render(renderer, sink, event);
        }
        render(renderer, sink, AgentEvent::TurnEnded(Some(stop)));
        if cancelled_while_settling {
            if let Some(inbox) = inbox.as_ref() {
                inbox.seal();
            }
            return Ok(DriverOutcome::stopped(renderer, Some(session_id)));
        }
        // classify_stop already reports Stopped once we cancelled.
        if classification == TurnClassification::Success {
            awaiting = false;
            if let Some(text) = steering.take_declined() {
                next_turn(&mut session, &mut tracking, sink, renderer, text)?;
                awaiting = true;
            }
            continue;
        }
        if let Some(text) = steering.take_declined() {
            // It was waiting for a next turn that will not come.
            render(
                renderer,
                sink,
                AgentEvent::Notice(text.undelivered_notice().into()),
            );
        }
        if let Some(inbox) = inbox.as_ref() {
            inbox.seal();
        }
        return Ok(DriverOutcome::ended(classification, renderer, session_id));
    }
}

/// Sends `text` as the next turn. The run's answer is the last turn's reply;
/// the host keeps that of the turn that ended too.
fn next_turn(
    session: &mut ActiveSession<'_, Agent>,
    tracking: &mut UpdateTracking,
    sink: &mut StatusSink,
    renderer: &EventRenderer,
    text: ParentMessage,
) -> Result<(), Error> {
    sink.turn_replied(renderer.result_text());
    session.send_prompt_blocks(connection::v1_blocks(text.content()))?;
    tracking.turn_live = false;
    connection::delivered(sink, text, Delivered::NextTurn);
    Ok(())
}

/// Journal an injected message, or keep it for the next turn.
fn settle_steer(
    dialect: steering::Dialect,
    text: ParentMessage,
    reply: Result<Value, Error>,
    renderer: &mut EventRenderer,
    sink: &mut StatusSink,
) -> Steering {
    match reply.as_ref().map(|reply| dialect.delivery(reply)) {
        Ok(steering::Delivery::Injected) => {
            connection::delivered(sink, text, Delivered::Steered);
            Steering::Idle
        }
        Ok(steering::Delivery::NextTurn) => Steering::Held(text),
        Ok(steering::Delivery::Queued(id)) => Steering::Queued(text, Some(id)),
        Err(source) => {
            render(renderer, sink, declined_notice(dialect, source));
            Steering::Declined(text)
        }
    }
}

fn declined_notice(dialect: steering::Dialect, refused: &Error) -> AgentEvent {
    AgentEvent::Notice(format!(
        "acp: {}: {refused}; sending the message as the next turn",
        dialect.method()
    ))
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
    /// The agent produced output, or asked something, since the last steer
    /// joined the turn ([`Joined`]).
    worked: bool,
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

/// Handles one session message, and returns what it asked the person,
/// which the turn waits on alongside its updates.
async fn dispatch_update<'a, P: AcpAgentPolicy>(
    dispatch: Dispatch,
    deciders: &Deciders<'_, P>,
    renderer: &mut EventRenderer,
    sink: &mut StatusSink,
    tracking: &mut UpdateTracking,
    asker: Asker<'a>,
    events: &mpsc::UnboundedSender<AgentEvent>,
) -> Result<Option<PendingAsk<'a>>, Error> {
    let policy = deciders.policy();
    // At most one request per message; the closures below share it.
    let pending = Mutex::new(None);
    MatchDispatch::new(dispatch)
        .if_notification(async |notification: SessionNotification| {
            let required_mode = policy.lock().expect("ACP policy").session_mode();
            handshake::check_mode_update(&notification.update, required_mode.as_ref())?;
            if let SessionUpdate::ConfigOptionUpdate(update) = &notification.update {
                if let Some(model) = seen_options::current_model(&update.config_options) {
                    sink.runs_on(&model);
                }
            }
            if policy
                .lock()
                .expect("ACP policy")
                .shows(&notification.update)
            {
                let works = is_turn_content(&notification.update);
                tracking.turn_live |= works;
                tracking.worked |= works;
                deciders.show(notification.update, &tracking.rejected, renderer, sink);
            }
            Ok(())
        })
        .await
        .if_request(async |request: RequestPermissionRequest, responder| {
            tracking.worked = true;
            let reply = Reply::new(responder.cancellation(), move |response| {
                responder.respond(response)
            });
            *pending.lock().expect("pending ask") =
                asks::permission(request, reply, deciders, asker, &mut tracking.rejected)?;
            Ok(())
        })
        .await
        .if_request(async |request: CreateElicitationRequest, responder| {
            tracking.worked = true;
            let reply = Reply::new(responder.cancellation(), move |response| {
                responder.respond(response)
            });
            *pending.lock().expect("pending ask") = asks::form(&request, reply, asker)?;
            Ok(())
        })
        .await
        .if_request(async |request: UntypedMessage, responder| {
            answer_extension(policy, request, responder, events)
        })
        .await
        .otherwise_ignore()?;
    Ok(pending.into_inner().expect("pending ask"))
}
