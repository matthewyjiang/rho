use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use {
    crate::agent::{AgentCapabilities, AgentDefinition},
    crate::config::mcp::McpConfig,
    crate::config::{AuthOrigin, Config, ConversationModel},
    crate::session::SessionPersistence,
    rho_other_agents::subagent::{self, RunState, RunStatus},
    rho_tools::cancellation::RunCancellation,
};

use super::{
    agent_binding::{AgentBinder, AgentInvocation, AgentRole, ExternalLaunch, Launch},
    agent_concurrency::{AgentConcurrency, QueueWatch, RunSlot},
    headless_host::{self, ChildRun, ChildSession, ParentInput},
    runtime_child_host::RecordedChildren,
    session_runtime::{SessionRole, UnattendedApprovals},
    subagent_host_input::{ChildAsker, SubagentHostInputBridge},
    subagent_messaging::{
        NoticePostError, NoticePoster, SteeringSlot, SubagentNotice, SubagentNoticeBridge,
        ValidatedMessage,
    },
    subagent_pool::{ChildEventSender, ExternalRun, RunSession},
    title_agent::{generate_title, TitleRequest},
};

#[path = "agent_executor_claude.rs"]
mod claude;
#[path = "agent_executor_frozen.rs"]
mod frozen;
use frozen::{apply_frozen, frozen_cli_launch, FrozenCliLaunch};

#[derive(Clone)]
pub(crate) struct AgentExecutor {
    session_host: crate::tools::sdk_registry::SessionHost,
    config: Arc<std::sync::RwLock<Config>>,
    config_path: PathBuf,
    cwd: PathBuf,
    /// Live-resizable global + nested Claude capacity for delegated runs.
    concurrency: AgentConcurrency,
    host_input: SubagentHostInputBridge,
    notices: SubagentNoticeBridge,
    /// What answers a Rho child's approvals besides the child itself.
    approvals: UnattendedApprovals,
    /// The parent session's added workspace directories, inherited by future
    /// Rho runtime launches.
    added_dirs: Arc<std::sync::RwLock<crate::added_dirs::AddedDirs>>,
    /// The MCP servers of the parent session's host, which a Rho child
    /// connects on top of those config names when it starts.
    host_mcp: Arc<std::sync::RwLock<McpConfig>>,
    /// The parent's environment, shared by Rho runtime launches. CLI runtime
    /// launches take it as it is when they start (#1659); a workflow run's
    /// handle is its own and never changes.
    environment: crate::session_environment::SessionEnvironment,
}

pub(crate) struct AgentLaunchRequest {
    pub(crate) binding: DelegatedBinding,
    pub(crate) prompt: String,
    pub(crate) run_id: String,
    /// The session that delegated the run.
    pub(crate) parent_session_id: rho_sdk::SessionId,
    /// The workspace the parent is saved in, `None` while it has no file;
    /// see [`SessionRole::Subagent`].
    pub(crate) parent_workspace: Option<PathBuf>,
    /// Whether the run's session is saved, as its parent's is.
    pub(crate) persistence: SessionPersistence,
    pub(crate) output_file: PathBuf,
    /// Where the child sends its session's events, when its host follows
    /// them.
    pub(crate) events: Option<ChildEventSender>,
    /// Where the children its agent starts on its own are recorded: set
    /// when its host follows the run, and kept only for a Claude Code
    /// definition that declares Claude's subagent tools.
    pub(crate) runtime_children: Option<RecordedChildren>,
    /// Where the run works.
    pub(crate) workspace: LaunchWorkspace,
    /// The conversation the run holds.
    pub(crate) conversation: ChildConversation,
}

/// The conversation a delegated run holds.
#[derive(Clone, Debug)]
pub(crate) enum ChildConversation {
    /// A new session, which gets a generated title.
    New,
    /// A follow-up of a finished Rho run: the session that run saved, which
    /// the follow-up continues with its prompt as the next turn, and the
    /// title the run had, which it keeps, or none, when it gets a generated
    /// one.
    FollowUp {
        session: rho_sdk::SessionId,
        previous: tokio::sync::watch::Receiver<RunStatus>,
    },
}

/// Where one launch works.
#[derive(Clone, Debug)]
pub(crate) enum LaunchWorkspace {
    /// The executor's workspace, which its parent works in.
    Executor,
    /// A git worktree added for this run alone, which it works in at `cwd`.
    Worktree {
        worktree: rho_protocol::SessionWorktree,
        cwd: PathBuf,
    },
}

