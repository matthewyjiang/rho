use rho_providers::model::{Message, ModelIdentity};
use rho_sdk::{SessionId, SessionSnapshot};

use super::append_cursor::{AppendCursor, CacheStamp};
use super::display_rows::StoredDisplayRow;
use super::lease::Saving;
use super::loaded_history::insert_interrupted_tool_placeholders;
use super::persistence::{timestamp, PersistedSessionState, SessionEntry};
use super::settled_turn::{TurnMark, TurnSave, UserRow};
use super::snapshot_delta::StoredSnapshotDelta;
#[cfg(any(test, feature = "test-support"))]
use super::tree::SessionTreeFacts;
use super::tree::{
    DisplayMarks, HandoffAgent, MessageKey, NodeId, SessionNode, SessionNodeKind, SessionTree,
    StoredCompactionFacts, StoredStateTransition,
};
use super::{index, Session};

#[cfg(test)]
#[path = "snapshot_store_tests.rs"]
pub(super) mod tests;

#[cfg(test)]
thread_local! {
    static FAIL_NEXT_LEAF_COMMIT: std::cell::RefCell<Option<std::path::PathBuf>> =
        const { std::cell::RefCell::new(None) };
    static INTERRUPT_NEXT_APPEND: std::cell::RefCell<Option<(std::path::PathBuf, Interrupted)>> =
        const { std::cell::RefCell::new(None) };
}

/// How a save ends whose record is already in the file.
#[cfg(test)]
#[derive(Clone, Copy, Debug)]
pub(super) enum Interrupted {
    /// As when neither the sync nor the rollback after it works.
    Fails,
    Panics,
}

/// An old model state read without the writer lock. Publish only against
/// the file generation it came from, even after a runtime rebuild.
pub(crate) struct Selection {
    target: NodeId,
    stamp: CacheStamp,
    source: std::sync::Arc<std::path::Path>,
    snapshot: SessionSnapshot,
}

impl Selection {
    fn read(
        reader: super::TreeReader,
        path: std::path::PathBuf,
        target: NodeId,
    ) -> anyhow::Result<Self> {
        let stamp = CacheStamp::of(&path);
        let (source, plan) = reader
            .with_tree(|tree| {
                Ok((
                    tree.source.clone().expect("indexed tree"),
                    tree.restore_plan(&target)?,
                ))
            })?
            .ok_or_else(|| anyhow::anyhow!("session unloaded"))?;
        let snapshot = plan.read()?;
        anyhow::ensure!(
            stamp == CacheStamp::of(&path),
            "the session file changed while reading this part of its history"
        );
        Ok(Self {
            target,
            stamp,
            source,
            snapshot,
        })
    }
}

impl Session {
    #[cfg(test)]
    pub(super) fn interrupt_next_append_for_tests(&self, how: Interrupted) {
        INTERRUPT_NEXT_APPEND.with(|interrupt| {
            *interrupt.borrow_mut() = Some((self.path.clone(), how));
        });
    }

    #[cfg(test)]
    pub(crate) fn fail_next_leaf_commit_for_tests(&self) {
        FAIL_NEXT_LEAF_COMMIT.with(|path| *path.borrow_mut() = Some(self.path.clone()));
    }

    /// Persists one SDK snapshot state and its newly visible transcript tail.
    ///
    /// The state and display update share one explicit tree node. Readers ignore
    /// a truncated final record, so an interrupted append retains the previous
    /// complete state and active leaf.
    pub fn save_snapshot(
        &self,
        snapshot: &SessionSnapshot,
        display_tail: &[Message],
    ) -> anyhow::Result<()> {
        self.save_node(snapshot, display_tail, NodeMarks::default())?;
        Ok(())
    }

