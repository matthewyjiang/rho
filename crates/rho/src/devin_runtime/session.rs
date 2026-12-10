//! Execute a `runtime: devin` run via `devin acp --cloud`.

use std::path::PathBuf;

use tokio::sync::watch;

use rho_tools::cancellation::RunCancellation;

use crate::{
    acp_runtime::{self, AcpSessionRequest},
    agent::PromptPolicy,
    cli_runtime::{parent_messages::ParentMessageInbox, CliPrompt, CliSessionOverrides},
    permission::PermissionMode,
    run_artifacts::RunArtifactIdentity,
    subagent::RunStatus,
};

use super::policy::DevinAcpPolicy;

/// Inputs for one Devin run, including bound runtime values.
pub(crate) struct DevinSessionRequest {
    /// The agent's instructions. Devin takes no system prompt, so a run
    /// that starts its session sends them ahead of its first prompt, either
    /// way the definition puts them.
    pub(crate) system_prompt: PromptPolicy,
    /// Bound snapshot stamped onto `result.json`; the model comes from here.
    pub(crate) identity: RunArtifactIdentity,
    pub(crate) prompt: CliPrompt,
    pub(crate) output_file: PathBuf,
    pub(crate) cwd: PathBuf,
    pub(crate) permission_mode: PermissionMode,
    pub(crate) cancellation: RunCancellation,
    pub(crate) status_tx: Option<watch::Sender<RunStatus>>,
    /// Starting status the launcher already wrote to `result.json`.
    pub(crate) started_status: Option<RunStatus>,
    /// Parent messages become the next `session/prompt` after a turn ends.
    pub(crate) parent_messages: Option<ParentMessageInbox>,
    pub(crate) overrides: CliSessionOverrides,
    /// The environment the agent runs in: its session's when the run
    /// launched (#1659).
    pub(crate) environment: crate::session_environment::Ambient,
}

/// Run one Devin session to completion, writing the subagent contract.
pub(crate) async fn run_session(request: DevinSessionRequest) -> anyhow::Result<()> {
    let DevinSessionRequest {
        system_prompt,
        identity,
        prompt,
        output_file,
        cwd,
        permission_mode,
        cancellation,
        status_tx,
        started_status,
        parent_messages,
        mut overrides,
        environment,
    } = request;
    // Before anything starts: work Devin could not see refuses the run.
    let workspace = super::workspace::note(&cwd, &environment).await?;
    let policy = DevinAcpPolicy::new(identity.model.clone(), permission_mode, cwd.clone());
    instruct_new_session(&system_prompt, &mut overrides);
    overrides.preamble = Some(match overrides.preamble.take() {
        Some(preamble) => format!("{preamble}\n\n{workspace}"),
        None => workspace,
    });
    let request = AcpSessionRequest {
        identity,
        prompt,
        output_file,
        cwd,
        cancellation,
        status_tx,
        started_status,
        parent_messages,
        overrides,
        environment,
    };
    acp_runtime::run_session(request, policy).await
}

/// Puts `instructions` ahead of the preamble the run's first prompt
/// carries, for a run that starts the agent's session: a resumed session
/// already got them, and a daemon session sends them again itself when
/// they change (`acp_instructions`).
fn instruct_new_session(instructions: &PromptPolicy, overrides: &mut CliSessionOverrides) {
    if overrides.resume.is_some() {
        return;
    }
    let (PromptPolicy::Extend(text) | PromptPolicy::Replace(text)) = instructions;
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    let instructions = crate::prompt::agent_session::in_prompt(text);
    overrides.preamble = Some(match overrides.preamble.take() {
        Some(preamble) => format!("{instructions}\n\n{preamble}"),
        None => instructions,
    });
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
