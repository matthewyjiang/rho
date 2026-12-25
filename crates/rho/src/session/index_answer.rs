//! Answers a list from the index's rows, without reconciling them first.
//!
//! The disk decides which sessions there are: each transcript named there is
//! listed, from its row when that row answers for it, and otherwise from the
//! file. So a row that is missing, moved or half filled costs a read, never a
//! session.

use std::{collections::HashMap, fs, io::ErrorKind, path::Path};

use rusqlite::params_from_iter;

use super::{
    agent_starter_read_at, open_spelled,
    refresh::{reconcile_soon, Wanted},
    summary_from_row,
    unindexed::SavedFile,
    workspace_key, FileStamp, IndexKey, OpenIndex, RootSpelling, SessionSummary, StampedDirs,
    SUMMARY_COLUMNS,
};
use crate::session::{layout::SessionUnit, persistence::session_file_stats};

/// The sessions saved for workspace `cwd`, or in every workspace without
/// one, newest first, without waiting for saves or for a reconcile, which it
/// asks for instead.
///
/// It lists the same sessions as [`super::list_all_sessions`]. Of one whose
/// transcript was written since its row, the messages, added directories and
/// runtime may be the row's until that reconcile.
pub(in crate::session) fn list_indexed(
    session_root: &Path,
    cwd: Option<&Path>,
) -> anyhow::Result<Vec<SessionSummary>> {
    let index = open_spelled(session_root)?;
    let workspace = cwd.map(workspace_key);
    let stored_root = index.spelling.stored_root();
    // The home may have moved since its index was opened, and still be
    // reached under the name it was asked for.
    let dir = if stored_root.is_dir() {
        stored_root
    } else {
        session_root
    };
    // Before the rows, so that a session saved meanwhile has had longer to
    // get one.
    let files = saved_files(dir, workspace.as_deref())?;
    let mut rows = read_rows(&index, workspace.as_deref())?;

    let mut listed = HashMap::with_capacity(files.len());
    let mut unanswered = Vec::new();
    for file in files {
        match rows.get(&file.key) {
            Some(row) if row.answers_for(&file) => {
                listed.insert(file.key.clone(), row.summary_of(&file, session_root));
            }
            Some(_) | None => unanswered.push(file),
        }
    }
    unanswered.retain(|file| !listed.contains_key(&file.key));
    let records = index.unindexed.read(dir, &unanswered);
    if workspace.is_none() {
        index.unindexed.keep_only(dir, &unanswered);
    }
    for (file, record) in unanswered.into_iter().zip(records) {
        let row = rows.remove(&file.key);
        let summary = match (record, row) {
            (Some(record), row) => {
                let mut summary = record.summary;
                summary.path = session_root.join(&file.relative);
                if let Some(row) = row {
                    // Only the row holds these.
                    summary.title = row.summary.title;
                    summary.mark = row.summary.mark;
                }
                summary
            }
            // Unreadable now, but the index has seen it.
            (None, Some(row)) if row.names(&file) => row.summary_of(&file, session_root),
            (None, _) => continue,
        };
        listed.insert(file.key, summary);
    }

    let mut summaries = listed.into_values().collect::<Vec<_>>();
    summaries.sort_by(|left, right| {
        (right.updated_at, right.created_at)
            .cmp(&(left.updated_at, left.created_at))
            .then_with(|| left.id.cmp(&right.id))
    });
    reconcile_soon(
        &index,
        session_root,
        workspace.map_or(Wanted::All, Wanted::workspace),
    );
    Ok(summaries)
}

struct Row {
    summary: SessionSummary,
    stamp: FileStamp,
    /// Whether this build, or one that reads as much, filled the row in.
    complete: bool,
}

impl Row {
    fn names(&self, file: &SavedFile) -> bool {
        workspace_key(&self.summary.cwd) == file.key.0
            && self.summary.path.ends_with(&file.relative)
    }

