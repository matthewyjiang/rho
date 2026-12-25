//! A checkout's `.git` files (`.git`, `HEAD`, `commondir`), read without
//! running git, as the session index groups sessions by repository
//! (`session::Workspace`), the TUI's status line names a branch, and
//! `rho/fs/look` names projects and checkouts. Each is read bounded and
//! only when it is a regular file, so a FIFO or a device another user puts
//! in a shared folder never blocks or floods the reader.

use std::{
    ffi::OsStr,
    fs::{File, Metadata, OpenOptions},
    io::{self, ErrorKind, Read as _},
    path::{Path, PathBuf},
};

/// The most of a git pointer file read: a path, which Linux caps at 4096
/// bytes (`PATH_MAX`), after a short tag. rho-ui reads them the same.
const SMALL_FILE: u64 = 4096 + 64;

/// The git dir of `dir` when it is a work tree's top: its `.git` folder,
/// or the one its `.git` file names (`gitdir: <path>`, relative to `dir`),
/// as in a linked worktree or a submodule. That one need not be there.
pub(crate) fn git_dir_at(dir: &Path) -> Option<PathBuf> {
    let dot_git = dir.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git);
    }
    let pointer = read_small(&dot_git)?;
    // As git reads it: `gitdir: ` exactly, then a path.
    let target = pointer.lines().next()?.strip_prefix("gitdir: ")?.trim();
    if target.is_empty() {
        return None;
    }
    // An absolute target replaces `dir`.
    Some(dir.join(target))
}

/// The start of the regular file at `path`, up to [`SMALL_FILE`], as git's
/// pointer files are read. Nothing for anything else, such as a FIFO,
/// which would block, or `/dev/zero`, which never ends.
pub(crate) fn read_small(path: &Path) -> Option<String> {
    let (file, _) = open_regular(path).ok()??;
    let mut text = String::new();
    file.take(SMALL_FILE).read_to_string(&mut text).ok()?;
    Some(text)
}

/// Opens `path` to read, with its metadata, when it is a regular file
/// through any symlink; `None` when nothing is there or something else is.
/// What `path` names is checked before opening it, so a device or a FIFO
/// is never opened, and again from what was opened, so nothing swapped in
/// between is read. On Unix the open neither waits, as a FIFO swapped in
/// would for a writer, nor takes a terminal as the daemon's own; the file
/// is then read blocking, as a regular file is.
pub(crate) fn open_regular(path: &Path) -> io::Result<Option<(File, Metadata)>> {
    match std::fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Ok(None),
        Err(error) if is_missing(&error) => return Ok(None),
        Err(error) => return Err(error),
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        // Gone since it was checked.
        Err(error) if is_missing(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Ok(None);
    }
    #[cfg(unix)]
    blocking_reads(&file)?;
    Ok(Some((file, metadata)))
}

/// Whether `folder` or one above it has a `.git`, or is a bare repository or
/// a git dir itself, or may be: one that can't be looked at counts, so a
/// repository is never taken for a folder in none.
pub(crate) fn may_be_in_repository(folder: &Path) -> bool {
    folder
        .ancestors()
        .any(|dir| may_have(dir, ".git") || may_be_git_dir(dir))
}

/// Whether git, which failed in `folder`, may have a repository to find
/// there: `false` only where it finds none, as [`may_be_in_repository`] and
/// also when `folder` is gone, git's search ends below the repository, at a
/// mount or a folder `GIT_CEILING_DIRECTORIES` names, or the `.git` it finds
/// names a git dir that is gone. One on a drive that is not mounted now reads
/// as gone, as git reads it.
pub(crate) fn git_may_find_repository(folder: &Path) -> bool {
    // Git inherits both. It searches on past a mount unless this says no.
    let past_mounts = std::env::var_os("GIT_DISCOVERY_ACROSS_FILESYSTEM").is_some();
    let ceilings = std::env::var_os("GIT_CEILING_DIRECTORIES").unwrap_or_default();
    may_find(folder, past_mounts, &ceilings_of(&ceilings))
}

/// The folders `GIT_CEILING_DIRECTORIES` with `value` names, as git reads
/// it: relative ones are none, and symlinks are resolved in those before an
/// empty one.
fn ceilings_of(value: &OsStr) -> Vec<PathBuf> {
    let mut as_written = false;
    std::env::split_paths(value)
        .filter_map(|ceiling| {
            as_written |= ceiling.as_os_str().is_empty();
            match (ceiling.is_absolute(), as_written) {
                (false, _) => None,
                (true, true) => Some(ceiling),
                (true, false) => ceiling.canonicalize().ok(),
            }
        })
        .collect()
}

/// [`git_may_find_repository`], for git that searches `past_mounts` or not,
/// and goes up into none of `ceilings`.
fn may_find(folder: &Path, past_mounts: bool, ceilings: &[PathBuf]) -> bool {
    let started = folder
        .canonicalize()
        .and_then(|real| Ok((std::fs::metadata(&real)?, real)));
    let (start, real) = match started {
        Ok((start, real)) if start.is_dir() => (start, real),
        Ok(_) => return false,
        Err(error) => return !is_missing(&error),
    };
    for dir in real.ancestors() {
        // The folder it starts in it always looks at.
        if dir != real && ceilings.iter().any(|ceiling| ceiling == dir) {
            return false;
        }
        match std::fs::metadata(dir) {
            Ok(here) if past_mounts || same_device(&here, &start) => {}
            Ok(_) => return false,
            Err(_) => return true,
        }
        if may_have(dir, ".git") {
            return git_dir_at(dir).is_none_or(|git_dir| may_have(&git_dir, ""));
        }
        if may_be_git_dir(dir) {
            return true;
        }
    }
    false
}

/// Whether two folders are on one filesystem, past which git doesn't search
/// for a repository.
#[cfg(unix)]
pub(crate) fn same_device(one: &Metadata, other: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    one.dev() == other.dev()
}

/// Git searches on across drives there.
#[cfg(not(unix))]
pub(crate) fn same_device(_: &Metadata, _: &Metadata) -> bool {
    true
}

/// Whether `dir` may be a bare repository or a git dir itself: git takes
/// one for it that has a `HEAD`, `objects` and `refs`, so a file that is
/// only named `HEAD` is none.
fn may_be_git_dir(dir: &Path) -> bool {
    ["HEAD", "objects", "refs"]
        .into_iter()
        .all(|name| may_have(dir, name))
}

/// Whether `dir` has an entry `name`, or may: one that can't be looked at
/// counts.
pub(crate) fn may_have(dir: &Path, name: &str) -> bool {
    match std::fs::symlink_metadata(dir.join(name)) {
        Ok(_) => true,
        Err(error) => !is_missing(&error),
    }
}

/// Whether `error` says nothing is at the path, as when a part of it is a
/// file.
pub(crate) fn is_missing(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
}

/// Clears the `O_NONBLOCK` `open_regular` opened `file` with, which is
/// regular, so no read of it answers "try again": a filesystem may honor
/// the flag for a regular file, as Linux did for a mandatory lock.
#[cfg(unix)]
fn blocking_reads(file: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd as _;
    let fd = file.as_raw_fd();
    // SAFETY: fcntl reads the flags of `fd`, which `file` keeps open for
    // the call; it takes no pointers.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: as above, setting the flags read less `O_NONBLOCK`.
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags & !libc::O_NONBLOCK) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

// A symlink and `:` between folders.
#[cfg(all(test, unix))]
#[path = "pointers_tests.rs"]
mod tests;
