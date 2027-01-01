use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

use rho_protocol::{DiscordMessage, MessageOrigin};
use serde::{Deserialize, Serialize};

#[cfg(any(test, feature = "test-support"))]
use rho_providers::model::ModelIdentity;
use rho_providers::model::{ContentBlock, Message};
#[cfg(any(test, feature = "test-support"))]
use rho_sdk::SessionId;
use rho_sdk::{CompactionState, Revision, SessionSnapshot};

use super::agent_identity::{SavedAgent, SessionAgentRole};
use super::append_cursor::AppendCursor;
use super::left_on_disk::{left_on_disk, unread};
use super::tree::{MessageKey, NodeId, SessionNode, SubagentLink, TreePrompts};
use super::{
    index, Session, SessionEngine, SessionIndexRecord, SessionOrigin, SessionProvenance,
    SessionSummary, SessionTarget,
};

pub use super::id_match::NoSessionFound;
use super::id_match::{matching_session_files, session_id, single_match, single_workspace};

pub(super) use super::file_record::{
    session_file_stats, summarize_session_file, summarize_session_file_with_tree,
};

// Layout helpers live in `layout`; re-export the historical `persistence::` surface.
pub(super) use super::layout::{
    ensure_session_dir, parse_timestamp, session_dir_in_root, session_id_from_path, session_root,
    session_root_in, set_private_dir_permissions, set_private_file_permissions, timestamp,
    transcripts_in, unix_timestamp_secs, workspace_key, SessionUnit, SESSION_TRANSCRIPT_FILE_NAME,
};

/// Oldest session version this binary opens: the first whose files hold only
/// explicit tree records (rho 1.11, #474). Versions 1-3 were written by rho
/// 0.4.0 through 1.10.x and open only in rho 2.x.
pub(super) const MIN_SESSION_VERSION: u32 = 4;
/// Version 5 introduced display references, 6 runtime handoffs, 7 retained
/// agents, and 8 inherited delta metadata and checkpoint history references.
pub(super) const ENGINE_CHANGE_VERSION: u32 = 6;
pub(super) const SESSION_VERSION: u32 = 8;
pub(super) const MAX_SESSION_VERSION: u32 = SESSION_VERSION;
/// Header versions this binary opens, as the search index reads them.
pub(super) const SUPPORTED_SESSION_VERSIONS: std::ops::RangeInclusive<u64> =
    MIN_SESSION_VERSION as u64..=MAX_SESSION_VERSION as u64;
#[derive(Clone, Debug)]
pub(super) struct ResolvedSession {
    pub(super) id: String,
    pub(super) path: PathBuf,
    /// The workspace the session belongs to: the current directory for a local
    /// match, or the session's own stored workspace for a by-id match found
    /// elsewhere. Resume roots to this so it never runs one project's history
    /// against another's tree.
    pub(super) cwd: PathBuf,
}

#[derive(Clone, Debug)]
pub(super) struct SessionStore {
    root: PathBuf,
    cwd: PathBuf,
}

