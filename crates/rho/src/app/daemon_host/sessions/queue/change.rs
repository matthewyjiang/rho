//! Every change to a loaded session's queue, which tells its clients in the
//! order things happened: a message leaves the list before a turn of its own
//! shows it, or right after the turn under way does, and comes back before
//! that turn's end.

use std::{io, sync::Arc};

use rho_protocol::TurnId;
use rho_sdk::SessionId;

use super::{Message, Owner, Queue, ReadUpTo};
use crate::app::{
    daemon_host::{
        jobs::{JobRecord, JobRegistry, TurnEnd},
        sessions::{LoadedSession, TurnKind, TurnSlot},
    },
    mesh::addressed::Addressed,
};

impl Queue {
    /// A queued prompt returns before a turn owes its end to the sender.
    /// Bridge that gap before returning, or a reporting sender can settle
    /// and tell its starter it stopped. Call without the loaded map lock.
    pub(super) fn await_read(&self, id: &SessionId, message: &Message) {
        let Some(sender) = message.prompter().filter(|_| message.owed) else {
            return;
        };
        let Some(loaded) = self.sessions.upgrade().and_then(|s| s.loaded_at(sender)) else {
            return;
        };
        let Some(inbox) = loaded.peer_wake.inbox() else {
            return;
        };
        self.edit(|state| {
            // A stop or a removal may have won since the save.
            let Some(at) = state.position(&message.turn) else {
                return;
            };
            if !state.held || at < state.before_held {
                let pending = inbox.expect(Addressed::Here(id.clone()));
                state.unread.insert(message.turn.clone(), Arc::new(pending));
            }
        });
    }
}

impl LoadedSession {
    /// Changes the queue and tells the session's clients what waits now,
    /// and what that makes of its activity.
    pub(super) fn change_queue<T>(&self, change: impl FnOnce(&Queue) -> T) -> T {
        let ran_on = self.queue.runs_on();
        let steers = self.queue.steers();
        let changed = change(&self.queue);
        // After its file, as an earlier Rho reads only that.
        let steers_now = self.queue.steers();
        if steers_now != steers {
            self.jobs.note_queued_steers(&self.job, steers_now);
        }
        self.feed.update_queue(|| self.queue.listed());
        self.queue.moved.notify_waiters();
        self.jobs.work_moved(&self.job);
        self.report_activity();
        // Results that wait were left for the turn of a message that no
        // more starts one.
        if let (true, false, Some(wake)) = (ran_on, self.queue.runs_on(), &self.idle_wake) {
            wake.look_again();
        }
        changed
    }

    /// Tells the session's clients what waits, unless they know: it may have
    /// changed while the session loaded. Call once the session is added.
    pub(in crate::app::daemon_host::sessions) fn show_queue(&self) {
        self.change_queue(|_| ());
    }

    /// Adds `message`, sent while the session is busy. Call under the turn
    /// lock.
    pub(in crate::app::daemon_host::sessions) fn queue_message(
        &self,
        message: &Arc<Message>,
    ) -> io::Result<()> {
        self.save_file()?;
        self.change_queue(|queue| queue.add(message))?;
        self.queue.await_read(&self.id, message);
        self.queued_by(&message.owner);
        Ok(())
    }

    /// `owner` sent a message that waits: a person came back to the session.
    fn queued_by(&self, owner: &Owner) {
        if let (Owner::Person, Some(sessions)) = (owner, self.queue.sessions.upgrade()) {
            sessions.jobs.person_queued(&self.job);
        }
    }

    /// Message `turn`, which waits, was sent again by `owner`, who may not
    /// know that it was kept, as when the daemon was killed before it
    /// answered. In a held queue it counts as any message sent now: it runs
    /// first and sets the rest going, if `owner` may. Call under the turn
    /// lock.
    pub(super) fn queue_sent_again(&self, turn: &TurnId, owner: &Owner) {
        self.queued_by(owner);
        if self.queue.lock().held && self.queue.releases(owner) {
            self.change_queue(|queue| queue.release_first(turn));
        }
    }

    /// Saves `message`, which its turn is about to accept without beginning
    /// it, as while it waits for a slot. Returns whether it joined the queue
    /// now, rather than having waited there before.
    pub(in crate::app::daemon_host::sessions) fn queue_accepted(
        &self,
        message: &Arc<Message>,
    ) -> io::Result<bool> {
        if message.owner == Owner::Bot || self.queue.holds(&message.turn) {
            return Ok(false);
        }
        self.save_file()?;
        self.change_queue(|queue| queue.add_starting(message))?;
        if let Some(sessions) = self.queue.sessions.upgrade() {
            sessions.jobs.turn_waits(&self.job, &message.turn);
        }
        Ok(true)
    }

    /// Whether turn `turn`'s message is here, as until its turn began it.
    pub(in crate::app::daemon_host::sessions) fn queue_holds(&self, turn: &TurnId) -> bool {
        self.queue.holds(turn)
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
    /// it is in the conversation, which the job already records, or its
    /// sender is told it was not taken.
    pub(in crate::app::daemon_host::sessions) fn leave_queue(&self, turn: &TurnId) {
        if self.queue.holds(turn) {
            self.change_queue(|queue| queue.left(turn));
        }
    }

    /// Turn `turn` is about to end as `end`; `slot` is the turn lock. A
    /// message put back is one its key names as waiting, no more as a turn
    /// that began. Call before the end is told.
    pub(in crate::app::daemon_host::sessions) fn queue_turn_ends(
        &self,
        slot: &mut TurnSlot,
        turn: &TurnId,
        end: &TurnEnd,
    ) {
        self.turn_reads_no_more(ReadUpTo::TheEnd);
        match end {
            // The daemon is ending: the file says what the next one makes
            // of it.
            TurnEnd::Completed | TurnEnd::Interrupted => {}
            TurnEnd::Cancelled | TurnEnd::TimedOut { .. } | TurnEnd::Failed(_) => {
                if self.queue.is_empty() {
                    return;
                }
                // A stop held what waited then, and a person's message since
                // may have set it going again. A prompt ends a wake wait to
                // run after it.
                let made_way = slot.kind == TurnKind::WakeWait && *end == TurnEnd::Cancelled;
                let goes_on = slot.stopped || made_way;
                let put_back = self.change_queue(|queue| {
                    if !goes_on {
                        queue.hold(/*problem*/ None);
                    }
                    queue.put_back(turn)
                });
                if !goes_on || put_back.is_some() {
                    self.tell_held_messages();
                }
                if let Some(key) = put_back {
                    slot.keys.forget(&key);
                }
            }
        }
    }

    /// A client stopped the session: what waits is held, though the turn
    /// under way should complete before it hears the stop.
    pub(in crate::app::daemon_host::sessions) fn hold_queue(&self) {
        if !self.queue.is_empty() {
            self.change_queue(|queue| queue.hold(/*problem*/ None));
            self.tell_held_messages();
        }
    }

    fn tell_held_messages(&self) {
        if let Some(sessions) = self.queue.sessions.upgrade() {
            sessions.tell_held_messages(&self.id, &self.queue);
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
        self.queue.forget_begun(known);
        self.feed.update_queue(|| self.queue.listed());
    }

    /// A message can only outlive the daemon in a session that can be
    /// opened again, so its sender hears when that one could not be saved.
    fn save_file(&self) -> io::Result<()> {
        self.choice
            .ensure_file()
            .map_err(|error| io::Error::other(format!("{error:#}")))
    }
}
