use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

mod access;
mod identity;
mod private_dir;
mod replace;

pub use identity::FileIdentity;
pub use private_dir::{prepare_private_dir, verify_private_dir, PrivateDirError};
#[cfg(feature = "test-support")]
pub use replace::meanwhile;
pub use replace::{
    move_to_free_path, read_replaceable, remove_if_unchanged, replace_if_unchanged,
    replace_regular_if_unchanged, ReplaceError, ReplacedAccess, Replacement,
};

/// Creates missing parents and the directory itself. Existing directories
/// are left as they are.
pub fn create_private_dir(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)
    }
    #[cfg(windows)]
    fs::create_dir_all(path)
}

/// Flushes the directory `path`, so the files created, renamed, or removed
/// in it stay that way across a crash.
#[cfg(unix)]
pub fn sync_dir(path: &Path) -> std::io::Result<()> {
    File::open(path)?.sync_all()
}

/// Nothing to flush: Windows does not open a directory as a file, and NTFS
/// journals the directory entries a create, rename, or remove changes.
#[cfg(windows)]
pub fn sync_dir(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

/// How hard an atomic write works to survive a power loss.
///
/// Every variant keeps the same reader contract: a unique temp file is written
/// and then renamed over the destination, so a reader never observes a torn
/// file. The variants differ only in whether the temp file is flushed to the
/// storage device before the rename.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteDurability {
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
/// A reader meanwhile finds the old contents or the new. On Windows it can
/// also, rarely, be refused or find no file until the rename is done, unless
/// a lock keeps it out. The file there gets its folder's access control list,
/// not the replaced file's, and the write fails, keeping the old file, while a
/// program has that open without sharing its deletion.
pub fn write_bytes_atomically(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    write_bytes_atomically_with_durability(path, contents, WriteDurability::Durable)
}

/// Atomically replace `path` with `contents`, choosing whether to `fsync`.
///
/// See [`WriteDurability`]; the rename-based atomicity readers rely on is the
/// same either way.
pub fn write_bytes_atomically_with_durability(
    path: &Path,
    contents: &[u8],
    durability: WriteDurability,
) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    StagedFile::beside(path, contents, StagedAccess::Private, durability)?.rename_over(path)
}

/// The file a write to `path` reaches: its own path, or where the link there
/// leads through every link, also when nothing is there yet.
pub fn link_destination(path: &Path) -> PathBuf {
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
pub fn ensure_writable(path: &Path) -> std::io::Result<()> {
    if fs::metadata(path)?.permissions().readonly() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "the file is read-only",
        ));
    }
    // Also what an ACL or another owner refuses.
    OpenOptions::new().write(true).open(path).map(drop)
}

