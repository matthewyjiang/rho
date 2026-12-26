//! Whether a job runs a turn alone, and who waits to hear that it may have
//! changed.

use std::{
    collections::{hash_map::Entry, HashMap},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use tokio::sync::{futures::Notified, Notify};

use super::JobRegistry;
use crate::app::daemon_host::jobs::{JobId, JobRecord, JobState};

/// Who follows which job ([`JobRegistry::follow_alone`]). Its lock is taken
/// under the registry's and takes none itself.
#[derive(Default)]
pub(super) struct Followers(Mutex<HashMap<JobId, Followed>>);

#[derive(Default)]
struct Followed {
    /// How many follow the job: a turn that ends may still do so as the
    /// job's next one starts.
    by: usize,
    changed: Arc<Notify>,
}

impl Followers {
    /// Tells who follows `record`'s job, or the job that started it, that its
    /// state changed or it is gone. One forgotten while not in progress needs
    /// no telling.
    pub(super) fn tell(&self, record: &JobRecord) {
        let followers = self.lock();
        for id in std::iter::once(&record.id).chain(&record.parent) {
            if let Some(followed) = followers.get(id) {
                followed.changed.notify_waiters();
            }
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<JobId, Followed>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Follows one job until dropped.
pub(in crate::app::daemon_host) struct AloneFollower<'a> {
    followers: &'a Followers,
    id: &'a JobId,
    changed: Arc<Notify>,
}

impl AloneFollower<'_> {
    /// Resolves once [`JobRegistry::runs_alone`] may answer otherwise for the
    /// job. Enable it before asking, so a change in between is not missed.
    pub(in crate::app::daemon_host) fn changed(&self) -> Notified<'_> {
        self.changed.notified()
    }
}

impl Drop for AloneFollower<'_> {
    fn drop(&mut self) {
        let mut followers = self.followers.lock();
        if let Entry::Occupied(mut followed) = followers.entry(self.id.clone()) {
            followed.get_mut().by -= 1;
            if followed.get().by == 0 {
                followed.remove();
            }
        }
    }
}

impl JobRegistry {
    /// Whether job `id` runs a turn alone: `running`, with no job it
    /// started still queued, running, or waiting for input. Only then does
    /// a started session's turn hold its slot in the daemon-wide budget
    /// (#1714). A job it started may be one it does not wait on yet; the
    /// turn lends its slot all the same, since it cannot tell (see
    /// `sessions::budget`).
    pub(in crate::app::daemon_host) fn runs_alone(&self, id: &JobId) -> bool {
        let jobs = self.lock();
        jobs.get(id)
            .is_some_and(|record| record.state == JobState::Running)
            && !jobs
                .values()
                .any(|record| record.parent.as_ref() == Some(id) && record.state.in_progress())
    }

    /// Follows what [`Self::runs_alone`] answers for job `id`. Many turns wait
    /// for that at once, and each looks through every job when it wakes, so
    /// they do not wait for [`Self::changed`], which any job wakes.
    pub(in crate::app::daemon_host) fn follow_alone<'a>(
        &'a self,
        id: &'a JobId,
    ) -> AloneFollower<'a> {
        let mut followers = self.followers.lock();
        let followed = followers.entry(id.clone()).or_default();
        followed.by += 1;
        AloneFollower {
            followers: &self.followers,
            id,
            changed: Arc::clone(&followed.changed),
        }
    }
}

#[cfg(test)]
#[path = "registry_alone_tests.rs"]
mod tests;
