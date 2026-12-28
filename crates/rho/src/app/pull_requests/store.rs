//! Durable PR records: one JSON file per session in
//! `<daemon state dir>/pull-requests/<session id>.json`, the state dir being
//! `<rho home>/daemon`, in the form [`SessionFiles`] gives
//! them, written by a [`RecordWriter`]: no turn waits for another's save.

#[cfg(test)]
use std::sync::Mutex;
use std::{io, path::Path, sync::Arc};

use rho_sdk::SessionId;

use super::record::SessionRecord;
use crate::app::{
    record_writer::RecordWriter,
    session_files::{name_of, SessionFiles},
};

/// The format of a record file. A change to [`SessionRecord`]'s shape that
/// an older rho would misread bumps it; a file of another version is
/// skipped rather than misread.
const RECORD_VERSION: u32 = 1;

/// The directory of PR records.
#[derive(Clone)]
pub(crate) struct PullRequestStore {
    files: SessionFiles,
    pub(super) writer: RecordWriter,
    /// Told of each wait for a session's file.
    #[cfg(test)]
    pub(super) waits: Arc<Mutex<Option<OnWait>>>,
}

#[cfg(test)]
pub(super) type OnWait = Box<dyn Fn(&SessionId) + Send>;

impl PullRequestStore {
    /// The store in the daemon's `state_dir`, its directory created private:
    /// records name the user's sessions and repositories.
    pub(crate) fn open(state_dir: &Path) -> io::Result<Self> {
        let dir = state_dir.join("pull-requests");
        let writer = RecordWriter::open(dir.clone(), "pull-requests")?;
        let files = SessionFiles::open(dir, RECORD_VERSION, "pull request records")?;
        Ok(Self {
            files,
            writer,
            #[cfg(test)]
            waits: Arc::default(),
        })
    }

    /// Every session's record, in no particular order. An unreadable file
    /// is logged and skipped, and so is an unreadable directory: the
    /// daemon runs on without the records it cannot read.
    pub(crate) fn load_all(&self) -> Vec<(SessionId, SessionRecord)> {
        self.files.load_all()
    }

    /// Has `record` written over `session`'s file, or the file deleted when the
    /// record [is empty](SessionRecord::is_empty). Returns at once: who promises
    /// that it is kept waits with [`Self::saved`].
    ///
    /// # Errors
    ///
    /// `InvalidInput` when `session` cannot name a file in the store.
    pub(crate) fn change(&self, session: &SessionId, record: &SessionRecord) -> io::Result<()> {
        if record.is_empty() {
            return self.forget(session);
        }
        let name = name_of(session)?;
        let (files, session, record) = (self.files.clone(), session.clone(), record.clone());
        let contents = move || files.contents(&session, &record);
        self.writer.queue(name, Some(Arc::new(contents)));
        Ok(())
    }

    /// Has `session`'s file deleted, if it has one, so a later daemon does not
    /// load it, as [`Self::change`] has one written.
    pub(crate) fn forget(&self, session: &SessionId) -> io::Result<()> {
        self.writer.queue(name_of(session)?, None);
        Ok(())
    }

    /// Waits until the disk has the last change of `session`'s file. Call
    /// without a lock that others need.
    ///
    /// # Errors
    ///
    /// When that write failed, or as [`Self::change`].
    pub(crate) fn saved(&self, session: &SessionId) -> io::Result<()> {
        #[cfg(test)]
        if let Some(waits) = &*self.waits.lock().unwrap() {
            waits(session);
        }
        self.writer.saved(&name_of(session)?)
    }
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