    /// [`Self::save_snapshot`] for the turn under way, `turn` saying where in
    /// it and how it ended, with the [`DisplayMarks`] of some of
    /// `display_tail`: the key a live turn showed a row under, and the run an
    /// `agent` call result links.
    pub(crate) fn save_turn(
        &self,
        snapshot: &SessionSnapshot,
        display_tail: &[Message],
        display: DisplayMarks,
        turn: TurnMark,
    ) -> anyhow::Result<()> {
        let marks = NodeMarks {
            display,
            turn,
            ..NodeMarks::default()
        };
        self.save_node(snapshot, display_tail, marks)?;
        Ok(())
    }

    /// [`Self::save_snapshot`], with the [`DisplayMarks`] of some of
    /// `display_tail`, by their place in it, returning the saved node, whose
    /// display rows are `display_tail` in order. `first` says what the first
    /// of them is.
    pub(crate) fn save_snapshot_node(
        &self,
        snapshot: &SessionSnapshot,
        display_tail: &[Message],
        display: DisplayMarks,
        first: UserRow,
    ) -> anyhow::Result<NodeId> {
        let marks = NodeMarks {
            display,
            turn: match first {
                UserRow::Prompt => TurnSave::Start.into(),
                UserRow::Context => TurnMark::default(),
            },
            ..NodeMarks::default()
        };
        let (node, _) = self.save_node(snapshot, display_tail, marks)?;
        Ok(node)
    }

    /// Saves `snapshot`, which `outcome` compacted, as a compaction node,
    /// marked as a handoff when `handoff` names one, with the agent that runs
    /// the session after it, and as no activity of the session when it is
    /// `quiet`.
    pub(crate) fn save_compaction_snapshot(
        &self,
        snapshot: &SessionSnapshot,
        display_tail: &[Message],
        outcome: &rho_sdk::CompactionOutcome,
        handoff: Option<(rho_protocol::ContextHandoff, HandoffAgent)>,
        quiet: bool,
    ) -> anyhow::Result<()> {
        let (handoff, handoff_agent) = handoff.unzip();
        let marks = NodeMarks {
            compaction: Some(StoredCompactionFacts {
                previous_messages: outcome.previous_messages(),
                current_messages: outcome.current_messages(),
                previous_tokens: outcome.previous_tokens(),
                current_tokens: outcome.current_tokens(),
                cost_usd_micros: outcome.cost_usd_micros(),
                handoff,
                instructions: None,
                quiet,
                handoff_agent: handoff_agent.unwrap_or_default(),
            }),
            ..NodeMarks::default()
        };
        self.save_node(snapshot, display_tail, marks)?;
        Ok(())
    }

    /// Saves `snapshot` as the node of `handoff` to Rho's loop, which left
    /// the context as `counts` say.
    pub(super) fn save_handoff_snapshot(
        &self,
        snapshot: &SessionSnapshot,
        counts: &rho_protocol::CompactionCounts,
        handoff: rho_protocol::ContextHandoff,
    ) -> anyhow::Result<()> {
        let messages = |count: u64| usize::try_from(count).unwrap_or(usize::MAX);
        let marks = NodeMarks {
            compaction: Some(StoredCompactionFacts {
                previous_messages: messages(counts.previous_messages),
                current_messages: messages(counts.current_messages),
                previous_tokens: counts.previous_tokens,
                current_tokens: counts.current_tokens,
                cost_usd_micros: counts.cost_usd_micros,
                handoff: Some(handoff),
                instructions: None,
                quiet: false,
                handoff_agent: HandoffAgent::default(),
            }),
            ..NodeMarks::default()
        };
        self.save_node(snapshot, /*display_tail*/ &[], marks)?;
        Ok(())
    }

