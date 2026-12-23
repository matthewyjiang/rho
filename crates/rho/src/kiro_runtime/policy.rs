//! Kiro's answers to the generic ACP runtime (`kiro-cli acp`).
//!
//! The fence is per run ([`super::fence`]): rho's own agent travels in
//! `_meta.kiro.customAgents`, and the session mode of the same name selects
//! it.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use agent_client_protocol::{
    v1::schema::{
        AuthMethod, AuthMethodId, InitializeResponse, Meta, RequestPermissionRequest,
        SessionConfigOption, SessionModeId, SessionUpdate, ToolKind,
    },
    Error,
};
use serde_json::{json, Value};

use crate::{
    acp_runtime::{
        agent_tools::{McpToolNaming, SERVER_NAME},
        permission::PermissionDecision,
        person::{AskedCall, Attendance},
        steering, AcpAgentPolicy, AcpSpawnPlan, AgentToolCallRef, ExtensionAnswer, NestedAgents,
        SessionConfigChoice,
    },
    agent::PromptPolicy,
    cli_runtime::{status_sink::RuntimeLabel, stream_effect::StreamEffect, CliExecutable},
    permission::PermissionMode,
    runtime_sign_in::SignIn,
    session_environment::Ambient,
};

use super::{
    asked::CallFolders,
    auth, executable,
    fence::{KiroFence, AGENT_ID},
    kiro_meta,
    models::{Offered, AUTOPILOT_CONFIG_ID, MODEL_CONFIG_ID, OPTIONS_BY_MODEL},
    session_news::SessionNews,
    watch::FenceWatch,
    KIRO_LABEL,
};

/// How Kiro names an MCP server's tools to its model: `mcp_rho_<tool>`.
/// What a call runs is read from its `_meta` instead, which says the server
/// and the tool apart.
pub(crate) const MCP_TOOL_NAMING: McpToolNaming = McpToolNaming::separated_by("_");

/// How long each setup step may take. Kiro holds `session/new` for 30 s for
/// an MCP server that waits on its own sign-in, and may fetch its models or
/// itself on first use. Two other ACP clients of Kiro's, Kiro Crew and
/// cyril, both give it 90 s. A `session/load` can be slow too: of the 96 in
/// cyril's recordings of Kiro most took under 0.7 s, but one took 25.7 s
/// (`kas-workflow-live-2.26.0.jsonl`), silent for 21.6 s of them.
const STEP_BUDGET: Duration = Duration::from_secs(90);

/// Bound Kiro run policy. `prepare` must run before the session starts: it
/// gates the mode and fixes the fence.
pub(crate) struct KiroAcpPolicy {
    model: Option<String>,
    permission_mode: PermissionMode,
    attendance: Attendance,
    cwd: PathBuf,
    /// Travels as the prompt of rho's agent, on `session/new` and again on
    /// each `session/load`, so a reopened session takes the current text.
    system_prompt: PromptPolicy,
    /// Set by `prepare`; permission requests before it fail closed.
    fence: Option<KiroFence>,
    watch: FenceWatch,
    folders: CallFolders,
    news: SessionNews,
    /// What Kiro offered the run's session, when that is a new one. Its
    /// models go into the cache [`super::models::CACHE`].
    offered: Offered,
}

impl KiroAcpPolicy {
    pub(crate) fn new(
        model: Option<String>,
        permission_mode: PermissionMode,
        attendance: Attendance,
        cwd: PathBuf,
        system_prompt: PromptPolicy,
    ) -> Self {
        Self {
            model,
            permission_mode,
            attendance,
            cwd,
            system_prompt,
            fence: None,
            watch: FenceWatch::default(),
            folders: CallFolders::default(),
            news: SessionNews::default(),
            offered: Offered::default(),
        }
    }
}

impl AcpAgentPolicy for KiroAcpPolicy {
    fn label(&self) -> RuntimeLabel {
        KIRO_LABEL
    }

    fn resolve_executable(&self, environment: &Ambient) -> Result<CliExecutable, String> {
        executable::resolve(environment).map_err(|error| error.to_string())
    }

