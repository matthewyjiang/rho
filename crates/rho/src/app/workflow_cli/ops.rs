//! Shared workflow plan/run policy used by the CLI and the model tool.

use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

use crate::{
    app::workflow_runtime::RecoveryDecision,
    session_environment::SessionEnvironment,
    workflow::{
        freeze_planned_workflow, planning_limits, validate_runtime_budgets, validate_workflow,
        verify_directory_identity, verify_executable_identity, workspace_identity, AgentRuntime,
        CollectedSources, FrozenWorkflow, HandleLaunch, InputName, PlanConsent, PlanId,
        PlanningLimits, PreparedPlan, ResolvedNode, RunId, RunLifecycle, SourceCollector,
        StoredPlan, StoredRun, WorkflowService, WorkflowStore, WorkflowValue,
    },
    workspace::ProjectTrusts,
};

use super::{
    cancel::CancellationOutcome,
    plan_host::{
        ensure_program_launchable, resolve_nodes_with_host, DiscoveringPlanHost, PlanHost,
    },
    planner_worker::run_supervised_planner,
};

/// Owns validate | plan | run | status | cancel | resume policy for both adapters.
pub(crate) struct WorkflowOps {
    pub(crate) service: WorkflowService,
    pub(crate) workspace: PathBuf,
    config_path: Option<PathBuf>,
    /// The `PATH` planning finds bare executables and `#!/usr/bin/env`
    /// interpreters on, and rechecks find interpreters on again: that of
    /// the environment runs start in (#1659).
    search_path: Option<OsString>,
    /// The project trust those runs have (#1779): planning finds project
    /// agents under it, and a recheck holds a plan to it.
    project_trust: ProjectTrusts,
    /// The credentials those runs have, which decide the models planning
    /// binds agent nodes to.
    credentials: std::sync::Arc<dyn rho_providers::credentials::CredentialStore>,
}

impl WorkflowOps {
    /// Workflow operations in `workspace`, for runs that start in
    /// `environment`: this process's, or a session's snapshot.
    pub(crate) fn open(
        workspace: PathBuf,
        config_path: Option<PathBuf>,
        environment: &SessionEnvironment,
    ) -> anyhow::Result<Self> {
        let workspace = workspace.canonicalize()?;
        Ok(Self {
            service: WorkflowService::new(WorkflowStore::new(&crate::paths::rho_dir()?)?),
            workspace,
            config_path,
            search_path: environment.current().path(),
            project_trust: environment.project_trust(),
            credentials: environment.credentials(),
        })
    }

    pub(crate) async fn collect_local_sources(
        &self,
        entry: &Path,
        limits: &PlanningLimits,
    ) -> anyhow::Result<CollectedSources> {
        Ok(SourceCollector::new(&self.workspace, limits)?
            .collect(entry)
            .await?)
    }

    pub(crate) async fn prepare_from_sources(
        &self,
        sources: CollectedSources,
        inputs: BTreeMap<InputName, WorkflowValue>,
        host: &dyn PlanHost,
        limits: &PlanningLimits,
    ) -> anyhow::Result<PreparedPlan> {
        let planned = run_supervised_planner(&sources, inputs, limits).await?;
        let launchable =
            ensure_program_launchable(&planned.program, host.catalog(), HandleLaunch::CURRENT)?;
        let resolved_nodes = resolve_nodes_with_host(launchable, host)?;
        Ok(freeze_planned_workflow(
            sources,
            planned,
            resolved_nodes,
            limits,
        )?)
    }

    pub(crate) async fn prepare_local(
        &self,
        entry: &Path,
        inputs: BTreeMap<InputName, WorkflowValue>,
        config: &crate::config::Config,
        available_tools: &crate::agent::AgentCapabilities,
        limits: &PlanningLimits,
    ) -> anyhow::Result<PreparedPlan> {
        let sources = self.collect_local_sources(entry, limits).await?;
        let host = DiscoveringPlanHost::new(
            &self.workspace,
            config,
            available_tools,
            entry,
            self.search_path.as_deref(),
            self.project_trust,
            self.credentials.as_ref(),
        )?;
        self.prepare_from_sources(sources, inputs, &host, limits)
            .await
    }

