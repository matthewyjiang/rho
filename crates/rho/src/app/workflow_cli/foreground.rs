//! Foreground workflow presentation and terminal lifetime.

use super::{
    runtime_present::{drive_with_stream, ForegroundEnd, RuntimePresentation},
    runtime_tui::RunnerTuiAdapter,
};
use crate::cli::WorkflowRunFormat;
use rho_sessions::{
    app::{
        config_repository::ConfigRepository,
        session_workflows::runtime::{run_end, WorkflowApprovalMode, WorkflowRuntime},
        subagent_pool::{SubagentPool, WorkflowEnd},
    },
    session_environment::SessionEnvironment,
};
use rho_workflow::{driver::RecoveryDecision, StoredRun};
use std::{
    io::{self, IsTerminal},
    sync::Arc,
};

/// Drives `run` in the foreground until it ends. A run that didn't succeed is
/// an error, so the shell sees it; one cancelled from elsewhere is not.
pub(crate) async fn execute_run(
    run: StoredRun,
    recovery: RecoveryDecision,
    output: Option<WorkflowRunFormat>,
    config_path: Option<std::path::PathBuf>,
) -> anyhow::Result<()> {
    let interactive_input = rho_sessions::stdio::stdin_is_terminal();
    let interactive_terminal = interactive_input && io::stdout().is_terminal();
    let interactive_display = io::stderr().is_terminal();
    let presentation = match output {
        Some(WorkflowRunFormat::Jsonl) => RuntimePresentation::Jsonl,
        Some(WorkflowRunFormat::Text) | None => RuntimePresentation::Text,
    };
    let rho_home = rho_other_agents::paths::rho_dir()?;
    let approval_mode = WorkflowApprovalMode::interactive_terminal(
        interactive_input && interactive_display,
        rho_daemon::usage::ledger(cfg!(test)).recording().await,
    );
    let config = ConfigRepository::new(config_path.clone()).load()?;
    // A run driven from the terminal, `rho workflow run` or `resume`, runs in
    // this process's environment (#1659).
    let environment = SessionEnvironment::of_terminal(&config);
    let runtime = WorkflowRuntime::build(
        rho_daemon::tools::sessions::host(rho_daemon::usage::ledger(cfg!(test))),
        &run,
        &std::env::current_dir()?,
        config_path,
        approval_mode,
        SubagentPool::Own,
        environment.clone(),
    )?;
    let watch = environment.watch().clone();
    let said = rho_sessions::hooks::warn_on_stderr(&watch, 0);
    let custom_providers = runtime.custom_providers.clone();
    rho_providers::provider::scope_custom_openai_compatible_providers(
        custom_providers,
        async move {
            let use_tui = output.is_none()
                && interactive_terminal
                && interactive_display
                && !matches!(
                    runtime.permission_mode,
                    rho_other_agents::permission::PermissionMode::AllowEdits
                        | rho_other_agents::permission::PermissionMode::Supervised
                );
            let runner = Arc::clone(&runtime.runner);
            let execution = if use_tui {
                let adapter =
                    RunnerTuiAdapter::start(Arc::clone(&runner), rho_home, run.clone(), recovery)?;
                adapter
                    .show()
                    .await
                    .map(|run| ForegroundEnd::Ended(Box::new(run)))
            } else {
                drive_with_stream(Arc::clone(&runner), &run, recovery, presentation).await
            };
            drop(runner);
            runtime.shutdown().await;
            // What its agents missed since.
            rho_sessions::hooks::warn_on_stderr(&watch, said);
            let run_id = run.manifest.run_id;
            match execution? {
                ForegroundEnd::Interrupted => anyhow::bail!(
                    "workflow was cancelled by an interrupt; resume it with `rho workflow resume {run_id}`"
                ),
                ForegroundEnd::Ended(run) => match run_end(&run) {
                    WorkflowEnd::Completed | WorkflowEnd::Cancelled => Ok(()),
                    WorkflowEnd::Failed(reason) => {
                        anyhow::bail!("{reason}; inspect it with `rho workflow status {run_id}`")
                    }
                },
            }
        },
    )
    .await
}
