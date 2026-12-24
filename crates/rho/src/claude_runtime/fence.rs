//! Claude's per-run fence: which built-ins exist, which settings Claude loads,
//! the Claude session mode, and who answers the permission requests Claude
//! sends: Rho, which rejects them, or the person who attends the run.
//!
//! All derive from the Rho permission mode, whether a person attends, the
//! declared `tools:`, and `inherit_claude_config`, and travel as
//! `_meta.claudeCode.options` on `session/new` plus `session/set_mode` (see
//! `policy`):
//!
//! | Rho mode | Claude mode | settings loaded, unattended | attended | permission answers, unattended | attended |
//! |---|---|---|---|---|---|
//! | Plan | `plan` | inherited or project | none | reject | the person approves a plan exit (`ExitPlanMode`), else reject |
//! | Bypass | `bypassPermissions` | inherited or project | inherited or project | reject (bypass-immune asks only) | the person |
//! | Auto, Allow edits | `default` | none | none | reject | reject |
//! | Supervised | `default` | refused | none | refused | the person |
//!
//! Unattended, the declared tools run without asking (`allowedTools`);
//! where a person answers, none do, so Claude asks before each tool outside
//! its own read-only set. Attended Plan adds `ExitPlanMode` to the declared
//! tools, so Claude can put its plan to the person.
//!
//! A plan the person approves moves the run to Supervised: Claude's
//! `allow_once` answer to `ExitPlanMode` switches it to `default`. Attended
//! Plan loads no settings, so no rule approves a tool after the switch
//! either.
//!
//! Claude's own subagent tools (`Task`, `Agent`) stay off unless the run
//! records the subagents they start, and even then only where no settings
//! load or Claude runs `bypassPermissions` ([`ClaudeFence::nested_agents`]).
//! A daemon session's runs record them; a run the `agent` tool delegates
//! does only when its host follows it and its definition declares a bare
//! `Task` or `Agent` ([`declares_nested_agents`]).
//!
//! Auto and Allow edits reproduce Claude `dontAsk`: Claude runs read-only
//! tools and `allowedTools` entries without asking and asks Rho for anything
//! else, which Rho rejects. Claude also auto-approves read-only Bash, so those
//! modes refuse unless every declared tool is proven to stay inside the Rho
//! approval class ([`ClaudeFence::new`]).

use std::sync::LazyLock;

use rho_providers::{model::ReasoningLevelSet, reasoning::ReasoningLevel};
use rho_sdk::{CapabilityKind, PolicyDecision};

use agent_client_protocol::v1::schema::{RequestPermissionRequest, ToolKind};

use crate::{
    acp_runtime::{
        permission::{Asking, PermissionDecision},
        person::Attendance,
        NestedAgents,
    },
    permission::PermissionMode,
};

/// Claude's tool that asks to leave plan mode with a plan.
const PLAN_EXIT_TOOL: &str = "ExitPlanMode";

/// Claude's tools that start agents of its own: off unless the run records
/// the agents they start (`NestedAgents`); else Rho owns delegation.
pub(crate) const NESTED_AGENT_TOOLS: [&str; 2] = ["Task", "Agent"];

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ClaudeFenceError {
    #[error(
        "claude-cli agents cannot run in Auto or Allow edits unless the child stays \
on its declared tools: Claude auto-approves read-only Bash and allowedTools \
entries. Rho therefore refuses when inherit_claude_config is true, when a tool \
uses a specifier (for example Bash(git *)), or when any declared tool is not \
proven to stay inside that Rho approval class. Unknown Claude, plugin, and MCP \
names fail closed. Switch to Plan or Bypass, use only proven no-prompt tools, \
or disable inherited Claude config."
    )]
    Unbound,
    #[error(
        "claude-cli agents cannot run in Supervised permission mode unattended: \
only a daemon session a person opened, or one that reports to the session that \
started it, can ask you for approval. Switch to \
Auto, Allow edits, Plan, or Bypass, or change the agent. Auto and Allow edits \
only work when every tool is proven not to bypass that Rho approval class and \
inherit_claude_config is false."
    )]
    SupervisedUnsupported,
}

/// claude-agent-acp session modes Rho sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClaudeMode {
    Plan,
    BypassPermissions,
    /// Asks before non-read-only tools.
    Default,
}

