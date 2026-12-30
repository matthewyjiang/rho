use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
#[cfg(test)]
use std::{fs, io::Write};

#[cfg(test)]
use uuid::Uuid;

#[cfg(test)]
use rho_providers::model::ContentBlock;
use rho_providers::model::Message;
#[cfg(test)]
use rho_sdk::{CompactionState, Revision, SessionId};

mod agent_identity;
mod append_cursor;
pub(crate) mod catalog;
pub(crate) mod child_choice;
pub(crate) mod clearing;
mod delete;
mod display_marks;
mod display_rows;
mod engine;
mod engine_change;
mod file_record;
mod folder_check;
mod id_match;
mod index;
mod instructions;
mod layout;
mod lease;
mod left_on_disk;
mod loaded_history;
mod mark;
mod persistence;
mod person_facing;
pub(crate) mod recall;
pub(crate) mod search;
mod search_dates;
mod search_evidence;
pub(crate) mod search_index;
mod search_journal;
pub(crate) mod search_page;
pub(crate) mod search_refresh;
mod search_scope;
mod search_window;
pub(crate) mod seen_files;
pub(crate) mod settled_turn;
mod snapshot_delta;
mod snapshot_store;
#[cfg(test)]
#[path = "session_summary_tests.rs"]
mod summary_tests;
#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
mod title;
mod transcript;
pub(crate) mod tree;
mod tree_reader;
#[cfg(test)]
#[path = "session_tree_tests.rs"]
mod tree_tests;
pub(crate) mod uploads;
#[cfg(test)]
#[path = "session_version_tests.rs"]
mod version_tests;
pub(crate) mod workspace_checkpoint;
mod workspace_scope;

use append_cursor::AppendCursor;
#[cfg(test)]
use layout::encode_cwd;
pub(crate) use layout::session_root_in;
use persistence::{discord_text, parse_timestamp, session_root, unix_timestamp_secs, SessionStore};
#[cfg(test)]
use persistence::{
    read_entries, session_dir_in_root, summarize_session_file, SessionEntry, MAX_SESSION_VERSION,
};

pub(crate) use agent_identity::{SavedAgent, SavedRoot};
pub use delete::{is_cross_project, DeleteOptions, DeleteOutcome};
pub(crate) use delete::{BatchDeleteOutcome, CleanupOutcome, ExactDelete, RunNotFinished};
pub(crate) use engine::{PromptRow, RunArtifacts, SessionEngine};
pub(crate) use engine_change::{HandedOff, TurnEngine};
pub(crate) use id_match::SavedInManyWorkspaces;
pub(crate) use lease::{is_held_alone, InUseBy, SessionInUse};
use lease::{LeasePurpose, SessionLease};
pub(crate) use mark::{NewMark, SessionMark};
pub(crate) use persistence::{discord_line, discord_writer, NoSessionFound};
pub(crate) use snapshot_delta::SnapshotReplay;
pub(crate) use title::TitleRejected;
pub(crate) use transcript::SnapshotError;
pub(crate) use tree_reader::{read_saved_tree, KeptByAgent, TreeReader};
pub(crate) use workspace_scope::Workspace;

