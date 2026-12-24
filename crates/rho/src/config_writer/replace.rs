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
//! leaves the moment between the last read and the rename open too, and so
//! does Windows when it puts back a file that another program has open.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use tempfile::TempPath;

use super::{link_destination, replace_file, StagedAccess, StagedFile, WriteDurability};

/// What became of [`replace_if_unchanged`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use = "a file that changed was not replaced"]
pub(crate) enum Replacement {
    Done,
    /// The file no longer held what was expected, and is as it was.
    Changed,
}

/// Why a file was not replaced.
#[derive(Debug, thiserror::Error)]
pub(crate) enum ReplaceError {
    /// The file is as it was.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// The file may hold the new contents or be gone, and what it held is
    /// only in the file `kept`.
    #[error("what it held is now in {}, since it could not be put back: {error}", kept.display())]
    Stranded { kept: PathBuf, error: io::Error },
}

/// Atomically replaces the file at `path`, or the one it links to, with
/// `contents` if it still holds `expected`; `None` expects no file there.
/// The new file is private to its owner.
pub(crate) fn replace_if_unchanged(
    path: &Path,
    expected: Option<&[u8]>,
    contents: &[u8],
) -> Result<Replacement, ReplaceError> {
    let replaced = replace_with(displace, path, expected, contents);
    #[cfg(test)]
    let replaced = stranding::apply(path, replaced);
    replaced
}

#[cfg(test)]
#[path = "replace_stranding.rs"]
pub(crate) mod stranding;

/// [`replace_if_unchanged`] through `displace`, which a test wraps to have
/// someone save between two of its steps.
fn replace_with(
    displace: impl Fn(&Path, &Path) -> Result<PathBuf, ReplaceError>,
    path: &Path,
    expected: Option<&[u8]>,
    contents: &[u8],
) -> Result<Replacement, ReplaceError> {
    let target = &link_destination(path);
    let temp = stage(target, contents).map_err(|error| {
        // Someone who knows only the link would look in the wrong folder.
        if fs::read_link(path).is_ok() {
            let target = target.display();
            io::Error::new(error.kind(), format!("it links to {target}: {error}"))
        } else {
            error
        }
    })?;
    let path = target;
    let Some(expected) = expected else {
        return create(&temp, path);
    };
    // Compared before the swap too, so that a file already seen to have
    // changed never shows rho's text, not even for a moment.
    let replaced = match holds(path, expected).then(|| displace(&temp, path)) {
        None => Ok(Replacement::Changed),
        Some(Ok(old)) if holds(&old, expected) => {
            discard(&old);
            return Ok(Replacement::Done);
        }
        // Edited just before the swap.
        Some(Ok(old)) => return put_back(displace, old, path, contents),
        Some(Err(ReplaceError::Io(error))) => match error.kind() {
            io::ErrorKind::NotFound => Ok(Replacement::Changed),
            io::ErrorKind::Unsupported if holds(path, expected) => replace_file(&temp, path)
                .map(|()| Replacement::Done)
                .map_err(ReplaceError::from),
            io::ErrorKind::Unsupported => Ok(Replacement::Changed),
            _ => Err(error.into()),
        },
        Some(Err(stranded)) => Err(stranded),
    };
    discard(&temp);
    replaced
}

/// Writes `contents` to a new file beside `path`, for the caller to put in
/// place or remove.
fn stage(path: &Path, contents: &[u8]) -> io::Result<PathBuf> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    StagedFile::beside(
        path,
        contents,
        StagedAccess::Private,
        WriteDurability::Durable,
    )?
    .into_path()
}

/// Puts `taken`, which someone saved, back at `path`, where rho has just
/// put `placed`. Whatever that takes out is compared too: a newer save goes
/// back in its turn, so only a file rho itself put there is removed.
fn put_back(
    displace: impl Fn(&Path, &Path) -> Result<PathBuf, ReplaceError>,
    mut taken: PathBuf,
    path: &Path,
    placed: &[u8],
) -> Result<Replacement, ReplaceError> {
    let mut placed = placed.to_owned();
    loop {
        let stranded = |error: ReplaceError| ReplaceError::Stranded {
            kept: taken.clone(),
            error: io::Error::other(error.to_string()),
        };
        let text = fs::read(&taken).map_err(|error| stranded(error.into()))?;
        let out = match displace(&taken, path) {
            Ok(out) => out,
            // Windows does not swap in a file another program has open, but
            // renames it.
            Err(ReplaceError::Io(_)) if holds(path, &placed) => {
                fs::rename(&taken, path).map_err(|error| stranded(error.into()))?;
                return Ok(Replacement::Changed);
            }
            Err(error) => return Err(stranded(error)),
        };
        if holds(&out, &placed) {
            discard(&out);
            return Ok(Replacement::Changed);
        }
        (placed, taken) = (text, out);
    }
}

fn holds(path: &Path, contents: &[u8]) -> bool {
    fs::read(path).is_ok_and(|found| found == contents)
}

/// Moves `temp` to `path`, where no file is expected.
fn create(temp: &Path, path: &Path) -> Result<Replacement, ReplaceError> {
    let Err(error) = move_to_free_path(temp, path) else {
        return Ok(Replacement::Done);
    };
    // Not every file system can refuse to replace a file.
    let created = if error.kind() == io::ErrorKind::AlreadyExists || path.exists() {
        Ok(Replacement::Changed)
    } else {
        replace_file(temp, path)
            .map(|()| Replacement::Done)
            .map_err(ReplaceError::from)
    };
    discard(temp);
    created
}

/// Moves `from` to `to` unless a file is there; `from` stays when it fails.
fn move_to_free_path(from: &Path, to: &Path) -> io::Result<()> {
    let mut from = TempPath::try_from_path(from)?;
    // `from` can be the only copy of someone's file.
    from.disable_cleanup(true);
    from.persist_noclobber(to).map_err(|refused| refused.error)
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
fn displace(new: &Path, path: &Path) -> Result<PathBuf, ReplaceError> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    let [from, to] =
        [new, path].map(|path| CString::new(path.as_os_str().as_bytes()).map_err(io::Error::from));
    let (from, to) = (from?, to?);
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
            io::Error::new(io::ErrorKind::Unsupported, error).into()
        }
        _ => error.into(),
    })
}

/// `ReplaceFileW` keeps the file it replaces under a third name, where it
/// stays: moving it again could be refused while a program has it open.
#[cfg(windows)]
fn displace(new: &Path, path: &Path) -> Result<PathBuf, ReplaceError> {
    let old = super::unique_temp_path(path);
    let Err(error) = super::replace_file_w(new, path, Some(&old)) else {
        return Ok(old);
    };
    // It can fail after it moved the file at `path` away.
    if old.exists() {
        move_to_free_path(&old, path)
            .map_err(|error| ReplaceError::Stranded { kept: old, error })?;
    }
    Err(error.into())
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn displace(_new: &Path, _path: &Path) -> Result<PathBuf, ReplaceError> {
    Err(io::Error::from(io::ErrorKind::Unsupported).into())
}

#[cfg(test)]
#[path = "replace_tests.rs"]
mod tests;
