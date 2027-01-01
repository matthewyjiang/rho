//! The append cursor needs the model's current state, not every snapshot
//! that preceded it. A branch read takes an owned plan out of the cursor
//! before reading the checkpoint and its deltas.
use std::{
    collections::HashMap,
    fs::File,
    hash::{DefaultHasher, Hasher},
    io::{Read, Seek, SeekFrom},
    path::Path,
    sync::Arc,
};

use anyhow::Context as _;
use rho_sdk::SessionSnapshot;

use super::{NodeId, SessionEntry, SessionTree, StoredStateTransition};
use crate::session::{
    snapshot_delta::SnapshotReplay,
    snapshot_refs::{self, HistoryRun},
};

#[derive(Clone, Copy, Debug)]
pub(in crate::session) struct Span {
    offset: u64,
    length: usize,
    fingerprint: u64,
}

impl Span {
    pub(in crate::session) fn new(offset: u64, bytes: &[u8]) -> Self {
        let mut hash = DefaultHasher::new();
        hash.write(bytes);
        Self {
            offset,
            length: bytes.len(),
            fingerprint: hash.finish(),
        }
    }
}

#[derive(Clone, Debug)]
pub(super) enum NodeBody {
    Resident(Arc<StoredStateTransition>),
    Stored {
        span: Span,
        inline_len: usize,
        checkpoint: Option<Arc<[HistoryRun]>>,
    },
}

impl NodeBody {
    pub(super) fn resident(&self) -> Option<&StoredStateTransition> {
        match self {
            Self::Resident(value) => Some(value),
            Self::Stored { .. } => None,
        }
    }
}

impl super::RestoredNode {
    /// A delta has no checkpoint. An ordinary checkpoint has no runs.
    pub(in crate::session) fn inline_sources(&self) -> (usize, Option<&[HistoryRun]>) {
        match &self.record.transition {
            NodeBody::Resident(value) => (
                value.model_messages().len(),
                match value.as_ref() {
                    StoredStateTransition::Snapshot { .. } => Some(&[]),
                    StoredStateTransition::SnapshotRefs(checkpoint) => Some(&checkpoint.runs),
                    StoredStateTransition::SnapshotDelta { .. } => None,
                },
            ),
            NodeBody::Stored {
                inline_len,
                checkpoint,
                ..
            } => (*inline_len, checkpoint.as_deref()),
        }
    }

    fn retire(&mut self, span: Span) {
        let (inline_len, checkpoint) = self.inline_sources();
        self.record.transition = NodeBody::Stored {
            span,
            inline_len,
            checkpoint: checkpoint.map(Arc::from),
        };
    }
}

impl SessionTree {
    pub(in crate::session) fn note_record(&mut self, span: Span) {
        let id = self.order.last().expect("just inserted");
        let node = self.nodes.get_mut(id).expect("just inserted");
        if self.source.is_some() {
            self.off_branch_metadata = None;
            node.retire(span);
        } else {
            node.span = Some(span);
        }
    }

    pub(in crate::session) fn index_records(&mut self, path: &Path) {
        if self.source.is_some() {
            return;
        }
        if self.order.last() != self.active_leaf_id.as_ref() {
            self.off_branch_metadata = self.newest_metadata().cloned();
        }
        self.source = Some(path.into());
        for node in self.nodes.values_mut() {
            if let Some(span) = node.span.take() {
                node.retire(span);
            }
        }
    }

    pub(in crate::session) fn restore_plan(&self, target: &NodeId) -> anyhow::Result<RestorePlan> {
        let mut records = Vec::new();
        let mut sources = HashMap::new();
        let mut id = target;
        loop {
            let node = self
                .node(id)
                .with_context(|| format!("cannot select missing session node '{id}'"))?;
            let body = &node.record.transition;
            records.push((id.clone(), body.clone()));
            if let Some(runs) = node.inline_sources().1 {
                if let NodeBody::Stored { .. } = body {
                    for run in runs {
                        let NodeBody::Stored { span, .. } = &self
                            .node(&run.source)
                            .context("missing checkpoint source")?
                            .record
                            .transition
                        else {
                            anyhow::bail!("checkpoint refers to a later record");
                        };
                        sources.insert(run.source.clone(), *span);
                    }
                }
                break;
            }
            id = node.parent_id().context("delta without parent")?;
        }
        Ok(RestorePlan {
            path: self.source.clone(),
            records,
            sources,
        })
    }
}

