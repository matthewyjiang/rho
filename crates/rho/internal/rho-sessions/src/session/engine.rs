//! Sessions whose turns another engine than Rho's own loop runs: an agent
//! on an external runtime over ACP, which keeps its own conversation. That
//! is a subagent or workflow agent node's one run, or a daemon session the
//! agent runs turn by turn. The file records each prompt and final reply,
//! for listings, search and reading, and its header names the artifacts,
//! whose attach journal holds what the agent showed, for clients that
//! replay it.
//!
//! The file records the run's agent, which no Rho runtime runs: a build
//! that predates the engine exports the file but refuses to open it, to
//! continue or to read it, as it cannot bind its agent; a subagent's it
//! also refuses to continue for its origin, as only its parent does.

use std::path::{Component, Path, PathBuf};

use rho_sdk::{
    model::{Message, ModelIdentity},
    CompactionState, Revision, SessionId, SessionSnapshot,
};
use serde::{Deserialize, Serialize};

use super::{
    agent_identity,
    persistence::{ENGINE_CHANGE_VERSION, SESSION_VERSION},
    session_root,
    settled_turn::TurnMark,
    tree::{DisplayMarks, MessageKey},
    unix_timestamp_secs, SavedAgent, Session, SessionProvenance, SessionStore,
};
use crate::added_dirs::AddedDirs;
use rho_other_agents::agent_runtime::AgentRuntime;

/// What runs a session's turns, as its header records it. A header with
/// none is a session of Rho's own loop.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SessionEngine {
    /// A subagent or workflow agent node run on an external agent runtime
    /// over ACP, in `permission_mode`. What it showed is the attach journal
    /// among the run's `artifacts`, whose status names the runtime. Nothing
    /// continues, forks or resumes it.
    ///
    /// A later Rho must not change these fields: a header whose `acp`
    /// engine does not read does not read at all.
    Acp {
        artifacts: RunArtifacts,
        permission_mode: rho_protocol::PermissionMode,
    },
    /// A daemon session whose turns an agent on an external runtime runs
    /// over ACP, in `permission_mode`, one agent process per turn: each
    /// turn after the first resumes the agent's own session, which the
    /// status among the session's `artifacts` names. Its attach journal
    /// holds every turn, each from its prompt. Nothing forks it.
    ///
    /// A later Rho must not change these fields, as for [`Self::Acp`].
    AcpSession {
        artifacts: RunArtifacts,
        permission_mode: rho_protocol::PermissionMode,
    },
    /// As [`Self::AcpSession`], for an agent that isn't `runtime`'s own
    /// ([`AgentRuntime::session_agent`]): the header names both, and keeps
    /// the instructions the agent opened with. Its header is of version
    /// [`ENGINE_CHANGE_VERSION`], and a release that knows no such engine
    /// reads it as unknown: either refuses the file rather than run the
    /// agent on Rho's own loop.
    ///
    /// A later Rho must not change these fields, as for [`Self::Acp`].
    AgentSession {
        artifacts: RunArtifacts,
        permission_mode: rho_protocol::PermissionMode,
        runtime: rho_protocol::AgentRuntime,
    },
    /// An engine a later Rho records that this one does not know.
    #[serde(other)]
    Unknown,
}

impl SessionEngine {
    /// The runtime the header names, for an engine that names one.
    pub(super) fn runtime(&self) -> Option<rho_protocol::AgentRuntime> {
        match self {
            Self::AgentSession { runtime, .. } => Some(*runtime),
            Self::Acp { .. } | Self::AcpSession { .. } | Self::Unknown => None,
        }
    }

    /// The version of the header of a new file on `engine`: the oldest whose
    /// releases do not misread it.
    pub(super) fn header_version(engine: Option<&Self>) -> u32 {
        match engine {
            Some(Self::AgentSession { .. }) => ENGINE_CHANGE_VERSION,
            Some(Self::Acp { .. } | Self::AcpSession { .. } | Self::Unknown) | None => {
                SESSION_VERSION
            }
        }
    }
}

