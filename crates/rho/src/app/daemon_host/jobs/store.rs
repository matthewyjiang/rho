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

#[cfg(test)]
use std::sync::Mutex;
use std::{fs, io, path::Path, sync::Arc, time::Instant};

use super::{
    record_writer::{delete_staged, Disk, Queue, Writer},
    JobId, JobRecord,
};
use crate::blocking::in_place;

/// The job records on disk, and the thread that writes them: a change is
/// queued, so no lock is held for the disk. Who promises that one is saved
/// waits for it with [`Self::saved`].
#[derive(Clone)]
pub(in crate::app::daemon_host) struct JobStore {
    disk: Arc<Disk>,
    _writer: Arc<Writer>,
    /// Told of each wait for a job's file.
    #[cfg(test)]
    pub(super) waits: Arc<Mutex<Option<OnWait>>>,
}

#[cfg(test)]
pub(super) type OnWait = Box<dyn Fn(&JobId) + Send>;

/// The suffix of a record file. The atomic writer's temp files end in
/// `.tmp`, so a crash mid-write leaves nothing the loader reads.
pub(super) const RECORD_SUFFIX: &str = ".json";

impl JobStore {
    /// The store in the daemon's `state_dir`, its directory created private.
    /// Records name the user's workspaces and sessions; they stay private
    /// because the store sits inside the state dir, which taking the daemon
    /// lock checked is private.
    pub(in crate::app::daemon_host) fn open(state_dir: &Path) -> io::Result<Self> {
        let dir = state_dir.join("jobs");
        crate::daemon::create_private_dir(&dir)?;
        delete_staged(&dir);
        let disk = Arc::new(Disk::at(dir));
        let thread = std::thread::Builder::new()
            .name("job-records".into())
            .spawn({
                let disk = Arc::clone(&disk);
                move || while disk.write_waiting() {}
            })?;
        let writer = Writer {
            disk: Arc::clone(&disk),
            thread: Some(thread),
        };
        Ok(Self {
            disk,
            _writer: Arc::new(writer),
            #[cfg(test)]
            waits: Arc::default(),
        })
    }

    #[cfg(test)]
    pub(super) fn on_flush(&self, flushing: impl Fn() + Send + Sync + 'static) {
        *self.disk.flushing.lock().unwrap() = Some(Arc::new(flushing));
    }

    /// Has `record` written over its job's file.
    pub(in crate::app::daemon_host) fn change(&self, record: &JobRecord) {
        self.queue(&record.id, Some(Box::new(record.clone())));
    }

    /// [`Self::change`], and waits until the disk has it.
    pub(in crate::app::daemon_host) fn write(&self, record: &JobRecord) -> io::Result<()> {
        self.change(record);
        self.saved(&record.id)
    }

    /// Has `id`'s file deleted, if it has one, so a later daemon does not
    /// list the job.
    pub(in crate::app::daemon_host) fn remove(&self, id: &JobId) {
        self.queue(id, None);
    }

    fn queue(&self, id: &JobId, file: Option<Box<JobRecord>>) {
        let mut queue = self.disk.queue();
        queue.failed.remove(id);
        queue.waiting.insert(id.clone(), file);
        self.disk.moved.notify_all();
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
        let queue = in_place(|| {
            self.disk
                .settled(|queue| queue.waiting.contains_key(id) || queue.writing.contains_key(id))
        });
        match queue.failed.get(id) {
            Some(error) => Err(io::Error::new(error.kind(), error.to_string())),
            None => Ok(()),
        }
    }

    /// Waits until the disk has every change made so far, or failed to take it.
    pub(in crate::app::daemon_host) fn all_saved(&self) {
        in_place(|| {
            let busy = |queue: &Queue| !queue.waiting.is_empty() || !queue.writing.is_empty();
            drop(self.disk.settled(busy));
        });
    }

    /// From `until` on, no wait here waits for a flush: what is not on the disk
    /// by then is put in place without one. The next daemon finds it there, and
    /// only a machine that goes down right after loses it. A limit that already
    /// ran out stays, so the rest of the stop doesn't wait for that disk again.
    pub(in crate::app::daemon_host) fn limit_waits(&self, until: Instant) {
        let mut queue = self.disk.queue();
        if queue.until.is_none_or(|was| was > Instant::now()) {
            queue.until = Some(until);
        }
        drop(queue);
        self.disk.moved.notify_all();
    }

    /// Every record in the store, in no particular order.
    pub(in crate::app::daemon_host) fn load(&self) -> io::Result<Vec<JobRecord>> {
        self.all_saved();
        let mut records = Vec::new();
        for entry in fs::read_dir(&self.disk.dir)? {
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
                    tracing::warn!(path = %path.display(), %error, "skipping unreadable job record");
                }
            }
        }
        Ok(records)
    }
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
