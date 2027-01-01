//! The messages of a session's queue that the turn under way is to read
//! ([`rho_protocol::SessionPromptQuery::steer`]).
//!
//! Each stays in the queue's file, and is offered to the turn as a steer is.
//! It leaves the list as the turn shows it, and the file once the session's
//! own file has it under a key that names it: whichever moment the daemon
//! ends at, the next one finds it in one of the two, and in both only until
//! the session loads ([`super::Queue::forget_begun`]). A session with no such
//! file, as an ephemeral one or one an agent of another runtime runs, has
//! read it once the turn shows it.
//!
//! A turn that ends without reading one leaves it as any message that waits.

use std::sync::Arc;

use rho_protocol::{ErrorCode, MessageId, RpcError, SessionEvent, SteerId, TurnId, UnsteerOutcome};

use super::{Message, Queue, State};
use crate::app::daemon_host::sessions::{
    peer_hops::Tally,
    prompt_keys::{row_key, KeyDigest, SentBefore},
    LoadedSession,
};
use rho_other_agents::agent_runtime::AgentRuntime;
use rho_sessions::session::SessionPersistence;

/// How far a message got into the turn under way.
#[derive(Clone)]
pub(super) enum Joining {
    /// The turn has yet to say that it took it.
    Offered(Arc<Tally>),
    /// It is read at the turn's next model request, unless it is withdrawn.
    Staged(SteerId, Arc<Tally>),
    /// The model took it before the turn showed it.
    Taken(SteerId, Arc<Tally>),
    /// The turn showed it, and has yet to save it.
    Shown,
}

/// What of the turn under way ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app::daemon_host::sessions) enum ReadUpTo {
    /// Its run, whose last save is yet to come.
    ItsRun,
    /// All of it, its saves included.
    TheEnd,
}

impl State {
    /// Messages to offer the turn under way.
    fn offers(&self) -> impl Iterator<Item = &Arc<Message>> {
        self.waiting()
            .filter(|message| message.steers && !self.joins.contains_key(&message.turn))
            .filter(|_| self.hold.is_none())
    }

    /// A steer the model took can no longer move commands aside, even
    /// before its user message makes it into the feed.
    fn taken(&mut self, steer: &SteerId) -> Option<TurnId> {
        self.joins.iter_mut().find_map(|(turn, joining)| {
            match joining {
                Joining::Staged(id, tally) if id == steer => {
                    *joining = Joining::Taken(id.clone(), Arc::clone(tally));
                }
                Joining::Taken(id, _) if id == steer => {}
                Joining::Offered(_) | Joining::Staged(..) | Joining::Taken(..) | Joining::Shown => {
                    return None
                }
            }
            Some(turn.clone())
        })
    }
}

impl Queue {
    /// The keys of the messages a turn under way is to read.
    pub(super) fn steers(&self) -> Vec<KeyDigest> {
        let state = self.lock();
        let steers = state.messages.iter().filter(|message| message.steers);
        steers.map(|message| message.key.clone()).collect()
    }

    /// Message `turn` got as far as `joining`, if it waits here.
    fn joins(&self, turn: &TurnId, joining: Option<Joining>) {
        self.edit(|state| {
            if state.position(turn).is_none() {
                return;
            }
            match joining {
                Some(joining) => state.joins.insert(turn.clone(), joining),
                None => state.joins.remove(turn),
            };
        });
    }
}

impl LoadedSession {
    /// Offers the turn under way, in a task of its own, the messages that
    /// wait for it to read them. Call whenever it may take one.
    pub(in crate::app::daemon_host::sessions) fn join_turn(self: &Arc<Self>) {
        let due = {
            let state = self.queue.lock();
            // One offered as the run started may have come too early for it.
            let waiting = state.offers().next().is_some();
            waiting
                || state
                    .joins
                    .values()
                    .any(|it| matches!(it, Joining::Offered(_)))
        };
        if due {
            let session = Arc::clone(self);
            tokio::spawn(async move { session.join_one_by_one().await });
        }
    }

