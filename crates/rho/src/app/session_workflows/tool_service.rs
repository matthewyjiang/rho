use std::{
    collections::BTreeMap,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
};

use rho_sdk::{
    tool::{ToolContext, ToolError, ToolErrorKind},
    CapabilityRequest, CapabilitySource, PathScope, ProcessEnvironment, ProcessExecution,
    ProcessInvocation, ProcessOutputLimits,
};

use crate::{
    agent::AgentCapabilities,
    app::subagent_pool::SubagentPool,
    session_environment::SessionEnvironment,
    tools::{
        workflow::{
            WorkflowArtifactSummary, WorkflowCancellationStateSummary, WorkflowDiagnosticSummary,
            WorkflowNodeSummary, WorkflowToolRequest, WorkflowToolResult, WorkflowToolService,
        },
        workflow_tracker::WorkflowRunTracker,
    },
};
use rho_workflow::driver::RecoveryDecision;
use rho_workflow::{
    InputName, NodeState, PlanningLimits, RunLifecycle, SourceBytes, SourceCollector, StoredRun,
    WorkflowError, WorkflowResult, WorkflowValue,
};

use super::{
    diagnostics::diagnostic_for_model_error, ops::WorkflowOps, plan_host::AuthorizedPlanHost,
    runtime,
};

mod capabilities;

/// The `workflow` tool of a session in `cwd`, whose runs' agent nodes share
/// the session's subagent `pool` and whose runs take the session's
/// `environment` as it is when they start or resume.
pub(in crate::app) fn workflow_tool_service(
    live_tools: crate::tools::sdk_registry::LiveTools,
    cwd: PathBuf,
    config_path: Option<PathBuf>,
    tracker: WorkflowRunTracker,
    pool: SubagentPool,
    environment: SessionEnvironment,
) -> Arc<dyn WorkflowToolService> {
    Arc::new(AppWorkflowToolService {
        live_tools,
        cwd,
        config_path,
        tracker,
        pool,
        environment,
    })
}

struct AppWorkflowToolService {
    live_tools: crate::tools::sdk_registry::LiveTools,
    cwd: PathBuf,
    config_path: Option<PathBuf>,
    tracker: WorkflowRunTracker,
    pool: SubagentPool,
    /// The session's environment (#1659). Each request takes one snapshot:
    /// planning finds bare executables on its `PATH`, and the run the
    /// request starts or resumes keeps it.
    environment: SessionEnvironment,
}

impl WorkflowToolService for AppWorkflowToolService {
    fn prepare(&self, request: &WorkflowToolRequest) -> Result<Vec<CapabilityRequest>, ToolError> {
        self.capabilities_for(request)
            .map_err(model_workflow_tool_error)
    }

    fn execute<'a>(
        &'a self,
        request: WorkflowToolRequest,
        context: &'a ToolContext,
    ) -> Pin<Box<dyn Future<Output = Result<WorkflowToolResult, ToolError>> + Send + 'a>> {
        Box::pin(async move { self.execute_request(request, context).await })
    }
}

impl AppWorkflowToolService {
    fn capabilities_for(
        &self,
        request: &WorkflowToolRequest,
    ) -> anyhow::Result<Vec<CapabilityRequest>> {
        let rho_home = rho_other_agents::paths::rho_dir()?;
        let executable = std::env::current_exe()?;
        self.capabilities_for_paths(
            request,
            &rho_home,
            rho_other_agents::paths::home_dir().as_deref(),
            &executable,
            self.environment.project_trust().agents.is_trusted(),
        )
    }

