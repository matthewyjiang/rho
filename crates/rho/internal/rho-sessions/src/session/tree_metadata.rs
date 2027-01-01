//! Child settings belong to the newest revision, even after a rewind. Copy
//! untouched ranges verbatim; only the affected nodes need decoding.
use super::{
    records::{RecordReader, Restore, RestorePlan},
    NodeBody, NodeId, SessionEntry, SessionTree, Span, StoredStateTransition,
};
use anyhow::Context;
use rho_sdk::SessionSnapshot;
use std::{
    collections::HashMap,
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
};
use tempfile::NamedTempFile;

pub(in crate::session) struct MetadataEdit {
    id: NodeId,
    span: Span,
    header: Option<RestorePlan>,
    pin: bool,
}

impl SessionTree {
    pub(in crate::session) fn metadata_edits(&self) -> anyhow::Result<Vec<MetadataEdit>> {
        let Some(last) = self.order.last() else {
            return Ok(Vec::new());
        };
        let revision = self.nodes[last].revision();
        let mut edits = Vec::new();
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
            edits.push(MetadataEdit {
                id: node.id().clone(),
                span,
                header: delta.then(|| self.restore_plan(node.id())).transpose()?,
                pin,
            });
        }
        Ok(edits)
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
    lengths: HashMap<NodeId, usize>,
}

impl Replacement {
    pub(in crate::session) fn stage(
        path: &Path,
        edits: Vec<MetadataEdit>,
        entries: &[(&str, &str)],
    ) -> anyhow::Result<Self> {
        let mut file =
            NamedTempFile::new_in(path.parent().context("session has no parent directory")?)?;
        crate::session::persistence::set_private_file_permissions(file.as_file())?;
        let mut source = File::open(path)?;
        let mut reader = RecordReader::default();
        let mut lengths = HashMap::new();
        let mut at = 0;
        for edit in edits {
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
                    let original = edit
                        .header
                        .context("settings record changed")?
                        .read_with(&mut reader, Restore::Header)?;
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
        Ok(Self { file, lengths })
    }

    pub(in crate::session) fn publish(
        self,
        path: &Path,
        tree: &mut SessionTree,
        entries: &[(&str, &str)],
    ) -> anyhow::Result<()> {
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
        Ok(())
    }
}