/// Who answers Claude's permission requests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answers {
    /// Rho rejects every request.
    Reject,
    /// The person who attends the run answers each.
    Person,
    /// Rho rejects every request but a plan exit, which the person
    /// answers.
    PlanExitOnly,
}

/// Which Claude settings files the session loads (SDK `settingSources`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingSources {
    /// User, project, and local settings: `inherit_claude_config: true`.
    Inherited,
    /// Project settings only.
    Project,
    /// Nothing, so no hook or permission rule can widen the fence.
    None,
}

/// The fence for one run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ClaudeFence {
    mode: ClaudeMode,
    settings: SettingSources,
    answers: Answers,
}

impl ClaudeFence {
    pub(crate) fn new(
        mode: PermissionMode,
        tools: &[String],
        inherit_claude_config: bool,
        attendance: Attendance,
    ) -> Result<Self, ClaudeFenceError> {
        let configured = if inherit_claude_config {
            SettingSources::Inherited
        } else {
            SettingSources::Project
        };
        match (mode, attendance) {
            // Claude puts its plan to the person, and after they approve it
            // carries it out in `default`, where no settings rule may
            // approve a tool before the person sees it.
            (PermissionMode::Plan, Attendance::Attended) => Ok(Self {
                mode: ClaudeMode::Plan,
                settings: SettingSources::None,
                answers: Answers::PlanExitOnly,
            }),
            (PermissionMode::Plan, Attendance::Unattended) => Ok(Self {
                mode: ClaudeMode::Plan,
                settings: configured,
                answers: Answers::Reject,
            }),
            (PermissionMode::Bypass, _) => Ok(Self {
                mode: ClaudeMode::BypassPermissions,
                settings: configured,
                answers: match attendance {
                    Attendance::Attended => Answers::Person,
                    Attendance::Unattended => Answers::Reject,
                },
            }),
            (PermissionMode::Auto | PermissionMode::AllowEdits, _) => {
                if preserves_bound_set(mode, tools, inherit_claude_config) {
                    // Claude's `dontAsk`: its own auto-approvals run, every
                    // ask is refused, and no settings can widen that.
                    Ok(Self {
                        mode: ClaudeMode::Default,
                        settings: SettingSources::None,
                        answers: Answers::Reject,
                    })
                } else {
                    Err(ClaudeFenceError::Unbound)
                }
            }
            // Claude asks before every tool outside its read-only set, and
            // no settings rule approves one before the person sees it.
            (PermissionMode::Supervised, Attendance::Attended) => Ok(Self::supervised()),
            (PermissionMode::Supervised, Attendance::Unattended) => {
                Err(ClaudeFenceError::SupervisedUnsupported)
            }
        }
    }

    fn supervised() -> Self {
        Self {
            mode: ClaudeMode::Default,
            settings: SettingSources::None,
            answers: Answers::Person,
        }
    }

    /// Whether Claude's subagent tools are on, for a run that asks for them
    /// as `requested`: only where Claude loads no settings, whose agent
    /// definitions could give a subagent a looser permission mode than the
    /// run's, or runs `bypassPermissions`, which its subagents keep.
    pub(crate) fn nested_agents(&self, requested: NestedAgents) -> NestedAgents {
        match (requested, self.settings, self.mode) {
            (NestedAgents::Off, _, _) => NestedAgents::Off,
            (NestedAgents::Recorded, SettingSources::None, _)
            | (NestedAgents::Recorded, _, ClaudeMode::BypassPermissions) => NestedAgents::Recorded,
            (
                NestedAgents::Recorded,
                SettingSources::Inherited | SettingSources::Project,
                ClaudeMode::Plan | ClaudeMode::Default,
            ) => NestedAgents::Off,
        }
    }

    /// Whether the declared tools run without asking (`allowedTools`).
    /// Never where a person answers: Claude would run them before asking.
    pub(crate) fn allows_declared_tools(&self) -> bool {
        match self.answers {
            Answers::Reject => true,
            Answers::Person | Answers::PlanExitOnly => false,
        }
    }

