//! The launch for a bound agent: a Rho child, or the session request for a
//! CLI runtime (Claude Code, Antigravity) built from the bound agent
//! plus what one run launches with, including the environment it runs in
//! (#1659).

use super::{BoundAgent, BoundRuntime};

/// What one launch of a bound agent starts with besides the agent itself.
/// A CLI runtime's session request takes all of it; a Rho agent ignores it,
/// since its child run takes the same values from its launch request.
pub(crate) struct CliRunInputs {
    pub(crate) prompt: String,
    pub(crate) output_file: std::path::PathBuf,
    pub(crate) cwd: std::path::PathBuf,
    pub(crate) cancellation: rho_tools::cancellation::RunCancellation,
    pub(crate) status_tx: Option<tokio::sync::watch::Sender<crate::subagent::RunStatus>>,
    pub(crate) started_status: Option<crate::subagent::RunStatus>,
    /// The environment a CLI agent runs in and is found on: its session's
    /// when the run launched (#1659).
    pub(crate) environment: crate::session_environment::Ambient,
}

/// Exhaustive launch target after bind. The session task matches this instead
/// of probing Claude-then-Rho.
pub(in crate::app) enum Launch {
    Rho(BoundAgent),
    ClaudeCli(crate::claude_runtime::session::ClaudeSessionRequest),
    Antigravity(crate::antigravity_runtime::session::AntigravitySessionRequest),
}

impl BoundAgent {
    /// The launch for this agent: a CLI runtime's session request built
    /// from `run`, or the agent itself for a Rho child, which leaves `run`
    /// unused.
    pub(in crate::app) fn into_launch(self, run: CliRunInputs) -> Launch {
        let CliRunInputs {
            prompt,
            output_file,
            cwd,
            cancellation,
            status_tx,
            started_status,
            environment,
        } = run;
        let identity = self.artifact_identity();
        match self.runtime {
            BoundRuntime::Rho { .. } => Launch::Rho(self),
            BoundRuntime::ClaudeCli {
                tools,
                inherit_claude_config,
                permission_mode,
                max_turns,
                // Both are already in `identity`.
                model: _,
                reasoning: _,
            } => Launch::ClaudeCli(crate::claude_runtime::session::ClaudeSessionRequest {
                system_prompt: self.definition.prompt.clone(),
                identity,
                tools,
                inherit_claude_config,
                permission_mode,
                max_turns,
                prompt,
                output_file,
                cwd,
                cancellation,
                status_tx,
                started_status,
                parent_messages: None,
                rate_limit_state_path: None,
                overrides: Default::default(),
                // A saved parent's; the executor sets the parent's own.
                persistence: crate::session::SessionPersistence::Saved,
                environment,
            }),
            BoundRuntime::Antigravity {
                tools,
                permission_mode,
                // Already in `identity`.
                model: _,
            } => Launch::Antigravity(
                crate::antigravity_runtime::session::AntigravitySessionRequest {
                    system_prompt: self.definition.prompt.clone(),
                    identity,
                    tools,
                    prompt,
                    output_file,
                    cwd,
                    permission_mode,
                    cancellation,
                    status_tx,
                    started_status,
                    parent_messages: None,
                    overrides: Default::default(),
                    environment,
                },
            ),
        }
    }
}

/// A bound agent on an external runtime (Claude Code, Antigravity), which
/// runs its turns itself over ACP. Only [`BoundAgent::into_external`] makes
/// one, so it never holds a Rho agent.
#[derive(Clone)]
pub(crate) struct ExternalAgent {
    agent: BoundAgent,
    permission_mode: crate::permission::PermissionMode,
}

/// One run of an [`ExternalAgent`]: its runtime's session request.
pub(in crate::app) enum ExternalLaunch {
    ClaudeCli(crate::claude_runtime::session::ClaudeSessionRequest),
    Antigravity(crate::antigravity_runtime::session::AntigravitySessionRequest),
}

impl BoundAgent {
    /// This agent as one on an external runtime, or itself back when Rho's
    /// own loop runs it.
    pub(crate) fn into_external(self) -> Result<ExternalAgent, BoundAgent> {
        let permission_mode = match &self.runtime {
            BoundRuntime::Rho { .. } => return Err(self),
            BoundRuntime::ClaudeCli {
                permission_mode, ..
            }
            | BoundRuntime::Antigravity {
                permission_mode, ..
            } => *permission_mode,
        };
        Ok(ExternalAgent {
            agent: self,
            permission_mode,
        })
    }
}

impl ExternalAgent {
    pub(crate) fn agent(&self) -> &BoundAgent {
        &self.agent
    }

    /// The permission mode the agent was bound in, which its runs keep.
    pub(crate) fn permission_mode(&self) -> crate::permission::PermissionMode {
        self.permission_mode
    }

    /// The session request of one run of the agent, built from `run`.
    pub(in crate::app) fn launch(&self, run: CliRunInputs) -> ExternalLaunch {
        match self.agent.clone().into_launch(run) {
            Launch::ClaudeCli(request) => ExternalLaunch::ClaudeCli(request),
            Launch::Antigravity(request) => ExternalLaunch::Antigravity(request),
            Launch::Rho(_) => unreachable!("an external agent is bound to an external runtime"),
        }
    }
}

impl ExternalLaunch {
    /// The seams the run's caller may replace.
    pub(in crate::app) fn overrides_mut(&mut self) -> &mut crate::cli_runtime::CliSessionOverrides {
        match self {
            Self::ClaudeCli(request) => &mut request.overrides,
            Self::Antigravity(request) => &mut request.overrides,
        }
    }

    /// Runs the agent once, to the run's end.
    pub(in crate::app) async fn run(self) -> anyhow::Result<()> {
        match self {
            Self::ClaudeCli(request) => crate::claude_runtime::session::run_session(request).await,
            Self::Antigravity(request) => {
                crate::antigravity_runtime::session::run_session(request).await
            }
        }
    }
}
