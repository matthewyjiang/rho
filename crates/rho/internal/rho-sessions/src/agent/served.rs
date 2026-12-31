//! Which of rho's tools a daemon session serves an agent on another
//! runtime, given what the agent's own tools already let it reach.

use super::{AgentCapabilities, ToolCapability};
use rho_other_agents::{agent_runtime::AgentRuntime, antigravity_runtime::tools::AntigravityTool};

/// What a definition's own tools let its agent reach beyond the session,
/// which bounds what rho serves it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    /// Any command: Claude's bare `Bash`, agy's `run_command`.
    Commands,
    /// What the web gives: Claude's bare `WebFetch`, agy's `search_web`.
    WebReads,
}

/// The capabilities whose tools the agent is served, as far as the
/// session's config leaves them, each with the reach a definition must
/// grant for its agent to get them: none for a tool that only reaches the
/// person or reads rho's own state and the skills rho lists.
const SERVED: [(ToolCapability, &[Reach]); 23] = [
    (ToolCapability::Questionnaire, &[]),
    (ToolCapability::Ui, &[]),
    (ToolCapability::Rho, &[]),
    (ToolCapability::Skill, &[]),
    (ToolCapability::PullRequests, &[]),
    // It has a check, or acts on other sessions, only beside the tools below
    // that do.
    (ToolCapability::Triggers, &[]),
    (ToolCapability::Todo, &[]),
    // They run any command, or start agents or sessions that do.
    (ToolCapability::Process, &[Reach::Commands]),
    (ToolCapability::Agent, &[Reach::Commands]),
    (ToolCapability::Agents, &[Reach::Commands]),
    (ToolCapability::Sessions, &[Reach::Commands]),
    (ToolCapability::Workflow, &[Reach::Commands]),
    (ToolCapability::Browser, &[Reach::Commands]),
    // They reach what any command does.
    (ToolCapability::ReadFile, &[Reach::Commands]),
    (ToolCapability::Glob, &[Reach::Commands]),
    (ToolCapability::Grep, &[Reach::Commands]),
    (ToolCapability::ListDir, &[Reach::Commands]),
    (ToolCapability::Edit, &[Reach::Commands]),
    (ToolCapability::WriteFile, &[Reach::Commands]),
    (ToolCapability::Bash, &[Reach::Commands]),
    (ToolCapability::Powershell, &[Reach::Commands]),
    // It reads what the web gave.
    (ToolCapability::GetSearchContent, &[Reach::WebReads]),
    // It reads the web, and GitHub signed in with the session's token,
    // cloning with `git`: what `gh` and `git` do through a shell.
    (
        ToolCapability::FetchContent,
        &[Reach::Commands, Reach::WebReads],
    ),
];

impl Reach {
    /// All of it: a definition that names rho's own tools gets those it
    /// lists, whatever its runtime's own reach.
    pub const ALL: [Self; 2] = [Self::Commands, Self::WebReads];
}

/// The reach of a Claude definition with `tools`. A grant counts only
/// bare: `Bash(git *)` runs some commands, not any.
pub fn claude_reach(tools: &[String]) -> Vec<Reach> {
    let granted = |grant: &str| tools.iter().any(|tool| tool == grant);
    [("Bash", Reach::Commands), ("WebFetch", Reach::WebReads)]
        .into_iter()
        .filter(|(grant, _)| granted(grant))
        .map(|(_, reach)| reach)
        .collect()
}

/// The reach of an Antigravity definition with `tools`.
pub fn antigravity_reach(tools: &[AntigravityTool]) -> Vec<Reach> {
    [
        (AntigravityTool::RunCommand, Reach::Commands),
        (AntigravityTool::SearchWeb, Reach::WebReads),
    ]
    .into_iter()
    .filter(|(tool, _)| tools.contains(tool))
    .map(|(_, reach)| reach)
    .collect()
}

/// The capabilities whose tools an agent on `runtime` with `reach` may be
/// served.
pub fn served_within(
    runtime: AgentRuntime,
    reach: &[Reach],
) -> impl Iterator<Item = ToolCapability> + '_ {
    SERVED
        .into_iter()
        .filter(|(_, needs)| needs.iter().all(|need| reach.contains(need)))
        .map(|(capability, _)| capability)
        // A script has no use for a second checklist.
        .filter(move |capability| {
            *capability != ToolCapability::Todo || !has_own(runtime, capability)
        })
}

/// The served capabilities whose job an agent on `runtime` has a tool of its
/// own for: it reaches rho's only from a `codemode` script, which can't call
/// its own.
pub fn scripts_only(runtime: AgentRuntime) -> AgentCapabilities {
    AgentCapabilities::new(
        SERVED
            .into_iter()
            .map(|(capability, _)| capability)
            .filter(|capability| has_own(runtime, capability))
            .collect(),
    )
}

/// Whether `capability`'s tool reads or writes files or runs commands, as a
/// runtime's own tools do.
pub(crate) fn is_file_or_shell(capability: &ToolCapability) -> bool {
    matches!(
        capability,
        ToolCapability::ReadFile
            | ToolCapability::Glob
            | ToolCapability::Grep
            | ToolCapability::ListDir
            | ToolCapability::Edit
            | ToolCapability::WriteFile
            | ToolCapability::Bash
            | ToolCapability::Powershell
    )
}

/// Whether an agent on `runtime` has a tool of its own for `capability`'s
/// job.
fn has_own(runtime: AgentRuntime, capability: &ToolCapability) -> bool {
    match capability {
        ToolCapability::Todo | ToolCapability::FetchContent => match runtime {
            // agy has no checklist, and no page reader among the tools rho
            // lets it use (`AntigravityTool`).
            AgentRuntime::Antigravity => false,
            AgentRuntime::Rho
            | AgentRuntime::ClaudeCli
            | AgentRuntime::Devin
            | AgentRuntime::Kiro => true,
        },
        capability => is_file_or_shell(capability),
    }
}
