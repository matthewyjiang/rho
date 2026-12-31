//! The rails of the session: the subagent and workflow runs and the
//! sessions the session started, as the daemon's jobs name them, and the
//! background processes it started (`daemon_processes`).
//!
//! The daemon lists a job per subagent run and per drive of a workflow run
//! (`rho/job/list`), which says whose it is; what a run is doing is in the
//! files the daemon writes under the rho home this process shares
//! (`daemon_subagents`, `daemon_workflows`). The rails ask for the jobs
//! when a session is first followed, once whenever a turn ends, and while a
//! turn runs or the last list named a run the rails show, the only times
//! one can start or change, at most once per [`RAIL_POLL`]. A daemon that
//! follows the list sends its changes by itself (`daemon_requests/jobs_follow.rs`), and
//! a read then asks nothing of it. A subagent added to the followed list
//! after the turn's last read wakes its session's rail.
//!
//! The daemon delivers results itself. A finished subagent row leaves when
//! the transcript shows its result, or [`ENDED_RETENTION`] after its run
//! ended; a workflow row leaves once the daemon no longer lists its result
//! as pending (`daemon_workflows`).

use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use rho_protocol::{
    JobChangedParams, JobId, JobKind, JobListResponse, JobState, JobSummary, SessionId,
};

use super::{
    daemon_background::SessionBackground,
    daemon_job,
    daemon_started::StartedSessions,
    daemon_subagents::{asking_runs, SubagentRuns},
    daemon_workflows::WorkflowRuns,
    App,
};
use rho_other_agents::subagent;

/// The least time between two job lists: the idle loop's tick while a rail
/// shows runs (`app_loop.rs`).
pub(super) const RAIL_POLL: Duration = Duration::from_millis(500);

/// How long a finished run stays on its rail, as the subagent manager's
/// rail keeps a run whose result it will not see delivered
/// (`subagent_manager.rs`).
pub(super) const ENDED_RETENTION: Duration = Duration::from_secs(10);

/// When a rail asks the daemon for its rows: when a session is first
/// followed, once whenever a turn ends, and while its rows may change, at
/// most once per [`RAIL_POLL`].
#[derive(Default)]
pub(super) struct RailPoll {
    /// When the rows were last asked for; `None` while a read is owed
    /// whatever the session is doing: before the first, after a session
    /// switch, and once a turn ended.
    asked: Option<Instant>,
    /// Whether that read has not been answered yet.
    waiting: bool,
    /// Whether the last answer named a row the rail shows, which may change
    /// with no turn running, or failed, so that nothing is known. The
    /// answer, not the rows, says so: a run whose files could not be read
    /// just then has no row and is still going.
    shows: bool,
}

impl RailPoll {
    /// Whether to ask now. `may_change` says the rows may have changed
    /// since the last answer for a reason the answer could not know.
    pub(super) fn due(&self, may_change: bool) -> bool {
        !self.waiting
            && self
                .asked
                .is_none_or(|asked| (may_change || self.shows) && asked.elapsed() >= RAIL_POLL)
    }

    pub(super) fn asked(&mut self) {
        self.asked = Some(Instant::now());
        self.waiting = true;
    }

    /// Takes an answer; `shows` as the field says.
    pub(super) fn answered(&mut self, shows: bool) {
        self.waiting = false;
        self.shows = shows;
    }

    /// Owes the rail one more read, whatever the session is doing.
    pub(super) fn owe(&mut self) {
        self.asked = None;
    }
}

/// What the rails remember between reads.
#[derive(Default)]
pub(super) struct DaemonRail {
    jobs: RailPoll,
    pub(super) processes: RailPoll,
    pub(super) subagents: SubagentRuns,
    pub(super) sessions: StartedSessions,
    pub(super) workflows: WorkflowRuns,
    pub(super) background: SessionBackground,
}

impl DaemonRail {
    /// Owes the rails one more read each: a turn ended, and may have
    /// started a run or a process since the last, however briefly it ran.
    pub(super) fn turn_ended(&mut self) {
        self.jobs.owe();
        self.processes.owe();
    }

