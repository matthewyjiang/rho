//! Claude Code's answers to the generic ACP runtime (`claude-agent-acp`).
//!
//! Everything Claude-specific rides `session/new` `_meta` (see the module
//! docs for the recorded protocol facts): the system prompt as
//! `_meta.systemPrompt`, and model, effort, the turn cap, tools, and the
//! settings fence as `_meta.claudeCode.options`, which the adapter passes to
//! the Claude Agent SDK. The Claude session mode and the permission answers
//! come from the [`ClaudeFence`].

use std::path::{Path, PathBuf};

use agent_client_protocol::v1::schema::{
    AuthMethod, AuthMethodId, Meta, RequestPermissionRequest, SessionConfigOption, SessionModeId,
    SessionUpdate,
};
use serde_json::{json, Map, Value};

use crate::{
    acp_runtime::{
        agent_tools::McpToolNaming, permission::PermissionDecision, person::Attendance,
        AcpAgentPolicy, AcpProtocol, AcpSpawnPlan, AgentToolCallRef, ExtensionAnswer, NestedAgents,
    },
    cli_runtime::{
        status_sink::{RateLimitRecorder, RuntimeLabel},
        stream_effect::{RateLimitInfo, StatusPatch, StreamEffect},
        CliExecutable,
    },
    permission::PermissionMode,
    prompt_policy::PromptPolicy,
    runtime_sign_in::SignIn,
};

use super::{
    executable,
    fence::{self, ClaudeFence, ClaudeFenceError},
    rate_limit::ClaudeRateLimitRecorder,
    session::{SessionPersistence, CLAUDE_LABEL},
};

/// How Claude Code names an MCP server's tools: `mcp__rho__<tool>`.
pub const MCP_TOOL_NAMING: McpToolNaming = McpToolNaming::separated_by("__");

/// `usage_update._meta` key carrying the SDK's rate-limit event.
const RATE_LIMIT_META: &str = "_claude/rateLimit";
/// `usage_update._meta` key naming the model that produced the usage.
const MODEL_META: &str = "_claude/model";
/// The adapter's highest-priority session model source.
const MODEL_ENV: &str = "ANTHROPIC_MODEL";
/// How long Claude Code waits on one MCP tool call, in milliseconds.
const MCP_TOOL_TIMEOUT_ENV: &str = "MCP_TOOL_TIMEOUT";
/// No limit, as Rho's own tool calls have none: a question waits on a
/// person. Receipt: Claude Code 2.1.333 failed a call to a server Rho
/// served over ACP at 60 s by default ("The operation timed out"), and
/// with this value a 65 s and a 90 s call both returned. It is the
/// largest JavaScript timer delay (2^31 - 1 ms, about 24.8 days); a larger
/// one fires at once.
const MCP_TOOL_TIMEOUT_MS: &str = "2147483647";
/// Set to `0`, gives Claude Code `TodoWrite`, which it otherwise leaves out
/// for its `TaskCreate` family. Receipt: Claude Code 2.1.333, bundled with
/// claude-agent-acp 0.114.0, listed no `TodoWrite` to its model when
/// `tools` named it, on Opus 5.5 and 5.6, Sonnet 5 and Haiku 4.5, and did on
/// each with this at `0`. The adapter reports its checklist as the plan.
const TASKS_ENV: &str = "CLAUDE_CODE_ENABLE_TASKS";

/// What one Claude session is asked to be.
#[derive(Clone, Debug)]
pub(crate) struct ClaudeSessionShape {
    pub(crate) system_prompt: PromptPolicy,
    /// Pass-through Claude model name or alias; `None` inherits Claude's.
    pub(crate) model: Option<String>,
    pub(crate) reasoning: Option<rho_providers::reasoning::ReasoningLevel>,
    /// Declared `tools:` entries, including specifiers.
    pub(crate) tools: Vec<String>,
    pub(crate) max_turns: u64,
    /// Whether the conversation stays resumable in Claude's session store.
    pub(crate) persistence: SessionPersistence,
}

impl ClaudeSessionShape {
    /// Whether its checklist is `TodoWrite`: listed, and none of the
    /// `TaskCreate` family, which Claude Code offers only instead of it.
    fn wants_todo_write(&self) -> bool {
        let tools = fence::tool_base_names(&self.tools);
        let lists = |name: &str| tools.iter().any(|tool| tool == name);
        lists("TodoWrite")
            && !["TaskCreate", "TaskGet", "TaskList", "TaskUpdate"]
                .into_iter()
                .any(lists)
    }
}

pub(crate) struct ClaudeAcpPolicy {
    shape: ClaudeSessionShape,
    /// A refused mode is kept so `prepare` fails the run through its terminal
    /// artifact before anything reaches the agent.
    fence: Result<ClaudeFence, ClaudeFenceError>,
    cwd: PathBuf,
    /// Rate-limit cache path. Tests inject a temp path so runs never touch
    /// the host cache.
    rate_limit_state_path: Option<PathBuf>,
}

