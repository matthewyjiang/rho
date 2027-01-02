use rho_sessions::app::session_workflows::{
    cancel::{request_cancellation, CancellationState},
    diagnostics::diagnostic_for_error,
    ops::WorkflowOps,
};
use rho_sessions::workflow_planner::{valid_planner_token, PLANNER_WORKER_ENV};
use rho_workflow::RunLifecycle;
use std::{
    collections::BTreeMap,
    io::{self, IsTerminal, Write},
    num::NonZeroUsize,
    path::{Path, PathBuf},
};

use crate::cli::{Cli, WorkflowCommand, WorkflowDocumentFormat, WorkflowRunFormat};
use rho_sessions::presentation::label::short_id;
use rho_sessions::session_environment::SessionEnvironment;
#[cfg(debug_assertions)]
use rho_tui::{show_workflow_matrix, MatrixWorkflowStart};
use rho_workflow::{
    planning_limits, Diagnostic, InputName, PlanInventory, PlanInventoryItem, PreparedPlan,
    RunInventory, RunInventoryItem, SourceManifest, WorkflowError, WorkflowService, WorkflowStore,
    WorkflowValue,
};
use serde::Serialize;

use super::{automation, cli_config};
use rho_sessions::app::{
    agent_binding::{root_host_tools, settlement, LaunchTools},
    config_repository::ConfigRepository,
};

#[cfg(test)]
use rho_workflow::driver::WorkflowRunner;
use rho_workflow::driver::{AttemptRecovery, ResetReason};

#[path = "workflow_cli/documents.rs"]
mod documents;
#[path = "workflow_cli/runtime_present.rs"]
mod runtime_present;
use documents::{run_status, write_plan};
mod foreground;

const WORKFLOW_WIRE_VERSION: u32 = 2;
pub(super) fn planner_worker_requested(cli: &Cli) -> bool {
    matches!(
        &cli.command,
        Some(crate::cli::Command::WorkflowPlannerWorker)
    ) && std::env::var(PLANNER_WORKER_ENV).is_ok_and(|token| valid_planner_token(&token))
}

pub(super) async fn run(command: &WorkflowCommand, cli: &Cli) -> anyhow::Result<()> {
    match command {
        WorkflowCommand::List {
            plans,
            runs,
            limit,
            json,
        } => run_list(
            /* plans_only */ *plans, /* runs_only */ *runs, /* limit */ *limit,
            /* json */ *json,
        ),
        WorkflowCommand::Validate { file, input } => run_validate(file, input, cli).await,
        WorkflowCommand::Plan {
            file,
            input,
            output,
        } => run_plan(file, input, *output, cli).await,
        WorkflowCommand::Run {
            plan_id,
            yes,
            output,
        } => run_frozen_plan(plan_id, *yes, *output, cli.config.clone()).await,
        WorkflowCommand::Status { run_id, output } => run_status(run_id, *output),
        WorkflowCommand::Cancel { run_id } => run_cancel(run_id).await,
        WorkflowCommand::Resume {
            run_id,
            yes,
            recover_uncertain,
            dry_run,
            output,
        } => {
            if *dry_run {
                return print_recovery_preview(run_id, *output, cli.config.clone());
            }
            run_resume(
                run_id,
                *yes,
                *recover_uncertain,
                *output,
                cli.config.clone(),
            )
            .await
        }
    }
}

#[derive(Serialize)]
struct ValidationDocument {
    valid: bool,
    diagnostics: Vec<Diagnostic>,
    source_manifest: Option<SourceManifest>,
    workflow_name: Option<String>,
    node_count: Option<usize>,
}

