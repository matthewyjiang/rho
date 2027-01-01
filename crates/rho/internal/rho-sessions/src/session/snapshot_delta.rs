use std::{collections::BTreeMap, sync::Arc};

use rho_sdk::{CompactionState, Revision, SessionId, SessionSnapshot};
use serde::{Deserialize, Serialize};

use rho_providers::model::{Message, ModelIdentity};

/// Borrowed state used to validate that an append only grows history.
#[derive(Clone, Debug)]
pub(super) struct SnapshotDeltaBase<'a> {
    session_id: &'a SessionId,
    revision: Revision,
    history: &'a [Message],
    compaction: &'a CompactionState,
    metadata: &'a BTreeMap<String, String>,
}

impl<'a> SnapshotDeltaBase<'a> {
    pub(super) fn from_snapshot(snapshot: &'a SessionSnapshot) -> Self {
        Self {
            session_id: snapshot.session_id(),
            revision: snapshot.revision(),
            history: snapshot.history(),
            compaction: snapshot.compaction(),
            metadata: snapshot.metadata(),
        }
    }

    pub(super) fn compaction(&self) -> &'a CompactionState {
        self.compaction
    }

    pub(super) fn history_len(&self) -> usize {
        self.history.len()
    }
}

/// The changing snapshot fields plus only the history appended since a base snapshot.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct StoredSnapshotDelta {
    base_revision: Revision,
    session_id: SessionId,
    revision: Revision,
    appended_history: Vec<Message>,
    provider: ModelIdentity,
    compaction: CompactionState,
    /// Absent on disk means the parent's entire map. An explicit null is invalid.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present_metadata"
    )]
    metadata: Option<Arc<BTreeMap<String, String>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prompt_cache_key: Option<String>,
}

fn present_metadata<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Arc<BTreeMap<String, String>>>, D::Error> {
    Arc::deserialize(deserializer).map(Some)
}

/// Mutable replay state. The header has no history; only the final snapshot
/// materializes a second history copy for the session's model/snapshot pair.
#[derive(Clone, Debug)]
pub(crate) struct SnapshotReplay {
    pub(super) header: SessionSnapshot,
    pub(super) history: Vec<Message>,
}

impl SnapshotReplay {
    pub(crate) fn new(snapshot: &SessionSnapshot, history: Vec<Message>) -> Self {
        let mut header = SessionSnapshot::new(
            snapshot.session_id().clone(),
            snapshot.revision(),
            Vec::new(),
            snapshot.provider().clone(),
            snapshot.compaction().clone(),
        );
        for (key, value) in snapshot.metadata() {
            header = header.with_metadata(key.clone(), value.clone());
        }
        if let Some(key) = snapshot.prompt_cache_key() {
            header = header.with_prompt_cache_key(key);
        }
        Self { header, history }
    }

    /// The replayed state as a base for the next delta, without materializing
    /// a second history copy.
    pub(super) fn delta_base(&self) -> SnapshotDeltaBase<'_> {
        SnapshotDeltaBase {
            session_id: self.header.session_id(),
            revision: self.header.revision(),
            history: &self.history,
            compaction: self.header.compaction(),
            metadata: self.header.metadata(),
        }
    }

    pub(crate) fn into_snapshot(self) -> SessionSnapshot {
        let mut snapshot = SessionSnapshot::new(
            self.header.session_id().clone(),
            self.header.revision(),
            self.history,
            self.header.provider().clone(),
            self.header.compaction().clone(),
        );
        for (key, value) in self.header.metadata() {
            snapshot = snapshot.with_metadata(key.clone(), value.clone());
        }
        if let Some(key) = self.header.prompt_cache_key() {
            snapshot = snapshot.with_prompt_cache_key(key);
        }
        snapshot
    }
}

impl StoredSnapshotDelta {
    pub(super) fn metadata(&self) -> &BTreeMap<String, String> {
        self.metadata
            .as_deref()
            .expect("tree insertion resolves metadata")
    }

