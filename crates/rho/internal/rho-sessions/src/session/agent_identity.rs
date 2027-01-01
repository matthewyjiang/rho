//! Identity on the session header line: which agent definition a session
//! belongs to, whether `/agent:` rebound it as a delegated child of which
//! root, and the host that created it.

use std::{
    fs,
    io::{BufRead, BufReader},
    path::Path,
};

use rho_providers::model::Message;
use rho_sdk::{CompactionState, SessionSnapshot};
use serde::{Deserialize, Serialize};

use crate::agent::AgentDefinition;
use rho_other_agents::prompt_policy::PromptPolicy;

use super::{
    child_choice::SavedChoice,
    index,
    layout::timestamp,
    persistence::{session_root, SessionEntry, SessionStore, SESSION_VERSION},
    tree::{NodeId, SessionNode, SessionNodeKind, SessionTree, StoredStateTransition},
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

/// An agent definition a session header names: its id, the fingerprint of
/// the definition the session was created or rebound under, and that
/// definition's instructions, which the session keeps. A session that
/// starts from a reopened one, as a fork, saves the fingerprint of what it
/// runs, the current definition with the kept instructions, which no file
/// may have; only a workflow node's reopen compares it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedAgent {
    pub id: String,
    pub fingerprint: String,
    /// `None` in a file written before instructions were kept, or for an
    /// external runtime's own agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<PromptPolicy>,
}

impl SavedAgent {
    /// An identity that keeps no instructions: an external runtime's own
    /// agent, or a run nothing continues.
    pub fn named(id: &str, fingerprint: &str) -> Self {
        Self {
            id: id.to_owned(),
            fingerprint: fingerprint.to_owned(),
            prompt: None,
        }
    }

    /// Refuses to resume as `definition` unless it is this agent: a session
    /// never reopens as another agent, with that agent's tools (#1661).
    pub(crate) fn validate(&self, definition: &AgentDefinition) -> anyhow::Result<()> {
        let selected_id = definition.id.as_str();
        anyhow::ensure!(
            self.id == selected_id,
            "cannot resume session created by agent '{}' as selected agent '{selected_id}'",
            self.id
        );
        Ok(())
    }
}

/// The root agent a session reopens under, as its header names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SavedRoot {
    /// The session's own agent, whose instructions its prompt renders.
    Own(SavedAgent),
    /// The root a session `/agent:` rebound was rebound from, which only
    /// caps its child's tools; the child's instructions are the session's.
    LaunchedFrom(SavedAgent),
}

impl SavedRoot {
    pub fn agent(&self) -> &SavedAgent {
        match self {
            Self::Own(agent) | Self::LaunchedFrom(agent) => agent,
        }
    }
}

/// The agent identity the session file at `path` stores, which a resume as
/// `selected`, when named, needs.
fn saved_identity(path: &Path, selected: Option<&str>) -> anyhow::Result<SavedAgent> {
    match read_agent_identity(path)? {
        Some(saved) => Ok(saved),
        None => match selected {
            Some(selected) => anyhow::bail!(
                "cannot resume this session as agent '{selected}': the session has no stored agent definition identity"
            ),
            None => anyhow::bail!("the session has no stored agent definition identity"),
        },
    }
}

