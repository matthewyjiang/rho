//! Ids for the messages a replay sends.

use rho_protocol::{CompactionId, MessageId};

use super::{
    super::message_ids::{keyed_message_id, KeyedPart},
    saved_id,
};
use crate::session::tree::{DisplayRowOrigin, MessageKey};

/// Ids for replayed messages that stay the same each time a session loads.
///
/// A message of a row a live turn keyed takes the id it was shown under
/// live, from the key. Any other is named after the display row it was
/// saved in, so an id is unique to one insertion, even of text saved twice.
/// One saved row can replay as several messages (text after a tool call, a
/// reasoning summary), which are numbered in order.
#[derive(Default)]
pub(super) struct MessageIds {
    /// Where the current row was saved, `{node}-{row}`.
    saved: String,
    row: RowIds,
}

/// How the current row's messages are named.
enum RowIds {
    /// After where it was saved, its messages numbered in order.
    Saved { part: u32 },
    /// From the key a live turn saved it with, as live names them.
    Keyed { key: MessageKey, stretches: u32 },
}

impl Default for RowIds {
    fn default() -> Self {
        Self::Saved { part: 0 }
    }
}

impl MessageIds {
    /// Moves on to the row saved at `origin` with `key`. A row the load
    /// added has neither and names no message of its own, so it continues
    /// the previous row.
    pub(super) fn enter(&mut self, origin: Option<&DisplayRowOrigin>, key: Option<&MessageKey>) {
        if let Some(DisplayRowOrigin { node, row }) = origin {
            self.saved = format!("{node}-{row}");
            self.row = match key {
                Some(key) => RowIds::Keyed {
                    key: key.clone(),
                    stretches: 0,
                },
                None => RowIds::default(),
            };
        }
    }

    /// The id of the current row's next message, which is `part` of it.
    pub(super) fn next(&mut self, part: KeyedPart) -> MessageId {
        match &mut self.row {
            RowIds::Keyed { key, .. } => keyed_message_id(key, part),
            RowIds::Saved { part: next } => {
                *next += 1;
                saved_id(&self.saved, *next - 1)
            }
        }
    }

    /// The id of the current row's next stretch of agent text.
    pub(super) fn agent(&mut self) -> MessageId {
        match &mut self.row {
            RowIds::Keyed { key, stretches } => {
                *stretches += 1;
                keyed_message_id(key, KeyedPart::Agent(*stretches - 1))
            }
            RowIds::Saved { part } => {
                *part += 1;
                saved_id(&self.saved, *part - 1)
            }
        }
    }

    /// The id of the compaction the current saved row shows. A compaction
    /// row is its node's own, so the id is unique to that compaction, across
    /// sessions too, and the same on every load: a client that keeps its
    /// transcript across reconnects updates the card it has rather than
    /// adding one.
    pub(super) fn compaction(&self) -> CompactionId {
        CompactionId::new(format!("saved-compaction-{}", self.saved))
    }
}
