//! Execute a `runtime: kiro` run via `kiro-cli acp`.

use std::path::PathBuf;

use tokio::sync::watch;

use rho_tools::cancellation::RunCancellation;

use crate::{
    acp_runtime::{self, person::Attendance, AcpSessionRequest},
    cli_runtime::{parent_messages::ParentMessageInbox, CliPrompt, CliSessionOverrides},
    permission::PermissionMode,
    prompt_policy::PromptPolicy,
    run_artifacts::RunArtifactIdentity,
    subagent::RunStatus,
};

use super::policy::KiroAcpPolicy;

/// Inputs for one Kiro run, including bound runtime values.
pub(crate) struct KiroSessionRequest {
    /// Extend goes after Kiro's own system prompt, in the agent rho sends
    /// it; Replace is rejected.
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

/// Run one Kiro session to completion, writing the subagent contract.
pub(crate) async fn run_session(request: KiroSessionRequest) -> anyhow::Result<()> {
    let KiroSessionRequest {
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
        overrides,
        environment,
    } = request;
    let policy = KiroAcpPolicy::new(
        identity.model.clone(),
        permission_mode,
        Attendance::of(overrides.person.as_ref()),
        cwd.clone(),
        system_prompt,
    );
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
