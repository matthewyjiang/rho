//! When a session's work was over ([`Work::finished_at`]), worked out from
//! what its job and its pull request record keep each time it is asked, so
//! no turn, load or daemon has to be there as it becomes so.

use std::{collections::HashMap, sync::PoisonError};

use rho_sdk::SessionId;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use super::JobRegistry;
use crate::app::daemon_host::jobs::{
    unix_now_ms, JobEvent, JobId, JobRecord, JobState, JobSubject, Presence, TurnEnd,
};
use rho_pull_requests::Standing;

/// What a session's job keeps for [`Work::finished_at`]; every time is in
/// unix milliseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::app::daemon_host) struct WorkFacts {
    /// When a person last prompted, steered or answered the session, or an
    /// agent outside every session last prompted it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    person_at: Option<u64>,
    /// When it reported to its starter that its work is done, unless a later
    /// turn told that starter something else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reported_at: Option<u64>,
    /// When a turn last answered after that report and told the starter
    /// nothing: the report says nothing of what that turn began.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    silent_at: Option<u64>,
    /// When a turn last asked its starter for something, as one that was
    /// refused or ran out of steps does, and no later one reported the work
    /// done.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    asked_at: Option<u64>,
    /// When a turn that began last failed, was cancelled or was cut short by a
    /// daemon's end, and none completed since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failed_at: Option<u64>,
    /// The end of a turn whose branches the forge has yet to answer for: the
    /// turn may have opened a pull request nothing links. Not saved, since a
    /// later daemon asks no more.
    #[serde(skip)]
    unread_at: Option<u64>,
}

/// How a turn that answered left its session's work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app::daemon_host) enum Left {
    /// It reported the work done.
    Done,
    /// It said nothing of the work.
    AsItWas,
    /// Someone has to answer it first.
    Asked,
}

/// A session's work, as its job and the jobs it started say now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app::daemon_host) struct Work {
    facts: WorkFacts,
    turn_under_way: bool,
    /// Whether something of the session waits: a question, a surface or a
    /// message.
    pub(in crate::app::daemon_host) waits: bool,
    /// Whether work it started is in progress.
    pub(in crate::app::daemon_host) started_runs: bool,
    /// When a daemon's end last cut off work it started, with no turn of the
    /// session since, which would have dealt with it.
    cut_off_at: Option<u64>,
}

impl WorkFacts {
    pub(in crate::app::daemon_host::jobs) fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub(super) fn person_wrote(&mut self) {
        self.person_at = Some(unix_now_ms());
    }
}

/// Moves what `record` keeps of its session's failures on by `event`, at
/// `now_ms`. A turn that ended before it began says nothing of them.
pub(super) fn turn_moved(record: &mut JobRecord, event: &JobEvent, now_ms: u64) {
    let JobEvent::TurnEnded(end) = event else {
        return;
    };
    match end {
        TurnEnd::Completed => record.work.failed_at = None,
        TurnEnd::Failed(_)
        | TurnEnd::Cancelled
        | TurnEnd::TimedOut { .. }
        | TurnEnd::Interrupted => {
            if record.turn.as_ref().is_some_and(|turn| turn.began) {
                record.work.failed_at = Some(now_ms);
            }
        }
    }
}

impl JobRecord {
    /// When a daemon's end cut off job `started`, which this one started, if it
    /// did since this one's last turn ended and that job was not deleted.
    pub(super) fn yet_to_hear_of(&self, started: &JobRecord) -> Option<u64> {
        let cut_off = started.state == JobState::Ended(TurnEnd::Interrupted)
            && started.presence != Presence::Deleted;
        let ended = self.seen.turn_ended_at_ms.filter(|_| cut_off)?;
        // The end of the second the job keeps.
        (started.updated_at >= ended / 1000).then_some(started.updated_at * 1000 + 999)
    }
}

impl JobRecord {
    pub(in crate::app::daemon_host) fn waits_for_answer(&self) -> bool {
        !self.questions.is_empty() || self.waiting.wire().is_some()
    }
}

impl Work {
    pub(super) fn of(record: &JobRecord, started_runs: bool, cut_off_at: Option<u64>) -> Self {
        Self {
            facts: record.work,
            turn_under_way: record.state.in_progress(),
            waits: record.waits_for_answer(),
            started_runs,
            cut_off_at,
        }
    }

