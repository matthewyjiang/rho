use std::{
    collections::{BTreeMap, HashMap},
    fmt, fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    sync::Arc,
};

use rho_protocol::MessageOrigin;
use rho_sdk::{CompactionState, Revision, SessionSnapshot};
use serde::{de::Error as _, Deserialize, Deserializer, Serialize};
use uuid::Uuid;

#[path = "tree_items.rs"]
mod items;
#[path = "tree_restore.rs"]
mod restore;

pub(crate) use items::{RowPrompt, SessionTreeItem, SessionTreeItemContent};

use super::display_marks::attach_outputs;
pub(crate) use super::display_marks::{
    finished_call, DisplayKeys, DisplayMarks, DisplayOrigins, DisplayOutputs, DisplaySubagents,
    MessageKey, ShownOutput, ShownSurface, SubagentLink,
};
use super::display_rows::{DisplayRowFormat, StoredDisplayRow};
use super::persistence::{
    parse_timestamp, session_id_from_path, validate_session_version, PersistedSessionState,
    SessionEntry, StoredDisplayMessage, SESSION_VERSION,
};
use super::settled_turn::{SettledTurn, TurnEnd, TurnMark};
use super::snapshot_delta::StoredSnapshotDelta;
use super::{SessionEngine, SessionIndexRecord, SessionOrigin, SessionSummary, SessionTarget};
use crate::display_transcript::{DisplayRow, DisplayTranscript, COMPACTION_TITLE};

/// Where a projected display row was saved: row `row` of node `node`, a
/// compaction node's rows following its saved rows. Unique to one insertion
/// even when the same text is saved twice, and the same on every load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DisplayRowOrigin {
    pub(crate) node: NodeId,
    pub(crate) row: usize,
}

/// A display message a load replays, with where and when it was saved;
/// `None` for rows the load adds, such as placeholders for interrupted tool
/// calls.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ProjectedMessage {
    pub(crate) origin: Option<DisplayRowOrigin>,
    pub(crate) message: rho_providers::model::Message,
    /// When the row was saved, in unix milliseconds, to the second: the
    /// session file keeps seconds. `None` when its timestamp does not read.
    pub(crate) saved_at: Option<u64>,
    /// The key a live turn showed it under; `None` for rows saved without
    /// one, as by rho before keys, or by commands.
    pub(crate) key: Option<MessageKey>,
    /// How the turn whose final save holds the row ended; `None` for rows
    /// any other save holds, and for rows the load adds.
    pub(crate) turn_end: Option<TurnEnd>,
    /// Whether a turn saved the row: not one added between turns, as a
    /// shell command's output, nor one an older rho saved without saying.
    pub(crate) in_turn: bool,
    /// The subagent the `agent` call whose result this row is started, as
    /// saved with the row; `None` for any other row, and for one saved
    /// before subagents were.
    pub(crate) subagent: Option<SubagentLink>,
    /// Who wrote the row, a user message, when the person did not, as
    /// saved with it; `None` for any other row, and for one saved before
    /// origins were.
    pub(crate) message_origin: Option<MessageOrigin>,
    /// What the row, a tool result, showed that the model did not get, as
    /// saved for it; `None` for one that showed no more, and for one saved
    /// before outputs were.
    pub(crate) output: Option<Arc<ShownOutput>>,
    /// How the turn the row closes ended; `None` for a row that is not its
    /// turn's last, and for a turn an older rho left without an end.
    pub(crate) settled: Option<SettledTurn>,
}

/// Stable identity for one durable state in a session tree.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub(crate) struct NodeId(String);

impl NodeId {
    pub(crate) fn new() -> Self {
        Self(Uuid::new_v4().to_string())
    }

    pub(crate) fn from_string(id: impl Into<String>) -> anyhow::Result<Self> {
        let id = id.into();
        if id.is_empty() || id.trim() != id {
            anyhow::bail!("session node id cannot be empty or contain outer whitespace");
        }
        if id.len() > 128 {
            anyhow::bail!("session node id cannot exceed 128 bytes");
        }
        Ok(Self(id))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for NodeId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let id = String::deserialize(deserializer)?;
        Self::from_string(id).map_err(D::Error::custom)
    }
}

