//! What the TUI reads off a daemon job wherever it lists one, the list of
//! sessions and the agent rail: its title, whether it waits on a person, the
//! agent a child job runs as, and the run a subagent's job follows.

use rho_protocol::{AgentRuntime as WireRuntime, ChildInfo, ChildRole, JobKind, JobSummary};

use super::agent_rail::SubagentAttachTarget;
use rho_other_agents::agent_runtime::AgentRuntime;
use rho_sessions::agent::{agent_display_name, agent_display_name_on, session_agent_runtime};
use rho_sessions::presentation::label::short_id;

/// The run of its own `job` follows, to open read-only in place: a
/// delegated subagent's, or one its parent's agent runtime started. A
/// workflow node's job names its node, and a started session is followed
/// instead.
pub(super) fn child_run(job: &JobSummary) -> Option<SubagentAttachTarget> {
    let child = job.child.as_ref()?;
    match child.role {
        ChildRole::Delegated | ChildRole::Runtime => Some(SubagentAttachTarget {
            run_id: job.run.clone()?,
            agent_id: child.agent.clone().unwrap_or_else(|| "agent".into()),
        }),
        ChildRole::Started | ChildRole::WorkflowNode | ChildRole::Unknown => None,
        // `ChildRole` is non-exhaustive.
        _ => None,
    }
}

/// Whether `job` runs the turns of a finished subagent's session that a
/// client opened again: its parent hears nothing of them, and lists the
/// subagent by its run.
pub(super) fn is_reopened_subagent(job: &JobSummary) -> bool {
    job.kind == JobKind::Session
        && job
            .child
            .as_ref()
            .is_some_and(|child| child.role == ChildRole::Delegated)
}

/// What `job` shows as: its live title, the newest; else a child's, kept
/// once it ends; else its kind and the id a person names it by.
pub(super) fn title(job: &JobSummary) -> String {
    titled(job).unwrap_or_else(|| untitled(job))
}

/// The title of `job`, once it has one.
pub(super) fn titled(job: &JobSummary) -> Option<String> {
    let titled = |title: &Option<String>| title.clone().filter(|title| !title.is_empty());
    job.live
        .as_ref()
        .and_then(|live| titled(&live.title))
        .or_else(|| job.child.as_ref().and_then(|child| titled(&child.title)))
}

/// What a job with no title yet is called: its kind and the id a person
/// names it by.
fn untitled(job: &JobSummary) -> String {
    let named = |kind: &str, id: Option<&str>| match id {
        Some(id) => format!("{kind} {}", short_id(id)),
        None => format!("{kind} {}", short_id(job.id.as_str())),
    };
    match job.kind {
        JobKind::Session => named("session", job.session.as_ref().map(|id| id.as_str())),
        JobKind::Subagent => named("subagent", job.run.as_deref()),
        JobKind::Workflow => named("workflow", job.workflow_run.as_deref()),
        // `JobKind` is non-exhaustive.
        _ => named("job", None),
    }
}

/// Who a job waits on to answer a request of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Waits {
    /// A person: its turn's request, or a question one of its subagents
    /// asked it ([`JobSummary::waits_on_person`]), or something on its
    /// surfaces.
    Person,
    /// Only sessions, which the daemon gave each of its open questions
    /// (`held_by`): the session that started it, or one a question was
    /// passed up to. A person still may answer.
    Session,
}

/// Who `job` waits on, if it waits on anyone to answer.
pub(super) fn waits_on(job: &JobSummary) -> Option<Waits> {
    if job.waits_on_person() || job.waiting.is_some() {
        Some(Waits::Person)
    } else if job
        .live
        .as_ref()
        .is_some_and(|live| !live.inputs.is_empty())
    {
        Some(Waits::Session)
    } else {
        None
    }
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

    /// How a row names the agent: as [`agent_display_name`] shows it, so
    /// not at all for rho's default agent, as a session a client started is
    /// not named, and by its runtime's name for a runtime's own agent; any
    /// other agent with the runtime that runs it after it, unless that is
    /// rho's own loop.
    pub(super) fn label(&self) -> Option<String> {
        let label = match self.engine.map(AgentRuntime::try_from) {
            None => agent_display_name(&self.id),
            Some(Ok(runtime)) => agent_display_name_on(&self.id, runtime),
            Some(Err(_)) if session_agent_runtime(&self.id).is_none() => {
                Some(format!("{} (another runtime)", self.id).into())
            }
            Some(Err(_)) => agent_display_name(&self.id),
        };
        label.map(std::borrow::Cow::into_owned)
    }
}

#[cfg(test)]
#[path = "daemon_job_tests.rs"]
mod tests;