    /// Claude tools the run takes besides the declared ones: `ExitPlanMode`
    /// where the person approves plans.
    pub(crate) fn added_tools(&self) -> &'static [&'static str] {
        match self.answers {
            Answers::PlanExitOnly => &[PLAN_EXIT_TOOL],
            Answers::Reject | Answers::Person => &[],
        }
    }

    /// Answers one permission request Claude sends.
    pub(crate) fn decide(&self, request: &RequestPermissionRequest) -> PermissionDecision {
        match self.answers {
            Answers::Reject => PermissionDecision::Reject,
            Answers::Person => PermissionDecision::AskPerson(Asking::Tool),
            Answers::PlanExitOnly if is_plan_exit(request) => {
                PermissionDecision::AskPerson(Asking::PlanExit {
                    to: PermissionMode::Supervised,
                })
            }
            Answers::PlanExitOnly => PermissionDecision::Reject,
        }
    }

    /// The person approved a plan into `to`, the mode [`Self::decide`]
    /// named: the fence is Supervised's from here on, as Claude's switch to
    /// `default` is. `false` for a fence that does not ask about plans, or
    /// for another mode.
    pub(crate) fn leave_plan(&mut self, to: PermissionMode) -> bool {
        match (self.answers, to) {
            (Answers::PlanExitOnly, PermissionMode::Supervised) => {
                *self = Self::supervised();
                true
            }
            (
                Answers::PlanExitOnly,
                PermissionMode::Plan
                | PermissionMode::AllowEdits
                | PermissionMode::Auto
                | PermissionMode::Bypass,
            )
            | (Answers::Reject | Answers::Person, _) => false,
        }
    }

    /// Rho's own no-tools calls (advisor): nothing runs without Rho's say,
    /// and no settings load. Plan mode would inject plan-tool prose.
    pub(crate) fn headless() -> Self {
        Self {
            mode: ClaudeMode::Default,
            settings: SettingSources::None,
            answers: Answers::Reject,
        }
    }

    pub(crate) fn session_mode(&self) -> &'static str {
        match self.mode {
            ClaudeMode::Plan => "plan",
            ClaudeMode::BypassPermissions => "bypassPermissions",
            ClaudeMode::Default => "default",
        }
    }

    /// Whether Claude loads the project's settings, and with them the
    /// project's AGENTS.md (recorded against claude-agent-acp 0.114.0).
    pub(crate) fn loads_project_settings(&self) -> bool {
        match self.settings {
            SettingSources::Inherited | SettingSources::Project => true,
            SettingSources::None => false,
        }
    }

    pub(crate) fn setting_sources(&self) -> &'static [&'static str] {
        match self.settings {
            SettingSources::Inherited => &["user", "project", "local"],
            SettingSources::Project => &["project"],
            SettingSources::None => &[],
        }
    }
}

/// Headless runs auto-approve read-only Bash and `allowedTools` entries, so
/// the child stays on the bound set only when Claude settings (and their
/// hooks) stay unloaded and every declared tool is proven not to bypass this
/// mode's approval class.
fn preserves_bound_set(
    mode: PermissionMode,
    tools: &[String],
    inherit_claude_config: bool,
) -> bool {
    !inherit_claude_config
        && tools
            .iter()
            .all(|tool| tool_preserves_bound_set(mode, tool))
}

fn tool_preserves_bound_set(mode: PermissionMode, tool: &str) -> bool {
    let base = tool_base_name(tool);
    if is_nested_agent_tool(base) {
        // Declaring them alone never turns them on: see
        // `ClaudeFence::nested_agents`.
        return true;
    }
    // Specifiers expose a broader base tool through `tools`.
    base == tool && bare_tool_preserves_approval_boundary(mode, base)
}

fn bare_tool_preserves_approval_boundary(mode: PermissionMode, base: &str) -> bool {
    // Fail closed: only known Claude built-ins whose Rho *kind* is freely
    // allowed in this mode qualify. This uses `decision_for`, the kind-only
    // mapping, not `ModePolicy::evaluate`: Claude is a subprocess with its own
    // filesystem view, like bash, so Rho's path-scoped read gate does not
    // apply. Unknown, plugin, MCP, and Claude MCP resource tools have no
    // proven class: a server resource URI can do more than Rho Read.
    let Some(kind) = tool_capability_kind(base) else {
        return false;
    };
    matches!(mode.decision_for(kind), PolicyDecision::Allow)
}

