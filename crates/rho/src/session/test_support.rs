use std::path::Path;

use uuid::Uuid;

use super::{SavedAgent, Session, SessionOrigin, SessionProvenance};

impl Session {
    pub(crate) fn create_in_root(session_root: &Path, cwd: &Path) -> anyhow::Result<Self> {
        Self::create_in_root_from(session_root, cwd, SessionOrigin::Interactive)
    }

    /// [`Self::create_in_root`], for a session that came from `origin`.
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
}