    fn capabilities_for_paths(
        &self,
        request: &WorkflowToolRequest,
        rho_home: &Path,
        home: Option<&Path>,
        executable: &Path,
        project_agents_trusted: bool,
    ) -> anyhow::Result<Vec<CapabilityRequest>> {
        let source = || CapabilitySource::built_in_tool("workflow");
        let layout = rho_workflow::WorkflowLayout::new(rho_home);
        let plans = layout.plans();
        let runs = layout.runs();
        let capabilities = match request {
            WorkflowToolRequest::Validate { file, .. }
            | WorkflowToolRequest::Plan { file, .. }
            | WorkflowToolRequest::Start { file, .. } => {
                let mut requests =
                    self.planning_read_capabilities(file, rho_home, home, project_agents_trusted)?;
                requests.push(CapabilityRequest::process(
                    self.planner_process_request(executable)?,
                    source(),
                ));
                if matches!(
                    request,
                    WorkflowToolRequest::Plan { .. } | WorkflowToolRequest::Start { .. }
                ) {
                    requests.push(CapabilityRequest::write_path(
                        plans,
                        PathScope::UnrestrictedFilesystem,
                        source(),
                    ));
                }
                if matches!(request, WorkflowToolRequest::Start { .. }) {
                    requests.push(CapabilityRequest::write_path(
                        runs,
                        PathScope::UnrestrictedFilesystem,
                        source(),
                    ));
                }
                requests
            }
            WorkflowToolRequest::Run { plan_id } => vec![
                CapabilityRequest::read_path(
                    durable_id_path(&plans, plan_id),
                    PathScope::UnrestrictedFilesystem,
                    source(),
                ),
                CapabilityRequest::write_path(runs, PathScope::UnrestrictedFilesystem, source()),
            ],
            WorkflowToolRequest::Status { run_id } => vec![CapabilityRequest::read_path(
                durable_id_path(&runs, run_id),
                PathScope::UnrestrictedFilesystem,
                source(),
            )],
            WorkflowToolRequest::Cancel { run_id } => {
                let run = durable_id_path(&runs, run_id);
                vec![
                    CapabilityRequest::read_path(
                        run.clone(),
                        PathScope::UnrestrictedFilesystem,
                        source(),
                    ),
                    CapabilityRequest::write_path(
                        run.join("cancel.request"),
                        PathScope::UnrestrictedFilesystem,
                        source(),
                    ),
                ]
            }
            WorkflowToolRequest::Resume { run_id, .. } => {
                let run = durable_id_path(&runs, run_id);
                vec![
                    CapabilityRequest::read_path(
                        run.clone(),
                        PathScope::UnrestrictedFilesystem,
                        source(),
                    ),
                    CapabilityRequest::write_path(run, PathScope::UnrestrictedFilesystem, source()),
                ]
            }
        };
        Ok(capabilities)
    }

    fn planning_read_capabilities(
        &self,
        file: &str,
        rho_home: &Path,
        home: Option<&Path>,
        project_agents_trusted: bool,
    ) -> anyhow::Result<Vec<CapabilityRequest>> {
        let source = || CapabilitySource::built_in_tool("workflow");
        let config = self.config_request_path(rho_home);
        let mut requests = vec![
            CapabilityRequest::read_path(
                self.source_request_path(file)?,
                PathScope::PrimaryWorkspace,
                source(),
            ),
            CapabilityRequest::read_path(config.clone(), path_scope(&self.cwd, &config), source()),
        ];
        for path in agent_catalog_roots_for(&self.cwd, home, project_agents_trusted) {
            let scope = path_scope(&self.cwd, &path);
            requests.push(CapabilityRequest::read_path(path, scope, source()));
        }
        let workflow_agents = crate::agent::workflow_local_agents_root(Path::new(file));
        let workflow_agents = if workflow_agents.is_absolute() {
            workflow_agents
        } else {
            self.cwd.join(workflow_agents)
        };
        requests.push(CapabilityRequest::read_path(
            workflow_agents,
            PathScope::PrimaryWorkspace,
            source(),
        ));
        Ok(requests)
    }

    fn config_request_path(&self, rho_home: &Path) -> PathBuf {
        match &self.config_path {
            Some(path) if path.is_absolute() => path.clone(),
            Some(path) => self.cwd.join(path),
            None => crate::paths::user_config_toml(rho_home),
        }
    }

