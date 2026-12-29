//! Execute a `runtime: claude-cli` delegated run via `claude-agent-acp`.

use std::path::PathBuf;

use tokio::sync::watch;

use rho_tools::cancellation::RunCancellation;

use crate::{
    acp_runtime::{self, AcpSessionRequest},
    cli_runtime::{
        parent_messages::ParentMessageInbox, status_sink::RuntimeLabel, CliPrompt,
        CliSessionOverrides,
    },
    permission::PermissionMode,
    prompt_policy::PromptPolicy,
    run_artifacts::RunArtifactIdentity,
    subagent::RunStatus,
};

use super::fence::ClaudeFence;
use super::policy::{ClaudeAcpPolicy, ClaudeSessionShape};
use crate::acp_runtime::person::Attendance;

/// Claude Code labels for the shared artifact sink. ACP session ids are
/// Claude session ids, so the bundled CLI resumes them.
pub const CLAUDE_LABEL: RuntimeLabel = RuntimeLabel {
    starting_activity: "starting claude",
    program: "claude code",
    resume_command: Some("claude-agent-acp --cli"),
    session_label: "claude session",
    cost_label: "claude cost",
};

/// Whether a run leaves a resumable Claude session behind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionPersistence {
    /// Delegated runs publish the session id so the user can resume it.
    Keep,
    /// Rho's own one-shot calls would otherwise fill the user's session list,
    /// and the child of an unsaved run leaves nothing to resume either.
    Discard,
}

/// Inputs for one Claude subagent run, including bound runtime values.
pub struct ClaudeSessionRequest {
    /// Carried as `_meta.systemPrompt`: Replace replaces Claude's system
    /// prompt and Extend appends to it.
    pub system_prompt: PromptPolicy,
    /// Bound snapshot stamped onto `result.json`. Model and reasoning come
    /// from here so they cannot drift from the Starting identity.
    pub identity: RunArtifactIdentity,
    pub tools: Vec<String>,
    pub inherit_claude_config: bool,
    /// Exact Claude turn cap, set from the step limit at bind time.
    pub max_turns: u64,
    pub prompt: CliPrompt,
    pub output_file: PathBuf,
    pub cwd: PathBuf,
    pub permission_mode: PermissionMode,
    pub cancellation: RunCancellation,
    pub status_tx: Option<watch::Sender<RunStatus>>,
    /// Starting status the launcher already wrote to `result.json`.
    pub started_status: Option<RunStatus>,
    /// Steered into the running turn, or sent as the next one.
    pub parent_messages: Option<ParentMessageInbox>,
    /// Rate-limit cache path. Tests inject a temp path so runs never touch
    /// the host cache.
    pub rate_limit_state_path: Option<PathBuf>,
    pub overrides: CliSessionOverrides,
    pub persistence: SessionPersistence,
    /// The environment the agent runs in: its session's when the run
    /// launched (#1659).
    pub environment: crate::ambient::Ambient,
}

impl ClaudeSessionRequest {
    /// Whether Claude reads the project's AGENTS.md files itself in this
    /// run: only where its fence loads project settings. A run its fence
    /// refuses fails before spawn, so its answer there is moot.
    pub fn reads_project_instructions(&self) -> bool {
        ClaudeFence::new(
            self.permission_mode,
            &self.tools,
            self.inherit_claude_config,
            Attendance::of(self.overrides.person.as_ref()),
        )
        .is_ok_and(|fence| fence.loads_project_settings())
    }
}

/// Run one Claude session to completion, writing the subagent contract.
pub async fn run_session(request: ClaudeSessionRequest) -> anyhow::Result<()> {
    let ClaudeSessionRequest {
        system_prompt,
        identity,
        tools,
        inherit_claude_config,
        max_turns,
        prompt,
        output_file,
        cwd,
        permission_mode,
        cancellation,
        status_tx,
        started_status,
        parent_messages,
        rate_limit_state_path,
        overrides,
        persistence,
        environment,
    } = request;
    let policy = ClaudeAcpPolicy::delegated(
        ClaudeSessionShape {
            system_prompt,
            model: identity.model.clone(),
            reasoning: identity.reasoning,
            tools,
            max_turns,
            persistence,
        },
        permission_mode,
        inherit_claude_config,
        Attendance::of(overrides.person.as_ref()),
        cwd.clone(),
        rate_limit_state_path,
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
