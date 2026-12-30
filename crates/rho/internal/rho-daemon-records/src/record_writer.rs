//! The thread that writes a directory of record files: a change is queued, so
//! no lock is held for the disk. Who promises that one is saved waits for it
//! with [`RecordWriter::saved`].
//!
//! Each file is replaced atomically (a temp file in the same directory, then
//! a rename) and flushed, so a reader never sees a torn record.

use std::{
    collections::BTreeMap,
    fs, io,
    panic::{catch_unwind, AssertUnwindSafe},
    path::{Path, PathBuf},
    sync::{mpsc, Arc, Condvar, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use crate::in_place;
use rho_atomic_file::{is_staged, StagedAccess, StagedFile, WriteDurability};

/// The record files of one directory, and the thread that writes them.
#[derive(Clone)]
pub struct RecordWriter {
    disk: Arc<Disk>,
    _writer: Arc<Writer>,
}

/// Runs before each flush of a record's file.
#[cfg(feature = "test-support")]
type OnFlush = Arc<dyn Fn() + Send + Sync>;

/// How many files are flushed side by side. A disk takes such flushes about
/// as fast as one, and a stop writes a record for each turn under way.
const FLUSHES: usize = 64;

/// How long a wait past the stop's limit goes on: a disk that takes not even
/// writes without a flush by then hangs, and only exiting is left.
//
// Tripwire: such writes wait for no device.
const HANGS_AFTER: Duration = Duration::from_secs(1);

/// The thread that writes, which ends once it wrote all that was queued.
struct Writer {
    disk: Arc<Disk>,
    thread: Option<std::thread::JoinHandle<()>>,
}

struct Disk {
    dir: PathBuf,
    /// What the files hold, as the log and the thread are named.
    what: &'static str,
    queue: Mutex<Queue>,
    moved: Condvar,
    /// Held while files are put in place, and before `queue` where both are.
    placing: Mutex<()>,
    #[cfg(feature = "test-support")]
    flushing: Mutex<Option<OnFlush>>,
    /// Whether the disk takes no write, and told once it does again.
    #[cfg(feature = "test-support")]
    stuck: (Mutex<bool>, Condvar),
}

/// Makes what a file is to hold, on the thread that writes: from a copy, so
/// that it is what stood as it was queued.
type Contents = Arc<dyn Fn() -> io::Result<Vec<u8>> + Send + Sync>;

/// What each file is to hold, by name, or `None` for no file. The last change
/// of a file replaces one still waiting, so none lands over a newer one.
type Files = BTreeMap<String, Option<Contents>>;

#[derive(Default)]
struct Queue {
    waiting: Files,
    writing: Arc<Files>,
    /// The files whose last write failed. Their next change writes them again.
    failed: BTreeMap<String, io::Error>,
    closed: bool,
    /// When the daemon's stop gives up waiting for flushes.
    until: Option<Instant>,
    /// A stop ran out of time and puts the files in place without a flush, so
    /// the writer puts no older one over them.
    unflushed: bool,
    /// That didn't end within [`HANGS_AFTER`], so nobody waits any more.
    hangs: bool,
}

impl RecordWriter {
    /// The writer of the files in `dir`, created private. `what` names them in
    /// the log, and the thread, in at most 15 bytes.
    pub fn open(dir: PathBuf, what: &'static str) -> io::Result<Self> {
        rho_atomic_file::create_private_dir(&dir)?;
        delete_staged(&dir);
        let disk = Arc::new(Disk::at(dir, what));
        let thread = std::thread::Builder::new().name(what.into()).spawn({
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
        })
    }

    pub fn dir(&self) -> &Path {
        &self.disk.dir
    }

    /// Has file `name` hold `contents`, or deletes it with none. Call under
    /// the lock what it holds is read under, so changes queue in their order.
    pub fn queue(&self, name: String, contents: Option<Contents>) {
        let mut queue = self.disk.queue();
        queue.failed.remove(&name);
        queue.waiting.insert(name, contents);
        self.disk.moved.notify_all();
    }

    /// Waits until the disk has the last change of file `name`. Call without a
    /// lock that others need.
    ///
    /// # Errors
    ///
    /// When that write failed, or hangs past the stop's limit.
    pub fn saved(&self, name: &str) -> io::Result<()> {
        let busy =
            |queue: &Queue| queue.waiting.contains_key(name) || queue.writing.contains_key(name);
        let queue = in_place(|| self.disk.settled(busy));
        if busy(&queue) {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "the disk hangs"));
        }
        match queue.failed.get(name) {
            Some(error) => Err(io::Error::new(error.kind(), error.to_string())),
            None => Ok(()),
        }
    }

    /// Waits until the disk has every change made so far, or failed to take it.
    pub fn all_saved(&self) {
        in_place(|| {
            let busy = |queue: &Queue| !queue.waiting.is_empty() || !queue.writing.is_empty();
            drop(self.disk.settled(busy));
        });
    }

    /// As [`Self::all_saved`], for what the next daemon can't do without: with
    /// a disk that takes no write at all, this waits until it does, also past
    /// the stop's limit.
    pub fn all_placed(&self) {
        let busy = |queue: &Queue| !queue.waiting.is_empty() || !queue.writing.is_empty();
        in_place(|| {
            let hangs = busy(&self.disk.settled(busy));
            if hangs {
                #[cfg(feature = "test-support")]
                self.disk.set_stuck(false);
                self.disk.put_unflushed();
            }
        });
    }

    /// From `until` on, no wait here waits for a flush: what is not on the disk
    /// by then is put in place without one. The next daemon finds it there, and
    /// only a machine that goes down right after loses it. If the disk takes no
    /// write at all, waits end after a short grace period, except for
    /// [`Self::all_placed`]. A limit that already ran
    /// out stays, so the rest of the stop doesn't wait for that disk again.
    pub fn limit_waits(&self, until: Instant) {
        let mut queue = self.disk.queue();
        if queue.until.is_none_or(|was| was > Instant::now()) {
            queue.until = Some(until);
        }
        drop(queue);
        self.disk.moved.notify_all();
    }

    #[cfg(feature = "test-support")]
    pub fn is_alive_probe(&self) -> impl Fn() -> bool + use<> {
        let disk = Arc::downgrade(&self.disk);
        move || disk.strong_count() > 0
    }

    #[cfg(feature = "test-support")]
    pub fn on_flush(&self, flushing: impl Fn() + Send + Sync + 'static) {
        *self.disk.flushing.lock().unwrap() = Some(Arc::new(flushing));
    }

    /// From now on the disk takes no write, flushed or not, until
    /// [`Self::all_placed`] waits for it past the point where others give up.
    #[cfg(feature = "test-support")]
    pub fn take_no_write(&self) {
        self.disk.set_stuck(true);
    }

    /// From now on nothing is written until [`Self::write_queued`], as with a
    /// disk that hangs. Clones made before go on.
    #[cfg(feature = "test-support")]
    pub fn hang(&mut self) {
        self.disk = Arc::new(Disk::at(self.disk.dir.clone(), self.disk.what));
    }

    #[cfg(feature = "test-support")]
    pub fn is_queued(&self, name: &str) -> bool {
        self.disk.queue().waiting.contains_key(name)
    }

    #[cfg(feature = "test-support")]
    pub fn write_queued(&self) {
        while self.disk.write_waiting() && !self.disk.queue().waiting.is_empty() {}
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        let mut queue = self.disk.queue();
        queue.closed = true;
        // One that a stop did not wait for may hang in a flush.
        let is_done = queue.unflushed;
        drop(queue);
        self.disk.moved.notify_all();
        if let Some(thread) = self.thread.take().filter(|_| !is_done) {
            let _ = thread.join();
        }
    }
}

