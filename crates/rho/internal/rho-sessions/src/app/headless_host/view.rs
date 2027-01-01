//! How a headless prompt shows: the [`TurnView`] every headless host lends
//! [`SessionRuntime::run_prompt_turn`]. It writes the session's events as
//! the daemon protocol's, to `rho run`'s JSONL stream (#1669) or to the host
//! that follows a child run (#1668), and its run events to the status file,
//! and answers the turn's requests.
//! A delegated child forwards questions and approvals to a listening
//! parent. Other headless runs have nobody to ask.

use std::{collections::HashMap, future::Future, pin::Pin, sync::Arc};

use futures_util::{stream::FuturesUnordered, StreamExt};
use rho_protocol::{SessionEvent as WireEvent, TurnOutcome};
use rho_sdk::{CancellationToken, HostInputId, HostInputRefusal, HostInputRequest, UserInput};
use tokio::sync::{
    mpsc::{self, UnboundedReceiver, UnboundedSender},
    watch,
};

use super::RunReporter;
use crate::{
    app::{
        agent_concurrency::{RunSlot, SlotWait},
        automation_protocol::JsonlStream,
        retry_wait,
        session_commands::{CommandSet, Hosting},
        session_events::LiveEvents,
        session_options,
        session_runtime::{
            cancelled_approval, ApprovalId, PlanReport, SessionEvent, SessionRuntime, TurnControl,
            TurnIo, TurnView,
        },
        subagent_host_input::{
            ChildApproval, ChildAsker, ChildInputError, SubagentHostInputBridge,
        },
        subagent_pool::{ChildEvent, ChildEventSender},
    },
    config::Config,
    tools::{plan_exit::PlanExitDecision, request_secret::SecretOutcome},
};

/// A child run's prompt is its parent's task, which runs no command.
const CHILD_COMMANDS: CommandSet = CommandSet {
    built_ins: &[],
    workflows: Hosting::Refused,
    agents: Hosting::Refused,
    sessions_label: "subagent runs",
};

/// Keeps the status file fresh while a provider or tool call emits no events.
const REPORT_HEARTBEAT: std::time::Duration = std::time::Duration::from_secs(10);

/// Where one headless prompt's events go.
pub struct HeadlessView<'a> {
    reporter: Option<&'a mut RunReporter>,
    wire: Option<WireView<'a>>,
    /// Whether the session's notices and long waits to retry the provider
    /// also go to stderr, for a run whose output shows only its answer.
    notices_on_stderr: bool,
    /// The parent that answers a delegated child's requests.
    parent: Option<ParentInput>,
}

