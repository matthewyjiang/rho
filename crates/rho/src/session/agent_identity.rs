//! Identity on the session header line: which agent definition a session
//! belongs to, whether `/agent:` rebound it as a delegated child of which
//! root, and the host that created it.

use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
};

use rho_sdk::SessionSnapshot;
use serde::{Deserialize, Serialize};

use super::{
    index,
    layout::{set_private_file_permissions, timestamp},
    persistence::{session_root, SessionEntry, SessionStore, SESSION_VERSION},
    tree::{NodeId, SessionNode, SessionNodeKind, StoredStateTransition},
    Session, SessionEngine, SessionOrigin, SessionTarget,
};

/// How the session's agent was bound. Absent from the header means `Root`:
/// the process launch agent. `Delegated` marks a session rebound with
/// `/agent:<name>`, by ACP or the daemon, whose reload must restore the
/// child's tool boundary even when the child shares the launch agent's id.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SessionAgentRole {
    #[default]
    Root,
    Delegated,
}

impl SessionAgentRole {
    pub(super) fn is_root(&self) -> bool {
        matches!(self, Self::Root)
    }
}

/// An agent definition a session header names: its id and the fingerprint
/// of the definition the session was created or rebound under.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SavedAgent {
    pub(crate) id: String,
    pub(crate) fingerprint: String,
}

impl SavedAgent {
    /// Refuses to resume as `definition` unless it is this agent with a
    /// fingerprint it accepts: the current one or an exact legacy v1 one.
    pub(crate) fn validate(
        &self,
        definition: &crate::agent::AgentDefinition,
    ) -> anyhow::Result<()> {
        let selected_id = definition.id.as_str();
        anyhow::ensure!(
            self.id == selected_id,
            "cannot resume session created by agent '{}' as selected agent '{selected_id}'",
            self.id
        );
        anyhow::ensure!(
            definition.accepts_stored_fingerprint(&self.fingerprint),
            "cannot resume agent '{selected_id}': its definition changed since the session was created"
        );
        Ok(())
    }
}

/// The agent identity the session file at `path` stores, which a resume as
/// `selected`, when named, needs.
fn saved_identity(path: &Path, selected: Option<&str>) -> anyhow::Result<SavedAgent> {
    match read_agent_identity(path)? {
        Some((id, fingerprint)) => Ok(SavedAgent { id, fingerprint }),
        None => match selected {
            Some(selected) => anyhow::bail!(
                "cannot resume this session as agent '{selected}': the session has no stored agent definition identity"
            ),
            None => anyhow::bail!("the session has no stored agent definition identity"),
        },
    }
}

/// Whether a launch that named `definition` may resume the session at
/// `path`: the session was saved as that agent, under its current text, or,
/// when `definition` is a built-in, a retired text of it, which the daemon
/// reopens it under (see `AgentCatalog::find_saved`).
fn validate_launch(path: &Path, definition: &crate::agent::AgentDefinition) -> anyhow::Result<()> {
    let saved = saved_identity(path, Some(definition.id.as_str()))?;
    let reopens_under =
        crate::agent::retired_text_of(definition, &saved.fingerprint).unwrap_or(definition);
    saved.validate(reopens_under)
}

fn read_header(path: &Path) -> anyhow::Result<SessionEntry> {
    let file = fs::File::open(path)?;
    let line = BufReader::new(file)
        .lines()
        .next()
        .transpose()?
        .ok_or_else(|| anyhow::anyhow!("session file is empty"))?;
    Ok(serde_json::from_str(&line)?)
}

pub(super) fn read_agent_identity(path: &Path) -> anyhow::Result<Option<(String, String)>> {
    match read_header(path)? {
        SessionEntry::Session {
            agent_id: Some(id),
            agent_fingerprint: Some(fingerprint),
            ..
        } => Ok(Some((id, fingerprint))),
        SessionEntry::Session { .. } => Ok(None),
        _ => anyhow::bail!("session file does not start with session metadata"),
    }
}

