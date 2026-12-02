//! What the TUI reads off a daemon job wherever it lists one, `/jobs` and
//! the agent rail: its title, whether it waits on a person, and the agent
//! a child job runs as.

use rho_protocol::{AgentRuntime as WireRuntime, ChildInfo, JobKind, JobState, JobSummary};

use super::session_picker::short_session_id;
use crate::agent::{AgentRuntime, DEFAULT_AGENT_ID};

/// What `job` shows as: its live title, the newest; else a child's, kept
/// once it ends; else its kind and the id a person names it by.
pub(super) fn title(job: &JobSummary) -> String {
    let titled = |title: &Option<String>| title.clone().filter(|title| !title.is_empty());
    job.live
        .as_ref()
        .and_then(|live| titled(&live.title))
        .or_else(|| job.child.as_ref().and_then(|child| titled(&child.title)))
        .unwrap_or_else(|| untitled(job))
}

/// What a job with no title yet is called: its kind and the id a person
/// names it by.
fn untitled(job: &JobSummary) -> String {
    let named = |kind: &str, id: Option<&str>| match id {
        Some(id) => format!("{kind} {}", short_session_id(id)),
        None => format!("{kind} {}", short_session_id(job.id.as_str())),
    };
    match job.kind {
        JobKind::Session => named("session", job.session.as_ref().map(|id| id.as_str())),
        JobKind::Subagent => named("subagent", job.run.as_deref()),
        JobKind::Workflow => named("workflow", job.workflow_run.as_deref()),
        // `JobKind` is non-exhaustive.
        _ => named("job", None),
    }
}

/// Whether `job` waits on a person: its own turn's request, or a question
/// one of its subagents asked it.
pub(super) fn needs_input(job: &JobSummary) -> bool {
    job.state == JobState::WaitingForInput
        || job
            .live
            .as_ref()
            .is_some_and(|live| !live.inputs.is_empty())
}

/// The agent a child runs as, and what runs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ChildAgent {
    id: String,
    engine: Option<WireRuntime>,
}

impl ChildAgent {
    /// The agent of `child`, when the daemon knows it.
    pub(super) fn of(child: &ChildInfo) -> Option<Self> {
        Some(Self {
            id: child.agent.clone()?,
            engine: child.engine,
        })
    }

    /// How a row names the agent: not at all for rho's default agent, as
    /// a session a client started is not named; by its runtime's name for
    /// the agent a runtime runs sessions as; else by its id, then the
    /// runtime that runs it unless that is rho's own loop.
    pub(super) fn label(&self) -> Option<String> {
        let runtime = match self.engine.map(AgentRuntime::try_from) {
            None | Some(Ok(AgentRuntime::Rho)) => None,
            Some(Ok(runtime @ (AgentRuntime::ClaudeCli | AgentRuntime::Antigravity))) => {
                if runtime.session_agent() == Some(self.id.as_str()) {
                    return Some(runtime.display_name().to_owned());
                }
                Some(runtime.display_name())
            }
            Some(Err(_)) => Some("another runtime"),
        };
        match runtime {
            Some(runtime) => Some(format!("{} ({runtime})", self.id)),
            None if self.id == DEFAULT_AGENT_ID => None,
            None => Some(self.id.clone()),
        }
    }
}