impl SessionStore {
    pub(super) fn new(root: &Path, cwd: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            cwd: cwd.to_path_buf(),
        }
    }

    fn ensure_dir(&self) -> anyhow::Result<PathBuf> {
        ensure_session_dir(&self.root, &self.cwd)
    }

    pub(super) fn resolve(&self, id_prefix: &str) -> anyhow::Result<ResolvedSession> {
        if let Some(local) = self.resolve_local(id_prefix)? {
            return Ok(local);
        }

        // A foreign transcript may exist before any process has indexed it, or
        // after a best-effort index write failed. Reconcile once before global
        // prefix resolution so cold caches do not make valid sessions invisible.
        index::reconcile_all_workspaces(&self.root)?;
        let global = index::matching_sessions_any_workspace(&self.root, id_prefix)?;
        let Some((path, cwd)) = single_match(&global, id_prefix)? else {
            return Err(NoSessionFound {
                id_prefix: id_prefix.to_owned(),
            }
            .into());
        };
        Ok(ResolvedSession {
            id: session_id(path)?,
            path: path.clone(),
            cwd: cwd.clone(),
        })
    }

    pub(super) fn resolve_in_workspace(&self, id_prefix: &str) -> anyhow::Result<ResolvedSession> {
        self.resolve_local(id_prefix)?.ok_or_else(|| {
            anyhow::anyhow!(
                "no session found matching '{id_prefix}' in {}",
                self.cwd.display()
            )
        })
    }

    pub(super) fn resolve_local(&self, id_prefix: &str) -> anyhow::Result<Option<ResolvedSession>> {
        self.resolve_local_where(id_prefix, |_| true)
    }

    /// The workspace of the session saved under exactly `id`, in whichever
    /// workspace it is, or `None` when nothing is. The index is reconciled
    /// once on a miss, so a session another process saved before indexing it
    /// is still found. One that is saved but cannot be read is a failure, not
    /// `None`: callers forget what they keep for a session that is gone.
    pub(super) fn workspace_of(root: &Path, id: &str) -> anyhow::Result<Option<PathBuf>> {
        Ok(find_indexed(root, id)?.map(|found| found.cwd))
    }

    /// The file of the session saved under exactly `id`, found as
    /// [`Self::workspace_of`] finds its workspace.
    pub(super) fn file_of(root: &Path, id: &str) -> anyhow::Result<Option<PathBuf>> {
        Ok(find_indexed(root, id)?.map(|found| found.path))
    }

    /// [`Self::workspace_of`] of each of `ids`, in order, each with its own
    /// failure. The index is reconciled at most once, when any id is
    /// missing, and then only the missing ids are looked up again; when
    /// the reconcile fails, each of those fails with its cause.
    pub(super) fn workspaces_of(
        root: &Path,
        ids: &[String],
    ) -> Vec<anyhow::Result<Option<PathBuf>>> {
        let mut found: Vec<_> = ids.iter().map(|id| indexed_workspace(root, id)).collect();
        let missing = |found: &anyhow::Result<Option<PathBuf>>| matches!(found, Ok(None));
        if !found.iter().any(missing) {
            return found;
        }
        let reconciled =
            index::reconcile_all_workspaces(root).map_err(|error| format!("{error:#}"));
        for (id, found) in ids.iter().zip(&mut found) {
            if !missing(found) {
                continue;
            }
            *found = match &reconciled {
                Ok(()) => indexed_workspace(root, id),
                Err(why) => Err(anyhow::anyhow!(
                    "could not reconcile the session index: {why}"
                )),
            };
        }
        let gone: HashSet<_> = ids
            .iter()
            .zip(&found)
            .filter(|(_, found)| missing(found))
            .map(|(id, _)| id.as_str())
            .collect();
        if gone.is_empty() {
            return found;
        }
        let left = left_on_disk(root, &gone).map_err(|error| format!("{error:#}"));
        for (id, found) in ids.iter().zip(&mut found) {
            if !missing(found) {
                continue;
            }
            match &left {
                Ok(left) => {
                    if let Some(transcript) = left.get(id) {
                        *found = Err(unread(id, transcript));
                    }
                }
                Err(why) => *found = Err(anyhow::anyhow!("{why}")),
            }
        }
        found
    }

    /// The session saved under exactly `id` in this workspace, if any. Unlike
    /// [`Self::resolve_local`], `id` is never read as a prefix, and a session
    /// that is saved but cannot be read is a failure.
    pub(super) fn resolve_exact_local(&self, id: &str) -> anyhow::Result<Option<ResolvedSession>> {
        let found =
            self.resolve_local_where(id, |path| session_id_from_path(path).as_deref() == Some(id))?;
        if found.is_none() {
            let dir = session_dir_in_root(&self.root, &self.cwd);
            if let Some((_, transcript)) = transcripts_in(&dir, |saved| saved == id)?.first() {
                return Err(unread(id, transcript));
            }
        }
        Ok(found)
    }

    /// The one session in this workspace whose id `id_prefix` prefixes and
    /// whose transcript `keep` accepts.
    fn resolve_local_where(
        &self,
        id_prefix: &str,
        keep: impl Fn(&Path) -> bool,
    ) -> anyhow::Result<Option<ResolvedSession>> {
        let dir = self.ensure_dir()?;
        let local = matching_session_files(&dir, id_prefix)?
            .into_iter()
            .filter(|path| keep(path.as_path()))
            .filter_map(|path| {
                let cwd = read_session_cwd(&path).ok()?;
                (workspace_key(&cwd) == workspace_key(&self.cwd)).then_some((path, cwd))
            })
            .collect::<Vec<_>>();
        for (path, _) in &local {
            let _ = index::sync_session_file(&self.root, &self.cwd, path);
        }
        let Some((path, cwd)) = single_match(&local, id_prefix)? else {
            return Ok(None);
        };
        Ok(Some(ResolvedSession {
            id: session_id(path)?,
            path: path.clone(),
            cwd: cwd.clone(),
        }))
    }

    pub(super) fn create_path(&self, id: &str, created_at: u64) -> anyhow::Result<PathBuf> {
        // New sessions are folders so transcripts and sidecars (web blobs, etc.)
        // share one unit. Legacy flat `*.jsonl` files remain readable.
        let session_dir = self.ensure_dir()?.join(format!("{created_at}_{id}"));
        fs::create_dir_all(&session_dir)?;
        set_private_dir_permissions(&session_dir)?;
        Ok(session_dir.join(SESSION_TRANSCRIPT_FILE_NAME))
    }

    pub(super) fn list(&self) -> anyhow::Result<Vec<SessionSummary>> {
        self.ensure_dir()?;
        match index::list_workspace_sessions(&self.root, &self.cwd) {
            Ok(summaries) => Ok(summaries),
            Err(error) => {
                let sqlite_code = crate::sqlite_support::extended_code(&error);
                tracing::warn!(target: "rho_coding_agent::session::persistence",
                    operation = "list a workspace's sessions",
                    database = sqlite_code.map(|_| "sessions/index.sqlite3"),
                    sqlite_code,
                    error = %format_args!("{error:#}"),
                    "the session index failed; listing transcripts without titles or marks"
                );
                self.list_by_scan()
            }
        }
    }

    pub(super) fn set_title(&self, id_prefix: &str, title: &str) -> anyhow::Result<()> {
        for path in matching_session_files(&self.ensure_dir()?, id_prefix)? {
            index::sync_session_file(&self.root, &self.cwd, &path)?;
        }
        index::set_title(&self.root, &self.cwd, id_prefix, title)
    }

    pub(super) fn title(&self, id: &str) -> anyhow::Result<Option<String>> {
        index::title(&self.root, &self.cwd, id)
    }

    pub(super) fn set_title_if_absent(&self, id: &str, title: &str) -> anyhow::Result<bool> {
        index::set_title_if_absent(&self.root, &self.cwd, id, title)
    }

    fn list_by_scan(&self) -> anyhow::Result<Vec<SessionSummary>> {
        list_session_summaries_by_scan(&self.ensure_dir()?, &self.cwd)
    }
}