#[derive(Clone, Debug)]
pub struct Session {
    id: String,
    path: PathBuf,
    session_root: PathBuf,
    cwd: PathBuf,
    workspace_key: String,
    write_lock: Arc<Mutex<AppendCursor>>,
    prepared_instructions: instructions::Prepared,
    lease: SessionLease,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionSummary {
    pub id: String,
    pub path: PathBuf,
    pub cwd: PathBuf,
    pub created_at: u64,
    pub updated_at: u64,
    pub message_count: u64,
    pub title: Option<String>,
    pub first_user_message: Option<String>,
    pub last_user_message: Option<String>,
    /// Added directories as last saved, some possibly gone since.
    pub added_dirs: Vec<PathBuf>,
    /// The host that created the session; `None` for a file written before
    /// origins were recorded.
    pub origin: Option<SessionOrigin>,
    /// The id of the agent the session runs as, as its header names it:
    /// the one `/agent:` rebound it to, if one did, and `default` for the
    /// default agent. `None` for a file written before agents were recorded.
    pub agent: Option<String>,
    /// The session that started this one through session control, by id:
    /// see `SessionProvenance::started_by`.
    pub started_by: Option<String>,
    /// The runtime that runs the session's turns, where its file names one:
    /// the one the latest handoff on the active branch moved them to, else
    /// the one its header names. `None` leaves it to [`Self::agent`]
    /// ([`Self::runtime`]).
    pub(crate) runs_on: Option<rho_protocol::AgentRuntime>,
    /// How a person has marked the session, if they have. Kept in the
    /// index alone: a summary read from the transcript has none.
    pub(crate) mark: Option<SessionMark>,
}

/// Which host created a session, recorded on its header when its file is
/// created so listings can tell the sessions a person had from the ones a
/// program ran.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SessionOrigin {
    /// The interactive TUI.
    Interactive,
    /// An ACP client, such as Zed or T3 Code, before `rho acp` became a
    /// daemon client (#1670); its sessions now record [`Self::Daemon`].
    Acp,
    /// A session a daemon client started. Whether frontends pass their own
    /// origin once the TUI (#1667) and ACP (#1670) run through the daemon is
    /// decided there.
    Daemon,
    /// `rho run`.
    Run,
    /// A Rho subagent a parent session started.
    Subagent,
    /// An agent node of a workflow run.
    WorkflowNode,
    /// A fork of a saved session, a side conversation a client opened
    /// beside it (`rho/session/fork`).
    Fork,
    /// A host a later Rho records that this one does not know. Reading it
    /// leniently keeps such sessions listable and resumable; this binary
    /// never creates it.
    #[serde(other)]
    Unknown,
}

impl SessionSummary {
    /// The runtime that runs the session's turns.
    pub(crate) fn runtime(&self) -> rho_protocol::AgentRuntime {
        self.runs_on
            .unwrap_or_else(|| crate::agent::session_engine(self.agent.as_deref()).into())
    }

    /// The channel it answers in as the bot of `rho_home`, or did, by id.
    pub(crate) fn bot_channel(&self, rho_home: &Path) -> Option<u64> {
        rho_bot::paths::bot_channel(&self.cwd, rho_home)
    }
}

impl SessionOrigin {
    /// Whether a person had the session, so person-facing listings show
    /// it. A script's `rho run` and a parent's subagents and workflow nodes
    /// are left out: whoever ran one already holds what it returned, and
    /// opening it by id still works. A fork is left out too: it belongs to
    /// the session it forks, and the client that opened it keeps its id. An
    /// origin this Rho does not know stays listed, like a file written
    /// before origins were recorded.
    pub(crate) fn is_person_facing(self) -> bool {
        match self {
            Self::Interactive | Self::Acp | Self::Daemon | Self::Unknown => true,
            Self::Run | Self::Subagent | Self::WorkflowNode | Self::Fork => false,
        }
    }
}

/// Where a new session came from, as its header records it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SessionProvenance {
    /// The host that created it.
    pub(crate) origin: SessionOrigin,
    /// The saved session that owns it, such as a subagent's parent or the
    /// session a fork forks, by its id and workspace: the same id can be
    /// saved in two workspaces. Deleting that session deletes this one with
    /// it.
    pub(crate) parent: Option<SessionTarget>,
    /// The session whose turn started this one through session control
    /// (`rho/session/new`'s `parent`), by id, which listings report so a
    /// client can show it under that session. Unlike `parent`, a delete
    /// never follows it: deleting the session that started this one leaves
    /// this one, still naming it.
    pub(crate) started_by: Option<String>,
}

impl From<SessionOrigin> for SessionProvenance {
    /// A session no other session started.
    fn from(origin: SessionOrigin) -> Self {
        Self {
            origin,
            parent: None,
            started_by: None,
        }
    }
}

/// Whether a new session is ever written to the session root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SessionPersistence {
    /// Written from its first save on, so it can be listed and reopened.
    Saved,
    /// Never written: no session file and no index row, so nothing is left
    /// to reopen. `rho run --no-save` runs this way, and so do the Rho
    /// subagents such a run starts, since their parent is nowhere on disk;
    /// its Claude subagents discard their Claude sessions.
    Ephemeral,
}

/// Exact identity for a session within its owning workspace. A child
/// session's header records its parent's as `{"id": …, "cwd": …}`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct SessionTarget {
    pub id: String,
    pub cwd: PathBuf,
}

impl SessionTarget {
    pub fn new(id: impl Into<String>, cwd: impl Into<PathBuf>) -> Self {
        Self {
            id: id.into(),
            cwd: cwd.into(),
        }
    }
}