pub(in crate::session) struct RestorePlan {
    path: Option<Arc<Path>>,
    records: Vec<(NodeId, NodeBody)>,
    sources: HashMap<NodeId, Span>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Restore {
    Header,
    Model,
}

impl RestorePlan {
    pub(in crate::session) fn read(self) -> anyhow::Result<SessionSnapshot> {
        self.read_with(&mut RecordReader::default(), Restore::Model)
    }

    pub(super) fn read_with(
        self,
        reader: &mut RecordReader,
        restore: Restore,
    ) -> anyhow::Result<SessionSnapshot> {
        let mut replay = None;
        for (id, body) in self.records.into_iter().rev() {
            let mut read;
            let value = match body {
                NodeBody::Resident(ref value) => value.as_ref(),
                NodeBody::Stored { span, .. } => {
                    let path = self.path.as_deref().context("missing session file")?;
                    read = reader.read(path, span, &id)?;
                    if let (Restore::Model, StoredStateTransition::SnapshotRefs(checkpoint)) =
                        (restore, &mut read.transition)
                    {
                        checkpoint.resolved = Some(snapshot_refs::expand(
                            &checkpoint.snapshot,
                            checkpoint.history_len,
                            &checkpoint.runs,
                            |id| {
                                let span =
                                    self.sources.get(id).context("missing snapshot source")?;
                                Ok(reader
                                    .read(path, *span, id)?
                                    .transition
                                    .model_messages()
                                    .to_vec())
                            },
                        )?);
                    }
                    &read.transition
                }
            };
            match value {
                StoredStateTransition::SnapshotRefs(checkpoint) if restore == Restore::Header => {
                    replay = Some(SnapshotReplay::new(&checkpoint.snapshot, Vec::new()));
                }
                StoredStateTransition::Snapshot { .. } | StoredStateTransition::SnapshotRefs(_) => {
                    let snapshot = value.restored_snapshot()?;
                    let history = match restore {
                        Restore::Model => snapshot.history().to_vec(),
                        Restore::Header => Vec::new(),
                    };
                    replay = Some(SnapshotReplay::new(snapshot, history));
                }
                StoredStateTransition::SnapshotDelta { delta } => {
                    let replay = replay.as_mut().context("missing checkpoint")?;
                    match restore {
                        Restore::Model => delta.apply(replay)?,
                        Restore::Header => delta.apply_header(&mut replay.header)?,
                    };
                }
            }
        }
        Ok(replay.context("missing checkpoint")?.into_snapshot())
    }
}

#[derive(Default)]
pub(super) struct RecordReader {
    file: Option<File>,
    bytes: Vec<u8>,
}

impl RecordReader {
    pub(super) fn read(
        &mut self,
        path: &Path,
        span: Span,
        id: &NodeId,
    ) -> anyhow::Result<super::SessionNode> {
        let bytes = &mut self.bytes;
        let file = match &mut self.file {
            Some(file) => file,
            None => self
                .file
                .insert(File::open(path).context("could not open this part of the session")?),
        };
        file.seek(SeekFrom::Start(span.offset))?;
        bytes.resize(span.length, 0);
        file.read_exact(bytes)
            .context("could not read this part of the session")?;
        match serde_json::from_slice(bytes).context("could not read this part of the session")? {
            SessionEntry::Node { node }
                if node.id == *id
                    && Span::new(span.offset, bytes).fingerprint == span.fingerprint =>
            {
                Ok(node)
            }
            _ => anyhow::bail!("the session file changed while reading this part of its history"),
        }
    }
}
