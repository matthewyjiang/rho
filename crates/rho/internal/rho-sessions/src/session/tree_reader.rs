//! Reads a session's tree beside whoever has it open, or from its file
//! alone.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError, Weak},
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
use rho_other_agents::{
    agent_runtime::AgentRuntime,
    subagent::{self, RecordedRuntime, RESULT_FILE_NAME},
};

/// Reads the tree an open [`Session`] saves, sharing its cached tree and
/// the lock its saves take, so a read sees each save whole. It holds none
/// of the session's lease, not even while it reads: the session closes, and
/// may be deleted or opened again, whatever a reader does.
#[derive(Clone, Debug)]
pub struct TreeReader {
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

    pub(crate) fn feed_plan(
        &self,
        after: Option<&super::tree::DisplayRowOrigin>,
    ) -> anyhow::Result<Option<super::tree::DisplayPlan>> {
        let Some(cursor) = self.cursor.upgrade() else {
            return Ok(None);
        };
        super::snapshot_store::read_cached_tree_mut(&cursor, &self.path, |tree| {
            let Some(leaf) = tree.active_leaf_id() else {
                return Ok(None);
            };
            let plan = tree.display_plan(leaf, after)?;
            tree.release_display();
            Ok(Some(plan))
        })
    }

    #[cfg(test)]
    pub(crate) fn feed_rows(
        &self,
        after: Option<&super::tree::DisplayRowOrigin>,
    ) -> anyhow::Result<super::tree::DisplayRows> {
        self.feed_plan(after)?.unwrap_or_default().settled()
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

/// The cursors of the sessions open in this process, by transcript, in the
/// order they opened: a side chat opens a working session's a second time.
static OPEN: Mutex<BTreeMap<PathBuf, Vec<Weak<Mutex<AppendCursor>>>>> = Mutex::new(BTreeMap::new());

/// Lets [`with_tree_at`] find the session at `path`, open from now on.
pub(super) fn opened(path: &Path, cursor: &Arc<Mutex<AppendCursor>>) {
    let mut open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
    open.retain(|_, cursors| {
        cursors.retain(|cursor| cursor.strong_count() > 0);
        !cursors.is_empty()
    });
    let cursors = open.entry(path.to_owned()).or_default();
    cursors.push(Arc::downgrade(cursor));
}

/// Runs `visit` on the tree the transcript at `path` holds: the one its
/// session keeps while it is open in this process, as reading a long
/// transcript again after each save takes far longer. A save waits for
/// `visit`.
pub(super) fn with_tree_at<R>(
    path: &Path,
    visit: impl FnOnce(&SessionTree) -> anyhow::Result<R>,
) -> anyhow::Result<R> {
    let open = OPEN.lock().unwrap_or_else(PoisonError::into_inner);
    let cursors = open.get(path);
    let cursor = cursors.and_then(|cursors| cursors.iter().find_map(Weak::upgrade));
    drop(open);
    match cursor {
        Some(cursor) => read_cached_tree(&cursor, path, visit),
        None => visit(&SessionTree::load_indexed(path)?),
    }
}

impl Session {
    /// The file of the session saved under exactly `id` in any workspace of
    /// `rho_home`, or `None` when nothing is, for [`read_saved_tree`].
    pub fn file_of(rho_home: &Path, id: &str) -> anyhow::Result<Option<PathBuf>> {
        SessionStore::file_of(&session_root_in(rho_home), id)
    }
}

/// Why a session's file has no tree of its turns: an agent on another
/// runtime runs them and keeps the conversation itself. `None` for a
/// runtime this rho cannot tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeptByAgent(pub Option<AgentRuntime>);

/// The tree the session file at `path`, under `rho_home`, holds, as last
/// saved, for a session Rho's own loop runs.
///
/// It takes no lock and no lease and writes nothing, so the session may be
/// open, here or in another process, and saving: a save not yet whole is
/// left out, as one a crash cut off is. The file is read at once and then
/// parsed, so it is open no longer than the read: Windows may refuse to
/// replace an open file, as a handoff to another runtime replaces this one.
pub fn read_saved_tree(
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
