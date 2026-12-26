//! The JSON files the daemon keeps of its links' work in its state
//! directory (`children`, `outbox`, `received`): each read whole, and
//! rewritten whole, durably, so a crash leaves the old file or the new one.

use std::{fs, io, path::Path};

use anyhow::Context;
use serde::{de::DeserializeOwned, Serialize};

/// The file at `path`, which holds `what`: the default for one not there.
pub(in crate::app) fn read<T: DeserializeOwned + Default>(
    path: &Path,
    what: &str,
) -> anyhow::Result<T> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).with_context(|| format!("not {what}")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(error.into()),
    }
}

/// Replaces the file at `path` with `value`, synced to disk with the
/// directory that names it.
pub(in crate::app) fn write(path: &Path, value: &impl Serialize) -> anyhow::Result<()> {
    let dir = path.parent().context("the file has no directory")?;
    persist(tempfile::NamedTempFile::new_in(dir)?, path, value)
}

/// As [`write`], for a file with one writer at a time whose content a person
/// can delete. It is staged under one name, so what a Rho that was killed
/// while writing left there is gone with the next write.
pub(in crate::app) fn write_over_leftover(
    path: &Path,
    value: &impl Serialize,
) -> anyhow::Result<()> {
    let dir = path.parent().context("the file has no directory")?;
    let mut name = path.file_name().context("the file has no name")?.to_owned();
    name.push(".tmp");
    match fs::remove_file(dir.join(&name)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
        Ok(()) | Err(_) => {}
    }
    let staged = tempfile::Builder::new()
        .prefix(&name)
        .rand_bytes(0)
        .tempfile_in(dir)?;
    persist(staged, path, value)
}

fn persist(
    mut staged: tempfile::NamedTempFile,
    path: &Path,
    value: &impl Serialize,
) -> anyhow::Result<()> {
    let dir = path.parent().context("the file has no directory")?;
    serde_json::to_writer(&mut staged, value)?;
    staged.as_file().sync_all()?;
    staged.persist(path)?;
    crate::daemon::sync_dir(dir)?;
    Ok(())
}
