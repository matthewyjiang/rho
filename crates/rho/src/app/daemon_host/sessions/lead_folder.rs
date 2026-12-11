//! A lead's own folder, which rho-ui makes in the rho home's `leads` before
//! the lead's first prompt (`rho/fs/make_folder`) and names from it. When
//! the daemon discards the lead unsaved, as when the connection dropped
//! before that prompt reached it, nothing would remember the folder, so it
//! goes while it is still empty.

use std::{io, path::Path};

use rho_sdk::SessionId;

/// The folder in the rho home that holds a folder for each lead.
const LEADS: &str = "leads";

/// Removes `workspace`, where the discarded unsaved session `id` worked
/// and no other job does, when it is a folder directly in `rho_home`'s
/// leads root and is empty.
/// Never the root itself, anything elsewhere, a folder that holds anything,
/// or a symlink's target. Best effort: a failure is logged, not returned.
pub(super) async fn remove_if_empty(id: &SessionId, rho_home: &Path, workspace: &Path) {
    let (rho_home, folder) = (rho_home.to_path_buf(), workspace.to_path_buf());
    let removed = tokio::task::spawn_blocking(move || remove_blocking(&rho_home, &folder)).await;
    let path = workspace.display();
    match removed {
        Ok(Ok(true)) => tracing::info!(
            session = %id,
            %path,
            "removed the empty folder of a discarded unsaved lead"
        ),
        Ok(Ok(false)) => {}
        Ok(Err(error)) => tracing::warn!(
            session = %id,
            %path,
            %error,
            "could not remove the empty folder of a discarded unsaved lead"
        ),
        Err(error) => tracing::warn!(session = %id, %path, %error, "lead folder removal panicked"),
    }
}

/// Whether [`remove_if_empty`] removed `workspace`: `false` when it is no
/// lead's folder or holds something.
fn remove_blocking(rho_home: &Path, workspace: &Path) -> io::Result<bool> {
    // The workspace is canonical (`Workspace::parse`), so the root must be
    // too for the two to compare.
    let Ok(leads) = crate::paths::canonicalize(&rho_home.join(LEADS)) else {
        return Ok(false);
    };
    if workspace.parent() != Some(leads.as_path()) {
        return Ok(false);
    }
    // Leave a symlink put in its place since alone: `remove_dir` would
    // delete the link itself on Windows, and fail as not a directory on
    // Unix.
    if !std::fs::symlink_metadata(workspace).is_ok_and(|metadata| metadata.is_dir()) {
        return Ok(false);
    }
    // Only an empty directory goes, checked by the removal itself.
    match std::fs::remove_dir(workspace) {
        Ok(()) => Ok(true),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::DirectoryNotEmpty | io::ErrorKind::NotFound
            ) =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}
