//! Workflow run composition: hosts, execute/spawn, and drive selection.

use std::{
    io::{self, Write},
    path::PathBuf,
    sync::Arc,
};

use rho_sdk::{
    ApprovalDecision, ApprovalFuture, ApprovalHandler, ApprovalRequest, ApprovalSession,
    CapabilityOperation, ProviderRequestUsageRecording, ToolHost, Workspace,
};

use crate::{
    app::{
        agent_executor::AgentExecutor,
        config_repository::ConfigRepository,
        policy::AppPolicy,
        session_runtime::UnattendedApprovals,
        subagent_host_input::SubagentHostInputBridge,
        subagent_pool::{StartedWorkflow, SubagentPool, WorkflowEnd},
    },
    config::Config,
    permission_classifier_handler::ClassifierApprovalHandler,
    permission_policy::{remember_allowed_workspace_writes, tool_workspace, SessionWriteLog},
    session_environment::SessionEnvironment,
    tools::workflow_tracker::WorkflowRunTracker,
};
use rho_other_agents::permission::PermissionMode;
use rho_workflow::driver::RecoveryDecision;
use rho_workflow::driver::RuntimeError;
use rho_workflow::driver::RuntimeSecurity;
use rho_workflow::driver::WorkflowNodeExecutor;
use rho_workflow::driver::WorkflowObservation;
use rho_workflow::driver::WorkflowRunner;
use rho_workflow::{ResolvedNode, RunId, StoredRun, WorkflowOutcome};

#[path = "agent.rs"]
mod agent;
#[path = "command.rs"]
mod command;

use self::{
    agent::WorkflowAgentExecutor,
    command::{CommandHostFactory, WorkflowCommandExecutor},
};
struct TerminalWorkflowApprovals {
    interactive: bool,
}

impl ApprovalHandler for TerminalWorkflowApprovals {
    fn request<'a>(&'a self, request: ApprovalRequest) -> ApprovalFuture<'a> {
        if !self.interactive {
            return Box::pin(std::future::ready(ApprovalDecision::Deny {
                reason: "workflow capability approval requires an interactive terminal".into(),
            }));
        }
        Box::pin(async move {
            tokio::task::spawn_blocking(move || prompt_for_capability(request))
                .await
                .unwrap_or_else(|error| ApprovalDecision::Deny {
                    reason: format!("workflow approval prompt failed: {error}"),
                })
        })
    }
}

pub(in crate::app) enum WorkflowApprovalMode {
    InteractiveTerminal {
        can_prompt: bool,
        usage_recording: ProviderRequestUsageRecording,
    },
    NonInteractive {
        usage_recording: ProviderRequestUsageRecording,
    },
}

impl WorkflowApprovalMode {
    pub(in crate::app) fn interactive_terminal(
        can_prompt: bool,
        usage_recording: ProviderRequestUsageRecording,
    ) -> Self {
        Self::InteractiveTerminal {
            can_prompt,
            usage_recording,
        }
    }

    fn non_interactive(usage_recording: ProviderRequestUsageRecording) -> Self {
        Self::NonInteractive { usage_recording }
    }

    fn can_prompt(&self) -> bool {
        matches!(
            self,
            Self::InteractiveTerminal {
                can_prompt: true,
                ..
            }
        )
    }

    fn usage_recording(&self) -> ProviderRequestUsageRecording {
        match self {
            Self::InteractiveTerminal {
                usage_recording, ..
            }
            | Self::NonInteractive { usage_recording } => usage_recording.clone(),
        }
    }
}

struct WorkflowApprovalChannel {
    session: ApprovalSession,
    classifier: Option<Arc<ClassifierApprovalHandler>>,
}