/// A delegated agent bound for launch, before anything about its run
/// exists, so a bad model or missing credential fails before any side
/// effect. Kept by a run's registry entry, so a follow-up launches as the
/// run did.
#[derive(Clone)]
pub(crate) struct DelegatedBinding {
    bound: super::agent_binding::BoundAgent,
    parent_takes_input: bool,
}

impl DelegatedBinding {
    /// The id of the agent it bound.
    pub(crate) fn agent_id(&self) -> String {
        self.bound.id().to_string()
    }
}

/// Launch request whose agent definition was resolved and frozen at plan time.
pub(crate) struct FrozenAgentLaunchRequest {
    pub(crate) agent: rho_workflow::ResolvedAgent,
    pub(crate) prompt: String,
    pub(crate) run_id: String,
    pub(crate) output_file: PathBuf,
    pub(crate) hook_host_labels: rho_sdk::hooks::HookHostLabels,
    /// The session a Rho runtime agent runs in, which its node recorded.
    /// A Rho agent's launch needs one; agents on other runtimes have none.
    pub(crate) session: Option<ChildSession>,
    /// Where the child sends its session's events, when its host follows
    /// them.
    pub(crate) events: Option<ChildEventSender>,
}

/// How a live handle can accept parent plain-text messages.
#[derive(Clone, Debug)]
enum MessagingSupport {
    /// Rho runtime: the child session's handle is published once it opens.
    Rho { steering: SteeringSlot },
    /// ACP runtimes: steered into the running turn when the agent supports
    /// `_session/steering`, otherwise delivered as the next `session/prompt`.
    Queued {
        messages: rho_other_agents::cli_runtime::parent_messages::ParentMessageHandle,
    },
}

/// Messaging ports created with the run handle, before the session task starts.
struct RuntimeMessagingPorts {
    messaging: MessagingSupport,
    steering_slot: Option<SteeringSlot>,
    parent_rx: Option<rho_other_agents::cli_runtime::parent_messages::ParentMessageInbox>,
}

impl MessagingSupport {
    /// Decides messaging support and the run's ports together, so the
    /// handle and session task cannot disagree about which path is live.
    fn for_runtime(runtime: &super::agent_binding::BoundRuntime) -> RuntimeMessagingPorts {
        match runtime {
            super::agent_binding::BoundRuntime::ClaudeCli { .. }
            | super::agent_binding::BoundRuntime::Antigravity { .. }
            | super::agent_binding::BoundRuntime::Devin { .. }
            | super::agent_binding::BoundRuntime::Kiro { .. } => {
                let (handle, inbox) =
                    rho_other_agents::cli_runtime::parent_messages::message_channel();
                RuntimeMessagingPorts {
                    messaging: Self::Queued { messages: handle },
                    steering_slot: None,
                    parent_rx: Some(inbox),
                }
            }
            super::agent_binding::BoundRuntime::Rho { .. } => {
                let steering = SteeringSlot::new();
                RuntimeMessagingPorts {
                    messaging: Self::Rho {
                        steering: steering.clone(),
                    },
                    steering_slot: Some(steering),
                    parent_rx: None,
                }
            }
        }
    }
}

#[derive(Clone)]
pub struct AgentRunHandle {
    /// A cancelled follow-up may never have taken over the files.
    previous: Option<tokio::sync::watch::Receiver<RunStatus>>,
    cancellation: RunCancellation,
    status: tokio::sync::watch::Receiver<RunStatus>,
    completion: tokio::sync::watch::Receiver<bool>,
    messaging: MessagingSupport,
    /// Where the run waits for capacity, while it does.
    queue: QueueWatch,
    /// The session the run shows its events under; `None` for a run on
    /// an external runtime that nobody follows.
    session: Option<RunSession>,
}

impl AgentRunHandle {
    pub(crate) fn cancel(&self) {
        self.cancellation.cancel();
    }

    pub(crate) fn status(&self) -> RunStatus {
        self.status.borrow().clone()
    }

    pub(crate) fn is_complete(&self) -> bool {
        *self.completion.borrow()
    }

    pub(crate) async fn wait(&mut self) -> RunStatus {
        while !*self.completion.borrow() {
            if self.completion.changed().await.is_err() {
                break;
            }
        }
        self.status()
    }

    /// Where the run waits for capacity; see [`QueueWatch::place`].
    pub(crate) fn queue(&self) -> QueueWatch {
        self.queue.clone()
    }

