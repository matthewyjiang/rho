//! The agent's own stop of a task: it waits for the end and answers with it,
//! so the exit it asked for doesn't start a turn with nothing to do.

use std::{sync::Arc, time::Duration};

use rho_sdk::tool::ToolTextFilter;
use tokio::sync::{mpsc, Notify};

use super::{
    manager::{ended, snapshot},
    record::SharedRecord,
    types::{terminal, Chunk, Snapshot, Stream},
    ProcessManager,
};

/// How an agent's stop went.
pub(super) enum Stopped {
    /// The process ended, and this answer is what tells the agent so.
    Ended(StopEnd),
    /// The stop was sent and not waited on.
    Requested,
    /// The process outlived the wait of this length; its exit is told like
    /// any other.
    StillRunning(Duration),
}

/// How a stopped process ended, with the end of the output no poll returned.
#[derive(Clone, serde::Serialize, schemars::JsonSchema)]
pub(super) struct StopEnd {
    /// Its state is the real one: `exited` if the process ended by itself
    /// before the stop reached it.
    #[serde(flatten)]
    pub(super) snapshot: Snapshot,
    /// The signal that ended it, on Unix.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) signal: Option<i32>,
    /// Where the output looked at here starts: what polls returned is before.
    pub(super) unread_from: u64,
    /// Set when only the end of that output fits: poll from here for the rest.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) left_out_from: Option<u64>,
}

impl StopEnd {
    /// Leaves all output out, and says where to read it.
    pub(super) fn leave_out_output(&mut self) {
        self.snapshot.chunks.clear();
        self.left_out_from = Some(self.unread_from.max(self.snapshot.first_cursor));
    }
}

impl ProcessManager {
    /// Stops process `id` and waits up to `wait` for its end, which may use
    /// `grace` of it. An end this answers is not told again. Dropped before
    /// it answers, it leaves the stop going and the end told as any exit.
    pub(super) async fn stop_and_wait(
        &self,
        id: &str,
        grace: Duration,
        wait: Duration,
        max_output_bytes: usize,
    ) -> Result<Stopped, String> {
        let record = self.get(id)?;
        // Before the stop is sent, so no exit it causes is told elsewhere.
        let (claim, stop) = ExitClaim::take(record, self.exited.clone())?;
        // Nobody hears it once the end is published, and then the record has
        // the end already.
        let _ = stop.send(grace);
        // The answer is read from the record, also when the end and the
        // limit come together.
        let _ = tokio::time::timeout(wait, ended(&claim.record)).await;
        let Some(end) = claim.answer(self.text_filter.as_ref(), max_output_bytes) else {
            return Ok(Stopped::StillRunning(wait));
        };
        Ok(Stopped::Ended(end))
    }
}

/// Holds a process's exit back from notifications while a stop waits to
/// answer with it. Dropped unanswered, it lets the exit be told.
struct ExitClaim {
    record: SharedRecord,
    exited: Arc<Notify>,
}

impl ExitClaim {
    /// Claims the exit of a running process, and returns where to ask it to
    /// stop. In one step, so an exit already due to be told isn't claimed.
    fn take(
        record: SharedRecord,
        exited: Arc<Notify>,
    ) -> Result<(Self, mpsc::UnboundedSender<Duration>), String> {
        let stop = {
            let mut record = record.lock().unwrap();
            let stop = record.ask_stop()?;
            record.exit_claims += 1;
            stop
        };
        Ok((Self { record, exited }, stop))
    }

    /// The end, marked as told; `None` while the process still runs.
    fn answer(&self, text_filter: &dyn ToolTextFilter, max_output_bytes: usize) -> Option<StopEnd> {
        let (signal, unread_from) = {
            let _delivery = crate::app::notification_delivery::lock();
            let mut record = self.record.lock().unwrap();
            if !terminal(record.state) {
                return None;
            }
            record.delivery.answer();
            (record.signal, record.read_to)
        };
        // The record of an ended process no longer changes.
        let mut snapshot = snapshot(&self.record, unread_from);
        let unread = std::mem::take(&mut snapshot.chunks);
        let mut end = StopEnd {
            snapshot,
            signal,
            unread_from,
            left_out_from: None,
        };
        // As much output as the exit notification this answer replaces holds.
        let budget = super::notify::output_excerpt_budget()
            .min(max_output_bytes.saturating_sub(super::output::stop_header_len(&end)));
        let (kept, cut) = keep_ends(&unread, text_filter, budget);
        end.snapshot.chunks = kept;
        end.left_out_from = cut.then_some(unread_from.max(end.snapshot.first_cursor));
        Some(end)
    }
}

impl Drop for ExitClaim {
    fn drop(&mut self) {
        let untold = {
            let _delivery = crate::app::notification_delivery::lock();
            let mut record = self.record.lock().unwrap();
            record.exit_claims -= 1;
            record.news_pending()
        };
        if untold {
            self.exited.notify_waiters();
        }
    }
}

/// The end of each stream of `chunks`, as one chunk each, in `budget` bytes
/// together, and whether anything was cut. A stream may use what the other
/// leaves, and has half of the budget at least.
///
/// Each stream is masked whole before it is cut, so no part of a secret is
/// left that the mask doesn't know.
fn keep_ends(
    chunks: &[Chunk],
    text_filter: &dyn ToolTextFilter,
    budget: usize,
) -> (Vec<Chunk>, bool) {
    let mut streams: Vec<Chunk> = [Stream::Stdout, Stream::Stderr]
        .into_iter()
        .filter_map(|stream| {
            let chunks = || chunks.iter().filter(|chunk| chunk.stream == stream);
            let text: String = chunks().map(|chunk| chunk.text.as_str()).collect();
            Some(Chunk {
                cursor: chunks().next_back()?.cursor,
                stream,
                text: text_filter.filter(&text).into_owned(),
            })
        })
        .collect();
    let total: usize = streams.iter().map(|chunk| chunk.text.len()).sum();
    if total <= budget {
        return (streams, false);
    }
    for chunk in &mut streams {
        let others = total - chunk.text.len();
        let room = budget.saturating_sub(others).max(budget / 2);
        chunk.text = rho_tools::end_within(&chunk.text, room).to_owned();
    }
    (streams, true)
}

#[cfg(test)]
#[path = "stop_tests.rs"]
mod tests;