    /// Saves `snapshot` as a node after the active leaf, with `marks` on it;
    /// returns the node and, when it could be built, its mirrored index
    /// record.
    fn save_node(
        &self,
        snapshot: &SessionSnapshot,
        display_tail: &[Message],
        marks: NodeMarks,
    ) -> anyhow::Result<(NodeId, Option<super::SessionIndexRecord>)> {
        if snapshot.session_id().as_str() != self.id {
            anyhow::bail!(
                "snapshot session id '{}' does not match store id '{}'",
                snapshot.session_id(),
                self.id
            );
        }
        let mut cursor = self
            .write_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut tree = cursor.take_tree(&self.path)?;
        let parent_id = tree.active_leaf_id().cloned();
        // Borrowed from the cached tree, which after a previous save is still a
        // pending replay: building the base copies no history.
        let parent = tree.active_delta_base();
        let compaction_changed = parent
            .as_ref()
            .is_some_and(|parent| parent.compaction() != snapshot.compaction());
        let kind = if compaction_changed {
            SessionNodeKind::Compaction
        } else {
            SessionNodeKind::Commit
        };
        let compaction_facts = compaction_changed.then(|| {
            marks.compaction.unwrap_or_else(|| StoredCompactionFacts {
                previous_messages: parent.as_ref().map_or(0, |parent| parent.history_len()),
                current_messages: snapshot.history().len(),
                previous_tokens: snapshot
                    .compaction()
                    .last_previous_tokens()
                    .unwrap_or_default(),
                current_tokens: snapshot
                    .compaction()
                    .last_current_tokens()
                    .unwrap_or_default(),
                cost_usd_micros: None,
                handoff: None,
                instructions: None,
                quiet: false,
                handoff_agent: HandoffAgent::default(),
            })
        });
        // Whichever save writes the compaction: the snapshot says whether it
        // moved the session to other instructions.
        let compaction_facts = match compaction_facts {
            Some(facts) => Some(StoredCompactionFacts {
                instructions: self.instructions_moved_to(&tree, snapshot)?,
                ..facts
            }),
            None => None,
        };
        // A compacted baseline shares no delta continuity with its predecessor.
        let transition = match parent
            .filter(|_| !compaction_changed)
            .and_then(|parent| StoredSnapshotDelta::after(&parent, snapshot))
        {
            Some(delta) => StoredStateTransition::SnapshotDelta {
                delta: Box::new(delta),
            },
            None => tree.checkpoint(snapshot)?,
        };
        let saving = self.lease.saving();
        let node_timestamp = timestamp();
        let display_messages = StoredDisplayRow::encode(
            display_tail,
            transition.model_messages(),
            tree.display_row_format(),
            &node_timestamp,
        );

        let id = NodeId::new();
        let node = SessionNode {
            id: id.clone(),
            parent_id,
            timestamp: node_timestamp,
            kind,
            compaction_facts,
            transition,
            display_messages,
            display_keys: marks.display.keys,
            display_subagents: marks.display.subagents,
            display_origins: marks.display.origins.into_boxed_slice(),
            display_about: marks.display.about.into_boxed_slice(),
            display_outputs: marks.display.outputs,
            turn: marks.turn,
        };

        self.commit_tree_entry(&mut cursor, &mut tree, SessionEntry::Node { node })?;
        let record = self.record_mirrored_index(&tree, saving);
        store_cached_tree(&mut cursor, &self.path, tree);
        Ok((id, record))
    }

    fn record_mirrored_index(
        &self,
        tree: &SessionTree,
        saving: Saving<'_>,
    ) -> Option<super::SessionIndexRecord> {
        let record = tree
            .summary_record(&self.path, &self.cwd)
            .inspect_err(|err| {
                tracing::warn!(target: "rho_coding_agent::session::snapshot_store",
                    "failed to generate session index summary from in-memory tree: {err:#}"
                );
            })
            .ok();
        let written = record
            .as_ref()
            .is_some_and(|record| index::record_snapshot_record(self, record).is_ok());
        if written {
            saving.wrote_row();
        }
        record
    }

    #[cfg(test)]
    pub(crate) fn save_snapshot_mirrored_record(
        &self,
        snapshot: &SessionSnapshot,
        display_tail: &[Message],
    ) -> anyhow::Result<super::SessionIndexRecord> {
        let (_, record) = self.save_node(snapshot, display_tail, NodeMarks::default())?;
        record.ok_or_else(|| anyhow::anyhow!("save produced no mirrored index record"))
    }