    fn answers_for(&self, file: &SavedFile) -> bool {
        // A row from before the first message would hide the session, which
        // lists leave out while it has none.
        self.complete
            && self.names(file)
            && (self.summary.has_messages() || self.stamp == file.stamp)
    }

    fn summary_of(&self, file: &SavedFile, session_root: &Path) -> SessionSummary {
        let mut summary = self.summary.clone();
        summary.path = session_root.join(&file.relative);
        if let (FileStamp(Some(size), Some(modified)), FileStamp(Some(indexed), _)) =
            (file.stamp, self.stamp)
        {
            // The place in the list of a session saved since its row. At the
            // row's own time, the reconcile between two pages would move it
            // off the later one, and neither would list it.
            if size > indexed {
                summary.updated_at = summary.updated_at.max(modified.max(0) as u64);
            }
        }
        summary
    }
}

fn read_rows(
    index: &OpenIndex,
    workspace: Option<&str>,
) -> rusqlite::Result<HashMap<IndexKey, Row>> {
    let scope = if workspace.is_some() {
        "where workspace_key = ?1"
    } else {
        ""
    };
    let connection = index
        .reader
        .lock()
        .expect("session index connection poisoned");
    let mut statement = connection.prepare(&format!(
        "select {SUMMARY_COLUMNS}, workspace_key, file_size, file_mtime, effective_format_version
         from sessions {scope}"
    ))?;
    let rows = statement.query_map(params_from_iter(workspace), |row| {
        read_row(&index.spelling, row)
    })?;
    rows.collect()
}

fn read_row(spelling: &RootSpelling, row: &rusqlite::Row<'_>) -> rusqlite::Result<(IndexKey, Row)> {
    let summary = summary_from_row(spelling, row)?;
    let stamp = FileStamp(row.get("file_size")?, row.get("file_mtime")?);
    let dirs_read_at = StampedDirs::decode(row.get("added_dirs")?).map(|dirs| dirs.read_at);
    let agent_read_at = agent_starter_read_at(
        row.get("agent_starter")?,
        row.get("effective_format_version")?,
    );
    let complete = stamp.0.is_some() && dirs_read_at == Some(stamp) && agent_read_at == Some(stamp);
    let key = (row.get("workspace_key")?, summary.id.clone());
    Ok((
        key,
        Row {
            summary,
            stamp,
            complete,
        },
    ))
}

fn saved_files(root: &Path, workspace: Option<&str>) -> anyhow::Result<Vec<SavedFile>> {
    let mut files = Vec::new();
    match workspace {
        Some(workspace) => add_saved_files(root, workspace, &mut files)?,
        None => {
            for entry in entries(root)? {
                if let Some(workspace) = entry?.file_name().to_str() {
                    add_saved_files(root, workspace, &mut files)?;
                }
            }
        }
    }
    Ok(files)
}

fn add_saved_files(root: &Path, workspace: &str, files: &mut Vec<SavedFile>) -> anyhow::Result<()> {
    for entry in entries(&root.join(workspace))? {
        let Some(unit) = SessionUnit::from_path(&entry?.path()) else {
            continue;
        };
        let transcript = unit.transcript_path();
        let (Some(id), Ok(relative)) = (unit.id(), transcript.strip_prefix(root)) else {
            continue;
        };
        let (size, modified) = session_file_stats(&transcript);
        files.push(SavedFile {
            key: (workspace.to_owned(), id),
            relative: relative.to_owned(),
            stamp: FileStamp(size, modified),
        });
    }
    Ok(())
}

/// The entries of `dir`: none when it is gone, or is a file, as the index
/// beside the workspaces is.
fn entries(dir: &Path) -> std::io::Result<impl Iterator<Item = std::io::Result<fs::DirEntry>>> {
    match fs::read_dir(dir) {
        Ok(entries) => Ok(Some(entries).into_iter().flatten()),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Ok(None.into_iter().flatten())
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
#[path = "index_answer_tests.rs"]
mod tests;