    fn spawn_plan(&self) -> Result<AcpSpawnPlan, String> {
        let fence = self.fence.ok_or("kiro: run was not prepared")?;
        Ok(AcpSpawnPlan {
            argv: executable::server_args(fence.workspace_trust()),
            cwd: self.cwd.clone(),
            env: executable::environment(),
        })
    }

    fn prepare(&mut self, _run_dir: &Path) -> Result<(), String> {
        if let PromptPolicy::Replace(_) = self.system_prompt {
            return Err(
                "kiro: `prompt: replace` is unsupported: Kiro only adds to its system prompt"
                    .into(),
            );
        }
        // Binding refuses these first; checking again keeps a run that skipped
        // binding closed, and fails through the terminal artifact.
        self.fence = Some(
            KiroFence::new(self.permission_mode, self.attendance)
                .map_err(|error| error.to_string())?,
        );
        Ok(())
    }

    fn log_path(&self, output_file: &Path) -> PathBuf {
        output_file.with_file_name(crate::subagent::LOG_FILE_NAME)
    }

    fn step_budget(&self) -> Duration {
        STEP_BUDGET
    }

    /// Kiro's V3 agent, whose permission rules the fence is written in,
    /// tells its extension methods; signed out, it may tell only how to sign
    /// in, and then refuses the session itself. Never told by its version.
    fn recognize(&self, answer: &InitializeResponse) -> Result<(), String> {
        let capabilities = answer.agent_capabilities.meta.as_ref();
        let is_v3 = capabilities
            .and_then(|meta| meta.get("kiro"))
            .is_some_and(|kiro| !kiro["extensionMethods"].is_null());
        let offers_login = answer
            .auth_methods
            .iter()
            .any(|method| method.id().to_string().starts_with("kiro-login"));
        if is_v3 || offers_login {
            return Ok(());
        }
        Err("kiro: this kiro-cli did not start Kiro's V3 agent, the one Rho can hold to a permission mode: update Kiro CLI, then try again".into())
    }

    fn wants_sign_in(&self, refused: &Error) -> bool {
        auth::wants_sign_in(refused)
    }

    fn sign_in(&self) -> Option<SignIn> {
        Some(SignIn::Kiro)
    }

    fn explain_exit(&self, log: &str) -> Option<String> {
        executable::explain_exit(log)
    }

    /// Never authenticate in a run: sign-in is interactive and belongs to
    /// `/login kiro`.
    fn auth_method(&self, _advertised: &[AuthMethod]) -> Option<AuthMethodId> {
        None
    }

    /// rho's agent, selected, and Kiro's background jobs off: rho ends the
    /// process with the turn, which would end them with it.
    fn session_meta(&self, _nested: NestedAgents) -> Option<Meta> {
        let (PromptPolicy::Extend(prompt) | PromptPolicy::Replace(prompt)) = &self.system_prompt;
        json!({"kiro": {
            "customAgents": [self.fence?.agent(prompt)],
            "modeId": AGENT_ID,
            "settings": {"universalBackgroundTool": {"enabled": false}},
        }})
        .as_object()
        .cloned()
    }

    /// Kiro keeps the agent and its rules only in its process, so each load
    /// sends them again. Without `requireExisting` Kiro opens an empty
    /// session in place of one it lost, and rho shows its own transcript.
    fn load_meta(&self, nested: NestedAgents) -> Option<Meta> {
        let mut meta = self.session_meta(nested)?;
        let kiro = meta.get_mut("kiro")?.as_object_mut()?;
        kiro.insert("requireExisting".into(), true.into());
        kiro.insert("noReplay".into(), true.into());
        Some(meta)
    }

    fn session_mode(&self) -> Option<SessionModeId> {
        Some(SessionModeId::new(AGENT_ID))
    }

    fn session_config(&self) -> Vec<SessionConfigChoice> {
        self.model
            .iter()
            .map(|model| SessionConfigChoice {
                id: MODEL_CONFIG_ID.into(),
                value: model.clone().into(),
            })
            .collect()
    }

    fn offers_by_model(&self, id: &str) -> bool {
        OPTIONS_BY_MODEL.contains(&id)
    }