/// Encoded workspace identity used for session folders and attach scoping.
pub(crate) fn workspace_key(cwd: &Path) -> String {
    layout::workspace_key(cwd)
}

/// The session saved under exactly `id` in `cwd`'s workspace; an error
/// when nothing is.
fn resolve_saved(cwd: &Path, id: &str) -> anyhow::Result<persistence::ResolvedSession> {
    SessionStore::new(&session_root()?, cwd)
        .resolve_exact_local(id)?
        .ok_or_else(|| anyhow::anyhow!("no session is saved under {id} in {}", cwd.display()))
}

impl SessionSummary {
    pub fn target(&self) -> SessionTarget {
        SessionTarget::new(self.id.clone(), self.cwd.clone())
    }

    /// Whether the session saved anything to resume. A session file exists
    /// from just before its first save, so a process killed in between (or
    /// an older Rho's unprompted ACP session) leaves an empty one.
    pub fn has_messages(&self) -> bool {
        self.message_count > 0
    }
}

/// Result of a successful session title update.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TitleUpdate {
    pub id: String,
    pub cwd: PathBuf,
    pub title: String,
}

/// A display-history message paired with the unix timestamp it was recorded at.
#[derive(Clone, Debug)]
pub struct ExportedMessage {
    pub timestamp: Option<u64>,
    pub message: Message,
}

/// Everything needed to render a session transcript outside the TUI.
#[derive(Clone, Debug)]
pub struct SessionExport {
    pub id: String,
    pub cwd: PathBuf,
    pub created_at: u64,
    pub updated_at: u64,
    pub title: Option<String>,
    pub messages: Vec<ExportedMessage>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SessionIndexRecord {
    pub(super) summary: SessionSummary,
    pub(super) file_size: Option<i64>,
    pub(super) file_mtime: Option<i64>,
    pub(super) node_count: u64,
    pub(super) branch_count: u64,
    pub(super) active_leaf_id: Option<String>,
    pub(super) effective_format_version: u32,
    /// The session that owns this one, which deleting deletes it with, from
    /// its header; `None` for a file written before parents were recorded.
    pub(super) parent_session: Option<SessionTarget>,
}

impl Session {
    /// Resolves a resume prefix, with the workspace the session belongs to,
    /// which is another project's when the prefix matched none here,
    /// without opening the session or taking its writer lease. Daemon
    /// clients leave opening to the daemon.
    pub(crate) fn resolve_target(cwd: &Path, id_prefix: &str) -> anyhow::Result<SessionTarget> {
        let root = session_root()?;
        let resolved = SessionStore::new(&root, cwd).resolve(id_prefix)?;
        Ok(SessionTarget::new(resolved.id, resolved.cwd))
    }

    /// The workspace the session saved under exactly `id` belongs to, from
    /// any workspace, or `None` when nothing is saved under it. Opening it
    /// there is [`Self::open_exact_in_workspace`].
    pub(crate) fn workspace_of(id: &str) -> anyhow::Result<Option<PathBuf>> {
        SessionStore::workspace_of(&session_root()?, id)
    }

    /// [`Self::workspace_of`] of each of `ids`, in order, among the sessions
    /// `rho_home` keeps, each with its own failure, reconciling the index at
    /// most once for all of them.
    pub(crate) fn workspaces_of(
        rho_home: &Path,
        ids: &[String],
    ) -> Vec<anyhow::Result<Option<PathBuf>>> {
        SessionStore::workspaces_of(&layout::session_root_in(rho_home), ids)
    }

    /// The ids of the sessions `rho_home` has files of, for telling which are
    /// gone: it fails rather than leave out one it could not look for.
    pub(crate) fn ids_on_disk(rho_home: &Path) -> anyhow::Result<HashSet<String>> {
        layout::ids_on_disk(&layout::session_root_in(rho_home))
    }

    /// The id and workspace of each session of `rho_home` that was written to
    /// at `since` or later, in Unix seconds, by any rho: it fails rather than
    /// leave out one it could not tell that of.
    pub(crate) fn changed_since(
        rho_home: &Path,
        since: u64,
    ) -> anyhow::Result<Vec<(String, PathBuf)>> {
        layout::changed_since(&layout::session_root_in(rho_home), since)
    }

