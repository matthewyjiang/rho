//! What capturing a saved turn counts of the events its replay sends.

use std::collections::VecDeque;

use super::{finished::FinishedCalls, surfaces::ShownSurfaces, FeedEvent};
use crate::app::session_events::deferred::DeferrableIndex;

/// What capture counts as it renders a turn, without holding its events.
#[derive(Default)]
pub(super) struct Count {
    /// Where the events JSON cannot hold are among those rendered.
    pub(super) unencodable: Vec<usize>,
    pub(super) rendered: usize,
    /// How many events a client is sent so far.
    pub(super) sent: usize,
    /// How many bytes each of those takes.
    pub(super) sizes: Vec<u32>,
    /// What a deferral may leave out of those.
    pub(super) deferrable: DeferrableIndex,
    /// Where those last show each surface.
    pub(super) surfaces: ShownSurfaces,
    finished_calls: FinishedCalls,
    ready: VecDeque<FeedEvent>,
}

impl Count {
    /// Counts `events`, just rendered, as `FinishedCalls` sends them.
    pub(super) fn take(&mut self, events: Vec<FeedEvent>) {
        for event in events {
            if event.encoded_len().is_none() {
                self.unencodable.push(self.rendered);
            } else {
                self.finished_calls.push(event, &mut self.ready);
            }
            self.rendered += 1;
        }
        self.send_ready();
    }

    /// Counts the opens still held, once every event was taken.
    pub(super) fn finish(&mut self) {
        self.finished_calls.finish(&mut self.ready);
        self.send_ready();
    }

    /// Counts the events `FinishedCalls` let go as sent.
    fn send_ready(&mut self) {
        for event in self.ready.drain(..) {
            let index = self.sent;
            self.sent += 1;
            // A joined call holds two encodable events, and one event is far
            // below 4 GiB.
            let size = event.encoded_len().unwrap_or_default();
            self.sizes.push(u32::try_from(size).unwrap_or(u32::MAX));
            self.deferrable.record(index, &event.event);
            self.surfaces.record(index, &event.event);
        }
    }

    /// How many events are sent so far, when no call open is held for its
    /// result, so those events show every row rendered so far.
    pub(super) fn settled_at(&self) -> Option<usize> {
        self.finished_calls.is_settled().then_some(self.sent)
    }
}
