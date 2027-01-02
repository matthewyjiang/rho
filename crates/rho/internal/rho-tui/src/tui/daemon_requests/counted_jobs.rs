//! The followed job list, with the time of each running turn counted here
//! between the daemon's messages: the follow asks to be sent no job of
//! which only that time passed ([`rho_protocol::JobListParams`]'s
//! `counts_turn_time`).

use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use rho_protocol::{JobChangedParams, JobId, JobListResponse, JobSummary, SessionId};

use crate::tui::daemon_jobs::apply_job_change;

/// How much further the wall clock moves than the one the turns are counted
/// with before this machine counts as having slept.
const SLEPT: Duration = Duration::from_secs(5);

/// One moment on the clock the turns are counted with, which may stand
/// still while the machine sleeps, and on the wall clock, which does not.
#[derive(Clone, Copy, Debug)]
pub(super) struct Now {
    pub(super) counted: Instant,
    pub(super) wall: SystemTime,
}

impl Now {
    fn read() -> Self {
        Self {
            counted: Instant::now(),
            wall: SystemTime::now(),
        }
    }

    /// Whether the machine slept between this moment and `later`. A wall
    /// clock set ahead looks the same.
    pub(super) fn slept_until(self, later: Self) -> bool {
        let counted = later.counted.saturating_duration_since(self.counted);
        // A wall clock set back is no sleep.
        let wall = later.wall.duration_since(self.wall).unwrap_or_default();
        wall.saturating_sub(counted) > SLEPT
    }
}

/// Where a follow reads the time.
#[derive(Clone)]
pub(super) struct Clock(Arc<dyn Fn() -> Now + Send + Sync>);

impl Clock {
    #[cfg(test)]
    pub(super) fn of(now: impl Fn() -> Now + Send + Sync + 'static) -> Self {
        Self(Arc::new(now))
    }

    pub(super) fn now(&self) -> Now {
        (self.0)()
    }
}

impl Default for Clock {
    fn default() -> Self {
        Self(Arc::new(Now::read))
    }
}

/// The daemon's jobs, and when each came.
pub(super) struct CountedJobs {
    list: JobListResponse,
    came: HashMap<JobId, Instant>,
}

impl CountedJobs {
    /// `list`, which came at `now`.
    pub(super) fn new(list: JobListResponse, now: Instant) -> Self {
        let came = list.jobs.iter().map(|job| (job.id.clone(), now)).collect();
        Self { list, came }
    }

    /// Applies `change`, which came at `now`, and returns the sessions whose
    /// rails gained a subagent ([`apply_job_change`]).
    pub(super) fn apply(&mut self, change: JobChangedParams, now: Instant) -> Vec<SessionId> {
        for job in &change.jobs {
            self.came.insert(job.id.clone(), now);
        }
        for id in &change.removed {
            self.came.remove(id);
        }
        apply_job_change(&mut self.list, change)
    }

    /// The jobs as the daemon last sent them.
    pub(super) fn as_sent(&self) -> &[JobSummary] {
        &self.list.jobs
    }

    /// The jobs at `now`: each running turn's time has grown since it came.
    pub(super) fn at(&self, now: Instant) -> Vec<JobSummary> {
        let mut jobs = self.list.jobs.clone();
        for job in &mut jobs {
            let turn = job
                .live
                .as_mut()
                .and_then(|live| live.turn_elapsed_ms.as_mut());
            if let (Some(turn), Some(came)) = (turn, self.came.get(&job.id)) {
                let since = now.saturating_duration_since(*came).as_millis();
                *turn = turn.saturating_add(u64::try_from(since).unwrap_or(u64::MAX));
            }
        }
        jobs
    }
}

#[cfg(test)]
#[path = "counted_jobs_tests.rs"]
pub(super) mod tests;
