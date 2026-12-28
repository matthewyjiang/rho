//! Waiting for a session to settle, for what in the daemon follows none of
//! its events.

use rho_protocol::SessionActivity;

use super::Feed;

impl Feed {
    pub(in super::super) fn is_closed(&self) -> bool {
        self.state().closed.is_some()
    }

    /// Resolves once the session is settled, as its clients are told; `false`
    /// if the feed is closed first, as by its deletion or the daemon's stop.
    pub(in super::super) async fn until_settled(&self) -> bool {
        loop {
            // Before the look, so no change after it is missed.
            let told = self.settled.notified();
            {
                let state = self.state();
                if state.closed.is_some() {
                    return false;
                }
                let settled = state.activity == Some(SessionActivity::Settled);
                if settled && !state.job.in_progress() {
                    return true;
                }
            }
            told.await;
        }
    }
}
