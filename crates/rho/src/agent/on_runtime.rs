//! Which runtimes a session can run an agent on, and what it runs an agent
//! of rho's with on another one.
//!
//! An agent's file says what the agent is for and names rho's tools. A
//! session may run such an agent on Claude Code too: [`on_runtime`] answers
//! whether it can, and with what, or why not. It is the one place that maps
//! rho's tools to Claude's. The agent stays itself: only what runs it is
//! derived.

use std::collections::{BTreeMap, BTreeSet};

use thiserror::Error;

use crate::{
    claude_runtime::fence::require_claude_reasoning, config::InternalAgentModelConfig,
    runtime_options::RuntimeOptions,
};

use super::{
    builtin_definition, claude_reach, configured_model, served_within, session_agent_runtime,
    AgentCapabilities, AgentCatalogEntry, AgentDefinition, AgentId, AgentOrigin, AgentRuntime,
    AgentRuntimeSpec, ClaudeAgentConfig, ClaudeToolPolicy, ModelPolicy, PromptPolicy, Reach,
    ReasoningLevel, ToolCapability, ToolPolicy, BUILTIN_TOOL_CAPABILITIES,
};

/// How a runtime runs an agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum OnRuntime {
    /// As its definition says: the runtime is the definition's own.
    AsDefined,
    /// An agent of rho's on Claude Code, with these settings in place of
    /// its definition's, and the tools it lists.
    ClaudeCode {
        config: ClaudeAgentConfig,
        listed: ToolPolicy,
    },
}

/// Why no session runs `agent` on `runtime`.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[error("could not open '{agent}' on {}: {why}", runtime.display_name())]
pub(crate) struct CannotRunOn {
    pub(crate) agent: AgentId,
    pub(crate) runtime: AgentRuntime,
    pub(crate) why: CannotRun,
}

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub(crate) enum CannotRun {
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
    #[error("these of its tools have no counterpart there: {}", .0.join(", "))]
    Tools(Vec<String>),
    #[error(
        "it gets these of its tools there only if it also lists shell, or fetch_content for web results: {}",
        .0.join(", ")
    )]
    BeyondReach(Vec<String>),
}

/// The tool that starts Claude's own subagents, as Claude Code names it now;
/// older ones called it `Task`.
const CLAUDE_SUBAGENT_TOOL: &str = "Agent";

/// Claude's own tool that stands in for `tool`, if one does. `Agent` has
/// Claude's subagents, which a run turns on apart from its tools
/// ([`RhoTools::starts_subagents`]).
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
/// own agent has. Refuses a tool the agent would go without there: neither
/// Claude has one like it, nor would rho serve it.
fn claude_tools(listed: &ToolPolicy) -> Result<ClaudeToolPolicy, CannotRun> {
    let listed = match listed {
        ToolPolicy::All => {
            let own = AgentRuntime::ClaudeCli
                .session_agent()
                .and_then(builtin_definition);
            return match own.map(|own| own.runtime) {
                Some(AgentRuntimeSpec::ClaudeCli(own)) => Ok(own.tools),
                _ => unreachable!("Claude Code's own agent is built in"),
            };
        }
        ToolPolicy::Allow(listed) => listed,
    };
    let tools: BTreeSet<&str> = listed.iter().filter_map(claude_tool).collect();
    let tools: Vec<String> = tools.into_iter().map(str::to_owned).collect();
    let missing_from = |reach: &[Reach]| -> Vec<String> {
        let served: Vec<ToolCapability> = served_within(reach).collect();
        listed
            .iter()
            .filter(|tool| {
                claude_tool(tool).is_none()
                    && **tool != ToolCapability::Agent
                    && !served.contains(tool)
            })
            .map(ToString::to_string)
            .collect()
    };
    let never = missing_from(&Reach::ALL);
    if !never.is_empty() {
        return Err(CannotRun::Tools(never));
    }
    let beyond = missing_from(&claude_reach(&tools));
    if !beyond.is_empty() {
        return Err(CannotRun::BeyondReach(beyond));
    }
    Ok(match tools.is_empty() {
        true => ClaudeToolPolicy::None,
        false => ClaudeToolPolicy::Allow(tools),
    })
}

