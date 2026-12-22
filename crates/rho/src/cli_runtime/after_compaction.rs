//! What a run tells its agent after the agent compacted its own
//! conversation, whose earlier messages are then a summary.
//!
//! The run's host decides the text ([`AfterCompaction::new`]) and names a
//! file that marks it owed: made as a compaction completes and removed once
//! the agent got the text. A run that ends before then, however it ends,
//! leaves the mark, and the session's next run carries the text with its
//! first prompt.

use std::path::PathBuf;

use super::parent_messages::ParentMessage;
use crate::run_artifacts::AttachmentEvent;

/// What clients see in the message's place, which is rho's, not a person's.
pub(crate) const SHOWN: &str =
    "rho reminded the agent of its instructions, since it compacted its conversation";

/// The message a run sends its agent after a compaction.
#[derive(Clone, Debug)]
pub(crate) struct AfterCompaction {
    text: String,
    /// Exists while the agent has yet to get the message.
    owed: PathBuf,
}

impl AfterCompaction {
    /// Tells the agent `text`, marking it owed with the file `owed`.
    pub(crate) fn new(text: String, owed: PathBuf) -> Self {
        Self { text, owed }
    }

    /// Whether a compaction completed and the agent has yet to be told.
    pub(crate) fn is_owed(&self) -> bool {
        self.owed.exists()
    }

    /// Marks the message owed, as a compaction completes.
    pub(crate) fn owe(&self) {
        if let Err(error) = crate::config_writer::write_bytes_atomically(&self.owed, b"") {
            tracing::warn!(
                path = %self.owed.display(),
                %error,
                "could not note that the agent compacted its conversation"
            );
        }
    }

    /// The message, which settles the mark once the run delivers it.
    pub(crate) fn message(&self) -> ParentMessage {
        ParentMessage::after_compaction(self.clone())
    }

    /// The message as the agent reads it.
    pub(super) fn text(&self) -> &str {
        &self.text
    }

    /// The agent got the message: returns what the run records of it.
    pub(super) fn delivered(self) -> AttachmentEvent {
        match std::fs::remove_file(&self.owed) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => tracing::warn!(
                path = %self.owed.display(),
                %error,
                "could not note that the agent heard of its compaction"
            ),
            _ => {}
        }
        AttachmentEvent::Notice(SHOWN.to_owned())
    }
}
