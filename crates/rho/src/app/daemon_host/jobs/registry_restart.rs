//! The turns a restart interrupted, as the next daemon takes them to continue
//! (see `sessions::restart_resume`).

use std::{collections::BTreeMap, time::Duration};

use super::{persist, JobRegistry};
use crate::app::daemon_host::{
    jobs::{unix_now, JobId, JobRecord, JobSubject},
    Startup,
};

/// How long after a restart interrupted a turn a daemon that started anew
/// still continues it.
//
// A policy: long enough for a daemon with hundreds of sessions to exit and
// the next to start, too short to continue work its user has moved on from.
const FRESH_START_CONTINUES_WITHIN: Duration = Duration::from_secs(10 * 60);

impl JobRegistry {
    /// The sessions whose turn the last daemon's restart in place
    /// interrupted, as their jobs' marks say. Clears every mark, on disk
    /// too, before the caller continues any turn, so a daemon that dies
    /// continuing them never continues them again. Call once, as the daemon
    /// starts: every start clears the marks, a restart's or not. A
    /// [`Startup::Fresh`] daemon gets only those of a restart that ran out of
    /// time and exited, no longer ago than [`FRESH_START_CONTINUES_WITHIN`].
    pub(in crate::app::daemon_host) fn take_restart_interrupted(
        &self,
        startup: Startup,
    ) -> Vec<rho_sdk::SessionId> {
        let now = unix_now();
        self.take_marks(&mut self.lock())
            .into_iter()
            .filter(|(_, interrupted_at)| match startup {
                Startup::RestartedInPlace => true,
                Startup::Fresh => {
                    now.saturating_sub(*interrupted_at) <= FRESH_START_CONTINUES_WITHIN.as_secs()
                }
            })
            .map(|(session, _)| session)
            .collect()
    }

    /// Clears every restart mark in `jobs`, on disk too. Returns the marked
    /// sessions, each with the Unix time its turn was interrupted.
    pub(super) fn take_marks(
        &self,
        jobs: &mut BTreeMap<JobId, JobRecord>,
    ) -> Vec<(rho_sdk::SessionId, u64)> {
        let mut sessions = Vec::new();
        for record in jobs.values_mut() {
            if !record.resume_after_restart {
                continue;
            }
            record.resume_after_restart = false;
            persist(&self.store, record);
            match &record.subject {
                JobSubject::Session { session } => {
                    sessions.push((session.clone(), record.updated_at));
                }
                // Only a session job is ever marked.
                JobSubject::Subagent { .. } | JobSubject::Workflow { .. } => {}
            }
        }
        sessions
    }
}
