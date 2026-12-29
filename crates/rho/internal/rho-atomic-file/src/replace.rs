//! Replacing or removing a file only while it still holds what its writer
//! read, for the files people edit too: an editor takes none of rho's locks,
//! so its save can land at any moment.
//!
//! The new file takes the old one's place in one step that keeps the old
//! one, and only then is the old one compared with what the writer read. So
//! no save that finished before that step is lost. What stays open is an
//! editor that writes into the file it already has open, rather than
//! renaming a new one over it, and is still writing when the step comes: it
//! goes on writing the old file. A file system that cannot do the step
//! leaves the moment between the last read and the rename open too, and so
//! does Windows when it puts back a file that another program has open.
//!
//! Windows has no such step at all: rho names the old file twice and then
//! renames the new one over it. An editor that renames its save over the file
//! between the two, well under a millisecond, loses it. Where a file cannot be
//! named twice, `ReplaceFileW` swaps it, which loses such a save about twice
//! as often.
//!
//! A removal moves the file to a temp name first, and a crash right then
//! leaves what it held under that name.

use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

use super::{
    ensure_writable, link_destination, replace_file, unique_temp_path, StagedAccess, StagedFile,
    WriteDurability,
};

/// Who may use the file [`replace_if_unchanged`] leaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplacedAccess {
    /// Its user alone, also when others may use the file it replaces.
    Private,
    /// Whoever may use the file it replaces, as far as rho may say so. The
    /// user must be allowed to write that file. A new one is the user's alone.
    KeptOrPrivate,
    /// As [`Self::KeptOrPrivate`], but a new file is for whom the umask lets.
    KeptOrUmask,
}

/// What became of [`replace_if_unchanged`] or [`remove_if_unchanged`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use = "a file that changed was left alone"]
pub enum Replacement {
    Done,
    /// The file no longer held what was expected, and is as it was.
    Changed,
}

/// Why a file was not replaced or removed.
#[derive(Debug, thiserror::Error)]
pub enum ReplaceError {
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
pub fn replace_if_unchanged(
    path: &Path,
    expected: Option<&[u8]>,
    contents: &[u8],
    access: ReplacedAccess,
) -> Result<Replacement, ReplaceError> {
    replace(Links::Follow, path, expected, contents, access)
}

/// [`replace_if_unchanged`] for a file its writer refuses as a link: one that
/// takes its place meanwhile counts as a change and is not followed.
pub fn replace_regular_if_unchanged(
    path: &Path,
    expected: Option<&[u8]>,
    contents: &[u8],
    access: ReplacedAccess,
) -> Result<Replacement, ReplaceError> {
    replace(Links::Refuse, path, expected, contents, access)
}

/// What a link at the path to replace means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Links {
    /// The file it leads to is the one to replace.
    Follow,
    /// The file has changed.
    Refuse,
}

fn replace(
    links: Links,
    path: &Path,
    expected: Option<&[u8]>,
    contents: &[u8],
    access: ReplacedAccess,
) -> Result<Replacement, ReplaceError> {
    #[cfg(feature = "test-support")]
    meanwhile::save();
    let target = match links {
        Links::Follow => link_destination(path),
        Links::Refuse => path.to_owned(),
    };
    let replaced = replace_with(displace, &target, expected, contents, access);
    // Someone who knows only the link would look in the wrong folder.
    let replaced = replaced.map_err(|error| match error {
        ReplaceError::Io(error) if links == Links::Follow && path.is_symlink() => {
            let target = target.display();
            io::Error::new(error.kind(), format!("it links to {target}: {error}")).into()
        }
        error => error,
    });
    #[cfg(feature = "test-support")]
    let replaced = meanwhile::strand(path, replaced);
    replaced
}

/// Removes the file at `path` if it still holds `expected`. A link there is
/// removed and not its target, whatever that holds; `None` expects a link.
pub fn remove_if_unchanged(
    path: &Path,
    expected: Option<&[u8]>,
) -> Result<Replacement, ReplaceError> {
    #[cfg(feature = "test-support")]
    meanwhile::save();
    remove_with(|from, to| fs::rename(from, to), path, expected)
}

/// [`remove_if_unchanged`] through `take`, which a test wraps to have someone
/// save just before or after it. The file is compared before it is taken too,
/// so that one already seen to have changed is never gone, not even for a
/// moment.
fn remove_with(
    take: impl FnOnce(&Path, &Path) -> io::Result<()>,
    path: &Path,
    expected: Option<&[u8]>,
) -> Result<Replacement, ReplaceError> {
    let is_expected =
        |path: &Path| path.is_symlink() || expected.is_some_and(|read| holds(path, read));
    if !is_expected(path) {
        return Ok(Replacement::Changed);
    }
    // Then compared under a name nobody else saves to.
    let taken = unique_temp_path(path);
    match take(path, &taken) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Replacement::Changed),
        took => took?,
    }
    let failed = match is_expected(&taken).then(|| fs::remove_file(&taken)) {
        Some(Ok(())) => return Ok(Replacement::Done),
        Some(Err(error)) => Some(error),
        None => None,
    };
    match move_to_free_path(&taken, path) {
        Ok(()) => {}
        // Someone saved again since, and the newer file stays.
        Err(_) if path.symlink_metadata().is_ok() => discard(&taken),
        // Not every file system can refuse to replace a file.
        Err(_) => {
            if let Err(error) = fs::rename(&taken, path) {
                return Err(ReplaceError::Stranded { kept: taken, error });
            }
        }
    }
    failed.map_or(Ok(Replacement::Changed), |error| Err(error.into()))
}

#[cfg(feature = "test-support")]
#[path = "replace_meanwhile.rs"]
pub mod meanwhile;