fn prompt_for_capability(request: ApprovalRequest) -> ApprovalDecision {
    eprintln!(
        "workflow requests {} capability from {:?}",
        request.capability().kind().label(),
        request.capability().source()
    );
    match request.capability().operation() {
        CapabilityOperation::ReadPath { path, scope } => {
            eprintln!("read path: {} ({scope:?})", path.display());
        }
        CapabilityOperation::WritePath { path, scope } => {
            eprintln!("write path: {} ({scope:?})", path.display());
        }
        CapabilityOperation::ExecuteProcess(process) => {
            eprintln!(
                "working directory: {}",
                process.working_directory().display()
            );
            eprintln!(
                "executable: {}",
                process.invocation().executable_path().display()
            );
            eprintln!("arguments: {:?}", process.invocation().arguments());
            eprintln!("environment: {:?}", process.environment());
            eprintln!("output limits: {:?}", process.output_limits());
        }
        operation => eprintln!("capability details: {operation:?}"),
    }
    if !request.reason().is_empty() {
        eprintln!("reason: {}", request.reason());
    }
    eprint!("allow [o]nce, allow for [s]ession, or [d]eny? ");
    if io::stderr().flush().is_err() {
        return ApprovalDecision::Deny {
            reason: "workflow approval prompt could not write to the terminal".into(),
        };
    }
    let mut answer = String::new();
    if io::stdin().read_line(&mut answer).is_err() {
        return ApprovalDecision::Deny {
            reason: "workflow approval prompt could not read from the terminal".into(),
        };
    }
    match answer.trim().to_ascii_lowercase().as_str() {
        "o" | "once" => ApprovalDecision::AllowOnce,
        "s" | "session" => ApprovalDecision::AllowForSession,
        _ => ApprovalDecision::Deny {
            reason: "workflow capability denied by user".into(),
        },
    }
}

fn workflow_approval_channel(
    config: &Config,
    permission_mode: PermissionMode,
    workspace_path: PathBuf,
    approval_mode: WorkflowApprovalMode,
    session_writes: SessionWriteLog,
    credentials: Arc<dyn rho_providers::credentials::CredentialStore>,
    secrets: crate::session_environment::SecretsView,
) -> anyhow::Result<WorkflowApprovalChannel> {
    let (handler, classifier): (Arc<dyn ApprovalHandler>, _) = match permission_mode {
        PermissionMode::Auto => {
            crate::app::session_runtime::ensure_auto_classifier_model(
                config,
                credentials.as_ref(),
            )?;
            let human = approval_mode.can_prompt().then(|| {
                Arc::new(TerminalWorkflowApprovals { interactive: true })
                    as Arc<dyn ApprovalHandler>
            });
            let classifier = ClassifierApprovalHandler::shared(
                config.clone(),
                workspace_path,
                approval_mode.usage_recording(),
                credentials,
                secrets,
                human,
                Some(session_writes.clone()),
            );
            (classifier.clone(), Some(classifier))
        }
        PermissionMode::AllowEdits
        | PermissionMode::Supervised
        | PermissionMode::Bypass
        | PermissionMode::Plan => (
            Arc::new(TerminalWorkflowApprovals {
                interactive: approval_mode.can_prompt(),
            }),
            None,
        ),
    };
    let handler = match permission_mode {
        PermissionMode::AllowEdits => remember_allowed_workspace_writes(
            handler,
            session_writes,
            crate::permission_policy::WriteAuthority::Human,
        ),
        _ => handler,
    };
    Ok(WorkflowApprovalChannel {
        session: ApprovalSession::from_shared(handler),
        classifier,
    })
}

struct WorkflowCommandHosts {
    workspace: Workspace,
    policy: AppPolicy,
    approvals: ApprovalSession,
    hooks: Option<crate::hooks::HookPipeline>,
}

impl CommandHostFactory for WorkflowCommandHosts {
    fn create(
        &self,
        tool: crate::tools::process::WorkflowCommandTool,
        labels: rho_sdk::hooks::HookHostLabels,
    ) -> Result<ToolHost, RuntimeError> {
        let mut builder = ToolHost::builder()
            .tool(tool)
            .workspace(self.workspace.clone())
            .workspace_policy(self.policy.clone())
            .approval_session(self.approvals.clone())
            .hook_host_labels(labels);
        if let Some(hooks) = &self.hooks {
            builder = hooks.attach_tool_host(builder);
        }
        builder
            .build()
            .map_err(|error| RuntimeError::Executor(error.to_string()))
    }
}

/// Where a background run is driven from, and who hears how it went.
pub(crate) struct BackgroundRun {
    pub(crate) live_tools: crate::tools::sdk_registry::LiveTools,
    /// The workspace the run was planned in.
    pub(crate) cwd: PathBuf,
    /// The config the run settles its agents against; `None` for the
    /// default config.
    pub(crate) config_path: Option<PathBuf>,
    /// The starting session's pool, which the run's agent nodes share. A
    /// shared pool's observer hears of the run and says where its nodes run.
    pub(crate) pool: SubagentPool,
    /// Delivers the run's completion to the starting session.
    pub(crate) tracker: WorkflowRunTracker,
    /// The environment the run's hooks, agent nodes, and commands run in
    /// (#1659), with its project trust (#1779): the starting session's when
    /// it started or resumed the run, the snapshot planning or the resume
    /// recheck used. Later prompts do not change it. It is never saved, so
    /// a run resumed later takes the environment of whatever resumes it.
    pub(crate) environment: SessionEnvironment,
}

