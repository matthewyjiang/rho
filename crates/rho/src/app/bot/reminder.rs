//! What tells a model, once in a turn, that nobody has its answer yet. The
//! daemon's log keeps how often that was needed and how often it didn't
//! help, for the private chat and for channels, with no word of anyone's.

use std::sync::atomic::{AtomicU64, Ordering};

/// How a turn that may owe an answer stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Reminder {
    #[default]
    NotNeeded,
    Given,
    InVain,
}

impl Reminder {
    /// The turn is about to end and owes an answer. Returns whether to
    /// remind it, and counts in `tally`, the one of `place`.
    pub(super) fn due(&mut self, tally: &Tally, place: &'static str) -> bool {
        let (next, count) = match self {
            Self::NotNeeded => (Self::Given, &tally.needed),
            Self::Given => (Self::InVain, &tally.failed),
            Self::InVain => return false,
        };
        *self = next;
        count.fetch_add(1, Ordering::Relaxed);
        let needed = tally.needed.load(Ordering::Relaxed);
        let failed = tally.failed.load(Ordering::Relaxed);
        tracing::info!(place, needed, failed, "a turn of the bot had no answer");
        next == Self::Given
    }
}

/// Since Rho started.
#[derive(Debug, Default)]
pub(super) struct Tallies {
    pub(super) chat: Tally,
    pub(super) channels: Tally,
}

#[derive(Debug, Default)]
pub(super) struct Tally {
    /// The turns that were reminded.
    pub(super) needed: AtomicU64,
    /// Those of them that then ended without an answer all the same.
    pub(super) failed: AtomicU64,
}
