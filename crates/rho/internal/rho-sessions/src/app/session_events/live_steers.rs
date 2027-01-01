//! The steers of a run, from the daemon recording each to its user message.

use std::collections::HashMap;

use rho_protocol::{MessageId, MessageOrigin, SessionEvent as WireEvent};
use rho_sdk::{SteeringId, UserInput};

use super::{LiveEvents, MessageStream, Noted};
use crate::{
    app::session_events::{steer_to_wire, user_message_id, FeedEvent},
    session::tree::MessageKey,
};

/// Shows each steer as a user message once the run applied it and the daemon
/// recorded it: the run's receipt and its events reach the daemon apart.
#[derive(Default)]
pub(super) struct Steers {
    /// Recorded and not applied, by the id the run accepted each under.
    recorded: HashMap<SteeringId, Noted>,
    /// Applied before the daemon recorded them, with the message id each
    /// applied under.
    applied_unseen: HashMap<SteeringId, MessageId>,
    /// User messages of steers that applied and were recorded, for the
    /// mapper to send.
    applied: Vec<FeedEvent>,
}

impl Steers {
    pub(super) fn record(&mut self, id: SteeringId, noted: Noted) {
        if let Some(message) = self.applied_unseen.remove(&id) {
            self.applied.push(user_message(&id, message, noted));
        } else {
            self.recorded.insert(id, noted);
        }
    }

    pub(super) fn withdraw(&mut self, id: &SteeringId) {
        self.recorded.remove(id);
    }

    /// Applies the steers `ids` names, in order. One the daemon has not
    /// recorded yet waits for [`Self::record`].
    pub(super) fn apply(&mut self, ids: &[SteeringId], messages: &mut MessageStream) {
        for id in ids {
            // Numbered as they apply, as the turn's saves number them.
            let message = messages.steer();
            match self.recorded.remove(id) {
                Some(noted) => self.applied.push(user_message(id, message, noted)),
                None => {
                    self.applied_unseen.insert(id.clone(), message);
                }
            }
        }
    }

    pub(super) fn all_shown(&self) -> bool {
        self.applied_unseen.is_empty() && self.applied.is_empty()
    }

    pub(super) fn take_applied(&mut self) -> Vec<FeedEvent> {
        std::mem::take(&mut self.applied)
    }

    /// Forgets the steers the run dropped, and those the daemon never
    /// recorded, so they do not pile up.
    pub(super) fn run_ended(&mut self) {
        self.recorded.clear();
        self.applied_unseen.clear();
    }
}

impl LiveEvents {
    /// [`Self::steered`] for a message whose row is saved under
    /// `key`.
    pub fn kept_steered(
        &mut self,
        id: SteeringId,
        input: &UserInput,
        origin: Option<MessageOrigin>,
        about: Option<Box<rho_protocol::PromptAbout>>,
        key: MessageKey,
    ) {
        let noted = Noted {
            key: Some(key),
            about,
            ..Noted::of(input, origin)
        };
        self.steers.record(id, noted);
    }
}

/// Applied steer `id`, `noted`, as user message `message`, with who wrote it
/// beside it.
fn user_message(id: &SteeringId, message: MessageId, noted: Noted) -> FeedEvent {
    let Noted {
        content,
        origin,
        about,
        key,
    } = noted;
    let message = key.map_or(message, |key| user_message_id(&key));
    FeedEvent {
        origin,
        about,
        ..FeedEvent::from(WireEvent::UserMessage {
            message,
            content,
            steer: Some(steer_to_wire(id)),
        })
    }
}