    fn source_request_path(&self, file: &str) -> anyhow::Result<PathBuf> {
        let path = Path::new(file);
        if path
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
        {
            anyhow::bail!("workflow source path must not contain '..'");
        }
        let path = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.cwd.join(path)
        };
        if !path.starts_with(&self.cwd) {
            anyhow::bail!("workflow source is outside the workspace");
        }
        Ok(path)
    }

    fn planner_process_request(&self, executable: &Path) -> anyhow::Result<ProcessExecution> {
        let limits = rho_workflow::planning_limits().map_err(anyhow::Error::from)?;
        Ok(ProcessExecution::new(
            &self.cwd,
            ProcessInvocation::executable(
                executable,
                vec![crate::workflow_planner::WORKFLOW_PLANNER_WORKER_COMMAND.into()],
            ),
            ProcessEnvironment::InheritListed {
                variable_names: vec![crate::workflow_planner::PLANNER_WORKER_ENV.to_owned()],
            },
            ProcessOutputLimits::new(
                usize::try_from(crate::workflow_planner::PLANNER_RESPONSE_FRAME_BYTES + 8)
                    .map_err(|_| anyhow::anyhow!("planner response limit does not fit platform"))?,
                Some(std::time::Duration::from_millis(
                    limits.worker_wall_millis.limit,
                )),
            ),
        ))
    }

    async fn execute_request(
        &self,
        request: WorkflowToolRequest,
        context: &ToolContext,
    ) -> Result<WorkflowToolResult, ToolError> {
        // One snapshot across this request's awaits: a run verifies its
        // frozen executables on the `PATH` they were frozen or rechecked on
        // (#1659).
        let environment = self.environment.snapshot();
        match request {
            WorkflowToolRequest::Validate { file, inputs } => {
                match self
                    .prepare(Path::new(&file), inputs, &environment, context)
                    .await
                {
                    Ok(_) => Ok(WorkflowToolResult::Validate {
                        valid: true,
                        diagnostics: Vec::new(),
                    }),
                    Err(error) => Ok(WorkflowToolResult::Validate {
                        valid: false,
                        diagnostics: vec![diagnostic_summary(diagnostic_for_model_error(&error))],
                    }),
                }
            }
            WorkflowToolRequest::Plan { file, inputs } => {
                let prepared = self
                    .prepare(Path::new(&file), inputs, &environment, context)
                    .await
                    .map_err(model_workflow_tool_error)?;
                let ops = self.ops(&environment).map_err(model_workflow_tool_error)?;
                let stored = ops
                    .service
                    .store_plan(&ops.workspace, &prepared)
                    .map_err(model_workflow_tool_error)?;
                Ok(WorkflowToolResult::Plan {
                    plan_id: stored.manifest.plan_id.to_string(),
                    program_digest: stored.manifest.program_digest.0.clone(),
                    workflow_name: stored.graph.program.name.as_str().to_owned(),
                    node_count: stored.graph.program.root.nodes.len() as u64,
                })
            }
            WorkflowToolRequest::Run { plan_id } => {
                let ops = self.ops(&environment).map_err(model_workflow_tool_error)?;
                let plan = ops
                    .prepare_run_id(plan_id)
                    .map_err(model_workflow_tool_error)?;
                // Tool authorization is the launch boundary. The frozen digest
                // is still recorded, and every node authorizes its own work.
                let run = ops
                    .create_confirmed_run(&plan)
                    .map_err(model_workflow_tool_error)?;
                self.launch(run, RecoveryDecision::NormalResume, environment)
                    .await
            }
            WorkflowToolRequest::Start { file, inputs } => {
                let prepared = self
                    .prepare(Path::new(&file), inputs, &environment, context)
                    .await
                    .map_err(model_workflow_tool_error)?;
                let ops = self.ops(&environment).map_err(model_workflow_tool_error)?;
                let run = ops
                    .create_launch_run(&prepared)
                    .map_err(model_workflow_tool_error)?;
                self.launch(run, RecoveryDecision::NormalResume, environment)
                    .await
            }
            WorkflowToolRequest::Status { run_id } => {
                let ops = self.ops(&environment).map_err(model_workflow_tool_error)?;
                let run = ops
                    .service
                    .store()
                    .load_run(run_id)
                    .map_err(|error| model_workflow_tool_error(error.into()))?;
                observe_if_terminal(&self.tracker, &run);
                run_result(run)
            }
            WorkflowToolRequest::Cancel { run_id } => {
                let ops = self.ops(&environment).map_err(model_workflow_tool_error)?;
                let run = ops
                    .service
                    .store()
                    .load_run(run_id)
                    .map_err(|error| model_workflow_tool_error(error.into()))?;
                let outcome = ops
                    .cancel(run.manifest.run_id, run.state.state.lifecycle)
                    .await
                    .map_err(model_workflow_tool_error)?;
                if matches!(
                    outcome.lifecycle,
                    RunLifecycle::Completed | RunLifecycle::NeedsRecovery
                ) {
                    self.tracker.observe(&run.manifest.run_id.to_string());
                }
                Ok(WorkflowToolResult::Cancel {
                    run_id: run.manifest.run_id.to_string(),
                    request_id: outcome.request_id,
                    cancellation_state: match outcome.state {
                        super::cancel::CancellationState::Acknowledged => {
                            WorkflowCancellationStateSummary::Acknowledged
                        }
                        super::cancel::CancellationState::Pending => {
                            WorkflowCancellationStateSummary::Pending
                        }
                        super::cancel::CancellationState::AlreadyCompleted => {
                            WorkflowCancellationStateSummary::AlreadyCompleted
                        }
                    },
                    state: outcome.lifecycle,
                })
            }
            WorkflowToolRequest::Resume {
                run_id,
                recover_uncertain,
            } => {
                let ops = self.ops(&environment).map_err(model_workflow_tool_error)?;
                let run = ops
                    .service
                    .store()
                    .load_run(run_id)
                    .map_err(|error| model_workflow_tool_error(error.into()))?;
                let recovery = ops
                    .prepare_resume(&run, recover_uncertain)
                    .map_err(|error| {
                        if error.to_string().contains("uncertain attempts") {
                            ToolError::new(
                                ToolErrorKind::InvalidArguments,
                                "the run has uncertain attempts; confirm that no prior process remains and set recover_uncertain to true",
                            )
                        } else {
                            model_workflow_tool_error(error)
                        }
                    })?;
                self.launch(run, recovery, environment).await
            }
        }
    }

    /// Tracks `run` for completion delivery, then drives it in the
    /// background in `environment`.
    async fn launch(
        &self,
        run: StoredRun,
        recovery: RecoveryDecision,
        environment: SessionEnvironment,
    ) -> Result<WorkflowToolResult, ToolError> {
        if !self.tracker.register_start(
            run.manifest.run_id.to_string(),
            run.graph.program.name.as_str(),
            run.manifest.program_digest.0.clone(),
            None,
        ) {
            return Err(ToolError::new(
                ToolErrorKind::Execution,
                "workflow is already running",
            ));
        }
        let started = runtime::spawn_background_run(
            run,
            recovery,
            runtime::BackgroundRun {
                live_tools: self.live_tools,
                cwd: self.cwd.clone(),
                config_path: self.config_path.clone(),
                pool: self.pool.clone(),
                tracker: self.tracker.clone(),
                environment,
            },
        )
        .await
        .map_err(model_workflow_tool_error)?;
        run_result(started)
    }

    /// Workflow operations for runs that start or resume in `environment`.
    fn ops(&self, environment: &SessionEnvironment) -> anyhow::Result<WorkflowOps> {
        WorkflowOps::open(self.cwd.clone(), self.config_path.clone(), environment)
    }

    /// Plans `file`, finding bare executables on `environment`'s `PATH` and
    /// project agents under the session's project trust.
    async fn prepare(
        &self,
        file: &Path,
        inputs: BTreeMap<String, serde_json::Value>,
        environment: &SessionEnvironment,
        context: &ToolContext,
    ) -> anyhow::Result<rho_workflow::PreparedPlan> {
        let catalog = self
            .authorized_agent_catalog(context, file, environment.project_trust())
            .await?;
        let rho_home = rho_other_agents::paths::rho_dir()?;
        let config_path = self.config_request_path(&rho_home);
        let config = self.authorized_config(context, &config_path).await?;
        let supplied_inputs = inputs
            .into_iter()
            .map(|(name, value)| Ok((InputName::new(name)?, WorkflowValue::from_json(value)?)))
            .collect::<anyhow::Result<BTreeMap<_, _>>>()?;
        let limits = rho_workflow::planning_limits()?;
        let sources = self.collect_sources(file, &limits, context).await?;
        let planned =
            crate::workflow_planner::run_supervised_planner(&sources, supplied_inputs, &limits)
                .await?;
        let launchable = super::plan_host::ensure_program_launchable(
            &planned.program,
            &catalog,
            rho_workflow::HandleLaunch::CURRENT,
        )?;
        let executable_identities = self
            .authorize_node_resolution_reads(
                launchable,
                &catalog,
                environment.current().path().as_deref(),
                context,
            )
            .await?;
        let available_tools = AgentCapabilities::all_host_tools();
        let credentials = environment.credentials();
        let host = AuthorizedPlanHost::new(
            &self.cwd,
            &config,
            &catalog,
            &available_tools,
            &executable_identities,
            credentials.as_ref(),
        );
        let resolved_nodes = super::plan_host::resolve_nodes_with_host(launchable, &host)?;
        Ok(rho_workflow::freeze_planned_workflow(
            sources,
            planned,
            resolved_nodes,
            &limits,
        )?)
    }

    async fn collect_sources(
        &self,
        entry: &Path,
        limits: &PlanningLimits,
        context: &ToolContext,
    ) -> anyhow::Result<rho_workflow::CollectedSources> {
        let collector = SourceCollector::new(&self.cwd, limits)?;
        let mut reader = ToolSourceBytes {
            service: self,
            context,
        };
        Ok(collector.collect_with(&mut reader, entry).await?)
    }
}