/// The directory of a run's artifacts, its status and attach journal, as a
/// path under the rho home, which holds every run's: a subagent run's under
/// `subagents` or its parent session's folder, a workflow node attempt's
/// under `workflows`. Only plain components, so it never leaves the home.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "PathBuf", into = "PathBuf")]
pub struct RunArtifacts(PathBuf);

impl RunArtifacts {
    /// The artifacts in `directory`, which must be under `rho_home`.
    pub(crate) fn of(directory: &Path, rho_home: &Path) -> anyhow::Result<Self> {
        let relative = directory.strip_prefix(rho_home).map_err(|_| {
            anyhow::anyhow!(
                "the run's artifacts at {} are outside the rho home {}",
                directory.display(),
                rho_home.display()
            )
        })?;
        Self::try_from(relative.to_path_buf())
    }

    /// The artifacts' directory under `rho_home`.
    pub fn directory(&self, rho_home: &Path) -> PathBuf {
        rho_home.join(&self.0)
    }
}

impl TryFrom<PathBuf> for RunArtifacts {
    type Error = anyhow::Error;

    fn try_from(path: PathBuf) -> anyhow::Result<Self> {
        let plain = path
            .components()
            .all(|component| matches!(component, Component::Normal(_)));
        anyhow::ensure!(
            plain && path.components().next().is_some(),
            "{} is not a path under the rho home",
            path.display()
        );
        Ok(Self(path))
    }
}

impl From<RunArtifacts> for PathBuf {
    fn from(artifacts: RunArtifacts) -> Self {
        artifacts.0
    }
}

impl Session {
    /// Creates the file of session `id` in `cwd`'s workspace, which came
    /// from `provenance` as agent `agent` (its id and fingerprint) and runs
    /// on `engine`.
    pub(crate) fn create_on_engine(
        cwd: &Path,
        id: &str,
        agent: (&str, &str),
        provenance: SessionProvenance,
        engine: &SessionEngine,
    ) -> anyhow::Result<Self> {
        Self::create_on_engine_in_root(&session_root()?, cwd, id, agent, provenance, engine)
    }

    fn create_on_engine_in_root(
        session_root: &Path,
        cwd: &Path,
        id: &str,
        agent: (&str, &str),
        provenance: SessionProvenance,
        engine: &SessionEngine,
    ) -> anyhow::Result<Self> {
        let created_at = unix_timestamp_secs();
        let path = SessionStore::new(session_root, cwd).create_path(id, created_at)?;
        let session = Self::from_parts(session_root, cwd, id.to_owned(), path)?;
        session.append_session_metadata(
            id.to_owned(),
            created_at,
            Some(&super::SavedAgent::named(agent.0, agent.1)),
            provenance,
            Some(engine),
        )?;
        Ok(session)
    }

    /// Creates the file of session `id` in `cwd`'s workspace, which came
    /// from `provenance` and whose turns `agent` runs on `runtime`, an
    /// external one, in `permission_mode`: [`SessionEngine::AcpSession`] for
    /// the runtime's own agent, whose instructions the file leaves out, else
    /// [`SessionEngine::AgentSession`]. Its artifacts are in the session's
    /// own folder, which its delete removes; returns their directory too.
    pub fn create_on_agent(
        cwd: &Path,
        id: &str,
        agent: SavedAgent,
        runtime: AgentRuntime,
        provenance: SessionProvenance,
        permission_mode: rho_protocol::PermissionMode,
    ) -> anyhow::Result<(Self, PathBuf)> {
        let rho_home = rho_other_agents::paths::rho_dir()?;
        Self::create_on_agent_in(
            &rho_home,
            cwd,
            id,
            agent,
            runtime,
            provenance,
            permission_mode,
        )
    }