    /// Opens the session saved under exactly `id` in `cwd`'s workspace, with
    /// its model history, or `None` when nothing is. `id` is never read as a
    /// prefix and no other workspace is searched.
    pub(crate) fn open_exact_in_workspace(
        cwd: &Path,
        id: &str,
    ) -> anyhow::Result<Option<(Self, Vec<Message>)>> {
        let session_root = session_root()?;
        let Some(resolved) = SessionStore::new(&session_root, cwd).resolve_exact_local(id)? else {
            return Ok(None);
        };
        Self::open_resolved_with_history(&session_root, resolved).map(Some)
    }

    #[cfg(test)]
    pub(crate) fn open_by_id_in_root(
        session_root: &Path,
        cwd: &Path,
        id_prefix: &str,
    ) -> anyhow::Result<(Self, Vec<Message>)> {
        let resolved = SessionStore::new(session_root, cwd).resolve(id_prefix)?;
        Self::open_resolved_with_history(session_root, resolved)
    }

    fn open_resolved_with_history(
        session_root: &Path,
        resolved: persistence::ResolvedSession,
    ) -> anyhow::Result<(Self, Vec<Message>)> {
        anyhow::ensure!(
            resolved.cwd.is_dir(),
            "session '{}' belongs to workspace {}, which is no longer an accessible directory. \
             Restore or recreate that directory and resume from there; its transcript \
             is preserved under ~/.rho/sessions.",
            resolved.id,
            resolved.cwd.display(),
        );
        let active_lease = lease::acquire(
            session_root,
            &resolved.cwd,
            &resolved.id,
            LeasePurpose::Open,
        )?;
        let stamp = append_cursor::CacheStamp::of(&resolved.path);
        let tree = tree::SessionTree::load(&resolved.path)?;
        let history = loaded_history::history_from_tree(&tree)?;
        let session = Self::from_parts_with_lease(
            session_root,
            resolved.cwd,
            resolved.id,
            resolved.path,
            active_lease,
        );
        session.cache_loaded_tree(tree, stamp);
        Ok((session, history))
    }

    pub(crate) fn tree_facts_by_id(
        cwd: &Path,
        id_prefix: &str,
    ) -> anyhow::Result<tree::SessionTreeFacts> {
        let store = SessionStore::new(&session_root()?, cwd);
        let resolved = store.resolve(id_prefix)?;
        Ok(resolved.tree()?.facts())
    }

    /// Metadata `key` of the session saved under exactly `id` in `cwd`'s
    /// workspace, as [`Self::session_metadata`] reads it, read without
    /// opening the session, which another process may hold. `None` when the
    /// session's last save did not record `key`; an error when nothing is
    /// saved under `id` there.
    pub(crate) fn session_metadata_by_id(
        cwd: &Path,
        id: &str,
        key: &str,
    ) -> anyhow::Result<Option<String>> {
        Ok(resolve_saved(cwd, id)?
            .tree()?
            .newest_node_metadata(key)
            .map(str::to_owned))
    }

    /// Whether a session is saved under exactly `id` in `cwd`'s workspace,
    /// looked up in that workspace alone, without opening it.
    pub(crate) fn is_saved_in_workspace(cwd: &Path, id: &str) -> anyhow::Result<bool> {
        Ok(SessionStore::new(&session_root()?, cwd)
            .resolve_exact_local(id)?
            .is_some())
    }

    /// The session that started the subagent saved under exactly `id` in
    /// `cwd`'s workspace, as its header records it, read without opening
    /// it, which another process may hold. `None` when it is no subagent's
    /// session, or its parent had no file when it started; an error when
    /// nothing is saved under `id` there.
    pub(crate) fn subagent_parent_by_id(
        cwd: &Path,
        id: &str,
    ) -> anyhow::Result<Option<SessionTarget>> {
        agent_identity::read_subagent_parent(&resolve_saved(cwd, id)?.path)
    }

    /// Session `id_prefix`'s saved tree, read without opening the session,
    /// which another process may hold.
    pub(crate) fn tree_by_id(cwd: &Path, id_prefix: &str) -> anyhow::Result<tree::SessionTree> {
        SessionStore::new(&session_root()?, cwd)
            .resolve(id_prefix)?
            .tree()
    }