impl ResolvedSession {
    pub(super) fn tree(&self) -> anyhow::Result<super::tree::SessionTree> {
        super::tree::SessionTree::load(&self.path)
    }
    pub(super) fn summary_with_tree(
        &self,
        cwd: &Path,
    ) -> anyhow::Result<(SessionIndexRecord, super::tree::SessionTree)> {
        summarize_session_file_with_tree(&self.path, cwd)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct StoredDisplayMessage {
    pub(crate) timestamp: String,
    pub(crate) message: Message,
    /// The key a live turn showed the row under (`SessionNode::display_keys`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) key: Option<MessageKey>,
    /// The subagent the row's `agent` call started
    /// (`SessionNode::display_subagents`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) subagent: Option<SubagentLink>,
    /// Who wrote the row, a user message, when the person did not
    /// (`SessionNode::display_origins`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) message_origin: Option<MessageOrigin>,
    /// The original quote and action, if any. The model may have read a shorter quote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) about: Option<Box<rho_protocol::PromptAbout>>,
    /// What the row, a tool result, showed that the model did not get
    /// (`SessionNode::display_outputs`). Only
    /// `SessionTree::projected_display_rows` fills it: a later node may hold
    /// it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) output: Option<std::sync::Arc<super::display_marks::ShownOutput>>,
}

/// Who wrote `message`, for people.
pub fn discord_writer(message: &DiscordMessage) -> String {
    let bot = if message.bot { " (bot)" } else { "" };
    format!("{}{bot}", message.name)
}

/// `message` for people. No text of it looks like another's line.
pub fn discord_line(message: &DiscordMessage) -> String {
    let text = message
        .text
        .replace("\r\n", "\n")
        .replace(['\r', '\n'], "\n  ");
    format!("{}: {text}", discord_writer(message))
}

/// What people wrote in a row from Discord, whose text is the model's.
pub(super) fn discord_text(origin: Option<&MessageOrigin>) -> Option<String> {
    match origin {
        Some(MessageOrigin::Discord { messages, .. }) if !messages.is_empty() => {
            let lines: Vec<_> = messages.iter().map(discord_line).collect();
            // A blank line, so Markdown doesn't run them into one another.
            Some(lines.join("\n\n"))
        }
        _ => None,
    }
}

impl StoredDisplayMessage {
    /// A row that shows `message`, saved at `timestamp`, with no marks.
    pub(crate) fn new(timestamp: String, message: Message) -> Self {
        Self {
            timestamp,
            message,
            key: None,
            subagent: None,
            message_origin: None,
            about: None,
            output: None,
        }
    }

    /// What whoever asked wrote, if this is a user message. The model reads one
    /// from Discord as data, with what others wrote before it.
    pub(super) fn user_text(&self) -> Option<String> {
        self.prompt_text(TreePrompts::Picker)
    }

    pub(super) fn prompt_text(&self, prompts: TreePrompts) -> Option<String> {
        if let Some(MessageOrigin::Discord { messages, .. }) = &self.message_origin {
            // The model copy also holds other people's words and instructions.
            return Some(prompts.render([messages.last()?.text.as_str()]));
        }
        let rho_sdk::model::SemanticMessage::User(blocks) = self.message.semantic() else {
            return None;
        };
        let text = prompts.render(
            blocks
                .iter()
                .filter_map(|block| match block {
                    ContentBlock::Text(text) => Some(match prompts {
                        TreePrompts::Full => text.as_str(),
                        TreePrompts::Picker | TreePrompts::Summary(_) => text.trim(),
                    }),
                    ContentBlock::Image(_) | ContentBlock::ToolCall(_) => None,
                })
                .filter(|text| !text.is_empty()),
        );
        (!text.is_empty()).then_some(text)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum SessionEntry {
    Session {
        version: u32,
        id: String,
        timestamp: String,
        cwd: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_fingerprint: Option<String>,
        /// The instructions of the agent `agent_id` names, as the session
        /// was created or rebound with, which it keeps when that agent's
        /// definition changes; `None` in a file written before they were
        /// kept, or one an external runtime's agent runs.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_prompt: Option<rho_other_agents::prompt_policy::PromptPolicy>,
        #[serde(default, skip_serializing_if = "SessionAgentRole::is_root")]
        agent_role: SessionAgentRole,
        /// The root agent a `Delegated` session was rebound from, whose
        /// tools cap the child's on reload; `None` for a root session, or a
        /// delegated one written before launch identities were recorded.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        launch_agent: Option<SavedAgent>,
        /// The host that created the session; `None` in a file written
        /// before origins were recorded.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin: Option<SessionOrigin>,
        /// The saved session that owns this one, such as a subagent's
        /// parent, by id and workspace, which deleting deletes it with;
        /// `None` for one no saved session owns, or in a file written before
        /// parents were recorded.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_session: Option<SessionTarget>,
        /// The session that started this one through session control, by
        /// id alone, as the wire names it (see
        /// `SessionProvenance::started_by`); `None` for one
        /// nothing started that way, or in a file written before it was
        /// recorded.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        started_by: Option<String>,
        /// What runs the session's turns; `None` for Rho's own loop, and in
        /// a file written before engines were recorded.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        engine: Option<SessionEngine>,
    },
    Node {
        #[serde(flatten)]
        node: SessionNode,
    },
    SetLeaf {
        timestamp: String,
        target_id: NodeId,
    },
}

impl SessionEntry {
    /// When the session was active, as this entry says, which its summary's
    /// `updated_at` is the latest of.
    pub(super) fn active_at(&self) -> Option<&str> {
        match self {
            SessionEntry::Session { timestamp, .. } | SessionEntry::SetLeaf { timestamp, .. } => {
                Some(timestamp)
            }
            SessionEntry::Node { node } => node.active_at(),
        }
    }
}

impl Session {
    fn append_entry(&self, entry: &SessionEntry) -> anyhow::Result<()> {
        let mut cursor = self
            .write_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // Metadata appends do not update the cached tree. Drop it so the next
        // reader reloads instead of parenting on a stale header-less view.
        cursor.invalidate_tree();
        self.append_entry_unlocked(&mut cursor, entry)
    }

    /// Appends a tree-mutating entry. This is the only path for `Node` /
    /// `SetLeaf`.
    ///
    /// The in-memory tree is updated before the file write so a rejected node
    /// never remains in the transcript.
    pub(super) fn append_tree_entry(
        &self,
        cursor: &mut AppendCursor,
        tree: &mut super::tree::SessionTree,
        entry: SessionEntry,
    ) -> anyhow::Result<()> {
        match &entry {
            SessionEntry::Node { node } => tree.apply_explicit_node(node.clone())?,
            SessionEntry::SetLeaf {
                timestamp,
                target_id,
            } => {
                tree.apply_set_leaf(target_id.clone(), timestamp)?;
                tree.ensure_active_state()?;
            }
            SessionEntry::Session { .. } => {
                anyhow::bail!("append_tree_entry only accepts Node or SetLeaf entries");
            }
        }
        let upgrade = tree.effective_format_version() < SESSION_VERSION;
        self.write_jsonl_entry(cursor, &entry, upgrade)?;
        tree.set_version(SESSION_VERSION);
        Ok(())
    }

    pub(super) fn append_entry_unlocked(
        &self,
        cursor: &mut AppendCursor,
        entry: &SessionEntry,
    ) -> anyhow::Result<()> {
        if matches!(
            entry,
            SessionEntry::Node { .. } | SessionEntry::SetLeaf { .. }
        ) {
            anyhow::bail!("tree-mutating entries must use append_tree_entry");
        }
        self.write_jsonl_entry(cursor, entry, /*upgrade*/ false)
    }

    fn write_jsonl_entry(
        &self,
        cursor: &mut AppendCursor,
        entry: &SessionEntry,
        upgrade: bool,
    ) -> anyhow::Result<()> {
        let mut serialized = serde_json::to_vec(entry)?;
        serialized.push(b'\n');
        let mut options = OpenOptions::new();
        options.read(true);
        if upgrade {
            // O_APPEND would put even a positioned write at EOF on Linux.
            options.write(true);
        } else {
            options.create(true).append(true);
        }
        #[cfg(unix)]
        options.mode(0o600);

        let original_len = fs::metadata(&self.path)
            .map(|metadata| metadata.len())
            .unwrap_or(0);
        // A cached cursor that matches the file's actual length proves our
        // last append completed with a trailing newline, so the whole-file
        // recoverable-end scan can be skipped on this hot per-turn path.
        let (previous_len, needs_separator) = match cursor.valid_len {
            Some(valid_len) if valid_len == original_len => (valid_len, false),
            _ => {
                let (previous_len, needs_separator) = recoverable_jsonl_end(&self.path)?;
                if previous_len != original_len {
                    restore_file_len(&self.path, previous_len)?;
                }
                (previous_len, needs_separator)
            }
        };
        cursor.valid_len = None;
        let mut file = options.open(&self.path)?;
        set_private_file_permissions(&file)?;
        if upgrade {
            upgrade_header(&mut file)?;
            anyhow::ensure!(
                file.seek(SeekFrom::End(0))? == previous_len,
                "session changed during header upgrade"
            );
        }
        if needs_separator {
            serialized.insert(0, b'\n');
        }
        if let Err(write_error) = file.write_all(&serialized).and_then(|()| file.sync_data()) {
            drop(file);
            return match restore_file_len(&self.path, previous_len) {
                Ok(()) => Err(write_error.into()),
                Err(rollback_error) => Err(anyhow::anyhow!(
                    "session append failed: {write_error}; could not roll back file length: {rollback_error}"
                )),
            };
        }
        cursor.valid_len = Some(previous_len + serialized.len() as u64);
        Ok(())
    }

    /// The file's header, and the records after it as they are, for a
    /// rewrite of its header ([`Self::replace_file`]).
    pub(super) fn read_for_rewrite(&self) -> anyhow::Result<(SessionEntry, Vec<u8>)> {
        let mut contents = fs::read(&self.path)?;
        let rest = match contents.iter().position(|byte| *byte == b'\n') {
            Some(end) => contents.split_off(end + 1),
            None => Vec::new(),
        };
        if contents.iter().all(u8::is_ascii_whitespace) {
            anyhow::bail!("session file is empty");
        }
        Ok((serde_json::from_slice(&contents)?, rest))
    }

    /// Replaces the file `cursor` appends to, atomically, with `header`
    /// then `rest`, records as they are written; the next append and read
    /// find the file anew. Holds no lock itself: the caller holds
    /// `cursor`'s.
    pub(super) fn replace_file(
        &self,
        cursor: &mut AppendCursor,
        header: &SessionEntry,
        rest: &[u8],
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            matches!(header, SessionEntry::Session { .. }),
            "a session file starts with session metadata"
        );
        let parent = self
            .path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("session file has no parent directory"))?;
        let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
        set_private_file_permissions(temporary.as_file())?;
        serde_json::to_writer(&mut temporary, header)?;
        temporary.write_all(b"\n")?;
        temporary.write_all(rest)?;
        temporary.as_file().sync_all()?;
        temporary.persist(&self.path)?;
        cursor.valid_len = None;
        cursor.invalidate_tree();
        Ok(())
    }

    pub(super) fn append_session_metadata(
        &self,
        id: String,
        created_at: u64,
        agent: Option<&SavedAgent>,
        provenance: SessionProvenance,
        engine: Option<&SessionEngine>,
    ) -> anyhow::Result<()> {
        self.append_entry(&SessionEntry::Session {
            version: SESSION_VERSION,
            id,
            timestamp: created_at.to_string(),
            cwd: self.cwd.clone(),
            agent_id: agent.map(|agent| agent.id.clone()),
            agent_fingerprint: agent.map(|agent| agent.fingerprint.clone()),
            agent_prompt: agent.and_then(|agent| agent.prompt.clone()),
            agent_role: SessionAgentRole::Root,
            launch_agent: None,
            origin: Some(provenance.origin),
            parent_session: provenance.parent.clone(),
            started_by: provenance.started_by.clone(),
            engine: engine.cloned(),
        })?;
        let id = agent.map(|agent| agent.id.as_str());
        let _ = index::record_created(self, created_at, id, engine, provenance);
        Ok(())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn append_stored_message(
        &self,
        message: &Message,
        display_message: Option<&Message>,
    ) -> anyhow::Result<()> {
        let state = super::tree::SessionTree::load(&self.path)?
            .active_state()
            .cloned()
            .unwrap_or_default();
        let revision = next_revision(state.revision)?;
        let mut history = state.model;
        history.push(message.clone());
        let provider = state.snapshot.as_ref().map_or_else(
            || ModelIdentity::new("test", "test", "test"),
            |snapshot| snapshot.provider().clone(),
        );
        let snapshot = SessionSnapshot::new(
            SessionId::from_string(self.id.clone())?,
            revision,
            history,
            provider,
            state.compaction,
        );
        self.save_snapshot(&snapshot, &[display_message.unwrap_or(message).clone()])
    }

    #[cfg(test)]
    pub(super) fn append_replaced_history(&self, messages: &[Message]) -> anyhow::Result<()> {
        let mut state = super::tree::SessionTree::load(&self.path)?
            .active_state()
            .cloned()
            .unwrap_or_default();
        apply_history_replacement(&mut state, messages.to_vec())?;
        let provider = state.snapshot.as_ref().map_or_else(
            || ModelIdentity::new("test", "test", "test"),
            |snapshot| snapshot.provider().clone(),
        );
        let snapshot = SessionSnapshot::new(
            SessionId::from_string(self.id.clone())?,
            state.revision,
            state.model,
            provider,
            state.compaction,
        );
        self.save_snapshot(&snapshot, &[])
    }
}

/// The workspace the index names for the session saved under exactly `id`,
/// without reconciling it; `None` when it names none.
fn indexed_workspace(root: &Path, id: &str) -> anyhow::Result<Option<PathBuf>> {
    Ok(indexed(root, id)?.map(|found| found.cwd))
}

/// [`indexed`], the index reconciled once on a miss.
fn find_indexed(root: &Path, id: &str) -> anyhow::Result<Option<ResolvedSession>> {
    if let Some(found) = indexed(root, id)? {
        return Ok(Some(found));
    }
    index::reconcile_all_workspaces(root)?;
    if let Some(found) = indexed(root, id)? {
        return Ok(Some(found));
    }
    match left_on_disk(root, &HashSet::from([id]))?.get(id) {
        Some(transcript) => Err(unread(id, transcript)),
        None => Ok(None),
    }
}

/// The session indexed under exactly `id`, in whichever workspace it is.
pub(super) fn indexed(root: &Path, id: &str) -> anyhow::Result<Option<ResolvedSession>> {
    let exact: Vec<_> = index::matching_sessions_any_workspace(root, id)?
        .into_iter()
        .filter(|(path, _)| session_id_from_path(path).as_deref() == Some(id))
        .collect();
    let found = single_workspace(&exact, id)?;
    Ok(found.map(|(path, cwd)| ResolvedSession {
        id: id.to_owned(),
        path: path.clone(),
        cwd: cwd.clone(),
    }))
}

/// Workspace directory recorded on the session header line.
///
/// Reads only the first line, so callers can recover a workspace's cwd from
/// its one-way hashed directory name without parsing whole transcripts.
pub(super) fn read_session_cwd(path: &Path) -> anyhow::Result<PathBuf> {
    let file = fs::File::open(path)?;
    let line = BufReader::new(file)
        .lines()
        .next()
        .transpose()?
        .ok_or_else(|| anyhow::anyhow!("session file is empty"))?;
    match serde_json::from_str::<SessionEntry>(&line)? {
        SessionEntry::Session { cwd, .. } => Ok(cwd),
        _ => anyhow::bail!("session file does not start with session metadata"),
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct PersistedSessionState {
    pub(crate) model: Vec<Message>,
    pub(crate) display: Vec<StoredDisplayMessage>,
    pub(crate) snapshot: Option<SessionSnapshot>,
    pub(crate) revision: Revision,
    pub(crate) compaction: CompactionState,
}

/// Sync the single version digit before appending anything older readers
/// cannot decode. A crash between the two leaves the old records valid in
/// either format. The append uses this same file under the writer lock.
fn upgrade_header(file: &mut fs::File) -> anyhow::Result<()> {
    let mut line = String::new();
    BufReader::new(&mut *file).read_line(&mut line)?;
    let mut header: serde_json::Value = serde_json::from_str(&line)?;
    let old = header["version"]
        .as_u64()
        .filter(|v| SUPPORTED_SESSION_VERSIONS.contains(v))
        .ok_or_else(|| anyhow::anyhow!("invalid session version"))?;
    if old != u64::from(SESSION_VERSION) {
        let (_, rest) = line
            .split_once("\"version\"")
            .ok_or_else(|| anyhow::anyhow!("missing session version"))?;
        let number = rest
            .trim_start()
            .strip_prefix(':')
            .ok_or_else(|| anyhow::anyhow!("invalid session version"))?
            .trim_start();
        let offset = line.len() - number.len();
        let digit = SESSION_VERSION.to_string();
        anyhow::ensure!(
            digit.len() == 1 && number.starts_with(&old.to_string()),
            "session version cannot be updated in place"
        );
        line.replace_range(offset..offset + 1, &digit);
        header["version"] = SESSION_VERSION.into();
        anyhow::ensure!(
            serde_json::from_str::<serde_json::Value>(&line)? == header,
            "session header changed beyond the version"
        );
        file.seek(SeekFrom::Start(offset as u64))?;
        file.write_all(digit.as_bytes())?;
    }
    file.sync_data()?;
    Ok(())
}

fn restore_file_len(path: &Path, len: u64) -> std::io::Result<()> {
    let file = OpenOptions::new().write(true).open(path)?;
    file.set_len(len)?;
    file.sync_data()
}

fn recoverable_jsonl_end(path: &Path) -> anyhow::Result<(u64, bool)> {
    let Ok(contents) = fs::read(path) else {
        return Ok((0, false));
    };
    if contents.is_empty() || contents.ends_with(b"\n") {
        return Ok((contents.len() as u64, false));
    }
    let tail_start = contents
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |position| position + 1);
    match serde_json::from_slice::<SessionEntry>(&contents[tail_start..]) {
        Ok(_) => Ok((contents.len() as u64, true)),
        Err(error) if error.is_eof() => Ok((tail_start as u64, false)),
        Err(error) => Err(error.into()),
    }
}

/// Replaces the model history as a compaction would, for test sessions.
#[cfg(test)]
fn apply_history_replacement(
    state: &mut PersistedSessionState,
    messages: Vec<Message>,
) -> anyhow::Result<()> {
    let previous_messages = state.model.len();
    let previous_tokens = rho_sdk::model::context::estimate_messages_tokens(&state.model);
    let current_tokens = rho_sdk::model::context::estimate_messages_tokens(&messages);
    state.model = messages;
    state.revision = next_revision(state.revision)?;
    state.compaction = CompactionState::from_parts(
        state.compaction.completed_compactions().saturating_add(1),
        state
            .compaction
            .removed_messages()
            .saturating_add(previous_messages.saturating_sub(state.model.len()) as u64),
        Some(state.revision),
    )
    .with_removed_tokens(
        state
            .compaction
            .removed_tokens()
            .saturating_add(previous_tokens.saturating_sub(current_tokens)),
    )
    .with_removed_cost_usd_micros(state.compaction.removed_cost_usd_micros())
    .with_last_compaction_tokens(previous_tokens, current_tokens);
    Ok(())
}

#[cfg(any(test, feature = "test-support"))]
fn next_revision(revision: Revision) -> anyhow::Result<Revision> {
    revision
        .checked_next()
        .ok_or_else(|| anyhow::anyhow!("session revision is exhausted"))
}

#[cfg(test)]
fn visit_entries(
    path: &Path,
    mut visit: impl FnMut(SessionEntry) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let file = fs::File::open(path)?;
    let mut reader = BufReader::new(file);
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Ok(());
        }
        if line.trim().is_empty() {
            continue;
        }
        let terminated = line.ends_with('\n');
        match serde_json::from_str::<SessionEntry>(&line) {
            Ok(entry) => {
                if let SessionEntry::Session { version, .. } = &entry {
                    validate_session_version(*version, path)?;
                }
                visit(entry)?;
            }
            Err(err) if !terminated && err.is_eof() => return Ok(()),
            Err(err) => return Err(err.into()),
        }
    }
}

/// A session file whose header predates rho 1.11's tree format. Callers
/// surface it as is: it names the release that still opens the file.
#[derive(Debug, thiserror::Error)]
#[error(
    "this session was created by rho before 1.11 (session format v{version}) and can't be opened in rho 3; open it with rho 2.x"
)]
pub(crate) struct PreTreeSession {
    pub(crate) version: u32,
}

