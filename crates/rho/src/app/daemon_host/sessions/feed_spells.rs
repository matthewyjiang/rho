//! A feed's waiting spells: whether a change of the session's input
//! requests, or questions a session held coming back to the person, started
//! the session waiting on the person, decided under the feed's lock from the
//! requests it keeps open, before and after the change, so it never drifts
//! from them. Push schedules a notification for
//! each spell (see `app::push::trigger`).

use rho_protocol as wire;

use super::{Feed, FeedState};

impl Feed {
    /// [`Self::publish`]es `events`, a change of the session's input
    /// requests, and returns the request that started a waiting spell, if
    /// the change started one: the session went from no open request
    /// waiting on the person to one ([`wire::InputRequest::for_person`]).
    pub(in crate::app::daemon_host::sessions) fn publish_inputs(
        &self,
        events: impl IntoIterator<Item = wire::SessionEvent>,
    ) -> Option<wire::InputRequest> {
        let mut state = self.state();
        let was_waiting = state.waiting_on_person();
        for event in events {
            state.push(event);
        }
        state.spell_started(was_waiting)
    }

    /// Moves each of the questions `ids` that is still open and held by
    /// `from`, a session, or the person, to `to`, either, telling attached
    /// clients (see `held_questions`). Returns the questions it moved, and
    /// the request that started a waiting spell if the move started one, as
    /// giving a question back to the person does: decided as
    /// [`Self::publish_inputs`] decides it.
    pub(in crate::app::daemon_host::sessions) fn move_held(
        &self,
        ids: &[wire::InputRequestId],
        from: Option<&wire::SessionId>,
        to: Option<&wire::SessionId>,
    ) -> (
        Vec<(wire::InputRequestId, wire::QuestionAsk)>,
        Option<wire::InputRequest>,
    ) {
        let mut state = self.state();
        let was_waiting = state.waiting_on_person();
        let moved: Vec<_> = ids
            .iter()
            .filter_map(|id| {
                let request = state.inputs.get(id)?;
                match &request.ask {
                    wire::Ask::Question(question) if request.held_by.as_ref() == from => {
                        Some((*id, question.clone()))
                    }
                    _ => None,
                }
            })
            .collect();
        for (id, _) in &moved {
            state.push(wire::SessionEvent::InputHolderChanged {
                id: *id,
                held_by: to.cloned(),
            });
        }
        let started = state.spell_started(was_waiting);
        (moved, started)
    }

    /// Whether open request `id` waits on the person now: the check a push
    /// makes as its grace period ends.
    pub(in crate::app::daemon_host::sessions) fn waits_on_person(
        &self,
        id: wire::InputRequestId,
    ) -> bool {
        self.state()
            .inputs
            .get(&id)
            .is_some_and(wire::InputRequest::for_person)
    }
}

impl FeedState {
    /// Whether any open request waits on the person.
    pub(super) fn waiting_on_person(&self) -> bool {
        self.inputs.values().any(wire::InputRequest::for_person)
    }

    /// The request that started a waiting spell, as the open requests now
    /// stand, when the session was not `was_waiting` on the person before:
    /// the oldest that waits on the person.
    pub(super) fn spell_started(&self, was_waiting: bool) -> Option<wire::InputRequest> {
        if was_waiting {
            return None;
        }
        self.inputs
            .values()
            .find(|request| request.for_person())
            .cloned()
    }
}

#[cfg(test)]
#[path = "feed_spells_tests.rs"]
mod tests;