impl Default for HeadlessView<'_> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'a> HeadlessView<'a> {
    /// A view that shows nothing until told where to.
    pub fn new() -> Self {
        Self {
            reporter: None,
            wire: None,
            notices_on_stderr: false,
            parent: None,
        }
    }

    /// Also keeps `reporter`'s status file and event log.
    pub fn reporting_to(mut self, reporter: &'a mut RunReporter) -> Self {
        self.reporter = Some(reporter);
        self
    }

    /// Also writes the session's notices to stderr, and when the run waits
    /// long to retry its provider.
    pub fn telling_notices_on_stderr(mut self) -> Self {
        self.notices_on_stderr = true;
        self
    }

    /// Also writes the session's events to `stream`.
    pub fn streaming_jsonl(mut self, stream: &'a mut JsonlStream) -> Self {
        self.wire = Some(WireView::to(WireSink::Jsonl(stream)));
        self
    }

    /// Also sends the session's events to `host`, which follows the run.
    pub(crate) fn streaming_to(mut self, host: ChildEventSender) -> Self {
        self.wire = Some(WireView::to(WireSink::Host(host)));
        self
    }

    /// Forwards the session's questions and approvals to `parent`.
    pub(crate) fn with_parent_input(mut self, parent: Option<ParentInput>) -> Self {
        self.parent = parent;
        self
    }

    /// Names `runtime`'s session and tools in what the view writes, and
    /// tells a host that follows the run the options it opened with, which
    /// `process_config` gives their choices. [`super::run_prompt`] binds the
    /// view once the session is open, before its prompt begins; a prompt
    /// that rebinds the session's agent binds it again.
    pub fn bind(&mut self, runtime: &SessionRuntime, process_config: &Config) {
        if let Some(wire) = &mut self.wire {
            wire.bind(runtime, process_config);
        }
        if let Some(reporter) = self.reporter.as_deref_mut() {
            reporter.set_mcp_tools(runtime.tools().mcp_report().tool_names());
        }
    }

    /// Notes `input`, the display input of the turn about to begin, which
    /// the session's events show as the user message the turn saves.
    pub fn prompt(&mut self, input: &UserInput) {
        if let Some(wire) = &mut self.wire {
            wire.prompt = Some(input.clone());
        }
    }

    /// Ends the JSONL stream's turn with `outcome`, as the daemon does: the
    /// prompt of every session the stream opened ends with a `turn_ended`.
    /// A host that follows a child run ends the run's turn itself.
    pub fn end_turn(&mut self, outcome: TurnOutcome) {
        if let Some(WireView {
            sink: WireSink::Jsonl(stream),
            live: Some(_),
            ..
        }) = &mut self.wire
        {
            // The stream holds one turn, which nothing else names.
            let turn = rho_protocol::TurnId::new(uuid::Uuid::new_v4().hyphenated().to_string());
            stream.event(&WireEvent::TurnEnded { turn, outcome });
        }
    }

    /// Why the JSONL stream stopped, once a write to it failed; that
    /// failed the turn.
    pub fn output_failure(&self) -> Option<String> {
        self.wire.as_ref()?.sink.failure().map(str::to_owned)
    }

    /// Shows one turn's `events` until the turn drops its sender, answering
    /// on `control`.
    async fn show(
        &mut self,
        mut events: UnboundedReceiver<SessionEvent>,
        control: UnboundedSender<TurnControl>,
    ) {
        if let Some(wire) = &mut self.wire {
            wire.open_turn(&control);
        }
        let mut heartbeat = tokio::time::interval(REPORT_HEARTBEAT);
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut asked = ParentAsks::default();
        let mut slot_wait = self.parent.as_ref().map(|parent| parent.slot.wait());
        loop {
            tokio::select! {
                biased;
                Some((key, answer)) = asked.pending.next() => {
                    asked.tokens.remove(&key);
                    if let (AskId::Question(id), Some(reporter)) = (key, self.reporter.as_deref_mut())
                    {
                        reporter.question_closed(&id);
                    }
                    let _ = control.send(answer);
                }
                changed = next_change(&mut slot_wait) => match changed {
                    Some(wait) => {
                        if let Some(reporter) = self.reporter.as_deref_mut() {
                            reporter.show_slot_wait(wait);
                        }
                    }
                    None => slot_wait = None,
                },
                event = events.recv() => {
                    let Some(event) = event else {
                        break;
                    };
                    self.show_event(event, &control, &mut asked);
                }
                _ = heartbeat.tick(), if self.reporter.is_some() => {
                    if let Some(reporter) = self.reporter.as_deref_mut() {
                        reporter.write();
                    }
                }
            }
        }
        // The turn withdrew or answered every request before it ended;
        // stop any parent request still in flight.
        for token in asked.tokens.into_values() {
            token.cancel();
        }
    }

    fn show_event(
        &mut self,
        event: SessionEvent,
        control: &UnboundedSender<TurnControl>,
        asked: &mut ParentAsks,
    ) {
        if let Some(wire) = &mut self.wire {
            wire.show(&event, control);
        }
        match event {
            SessionEvent::Run(event) => {
                if self.notices_on_stderr {
                    if let Some(text) = retry_wait::long_wait_notice(&event) {
                        eprintln!("rho: {text}");
                    }
                }
                if let Some(reporter) = self.reporter.as_deref_mut() {
                    reporter.on_event(&event);
                }
            }
            SessionEvent::ApprovalRequested { id, request } => match &self.parent {
                Some(parent) => asked.approve(parent, id, request),
                None => {
                    let _ = control.send(TurnControl::RespondApproval {
                        id,
                        decision: cancelled_approval(),
                    });
                }
            },
            SessionEvent::ApprovalWithdrawn { id } => asked.withdraw(AskId::Approval(id)),
            SessionEvent::PlanApprovalRequested { id, .. } => {
                let _ = control.send(TurnControl::AnswerPlan {
                    id,
                    answer: PlanExitDecision::keep_planning(),
                });
            }
            // Nobody here can type a secret; such hosts are not given the
            // tool that asks.
            SessionEvent::SecretRequested { id, .. } => {
                let _ = control.send(TurnControl::AnswerSecret {
                    id,
                    outcome: SecretOutcome::Declined,
                });
            }
            SessionEvent::QuestionAsked { id, request, .. } => match &self.parent {
                Some(parent) => asked.ask(parent, id, request),
                None => {
                    let _ = control.send(TurnControl::AnswerQuestion {
                        id,
                        answer: Err(HostInputRefusal::Declined),
                    });
                }
            },
            SessionEvent::QuestionWithdrawn { id } => asked.withdraw(AskId::Question(id)),
            SessionEvent::Notice { text } => {
                if self.notices_on_stderr {
                    eprintln!("rho: {text}");
                }
                if let Some(reporter) = self.reporter.as_deref_mut() {
                    reporter.notice(text);
                }
            }
            // A headless run is not named: the job is dropped unrun.
            SessionEvent::TitleRequested(_)
            | SessionEvent::MessageInserted(_)
            | SessionEvent::RunStarted { .. }
            | SessionEvent::BoundaryApplied { .. }
            | SessionEvent::Card(_)
            | SessionEvent::PlanApprovalWithdrawn { .. }
            | SessionEvent::SecretWithdrawn { .. }
            | SessionEvent::RunClosed
            | SessionEvent::RunFinished { .. } => {}
        }
    }
}