    /// When the session's work was over, in unix milliseconds; `None` while it
    /// is not. It is over once its linked pull requests all merged with nothing
    /// it started still running or cut off after, or once it reported so with
    /// none left unmerged, and nothing running or cut off that a later turn,
    /// which reported nothing, may have started; never while something of it waits. A person who wrote
    /// since, a turn that failed or was cut short since with none completed
    /// after, or one that asked for something makes it active again.
    pub(in crate::app::daemon_host) fn finished_at(&self, links: Standing) -> Option<u64> {
        // By the forge's time: one that merged before may be found after.
        let since_cut_off = links.last_forge_merged_at > self.cut_off_at;
        let merged = links
            .all_merged_at
            .filter(|_| !self.started_runs && (self.cut_off_at.is_none() || since_cut_off));
        let begun = self.started_runs || self.cut_off_at.is_some();
        let begun_since = begun && self.facts.silent_at.is_some();
        let reported = self.facts.reported_at;
        let reported = reported.filter(|_| !links.unmerged && !begun_since);
        let at = merged.max(reported)?;
        let since = [
            self.facts.person_at,
            self.facts.asked_at,
            self.facts.failed_at,
            self.facts.unread_at,
        ];
        let rests = !self.turn_under_way && !self.waits;
        (rests && since.into_iter().flatten().all(|since| since < at)).then_some(at)
    }

    /// [`Self::finished_at`], if it is over because the last turn that
    /// answered reported so, whatever merged.
    pub(in crate::app::daemon_host) fn reported_done_at(&self, links: Standing) -> Option<u64> {
        if self.facts.silent_at.is_some() {
            return None;
        }
        self.finished_at(Standing {
            all_merged_at: None,
            ..links
        })
    }
}

impl JobRegistry {
    /// Records that the turn of job `id` that answers now `left` its session's
    /// work so. Returns that time, which [`Self::branches_read`] is to be
    /// told, unless it asked for something. [`Self::end_turn`], which follows
    /// at once, saves it.
    pub(in crate::app::daemon_host) fn work_left(&self, id: &JobId, left: Left) -> Option<u64> {
        let now = unix_now_ms();
        let mut jobs = self.lock();
        let record = jobs.get_mut(id)?;
        let work = &mut record.work;
        match left {
            Left::Done => {
                (work.reported_at, work.asked_at) = (Some(now), None);
                work.silent_at = None;
            }
            Left::AsItWas => work.silent_at = work.reported_at.and(Some(now)),
            Left::Asked => {
                (work.reported_at, work.asked_at) = (None, Some(now));
                work.silent_at = None;
            }
        }
        work.unread_at = (left != Left::Asked).then_some(now);
        work.unread_at
    }

    /// The session job `id` runs the turns of, and whether its work may be
    /// over, its linked pull requests standing as `standings` says. Looks at
    /// that job alone: what the session started could only keep its work open.
    pub(in crate::app::daemon_host) fn may_be_over(
        &self,
        id: &JobId,
        standings: &HashMap<SessionId, Standing>,
    ) -> Option<(SessionId, bool)> {
        let jobs = self.lock();
        let record = jobs.get(id)?;
        let JobSubject::Session { session } = &record.subject else {
            return None;
        };
        let links = standings.get(session).copied().unwrap_or_default();
        let work = Work::of(
            record, /*started_runs*/ false, /*cut_off_at*/ None,
        );
        Some((session.clone(), work.finished_at(links).is_some()))
    }

    /// Whether the forge has yet to answer for the branches of job `id`'s
    /// session since its turn ended at `ended`, the last that did.
    pub(in crate::app::daemon_host) fn branches_unread(&self, id: &JobId, ended: u64) -> bool {
        let jobs = self.lock();
        jobs.get(id)
            .is_some_and(|record| record.work.unread_at == Some(ended))
    }

    /// Whether the forge answered for the branches of job `id`'s session since
    /// its last turn.
    #[cfg(test)]
    pub(in crate::app::daemon_host) fn all_branches_read(&self, id: &JobId) -> bool {
        self.lock()[id].work.unread_at.is_none()
    }

    /// Records that the forge answered for the branches of job `id`'s
    /// session since its turn ended at `ended`.
    pub(in crate::app::daemon_host) fn branches_read(&self, id: &JobId, ended: u64) {
        if let Some(record) = self.lock().get_mut(id) {
            record.work.unread_at.take_if(|at| *at == ended);
        }
        self.work_moved(id);
    }

    /// What says whether the session of job `id` is finished may have
    /// changed.
    pub(in crate::app::daemon_host) fn work_moved(&self, id: &JobId) {
        // No one listens once the daemon stops.
        let _ = self.work.send(id.clone());
    }

    /// The jobs whose sessions' work may have changed. `Some` only the first
    /// time.
    pub(in crate::app::daemon_host) fn take_work_moves(
        &self,
    ) -> Option<mpsc::UnboundedReceiver<JobId>> {
        let moves = self.work_moves.lock();
        moves.unwrap_or_else(PoisonError::into_inner).take()
    }
}

#[cfg(test)]
#[path = "registry_finished_tests.rs"]
mod tests;