    /// The session the run shows its events under: the one a Rho child
    /// saves, or the one a run on an external runtime is recorded under;
    /// `None` for an external run nobody follows.
    pub(crate) fn session(&self) -> Option<&RunSession> {
        self.session.as_ref()
    }

    /// Which run still owns the files when another follow-up is requested.
    pub(crate) fn artifact_writer(&self) -> tokio::sync::watch::Receiver<RunStatus> {
        self.previous
            .as_ref()
            .filter(|rx| rx.has_changed().is_ok())
            .unwrap_or(&self.status)
            .clone()
    }

    /// Clone of the live status watch used while the run is in flight.
    pub(crate) fn clone_status_watch(&self) -> tokio::sync::watch::Receiver<RunStatus> {
        self.status.clone()
    }

    /// Stages a parent message for the next Rho provider turn or CLI child turn.
    pub(crate) async fn message_from_parent(
        &self,
        message: &ValidatedMessage,
    ) -> anyhow::Result<()> {
        match &self.messaging {
            MessagingSupport::Rho { steering } => {
                if self.is_complete() {
                    anyhow::bail!("delegated run has already finished");
                }
                steering.send(message).await
            }
            MessagingSupport::Queued { messages } => {
                if self.is_complete() {
                    anyhow::bail!("delegated run has already finished");
                }
                // Drain frames the body the same way Rho steering does.
                messages
                    .send(message.as_str().to_string())
                    .map_err(|error| anyhow::anyhow!("{error}"))
            }
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn controlled_for_test(
        status: tokio::sync::watch::Receiver<RunStatus>,
        completion: tokio::sync::watch::Receiver<bool>,
        cancellation: RunCancellation,
    ) -> Self {
        let (messages, inbox) = rho_other_agents::cli_runtime::parent_messages::message_channel();
        // No child reads this inbox; parent messages fail closed.
        drop(inbox);
        Self {
            previous: None,
            cancellation,
            status,
            completion,
            messaging: MessagingSupport::Queued { messages },
            queue: QueueWatch::default(),
            session: None,
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn completed_for_test(status: RunStatus) -> Self {
        let (_status_tx, status_rx) = tokio::sync::watch::channel(status);
        let (_completion_tx, completion_rx) = tokio::sync::watch::channel(true);
        let (messages, inbox) = rho_other_agents::cli_runtime::parent_messages::message_channel();
        // Drop the inbox so late parent messages fail closed like a finished run.
        drop(inbox);
        Self {
            previous: None,
            cancellation: RunCancellation::new(),
            status: status_rx,
            completion: completion_rx,
            messaging: MessagingSupport::Queued { messages },
            queue: QueueWatch::default(),
            session: None,
        }
    }
}

impl AgentExecutor {
    /// The workspace runs are spawned in.
    pub(crate) fn cwd(&self) -> &Path {
        &self.cwd
    }

    /// Where a worktree added for a run starts its branch, as the current
    /// config says.
    pub(crate) fn worktree_start(&self) -> crate::worktree::Start {
        crate::worktree::Start::of(
            self.config
                .read()
                .expect("delegated config lock")
                .worktree_from_remote,
        )
    }

    /// An executor whose runs take capacity from `concurrency`: a pool of
    /// their own, or one their host shares (see `subagent_pool`).
    pub(crate) fn new(
        session_host: crate::tools::sdk_registry::SessionHost,
        config: Config,
        config_path: PathBuf,
        cwd: PathBuf,
        concurrency: AgentConcurrency,
        host_input: SubagentHostInputBridge,
        notices: SubagentNoticeBridge,
    ) -> Self {
        Self {
            session_host,
            config: Arc::new(std::sync::RwLock::new(config)),
            config_path,
            cwd,
            concurrency,
            host_input,
            notices,
            approvals: UnattendedApprovals::Alone,
            added_dirs: Arc::default(),
            host_mcp: Arc::default(),
            environment: Default::default(),
        }
    }

    /// Every launch runs in the parent's environment.
    pub(crate) fn with_environment(
        mut self,
        environment: crate::session_environment::SessionEnvironment,
    ) -> Self {
        self.environment = environment;
        self
    }

    /// What answers each Rho child's approvals besides the child itself,
    /// such as a workflow run's approval session or classifier template.
    pub(crate) fn with_approvals(mut self, approvals: UnattendedApprovals) -> Self {
        self.approvals = approvals;
        self
    }

    pub(crate) fn host_input(&self) -> &SubagentHostInputBridge {
        &self.host_input
    }

    pub(crate) fn notices(&self) -> &SubagentNoticeBridge {
        &self.notices
    }

    /// Atomically updates the parent session's provider selection inherited by
    /// future **Rho** runtime delegated agents. A parent that stays on its
    /// auth keeps whether someone chose it, unless it moves to another model
    /// with an auth chosen for that one: renewed credentials choose nothing.
    ///
    /// Claude-cli agents never read this snapshot for spawn: binding copies
    /// Claude model/tools/inherit from the definition only, byte-for-byte.
    pub(crate) fn update_selection(
        &self,
        running_on: ConversationModel,
        reasoning: rho_sdk::ReasoningLevel,
    ) {
        let mut config = self.config.write().expect("delegated config lock");
        let ConversationModel {
            provider,
            model,
            auth,
            auth_origin,
            ..
        } = running_on;
        let stays = config.conversation_model.as_ref().is_some_and(|current| {
            (&current.provider, &current.auth) == (&provider, &auth)
                && (current.model == model || auth_origin == AuthOrigin::Inferred)
        });
        let current = config.run_conversation_on(provider, model, auth);
        if !stays {
            current.auth_origin = auth_origin;
        }
        config.reasoning = reasoning;
    }

    /// Updates the added directories future launches inherit. Already-spawned
    /// agents keep the scope they started with.
    pub(crate) fn update_added_dirs(&self, added_dirs: crate::added_dirs::AddedDirs) {
        *self.added_dirs.write().expect("delegated added dirs lock") = added_dirs;
    }

    /// Updates the host's MCP servers future launches connect.
    pub(crate) fn update_host_mcp(&self, host_mcp: McpConfig) {
        *self.host_mcp.write().expect("delegated host MCP lock") = host_mcp;
    }

    pub(crate) fn update_permission_mode(
        &self,
        mode: rho_other_agents::permission::PermissionMode,
    ) {
        self.config
            .write()
            .expect("delegated config lock")
            .permission_mode = mode;
    }

    /// The mode of the session that starts the runs, as it is now.
    pub(crate) fn launch_permission_mode(&self) -> rho_other_agents::permission::PermissionMode {
        self.config
            .read()
            .expect("delegated config lock")
            .permission_mode
    }

    /// Binds `definition` for a delegated run, with `model_override` in
    /// place of its model when given.
    pub(crate) fn bind_delegated(
        &self,
        definition: Arc<AgentDefinition>,
        model_override: Option<&str>,
    ) -> anyhow::Result<DelegatedBinding> {
        let config = self.config.read().expect("delegated config lock").clone();
        let parent_takes_input = self.host_input.is_bound();
        let bound = AgentBinder::bind_with_credentials(
            definition,
            AgentInvocation {
                role: AgentRole::Delegated,
                // `web_search` is gated after bind against the agent's model.
                available_tools: AgentCapabilities::all_host_tools(),
            },
            &config,
            model_override.map(super::agent_binding::ModelOverride::Reference),
            self.environment.credentials().as_ref(),
        )?;
        Ok(DelegatedBinding {
            bound,
            parent_takes_input,
        })
    }

    pub(crate) fn spawn(&self, request: AgentLaunchRequest) -> anyhow::Result<AgentRunHandle> {
        let DelegatedBinding {
            bound,
            parent_takes_input,
        } = request.binding;
        // Notices share the parent-session binding, not the questionnaire one.
        let notice_target = self
            .notices
            .is_bound()
            .then(|| request.parent_session_id.clone());
        let (session, previous) = match request.conversation {
            ChildConversation::New => (ChildSession::New(rho_sdk::SessionId::new()), None),
            ChildConversation::FollowUp { session, previous } => (
                ChildSession::FollowUp {
                    id: session,
                    // The parent's mode now, which may be narrower than the
                    // one the run it follows up was bound under.
                    ceiling: self
                        .config
                        .read()
                        .expect("delegated config lock")
                        .permission_mode,
                },
                Some(previous),
            ),
        };
        self.spawn_bound(BoundLaunchRequest {
            bound,
            prompt: request.prompt,
            run_id: request.run_id,
            role: SessionRole::Subagent {
                parent: request.parent_session_id,
                parent_workspace: request.parent_workspace,
            },
            workspace: request.workspace,
            persistence: request.persistence,
            output_file: request.output_file,
            parent_takes_input,
            notice_target,
            frozen_cli: None,
            hook_host_labels: rho_sdk::hooks::HookHostLabels::new(),
            session,
            previous,
            events: request.events,
            runtime_children: request.runtime_children,
        })
    }

    /// Starts a workflow node from persisted launch metadata without looking up
    /// or rebinding an agent definition.
    pub(crate) fn spawn_frozen(
        &self,
        request: FrozenAgentLaunchRequest,
    ) -> anyhow::Result<AgentRunHandle> {
        let config = self.config.read().expect("delegated config lock").clone();
        let current_tools = AgentCapabilities::all_host_tools();
        let bound = AgentBinder::bind_frozen(&request.agent, &config, &current_tools)?;
        let (frozen_cli, session) = match request.agent.runtime {
            rho_workflow::AgentRuntime::Rho => {
                let session = request.session.ok_or_else(|| {
                    anyhow::anyhow!("a Rho agent launch has no session to run in")
                })?;
                (None, session)
            }
            // The launch's session is a Rho child's; a run on these runtimes
            // is recorded under a fresh one. `bind_frozen` above already
            // refused a retired runtime.
            rho_workflow::AgentRuntime::ClaudeCli
            | rho_workflow::AgentRuntime::Antigravity
            | rho_workflow::AgentRuntime::Devin
            | rho_workflow::AgentRuntime::Kiro
            | rho_workflow::AgentRuntime::RetiredCursor => (
                // Checked now to fail the node early; `apply_frozen` checks
                // again just before spawn, on the launch's own `PATH`.
                Some(frozen_cli_launch(
                    request.agent,
                    self.environment.current().path().as_deref(),
                )?),
                ChildSession::New(rho_sdk::SessionId::new()),
            ),
        };
        self.spawn_bound(BoundLaunchRequest {
            bound,
            prompt: request.prompt,
            run_id: request.run_id,
            role: SessionRole::WorkflowNode,
            workspace: LaunchWorkspace::Executor,
            // Saved even when a `--no-save` run started the workflow: a
            // workflow run is its own durable record, which its nodes'
            // sessions are part of and `rho workflow` resumes from.
            persistence: SessionPersistence::Saved,
            output_file: request.output_file,
            parent_takes_input: false,
            notice_target: None,
            frozen_cli,
            hook_host_labels: request.hook_host_labels,
            session,
            previous: None,
            events: request.events,
            runtime_children: None,
        })
    }

    fn spawn_bound(&self, request: BoundLaunchRequest) -> anyhow::Result<AgentRunHandle> {
        let BoundLaunchRequest {
            bound,
            prompt,
            run_id,
            role,
            workspace,
            persistence,
            output_file,
            parent_takes_input,
            notice_target,
            frozen_cli,
            hook_host_labels,
            session,
            previous,
            events,
            runtime_children,
        } = request;
        let (cwd, worktree) = match workspace {
            LaunchWorkspace::Executor => (self.cwd.clone(), None),
            LaunchWorkspace::Worktree { worktree, cwd } => (cwd, Some(worktree)),
        };

        let capacity_class = bound.runtime().capacity_class();
        let RuntimeMessagingPorts {
            messaging,
            steering_slot,
            parent_rx,
        } = MessagingSupport::for_runtime(bound.runtime());

        // Joining reserves capacity. Only runs ready to use their files join now.
        let waiting = previous
            .as_ref()
            .is_some_and(|watch| watch.has_changed().is_ok());
        let queued = (!waiting).then(|| self.concurrency.join(capacity_class));
        let queue = queued.as_ref().map(|run| run.watch()).unwrap_or_default();
        // A Rho child writes the session it was given; a run on another
        // runtime keeps its runtime's own, and is recorded under the given
        // one for a host that follows it.
        let (child_session, events, external) = match (bound.rho_config(), events) {
            (Some(_), events) => (Some(RunSession::Rho(session.id().clone())), events, None),
            (None, Some(events)) => {
                let external = ExternalRun {
                    events,
                    session: session.id().clone(),
                    cwd: cwd.clone(),
                    provenance: role.provenance(),
                    run: run_id.clone(),
                    status: output_file.clone(),
                    prompt: prompt.clone(),
                    persistence,
                };
                let child_session = RunSession::External(session.id().clone());
                (Some(child_session), None, Some(external))
            }
            (None, None) => (None, None, None),
        };
        // The run's title counts toward the session it works for, as the
        // run's own usage does; a run nobody delegated keeps it.
        let title_session = role
            .parent()
            .cloned()
            .unwrap_or_else(|| session.id().clone());
        let mut initial = bound.artifact_identity().queued_status();
        initial.parent_session_id = role.parent().map(ToString::to_string);
        initial.worktree = worktree;
        initial.title = previous
            .as_ref()
            .and_then(|watch| watch.borrow().title.clone());
        let previous = previous.filter(|_| waiting);
        if waiting {
            initial.last_activity = Some("waiting for the previous turn to finish saving".into());
        } else {
            subagent::initialize_status(&output_file, &initial)?;
        }
        let (status_tx, status) = tokio::sync::watch::channel(initial);
        let (completion_tx, completion) = tokio::sync::watch::channel(false);
        let cancellation = RunCancellation::new();
        let task_cancellation = cancellation.clone();
        let live_title = std::sync::Arc::new(std::sync::Mutex::new(None));
        let title_config = self.config.read().expect("delegated config lock").clone();
        let added_dirs = self
            .added_dirs
            .read()
            .expect("delegated added dirs lock")
            .clone();
        let host_mcp = self
            .host_mcp
            .read()
            .expect("delegated host MCP lock")
            .clone();
        let config_path = self.config_path.clone();
        let environment = self.environment.of_started();
        let host_input = self.host_input.clone();
        let notices = self.notices.clone();
        let persisted_output = output_file.clone();
        let approvals = self.approvals.clone();
        let session_host = self.session_host;
        let task_steering_slot = steering_slot.clone();
        let task_concurrency = self.concurrency.clone();
        let task_queue = queue.clone();
        // Only the `agent` tool's Claude Code runs are served rho's tools: a
        // workflow node keeps to what its plan froze.
        let served_child = match (&role, bound.runtime(), &messaging) {
            (
                SessionRole::Subagent { .. },
                super::agent_binding::BoundRuntime::ClaudeCli { .. },
                MessagingSupport::Queued { messages },
            ) => Some((bound.clone(), messages.clone(), title_config.clone())),
            _ => None,
        };

        let inherited = previous.clone();
        let task_status_tx = status_tx.clone();
        let title_output = output_file.clone();
        let title_agent_id = bound.id().to_string();
        let title_slot = std::sync::Arc::clone(&live_title);
        let task_live_title = std::sync::Arc::clone(&live_title);
        let task: tokio::task::JoinHandle<anyhow::Result<()>> = tokio::spawn(async move {
            let queued = if let Some(mut previous) = previous {
                // The detached sink and title task both keep the old watch open.
                tokio::select! {
                    () = async { while previous.changed().await.is_ok() {} } => {}
                    () = task_cancellation.cancelled() => {
                        task_status_tx.send_modify(stop_before_execution);
                        return Ok(());
                    }
                }
                task_status_tx.send_modify(|status| {
                    status.last_activity = Some("queued".into());
                    status.title = previous.borrow().title.clone();
                });
                subagent::initialize_status(&output_file, &task_status_tx.borrow())?;
                task_concurrency.join_with_watch(capacity_class, task_queue.clone())
            } else {
                queued.expect("ready runs joined at spawn")
            };
            // Acquire runtime-aware capacity before work starts. Claude runs
            // take Claude capacity first so queued Claude work cannot occupy
            // global permits while waiting on the nested pool; Rho takes only
            // the global pool. Dropping the guard returns every held permit.
            let Some(runtime_permits) = queued.acquire(&task_cancellation).await else {
                task_status_tx.send_modify(stop_before_execution);
                subagent::write_status(&output_file, &task_status_tx.borrow())?;
                return Ok(());
            };
            task_status_tx.send_modify(RunStatus::start_now);
            subagent::write_status(&output_file, &task_status_tx.borrow().clone())?;

            if task_status_tx.borrow().title.is_none() {
                spawn_run_title(
                    TitleRequest {
                        session_host,
                        config: title_config,
                        config_path: config_path.clone(),
                        cwd: cwd.clone(),
                        added_dirs: added_dirs.clone(),
                        environment: environment.clone(),
                        session: title_session,
                        input: crate::title::run_input(&title_agent_id, &prompt),
                    },
                    RunTitleSinks {
                        output_file: title_output,
                        status_tx: task_status_tx.clone(),
                        live_title: title_slot,
                    },
                );
            }

            let started_status = task_status_tx.borrow().clone();
            match bound.into_launch(super::agent_binding::CliRunInputs {
                prompt: rho_other_agents::cli_runtime::CliPrompt::text(prompt.clone()),
                output_file: output_file.clone(),
                cwd: cwd.clone(),
                cancellation: task_cancellation.clone(),
                status_tx: Some(task_status_tx.clone()),
                started_status: Some(started_status),
                // A CLI agent takes the parent's environment as it is
                // now, at launch; a Rho child shares the live one
                // through `environment` (#1659).
                environment: environment.current(),
            }) {
                Launch::External(launch) => {
                    let mut launch = *launch;
                    append_child_communication_contract(launch.system_prompt_mut());
                    let observer = external
                        .map(|run| run.observer(launch.identity(), launch.permission_mode()));
                    let search_path = launch.environment().path();
                    *launch.parent_messages_mut() = parent_rx;
                    let overrides = launch.overrides_mut();
                    overrides.observer = observer;
                    overrides.live_title = Some(std::sync::Arc::clone(&task_live_title));
                    if let Some(frozen) = frozen_cli {
                        apply_frozen(overrides, frozen, search_path);
                    }
                    if let ExternalLaunch::ClaudeCli(mut request) = launch {
                        claude::configure(&mut request, persistence, runtime_children);
                        if let Some((agent, messages, config)) = served_child {
                            let agent_id = request.identity.agent_id.clone();
                            let notices = notice_target.map(|parent_session_id| {
                                Arc::new(DelegatedNoticePoster {
                                    run_id: run_id.clone(),
                                    agent_id: agent_id.clone(),
                                    parent_session_id,
                                    notices,
                                }) as Arc<dyn NoticePoster>
                            });
                            let child = claude::Child {
                                agent,
                                session: session.id().clone(),
                                setup: claude::ChildSetup {
                                    session_host,
                                    config,
                                    config_path,
                                    environment,
                                    added_dirs,
                                    host_mcp,
                                    approvals,
                                },
                                messages,
                                notices,
                                asker: ChildAsker {
                                    run_id,
                                    agent_id,
                                    session: Some(session.id().clone()),
                                },
                                parent: parent_takes_input.then_some(host_input),
                                slot: claude::Slot {
                                    held: Some(runtime_permits),
                                    concurrency: task_concurrency,
                                    queue: task_queue,
                                },
                            };
                            return child.run(request).await;
                        }
                        return rho_other_agents::claude_runtime::session::run_session(request)
                            .await;
                    }
                    launch.run().await
                }
                Launch::Rho(bound) => {
                    let agent_id = bound.id().to_string();
                    let slot =
                        Arc::new(RunSlot::new(runtime_permits, &task_concurrency, task_queue));
                    let parent_input = parent_takes_input.then(|| ParentInput {
                        bridge: host_input,
                        asker: ChildAsker {
                            run_id: run_id.clone(),
                            agent_id: agent_id.clone(),
                            session: Some(session.id().clone()),
                        },
                        slot: Arc::clone(&slot),
                    });
                    let notices = notice_target.map(|parent_session_id| {
                        Arc::new(DelegatedNoticePoster {
                            run_id,
                            agent_id,
                            parent_session_id,
                            notices,
                        }) as Arc<dyn NoticePoster>
                    });
                    let ran = headless_host::run_child(ChildRun {
                        session_host,
                        bound,
                        config_path,
                        cwd,
                        prompt,
                        output_file,
                        role,
                        persistence,
                        parent_input,
                        slot: Arc::clone(&slot),
                        notices,
                        steering_slot: task_steering_slot,
                        cancellation: task_cancellation,
                        status_tx: task_status_tx,
                        live_title: task_live_title,
                        hook_host_labels,
                        approvals,
                        session,
                        added_dirs,
                        host_mcp,
                        environment,
                        events,
                    })
                    .await;
                    // Explicitly: the runtime's tasks may hold the slot past
                    // the run's end.
                    slot.release();
                    ran
                }
            }
        });

        tokio::spawn(async move {
            let failure = match task.await {
                Ok(Ok(())) => None,
                Ok(Err(error)) => Some(format!("delegated agent failed: {error:#}")),
                Err(error) if error.is_panic() => Some("delegated agent task panicked".into()),
                Err(error) => Some(format!("delegated agent task failed to join: {error}")),
            };
            // Completion must imply a terminal status, even if a successful
            // runtime forgot to finalize its status sink. Parent waiters rely
            // on that invariant to drain this handle rather than wake forever.
            // Edited in place, under the channel's lock, so a title the
            // title task lands meanwhile is kept.
            let mut finished = None;
            status_tx.send_if_modified(|status| {
                if status.state.is_terminal() {
                    return false;
                }
                status.state = RunState::Error;
                status.error = Some(failure.unwrap_or_else(|| {
                    "delegated agent finished without a terminal status".into()
                }));
                status.mark_finished_now();
                finished = Some(status.clone());
                true
            });
            if let Some(finished) = finished {
                let _ = subagent::write_status(&persisted_output, &finished);
            }
            // Close the live window so late parent messages fail closed.
            if let Some(slot) = steering_slot {
                slot.clear();
            }
            let _delivery = super::notification_delivery::lock();
            completion_tx.send_replace(true);
        });

        Ok(AgentRunHandle {
            previous: inherited,
            cancellation,
            status,
            completion,
            queue,
            session: child_session,
            messaging,
        })
    }
}

fn stop_before_execution(status: &mut RunStatus) {
    status.state = RunState::Stopped;
    status.last_activity = Some("cancelled before execution".into());
    status.mark_finished_now();
}

struct BoundLaunchRequest {
    bound: super::agent_binding::BoundAgent,
    prompt: String,
    run_id: String,
    /// A subagent with its parent, or a workflow node.
    role: SessionRole,
    workspace: LaunchWorkspace,
    /// Whether the child's session is saved: a Rho runtime child's session
    /// file, or a Claude child's Claude session. Antigravity has no unsaved
    /// session, so its children keep theirs either way.
    persistence: SessionPersistence,
    output_file: PathBuf,
    /// Whether a parent session takes this child's requests.
    parent_takes_input: bool,
    /// Parent session that can receive this child's notices, when one is
    /// listening. `None` withholds both child notice tools.
    notice_target: Option<rho_sdk::SessionId>,
    frozen_cli: Option<FrozenCliLaunch>,
    hook_host_labels: rho_sdk::hooks::HookHostLabels,
    /// The session a Rho runtime child runs in, and another runtime's run
    /// is recorded under.
    session: ChildSession,
    previous: Option<tokio::sync::watch::Receiver<RunStatus>>,
    /// Where the child sends its session's events.
    events: Option<ChildEventSender>,
    /// Where the children its agent starts on its own are recorded, if
    /// anywhere (see [`AgentLaunchRequest::runtime_children`]).
    runtime_children: Option<RecordedChildren>,
}

/// External runtimes receive the same child contract as delegated Rho sessions.
fn append_child_communication_contract(prompt: &mut rho_other_agents::prompt_policy::PromptPolicy) {
    let (rho_other_agents::prompt_policy::PromptPolicy::Extend(text)
    | rho_other_agents::prompt_policy::PromptPolicy::Replace(text)) = prompt;
    if !text.is_empty() {
        text.push_str("\n\n");
    }
    text.push_str(super::subagent_messaging::CHILD_COMMUNICATION_CONTRACT);
}

/// Posts a delegated child's notices to the parent session that started it.
struct DelegatedNoticePoster {
    run_id: String,
    agent_id: String,
    parent_session_id: rho_sdk::SessionId,
    notices: SubagentNoticeBridge,
}

impl NoticePoster for DelegatedNoticePoster {
    fn post(
        &self,
        message: ValidatedMessage,
        delivery: super::subagent_messaging::NoticeDelivery,
    ) -> Result<(), NoticePostError> {
        self.notices.post(SubagentNotice {
            acknowledged: Default::default(),
            run_id: self.run_id.clone(),
            agent_id: self.agent_id.clone(),
            parent_session_id: self.parent_session_id.clone(),
            message: message.into_string(),
            delivery,
        })
    }
}

struct RunTitleSinks {
    output_file: PathBuf,
    status_tx: tokio::sync::watch::Sender<RunStatus>,
    live_title: rho_other_agents::run_artifacts::LiveRunTitle,
}

/// Names a run from `request`, beside the run, into `sinks`. A title that
/// fails leaves the run unnamed.
fn spawn_run_title(request: TitleRequest, sinks: RunTitleSinks) {
    tokio::spawn(async move {
        let title = match generate_title(request).await {
            Ok(title) => title,
            Err(error) => {
                tracing::warn!(target: "rho_coding_agent::app::agent_executor", error = %format!("{error:#}"), "could not title delegated run");
                return;
            }
        };
        {
            let mut slot = sinks
                .live_title
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if slot.is_none() {
                *slot = Some(title.clone());
            }
        }
        sinks.status_tx.send_modify(|status| {
            if status.title.is_none() {
                status.title = Some(title.clone());
            }
        });
        let _ = subagent::apply_generated_title(&sinks.output_file, &title);
    });
}

#[cfg(test)]
#[path = "agent_executor_tests.rs"]
mod tests;
