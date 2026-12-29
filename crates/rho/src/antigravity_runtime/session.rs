//! Execute a `runtime: antigravity` delegated run via `agy acp`.

use std::path::PathBuf;

use tokio::sync::watch;

use rho_tools::cancellation::RunCancellation;

use crate::{
    acp_runtime::{self, AcpSessionRequest},
    antigravity_runtime::tools::AntigravityTool,
    cli_runtime::{parent_messages::ParentMessageInbox, CliPrompt, CliSessionOverrides},
    permission::PermissionMode,
    prompt_policy::PromptPolicy,
    run_artifacts::RunArtifactIdentity,
    subagent::RunStatus,
};

use super::policy::AntigravityAcpPolicy;

/// Inputs for one Antigravity subagent run, including bound runtime values.
pub(crate) struct AntigravitySessionRequest {
    /// Extend is appended to agy's system prompt; Replace is rejected (agy
    /// only appends).
    pub(crate) system_prompt: PromptPolicy,
    /// Bound snapshot stamped onto `result.json`; the model comes from here.
    pub(crate) identity: RunArtifactIdentity,
    /// Declared tools; the fence narrows them for the permission mode.
    pub(crate) tools: Vec<AntigravityTool>,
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

/// Run one Antigravity session to completion, writing the subagent contract.
pub(crate) async fn run_session(request: AntigravitySessionRequest) -> anyhow::Result<()> {
    let AntigravitySessionRequest {
        system_prompt,
        identity,
        tools,
        prompt,
        output_file,
        cwd,
        permission_mode,
        cancellation,
        status_tx,
        started_status,
        parent_messages,
        overrides,
        environment,
    } = request;
    let policy = AntigravityAcpPolicy::new(
        identity.model.clone(),
        tools,
        permission_mode,
        cwd.clone(),
        system_prompt,
    );
    // A daemon session serves its agent rho's tools (see
    // `acp_runtime::agent_tools`).
    let policy = match overrides.agent_tools {
        Some(_) => policy.serving_rho_tools(),
        None => policy,
    };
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