impl Disk {
    fn at(dir: PathBuf, what: &'static str) -> Self {
        Self {
            dir,
            what,
            queue: Mutex::default(),
            moved: Condvar::new(),
            placing: Mutex::default(),
            #[cfg(feature = "test-support")]
            flushing: Mutex::default(),
            #[cfg(feature = "test-support")]
            stuck: Default::default(),
        }
    }

    #[cfg(feature = "test-support")]
    fn set_stuck(&self, stuck: bool) {
        *self.stuck.0.lock().unwrap() = stuck;
        self.stuck.1.notify_all();
    }

    fn placing(&self) -> MutexGuard<'_, ()> {
        self.placing.lock().unwrap_or_else(PoisonError::into_inner)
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
    /// it so as the stop's time ran out. Still `busy` if the disk hangs.
    fn settled(self: &Arc<Self>, busy: impl Fn(&Queue) -> bool) -> MutexGuard<'_, Queue> {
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
                    if queue.hangs {
                        return queue;
                    }
                    drop(queue);
                    let (done, is_done) = mpsc::channel();
                    let disk = Arc::clone(self);
                    std::thread::spawn(move || {
                        disk.put_unflushed();
                        let _ = done.send(());
                    });
                    let hangs = is_done.recv_timeout(HANGS_AFTER).is_err();
                    let mut queue = self.queue();
                    queue.hangs |= hangs;
                    queue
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
        let _placing = self.placing();
        let mut queue = self.queue();
        let was_told = std::mem::replace(&mut queue.unflushed, true);
        let mut files = Files::clone(&queue.writing);
        files.append(&mut queue.waiting);
        let files = Arc::new(files);
        // Whoever waits for one of them goes on doing so.
        queue.writing = Arc::clone(&files);
        drop(queue);
        // Everyone who waited gets here.
        if !was_told {
            tracing::warn!(
                target: "rho_coding_agent::app::record_writer",
                what = self.what,
                files = files.len(),
                "the disk is slow; stopping without waiting until it has these records"
            );
        }
        for (name, contents) in &*files {
            let staged = self.stage(name, contents.as_ref(), WriteDurability::Replaceable);
            if let Err(error) = staged.and_then(|staged| self.place(name, staged)) {
                tracing::error!(
                    target: "rho_coding_agent::app::record_writer",
                    what = self.what, %name, %error, "could not save a record"
                );
                let mut queue = self.queue();
                if !queue.waiting.contains_key(name) {
                    queue.failed.insert(name.clone(), error);
                }
            }
        }
        let mut queue = self.queue();
        queue.writing = Arc::default();
        // The disk took them, so what is queued from here on is waited for.
        queue.hangs = false;
        drop(queue);
        self.moved.notify_all();
    }

    /// Writes all that waits, once something does. `false` once the store
    /// closed and nothing is left, or a stop no longer waits for this.
    fn write_waiting(&self) -> bool {
        let files = {
            let mut queue = self.wait_while(|queue| queue.waiting.is_empty() && !queue.closed);
            if queue.unflushed {
                return false;
            }
            queue.writing = Arc::new(std::mem::take(&mut queue.waiting));
            Arc::clone(&queue.writing)
        };
        let staged = self.stage_all(&files);
        let mut failed = Vec::new();
        {
            let _placing = self.placing();
            if self.queue().unflushed {
                return false;
            }
            for (name, staged) in staged {
                if let Err(error) = staged.and_then(|staged| self.place(name, staged)) {
                    failed.push((name.clone(), error));
                }
            }
        }
        // One flush for all of them. The renames are lost together without it.
        if let Err(error) = rho_atomic_file::sync_dir(&self.dir) {
            let error = |name: &String| {
                (
                    name.clone(),
                    io::Error::new(error.kind(), error.to_string()),
                )
            };
            failed.extend(files.keys().map(error));
        }
        for (name, error) in &failed {
            tracing::error!(
                target: "rho_coding_agent::app::record_writer",
                what = self.what, %name, %error, "could not save a record"
            );
        }
        let mut queue = self.queue();
        if queue.unflushed {
            return false;
        }
        queue.writing = Arc::default();
        for (name, error) in failed {
            if !queue.waiting.contains_key(&name) {
                queue.failed.insert(name, error);
            }
        }
        self.moved.notify_all();
        !(queue.closed && queue.waiting.is_empty())
    }

    /// Stages and flushes `files`, up to [`FLUSHES`] side by side.
    fn stage_all<'a>(&self, files: &'a Files) -> Vec<(&'a String, io::Result<Option<StagedFile>>)> {
        let next = Mutex::new(files.iter());
        let stage = || {
            let mut staged = Vec::new();
            loop {
                let file = next.lock().unwrap_or_else(PoisonError::into_inner).next();
                let Some((name, contents)) = file else {
                    return staged;
                };
                // A panic would end the writer, and every wait would then hang.
                let write = AssertUnwindSafe(|| {
                    self.stage(name, contents.as_ref(), WriteDurability::Durable)
                });
                let written = catch_unwind(write)
                    .unwrap_or_else(|_| Err(io::Error::other("the write panicked")));
                staged.push((name, written));
            }
        };
        std::thread::scope(|scope| {
            // With fewer threads than asked for, the others take more files.
            let others: Vec<_> = (1..files.len().min(FLUSHES))
                .map_while(|_| {
                    let thread = std::thread::Builder::new().name(self.what.into());
                    thread.spawn_scoped(scope, stage).ok()
                })
                .collect();
            let mut staged = stage();
            staged.extend(others.into_iter().filter_map(|it| it.join().ok()).flatten());
            staged
        })
    }

    /// A temp file of `contents` for [`Self::place`], or `None` for no file.
    /// Flushed unless `durability` says otherwise: a later daemon trusts the
    /// record to say what this one ran.
    fn stage(
        &self,
        name: &str,
        contents: Option<&Contents>,
        durability: WriteDurability,
    ) -> io::Result<Option<StagedFile>> {
        let Some(contents) = contents else {
            return Ok(None);
        };
        #[cfg(feature = "test-support")]
        drop(
            self.stuck
                .1
                .wait_while(self.stuck.0.lock().unwrap(), |stuck| *stuck),
        );
        #[cfg(feature = "test-support")]
        if let WriteDurability::Durable = durability {
            let flushing = self.flushing.lock().unwrap().clone();
            if let Some(flushing) = flushing {
                flushing();
            }
        }
        let contents = contents()?;
        fs::create_dir_all(&self.dir)?;
        StagedFile::beside(
            &self.dir.join(name),
            &contents,
            StagedAccess::Private,
            durability,
        )
        .map(Some)
    }

    /// Replaces file `name` by `staged`, or deletes it without one. The caller
    /// flushes the directory.
    fn place(&self, name: &str, staged: Option<StagedFile>) -> io::Result<()> {
        let path = self.dir.join(name);
        match staged {
            Some(staged) => staged.rename_over(&path),
            None => match fs::remove_file(path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            },
        }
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
            tracing::warn!(
                target: "rho_coding_agent::app::record_writer",
                path = %path.display(), %error, "could not delete what a cut off write of a record left"
            );
        }
    }
}

#[cfg(test)]
#[path = "record_writer_tests.rs"]
mod tests;