/// [`replace`] of the entry at `path` itself, through `displace`, which a test
/// wraps to have someone save between two of its steps.
fn replace_with(
    displace: impl Fn(&Path, &Path) -> Result<PathBuf, ReplaceError>,
    path: &Path,
    expected: Option<&[u8]>,
    contents: &[u8],
    access: ReplacedAccess,
) -> Result<Replacement, ReplaceError> {
    let temp = match stage(path, contents, access, expected.is_some()) {
        Ok(temp) => temp,
        Err(error) if expected.is_some() && error.kind() == io::ErrorKind::NotFound => {
            return Ok(Replacement::Changed)
        }
        Err(error) => return Err(error.into()),
    };
    let Some(expected) = expected else {
        return create(&temp, path);
    };
    // Compared before the swap too, so that a file already seen to have
    // changed never shows rho's text, not even for a moment.
    #[cfg(windows)]
    let swap = windows::displace_if_unchanged(&displace, &temp, path, expected, access);
    #[cfg(not(windows))]
    let swap = holds(path, expected).then(|| displace(&temp, path));
    let replaced = match swap {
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
/// place, of a file there if it `replaces` one, or remove.
fn stage(
    path: &Path,
    contents: &[u8],
    access: ReplacedAccess,
    replaces: bool,
) -> io::Result<PathBuf> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let original;
    let access = match access {
        ReplacedAccess::KeptOrPrivate | ReplacedAccess::KeptOrUmask if replaces => {
            ensure_writable(path)?;
            original = File::open(path)?;
            StagedAccess::LikeWherePossible(&original)
        }
        ReplacedAccess::Private | ReplacedAccess::KeptOrPrivate => StagedAccess::Private,
        ReplacedAccess::KeptOrUmask => StagedAccess::Umask,
    };
    #[cfg(windows)]
    let list = replaces.then(|| windows::access_list(path)).transpose()?;
    #[cfg(windows)]
    let access = list.as_ref().map_or(access, StagedAccess::Listed);
    StagedFile::beside(path, contents, access, WriteDurability::Durable)?.into_path()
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
    let mut placed = Entry::File(placed.to_owned());
    loop {
        let stranded = |error: ReplaceError| ReplaceError::Stranded {
            kept: taken.clone(),
            error: io::Error::other(error.to_string()),
        };
        let entry = Entry::at(&taken).map_err(|error| stranded(error.into()))?;
        let out = match displace(&taken, path) {
            Ok(out) => out,
            // Windows does not swap in a file another program has open, but
            // renames it.
            Err(ReplaceError::Io(_)) if Entry::at(path).is_ok_and(|now| now == placed) => {
                fs::rename(&taken, path).map_err(|error| stranded(error.into()))?;
                return Ok(Replacement::Changed);
            }
            Err(error) => return Err(stranded(error)),
        };
        if Entry::at(&out).is_ok_and(|out| out == placed) {
            discard(&out);
            return Ok(Replacement::Changed);
        }
        (placed, taken) = (entry, out);
    }
}

/// Whether a file at `path` holds `contents`. A link there does not, whatever
/// it leads to.
fn holds(path: &Path, contents: &[u8]) -> bool {
    matches!(Entry::at(path), Ok(Entry::File(found)) if found == contents)
}

/// What is at a path itself.
#[derive(PartialEq, Eq)]
enum Entry {
    /// A file, by what it holds.
    File(Vec<u8>),
    /// A link, by where it leads.
    Link(PathBuf),
}

impl Entry {
    fn at(path: &Path) -> io::Result<Self> {
        match fs::read_link(path) {
            Ok(target) => Ok(Self::Link(target)),
            Err(_) => fs::read(path).map(Self::File),
        }
    }
}

/// Moves `temp` to `path`, where no file is expected.
fn create(temp: &Path, path: &Path) -> Result<Replacement, ReplaceError> {
    let Err(error) = move_to_free_path(temp, path) else {
        return Ok(Replacement::Done);
    };
    // Not every file system can refuse to replace a file.
    let created = if error.kind() == io::ErrorKind::AlreadyExists || path.symlink_metadata().is_ok()
    {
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
#[cfg(not(windows))]
pub fn move_to_free_path(from: &Path, to: &Path) -> io::Result<()> {
    let mut from = tempfile::TempPath::try_from_path(from)?;
    // `from` can be the only copy of someone's file.
    from.disable_cleanup(true);
    from.persist_noclobber(to).map_err(|refused| refused.error)
}

/// Not tempfile's rename, which is made for its own files: it changes the
/// file's attributes.
#[cfg(windows)]
pub fn move_to_free_path(from: &Path, to: &Path) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_WRITE_THROUGH};

    let (from, to) = (super::wide(from), super::wide(to));
    // SAFETY: the paths are NUL-terminated and outlive the call.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The text of the file at `path`, which rho may be replacing just now.
#[cfg(not(windows))]
pub fn read_replaceable(path: &Path) -> io::Result<String> {
    fs::read_to_string(path)
}

/// The text of the file at `path`, which rho may be replacing just now: Windows
/// can refuse to open it at that instant, as if the user were not allowed to.
#[cfg(windows)]
pub fn read_replaceable(path: &Path) -> io::Result<String> {
    windows::read_past_refusals(|| fs::read_to_string(path))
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

#[cfg(windows)]
#[path = "replace_windows.rs"]
mod windows;
#[cfg(windows)]
use windows::displace;

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn displace(_new: &Path, _path: &Path) -> Result<PathBuf, ReplaceError> {
    Err(io::Error::from(io::ErrorKind::Unsupported).into())
}

#[cfg(test)]
#[path = "replace_tests.rs"]
mod tests;
