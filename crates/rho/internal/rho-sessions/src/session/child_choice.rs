//! The record shared by live sessions, closed-session lookups and deletion.
//! A separate mark leaves the copy readable by older versions. They may
//! change the copy but cannot update the mark; a mismatch means own.

use super::{
    agent_identity, engine_change::engine_after, persistence::ResolvedSession, tree::SessionTree,
    Session, SessionEngine,
};
use rho_other_agents::{agent_runtime::AgentRuntime, permission::PermissionMode};
use rho_protocol as wire;
use rho_sdk::{ReasoningLevel, SessionSnapshot};
use serde::{Deserialize, Serialize};
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};

/// The snapshot metadata key of a session's [`StartedSessionDefaults`].
pub(crate) const STARTED_SESSION_DEFAULTS_METADATA: &str = "rho.session.started_session_defaults";

/// The permission mode, runtime, model and reasoning level the sessions a
/// session starts open with, as its file keeps them. A part left `None`
/// leaves it to the config those sessions open with. A record with a field
/// this rho does not know, as a newer one may save, does not read: reading
/// it would drop that field, so a rho that predates `runtime` refuses to
/// start sessions under a choice of another runtime rather than start them
/// on its own loop, and one that predates `reasoning` those under a chosen
/// level. Each part is saved only when chosen, so a choice without it reads
/// in a rho that predates it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartedSessionDefaults {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<StartedMode>,
    /// The runtime they run on, on another than rho's as its built-in agent
    /// or the agent that reports to its starter; saved only then, so a
    /// choice of rho's loop reads in a rho that predates the field.
    #[serde(default, skip_serializing_if = "is_rho")]
    pub runtime: AgentRuntime,
    /// One of `runtime`'s models.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<StartedModel>,
    /// The level they reason at, each at the nearest its model takes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<ReasoningLevel>,
}

fn is_rho(runtime: &AgentRuntime) -> bool {
    *runtime == AgentRuntime::Rho
}

/// A chosen permission mode, saved as [`PermissionMode::as_str`] names it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum StartedMode {
    Known(PermissionMode),
    /// A name this rho does not know, as a newer one may have saved. Kept
    /// as it was read, so a save does not erase it, and no session opens in
    /// it: the daemon refuses to start one under it.
    Unknown(String),
}

impl From<String> for StartedMode {
    fn from(name: String) -> Self {
        PermissionMode::ALL
            .into_iter()
            .find(|mode| mode.as_str() == name)
            .map_or(Self::Unknown(name), Self::Known)
    }
}

impl From<StartedMode> for String {
    fn from(mode: StartedMode) -> Self {
        match mode {
            StartedMode::Known(mode) => mode.as_str().to_owned(),
            StartedMode::Unknown(name) => name,
        }
    }
}

/// A model by its provider and the provider's model id. Each started
/// session runs it on an auth that has credentials.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartedModel {
    pub provider: String,
    pub model: String,
}

pub(super) const FOLLOWING: &str = "rho.session.follows_starter";
const COPY_FILE: &str = "started_sessions.json";
const MARK_FILE: &str = "follows_starter.json";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedChoice {
    pub(crate) record: Option<String>,
    pub(crate) follows: bool,
}

impl Default for SavedChoice {
    fn default() -> Self {
        Self {
            record: None,
            follows: true,
        }
    }
}

impl SavedChoice {
    pub(super) fn is_readable(&self) -> bool {
        self.record.as_deref().is_none_or(|raw| {
            Self::decode(raw).is_ok_and(|choice| {
                !matches!(choice.permission_mode, Some(StartedMode::Unknown(_)))
            })
        })
    }

    pub(crate) fn decode(raw: &str) -> serde_json::Result<StartedSessionDefaults> {
        let object = serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(raw)?;
        serde_json::from_value(serde_json::Value::Object(object))
    }

    pub(crate) fn following(record: String) -> Self {
        Self {
            record: Some(record),
            follows: true,
        }
    }

    pub(crate) fn in_tree(tree: &SessionTree) -> Self {
        let record = tree.newest_node_metadata(STARTED_SESSION_DEFAULTS_METADATA);
        Self {
            record: record.map(str::to_owned),
            follows: record.is_none() || record == tree.newest_node_metadata(FOLLOWING),
        }
    }

    pub fn by_id(cwd: &Path, id: &str) -> anyhow::Result<Self> {
        Self::read(
            &super::resolve_saved(cwd, id)?,
            &rho_other_agents::paths::rho_dir()?,
        )
    }

    pub(super) fn read(resolved: &ResolvedSession, rho_home: &Path) -> anyhow::Result<Self> {
        let header = agent_identity::read_header_engine(&resolved.path)?;
        let tree = resolved.tree()?;
        let engine = engine_after(
            &resolved.path,
            header.engine,
            tree.latest_handoff()?,
            rho_home,
        )?;
        if let Some(dir) = folder(engine, rho_home)? {
            if let Some(choice) = Self::in_folder(&dir)? {
                return Ok(choice);
            }
        }
        Ok(Self::in_tree(&tree))
    }

