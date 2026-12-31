//! Which runtimes a session can run an agent on, and what it runs an agent
//! of rho's with on another one.
//!
//! An agent's file says what the agent is for and names rho's tools. Claude
//! Code can run such an agent's session too ([`on_runtime`]), and the
//! subagents of a session on Claude Code or Antigravity run there
//! ([`child_on_runtime`]): each answers whether it can, and with what, or why
//! not. This is the one place that maps rho's tools to another runtime's. The
//! agent stays itself: only what runs it is derived.

use std::collections::{BTreeMap, BTreeSet};

use thiserror::Error;

use crate::config::InternalAgentModelConfig;
use rho_other_agents::{
    antigravity_runtime::tools::AntigravityTool, claude_runtime::fence::require_claude_reasoning,
    runtime_options::RuntimeOptions,
};

use super::{
    builtin_definition, configured_model, session_agent_runtime, AgentCapabilities,
    AgentCatalogEntry, AgentDefinition, AgentId, AgentOrigin, AgentRuntimeSpec,
    AntigravityAgentConfig, ClaudeAgentConfig, ClaudeToolPolicy, ModelPolicy, ReasoningLevel,
    ToolCapability, ToolPolicy, BUILTIN_TOOL_CAPABILITIES,
};
use rho_other_agents::agent_runtime::AgentRuntime;
use rho_other_agents::permission::PermissionMode;
use rho_other_agents::prompt_policy::PromptPolicy;

/// How a runtime runs an agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OnRuntime {
    /// As its definition says: the runtime is the definition's own.
    AsDefined,
    /// An agent of rho's on another runtime.
    StandIn(StandIn),
}

/// What runs an agent of rho's on another runtime.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StandIn {
    /// The settings in place of its definition's.
    pub runtime: AgentRuntimeSpec,
    /// The tools of rho's its definition lists.
    pub listed: ToolPolicy,
    /// The reasoning level it names that the runtime has no counterpart
    /// for: it runs at the runtime's own.
    pub lost_reasoning: Option<ReasoningLevel>,
}

/// Why no session runs `agent` on `runtime`.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[error("could not open '{agent}' on {}: {why}", runtime.display_name())]
pub struct CannotRunOn {
    pub agent: AgentId,
    pub(crate) runtime: AgentRuntime,
    pub why: CannotRun,
}

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum CannotRun {
    /// A user's own agent written for this runtime: only the `agent` tool
    /// runs it, whatever the session's runtime.
    #[error(
        "only the `agent` tool runs it, as it is written for {own}; name no agent to open a session on {own}",
        own = .0.display_name()
    )]
    NotForSessions(AgentRuntime),
    #[error("it is an agent of {}'s", .0.display_name())]
    AnotherRuntimesAgent(AgentRuntime),
    #[error("it runs a session only as its own agent, '{0}'")]
    OnlyItsOwnAgent(AgentRuntime),
    #[error("it has no instructions of its own")]
    NoInstructions,
    #[error("it replaces rho's prompt instead of adding to it")]
    ReplacesPrompt,
    #[error("it names a model of its own")]
    OwnModel,
    #[error("its reasoning level '{0}' has no counterpart there")]
    Reasoning(ReasoningLevel),
    #[error("rho can't run its own agents there yet")]
    RunsNoneOfRhos,
}

/// The tool of `runtime`'s own that stands in for `tool`, if one does.
fn own_tool(runtime: AgentRuntime, tool: &ToolCapability) -> Option<&'static str> {
    match runtime {
        AgentRuntime::ClaudeCli => claude_tool(tool),
        AgentRuntime::Antigravity => antigravity_tool(tool).map(AntigravityTool::as_name),
        AgentRuntime::Rho | AgentRuntime::Devin | AgentRuntime::Kiro => None,
    }
}

/// [`own_tool`], if an agent in `mode` has it: agy keeps only its tools that
/// read files in Plan. Claude Code keeps its own, and asks or refuses.
fn own_tool_in(
    runtime: AgentRuntime,
    mode: PermissionMode,
    tool: &ToolCapability,
) -> Option<&'static str> {
    if runtime == AgentRuntime::Antigravity && mode == PermissionMode::Plan {
        antigravity_tool(tool).filter(|own| own.is_read_only())?;
    }
    own_tool(runtime, tool)
}

