//! The person's likely next message in a session's feed (see
//! `suggestion.rs`): the one being asked for, then the one its clients show.
//!
//! Every way it goes out of date cancels its token under the feed's lock,
//! the lock an answer is shown under. So an answer that comes after a turn
//! started, a compaction, a rewind or the setting going off finds its token
//! cancelled and is never shown, whenever it comes.

use std::collections::VecDeque;

use rho_protocol as wire;
use rho_sdk::CancellationToken;

use super::{message_text, Feed, FeedState};
use crate::app::bot::asked_by_bot;

/// How many of the person's messages a suggestion is asked for with, the
/// number the instruction was tried with (#2916).
const PERSON_MESSAGES: usize = 3;

/// What a feed keeps for suggestions.
#[derive(Default)]
pub(super) struct Suggested {
    current: Option<Suggestion>,
    /// The person's last prompts since the session was loaded, oldest
    /// first, for a session whose saved rows do not say who wrote a
    /// message: one another runtime than Rho's runs. Empty for any other.
    prompts: VecDeque<String>,
}

/// One suggestion, from its request on.
struct Suggestion {
    /// Cancelled as it is withdrawn, which ends its request.
    withdrawn: CancellationToken,
    /// What clients show; `None` while it is asked for.
    text: Option<String>,
}

impl Drop for Suggestion {
    fn drop(&mut self) {
        self.withdrawn.cancel();
    }
}

/// A suggestion the feed waits for.
pub(in crate::app::daemon_host::sessions) struct SuggestionAsk {
    /// Cancelled once the suggestion is out of date, or its session gone.
    pub(in crate::app::daemon_host::sessions) withdrawn: CancellationToken,
    /// The person's last messages, oldest first.
    pub(in crate::app::daemon_host::sessions) person: Vec<String>,
}

/// Whether `event` leaves a suggestion made before it out of date.
pub(super) fn outdated_by(event: &wire::SessionEvent) -> bool {
    match event {
        wire::SessionEvent::State { state, .. } => state.in_progress(),
        wire::SessionEvent::Compaction { status, .. } => {
            matches!(status, wire::CompactionStatus::Started { .. })
        }
        // What runs next is no longer the person's to write.
        wire::SessionEvent::Queue(queue) => !queue.messages.is_empty(),
        _ => false,
    }
}

impl Feed {
    /// Keeps `text`, a prompt the person sent, where the session's saved
    /// rows will not say who wrote it.
    pub(in crate::app::daemon_host::sessions) fn keep_person_prompt(&self, text: String) {
        let mut state = self.state();
        if state.run_by_rho() || text.trim().is_empty() {
            return;
        }
        let prompts = &mut state.suggestion.prompts;
        prompts.push_back(text);
        while prompts.len() > PERSON_MESSAGES {
            prompts.pop_front();
        }
    }

    /// Begins the suggestion that follows `turn`; `None` when the session
    /// moved on from that turn, asks the person something, has messages
    /// waiting, or closed.
    pub(in crate::app::daemon_host::sessions) fn ask_suggestion(
        &self,
        turn: &wire::TurnId,
    ) -> Option<SuggestionAsk> {
        let mut state = self.state();
        let rests = state.closed.is_none()
            && !state.job.in_progress()
            && state.turn.as_ref() == Some(turn)
            && state.queue.messages.is_empty()
            && state
                .inputs
                .values()
                .all(|request| asked_by_bot(&request.ask).is_some());
        if !rests {
            return None;
        }
        state.withdraw_suggestion();
        let withdrawn = CancellationToken::new();
        state.suggestion.current = Some(Suggestion {
            withdrawn: withdrawn.clone(),
            text: None,
        });
        Some(SuggestionAsk {
            withdrawn,
            person: state.person_messages(),
        })
    }

    /// Shows clients `text`, the suggestion asked for with `withdrawn`,
    /// unless it was withdrawn meanwhile.
    pub(in crate::app::daemon_host::sessions) fn show_suggestion(
        &self,
        withdrawn: &CancellationToken,
        text: String,
    ) {
        let mut state = self.state();
        if withdrawn.is_cancelled() {
            return;
        }
        // Not cancelled, so it is the current one.
        if let Some(current) = &mut state.suggestion.current {
            current.text = Some(text.clone());
            state.push(wire::SessionEvent::Suggestion { text: Some(text) });
        }
    }

    /// Withdraws the suggestion, if there is one: what it was made after
    /// changed in a way no event tells.
    pub(in crate::app::daemon_host::sessions) fn outdate_suggestion(&self) {
        self.state().withdraw_suggestion();
    }

    /// Withdraws the suggestion asked for with `withdrawn`, unless it
    /// already was.
    pub(in crate::app::daemon_host::sessions) fn withdraw_suggestion(
        &self,
        withdrawn: &CancellationToken,
    ) {
        let mut state = self.state();
        if !withdrawn.is_cancelled() {
            state.withdraw_suggestion();
        }
    }
}

impl FeedState {
    /// Withdraws the suggestion, if there is one, telling clients that show
    /// it.
    pub(super) fn withdraw_suggestion(&mut self) {
        let shown = self
            .suggestion
            .current
            .take()
            .is_some_and(|suggestion| suggestion.text.is_some());
        if shown {
            self.push(wire::SessionEvent::Suggestion { text: None });
        }
    }

    /// The conversation moved to another point of its tree: what was
    /// suggested, and said, may not be part of it.
    pub(super) fn suggestion_conversation_moved(&mut self) {
        self.withdraw_suggestion();
        self.suggestion.prompts.clear();
    }

    /// The event that shows the suggestion, while there is one to show.
    pub(super) fn shown_suggestion(&self) -> Option<wire::SessionEvent> {
        let text = self.suggestion.current.as_ref()?.text.clone()?;
        Some(wire::SessionEvent::Suggestion { text: Some(text) })
    }

    /// The last messages the person wrote, oldest first, never one another
    /// session, a trigger or Rho did.
    fn person_messages(&self) -> Vec<String> {
        if !self.run_by_rho() {
            return self.suggestion.prompts.iter().cloned().collect();
        }
        // A turn that could not save is in the buffer alone.
        let unsaved = self
            .buffer
            .iter()
            .rev()
            .map(|buffered| &buffered.event)
            .take_while(|event| event.seq > self.turn_start)
            .filter(|event| event.origin.is_none())
            .filter_map(|event| match &event.event {
                wire::SessionEvent::UserMessage { content, .. } => Some(message_text(content)),
                _ => None,
            })
            .filter(|text| !text.trim().is_empty());
        let mut newest: Vec<_> = unsaved
            .chain(self.transcript.person_messages())
            .take(PERSON_MESSAGES)
            .collect();
        newest.reverse();
        newest
    }
}

#[cfg(test)]
#[path = "feed_suggestion_tests.rs"]
mod tests;
