//! Unsent composer text of the interactive TUI, kept per session, and per
//! folder for a new session, until it is sent or cleared; and what was
//! entered on a session's surfaces and not sent (`inputs`).
//!
//! It is client state, in a file of its own under the rho home: a session's
//! file holds only what was sent. The TUI writes it (`tui/drafts.rs`);
//! deleting a session drops what it has here (`session/delete.rs`).

mod inputs;
mod migrations;
mod store;

use std::{path::Path, sync::Arc};

use rho_protocol::{IdempotencyKey, TurnId};
use rho_providers::model::ImageContent;
use serde::{Deserialize, Serialize};

pub use inputs::{Fingerprint, InputChanges, InputPlace, SurfaceInput};
pub use store::DraftStore;

/// Whose draft it is.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DraftOwner(String);

impl DraftOwner {
    /// The session `id`, saved or left before it was.
    pub fn session(id: &str) -> Self {
        Self(format!("session/{id}"))
    }

    /// The next new session in the folder `workspace`.
    pub fn folder(workspace: &Path) -> Self {
        Self(format!("folder/{}", workspace.display()))
    }

    fn key(&self) -> &str {
        &self.0
    }
}

/// What the message box held.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Draft {
    pub message: DraftMessage,
    /// Shared, so that saving each keystroke copies and writes no image.
    pub attachments: Arc<Vec<DraftAttachment>>,
}

impl Draft {
    pub fn is_empty(&self) -> bool {
        self.message.text.is_empty() && self.message.shell.is_none() && self.attachments.is_empty()
    }
}

/// The text of a draft, and how the message box shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftMessage {
    pub text: String,
    /// Characters before the cursor.
    pub cursor: usize,
    /// Pastes `text` names by a marker, in order.
    #[serde(default)]
    pub pastes: Vec<DraftPaste>,
    /// The kind of `!` command `text` is, if it is one.
    #[serde(default)]
    pub shell: Option<DraftShell>,
    #[serde(flatten)]
    pub copies: DaemonCopies,
}

/// The messages a draft's text came from that the daemon may have too, and
/// may run: before the text is sent, it is asked what became of them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonCopies {
    /// The turns of queued messages, while the daemon has not said that they
    /// left the session's queue.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub taken: Vec<TurnId>,
    /// The keys of messages whose answer never came.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unanswered: Vec<IdempotencyKey>,
}

impl DaemonCopies {
    pub fn is_empty(&self) -> bool {
        let Self { taken, unanswered } = self;
        taken.is_empty() && unanswered.is_empty()
    }

    pub fn extend(&mut self, other: Self) {
        self.taken.extend(other.taken);
        self.unanswered.extend(other.unanswered);
    }
}

/// A collapsed paste: its marker's place in the text, in characters, and
/// what it stands for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftPaste {
    pub start: usize,
    pub marker_len: usize,
    pub content: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DraftShell {
    /// `!`
    InContext,
    /// `!!`
    OutOfContext,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DraftAttachment {
    Image(ImageContent),
    Document {
        name: String,
        mime: String,
        body: String,
        truncated: bool,
        warnings: Vec<String>,
    },
}

/// Failure to open, read or write the drafts database.
#[derive(Debug, thiserror::Error)]
pub enum DraftError {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("{0}")]
    Json(#[from] serde_json::Error),
    #[error("a newer rho wrote the drafts file (version {found}, this rho reads {supported})")]
    UnsupportedSchema { found: i64, supported: i64 },
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
