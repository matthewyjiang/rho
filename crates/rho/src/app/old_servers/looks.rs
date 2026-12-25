//! When the daemon asks the service managers again, and when it believes what
//! it found. Changes and reads nothing itself.

use std::{
    path::PathBuf,
    time::{Duration, SystemTime},
};

use tokio::time::Instant;

/// How often the daemon asks the service managers though no file changed, for
/// what no file tells: lingering, or that a service stopped.
//
// Asking runs about five short commands, each under 10 ms with systemd 249.
pub(super) const ASK_EVERY: Duration = Duration::from_secs(10 * 60);

/// When each file last changed that says something of an old server or of
/// where the daemon stands.
pub(super) type Files = Vec<(PathBuf, Option<SystemTime>)>;

/// The last look that asked, which found a `T`.
pub(super) struct Looks<T> {
    last: Option<Look<T>>,
}

struct Look<T> {
    files: Files,
    at: Instant,
    found: T,
    /// The look before it found the same. A server that restarts just now
    /// has no note for a moment.
    settled: bool,
}

impl<T> Default for Looks<T> {
    fn default() -> Self {
        Self { last: None }
    }
}

impl<T: PartialEq> Looks<T> {
    /// Whether a look at `now`, with the files as they are, has to ask.
    pub(super) fn must_ask(&self, files: &Files, now: Instant) -> bool {
        self.last
            .as_ref()
            .is_none_or(|last| !last.settled || last.files != *files || now - last.at >= ASK_EVERY)
    }

    /// Takes what a look that asked found. Returns it once two in a row found
    /// the same.
    pub(super) fn found(&mut self, files: Files, now: Instant, found: T) -> Option<&T> {
        let settled = self.last.as_ref().is_some_and(|last| last.found == found);
        let look = self.last.insert(Look {
            files,
            at: now,
            found,
            settled,
        });
        look.settled.then_some(&look.found)
    }
}

#[cfg(test)]
#[path = "looks_tests.rs"]
mod tests;