/// agy's own tool that stands in for `tool`, if one does. It has none that
/// lists or searches files or reads a page: rho's do, from a script.
fn antigravity_tool(tool: &ToolCapability) -> Option<AntigravityTool> {
    match tool {
        ToolCapability::ReadFile => Some(AntigravityTool::ReadFile),
        ToolCapability::Edit => Some(AntigravityTool::EditFile),
        ToolCapability::WriteFile => Some(AntigravityTool::WriteFile),
        ToolCapability::Shell | ToolCapability::Bash => Some(AntigravityTool::RunCommand),
        ToolCapability::WebSearch => Some(AntigravityTool::SearchWeb),
        ToolCapability::Advisor
        | ToolCapability::Agent
        | ToolCapability::Agents
        | ToolCapability::Browser
        | ToolCapability::FetchContent
        | ToolCapability::GetSearchContent
        | ToolCapability::Glob
        | ToolCapability::Grep
        | ToolCapability::ListDir
        | ToolCapability::Powershell
        | ToolCapability::Process
        | ToolCapability::PullRequests
        | ToolCapability::Questionnaire
        | ToolCapability::Rho
        | ToolCapability::Sessions
        | ToolCapability::Skill
        | ToolCapability::Todo
        | ToolCapability::Triggers
        | ToolCapability::Ui
        | ToolCapability::Workflow
        | ToolCapability::Extension(_) => None,
    }
}

/// agy's tools for those `listed`; all of them for all of rho's.
fn antigravity_tools(listed: &ToolPolicy) -> Vec<AntigravityTool> {
    match listed {
        ToolPolicy::All => AntigravityTool::ALL.to_vec(),
        ToolPolicy::Allow(listed) => {
            let tools: BTreeSet<_> = listed.iter().filter_map(antigravity_tool).collect();
            tools.into_iter().collect()
        }
    }
}

/// The tools of rho's that only read files.
const FILE_READS: [ToolCapability; 4] = [
    ToolCapability::ReadFile,
    ToolCapability::Glob,
    ToolCapability::Grep,
    ToolCapability::ListDir,
];

/// Claude's own tool that stands in for `tool`, if one does. None does for
/// `agent`: rho's own starts the subagents.
fn claude_tool(tool: &ToolCapability) -> Option<&'static str> {
    Some(match tool {
        ToolCapability::ReadFile => "Read",
        ToolCapability::Glob | ToolCapability::ListDir => "Glob",
        ToolCapability::Grep => "Grep",
        ToolCapability::Edit => "Edit",
        ToolCapability::WriteFile => "Write",
        ToolCapability::Shell | ToolCapability::Bash => "Bash",
        ToolCapability::WebSearch => "WebSearch",
        ToolCapability::FetchContent => "WebFetch",
        ToolCapability::Todo => "TodoWrite",
        ToolCapability::Advisor
        | ToolCapability::Agent
        | ToolCapability::Agents
        | ToolCapability::Browser
        | ToolCapability::GetSearchContent
        | ToolCapability::Powershell
        | ToolCapability::Process
        | ToolCapability::PullRequests
        | ToolCapability::Questionnaire
        | ToolCapability::Rho
        | ToolCapability::Sessions
        | ToolCapability::Skill
        | ToolCapability::Triggers
        | ToolCapability::Ui
        | ToolCapability::Workflow
        | ToolCapability::Extension(_) => return None,
    })
}

/// Claude's tools for those `listed`; for all of rho's, what Claude Code's
/// own agent has.
fn claude_tools(listed: &ToolPolicy) -> ClaudeToolPolicy {
    let listed = match listed {
        ToolPolicy::All => {
            let own = AgentRuntime::ClaudeCli
                .session_agent()
                .and_then(builtin_definition);
            return match own.map(|own| own.runtime) {
                Some(AgentRuntimeSpec::ClaudeCli(own)) => own.tools,
                _ => unreachable!("Claude Code's own agent is built in"),
            };
        }
        ToolPolicy::Allow(listed) => listed,
    };
    let tools: BTreeSet<&str> = listed.iter().filter_map(claude_tool).collect();
    match tools.is_empty() {
        true => ClaudeToolPolicy::None,
        false => ClaudeToolPolicy::Allow(tools.into_iter().map(str::to_owned).collect()),
    }
}

/// Which tools an agent on another runtime gets besides that runtime's own,
/// as its definition lets it: rho's, which its session serves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RhoTools {
    /// As far as its own tools reach: a definition of that runtime's names
    /// only those.
    Every,
    /// Those an agent of rho's lists.
    Listed(ToolPolicy),
}

