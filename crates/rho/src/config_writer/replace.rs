//! Replacing a file only while it still holds what its writer read, for the
//! files people edit too: an editor takes none of rho's locks, so its save
//! can land at any moment.
//!
//! The new file takes the old one's place in one step that keeps the old
//! one, and only then is the old one compared with what the writer read. So
//! no save that finished before that step is lost. What stays open is an
//! editor that writes into the file it already has open, rather than
//! renaming a new one over it, and is still writing when the step comes: it
//! goes on writing the old file. A file system that cannot do the step
//! leaves the moment between the last read and the rename open too.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use tempfile::TempPath;

use super::{link_destination, replace_file, write_temp_file, WriteDurability};

/// What became of [`replace_unchanged`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use = "a file that changed was not replaced"]
pub(crate) enum Replacement {
    Done,
    /// The file no longer held what was expected, and is as it was.
    Changed,
}

/// Atomically replaces the file at `path`, or the one it links to, with
/// `contents` if it still holds `expected`; `None` expects no file there.
pub(crate) fn replace_unchanged(
    path: &Path,
    expected: Option<&[u8]>,
    contents: &[u8],
) -> io::Result<Replacement> {
    let path = &link_destination(path);
    let temp = write_temp_file(
        path,
        contents,
        /*permissions*/ None,
        WriteDurability::Durable,
    )?;
    let Some(expected) = expected else {
        return match TempPath::try_from_path(temp)?.persist_noclobber(path) {
            Ok(()) => Ok(Replacement::Done),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                Ok(Replacement::Changed)
            }
            Err(error) => Err(error.error),
        };
    };
    let holds = |path: &Path| fs::read(path).is_ok_and(|found| found == expected);
    let replaced = match displace(&temp, path) {
        Ok(old) if holds(&old) => {
            discard(&old);
            return Ok(Replacement::Done);
        }
        // Someone saved it since: what they saved goes back.
        Ok(old) => match displace(&old, path) {
            Ok(new) => {
                discard(&new);
                return Ok(Replacement::Changed);
            }
            // The only copy of what they saved, so it stays.
            Err(error) => {
                return Err(io::Error::new(
                    error.kind(),
                    format!(
                        "it changed while rho saved it, and could not be put back: {error}; what it held is in {}",
                        old.display()
                    ),
                ))
            }
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Replacement::Changed),
        Err(error) if error.kind() == io::ErrorKind::Unsupported => {
            if holds(path) {
                replace_file(&temp, path).map(|()| Replacement::Done)
            } else {
                Ok(Replacement::Changed)
            }
        }
        Err(error) => Err(error),
    };
    discard(&temp);
    replaced
}

/// Removes a file of rho's own, if it is still there.
fn discard(path: &Path) {
    if let Err(error) = fs::remove_file(path) {
        if error.kind() != io::ErrorKind::NotFound {
            tracing::warn!(path = %path.display(), "could not remove a replaced file: {error}");
        }
    }
}

/// Puts the file at `new` at `path` in one step, keeping the one that was
/// there, and returns where that is now. [`io::ErrorKind::Unsupported`]
/// where the file system cannot.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn displace(new: &Path, path: &Path) -> io::Result<PathBuf> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    let from = CString::new(new.as_os_str().as_bytes())?;
    let to = CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: both are NUL-terminated paths that outlive the call.
    #[cfg(target_os = "linux")]
    let result = unsafe {
        // The system call itself: not every libc rho builds on wraps it.
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    // SAFETY: as above.
    #[cfg(target_os = "macos")]
    let result = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_SWAP) };
    if result == 0 {
        return Ok(new.to_owned());
    }
    let error = io::Error::last_os_error();
    Err(match error.raw_os_error() {
        Some(libc::EINVAL | libc::ENOSYS | libc::ENOTSUP) => {
            io::Error::new(io::ErrorKind::Unsupported, error)
        }
        _ => error,
    })
}

/// `ReplaceFileW` keeps the file it replaces under a third name, where it
/// stays: moving it again could be refused while a program has it open.
#[cfg(windows)]
fn displace(new: &Path, path: &Path) -> io::Result<PathBuf> {
    use windows_sys::Win32::Storage::FileSystem::{ReplaceFileW, REPLACEFILE_WRITE_THROUGH};

    let old = super::unique_temp_path(path);
    let [from, to, kept] = [new, path, &old].map(super::wide);
    // SAFETY: the three paths are NUL-terminated and outlive the call.
    let result = unsafe {
        ReplaceFileW(
            to.as_ptr(),
            from.as_ptr(),
            kept.as_ptr(),
            REPLACEFILE_WRITE_THROUGH,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if result != 0 {
        return Ok(old);
    }
    let error = io::Error::last_os_error();
    // It can fail after it moved the file at `path` away.
    if old.exists() && !path.exists() {
        fs::rename(&old, path)?;
    }
    Err(error)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn displace(_new: &Path, _path: &Path) -> io::Result<PathBuf> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
#[path = "replace_tests.rs"]
mod tests;
