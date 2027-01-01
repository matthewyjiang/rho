//! Child settings belong to the newest revision, even after a rewind. Copy
//! untouched ranges verbatim; only the affected nodes need decoding.
use super::{
    records::RecordReader, NodeBody, NodeId, SessionEntry, SessionTree, Span, StoredStateTransition,
};
use crate::session::append_cursor::CacheStamp;
use anyhow::Context;
use rho_sdk::SessionSnapshot;
use std::{
    collections::{BTreeMap, HashMap},
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
    sync::Arc,
};
use tempfile::NamedTempFile;

type Map = Arc<BTreeMap<String, String>>;
struct Edit {
    id: NodeId,
    span: Span,
    pin: bool,
}

pub(in crate::session) struct MetadataEdits {
    edits: Vec<Edit>,
    ancestors: HashMap<NodeId, Span>,
    resolved: HashMap<NodeId, Map>,
}

impl MetadataEdits {
    /// Omission inherits the complete parent map. Follow only that chain,
    /// sharing its answer across display-only saves on the same revision.
    fn inherited(
        &mut self,
        reader: &mut RecordReader,
        path: &Path,
        mut id: NodeId,
    ) -> anyhow::Result<Map> {
        let mut chain = Vec::new();
        let map = loop {
            if let Some(map) = self.resolved.get(&id) {
                break map.clone();
            }
            let span = *self.ancestors.get(&id).context("missing settings source")?;
            let node = reader.read(path, span, &id)?;
            chain.push(id);
            match node.transition {
                StoredStateTransition::Snapshot { snapshot } => {
                    break Arc::new(snapshot.metadata().clone())
                }
                StoredStateTransition::SnapshotRefs(checkpoint) => {
                    break Arc::new(checkpoint.snapshot.metadata().clone())
                }
                StoredStateTransition::SnapshotDelta { delta } => {
                    if let Some(map) = delta.saved_metadata() {
                        break map;
                    }
                    id = node.parent_id.context("missing settings parent")?;
                }
            }
        };
        for id in chain {
            self.resolved.insert(id, map.clone());
        }
        Ok(map)
    }
}

impl SessionTree {
    pub(in crate::session) fn metadata_edits(&self) -> anyhow::Result<Option<MetadataEdits>> {
        let Some(last) = self.order.last() else {
            return Ok(None);
        };
        let revision = self.nodes[last].revision();
        let mut edits = Vec::new();
        let mut ancestors = HashMap::new();
        for node in self.nodes_in_storage_order() {
            let pin = node.revision() != revision;
            let delta = node.inline_sources().1.is_none();
            // Preserve an inheriting child on another branch when changing
            // its parent. The change must stop at the revision boundary.
            if pin
                && !(delta
                    && node
                        .parent_id()
                        .is_some_and(|id| self.nodes[id].revision() == revision))
            {
                continue;
            }
            let NodeBody::Stored { span, .. } = node.record.transition else {
                anyhow::bail!("unindexed settings record")
            };
            edits.push(Edit {
                id: node.id().clone(),
                span,
                pin,
            });
            if delta && node.id() != last {
                let mut parent = node.parent_id();
                while let Some(id) = parent {
                    let earlier = &self.nodes[id];
                    let NodeBody::Stored {
                        span, checkpoint, ..
                    } = &earlier.record.transition
                    else {
                        anyhow::bail!("unindexed settings source")
                    };
                    if ancestors.insert(id.clone(), *span).is_some() || checkpoint.is_some() {
                        break;
                    }
                    parent = earlier.parent_id();
                }
            }
        }
        let newest = self.newest_metadata().context("missing settings")?;
        Ok(Some(MetadataEdits {
            edits,
            ancestors,
            resolved: HashMap::from([(last.clone(), Arc::new(newest.clone()))]),
        }))
    }
}

fn update(snapshot: &mut SessionSnapshot, entries: &[(&str, &str)]) {
    let mut changed = snapshot.clone();
    for &(key, value) in entries {
        changed = changed.with_metadata(key, value);
    }
    *snapshot = changed;
}

pub(in crate::session) struct Replacement {
    file: NamedTempFile,
    stamp: CacheStamp,
    lengths: HashMap<NodeId, usize>,
}