    pub(super) fn create_on_agent_in(
        rho_home: &Path,
        cwd: &Path,
        id: &str,
        agent: SavedAgent,
        runtime: AgentRuntime,
        provenance: SessionProvenance,
        permission_mode: rho_protocol::PermissionMode,
    ) -> anyhow::Result<(Self, PathBuf)> {
        let session_root = super::layout::session_root_in(rho_home);
        let created_at = unix_timestamp_secs();
        let path = SessionStore::new(&session_root, cwd).create_path(id, created_at)?;
        let artifacts = super::layout::SessionUnit::from_path(&path)
            .and_then(|unit| unit.agent_dir())
            .ok_or_else(|| anyhow::anyhow!("a new session at {} has no folder", path.display()))?;
        let kept = RunArtifacts::of(&artifacts, rho_home)?;
        let (agent, engine) = match runtime.session_agent() == Some(agent.id.as_str()) {
            true => (
                SavedAgent::named(&agent.id, &agent.fingerprint),
                SessionEngine::AcpSession {
                    artifacts: kept,
                    permission_mode,
                },
            ),
            false => (
                agent,
                SessionEngine::AgentSession {
                    artifacts: kept,
                    permission_mode,
                    runtime: runtime.into(),
                },
            ),
        };
        let session = Self::from_parts(&session_root, cwd, id.to_owned(), path)?;
        session.append_session_metadata(
            id.to_owned(),
            created_at,
            Some(&agent),
            provenance,
            Some(&engine),
        )?;
        Ok((session, artifacts))
    }

    /// Saves `history`, the conversation of a session another engine runs
    /// on `model`, whose last rows, `shown`, it adds, as the next revision
    /// of the session's active leaf; `first_key` is the key the first of
    /// them is known by, if any. `heard` are the background processes whose
    /// ends the engine got by now, which no later load tells it again.
    pub fn save_engine_history(
        &self,
        history: &[Message],
        shown: &[Message],
        first_key: Option<MessageKey>,
        model: ModelIdentity,
        heard: Vec<String>,
    ) -> anyhow::Result<()> {
        let marks = DisplayMarks {
            keys: first_key.into_iter().map(|key| (0, key)).collect(),
            ..DisplayMarks::default()
        };
        let snapshot = self.engine_snapshot(history, model)?;
        self.save_turn(&snapshot, shown, marks, TurnMark::heard(heard))
    }

    /// Saves `dirs` as the directories the session added, `history` as it
    /// was, which each later save keeps ([`Self::engine_snapshot`]).
    pub fn save_engine_dirs(
        &self,
        dirs: &AddedDirs,
        history: &[Message],
        model: ModelIdentity,
    ) -> anyhow::Result<()> {
        let snapshot = dirs.decorate(self.engine_snapshot(history, model)?);
        self.save_snapshot(&snapshot, &[])
    }

    /// The session that started this one through session control, by id;
    /// `None` for one a person or an agent outside any session opened.
    pub fn started_by(&self) -> anyhow::Result<Option<String>> {
        agent_identity::read_started_by(&self.path)
    }

    /// Saves `prompt` as the first message of a session another engine
    /// runs on `model`, as the run starts.
    pub fn save_engine_prompt(&self, prompt: &str, model: ModelIdentity) -> anyhow::Result<()> {
        let history = vec![Message::user_text(prompt)];
        self.save_snapshot(&self.engine_snapshot(&history, model)?, &history)
    }

    /// Saves the `reply` a run another engine ran on `model` gave to
    /// `prompt`, once it ended. `prompt_row` says whether
    /// [`Self::save_engine_prompt`] saved the prompt's row; when it did not,
    /// the prompt's row is saved here, before the reply's, so the session
    /// never shows a reply without its prompt.
    pub fn save_engine_reply(
        &self,
        prompt: &str,
        reply: &str,
        model: ModelIdentity,
        prompt_row: PromptRow,
    ) -> anyhow::Result<()> {
        let history = vec![Message::user_text(prompt), Message::assistant_text(reply)];
        let shown = match prompt_row {
            PromptRow::Saved => &history[1..],
            PromptRow::Unsaved => &history[..],
        };
        self.save_snapshot(&self.engine_snapshot(&history, model)?, shown)
    }