    fn offers_late(&self, id: &str) -> bool {
        id == MODEL_CONFIG_ID
    }

    fn config_if_offered(&self) -> Vec<SessionConfigChoice> {
        self.fence
            .iter()
            .map(|fence| SessionConfigChoice {
                id: AUTOPILOT_CONFIG_ID.into(),
                value: fence.autopilot().into(),
            })
            .collect()
    }

    fn hear(&mut self, method: &str, params: &Value) {
        self.watch.hear(method, params);
        self.folders.hear(method, params);
        self.news.hear(method, params);
    }

    /// Keeps the options Kiro offers, its models among them, for
    /// `rho/runtime/list`.
    fn new_session_told(&mut self, options: &[SessionConfigOption]) {
        if self.offered.now(options) {
            self.offered.record();
        }
    }

    fn check_fence(&self, session: &str, options: &[SessionConfigOption]) -> Result<(), String> {
        let fence = self.fence.ok_or("kiro: run was not prepared")?;
        self.watch.check(fence, session, options)
    }

    fn steering(&self) -> steering::Dialect {
        steering::Dialect::Queued
    }

    fn steer_fate(&self, id: &str) -> Option<steering::Fate> {
        self.news.steer_fate(id)
    }

    /// Drops what is no part of the turn: a sub-agent's words, which Kiro
    /// streams on its parent's session and would read as the agent's own
    /// reply, and what Kiro marks as replayed from an earlier turn, should it
    /// come after the answer to the load that asked for no replay.
    fn shows(&self, update: &SessionUpdate) -> bool {
        let (meta, speaks) = match update {
            SessionUpdate::AgentMessageChunk(chunk) | SessionUpdate::AgentThoughtChunk(chunk) => {
                (chunk.meta.as_ref(), true)
            }
            SessionUpdate::UserMessageChunk(chunk) => (chunk.meta.as_ref(), false),
            SessionUpdate::ToolCall(call) => (call.meta.as_ref(), false),
            SessionUpdate::ToolCallUpdate(call) => (call.meta.as_ref(), false),
            SessionUpdate::Plan(plan) => (plan.meta.as_ref(), false),
            SessionUpdate::SessionInfoUpdate(info) => (info.meta.as_ref(), false),
            SessionUpdate::UsageUpdate(usage) => (usage.meta.as_ref(), false),
            _ => return true,
        };
        let replayed = kiro_meta(meta, "replay").is_some_and(|replay| replay == true);
        let of_subagent = speaks && kiro_meta(meta, "agentSubtaskId").is_some();
        !replayed && !of_subagent
    }

    fn status_effects(&self, update: &SessionUpdate) -> Vec<StreamEffect> {
        self.news.usage(update)
    }

    fn decide_permission(&self, request: &RequestPermissionRequest) -> PermissionDecision {
        self.fence
            .map_or(PermissionDecision::Reject, |fence| fence.decide(request))
    }

    fn asked_call(&self, request: &RequestPermissionRequest) -> AskedCall {
        self.folders.asked_call(request, &self.cwd)
    }

    /// A permission ask names the MCP server and tool in its own `_meta`; a
    /// `tool_call` names the server in its, and both in its title,
    /// `@<server>/<tool>`.
    fn agent_tool<'a>(&self, call: AgentToolCallRef<'a>) -> Option<&'a str> {
        if let Some(ask) = call.ask {
            let identity = &kiro_meta(Some(ask), "mcpTool")?["identity"];
            return (identity["serverName"] == SERVER_NAME)
                .then(|| identity["toolName"].as_str())
                .flatten();
        }
        let server = kiro_meta(call.meta, "serverName")?;
        if server != SERVER_NAME || call.kind != Some(ToolKind::Other) {
            return None;
        }
        let (server, tool) = call.title?.strip_prefix('@')?.split_once('/')?;
        (server == SERVER_NAME).then_some(tool)
    }

    /// Kiro reads an error as a refusal, so a request rho cannot answer
    /// gets one.
    fn answer_extension(&self, _method: &str, _params: &Value) -> Option<ExtensionAnswer> {
        None
    }
}

#[cfg(test)]
#[path = "policy_tests.rs"]
mod tests;
