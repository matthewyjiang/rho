//! A delegated Claude Code run, and the tools of rho's it is served: what a
//! Rho subagent gets, as a session on Claude Code gets its own. What the run
//! asks a person, for Claude's tools or rho's, goes to the session that
//! started it. Claude itself asks only in Supervised and Auto, where a
//! parent listens: a person in Plan would change Claude's fence.

use std::{collections::HashMap, path::PathBuf, sync::Arc};

use futures_util::{future::BoxFuture, stream::FuturesUnordered, FutureExt, StreamExt};
use rho_other_agents::{
    acp_runtime::{
        agent_tools::AgentRequest,
        person::{Asked, Heard, Person, PersonAnswer, PersonAsk, ToolGrants},
    },
    claude_runtime::{
        fence::declares_nested_agents,
        session::{run_session, ClaudeSessionRequest, SessionPersistence as ClaudePersistence},
    },
    cli_runtime::parent_messages::ParentMessageHandle,
    permission::PermissionMode,
    prompt_policy::PromptPolicy,
};
use rho_sdk::{ApprovalDecision, CancellationToken, HostInputRefusal, SessionId, ToolCallId};
use rho_tools::cancellation::RunCancellation;
use tokio::sync::oneshot;

use super::{
    AgentConcurrency, ChildAsker, Config, McpConfig, NoticePoster, QueueWatch, RecordedChildren,
    SessionPersistence, SubagentHostInputBridge,
};
use crate::{
    added_dirs::AddedDirs,
    agent::AgentCapabilities,
    app::{
        agent_binding::{BoundAgent, CapacityClass, ExternalLaunch},
        agent_concurrency::RuntimePermits,
        served_tools::{
            activity::AgentActivity,
            delivery::{self, TurnDelivery},
            AgentWaits, ServedAsk, ServedQuestion, ServedTo, ServedTools, ToolsSetup, TurnTools,
        },
        session_runtime::{
            session_config, ApprovalPolicy, CurrentMcp, QuestionSupport, UnattendedApprovals,
        },
        subagent_host_input::ChildApproval,
        subagent_pool::SubagentPool,
    },
    prompt::agent_session::delegated_tool_instructions,
    session_environment::SessionEnvironment,
    tools::sdk_registry::{IdleDelivery, SessionHost},
};

pub(super) fn configure(
    session: &mut ClaudeSessionRequest,
    persistence: SessionPersistence,
    children: Option<RecordedChildren>,
) {
    session.persistence = match persistence {
        SessionPersistence::Saved => ClaudePersistence::Keep,
        SessionPersistence::Ephemeral => ClaudePersistence::Discard,
    };
    session.overrides.runtime_children = children
        .filter(|_| declares_nested_agents(&session.tools))
        .map(|children| children.host(&session.identity, session.permission_mode));
}

/// A run the `agent` tool started, before its agent does.
pub(super) struct Child {
    pub(super) agent: BoundAgent,
    /// The session the run is recorded under.
    pub(super) session: SessionId,
    pub(super) setup: ChildSetup,
    /// The port into the run, which the parent's messages take.
    pub(super) messages: ParentMessageHandle,
    pub(super) notices: Option<Arc<dyn NoticePoster>>,
    pub(super) asker: ChildAsker,
    /// The parent that answers what the run asks, when one listens.
    pub(super) parent: Option<SubagentHostInputBridge>,
    pub(super) slot: Slot,
}

/// What the run's tools take from the session that started it.
pub(super) struct ChildSetup {
    pub(super) session_host: SessionHost,
    pub(super) config: Config,
    pub(super) config_path: PathBuf,
    pub(super) environment: SessionEnvironment,
    pub(super) added_dirs: AddedDirs,
    pub(super) host_mcp: McpConfig,
    /// What answers approvals where no parent listens.
    pub(super) approvals: UnattendedApprovals,
}

impl ChildSetup {
    /// The tools of the run `agent` does as `session` in `cwd`.
    fn serve(
        self,
        agent: &BoundAgent,
        session: &SessionId,
        mode: PermissionMode,
        to: ServedTo<'_>,
        parent: Option<&SubagentHostInputBridge>,
    ) -> anyhow::Result<Option<ServedTools>> {
        let Self {
            session_host,
            mut config,
            config_path,
            environment,
            added_dirs,
            host_mcp,
            approvals,
        } = self;
        // As a Rho child connects them.
        config.mcp = CurrentMcp::read(&config_path).servers;
        let mut config = session_config(&config, &host_mcp);
        config.permission_mode = mode;
        let (questions, approvals) = match parent.and_then(SubagentHostInputBridge::support) {
            Some((questions, away)) => (questions, ApprovalPolicy::Parent(away)),
            None => (
                QuestionSupport::Unavailable,
                ApprovalPolicy::Unattended(approvals),
            ),
        };
        let setup = ToolsSetup {
            session_host,
            config,
            config_path,
            environment,
            // It starts no agents.
            subagent_pool: SubagentPool::Own,
            available: AgentCapabilities::all_host_tools(),
            added_dirs,
            questions,
            surfaces: None,
            idle: IdleDelivery::HoldRun,
            report: None,
            // The run lends its slot by what waits on a person alone.
            waits: AgentWaits {
                activity: AgentActivity::default(),
                request: Arc::new(AgentRequest::ready),
            },
            approvals,
        };
        Ok(setup.serve(session, agent, to)?)
    }
}

