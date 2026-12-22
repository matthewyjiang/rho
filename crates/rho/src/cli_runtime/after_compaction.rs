//! What a run tells its agent after the agent compacted its own
//! conversation, whose earlier messages are then a summary.
//!
//! The run's host decides the text ([`AfterCompaction::new`]) and names a
//! file that marks it owed: made as a compaction completes and removed once
//! the agent took the text. A run that ends before then, however it ends,
//! leaves the mark, and the session's next run carries the text with its
//! first prompt.

use std::path::PathBuf;

use super::parent_messages::{DeliveryReceipt, ParentMessage};
use crate::run_artifacts::AttachmentEvent;

/// What clients see in the message's place, which is rho's, not a person's.
pub(crate) const SHOWN: &str =
    "rho reminded the agent of its instructions, since it compacted its conversation";

/// What the run says of a message it never delivered.
const UNDELIVERED: &str = "acp: the reminder after the agent's compaction was not delivered: the run ended before its next turn; the session's next turn carries it";

/// The message a run sends its agent after a compaction.
#[derive(Debug)]
pub(crate) struct AfterCompaction {
    text: String,
    /// What the run's first prompt carries instead, if owed by then.
    opening: String,
    /// Exists while the agent has yet to take the message.
    owed: PathBuf,
    /// Says whether the run sent the message it last made.
    sent: Option<DeliveryReceipt>,
}

impl AfterCompaction {
    /// Tells the agent `text`, or `opening` with the run's first prompt,
    /// which may hold some of `text` already, marking it owed with the file
    /// `owed`.
    pub(crate) fn new(text: String, opening: String, owed: PathBuf) -> Self {
        Self {
            text,
            opening,
            owed,
            sent: None,
        }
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

    /// The message, for the run to send into a turn.
    pub(crate) fn message(&mut self) -> ParentMessage {
        self.saying(self.text.clone())
    }

    /// The message, for the run's first prompt to carry.
    pub(crate) fn opening_message(&mut self) -> ParentMessage {
        self.saying(self.opening.clone())
    }

    fn saying(&mut self, text: String) -> ParentMessage {
        let (message, sent) = ParentMessage::hosted(
            text,
            vec![AttachmentEvent::Notice(SHOWN.to_owned())],
            UNDELIVERED.to_owned(),
        );
        self.sent = Some(sent);
        message
    }

    /// The agent took a prompt: the message is no longer owed if the run
    /// had sent it. Sending alone does not settle it, since the agent may
    /// refuse a prompt, or a cancel drop it. Returns whether the message was
    /// what it took.
    pub(crate) fn prompt_taken(&mut self) -> bool {
        let sent = self.sent.as_mut().map(DeliveryReceipt::try_recv);
        if !matches!(sent, Some(Ok(()))) {
            return false;
        }
        self.sent = None;
        match std::fs::remove_file(&self.owed) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => tracing::warn!(
                path = %self.owed.display(),
                %error,
                "could not note that the agent heard of its compaction"
            ),
            _ => {}
        }
        true
    }
}
