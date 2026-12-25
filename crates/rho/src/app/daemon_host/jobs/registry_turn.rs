//! What happens to a session job's turn between its start and its end: its
//! message waits, it begins, and it takes steers.

use rho_protocol::{MessageId, TurnId};

use super::{persist, JobRegistry};
use crate::app::daemon_host::jobs::{JobId, SentSteer};

impl JobRegistry {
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
                record.queue_ran.append(&mut turn.waited_as);
                persist(&self.store, record);
            }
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
        }
    }
}
