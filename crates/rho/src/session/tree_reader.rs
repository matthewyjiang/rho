//! Reads an open session's tree beside whoever has it open.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex, Weak},
};

use super::{
    append_cursor::AppendCursor,
    snapshot_store::read_cached_tree,
    tree::SessionTree,
    workspace_checkpoint::{
        CheckpointLimits, WorkspaceCheckpointStore, WorkspaceCheckpointSummary,
    },
    Session,
};

/// Reads the tree an open [`Session`] saves, sharing its cached tree and
/// the lock its saves take, so a read sees each save whole. It holds none
/// of the session's lease, not even while it reads: the session closes, and
/// may be deleted or opened again, whatever a reader does.
#[derive(Clone, Debug)]
pub(crate) struct TreeReader {
    id: String,
    path: PathBuf,
    /// Gone once the session closed.
    cursor: Weak<Mutex<AppendCursor>>,
}

impl TreeReader {
    pub(crate) fn of(session: &Session) -> Self {
        Self {
            id: session.id.clone(),
            path: session.path.clone(),
            cursor: Arc::downgrade(&session.write_lock),
        }
    }

    /// The summary of each workspace checkpoint the session took, in the
    /// order it took them.
    pub(crate) fn checkpoints(&self) -> anyhow::Result<Vec<WorkspaceCheckpointSummary>> {
        match WorkspaceCheckpointStore::at(&self.path, &self.id, CheckpointLimits::default())? {
            Some(store) => store.list(),
            None => Ok(Vec::new()),
        }
    }

    /// Runs `visit` on the tree as last saved, or returns `None` once the
    /// session closed. A save waits for `visit`.
    pub(crate) fn with_tree<R>(
        &self,
        visit: impl FnOnce(&SessionTree) -> anyhow::Result<R>,
    ) -> anyhow::Result<Option<R>> {
        let Some(cursor) = self.cursor.upgrade() else {
            return Ok(None);
        };
        read_cached_tree(&cursor, &self.path, visit).map(Some)
    }
}

#[cfg(test)]
#[path = "tree_reader_tests.rs"]
mod tests;