impl fmt::Display for NodeId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SessionNodeKind {
    Commit,
    Compaction,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum StoredStateTransition {
    Snapshot { snapshot: Box<SessionSnapshot> },
    SnapshotDelta { delta: Box<StoredSnapshotDelta> },
}

impl StoredStateTransition {
    /// Model messages this record stores itself, which `StoredDisplayRow::Model`
    /// indexes: a delta's appended history or a snapshot's full history.
    pub(crate) fn model_messages(&self) -> &[rho_providers::model::Message] {
        match self {
            Self::Snapshot { snapshot } => snapshot.history(),
            Self::SnapshotDelta { delta } => delta.appended_history(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StoredCompactionFacts {
    pub(crate) previous_messages: usize,
    pub(crate) current_messages: usize,
    pub(crate) previous_tokens: u64,
    pub(crate) current_tokens: u64,
    pub(crate) cost_usd_micros: Option<u64>,
    /// What a handoff moved the session between; `None` for a compaction
    /// that kept the model. An older rho ignores it and shows a compaction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) handoff: Option<rho_protocol::ContextHandoff>,
    /// The agent's instructions the session runs on from here, when this
    /// compaction moved it to them (see `session/instructions.rs`). An older
    /// rho ignores them and runs on the header's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) instructions: Option<crate::agent::PromptPolicy>,
    /// Whether Rho compacted the quiet session by itself, which is no
    /// activity of it ([`SessionNode::active_at`]). An older rho ignores it
    /// and counts it as one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) quiet: bool,
}

impl StoredCompactionFacts {
    /// The counts clients get for this compaction.
    pub(crate) fn counts(&self) -> rho_protocol::CompactionCounts {
        rho_protocol::CompactionCounts {
            previous_messages: self.previous_messages as u64,
            current_messages: self.current_messages as u64,
            previous_tokens: self.previous_tokens,
            current_tokens: self.current_tokens,
            cost_usd_micros: self.cost_usd_micros,
        }
    }
}

/// One tree node record. `D` is the display row type: stored rows as read
/// from or written to disk, or rows resolved to full messages once loaded.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct SessionNode<D = StoredDisplayRow> {
    pub(crate) id: NodeId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) parent_id: Option<NodeId>,
    pub(crate) timestamp: String,
    pub(crate) kind: SessionNodeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) compaction_facts: Option<StoredCompactionFacts>,
    pub(crate) transition: StoredStateTransition,
    /// Display rows: stored rows may reference `transition` messages (see
    /// `display_rows`); loaded rows are full messages.
    /// `Vec::new` instead of `default` keeps serde from bounding `D: Default`.
    #[serde(default = "Vec::new")]
    pub(crate) display_messages: Vec<D>,
    /// The [`MessageKey`] of each display row a live turn showed under one,
    /// by row. Rho before keys ignores the field.
    /// Read into [`StoredDisplayMessage::key`] when the node loads.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) display_keys: DisplayKeys,
    /// The subagent each display row that is an `agent` call's result
    /// links, by row. Rho before them ignores the field.
    /// Read into [`StoredDisplayMessage::subagent`] when the node loads.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) display_subagents: DisplaySubagents,
    /// Who wrote each display row that is a user message the person did
    /// not, by row. Rho before them ignores the field.
    /// Read into [`StoredDisplayMessage::message_origin`] when the node
    /// loads.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) display_origins: DisplayOrigins,
    /// What tool results in this node's display rows, or in an earlier
    /// node's, showed that the model did not get. Rho before them ignores
    /// the field. Read into [`StoredDisplayMessage::output`] when a branch's
    /// rows are projected.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) display_outputs: DisplayOutputs,
    /// The save's place in its turn, and how that ended.
    #[serde(flatten)]
    pub(crate) turn: TurnMark,
}

/// A node whose display rows are full messages.
pub(crate) type LoadedNode = SessionNode<StoredDisplayMessage>;

impl SessionNode {
    /// When the session was active, as this save says; `None` when it says
    /// nothing of that.
    pub(super) fn active_at(&self) -> Option<&str> {
        let quiet = self
            .compaction_facts
            .as_ref()
            .is_some_and(|facts| facts.quiet);
        (!quiet).then_some(self.timestamp.as_str())
    }

