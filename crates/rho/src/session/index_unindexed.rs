//! Transcripts a list had to read itself because no index row answers for
//! them, kept until a row does. A lost or moved index makes that every
//! transcript, which lists arriving meanwhile must not each read again.

use std::{
    collections::{HashMap, HashSet},
    io,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use super::{summarize_session_file, workspace_key, FileStamp, IndexKey, SessionIndexRecord};
use crate::session::persistence::read_session_cwd;

/// A transcript in a workspace's session directory.
#[derive(Debug)]
pub(super) struct SavedFile {
    pub(super) key: IndexKey,
    /// Below the session root, whichever name that goes by.
    pub(super) relative: PathBuf,
    pub(super) stamp: FileStamp,
}

#[derive(Debug)]
struct Read {
    stamp: FileStamp,
    /// `None` for a file that is no session of its directory's workspace.
    record: Option<SessionIndexRecord>,
}

/// What was read, by transcript path as rows spell it.
#[derive(Debug, Default)]
pub(super) struct Unindexed(Mutex<HashMap<PathBuf, Read>>);

impl Unindexed {
    /// The record of each of `files`, which are under `dir`, in order. Lists
    /// that need one wait for each other, so each file is read once.
    pub(super) fn read(&self, dir: &Path, files: &[SavedFile]) -> Vec<Option<SessionIndexRecord>> {
        if files.is_empty() {
            return Vec::new();
        }
        let mut known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        files
            .iter()
            .map(|file| {
                let path = dir.join(&file.relative);
                if let Some(read) = known.get(&path).filter(|read| read.stamp == file.stamp) {
                    return read.record.clone();
                }
                let record = match summarize(&path, &file.key.0) {
                    Ok(record) => record,
                    // The disk's failure, not the file's: ask it again.
                    Err(error) if error.chain().any(|cause| cause.is::<io::Error>()) => {
                        return None;
                    }
                    Err(_) => None,
                };
                let read = Read {
                    stamp: file.stamp,
                    record: record.clone(),
                };
                known.insert(path, read);
                record
            })
            .collect()
    }

    /// Forgets all but `files`: rows answer for the others now. Skipped
    /// while another list is reading.
    pub(super) fn keep_only(&self, dir: &Path, files: &[SavedFile]) {
        if let Ok(mut known) = self.0.try_lock() {
            if known.is_empty() {
                return;
            }
            let kept: HashSet<_> = files.iter().map(|file| dir.join(&file.relative)).collect();
            known.retain(|path, _| kept.contains(path));
        }
    }

    /// What a list read from `transcript` while it was at `stamp`. `None`
    /// while a list is reading, which can take long: a sync must not wait.
    pub(super) fn already_read(
        &self,
        transcript: &Path,
        stamp: FileStamp,
    ) -> Option<SessionIndexRecord> {
        let known = self.0.try_lock().ok()?;
        let read = known.get(transcript)?;
        (read.stamp == stamp).then(|| read.record.clone())?
    }
}

fn summarize(
    transcript: &Path,
    expected_workspace_key: &str,
) -> anyhow::Result<Option<SessionIndexRecord>> {
    let cwd = read_session_cwd(transcript)?;
    if workspace_key(&cwd) != expected_workspace_key {
        return Ok(None);
    }
    let record = summarize_session_file(transcript, &cwd)?;
    Ok((record.summary.cwd == cwd).then_some(record))
}

#[cfg(test)]
#[path = "index_unindexed_tests.rs"]
mod tests;