/// The Rho capability class a Claude built-in can exercise. `None` means
/// unproven (new Claude tools, plugins, MCP, and Claude MCP resource tools).
fn tool_capability_kind(base: &str) -> Option<CapabilityKind> {
    Some(match base.to_ascii_lowercase().as_str() {
        "read" | "glob" | "grep" | "lsp" => CapabilityKind::Read,
        "webfetch" | "websearch" => CapabilityKind::Network,
        "edit" | "write" | "notebookedit" => CapabilityKind::Write,
        "bash" | "powershell" | "monitor" | "skill" => CapabilityKind::Process,
        _ => return None,
    })
}

/// Claude's `ExitPlanMode`: in plan mode, the one tool of the mode switch
/// kind Claude asks about. Its input may be empty: claude-agent-acp
/// 0.114.0 sent `rawInput: {}` when the plan was only in Claude's
/// messages, so the kind alone tells it.
fn is_plan_exit(request: &RequestPermissionRequest) -> bool {
    request.tool_call.fields.kind == Some(ToolKind::SwitchMode)
}

/// Built-in base names for the `tools` allowlist (a specifier such as
/// `Bash(git *)` lists `Bash`), without nested agents.
pub(crate) fn tool_base_names(tools: &[String]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for tool in tools {
        let base = tool_base_name(tool);
        if !is_nested_agent_tool(base) && !names.iter().any(|existing| existing == base) {
            names.push(base.to_owned());
        }
    }
    names
}

/// Every declared entry except nested agents, for `allowedTools`: bare names
/// and specifiers run without asking.
pub(crate) fn allowed_tool_entries(tools: &[String]) -> Vec<String> {
    tools
        .iter()
        .filter(|tool| !is_nested_agent_tool(tool_base_name(tool)))
        .cloned()
        .collect()
}

/// Whether `tools`, a definition's declared ones, include Claude's subagent
/// tools, bare: a specifier such as `Task(Explore)` would limit them in a
/// way Rho does not carry, so it declares nothing.
pub(crate) fn declares_nested_agents(tools: &[String]) -> bool {
    tools.iter().any(|tool| is_nested_agent_tool(tool))
}

fn is_nested_agent_tool(base: &str) -> bool {
    NESTED_AGENT_TOOLS
        .iter()
        .any(|nested| base.eq_ignore_ascii_case(nested))
}

fn tool_base_name(tool: &str) -> &str {
    tool.split_once('(').map_or(tool, |(base, _)| base)
}

/// Claude effort for a Rho `reasoning:` level. Claude accepts `low`,
/// `medium`, `high`, `xhigh`, and `max`; `off` and `minimal` have none.
pub(crate) fn claude_effort(level: ReasoningLevel) -> Option<&'static str> {
    match level {
        ReasoningLevel::Off | ReasoningLevel::Minimal => None,
        ReasoningLevel::Low => Some("low"),
        ReasoningLevel::Medium => Some("medium"),
        ReasoningLevel::High => Some("high"),
        ReasoningLevel::Xhigh => Some("xhigh"),
        ReasoningLevel::Max => Some("max"),
    }
}

/// Keep Claude inherit (`None`) or a level that maps to a Claude effort.
///
/// Parse already rejects `off` / `minimal` on Claude definitions. Bind and
/// frozen rebuild call this so a constructed config cannot slip past.
pub(crate) fn require_claude_reasoning(
    reasoning: Option<ReasoningLevel>,
) -> anyhow::Result<Option<ReasoningLevel>> {
    match reasoning {
        None => Ok(None),
        Some(level) if claude_effort(level).is_some() => Ok(Some(level)),
        Some(level) => anyhow::bail!(
            "reasoning '{level}' is not a Claude Code effort level; \
expected one of: low, medium, high, xhigh, max (omit to inherit Claude's default)"
        ),
    }
}

/// Reasoning levels a Claude run can actually be asked for, derived from
/// [`claude_effort`] so the mapping is stated once.
pub(crate) static CLAUDE_EFFORT_LEVELS: LazyLock<ReasoningLevelSet> = LazyLock::new(|| {
    ReasoningLevelSet::new(
        ReasoningLevel::ALL
            .into_iter()
            .filter(|level| claude_effort(*level).is_some())
            .collect(),
    )
});

#[cfg(test)]
#[path = "fence_tests.rs"]
mod tests;
