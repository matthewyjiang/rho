//! How far the result of one piece of a session's background work got on its
//! way to the session's agent. Subagents' runs, processes and workflow runs
//! keep one [`ResultDelivery`] each, beside what is their own.

use std::time::Instant;

/// Where a result is. It only moves forward, but for a batch that no turn
/// took ([`Self::put_back`]); work that starts again starts at `Waiting`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ResultDelivery {
    /// Nobody has it: the work still runs, or a delivery is to take it.
    #[default]
    Waiting,
    /// A delivery took it, for a turn that may not take it.
    Taken,
    /// A call answered with it. A turn that is cut off may be saved without
    /// that answer, as one a script got.
    Answered,
    /// The conversation took a notice of it.
    Noticed,
    /// The saved conversation has it: a daemon that ends now owes the agent
    /// nothing of it.
    Saved,
}

/// What a save of the conversation has of the results the agent got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SavedResults {
    All,
    /// A turn that was cut off: the notices it took, but maybe not every
    /// answer its calls got. Those stay untold, so a later daemon may tell
    /// one again: told twice costs a few tokens, lost the work.
    Notices,
}

impl ResultDelivery {
    pub(crate) fn is_waiting(self) -> bool {
        self == Self::Waiting
    }

    pub(crate) fn is_saved(self) -> bool {
        self == Self::Saved
    }

    /// A delivery takes the result, which nobody has yet.
    pub(crate) fn take(&mut self) {
        if self.is_waiting() {
            *self = Self::Taken;
        }
    }

    /// The turn a delivery took the result for did not take it.
    pub(crate) fn put_back(&mut self) {
        if *self == Self::Taken {
            *self = Self::Waiting;
        }
    }

    /// A call answered the agent with the result. One it has as a notice, it
    /// still has as one.
    pub(crate) fn answer(&mut self) {
        if matches!(self, Self::Waiting | Self::Taken) {
            *self = Self::Answered;
        }
    }

    /// The model took the delivery with the result. Work that started again
    /// since is not what it was told of.
    pub(crate) fn notice(&mut self) {
        if matches!(self, Self::Taken | Self::Answered) {
            *self = Self::Noticed;
        }
    }

    /// Whether the agent got the result in a way a save with `saved` has.
    pub(crate) fn is_in(self, saved: SavedResults) -> bool {
        match self {
            Self::Answered => saved == SavedResults::All,
            Self::Noticed => true,
            Self::Waiting | Self::Taken | Self::Saved => false,
        }
    }

    /// The conversation was saved with `saved`. Whether that settles the
    /// result, which it does once.
    pub(crate) fn save(&mut self, saved: SavedResults) -> bool {
        let settles = self.is_in(saved);
        if settles {
            *self = Self::Saved;
        }
        settles
    }
}

/// The batch `taken`, each with when its work started, oldest first, and by
/// `id` where two started at once.
pub(crate) fn oldest_first<T>(mut taken: Vec<(Instant, T)>, id: impl Fn(&T) -> &str) -> Vec<T> {
    taken.sort_by(|(a_started, a), (b_started, b)| {
        a_started.cmp(b_started).then_with(|| id(a).cmp(id(b)))
    });
    taken.into_iter().map(|(_, result)| result).collect()
}
