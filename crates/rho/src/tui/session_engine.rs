//! What the followed session's runtime cannot do: the TUI leaves it out of
//! the command palette, and answers a command typed in full, or a key, with
//! the daemon's reason instead of a request it would refuse. A setting
//! command with arguments it does not take is refused the same way.

use std::sync::Arc;

use rho_protocol::SessionCapability;

use super::{setting_command::SettingCommand, App, CommandInvocation};

impl App {
    /// Says why `invocation` cannot run, in the session's runtime or with
    /// its arguments, and returns `true`; `false` when it can.
    pub(super) fn refuse_command(&mut self, invocation: &CommandInvocation) -> bool {
        let Some(notice) = self
            .command_context()
            .refusal(invocation.id)
            .map(|reason| format!("/{}: {reason}", invocation.name))
            .or_else(|| SettingCommand::parse(invocation)?.err())
        else {
            return false;
        };
        self.say_refused(notice);
        true
    }

    /// Says why the session cannot do `capability`, which a key or click
    /// asked for, and returns `true`; `false` when it can.
    pub(super) fn refuse_capability(&mut self, capability: SessionCapability) -> bool {
        let engine = Arc::clone(&self.session_engine);
        let Some(reason) = engine.unavailable(capability) else {
            return false;
        };
        self.say_refused(reason.to_owned());
        true
    }

    /// Says why something was not done. A row, so it stays on screen;
    /// asking again adds no other. It waits for a message being streamed to
    /// end, so the status says it meanwhile.
    pub(super) fn say_refused(&mut self, notice: String) {
        self.insert_notice_once(&notice);
        if self.turn.is_busy() {
            self.set_status(notice);
        }
    }
}