    /// Saves the handoff that moves the session, which an agent of another
    /// runtime ran, to Rho's loop, as one node: from it on the session opens
    /// there, on the history `taken` left, with what `decorate` records.
    pub(crate) fn save_engine_handoff(
        &self,
        taken: EngineHandoff<'_>,
        decorate: impl FnOnce(SessionSnapshot) -> SessionSnapshot,
    ) -> anyhow::Result<()> {
        let EngineHandoff {
            history,
            model,
            counts,
            handoff,
        } = taken;
        let snapshot = self.engine_snapshot(history, model)?;
        // Moved on, or it doesn't save as a compaction, which records the
        // handoff.
        let before = snapshot.compaction();
        let compaction = CompactionState::from_parts(
            before.completed_compactions().saturating_add(1),
            before.removed_messages().saturating_add(
                counts
                    .previous_messages
                    .saturating_sub(counts.current_messages),
            ),
            Some(snapshot.revision()),
        )
        .with_removed_tokens(
            before
                .removed_tokens()
                .saturating_add(counts.previous_tokens.saturating_sub(counts.current_tokens)),
        )
        .with_removed_cost_usd_micros(
            before
                .removed_cost_usd_micros()
                .saturating_add(counts.cost_usd_micros.unwrap_or_default()),
        )
        .with_last_compaction_tokens(counts.previous_tokens, counts.current_tokens);
        let metadata = snapshot.metadata().clone();
        let snapshot = metadata.into_iter().fold(
            SessionSnapshot::new(
                snapshot.session_id().clone(),
                snapshot.revision(),
                history.to_vec(),
                snapshot.provider().clone(),
                compaction,
            ),
            |snapshot, (key, value)| snapshot.with_metadata(key, value),
        );
        self.save_handoff_snapshot(&decorate(snapshot), counts, handoff.clone())
    }

    fn engine_snapshot(
        &self,
        history: &[Message],
        model: ModelIdentity,
    ) -> anyhow::Result<SessionSnapshot> {
        // Each save must advance the revision, or the file does not reopen,
        // keep the compaction state, or it saves as a compaction, and keep
        // what the session's newest node records, which reads only that
        // node: a session Rho's loop ran before a handoff moved it to an
        // agent already has all three.
        self.with_session_tree(|tree| {
            let (revision, compaction) =
                match tree.active_leaf_id().and_then(|leaf| tree.node(leaf)) {
                    Some(leaf) => (
                        leaf.facts().revision.checked_next().ok_or_else(|| {
                            anyhow::anyhow!("the session's revision cannot advance")
                        })?,
                        leaf.facts().compaction.clone(),
                    ),
                    None => (Revision::from_u64(1), CompactionState::default()),
                };
            let snapshot = SessionSnapshot::new(
                SessionId::from_string(self.id.clone())?,
                revision,
                history.to_vec(),
                model,
                compaction,
            );
            Ok(tree
                .newest_metadata()
                .into_iter()
                .flatten()
                .fold(snapshot, |snapshot, (key, value)| {
                    snapshot.with_metadata(key.clone(), value.clone())
                }))
        })
    }
}

/// What [`Session::save_engine_handoff`] saves.
pub(crate) struct EngineHandoff<'a> {
    /// What the next model starts from.
    pub(crate) history: &'a [Message],
    pub(crate) model: ModelIdentity,
    pub(crate) counts: &'a rho_protocol::CompactionCounts,
    pub(crate) handoff: &'a rho_protocol::ContextHandoff,
}

/// Whether an engine session's prompt row was saved as its run started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptRow {
    Saved,
    Unsaved,
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
