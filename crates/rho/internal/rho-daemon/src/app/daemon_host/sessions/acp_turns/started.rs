//! External runtimes keep the child choice in their session folder. A
//! handoff can leave a copy in the original snapshot until the first edit.

use rho_sessions::app::session_runtime::{ChildChoice, StartedSessionDefaults, StartedSessions};
use std::path::Path;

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
    choice.saved().save_folder(dir)
}

#[cfg(test)]
#[path = "started_tests.rs"]
mod tests;
