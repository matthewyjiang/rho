use std::{borrow::Cow, collections::HashSet};

use rho_providers::model::Message;
use rho_sdk::SessionSnapshot;

use super::super::{
    snapshot_delta::{SnapshotDeltaBase, SnapshotReplay},
    snapshot_refs::{self, HistoryRun},
};

use super::{
    LoadedNode, NodeId, PersistedSessionState, SessionNode, SessionNodeKind, StoredDisplayMessage,
    StoredSnapshotDelta, StoredStateTransition,
};

#[cfg(test)]
#[path = "tree_replay_tests.rs"]
mod tests;

#[derive(Clone, Debug)]
pub(super) struct ReplayState {
    snapshot: SnapshotReplay,
    display: Vec<StoredDisplayMessage>,
}

/// What the active state keeps of `node`'s display rows.
fn shown(node: &LoadedNode) -> impl Iterator<Item = StoredDisplayMessage> + '_ {
    node.shown_rows().map(|(_, row)| row.clone())
}

impl StoredStateTransition {
    fn restored_snapshot(&self) -> anyhow::Result<&SessionSnapshot> {
        match self {
            Self::Snapshot { snapshot } => Ok(snapshot),
            Self::SnapshotRefs(checkpoint) => checkpoint
                .resolved
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("unresolved snapshot references")),
            Self::SnapshotDelta { .. } => anyhow::bail!("expected a checkpoint, found a delta"),
        }
    }
}

impl super::SessionTree {
    pub(super) fn insert_explicit_node(&mut self, mut node: SessionNode) -> anyhow::Result<()> {
        if node.kind == SessionNodeKind::Commit && node.compaction_facts.is_some() {
            anyhow::bail!("commit node '{}' cannot store compaction facts", node.id);
        }
        if node.parent_id.is_none() && !self.nodes.is_empty() {
            anyhow::bail!("session node '{}' creates a disconnected root", node.id);
        }
        // Before display rows and the active state copy the node's messages.
        self.share_with_parent(&mut node)?;
        let node = node.resolve_display(self.display_row_format())?;
        let state = match (&node.parent_id, &node.transition) {
            (None, StoredStateTransition::Snapshot { snapshot }) => {
                if node.kind == SessionNodeKind::Compaction {
                    anyhow::bail!("root node '{}' cannot be a compaction", node.id);
                }
                self.state_from_snapshot(snapshot.as_ref().clone(), shown(&node).collect())?
            }
            (None, StoredStateTransition::SnapshotRefs(_)) => anyhow::bail!(
                "snapshot references on '{}' require an earlier parent",
                node.id
            ),
            (None, StoredStateTransition::SnapshotDelta { .. }) => {
                anyhow::bail!("root node '{}' cannot store a snapshot delta", node.id)
            }
            (Some(parent_id), StoredStateTransition::SnapshotDelta { delta }) => {
                let (facts, replay) = self.replay_delta(&node, parent_id, delta)?;
                self.insert_node(node, facts)?;
                self.active_state = None;
                self.active_replay = Some(replay);
                return Ok(());
            }
            (Some(parent_id), transition) => {
                self.ensure_active_state()?;
                let parent_facts = self
                    .nodes
                    .get(parent_id)
                    .ok_or_else(|| {
                        anyhow::anyhow!("node '{}' names missing parent '{parent_id}'", node.id)
                    })?
                    .facts()
                    .clone();
                let snapshot = transition.restored_snapshot()?.clone();
                let state_changed = snapshot != *self.parent_snapshot(parent_id)?;
                if state_changed && snapshot.revision() <= parent_facts.revision {
                    anyhow::bail!(
                        "node '{}' changed state without advancing parent revision {}",
                        node.id,
                        parent_facts.revision
                    );
                }
                let compaction_changed = snapshot.compaction() != &parent_facts.compaction;
                if compaction_changed != (node.kind == SessionNodeKind::Compaction) {
                    anyhow::bail!(
                        "node '{}' kind does not match its compaction state transition",
                        node.id
                    );
                }
                let mut state = self.state_from_snapshot(snapshot, Vec::new())?;
                state.display = self.display_from_parent(parent_id)?;
                state.display.extend(shown(&node));
                state
            }
        };
        self.insert_restored_node(node, state)
    }

