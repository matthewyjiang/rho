//! What a session's job keeps for opening the session with no client (see
//! `sessions/unattended.rs`), and that it could not be opened.

use std::collections::HashSet;

use rho_protocol::{PromptedBy, TurnError, TurnErrorKind, TurnOutcome};
use rho_sdk::SessionId;

use super::{persist, prompted, starter::latest_session_jobs, JobRegistry, WorkLeft};
use crate::{
    app::daemon_host::{
        jobs::{JobEvent, JobId, JobRecord, JobState, TurnEnd, TurnRecord},
        sessions::{OpenedFor, SavedOpening},
    },
    permission::PermissionMode,
};

impl JobRegistry {
    /// Records what job `id`'s session just opened with. Not a transition:
    /// `updated_at` keeps when the job was last used.
    pub(in crate::app::daemon_host) fn set_opening(&self, id: &JobId, opening: SavedOpening) {
        let mut jobs = self.lock();
        let Some(record) = jobs.get_mut(id) else {
            return;
        };
        if record.opening.as_ref() != Some(&opening) {
            record.opening = Some(opening);
            persist(&self.store, record);
        }
    }

    /// Records that job `id`'s session is that of a subagent of
    /// `subagent_of`, if of any, where its record doesn't say so yet. Not a
    /// transition.
    pub(in crate::app::daemon_host) fn set_subagent_of(
        &self,
        id: &JobId,
        subagent_of: Option<SessionId>,
    ) {
        let mut jobs = self.lock();
        let Some(record) = jobs.get_mut(id) else {
            return;
        };
        if record.subagent_of.is_none() && subagent_of.is_some() {
            record.subagent_of = subagent_of;
            persist(&self.store, record);
            self.changed.notify_waiters();
        }
    }

    /// Records that job `id`'s session runs in `mode` now.
    pub(in crate::app::daemon_host) fn set_opening_mode(&self, id: &JobId, mode: PermissionMode) {
        let mut jobs = self.lock();
        let Some(record) = jobs.get_mut(id) else {
            return;
        };
        if record
            .opening
            .as_mut()
            .is_some_and(|opening| opening.set_mode(mode))
        {
            persist(&self.store, record);
            drop(jobs);
            self.wait_saved(id);
        }
    }

    /// The sessions the daemon can open with no client, as the latest job of
    /// each one's turns says, while `hooks_setting` is the setting that
    /// trusts projects' hooks.
    pub(in crate::app::daemon_host) fn opened_unattended(
        &self,
        hooks_setting: Option<bool>,
    ) -> HashSet<SessionId> {
        let last: Vec<(SessionId, JobRecord)> = latest_session_jobs(self.lock().values())
            .into_iter()
            .filter(|(_, record)| SavedOpening::of_job(record, OpenedFor::DaemonTurn).is_ok())
            .map(|(session, record)| (session.clone(), record.clone()))
            .collect();
        // Off the lock: it may read each project's hooks file.
        last.into_iter()
            .filter(|(_, record)| {
                SavedOpening::of_job_under(record, OpenedFor::DaemonTurn, hooks_setting).is_ok()
            })
            .map(|(session, _)| session)
            .collect()
    }

    /// Records that the daemon could not open job `id`'s session for a turn
    /// of its own, for the reason `error`: as a turn that failed before it
    /// began, which clients show, a session that reports to its starter
    /// tells it, and the next turn clears. Whether it did: not again for the
    /// reason the job already failed with, nor while a turn is under way or
    /// the last one's end has yet to be told, which this would replace.
    pub(in crate::app::daemon_host) fn not_opened(&self, id: &JobId, error: &str) -> bool {
        let mut jobs = self.lock();
        let Some(record) = jobs.get_mut(id) else {
            return false;
        };
        let failed = TurnEnd::Failed(error.to_owned());
        let untold = record
            .turn
            .as_ref()
            .is_some_and(|turn| turn.starter.is_some() || turn.prompter.is_some());
        if untold || record.state == JobState::Ended(failed.clone()) {
            return false;
        }
        if self.transition(record, JobEvent::TurnStarted).is_err() {
            return false;
        }
        record.turn = Some(TurnRecord {
            starter: record.reports_to.clone(),
            prompted_by: Some(PromptedBy::Rho),
            ..TurnRecord::starting(/*key*/ None)
        });
        prompted::turn_started(record);
        self.transition(record, JobEvent::TurnEnded(failed))
            .expect("a turn that just started can end");
        prompted::turn_ended(record, WorkLeft::Untaken);
        record.outcome = Some(TurnOutcome::Failed {
            error: TurnError {
                kind: TurnErrorKind::Other,
                message: error.to_owned(),
            },
        });
        // Its end stands for the report the session could not make.
        record.word = None;
        persist(&self.store, record);
        self.changed.notify_waiters();
        drop(jobs);
        // Its starter is told next, once.
        self.wait_saved(id);
        true
    }
}

#[cfg(test)]
#[path = "registry_opening_tests.rs"]
mod tests;
