//! What a prompt leaves behind when the daemon stops between its answer and
//! its turn's start, as while it waits for capacity or a handoff.
//!
//! Refused means not saved, accepted means saved or run: its sender was told
//! yes and sends it no second time, so it joins the conversation unrun.

use rho_protocol::MessageOrigin;
use rho_sdk::UserInput;

use super::{DaemonView, TurnInput};
use crate::{app::session_runtime::SessionRuntime, session::tree::MessageKey};

/// A prompt as its user message is saved.
pub(super) struct AcceptedPrompt {
    person: UserInput,
    written_by: Option<MessageOrigin>,
    user_key: Option<MessageKey>,
}

impl AcceptedPrompt {
    /// The prompt of `input`; a turn the daemon starts has none.
    pub(super) fn of(input: &TurnInput) -> Option<Self> {
        match input {
            TurnInput::Prompt {
                input,
                written_by,
                user_key,
                ..
            } => Some(Self {
                person: input.person.clone(),
                written_by: written_by.clone(),
                user_key: user_key.clone(),
            }),
            TurnInput::Daemon(_) => None,
        }
    }

    /// Saves the prompt, whose turn `view` shows and the daemon's stop
    /// ended, if it was accepted and never begun. The turn then counts as
    /// begun, so a restart continues it as one interrupted later.
    pub(super) fn keep(self, view: &mut DaemonView, runtime: &mut SessionRuntime) {
        if !view.owes_prompt() {
            return;
        }
        match runtime.keep_prompt(&self.person, self.written_by, self.user_key) {
            Ok(inserted) => {
                let shown = view.session.live().shown_prompt(&self.person, &inserted);
                view.inserted([&shown]);
                view.began();
            }
            Err(error) => tracing::error!(
                job = %view.session.job,
                error = format!("{error:#}"),
                "could not save an accepted prompt as the daemon stopped"
            ),
        }
    }
}
