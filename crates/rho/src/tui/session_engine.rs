//! What the followed session's runtime cannot do: the TUI leaves it out of
//! the command palette, and answers a command typed in full, or a key, with
//! the daemon's reason instead of a request it would refuse.

use std::sync::Arc;

use rho_protocol::SessionCapability;

use super::{App, CommandInvocation};

impl App {
    /// Says why the session's runtime cannot run `invocation`, and returns
    /// `true`; `false` when it can.
    pub(super) fn refuse_command(&mut self, invocation: &CommandInvocation) -> bool {
        let Some(notice) = self
            .command_context()
            .refusal(invocation.id)
            .map(|reason| format!("/{}: {reason}", invocation.name))
        else {
            return false;
        };
        self.say_unavailable(notice);
        true
    }

    /// Says why the session cannot do `capability`, which a key or click
    /// asked for, and returns `true`; `false` when it can.
    pub(super) fn refuse_capability(&mut self, capability: SessionCapability) -> bool {
        let engine = Arc::clone(&self.session_engine);
        let Some(reason) = engine.unavailable(capability) else {
            return false;
        };
        self.say_unavailable(reason.to_owned());
        true
    }

    /// A row, so it stays on screen; pressing the key again adds no other.
    /// It waits for a message being streamed to end, so the status says it
    /// meanwhile.
    fn say_unavailable(&mut self, notice: String) {
        self.insert_notice_once(&notice);
        if self.turn.is_busy() {
            self.set_status(notice);
        }
    }
}