impl ClaudeAcpPolicy {
    /// A delegated run under the bound Rho permission mode.
    pub(crate) fn delegated(
        shape: ClaudeSessionShape,
        permission_mode: PermissionMode,
        inherit_claude_config: bool,
        attendance: Attendance,
        cwd: PathBuf,
        rate_limit_state_path: Option<PathBuf>,
    ) -> Self {
        Self {
            fence: ClaudeFence::new(
                permission_mode,
                &shape.tools,
                inherit_claude_config,
                attendance,
            ),
            shape,
            cwd,
            rate_limit_state_path,
        }
    }

    /// One of Rho's own no-tools questions, independent of the host mode.
    pub(crate) fn headless(shape: ClaudeSessionShape, cwd: PathBuf) -> Self {
        Self {
            shape,
            fence: Ok(ClaudeFence::headless()),
            cwd,
            rate_limit_state_path: None,
        }
    }

    /// `None` only for a refused mode, which `prepare` has already failed.
    fn fence(&self) -> Option<&ClaudeFence> {
        self.fence.as_ref().ok()
    }

    /// `_meta` for `session/new`; requires a fence. Claude's own subagent
    /// tools are on only where the run records the children they start.
    fn meta(&self, fence: &ClaudeFence, nested: NestedAgents) -> Meta {
        let shape = &self.shape;
        let mut options = Map::new();
        let mut tools = fence::tool_base_names(&shape.tools);
        // Claude's subagent tools: off, or on with the run recording them.
        let (nested_tools, nested_off) = match fence.nested_agents(nested) {
            NestedAgents::Off => (&[][..], Some(fence::NESTED_AGENT_TOOLS)),
            NestedAgents::Recorded => (&fence::NESTED_AGENT_TOOLS[..], None),
        };
        for &added in fence.added_tools().iter().chain(nested_tools) {
            if !tools.iter().any(|tool| tool == added) {
                tools.push(added.to_owned());
            }
        }
        options.insert("tools".into(), json!(tools));
        let allowed = match fence.allows_declared_tools() {
            true => fence::allowed_tool_entries(&shape.tools),
            false => Vec::new(),
        };
        if !allowed.is_empty() {
            options.insert("allowedTools".into(), json!(allowed));
        }
        if let Some(off) = nested_off {
            options.insert("disallowedTools".into(), json!(off));
        }
        options.insert("settingSources".into(), json!(fence.setting_sources()));
        options.insert("strictMcpConfig".into(), json!(true));
        options.insert("maxTurns".into(), json!(shape.max_turns));
        // The adapter predicts a follow-up prompt per turn by default; Rho
        // never shows it.
        options.insert("promptSuggestions".into(), json!(false));
        if let Some(model) = &shape.model {
            options.insert("model".into(), json!(model));
        }
        if let Some(effort) = shape.reasoning.and_then(super::models::claude_effort) {
            options.insert("effort".into(), json!(effort));
        }
        if shape.persistence == SessionPersistence::Discard {
            options.insert("persistSession".into(), json!(false));
        }
        let mut meta = Map::new();
        // A string replaces Claude's system prompt; `append` extends it.
        match &shape.system_prompt {
            PromptPolicy::Replace(text) => {
                meta.insert("systemPrompt".into(), json!(text));
            }
            PromptPolicy::Extend(text) if !text.trim().is_empty() => {
                meta.insert("systemPrompt".into(), json!({ "append": text }));
            }
            PromptPolicy::Extend(_) => {}
        }
        meta.insert("claudeCode".into(), json!({ "options": options }));
        meta
    }
}

impl AcpAgentPolicy for ClaudeAcpPolicy {
    fn label(&self) -> RuntimeLabel {
        CLAUDE_LABEL
    }

    fn resolve_executable(
        &self,
        environment: &crate::ambient::Ambient,
    ) -> Result<CliExecutable, String> {
        executable::resolve(environment).map_err(|error| error.to_string())
    }

    /// The adapter takes no arguments: identity rides `session/new`. It runs
    /// its bundled Claude CLI, so a stray `CLAUDE_CODE_EXECUTABLE` is the
    /// user's own override.
    ///
    /// A model pin also goes in `ANTHROPIC_MODEL`: the adapter picks the
    /// session model from that variable, then the user's `settings.model`
    /// (read whatever `settingSources` says), and never from the `model`
    /// option, so without it a settings file would replace the pin.
    fn spawn_plan(&self) -> Result<AcpSpawnPlan, String> {
        let env = self
            .shape
            .model
            .iter()
            .map(|model| (MODEL_ENV.into(), model.into()))
            .chain([(MCP_TOOL_TIMEOUT_ENV.into(), MCP_TOOL_TIMEOUT_MS.into())])
            .chain(
                self.shape
                    .wants_todo_write()
                    .then(|| (TASKS_ENV.into(), "0".into())),
            )
            .collect();
        Ok(AcpSpawnPlan {
            argv: Vec::new(),
            cwd: self.cwd.clone(),
            env,
        })
    }

