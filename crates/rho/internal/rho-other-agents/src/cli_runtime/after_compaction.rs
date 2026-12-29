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
pub struct AfterCompaction {
    text: String,
    /// Exists while the agent has yet to take the message.
    owed: PathBuf,
    /// Says whether the run sent the message it last made.
    sent: Option<DeliveryReceipt>,
    /// A command must finish without a reminder, even if it compacts.
    pub(crate) defer_to_next_run: bool,
}

impl AfterCompaction {
    /// Tells the agent `text`, marking it owed with the file `owed`.
    pub fn new(text: String, owed: PathBuf) -> Self {
        Self {
            text,
            owed,
            sent: None,
            defer_to_next_run: false,
        }
    }

    /// Whether a compaction completed and the agent has yet to be told.
    pub(crate) fn is_owed(&self) -> bool {
        self.owed.exists()
    }

    /// Whether the run made the message to send it, and the agent has yet
    /// to take it.
    pub(crate) fn is_going_out(&self) -> bool {
        self.sent.is_some()
    }

    /// Marks the message owed, as a compaction completes.
    pub(crate) fn owe(&self) {
        if let Err(error) = rho_atomic_file::write_bytes_atomically(&self.owed, b"") {
            tracing::warn!(target: "rho_coding_agent::cli_runtime::after_compaction",
                path = %self.owed.display(),
                %error,
                "could not note that the agent compacted its conversation"
            );
        }
    }

    /// The message, for the run to send.
    pub(crate) fn message(&mut self) -> ParentMessage {
        let (message, sent) = ParentMessage::hosted(
            self.text.clone(),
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
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                tracing::warn!(target: "rho_coding_agent::cli_runtime::after_compaction",
                    path = %self.owed.display(),
                    %error,
                    "could not note that the agent heard of its compaction"
                )
            }
            _ => {}
        }
        true
    }
}