pub(super) fn validate_session_version(version: u32, path: &Path) -> anyhow::Result<()> {
    match version {
        MIN_SESSION_VERSION..=MAX_SESSION_VERSION => Ok(()),
        1..MIN_SESSION_VERSION => Err(PreTreeSession { version }.into()),
        _ => {
            eprintln!(
                "warning: skipping session {} with unsupported version {version} (maximum supported: {MAX_SESSION_VERSION})",
                path.display()
            );
            anyhow::bail!("unsupported session version {version}")
        }
    }
}

/// A current-format transcript for session `id` in `cwd`: its header, then
/// one root node whose history is `prompts` as user messages, if any.
#[cfg(test)]
pub(super) fn test_transcript(cwd: &Path, id: &str, created_at: u64, prompts: &[&str]) -> String {
    use super::display_rows::StoredDisplayRow;
    use super::tree::{SessionNodeKind, StoredStateTransition};

    let header = SessionEntry::Session {
        version: SESSION_VERSION,
        id: id.into(),
        timestamp: created_at.to_string(),
        cwd: cwd.to_path_buf(),
        agent_id: None,
        agent_fingerprint: None,
        agent_prompt: None,
        agent_role: SessionAgentRole::Root,
        launch_agent: None,
        origin: None,
        parent_session: None,
        started_by: None,
        engine: None,
    };
    let mut entries = vec![header];
    if !prompts.is_empty() {
        let history = prompts
            .iter()
            .map(|prompt| Message::user_text(*prompt))
            .collect::<Vec<_>>();
        let snapshot = SessionSnapshot::new(
            SessionId::from_string(id.to_owned()).expect("test session id"),
            Revision::from_u64(1),
            history,
            ModelIdentity::new("test", "test", "test"),
            CompactionState::default(),
        );
        entries.push(SessionEntry::Node {
            node: SessionNode {
                id: NodeId::new(),
                parent_id: None,
                timestamp: created_at.to_string(),
                kind: SessionNodeKind::Commit,
                compaction_facts: None,
                display_messages: (0..prompts.len()).map(StoredDisplayRow::Model).collect(),
                display_keys: Default::default(),
                display_subagents: Default::default(),
                display_origins: Default::default(),
                display_about: Default::default(),
                display_outputs: Default::default(),
                turn: Default::default(),
                transition: StoredStateTransition::Snapshot {
                    snapshot: Box::new(snapshot),
                },
            },
        });
    }
    entries
        .iter()
        .map(|entry| serde_json::to_string(entry).expect("serialize test entry") + "\n")
        .collect()
}