    /// Binding refuses these modes first; failing here keeps a run that
    /// skipped binding closed.
    fn prepare(&mut self, _run_dir: &Path) -> Result<(), String> {
        self.fence.as_ref().map(|_| ()).map_err(ToString::to_string)
    }

    fn log_path(&self, output_file: &Path) -> PathBuf {
        output_file.with_file_name(crate::subagent::LOG_FILE_NAME)
    }

    /// Never authenticate in a run: sign-in is interactive and belongs to
    /// `/login claude-code`. A signed-out Claude fails the prompt with
    /// "Authentication required".
    fn auth_method(&self, _advertised: &[AuthMethod]) -> Option<AuthMethodId> {
        None
    }

    fn sign_in(&self) -> Option<SignIn> {
        Some(SignIn::ClaudeCode)
    }

    fn session_mode(&self) -> Option<SessionModeId> {
        self.fence()
            .map(|fence| SessionModeId::new(fence.session_mode()))
    }

    fn session_meta(&self, nested: NestedAgents) -> Option<Meta> {
        self.fence().map(|fence| self.meta(fence, nested))
    }

    /// Keeps the options the adapter offered, for `rho/runtime/list`.
    fn config_seen(&self, options: &[SessionConfigOption]) {
        super::models::OPTIONS_CACHE.record(options);
    }

    /// Claude asks only outside its own approvals: in Plan and `default`
    /// that is outside the fence, and under `bypassPermissions` it is a
    /// bypass-immune safety check or ask rule. Unattended, Rho rejects
    /// each, as `claude -p` did; attended, the fence says which the person
    /// answers.
    fn decide_permission(&self, request: &RequestPermissionRequest) -> PermissionDecision {
        self.fence()
            .map_or(PermissionDecision::Reject, |fence| fence.decide(request))
    }

    /// claude-agent-acp names the tool a call is of as Claude Code names an
    /// MCP tool ([`MCP_TOOL_NAMING`]): on v1 in `_meta.claudeCode.toolName`,
    /// on v2 in the call's `name`, which 0.114.0 moves it to.
    /// `strictMcpConfig` keeps every server but the run's own out, so one
    /// named for Rho's server is Rho's.
    fn agent_tool<'a>(&self, call: AgentToolCallRef<'a>) -> Option<&'a str> {
        let from_meta = call
            .meta
            .and_then(|meta| meta.get("claudeCode")?.get("toolName")?.as_str());
        MCP_TOOL_NAMING.tool_of(from_meta.or(call.name)?)
    }

    /// claude-agent-acp 0.114.0 speaks v2, which reports Claude's own
    /// subagents and background work; an older adapter answers v1.
    fn protocol(&self) -> AcpProtocol {
        AcpProtocol::V2
    }

    fn leave_plan(&mut self, to: PermissionMode) -> bool {
        self.fence.as_mut().is_ok_and(|fence| fence.leave_plan(to))
    }

    /// A form (`AskUserQuestion`) arrives as `elicitation/create`, which
    /// the driver puts to the person; the adapter sends no other request
    /// Rho answers.
    fn answer_extension(&self, _method: &str, _params: &Value) -> Option<ExtensionAnswer> {
        None
    }

    fn rate_limit_recorder(&self) -> Option<Box<dyn RateLimitRecorder>> {
        Some(Box::new(ClaudeRateLimitRecorder::new(
            self.rate_limit_state_path.clone(),
        )))
    }

    /// Usage updates carry the SDK's rate-limit event and the concrete model
    /// an alias such as `opus` resolved to.
    fn status_effects(&self, update: &SessionUpdate) -> Vec<StreamEffect> {
        let SessionUpdate::UsageUpdate(usage) = update else {
            return Vec::new();
        };
        let Some(meta) = usage.meta.as_ref() else {
            return Vec::new();
        };
        let mut effects = Vec::new();
        if let Some(info) = meta.get(RATE_LIMIT_META).and_then(rate_limit_info) {
            effects.push(StreamEffect::RateLimit(info));
        }
        if let Some(model) = meta.get(MODEL_META).and_then(Value::as_str) {
            effects.push(StreamEffect::Status(StatusPatch {
                runtime_model: Some(model.to_owned()),
                ..StatusPatch::default()
            }));
        }
        effects
    }
}

/// The SDK's rate-limit event: one window at the top level, with every
/// window's utilization under `unifiedWindows`.
fn rate_limit_info(event: &Value) -> Option<RateLimitInfo> {
    let mut info: RateLimitInfo = serde_json::from_value(event.clone()).ok()?;
    if info.utilization.is_none() {
        info.utilization = event
            .get("unifiedWindows")
            .and_then(|windows| windows.get(info.window_key()))
            .and_then(|window| window.get("utilization"))
            .and_then(Value::as_f64);
    }
    Some(info)
}

#[cfg(test)]
#[path = "policy_tests.rs"]
mod tests;
