//! Every change to a loaded session's queue, which tells its clients in the
//! order things happened: a message leaves the list before its turn shows
//! it, and comes back before that turn's end.

use std::{io, sync::Arc};

use rho_protocol::TurnId;

use super::{Message, Place, Queue};
use crate::app::daemon_host::{
    jobs::{JobRecord, JobRegistry, TurnEnd},
    sessions::LoadedSession,
};

impl LoadedSession {
    /// Changes the queue and tells the session's clients what waits now,
    /// and what that makes of its activity.
    pub(super) fn change_queue<T>(&self, change: impl FnOnce(&Queue) -> T) -> T {
        let ran_on = self.queue.runs_on();
        let changed = self.feed.update_queue(|| {
            let changed = change(&self.queue);
            (changed, self.queue.listed())
        });
        self.report_activity();
        // Results that wait were left for the turn of a message that no
        // more starts one.
        if let (true, false, Some(wake)) = (ran_on, self.queue.runs_on(), &self.idle_wake) {
            wake.look_again();
        }
        changed
    }

    /// Adds `message`, sent while the session is busy. Call under the turn
    /// lock.
    pub(in crate::app::daemon_host::sessions) fn queue_message(
        &self,
        message: &Arc<Message>,
    ) -> io::Result<()> {
        let place = match self.queue.lock().held && self.queue_releases(message) {
            true => Place::FirstReleasing,
            false => Place::Last,
        };
        self.save_file();
        self.change_queue(|queue| queue.add(message, place))
    }

    /// Saves `message`, which its turn is about to accept without beginning
    /// it, as while it waits for a slot. Returns whether it joined the queue
    /// now, rather than having waited there before.
    pub(in crate::app::daemon_host::sessions) fn queue_accepted(
        &self,
        message: &Arc<Message>,
    ) -> io::Result<bool> {
        if self.queue.holds(&message.turn) {
            return Ok(false);
        }
        self.save_file();
        self.change_queue(|queue| queue.add_starting(message))?;
        Ok(true)
    }

    /// The turn of `message` started, which sets a held queue going when
    /// its sender may. Call under the turn lock.
    pub(in crate::app::daemon_host::sessions) fn queue_turn_started(&self, message: &Message) {
        if self.queue.is_empty() {
            return;
        }
        let releases = self.queue.releases(&message.owner);
        self.change_queue(|queue| {
            queue.starts(&message.turn);
            if releases {
                queue.release();
            }
        });
    }

    /// Takes out turn `turn`'s message, if it waited here: the turn began, so
    /// it is in the conversation. Call once the job records that.
    pub(in crate::app::daemon_host::sessions) fn queue_turn_began(&self, turn: &TurnId) {
        if self.queue.holds(turn) {
            self.change_queue(|queue| queue.left(turn));
        }
    }

    /// Turn `turn` is about to end as `end`. Call before its end is told.
    pub(in crate::app::daemon_host::sessions) fn queue_turn_ends(
        &self,
        turn: &TurnId,
        end: &TurnEnd,
    ) {
        match end {
            // The daemon is ending: the file says what the next one makes
            // of it.
            TurnEnd::Completed | TurnEnd::Interrupted => {}
            TurnEnd::Cancelled | TurnEnd::TimedOut { .. } | TurnEnd::Failed(_) => {
                if !self.queue.is_empty() {
                    self.change_queue(|queue| queue.ended(turn));
                }
            }
        }
    }

    /// A client stopped the session: what waits is held, though the turn
    /// under way should complete before it hears the stop.
    pub(in crate::app::daemon_host::sessions) fn hold_queue(&self) {
        if !self.queue.is_empty() {
            self.change_queue(|queue| queue.hold(/*problem*/ None));
        }
    }

    /// Drops the messages the session's saved rows hold, and starts its
    /// feed with the rest. A last turn of `job` that saved its message but
    /// died before it was recorded as begun is recorded so in `jobs` now.
    /// Call before the session is added.
    pub(in crate::app::daemon_host::sessions) fn forget_begun_messages(
        &self,
        jobs: &JobRegistry,
        job: &JobRecord,
    ) {
        let turn = self.turn();
        let known = |key: &_| turn.keys.sent_before(key).is_some();
        if let Some(last) = job.turn.as_ref().filter(|last| !last.began) {
            if last.key_digest.as_ref().is_some_and(known) {
                jobs.turn_began(&job.id, &last.id, /*message*/ None);
            }
        }
        self.feed.update_queue(|| {
            self.queue.forget_begun(known);
            ((), self.queue.listed())
        });
    }

    /// A message can only outlive the daemon in a session that can be
    /// opened again.
    fn save_file(&self) {
        if let Err(error) = self.choice.ensure_file() {
            tracing::warn!(
                session = %self.id,
                error = format!("{error:#}"),
                "could not save the session a message waits in"
            );
        }
    }

    fn queue_releases(&self, message: &Message) -> bool {
        self.queue.releases(&message.owner)
    }
}
