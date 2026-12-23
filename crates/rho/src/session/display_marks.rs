//! What a save marks display rows with besides their messages.

use std::sync::Arc;

use rho_protocol::MessageOrigin;
use rho_providers::model::Message;
use serde::{Deserialize, Serialize};

use super::persistence::StoredDisplayMessage;

/// The key a live turn showed a display row's messages under, saved with
/// the row so its replay gives them the same ids (`session_events`). Opaque
/// to the store.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct MessageKey(String);

impl MessageKey {
    pub(crate) fn new(key: impl Into<String>) -> Self {
        Self(key.into())
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

/// Display rows' [`MessageKey`]s, by the rows' place among those a save
/// adds, in row order. Pairs rather than a map: a node reads through a
/// tagged entry, whose map keys would stay strings.
pub(crate) type DisplayKeys = Vec<(usize, MessageKey)>;

/// The run an `agent` call started, as the session's subagents answer for
/// the call (`SubagentManager::run_started_by`). A save writes it with the
/// call's result, so a replay links the run after they forget it. Opaque
/// to the store.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SubagentLink {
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
pub(crate) type DisplaySubagents = Vec<(usize, SubagentLink)>;

/// Who wrote each display row that is a user message the person did not,
/// by the row's place among those a save adds, in row order.
pub(crate) type DisplayOrigins = Vec<(usize, MessageOrigin)>;

/// What a save marks some of the display rows it adds with, by their place
/// among them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct DisplayMarks {
    /// The key each row a live turn showed under one has.
    pub(crate) keys: DisplayKeys,
    /// The run each `agent` call result links.
    pub(crate) subagents: DisplaySubagents,
    /// Who wrote each user message the person did not.
    pub(crate) origins: DisplayOrigins,
    /// What results showed that the model did not get.
    pub(crate) outputs: DisplayOutputs,
}

/// What call `call`'s result showed a person that the model did not get, so
/// a replay draws the card the live turn did. It lives beside the display
/// rows, never in a message, so no request, compaction, export or search
/// reads it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ShownOutput {
    pub(crate) call: String,
    /// The unified diff of the files the call changed, whose lines a card
    /// counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) diff: Option<String>,
    /// How many tools a `codemode` script called.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) script_calls: Option<u64>,
}

/// The [`ShownOutput`]s a save adds, in the order their calls finished. Each
/// names its call rather than a row: a step can save a result before the
/// session has seen the call finish, which leaves its output to a later
/// save.
pub(crate) type DisplayOutputs = Vec<Arc<ShownOutput>>;

/// Gives each of `outputs`, which one node saved, to the latest of `rows`,
/// those through that node, that is a result of its call and has none yet.
/// Newest first, so calls that reused an id each get their own.
pub(super) fn attach_outputs<'r>(
    rows: impl DoubleEndedIterator<Item = &'r mut StoredDisplayMessage>,
    outputs: &DisplayOutputs,
) {
    let mut unplaced: Vec<_> = outputs.iter().collect();
    for row in rows.rev() {
        if unplaced.is_empty() {
            return;
        }
        let Message::ToolResult(result) = &row.message else {
            continue;
        };
        if row.output.is_some() {
            continue;
        }
        if let Some(at) = unplaced.iter().rposition(|output| output.call == result.id) {
            row.output = Some(Arc::clone(unplaced.remove(at)));
        }
    }
}