/// Starts a workflow run on a detached task and returns immediately.
///
/// The caller keeps chatting or returns a tool result while the run continues.
/// Inspect progress with status; stop it with cancel. The owner process must
/// stay alive for the run to make progress. The starting session receives a
/// completion notification through `background.tracker` after the driver
/// finishes.
pub(crate) async fn spawn_background_run(
    run: StoredRun,
    recovery: RecoveryDecision,
    background: BackgroundRun,
) -> anyhow::Result<StoredRun> {
    let BackgroundRun {
        live_tools,
        cwd,
        config_path,
        pool,
        tracker,
        environment,
    } = background;
    let run_id = run.manifest.run_id;
    tracker.update_from_stored(&run);
    let (nodes, end) = pool.host_workflow(StartedWorkflow {
        run_id,
        workspace: cwd.clone(),
    });
    let runtime = match WorkflowRuntime::build(
        live_tools,
        &run,
        &cwd,
        config_path,
        WorkflowApprovalMode::non_interactive(crate::usage::default_recording().await),
        nodes,
        environment,
    ) {
        Ok(runtime) => runtime,
        Err(error) => {
            // The tracker's notice reaches the model, so it keeps the top
            // message; the full chain, which can name paths, goes only to
            // the host following the run.
            tracker.mark_failed(&run_id.to_string(), error.to_string());
            if let Some(end) = end {
                // The host may already have stopped following the run.
                let _ = end.send(WorkflowEnd::Failed(format!("{error:#}")));
            }
            return Err(error);
        }
    };
    let runner = Arc::clone(&runtime.runner);
    tracker.bind_driver(&run_id.to_string(), runner.cancellation_token());
    let custom_providers = runtime.custom_providers.clone();
    tokio::spawn(async move {
        rho_providers::provider::scope_custom_openai_compatible_providers(
            custom_providers,
            async move {
                let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();
                let forward_events = async {
                    while let Some(event) = event_rx.recv().await {
                        tracker.record_event(&run_id.to_string(), &event);
                    }
                };
                let (result, ()) = tokio::join!(
                    runner.drive(run_id, recovery, Some(event_tx)),
                    forward_events,
                );
                drop(runner);
                runtime.shutdown().await;
                match &result {
                    Ok(final_run) => tracker.mark_finished_from_stored(final_run),
                    Err(error) => tracker.mark_failed(&run_id.to_string(), error.to_string()),
                }
                let ended = drive_end(&result);
                log_drive_end(run_id, &ended);
                if let Some(end) = end {
                    // The host may already have stopped following the run.
                    let _ = end.send(ended);
                }
            },
        )
        .await;
    });
    // Return the pre-spawn snapshot immediately. Progress is eventually consistent
    // via status / watch / automatic completion notification.
    Ok(run)
}

/// Logs how background run `run_id` ended: a run that failed, was denied or
/// blocked logs as failed with its outcome, not as completed (#1736).
fn log_drive_end(run_id: RunId, end: &WorkflowEnd) {
    match end {
        WorkflowEnd::Completed => {
            tracing::info!(target: "rho_coding_agent::app::workflow_cli::runtime", %run_id, "background workflow completed")
        }
        WorkflowEnd::Cancelled => {
            tracing::info!(target: "rho_coding_agent::app::workflow_cli::runtime", %run_id, "background workflow cancelled")
        }
        WorkflowEnd::Failed(reason) => {
            tracing::warn!(target: "rho_coding_agent::app::workflow_cli::runtime", %run_id, error = %reason, "background workflow failed")
        }
    }
}

/// How a drive that returned `result` ended, for the host following it.
fn drive_end(result: &Result<StoredRun, RuntimeError>) -> WorkflowEnd {
    match result {
        Ok(run) => run_end(run),
        Err(error) => WorkflowEnd::Failed(error.to_string()),
    }
}