    /// [`Self::prepare_local`] with JSON input values, as `/workflow:<name>`
    /// and the hub supply them, under the default planning limits. `entry`
    /// is relative to the workspace, and resolved under the workspace as
    /// this names it: its canonical path, which on Windows is not the one a
    /// session names its workspace by, so a path the session made absolute
    /// would be outside it.
    pub(crate) async fn prepare_local_json(
        &self,
        entry: &Path,
        inputs: BTreeMap<String, serde_json::Value>,
        config: &crate::config::Config,
        available_tools: &crate::agent::AgentCapabilities,
    ) -> anyhow::Result<PreparedPlan> {
        let inputs = inputs
            .into_iter()
            .map(|(name, value)| Ok((InputName::new(name)?, WorkflowValue::from_json(value)?)))
            .collect::<anyhow::Result<BTreeMap<_, _>>>()?;
        let limits = planning_limits()?;
        let entry = self.workspace.join(entry);
        self.prepare_local(&entry, inputs, config, available_tools, &limits)
            .await
    }

    pub(crate) fn recheck_plan(&self, plan: &StoredPlan) -> anyhow::Result<()> {
        let current_workspace = workspace_identity(&self.workspace)?;
        if current_workspace != plan.manifest.workspace_identity {
            anyhow::bail!(
                "workflow plan workspace is '{}', but the current workspace is '{}'",
                plan.manifest.workspace_identity,
                current_workspace
            );
        }
        recheck_frozen_graph(
            &plan.graph,
            self.config_path.clone(),
            self.search_path.as_deref(),
            self.project_trust,
        )
    }

    pub(crate) fn recheck_run(&self, run: &StoredRun) -> anyhow::Result<()> {
        let current_workspace = workspace_identity(&self.workspace)?;
        if current_workspace != run.manifest.workspace_identity {
            anyhow::bail!(
                "workflow run workspace is '{}', but the current workspace is '{}'",
                run.manifest.workspace_identity,
                current_workspace
            );
        }
        if crate::workflow::program_digest(&run.graph)? != run.manifest.program_digest {
            anyhow::bail!("workflow run digest does not match its copied frozen graph");
        }
        if !run.manifest.consent.confirmed
            || run.manifest.consent.program_digest != run.manifest.program_digest
        {
            anyhow::bail!("workflow run consent does not match its copied frozen graph");
        }
        recheck_frozen_graph(
            &run.graph,
            self.config_path.clone(),
            self.search_path.as_deref(),
            self.project_trust,
        )
    }

    pub(crate) fn create_confirmed_run(&self, plan: &StoredPlan) -> anyhow::Result<StoredRun> {
        Ok(self.service.create_run(
            plan,
            PlanConsent {
                program_digest: plan.manifest.program_digest.clone(),
                confirmed: true,
            },
        )?)
    }

    /// Freezes `prepared` and creates a confirmed run from it, for starts
    /// that go straight from source to a run (hub Start, `/workflow:<name>`,
    /// the tool's `start`). The launch-only plan is removed once the run owns
    /// its frozen graph; failing to remove it is logged, not fatal, because
    /// the run is already valid. A failed run creation keeps the plan.
    pub(crate) fn create_launch_run(&self, prepared: &PreparedPlan) -> anyhow::Result<StoredRun> {
        use anyhow::Context as _;

        let plan = self
            .service
            .store_plan(&self.workspace, prepared)
            .context("could not save plan")?;
        let run = self
            .recheck_plan(&plan)
            .and_then(|()| self.create_confirmed_run(&plan))
            .context("could not create run")?;
        if let Err(error) = self
            .service
            .delete_workspace_plan(&self.workspace, plan.manifest.plan_id)
        {
            tracing::warn!(
                plan_id = %plan.manifest.plan_id,
                error = %error,
                "could not remove launch-only workflow plan"
            );
        }
        Ok(run)
    }

    pub(crate) fn prepare_run(&self, plan_prefix_or_id: &str) -> anyhow::Result<StoredPlan> {
        let plan = self.service.load_plan_prefix(plan_prefix_or_id)?;
        self.recheck_plan(&plan)?;
        Ok(plan)
    }

    pub(crate) fn prepare_run_id(&self, plan_id: PlanId) -> anyhow::Result<StoredPlan> {
        let plan = self.service.store().load_plan(plan_id)?;
        self.recheck_plan(&plan)?;
        Ok(plan)
    }

