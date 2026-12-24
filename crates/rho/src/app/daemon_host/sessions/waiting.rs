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
use crate::{
    app::{
        daemon_host::jobs::{Grace, JobId, Pushes},
        push::{Notification, PushContext},
    },
    session::Session as StoredSession,
    tools::ui::Found,
};

impl Sessions {
    /// Has `session`'s job hear what waits on its surfaces, from now until
    /// it unloads, starting with what they show already. One opened without
    /// surfaces, as by a client that draws none, leaves what its job says
    /// alone. So does one an agent of another runtime runs until its next
    /// `ui` call: its surfaces are not rebuilt from what it showed before.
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
        if session.runtime == crate::agent::AgentRuntime::Rho {
            surfaces.tell_waiting(Found::Again);
        }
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
            let grace = grace_period(&sessions.settings).await;
            sessions.push_waiting(job, grace, context).await;
        });
    }

    /// After `grace`, sends the push due for what waits on job `job`'s
    /// surfaces, unless nothing it is due for waits any more, push is off,
    /// or the person put the session away.
    pub(super) async fn push_waiting(
        &self,
        job: JobId,
        grace: Duration,
        context: Arc<dyn PushContext>,
    ) {
        tokio::time::sleep(grace).await;
        let send = self.push.is_on() && !self.put_away(&job).await;
        let Some(due) = self.jobs.end_grace(&job, send) else {
            return;
        };
        let notification = Notification::surfaces(
            rho_protocol::SessionId::new(due.session.as_str()),
            due.title.as_deref().unwrap_or_default(),
            &due.question,
        );
        self.push.send(&notification, &context).await;
    }

    /// Whether the person snoozed job `job`'s session, or marked it done and
    /// nothing happened in it since. One whose mark cannot be read is not.
    async fn put_away(&self, job: &JobId) -> bool {
        let Some(record) = self.jobs.get(job) else {
            return false;
        };
        let Some(session) = record.subject.session().cloned() else {
            return false;
        };
        let rho_home = self.rho_home.clone();
        let read = store_blocking("read the session's mark", move || {
            StoredSession::is_put_away(&rho_home, session.as_str(), record.updated_at)
        });
        read.await.unwrap_or_else(|error| {
            tracing::warn!(%job, %error, "could not read a session's mark; pushing what waits in it");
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
