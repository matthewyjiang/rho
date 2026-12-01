//! Unpacks a verified Chrome for Testing archive: regular files only, each
//! inside the destination, keeping their Unix permissions.

use super::{InstallError, UnsafeEntry};
use std::fs::File;
use std::path::{Path, PathBuf};

/// Unpacks `zip_path` into `destination`. It blocks: run it off the async
/// runtime.
pub(super) fn unpack(zip_path: &Path, destination: &Path) -> Result<(), InstallError> {
    let file = File::open(zip_path).map_err(|source| InstallError::io(zip_path, source))?;
    let mut archive = zip::ZipArchive::new(file).map_err(InstallError::Unpack)?;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(InstallError::Unpack)?;
        let name = entry.name().map_err(InstallError::Unpack)?.into_owned();
        let unsafe_entry = |reason| InstallError::UnsafeEntry {
            name: name.clone(),
            reason,
        };
        let Some(relative) = entry.enclosed_name() else {
            return Err(unsafe_entry(UnsafeEntry::Escapes));
        };
        if entry.is_symlink() {
            return Err(unsafe_entry(UnsafeEntry::Symlink));
        }
        let path: PathBuf = destination.join(relative);
        if entry.is_dir() {
            std::fs::create_dir_all(&path).map_err(|source| InstallError::io(&path, source))?;
            continue;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| InstallError::io(parent, source))?;
        }
        let mut out = File::create(&path).map_err(|source| InstallError::io(&path, source))?;
        std::io::copy(&mut entry, &mut out).map_err(|source| InstallError::io(&path, source))?;
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            let permissions = std::fs::Permissions::from_mode(mode & 0o777);
            std::fs::set_permissions(&path, permissions)
                .map_err(|source| InstallError::io(&path, source))?;
        }
    }
    Ok(())
}
