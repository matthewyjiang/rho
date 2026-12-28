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
    collections::BTreeMap,
    fs, io,
    panic::{catch_unwind, AssertUnwindSafe},
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    time::Instant,
};

use super::{JobId, JobRecord};
use crate::blocking::in_place;
use crate::config_writer::{is_staged, StagedAccess, StagedFile, WriteDurability};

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

/// Runs before each flush of a record's file.
#[cfg(test)]
pub(super) type OnFlush = Arc<dyn Fn() + Send + Sync>;

/// How many files are flushed side by side. A disk takes such flushes about
/// as fast as one, and a stop writes a record for each turn under way.
const FLUSHES: usize = 64;

/// The thread that writes, which ends once it wrote all that was queued.
struct Writer {
    disk: Arc<Disk>,
    thread: Option<std::thread::JoinHandle<()>>,
}

struct Disk {
    dir: PathBuf,
    queue: Mutex<Queue>,
    moved: Condvar,
    /// Held while files are put in place, and before `queue` where both are.
    /// `true` once a stop ran out of time and put them there itself, so that
    /// the writer puts no older one over them.
    unflushed: Mutex<bool>,
    #[cfg(test)]
    flushing: Mutex<Option<OnFlush>>,
}

/// What a job's file is to hold: its record, or `None` for no file. The last
/// change of a job replaces one still waiting, so none lands over a newer one.
type Files = BTreeMap<JobId, Option<Box<JobRecord>>>;

#[derive(Default)]
struct Queue {
    waiting: Files,
    writing: Arc<Files>,
    /// The jobs whose last write failed. Their next change writes them again.
    failed: BTreeMap<JobId, io::Error>,
    closed: bool,
    /// When the daemon's stop gives up waiting for flushes.
    until: Option<Instant>,
}

/// The suffix of a record file. The atomic writer's temp files end in
/// `.tmp`, so a crash mid-write leaves nothing the loader reads.
const RECORD_SUFFIX: &str = ".json";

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

impl Drop for Writer {
    fn drop(&mut self) {
        self.disk.queue().closed = true;
        self.disk.moved.notify_all();
        // One that a stop did not wait for may hang in a flush.
        let is_done = *self.disk.unflushed();
        if let Some(thread) = self.thread.take().filter(|_| !is_done) {
            let _ = thread.join();
        }
    }
}

impl Disk {
    fn at(dir: PathBuf) -> Self {
        Self {
            dir,
            queue: Mutex::default(),
            moved: Condvar::new(),
            unflushed: Mutex::default(),
            #[cfg(test)]
            flushing: Mutex::default(),
        }
    }

