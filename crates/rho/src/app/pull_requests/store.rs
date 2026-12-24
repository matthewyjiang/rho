//! Durable PR records: one JSON file per session in
//! `<daemon state dir>/pull-requests/<session id>.json`, the state dir being
//! `<rho home>/daemon`, kept as [`SessionFiles`] keeps them.

use std::{io, path::Path};

use rho_sdk::SessionId;

use super::record::SessionRecord;
use crate::{app::session_files::SessionFiles, config_writer::WriteDurability};

/// The format of a record file. A change to [`SessionRecord`]'s shape that
/// an older rho would misread bumps it; a file of another version is
/// skipped rather than misread.
const RECORD_VERSION: u32 = 1;

/// The directory of PR records.
#[derive(Clone, Debug)]
pub(crate) struct PullRequestStore {
    files: SessionFiles,
}

impl PullRequestStore {
    /// The store in the daemon's `state_dir`, its directory created private:
    /// records name the user's sessions and repositories.
    pub(crate) fn open(state_dir: &Path) -> io::Result<Self> {
        let dir = state_dir.join("pull-requests");
        let files = SessionFiles::open(dir, RECORD_VERSION, "pull request records")?;
        Ok(Self { files })
    }

    /// Every session's record, in no particular order. An unreadable file
    /// is logged and skipped, and so is an unreadable directory: the
    /// daemon runs on without the records it cannot read.
    pub(crate) fn load_all(&self) -> Vec<(SessionId, SessionRecord)> {
        self.files.load_all()
    }

    /// Replaces `session`'s file with `record`, or deletes it when the
    /// record [is empty](SessionRecord::is_empty). The file is flushed
    /// before the rename and the directory after it: queued news must
    /// survive a crash to be delivered at least once.
    ///
    /// # Errors
    ///
    /// When writing fails, or `InvalidInput` when `session` cannot name a
    /// file in the store.
    pub(crate) fn save(&self, session: &SessionId, record: &SessionRecord) -> io::Result<()> {
        if record.is_empty() {
            return self.forget(session);
        }
        self.files.save(session, record, WriteDurability::Durable)
    }

    /// Deletes `session`'s file, if it has one, and flushes the directory,
    /// so a later daemon does not load it. Called when the session is
    /// deleted.
    pub(crate) fn forget(&self, session: &SessionId) -> io::Result<()> {
        self.files.forget(session)
    }
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
