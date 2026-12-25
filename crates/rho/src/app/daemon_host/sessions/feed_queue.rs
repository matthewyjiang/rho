//! What waits in a session's queue, in its feed (see `queue`).

use rho_protocol as wire;

use super::Feed;

impl Feed {
    /// Runs `change`, which returns what waits in the session's queue after
    /// it, and tells attached clients that, unless they know it. Under the
    /// feed's lock, as [`Self::publish_change`].
    pub(in crate::app::daemon_host::sessions) fn update_queue<T>(
        &self,
        change: impl FnOnce() -> (T, wire::SessionQueue),
    ) -> T {
        let mut state = self.state();
        let (changed, queue) = change();
        if state.queue != queue {
            state.push(wire::SessionEvent::Queue(Box::new(queue)));
        }
        changed
    }
}
