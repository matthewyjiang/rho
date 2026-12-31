//! What waits in a session's queue, in its feed (see `queue`).

use rho_protocol as wire;

use super::Feed;

impl Feed {
    /// Tells attached clients what waits in the session's queue, which
    /// `listed` reads under the feed's lock, so the last change is told last,
    /// unless they know it.
    pub(in crate::app::daemon_host::sessions) fn update_queue(
        &self,
        listed: impl FnOnce() -> wire::SessionQueue,
    ) {
        let mut state = self.state();
        let queue = listed();
        if state.queue != queue {
            state.push(wire::SessionEvent::Queue(Box::new(queue)));
        }
    }
}
