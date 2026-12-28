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
    /// remind it, which [`Self::given`] records once the model has it. A
    /// reminder that didn't help counts in `tally`, the one of `place`.
    pub(super) fn due(&mut self, tally: &Tally, place: &'static str) -> bool {
        if *self == Self::Given {
            *self = Self::InVain;
            tally.count(&tally.failed, place);
        }
        *self == Self::NotNeeded
    }

    /// The model was reminded, which counts in `tally`, the one of `place`.
    pub(super) fn given(&mut self, tally: &Tally, place: &'static str) {
        *self = Self::Given;
        tally.count(&tally.needed, place);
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
    /// The reminders given.
    pub(super) needed: AtomicU64,
    /// Those of them after which the turn ended without an answer all the
    /// same.
    pub(super) failed: AtomicU64,
}

impl Tally {
    fn count(&self, turns: &AtomicU64, place: &'static str) {
        turns.fetch_add(1, Ordering::Relaxed);
        let needed = self.needed.load(Ordering::Relaxed);
        let failed = self.failed.load(Ordering::Relaxed);
        tracing::info!(place, needed, failed, "a turn of the bot had no answer");
    }
}