    /// Resolves stored rows against this node's own transition; `format`
    /// comes from the file header.
    pub(crate) fn resolve_display(self, format: DisplayRowFormat) -> anyhow::Result<LoadedNode> {
        let mut display_messages = StoredDisplayRow::resolve(
            self.display_messages,
            self.transition.model_messages(),
            format,
            &self.timestamp,
            self.id.as_str(),
        )?;
        for (row, key) in self.display_keys {
            match display_messages.get_mut(row) {
                Some(message) => message.key = Some(key),
                // Written by something other than a save; the row replays
                // unkeyed.
                None => tracing::warn!(row, "display key names no saved row"),
            }
        }
        for (row, subagent) in self.display_subagents {
            match display_messages.get_mut(row) {
                Some(message) => message.subagent = Some(subagent),
                // Written by something other than a save; the row replays
                // without it.
                None => tracing::warn!(row, "display subagent names no saved row"),
            }
        }
        for (row, origin) in self.display_origins {
            match display_messages.get_mut(row) {
                Some(message) => message.message_origin = Some(origin),
                // Written by something other than a save; the row replays
                // without it.
                None => tracing::warn!(row, "display origin names no saved row"),
            }
        }
        Ok(SessionNode {
            id: self.id,
            parent_id: self.parent_id,
            timestamp: self.timestamp,
            kind: self.kind,
            compaction_facts: self.compaction_facts,
            transition: self.transition,
            display_messages,
            display_keys: DisplayKeys::new(),
            display_subagents: DisplaySubagents::new(),
            display_origins: DisplayOrigins::new(),
            display_outputs: self.display_outputs,
            turn: self.turn,
        })
    }
}

/// Compact facts kept on every node so picker labels and tree checks do not
/// need a full `PersistedSessionState` prefix.
#[derive(Clone, Debug)]
pub(crate) struct NodeFacts {
    pub(crate) revision: Revision,
    pub(crate) model_len: usize,
    pub(crate) compaction: CompactionState,
}

impl NodeFacts {
    fn from_state(state: &PersistedSessionState) -> Self {
        Self {
            revision: state.revision,
            model_len: state.model.len(),
            compaction: state.compaction.clone(),
        }
    }
}

/// A node in the loaded tree: its record with display rows resolved, plus
/// the state facts derived while inserting it.
#[derive(Clone, Debug)]
pub(crate) struct RestoredNode {
    record: LoadedNode,
    facts: NodeFacts,
}

impl RestoredNode {
    pub(crate) fn id(&self) -> &NodeId {
        &self.record.id
    }

    pub(crate) fn parent_id(&self) -> Option<&NodeId> {
        self.record.parent_id.as_ref()
    }

    pub(crate) fn kind(&self) -> SessionNodeKind {
        self.record.kind
    }

    pub(crate) fn timestamp(&self) -> &str {
        &self.record.timestamp
    }

    pub(crate) fn display_messages(&self) -> &[StoredDisplayMessage] {
        &self.record.display_messages
    }

    pub(crate) fn turn_end(&self) -> Option<TurnEnd> {
        self.record.turn.turn_end
    }

    pub(super) fn turn(&self) -> &TurnMark {
        &self.record.turn
    }

    pub(crate) fn revision(&self) -> Revision {
        self.facts.revision
    }

    pub(super) fn facts(&self) -> &NodeFacts {
        &self.facts
    }

    pub(super) fn transition(&self) -> &StoredStateTransition {
        &self.record.transition
    }