    /// Session `id_prefix`'s workspace checkpoints, reached without opening
    /// the session, which another process may hold.
    pub(crate) fn workspace_checkpoint_store_by_id(
        cwd: &Path,
        id_prefix: &str,
    ) -> anyhow::Result<Option<workspace_checkpoint::WorkspaceCheckpointStore>> {
        let resolved = SessionStore::new(&session_root()?, cwd).resolve(id_prefix)?;
        workspace_checkpoint::WorkspaceCheckpointStore::at(
            &resolved.path,
            &resolved.id,
            workspace_checkpoint::CheckpointLimits::default(),
        )
    }

    pub fn export_by_id(cwd: &Path, id_prefix: &str) -> anyhow::Result<SessionExport> {
        Self::export_by_id_in_root(&session_root()?, cwd, id_prefix)
    }

    pub(crate) fn export_by_id_in_root(
        session_root: &Path,
        cwd: &Path,
        id_prefix: &str,
    ) -> anyhow::Result<SessionExport> {
        let store = SessionStore::new(session_root, cwd);
        let resolved = store.resolve(id_prefix)?;
        let (record, tree) = resolved.summary_with_tree(cwd)?;
        let title = SessionStore::new(session_root, &resolved.cwd)
            .title(&resolved.id)
            .ok()
            .flatten();

        Self::export_tree(
            tree,
            record.summary.id,
            record.summary.cwd,
            record.summary.created_at,
            record.summary.updated_at,
            title,
        )
    }

    fn export_tree(
        tree: tree::SessionTree,
        id: String,
        cwd: PathBuf,
        created_at: u64,
        updated_at: u64,
        title: Option<String>,
    ) -> anyhow::Result<SessionExport> {
        let messages = match tree.active_leaf_id() {
            Some(active_leaf_id) => loaded_history::insert_interrupted_display_placeholders(
                tree.projected_display(active_leaf_id)?,
            ),
            None => Vec::new(),
        };
        Ok(SessionExport {
            id,
            cwd,
            created_at,
            updated_at,
            title,
            messages: messages
                .into_iter()
                .map(|message| ExportedMessage {
                    timestamp: parse_timestamp(&message.timestamp),
                    message: match discord_text(message.message_origin.as_ref()) {
                        Some(said) => Message::user_text(said),
                        None => message.message,
                    },
                })
                .collect(),
        })
    }

    /// The host that created the session, or `None` for a file written
    /// before origins were recorded.
    pub(crate) fn origin(&self) -> anyhow::Result<Option<SessionOrigin>> {
        agent_identity::read_origin(&self.path)
    }

    /// The session this one forks, or `None` when it is not a fork.
    pub(crate) fn forked_from(&self) -> anyhow::Result<Option<SessionTarget>> {
        agent_identity::read_forked_from(&self.path)
    }

    /// [`Self::subagent_parent_by_id`] of this session.
    pub(crate) fn subagent_parent(&self) -> anyhow::Result<Option<SessionTarget>> {
        agent_identity::read_subagent_parent(&self.path)
    }

    /// Lists the sessions a person picks from in workspace `cwd`, newest
    /// first (see `person_facing.rs`).
    pub(crate) fn list(cwd: &Path) -> anyhow::Result<Vec<SessionSummary>> {
        Self::list_in_root(&session_root()?, cwd)
    }

    /// As [`Self::list`], across every workspace under the session root.
    pub(crate) fn list_all() -> anyhow::Result<Vec<SessionSummary>> {
        Self::list_all_in_root(&session_root()?)
    }

    /// Lists sessions whose recorded workspace path is no longer a directory.
    ///
    /// Permission and other metadata errors fail closed instead of treating an
    /// inaccessible workspace as deleted.
    pub(crate) fn list_missing_workspaces() -> anyhow::Result<Vec<SessionSummary>> {
        delete::list_missing_workspaces_in_root(&session_root()?)
    }

    pub(crate) fn cleanup_missing_targets(
        targets: &[SessionTarget],
        options: DeleteOptions,
    ) -> anyhow::Result<CleanupOutcome> {
        delete::cleanup_missing_targets_in_roots(
            &session_root()?,
            &rho_other_agents::paths::rho_dir()?.join("subagents"),
            targets,
            &options,
        )
    }

    /// Finds sessions by id prefix without a full cross-project resync.
    ///
    /// Local workspace matches win (same rule as delete/resume). Falls back to
    /// the global session index for other workspaces.
    pub fn find_by_id_prefix(cwd: &Path, id_prefix: &str) -> anyhow::Result<Vec<SessionSummary>> {
        Self::find_by_id_prefix_in_root(&session_root()?, cwd, id_prefix)
    }