    /// Whether the rails show runs that change with no turn running, so
    /// the idle loop keeps asking after them. A process row keeps the loop
    /// ticking itself.
    pub(super) fn shows_runs(&self) -> bool {
        self.jobs.shows
    }
}

/// Applies a push and returns the sessions whose rails gained a subagent.
/// Its parent may arrive in the same push. Updates to a known job, such
/// as its usage, leave the regular rail refresh in charge.
pub(super) fn apply_job_change(
    list: &mut JobListResponse,
    change: JobChangedParams,
) -> Vec<SessionId> {
    let parents: HashSet<_> = change
        .jobs
        .iter()
        .filter(|job| {
            job.kind == JobKind::Subagent && !list.jobs.iter().any(|known| known.id == job.id)
        })
        .filter_map(|job| job.parent.clone())
        .collect();
    list.apply(change);
    if parents.is_empty() {
        return Vec::new();
    }
    list.jobs
        .iter()
        .filter(|job| job.kind == JobKind::Session && parents.contains(&job.id))
        .filter_map(|job| job.session.clone())
        .collect()
}

/// The jobs of `kind` the session `session` started itself that a rail
/// shows (see [`shows_on_rail`]).
pub(super) fn rail_jobs<'a>(
    jobs: &'a [JobSummary],
    session: &str,
    kind: JobKind,
    now: u64,
) -> Vec<&'a JobSummary> {
    own_jobs(jobs, session, kind)
        .into_iter()
        .filter(|job| shows_on_rail(job, now))
        .collect()
}

/// The jobs of the session `session` itself.
pub(super) fn session_jobs<'a>(
    jobs: &'a [JobSummary],
    session: &'a str,
) -> impl Iterator<Item = &'a JobSummary> {
    jobs.iter().filter(move |job| {
        job.kind == JobKind::Session
            && job
                .session
                .as_ref()
                .is_some_and(|id| id.as_str() == session)
    })
}

/// The jobs of `kind` the session `session` started itself, whatever they
/// are doing. A workflow's agent nodes are not the session's own, and keep
/// their artifacts elsewhere. A reopened subagent's session is not one it
/// started: its run stands for it.
pub(super) fn own_jobs<'a>(
    jobs: &'a [JobSummary],
    session: &str,
    kind: JobKind,
) -> Vec<&'a JobSummary> {
    let own: HashSet<&JobId> = session_jobs(jobs, session).map(|job| &job.id).collect();
    jobs.iter()
        .filter(|job| {
            job.kind == kind
                && !daemon_job::is_reopened_subagent(job)
                && job
                    .parent
                    .as_ref()
                    .is_some_and(|parent| own.contains(parent))
        })
        .collect()
}

/// The job of the session that started `session`, while the daemon lists it.
pub(super) fn starter_job<'a>(jobs: &'a [JobSummary], session: &str) -> Option<&'a JobSummary> {
    let parent = session_jobs(jobs, session).find_map(|job| job.parent.as_ref())?;
    jobs.iter()
        .find(|job| job.kind == JobKind::Session && &job.id == parent)
}

/// Whether a rail shows `job` at `now` (Unix seconds): while it may still
/// change, while the session has yet to be given its result, and no longer
/// than [`ENDED_RETENTION`] after it ended. A session the session started
/// shows while its turn is under way or it waits on a person: between turns
/// it otherwise waits on nobody, as an ended run does.
pub(super) fn shows_on_rail(job: &JobSummary, now: u64) -> bool {
    let working = match job.kind {
        // Between turns, one still waits on a person while its
        // subagent's question does, or something on its surfaces.
        JobKind::Session => job.state.in_progress() || daemon_job::waits_on(job).is_some(),
        JobKind::Subagent | JobKind::Workflow => may_still_change(job.state),
        // `JobKind` is non-exhaustive.
        _ => may_still_change(job.state),
    };
    working || job.result_pending || now.saturating_sub(job.updated_at) < ENDED_RETENTION.as_secs()
}