    pub(super) fn compaction_facts(&self) -> Option<&StoredCompactionFacts> {
        self.record.compaction_facts.as_ref()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SessionTreeFacts {
    pub(crate) node_count: usize,
    pub(crate) branch_count: usize,
    pub(crate) active_leaf_id: Option<NodeId>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct SessionTree {
    nodes: HashMap<NodeId, RestoredNode>,
    children: HashMap<NodeId, Vec<NodeId>>,
    order: Vec<NodeId>,
    active_leaf_id: Option<NodeId>,
    session_id: Option<String>,
    cwd: Option<PathBuf>,
    origin: Option<SessionOrigin>,
    parent_session: Option<SessionTarget>,
    /// The header's `agent_id`: the agent the session runs as.
    agent: Option<String>,
    started_by: Option<String>,
    /// The runtime the header names ([`SessionEngine::runtime`]).
    runtime: Option<rho_protocol::AgentRuntime>,
    created_at: Option<u64>,
    updated_at: Option<u64>,
    version: Option<u32>,
    /// Cached count of parent nodes with more than one child, maintained in
    /// `insert_restored_node` so `facts()` avoids scanning every child list.
    branch_count: usize,
    /// Full state for `active_leaf_id` only. Other nodes reconstruct on demand.
    /// `None` while `active_replay` holds the leaf's pending state.
    active_state: Option<PersistedSessionState>,
    /// Sequential delta replay, during load and across saves. Load, `set_leaf`,
    /// or a full-snapshot node materializes it; readers copy it via `state_for`.
    /// At most one of `active_state` and `active_replay` is set.
    active_replay: Option<restore::ReplayState>,
}

impl SessionTree {
    pub(crate) fn load(path: &Path) -> anyhow::Result<Self> {
        Self::load_with_entry_visitor(path, |_| Ok(()))
    }

    fn observe_timestamp(&mut self, timestamp: u64) {
        self.updated_at = Some(self.updated_at.map_or(timestamp, |u| u.max(timestamp)));
    }

    pub(super) fn load_with_entry_visitor(
        path: &Path,
        visit: impl FnMut(&SessionEntry) -> anyhow::Result<()>,
    ) -> anyhow::Result<Self> {
        let file = fs::File::open(path)?;
        Self::read(
            BufReader::new(file),
            session_id_from_path(path).as_deref(),
            visit,
        )
    }

    pub(super) fn read(
        mut reader: impl BufRead,
        expected_session_id: Option<&str>,
        mut visit: impl FnMut(&SessionEntry) -> anyhow::Result<()>,
    ) -> anyhow::Result<Self> {
        let mut tree = Self::default();
        // Bytes: a save cut off within a character is no text yet.
        let mut line = Vec::new();

        loop {
            line.clear();
            if reader.read_until(b'\n', &mut line)? == 0 {
                break;
            }
            if line.trim_ascii().is_empty() {
                continue;
            }
            let terminated = line.ends_with(b"\n");
            let entry = match serde_json::from_slice::<SessionEntry>(&line) {
                Ok(entry) => entry,
                Err(error) if !terminated && error.is_eof() => break,
                Err(error) => return Err(error.into()),
            };
            visit(&entry)?;
            tree.apply_entry(entry, expected_session_id)?;
        }
        tree.ensure_active_state()?;
        tree.validate_active_leaf()?;
        Ok(tree)
    }

    pub(super) fn export_times(
        &self,
        stamp: impl FnOnce() -> Option<u64>,
        modified: Option<u64>,
    ) -> (u64, u64) {
        let updated = self
            .updated_at
            .filter(|time| *time != 0)
            .or(modified)
            .unwrap_or_default();
        let created = self
            .created_at
            .or_else(stamp)
            .filter(|time| *time != 0)
            .unwrap_or(updated);
        (created, updated)
    }

    pub(crate) fn active_leaf_id(&self) -> Option<&NodeId> {
        self.active_leaf_id.as_ref()
    }

    /// Materialized state of the active leaf, as after [`Self::load`]. A saved
    /// delta node leaves it pending; cached-tree readers use
    /// [`Self::state_for`] instead.
    pub(crate) fn active_state(&self) -> Option<&PersistedSessionState> {
        debug_assert!(
            self.active_replay.is_none(),
            "active_state() read on a pending replay; use state_for, or ensure_active_state on an owned tree"
        );
        self.active_state.as_ref()
    }

    pub(crate) fn node(&self, id: &NodeId) -> Option<&RestoredNode> {
        self.nodes.get(id)
    }

    /// Metadata `key` from the most recently written node, whichever leaf is
    /// active. Selecting an older node writes no node, so session-scoped values
    /// saved with every snapshot survive tree navigation.
    pub(crate) fn newest_node_metadata(&self, key: &str) -> Option<&str> {
        self.newest_metadata()?.get(key).map(String::as_str)
    }

    /// Every key [`Self::newest_node_metadata`] reads, as the newest node
    /// saved them; `None` for a file with no node.
    pub(super) fn newest_metadata(&self) -> Option<&BTreeMap<String, String>> {
        let node = self.order.last().and_then(|id| self.nodes.get(id))?;
        Some(match node.transition() {
            StoredStateTransition::Snapshot { snapshot } => snapshot.metadata(),
            StoredStateTransition::SnapshotDelta { delta } => delta.metadata(),
        })
    }

    /// The nodes saved right after node `id`, on every branch.
    pub(crate) fn children(&self, id: &NodeId) -> &[NodeId] {
        self.children.get(id).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn nodes_in_storage_order(&self) -> impl Iterator<Item = &RestoredNode> {
        self.order.iter().filter_map(|id| self.nodes.get(id))
    }

    pub(crate) fn active_path(&self) -> anyhow::Result<Vec<&RestoredNode>> {
        let Some(id) = self.active_leaf_id.as_ref() else {
            return Ok(Vec::new());
        };
        self.path_to(id)
    }

    /// The ids of [`Self::active_path`]'s nodes, from the root to the leaf.
    pub(crate) fn active_path_ids(&self) -> anyhow::Result<Vec<NodeId>> {
        Ok(self
            .active_path()?
            .into_iter()
            .map(|node| node.id().clone())
            .collect())
    }

    pub(crate) fn path_to(&self, target_id: &NodeId) -> anyhow::Result<Vec<&RestoredNode>> {
        let mut id = target_id;
        let mut path = Vec::new();
        loop {
            let node = self
                .nodes
                .get(id)
                .ok_or_else(|| anyhow::anyhow!("session tree is missing node '{id}'"))?;
            // The path has every node already, so this one is a repeat.
            if path.len() == self.nodes.len() {
                anyhow::bail!("session tree contains a cycle at node '{id}'");
            }
            path.push(node);
            let Some(parent_id) = node.parent_id() else {
                break;
            };
            id = parent_id;
        }
        path.reverse();
        Ok(path)
    }

    pub(crate) fn projected_display(
        &self,
        target_id: &NodeId,
    ) -> anyhow::Result<Vec<StoredDisplayMessage>> {
        Ok(self
            .projected_display_rows(target_id)?
            .into_iter()
            .map(|(_, row)| row)
            .collect())
    }

    /// [`Self::projected_display`] with the place each row was saved.
    pub(crate) fn projected_display_rows(
        &self,
        target_id: &NodeId,
    ) -> anyhow::Result<Vec<(DisplayRowOrigin, StoredDisplayMessage)>> {
        let mut display = Vec::new();
        for node in self.path_to(target_id)? {
            let origin = |row| DisplayRowOrigin {
                node: node.id().clone(),
                row,
            };
            display.extend(
                node.display_messages()
                    .iter()
                    .enumerate()
                    .map(|(row, message)| (origin(row), message.clone())),
            );
            attach_outputs(&mut display, &node.record.display_outputs);
            if node.kind() == SessionNodeKind::Compaction {
                let row = match node.compaction_facts() {
                    Some(facts) => match &facts.handoff {
                        Some(handoff) => DisplayRow::Handoff {
                            counts: facts.counts(),
                            handoff: handoff.clone(),
                        },
                        None => DisplayRow::Compaction(facts.counts()),
                    },
                    // A node saved before compactions kept their facts has
                    // too few counts for a compaction row: a notice says
                    // what it knows.
                    None => DisplayRow::Notice(
                        match (
                            node.facts().compaction.last_previous_tokens(),
                            node.facts().compaction.last_current_tokens(),
                        ) {
                            (Some(previous), Some(current)) => format!(
                                "{COMPACTION_TITLE}\n{previous} → {current} estimated tokens"
                            ),
                            _ => COMPACTION_TITLE.to_owned(),
                        },
                    ),
                };
                let updated = node
                    .compaction_facts()
                    .and_then(|facts| facts.instructions.as_ref())
                    .map(|_| DisplayRow::InstructionsUpdated);
                let first = node.display_messages().len();
                display.extend(
                    [row]
                        .into_iter()
                        .chain(updated)
                        .enumerate()
                        .map(|(index, row)| {
                            (
                                origin(first + index),
                                StoredDisplayMessage::new(
                                    node.record.timestamp.clone(),
                                    DisplayTranscript(vec![row]).display_message(),
                                ),
                            )
                        }),
                );
            }
        }
        Ok(display)
    }

    pub(crate) fn facts(&self) -> SessionTreeFacts {
        SessionTreeFacts {
            node_count: self.nodes.len(),
            branch_count: self.branch_count,
            active_leaf_id: self.active_leaf_id.clone(),
        }
    }

    pub(crate) fn effective_format_version(&self) -> u32 {
        self.version.unwrap_or(SESSION_VERSION)
    }

    /// Records that the file's header now declares `version`, once it was
    /// rewritten so.
    pub(super) fn set_version(&mut self, version: u32) {
        self.version = Some(version);
    }

    /// The latest handoff on the active branch, which says what runs the
    /// session's turns from it on; `None` when no handoff there.
    pub(super) fn latest_handoff(&self) -> anyhow::Result<Option<&rho_protocol::ContextHandoff>> {
        Ok(latest_handoff_on(self.active_path()?))
    }

    /// The runtime the file names for the session's turns: the one the
    /// latest handoff moved them to, else the header's.
    fn named_runtime(&self) -> anyhow::Result<Option<rho_protocol::AgentRuntime>> {
        let moved = self.latest_handoff()?.map(|handoff| handoff.to.runtime);
        Ok(moved.or(self.runtime))
    }

    /// The runtime that runs the session's turns: the one its file names,
    /// else its agent's. Not for a single run's file, whose status names it
    /// ([`SessionEngine::Acp`]).
    pub(super) fn runtime(&self) -> anyhow::Result<rho_protocol::AgentRuntime> {
        let agent = || crate::agent::session_engine(self.agent.as_deref()).into();
        Ok(self.named_runtime()?.unwrap_or_else(agent))
    }

    /// As [`Self::latest_handoff`], for the conversation at `target_id`.
    pub(crate) fn latest_handoff_at(
        &self,
        target_id: &NodeId,
    ) -> anyhow::Result<Option<&rho_protocol::ContextHandoff>> {
        Ok(latest_handoff_on(self.path_to(target_id)?))
    }

    /// [`Self::latest_handoff`] with the node that records it.
    pub(super) fn latest_handoff_node(
        &self,
    ) -> anyhow::Result<Option<(&RestoredNode, &rho_protocol::ContextHandoff)>> {
        Ok(latest_handoff_node_on(self.active_path()?))
    }

    /// Row encoding for nodes in this file. The header version fixes it, so
    /// resuming an older file keeps it readable by older binaries.
    pub(crate) fn display_row_format(&self) -> DisplayRowFormat {
        DisplayRowFormat::for_version(self.effective_format_version())
    }

    pub(crate) fn apply_explicit_node(&mut self, node: SessionNode) -> anyhow::Result<()> {
        self.require_header("node")?;
        if let Some(ts) = node.active_at().and_then(parse_timestamp) {
            self.observe_timestamp(ts);
        }
        // A delta node leaves its state as a pending replay: materializing
        // here would deep-copy the whole history on every save.
        self.insert_explicit_node(node)
    }

    pub(crate) fn apply_set_leaf(
        &mut self,
        target_id: NodeId,
        timestamp_str: &str,
    ) -> anyhow::Result<()> {
        self.require_header("set_leaf")?;
        if let Some(ts) = parse_timestamp(timestamp_str) {
            self.observe_timestamp(ts);
        }
        self.set_active_leaf(target_id)
    }

    /// The index record of a file whose header is valid but predates the tree
    /// format: its header facts with no transcript. Indexing it lets id
    /// lookups find the file, so opening it fails with [`PreTreeSession`]
    /// instead of reporting no such session; pickers skip it as empty.
    ///
    /// [`PreTreeSession`]: super::persistence::PreTreeSession
    pub(super) fn pre_tree_summary_record(
        path: &Path,
        fallback_cwd: &Path,
    ) -> anyhow::Result<SessionIndexRecord> {
        let stats = super::persistence::session_file_stats(path);
        let header = BufReader::new(fs::File::open(path)?)
            .lines()
            .next()
            .transpose()?
            .ok_or_else(|| anyhow::anyhow!("session file is empty"))?;
        let SessionEntry::Session {
            version,
            id,
            timestamp,
            cwd,
            agent_id,
            origin,
            parent_session,
            started_by,
            engine,
            ..
        } = serde_json::from_str(&header)?
        else {
            anyhow::bail!("session file does not start with session metadata");
        };
        let tree = Self {
            session_id: Some(id),
            cwd: Some(cwd),
            origin,
            parent_session,
            agent: agent_id,
            started_by,
            runtime: engine.as_ref().and_then(SessionEngine::runtime),
            created_at: parse_timestamp(&timestamp),
            version: Some(version),
            ..Self::default()
        };
        tree.summary_record_at(path, fallback_cwd, stats)
    }

    /// The index record of this tree, whose session just saved it to `path`.
    pub(crate) fn summary_record(
        &self,
        path: &Path,
        fallback_cwd: &Path,
    ) -> anyhow::Result<SessionIndexRecord> {
        let stats = super::persistence::session_file_stats(path);
        self.summary_record_at(path, fallback_cwd, stats)
    }

    /// The index record of this tree, read from `path` when the file's size
    /// and modification time were `stats`.
    pub(super) fn summary_record_at(
        &self,
        path: &Path,
        fallback_cwd: &Path,
        (file_size, file_mtime): (Option<i64>, Option<i64>),
    ) -> anyhow::Result<SessionIndexRecord> {
        let id = session_id_from_path(path)
            .or_else(|| self.session_id.clone())
            .ok_or_else(|| anyhow::anyhow!("session file has invalid name: {}", path.display()))?;
        let (created_at, updated_at) = self.export_times(
            || super::persistence::timestamp_from_filename(path),
            file_mtime.map(|mtime| mtime as u64),
        );

        let (message_count, first_user_message, last_user_message) =
            if let Some(display) = self.active_display() {
                let first = display.iter().find_map(|entry| entry.user_text());
                let last = display.iter().rev().find_map(|entry| entry.user_text());
                (display.len() as u64, first, last)
            } else {
                (0, None, None)
            };

        let facts = self.facts();
        Ok(SessionIndexRecord {
            summary: SessionSummary {
                id,
                path: path.to_path_buf(),
                cwd: self
                    .cwd
                    .clone()
                    .unwrap_or_else(|| fallback_cwd.to_path_buf()),
                created_at,
                updated_at,
                message_count,
                title: None,
                first_user_message,
                last_user_message,
                added_dirs: crate::added_dirs::saved_dirs(
                    self.newest_node_metadata(crate::added_dirs::METADATA_KEY),
                ),
                origin: self.origin,
                agent: self.agent.clone(),
                started_by: self.started_by.clone(),
                runs_on: self.named_runtime()?,
                mark: None,
            },
            file_size,
            file_mtime,
            node_count: facts.node_count as u64,
            branch_count: facts.branch_count as u64,
            active_leaf_id: facts.active_leaf_id.map(|id| id.to_string()),
            effective_format_version: self.effective_format_version(),
            parent_session: self.parent_session.clone(),
        })
    }

    fn apply_entry(
        &mut self,
        entry: SessionEntry,
        expected_session_id: Option<&str>,
    ) -> anyhow::Result<()> {
        if let Some(ts) = entry.active_at().and_then(parse_timestamp) {
            self.observe_timestamp(ts);
        }
        match entry {
            SessionEntry::Session {
                version,
                id,
                cwd,
                timestamp,
                agent_id,
                origin,
                parent_session,
                started_by,
                engine,
                ..
            } => {
                validate_session_version(version, Path::new("session"))?;
                if let Some(expected) = expected_session_id {
                    if expected != id {
                        anyhow::bail!(
                            "session header id '{id}' does not match file session id '{expected}'"
                        );
                    }
                }
                if self.session_id.replace(id).is_some() {
                    anyhow::bail!("session log contains more than one session header");
                }
                self.version = Some(version);
                self.cwd = Some(cwd);
                self.origin = origin;
                self.parent_session = parent_session;
                self.agent = agent_id;
                self.started_by = started_by;
                self.runtime = engine.as_ref().and_then(SessionEngine::runtime);
                if let Some(created) = parse_timestamp(&timestamp) {
                    self.created_at = Some(created);
                }
            }
            SessionEntry::Node { node } => {
                self.require_header("node")?;
                self.insert_explicit_node(node)?;
            }
            SessionEntry::SetLeaf { target_id, .. } => {
                self.require_header("set_leaf")?;
                self.set_active_leaf(target_id)?;
            }
        }
        Ok(())
    }

    fn require_header(&self, record: &str) -> anyhow::Result<()> {
        if self.version.is_none() {
            anyhow::bail!("{record} record appears before the session header");
        }
        Ok(())
    }

    fn state_from_snapshot(
        &self,
        snapshot: SessionSnapshot,
        display_messages: &[StoredDisplayMessage],
    ) -> anyhow::Result<PersistedSessionState> {
        let session_id = self
            .session_id
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("state node appears before the session header"))?;
        if snapshot.session_id().as_str() != session_id {
            anyhow::bail!(
                "node snapshot session id '{}' does not match session id '{}'",
                snapshot.session_id(),
                session_id
            );
        }
        Ok(PersistedSessionState {
            model: snapshot.history().to_vec(),
            display: display_messages.to_vec(),
            revision: snapshot.revision(),
            compaction: snapshot.compaction().clone(),
            snapshot: Some(snapshot),
        })
    }

    fn insert_restored_node(
        &mut self,
        node: LoadedNode,
        state: PersistedSessionState,
    ) -> anyhow::Result<()> {
        self.insert_node(node, NodeFacts::from_state(&state))?;
        self.active_state = Some(state);
        self.active_replay = None;
        Ok(())
    }

    fn insert_node(&mut self, node: LoadedNode, facts: NodeFacts) -> anyhow::Result<()> {
        if self.nodes.contains_key(&node.id) {
            anyhow::bail!("duplicate session node id '{}'", node.id);
        }
        if let Some(parent_id) = &node.parent_id {
            if !self.nodes.contains_key(parent_id) {
                anyhow::bail!("node '{}' names missing parent '{parent_id}'", node.id);
            }
            let children = self.children.entry(parent_id.clone()).or_default();
            // A parent crosses from single-child to multi-child exactly once.
            if children.len() == 1 {
                self.branch_count += 1;
            }
            children.push(node.id.clone());
        }
        let id = node.id.clone();
        self.order.push(id.clone());
        self.nodes.insert(
            id.clone(),
            RestoredNode {
                record: node,
                facts,
            },
        );
        self.active_leaf_id = Some(id);
        Ok(())
    }

    fn set_active_leaf(&mut self, target_id: NodeId) -> anyhow::Result<()> {
        if !self.nodes.contains_key(&target_id) {
            anyhow::bail!("active leaf names missing node '{target_id}'");
        }
        if self.active_leaf_id.as_ref() != Some(&target_id) {
            self.active_leaf_id = Some(target_id);
            self.active_state = None;
            self.active_replay = None;
        }
        Ok(())
    }

    fn validate_active_leaf(&self) -> anyhow::Result<()> {
        match (&self.active_leaf_id, &self.active_state) {
            (Some(active), Some(_)) => {
                if !self.nodes.contains_key(active) {
                    anyhow::bail!("active leaf names missing node '{active}'");
                }
                Ok(())
            }
            (None, None) => Ok(()),
            (Some(active), None) => {
                anyhow::bail!("active leaf '{active}' has no materialized state")
            }
            (None, Some(_)) => anyhow::bail!("materialized state exists without an active leaf"),
        }
    }
}

/// The latest handoff among `path`'s nodes, root first.
fn latest_handoff_on(path: Vec<&RestoredNode>) -> Option<&rho_protocol::ContextHandoff> {
    latest_handoff_node_on(path).map(|(_, handoff)| handoff)
}

/// The last node along `path` that records a handoff, with that handoff.
fn latest_handoff_node_on(
    path: Vec<&RestoredNode>,
) -> Option<(&RestoredNode, &rho_protocol::ContextHandoff)> {
    path.into_iter()
        .rev()
        .find_map(|node| Some((node, node.compaction_facts()?.handoff.as_ref()?)))
}
