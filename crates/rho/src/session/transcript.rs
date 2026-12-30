//! An export reads only an already indexed transcript. Ordinary session
//! resolution may create directories, reconcile the index or match a prefix.

use std::{
    collections::HashSet,
    fs::File,
    io::{self, Read, Write},
    path::Path,
};

use rho_protocol::{SessionWorkspaceDigest, TranscriptBudget, TranscriptFailure};

use super::uploads::Dir as UploadDir;
use super::{
    display_rows::StoredDisplayRow,
    index,
    layout::{session_dir_in_root, session_root_in, unit_id, SESSION_TRANSCRIPT_FILE_NAME},
    persistence::SessionEntry,
    tree::SessionTree,
    Session, SessionExport,
};

#[path = "transcript_preflight.rs"]
mod preflight;

// Account for both the parsed tree and the saved display projection while
// capturing a snapshot, independently of the final output budget.
const SOURCE_BYTES: u64 = 64 * 1024 * 1024;
// Short entries can cost much more than their text. Charge at least 1 KiB
// of the source budget per node, display row or change of leaf. The same
// allowance covers the separate ambiguity scan: a directory name, including
// UTF-8 expansion on NTFS, fits in the per-entry charge.
const ENTRIES: u64 = SOURCE_BYTES / 1024;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum SnapshotError {
    #[error("no matching saved session")]
    Missing,
    #[error("could not capture a transcript")]
    Failed(TranscriptFailure),
}

impl From<TranscriptFailure> for SnapshotError {
    fn from(failure: TranscriptFailure) -> Self {
        Self::Failed(failure)
    }
}

impl Session {
    pub(crate) fn saved_transcript(
        home: &Path,
        id: &str,
        workspace: SessionWorkspaceDigest,
        cancelled: impl Fn() -> bool,
    ) -> Result<SessionExport, SnapshotError> {
        let checkpoint = || {
            if cancelled() {
                Err(TranscriptFailure::Interrupted)
            } else {
                Ok(())
            }
        };
        checkpoint()?;
        let root = session_root_in(home);
        let index::TranscriptBinding { path, cwd, title } = index::transcript_binding(&root, id)
            .map_err(|_| TranscriptFailure::Unavailable)?
            .ok_or(SnapshotError::Missing)?;
        checkpoint()?;
        if cwd.to_str().map(SessionWorkspaceDigest::of) != Some(workspace) {
            return Err(SnapshotError::Missing);
        }
        let directory = session_dir_in_root(&root, &cwd);
        let (mut file, stamp) = open_exact(&directory, &path, id)?;
        let before = file.metadata().map_err(|_| SnapshotError::Missing)?;
        check(TranscriptBudget::SourceBytes, before.len(), SOURCE_BYTES)?;
        checkpoint()?;
        let mut bytes = vec![0; before.len() as usize];
        for chunk in bytes.chunks_mut(rho_protocol::TRANSCRIPT_CHUNK_BYTES) {
            checkpoint()?;
            file.read_exact(chunk)
                .map_err(|_| TranscriptFailure::Unavailable)?;
        }
        checkpoint()?;
        let after = file.metadata().map_err(|_| SnapshotError::Missing)?;
        if !bytes.ends_with(b"\n")
            || before.len() != after.len()
            || before.modified().ok() != after.modified().ok()
        {
            return Err(TranscriptFailure::Unavailable.into());
        }
        drop(file);
        // An internally tagged SessionEntry buffers its fields before the
        // tree visitor runs. Count rows without allocating them first.
        preflight::check_rows(&bytes, &cancelled)?;
        let mut entries = 0;
        let mut expanded = before.len();
        let tree = SessionTree::read(bytes.as_slice(), Some(id), |entry| {
            if cancelled() {
                return Err(SnapshotError::from(TranscriptFailure::Interrupted).into());
            }
            match entry {
                SessionEntry::Session { cwd: stored, .. } => {
                    if stored.as_os_str() != cwd.as_os_str() {
                        return Err(SnapshotError::Missing.into());
                    }
                }
                SessionEntry::Node { node } => {
                    validate_timestamp(&node.timestamp)?;
                    entries += 1 + node.display_messages.len() as u64;
                    check(TranscriptBudget::Entries, entries, ENTRIES)?;
                    // A display row can repeat a model message by index. Bill
                    // repetitions before the loader resolves or clones them.
                    let mut seen = HashSet::new();
                    for row in &node.display_messages {
                        let message = match row {
                            StoredDisplayRow::Model(i) => {
                                let message = node
                                    .transition
                                    .model_messages()
                                    .get(*i)
                                    .ok_or(SnapshotError::Missing)?;
                                if !seen.insert(*i) {
                                    let mut count = Count(0);
                                    serde_json::to_writer(&mut count, message)?;
                                    expanded += count.0;
                                    check(TranscriptBudget::SourceBytes, expanded, SOURCE_BYTES)?;
                                }
                                message
                            }
                            StoredDisplayRow::Inline { timestamp, message } => {
                                if let Some(timestamp) = timestamp {
                                    validate_timestamp(timestamp)?;
                                }
                                message
                            }
                        };
                        // Every unresolved call can add a placeholder row.
                        entries +=
                            super::loaded_history::completed_tool_call_ids(message).count() as u64;
                        check(TranscriptBudget::Entries, entries, ENTRIES)?;
                    }
                }
                SessionEntry::SetLeaf { .. } => {
                    entries += 1;
                    check(TranscriptBudget::Entries, entries, ENTRIES)?;
                }
            }
            Ok(())
        })
        .map_err(|error| {
            error
                .downcast::<SnapshotError>()
                .unwrap_or_else(|_| TranscriptFailure::Unavailable.into())
        })?;
        if tree.active_leaf_id().is_none() {
            return Err(SnapshotError::Missing);
        }
        let modified = before
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|t| t.as_secs());
        let (created, updated) = tree.export_times(|| Some(stamp), modified);
        Self::export_tree(tree, id.to_owned(), cwd, created, updated, title)
            .map_err(|_| TranscriptFailure::Unavailable.into())
    }
}

