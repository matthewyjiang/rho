//! Where a worktree waits while it is deleted. Its folder is first renamed
//! aside, still in the worktree directory, so nothing reaches it by its path
//! while it is checked a last time. The name says what a daemon that finds
//! it after a crash does: put it back, or finish deleting it.

use std::{
    io,
    path::{Path, PathBuf},
};

#[cfg(unix)]
use std::fs::{remove_dir as remove_empty, remove_file as remove_entry};

const CHECKING: &str = ".rho-checking-";
const DELETED: &str = ".rho-deleted-";
/// What the id after [`DELETED`] starts with once git forgot the folder; no
/// other id has an underscore. An older daemon reads it as deleted.
const FORGOTTEN: &str = "forgotten_";

/// A folder set aside, by its name in the worktree directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Aside {
    /// Being checked: it goes back to `name`.
    Checking { name: String },
    /// Checked, and deleted from `name`: git is to forget it, and its files
    /// are to go.
    Deleted { name: String },
    /// Forgotten by git too: only files are left, perhaps not all of them.
    Forgotten,
}

impl Aside {
    /// What the folder named `file_name` was set aside as; `None` for any
    /// other folder.
    pub(crate) fn parse(file_name: &str) -> Option<Self> {
        if let Some(name) = file_name.strip_prefix(CHECKING) {
            return Some(Self::Checking {
                name: name.to_owned(),
            });
        }
        let (id, name) = file_name.strip_prefix(DELETED)?.split_once('-')?;
        if id.starts_with(FORGOTTEN) {
            return Some(Self::Forgotten);
        }
        Some(Self::Deleted {
            name: name.to_owned(),
        })
    }

    /// Whether the folder at `path` is one set aside.
    pub(crate) fn is(path: &Path) -> bool {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| Self::parse(name).is_some())
    }

    /// Where in `root` the folder `name` is checked.
    pub(crate) fn checking(root: &Path, name: &str) -> PathBuf {
        root.join(format!("{CHECKING}{name}"))
    }

    /// Where the worktree of `path` waits, if a delete set it aside and could
    /// not put it back.
    pub(crate) fn waiting_for(path: &Path) -> Option<PathBuf> {
        let checking = Self::checking(path.parent()?, path.file_name()?.to_str()?);
        checking.exists().then_some(checking)
    }

    /// Where in `root` the folder `name` waits for its files to go: a new
    /// place each time, since files of an earlier one may be left there.
    pub(crate) fn deleted(root: &Path, name: &str) -> PathBuf {
        let id = &uuid::Uuid::new_v4().simple().to_string()[..8];
        root.join(format!("{DELETED}{id}-{name}"))
    }

    /// Where the folder that waits at `deleted`, a [`Self::deleted`] place,
    /// goes once git forgot it.
    pub(crate) fn forgotten(deleted: &Path) -> Option<PathBuf> {
        let id_and_name = deleted.file_name()?.to_str()?.strip_prefix(DELETED)?;
        Some(deleted.with_file_name(format!("{DELETED}{FORGOTTEN}{id_and_name}")))
    }
}

/// Whether Windows refused to rename a folder because something has it, or
/// anything in it, open, as a process working there does.
pub(crate) fn is_held_open(error: &io::Error) -> bool {
    const ERROR_ACCESS_DENIED: i32 = 5;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    cfg!(windows)
        && matches!(
            error.raw_os_error(),
            Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION)
        )
}

/// Whether `path` is a folder itself, not a link to one.
pub(super) fn is_folder(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

/// Deletes the folder `dir` if nothing but folders is in it, and says whether
/// it did. It looks first, so one that holds anything else stays as it is.
pub(super) fn remove_empty_folders(dir: &Path) -> bool {
    let mut folders = vec![dir.to_owned()];
    let mut read = 0;
    while let Some(folder) = folders.get(read) {
        let Ok(entries) = std::fs::read_dir(folder) else {
            return false;
        };
        for entry in entries {
            match entry {
                Ok(entry) if is_folder(&entry.path()) => folders.push(entry.path()),
                Ok(_) | Err(_) => return false,
            }
        }
        read += 1;
    }
    // Each comes after the one it is in.
    folders
        .iter()
        .rev()
        .all(|folder| std::fs::remove_dir(folder).is_ok())
}

/// Deletes the folder `dir` and everything in it, never following a
/// symlink, nor `dir` itself when it is one, and making read-only folders
/// writable first, as Go's module cache is. It deletes all it can and returns
/// the first failure. Once `stop` says so it returns
/// [`io::ErrorKind::Interrupted`], leaving the rest. Blocking.
pub(crate) fn remove_tree(dir: &Path, stop: &dyn Fn() -> bool) -> io::Result<()> {
    if stop() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    if !is_folder(dir) {
        return Err(io::Error::other(format!(
            "{} is no folder, or a link to one",
            dir.display()
        )));
    }
    make_writable(dir)?;
    let mut failed = None;
    for entry in std::fs::read_dir(dir)? {
        let removed = entry.and_then(|entry| {
            let path = entry.path();
            match entry.file_type()?.is_dir() {
                true => remove_tree(&path, stop),
                false => remove_entry(&path),
            }
        });
        match removed {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::Interrupted => return Err(error),
            Err(error) => failed = failed.or(Some(error)),
        }
    }
    match failed {
        Some(error) => Err(error),
        None => remove_empty(dir),
    }
}

#[cfg(unix)]
fn make_writable(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    const OWNER_ALL: u32 = 0o700;
    let mut permissions = std::fs::symlink_metadata(dir)?.permissions();
    if permissions.mode() & OWNER_ALL == OWNER_ALL {
        return Ok(());
    }
    permissions.set_mode(permissions.mode() | OWNER_ALL);
    std::fs::set_permissions(dir, permissions)
}

/// A read-only folder on Windows still lets go of what is in it; only
/// deleting it itself needs [`remove_empty`].
#[cfg(not(unix))]
fn make_writable(_dir: &Path) -> io::Result<()> {
    Ok(())
}

/// Deletes an empty folder, also a read-only one.
#[cfg(not(unix))]
fn remove_empty(path: &Path) -> io::Result<()> {
    writable_after(path, |path| std::fs::remove_dir(path))
}

/// Deletes a file, also a read-only one, or a link, to a folder too.
#[cfg(not(unix))]
fn remove_entry(path: &Path) -> io::Result<()> {
    writable_after(path, |path| {
        std::fs::remove_file(path).or_else(|error| {
            match std::fs::symlink_metadata(path)?.file_type().is_symlink() {
                true => std::fs::remove_dir(path),
                false => Err(error),
            }
        })
    })
}

/// Does `remove` to `path`, and once more with it no longer read-only, which
/// keeps Windows from deleting it, when that fails.
#[cfg(not(unix))]
fn writable_after(path: &Path, remove: impl Fn(&Path) -> io::Result<()>) -> io::Result<()> {
    let Err(error) = remove(path) else {
        return Ok(());
    };
    let mut permissions = std::fs::symlink_metadata(path)?.permissions();
    if !permissions.readonly() {
        return Err(error);
    }
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    std::fs::set_permissions(path, permissions)?;
    remove(path)
}

#[cfg(test)]
#[path = "aside_tests.rs"]
mod tests;