    /// Sets a session title after local-then-global id resolution. A title
    /// that is empty once trimmed, holds a control character, or runs over
    /// its budget is refused as [`TitleRejected`].
    ///
    /// Returns the resolved session identity and the stored title so callers
    /// (CLI rename, notices) do not need a second lookup.
    pub fn set_title(cwd: &Path, id_prefix: &str, title: &str) -> anyhow::Result<TitleUpdate> {
        Self::set_title_in_root(&session_root()?, cwd, id_prefix, title)
    }

    /// Auto-title write: sets the title only if the session still has none.
    ///
    /// Returns `Ok(None)` when a manual title already exists (in-process lock or
    /// external `sessions rename`), so generated titles never overwrite it.
    pub(crate) fn set_generated_title(
        cwd: &Path,
        id_prefix: &str,
        title: &str,
    ) -> anyhow::Result<Option<TitleUpdate>> {
        Self::set_generated_title_in_root(&session_root()?, cwd, id_prefix, title)
    }

    /// Whether the resolved session already has a stored title.
    pub(crate) fn title_is_set(cwd: &Path, id_prefix: &str) -> anyhow::Result<bool> {
        Self::title_is_set_in_root(&session_root()?, cwd, id_prefix)
    }

    /// Stored title for the resolved session, if any.
    pub(crate) fn title(cwd: &Path, id_prefix: &str) -> anyhow::Result<Option<String>> {
        Self::title_in_root(&session_root()?, cwd, id_prefix)
    }

    /// Deletes one exact workspace-scoped session.
    pub fn delete_target(
        target: &SessionTarget,
        options: DeleteOptions,
    ) -> anyhow::Result<DeleteOutcome> {
        delete::delete_target_in_roots(
            &session_root()?,
            &rho_other_agents::paths::rho_dir()?.join("subagents"),
            target,
            &options,
        )
    }

    pub(crate) fn delete_targets(
        targets: &[SessionTarget],
        options: DeleteOptions,
    ) -> anyhow::Result<BatchDeleteOutcome> {
        delete::delete_targets_in_roots(
            &session_root()?,
            &rho_other_agents::paths::rho_dir()?.join("subagents"),
            targets,
            &options,
        )
    }

    fn set_title_in_root(
        session_root: &Path,
        cwd: &Path,
        id_prefix: &str,
        title: &str,
    ) -> anyhow::Result<TitleUpdate> {
        let title = title::checked(title)?;
        // Resolve local-first, then any workspace, so CLI rename matches rm/resume.
        let resolved = SessionStore::new(session_root, cwd).resolve(id_prefix)?;
        SessionStore::new(session_root, &resolved.cwd).set_title(&resolved.id, title)?;
        Ok(TitleUpdate {
            id: resolved.id,
            cwd: resolved.cwd,
            title: title.to_string(),
        })
    }

    fn set_generated_title_in_root(
        session_root: &Path,
        cwd: &Path,
        id_prefix: &str,
        title: &str,
    ) -> anyhow::Result<Option<TitleUpdate>> {
        let title = title.trim();
        if title.is_empty() {
            anyhow::bail!("title must not be empty");
        }
        let resolved = SessionStore::new(session_root, cwd).resolve(id_prefix)?;
        let store = SessionStore::new(session_root, &resolved.cwd);
        if !store.set_title_if_absent(&resolved.id, title)? {
            return Ok(None);
        }
        Ok(Some(TitleUpdate {
            id: resolved.id,
            cwd: resolved.cwd,
            title: title.to_string(),
        }))
    }

    fn title_is_set_in_root(
        session_root: &Path,
        cwd: &Path,
        id_prefix: &str,
    ) -> anyhow::Result<bool> {
        Ok(Self::title_in_root(session_root, cwd, id_prefix)?.is_some())
    }

    fn title_in_root(
        session_root: &Path,
        cwd: &Path,
        id_prefix: &str,
    ) -> anyhow::Result<Option<String>> {
        let resolved = SessionStore::new(session_root, cwd).resolve(id_prefix)?;
        SessionStore::new(session_root, &resolved.cwd).title(&resolved.id)
    }

    fn list_in_root(session_root: &Path, cwd: &Path) -> anyhow::Result<Vec<SessionSummary>> {
        let mut sessions = SessionStore::new(session_root, cwd).list()?;
        person_facing::keep(session_root, &mut sessions);
        Ok(sessions)
    }

