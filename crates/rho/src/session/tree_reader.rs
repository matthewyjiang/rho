//! Reads a session's tree beside whoever has it open, or from its file
//! alone.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
};

use super::{
    append_cursor::AppendCursor,
    engine_change::runs_on_rho,
    layout::{session_id_from_path, session_root_in},
    persistence::{SessionEntry, SessionStore},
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

impl Session {
    /// The file of the session saved under exactly `id` in any workspace of
    /// `rho_home`, or `None` when nothing is, for [`read_saved_tree`].
    pub(crate) fn file_of(rho_home: &Path, id: &str) -> anyhow::Result<Option<PathBuf>> {
        SessionStore::file_of(&session_root_in(rho_home), id)
    }
}

/// The tree the session file at `path` holds, as last saved, or `None` for
/// a session another runtime than Rho's own loop runs, whose file holds no
/// tree of its turns.
///
/// It takes no lock and no lease and writes nothing, so the session may be
/// open, here or in another process, and saving: a save not yet whole is
/// left out, as one a crash cut off is. The file is read at once and then
/// parsed, so it is open no longer than the read: Windows may refuse to
/// replace an open file, as a handoff to another runtime replaces this one.
pub(crate) fn read_saved_tree(path: &Path) -> anyhow::Result<Option<SessionTree>> {
    let contents = fs::read(path)?;
    let mut header = None;
    let id = session_id_from_path(path);
    let tree = SessionTree::read(contents.as_slice(), id.as_deref(), |entry| {
        if let SessionEntry::Session { engine, .. } = entry {
            header.clone_from(engine);
        }
        Ok(())
    })?;
    Ok(runs_on_rho(header.as_ref(), tree.latest_handoff()?).then_some(tree))
}

#[cfg(test)]
#[path = "tree_reader_tests.rs"]
mod tests;