    pub(in crate::app::daemon_host::sessions) async fn join_one_by_one(self: &Arc<Self>) {
        let _joining = self.queue.joining.lock().await;
        let Some(turn) = self.turn().active.clone() else {
            return;
        };
        let mut skipped = 0;
        loop {
            let Some(message) = self.queue.lock().offers().nth(skipped).cloned() else {
                return;
            };
            if let Err(error) = self.offer(&message, &turn).await {
                tracing::debug!(target: "rho_coding_agent::app::daemon_host::sessions::queue::joins", session = %self.id, %error, "a queued message did not join the turn");
                self.queue.joins(&message.turn, None);
                // Only skip refusals of this message. A full run or an
                // adapter still starting takes no more until it is ready.
                match error.error_code() {
                    Some(ErrorCode::InvalidParams | ErrorCode::PeerConversationLimit) => {
                        skipped += 1
                    }
                    _ => return,
                }
            }
        }
    }

    async fn offer(self: &Arc<Self>, message: &Message, turn: &TurnId) -> Result<(), RpcError> {
        let Some(sessions) = self.queue.sessions.upgrade() else {
            return Err(RpcError::new(ErrorCode::NotSteerable, "session closed"));
        };
        let tally = {
            let _slot = self.turn();
            sessions.tally(message.sender(), message.prompter(), self)?
        };
        self.queue
            .joins(&message.turn, Some(Joining::Offered(Arc::new(tally))));
        self.stage_queued(message, turn).await
    }

    /// The turn under way took message `turn` as `steer`, unless it ended
    /// meanwhile. Tells clients that the model took it, if it did before
    /// this could name it.
    pub(in crate::app::daemon_host::sessions) fn queue_staged(
        &self,
        turn: &TurnId,
        steer: &SteerId,
    ) {
        let taken = self.queue.edit(|state| {
            let Some(Joining::Offered(tally)) = state.joins.get(turn) else {
                return false;
            };
            // They are offered one at a time.
            let taken = std::mem::take(&mut state.taken_early).contains(steer);
            let joined = if taken {
                Joining::Taken
            } else {
                Joining::Staged
            };
            state
                .joins
                .insert(turn.clone(), joined(steer.clone(), Arc::clone(tally)));
            taken
        });
        self.refresh_queue();
        if taken {
            let id = SteerId::new(turn.as_str());
            self.feed
                .publish(vec![SessionEvent::SteeringDelivered { id }]);
        }
    }

    /// Takes `message` back from the turn under way, if that has not read it.
    /// While a stop ends the turn, or between two runs of it, nothing answers:
    /// that end settles the message. Call with the queue's `joining` held.
    ///
    /// # Errors
    ///
    /// When the run refused to say.
    pub(super) async fn take_back(&self, message: &Message) -> Result<(), RpcError> {
        loop {
            let moved = self.queue.moved();
            let joining = self.queue.lock().joins.get(&message.turn).cloned();
            let Some(Joining::Staged(steer, _)) = joining else {
                return Ok(());
            };
            match self.withdraw_steer(&steer).await {
                Ok(UnsteerOutcome::Withdrawn | UnsteerOutcome::NotFound) => {
                    if let Some(turn) = &self.turn().active {
                        self.handle.kept_withdrawn(&row_key(&message.key, turn));
                    }
                    self.queue.joins(&message.turn, None);
                    return Ok(());
                }
                // It is shown, or the turn's end settles it.
                Ok(_) => return Ok(()),
                Err(error) if error.error_code() == Some(ErrorCode::NotSteerable) => moved.await,
                Err(error) => return Err(error),
            }
        }
    }