/// Which tools an agent on Claude Code gets besides Claude's own, as its
/// definition lets it: rho's, which its session serves, and Claude's
/// subagents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RhoTools {
    /// All of them: a definition of Claude Code's names only Claude's.
    Every,
    /// Those an agent of rho's lists.
    Listed(ToolPolicy),
}

impl RhoTools {
    /// Those of `available` the agent may be served.
    pub(crate) fn of(&self, available: AgentCapabilities) -> AgentCapabilities {
        match self {
            Self::Every | Self::Listed(ToolPolicy::All) => available,
            Self::Listed(ToolPolicy::Allow(listed)) => AgentCapabilities::new(
                listed
                    .iter()
                    .filter(|tool| available.contains(tool))
                    .cloned()
                    .collect(),
            ),
        }
    }

    /// Whether the agent may start Claude's own subagents.
    pub(crate) fn starts_subagents(&self) -> bool {
        match self {
            Self::Every | Self::Listed(ToolPolicy::All) => true,
            Self::Listed(ToolPolicy::Allow(listed)) => listed.contains(&ToolCapability::Agent),
        }
    }

    /// Claude's own tool in place of each of rho's the agent lists that has
    /// one, for an agent whose instructions use rho's names; `None` for one
    /// written for Claude Code.
    pub(crate) fn claude_names(&self) -> Option<ClaudeNames> {
        let listed: Vec<&ToolCapability> = match self {
            Self::Every => return None,
            Self::Listed(ToolPolicy::All) => BUILTIN_TOOL_CAPABILITIES.iter().collect(),
            Self::Listed(ToolPolicy::Allow(listed)) => listed.iter().collect(),
        };
        Some(
            listed
                .into_iter()
                .filter_map(|tool| {
                    let name = match tool {
                        ToolCapability::Agent => CLAUDE_SUBAGENT_TOOL,
                        _ => claude_tool(tool)?,
                    };
                    Some((tool.to_string(), name))
                })
                .collect(),
        )
    }
}

/// The name of Claude's tool that stands in for each of rho's, by rho's.
pub(crate) type ClaudeNames = BTreeMap<String, &'static str>;

/// Whether a session is new or opened before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SessionAge {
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
/// instructions to rho's prompt, names no model of its own, and lists only
/// tools it would have there. Rho's loop and the other runtimes run only
/// their own.
pub(crate) fn on_runtime(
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
        tools,
        model,
        reasoning,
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
    match &definition.prompt {
        PromptPolicy::Extend(text) if text.trim().is_empty() => {
            return Err(cannot(CannotRun::NoInstructions))
        }
        PromptPolicy::Extend(_) => {}
        PromptPolicy::Replace(_) => return Err(cannot(CannotRun::ReplacesPrompt)),
    }
    let inherits = matches!(model, ModelPolicy::Inherit)
        && matches!(configured_model(definition, entries), Ok(None));
    let reasoning = match (age, require_claude_reasoning(*reasoning), reasoning) {
        (SessionAge::New, _, _) if !inherits => return Err(cannot(CannotRun::OwnModel)),
        (_, Ok(level), _) => level,
        (SessionAge::New, Err(_), Some(level)) => return Err(cannot(CannotRun::Reasoning(*level))),
        (SessionAge::Saved, Err(_), _) | (SessionAge::New, Err(_), None) => None,
    };
    Ok(OnRuntime::ClaudeCode {
        config: ClaudeAgentConfig {
            tools: claude_tools(tools).map_err(cannot)?,
            inherit_claude_config: false,
            model: None,
            reasoning,
            options: RuntimeOptions::default(),
        },
        listed: tools.clone(),
    })
}

/// The runtimes a session can run `entry` on, under the config's
/// `[internal_agents]` `entries`: none for an internal agent.
pub(crate) fn session_runtimes(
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
