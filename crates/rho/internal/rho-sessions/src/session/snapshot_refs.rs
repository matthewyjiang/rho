//! A checkpoint may copy runs from earlier records, never from a reconstructed
//! history. A reader with file offsets can fetch each source in one read.
use std::collections::HashMap;

use rho_providers::model::Message;
use rho_sdk::SessionSnapshot;
use serde::{Deserialize, Serialize};

use super::{
    snapshot_delta::SnapshotReplay,
    tree::{NodeId, SessionTree, StoredStateTransition},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Checkpoint {
    pub(super) snapshot: SessionSnapshot,
    pub(super) history_len: usize,
    pub(super) runs: Vec<HistoryRun>,
    #[serde(skip)]
    pub(super) resolved: Option<SessionSnapshot>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct HistoryRun {
    at: usize,
    pub(super) source: NodeId,
    start: usize,
    count: usize,
}

/// `source` must check ancestry and return only messages stored inline there.
pub(super) fn expand(
    inline: &SessionSnapshot,
    history_len: usize,
    runs: &[HistoryRun],
    mut source: impl FnMut(&NodeId) -> anyhow::Result<Vec<Message>>,
) -> anyhow::Result<SessionSnapshot> {
    // Read a source once and keep only the runs we need, not every message
    // from every checkpoint that contributed to this one.
    let mut copied = HashMap::new();
    for (id, group) in layout(inline.history().len(), history_len, runs)? {
        let messages = source(id)?;
        for run in group {
            let range = run.range(messages.len())?;
            copied.insert(run.at, messages[range].to_vec());
        }
    }
    let mut history = Vec::new();
    let mut rest = inline.history();
    for run in runs {
        let (before, after) = rest.split_at(run.at - history.len());
        history.extend_from_slice(before);
        history.extend(copied.remove(&run.at).expect("validated run"));
        rest = after;
    }
    history.extend_from_slice(rest);
    Ok(SnapshotReplay::new(inline, history).into_snapshot())
}

/// Check ancestry and ranges without loading any source messages.
pub(super) fn validate(
    inline_len: usize,
    history_len: usize,
    runs: &[HistoryRun],
    mut source_len: impl FnMut(&NodeId) -> anyhow::Result<usize>,
) -> anyhow::Result<()> {
    for (id, group) in layout(inline_len, history_len, runs)? {
        let available = source_len(id)?;
        for run in group {
            run.range(available)?;
        }
    }
    Ok(())
}

impl HistoryRun {
    fn range(&self, available: usize) -> anyhow::Result<std::ops::Range<usize>> {
        anyhow::ensure!(
            self.count != 0
                && self
                    .start
                    .checked_add(self.count)
                    .is_some_and(|end| end <= available),
            "snapshot source '{}' has {available} inline messages, cannot copy {} from {}",
            self.source,
            self.count,
            self.start
        );
        Ok(self.start..self.start + self.count)
    }
}

fn layout(
    inline_len: usize,
    history_len: usize,
    runs: &[HistoryRun],
) -> anyhow::Result<HashMap<&NodeId, Vec<&HistoryRun>>> {
    let mut sources: HashMap<&NodeId, Vec<&HistoryRun>> = HashMap::new();
    let mut len = inline_len;
    let mut end = 0;
    for run in runs {
        anyhow::ensure!(
            run.at >= end && run.at <= len,
            "invalid snapshot history run at {}",
            run.at
        );
        let group = sources.entry(&run.source).or_default();
        if let Some(previous) = group.last() {
            anyhow::ensure!(
                run.start
                    .checked_sub(previous.start)
                    .is_some_and(|gap| gap >= previous.count),
                "snapshot repeats messages from '{}'",
                run.source
            );
        }
        group.push(run);
        len = len
            .checked_add(run.count)
            .ok_or_else(|| anyhow::anyhow!("snapshot history length overflow"))?;
        end = run.at + run.count;
    }
    anyhow::ensure!(
        len == history_len,
        "snapshot expects {history_len} messages, found {len}"
    );
    Ok(sources)
}

impl SessionTree {
    /// Inline locations in a validated model, without expanding any checkpoint.
    pub(super) fn history_origins<'a>(&'a self, parent: &'a NodeId) -> Vec<(&'a NodeId, usize)> {
        let mut id = parent;
        let mut tail = Vec::new();
        let mut origins = loop {
            let node = self.node(id).expect("active path exists");
            let (inline_len, checkpoint) = node.inline_sources();
            let inline = (0..inline_len).map(|index| (node.id(), index));
            match checkpoint {
                None => {
                    tail.extend(inline.rev());
                    id = node.parent_id().expect("delta has a parent");
                }
                Some(runs) => {
                    let mut all = Vec::new();
                    let mut inline = inline;
                    for run in runs {
                        all.extend(inline.by_ref().take(run.at - all.len()));
                        all.extend(
                            (run.start..run.start + run.count).map(|index| (&run.source, index)),
                        );
                    }
                    all.extend(inline);
                    break all;
                }
            }
        };
        origins.extend(tail.into_iter().rev());
        origins
    }

    /// Reconstruct the origins of just the current model context, stopping at
    /// the nearest checkpoint. Deltas already name their own inline tail.
    pub(super) fn checkpoint(
        &mut self,
        snapshot: &SessionSnapshot,
    ) -> anyhow::Result<StoredStateTransition> {
        let full = || StoredStateTransition::Snapshot {
            snapshot: Box::new(snapshot.clone()),
        };
        self.ensure_active_state()?;
        let Some(parent) = self.active_leaf_id() else {
            return Ok(full());
        };
        let origins = self.history_origins(parent);
        let mut runs: Vec<HistoryRun> = Vec::new();
        let mut inline = Vec::new();
        let previous = self.active_state().expect("materialized parent");
        for (at, (message, earlier)) in
            super::tree::matching_messages(snapshot.history(), &previous.model).enumerate()
        {
            let Some(index) = earlier else {
                inline.push(message.clone());
                continue;
            };
            let (source, start) = origins[index];
            match runs.last_mut() {
                Some(run)
                    if run.at + run.count == at
                        && &run.source == source
                        && run.start + run.count == start =>
                {
                    run.count += 1
                }
                _ => runs.push(HistoryRun {
                    at,
                    source: source.clone(),
                    start,
                    count: 1,
                }),
            }
        }
        if runs.is_empty() {
            return Ok(full());
        }
        Ok(StoredStateTransition::SnapshotRefs(Box::new(Checkpoint {
            snapshot: SnapshotReplay::new(snapshot, inline).into_snapshot(),
            history_len: snapshot.history().len(),
            runs,
            resolved: Some(snapshot.clone()),
        })))
    }
}