fn run_list(
    plans_only: bool,
    runs_only: bool,
    limit: Option<NonZeroUsize>,
    json: bool,
) -> anyhow::Result<()> {
    let ops = WorkflowOps::open(
        std::env::current_dir()?,
        /*config_path*/ None,
        &SessionEnvironment::default(),
    )?;
    let include_plans = plans_only || !runs_only;
    let include_runs = runs_only || !plans_only;
    let plan_inventory = if include_plans {
        ops.service.list_workspace_plans(&ops.workspace)?
    } else {
        PlanInventory::default()
    };
    let run_inventory = if include_runs {
        ops.service.list_workspace_runs(&ops.workspace)?
    } else {
        RunInventory::default()
    };
    // Listed on stderr so the JSON document keeps one shape; the hub can delete them.
    for record in &plan_inventory.unsupported {
        eprintln!(
            "warning: {}",
            WorkflowError::UnsupportedRecord {
                kind: "plan",
                id: record.id.to_string(),
            }
        );
    }
    for record in &run_inventory.unsupported {
        eprintln!(
            "warning: {}",
            WorkflowError::UnsupportedRecord {
                kind: "run",
                id: record.id.to_string(),
            }
        );
    }
    let mut plans = plan_inventory.items;
    let mut runs = run_inventory.items;
    if let Some(limit) = limit {
        plans.truncate(limit.get());
        runs.truncate(limit.get());
    }
    if json {
        return write_json_document(&WorkflowListDocument {
            plans: plans.iter().map(PlanListItem::from).collect(),
            runs: runs.iter().map(RunListItem::from).collect(),
        });
    }
    if include_runs {
        println!("RUNS");
        if runs.is_empty() {
            println!("  (none)");
        } else {
            for run in &runs {
                println!(
                    "  {}  {:<12}  {}/{}  {}",
                    short_id(&run.run_id.to_string()),
                    run.lifecycle.as_str(),
                    run.done_steps,
                    run.total_steps,
                    run.name
                );
            }
        }
    }
    if include_plans {
        if include_runs {
            println!();
        }
        println!("PLANS");
        if plans.is_empty() {
            println!("  (none)");
        } else {
            for plan in &plans {
                println!(
                    "  {}  {} steps  {}",
                    short_id(&plan.plan_id.to_string()),
                    plan.step_count,
                    plan.name
                );
            }
        }
    }
    Ok(())
}

#[derive(Serialize)]
struct WorkflowListDocument {
    plans: Vec<PlanListItem>,
    runs: Vec<RunListItem>,
}

#[derive(Serialize)]
struct PlanListItem {
    id: String,
    name: String,
    step_count: usize,
    created_at_unix_nanos: u64,
}

#[derive(Serialize)]
struct RunListItem {
    id: String,
    name: String,
    lifecycle: String,
    done_steps: usize,
    total_steps: usize,
    created_at_unix_nanos: u64,
}

impl From<&PlanInventoryItem> for PlanListItem {
    fn from(plan: &PlanInventoryItem) -> Self {
        Self {
            id: plan.plan_id.to_string(),
            name: plan.name.clone(),
            step_count: plan.step_count,
            created_at_unix_nanos: plan.created_at_unix_nanos,
        }
    }
}

impl From<&RunInventoryItem> for RunListItem {
    fn from(run: &RunInventoryItem) -> Self {
        Self {
            id: run.run_id.to_string(),
            name: run.name.clone(),
            lifecycle: run.lifecycle.as_str().to_string(),
            done_steps: run.done_steps,
            total_steps: run.total_steps,
            created_at_unix_nanos: run.created_at_unix_nanos,
        }
    }
}

async fn run_validate(file: &Path, inputs: &[String], cli: &Cli) -> anyhow::Result<()> {
    match prepare_plan(file, inputs, cli).await {
        Ok(prepared) => {
            let document = ValidationDocument {
                valid: true,
                diagnostics: Vec::new(),
                source_manifest: Some(prepared.sources.manifest),
                workflow_name: Some(prepared.workflow.program.name.to_string()),
                node_count: Some(prepared.workflow.program.root.nodes.len()),
            };
            write_validation_document(&document)?;
            Ok(())
        }
        Err(error) => {
            let document = ValidationDocument {
                valid: false,
                diagnostics: vec![diagnostic_for_error(&error)],
                source_manifest: None,
                workflow_name: None,
                node_count: None,
            };
            write_validation_document(&document)?;
            Err(workflow_exit("workflow validation failed"))
        }
    }
}

fn write_validation_document(document: &ValidationDocument) -> anyhow::Result<()> {
    if document.valid {
        println!("valid");
        if let (Some(name), Some(nodes)) = (&document.workflow_name, document.node_count) {
            println!("workflow: {name}");
            println!("nodes: {nodes}");
        }
        return Ok(());
    }
    for diagnostic in &document.diagnostics {
        match &diagnostic.span {
            Some(span) => eprintln!("{}: {}: {}", span, diagnostic.code, diagnostic.message),
            None => eprintln!("{}: {}", diagnostic.code, diagnostic.message),
        }
    }
    Ok(())
}

