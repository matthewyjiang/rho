//! The user's own skills changed: a `SKILL.md` added or replaced, and a
//! skill's folder, or the link that stands for one, deleted.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use rho_protocol::{
    ConfigRevision, ErrorCode, RpcError, SkillFolder, SkillsDeleteParams, SkillsDeleteResponse,
    SkillsFileSetParams, SkillsFileSetResponse,
};
use rho_providers::file_lock::FileLock;

use super::{
    super::text_file::{self, invalid, unreadable},
    folder,
    folder::Snapshot,
};
use rho_atomic_file::{replace_regular_if_unchanged, ReplacedAccess};
use rho_sessions::{
    edit_lock::acquire_edit_lock,
    skills::{entry_names, parse_skill, validate_name, SkillSource, UserFolder, SKILL_FILE},
};

/// Whether neither the entry `dir` of a user folder, named `name`, nor its
/// `SKILL.md` is a link, and a skill can have the name. [`set`] changes no
/// other.
pub(super) fn is_real(dir: &Path, name: &str) -> bool {
    let real = |path: &Path, is: fn(&fs::Metadata) -> bool| {
        fs::symlink_metadata(path).is_ok_and(|metadata| is(&metadata))
    };
    validate_name(name).is_ok()
        && real(dir, fs::Metadata::is_dir)
        && real(&dir.join(SKILL_FILE), fs::Metadata::is_file)
}

/// Answers `rho/skills/file/set`.
pub(super) fn set(
    home: &Path,
    params: SkillsFileSetParams,
) -> Result<SkillsFileSetResponse, RpcError> {
    let root = user_folder(params.folder)?.path(home);
    // Checks that it is one path component too.
    validate_name(&params.name).map_err(|error| invalid(error.to_string()))?;
    let dir = root.join(&params.name);
    let path = dir.join(SKILL_FILE);
    parse_skill(
        &params.text,
        SkillSource::Filesystem {
            skill_file: path.clone(),
            owner: None,
        },
        Some(&path),
    )
    .map_err(|error| invalid(error.to_string()))?;
    let _locked = lock(home)?;
    let revision = match params.revision {
        None => {
            add(home, &dir, &params.name, &params.text)?;
            Snapshot::of_text(&params.text).revision()
        }
        Some(read) => edit(&root, &params.name, &params.text, &read)?,
    };
    Ok(SkillsFileSetResponse::new(
        text_file::shown(&path),
        revision,
    ))
}

/// Adds skill `name` in the folder `dir`, which is not there yet.
fn add(home: &Path, dir: &Path, name: &str, text: &str) -> Result<(), RpcError> {
    if cfg!(windows) && !rho_other_agents::paths::is_plain_windows_name(name.as_ref()) {
        return Err(invalid(format!(
            "'{name}' cannot be a folder's name on Windows"
        )));
    }
    for folder in UserFolder::ALL {
        let root = folder.path(home);
        // Anything of the name is in the way, also what is no skill.
        let taken = all_names(&root)
            .map_err(|error| unreadable(&root, &error))?
            .into_iter()
            .find(|entry| entry.eq_ignore_ascii_case(name));
        if let Some(entry) = taken {
            return Err(taken_by(name, &root.join(entry)));
        }
    }
    let path = dir.join(SKILL_FILE);
    if let Some(root) = dir.parent() {
        fs::create_dir_all(root).map_err(|error| text_file::not_written(&path, &error))?;
    }
    fs::create_dir(dir).map_err(|error| match error.kind() {
        io::ErrorKind::AlreadyExists => taken_by(name, dir),
        _ => text_file::not_written(&path, &error),
    })?;
    save(&path, /*read*/ None, text).inspect_err(|_| {
        // Only what this made: it fails when something else is in there.
        let _ = fs::remove_dir(dir);
    })
}

/// [`text_file::save`] of a `SKILL.md`, which is never written through a link.
fn save(path: &Path, read: Option<&[u8]>, text: &str) -> Result<(), RpcError> {
    let replaced =
        replace_regular_if_unchanged(path, read, text.as_bytes(), ReplacedAccess::KeptOrUmask);
    text_file::saved(path, replaced)
}