#[cfg(test)]
pub(super) fn read_entries(path: &Path) -> anyhow::Result<Vec<SessionEntry>> {
    let mut entries = Vec::new();
    visit_entries(path, |entry| {
        entries.push(entry);
        Ok(())
    })?;
    Ok(entries)
}

/// Collapses id-prefix matches to at most one, erroring on an ambiguous prefix.
fn list_session_summaries_by_scan(dir: &Path, cwd: &Path) -> anyhow::Result<Vec<SessionSummary>> {
    let mut summaries = fs::read_dir(dir)?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let unit = SessionUnit::from_path(&entry.path())?;
            summarize_session_file(&unit.transcript_path(), cwd)
                .ok()
                .filter(|record| record.summary.cwd == cwd)
        })
        .map(|record| record.summary)
        .collect::<Vec<_>>();
    summaries.sort_by(|left, right| {
        right
            .updated_at
            .cmp(&left.updated_at)
            .then_with(|| right.created_at.cmp(&left.created_at))
            .then_with(|| left.id.cmp(&right.id))
    });
    Ok(summaries)
}

pub(super) fn clamp_u64_to_i64(value: u64) -> i64 {
    value.min(i64::MAX as u64) as i64
}

pub(super) fn timestamp_from_filename(path: &Path) -> Option<u64> {
    SessionUnit::from_path(path)?.created_at_from_name()
}

#[cfg(test)]
#[path = "persistence_complete_turn_tests.rs"]
mod complete_turn_tests;
