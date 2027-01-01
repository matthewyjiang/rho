//! The index record of a session file, as read from the file itself.

use std::{
    fs,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use super::{
    layout::resolve_transcript_path,
    persistence::{clamp_u64_to_i64, PreTreeSession, ResolvedSession},
    SessionIndexRecord,
};

/// The index record of the session file at `path`. A file from before the
/// tree format gets a header-only record; see
/// [`super::tree::SessionTree::pre_tree_summary_record`].
pub(super) fn summarize_session_file(
    path: &Path,
    fallback_cwd: &Path,
) -> anyhow::Result<SessionIndexRecord> {
    match summarize_session_file_with_tree(path, fallback_cwd) {
        Ok((record, _)) => Ok(record),
        Err(error) if error.is::<PreTreeSession>() => {
            super::tree::SessionTree::pre_tree_summary_record(path, fallback_cwd)
        }
        Err(error) => Err(error),
    }
}

impl ResolvedSession {
    pub(super) fn tree(&self) -> anyhow::Result<super::tree::SessionTree> {
        super::tree::SessionTree::load_indexed(&self.path)
    }
    pub(super) fn summary_with_tree(
        &self,
        cwd: &Path,
    ) -> anyhow::Result<(SessionIndexRecord, super::tree::SessionTree)> {
        summarize_session_file_with_tree(&self.path, cwd)
    }
}

fn summarize_session_file_with_tree(
    path: &Path,
    fallback_cwd: &Path,
) -> anyhow::Result<(SessionIndexRecord, super::tree::SessionTree)> {
    // Before the read: after an append during it, the record then looks older
    // than the file and is read again, instead of passing for current.
    let stats = session_file_stats(path);
    let tree = super::tree::SessionTree::load_indexed(path)?;
    #[cfg(test)]
    AFTER_READ.with(|hook| {
        if let Some(hook) = hook.take() {
            hook();
        }
    });
    let record = tree.summary_record_at(path, fallback_cwd, stats)?;
    Ok((record, tree))
}

#[cfg(test)]
thread_local! {
    /// Runs once, after this thread's next read of a transcript for its record.
    pub(super) static AFTER_READ: std::cell::Cell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::Cell::new(None) };
}

pub(super) fn session_file_stats(path: &Path) -> (Option<i64>, Option<i64>) {
    let stats_path = resolve_transcript_path(path).unwrap_or_else(|| path.to_path_buf());
    let Ok(metadata) = fs::metadata(stats_path) else {
        return (None, None);
    };
    let file_size = Some(clamp_u64_to_i64(metadata.len()));
    let file_mtime = metadata.modified().ok().map(system_time_secs);
    (file_size, file_mtime)
}

fn system_time_secs(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .map(|duration| clamp_u64_to_i64(duration.as_secs()))
        .unwrap_or_default()
}
