use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

mod access;
pub(crate) mod edit_lock;
mod replace;

#[cfg(test)]
pub(crate) use replace::stranding;
pub(crate) use replace::{replace_if_unchanged, ReplaceError, Replacement};

/// How hard an atomic write works to survive a power loss.
///
/// Every variant keeps the same reader contract: a unique temp file is written
/// and then renamed over the destination, so a reader never observes a torn
/// file. The variants differ only in whether the temp file is flushed to the
/// storage device before the rename.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WriteDurability {
    /// `fsync` the temp file before renaming. Use for state a later run must
    /// trust: configuration, credentials, and terminal run results.
    Durable,
    /// Skip the flush. Use only for files that are rewritten continuously and
    /// whose loss after a crash costs nothing, such as in-progress status
    /// snapshots that the next update replaces anyway.
    Replaceable,
}

/// Atomically replace `path` with `contents` via a unique temp file, flushing
/// the temp file to disk first.
///
/// On Windows, an existing destination is replaced with `ReplaceFileW` so
/// repeated updates do not fail the way a plain rename-over-existing can.
pub(crate) fn write_bytes_atomically(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    write_bytes_atomically_with_durability(path, contents, WriteDurability::Durable)
}

/// Atomically replace `path` with `contents`, choosing whether to `fsync`.
///
/// See [`WriteDurability`]; the rename-based atomicity readers rely on is the
/// same either way.
pub(crate) fn write_bytes_atomically_with_durability(
    path: &Path,
    contents: &[u8],
    durability: WriteDurability,
) -> std::io::Result<()> {
    write_bytes_atomically_with_access(path, contents, StagedAccess::Private, durability)
}

/// Atomically replaces a regular file while retaining its current permissions.
///
/// Unlike [`write_bytes_atomically`], this rejects symlink destinations so a
/// caller cannot follow a link while preserving source-file metadata.
pub(crate) fn replace_regular_file_atomically(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "destination is not a regular file",
        ));
    }
    write_bytes_atomically_with_access(
        path,
        contents,
        StagedAccess::Permissions(metadata.permissions()),
        WriteDurability::Durable,
    )
}

/// The file a write to `path` reaches: its own path, or where the link there
/// leads through every link, also when nothing is there yet.
pub(crate) fn link_destination(path: &Path) -> PathBuf {
    /// As many links as Linux follows; a longer chain is a loop.
    const MAX_LINKS: usize = 40;
    if let Ok(target) = path.canonicalize() {
        return target;
    }
    let mut target = path.to_path_buf();
    for _ in 0..MAX_LINKS {
        let Ok(next) = fs::read_link(&target) else {
            break;
        };
        target = target.with_file_name("").join(next);
    }
    target
}

/// Fails when the permissions of the file at `path` refuse a write, which
/// replacing it through its writable folder would get around.
pub(crate) fn ensure_writable(path: &Path) -> std::io::Result<()> {
    if fs::metadata(path)?.permissions().readonly() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "the file is read-only",
        ));
    }
    // Also what an ACL or another owner refuses.
    OpenOptions::new().write(true).open(path).map(drop)
}

fn write_bytes_atomically_with_access(
    path: &Path,
    contents: &[u8],
    access: StagedAccess<'_>,
    durability: WriteDurability,
) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    StagedFile::beside(path, contents, access, durability)?.replace(path)
}

/// Who may use a [`StagedFile`], and so the file it becomes.
pub(crate) enum StagedAccess<'a> {
    /// Its user alone.
    Private,
    /// Whom the umask lets, as for any file a program makes.
    Umask,
    /// Whom these permissions let.
    Permissions(fs::Permissions),
    /// Whom this file lets: its permissions, on Unix its owner and group, and
    /// on Linux its access control list. Staging fails when they cannot be
    /// kept.
    Like(&'a File),
}

/// A file's whole new contents in a temp file in the same folder, which a
/// rename then makes the file, so a reader never sees half of them. Dropped
/// before that, it removes the temp file.
pub(crate) struct StagedFile(tempfile::TempPath);