    pub(crate) fn prepare_resume(
        &self,
        run: &StoredRun,
        recover_uncertain: bool,
    ) -> anyhow::Result<RecoveryDecision> {
        self.recheck_run(run)?;
        if run.state.state.lifecycle == RunLifecycle::NeedsRecovery && !recover_uncertain {
            anyhow::bail!(
                "workflow run {} has uncertain attempts; confirm that no prior process remains, then use --recover-uncertain",
                run.manifest.run_id
            );
        }
        Ok(if recover_uncertain {
            RecoveryDecision::ConfirmNoProcess
        } else {
            RecoveryDecision::NormalResume
        })
    }

    pub(crate) async fn cancel(
        &self,
        run_id: RunId,
        lifecycle: RunLifecycle,
    ) -> anyhow::Result<CancellationOutcome> {
        let rho_home = crate::paths::rho_dir()?;
        Ok(super::request_cancellation(&rho_home, run_id, lifecycle).await?)
    }
}

#[cfg(test)]
#[path = "ops_tests.rs"]
mod tests;

/// Refuses a plan with an agent frozen for a runtime rho no longer ships,
/// before anything else is checked: that runtime's frozen executable may be
/// gone or changed, and the plan cannot run either way.
fn refuse_retired_runtimes(graph: &FrozenWorkflow) -> anyhow::Result<()> {
    for resolved in graph.resolved_nodes.values() {
        let ResolvedNode::Agent(agent) = resolved else {
            continue;
        };
        match agent.runtime {
            AgentRuntime::RetiredCursor => {
                return Err(crate::app::agent_binding::retired_runtime_refusal(agent))
            }
            AgentRuntime::Rho
            | AgentRuntime::ClaudeCli
            | AgentRuntime::Antigravity
            | AgentRuntime::Devin
            | AgentRuntime::Kiro => {}
        }
    }
    Ok(())
}

fn recheck_frozen_graph(
    graph: &FrozenWorkflow,
    config_path: Option<PathBuf>,
    search_path: Option<&OsStr>,
    project_trust: ProjectTrusts,
) -> anyhow::Result<()> {
    refuse_retired_runtimes(graph)?;
    validate_workflow(graph)?;
    validate_runtime_budgets(graph, &planning_limits()?)?;
    let config = crate::app::config_repository::ConfigRepository::new(config_path).load()?;
    for resolved in graph.resolved_nodes.values() {
        let agent = match resolved {
            ResolvedNode::Command(command) => {
                verify_executable_identity(&command.executable_identity, |name| {
                    crate::executable::find_on(name, search_path)
                })?;
                verify_directory_identity(&command.cwd_identity)?;
                continue;
            }
            ResolvedNode::Agent(agent) => agent,
        };
        match (&agent.executable, &agent.executable_identity) {
            (Some(_), Some(identity)) => {
                verify_executable_identity(identity, |name| {
                    crate::executable::find_on(name, search_path)
                })?;
            }
            (Some(path), None) => anyhow::bail!(
                "frozen agent '{}' records executable '{}' without a frozen identity",
                agent.agent_id,
                path
            ),
            (None, _) => {}
        }
        if agent.trust_required && !project_trust.agents.is_trusted() {
            anyhow::bail!(
                "workflow plan requires trusted project agent '{}'; trust is not active",
                agent.agent_id
            );
        }
        if agent.plugin_trust_required && !project_trust.plugins.is_trusted() {
            anyhow::bail!(
                "workflow plan requires trusted project plugin agent '{}'; plugin trust is not active",
                agent.agent_id
            );
        }
        let current_rank = permission_rank(config.permission_mode.as_str()).ok_or_else(|| {
            anyhow::anyhow!(
                "current permission mode '{}' is unsupported",
                config.permission_mode
            )
        })?;
        let ceiling_rank = permission_rank(&agent.permission_ceiling).ok_or_else(|| {
            anyhow::anyhow!(
                "frozen permission ceiling '{}' for agent '{}' is unsupported",
                agent.permission_ceiling,
                agent.agent_id
            )
        })?;
        if current_rank > ceiling_rank {
            anyhow::bail!(
                "current permission mode '{}' would widen frozen authority '{}' for agent '{}'",
                config.permission_mode,
                agent.permission_ceiling,
                agent.agent_id
            );
        }
    }
    Ok(())
}

fn permission_rank(value: &str) -> Option<u8> {
    value
        .parse::<crate::permission::PermissionMode>()
        .ok()
        .map(crate::permission::PermissionMode::restrictiveness_rank)
}