fn taken_by(name: &str, path: &Path) -> RpcError {
    invalid(format!(
        "skill '{name}' already exists, in {}",
        path.display()
    ))
}

/// The names of all entries of `root`; none when it is missing.
fn all_names(root: &Path) -> io::Result<Vec<String>> {
    match fs::read_dir(root) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        entries => entries?
            .map(|entry| Ok(entry?.file_name().to_string_lossy().into_owned()))
            .collect(),
    }
}

/// Replaces the `SKILL.md` of skill `name` while it is as `read` says, and
/// answers the new revision.
fn edit(
    root: &Path,
    name: &str,
    text: &str,
    read: &ConfigRevision,
) -> Result<ConfigRevision, RpcError> {
    let dir = existing(root, name)?;
    let path = dir.join(SKILL_FILE);
    if !is_real(&dir, name) {
        return Err(invalid(format!(
            "{} is a link, or in a linked folder, or not a file, so rho does not change it",
            path.display()
        )));
    }
    let bytes = fs::read(&path).map_err(|error| {
        RpcError::new(
            ErrorCode::ConfigInvalid,
            format!("could not read {}: {error}", path.display()),
        )
    })?;
    text_file::utf8(&path, &bytes)?;
    let written = folder::with_text(read, text)
        .filter(|_| folder::has_skill_file(read, &bytes))
        .ok_or_else(|| text_file::changed(&path))?;
    if bytes != text.as_bytes() {
        save(&path, Some(&bytes), text)?;
    }
    Ok(written)
}

/// Answers `rho/skills/delete`.
pub(super) fn delete(
    home: &Path,
    params: SkillsDeleteParams,
) -> Result<SkillsDeleteResponse, RpcError> {
    let root = user_folder(params.folder)?.path(home);
    if !text_file::is_plain_name(&params.name) {
        return Err(invalid(format!(
            "'{}' is not the name of a folder in {}",
            params.name,
            root.display()
        )));
    }
    let _locked = lock(home)?;
    let dir = existing(&root, &params.name)?;
    let snapshot = Snapshot::of_own(&dir).map_err(|error| unreadable(&dir, &error))?;
    if !snapshot.is_at(&params.revision) {
        return Err(text_file::changed(&dir));
    }
    if snapshot.is_link() {
        remove_entry(&dir).map_err(|error| kept(&dir, &error))?;
    } else {
        if let Some(link) = link_into(home, &dir)? {
            return Err(invalid(format!(
                "{} links to {} or into it, so deleting this would break that; delete that link \
                 first",
                link.display(),
                dir.display()
            )));
        }
        let mount = folder::bind_mount(&dir).map_err(|error| kept(&dir, &error))?;
        if let Some(why) = snapshot.undeletable(&dir).or(mount) {
            return Err(kept(&dir, &io::Error::other(why)));
        }
        delete_folder(&root, &dir, &params.name, &params.revision)?;
    }
    Ok(SkillsDeleteResponse::new())
}

/// The user folder, or the skill of one or its `SKILL.md`, that is a link
/// ending at the real folder `dir` or in it. `dir` may look like a spare
/// copy of that skill, and be the only one.
///
/// `dir` itself is none, by any path: one user folder may link to the other.
/// Nor is a link that leads nowhere.
fn link_into(home: &Path, dir: &Path) -> Result<Option<PathBuf>, RpcError> {
    let real = dir.canonicalize().map_err(|error| kept(dir, &error))?;
    let leads_in = |path: &Path| path.canonicalize().is_ok_and(|to| to.starts_with(&real));
    for folder in UserFolder::ALL {
        let root = folder.path(home);
        // Then its skills are real folders, and only it is the link.
        if leads_in(&root) {
            return Ok(Some(root));
        }
        for name in entry_names(&root).map_err(|error| unreadable(&root, &error))? {
            let entry = root.join(name);
            let itself = !entry.is_symlink() && entry.canonicalize().is_ok_and(|to| to == real);
            if itself {
                continue;
            }
            let skill_file = entry.join(SKILL_FILE);
            if let Some(link) = [entry, skill_file].into_iter().find(|path| leads_in(path)) {
                return Ok(Some(link));
            }
        }
    }
    Ok(None)
}