impl Replacement {
    pub(in crate::session) fn stage(
        path: &Path,
        mut edits: MetadataEdits,
        entries: &[(&str, &str)],
    ) -> anyhow::Result<Self> {
        let mut file =
            NamedTempFile::new_in(path.parent().context("session has no parent directory")?)?;
        crate::session::persistence::set_private_file_permissions(file.as_file())?;
        let mut source = File::open(path)?;
        let mut reader = RecordReader::default();
        let mut lengths = HashMap::new();
        let mut at = 0;
        for edit in std::mem::take(&mut edits.edits) {
            let bytes = edit.span.offset - at;
            anyhow::ensure!(
                io::copy(&mut (&source).take(bytes), &mut file)? == bytes,
                "incomplete settings record"
            );
            at = edit.span.offset + edit.span.length as u64;
            source.seek(SeekFrom::Start(at))?;
            let mut node = reader.read(path, edit.span, &edit.id)?;
            let entries = if edit.pin { &[][..] } else { entries };
            match &mut node.transition {
                StoredStateTransition::Snapshot { snapshot } => update(snapshot, entries),
                StoredStateTransition::SnapshotRefs(checkpoint) => {
                    update(&mut checkpoint.snapshot, entries)
                }
                StoredStateTransition::SnapshotDelta { delta } => {
                    let original = match delta
                        .saved_metadata()
                        .or_else(|| edits.resolved.get(&edit.id).cloned())
                    {
                        Some(map) => map,
                        None => edits.inherited(
                            &mut reader,
                            path,
                            node.parent_id.clone().context("missing settings parent")?,
                        )?,
                    };
                    edits.resolved.insert(edit.id.clone(), original.clone());
                    delta.replace_metadata(&original, entries);
                }
            }
            let mut record = serde_json::to_vec(&SessionEntry::Node { node })?;
            record.push(b'\n');
            file.write_all(&record)?;
            lengths.insert(edit.id, record.len());
        }
        io::copy(&mut source, &mut file)?;
        file.as_file().sync_all()?;
        let stamp = CacheStamp::of(file.path());
        Ok(Self {
            file,
            lengths,
            stamp,
        })
    }

    pub(in crate::session) fn publish(
        self,
        path: &Path,
        tree: &mut SessionTree,
        entries: &[(&str, &str)],
    ) -> anyhow::Result<CacheStamp> {
        // Only a settings rewrite moves records named by an existing feed.
        // Lock their locations over the rename, not the copy or the sync.
        let records: Vec<_> = tree
            .order
            .iter()
            .skip_while(|id| !self.lengths.contains_key(*id))
            .filter_map(|id| {
                tree.nodes[id]
                    .display_record
                    .get()
                    .map(|record| (id.clone(), record.clone()))
            })
            .collect();
        let locations: Vec<_> = records
            .iter()
            .map(|(id, record)| (id, record.location()))
            .collect();
        self.file.persist(path)?;
        let mut old_end = 0;
        let mut new_end = 0;
        for id in &tree.order {
            let node = tree.nodes.get_mut(id).expect("indexed node");
            let NodeBody::Stored { span, .. } = &mut node.record.transition else {
                unreachable!("indexed tree")
            };
            let offset = new_end + (span.offset - old_end);
            old_end = span.offset + span.length as u64;
            span.offset = offset;
            if let Some(length) = self.lengths.get(id) {
                span.length = *length;
            }
            new_end = offset + span.length as u64;
        }
        for (id, mut location) in locations {
            if let NodeBody::Stored { span, .. } = tree.nodes[id].record.transition {
                *location = span;
            }
        }
        tree.source = Some(path.into());
        if let Some(metadata) = &mut tree.off_branch_metadata {
            for &(key, value) in entries {
                metadata.insert(key.to_owned(), value.to_owned());
            }
        }
        if tree.active_leaf_id().map(|id| tree.nodes[id].revision())
            == tree.order.last().map(|id| tree.nodes[id].revision())
        {
            if let Some(replay) = &mut tree.active_replay {
                update(&mut replay.header, entries);
            }
            if let Some(snapshot) = tree
                .active_state
                .as_mut()
                .and_then(|state| state.snapshot.as_mut())
            {
                update(snapshot, entries);
            }
        }
        Ok(self.stamp)
    }
}
