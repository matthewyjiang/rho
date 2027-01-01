//! Validate each node against its declared parent. File indexes may defer
//! the model until selection; frozen reads and live saves keep it inline.
use std::{
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
};

use anyhow::Context as _;
use rho_sdk::SessionSnapshot;

use super::{
    records::{RecordReader, Restore},
    session_id_from_path, NodeBody, NodeFacts, NodeId, SessionEntry, SessionNode, SessionTree,
    Span, StoredStateTransition,
};
use crate::session::{snapshot_delta::SnapshotReplay, snapshot_refs};

/// Inline snapshots and their deltas need no second read. A reference
/// checkpoint or a branch off an older node defers the model until EOF.
enum Pending {
    Inline(SnapshotReplay),
    Deferred(SessionSnapshot),
}

impl Pending {
    fn header(&self) -> &SessionSnapshot {
        match self {
            Self::Inline(replay) => &replay.header,
            Self::Deferred(header) => header,
        }
    }
}

impl SessionTree {
    pub(super) fn scan(
        &mut self,
        mut reader: impl BufRead,
        expected_session_id: Option<&str>,
        mut visit: impl FnMut(&SessionEntry) -> anyhow::Result<()>,
        mut insert: impl FnMut(&mut Self, SessionNode) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        // Bytes: a save cut off within a character is no text yet.
        let mut line = Vec::new();
        let mut offset = 0;

        loop {
            line.clear();
            if reader.read_until(b'\n', &mut line)? == 0 {
                break;
            }
            let start = offset;
            offset += line.len() as u64;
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
            let inserted = matches!(entry, SessionEntry::Node { .. });
            self.apply_entry(entry, expected_session_id, &mut insert)?;
            if inserted {
                self.note_record(Span::new(start, line.len()));
            }
        }
        Ok(())
    }

    pub(in crate::session) fn load_indexed(path: &Path) -> anyhow::Result<Self> {
        let mut tree = Self {
            source: Some(path.into()),
            ..Self::default()
        };
        let mut reader = RecordReader::default();
        // Track the last write, not the selection: a trailing
        // set_leaf changes the model but not session-wide metadata.
        let mut latest = None;
        tree.scan(
            BufReader::new(File::open(path)?),
            session_id_from_path(path).as_deref(),
            |_| Ok(()),
            |tree, node| {
                tree.release_display();
                let parent = latest
                    .take()
                    .filter(|_| tree.order.last() == node.parent_id.as_ref());
                latest = Some(tree.index_node(node, parent, &mut reader)?);
                Ok(())
            },
        )?;
        if let Some(id) = &tree.active_leaf_id {
            let snapshot = match latest {
                Some(Pending::Inline(replay)) if tree.order.last() == Some(id) => {
                    replay.into_snapshot()
                }
                latest => {
                    if tree.order.last() != Some(id) {
                        tree.off_branch_metadata = latest
                            .as_ref()
                            .map(|state| state.header().metadata().clone());
                    }
                    drop(latest);
                    tree.restore_plan(id)?
                        .read_with(&mut reader, Restore::Model)?
                }
            };
            tree.active_state = Some(tree.state_from_snapshot(snapshot)?);
        }
        tree.validate_active_leaf()?;
        Ok(tree)
    }

    /// Keep live deltas growable across saves. A checkpoint, including an
    /// engine handoff, has to be immediately readable as a complete state.
    pub(super) fn insert_explicit_node(&mut self, mut node: SessionNode) -> anyhow::Result<()> {
        let parent = self.prepare_resident(&mut node)?.map(Pending::Inline);
        let delta = matches!(node.transition, StoredStateTransition::SnapshotDelta { .. });
        let Pending::Inline(replay) =
            self.index_node(node, parent, &mut RecordReader::default())?
        else {
            unreachable!("resident checkpoints are resolved before insertion")
        };
        self.active_state = None;
        self.active_replay = Some(replay);
        if !delta {
            self.ensure_active_state()?;
        }
        Ok(())
    }

