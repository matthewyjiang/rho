//! Execute a `runtime: devin` run via `devin acp --cloud`.

use std::path::PathBuf;

use tokio::sync::watch;

use rho_tools::cancellation::RunCancellation;

use crate::{
    acp_runtime::{self, AcpSessionRequest},
    cli_runtime::{
        parent_messages::ParentMessageInbox, CliExecutable, CliPrompt, CliSessionOverrides,
    },
    permission::PermissionMode,
    run_artifacts::RunArtifactIdentity,
    session_environment::Ambient,
    subagent::RunStatus,
};

use super::policy::DevinAcpPolicy;

/// Inputs for one Devin run, including bound runtime values.
pub(crate) struct DevinSessionRequest {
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
    /// Devin takes no system prompt: a run that starts its session carries
    /// the agent's instructions in the preamble, which the caller put there.
    pub(crate) overrides: CliSessionOverrides,
    /// The environment the agent runs in: its session's when the run
    /// launched (#1659).
    pub(crate) environment: Ambient,
}

/// Run one Devin session to completion, writing the subagent contract.
pub(crate) async fn run_session(request: DevinSessionRequest) -> anyhow::Result<()> {
    let DevinSessionRequest {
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
    let mut policy = DevinAcpPolicy::new(identity.model.clone(), permission_mode, cwd.clone());
    // A signed-out CLI, or work Devin could not see, fails the run before
    // anything starts.
    let (signed_out, workspace) = tokio::join!(
        sign_in_refusal(overrides.executable.as_ref(), &environment),
        super::workspace::read(&cwd, &environment)
    );
    match (signed_out, workspace) {
        (Some(refusal), _) | (None, Err(refusal)) => policy = policy.refusing(refusal),
        (None, Ok(workspace)) => {
            overrides.append_preamble(workspace.note);
            policy = policy.with_repository(workspace.repository);
        }
    }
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

/// Why the run must not start for want of a sign-in
/// ([`super::auth::refusal`]). A run whose caller froze the `devin` it runs
/// (a workflow node) asks no other `devin`: only the frozen one, checked as
/// it spawns, may run, and it meets a signed-out CLI on its own.
async fn sign_in_refusal(frozen: Option<&CliExecutable>, environment: &Ambient) -> Option<String> {
    match frozen {
        Some(_) => None,
        None => super::auth::refusal(environment).await,
    }
}

#[cfg(all(test, unix))]
#[path = "session_tests.rs"]
mod tests;