    /// Names each message of the queue that `events`, which the turn under
    /// way is about to show, tell of, by the turn the queue lists it as.
    /// Returns those they show, for [`Self::queued_shown`].
    pub(in crate::app::daemon_host::sessions) fn name_queued<'a>(
        &self,
        events: impl IntoIterator<Item = &'a mut SessionEvent>,
    ) -> Vec<(TurnId, MessageId)> {
        let mut shown = Vec::new();
        for event in events {
            let (id, steer) = match event {
                SessionEvent::UserMessage {
                    message,
                    steer: Some(steer),
                    ..
                } => (Some(message), steer),
                SessionEvent::SteeringDelivered { id } => (None, id),
                _ => continue,
            };
            // Held as an agent's turn is offered one, so it is staged by now.
            // Rho's own loop says that the model took one as soon as it did,
            // and shows it only once it is staged.
            let slot = self.turn();
            let read = self.queue.edit(|state| {
                let read = state.taken(steer);
                let offers = state
                    .joins
                    .values()
                    .any(|it| matches!(it, Joining::Offered(_)));
                if read.is_none() && id.is_none() && offers {
                    state.taken_early.push(steer.clone());
                }
                read
            });
            drop(slot);
            let Some(read) = read else {
                continue;
            };
            self.refresh_queue();
            *steer = SteerId::new(read.as_str());
            shown.extend(id.map(|id| (read, id.clone())));
        }
        shown
    }

    /// Turn `by` showed `shown`, which leave the list. Call once clients
    /// have the events, so that they always have each in one of the two.
    pub(in crate::app::daemon_host::sessions) fn queued_shown(
        &self,
        by: &TurnId,
        shown: Vec<(TurnId, MessageId)>,
    ) {
        for (read, id) in shown {
            if self.saves_what_it_read() {
                self.note_read(&read, by);
            } else {
                self.queued_was_read(&read, by, id);
            }
        }
    }

    /// A save and the live events can arrive in either order. The first
    /// makes the turn owe its sender, before it can ask a question or end.
    fn note_read(&self, read: &TurnId, by: &TurnId) -> Option<Arc<Message>> {
        let slot = self.turn();
        let (message, tally) = {
            let state = self.queue.lock();
            let message = state.messages[state.position(read)?].clone();
            match state.joins.get(read)? {
                Joining::Shown => return Some(message),
                Joining::Offered(tally) | Joining::Staged(_, tally) | Joining::Taken(_, tally) => {
                    (message, Arc::clone(tally))
                }
            }
        };
        tally.count(&self.jobs, self);
        self.change_queue(|queue| queue.joins(read, Some(Joining::Shown)));
        if let Some(sessions) = self.queue.sessions.upgrade() {
            sessions.message_spoke(self, &message);
            if let Some(sender) = message
                .prompter()
                .filter(|_| slot.active.as_ref() == Some(by))
            {
                self.peer_wake.links.heard_message_from(sender.clone());
                if message.owed {
                    sessions.owe_for_joined(self, by, sender, /*key*/ None);
                }
            }
        }
        Some(message)
    }

    /// Whether a row of the session's file says that a turn read a message.
    fn saves_what_it_read(&self) -> bool {
        match self.runtime {
            AgentRuntime::Rho => self.persistence == SessionPersistence::Saved,
            AgentRuntime::ClaudeCli
            | AgentRuntime::Antigravity
            | AgentRuntime::Devin
            | AgentRuntime::Kiro => false,
        }
    }

    /// The conversation has message `read`, which turn `by` read, as `id`: it
    /// leaves the queue once the job says so on disk. Takes the turn lock
    /// after that wait.
    pub(in crate::app::daemon_host::sessions) fn queued_was_read(
        &self,
        read: &TurnId,
        by: &TurnId,
        id: MessageId,
    ) {
        let Some(message) = self.note_read(read, by) else {
            return;
        };
        let names = self.queue.names_of(read);
        self.jobs
            .turn_read_queued(&self.job, message.key.clone(), names);
        let mut slot = self.turn();
        let sent = SentBefore::began(by.clone(), Some(id));
        slot.keys.turn_started(message.key.clone(), sent);
        self.change_queue(|queue| queue.left(read));
    }

    /// The turn under way reads nothing more, `up_to` where it ended: what it
    /// did not read waits again. Call under the turn lock, or while the turn
    /// is sure to go on.
    pub(in crate::app::daemon_host::sessions) fn turn_reads_no_more(&self, up_to: ReadUpTo) {
        let none_joined = self.queue.edit(|state| {
            state.taken_early.clear();
            state.joins.is_empty()
        });
        if none_joined {
            return;
        }
        self.change_queue(|queue| {
            queue.edit(|state| match up_to {
                // The run's save is yet to say that it has what was shown.
                ReadUpTo::ItsRun => state.joins.retain(|_, it| matches!(it, Joining::Shown)),
                ReadUpTo::TheEnd => state.joins.clear(),
            });
        });
    }
}

#[cfg(test)]
#[path = "joins_tests.rs"]
mod tests;
