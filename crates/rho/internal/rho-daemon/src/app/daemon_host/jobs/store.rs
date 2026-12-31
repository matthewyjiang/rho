//! Durable job records: one JSON file per job in
//! `<daemon state dir>/jobs/<job id>.json`, the state dir being
//! `<rho home>/daemon`.
//!
//! Records live in the rho home rather than the daemon's runtime directory,
//! which is a tmpfs on Linux and would lose them at reboot. The directory
//! sits in the private state dir and each file is replaced atomically (a temp file in the
//! same directory, then a rename), so a reader never sees a torn record. A
//! file that does not parse as a record named for its own id is logged and
//! skipped: one bad file never hides the others or stops the daemon.

use std::{
    collections::HashMap,
    fs, io,
    path::Path,
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
    time::Instant,
};

use tokio::sync::Notify;

use super::{JobId, JobRecord};
use rho_daemon_records::RecordWriter;

/// The job records on disk. A change is queued for the thread that writes them
/// ([`RecordWriter`]); who promises that one is saved waits for it with
/// [`Self::saved`].
#[derive(Clone)]
pub(in crate::app::daemon_host) struct JobStore {
    pub(super) writer: RecordWriter,
    followers: Arc<Mutex<HashMap<JobId, Weak<Notify>>>>,
    /// Told of each wait for a job's file.
    #[cfg(test)]
    pub(super) waits: Arc<Mutex<Option<OnWait>>>,
}

#[cfg(test)]
pub(super) type OnWait = Box<dyn Fn(&JobId) + Send>;

/// The suffix of a record file. The atomic writer's temp files end in
/// `.tmp`, so a crash mid-write leaves nothing the loader reads.
const RECORD_SUFFIX: &str = ".json";

impl JobStore {
    /// The store in the daemon's `state_dir`, its directory created private.
    /// Records name the user's workspaces and sessions; they stay private
    /// because the store sits inside the state dir, which taking the daemon
    /// lock checked is private.
    pub(in crate::app::daemon_host) fn open(state_dir: &Path) -> io::Result<Self> {
        Ok(Self {
            writer: RecordWriter::open(state_dir.join("jobs"), "job-records")?,
            followers: Arc::default(),
            #[cfg(test)]
            waits: Arc::default(),
        })
    }

    /// Woken by [`Self::tell`] for job `id` and each it started.
    pub(super) fn follow(&self, id: &JobId) -> Arc<Notify> {
        let mut followers = self.followers();
        followers.retain(|_, follower| follower.strong_count() > 0);
        let follower = followers.get(id).and_then(Weak::upgrade);
        let follower = follower.unwrap_or_default();
        followers.insert(id.clone(), Arc::downgrade(&follower));
        follower
    }

    /// Wakes who follows `record`'s job or the one that started it. Every
    /// change passes here, under the lock its follower then reads it under.
    pub(super) fn tell(&self, record: &JobRecord) {
        let followers = self.followers();
        for id in std::iter::once(&record.id).chain(&record.parent) {
            if let Some(follower) = followers.get(id).and_then(Weak::upgrade) {
                follower.notify_waiters();
            }
        }
    }

    fn followers(&self) -> MutexGuard<'_, HashMap<JobId, Weak<Notify>>> {
        self.followers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Has `record` written over its job's file.
    pub(in crate::app::daemon_host) fn change(&self, record: &JobRecord) {
        let (name, record) = (name_of(&record.id), record.clone());
        let contents = move || {
            let mut contents = serde_json::to_vec_pretty(&record)?;
            contents.push(b'\n');
            Ok(contents)
        };
        self.writer.queue(name, Some(Arc::new(contents)));
    }

    /// [`Self::change`], and waits until the disk has it.
    pub(in crate::app::daemon_host) fn write(&self, record: &JobRecord) -> io::Result<()> {
        self.change(record);
        self.saved(&record.id)
    }

    /// Has `id`'s file deleted, if it has one, so a later daemon does not
    /// list the job.
    pub(in crate::app::daemon_host) fn remove(&self, id: &JobId) {
        self.writer.queue(name_of(id), None);
    }

    /// Waits until the disk has the last change of job `id`. Call without a
    /// lock that others need.
    ///
    /// # Errors
    ///
    /// When that write failed.
    pub(in crate::app::daemon_host) fn saved(&self, id: &JobId) -> io::Result<()> {
        #[cfg(test)]
        if let Some(waits) = &*self.waits.lock().unwrap() {
            waits(id);
        }
        self.writer.saved(&name_of(id))
    }

    /// See [`RecordWriter::all_saved`].
    pub(in crate::app::daemon_host) fn all_saved(&self) {
        self.writer.all_saved();
    }

    /// See [`RecordWriter::all_placed`].
    pub(super) fn all_placed(&self) {
        self.writer.all_placed();
    }

    /// See [`RecordWriter::limit_waits`].
    pub(in crate::app::daemon_host) fn limit_waits(&self, until: Instant) {
        self.writer.limit_waits(until);
    }

    /// Every record in the store, in no particular order.
    pub(in crate::app::daemon_host) fn load(&self) -> io::Result<Vec<JobRecord>> {
        self.all_saved();
        let mut records = Vec::new();
        for entry in fs::read_dir(self.writer.dir())? {
            let path = entry?.path();
            let Some(stem) = path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_suffix(RECORD_SUFFIX))
            else {
                continue;
            };
            match read_record(&path, stem) {
                Ok(record) => records.push(record),
                Err(error) => {
                    tracing::warn!(target: "rho_coding_agent::app::daemon_host::jobs::store", path = %path.display(), %error, "skipping unreadable job record");
                }
            }
        }
        Ok(records)
    }
}

fn name_of(id: &JobId) -> String {
    format!("{}{RECORD_SUFFIX}", id.as_str())
}

/// Why a record file was skipped.
#[derive(Debug, thiserror::Error)]
enum UnreadableRecord {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("the file is named for job {name}, but the record is job {id}")]
    Misnamed { name: String, id: JobId },
}

/// The record at `path`, whose file stem is `stem`. A record must be named
/// for its own id, so the file a transition rewrites is the one it was
/// loaded from.
fn read_record(path: &Path, stem: &str) -> Result<JobRecord, UnreadableRecord> {
    let record: JobRecord = serde_json::from_slice(&fs::read(path)?)?;
    if record.id.as_str() != stem {
        return Err(UnreadableRecord::Misnamed {
            name: stem.to_owned(),
            id: record.id,
        });
    }
    Ok(record)
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
