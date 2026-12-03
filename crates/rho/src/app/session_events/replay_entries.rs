//! Where a replay's events pass each saved entry, so a client can resume
//! after one once the stream that sent it is gone
//! ([`rho_protocol::SessionEventEnvelope::after_entry`]).
//!
//! An entry is a saved display row, named by where it was saved: the same on
//! every load. A boundary sits between two of a replay's events where the
//! events before it show the rows up to and including one entry and nothing
//! of a later row. Capture records them as it renders a turn
//! ([`TurnEntries`]): after each saved row once no call open of it or an
//! earlier row is held for its result, since a held open goes out later, and
//! after the turn's last saved row at the turn's end, once the replay closed
//! what it left open. A row the load added, which was never saved, names no
//! entry: the next saved row's boundary covers it, or, when it is what
//! settles a held call, as the interrupted result a load adds for a call
//! that never got one, the boundary after it is the saved row's before it.
//!
//! A replay stamps a boundary on the event after it, the newest entry where
//! several meet. A boundary at a turn's end falls on the next turn's first
//! event, and one at the transcript's end on whatever the feed sends next.

use std::sync::Arc;

use rho_protocol::EntryId;

use super::{turn_events, FeedEvent, SavedTranscript};
use crate::session::tree::DisplayRowOrigin;

/// The entry naming the row saved at `origin`.
pub(super) fn entry_id(DisplayRowOrigin { node, row }: &DisplayRowOrigin) -> EntryId {
    EntryId::new(format!("{node}/{row}"))
}

/// One boundary of a replay: the events before its `index`th sent event
/// show the rows through `entry`, and nothing of a later row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Boundary {
    pub(crate) index: usize,
    pub(crate) entry: EntryId,
}

/// The boundaries of one turn's replay, in row order, so ascending by
/// index.
#[derive(Clone, Debug, Default)]
pub(super) struct TurnEntries {
    boundaries: Vec<Boundary>,
    /// The turn's last saved row, whose boundary [`Self::end`] places.
    last: Option<EntryId>,
    /// Whether `last`'s boundary is placed.
    placed: bool,
}

impl TurnEntries {
    /// Records that a row, saved at `origin` or added by the load, was the
    /// last rendered, with `settled_at` events sent so far when nothing of
    /// it or an earlier row is held back: the last saved row's boundary
    /// then, if not placed yet.
    pub(super) fn row(&mut self, origin: Option<&DisplayRowOrigin>, settled_at: Option<usize>) {
        if let Some(origin) = origin {
            self.last = Some(entry_id(origin));
            self.placed = false;
        }
        if let (Some(index), Some(entry), false) = (settled_at, &self.last, self.placed) {
            self.boundaries.push(Boundary {
                index,
                entry: entry.clone(),
            });
            self.placed = true;
        }
    }

    /// Places the last saved row's boundary at the turn's end, `sent`
    /// events in, after what the replay closed at its finish.
    pub(super) fn end(&mut self, sent: usize) {
        let Some(last) = self.last.take() else {
            return;
        };
        self.boundaries.retain(|boundary| boundary.entry != last);
        self.boundaries.push(Boundary {
            index: sent,
            entry: last,
        });
    }

    pub(super) fn boundaries(&self) -> &[Boundary] {
        &self.boundaries
    }
}

impl SavedTranscript {
    /// Where the transcript's replay ([`Self::events_from`]) passes each
    /// saved entry, counted from its first event, ascending.
    /// One at the transcript's end, [`Self::len`], is for the event that
    /// follows them.
    pub(crate) fn boundaries(&self) -> &[Boundary] {
        &self.boundaries
    }

    /// The entry the transcript ends on: the last saved row's, which the
    /// event after the transcript carries.
    pub(crate) fn final_entry(&self) -> Option<EntryId> {
        self.boundaries
            .last()
            .filter(|boundary| boundary.index == self.sent)
            .map(|boundary| boundary.entry.clone())
    }

    /// How many of the replay's events come before saved entry `entry`'s
    /// boundary, so a resume after it starts there. `None` when no boundary
    /// names `entry`, as for a row a rewind moved off the conversation.
    pub(crate) fn start_of(&self, entry: &EntryId) -> Option<usize> {
        self.boundaries
            .iter()
            .find(|boundary| boundary.entry == *entry)
            .map(|boundary| boundary.index)
    }

    /// The wire events that replay every turn, in order, the same each
    /// time, from the `from`th on, each with when its row was saved if the
    /// session file says. They render a row at a time as the replay is
    /// taken, so a replay never holds a long session's events at once. The
    /// turns before the one `from` falls in go unrendered; that one renders
    /// from its start, its events before `from` dropped.
    pub(crate) fn events_from(
        &self,
        from: usize,
    ) -> impl Iterator<Item = FeedEvent> + Send + Sync + 'static {
        let mut offset = 0;
        let mut turns = Vec::new();
        let mut skip = 0;
        for turn in &self.turns {
            let end = offset + turn.sent;
            if end > from {
                if turns.is_empty() {
                    skip = from - offset;
                }
                turns.push(Arc::clone(turn));
            }
            offset = end;
        }
        turns.into_iter().flat_map(turn_events).skip(skip)
    }
}
