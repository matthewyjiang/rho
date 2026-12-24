//! Reads a session's tree beside whoever has it open, or from its file
//! alone.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
};

use super::{
    append_cursor::AppendCursor,
    engine_change::engine_after,
    layout::{session_id_from_path, session_root_in},
    persistence::{SessionEntry, SessionStore},
    snapshot_store::read_cached_tree,
    tree::SessionTree,
    workspace_checkpoint::{
        CheckpointLimits, WorkspaceCheckpointStore, WorkspaceCheckpointSummary,
    },
    Session, SessionEngine,
};
use crate::{
    agent::AgentRuntime,
    subagent::{self, RecordedRuntime, RESULT_FILE_NAME},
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

/// Why a session's file has no tree of its turns: an agent on another
/// runtime runs them and keeps the conversation itself. `None` for a
/// runtime this rho cannot tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct KeptByAgent(pub(crate) Option<AgentRuntime>);

/// The tree the session file at `path`, under `rho_home`, holds, as last
/// saved, for a session Rho's own loop runs.
///
/// It takes no lock and no lease and writes nothing, so the session may be
/// open, here or in another process, and saving: a save not yet whole is
/// left out, as one a crash cut off is. The file is read at once and then
/// parsed, so it is open no longer than the read: Windows may refuse to
/// replace an open file, as a handoff to another runtime replaces this one.
pub(crate) fn read_saved_tree(
    rho_home: &Path,
    path: &Path,
) -> anyhow::Result<Result<SessionTree, KeptByAgent>> {
    let contents = fs::read(path)?;
    let mut header = None;
    let id = session_id_from_path(path);
    let tree = SessionTree::read(contents.as_slice(), id.as_deref(), |entry| {
        if let SessionEntry::Session { engine, .. } = entry {
            header.clone_from(engine);
        }
        Ok(())
    })?;
    let runtime = match engine_after(path, header, tree.latest_handoff()?, rho_home)? {
        None => return Ok(Ok(tree)),
        Some(SessionEngine::Acp { artifacts, .. }) => {
            let status = artifacts.directory(rho_home).join(RESULT_FILE_NAME);
            match subagent::read_status(&status).and_then(|status| status.runtime) {
                Some(RecordedRuntime::Known(runtime)) => Some(runtime),
                Some(RecordedRuntime::Retired(_)) | None => None,
            }
        }
        Some(SessionEngine::AcpSession { .. } | SessionEngine::AgentSession { .. }) => {
            AgentRuntime::try_from(tree.runtime()?).ok()
        }
        Some(SessionEngine::Unknown) => None,
    };
    Ok(Err(KeptByAgent(runtime)))
}

#[cfg(test)]
#[path = "tree_reader_tests.rs"]
mod tests;
