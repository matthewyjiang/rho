//! Which of the daemon's jobs the jobs view lists, in what order, and what
//! each row says. Pure: the view draws these and acts on the job a row
//! names.

use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    time::Duration,
};

use rho_protocol::{JobId, JobState, JobSummary};

use crate::tui::{
    daemon_job::{self, waits_on, ChildAgent, Waits},
    elapsed::format_elapsed,
    usage_cost,
};

/// One project's jobs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Group {
    pub(super) workspace: PathBuf,
    pub(super) rows: Vec<Row>,
}

/// One listed job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Row {
    pub(super) job: JobId,
    /// How many listed jobs lead to it: 0 for a job a client started.
    pub(super) depth: usize,
    pub(super) status: Status,
    /// The agent a child job runs as, when the daemon knows it.
    pub(super) agent: Option<ChildAgent>,
    pub(super) title: String,
    /// The branch of the worktree the job's session works in, if it does,
    /// and whether that worktree is stale, then the model, turn time, and
    /// spend the daemon follows, those it does.
    pub(super) facts: Vec<String>,
    /// The first line of why the job failed, which shows under its row.
    pub(super) reason: Option<String>,
}

/// What a job is doing, as its row says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Status {
    NeedsInput,
    /// Waits only on sessions given its questions (see `daemon_job::Waits`).
    AsksSession,
    Running,
    Queued,
    Idle,
    Completed,
    Failed,
    Cancelled,
    TimedOut,
    Interrupted,
    /// A state a newer daemon sent, which this rho has no word for.
    Unknown,
}

impl Status {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::NeedsInput => "needs input",
            Self::AsksSession => "asks a session",
            Self::Running => "running",
            Self::Queued => "queued",
            Self::Idle => "idle",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::TimedOut => "timed out",
            Self::Interrupted => "interrupted",
            Self::Unknown => "unknown",
        }
    }
}

/// Whether the view lists `job`: one under way, one the daemon follows,
/// which a loaded session's is even between turns, or one whose stale
/// worktree waits on a person to merge or remove it.
fn listed(job: &JobSummary) -> bool {
    job.state.in_progress() || job.live.is_some() || job.worktree_stale
}

/// The listed jobs among `jobs` that match `filter`, by project, each
/// project's jobs oldest first with the runs a job started under it.
/// `jobs` is oldest first, as the daemon lists them. A session in a
/// worktree lists under the project the worktree was added from, and every
/// run under the project of the job it nests under.
pub(super) fn groups(jobs: &[JobSummary], filter: &str) -> Vec<Group> {
    let shown: Vec<&JobSummary> = jobs.iter().filter(|job| listed(job)).collect();
    let ids: HashSet<&JobId> = shown.iter().map(|job| &job.id).collect();
    let needle = filter.trim().to_lowercase();
    let mut by_workspace: BTreeMap<&Path, Vec<Row>> = BTreeMap::new();
    // A job whose parent is not listed, such as a run of a session the
    // daemon unloaded, lists as a root.
    let roots = shown.iter().filter(|job| {
        job.parent
            .as_ref()
            .is_none_or(|parent| !ids.contains(parent))
    });
    for root in roots {
        let project = root.project();
        let mut stack = vec![(*root, 0)];
        while let Some((job, depth)) = stack.pop() {
            let row = row(job, depth);
            if matches(&row, job, &needle) {
                by_workspace.entry(project).or_default().push(row);
            }
            let children = shown
                .iter()
                .filter(|child| child.parent.as_ref() == Some(&job.id));
            // Reversed, so the oldest child comes off the stack first.
            stack.extend(children.rev().map(|child| (*child, depth + 1)));
        }
    }
    by_workspace
        .into_iter()
        .map(|(workspace, rows)| Group {
            workspace: workspace.to_path_buf(),
            rows,
        })
        .collect()
}

fn matches(row: &Row, job: &JobSummary, needle: &str) -> bool {
    let agent = row.agent.as_ref().and_then(ChildAgent::label);
    needle.is_empty()
        || [
            row.title.as_str(),
            row.status.label(),
            &job.workspace.to_string_lossy(),
        ]
        .into_iter()
        .chain(agent.as_deref())
        .chain(row.facts.iter().map(String::as_str))
        .any(|text| text.to_lowercase().contains(needle))
}

fn row(job: &JobSummary, depth: usize) -> Row {
    let live = job.live.as_ref();
    let mut facts: Vec<String> = job
        .worktree
        .iter()
        .map(|worktree| worktree.branch.clone())
        .collect();
    if job.worktree_stale {
        facts.push("stale worktree".to_owned());
    }
    if let Some(live) = live {
        facts.push(live.model.model.clone());
        if let Some(elapsed) = live.turn_elapsed_ms {
            facts.push(format_elapsed(Duration::from_millis(elapsed)));
        }
        if let Some(cost) = live.usage.and_then(|usage| usage.cost_usd_micros) {
            facts.push(usage_cost::format_usd(cost));
        }
    }
    Row {
        job: job.id.clone(),
        depth,
        status: status(job),
        agent: job.child.as_ref().and_then(ChildAgent::of),
        title: daemon_job::title(job),
        facts,
        reason: job.error.as_deref().and_then(first_line),
    }
}

/// The first line of `text` that says something.
fn first_line(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
}

fn status(job: &JobSummary) -> Status {
    match waits_on(job) {
        Some(Waits::Person) => return Status::NeedsInput,
        Some(Waits::Session) => return Status::AsksSession,
        None => {}
    }
    match job.state {
        JobState::Running | JobState::WaitingForInput => Status::Running,
        JobState::Queued => Status::Queued,
        JobState::Idle => Status::Idle,
        JobState::Completed => Status::Completed,
        JobState::Failed => Status::Failed,
        JobState::Cancelled => Status::Cancelled,
        JobState::TimedOut => Status::TimedOut,
        JobState::Interrupted => Status::Interrupted,
        JobState::Unknown => Status::Unknown,
        // `JobState` is non-exhaustive.
        _ => Status::Unknown,
    }
}

#[cfg(test)]
#[path = "rows_tests.rs"]
mod tests;