/// Deletes the real folder `dir` of `root` with all it holds, if that is
/// still what `read` says.
///
/// The folder first takes a name no skill can have, so no session loads a
/// part of it, and what is written to the old path from then on is not
/// deleted with it. What a failure halfway, or a daemon that stops, leaves
/// has that name, listed as skipped and deleted by another call.
fn delete_folder(
    root: &Path,
    dir: &Path,
    name: &str,
    read: &ConfigRevision,
) -> Result<(), RpcError> {
    let skill_file = dir.join(SKILL_FILE);
    // A person who made it read-only meant to keep it. Files beside it often
    // are for no such reason, as those of a git clone.
    if is_file(&skill_file) {
        text_file::ensure_removable(&skill_file).map_err(|error| kept(&skill_file, &error))?;
    }
    // Short of the longest file name, and never hidden.
    let start: String = name.trim_start_matches('.').chars().take(40).collect();
    let start = if start.is_empty() { "skill" } else { &start };
    let aside = root.join(format!(
        "{start}.{}.deleting",
        uuid::Uuid::new_v4().simple()
    ));
    fs::rename(dir, &aside).map_err(|error| kept(dir, &error))?;
    let is_whole = || Snapshot::of_own(&aside).is_ok_and(|now| !now.is_link() && now.is_at(read));
    let back = |error: RpcError| match fs::rename(&aside, dir) {
        Ok(()) => error,
        Err(undo) => RpcError::new(
            ErrorCode::InternalError,
            format!(
                "{}; it is now {}, since renaming it back failed: {undo}",
                error.message,
                aside.display()
            ),
        ),
    };
    // Something may have been added before the rename.
    if !is_whole() {
        return Err(back(text_file::changed(dir)));
    }
    // First, so that a folder rho may not write, as a read-only one, loses
    // nothing and is a skill still.
    let skill_file = aside.join(SKILL_FILE);
    if fs::symlink_metadata(&skill_file).is_ok_and(|metadata| !metadata.is_dir()) {
        remove_entry(&skill_file).map_err(|error| back(kept(dir, &error)))?;
    }
    // Removes links, and never what they lead to.
    fs::remove_dir_all(&aside).map_err(|error| {
        // As one without a `SKILL.md` can be.
        if is_whole() {
            return back(kept(dir, &error));
        }
        RpcError::new(
            ErrorCode::InternalError,
            format!(
                "deleted only part of {}, whose rest is now {}: {error}",
                dir.display(),
                aside.display()
            ),
        )
    })
}

fn is_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file())
}

/// Removes the file or the link at `path`, never what that leads to.
fn remove_entry(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt;
        // A link to a folder, or a junction, is a folder to Windows.
        let kind = fs::symlink_metadata(path)?.file_type();
        if kind.is_symlink() && !kind.is_symlink_file() {
            return fs::remove_dir(path);
        }
    }
    fs::remove_file(path)
}

fn user_folder(folder: SkillFolder) -> Result<UserFolder, RpcError> {
    match folder {
        SkillFolder::Rho => Ok(UserFolder::Rho),
        SkillFolder::Agents => Ok(UserFolder::Agents),
        _ => Err(invalid("unknown skill folder".to_owned())),
    }
}

/// The path of the skill `name` of `root`, a single path component, which
/// was there when the client read it.
fn existing(root: &Path, name: &str) -> Result<PathBuf, RpcError> {
    let dir = root.join(name);
    // By the names listed: a file system that ignores case finds others too.
    let listed = entry_names(root).map_err(|error| unreadable(root, &error))?;
    if listed.iter().any(|entry| entry == name) {
        Ok(dir)
    } else {
        Err(text_file::changed(&dir))
    }
}

/// Takes the lock of both user folders, beside the first.
fn lock(home: &Path) -> Result<FileLock, RpcError> {
    let folder = UserFolder::Rho.path(home);
    acquire_edit_lock(&folder).map_err(|error| text_file::not_locked(&folder, &error))
}

/// Nothing at `path` was deleted.
fn kept(path: &Path, error: &io::Error) -> RpcError {
    RpcError::new(
        ErrorCode::InternalError,
        format!("could not delete {}: {error}", path.display()),
    )
}