/// Who may use a [`StagedFile`], and so the file it becomes.
pub enum StagedAccess<'a> {
    /// Its user alone.
    Private,
    /// Apply saved permissions to the private file before syncing it.
    Custom(&'a dyn Fn(&File) -> std::io::Result<()>),
    /// Whom the umask lets, as for any file a program makes.
    Umask,
    /// Whom this file lets: its permissions, on Unix its owner and group, and
    /// on Linux its access control list. Staging fails when they cannot be
    /// kept.
    Like(&'a File),
    /// As [`Self::Like`], but staging goes on when the owner or group cannot
    /// be kept, as for a colleague's file in a shared checkout. With another
    /// group the file is no more open than before. Staging still fails when
    /// that would cost it its access control list.
    LikeWherePossible(&'a File),
    /// Whom this list lets, before the file holds anything.
    #[cfg(windows)]
    Listed(&'a access::AccessList),
}

/// A file's whole new contents in a temp file in the same folder, which a
/// rename then makes the file, so a reader never sees half of them. Dropped
/// before that, it removes the temp file.
pub struct StagedFile(tempfile::TempPath);

impl StagedFile {
    pub fn beside(
        path: &Path,
        contents: &[u8],
        access: StagedAccess<'_>,
        durability: WriteDurability,
    ) -> std::io::Result<Self> {
        let temp_path = unique_temp_path(path);
        let mut file = create_temp_file(&temp_path, &access)?;
        let staged = Self(tempfile::TempPath::try_from_path(temp_path)?);
        #[cfg(windows)]
        if let StagedAccess::Listed(list) = access {
            list.give_to(&file)?;
        }
        file.write_all(contents)?;
        // Set last: a write clears the set-user-ID bit, and so does a change
        // of owner.
        match access {
            StagedAccess::Umask => {}
            StagedAccess::Custom(apply) => apply(&file)?,
            StagedAccess::Private => set_private_file_permissions(&file)?,
            StagedAccess::Like(original) => access::copy(original, &file)?,
            StagedAccess::LikeWherePossible(original) => {
                access::copy_where_possible(original, &file)?;
            }
            #[cfg(windows)]
            StagedAccess::Listed(_) => {}
        }
        match durability {
            WriteDurability::Durable => file.sync_all()?,
            WriteDurability::Replaceable => {}
        }
        Ok(staged)
    }

    pub fn metadata(&self) -> std::io::Result<fs::Metadata> {
        fs::metadata(&self.0)
    }

    /// Leaves the temp file to the caller, to put in place or remove.
    fn into_path(self) -> std::io::Result<PathBuf> {
        self.0.keep().map_err(|error| error.error)
    }

    /// Makes it the file at `path`, in place of any there, whose access
    /// control list it keeps on Windows. Reading `path` can fail there
    /// meanwhile.
    pub fn replace(self, path: &Path) -> std::io::Result<()> {
        replace_file(&self.0, path)
    }

    /// Makes it the file at `path`, in place of any there, which every reader
    /// finds whole: [`Self::replace`] refuses readers for a moment on Windows,
    /// and for another leaves nothing at `path`.
    pub fn rename_over(self, path: &Path) -> std::io::Result<()> {
        fs::rename(&self.0, path)
    }

    /// Makes it the file at `path`, failing with `AlreadyExists` when
    /// anything is there.
    pub fn create(self, path: &Path) -> std::io::Result<()> {
        self.0.persist_noclobber(path).map_err(|error| error.error)
    }
}

pub fn write_atomically(path: &Path, contents: &str) -> anyhow::Result<()> {
    write_bytes_atomically(path, contents.as_bytes()).map_err(Into::into)
}

/// A free name beside `path`, short whatever the file's: a name as long as
/// the filesystem takes leaves no room to add to it.
fn unique_temp_path(path: &Path) -> PathBuf {
    path.with_file_name(format!(
        "{STAGED_PREFIX}{}{STAGED_SUFFIX}",
        uuid::Uuid::new_v4().simple()
    ))
}

const STAGED_PREFIX: &str = ".rho-";
const STAGED_SUFFIX: &str = ".tmp";

/// Whether `path` is named as a [`StagedFile`] is: a write under way, or
/// what one left behind when its process was killed. Only a folder's sole
/// writer can tell which.
pub fn is_staged(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| {
            name.to_str()?
                .strip_prefix(STAGED_PREFIX)?
                .strip_suffix(STAGED_SUFFIX)
        })
        .is_some_and(|id| uuid::Uuid::try_parse(id).is_ok())
}

#[cfg_attr(not(any(unix, windows)), expect(unused_variables))]
fn create_temp_file(path: &Path, access: &StagedAccess<'_>) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(match access {
            StagedAccess::Umask => 0o666,
            StagedAccess::Private
            | StagedAccess::Custom(_)
            | StagedAccess::Like(_)
            | StagedAccess::LikeWherePossible(_) => 0o600,
        });
    }
    // Only where it is needed: a network share may refuse the right.
    #[cfg(windows)]
    if let StagedAccess::Listed(_) = access {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_GENERIC_WRITE, FILE_SHARE_DELETE, WRITE_DAC,
        };
        options.access_mode(FILE_GENERIC_WRITE | WRITE_DAC);
        // Nobody opens it before it has the list, to read it later.
        options.share_mode(FILE_SHARE_DELETE);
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
    use windows_sys::Win32::Storage::FileSystem::{ReplaceFileW, REPLACEFILE_WRITE_THROUGH};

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

/// `path` as Windows calls take it, ended by a NUL.
#[cfg(windows)]
fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;

    path.as_os_str().encode_wide().chain(Some(0)).collect()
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
mod tests;

pub mod state_file;