    fn unflushed(&self) -> MutexGuard<'_, bool> {
        self.unflushed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait_while(&self, busy: impl Fn(&Queue) -> bool) -> MutexGuard<'_, Queue> {
        self.moved
            .wait_while(self.queue(), |queue| busy(queue))
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The queue once it is not `busy`, or once [`Self::put_unflushed`] made
    /// it so as the stop's time ran out.
    fn settled(&self, busy: impl Fn(&Queue) -> bool) -> MutexGuard<'_, Queue> {
        let mut queue = self.queue();
        while busy(&queue) {
            let left = queue
                .until
                .map(|until| until.saturating_duration_since(Instant::now()));
            queue = match left {
                None => self
                    .moved
                    .wait(queue)
                    .unwrap_or_else(PoisonError::into_inner),
                Some(left) if left.is_zero() => {
                    drop(queue);
                    self.put_unflushed();
                    self.queue()
                }
                Some(left) => {
                    self.moved
                        .wait_timeout(queue, left)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0
                }
            };
        }
        queue
    }

    /// Puts all that is not on the disk in place without a flush.
    fn put_unflushed(&self) {
        let mut unflushed = self.unflushed();
        *unflushed = true;
        let mut queue = self.queue();
        let writing = std::mem::take(&mut queue.writing);
        let mut files = Files::clone(&writing);
        files.append(&mut queue.waiting);
        tracing::warn!(
            jobs = files.len(),
            "the disk is slow; stopping without waiting until it has these job records"
        );
        for (id, record) in files {
            let staged = self.stage(&id, record.as_deref(), WriteDurability::Replaceable);
            if let Err(error) = staged.and_then(|staged| self.place(&id, staged)) {
                tracing::error!(job = %id, %error, "could not save job record");
                queue.failed.insert(id, error);
            }
        }
        self.moved.notify_all();
    }

    /// Writes all that waits, once something does. `false` once the store
    /// closed and nothing is left, or a stop no longer waits for this.
    fn write_waiting(&self) -> bool {
        let files = {
            let mut queue = self.wait_while(|queue| queue.waiting.is_empty() && !queue.closed);
            queue.writing = Arc::new(std::mem::take(&mut queue.waiting));
            Arc::clone(&queue.writing)
        };
        let staged = self.stage_all(&files);
        let mut failed = Vec::new();
        {
            let unflushed = self.unflushed();
            if *unflushed {
                return false;
            }
            for (id, staged) in staged {
                if let Err(error) = staged.and_then(|staged| self.place(id, staged)) {
                    failed.push((id.clone(), error));
                }
            }
        }
        // One flush for all of them. The renames are lost together without it.
        if let Err(error) = crate::daemon::sync_dir(&self.dir) {
            let error = |id: &JobId| (id.clone(), io::Error::new(error.kind(), error.to_string()));
            failed.extend(files.keys().map(error));
        }
        for (job, error) in &failed {
            tracing::error!(%job, %error, "could not save job record");
        }
        let mut queue = self.queue();
        queue.writing = Arc::default();
        for (id, error) in failed {
            if !queue.waiting.contains_key(&id) {
                queue.failed.insert(id, error);
            }
        }
        self.moved.notify_all();
        !(queue.closed && queue.waiting.is_empty())
    }

    /// Stages and flushes `files`, up to [`FLUSHES`] side by side.
    fn stage_all<'a>(&self, files: &'a Files) -> Vec<(&'a JobId, io::Result<Option<StagedFile>>)> {
        let next = Mutex::new(files.iter());
        let stage = || {
            let mut staged = Vec::new();
            loop {
                let file = next.lock().unwrap_or_else(PoisonError::into_inner).next();
                let Some((id, record)) = file else {
                    return staged;
                };
                // A panic would end the writer, and every wait would then hang.
                let write = AssertUnwindSafe(|| {
                    self.stage(id, record.as_deref(), WriteDurability::Durable)
                });
                let written = catch_unwind(write)
                    .unwrap_or_else(|_| Err(io::Error::other("the write panicked")));
                staged.push((id, written));
            }
        };
        std::thread::scope(|scope| {
            // With fewer threads than asked for, the others take more files.
            let others: Vec<_> = (1..files.len().min(FLUSHES))
                .map_while(|_| {
                    let thread = std::thread::Builder::new().name("job-records".into());
                    thread.spawn_scoped(scope, stage).ok()
                })
                .collect();
            let mut staged = stage();
            staged.extend(others.into_iter().filter_map(|it| it.join().ok()).flatten());
            staged
        })
    }

    /// A temp file of `record` for [`Self::place`], or `None` for no record.
    /// Flushed unless `durability` says otherwise: a later daemon trusts the
    /// record to say what this one ran.
    fn stage(
        &self,
        id: &JobId,
        record: Option<&JobRecord>,
        durability: WriteDurability,
    ) -> io::Result<Option<StagedFile>> {
        let Some(record) = record else {
            return Ok(None);
        };
        #[cfg(test)]
        if let WriteDurability::Durable = durability {
            let flushing = self.flushing.lock().unwrap().clone();
            if let Some(flushing) = flushing {
                flushing();
            }
        }
        let mut contents = serde_json::to_vec_pretty(record)?;
        contents.push(b'\n');
        fs::create_dir_all(&self.dir)?;
        let path = self.path_of(id);
        StagedFile::beside(&path, &contents, StagedAccess::Private, durability).map(Some)
    }

    /// Replaces `id`'s file by `staged`, or deletes it without one. The caller
    /// flushes the directory.
    fn place(&self, id: &JobId, staged: Option<StagedFile>) -> io::Result<()> {
        let path = self.path_of(id);
        match staged {
            Some(staged) => staged.rename_over(&path),
            None => match fs::remove_file(path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            },
        }
    }

    fn path_of(&self, id: &JobId) -> PathBuf {
        self.dir.join(format!("{}{RECORD_SUFFIX}", id.as_str()))
    }
}

/// Deletes what a write that was cut off left in `dir`: it may hold the text
/// of a session deleted since. One that can't be deleted is logged, as the
/// daemon is to start all the same.
fn delete_staged(dir: &Path) {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    for path in entries.map(|entry| entry.path()) {
        if !is_staged(&path) {
            continue;
        }
        if let Err(error) = fs::remove_file(&path) {
            tracing::warn!(path = %path.display(), %error, "could not delete what a cut off write of a job record left");
        }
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
