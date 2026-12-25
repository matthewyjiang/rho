//! Every file of a folder, and the repositories below it, found by reading
//! the disk alone.

use std::{
    collections::HashSet,
    ffi::OsString,
    path::{Path, PathBuf},
};

use super::folder::{admin_named_by, Unfit};

/// What a folder holds.
#[derive(Debug, Default)]
pub(super) struct Found {
    /// Every file outside [`Self::worktrees`] and what the scan was told to
    /// ignore, sorted.
    pub(super) files: Vec<PathBuf>,
    /// Where the topmost git worktrees below it are, sorted, each with the
    /// directory its `.git` file names. Not read inside.
    pub(super) worktrees: Vec<(PathBuf, PathBuf)>,
    /// Where a `.git` below it names a place that is gone. Their files are
    /// among [`Self::files`].
    pub(super) lost: Vec<PathBuf>,
    /// Why not all of it is said here: another repository, which nothing
    /// was read of, or a folder that couldn't be read.
    pub(super) refused: Option<Unfit>,
}

/// What `dir` holds outside `ignored`. Its own `.git` file is one of the
/// files, for the caller to read.
pub(super) async fn scan(dir: &Path, ignored: HashSet<PathBuf>) -> Found {
    let dir = dir.to_owned();
    tokio::task::spawn_blocking(move || scan_blocking(&dir, &ignored))
        .await
        .unwrap_or_else(|error| Found {
            refused: Some(Unfit::Unreadable(error.to_string())),
            ..Found::default()
        })
}

/// Every file in `dir` outside `ignored`, sorted, unless a folder there
/// holds a repository or can't be read.
pub(super) async fn walk(dir: &Path, ignored: HashSet<PathBuf>) -> Result<Vec<PathBuf>, Unfit> {
    let found = scan(dir, ignored).await;
    if let Some(unfit) = found.refused {
        return Err(unfit);
    }
    let worktree = found.worktrees.into_iter().map(|(place, _)| place).next();
    match worktree.or(found.lost.into_iter().next()) {
        Some(place) => Err(Unfit::HoldsRepository(place)),
        None => Ok(found.files),
    }
}

fn scan_blocking(dir: &Path, ignored: &HashSet<PathBuf>) -> Found {
    let mut found = Found::default();
    let mut pending = vec![PathBuf::new()];
    while let Some(inside) = pending.pop() {
        let at = dir.join(&inside);
        let read = || -> std::io::Result<Vec<(OsString, bool)>> {
            std::fs::read_dir(&at)?
                .map(|entry| {
                    let entry = entry?;
                    Ok((entry.file_name(), entry.file_type()?.is_dir()))
                })
                .collect()
        };
        let entries = match read() {
            Ok(entries) => entries,
            Err(error) => {
                let unfit = Unfit::Unreadable(format!("{}: {error}", at.display()));
                found.refused.get_or_insert(unfit);
                continue;
            }
        };
        // A path that can't be named to a client can't be agreed to either.
        let named = inside.to_str().is_some();
        let has = |name: &str, dir: bool| entries.iter().any(|(n, d)| n == name && *d == dir);
        let top = inside.as_os_str().is_empty();
        let checked_out = !top
            && entries
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case(".git"));
        let bare = has("HEAD", /*dir*/ false)
            && has("objects", /*dir*/ true)
            && has("refs", /*dir*/ true);
        if checked_out && !named {
            let unfit = format!("{}: its path is not valid Unicode", at.display());
            found.refused.get_or_insert(Unfit::Unreadable(unfit));
            continue;
        }
        let repository = match checked_out {
            false => bare,
            true => match admin_named_by(&at) {
                // A submodule's directory has no such file.
                Ok(Some(admin)) if admin.join("gitdir").is_file() => {
                    found.worktrees.push((inside, admin));
                    continue;
                }
                Ok(None) => {
                    found.lost.push(inside.clone());
                    bare
                }
                Ok(Some(_)) | Err(_) => true,
            },
        };
        if repository {
            let place = match top {
                true => PathBuf::from("."),
                false => inside,
            };
            found.refused.get_or_insert(Unfit::HoldsRepository(place));
            continue;
        }
        for (name, is_dir) in entries {
            let path = inside.join(name);
            if ignored.contains(&path) {
                continue;
            }
            match is_dir {
                true => pending.push(path),
                false => found.files.push(path),
            }
        }
    }
    found.files.sort();
    found.worktrees.sort();
    found.lost.sort();
    found
}

/// The path in `modules`, where a repository keeps its submodules'
/// repositories by name, of one of those; `None` when there is none.
pub(super) fn first_repository(modules: &Path) -> std::io::Result<Option<PathBuf>> {
    let mut pending = vec![PathBuf::new()];
    while let Some(inside) = pending.pop() {
        let at = modules.join(&inside);
        if at.join("HEAD").exists() {
            return Ok(Some(inside));
        }
        let entries = match std::fs::read_dir(&at) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        for entry in entries {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                pending.push(inside.join(entry.file_name()));
            }
        }
    }
    Ok(None)
}
