//! The readable child choice for an external runtime lives in its artifact
//! folder. Keep the inheritance mark separate: old readers reject new fields.

use crate::{
    app::session_runtime::{ChildChoice, StartedSessionDefaults, StartedSessions},
    session::{Session as StoredSession, SessionEngine},
    subagent,
};
use std::path::{Path, PathBuf};

const STARTED_SESSIONS_FILE: &str = "started_sessions.json";
const FOLLOWING: &str = "follows_starter.json";

pub(in crate::app::daemon_host::sessions) fn artifacts(
    engine: Option<SessionEngine>,
) -> anyhow::Result<Option<PathBuf>> {
    match engine {
        Some(
            SessionEngine::AcpSession { artifacts, .. }
            | SessionEngine::AgentSession { artifacts, .. },
        ) => Ok(Some(artifacts.directory(&crate::paths::rho_dir()?))),
        None | Some(SessionEngine::Acp { .. }) => Ok(None),
        Some(SessionEngine::Unknown) => anyhow::bail!("unknown session engine"),
    }
}

pub(in crate::app::daemon_host::sessions) fn saved_by_id(
    cwd: &Path,
    id: &str,
) -> anyhow::Result<ChildChoice> {
    if let Some(dir) = artifacts(StoredSession::engine_by_id(cwd, id)?)? {
        if let Some(choice) = read_kept(&dir) {
            return Ok(choice);
        }
    }
    ChildChoice::saved_by_id(cwd, id)
}

pub(in crate::app::daemon_host::sessions) fn read_kept(dir: &Path) -> Option<ChildChoice> {
    let record = match std::fs::read_to_string(dir.join(STARTED_SESSIONS_FILE)) {
        Ok(record) => record,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(_) => return Some(ChildChoice::Own(StartedSessions::Unreadable(None))),
    };
    let mark = match std::fs::read_to_string(dir.join(FOLLOWING)) {
        Ok(mark) => Some(mark),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return Some(ChildChoice::Own(StartedSessions::Unreadable(None))),
    };
    Some(ChildChoice::read(Some(record), mark.as_deref()))
}

impl super::AcpTurns {
    pub(in crate::app::daemon_host::sessions) fn follow_started_sessions(
        &mut self,
        chosen: StartedSessionDefaults,
    ) -> anyhow::Result<()> {
        save(&self.artifacts, &ChildChoice::Following(chosen))
    }

    pub(in crate::app::daemon_host::sessions) fn choice_folder(&self) -> &Path {
        &self.artifacts
    }

    pub(in crate::app::daemon_host::sessions) fn keep_started_sessions(
        &mut self,
        chosen: StartedSessionDefaults,
    ) -> anyhow::Result<()> {
        save(
            &self.artifacts,
            &ChildChoice::Own(StartedSessions::Chosen(chosen)),
        )
    }
}

pub(in crate::app::daemon_host::sessions) fn save(
    dir: &Path,
    choice: &ChildChoice,
) -> anyhow::Result<()> {
    let record = choice
        .record()
        .ok_or_else(|| anyhow::anyhow!("missing child settings"))?;
    subagent::ensure_private_directory(dir)?;
    let write = |name: &str, value: &str| {
        let path = dir.join(name);
        crate::config_writer::write_bytes_atomically(&path, value.as_bytes())
            .map_err(|error| anyhow::anyhow!("could not save {}: {error}", path.display()))
    };
    // A stale mark must never make an explicit override inherit.
    if matches!(choice, ChildChoice::Following(_)) {
        write(STARTED_SESSIONS_FILE, &record)?;
        write(FOLLOWING, &record)
    } else {
        write(FOLLOWING, "")?;
        write(STARTED_SESSIONS_FILE, &record)
    }
}

#[cfg(test)]
#[path = "started_tests.rs"]
mod tests;
