//! The steers of a run, from the daemon recording each to its user message.

use std::collections::HashMap;

use rho_protocol::{MessageId, SessionEvent as WireEvent};
use rho_sdk::SteeringId;

use super::{MessageStream, Noted};
use crate::app::session_events::{steer_to_wire, FeedEvent};

/// Shows each steer as a user message once the run applied it and the daemon
/// recorded it: the run's receipt and its events reach the daemon apart.
#[derive(Default)]
pub(super) struct Steers {
    /// Recorded and not applied, by the id the run accepted each under.
    recorded: HashMap<SteeringId, Noted>,
    /// Applied before the daemon recorded them, with the message id each
    /// applied under.
    applied_unseen: HashMap<SteeringId, MessageId>,
    /// User messages of steers recorded after they applied, which go out
    /// before the next event, so they keep the mapper's order.
    late: Vec<FeedEvent>,
    /// User messages of the steers that applied, until no call the run waits
    /// for is open. A run's end applies steers before such calls close, and
    /// the conversation has them after the calls.
    held: Vec<FeedEvent>,
}

impl Steers {
    pub(super) fn record(&mut self, id: SteeringId, noted: Noted) {
        if let Some(message) = self.applied_unseen.remove(&id) {
            self.late.push(user_message(&id, message, noted));
        } else {
            self.recorded.insert(id, noted);
        }
    }

    pub(super) fn withdraw(&mut self, id: &SteeringId) {
        self.recorded.remove(id);
    }

    /// Holds the user messages of the steers `ids` names, in order. One the
    /// daemon has not recorded yet waits for [`Self::record`].
    pub(super) fn apply(&mut self, ids: &[SteeringId], messages: &mut MessageStream) {
        for id in ids {
            // Numbered as they apply, as the turn's saves number them.
            let message = messages.steer();
            match self.recorded.remove(id) {
                Some(noted) => self.held.push(user_message(id, message, noted)),
                None => {
                    self.applied_unseen.insert(id.clone(), message);
                }
            }
        }
    }

    pub(super) fn take_late(&mut self) -> Vec<FeedEvent> {
        std::mem::take(&mut self.late)
    }

    pub(super) fn take_held(&mut self) -> Vec<FeedEvent> {
        std::mem::take(&mut self.held)
    }

    /// Forgets the steers the run dropped, and those the daemon never
    /// recorded, so they do not pile up.
    pub(super) fn run_ended(&mut self) {
        self.recorded.clear();
        self.applied_unseen.clear();
    }
}

/// Applied steer `id`, `noted`, as user message `message`, with who wrote it
/// beside it.
fn user_message(id: &SteeringId, message: MessageId, noted: Noted) -> FeedEvent {
    let Noted { content, origin } = noted;
    FeedEvent {
        origin,
        ..FeedEvent::from(WireEvent::UserMessage {
            message,
            content,
            steer: Some(steer_to_wire(id)),
        })
    }
}
