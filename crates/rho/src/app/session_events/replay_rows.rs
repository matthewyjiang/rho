//! The events a replay sends for a saved session's display rows.

use rho_protocol::{
    CompactionCounts, CompactionId, CompactionStatus, SearchLocation, SessionEvent as WireEvent,
};

use super::super::{card, FeedEvent};
use crate::display_transcript::DisplayRow;

/// The events a replay sends for a saved `row`, a compaction's under the
/// id `compaction` gives.
pub(super) fn replayed_row(
    row: &DisplayRow,
    compaction: impl FnOnce() -> CompactionId,
) -> Vec<FeedEvent> {
    // The event that ended it live, its start left out: a client draws the
    // card it drew live.
    let completed = |id, counts: &CompactionCounts| {
        FeedEvent::from(WireEvent::Compaction {
            id,
            status: CompactionStatus::Completed { counts: *counts },
        })
    };
    match row {
        DisplayRow::Compaction(counts) => vec![completed(compaction(), counts)],
        // Its handoff right before it, the only other event of that
        // compaction a replay sends.
        DisplayRow::Handoff { counts, handoff } => {
            let id = compaction();
            vec![
                FeedEvent::from(WireEvent::Handoff {
                    compaction: id.clone(),
                    handoff: Box::new(handoff.clone()),
                }),
                completed(id, counts),
            ]
        }
        DisplayRow::Notification(_) | DisplayRow::Notice(_) => vec![card(row)],
    }
}

/// The id `event` gives what it shows, as session search names it.
pub(super) fn location(event: &WireEvent) -> Option<SearchLocation> {
    match event {
        WireEvent::UserMessage { message, .. }
        | WireEvent::AgentMessageChunk { message, .. }
        | WireEvent::ThoughtChunk { message, .. } => Some(SearchLocation::Message {
            id: message.clone(),
        }),
        WireEvent::ToolCall(update) => Some(SearchLocation::ToolCall {
            id: update.id.clone(),
        }),
        _ => None,
    }
}
