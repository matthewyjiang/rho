//! Letting go of a session the TUI follows no longer.

use crate::tui::daemon_failure::ask_on;
use rho_protocol::{methods::SessionDetach, DaemonFeature, SessionDetachParams};

use super::{DaemonSession, Target};

impl DaemonSession {
    /// Whether the daemon keeps a file for the session, or will once it has
    /// something to save: not for one deleted since.
    pub(in crate::tui) fn keeps_file(&self) -> bool {
        self.attachment()
            .is_some_and(|attachment| attachment.keeps_file)
    }

    /// Whether leaving now would drop a settings change the daemon does not
    /// have yet: it has none while it restarts, and one from before the
    /// message queue only the first of those waiting for the turn.
    pub(in crate::tui) fn leaving_drops_a_change(&self) -> bool {
        let reached = match &*self.target.borrow() {
            Target::Attached { link, .. } if link.is_alive() => {
                if link.names(DaemonFeature::PromptQueue) {
                    return false;
                }
                1
            }
            _ => 0,
        };
        self.requests
            .as_ref()
            .is_some_and(|requests| requests.unanswered_changes() > reached)
    }

    /// Detaches the session, whose turn goes on. Closing the connection
    /// would do it too, but a side chat may still use it.
    pub(in crate::tui) async fn detach(self) {
        let Target::Attached { link, session } = self.target.borrow().clone() else {
            return;
        };
        let _ = ask_on::<SessionDetach>(&link, &SessionDetachParams { session }).await;
    }
}
