//! A checkpoint may copy runs from earlier records, never from a reconstructed
//! history. A reader with file offsets can fetch each source in one read.
use std::collections::{HashMap, HashSet};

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
    source: NodeId,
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
    let mut sources = HashMap::new();
    let mut history = Vec::new();
    let mut rest = inline.history();
    for run in runs {
        let Some((before, after)) = run
            .at
            .checked_sub(history.len())
            .and_then(|gap| rest.split_at_checked(gap))
        else {
            anyhow::bail!("invalid snapshot history run at {}", run.at);
        };
        history.extend_from_slice(before);
        rest = after;
        let (messages, used) = match sources.entry(&run.source) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert((source(&run.source)?, 0))
            }
        };
        anyhow::ensure!(
            run.start >= *used,
            "snapshot repeats messages from '{}'",
            run.source
        );
        let Some(copy) = messages
            .get(run.start..)
            .and_then(|tail| tail.get(..run.count))
            .filter(|slice| !slice.is_empty())
        else {
            anyhow::bail!(
                "snapshot source '{}' has {} inline messages, cannot copy {} from {}",
                run.source,
                messages.len(),
                run.count,
                run.start
            );
        };
        *used = run.start + run.count;
        history.extend_from_slice(copy);
    }
    history.extend_from_slice(rest);
    anyhow::ensure!(
        history.len() == history_len,
        "snapshot expects {history_len} messages, found {}",
        history.len()
    );
    Ok(SnapshotReplay::new(inline, history).into_snapshot())
}

impl SessionTree {
    pub(super) fn expand_checkpoint(
        &self,
        parent: &NodeId,
        snapshot: &SessionSnapshot,
        history_len: usize,
        runs: &[HistoryRun],
    ) -> anyhow::Result<SessionSnapshot> {
        let ancestors: HashSet<_> = self
            .path_to(parent)?
            .into_iter()
            .map(|node| node.id())
            .collect();
        expand(snapshot, history_len, runs, |id| {
            anyhow::ensure!(
                ancestors.contains(id),
                "snapshot source '{id}' is not an ancestor of this checkpoint"
            );
            Ok(self
                .node(id)
                .expect("ancestor exists")
                .transition()
                .model_messages()
                .to_vec())
        })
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
        let mut id = parent;
        let mut tail = Vec::new();
        let mut origins = loop {
            let node = self.node(id).expect("active path exists");
            let stored = node.transition();
            let inline = (0..stored.model_messages().len()).map(|index| (node.id(), index));
            match stored {
                StoredStateTransition::SnapshotDelta { .. } => {
                    tail.extend(inline.rev());
                    id = node.parent_id().expect("delta has a parent");
                }
                StoredStateTransition::Snapshot { .. } => break inline.collect::<Vec<_>>(),
                StoredStateTransition::SnapshotRefs(checkpoint) => {
                    let mut all = Vec::new();
                    let mut inline = inline;
                    for run in &checkpoint.runs {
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
            resolved: None,
        })))
    }
}
