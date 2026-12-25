//! A feed's waiting spells: whether a change of the session's input
//! requests, or questions a session held coming back to the person, started
//! the session waiting on the person, decided under the feed's lock from the
//! requests it keeps open, before and after the change, so it never drifts
//! from them. Push schedules a notification for
//! each spell (see `app::push::trigger`).

use rho_protocol as wire;

use super::{Feed, FeedState};
use crate::app::bot::asked_by_bot;

/// A waiting spell the feed started: the session's `number`th, begun by
/// `request`. Only the feed numbers spells, so only it makes one.
#[derive(Debug, PartialEq)]
pub(in crate::app::daemon_host::sessions) struct Spell {
    number: u64,
    pub(in crate::app::daemon_host::sessions) request: wire::InputRequest,
}

impl Feed {
    /// [`Self::publish`]es `events`, a change of the session's input
    /// requests, and returns the waiting spell the change started, if it
    /// started one: the session went from no open request waiting on the
    /// person to one ([`wire::InputRequest::for_person`]). What the bot asks
    /// can wait for days, so it holds back no spell of a turn's request.
    pub(in crate::app::daemon_host::sessions) fn publish_inputs(
        &self,
        events: impl IntoIterator<Item = wire::SessionEvent>,
    ) -> Option<Spell> {
        self.state().publish_inputs(events)
    }

    /// Moves each of the questions `ids` that is still open and held by
    /// `from`, a session, or the person, to `to`, either, telling attached
    /// clients (see `held_questions`). Returns the questions it moved, and
    /// the waiting spell the move started, if it started one, as
    /// giving a question back to the person does: decided as
    /// [`Self::publish_inputs`] decides it.
    pub(in crate::app::daemon_host::sessions) fn move_held(
        &self,
        ids: &[wire::InputRequestId],
        from: Option<&wire::SessionId>,
        to: Option<&wire::SessionId>,
    ) -> (
        Vec<(wire::InputRequestId, wire::QuestionAsk)>,
        Option<Spell>,
    ) {
        let mut state = self.state();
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
        let started = state.publish_inputs(moved.iter().map(|(id, _)| {
            wire::SessionEvent::InputHolderChanged {
                id: *id,
                held_by: to.cloned(),
            }
        }));
        (moved, started)
    }

    /// Whether `spell` is still the one under way and its request still
    /// waits on the person: the check a push makes as its grace period
    /// ends. A spell that ended and another that began, even on the same
    /// request, as when a question reopened after a restart goes to its
    /// holder and comes back, fails it, so that one is pushed once.
    pub(in crate::app::daemon_host::sessions) fn spell_waits(&self, spell: &Spell) -> bool {
        let state = self.state();
        state.spells == spell.number
            && state
                .inputs
                .get(&spell.request.id)
                .is_some_and(wire::InputRequest::for_person)
    }
}

impl FeedState {
    /// Pushes `events`, a change of the open requests, and returns the
    /// waiting spell it started: the one place a spell is decided, from
    /// whether the person was waiting before the change and is after it.
    fn publish_inputs(
        &mut self,
        events: impl IntoIterator<Item = wire::SessionEvent>,
    ) -> Option<Spell> {
        let bot_waited = self.waits_on_person(Asks::Bot).is_some();
        let turn_waited = self.waits_on_person(Asks::Turn).is_some();
        for event in events {
            self.push(event);
        }
        if turn_waited {
            return None;
        }
        let of_turn = self.waits_on_person(Asks::Turn);
        let of_bot = || self.waits_on_person(Asks::Bot).filter(|_| !bot_waited);
        let request = of_turn.or_else(of_bot)?.clone();
        self.spells += 1;
        Some(Spell {
            number: self.spells,
            request,
        })
    }

    /// The oldest request `by` such that waits on the person.
    fn waits_on_person(&self, by: Asks) -> Option<&wire::InputRequest> {
        self.inputs.values().find(|request| {
            let of_bot = asked_by_bot(&request.ask).is_some();
            request.for_person() && of_bot == (by == Asks::Bot)
        })
    }
}

/// Who asks: the machine's bot, or a turn or anything else of the session.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Asks {
    Bot,
    Turn,
}

#[cfg(test)]
#[path = "feed_spells_tests.rs"]
mod tests;
