//! What a linked machine may do here (`rho/mesh/grant/*`): the
//! [`LinkGrant`] this machine keeps on the link and enforces, each change
//! to it checked before it is applied.

use std::path::{Path, PathBuf};

use rho_protocol::{LinkGrant, LinkGrantFolders, MeshGrantUpdateParams};

use rho_other_agents::permission::PermissionMode;

/// Why a grant names no folder: as for `set` and `update`, so for a kept
/// grant this rho could not read, which allows no folder, once a change
/// leaves it so.
const NO_FOLDER: &str = "name at least one folder, or allow any folder";

/// A change to a grant whose parts this machine checked ([`checked`]), the
/// only kind it applies.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct CheckedUpdate(MeshGrantUpdateParams);

impl CheckedUpdate {
    /// The machine whose grant it changes, by name or daemon id.
    pub(crate) fn machine(&self) -> &str {
        &self.0.machine
    }

    /// `grant` with the change applied, or why the result can't be kept:
    /// a grant that names no folder.
    pub(crate) fn applied_to(&self, grant: &LinkGrant) -> Result<LinkGrant, String> {
        // [`checked`] refused folders of a kind this rho does not know.
        let changed = self.0.applied_to(grant).ok_or_else(unknown_folders)?;
        match changed.folders.as_deref() {
            Some([]) => Err(NO_FOLDER.to_owned()),
            _ => Ok(changed),
        }
    }
}

/// `update`, as this machine applies it: each mode it names one this rho
/// knows, and each folder an existing directory here, canonical; or why
/// not, for the person who made it. A part it does not name is not
/// checked, so a kept folder since removed does not block changing the
/// mode.
pub(crate) fn checked(update: MeshGrantUpdateParams) -> Result<CheckedUpdate, String> {
    if let Some(mode) = update.max_permission_mode {
        PermissionMode::try_from(mode).map_err(|_| {
            "unknown mode; use plan, supervised, allow_edits, auto or bypass".to_owned()
        })?;
    }
    let folders = match &update.folders {
        None | Some(LinkGrantFolders::Any) => return Ok(CheckedUpdate(update)),
        Some(LinkGrantFolders::Only { folders }) if folders.is_empty() => {
            return Err(NO_FOLDER.to_owned());
        }
        Some(LinkGrantFolders::Only { folders }) => folders
            .iter()
            .map(|folder| canonical_folder(folder))
            .collect::<Result<Vec<_>, _>>()?,
        // A kind a newer client names, or one this crate added that this
        // check has not learned: refused, never applied unchecked.
        Some(_) => return Err(unknown_folders()),
    };
    Ok(CheckedUpdate(
        update.with_folders(LinkGrantFolders::Only { folders }),
    ))
}

fn unknown_folders() -> String {
    "folders of a kind this rho does not know".to_owned()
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
    let canonical = rho_other_agents::paths::canonicalize(folder).map_err(|_| not_a_folder())?;
    canonical
        .is_dir()
        .then_some(canonical)
        .ok_or_else(not_a_folder)
}

#[cfg(test)]
#[path = "grants_tests.rs"]
mod tests;