    #[cfg(test)]
    pub(crate) fn list_in_root_for_test(
        session_root: &Path,
        cwd: &Path,
    ) -> anyhow::Result<Vec<SessionSummary>> {
        Self::list_in_root(session_root, cwd)
    }

    #[cfg(test)]
    pub(crate) fn set_title_in_root_for_test(
        session_root: &Path,
        cwd: &Path,
        id_prefix: &str,
        title: &str,
    ) -> anyhow::Result<TitleUpdate> {
        Self::set_title_in_root(session_root, cwd, id_prefix, title)
    }

    #[cfg(test)]
    pub(crate) fn set_generated_title_in_root_for_test(
        session_root: &Path,
        cwd: &Path,
        id_prefix: &str,
        title: &str,
    ) -> anyhow::Result<Option<TitleUpdate>> {
        Self::set_generated_title_in_root(session_root, cwd, id_prefix, title)
    }

    pub(crate) fn list_all_in_root(session_root: &Path) -> anyhow::Result<Vec<SessionSummary>> {
        let mut sessions = index::list_all_sessions(session_root)?;
        person_facing::keep(session_root, &mut sessions);
        Ok(sessions)
    }

    #[cfg(test)]
    pub(crate) fn list_missing_workspaces_in_root_for_test(
        session_root: &Path,
    ) -> anyhow::Result<Vec<SessionSummary>> {
        delete::list_missing_workspaces_in_root(session_root)
    }

    #[cfg(test)]
    pub(crate) fn cleanup_missing_workspaces_in_roots_for_test(
        session_root: &Path,
        subagents_root: &Path,
        options: DeleteOptions,
    ) -> anyhow::Result<CleanupOutcome> {
        delete::cleanup_missing_workspaces_in_roots(session_root, subagents_root, &options)
    }

    fn find_by_id_prefix_in_root(
        session_root: &Path,
        cwd: &Path,
        id_prefix: &str,
    ) -> anyhow::Result<Vec<SessionSummary>> {
        let local = SessionStore::new(session_root, cwd)
            .list()?
            .into_iter()
            .filter(|session| session.id.starts_with(id_prefix))
            .collect::<Vec<_>>();
        let local = id_match::prefer_exact(local, id_prefix, |session| Some(session.id.clone()));
        if !local.is_empty() {
            return Ok(local);
        }
        index::reconcile_all_workspaces(session_root)?;
        index::summaries_matching_id_prefix(session_root, id_prefix)
    }

    #[cfg(test)]
    pub(crate) fn delete_by_id_in_roots(
        session_root: &Path,
        subagents_root: &Path,
        cwd: &Path,
        id_prefix: &str,
        options: DeleteOptions,
    ) -> anyhow::Result<DeleteOutcome> {
        delete::delete_in_roots(session_root, subagents_root, cwd, id_prefix, &options)
    }

    /// Creates the file of session `id`, which came from `provenance` as
    /// the agent `agent`.
    pub(crate) fn create_with_id(
        cwd: &Path,
        id: &str,
        agent: &SavedAgent,
        provenance: SessionProvenance,
    ) -> anyhow::Result<Self> {
        Self::create_with_id_in_root(&session_root()?, cwd, id, Some(agent), provenance)
    }

    #[cfg(test)]
    pub(crate) fn create_in_root(session_root: &Path, cwd: &Path) -> anyhow::Result<Self> {
        Self::create_in_root_from(session_root, cwd, SessionOrigin::Interactive)
    }

    /// [`Self::create_in_root`], for a session that came from `origin`.
    #[cfg(test)]
    pub(crate) fn create_in_root_from(
        session_root: &Path,
        cwd: &Path,
        origin: impl Into<SessionProvenance>,
    ) -> anyhow::Result<Self> {
        Self::create_with_id_in_root(
            session_root,
            cwd,
            &Uuid::new_v4().to_string(),
            None,
            origin.into(),
        )
    }

    #[cfg(test)]
    pub(crate) fn create_with_id_in_root_for_test(
        session_root: &Path,
        cwd: &Path,
        id: &str,
    ) -> anyhow::Result<Self> {
        Self::create_with_id_in_root(
            session_root,
            cwd,
            id,
            None,
            SessionOrigin::Interactive.into(),
        )
    }