    pub(super) fn check_save(stored: &Session, rho_home: &Path) -> anyhow::Result<()> {
        anyhow::ensure!(
            folder(stored.engine()?, rho_home)?.is_some()
                || stored
                    .with_session_tree(|tree| Ok(tree.nodes_in_storage_order().next().is_some()))?,
            "session has no snapshot"
        );
        Ok(())
    }

    pub(super) fn save(&self, stored: &Session, rho_home: &Path) -> anyhow::Result<()> {
        match folder(stored.engine()?, rho_home)? {
            Some(dir) => self.save_folder(&dir),
            None => self.save_metadata(stored, /*initial*/ None),
        }
    }

    fn metadata(&self) -> Option<[(&'static str, &str); 2]> {
        let record = self.record.as_deref()?;
        let mark = if self.follows { record } else { "" };
        Some([
            (STARTED_SESSION_DEFAULTS_METADATA, record),
            (FOLLOWING, mark),
        ])
    }

    pub(crate) fn decorate(&self, mut snapshot: SessionSnapshot) -> SessionSnapshot {
        if let Some(entries) = self.metadata() {
            for (key, value) in entries {
                snapshot = snapshot.with_metadata(key, value);
            }
        }
        snapshot
    }

    pub(crate) fn save_metadata(
        &self,
        stored: &Session,
        initial: Option<&SessionSnapshot>,
    ) -> anyhow::Result<()> {
        let entries = self
            .metadata()
            .ok_or_else(|| anyhow::anyhow!("missing child settings"))?;
        if !stored.replace_session_metadata(&entries)? {
            let snapshot = initial.ok_or_else(|| anyhow::anyhow!("session has no snapshot"))?;
            stored.save_snapshot(&self.decorate(snapshot.clone()), &[])?;
        }
        Ok(())
    }

    pub fn in_folder(dir: &Path) -> anyhow::Result<Option<Self>> {
        let Some(mut copy) = Self::read_copy(dir)? else {
            return Ok(None);
        };
        if let Some(record) = &mut copy.record {
            if record.ends_with('\n') {
                record.pop();
            }
        }
        Ok(Some(copy))
    }

    fn read_copy(dir: &Path) -> anyhow::Result<Option<Self>> {
        let record = match std::fs::read_to_string(dir.join(COPY_FILE)) {
            Ok(record) => record,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let follows = match std::fs::read(dir.join(MARK_FILE)) {
            Ok(mark) => serde_json::from_slice::<Vec<String>>(&mark)?.contains(&record),
            Err(error) if error.kind() == ErrorKind::NotFound => false,
            Err(error) => return Err(error.into()),
        };
        Ok(Some(Self {
            record: Some(record),
            follows,
        }))
    }

    pub fn save_folder(&self, dir: &Path) -> anyhow::Result<()> {
        rho_other_agents::subagent::ensure_private_directory(dir)?;
        let write = |name: &str, bytes: &[u8]| {
            let path = dir.join(name);
            rho_atomic_file::write_bytes_atomically(&path, bytes)
                .map_err(|error| anyhow::anyhow!("could not save {}: {error}", path.display()))
        };
        let old = match Self::read_copy(dir) {
            Ok(old) => old.unwrap_or_default(),
            // A mode replacement repairs an unreadable copy. Never treat
            // it as missing when adopting an inherited value.
            Err(_) if !self.follows => {
                let record = self
                    .record
                    .as_deref()
                    .ok_or_else(|| anyhow::anyhow!("missing child settings"))?;
                write(COPY_FILE, record.as_bytes())?;
                return write(MARK_FILE, b"[]");
            }
            Err(error) => return Err(error),
        };
        self.replace_folder(old, write)
    }

    fn replace_folder(
        &self,
        old: Self,
        write: impl Fn(&str, &[u8]) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        let record = self
            .record
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("missing child settings"))?;
        // Mark the exact bytes of a newline-terminated JSON file. An
        // older daemon writes compact JSON without a newline. Even after
        // an interrupted refresh, its edit cannot match a previous copy.
        let copy = format!("{record}\n");
        let mut marked = Vec::new();
        if self.follows {
            marked.push(copy.clone());
        }
        // The old copy retains its meaning until the replacement commits.
        // A change that only toggles inheritance commits with the mark.
        let same = old.record.as_ref() == Some(&copy);
        if old.follows && !same {
            if let Some(previous) = old.record {
                marked.push(previous);
            }
        }
        write(MARK_FILE, &serde_json::to_vec(&marked)?)?;
        if !same {
            write(COPY_FILE, copy.as_bytes())?;
        }
        Ok(())
    }
}

fn folder(engine: Option<SessionEngine>, home: &Path) -> anyhow::Result<Option<PathBuf>> {
    match engine {
        Some(
            SessionEngine::AcpSession { artifacts, .. }
            | SessionEngine::AgentSession { artifacts, .. },
        ) => Ok(Some(artifacts.directory(home))),
        None | Some(SessionEngine::Acp { .. }) => Ok(None),
        Some(SessionEngine::Unknown) => anyhow::bail!("unknown session engine"),
    }
}

/// A model chosen for the sessions a session starts, as its file keeps it.
impl From<wire::ModelRef> for StartedModel {
    fn from(wire::ModelRef { provider, model }: wire::ModelRef) -> Self {
        Self { provider, model }
    }
}

#[cfg(test)]
#[path = "child_choice_tests.rs"]
mod tests;
