//! The thread that writes the job records, and what it is to write.

use std::{
    collections::BTreeMap,
    fs, io,
    panic::{catch_unwind, AssertUnwindSafe},
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    time::Instant,
};

use super::{store::RECORD_SUFFIX, JobId, JobRecord};
use crate::config_writer::{is_staged, StagedAccess, StagedFile, WriteDurability};

/// Runs before each flush of a record's file.
#[cfg(test)]
pub(super) type OnFlush = Arc<dyn Fn() + Send + Sync>;

/// How many files are flushed side by side. A disk takes such flushes about
/// as fast as one, and a stop writes a record for each turn under way.
const FLUSHES: usize = 64;

/// The thread that writes, which ends once it wrote all that was queued.
pub(super) struct Writer {
    pub(super) disk: Arc<Disk>,
    pub(super) thread: Option<std::thread::JoinHandle<()>>,
}

pub(super) struct Disk {
    pub(super) dir: PathBuf,
    queue: Mutex<Queue>,
    pub(super) moved: Condvar,
    /// Held while files are put in place, and before `queue` where both are.
    /// `true` once a stop ran out of time and put them there itself, so that
    /// the writer puts no older one over them.
    unflushed: Mutex<bool>,
    #[cfg(test)]
    pub(super) flushing: Mutex<Option<OnFlush>>,
}

/// What a job's file is to hold: its record, or `None` for no file. The last
/// change of a job replaces one still waiting, so none lands over a newer one.
pub(super) type Files = BTreeMap<JobId, Option<Box<JobRecord>>>;

#[derive(Default)]
pub(super) struct Queue {
    pub(super) waiting: Files,
    pub(super) writing: Arc<Files>,
    /// The jobs whose last write failed. Their next change writes them again.
    pub(super) failed: BTreeMap<JobId, io::Error>,
    closed: bool,
    /// When the daemon's stop gives up waiting for flushes.
    pub(super) until: Option<Instant>,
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
    pub(super) fn at(dir: PathBuf) -> Self {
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

    pub(super) fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait_while(&self, busy: impl Fn(&Queue) -> bool) -> MutexGuard<'_, Queue> {
        self.moved
            .wait_while(self.queue(), |queue| busy(queue))
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The queue once it is not `busy`, or once [`Self::put_unflushed`] made
    /// it so as the stop's time ran out.
    pub(super) fn settled(&self, busy: impl Fn(&Queue) -> bool) -> MutexGuard<'_, Queue> {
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
    pub(super) fn write_waiting(&self) -> bool {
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
pub(super) fn delete_staged(dir: &Path) {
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