impl Child {
    /// Runs `session` to its end, then stops what its tools started.
    pub(super) async fn run(self, mut session: ClaudeSessionRequest) -> anyhow::Result<()> {
        let Self {
            agent,
            session: id,
            setup,
            messages,
            notices,
            asker,
            parent,
            slot,
        } = self;
        let cwd = session.cwd.clone();
        let mode = session.permission_mode;
        let added_dirs = setup.added_dirs.as_slice().to_vec();
        let to = ServedTo::Child {
            cwd: cwd.clone(),
            notices,
        };
        let Some(mut tools) = setup.serve(&agent, &id, mode, to, parent.as_ref())? else {
            return run_session(session).await;
        };
        if let Some(loaded) = tools.sources_loaded() {
            tokio::select! {
                () = session.cancellation.cancelled() => {}
                () = loaded => {}
            }
        }
        tools.attach_loaded_sources().await;
        let guide = tools.guide().await;
        // An agent of rho's works with what rho's loop would give it: the
        // directories the session added and the AGENTS.md files. One written
        // for Claude Code keeps to its own definition.
        if guide.claude_names.is_some() {
            session.overrides.added_dirs = added_dirs;
            let mut launch = ExternalLaunch::ClaudeCli(session);
            let home = rho_other_agents::paths::home_dir();
            let given = launch.give_session_instructions(home.as_deref(), Some(&guide));
            for file in &given.unread {
                tracing::warn!("{file}");
            }
            session = match launch {
                ExternalLaunch::ClaudeCli(session) => session,
                ExternalLaunch::Antigravity(_)
                | ExternalLaunch::Devin { .. }
                | ExternalLaunch::Kiro(_) => unreachable!("wrapped above"),
            };
        } else {
            let (PromptPolicy::Extend(prompt) | PromptPolicy::Replace(prompt)) =
                &mut session.system_prompt;
            prompt.push('\n');
            prompt.push_str(&delegated_tool_instructions(&guide, &cwd));
        }
        let delivery = session.parent_messages.as_mut().map(|inbox| {
            TurnDelivery::into_run(
                delivery::bind(id.to_string(), &tools, /*held*/ None),
                tools.activity().clone(),
                messages,
                inbox,
            )
        });
        let served = tools.turn(mode, session.environment.path()).await;
        session.overrides.agent_tools = Some(served.agent_tools());
        let ran = attended(session, served, delivery, Asks::new(asker, parent), slot).await;
        tools.shutdown().await;
        ran
    }
}

/// The run's place in the agent budget, which it gives back while all it
/// does is wait on a person.
pub(super) struct Slot {
    pub(super) held: Option<RuntimePermits>,
    pub(super) concurrency: AgentConcurrency,
    pub(super) queue: QueueWatch,
}

impl Slot {
    /// Takes a place again. `false` once `cancellation` fired first.
    async fn retake(&mut self, cancellation: &RunCancellation) -> bool {
        if self.held.is_none() {
            let waiting = self
                .concurrency
                .join_with_watch(CapacityClass::Claude, self.queue.clone());
            self.held = waiting.acquire(cancellation).await;
        }
        self.held.is_some()
    }
}

/// An answer on its way back to what asked.
enum Answer {
    /// Claude's own ask, for a tool of its own.
    Claude {
        reply: oneshot::Sender<PersonAnswer>,
        covers: Option<String>,
        /// `None` when Claude stopped asking.
        decision: Option<ApprovalDecision>,
    },
    /// A served call's, which takes it.
    Served(Box<dyn FnOnce() + Send>),
}

/// What the run asks of the session that started it, and has yet to hear.
struct Asks {
    asker: ChildAsker,
    parent: Option<SubagentHostInputBridge>,
    grants: ToolGrants,
    pending: FuturesUnordered<BoxFuture<'static, Answer>>,
    /// Withdraws what each served call still asks, once it ended.
    calls: HashMap<ToolCallId, CancellationToken>,
}

impl Asks {
    fn new(asker: ChildAsker, parent: Option<SubagentHostInputBridge>) -> Self {
        Self {
            asker,
            parent,
            grants: ToolGrants::default(),
            pending: FuturesUnordered::new(),
            calls: HashMap::new(),
        }
    }