impl RhoTools {
    /// Those of `available` the agent may be served.
    pub fn of(&self, available: AgentCapabilities) -> AgentCapabilities {
        match self {
            Self::Every | Self::Listed(ToolPolicy::All) => available,
            Self::Listed(ToolPolicy::Allow(listed)) => AgentCapabilities::new(
                listed
                    .iter()
                    .filter_map(|tool| available.granted(tool))
                    .collect(),
            ),
        }
    }

    /// Rho's tools that read files, of those the agent's definition lists:
    /// by rho's names, or as `runtime`'s own that do the same, `own`. Its
    /// scripts have them in every mode, though it may run no command.
    pub fn file_reads<'a>(
        &self,
        runtime: AgentRuntime,
        own: impl IntoIterator<Item = &'a str>,
    ) -> AgentCapabilities {
        let own: BTreeSet<&str> = own.into_iter().collect();
        AgentCapabilities::new(
            FILE_READS
                .into_iter()
                .filter(|tool| match self {
                    Self::Every => own_tool(runtime, tool).is_some_and(|name| own.contains(name)),
                    Self::Listed(ToolPolicy::All) => true,
                    Self::Listed(ToolPolicy::Allow(listed)) => listed.contains(tool),
                })
                .collect(),
        )
    }

    /// The tools the agent lists that it goes without on `runtime` in
    /// `mode`, `served` being what its session serves it: nothing there
    /// stands in for them.
    pub fn left_out(
        &self,
        runtime: AgentRuntime,
        mode: PermissionMode,
        served: &AgentCapabilities,
    ) -> Vec<String> {
        match self {
            Self::Every | Self::Listed(ToolPolicy::All) => Vec::new(),
            Self::Listed(ToolPolicy::Allow(listed)) => listed
                .iter()
                .filter(|tool| own_tool_in(runtime, mode, tool).is_none() && !served.contains(tool))
                .map(ToString::to_string)
                .collect(),
        }
    }

    /// `runtime`'s own tool in place of each of rho's the agent lists that
    /// has one in `mode`, for an agent whose instructions use rho's names; `None` for
    /// one written for `runtime`.
    pub fn own_names(&self, runtime: AgentRuntime, mode: PermissionMode) -> Option<OwnNames> {
        let listed: Vec<&ToolCapability> = match self {
            Self::Every => return None,
            Self::Listed(ToolPolicy::All) => BUILTIN_TOOL_CAPABILITIES.iter().collect(),
            Self::Listed(ToolPolicy::Allow(listed)) => listed.iter().collect(),
        };
        Some(
            listed
                .into_iter()
                .filter_map(|tool| Some((tool.to_string(), own_tool_in(runtime, mode, tool)?)))
                .collect(),
        )
    }
}

/// The name of the runtime's own tool that stands in for each of rho's, by
/// rho's.
pub type OwnNames = BTreeMap<String, &'static str>;

/// Whether a session is new or opened before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionAge {
    New,
    /// A model its agent was given since doesn't keep it from reopening, as
    /// it runs on its own; nor does a reasoning level Claude lacks, in place
    /// of which it runs at Claude's default.
    Saved,
}

/// How a session of `age` runs `definition` on `runtime`, `entries` being
/// the config's `[internal_agents]`, or why it can't.
///
/// A user's own agent on another runtime than rho's runs no session: only
/// the `agent` tool runs it. Claude Code runs any agent of rho's that adds
/// instructions to rho's prompt and names no model of its own, without the
/// tools it lists that it can't have there. Rho's loop and the other runtimes
/// run only their own.
pub fn on_runtime(
    definition: &AgentDefinition,
    runtime: AgentRuntime,
    entries: &BTreeMap<String, InternalAgentModelConfig>,
    age: SessionAge,
) -> Result<OnRuntime, CannotRunOn> {
    let cannot = |why| CannotRunOn {
        agent: definition.id.clone(),
        runtime,
        why,
    };
    let own = definition.runtime.runtime();
    if own != AgentRuntime::Rho && session_agent_runtime(definition.id.as_str()).is_none() {
        return Err(cannot(CannotRun::NotForSessions(own)));
    }
    if own == runtime {
        return Ok(OnRuntime::AsDefined);
    }
    let AgentRuntimeSpec::Rho {
        model, reasoning, ..
    } = &definition.runtime
    else {
        return Err(cannot(CannotRun::AnotherRuntimesAgent(own)));
    };
    match runtime {
        AgentRuntime::ClaudeCli => {}
        AgentRuntime::Rho => unreachable!("the definition's own"),
        AgentRuntime::Antigravity | AgentRuntime::Devin | AgentRuntime::Kiro => {
            return Err(cannot(CannotRun::OnlyItsOwnAgent(runtime)))
        }
    }
    let stand_in = stand_in(definition, runtime).map_err(cannot)?;
    match age {
        SessionAge::New if names_a_model(definition, model, entries) => {
            Err(cannot(CannotRun::OwnModel))
        }
        SessionAge::New => match (stand_in.lost_reasoning, reasoning) {
            (Some(level), Some(_)) => Err(cannot(CannotRun::Reasoning(level))),
            _ => Ok(OnRuntime::StandIn(stand_in)),
        },
        SessionAge::Saved => Ok(OnRuntime::StandIn(stand_in)),
    }
}