/// Whether a launch that named `definition` may resume the session at
/// `path`: the session was saved as that agent.
fn validate_launch(path: &Path, definition: &AgentDefinition) -> anyhow::Result<()> {
    saved_identity(path, Some(definition.id.as_str()))?.validate(definition)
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

pub(super) fn read_agent_identity(path: &Path) -> anyhow::Result<Option<SavedAgent>> {
    match read_header(path)? {
        SessionEntry::Session {
            agent_id: Some(id),
            agent_fingerprint: Some(fingerprint),
            agent_prompt: prompt,
            ..
        } => Ok(Some(SavedAgent {
            id,
            fingerprint,
            prompt,
        })),
        SessionEntry::Session { .. } => Ok(None),
        _ => anyhow::bail!("session file does not start with session metadata"),
    }
}

/// The root agent the session reopens under: its own agent, or the root a
/// session `/agent:` rebound was rebound from. `None` for a delegated
/// session written before launch identities were saved; an error for a root
/// session whose header names no agent.
pub(super) fn read_root_agent(path: &Path) -> anyhow::Result<Option<SavedRoot>> {
    match read_header(path)? {
        SessionEntry::Session {
            agent_role: SessionAgentRole::Delegated,
            launch_agent,
            ..
        } => Ok(launch_agent.map(SavedRoot::LaunchedFrom)),
        SessionEntry::Session {
            agent_role: SessionAgentRole::Root,
            agent_id: Some(id),
            agent_fingerprint: Some(fingerprint),
            agent_prompt: prompt,
            ..
        } => Ok(Some(SavedRoot::Own(SavedAgent {
            id,
            fingerprint,
            prompt,
        }))),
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

/// What the header of the session file at `path` says of its engine.
pub(super) fn read_header_engine(path: &Path) -> anyhow::Result<HeaderEngine> {
    match read_header(path)? {
        SessionEntry::Session {
            version, engine, ..
        } => Ok(HeaderEngine { version, engine }),
        _ => anyhow::bail!("session file does not start with session metadata"),
    }
}

/// What a session file's header says of the engine that runs its turns.
pub(super) struct HeaderEngine {
    /// The file's format version.
    pub(super) version: u32,
    /// The engine it was created on: `None` for Rho's own loop.
    pub(super) engine: Option<SessionEngine>,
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
    pub(crate) fn stored_agent_identity(&self) -> anyhow::Result<Option<SavedAgent>> {
        read_agent_identity(&self.path)
    }

    /// The root agent the session reopens under: its own agent, or the
    /// root `/agent:` rebound it from. `None` for a delegated session
    /// written before launch identities were saved; an error for a root
    /// session whose header names no agent. Its own agent has the
    /// instructions the conversation runs on, which a compaction may have
    /// moved it to since the header was written.
    pub fn root_agent(&self) -> anyhow::Result<Option<SavedRoot>> {
        let mut root = read_root_agent(&self.path)?;
        if let Some(SavedRoot::Own(agent)) = &mut root {
            if let Some(moved_to) = self.active_instructions()? {
                agent.prompt = Some(moved_to);
            }
        }
        Ok(root)
    }

    /// Rebinds the session to a delegated child agent, only before any
    /// history has been persisted. The caller's initial snapshot includes
    /// the current settings and replaces any settings-only baseline atomically
    /// with the identity. Without one the baseline stays as written.
    pub(crate) fn rebind_fresh_delegated_agent(
        &self,
        agent: &SavedAgent,
        initial_snapshot: Option<&SessionSnapshot>,
    ) -> anyhow::Result<()> {
        self.rewrite_fresh_delegated_identity(agent, initial_snapshot)
    }

    /// The child agent id when the session was rebound as a delegated agent.
    pub fn delegated_agent_id(&self) -> anyhow::Result<Option<String>> {
        read_delegated_agent_id(&self.path)
    }

    /// The child agent the session was rebound as, with the fingerprint and
    /// instructions of the definition it was bound under; `None` for a root
    /// session.
    pub fn delegated_agent(&self) -> anyhow::Result<Option<SavedAgent>> {
        match read_delegated_agent_id(&self.path)? {
            Some(_) => saved_identity(&self.path, None).map(Some),
            None => Ok(None),
        }
    }

    /// Whether a launch that named `definition` may resume session
    /// `target`: it was saved as that agent. Read without opening the
    /// session, which another process may hold.
    pub fn validate_launch_agent_of(
        target: &SessionTarget,
        definition: &AgentDefinition,
    ) -> anyhow::Result<()> {
        let resolved =
            SessionStore::new(&session_root()?, &target.cwd).resolve_in_workspace(&target.id)?;
        validate_launch(&resolved.path, definition)
    }

    pub(super) fn rewrite_fresh_delegated_identity(
        &self,
        agent: &SavedAgent,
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
        let publication = self.lease.replacing();
        let (mut entry, mut rest) = self.read_for_rewrite()?;
        let SessionEntry::Session {
            version,
            origin,
            agent_id: stored_id,
            agent_fingerprint,
            agent_prompt,
            agent_role,
            launch_agent,
            ..
        } = &mut entry
        else {
            anyhow::bail!("session file does not start with session metadata");
        };
        anyhow::ensure!(
            !matches!(origin, Some(SessionOrigin::Fork | SessionOrigin::Unknown))
                && (rest.iter().all(u8::is_ascii_whitespace)
                    || self.settings_only_baseline(&rest)?),
            "cannot rebind agent: the session already has history"
        );
        // The root's identity moves aside, so a reload can bind the root
        // again and cap the child at its tools. A header already delegated
        // keeps the launch identity it has.
        if agent_role.is_root() {
            let prompt = agent_prompt.take();
            *launch_agent =
                stored_id
                    .take()
                    .zip(agent_fingerprint.take())
                    .map(|(id, fingerprint)| SavedAgent {
                        id,
                        fingerprint,
                        prompt,
                    });
        }
        *stored_id = Some(agent.id.clone());
        *agent_fingerprint = Some(agent.fingerprint.clone());
        *agent_prompt = agent.prompt.clone();
        *agent_role = SessionAgentRole::Delegated;
        if let Some(snapshot) = initial_snapshot {
            // No history to migrate: the new root can use the current format.
            *version = SESSION_VERSION;
            rest.clear();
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
                    display_origins: Default::default(),
                    display_about: Default::default(),
                    display_outputs: Default::default(),
                    turn: Default::default(),
                },
            };
            serde_json::to_writer(&mut rest, &state)?;
            rest.push(b'\n');
        }
        self.replace_file(&mut cursor, &entry, &rest)?;
        drop(publication);
        // The index records the agent the session now runs as, with its
        // transcript stats. Refresh them best-effort, like every other
        // persistence operation.
        let _ = index::sync_session_file(&self.session_root, &self.cwd, &self.path);
        Ok(())
    }

    /// Snapshot key of the host's settings for this session itself.
    pub(crate) const SETTINGS_METADATA: &str = "rho.session.settings";

    /// Settings saves can form a chain of snapshots and deltas before the
    /// first prompt. Check every save, not just what the active leaf shows.
    fn settings_only_baseline(&self, rest: &[u8]) -> anyhow::Result<bool> {
        // Normal replay tolerates an interrupted last append. A rewrite must
        // not discard what might be the first evidence of a turn.
        if !rest.ends_with(b"\n") {
            return Ok(false);
        }
        let mut parent = None;
        let tree = SessionTree::load_with_entry_visitor(&self.path, |entry| {
            match entry {
                SessionEntry::Session { .. } => (),
                SessionEntry::Node { node }
                    if node.parent_id == parent
                        && node.kind == SessionNodeKind::Commit
                        && node.compaction_facts.is_none()
                        && node.turn.turn_end.is_none()
                        && node.display_messages.is_empty()
                        && node.display_keys.is_empty()
                        && node.display_subagents.is_empty()
                        && node.display_origins.is_empty()
                        && node.display_about.is_empty()
                        && matches!(
                            node.transition.model_messages(),
                            [] | [Message::System(_)]
                        ) =>
                {
                    parent = Some(node.id.clone());
                }
                SessionEntry::Node { .. } | SessionEntry::SetLeaf { .. } => {
                    anyhow::bail!("cannot rebind agent: the session already has history")
                }
            }
            Ok(())
        })?;
        let uncompacted = tree.nodes_in_storage_order().all(|node| {
            node.facts().model_len <= 1 && node.facts().compaction == CompactionState::default()
        });
        let choice = SavedChoice::in_tree(&tree);
        let own = tree.newest_node_metadata(Self::SETTINGS_METADATA);
        Ok(uncompacted
            && (choice.record.is_some() || own.is_some())
            && choice.is_readable()
            && own.is_none_or(|raw| {
                serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(raw).is_ok()
            }))
    }
}

#[cfg(test)]
#[path = "agent_identity_tests.rs"]
mod tests;