/// Whether a job in `state` may still change.
pub(super) fn may_still_change(state: JobState) -> bool {
    match state {
        JobState::Idle | JobState::Queued | JobState::Running | JobState::WaitingForInput => true,
        JobState::Completed
        | JobState::Failed
        | JobState::Cancelled
        | JobState::TimedOut
        | JobState::Interrupted
        | JobState::Unknown => false,
        // A state this build does not know cannot be waited on.
        _ => false,
    }
}

impl App {
    /// Asks the daemon for its jobs and the session's processes when the
    /// rails are due a refresh. The answers arrive as views; see
    /// [`Self::show_daemon_jobs`] and [`Self::show_daemon_processes`].
    pub(super) fn refresh_daemon_rail(&mut self) {
        self.refresh_daemon_processes();
        let session = &self.info.session.daemon;
        // The rails wait for the session to come back; an open list shows
        // the other sessions meanwhile.
        if session.ended() && !self.sessions_view_open() {
            return;
        }
        // A run starts only in a turn, and changes only while it shows. An
        // open list of sessions shows every session's jobs, and one of pull
        // requests goes by them, which change whatever this one is doing.
        let may_change = self.turn.is_provider_turn()
            || self.sessions_view_open()
            || self.pull_request_list_open();
        let jobs = &mut self.daemon_rail.jobs;
        if jobs.due(may_change) && session.request_jobs().is_ok() {
            jobs.asked();
        }
    }

    /// Owes the job list one more read, whatever the session is doing.
    pub(super) fn owe_daemon_jobs(&mut self) {
        self.daemon_rail.jobs.owe();
    }

    /// Puts the followed session's runs among `jobs` on the subagent and
    /// workflow rails. A failed list keeps the rows the rails have, and is
    /// asked for again; the next one replaces them.
    pub(super) fn show_daemon_jobs(&mut self, jobs: Result<Vec<JobSummary>, String>) {
        let jobs = match jobs {
            Ok(jobs) => jobs,
            // An open list of sessions says why.
            Err(_) => {
                // Whether a run shows is unknown, such as one the turn that
                // just ended started.
                self.daemon_rail.jobs.answered(/*shows*/ true);
                return;
            }
        };
        let now = subagent::unix_now_secs();
        // A session not opened yet runs nothing.
        let session = self.info.session.daemon.id();
        self.surfaces.waiting = session
            .and_then(|id| session_jobs(&jobs, id).last())
            .map(|job| job.waiting.map_or(0, |waiting| waiting.count));
        let rail = |kind| match session {
            Some(session) => rail_jobs(&jobs, session, kind, now),
            None => Vec::new(),
        };
        let (workflows, subagents) = (rail(JobKind::Workflow), rail(JobKind::Subagent));
        // `/attach` lists every session it started; the rail, those it shows.
        let sessions = match session {
            Some(session) => own_jobs(&jobs, session, JobKind::Session),
            None => Vec::new(),
        };
        let starter = session.and_then(|session| starter_job(&jobs, session));
        let asking = session.map_or_else(HashMap::new, |session| asking_runs(&jobs, session));
        self.show_daemon_workflows(&workflows, now);
        self.show_daemon_subagents(&subagents, &asking, now);
        let shows_sessions = self.show_started_sessions(&sessions, starter, now);
        self.daemon_rail
            .jobs
            .answered(!workflows.is_empty() || !subagents.is_empty() || shows_sessions);
    }

    /// Forgets the session the rails showed, for the one followed next.
    pub(super) fn reset_daemon_rail(&mut self) {
        self.daemon_rail = DaemonRail::default();
        self.agent_rail.ingest_runs(Vec::new(), &HashMap::new());
        self.agent_rail.ingest_sessions(Vec::new());
        self.workflow_panel.ingest(Vec::new());
        self.process_panel.ingest(Vec::new());
    }
}

#[cfg(test)]
#[path = "daemon_jobs_tests.rs"]
mod tests;