/// The root agent the session reopens under: its own agent, or the root a
/// session `/agent:` rebound was rebound from. `None` for a delegated
/// session written before launch identities were saved; an error for a root
/// session whose header names no agent.
pub(super) fn read_root_agent(path: &Path) -> anyhow::Result<Option<SavedAgent>> {
    match read_header(path)? {
        SessionEntry::Session {
            agent_role: SessionAgentRole::Delegated,
            launch_agent,
            ..
        } => Ok(launch_agent),
        SessionEntry::Session {
            agent_role: SessionAgentRole::Root,
            agent_id: Some(id),
            agent_fingerprint: Some(fingerprint),
            ..
        } => Ok(Some(SavedAgent { id, fingerprint })),
        SessionEntry::Session { .. } => {
            anyhow::bail!("the session has no saved agent to reopen it as")
        }
        _ => anyhow::bail!("session file does not start with session metadata"),
    }
}

/// The host that created the session, or `None` for a file written before
/// origins were recorded.
pub(super) fn read_origin(path: &Path) -> anyhow::Result<Option<SessionOrigin>> {
    match read_header(path)? {
        SessionEntry::Session { origin, .. } => Ok(origin),
        _ => anyhow::bail!("session file does not start with session metadata"),
    }
}

/// What runs the session's turns, or `None` for Rho's own loop.
pub(super) fn read_engine(path: &Path) -> anyhow::Result<Option<SessionEngine>> {
    match read_header(path)? {
        SessionEntry::Session { engine, .. } => Ok(engine),
        _ => anyhow::bail!("session file does not start with session metadata"),
    }
}

/// The session that started this one through session control, by id, as
/// its header records it; `None` for one nothing started that way.
pub(super) fn read_started_by(path: &Path) -> anyhow::Result<Option<String>> {
    match read_header(path)? {
        SessionEntry::Session { started_by, .. } => Ok(started_by),
        _ => anyhow::bail!("session file does not start with session metadata"),
    }
}

/// The session a fork forks, or `None` for a session that is not a fork.
pub(super) fn read_forked_from(path: &Path) -> anyhow::Result<Option<SessionTarget>> {
    match read_header(path)? {
        SessionEntry::Session {
            origin: Some(SessionOrigin::Fork),
            parent_session,
            ..
        } => Ok(parent_session),
        SessionEntry::Session { .. } => Ok(None),
        _ => anyhow::bail!("session file does not start with session metadata"),
    }
}

/// The session that started a subagent's session, as its header records it,
/// the parent a delete cascades over. `None` for a session of any other
/// origin, and for a subagent whose parent had no file when it started.
pub(super) fn read_subagent_parent(path: &Path) -> anyhow::Result<Option<SessionTarget>> {
    match read_header(path)? {
        SessionEntry::Session {
            origin: Some(SessionOrigin::Subagent),
            parent_session,
            ..
        } => Ok(parent_session),
        SessionEntry::Session { .. } => Ok(None),
        _ => anyhow::bail!("session file does not start with session metadata"),
    }
}

/// The agent id of a session rebound as a delegated child, or `None` for a
/// root session.
pub(super) fn read_delegated_agent_id(path: &Path) -> anyhow::Result<Option<String>> {
    match read_header(path)? {
        SessionEntry::Session {
            agent_role: SessionAgentRole::Root,
            ..
        } => Ok(None),
        SessionEntry::Session {
            agent_role: SessionAgentRole::Delegated,
            agent_id: Some(id),
            ..
        } => Ok(Some(id)),
        SessionEntry::Session {
            agent_role: SessionAgentRole::Delegated,
            agent_id: None,
            ..
        } => anyhow::bail!("delegated session header has no agent id"),
        _ => anyhow::bail!("session file does not start with session metadata"),
    }
}

impl Session {
    pub(crate) fn stored_agent_identity(&self) -> anyhow::Result<Option<(String, String)>> {
        read_agent_identity(&self.path)
    }

    /// The root agent the session reopens under: its own agent, or the
    /// root `/agent:` rebound it from. `None` for a delegated session
    /// written before launch identities were saved; an error for a root
    /// session whose header names no agent.
    pub(crate) fn root_agent(&self) -> anyhow::Result<Option<SavedAgent>> {
        read_root_agent(&self.path)
    }

    /// Rebinds the session to a delegated child agent, only before any
    /// history has been persisted. An initial snapshot is committed atomically
    /// with the identity so reload cannot observe half of the child binding.
    pub(crate) fn rebind_fresh_delegated_agent(
        &self,
        agent_id: &str,
        fingerprint: &str,
        initial_snapshot: Option<&SessionSnapshot>,
    ) -> anyhow::Result<()> {
        self.rewrite_fresh_delegated_identity(agent_id, fingerprint, initial_snapshot)
    }

