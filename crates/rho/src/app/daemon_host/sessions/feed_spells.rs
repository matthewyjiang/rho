//! A feed's waiting spells: whether a change of the session's input
//! requests, or questions a session held coming back to the person, started
//! the session waiting on the person, decided under the feed's lock from the
//! requests it keeps open, before and after the change, so it never drifts
//! from them, and from whether the last spell's push told anyone. Push
//! schedules a notification for each spell (see `app::push::trigger`).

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
    /// person to one ([`wire::InputRequest::for_person`]), or the push of the
    /// last spell told no one ([`Self::push_missed`]) and one waits whose push
    /// has not gone. What the bot asks can wait for days, so it holds back no
    /// spell of a turn's request.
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

    /// The push of `spell` reached no device, or never went as its request
    /// waited no more, which ends the spell. Returns the one that starts at
    /// once if a request waits on the person whose push has not gone; else the
    /// next to open starts it.
    pub(in crate::app::daemon_host::sessions) fn push_missed(
        &self,
        spell: &Spell,
    ) -> Option<Spell> {
        let mut state = self.state();
        if state.spells != spell.number {
            return None;
        }
        state.last_push_missed = true;
        state.start_spell(/*bot_may*/ true)
    }

    /// Whether the push of `spell` may go now, which it then does: the spell
    /// is still the one under way and its request still waits on the person.
    /// A spell that ended and another that began, even on the same request, as
    /// when a question reopened after a restart goes to its holder and comes
    /// back, fails it, so that one is pushed once.
    pub(in crate::app::daemon_host::sessions) fn begin_push(&self, spell: &Spell) -> bool {
        let mut state = self.state();
        let goes = state.spells == spell.number
            && state
                .inputs
                .get(&spell.request.id)
                .is_some_and(wire::InputRequest::for_person);
        if goes {
            state.pushed.insert(spell.request.id);
        }
        goes
    }
}

impl FeedState {
    /// Pushes `events`, a change of the open requests, and returns the
    /// waiting spell it started: it may start one if the person was not
    /// waiting before the change, or the last spell's push missed. What the
    /// bot asks holds back only the bot's.
    fn publish_inputs(
        &mut self,
        events: impl IntoIterator<Item = wire::SessionEvent>,
    ) -> Option<Spell> {
        let bot_waited = self.waiting(Asks::Bot).next().is_some();
        let turn_waited = self.waiting(Asks::Turn).next().is_some();
        for event in events {
            self.push(event);
        }
        // One that left the person, as to a session, is new if it comes back.
        let inputs = &self.inputs;
        self.pushed
            .retain(|id| inputs.get(id).is_some_and(wire::InputRequest::for_person));
        if turn_waited && !self.last_push_missed {
            return None;
        }
        self.start_spell(/*bot_may*/ !bot_waited || self.last_push_missed)
    }

    /// Starts a spell, if a request waits on the person whose push has not
    /// gone: the oldest of a turn, else of the bot if `bot_may`.
    fn start_spell(&mut self, bot_may: bool) -> Option<Spell> {
        let next = |by| {
            self.waiting(by)
                .find(|request| !self.pushed.contains(&request.id))
        };
        let of_bot = || next(Asks::Bot).filter(|_| bot_may);
        let request = next(Asks::Turn).or_else(of_bot)?.clone();
        self.spells += 1;
        self.last_push_missed = false;
        Some(Spell {
            number: self.spells,
            request,
        })
    }

    /// The requests `by` such that wait on the person, oldest first.
    fn waiting(&self, by: Asks) -> impl Iterator<Item = &wire::InputRequest> {
        self.inputs.values().filter(move |request| {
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