// Both inherited and inline timestamps can be copied into each interrupted
// tool placeholder. Storage emits decimal u64 seconds.
fn validate_timestamp(timestamp: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        timestamp.len() <= u64::MAX.ilog10() as usize + 1 && timestamp.parse::<u64>().is_ok(),
        "invalid timestamp"
    );
    Ok(())
}

fn check(budget: TranscriptBudget, asked: u64, limit: u64) -> Result<(), SnapshotError> {
    if asked > limit {
        return Err(TranscriptFailure::Limit {
            budget,
            asked,
            limit,
        }
        .into());
    }
    Ok(())
}

fn open_exact(directory: &Path, path: &Path, id: &str) -> Result<(File, u64), SnapshotError> {
    use SnapshotError::Missing;
    let name = path.file_name().and_then(|v| v.to_str()).ok_or(Missing)?;
    let folder = name == SESSION_TRANSCRIPT_FILE_NAME;
    let entry = if folder {
        path.parent().ok_or(Missing)?
    } else {
        path
    };
    let expected = entry.file_name().and_then(|v| v.to_str()).ok_or(Missing)?;
    let unit = if folder {
        expected
    } else {
        expected.strip_suffix(".jsonl").ok_or(Missing)?
    };
    let (stamp, stored) = unit.split_once('_').ok_or(Missing)?;
    if entry.parent().ok_or(Missing)?.as_os_str() != directory.as_os_str() || stored != id {
        return Err(Missing);
    }
    let stamp = stamp.parse().map_err(|_| Missing)?;
    let dir = UploadDir::home(directory).map_err(|_| Missing)?;
    // SQLite keeps one row per (workspace, id). A restored second copy can
    // hide behind that row. Inspect names only, relative to the same handle.
    let names = dir
        .names_up_to(ENTRIES as usize + 1)
        .map_err(|_| TranscriptFailure::Unavailable)?;
    check(TranscriptBudget::Entries, names.len() as u64, ENTRIES)?;
    let mut matches = names.iter().filter(|name| {
        unit_id(name) == Some(id) || name.strip_suffix(".jsonl").and_then(unit_id) == Some(id)
    });
    if matches.next().map(String::as_str) != Some(expected) || matches.next().is_some() {
        return Err(Missing);
    }
    let dir = if folder {
        dir.home_child(unit).map_err(|_| Missing)?
    } else {
        dir
    };
    #[cfg(windows)]
    let file = dir.transcript(name).map_err(|_| Missing)?;
    #[cfg(not(windows))]
    let file = dir.reader(name).map_err(|_| Missing)?;
    Ok((file, stamp))
}

struct Count(u64);

impl Write for Count {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 += bytes.len() as u64;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
#[path = "transcript_tests.rs"]
mod tests;
