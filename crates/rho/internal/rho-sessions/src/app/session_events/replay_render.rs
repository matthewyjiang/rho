//! Render from a point with no pending calls or held events.
use super::{FeedEvent, Recorded, Replay, SavedTurn};
use crate::session::tree::{ProjectedMessage, RowReader};
use std::{collections::VecDeque, sync::Arc};

/// At a saved row boundary the wire can resume, but the renderer may
/// still need a previous call for a later result under the same id.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ReplayStart {
    pub(super) row: usize,
    pub(super) call: usize,
    pub(super) rendered: usize,
    pub(super) sent: usize,
}

/// The events replay renders of one [`SavedTurn`], those no client can be
/// sent dropped, a row at a time as they are taken. [`super::JoinedEvents`] sends
/// them on.
pub(super) struct TurnEvents {
    turn: Arc<SavedTurn>,
    replay: Replay,
    reader: RowReader,
    recent: Option<Arc<[ProjectedMessage]>>,
    start: usize,
    next_group: usize,
    /// The next row to render.
    row: usize,
    /// The next of the turn's calls to open.
    call: usize,
    finished: bool,
    /// Rendered and not taken yet.
    pending: VecDeque<FeedEvent>,
    /// How many events were rendered before `pending`'s first.
    rendered: usize,
}

impl TurnEvents {
    pub(super) fn new(turn: Arc<SavedTurn>) -> Self {
        Self::at(turn, ReplayStart::default(), /*recent*/ None)
    }

    pub(super) fn at(
        turn: Arc<SavedTurn>,
        start: ReplayStart,
        recent: Option<Arc<[ProjectedMessage]>>,
    ) -> Self {
        Self {
            replay: Replay::new(&turn.workspace, &turn.mcp_tools, turn.processes.clone()),
            reader: RowReader::default(),
            recent,
            start: start.sent,
            next_group: turn.starts.partition_point(|cut| cut.row <= start.row),
            turn,
            row: start.row,
            call: start.call,
            finished: false,
            pending: VecDeque::new(),
            rendered: start.rendered,
        }
    }
}

impl Iterator for TurnEvents {
    type Item = Result<FeedEvent, usize>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(event) = self.pending.pop_front() {
                let index = self.rendered;
                self.rendered += 1;
                if self.turn.unencodable.binary_search(&index).is_err() {
                    return Some(Ok(event));
                }
                continue;
            }
            if self
                .turn
                .starts
                .get(self.next_group)
                .is_some_and(|cut| cut.row == self.row)
            {
                self.replay.calls.clear();
                self.next_group += 1;
            }
            let mut calls = Recorded {
                calls: &self.turn.calls,
                next: &mut self.call,
            };
            match self.turn.rows.get(self.row) {
                Some(row) => {
                    let hot = self.recent.as_ref().and_then(|rows| {
                        let index = self.row.checked_sub(self.turn.rows.len() - rows.len())?;
                        rows.get(index)
                    });
                    let row = match hot.cloned().map_or_else(|| self.reader.read(row), Ok) {
                        Ok(row) => row,
                        Err(error) => {
                            tracing::warn!(%error, "could not read saved replay");
                            self.replay.calls.clear();
                            self.replay.scripts.clear();
                            if let Some(next) = self.turn.starts.get(self.next_group) {
                                self.row = next.row;
                                self.call = next.call;
                                self.rendered = next.rendered;
                                return Some(Err(next.sent - self.start));
                            }
                            self.row = self.turn.rows.len();
                            self.call = self.turn.calls.len();
                            self.rendered = self.turn.rendered;
                            self.finished = true;
                            return Some(Err(self.turn.sent - self.start));
                        }
                    };
                    self.replay.row(&row, &mut calls);
                    if self.turn.final_results[self.row] {
                        if let rho_sdk::model::Message::ToolResult(result) = &row.message {
                            self.replay.calls.remove(&result.id);
                        }
                    }
                    self.row += 1;
                }
                None if !self.finished => {
                    self.replay.finish(&self.turn.closes, &self.turn.plan);
                    self.finished = true;
                }
                None => {
                    // Rendering from the rows alone, the replay opens the
                    // calls capture recorded and sends what it counted.
                    debug_assert_eq!(self.call, self.turn.calls.len());
                    debug_assert_eq!(self.rendered, self.turn.rendered);
                    return None;
                }
            }
            self.pending.extend(self.replay.take_events());
        }
    }
}
