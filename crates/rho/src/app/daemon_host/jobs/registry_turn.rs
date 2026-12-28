//! The turn a job's record keeps: its start, that its message waits or that
//! it began, the steers it took, and whether the daemon's stop cut it off.

use std::sync::atomic::Ordering;

use rho_protocol::{MessageId, TurnId};

use super::{persist, prompted, JobRegistry, Moved, StartTurnError, UnknownJob, Word};
use crate::{
    app::daemon_host::{
        jobs::{Admission, JobEvent, JobId, SentSteer, TurnEnd, TurnRecord},
        sessions::KeyDigest,
    },
    caller_context::CallerContext,
};

impl JobRegistry {
    /// Starts a new turn, `turn`, on session job `id`, asking for `grant`,
    /// unless a turn is already under way. The job's record keeps the grant
    /// from then on, held to the job's own depth and limit (#1796, see
    /// [`JobRecord::held`]). Returns the state the
    /// turn starts in, `queued` for a session another job started, whose
    /// turns wait for capacity in the daemon-wide budget (#1714), `running`
    /// otherwise, and the grant the turn got. Checked and
    /// applied under one lock, so of two prompts that race only one starts
    /// a turn.
    pub(in crate::app::daemon_host) fn start_turn(
        &self,
        id: &JobId,
        turn: TurnRecord,
        grant: CallerContext,
    ) -> Result<(Moved, CallerContext), StartTurnError> {
        let mut jobs = self.lock();
        if self.closed.load(Ordering::Relaxed) {
            return Err(StartTurnError::Closed);
        }
        let event = match jobs.get(id).map(|record| record.admission) {
            Some(Admission::SharedBudget) => JobEvent::TurnQueued,
            Some(Admission::Immediate) | None => JobEvent::TurnStarted,
        };
        let record = jobs.get_mut(id).ok_or(UnknownJob)?;
        let was_in_progress = record.state.in_progress();
        // A turn starts from every state but those of a turn under way.
        self.transition(record, event)
            .map_err(|_| StartTurnError::Busy)?;
        // The outcome kept was the last turn's.
        record.outcome = None;
        let queued_steers = record.turn.take().map(|last| last.queued_steers);
        record.turn = Some(TurnRecord {
            queued_steers: queued_steers.unwrap_or_default(),
            ..turn
        });
        prompted::turn_started(record);
        // A session that owes its starter word is at work on it again: a
        // stop it was about to be told of no longer holds (see
        // `stop_unreported`, which this lock orders against).
        if let Some(owed) = &mut record.word {
            owed.word = Word::Working;
        }
        record.grant = record.held(grant);
        let grant = record.grant.clone();
        Ok((self.wrote(record, was_in_progress), grant))
    }

    /// Notes that the message of job `id`'s turn `turn` waits in the queue
    /// from now on, as [`Self::turn_began`] then records. Not written: until
    /// the turn began the message is in the queue's own file.
    pub(in crate::app::daemon_host) fn turn_waits(&self, id: &JobId, turn: &TurnId) {
        let mut jobs = self.lock();
        let current = jobs.get_mut(id).and_then(|record| record.turn.as_mut());
        if let Some(current) = current.filter(|current| current.id == *turn) {
            current.waited_as.push(turn.clone());
        }
    }

    /// Records that job `id`'s turn `turn` began, inserting `message` if
    /// it is known, so a later daemon still answers a prompt sent again
    /// with the turn's key instead of running it. Does nothing once it is
    /// recorded, or once another turn started.
    pub(in crate::app::daemon_host) fn turn_began(
        &self,
        id: &JobId,
        turn: &TurnId,
        message: Option<MessageId>,
    ) {
        let mut jobs = self.lock();
        if let Some(record) = jobs.get_mut(id) {
            let current = record.turn.as_mut();
            if let Some(turn) = current.filter(|current| current.id == *turn && !current.began) {
                turn.began = true;
                turn.message = message;
                if turn.written {
                    record.work.person_wrote();
                }
                record.queue_ran.append(&mut turn.waited_as);
                persist(&self.store, record);
            }
        }
        drop(jobs);
        self.wait_saved(id);
    }

    /// The messages in job `id`'s session's queue that a turn under way is to
    /// read are now those keyed `keys`.
    pub(in crate::app::daemon_host) fn note_queued_steers(&self, id: &JobId, keys: Vec<KeyDigest>) {
        let mut jobs = self.lock();
        if let Some(record) = jobs.get_mut(id) {
            if let Some(turn) = &mut record.turn {
                turn.queued_steers = keys;
                persist(&self.store, record);
            }
        }
    }

    /// Records that the turn under way of job `id` read the queue's message
    /// keyed `key`, which `names` named, and waits until that is on disk, as
    /// [`Self::turn_began`] does for one whose own turn began.
    pub(in crate::app::daemon_host) fn turn_read_queued(
        &self,
        id: &JobId,
        key: KeyDigest,
        mut names: Vec<TurnId>,
    ) {
        let mut jobs = self.lock();
        if let Some(record) = jobs.get_mut(id) {
            record.queue_ran.append(&mut names);
            if let Some(turn) = &mut record.turn {
                turn.read_queued.push(key);
            }
            persist(&self.store, record);
        }
        drop(jobs);
        self.wait_saved(id);
    }

    /// Job `id`'s last turn, if the daemon stopped, or died, during it and
    /// none started since.
    pub(in crate::app::daemon_host) fn interrupted_turn(&self, id: &JobId) -> Option<TurnId> {
        let jobs = self.lock();
        let record = jobs.get(id)?;
        match record.state.ended()? {
            TurnEnd::Interrupted => Some(record.turn.as_ref()?.id.clone()),
            TurnEnd::Completed
            | TurnEnd::Cancelled
            | TurnEnd::TimedOut { .. }
            | TurnEnd::Failed(_) => None,
        }
    }

    /// Records that job `id`'s turn under way took `steer` under its
    /// idempotency key, and writes the record before the steer is answered,
    /// so a later load knows the key. Does nothing for a job with no turn.
    pub(in crate::app::daemon_host) fn note_steer(&self, id: &JobId, steer: SentSteer) {
        let mut jobs = self.lock();
        let Some(record) = jobs.get_mut(id) else {
            return;
        };
        if let Some(turn) = record.turn.as_mut() {
            turn.steer_keys.push(steer);
            persist(&self.store, record);
            drop(jobs);
            self.wait_saved(id);
        }
    }
}
