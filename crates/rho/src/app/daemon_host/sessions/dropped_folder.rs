//! The folder a client had the daemon make for a session, once the session
//! is dropped without ever being saved, by the idle sweep or by the daemon's
//! stop: nothing points at it any more, and its client is gone, so the
//! daemon removes it (#2512). `MadeFolders` decides which folders those are.

use std::{
    cell::LazyCell,
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
};

use rho_protocol::RpcError;

use super::{JobId, LoadedSession, Sessions, Workspace};
use crate::app::daemon_host::machine_fs::{Discarded, MadeFolders, OpeningIn};

/// A session dropped unsaved: its job, and the folder it worked in.
pub(super) struct Dropped {
    job: JobId,
    folder: PathBuf,
}

impl Dropped {
    pub(super) fn of(session: &LoadedSession) -> Self {
        Self {
            job: session.job.clone(),
            folder: session.workspace.clone(),
        }
    }
}

impl Sessions {
    /// The folders the daemon made for sessions, which `make_folder`
    /// records.
    pub(in crate::app::daemon_host) fn made_folders(&self) -> &Arc<MadeFolders> {
        &self.made_folders
    }

    /// The workspace `cwd` names, for a new session, kept from being
    /// removed with another session's until the guard drops: hold it until
    /// the new session's job names the workspace.
    pub(super) fn workspace_to_open(
        &self,
        cwd: &Path,
    ) -> Result<(Workspace, OpeningIn<'_>), RpcError> {
        let opening = self
            .made_folders
            .opening(Workspace::parse("cwd", cwd)?.path());
        // Again, now that it stays: it may have gone in between.
        Ok((Workspace::parse("cwd", cwd)?, opening))
    }

    /// Leaves `dirs`, absolute, to the session that adds them: none goes with
    /// another session.
    pub(super) fn keep_added_dirs(&self, dirs: &[PathBuf]) {
        for dir in dirs {
            if let Ok(dir) = crate::paths::canonicalize(dir) {
                self.made_folders.forget(&dir);
            }
        }
    }

    /// Removes the folders of the sessions `dropped`, those the daemon made
    /// for them that nothing else uses, and forgets the jobs of the sessions
    /// whose folder went. Nothing reopens one, and a record left naming the
    /// folder would keep a later one of the same name from being removed.
    pub(super) async fn remove_dropped_folders(&self, dropped: Vec<Dropped>) {
        let (made, jobs) = (Arc::clone(&self.made_folders), Arc::clone(&self.jobs));
        let work = tokio::task::spawn_blocking(move || {
            let gone: HashSet<&JobId> = dropped.iter().map(|session| &session.job).collect();
            let folders: HashSet<&PathBuf> =
                dropped.iter().map(|session| &session.folder).collect();
            // Read once, and only if a folder gets that far: it lists every
            // process.
            let cwds = LazyCell::new(crate::process_cwds::scan_blocking);
            for folder in folders {
                let in_use = || {
                    jobs.list()
                        .iter()
                        .any(|job| job.workspace == *folder && !gone.contains(&job.id))
                        || a_process_works_in(folder, cwds.as_deref())
                };
                let shown = folder.display();
                match made.discard(folder, in_use) {
                    Discarded::Removed => {
                        for session in dropped.iter().filter(|session| session.folder == *folder) {
                            jobs.remove(&session.job);
                        }
                        tracing::info!(folder = %shown, "removed the empty folder made for an unsaved session");
                    }
                    Discarded::Kept => {}
                    Discarded::Failed(error) => {
                        tracing::info!(folder = %shown, %error, "kept the folder made for an unsaved session");
                    }
                }
            }
        });
        if let Err(error) = work.await {
            tracing::warn!(%error, "could not remove the folders of unsaved sessions");
        }
    }
}

/// Whether a process works in `folder`, as a terminal a client opened there
/// does, given the `cwds` of those rho may inspect. Where it can inspect none,
/// one may.
fn a_process_works_in(folder: &Path, cwds: Option<&[PathBuf]>) -> bool {
    match cwds {
        Some(cwds) => cwds.iter().any(|cwd| cwd.starts_with(folder)),
        // Windows itself refuses to remove a folder a process works in.
        None => !cfg!(windows),
    }
}