/// Where a view's wire events go.
enum WireSink<'a> {
    /// `rho run`'s JSONL stream. A write that fails it fails the turn.
    Jsonl(&'a mut JsonlStream),
    /// The host that follows a child run. A host that stopped listening
    /// misses the rest; the run goes on.
    Host(ChildEventSender),
}

impl WireSink<'_> {
    fn send(&mut self, event: WireEvent) {
        match self {
            Self::Jsonl(stream) => stream.event(&event),
            Self::Host(host) => {
                let _ = host.send(ChildEvent::Session(event));
            }
        }
    }

    /// Why the sink takes no more events, once a write to it failed.
    fn failure(&self) -> Option<&str> {
        match self {
            Self::Jsonl(stream) => stream.failure(),
            Self::Host(_) => None,
        }
    }
}

/// The sink a view writes the session's events to, and the mapper that
/// turns them into the wire events it carries.
struct WireView<'a> {
    sink: WireSink<'a>,
    /// The session's mapper, once [`Self::bind`] bound the session.
    live: Option<LiveEvents>,
    /// The display input of the turn about to begin.
    prompt: Option<UserInput>,
}

impl<'a> WireView<'a> {
    fn to(sink: WireSink<'a>) -> Self {
        Self {
            sink,
            live: None,
            prompt: None,
        }
    }

    /// Opens the sink on `runtime`'s session the first time; a rebind,
    /// whose agent has tools of its own, maps with them from then on.
    fn bind(&mut self, runtime: &SessionRuntime, process_config: &Config) {
        let workspace = runtime.workspace_root();
        let live = LiveEvents::new(
            workspace,
            runtime.tools(),
            runtime.configured_context_window(),
        );
        if self.live.replace(live).is_some() {
            return;
        }
        match &mut self.sink {
            WireSink::Jsonl(stream) => {
                stream.run_started(&runtime.session_id().to_string(), workspace);
            }
            WireSink::Host(host) => {
                // No auths: a child's model is its agent's, which nobody
                // switches.
                let options = session_options::of(
                    runtime,
                    process_config,
                    /*available_auths*/ &[],
                    CHILD_COMMANDS,
                );
                let _ = host.send(ChildEvent::Opened {
                    options: Box::new(options),
                    agent: runtime.agent_id().to_string(),
                    runtime: rho_other_agents::agent_runtime::AgentRuntime::Rho,
                    hooks: Some(runtime.hooks_watch().clone()),
                });
            }
        }
    }

    /// Readies the mapper for the turn opening, which a sink that already
    /// failed fails at once.
    fn open_turn(&mut self, control: &UnboundedSender<TurnControl>) {
        if let (Some(live), Some(input)) = (&mut self.live, self.prompt.take()) {
            live.prompt(&input, /*origin*/ None, /*about*/ None);
        }
        self.fail_turn_if_broken(control);
    }

    /// Writes `event` as its wire events.
    fn show(&mut self, event: &SessionEvent, control: &UnboundedSender<TurnControl>) {
        let Some(live) = &mut self.live else {
            return;
        };
        if self.sink.failure().is_some() {
            return;
        }
        // The headless wire carries no notifications.
        for wire in live.map(event) {
            self.sink.send(wire.event);
        }
        self.fail_turn_if_broken(control);
    }