    /// Lets `node` share the memory of what it repeats from its parent. Read
    /// from the file, it holds a copy of its own; in a live save its messages
    /// mostly share already.
    fn share_with_parent(&mut self, node: &mut SessionNode) -> anyhow::Result<()> {
        let Some(parent_id) = &node.parent_id else {
            return Ok(());
        };
        let Some(parent) = self.nodes.get(parent_id) else {
            return Ok(());
        };
        match (&mut node.transition, parent.transition()) {
            (
                StoredStateTransition::SnapshotDelta { delta },
                StoredStateTransition::SnapshotDelta { delta: earlier },
            ) => delta.share_metadata(earlier),
            (StoredStateTransition::SnapshotDelta { delta }, earlier) => {
                delta.inherit_snapshot(earlier.restored_snapshot()?)
            }
            (StoredStateTransition::SnapshotRefs(checkpoint), _) => {
                checkpoint.resolved = Some(self.expand_checkpoint(
                    parent_id,
                    &checkpoint.snapshot,
                    checkpoint.history_len,
                    &checkpoint.runs,
                )?);
            }
            (StoredStateTransition::Snapshot { snapshot }, _) => {
                self.ensure_active_state()?;
                let earlier = self.parent_snapshot(parent_id)?;
                let history = matching_messages(snapshot.history(), earlier.history())
                    .map(|(message, index)| {
                        index.map_or(message, |i| &earlier.history()[i]).clone()
                    })
                    .collect();
                **snapshot = SnapshotReplay::new(snapshot, history).into_snapshot();
            }
        }
        Ok(())
    }

