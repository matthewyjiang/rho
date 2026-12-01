//! Sessions whose turns another engine than Rho's own loop runs: a
//! subagent run on an external agent runtime over ACP, which keeps its own
//! conversation. Its file records the run's prompt and final reply, for
//! listings, search and reading, and its header names the run, whose attach
//! journal holds what the run showed, for clients that replay it.
//!
//! The file records its origin as a subagent's, and the run's agent, which
//! no Rho runtime runs: a build that predates the engine exports the file
//! but refuses to open it, to continue it as a subagent's, which only its
//! parent continues, and to read it, as it cannot bind its agent.

use std::path::Path;

use rho_sdk::{
    model::{Message, ModelIdentity},
    CompactionState, Revision, SessionId, SessionSnapshot,
};
use serde::{Deserialize, Serialize};

use super::{
    agent_identity, resolve_saved, session_root, unix_timestamp_secs, Session, SessionProvenance,
    SessionStore,
};

/// What runs a session's turns, as its header records it. A header with
/// none is a session of Rho's own loop.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum SessionEngine {
    /// A subagent run on an external agent runtime over ACP, the one
    /// `runtime` names, in `permission_mode`. What it showed is the attach
    /// journal of run `run`. Nothing continues, forks or resumes it.
    Acp {
        runtime: AcpRuntime,
        run: String,
        permission_mode: rho_protocol::PermissionMode,
    },
    /// An engine a later Rho records that this one does not know.
    #[serde(other)]
    Unknown,
}

/// The external agent runtime an [`SessionEngine::Acp`] session ran on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum AcpRuntime {
    ClaudeCli,
    Antigravity,
    /// A runtime a later Rho records that this one does not know.
    #[serde(other)]
    Unknown,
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
            Some(agent),
            provenance,
            Some(engine),
        )?;
        Ok(session)
    }

    /// What runs the turns of the session saved under exactly `id` in
    /// `cwd`'s workspace, read without opening it, which another process may
    /// hold: `None` for Rho's own loop; an error when nothing is saved
    /// under `id` there.
    pub(crate) fn engine_by_id(cwd: &Path, id: &str) -> anyhow::Result<Option<SessionEngine>> {
        agent_identity::read_engine(&resolve_saved(cwd, id)?.path)
    }

    /// Saves `prompt` and, if the run gave one, its final `reply`, as the
    /// one turn of a session another engine ran on `model`.
    pub(crate) fn save_engine_turn(
        &self,
        prompt: &str,
        reply: Option<&str>,
        model: ModelIdentity,
    ) -> anyhow::Result<()> {
        let history: Vec<Message> = std::iter::once(Message::user_text(prompt))
            .chain(reply.map(Message::assistant_text))
            .collect();
        let snapshot = SessionSnapshot::new(
            SessionId::from_string(self.id.clone())?,
            Revision::INITIAL,
            history.clone(),
            model,
            CompactionState::default(),
        );
        self.save_snapshot(&snapshot, &history)
    }
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