/// How a session on `runtime` runs `definition` as its subagent, `entries`
/// being the config's `[internal_agents]`, or why it can't.
///
/// One that names a model or another runtime runs as defined. Any other
/// runs on `runtime`, without what its definition names that has no
/// counterpart there.
pub fn child_on_runtime(
    definition: &AgentDefinition,
    runtime: AgentRuntime,
    entries: &BTreeMap<String, InternalAgentModelConfig>,
) -> Result<OnRuntime, CannotRun> {
    match &definition.runtime {
        AgentRuntimeSpec::Rho { model, .. }
            if runtime != AgentRuntime::Rho && !names_a_model(definition, model, entries) =>
        {
            stand_in(definition, runtime).map(OnRuntime::StandIn)
        }
        AgentRuntimeSpec::Rho { .. }
        | AgentRuntimeSpec::ClaudeCli(_)
        | AgentRuntimeSpec::Antigravity(_)
        | AgentRuntimeSpec::Devin(_)
        | AgentRuntimeSpec::Kiro(_) => Ok(OnRuntime::AsDefined),
    }
}

/// Whether `definition` names a model, in its file as `model` or in
/// `entries`.
fn names_a_model(
    definition: &AgentDefinition,
    model: &ModelPolicy,
    entries: &BTreeMap<String, InternalAgentModelConfig>,
) -> bool {
    !(matches!(model, ModelPolicy::Inherit)
        && matches!(configured_model(definition, entries), Ok(None)))
}

/// What runs `definition`, an agent of rho's, on `runtime`, whatever model
/// it names.
fn stand_in(definition: &AgentDefinition, runtime: AgentRuntime) -> Result<StandIn, CannotRun> {
    let AgentRuntimeSpec::Rho {
        tools, reasoning, ..
    } = &definition.runtime
    else {
        return Err(CannotRun::AnotherRuntimesAgent(
            definition.runtime.runtime(),
        ));
    };
    match &definition.prompt {
        PromptPolicy::Extend(text) if text.trim().is_empty() => {
            return Err(CannotRun::NoInstructions)
        }
        PromptPolicy::Extend(_) => {}
        PromptPolicy::Replace(_) => return Err(CannotRun::ReplacesPrompt),
    }
    let (runtime, lost_reasoning) = match runtime {
        AgentRuntime::ClaudeCli => {
            let (level, lost) = match require_claude_reasoning(*reasoning) {
                Ok(level) => (level, None),
                Err(_) => (None, *reasoning),
            };
            let config = ClaudeAgentConfig {
                tools: claude_tools(tools),
                inherit_claude_config: false,
                model: None,
                reasoning: level,
                options: RuntimeOptions::default(),
            };
            (AgentRuntimeSpec::ClaudeCli(config), lost)
        }
        // agy's models carry their own level.
        AgentRuntime::Antigravity => {
            let config = AntigravityAgentConfig {
                tools: antigravity_tools(tools),
                model: None,
                options: RuntimeOptions::default(),
            };
            (AgentRuntimeSpec::Antigravity(config), *reasoning)
        }
        AgentRuntime::Rho | AgentRuntime::Devin | AgentRuntime::Kiro => {
            return Err(CannotRun::RunsNoneOfRhos)
        }
    };
    Ok(StandIn {
        runtime,
        listed: tools.clone(),
        lost_reasoning,
    })
}

/// The runtimes a session can run `entry` on, under the config's
/// `[internal_agents]` `entries`: none for an internal agent.
pub fn session_runtimes(
    entry: &AgentCatalogEntry,
    entries: &BTreeMap<String, InternalAgentModelConfig>,
) -> Vec<AgentRuntime> {
    if entry.metadata.origin == AgentOrigin::Internal {
        return Vec::new();
    }
    AgentRuntime::ALL
        .into_iter()
        .filter(|&runtime| on_runtime(&entry.definition, runtime, entries, SessionAge::New).is_ok())
        .collect()
}

#[cfg(test)]
#[path = "on_runtime_tests.rs"]
mod tests;
