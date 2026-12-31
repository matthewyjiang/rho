//! Counting the sessions being opened, which an upgrade waits for: until a
//! session is loaded no job names it, and a restart begun meanwhile fails
//! the open, answering nobody until it ended.

use std::sync::atomic::{AtomicUsize, Ordering};

use super::Sessions;

/// How many sessions are being opened: new, forked or reopened.
#[derive(Default)]
pub(super) struct OpenCount(AtomicUsize);

/// A session being opened. Hold it from before the session can be missing
/// from the loaded ones until it is loaded, or its open failed.
#[must_use]
pub(super) struct CountedOpen<'a>(&'a OpenCount);

impl OpenCount {
    fn begin(&self) -> CountedOpen<'_> {
        self.0.fetch_add(1, Ordering::SeqCst);
        CountedOpen(self)
    }
}

impl Drop for CountedOpen<'_> {
    fn drop(&mut self) {
        self.0 .0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Sessions {
    /// Counts a session as being opened, until the guard drops.
    pub(super) fn begin_open(&self) -> CountedOpen<'_> {
        self.open_count.begin()
    }

    /// How many sessions are being opened, however long each takes: a
    /// restart would wait for a hung one too, and serve nobody meanwhile.
    /// One begun once the daemon was claimed idle fails, as a login does.
    pub(in crate::app::daemon_host) fn being_opened(&self) -> usize {
        self.open_count.0.load(Ordering::SeqCst)
    }
}