    pub(super) fn saved_metadata(&self) -> Option<Arc<BTreeMap<String, String>>> {
        self.metadata.clone()
    }

    pub(super) fn replace_metadata(
        &mut self,
        original: &BTreeMap<String, String>,
        entries: &[(&str, &str)],
    ) {
        let mut map = original.clone();
        for &(key, value) in entries {
            map.insert(key.to_owned(), value.to_owned());
        }
        self.metadata = Some(Arc::new(map));
    }

    pub(super) fn inherit_snapshot(&mut self, parent: &SessionSnapshot) {
        self.metadata
            .get_or_insert_with(|| Arc::new(parent.metadata().clone()));
    }

    pub(super) fn share_metadata(&mut self, earlier: &Self) {
        if self.metadata.is_none() || self.metadata == earlier.metadata {
            self.metadata.clone_from(&earlier.metadata);
        }
    }

    pub(super) fn appended_history(&self) -> &[Message] {
        &self.appended_history
    }

    /// The delta from `base` to `current`, or `None` unless `current` extends
    /// `base` exactly. The prefix check reads every base message: `current` is
    /// the caller's independent copy, so nothing cheaper proves its prefix is
    /// unchanged, and a wrong append-only answer would corrupt restore.
    pub(super) fn after(base: &SnapshotDeltaBase<'_>, current: &SessionSnapshot) -> Option<Self> {
        if base.session_id != current.session_id()
            || base.revision > current.revision()
            || base.compaction != current.compaction()
            || base.history.len() > current.history().len()
            || current.history().get(..base.history.len()) != Some(base.history)
        {
            return None;
        }
        let appended_history = current.history()[base.history.len()..].to_vec();
        Some(Self {
            base_revision: base.revision,
            session_id: current.session_id().clone(),
            revision: current.revision(),
            appended_history,
            provider: current.provider().clone(),
            compaction: current.compaction().clone(),
            metadata: (base.metadata != current.metadata())
                .then(|| Arc::new(current.metadata().clone())),
            prompt_cache_key: current.prompt_cache_key().map(str::to_owned),
        })
    }

    /// Validates even no-op deltas before appending. Returns whether any state
    /// changed, including provider, metadata and cache identity at equal revision.
    pub(super) fn apply(&self, replay: &mut SnapshotReplay) -> anyhow::Result<bool> {
        let changed = self.apply_header(&mut replay.header)?;
        replay.history.extend_from_slice(&self.appended_history);
        Ok(changed)
    }

    /// Validate and advance the header without retaining the appended messages.
    pub(super) fn apply_header(&self, previous: &mut SessionSnapshot) -> anyhow::Result<bool> {
        if previous.session_id() != &self.session_id {
            anyhow::bail!(
                "snapshot delta session id '{}' does not match base session id '{}'",
                self.session_id,
                previous.session_id()
            );
        }
        if previous.revision() != self.base_revision {
            anyhow::bail!(
                "snapshot delta base revision {} does not match previous revision {}",
                self.base_revision,
                previous.revision()
            );
        }
        if self.revision < self.base_revision {
            anyhow::bail!(
                "snapshot delta revision {} precedes base revision {}",
                self.revision,
                self.base_revision
            );
        }

        let mut snapshot = SessionSnapshot::new(
            self.session_id.clone(),
            self.revision,
            Vec::new(),
            self.provider.clone(),
            self.compaction.clone(),
        );
        for (key, value) in self
            .metadata
            .as_deref()
            .unwrap_or_else(|| previous.metadata())
        {
            snapshot = snapshot.with_metadata(key.clone(), value.clone());
        }
        if let Some(prompt_cache_key) = &self.prompt_cache_key {
            snapshot = snapshot.with_prompt_cache_key(prompt_cache_key);
        }
        let changed = snapshot != *previous || !self.appended_history.is_empty();
        *previous = snapshot;
        Ok(changed)
    }
}
