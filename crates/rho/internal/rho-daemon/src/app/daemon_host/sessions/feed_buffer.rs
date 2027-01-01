//! The live events a feed keeps for clients that attach again, oldest
//! first: how many bytes of them stay, during a turn and once it is saved.

use std::collections::VecDeque;

use rho_protocol::{Seq, StreamEvent};

use rho_sessions::app::session_events::Deferrables;

/// How many bytes of encoded events the buffer keeps for reattaching
/// clients.
//
// Measured over 1,697 real turns in 229 saved sessions: a turn's saved
// content was at most 1.57 MB (p99 1.05 MB). Live events add JSON framing
// per delta, so this keeps the largest turn seen about ten times over.
// Evicting events of the turn in progress is a tripwire: it is logged, and a
// reset replay says the turn's start is unavailable until the turn saves.
pub(super) const REPLAY_BUFFER_BYTES: usize = 16 * 1024 * 1024;

/// How many of those bytes stay once the turns they show are saved. A reset
/// replays saved turns from the transcript, so these only let a client that
/// was away briefly resume from its cursor, and fetch what the transcript
/// does not keep, such as a `diff`'s whole files.
//
// Chosen, not measured. Less only sends more returning clients to their saved
// entry or a reset, and drops those whole files sooner.
pub(super) const SAVED_REPLAY_BUFFER_BYTES: usize = 1024 * 1024;

pub(super) struct Buffered {
    pub(super) event: StreamEvent,
    bytes: usize,
    /// What a deferral may leave out of it, with the refs a read finds the
    /// items by: worked out when it was pushed if a client that defers
    /// followed the session, else by the first read by ref that searches
    /// it. Each item costs about 0.8 ms per MB to hash, so a session no
    /// client defers for pays nothing.
    pub(super) deferrables: Option<Deferrables>,
}

#[derive(Default)]
pub(super) struct ReplayBuffer {
    events: VecDeque<Buffered>,
    bytes: usize,
}

impl ReplayBuffer {
    /// Adds the stream's newest event, `bytes` long encoded, and evicts the
    /// oldest past [`REPLAY_BUFFER_BYTES`]. Returns the newest it evicted.
    pub(super) fn push(
        &mut self,
        event: StreamEvent,
        bytes: usize,
        deferrables: Option<Deferrables>,
    ) -> Option<Seq> {
        self.events.push_back(Buffered {
            event,
            bytes,
            deferrables,
        });
        self.bytes += bytes;
        self.evict_past(REPLAY_BUFFER_BYTES)
    }

    /// Keeps only the newest [`SAVED_REPLAY_BUFFER_BYTES`], once every turn
    /// the buffer shows is saved.
    pub(super) fn turns_saved(&mut self) {
        self.evict_past(SAVED_REPLAY_BUFFER_BYTES);
        self.events.shrink_to_fit();
    }

    fn evict_past(&mut self, limit: usize) -> Option<Seq> {
        let mut newest = None;
        while self.bytes > limit {
            let Some(evicted) = self.events.pop_front() else {
                break;
            };
            self.bytes -= evicted.bytes;
            newest = Some(evicted.event.seq);
        }
        newest
    }

    /// Whether every event after `seq` through the latest one is still here.
    pub(super) fn covers(&self, seq: Seq, last: Seq) -> bool {
        self.events
            .front()
            .map_or(seq == last, |first| seq.0 + 1 >= first.event.seq.0)
    }

    pub(super) fn events(&self) -> impl DoubleEndedIterator<Item = &StreamEvent> {
        self.events.iter().map(|buffered| &buffered.event)
    }

    /// Live events not yet covered by the transcript, through the resume point.
    pub(super) fn live(
        &self,
        after: Seq,
        through: Seq,
    ) -> impl Iterator<Item = &rho_protocol::SessionEvent> + Clone {
        self.events
            .iter()
            .map(|buffered| &buffered.event)
            .filter(move |event| event.seq > after && event.seq <= through)
            .map(|event| &event.event)
    }

    pub(super) fn iter_mut(&mut self) -> impl DoubleEndedIterator<Item = &mut Buffered> {
        self.events.iter_mut()
    }
}