/// Tool path reader: authorize each module through `ToolContext`, then open a verified handle.
struct ToolSourceBytes<'a> {
    service: &'a AppWorkflowToolService,
    context: &'a ToolContext,
}

impl SourceBytes for ToolSourceBytes<'_> {
    fn read_source<'a>(
        &'a mut self,
        root_relative: &'a Path,
        budget: &'a rho_workflow::Budget,
        retained: u64,
    ) -> Pin<Box<dyn Future<Output = WorkflowResult<String>> + Send + 'a>> {
        Box::pin(async move {
            let lexical = self.service.cwd.join(root_relative);
            let opened = self
                .service
                .authorize_path(self.context, &lexical)
                .await
                .map_err(workflow_error_from_anyhow)?;
            opened.read_utf8_bounded(budget, retained)
        })
    }
}

fn workflow_error_from_anyhow(error: anyhow::Error) -> WorkflowError {
    match error.downcast::<WorkflowError>() {
        Ok(error) => error,
        Err(error) => WorkflowError::Starlark(error.to_string()),
    }
}

fn agent_catalog_roots_for(
    cwd: &Path,
    home: Option<&Path>,
    project_agents_trusted: bool,
) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(home) = home {
        roots.extend(crate::paths::user_agent_dirs(home));
    }
    if project_agents_trusted {
        roots.extend(
            crate::workspace::project_ancestor_dirs(cwd)
                .into_iter()
                .map(|path| path.join(".agents/agents")),
        );
    }
    roots
}