    fn expand_checkpoint(
        &self,
        parent: &NodeId,
        snapshot: &SessionSnapshot,
        history_len: usize,
        runs: &[HistoryRun],
    ) -> anyhow::Result<SessionSnapshot> {
        // On a straight line ending at the parent every prior node is an
        // ancestor. A rewind can create the first branch, so check the tip too.
        let linear = self.branch_count == 0 && self.order.last() == Some(parent);
        let ancestors = if linear {
            None
        } else {
            Some(
                self.path_to(parent)?
                    .into_iter()
                    .map(|node| node.id())
                    .collect::<HashSet<_>>(),
            )
        };
        snapshot_refs::expand(snapshot, history_len, runs, |id| {
            let source = self
                .node(id)
                .filter(|_| ancestors.as_ref().is_none_or(|path| path.contains(id)))
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "snapshot source '{id}' is missing or not an ancestor of this checkpoint"
                    )
                })?;
            Ok(source.transition().model_messages().to_vec())
        })
    }

    /// Keep one growable history during JSONL replay and across saves instead
    /// of copying every prefix. The replay stays pending until load, `set_leaf`,
    /// or a full-snapshot node materializes it; readers copy it via
    /// [`Self::state_for`]. Returns the delta node's facts and that replay.
    fn replay_delta(
        &mut self,
        node: &LoadedNode,
        parent_id: &NodeId,
        delta: &StoredSnapshotDelta,
    ) -> anyhow::Result<(super::NodeFacts, ReplayState)> {
        let parent = self.nodes.get(parent_id).ok_or_else(|| {
            anyhow::anyhow!("node '{}' names missing parent '{parent_id}'", node.id)
        })?;
        let parent_facts = parent.facts().clone();
        if node.kind == SessionNodeKind::Compaction {
            anyhow::bail!("compaction node '{}' must store a full snapshot", node.id);
        }
        let mut replay = if self.active_leaf_id.as_ref() == Some(parent_id) {
            self.active_replay.take()
        } else {
            None
        };
        if replay.is_none() {
            let state = if self.active_leaf_id.as_ref() == Some(parent_id) {
                self.active_state.take()
            } else {
                None
            };
            let state = match state {
                Some(state) => state,
                None => self.reconstruct_state(parent_id)?,
            };
            let snapshot = state
                .snapshot
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("parent '{parent_id}' has no complete snapshot"))?;
            replay = Some(ReplayState {
                snapshot: SnapshotReplay::new(snapshot, state.model),
                display: state.display,
            });
        }
        let mut replay = replay.expect("parent state initialized");
        let changed = delta.apply(&mut replay.snapshot)?;
        if changed && replay.snapshot.header.revision() <= parent_facts.revision {
            anyhow::bail!(
                "node '{}' changed state without advancing parent revision {}",
                node.id,
                parent_facts.revision
            );
        }
        if replay.snapshot.header.compaction() != &parent_facts.compaction {
            anyhow::bail!(
                "node '{}' kind does not match its compaction state transition",
                node.id
            );
        }
        let facts = super::NodeFacts {
            revision: replay.snapshot.header.revision(),
            model_len: replay.snapshot.history.len(),
            compaction: replay.snapshot.header.compaction().clone(),
        };
        replay.display.extend(shown(node));
        Ok((facts, replay))
    }

    /// The active leaf's complete snapshot as the base for the next delta,
    /// whether materialized or still a pending replay. `None` when there is no
    /// leaf or a `set_leaf` left it unmaterialized; saves then write a full
    /// snapshot.
    pub(in crate::session) fn active_delta_base(&self) -> Option<SnapshotDeltaBase<'_>> {
        if let Some(replay) = &self.active_replay {
            return Some(replay.snapshot.delta_base());
        }
        self.active_state
            .as_ref()?
            .snapshot
            .as_ref()
            .map(SnapshotDeltaBase::from_snapshot)
    }

    /// The active leaf's display rows, whether materialized or pending.
    pub(super) fn active_display(&self) -> Option<&[StoredDisplayMessage]> {
        match (&self.active_replay, &self.active_state) {
            (Some(replay), _) => Some(&replay.display),
            (None, Some(state)) => Some(&state.display),
            (None, None) => None,
        }
    }

    /// Restores one node's full state. The active leaf copies its
    /// materialized state or the pending replay a save left; a pending
    /// `set_leaf` or another node reconstructs from stored transitions.
    pub(crate) fn state_for(&self, id: &NodeId) -> anyhow::Result<PersistedSessionState> {
        if self.active_leaf_id.as_ref() == Some(id) {
            if let Some(state) = self.active_state.clone() {
                return Ok(state);
            }
            if let Some(replay) = &self.active_replay {
                return self.state_from_replay(replay.clone());
            }
        }
        self.reconstruct_state(id)
    }

    fn state_from_replay(&self, replay: ReplayState) -> anyhow::Result<PersistedSessionState> {
        let mut state = self.state_from_snapshot(replay.snapshot.into_snapshot(), Vec::new())?;
        state.display = replay.display;
        Ok(state)
    }

    pub(super) fn reconstruct_state(
        &self,
        target_id: &NodeId,
    ) -> anyhow::Result<PersistedSessionState> {
        let snapshot = self.reconstruct_snapshot(target_id)?;
        let mut state = self.state_from_snapshot(snapshot, Vec::new())?;
        state.display = self.accumulated_display(target_id)?;
        Ok(state)
    }

    pub(crate) fn ensure_active_state(&mut self) -> anyhow::Result<()> {
        let Some(id) = self.active_leaf_id.clone() else {
            return Ok(());
        };
        if self.active_state.is_none() {
            self.active_state = Some(if let Some(replay) = self.active_replay.take() {
                self.state_from_replay(replay)?
            } else {
                self.reconstruct_state(&id)?
            });
        }
        Ok(())
    }

    /// Sequential load parents the next node on the current leaf, so this is a
    /// cache hit. Branches reconstruct the named parent from stored transitions.
    pub(super) fn parent_snapshot(
        &self,
        parent_id: &NodeId,
    ) -> anyhow::Result<Cow<'_, SessionSnapshot>> {
        if self.active_leaf_id.as_ref() == Some(parent_id) {
            if let Some(snapshot) = self
                .active_state
                .as_ref()
                .and_then(|state| state.snapshot.as_ref())
            {
                return Ok(Cow::Borrowed(snapshot));
            }
        }
        Ok(Cow::Owned(self.reconstruct_snapshot(parent_id)?))
    }

    /// Sequential load reuses the leaf display vec. Branches rebuild from tails.
    pub(super) fn display_from_parent(
        &mut self,
        parent_id: &NodeId,
    ) -> anyhow::Result<Vec<StoredDisplayMessage>> {
        if self.active_leaf_id.as_ref() == Some(parent_id) {
            if let Some(state) = self.active_state.as_mut() {
                return Ok(std::mem::take(&mut state.display));
            }
        }
        self.accumulated_display(parent_id)
    }

    fn accumulated_display(&self, target_id: &NodeId) -> anyhow::Result<Vec<StoredDisplayMessage>> {
        let mut display = Vec::new();
        for node in self.path_to(target_id)? {
            display.extend(node.shown_rows().map(|(_, row)| row.clone()));
        }
        Ok(display)
    }

    fn reconstruct_snapshot(&self, target_id: &NodeId) -> anyhow::Result<SessionSnapshot> {
        let mut deltas: Vec<&StoredSnapshotDelta> = Vec::new();
        let mut id = target_id;
        let mut seen = HashSet::new();
        loop {
            if !seen.insert(id.clone()) {
                anyhow::bail!("session tree contains a cycle at node '{id}'");
            }
            let node = self
                .nodes
                .get(id)
                .ok_or_else(|| anyhow::anyhow!("session tree is missing node '{id}'"))?;
            match node.transition() {
                transition @ (StoredStateTransition::Snapshot { .. }
                | StoredStateTransition::SnapshotRefs(_)) => {
                    let snapshot = transition.restored_snapshot()?;
                    let mut replay = SnapshotReplay::new(snapshot, snapshot.history().to_vec());
                    for delta in deltas.into_iter().rev() {
                        delta.apply(&mut replay)?;
                    }
                    return Ok(replay.into_snapshot());
                }
                StoredStateTransition::SnapshotDelta { delta } => {
                    deltas.push(delta.as_ref());
                    id = node.parent_id().ok_or_else(|| {
                        anyhow::anyhow!("delta node '{id}' is missing a parent snapshot")
                    })?;
                }
            }
        }
    }
}

