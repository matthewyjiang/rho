//! Whose pull requests `/pr` lists: a session's own, and those of every
//! session under it that it or one of them started, however deep.
//!
//! Pure, over the daemon's jobs. Rho UI's panel goes by the same rules.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use rho_protocol::{JobId, JobKind, JobSummary, SessionId};

use super::super::{daemon_job, session_states::newest_jobs};
use rho_sessions::agent::LEAD_AGENT_ID;

/// A session whose pull requests the list has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Member {
    pub(super) session: SessionId,
    pub(super) title: String,
    /// Where it works; empty when the daemon does not say.
    pub(super) folder: PathBuf,
    /// How far under the list's session it is, 0 for that one.
    pub(super) depth: usize,
    /// The child of the list's session it is or is under, as an index into
    /// [`Tree::members`]; none for that session.
    pub(super) stream: Option<usize>,
}

/// A session and every one under it, each before those it started.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Tree {
    pub(super) members: Vec<Member>,
    /// The titles of the leads any of them started. A lead's work is its
    /// own, so it is not in the tree.
    pub(super) leads: Vec<String>,
}

impl Tree {
    /// The tree of `top` among `jobs`, oldest first as the daemon lists
    /// them. A subagent's run is part of the session it works for.
    pub(super) fn of(top: &SessionId, jobs: &[JobSummary]) -> Self {
        let by_id: HashMap<&JobId, &JobSummary> = jobs.iter().map(|job| (&job.id, job)).collect();
        let newest: HashMap<&SessionId, &JobSummary> = newest_jobs(jobs).collect();
        let mut started: HashMap<&SessionId, Vec<&SessionId>> = HashMap::new();
        for (session, job) in newest_jobs(jobs) {
            if let Some(starter) = starter(job, &by_id) {
                started.entry(starter).or_default().push(session);
            }
        }
        let mut tree = Self::default();
        let mut seen = HashSet::from([top]);
        // Depth first, so a session comes right before its own.
        let mut next = vec![(top, 0, None)];
        while let Some((session, depth, stream)) = next.pop() {
            let job = newest.get(session).copied();
            let title = job.map(daemon_job::title).unwrap_or_default();
            if depth > 0 && job.is_some_and(is_lead) {
                tree.leads.push(title);
                continue;
            }
            let at = tree.members.len();
            let stream = stream.or((depth > 0).then_some(at));
            tree.members.push(Member {
                session: session.clone(),
                title,
                folder: job.map(|job| job.workspace.clone()).unwrap_or_default(),
                depth,
                stream,
            });
            let children = started.get(session).into_iter().flatten();
            for child in children.filter(|child| seen.insert(**child)) {
                next.push((*child, depth + 1, stream));
            }
        }
        tree
    }

    /// Whether there is more to list than the session's own.
    pub(super) fn has_children(&self) -> bool {
        self.members.len() > 1 || !self.leads.is_empty()
    }

    /// Whether any session under the list's started one of its own, so
    /// that what is under it goes by workstream.
    pub(super) fn has_streams(&self) -> bool {
        self.members.iter().any(|member| member.depth > 1)
    }
}

fn is_lead(job: &JobSummary) -> bool {
    let agent = job.child.as_ref().and_then(|child| child.agent.as_deref());
    agent == Some(LEAD_AGENT_ID)
}

/// The session that started `job`'s, itself or through a subagent of its.
fn starter<'a>(
    job: &'a JobSummary,
    by_id: &HashMap<&'a JobId, &'a JobSummary>,
) -> Option<&'a SessionId> {
    let mut at = job;
    // No job is its own starter, so this ends within as many as there are.
    for _ in 0..by_id.len() {
        at = by_id.get(at.parent.as_ref()?)?;
        if at.kind == JobKind::Session {
            return at.session.as_ref();
        }
    }
    None
}

#[cfg(test)]
#[path = "tree_tests.rs"]
mod tests;
