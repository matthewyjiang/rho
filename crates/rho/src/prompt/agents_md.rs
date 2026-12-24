//! Transactional updates to standing instructions consumed by prompt discovery.

use std::{
    fs,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};

use anyhow::{bail, ensure, Result};

use sha2::{Digest, Sha256};

use crate::{
    config_writer::{
        self,
        edit_lock::{acquire_lock_file, EditFileLock},
        replace_regular_if_unchanged, ReplacedAccess, Replacement,
    },
    settled_file,
};

/// Append one instruction under a stable cross-process lock covering the entire
/// read-modify-replace transaction, including creation of a missing file.
/// Contention fails without modifying the file; the caller can retry. An
/// editor takes no lock, so when one saves meanwhile the instruction goes
/// after its text.
///
/// The lock lives under `lock_dir` (Rho's data directory), not beside the
/// file: a sidecar in a repository root would show up in `git status`.
pub(crate) fn append_instruction(path: &Path, lock_dir: &Path, text: &str) -> Result<()> {
    // Waits for a save under way before taking the lock: while it is held,
    // other sessions fail at once.
    read_whole(path)?;
    let _locks = lock_instructions(path, lock_dir).map_err(|error| {
        if error.kind() == ErrorKind::WouldBlock {
            anyhow::anyhow!("another session is saving instructions; retry")
        } else {
            error.into()
        }
    })?;
    // Each retry needs another save in the moment between the read and the
    // write, so three in a row are a program's, not a person's.
    for _ in 0..3 {
        if append_once(path, text)? == Replacement::Done {
            return Ok(());
        }
    }
    bail!("the file keeps changing; retry")
}

/// One try at [`append_instruction`], under its lock.
fn append_once(path: &Path, text: &str) -> Result<Replacement> {
    let existing = read_whole(path)?;
    let contents = appended_contents(existing.as_deref(), text);
    // AGENTS.md is shared project text, not a secret: a new one gets the
    // process umask, as from any editor.
    Ok(replace_regular_if_unchanged(
        path,
        existing.as_deref().map(str::as_bytes),
        contents.as_bytes(),
        ReplacedAccess::KeptOrUmask,
    )?)
}

/// The text of the file at `path`, once no editor is in the middle of saving
/// it: one may have emptied it to write it anew.
fn read_whole(path: &Path) -> Result<Option<String>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            ensure!(metadata.is_file(), "destination is not a regular file");
            Ok(settled_file::read_client(path)?)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Takes the lock every rho writer of the instructions at `path` with this
/// `lock_dir`, which is under `RHO_HOME`, holds from its read through its
/// write, without waiting: one held elsewhere fails with
/// [`ErrorKind::WouldBlock`]. A link's target is locked too, since it
/// may be a project's instructions that a session there appends to.
pub(crate) fn lock_instructions(path: &Path, lock_dir: &Path) -> io::Result<Vec<EditFileLock>> {
    // Create the parent first so every caller canonicalizes the same
    // directory into the same lock key, even on the first write.
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let target = config_writer::link_destination(path);
    let mut lock_paths = vec![
        instruction_lock_path(path, lock_dir),
        instruction_lock_path(&target, lock_dir),
    ];
    lock_paths.dedup();
    lock_paths
        .iter()
        .map(|lock_path| acquire_lock_file(lock_path))
        .collect()
}

/// One lock per destination. The parent is canonicalized so symlinked
/// spellings of the same directory share a lock.
fn instruction_lock_path(path: &Path, lock_dir: &Path) -> PathBuf {
    let canonical = path
        .parent()
        .and_then(|parent| parent.canonicalize().ok())
        .zip(path.file_name())
        .map_or_else(|| path.to_path_buf(), |(parent, name)| parent.join(name));
    let key = hex::encode(Sha256::digest(canonical.to_string_lossy().as_bytes()));
    lock_dir.join(format!("agents-md-{key}.lock"))
}

/// Preserve existing instructions and their newline style, with one bullet separator.
fn appended_contents(existing: Option<&str>, text: &str) -> String {
    let existing = existing.unwrap_or_default();
    let newline = if existing.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let existing = existing.trim_end_matches(['\r', '\n']);
    let text = text.trim();
    if existing.is_empty() {
        format!("- {text}{newline}")
    } else {
        format!("{existing}{newline}- {text}{newline}")
    }
}

#[cfg(test)]
#[path = "agents_md_tests.rs"]
mod tests;
