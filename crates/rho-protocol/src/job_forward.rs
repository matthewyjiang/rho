//! What a connection's job forwarder sends (see the parent module): the
//! jobs that changed since the last list it saw. For a client that counts
//! the time of running turns itself ([`crate::JobListQuery::counts_turn_time`]), a
//! turn's time that grew with the wall clock is no change.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use tokio::sync::watch;

use crate::methods::{FinishedJobs, JobChangedParams, JobId, JobListResponse, JobSummary};

/// How far a running turn's time may be from what a client that counts it
/// shows before its job is sent again.
const TURN_TIME_TOLERANCE: Duration = Duration::from_secs(1);

/// The daemon's jobs, and when their list was built.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct BuiltJobs {
    pub list: JobListResponse,
    /// The wall clock as the list was built. The turns' times in `list` are
    /// as of then, however much later a connection reads it.
    pub at: SystemTime,
}

impl BuiltJobs {
    pub fn new(list: JobListResponse, at: SystemTime) -> Self {
        Self { list, at }
    }
}

/// Every job the daemon keeps, published whole each time one changes.
/// [`crate::Service::watch_jobs`] returns one; the connection answers with
/// the jobs the query lists, then sends what changed of them as a
/// `rho/job/changed` notification.
pub struct JobWatch(pub(super) Published, pub(super) Option<watch::Receiver<()>>);

pub(super) enum Published {
    Undated(watch::Receiver<Arc<JobListResponse>>),
    Built(watch::Receiver<Arc<BuiltJobs>>),
}

impl JobWatch {
    /// A watch of lists that don't say when they were built, so a client
    /// that counts the turns' time is still sent each job as its time
    /// passes. Prefer [`Self::built`].
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): take BuiltJobs in JobWatch::new and remove JobWatch::built.
    ///
    /// A minor cannot change what this takes.
    pub fn new(receiver: watch::Receiver<Arc<JobListResponse>>) -> Self {
        Self(Published::Undated(receiver), None)
    }

    /// A watch of lists that say when they were built.
    pub fn built(receiver: watch::Receiver<Arc<BuiltJobs>>) -> Self {
        Self(Published::Built(receiver), None)
    }

    /// Notify local followers when the linked rows of the detailed session
    /// list change, or its other rows do after it was answered. Never relayed to another machine.
    #[must_use]
    pub fn with_remote_sessions(mut self, changes: watch::Receiver<()>) -> Self {
        self.1 = Some(changes);
        self
    }
}

/// What changed from `sent` to `next` of the jobs `finished` lists: each
/// job that is new or not the `same` and is listed in either, so a listed
/// job that finishes is sent once more, and each job listed in `sent` that
/// `next` no longer has.
pub(super) fn job_changes(
    finished: FinishedJobs,
    sent: &JobListResponse,
    next: &JobListResponse,
    same: impl Fn(&JobSummary, &JobSummary) -> bool,
) -> JobChangedParams {
    let before: HashMap<_, _> = sent.jobs.iter().map(|job| (&job.id, job)).collect();
    let jobs = next
        .jobs
        .iter()
        .filter(|job| {
            let was = before.get(&job.id).copied();
            was.is_none_or(|was| !same(was, job))
                && (finished.lists(job) || was.is_some_and(|was| finished.lists(was)))
        })
        .cloned()
        .collect();
    let kept: HashSet<_> = next.jobs.iter().map(|job| &job.id).collect();
    let removed = sent
        .jobs
        .iter()
        .filter(|job| finished.lists(job) && !kept.contains(&job.id))
        .map(|job| job.id.clone())
        .collect();
    JobChangedParams::new(jobs, removed)
}

/// When each running turn began, in milliseconds of the wall clock's Unix
/// time, by the time last sent to one connection. A client that counts from
/// that time is right for as long as this holds. Kept from the last send,
/// not the last look, or small errors would add up unseen.
pub(super) struct TurnClocks(HashMap<JobId, i128>);

impl TurnClocks {
    /// The clocks of a client answered with `sent`.
    pub(super) fn of(sent: &BuiltJobs) -> Self {
        let mut clocks = Self(HashMap::new());
        clocks.note(&sent.list.jobs, sent.at);
        clocks
    }

    /// [`job_changes`] for a client that counts the turns' time itself: a
    /// job of which only that time passed is none. The caller sends them,
    /// as the client then counts from the times they carry.
    pub(super) fn changes(
        &mut self,
        finished: FinishedJobs,
        sent: &BuiltJobs,
        next: &BuiltJobs,
    ) -> JobChangedParams {
        let changed = job_changes(finished, &sent.list, &next.list, |was, job| {
            was == job || self.only_ran(was, job, next.at)
        });
        let kept: HashSet<_> = next.list.jobs.iter().map(|job| &job.id).collect();
        self.0.retain(|id, _| kept.contains(id));
        self.note(&changed.jobs, next.at);
        changed
    }

    /// Notes the times in `jobs`, as built at `at` and sent.
    fn note(&mut self, jobs: &[JobSummary], at: SystemTime) {
        for job in jobs {
            match turn_ms(job) {
                Some(elapsed) => self.0.insert(job.id.clone(), began(elapsed, at)),
                None => self.0.remove(&job.id),
            };
        }
    }

    /// Whether `job`, built at `at`, differs from `was` only in its turn's
    /// time, and a client that counts it shows about that time already.
    fn only_ran(&self, was: &JobSummary, job: &JobSummary, at: SystemTime) -> bool {
        let (Some(before), Some(elapsed), Some(sent)) =
            (turn_ms(was), turn_ms(job), self.0.get(&job.id))
        else {
            return false;
        };
        let off = began(elapsed, at).abs_diff(*sent);
        if elapsed < before || off > TURN_TIME_TOLERANCE.as_millis() {
            return false;
        }
        let mut was = was.clone();
        if let Some(live) = &mut was.live {
            live.turn_elapsed_ms = Some(elapsed);
        }
        was == *job
    }
}

fn turn_ms(job: &JobSummary) -> Option<u64> {
    job.live.as_ref()?.turn_elapsed_ms
}

/// When a turn that has run `elapsed` milliseconds at `at` began.
fn began(elapsed: u64, at: SystemTime) -> i128 {
    let at = at.duration_since(UNIX_EPOCH).unwrap_or_default();
    // Far below `i128::MAX` milliseconds.
    i128::try_from(at.as_millis()).unwrap_or(i128::MAX) - i128::from(elapsed)
}

#[cfg(test)]
#[path = "job_forward_tests.rs"]
mod tests;