/// How `run` ended, by the outcome it saved.
pub(in crate::app) fn run_end(run: &StoredRun) -> WorkflowEnd {
    let state = &run.state.state;
    match state.outcome() {
        Some(WorkflowOutcome::Success) => WorkflowEnd::Completed,
        Some(WorkflowOutcome::Cancellation) => WorkflowEnd::Cancelled,
        Some(
            outcome @ (WorkflowOutcome::Failure
            | WorkflowOutcome::Denial
            | WorkflowOutcome::Blocked),
        ) => WorkflowEnd::Failed(format!("the workflow run ended with {}", outcome.as_str())),
        None => WorkflowEnd::Failed(format!(
            "the workflow run stopped in state {}",
            state.lifecycle.as_str()
        )),
    }
}

pub(in crate::app) struct WorkflowRuntime {
    pub(in crate::app) runner: Arc<WorkflowRunner>,
    command_executor: Arc<dyn WorkflowNodeExecutor<rho_workflow::driver::CommandInvocation>>,
    hosts: Arc<WorkflowCommandHosts>,
    pub(in crate::app) permission_mode: rho_other_agents::permission::PermissionMode,
    pub(in crate::app) custom_providers: std::sync::Arc<[String]>,
}

impl WorkflowRuntime {
    /// The runtime that drives `run`, planned in `cwd`, its agent nodes
    /// taking capacity from `nodes` and all its children running in
    /// `environment`.
    pub(in crate::app) fn build(
        live_tools: crate::tools::sdk_registry::LiveTools,
        run: &StoredRun,
        cwd: &std::path::Path,
        config_path: Option<std::path::PathBuf>,
        approval_mode: WorkflowApprovalMode,
        nodes: SubagentPool,
        // The run's own handle, which nothing replaces: its command
        // executables, their `#!/usr/bin/env` interpreters, and CLI agent
        // binaries were frozen on one `PATH`, and must verify on that `PATH`
        // when each node starts, not on whichever client prompted the
        // session since (#1659).
        environment: SessionEnvironment,
    ) -> anyhow::Result<Self> {
        let environment = environment.of_started();
        let cwd = cwd.canonicalize()?;
        let repository = ConfigRepository::new(config_path);
        let config_path = repository.absolute_path()?;
        let mut config = repository.load()?;
        let custom_providers = config.providers.intern_names()?;
        let _scope =
            rho_providers::provider::CustomProviderThreadScope::enter(custom_providers.clone());
        let permission_mode = effective_permission_mode(run, config.permission_mode)?;
        config.permission_mode = permission_mode;
        let session_writes = SessionWriteLog::default();
        let approvals = workflow_approval_channel(
            &config,
            permission_mode,
            cwd.clone(),
            approval_mode,
            session_writes.clone(),
            environment.credentials(),
            environment.secrets_view(),
        )?;
        let needs_provider_credentials = run.graph.resolved_nodes.values().any(|node| {
            matches!(
                node,
                ResolvedNode::Agent(agent)
                    if agent.runtime == rho_workflow::AgentRuntime::Rho
            )
        });
        if needs_provider_credentials {
            crate::credential_store::initialize_from_config(&mut config, &config_path)?;
        }
        let workspace = tool_workspace(
            permission_mode,
            Workspace::new(&cwd)?.with_unrestricted_file_access(),
        );
        let hooks = crate::hooks::start_for_cwd(&cwd, environment.clone())?;
        let hook_engine = hooks.as_ref().map(|pipeline| Arc::clone(pipeline.engine()));
        let command_classifier = approvals
            .classifier
            .as_ref()
            .map(ClassifierApprovalHandler::isolate);
        let command_approvals = match &command_classifier {
            // Commands get an isolated streak counter so agent denials cannot
            // escalate command approvals (and vice versa).
            Some(handler) => ApprovalSession::from_shared(handler.clone()),
            None => approvals.session.clone(),
        };
        let hosts = Arc::new(WorkflowCommandHosts {
            workspace,
            policy: AppPolicy::for_mode(
                permission_mode,
                session_writes,
                environment.current().path(),
                /*channel*/ None,
            ),
            approvals: command_approvals,
            hooks,
        });
        let agent_approvals = match approvals.classifier.clone() {
            Some(classifier) => UnattendedApprovals::ClassifierTemplate(classifier),
            None => UnattendedApprovals::Inherited(approvals.session),
        };
        let (concurrency, observer) = nodes.into_parts(config.agent_concurrency);
        let app_agent_executor = Arc::new(
            AgentExecutor::new(
                live_tools,
                config.clone(),
                config_path,
                cwd.clone(),
                concurrency,
                SubagentHostInputBridge::new(),
                crate::app::subagent_messaging::SubagentNoticeBridge::new(),
            )
            .with_approvals(agent_approvals)
            // Agent nodes run in the run's environment.
            .with_environment(environment.clone()),
        );
        let agent_executor: Arc<dyn WorkflowNodeExecutor<rho_workflow::driver::AgentInvocation>> =
            Arc::new(WorkflowAgentExecutor::new(
                app_agent_executor,
                observer,
                custom_providers.clone(),
            ));
        let command_executor: Arc<
            dyn WorkflowNodeExecutor<rho_workflow::driver::CommandInvocation>,
        > = Arc::new(WorkflowCommandExecutor::new(
            environment.process(),
            Arc::clone(&hosts) as Arc<dyn CommandHostFactory>,
            custom_providers.clone(),
        ));
        let security = RuntimeSecurity {
            project_trusted: environment.project_trust().agents.is_trusted(),
            project_plugins_trusted: environment.project_trust().plugins.is_trusted(),
        };
        let runner = WorkflowRunner::new(
            rho_other_agents::paths::rho_dir()?,
            cwd,
            security,
            agent_executor,
            Arc::clone(&command_executor),
        );
        let runner = attach_workflow_hooks(runner, hook_engine);
        Ok(Self {
            runner: Arc::new(runner),
            command_executor,
            hosts,
            permission_mode,
            custom_providers,
        })
    }