    fn index_node(
        &mut self,
        node: SessionNode,
        pending: Option<Pending>,
        reader: &mut RecordReader,
    ) -> anyhow::Result<Pending> {
        self.check_node(&node)?;
        let node = node.resolve_display(self.display_row_format())?;
        let parent = node
            .parent_id
            .as_ref()
            .map(|id| {
                self.node(id)
                    .with_context(|| format!("node '{}' names missing parent '{id}'", node.id))
            })
            .transpose()?;
        let parent_state = |id: &NodeId| -> anyhow::Result<Pending> {
            if let Some(state) = pending {
                Ok(state)
            } else {
                Ok(Pending::Deferred(
                    self.restore_plan(id)?.read_with(reader, Restore::Header)?,
                ))
            }
        };
        let transition = node.transition.resident().expect("new node");
        let inline_len = transition.model_messages().len();
        let (state, model_len) = match transition {
            StoredStateTransition::SnapshotDelta { delta } => {
                let parent = parent.with_context(|| {
                    format!("root node '{}' cannot store a snapshot delta", node.id)
                })?;
                let mut state = parent_state(parent.id())?;
                let changed = match &mut state {
                    Pending::Inline(replay) => delta.apply(replay)?,
                    Pending::Deferred(header) => delta.apply_header(header)?,
                };
                parent.facts().check_child(&node, state.header(), changed)?;
                let model_len = parent.facts().model_len + inline_len;
                self.insert_node(node, NodeFacts::from_header(state.header(), model_len))?;
                return Ok(state);
            }
            StoredStateTransition::Snapshot { snapshot } => (
                Pending::Inline(SnapshotReplay::new(snapshot, snapshot.history().to_vec())),
                inline_len,
            ),
            StoredStateTransition::SnapshotRefs(checkpoint) => {
                let parent = parent.with_context(|| {
                    format!(
                        "snapshot references on '{}' require an earlier parent",
                        node.id
                    )
                })?;
                let source = self.checkpoint_sources(parent.id())?;
                snapshot_refs::validate(
                    inline_len,
                    checkpoint.history_len,
                    &checkpoint.runs,
                    |id| Ok(source(id)?.inline_sources().0),
                )?;
                let state = match &checkpoint.resolved {
                    Some(snapshot) => {
                        Pending::Inline(SnapshotReplay::new(snapshot, snapshot.history().to_vec()))
                    }
                    None => Pending::Deferred(
                        SnapshotReplay::new(&checkpoint.snapshot, Vec::new()).header,
                    ),
                };
                (state, checkpoint.history_len)
            }
        };
        let header = state.header();
        self.check_session(header)?;
        let mut equal_revision = None;
        if let Some(parent) = parent {
            let same_revision = header.revision() == parent.revision();
            let changed = !same_revision
                || model_len != parent.facts().model_len
                || header != parent_state(parent.id())?.header();
            parent.facts().check_child(&node, header, changed)?;
            if same_revision {
                equal_revision = Some(parent.id().clone());
            }
        }
        let facts = NodeFacts::from_header(header, model_len);
        let id = node.id.clone();
        self.insert_node(node, facts)?;
        if let Some(parent) = equal_revision {
            anyhow::ensure!(
                self.same_history(&parent, &id, reader)?,
                "node '{id}' changed state without advancing parent revision {}",
                header.revision()
            );
        }
        Ok(state)
    }

    /// A display-only checkpoint must be exactly equal, not just the same
    /// length. Identical origins prove equality; otherwise compare the actual
    /// messages, holding at most one inline record from each side.
    fn same_history(
        &self,
        parent: &NodeId,
        id: &NodeId,
        reader: &mut RecordReader,
    ) -> anyhow::Result<bool> {
        let mut left = None;
        let mut right = None;
        let mut message = |(source, index): (&NodeId, usize), cache: &mut Option<SessionNode>| {
            let body = &self.nodes[source].record.transition;
            let transition = match body {
                NodeBody::Resident(value) => value.as_ref(),
                NodeBody::Stored { span, .. } => {
                    if cache.as_ref().is_none_or(|node| node.id != *source) {
                        let path = self.source.as_deref().context("missing session file")?;
                        *cache = Some(reader.read(path, *span, source)?);
                    }
                    &cache.as_ref().expect("source loaded").transition
                }
            };
            anyhow::Ok(transition.model_messages()[index].clone())
        };
        for (a, b) in self
            .history_origins(parent)
            .into_iter()
            .zip(self.history_origins(id))
        {
            if a == b {
                continue;
            }
            let old = message(a, &mut left)?;
            let new = message(b, &mut right)?;
            // Raw deltas can carry aborted reasoning. Restore strips it when
            // materializing the snapshot, so compare the same values here.
            if old != new
                && SessionSnapshot::sanitize_history(vec![old])
                    != SessionSnapshot::sanitize_history(vec![new])
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

impl NodeFacts {
    pub(super) fn from_header(header: &SessionSnapshot, model_len: usize) -> Self {
        Self {
            revision: header.revision(),
            model_len,
            compaction: header.compaction().clone(),
        }
    }
}
