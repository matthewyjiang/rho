//! The `Log` domain, the browser's own messages about a page, and the
//! `Console` domain, what its scripts log.
//!
//! The protocol deprecates `Console` in favor of `Runtime`, but a page can
//! tell when `Runtime` is on: it formats what the page logs, which runs the
//! page's own `Error.prepareStackTrace` and slows a large `console.table`
//! from under 1 ms to about 600 ms. `Console` does neither
//! (chrome-headless-shell 158).

use super::{Command, Empty, EventKind};
use serde::{Deserialize, Serialize};

/// `Log.enable`: send [`EntryAdded`] for each message, past ones too.
#[derive(Debug, Clone, Serialize)]
pub struct Enable {}

impl Command for Enable {
    const METHOD: &'static str = "Log.enable";
    type Response = Empty;
}

/// `Console.enable`: send [`MessageAdded`] for each message, past ones too.
#[derive(Debug, Clone, Serialize)]
pub struct EnableConsole {}

impl Command for EnableConsole {
    const METHOD: &'static str = "Console.enable";
    type Response = Empty;
}

/// `Log.entryAdded`: the browser says something about the page, such as
/// that a resource failed to load or was blocked.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct EntryAdded {
    pub entry: Entry,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    /// Such as `network`, `security` or `violation`.
    pub source: String,
    pub level: String,
    pub text: String,
    /// Milliseconds since the Unix epoch.
    pub timestamp: f64,
    #[serde(default)]
    pub url: Option<String>,
    /// From 0.
    #[serde(default)]
    pub line_number: Option<u32>,
}

impl EventKind for EntryAdded {
    const METHOD: &'static str = "Log.entryAdded";
}

/// `Console.messageAdded`: a script logged something. An object is only
/// `[object Object]` here.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct MessageAdded {
    pub message: Message,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Message {
    pub level: String,
    pub text: String,
    #[serde(default)]
    pub url: Option<String>,
    /// From 1, as is `column`.
    #[serde(default)]
    pub line: Option<u32>,
    #[serde(default)]
    pub column: Option<u32>,
}

impl EventKind for MessageAdded {
    const METHOD: &'static str = "Console.messageAdded";
}
