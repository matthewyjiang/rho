//! What waits for the person on a session's surfaces, on its way to the
//! session's job and to push.
//!
//! The surfaces count it (`tools/ui/waiting.rs`) and the job keeps it and
//! decides what a push is due for (`jobs/registry_waiting.rs`). This links
//! the two while the session is loaded, and ends each grace period. The
//! end reads the job alone, so a session unloaded meanwhile is still pushed,
//! and a daemon that stops during one leaves it to the next, which gives it
//! whole again.

use std::{sync::Arc, time::Duration};

use super::{push::grace_period, store::store_blocking, LoadedSession, Sessions};
use crate::app::{
    daemon_host::jobs::{Grace, JobId, Pushes},
    push::{Notification, PushContext},
};
use rho_sessions::{session::Session as StoredSession, tools::ui::Found};

impl Sessions {
    /// Has `session`'s job hear what waits on its surfaces, from now until
    /// it unloads, starting with what they show already. One opened without
    /// surfaces, as by a client that draws none, leaves what its job says
    /// alone.
    pub(super) fn follow_waiting(&self, session: &LoadedSession) {
        let Some(surfaces) = session.background.surfaces() else {
            return;
        };
        let (sessions, jobs) = (self.myself.clone(), Arc::clone(&self.jobs));
        let (push, job) = (Arc::clone(&self.push), session.job.clone());
        surfaces.follow(move |waiting, found| {
            let pushes = match push.is_on() {
                true => Pushes::On,
                false => Pushes::Off,
            };
            match jobs.set_waiting(&job, waiting, found, pushes) {
                Grace::Began => {
                    if let Some(sessions) = sessions.upgrade() {
                        sessions.push_after_grace(job.clone());
                    }
                }
                Grace::No => {}
            }
        });
        surfaces.tell_waiting(Found::Again);
    }

    /// Gives each push an earlier daemon stopped before the end of its grace
    /// period another one. Call it once push has read whether it is on.
    pub(in crate::app::daemon_host) fn push_what_still_waits(&self) {
        let Some(sessions) = self.myself.upgrade() else {
            return;
        };
        for job in self.jobs.graces_left_open() {
            sessions.push_after_grace(job);
        }
    }

    /// Ends the grace period of what waits on job `job`'s surfaces once it
    /// is over.
    fn push_after_grace(self: &Arc<Self>, job: JobId) {
        let sessions = Arc::clone(self);
        let context = self.push_context();
        tokio::spawn(async move {
            // Again for what began to wait while a push was sent.
            loop {
                let grace = grace_period(&sessions.settings).await;
                match sessions.push_waiting(&job, grace, &context).await {
                    Grace::Began => {}
                    Grace::No => break,
                }
            }
        });
    }

    /// After `grace`, sends the push due for what waits on job `job`'s
    /// surfaces, unless nothing it is due for waits any more, push is off,
    /// or the person put the session away. Says whether what began to wait
    /// while it was sent began a grace period.
    pub(super) async fn push_waiting(
        &self,
        job: &JobId,
        grace: Duration,
        context: &Arc<dyn PushContext>,
    ) -> Grace {
        tokio::time::sleep(grace).await;
        let send = self.push.is_on() && !self.put_away(job).await;
        let Some(due) = self.jobs.end_grace(job, send) else {
            return Grace::No;
        };
        let notification = Notification::surfaces(
            rho_protocol::SessionId::new(due.session.as_str()),
            due.title.as_deref().unwrap_or_default(),
            &due.question,
        );
        let reach = self.push.send(&notification, context).await;
        self.jobs.push_ended(job, reach)
    }

    /// Whether the person snoozed job `job`'s session, or marked it done and
    /// nothing happened in it since, or its files are not there. One whose
    /// mark cannot be read is not.
    async fn put_away(&self, job: &JobId) -> bool {
        let Some(record) = self.jobs.get(job) else {
            return false;
        };
        if !record.presence.is_there() {
            return true;
        }
        let Some(session) = record.subject.session().cloned() else {
            return false;
        };
        let (rho_home, finished_at) = (self.rho_home.clone(), self.finished_at(&session));
        let read = store_blocking("read the session's mark", move || {
            let moved_at = record.updated_at;
            StoredSession::is_put_away(&rho_home, session.as_str(), moved_at, finished_at)
        });
        read.await.unwrap_or_else(|error| {
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::waiting", %job, %error, "could not read a session's mark; pushing what waits in it");
            false
        })
    }
}

impl LoadedSession {
    /// The session's turn ends: what the person answered and it left on its
    /// surfaces waits again.
    pub(super) fn recount_waiting(&self) {
        if let Some(surfaces) = self.background.surfaces() {
            surfaces.turn_ended();
        }
    }
}

#[cfg(test)]
#[path = "waiting_tests.rs"]
mod tests;