    /// The child agent id when the session was rebound as a delegated agent.
    pub(crate) fn delegated_agent_id(&self) -> anyhow::Result<Option<String>> {
        read_delegated_agent_id(&self.path)
    }

    /// The child agent the session was rebound as, with the fingerprint of
    /// the definition it was bound under; `None` for a root session.
    pub(crate) fn delegated_agent(&self) -> anyhow::Result<Option<SavedAgent>> {
        match read_delegated_agent_id(&self.path)? {
            Some(_) => saved_identity(&self.path, None).map(Some),
            None => Ok(None),
        }
    }

    /// Whether a launch that named `definition` may resume session
    /// `target`: it was saved as that agent, under its current text or, for
    /// a built-in, a retired text of it, which the daemon reopens it under.
    /// Read without opening the session, which another process may hold.
    pub(crate) fn validate_launch_agent_of(
        target: &SessionTarget,
        definition: &crate::agent::AgentDefinition,
    ) -> anyhow::Result<()> {
        let resolved =
            SessionStore::new(&session_root()?, &target.cwd).resolve_in_workspace(&target.id)?;
        validate_launch(&resolved.path, definition)
    }

    pub(super) fn rewrite_fresh_delegated_identity(
        &self,
        agent_id: &str,
        fingerprint: &str,
        initial_snapshot: Option<&SessionSnapshot>,
    ) -> anyhow::Result<()> {
        if let Some(snapshot) = initial_snapshot {
            anyhow::ensure!(
                snapshot.session_id().as_str() == self.id,
                "snapshot session id '{}' does not match store id '{}'",
                snapshot.session_id(),
                self.id,
            );
        }
        let mut cursor = self
            .write_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let contents = fs::read_to_string(&self.path)?;
        let mut lines = contents.lines();
        let header = lines
            .next()
            .ok_or_else(|| anyhow::anyhow!("session file is empty"))?;
        if lines.next().is_some() {
            anyhow::bail!("cannot rebind agent: the session already has history");
        }
        let mut entry: SessionEntry = serde_json::from_str(header)?;
        let SessionEntry::Session {
            version,
            agent_id: stored_id,
            agent_fingerprint,
            agent_role,
            launch_agent,
            ..
        } = &mut entry
        else {
            anyhow::bail!("session file does not start with session metadata");
        };
        // The root's identity moves aside, so a reload can bind the root
        // again and cap the child at its tools. A header already delegated
        // keeps the launch identity it has.
        if agent_role.is_root() {
            *launch_agent = stored_id
                .take()
                .zip(agent_fingerprint.take())
                .map(|(id, fingerprint)| SavedAgent { id, fingerprint });
        }
        *stored_id = Some(agent_id.to_owned());
        *agent_fingerprint = Some(fingerprint.to_owned());
        *agent_role = SessionAgentRole::Delegated;
        if initial_snapshot.is_some() {
            // A header-only file has no history to migrate, so its new root
            // snapshot can use the current format.
            *version = SESSION_VERSION;
        }

        let parent = self
            .path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("session file has no parent directory"))?;
        let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
        set_private_file_permissions(temporary.as_file())?;
        serde_json::to_writer(&mut temporary, &entry)?;
        temporary.write_all(b"\n")?;
        if let Some(snapshot) = initial_snapshot {
            let state = SessionEntry::Node {
                node: SessionNode {
                    id: NodeId::new(),
                    parent_id: None,
                    timestamp: timestamp(),
                    kind: SessionNodeKind::Commit,
                    compaction_facts: None,
                    transition: StoredStateTransition::Snapshot {
                        snapshot: Box::new(snapshot.clone()),
                    },
                    display_messages: Vec::new(),
                    display_keys: Default::default(),
                    display_subagents: Default::default(),
                    turn_end: None,
                },
            };
            serde_json::to_writer(&mut temporary, &state)?;
            temporary.write_all(b"\n")?;
        }
        temporary.as_file().sync_all()?;
        temporary.persist(&self.path)?;
        cursor.valid_len = None;
        cursor.invalidate_tree();
        // The index records the agent the session now runs as, with its
        // transcript stats. Refresh them best-effort, like every other
        // persistence operation.
        let _ = index::sync_session_file(&self.session_root, &self.cwd, &self.path);
        Ok(())
    }
}

#[cfg(test)]
#[path = "agent_identity_tests.rs"]
mod tests;