/// The scope of `path`, which may be a canonical name or a frozen
/// identity's, for a session in `cwd`.
fn path_scope(cwd: &Path, path: &Path) -> PathScope {
    if rho_other_agents::paths::is_within(path, cwd) {
        PathScope::PrimaryWorkspace
    } else {
        PathScope::UnrestrictedFilesystem
    }
}

fn durable_id_path(root: &Path, id: impl std::fmt::Display) -> PathBuf {
    root.join(id.to_string())
}

#[cfg(test)]
#[path = "tool_service_tests.rs"]
mod tests;

fn observe_if_terminal(tracker: &WorkflowRunTracker, run: &StoredRun) {
    if matches!(
        run.state.state.lifecycle,
        RunLifecycle::Completed | RunLifecycle::NeedsRecovery
    ) {
        // Status that already saw the terminal durable state counts as delivery.
        tracker.mark_finished_from_stored(run);
        tracker.observe(&run.manifest.run_id.to_string());
    }
}

fn run_result(run: StoredRun) -> Result<WorkflowToolResult, ToolError> {
    let run_id = run.manifest.run_id.to_string();
    let program_digest = run.manifest.program_digest.0.clone();
    let state = run.state.state.lifecycle;
    let nodes = run
        .state
        .state
        .tasks()
        .map(|(node_id, state)| {
            let attempt = match state {
                NodeState::Running { attempt } => Some(attempt.get()),
                NodeState::Pending | NodeState::Ready => None,
                NodeState::Terminal { .. } => run
                    .state
                    .state
                    .completion(&node_id)
                    .and_then(|completion| completion.attempt)
                    .map(rho_workflow::AttemptNumber::get),
            };
            WorkflowNodeSummary {
                node_id: node_id.to_string(),
                state: state.clone(),
                attempt,
                artifacts: run
                    .state
                    .state
                    .completion(&node_id)
                    .into_iter()
                    .flat_map(|completion| completion.artifacts.iter())
                    .map(|(kind, artifact)| WorkflowArtifactSummary {
                        kind,
                        artifact: artifact.clone(),
                    })
                    .collect(),
            }
        })
        .collect();
    Ok(WorkflowToolResult::Run {
        run_id,
        program_digest,
        state,
        nodes,
        result: run.state.state.run_result().cloned(),
    })
}

fn diagnostic_summary(diagnostic: rho_workflow::Diagnostic) -> WorkflowDiagnosticSummary {
    WorkflowDiagnosticSummary {
        severity: "error".into(),
        code: diagnostic.code,
        message: diagnostic.message,
        source: diagnostic.span.as_ref().map(|span| span.label.clone()),
        line: diagnostic.span.as_ref().map(|span| u64::from(span.line)),
        column: diagnostic.span.as_ref().map(|span| u64::from(span.column)),
    }
}

/// The error the model sees for `error`, with paths and source text
/// redacted. The full error goes to the debug log, for whoever runs the
/// host: most are the model's own input. A run that fails once started
/// reports its full error through its workflow job instead.
fn model_workflow_tool_error(error: anyhow::Error) -> ToolError {
    // Warned, not only told to the model: a daemon's log, at its default
    // level, then says why a run never started.
    tracing::warn!(target: "rho_coding_agent::app::workflow_cli::tool_service", error = format!("{error:#}"), "workflow tool call failed");
    let diagnostic = diagnostic_for_model_error(&error);
    ToolError::new(ToolErrorKind::Execution, diagnostic.message)
}
