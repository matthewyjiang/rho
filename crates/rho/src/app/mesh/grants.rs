//! What a linked machine may do here (`rho/mesh/grant/*`): the
//! [`rho_protocol::LinkGrant`] this machine keeps on the link and enforces,
//! each change to it checked before it is applied.

use std::path::{Path, PathBuf};

use rho_protocol::{LinkGrantFolders, MeshGrantUpdateParams};

use crate::permission::PermissionMode;

/// `update`, as this machine applies it: each mode it names one this rho
/// knows, and each folder an existing directory here, canonical; or why
/// not, for the person who made it. A part it does not name is not
/// checked, so a kept folder since removed does not block changing the
/// mode.
pub(crate) fn checked(update: MeshGrantUpdateParams) -> Result<MeshGrantUpdateParams, String> {
    if let Some(mode) = update.max_permission_mode {
        PermissionMode::try_from(mode).map_err(|_| {
            "unknown mode; use plan, supervised, allow_edits, auto or bypass".to_owned()
        })?;
    }
    match update.folders.clone() {
        None | Some(LinkGrantFolders::Any) => Ok(update),
        Some(LinkGrantFolders::Only(folders)) => {
            if folders.is_empty() {
                return Err("name at least one folder, or allow any folder".to_owned());
            }
            let folders = folders
                .iter()
                .map(|folder| canonical_folder(folder))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(update.with_folders(LinkGrantFolders::Only(folders)))
        }
        Some(_) => Err("folders this rho does not know how to limit".to_owned()),
    }
}

/// `folder`, resolved through symlinks as the daemon records workspaces,
/// once it is an existing directory here.
fn canonical_folder(folder: &Path) -> Result<PathBuf, String> {
    let not_a_folder = || format!("{} is not a folder on this machine", folder.display());
    if !folder.is_absolute() {
        return Err(format!(
            "{} is not an absolute path on this machine",
            folder.display()
        ));
    }
    let canonical = crate::paths::canonicalize(folder).map_err(|_| not_a_folder())?;
    canonical
        .is_dir()
        .then_some(canonical)
        .ok_or_else(not_a_folder)
}

#[cfg(test)]
#[path = "grants_tests.rs"]
mod tests;