    /// Saves `snapshot`, which must change its parent's compaction state,
    /// as the node of `handoff`, after which `agent` runs it, as a host's
    /// handoff saves it.
    #[cfg(any(test, feature = "test-support"))]
    pub fn save_handoff_for_tests(
        &self,
        snapshot: &SessionSnapshot,
        handoff: rho_protocol::ContextHandoff,
        agent: HandoffAgent,
    ) -> anyhow::Result<NodeId> {
        let marks = NodeMarks {
            compaction: Some(StoredCompactionFacts {
                previous_messages: 0,
                current_messages: snapshot.history().len(),
                previous_tokens: 0,
                current_tokens: 0,
                cost_usd_micros: None,
                handoff: Some(handoff),
                instructions: None,
                quiet: false,
                handoff_agent: agent,
            }),
            ..NodeMarks::default()
        };
        Ok(self.save_node(snapshot, &[], marks)?.0)
    }

    #[cfg(test)]
    pub(crate) fn set_leaf_mirrored_record(
        &self,
        target_id: &NodeId,
    ) -> anyhow::Result<super::SessionIndexRecord> {
        self.set_leaf_and_record(target_id)?
            .ok_or_else(|| anyhow::anyhow!("set_leaf produced no mirrored index record"))
    }

    /// Intersect with outstanding receipts on reopen. Even a receipt whose
    /// cleanup failed long ago counts, including on a branch since left.
    #[cfg(unix)]
    pub fn consumed_processes(
        &self,
        pending: impl Fn(&str) -> bool,
    ) -> anyhow::Result<Vec<String>> {
        self.with_session_tree(|tree| {
            let mut consumed = Vec::new();
            for node in tree.nodes_in_storage_order() {
                for id in &node.turn().consumed_processes {
                    if pending(id) && !consumed.contains(id) {
                        consumed.push(id.clone());
                    }
                }
            }
            Ok(consumed)
        })
    }

    #[cfg(test)]
    pub(crate) fn session_tree(&self) -> anyhow::Result<SessionTree> {
        self.with_session_tree(|tree| {
            let mut tree = tree.clone();
            tree.ensure_active_state()?;
            Ok(tree)
        })
    }

    /// Adopts a tree parsed elsewhere (e.g. session open) as the cache seed.
    pub(super) fn cache_loaded_tree(&self, tree: SessionTree, stamp: CacheStamp) {
        let mut cursor = self
            .write_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cursor.seed_loaded_tree(tree, stamp, &self.path);
    }

    /// Runs `visit` on the cached tree when the file still matches the state
    /// it was parsed from. Reloads from disk when another writer changed the
    /// transcript.
    ///
    /// After a save the active leaf is a pending replay, so `active_state()`
    /// is unavailable; read full state with [`SessionTree::state_for`].
    pub fn with_session_tree<R>(
        &self,
        visit: impl FnOnce(&SessionTree) -> anyhow::Result<R>,
    ) -> anyhow::Result<R> {
        read_cached_tree(&self.write_lock, &self.path, visit)
    }

