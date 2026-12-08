//! What a linked machine may do here (`rho/mesh/grant/*`): the
//! [`LinkGrant`] this machine keeps on the link and enforces, checked
//! before it is kept.

use std::path::PathBuf;

use rho_protocol::LinkGrant;

use crate::permission::PermissionMode;

/// `grant`, as this machine keeps it: its mode one this rho knows, and
/// each folder an existing directory here, canonical; or why not, for the
/// person who set it.
pub(crate) fn checked(grant: LinkGrant) -> Result<LinkGrant, String> {
    PermissionMode::try_from(grant.max_permission_mode).map_err(|_| {
        "unknown mode; use plan, supervised, allow_edits, auto or bypass".to_owned()
    })?;
    let Some(folders) = grant.folders.clone() else {
        return Ok(grant);
    };
    if folders.is_empty() {
        return Err("name at least one folder, or allow any folder".to_owned());
    }
    let folders = folders
        .into_iter()
        .map(|folder| canonical_folder(&folder))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(grant.in_folders(folders))
}

/// `folder`, resolved through symlinks as the daemon records workspaces,
/// once it is an existing directory here.
fn canonical_folder(folder: &std::path::Path) -> Result<PathBuf, String> {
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
