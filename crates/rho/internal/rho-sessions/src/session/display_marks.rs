//! What a save marks display rows with besides their messages.

use std::sync::Arc;

use rho_protocol::MessageOrigin;
use rho_providers::model::Message;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{persistence::StoredDisplayMessage, tree::DisplayRowOrigin};

/// The key a live turn showed a display row's messages under, saved with
/// the row so its replay gives them the same ids (`session_events`). Opaque
/// to the store.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MessageKey(String);

impl MessageKey {
    pub fn new(key: impl Into<String>) -> Self {
        Self(key.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Display rows' [`MessageKey`]s, by the rows' place among those a save
/// adds, in row order. Pairs rather than a map: a node reads through a
/// tagged entry, whose map keys would stay strings.
pub type DisplayKeys = Vec<(usize, MessageKey)>;

/// The run an `agent` call started, as the session's subagents answer for
/// the call (`SubagentManager::run_started_by`). A save writes it with the
/// call's result, so a replay links the run after they forget it. Opaque
/// to the store.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentLink {
    pub(crate) run: String,
    /// The run's own session, when it has one. Kept as text, so an id that
    /// does not parse never fails a load.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) session: Option<String>,
    /// What the run showed as when the call finished: its title, or until
    /// it had one its task's placeholder (`title::placeholder`); `None` for
    /// a task with no text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) title: Option<String>,
}

/// The [`SubagentLink`] of each display row that is a result of an `agent`
/// call, by the row's place among those a save adds, in row order.
pub type DisplaySubagents = Vec<(usize, SubagentLink)>;

/// Who wrote each display row that is a user message the person did not,
/// by the row's place among those a save adds, in row order.
pub type DisplayOrigins = Vec<(usize, MessageOrigin)>;

/// What a save marks some of the display rows it adds with, by their place
/// among them, and what it adds to results it or an earlier save wrote.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DisplayMarks {
    /// The key each row a live turn showed under one has.
    pub(crate) keys: DisplayKeys,
    /// The run each `agent` call result links.
    pub(crate) subagents: DisplaySubagents,
    /// Who wrote each user message the person did not.
    pub(crate) origins: DisplayOrigins,
    /// Which message each reaction or reply refers to, with its quote.
    pub(crate) about: Vec<(usize, Box<rho_protocol::PromptAbout>)>,
    /// What results showed that the model did not get.
    pub(crate) outputs: DisplayOutputs,
}

impl DisplayMarks {
    /// A prompt is the first row of its save.
    pub(crate) fn prompt(
        origin: Option<MessageOrigin>,
        about: Option<Box<rho_protocol::PromptAbout>>,
    ) -> Self {
        Self {
            origins: origin.into_iter().map(|origin| (0, origin)).collect(),
            about: about.into_iter().map(|about| (0, about)).collect(),
            ..Self::default()
        }
    }
}

pub(super) fn attach_user_marks(
    rows: &mut [StoredDisplayMessage],
    keys: DisplayKeys,
    origins: DisplayOrigins,
    about: Vec<(usize, Box<rho_protocol::PromptAbout>)>,
) {
    for (row, key) in keys {
        match rows.get_mut(row) {
            Some(message) => message.key = Some(key),
            None => {
                tracing::warn!(target: "rho_coding_agent::session::tree", row, "display key names no saved row")
            }
        }
    }
    for (row, origin) in origins {
        match rows.get_mut(row) {
            Some(message) => message.message_origin = Some(origin),
            None => {
                tracing::warn!(target: "rho_coding_agent::session::tree", row, "display origin names no saved row")
            }
        }
    }
    for (row, about) in about {
        match rows.get_mut(row) {
            Some(message) => message.about = Some(about),
            None => {
                tracing::warn!(target: "rho_coding_agent::session::tree", row, "display quote names no saved row")
            }
        }
    }
}

/// What a result of call `call` showed a person that the model did not get,
/// so a replay draws the card the live turn did. It lives beside the display
/// rows, never in a message, so no request, compaction, export or search
/// reads it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShownOutput {
    pub call: String,
    /// How many of the call id's results, through the node that holds this,
    /// are newer than the one it is of, not counting interrupted calls' (see
    /// [`finished_call`]): some providers reuse ids.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub newer: usize,
    /// The unified diff of the files the call changed, whose lines a card
    /// counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<String>,
    /// How many tools a `codemode` script called.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script_calls: Option<u64>,
    /// The whole checklist after a `todo` call that changed single items, as
    /// `{"todos": [...]}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todo: Option<Value>,
    /// What the `ui` calls of a `codemode` script showed, in the order shown.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub surfaces: Vec<Arc<ShownSurface>>,
}

/// What one `ui` call showed: checked A2UI messages, as clients got them.
/// The history holds a script but not the calls it made, so a replay shows
/// these again rather than run it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShownSurface {
    /// The call's id, unique within the session.
    pub call: String,
    /// The surface every message is about.
    pub surface: String,
    pub messages: Vec<Value>,
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}

/// The [`ShownOutput`]s a save adds, in the order their calls finished. Each
/// names its call rather than a row: a step can save a result before the
/// session has seen the call finish, which leaves its output to a later
/// save.
pub type DisplayOutputs = Vec<Arc<ShownOutput>>;

/// The call `message` is a result of, as [`ShownOutput::newer`] counts them:
/// `None` for an interrupted call's too, which never finished.
pub fn finished_call(message: &Message) -> Option<&str> {
    match message {
        Message::ToolResult(result) if !result.is_interrupted() => Some(&result.id),
        _ => None,
    }
}

/// Gives each of `outputs`, which one node saved, to its result among
/// `rows`, those of its branch through that node.
pub(super) fn attach_outputs(
    rows: &mut [(DisplayRowOrigin, StoredDisplayMessage)],
    outputs: &DisplayOutputs,
    mut attached: impl FnMut(&DisplayRowOrigin, usize),
) {
    for (index, output) in outputs.iter().enumerate() {
        let result = rows
            .iter_mut()
            .rev()
            .filter(|(_, row)| finished_call(&row.message) == Some(&output.call))
            .nth(output.newer);
        match result {
            Some((origin, row)) => {
                row.output = Some(Arc::clone(output));
                attached(origin, index)
            }
            // Written by something other than a save; the card replays
            // without it.
            None => {
                tracing::warn!(target: "rho_coding_agent::session::display_marks", call = output.call, "display output names no saved result")
            }
        }
    }
}