/// Match retained messages in order, preserving tool argument key order.
pub(in crate::session) fn matching_messages<'a>(
    history: &'a [Message],
    earlier: &'a [Message],
) -> impl Iterator<Item = (&'a Message, Option<usize>)> {
    let mut rest = earlier;
    history.iter().map(move |message| {
        if let (Message::ToolResult(new), [Message::ToolResult(old), after @ ..]) = (message, rest)
        {
            // Taken for the stub of an elided result, which stands in its
            // place: searching for each one would make a long history
            // quadratic. Where a provider reuses call ids it can be a kept
            // result instead, which then stays a copy.
            if new.id == old.id && new != old {
                rest = after;
                return (message, None);
            }
        }
        match rest.iter().position(|old| is_same(old, message)) {
            Some(index) => {
                let shared = earlier.len() - rest.len() + index;
                rest = &rest[index + 1..];
                (message, Some(shared))
            }
            None => (message, None),
        }
    })
}

/// Whether both messages reach a model as the same bytes. `==` ignores the
/// key order of a tool call's arguments, which requests keep.
fn is_same(old: &Message, new: &Message) -> bool {
    old == new
        && (matches!(new, Message::ToolResult(_))
            || serde_json::to_vec(old).ok() == serde_json::to_vec(new).ok())
}
