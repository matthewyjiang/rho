//! The runs of a session's own that are under way: its subagents and
//! workflows, which live in the engine that runs its turns and end with it.

use super::{super::JobSubject, JobRegistry};

/// How many runs of a session's own are under way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app::daemon_host) struct RunsInProgress {
    subagents: usize,
    workflows: usize,
}

impl RunsInProgress {
    /// They as a person reads them, such as "2 subagents and 1 workflow";
    /// `None` for none.
    pub(in crate::app::daemon_host) fn listed(self) -> Option<String> {
        let counted = |count: usize, what: &str| match count {
            0 => None,
            1 => Some(format!("1 {what}")),
            _ => Some(format!("{count} {what}s")),
        };
        let runs = [
            counted(self.subagents, "subagent"),
            counted(self.workflows, "workflow"),
        ];
        let listed = runs.into_iter().flatten().collect::<Vec<_>>().join(" and ");
        (!listed.is_empty()).then_some(listed)
    }
}

impl JobRegistry {
    /// The subagent runs and the workflow runs that the jobs that write
    /// `session` started and that are still queued, running, or waiting for
    /// input. Every job that writes the session counts, its turns' and a
    /// subagent run's alike, so the answer does not turn on which of them is
    /// under way. The sessions it started are none: they run on their own.
    pub(in crate::app::daemon_host) fn runs_of(
        &self,
        session: &rho_sdk::SessionId,
    ) -> RunsInProgress {
        let jobs = self.lock();
        let mut runs = RunsInProgress::default();
        for record in jobs.values().filter(|record| record.state.in_progress()) {
            let parent = record.parent.as_ref().and_then(|parent| jobs.get(parent));
            if parent.is_none_or(|parent| parent.subject.session() != Some(session)) {
                continue;
            }
            match record.subject {
                JobSubject::Subagent { .. } => runs.subagents += 1,
                JobSubject::Workflow { .. } => runs.workflows += 1,
                JobSubject::Session { .. } => {}
            }
        }
        runs
    }
}