    fn fail_turn_if_broken(&self, control: &UnboundedSender<TurnControl>) {
        if let Some(message) = self.sink.failure() {
            let _ = control.send(TurnControl::HostFailed {
                message: message.to_owned(),
            });
        }
    }
}

impl<'a> TurnView for HeadlessView<'a> {
    fn open_turn<'v>(
        &'v mut self,
        _runtime: &SessionRuntime,
    ) -> (TurnIo, impl Future<Output = ()> + Send + use<'v, 'a>) {
        let (events, event_receiver) = mpsc::unbounded_channel();
        let (control_sender, control) = mpsc::unbounded_channel();
        (
            TurnIo { events, control },
            self.show(event_receiver, control_sender),
        )
    }

    /// Unattended sessions offer no plan exit, so there is no handoff to
    /// show.
    fn report_plan(
        &mut self,
        _runtime: &SessionRuntime,
        _process_config: &Config,
        _report: PlanReport,
    ) -> impl Future<Output = ()> + Send {
        std::future::ready(())
    }
}

/// The next value `watched` takes; `None` once its sender is gone, and never
/// ready without one.
async fn next_change(watched: &mut Option<watch::Receiver<SlotWait>>) -> Option<SlotWait> {
    match watched {
        Some(receiver) => receiver
            .changed()
            .await
            .ok()
            .map(|()| *receiver.borrow_and_update()),
        None => std::future::pending().await,
    }
}

/// Where a delegated child asks its parent for input.
pub struct ParentInput {
    pub(crate) bridge: SubagentHostInputBridge,
    /// The child, as the parent names who asks.
    pub(crate) asker: ChildAsker,
    /// The child's slot, given back while its requests are open.
    pub(crate) slot: Arc<RunSlot>,
}

#[derive(Clone, Hash, PartialEq, Eq)]
enum AskId {
    Question(HostInputId),
    Approval(ApprovalId),
}
type AskFuture = Pin<Box<dyn Future<Output = (AskId, TurnControl)> + Send>>;

/// The requests waiting on the parent, each with the token that stops its
/// request once the turn withdraws it.
#[derive(Default)]
struct ParentAsks {
    pending: FuturesUnordered<AskFuture>,
    tokens: HashMap<AskId, CancellationToken>,
}

impl ParentAsks {
    fn withdraw(&mut self, id: AskId) {
        if let Some(token) = self.tokens.remove(&id) {
            token.cancel();
        }
    }

    fn approve(&mut self, parent: &ParentInput, id: ApprovalId, request: rho_sdk::ApprovalRequest) {
        let token = CancellationToken::new();
        self.tokens.insert(AskId::Approval(id), token.clone());
        let bridge = parent.bridge.clone();
        let asker = parent.asker.clone();
        let asking = parent.slot.asking();
        self.pending.push(Box::pin(async move {
            let answer = tokio::select! {
                decision = bridge.approve(asker, ChildApproval::Rho(Box::new(request))) => decision,
                () = token.cancelled() => None,
            };
            drop(asking);
            let control = match answer.transpose() {
                Ok(decision) => TurnControl::RespondApproval {
                    id,
                    decision: decision.unwrap_or_else(cancelled_approval),
                },
                Err(message) => TurnControl::HostFailed { message },
            };
            (AskId::Approval(id), control)
        }));
    }

    fn ask(&mut self, parent: &ParentInput, id: HostInputId, request: HostInputRequest) {
        let token = CancellationToken::new();
        self.tokens
            .insert(AskId::Question(id.clone()), token.clone());
        let bridge = parent.bridge.clone();
        let asker = parent.asker.clone();
        let asking = parent.slot.asking();
        self.pending.push(Box::pin(async move {
            let answered = bridge.request(asker, request, &token).await;
            drop(asking);
            let answer = match answered {
                Ok(response) => Ok(response),
                Err(ChildInputError::HostFailed(message)) => {
                    return (AskId::Question(id), TurnControl::HostFailed { message });
                }
                Err(ChildInputError::Unanswered(rho_sdk::Error::Cancelled)) => {
                    Err(HostInputRefusal::Dismissed)
                }
                Err(ChildInputError::Unanswered(error)) => {
                    tracing::debug!(target: "rho_coding_agent::app::headless_host::view", %error, "parent did not answer a delegated question");
                    Err(HostInputRefusal::Declined)
                }
            };
            (AskId::Question(id.clone()), TurnControl::AnswerQuestion { id, answer })
        }));
    }
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;