impl StagedFile {
    pub(crate) fn beside(
        path: &Path,
        contents: &[u8],
        access: StagedAccess<'_>,
        durability: WriteDurability,
    ) -> std::io::Result<Self> {
        let temp_path = unique_temp_path(path);
        let mut file = create_temp_file(&temp_path, &access)?;
        let staged = Self(tempfile::TempPath::try_from_path(temp_path)?);
        file.write_all(contents)?;
        // Set last: a write clears the set-user-ID bit, and so does a change
        // of owner.
        match access {
            StagedAccess::Umask => {}
            StagedAccess::Private => set_private_file_permissions(&file)?,
            StagedAccess::Permissions(permissions) => file.set_permissions(permissions)?,
            StagedAccess::Like(original) => access::copy(original, &file)?,
        }
        match durability {
            WriteDurability::Durable => file.sync_all()?,
            WriteDurability::Replaceable => {}
        }
        Ok(staged)
    }

    pub(crate) fn metadata(&self) -> std::io::Result<fs::Metadata> {
        fs::metadata(&self.0)
    }

    /// Leaves the temp file to the caller, to put in place or remove.
    fn into_path(self) -> std::io::Result<PathBuf> {
        self.0.keep().map_err(|error| error.error)
    }

    /// Makes it the file at `path`, in place of any there.
    pub(crate) fn replace(self, path: &Path) -> std::io::Result<()> {
        replace_file(&self.0, path)
    }

    /// Makes it the file at `path`, failing with `AlreadyExists` when
    /// anything is there.
    pub(crate) fn create(self, path: &Path) -> std::io::Result<()> {
        self.0.persist_noclobber(path).map_err(|error| error.error)
    }
}

pub(super) fn write_atomically(path: &Path, contents: &str) -> anyhow::Result<()> {
    write_bytes_atomically(path, contents.as_bytes()).map_err(Into::into)
}

/// A free name beside `path`, short whatever the file's: a name as long as
/// the filesystem takes leaves no room to add to it.
fn unique_temp_path(path: &Path) -> PathBuf {
    path.with_file_name(format!(".rho-{}.tmp", uuid::Uuid::new_v4().simple()))
}

#[cfg_attr(not(unix), expect(unused_variables))]
fn create_temp_file(path: &Path, access: &StagedAccess<'_>) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(match access {
            StagedAccess::Umask => 0o666,
            StagedAccess::Private | StagedAccess::Permissions(_) | StagedAccess::Like(_) => 0o600,
        });
    }
    options.open(path)
}

#[cfg(not(windows))]
fn replace_file(temp_path: &Path, path: &Path) -> std::io::Result<()> {
    fs::rename(temp_path, path)
}

#[cfg(windows)]
fn replace_file(temp_path: &Path, path: &Path) -> std::io::Result<()> {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_UNABLE_TO_MOVE_REPLACEMENT};

    // Call ReplaceFileW directly. Checking path.exists() first is a TOCTOU race
    // against another writer creating or deleting the destination.
    let Err(error) = replace_file_w(temp_path, path, /*backup*/ None) else {
        return Ok(());
    };
    match error.raw_os_error().map(i32::cast_unsigned) {
        // Nothing is at `path`; after the second, because the call removed
        // it and then failed, so the temp file is all that is left.
        Some(ERROR_FILE_NOT_FOUND | ERROR_UNABLE_TO_MOVE_REPLACEMENT) => {
            fs::rename(temp_path, path)
        }
        _ => Err(error),
    }
}

/// Puts the file `new` in the place of the one at `path`, which moves to
/// `backup` when given.
#[cfg(windows)]
fn replace_file_w(new: &Path, path: &Path, backup: Option<&Path>) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::Storage::FileSystem::{ReplaceFileW, REPLACEFILE_WRITE_THROUGH};

    let wide =
        |path: &Path| -> Vec<u16> { path.as_os_str().encode_wide().chain(Some(0)).collect() };
    let (replaced, replacement, backup) = (wide(path), wide(new), backup.map(wide));
    // SAFETY: the paths are NUL-terminated and outlive the call.
    let result = unsafe {
        ReplaceFileW(
            replaced.as_ptr(),
            replacement.as_ptr(),
            backup.as_ref().map_or(std::ptr::null(), Vec::as_ptr),
            REPLACEFILE_WRITE_THROUGH,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if result == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(unix)]
fn set_private_file_permissions(file: &File) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    file.set_permissions(fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn set_private_file_permissions(_file: &File) -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
#[path = "config_writer_tests.rs"]
mod tests;