async fn run_plan(
    file: &Path,
    inputs: &[String],
    output: WorkflowDocumentFormat,
    cli: &Cli,
) -> anyhow::Result<()> {
    let prepared = prepare_plan(file, inputs, cli).await?;
    let ops = WorkflowOps::open(
        std::env::current_dir()?,
        cli.config.clone(),
        &SessionEnvironment::default(),
    )?;
    let stored = ops.service.store_plan(&ops.workspace, &prepared)?;
    write_plan(&stored, output)
}

async fn prepare_plan(file: &Path, inputs: &[String], cli: &Cli) -> anyhow::Result<PreparedPlan> {
    let workspace = std::env::current_dir()?.canonicalize()?;
    let supplied_inputs = parse_inputs(inputs)?;
    let config_repository = ConfigRepository::new(cli.config.clone());
    let mut config = config_repository.load()?;
    // Register custom hosts and open this config's credential store before
    // `apply_overrides` picks the auth the plan freezes.
    config.providers.activate()?;
    let config_path = config_repository.absolute_path()?;
    rho_sessions::credential_store::initialize_from_config(&mut config, &config_path)?;
    cli_config::apply_overrides(
        &mut config,
        cli,
        &rho_sessions::credential_store::AppCredentialStore,
    )?;
    settlement::normalize_reasoning(
        &mut config,
        if cli.reasoning.is_some() {
            rho_providers::model::ReasoningRequestSource::Explicit
        } else {
            rho_providers::model::ReasoningRequestSource::PersistedOrDefault
        },
    )?;
    let available_tools = root_host_tools(
        &config,
        LaunchTools::from_flags(cli.no_tools, cli.no_subagents),
    );
    let limits = planning_limits()?;
    // `rho workflow` plans, and later runs, in the terminal's environment,
    // this process's (#1659).
    let ops = WorkflowOps::open(
        workspace,
        cli.config.clone(),
        &SessionEnvironment::default(),
    )?;
    ops.prepare_local(file, supplied_inputs, &config, &available_tools, &limits)
        .await
}

fn parse_inputs(values: &[String]) -> anyhow::Result<BTreeMap<InputName, WorkflowValue>> {
    let mut inputs = BTreeMap::new();
    for value in values {
        let (name, json) = value
            .split_once('=')
            .ok_or_else(|| anyhow::anyhow!("invalid --input '{value}': expected KEY=JSON"))?;
        let name = InputName::new(name)?;
        let parsed = serde_json::from_str(json).map_err(|error| {
            anyhow::anyhow!("invalid JSON for workflow input '{name}': {error}")
        })?;
        let parsed = WorkflowValue::from_json(parsed)?;
        if inputs.insert(name.clone(), parsed).is_some() {
            anyhow::bail!("workflow input '{name}' was supplied more than once");
        }
    }
    Ok(inputs)
}

async fn run_frozen_plan(
    prefix: &str,
    yes: bool,
    output: Option<WorkflowRunFormat>,
    config_path: Option<PathBuf>,
) -> anyhow::Result<()> {
    #[cfg(debug_assertions)]
    if output.is_none() && show_workflow_matrix(MatrixWorkflowStart::Run).await? {
        return Ok(());
    }
    let _home = rho_sessions::home_lock::share(&rho_other_agents::paths::rho_dir()?);
    let ops = WorkflowOps::open(
        std::env::current_dir()?,
        config_path.clone(),
        &SessionEnvironment::default(),
    )?;
    let plan = ops.prepare_run(prefix)?;
    confirm_exact_plan(
        yes,
        &format!(
            "run workflow plan {} ({})",
            plan.manifest.plan_id, plan.manifest.program_digest.0
        ),
    )?;
    let run = ops.create_confirmed_run(&plan)?;
    foreground::execute_run(
        run,
        rho_workflow::driver::RecoveryDecision::NormalResume,
        output,
        config_path,
    )
    .await
}

