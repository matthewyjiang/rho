//! What an HTTP server of its own leaves for the daemon while it runs:
//! `<rho home>/daemon/old-servers/<id>.json`, all the daemon needs to serve
//! that address in its place, as the server resolved it.
//!
//! A note may hold secrets, in the environment its service gave the server.
//! So only this user can read it from the moment there is a file, nothing it
//! holds is logged, and it goes when its server ends. That of one that was
//! killed goes at the daemon's next look, within a minute.

use std::path::{Path, PathBuf};

use rho_providers::credentials::CredentialStoreBackend;
use serde::{Deserialize, Serialize};

use crate::app::{
    daemon_listen::record::ListenAddress,
    mcp_server::Settings,
    running_records::{self, Registration},
};

/// The notes' directory, in the daemon's state directory.
const DIR: &str = "old-servers";

/// Its `Debug` names no variable of the environment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::app) struct Note {
    pub(super) pid: u32,
    /// The installed rho the server runs.
    pub(super) program: PathBuf,
    /// The entry for its address in the daemon's listen record. The
    /// environment is still whole, as a variable that trusts projects' code
    /// is a reason to leave the server alone.
    pub(super) listen: ListenAddress,
    /// [`CredentialStoreBackend::as_str`] of the store it reads its tokens from.
    credential_store: String,
    /// What an MCP server is set to.
    #[serde(default)]
    pub(super) mcp: Settings,
}

impl Note {
    /// The note of this process, which runs the rho at `program`.
    pub(in crate::app) fn of_this_process(
        program: PathBuf,
        listen: ListenAddress,
        credential_store: CredentialStoreBackend,
        mcp: Settings,
    ) -> Self {
        Self {
            pid: std::process::id(),
            program,
            listen,
            credential_store: credential_store.as_str().to_owned(),
            mcp,
        }
    }

    /// `None` for a store this rho does not know.
    pub(super) fn credential_store(&self) -> Option<CredentialStoreBackend> {
        CredentialStoreBackend::parse(&self.credential_store).ok()
    }

    /// Leaves it for the daemon whose state is in `state_dir`, until the
    /// registration drops. A server serves on without one. Blocking.
    pub(in crate::app) fn leave(&self, state_dir: &Path) -> Option<Registration> {
        // As a pid can come again.
        let id = format!("{}-{}", self.pid, uuid::Uuid::new_v4().simple());
        Registration::register(&dir(state_dir), &id, self)
            .inspect_err(|error| {
                tracing::warn!(error = %format!("{error:#}"), "could not leave a note for the rho daemon");
            })
            .ok()
    }
}

pub(super) fn dir(state_dir: &Path) -> PathBuf {
    state_dir.join(DIR)
}

/// Removes the notes of the servers that are gone. Blocking.
pub(super) fn sweep(state_dir: &Path) {
    running_records::sweep(&dir(state_dir));
}

/// The notes of the servers that run now. One that does not read, as a newer
/// rho's may not, is left out. Blocking.
pub(super) fn read_all(state_dir: &Path) -> anyhow::Result<Vec<Note>> {
    let notes = running_records::running(&dir(state_dir))?.into_iter();
    Ok(notes
        .filter_map(|running| {
            if running.record.is_err() {
                // Without why, which can quote it.
                tracing::warn!(path = %running.path.display(), "could not read a server's note");
            }
            running.record.ok()
        })
        .collect())
}