    /// The [`MessageKey`] of every keyed display row the session saved, on
    /// every branch of its tree, not only the active one.
    pub fn saved_message_keys(&self) -> anyhow::Result<Vec<MessageKey>> {
        self.with_session_tree(|tree| {
            Ok(tree
                .nodes_in_storage_order()
                .flat_map(|node| node.shown_rows())
                .filter_map(|(_, row)| row.key.clone())
                .collect())
        })
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn tree_facts(&self) -> anyhow::Result<SessionTreeFacts> {
        self.with_session_tree(|tree| Ok(tree.facts()))
    }

    #[cfg(test)]
    pub(crate) fn history_for_node(&self, target_id: &NodeId) -> anyhow::Result<Vec<Message>> {
        let selected = self.prepare_selection(target_id)?;
        Ok(insert_interrupted_tool_placeholders(
            selected.snapshot.history().to_vec(),
        ))
    }

    /// The display transcript loading this session now would replay, with
    /// where each row was saved.
    pub fn active_display_history(&self) -> anyhow::Result<Vec<super::tree::ProjectedMessage>> {
        self.with_session_tree(super::loaded_history::active_display_from_tree)
    }

    fn prepare_selection(&self, target: &NodeId) -> anyhow::Result<Selection> {
        Selection::read(
            super::TreeReader::of(self),
            self.path.clone(),
            target.clone(),
        )
    }

    pub(crate) async fn read_selection(&self, target: &NodeId) -> anyhow::Result<Selection> {
        let reader = super::TreeReader::of(self);
        let path = self.path.clone();
        let target = target.clone();
        tokio::task::spawn_blocking(move || Selection::read(reader, path, target)).await?
    }

    pub(crate) async fn snapshot_for_node(
        &self,
        target_id: &NodeId,
        provider: ModelIdentity,
        prompt_cache_key: String,
    ) -> anyhow::Result<(SessionSnapshot, Selection)> {
        let selected = self.read_selection(target_id).await?;
        let snapshot = &selected.snapshot;
        let state = PersistedSessionState {
            model: snapshot.history().to_vec(),
            revision: snapshot.revision(),
            compaction: snapshot.compaction().clone(),
            snapshot: Some(snapshot.clone()),
        };
        Ok((
            self.snapshot_from_state(state, provider, prompt_cache_key, None)?,
            selected,
        ))
    }

    /// Selects an existing valid node without changing any stored state.
    pub fn set_leaf(&self, target_id: &NodeId) -> anyhow::Result<()> {
        self.set_leaf_and_record(target_id)?;
        Ok(())
    }

    fn set_leaf_and_record(
        &self,
        target_id: &NodeId,
    ) -> anyhow::Result<Option<super::SessionIndexRecord>> {
        if self.with_session_tree(|tree| Ok(tree.active_leaf_id() == Some(target_id)))? {
            return Ok(None);
        }
        let selection = self.prepare_selection(target_id)?;
        self.select_prepared(selection)
    }

    pub(crate) fn select_prepared(
        &self,
        selection: Selection,
    ) -> anyhow::Result<Option<super::SessionIndexRecord>> {
        let mut cursor = self.write_lock.lock().unwrap_or_else(|p| p.into_inner());
        anyhow::ensure!(
            selection.stamp == CacheStamp::of(&self.path),
            "the session file changed before switching branches"
        );
        let mut tree = cursor.take_tree(&self.path)?;
        // A rewrite can keep both the byte length and the tail fingerprint.
        if !tree
            .source
            .as_ref()
            .is_some_and(|path| std::sync::Arc::ptr_eq(path, &selection.source))
        {
            cursor.keep_tree(tree);
            anyhow::bail!("the session file was replaced before switching branches");
        }
        let target_id = selection.target;
        if tree.active_leaf_id() == Some(&target_id) {
            cursor.keep_tree(tree);
            return Ok(None);
        }
        tree.select_saved(target_id.clone(), selection.snapshot)?;
        let ts = timestamp();
        let saving = self.lease.saving();
        self.commit_tree_entry(
            &mut cursor,
            &mut tree,
            SessionEntry::SetLeaf {
                timestamp: ts,
                target_id,
            },
        )?;
        let record = self.record_mirrored_index(&tree, saving);
        store_cached_tree(&mut cursor, &self.path, tree);
        Ok(record)
    }

    /// Session-scoped metadata: `key` as last saved, independent of the
    /// active leaf. See [`SessionTree::newest_node_metadata`].
    pub fn session_metadata(&self, key: &str) -> anyhow::Result<Option<String>> {
        self.with_session_tree(|tree| Ok(tree.newest_node_metadata(key).map(str::to_owned)))
    }

    /// Reads the exact local session's starter without taking its lease.
    pub fn started_by_id(cwd: &std::path::Path, id: &str) -> anyhow::Result<Option<String>> {
        super::agent_identity::read_started_by(&super::resolve_saved(cwd, id)?.path)
    }

    /// Updates the node read by [`Self::session_metadata`] without selecting
    /// it or recording activity. Returns false only before the first snapshot.
    /// Writes no index row, so `entries` must hold nothing a list shows.
    pub(crate) fn replace_session_metadata(
        &self,
        entries: &[(&str, &str)],
    ) -> anyhow::Result<bool> {
        let stamp = CacheStamp::of(&self.path);
        let (header, mut rest) = self.read_for_rewrite()?;
        // This operation rewrites the file. Resolve inherited metadata from
        // those very bytes, not from the append cache's record offsets.
        let mut start = serde_json::to_vec(&header)?;
        start.push(b'\n');
        let tree = SessionTree::read(
            std::io::Read::chain(start.as_slice(), rest.as_slice()),
            Some(self.id()),
            |_| Ok(()),
        )?;
        let Some(newest) = tree.nodes_in_storage_order().last() else {
            return Ok(false);
        };
        // A display-only save shares its parent's revision. Restore (also
        // in older rho) requires identical state at the same revision.
        let mut update: std::collections::HashSet<_> = tree
            .nodes_in_storage_order()
            .filter(|node| node.facts().revision == newest.facts().revision)
            .map(|node| node.id().clone())
            .collect();
        // A child on another branch may inherit from a node we are changing.
        // Pin its original map so the rewrite stops at the revision boundary.
        let mut children: std::collections::HashSet<_> = update
            .iter()
            .flat_map(|id| tree.children(id))
            .filter(|id| {
                !update.contains(*id)
                    && tree.node(id).is_some_and(|node| {
                        matches!(
                            node.transition(),
                            StoredStateTransition::SnapshotDelta { .. }
                        )
                    })
            })
            .cloned()
            .collect();
        let mut replacements = Vec::new();
        let mut start = rest.len();
        for line in rest.split_inclusive(|&byte| byte == b'\n').rev() {
            let end = start;
            start -= line.len();
            let line = std::str::from_utf8(line)?;
            if line.trim().is_empty() {
                continue;
            }
            let mut node = match serde_json::from_str::<SessionEntry>(line) {
                Ok(SessionEntry::Node { node }) => node,
                Ok(SessionEntry::SetLeaf { .. }) => continue,
                Ok(SessionEntry::Session { .. }) => anyhow::bail!("duplicate session header"),
                // Like SessionTree::read, ignore an interrupted final append.
                Err(error) if !line.ends_with('\n') && error.is_eof() => continue,
                Err(error) => return Err(error.into()),
            };
            let entries = if update.remove(&node.id) {
                entries
            } else if children.remove(&node.id) {
                &[]
            } else {
                continue;
            };
            let snapshot = match &mut node.transition {
                StoredStateTransition::Snapshot { snapshot } => Some(snapshot.as_mut()),
                StoredStateTransition::SnapshotRefs(checkpoint) => Some(&mut checkpoint.snapshot),
                StoredStateTransition::SnapshotDelta { delta } => {
                    let Some(StoredStateTransition::SnapshotDelta { delta: original }) =
                        tree.node(&node.id).map(|stored| stored.transition())
                    else {
                        anyhow::bail!("session changed while saving child settings");
                    };
                    delta.replace_metadata(original, entries);
                    None
                }
            };
            if let Some(snapshot) = snapshot {
                let mut changed = snapshot.clone();
                for &(key, value) in entries {
                    changed = changed.with_metadata(key, value);
                }
                *snapshot = changed;
            }
            let mut record = serde_json::to_vec(&SessionEntry::Node { node })?;
            record.push(b'\n');
            replacements.push((start..end, record));
            if update.is_empty() && children.is_empty() {
                break;
            }
        }
        anyhow::ensure!(
            update.is_empty() && children.is_empty(),
            "session changed while saving child settings"
        );
        for (range, record) in replacements {
            rest.splice(range, record);
        }
        let mut cursor = self.write_lock.lock().unwrap_or_else(|p| p.into_inner());
        anyhow::ensure!(
            stamp == CacheStamp::of(&self.path),
            "session changed while saving child settings"
        );
        self.replace_file(&mut cursor, &header, &rest)?;
        Ok(true)
    }

    pub(crate) fn snapshot_for_resume(
        &self,
        provider: ModelIdentity,
        prompt_cache_key: String,
    ) -> anyhow::Result<SessionSnapshot> {
        let state = self.active_persisted_state()?;
        self.snapshot_from_state(state, provider, prompt_cache_key, None)
    }

    /// The session's conversation as [`Self::snapshot_for_resume`] gives
    /// it, as that of new session `fork`, which forks it: the same history,
    /// compaction, metadata, and prompt cache key.
    pub(crate) fn snapshot_for_fork(
        &self,
        provider: ModelIdentity,
        prompt_cache_key: String,
        fork: SessionId,
    ) -> anyhow::Result<SessionSnapshot> {
        let state = self.active_persisted_state()?;
        self.snapshot_from_state(state, provider, prompt_cache_key, Some(fork))
    }

    /// The system prompt the session's conversation opens with, as last
    /// saved; `None` for one that has none, or none saved yet.
    pub fn stored_system_prompt(&self) -> anyhow::Result<Option<String>> {
        Ok(
            match self.active_persisted_state()?.model.into_iter().next() {
                Some(Message::System(text)) => Some(text),
                _ => None,
            },
        )
    }

    fn active_persisted_state(&self) -> anyhow::Result<PersistedSessionState> {
        self.with_session_tree(|tree| match tree.active_leaf_id() {
            Some(id) => tree.state_for(id),
            None => Ok(PersistedSessionState::default()),
        })
    }

    /// Applies a tree-mutating entry and keeps the in-memory tree only when the
    /// file write succeeds. A failed append rolls the file back, so the cache
    /// must not keep the rejected node.
    fn commit_tree_entry(
        &self,
        cursor: &mut AppendCursor,
        tree: &mut SessionTree,
        entry: SessionEntry,
    ) -> anyhow::Result<()> {
        #[cfg(test)]
        if matches!(&entry, SessionEntry::SetLeaf { .. })
            && FAIL_NEXT_LEAF_COMMIT.with(|path| {
                let mut path = path.borrow_mut();
                if path.as_ref() == Some(&self.path) {
                    *path = None;
                    true
                } else {
                    false
                }
            })
        {
            cursor.invalidate_tree();
            anyhow::bail!("injected durable leaf commit failure");
        }
        let appended = self.append_tree_entry(cursor, tree, entry);
        #[cfg(test)]
        let appended = appended.and_then(|()| {
            match INTERRUPT_NEXT_APPEND.with(|interrupt| {
                interrupt
                    .borrow_mut()
                    .take_if(|(path, _)| *path == self.path)
            }) {
                Some((_, Interrupted::Fails)) => anyhow::bail!("injected failure after the append"),
                Some((_, Interrupted::Panics)) => panic!("injected panic after the append"),
                None => Ok(()),
            }
        });
        match appended {
            Ok(()) => Ok(()),
            Err(error) => {
                cursor.invalidate_tree();
                Err(error)
            }
        }
    }

    /// The snapshot of `state`, read from this file, as session `fork`'s
    /// when given, else as its own.
    fn snapshot_from_state(
        &self,
        state: super::persistence::PersistedSessionState,
        provider: ModelIdentity,
        prompt_cache_key: String,
        fork: Option<SessionId>,
    ) -> anyhow::Result<SessionSnapshot> {
        let history = insert_interrupted_tool_placeholders(state.model);
        let mut snapshot = if let Some(snapshot) = state.snapshot {
            if snapshot.session_id().as_str() != self.id {
                anyhow::bail!(
                    "stored snapshot session id '{}' does not match file id '{}'",
                    snapshot.session_id(),
                    self.id
                );
            }
            let mut migrated = SessionSnapshot::new(
                fork.unwrap_or_else(|| snapshot.session_id().clone()),
                state.revision,
                history,
                snapshot.provider().clone(),
                state.compaction,
            );
            for (key, value) in snapshot.metadata() {
                migrated = migrated.with_metadata(key.clone(), value.clone());
            }
            if let Some(key) = snapshot.prompt_cache_key() {
                migrated.with_prompt_cache_key(key)
            } else {
                migrated.with_prompt_cache_key(prompt_cache_key)
            }
        } else {
            SessionSnapshot::new(
                match fork {
                    Some(fork) => fork,
                    None => SessionId::from_string(self.id.clone())?,
                },
                state.revision,
                history,
                provider,
                state.compaction,
            )
            .with_prompt_cache_key(prompt_cache_key)
        };
        if snapshot.schema_version() != rho_sdk::SESSION_SNAPSHOT_SCHEMA_VERSION {
            snapshot = SessionSnapshot::from_json(&snapshot.to_json()?)?;
        }
        Ok(snapshot)
    }
}

impl rho_sdk::SessionStore for Session {
    fn load<'a>(
        &'a self,
        id: &'a SessionId,
    ) -> rho_sdk::SessionStoreFuture<'a, Option<SessionSnapshot>> {
        Box::pin(async move {
            if id.as_str() != self.id {
                return Ok(None);
            }
            let state = self.active_persisted_state().map_err(persistence_error)?;
            let Some(stored) = state.snapshot.as_ref() else {
                return Ok(None);
            };
            let cache_key = stored
                .prompt_cache_key()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("rho:{}", self.id));
            let provider = stored.provider().clone();
            self.snapshot_from_state(state, provider, cache_key, None)
                .map(Some)
                .map_err(persistence_error)
        })
    }

    fn save<'a>(&'a self, snapshot: SessionSnapshot) -> rho_sdk::SessionStoreFuture<'a, ()> {
        Box::pin(async move {
            self.save_snapshot(&snapshot, &[])
                .map_err(persistence_error)
        })
    }
}