fn confirm_exact_plan(yes: bool, action: &str) -> anyhow::Result<()> {
    let terminal = rho_sessions::stdio::stdin_is_terminal() && io::stderr().is_terminal();
    match confirmation_requirement(yes, terminal) {
        ConfirmationRequirement::Confirmed => Ok(()),
        ConfirmationRequirement::FlagRequired => {
            anyhow::bail!("workflow confirmation requires --yes outside an interactive terminal")
        }
        ConfirmationRequirement::Prompt => {
            eprint!("Confirm {action}? [y/N] ");
            io::stderr().flush()?;
            let mut response = String::new();
            io::stdin().read_line(&mut response)?;
            if matches!(response.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
                Ok(())
            } else {
                anyhow::bail!("workflow was not confirmed")
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ConfirmationRequirement {
    Confirmed,
    Prompt,
    FlagRequired,
}

fn confirmation_requirement(yes: bool, terminal: bool) -> ConfirmationRequirement {
    if yes {
        ConfirmationRequirement::Confirmed
    } else if terminal {
        ConfirmationRequirement::Prompt
    } else {
        ConfirmationRequirement::FlagRequired
    }
}

async fn run_resume(
    prefix: &str,
    yes: bool,
    recover_uncertain: bool,
    output: Option<WorkflowRunFormat>,
    config_path: Option<PathBuf>,
) -> anyhow::Result<()> {
    let _home = rho_sessions::home_lock::share(&rho_other_agents::paths::rho_dir()?);
    #[cfg(debug_assertions)]
    if output.is_none() && show_workflow_matrix(MatrixWorkflowStart::Resume).await? {
        return Ok(());
    }
    let ops = WorkflowOps::open(
        std::env::current_dir()?,
        config_path.clone(),
        &SessionEnvironment::default(),
    )?;
    let run = ops.service.load_run_prefix(prefix)?;
    let recovery = ops.prepare_resume(&run, recover_uncertain)?;
    confirm_exact_plan(
        yes,
        &format!(
            "resume workflow run {} ({})",
            run.manifest.run_id, run.manifest.program_digest.0
        ),
    )?;
    foreground::execute_run(run, recovery, output, config_path).await
}

fn print_recovery_preview(
    prefix: &str,
    output: Option<WorkflowRunFormat>,
    config_path: Option<PathBuf>,
) -> anyhow::Result<()> {
    let ops = WorkflowOps::open(
        std::env::current_dir()?,
        config_path,
        &SessionEnvironment::default(),
    )?;
    let run_id = ops.service.load_run_prefix(prefix)?.manifest.run_id;
    let preview =
        rho_workflow::driver::preview_recovery(&rho_other_agents::paths::rho_dir()?, run_id)?;
    match output {
        Some(WorkflowRunFormat::Jsonl) => write_json_document(&preview),
        None | Some(WorkflowRunFormat::Text) => {
            println!("recovery preview for workflow run {run_id}");
            if preview.needs_confirmation {
                println!("resume needs --recover-uncertain");
            }
            for attempt in &preview.attempts {
                let action = match &attempt.recovery {
                    AttemptRecovery::Continue { session } => {
                        format!("continue its saved session {session}")
                    }
                    AttemptRecovery::Reset { reason } => match reason {
                        ResetReason::CancellationRequested => "restart: cancellation was requested",
                        ResetReason::CommandNode => "restart: command node",
                        ResetReason::ForeignAgent => "restart: only Rho agents can continue",
                        ResetReason::NoSessionRecorded => "restart: no session was recorded",
                    }
                    .to_owned(),
                };
                println!("{} attempt {}: {action}", attempt.node, attempt.attempt);
            }
            Ok(())
        }
    }
}

#[derive(Serialize)]
struct CancelDocument {
    run_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    request_id: Option<String>,
    cancellation_state: CancellationState,
    lifecycle: RunLifecycle,
}

async fn run_cancel(prefix: &str) -> anyhow::Result<()> {
    let service = workflow_service()?;
    let run_id = service.store().resolve_run(prefix)?;
    let run = service.store().load_run(run_id)?;
    let rho_home = rho_other_agents::paths::rho_dir()?;
    let outcome = request_cancellation(&rho_home, run_id, run.state.state.lifecycle).await?;
    write_json_document(&CancelDocument {
        run_id: run_id.to_string(),
        request_id: outcome.request_id,
        cancellation_state: outcome.state,
        lifecycle: outcome.lifecycle,
    })
}

pub(super) fn workflow_service() -> anyhow::Result<WorkflowService> {
    Ok(WorkflowService::new(WorkflowStore::new(
        &rho_other_agents::paths::rho_dir()?,
    )?))
}

pub(super) fn write_json_document(value: &impl Serialize) -> anyhow::Result<()> {
    let stdout = io::stdout();
    let mut output = stdout.lock();
    serde_json::to_writer(&mut output, value)?;
    output.write_all(b"\n")?;
    Ok(())
}

fn workflow_exit(message: &str) -> anyhow::Error {
    automation::AutomationExit::configuration(message).into()
}

#[cfg(test)]
#[path = "workflow_cli_tests.rs"]
mod tests;
