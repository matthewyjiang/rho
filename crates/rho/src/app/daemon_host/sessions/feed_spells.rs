//! A feed's waiting spells: whether a change of the session's input
//! requests, or questions a session held coming back to the person, started
//! the session waiting on the person, decided under the feed's lock from the
//! requests it keeps open, before and after the change, so it never drifts
//! from them, and from whether the last spell's push told anyone. Push
//! schedules a notification for each spell (see `app::push::trigger`).

use rho_protocol as wire;

use super::{Feed, FeedState};
use crate::app::bot::asked_by_bot;

/// A waiting spell the feed started: the session's `number`th of its
/// [`Asks`], begun by `request`. Only the feed numbers spells, so only it makes one.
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
    /// has not gone. What the bot asks can wait for days, so its spells and a
    /// turn's are told apart: neither holds the other back or ends it. No
    /// change opens requests of both.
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
        let by = Asks::of(&spell.request);
        let spells = &mut state.spells[by as usize];
        if spells.started != spell.number {
            return None;
        }
        spells.last_push_missed = true;
        state.start_spell(by)
    }

    /// Whether the push of `spell` may go now, which it then does: the spell
    /// is still the one under way and its request still waits on the person.
    /// A spell that ended and another that began, even on the same request, as
    /// when a question reopened after a restart goes to its holder and comes
    /// back, fails it, so that one is pushed once.
    pub(in crate::app::daemon_host::sessions) fn begin_push(&self, spell: &Spell) -> bool {
        let mut state = self.state();
        let goes = state.spells[Asks::of(&spell.request) as usize].started == spell.number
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
    /// waiting spell it started: it may start one of those [`Asks`] the
    /// person was not waiting for before the change, or whose last push
    /// missed.
    fn publish_inputs(
        &mut self,
        events: impl IntoIterator<Item = wire::SessionEvent>,
    ) -> Option<Spell> {
        let mut may_start = vec![Asks::Turn, Asks::Bot];
        may_start.retain(|by| {
            self.spells[*by as usize].last_push_missed || self.waiting(*by).next().is_none()
        });
        for event in events {
            self.push(event);
        }
        // One that left the person, as to a session, is new if it comes back.
        let inputs = &self.inputs;
        self.pushed
            .retain(|id| inputs.get(id).is_some_and(wire::InputRequest::for_person));
        may_start.into_iter().find_map(|by| self.start_spell(by))
    }

    /// Starts a spell of `by`, if such a request waits on the person whose
    /// push has not gone, with the oldest.
    fn start_spell(&mut self, by: Asks) -> Option<Spell> {
        let request = self
            .waiting(by)
            .find(|request| !self.pushed.contains(&request.id))?
            .clone();
        let spells = &mut self.spells[by as usize];
        spells.started += 1;
        spells.last_push_missed = false;
        Some(Spell {
            number: spells.started,
            request,
        })
    }

    /// The requests `by` such that wait on the person, oldest first.
    fn waiting(&self, by: Asks) -> impl Iterator<Item = &wire::InputRequest> {
        let inputs = self.inputs.values();
        inputs.filter(move |request| request.for_person() && Asks::of(request) == by)
    }
}

/// Who asks: the machine's bot, or a turn or anything else of the session.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Asks {
    Bot,
    Turn,
}

impl Asks {
    fn of(request: &wire::InputRequest) -> Self {
        match asked_by_bot(&request.ask) {
            Some(_) => Self::Bot,
            None => Self::Turn,
        }
    }
}

/// The waiting spells of one of the [`Asks`].
#[derive(Clone, Copy, Default)]
pub(super) struct Spells {
    /// How many started, so a push can tell its spell is still the one under
    /// way.
    started: u64,
    /// Whether the push of the last one told no one, which ended it though
    /// requests may still wait.
    last_push_missed: bool,
}

#[cfg(test)]
#[path = "feed_spells_tests.rs"]
mod tests;
