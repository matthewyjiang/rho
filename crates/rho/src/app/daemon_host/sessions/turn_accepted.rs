//! What a prompt leaves behind when a cancel, its time limit or the daemon's
//! stop ends its turn between its answer and its start, as while it waits for
//! capacity or a handoff.
//!
//! Refused means not saved, accepted means saved or run: its sender was told
//! yes and sends it no second time, so it joins the conversation unrun.

use rho_protocol::{MessageOrigin, PromptAuthor};
use rho_sdk::{CancellationToken, UserInput};

use super::{DaemonView, TurnInput};
use crate::{
    app::{
        session_commands,
        session_runtime::{SessionEvent, SessionRuntime},
    },
    session::tree::MessageKey,
};

/// A prompt as its user message is saved.
pub(super) struct AcceptedPrompt {
    person: UserInput,
    written_by: Option<MessageOrigin>,
    user_key: Option<MessageKey>,
}

impl AcceptedPrompt {
    /// The person's prompt of `input`, or another session's. A workflow start
    /// the client sends has no user message to save, nor has a turn the
    /// daemon starts.
    pub(super) fn of(input: &TurnInput) -> Option<Self> {
        match input {
            TurnInput::Prompt {
                input,
                author: PromptAuthor::Person,
                written_by,
                user_key,
                ..
            } => Some(Self {
                person: input.person.clone(),
                written_by: written_by.clone(),
                user_key: user_key.clone(),
            }),
            TurnInput::Prompt { .. } | TurnInput::Daemon(_) => None,
        }
    }

    /// Saves the prompt if its sender was told yes and `cancel`, which a time
    /// limit trips too, or `stopping` ended its turn before it was saved.
    pub(super) fn keep_if_owed(
        self,
        view: &mut DaemonView,
        runtime: &mut SessionRuntime,
        cancel: &CancellationToken,
        stopping: &CancellationToken,
    ) {
        // A turn that ended with neither, as for work no longer approved,
        // must leave nothing a later model reads.
        let ended_early = if cancel.is_cancelled() {
            // What people write in a channel is no command.
            matches!(self.written_by, Some(MessageOrigin::Discord { .. }))
                || session_commands::is_message(&self.person, view.session.commands())
        } else {
            stopping.is_cancelled()
        };
        if !ended_early || !view.owes_prompt() {
            return;
        }
        // The cancel may have ended the wait of work no longer approved. The
        // stop doesn't ask: that would record the work as begun, and the next
        // daemon must ask before it continues the turn.
        if cancel.is_cancelled() && !view.session.may_begin_work() {
            return;
        }
        self.keep(view, runtime);
    }

    /// Saves the prompt and shows it. The turn then counts as begun, so a
    /// restart continues one the daemon's stop ended as one interrupted
    /// later.
    fn keep(self, view: &mut DaemonView, runtime: &mut SessionRuntime) {
        let Self {
            person,
            written_by,
            user_key,
        } = self;
        match runtime.keep_prompt(&person, written_by.clone(), user_key) {
            Ok(inserted) => {
                let shown = {
                    let mut live = view.session.live();
                    live.prompt(&person, written_by);
                    live.map(&SessionEvent::MessageInserted(inserted))
                };
                view.inserted(shown.iter().map(|shown| &shown.event));
                view.session.feed.publish_conversation(shown);
                view.began();
            }
            Err(error) => tracing::error!(
                job = %view.session.job,
                error = format!("{error:#}"),
                "could not save an accepted prompt whose turn ended before it ran it"
            ),
        }
    }
}

#[cfg(test)]
#[path = "turn_accepted_tests.rs"]
mod tests;