    #[cfg(test)]
    pub(crate) fn create_in_root_with_agent(
        session_root: &Path,
        cwd: &Path,
        agent_id: &str,
        agent_fingerprint: &str,
    ) -> anyhow::Result<Self> {
        Self::create_with_id_in_root(
            session_root,
            cwd,
            &Uuid::new_v4().to_string(),
            Some(&SavedAgent::named(agent_id, agent_fingerprint)),
            SessionOrigin::Interactive.into(),
        )
    }

    fn create_with_id_in_root(
        session_root: &Path,
        cwd: &Path,
        id: &str,
        agent: Option<&SavedAgent>,
        provenance: SessionProvenance,
    ) -> anyhow::Result<Self> {
        let store = SessionStore::new(session_root, cwd);
        let id = id.to_string();
        let created_at = unix_timestamp_secs();
        let path = store.create_path(&id, created_at)?;
        let session = Self::from_parts(session_root, cwd, id.clone(), path)?;
        session.append_session_metadata(id, created_at, agent, provenance, /*engine*/ None)?;
        Ok(session)
    }

    #[cfg(test)]
    pub fn append_message(&self, message: &Message) -> anyhow::Result<()> {
        self.append_stored_message(message, None)
    }

    #[cfg(test)]
    pub fn append_message_with_display(
        &self,
        message: &Message,
        display_message: &Message,
    ) -> anyhow::Result<()> {
        self.append_stored_message(message, Some(display_message))
    }

    #[cfg(test)]
    pub fn replace_history(&self, messages: &[Message]) -> anyhow::Result<()> {
        self.append_replaced_history(messages)
    }

    fn from_parts(
        session_root: &Path,
        cwd: &Path,
        id: String,
        path: PathBuf,
    ) -> anyhow::Result<Self> {
        let active_lease = lease::acquire(session_root, cwd, &id, LeasePurpose::Open)?;
        Ok(Self::from_parts_with_lease(
            session_root,
            cwd.to_path_buf(),
            id,
            path,
            active_lease,
        ))
    }

    fn from_parts_with_lease(
        session_root: &Path,
        cwd: PathBuf,
        id: String,
        path: PathBuf,
        lease: SessionLease,
    ) -> Self {
        let write_lock = Arc::new(Mutex::new(AppendCursor::default()));
        tree_reader::opened(&path, &write_lock);
        Self {
            workspace_key: workspace_key(&cwd),
            id,
            path,
            session_root: session_root.to_path_buf(),
            cwd,
            write_lock,
            prepared_instructions: Default::default(),
            lease,
        }
    }

    /// Holds this session alone in this process from now on (see
    /// [`SessionLease::hold_alone`]).
    pub(crate) fn hold_alone(&self) -> Result<(), SessionInUse> {
        self.lease.hold_alone()
    }

    #[cfg(test)]
    pub(crate) fn active_lease_for_tests(&self) -> &SessionLease {
        &self.lease
    }

    #[cfg(test)]
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Delegated run artifact directory owned by this folder-layout session.
    pub(crate) fn subagents_dir(&self) -> Option<PathBuf> {
        persistence::SessionUnit::from_path(&self.path)?.subagents_dir()
    }

    pub(crate) fn web_dir(&self) -> Option<PathBuf> {
        Some(persistence::SessionUnit::from_path(&self.path)?.web_dir())
    }

    pub(crate) fn fork_source_web_dir(&self) -> anyhow::Result<Option<PathBuf>> {
        let Some(parent) = self.forked_from()? else {
            return Ok(None);
        };
        Ok(SessionStore::new(&self.session_root, &parent.cwd)
            .resolve_exact_local(&parent.id)?
            .and_then(|source| persistence::SessionUnit::from_path(&source.path))
            .map(|unit| unit.web_dir()))
    }

    /// Elided tool-result originals owned by this folder-layout session.
    pub(crate) fn recall_dir(&self) -> Option<PathBuf> {
        persistence::SessionUnit::from_path(&self.path)?.recall_dir()
    }

    /// Where this folder-layout session keeps what its agent saw of files
    /// (see [`rho_tools::SeenFiles`]).
    fn seen_files_log(&self) -> Option<PathBuf> {
        persistence::SessionUnit::from_path(&self.path)?.seen_files_log()
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// The workspace directory this session belongs to. For a session resumed by
    /// id from another directory, this is its original workspace, not the
    /// process cwd.
    pub(crate) fn cwd(&self) -> &Path {
        &self.cwd
    }
}
