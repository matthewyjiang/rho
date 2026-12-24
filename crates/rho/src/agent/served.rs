//! Which of rho's tools a daemon session serves an agent on another
//! runtime, given what the agent's own tools already let it reach.

use super::{AntigravityTool, ToolCapability};

/// What a definition's own tools let its agent reach beyond the session,
/// which bounds what rho serves it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reach {
    /// Any command: Claude's bare `Bash`, agy's `run_command`.
    Commands,
    /// What the web gives: Claude's bare `WebFetch`, agy's `search_web`.
    WebReads,
}

impl Reach {
    pub(crate) const ALL: [Self; 2] = [Self::Commands, Self::WebReads];
}

/// The capabilities whose tools the agent is served, as far as the
/// session's config leaves them, each with the reach a definition must
/// grant for its agent to get them: none for a tool that only reaches the
/// person or reads rho's own state and the skills rho lists.
const SERVED: [(ToolCapability, &[Reach]); 14] = [
    (ToolCapability::Questionnaire, &[]),
    (ToolCapability::Ui, &[]),
    (ToolCapability::Rho, &[]),
    (ToolCapability::Skill, &[]),
    (ToolCapability::PullRequests, &[]),
    // It has a check, or acts on other sessions, only beside the tools below
    // that do.
    (ToolCapability::Triggers, &[]),
    // They run any command, or start agents or sessions that do.
    (ToolCapability::Process, &[Reach::Commands]),
    (ToolCapability::Agent, &[Reach::Commands]),
    (ToolCapability::Agents, &[Reach::Commands]),
    (ToolCapability::Sessions, &[Reach::Commands]),
    (ToolCapability::Workflow, &[Reach::Commands]),
    (ToolCapability::Browser, &[Reach::Commands]),
    // It reads what the web gave.
    (ToolCapability::GetSearchContent, &[Reach::WebReads]),
    // It reads the web, and GitHub signed in with the session's token,
    // cloning with `git`: what `gh` and `git` do through a shell.
    (
        ToolCapability::FetchContent,
        &[Reach::Commands, Reach::WebReads],
    ),
];

/// The reach of a Claude definition with `tools`. A grant counts only
/// bare: `Bash(git *)` runs some commands, not any.
pub(crate) fn claude_reach(tools: &[String]) -> Vec<Reach> {
    let granted = |grant: &str| tools.iter().any(|tool| tool == grant);
    [("Bash", Reach::Commands), ("WebFetch", Reach::WebReads)]
        .into_iter()
        .filter(|(grant, _)| granted(grant))
        .map(|(_, reach)| reach)
        .collect()
}

/// The reach of an Antigravity definition with `tools`.
pub(crate) fn antigravity_reach(tools: &[AntigravityTool]) -> Vec<Reach> {
    [
        (AntigravityTool::RunCommand, Reach::Commands),
        (AntigravityTool::SearchWeb, Reach::WebReads),
    ]
    .into_iter()
    .filter(|(tool, _)| tools.contains(tool))
    .map(|(_, reach)| reach)
    .collect()
}

/// The capabilities whose tools an agent with `reach` may be served.
pub(crate) fn served_within(reach: &[Reach]) -> impl Iterator<Item = ToolCapability> + '_ {
    SERVED
        .into_iter()
        .filter(|(_, needs)| needs.iter().all(|need| reach.contains(need)))
        .map(|(capability, _)| capability)
}