fn persistence_error(error: impl std::fmt::Display) -> rho_sdk::Error {
    rho_sdk::Error::Persistence {
        message: error.to_string(),
        source: None,
    }
}

/// [`Session::with_session_tree`], for the session at `path` whose saves
/// take `cursor`.
pub(super) fn read_cached_tree<R>(
    cursor: &std::sync::Mutex<AppendCursor>,
    path: &std::path::Path,
    visit: impl FnOnce(&SessionTree) -> anyhow::Result<R>,
) -> anyhow::Result<R> {
    let mut cursor = cursor
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let tree = cursor.take_tree(path)?;
    let result = visit(&tree);
    cursor.keep_tree(tree);
    result
}

fn store_cached_tree(cursor: &mut AppendCursor, path: &std::path::Path, tree: SessionTree) {
    // The valid_len gate keeps a rejected/rolled-back write out of the cache.
    match cursor.valid_len {
        Some(_) => cursor.store_tree(tree, path),
        None => cursor.invalidate_tree(),
    }
}

/// What a save records on its node besides state and display rows.
#[derive(Default)]
struct NodeMarks {
    /// The compaction's counts, for a save that compacted; else derived
    /// from the snapshot when the save turns out to compact.
    compaction: Option<StoredCompactionFacts>,
    /// The save's place in its turn, and how that ended.
    turn: TurnMark,
    /// What some of the save's display rows are marked with.
    display: DisplayMarks,
}