    /// The person's answer to `request`; `None` when nobody gives one.
    fn approve(&self, request: ChildApproval) -> BoxFuture<'static, Option<ApprovalDecision>> {
        let (parent, asker) = (self.parent.clone(), self.asker.clone());
        async move { parent?.approve(asker, request).await }.boxed()
    }

    /// Puts Claude's own ask, unless the person allowed it for the run
    /// already; whether it waits for them.
    fn put(
        &mut self,
        asked: Asked,
        runtime: rho_other_agents::agent_runtime::AgentRuntime,
    ) -> bool {
        // The person is asked for approvals alone.
        let Asked {
            ask: PersonAsk::Tool { tool_call, asked },
            mut reply,
        } = asked
        else {
            return false;
        };
        if self.grants.allows(&asked) {
            let _ = reply.send(PersonAnswer::Allow);
            return false;
        }
        let answer = self.approve(ChildApproval::Agent {
            runtime,
            tool_call,
            title: asked.title,
        });
        self.pending.push(
            async move {
                let decision = tokio::select! {
                    () = reply.closed() => None,
                    answer = answer => answer,
                };
                Answer::Claude {
                    reply,
                    covers: asked.covers,
                    decision,
                }
            }
            .boxed(),
        );
        true
    }

    /// Puts what a served call asks; whether it waits for the person.
    fn put_served(&mut self, asked: ServedAsk) -> bool {
        match asked {
            ServedAsk::Approval(mut approval) => {
                let request = approval.request().clone();
                let ended = request.tool_call_id().map(|call| self.ended(call));
                let answer = self.approve(ChildApproval::Rho(Box::new(request)));
                self.pending.push(
                    async move {
                        // Dropped unanswered, the approval is refused.
                        let decision = tokio::select! {
                            () = withdrawn(ended) => None,
                            answer = answer => answer,
                        };
                        Answer::Served(Box::new(move || {
                            if let Some(decision) = decision {
                                let _ = approval.respond(decision);
                            }
                        }))
                    }
                    .boxed(),
                );
                true
            }
            ServedAsk::Question { call, input } => {
                let ended = self.ended(&call);
                let (parent, asker) = (self.parent.clone(), self.asker.clone());
                self.pending.push(
                    async move {
                        let request = input.request().clone();
                        let answer = match parent {
                            Some(parent) => parent
                                .request(asker, request, &ended)
                                .await
                                .map_err(|_| HostInputRefusal::Dismissed),
                            None => Err(HostInputRefusal::Unattended),
                        };
                        let question = ServedQuestion { call, input };
                        Answer::Served(Box::new(move || question.answer(answer)))
                    }
                    .boxed(),
                );
                true
            }
            ServedAsk::Ended(call) => {
                if let Some(ended) = self.calls.remove(&call) {
                    ended.cancel();
                }
                false
            }
        }
    }

    /// Fires once served call `call` ended.
    fn ended(&mut self, call: &ToolCallId) -> CancellationToken {
        self.calls.entry(call.clone()).or_default().clone()
    }

    fn give(&mut self, answer: Answer) {
        match answer {
            Answer::Claude {
                reply,
                covers,
                decision,
            } => {
                if let Some(decision) = decision.filter(|_| !reply.is_closed()) {
                    let _ = reply.send(self.grants.decide(decision, covers));
                }
            }
            Answer::Served(answer) => answer(),
        }
    }
}

async fn withdrawn(ended: Option<CancellationToken>) {
    match ended {
        Some(ended) => ended.cancelled().await,
        None => std::future::pending().await,
    }
}

/// Runs `session`, delivering `delivery` into it, and puts what it and the
/// tools it is `served` ask through `asks`.
async fn attended(
    mut session: ClaudeSessionRequest,
    mut served: TurnTools<'_>,
    delivery: Option<TurnDelivery>,
    mut asks: Asks,
    mut slot: Slot,
) -> anyhow::Result<()> {
    // Plan would ask to leave plan mode, and Bypass asks nothing.
    let mut heard = match (&asks.parent, session.permission_mode) {
        (Some(_), PermissionMode::Supervised | PermissionMode::Auto) => {
            let (person, heard) = Person::tool_approvals();
            session.overrides.person = Some(person);
            Some(heard)
        }
        (None, _)
        | (_, PermissionMode::Plan | PermissionMode::Bypass | PermissionMode::AllowEdits) => None,
    };
    let runtime = session.identity.runtime;
    let cancellation = session.cancellation.clone();
    // Claude's own Task agents can still make model requests while Claude
    // waits. Keep both permits whenever the run can start one.
    let can_lend = session.overrides.runtime_children.is_none();
    let run = delivery::alongside(delivery, run_session(session));
    tokio::pin!(run);
    loop {
        let waits = tokio::select! {
            (ended, _) = &mut run => return ended,
            Some(told) = async { heard.as_mut()?.recv().await } => match told {
                Heard::Asked(asked) => asks.put(asked, runtime),
                Heard::LeftPlan(_) => false,
            },
            Some(asked) = served.next() => asks.put_served(asked),
            Some(answer) = asks.pending.next() => {
                // Claude makes its next model request only once every call of
                // its last reply ended, so an answered call may run without
                // capacity while another still waits. The last one takes it
                // back, even withdrawn: the agent goes on.
                if asks.pending.is_empty() {
                    let retaken = tokio::select! {
                        (ended, _) = &mut run => return ended,
                        retaken = slot.retake(&cancellation) => retaken,
                    };
                    if !retaken {
                        continue;
                    }
                }
                asks.give(answer);
                false
            }
        };
        if waits && can_lend {
            slot.held = None;
        }
    }
}
