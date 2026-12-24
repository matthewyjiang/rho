//! Letting go of a session the TUI follows no longer.

use rho_protocol::{methods::SessionDetach, SessionDetachParams};

use super::{DaemonSession, Target};

impl DaemonSession {
    /// Whether the daemon keeps a file for the session, or will once it has
    /// something to save: not for one deleted since.
    pub(in crate::tui) fn keeps_file(&self) -> bool {
        self.attachment()
            .is_some_and(|attachment| attachment.keeps_file)
    }

    /// Whether leaving now would drop a settings change the daemon does not
    /// have yet: it has only the first of those waiting for the turn, and
    /// none while it restarts.
    pub(in crate::tui) fn leaving_drops_a_change(&self) -> bool {
        let reached = matches!(
            &*self.target.borrow(),
            Target::Attached { link, .. } if link.is_alive()
        );
        self.requests
            .as_ref()
            .is_some_and(|requests| requests.unanswered_changes() > usize::from(reached))
    }

    /// Detaches the session, whose turn goes on. Closing the connection
    /// would do it too, but a side chat may still use it.
    pub(in crate::tui) async fn detach(self) {
        let Target::Attached { link, session } = self.target.borrow().clone() else {
            return;
        };
        let _ = link
            .request::<SessionDetach>(&SessionDetachParams { session })
            .await;
    }
}
