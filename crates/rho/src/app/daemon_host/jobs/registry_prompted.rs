//! Who is behind a session's turn ([`PromptedBy`]), kept on the job of its
//! turns so it outlives the daemon and a client reads it from the job list
//! without opening the session.
//!
//! A turn starts as whoever started it: the person, another agent, or Rho.
//! A person who steers it or answers a request of it makes it theirs, and
//! nothing takes it from them again. One who does so between turns, as when
//! they answer a question asked without waiting, makes the next turn theirs.
//!
//! A person's turn may end with work it started still running, whose
//! result a later turn gives, one Rho or another agent starts. The job
//! keeps that the person waits ([`JobRecord::person_waits`]) until a turn
//! ends with none of the session's own work left, and that turn is theirs
//! too. So they are told once their answer is in, not at each turn between,
//! and never for a report alone of a session this one started, which is no
//! work of its own (see `sessions/awaited.rs`).

use rho_protocol::PromptedBy;
use serde::{Deserialize, Serialize};

use super::{persist, JobRegistry};
use crate::app::daemon_host::jobs::{JobId, JobRecord, JobState, TurnEnd};

/// What is left of a session's own background work as a turn of it ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app::daemon_host) enum WorkLeft {
    /// Some still runs, whose result a later turn takes.
    Running,
    /// None runs, but a result waits that the turn did not take, as one
    /// that failed first leaves it.
    Untaken,
    Nothing,
}

/// What a person waits for from the turns to come of a session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::app::daemon_host) enum PersonWaits {
    #[default]
    No,
    /// The next turn, which takes what they did between turns.
    NextTurn,
    /// The turn that leaves none of the session's own work running.
    Result,
}

impl PersonWaits {
    pub(in crate::app::daemon_host::jobs) fn is_no(&self) -> bool {
        *self == Self::No
    }
}

/// `record`'s new turn started. A person who prompted it waits on it, and
/// one who acted since the last turn is behind it, whoever started it. One
/// whose message waited in the queue was there as they sent it, not now (see
/// [`JobRegistry::person_queued`]).
pub(super) fn turn_started(record: &mut JobRecord) {
    let Some(turn) = &mut record.turn else {
        return;
    };
    if record.person_waits == PersonWaits::NextTurn {
        turn.prompted_by = Some(PromptedBy::Person);
    }
    if turn.prompted_by == Some(PromptedBy::Person) {
        if turn.waited_as.is_empty() {
            record.waiting.person_came();
        }
        record.person_waits = PersonWaits::Result;
    }
}

/// `record`'s turn ended with `left` of the session's own work. With none
/// running, no later turn is sure to come: the person who waits hears of
/// this one, and waits on only if a result is still untaken. One a daemon's
/// stop cut short, which a restart may continue, settles nothing.
pub(super) fn turn_ended(record: &mut JobRecord, left: WorkLeft) {
    let interrupted = record.state == JobState::Ended(TurnEnd::Interrupted);
    if interrupted || record.person_waits != PersonWaits::Result {
        return;
    }
    record.person_waits = match left {
        WorkLeft::Running => return,
        WorkLeft::Untaken => PersonWaits::Result,
        WorkLeft::Nothing => PersonWaits::No,
    };
    if let Some(turn) = &mut record.turn {
        turn.prompted_by = Some(PromptedBy::Person);
    }
}

impl JobRegistry {
    /// Who is behind job `id`'s turn under way, or its last one, if its
    /// record says.
    pub(in crate::app::daemon_host) fn prompted_by(&self, id: &JobId) -> Option<PromptedBy> {
        prompted_by(self.lock().get(id)?)
    }

    /// A person steered job `id`'s session, answered a request of it or
    /// acted on a surface it shows: the turn under way is theirs. With
    /// none, they wait for `idle`: the next turn when that one takes what
    /// they did, else the result of the work that took it. Call it under
    /// the lock that hands over what they did, so both reach the same turn.
    pub(in crate::app::daemon_host) fn person_joined(&self, id: &JobId, idle: PersonWaits) {
        let mut jobs = self.lock();
        let Some(record) = jobs.get_mut(id) else {
            return;
        };
        let before = (record.person_waits, prompted_by(record));
        let came_back = record.waiting.person_came();
        match &mut record.turn {
            Some(turn) if record.state.in_progress() => {
                turn.prompted_by = Some(PromptedBy::Person);
                record.person_waits = PersonWaits::Result;
            }
            // Who waits for the next turn waits for its result after it.
            Some(_) | None if record.person_waits == PersonWaits::NextTurn => {}
            Some(_) | None => record.person_waits = idle,
        }
        if (record.person_waits, prompted_by(record)) == before && !came_back {
            return;
        }
        persist(&self.store, record);
        self.changed.notify_waiters();
    }
}

fn prompted_by(record: &JobRecord) -> Option<PromptedBy> {
    record.turn.as_ref()?.prompted_by
}

#[cfg(test)]
#[path = "registry_prompted_tests.rs"]
mod tests;
