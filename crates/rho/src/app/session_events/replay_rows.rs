//! The events a replay sends for a saved session's display rows.

use rho_protocol::{CompactionCounts, CompactionId, CompactionStatus, SessionEvent as WireEvent};

use super::super::{card, FeedEvent};
use crate::display_transcript::{DisplayRow, INSTRUCTIONS_UPDATED};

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
        // The line it showed live, not a card.
        DisplayRow::InstructionsUpdated => vec![FeedEvent::from(WireEvent::Notice {
            text: INSTRUCTIONS_UPDATED.to_owned(),
        })],
        DisplayRow::Notification(_) | DisplayRow::Notice(_) => vec![card(row)],
    }
}