    pub(in crate::app) async fn shutdown(self) {
        drop(self.runner);
        drop(self.command_executor);
        match Arc::try_unwrap(self.hosts) {
            Ok(hosts) => {
                if let Some(hooks) = hosts.hooks {
                    hooks.shutdown(crate::hooks::DRAIN_GRACE).await;
                }
            }
            Err(_) => {
                tracing::warn!(target: "rho_coding_agent::app::workflow_cli::runtime", "workflow command hosts remained shared at shutdown")
            }
        }
    }
}

fn attach_workflow_hooks(
    runner: WorkflowRunner,
    engine: Option<Arc<crate::hooks::HookEngine>>,
) -> WorkflowRunner {
    let Some(engine) = engine else {
        return runner;
    };
    runner.with_observer(move |run_id, digest, observation| {
        let id = run_id.to_string();
        let digest = &digest.0;
        match observation {
            WorkflowObservation::Started => engine.observe_workflow_started(&id, digest),
            WorkflowObservation::NodeStarted { node, attempt } => {
                engine.observe_workflow_node_started(&id, digest, &node.to_string(), attempt.get())
            }
            WorkflowObservation::NodeFinished {
                node,
                attempt,
                outcome,
                duration,
                artifacts,
            } => engine.observe_workflow_node_finished(crate::hooks::WorkflowNodeFinished {
                workflow_run_id: &id,
                plan_digest: digest,
                node_id: &node.to_string(),
                attempt: attempt.get(),
                outcome: &outcome,
                duration,
                artifacts,
            }),
            WorkflowObservation::Completed { duration } => {
                engine.observe_workflow_completed(&id, digest, duration, &[])
            }
            WorkflowObservation::Cancelled { duration } => {
                engine.observe_workflow_cancelled(&id, digest, duration, &[])
            }
            WorkflowObservation::Failed { outcome, duration } => {
                engine.observe_workflow_failed(&id, digest, &outcome, duration, &[])
            }
        }
    })
}

fn effective_permission_mode(
    run: &StoredRun,
    current: rho_other_agents::permission::PermissionMode,
) -> anyhow::Result<rho_other_agents::permission::PermissionMode> {
    effective_permission_mode_for(
        current,
        run.graph
            .resolved_nodes
            .values()
            .filter_map(|node| match node {
                ResolvedNode::Agent(agent) => Some(agent.permission_ceiling.as_str()),
                ResolvedNode::Command(_) => None,
            }),
    )
}

pub(super) fn effective_permission_mode_for<'a>(
    current: rho_other_agents::permission::PermissionMode,
    frozen_ceilings: impl IntoIterator<Item = &'a str>,
) -> anyhow::Result<rho_other_agents::permission::PermissionMode> {
    let mut effective = current;
    for frozen in frozen_ceilings {
        let frozen = frozen.parse().map_err(|error| {
            anyhow::anyhow!("frozen workflow permission ceiling is invalid: {error}")
        })?;
        effective = crate::app::agent_binding::narrower_permission_mode(frozen, effective);
    }
    Ok(effective)
}

#[cfg(test)]
#[path = "runtime_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "hook_attachment_tests.rs"]
mod hook_attachment_tests;
