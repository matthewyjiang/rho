//! Writes the jobs' records off the registry's lock.
//!
//! [`RecordWriter::write`] and [`RecordWriter::remove`] only queue: they
//! touch memory, so the registry calls them under its lock, which orders the
//! changes of one job. A thread per changing job then puts its newest change
//! on disk. Each job has at most one change on its way to disk and at most
//! one queued behind it, which a newer one replaces, so an older record never
//! lands over a newer one, and nothing brings back the file of a removed job.
//! Changes of different jobs land side by side.
//!
//! Whoever may say that a change is saved waits for it first, holding no
//! lock that listing the jobs takes: [`RecordWriter::saved`].

use std::{
    collections::HashMap,
    future::Future,
    io,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
};

use tokio::sync::oneshot;

use super::{JobId, JobRecord, JobStore};

/// The store, with every change to it queued. Dropping it puts what is
/// queued on disk first.
pub(super) struct RecordWriter(Arc<Shared>);

struct Shared {
    store: JobStore,
    /// The jobs with a change queued or on its way to disk, each with a
    /// thread that sees to it. A leaf lock: nothing under it takes another or
    /// touches the disk.
    jobs: Mutex<HashMap<JobId, Pending>>,
    /// Woken after every change reached the disk or failed to.
    settled: Condvar,
}

#[derive(Default)]
struct Pending {
    queued: Option<(Change, Waiters)>,
    /// Who waits for the change on its way to disk; `None` with none.
    writing: Option<Waiters>,
}

type Waiter = oneshot::Sender<io::Result<()>>;
type Waiters = Vec<Waiter>;

/// What a job's file becomes.
enum Change {
    Write(Box<JobRecord>),
    Remove,
}

/// How the change a caller waits for ends; `None` with nothing to wait for.
/// Dropping it only stops waiting.
#[must_use = "the change may not be on disk until this resolves"]
pub(super) struct Saved(Option<oneshot::Receiver<io::Result<()>>>);

impl RecordWriter {
    pub(super) fn new(store: JobStore) -> Self {
        Self(Arc::new(Shared {
            store,
            jobs: Mutex::default(),
            settled: Condvar::new(),
        }))
    }

    /// Queues `record` as its job's file. A write that fails is logged, and
    /// the job's next change writes the file again.
    pub(super) fn write(&self, record: &JobRecord) {
        let change = Change::Write(Box::new(record.clone()));
        self.0.queue(record.id.clone(), change, /*waiter*/ None);
    }

    /// [`Self::write`], and how it ends. For a caller that acts on the error,
    /// which [`Self::saved`] misses once the write ended.
    pub(super) fn save(&self, record: &JobRecord) -> Saved {
        let (waiter, saved) = oneshot::channel();
        let change = Change::Write(Box::new(record.clone()));
        self.0.queue(record.id.clone(), change, Some(waiter));
        Saved(Some(saved))
    }

    /// [`Self::save`] for a job nobody knows yet.
    pub(super) fn save_new(&self, record: &JobRecord) -> (NewFile, Saved) {
        let saved = self.save(record);
        let file = NewFile(Some((record.id.clone(), Arc::clone(&self.0))));
        (file, saved)
    }

    /// Queues the removal of job `id`'s file. One that fails is logged.
    pub(super) fn remove(&self, id: &JobId) {
        self.0.queue(id.clone(), Change::Remove, /*waiter*/ None);
    }

    /// [`Self::remove`], and how it ends.
    pub(super) fn try_remove(&self, id: &JobId) -> Saved {
        let (waiter, removed) = oneshot::channel();
        self.0.queue(id.clone(), Change::Remove, Some(waiter));
        Saved(Some(removed))
    }

    /// [`Self::saved`], or `None` with nothing on its way.
    pub(super) fn on_its_way(&self, id: &JobId) -> Option<Saved> {
        let newest = self.0.lock().get_mut(id).and_then(Pending::watch)?;
        Some(Saved(Some(newest)))
    }

    /// How the newest change of job `id` queued so far ends, or that of a
    /// newer one that takes its place. Nothing to wait for, not even an
    /// error, once they all ended.
    pub(super) fn saved(&self, id: &JobId) -> Saved {
        Saved(self.0.lock().get_mut(id).and_then(Pending::watch))
    }

    /// Blocks until `saved` ends. For a caller that cannot await.
    pub(super) fn wait(&self, saved: Saved) -> io::Result<()> {
        let Some(mut saved) = saved.0 else {
            return Ok(());
        };
        self.0.block_until(|_| match saved.try_recv() {
            Ok(ended) => Some(ended),
            Err(oneshot::error::TryRecvError::Empty) => None,
            Err(oneshot::error::TryRecvError::Closed) => Some(Err(abandoned())),
        })
    }

    /// Blocks until nothing is queued or on its way.
    pub(super) fn flush_blocking(&self) {
        self.0.block_until(|jobs| jobs.is_empty().then_some(()));
    }

    /// Resolves once every change queued so far ended.
    pub(super) fn flush(&self) -> impl Future<Output = ()> + Send + 'static {
        let queued: Vec<_> = (self.0.lock().values_mut())
            .map(|pending| Saved(pending.watch()))
            .collect();
        async move {
            for saved in queued {
                // Logged where it was written.
                let _ = saved.result().await;
            }
        }
    }
}

impl Drop for RecordWriter {
    fn drop(&mut self) {
        self.flush_blocking();
    }
}

/// A new job's file, removed when this drops before [`Self::keep`].
pub(super) struct NewFile(Option<(JobId, Arc<Shared>)>);

impl NewFile {
    pub(super) fn keep(mut self) {
        self.0 = None;
    }
}

impl Drop for NewFile {
    fn drop(&mut self) {
        if let Some((id, writer)) = self.0.take() {
            writer.queue(id, Change::Remove, /*waiter*/ None);
        }
    }
}

impl Saved {
    /// Nothing to wait for.
    pub(super) fn nothing() -> Self {
        Self(None)
    }

    pub(super) async fn result(self) -> io::Result<()> {
        match self.0 {
            None => Ok(()),
            Some(saved) => saved.await.unwrap_or_else(|_| Err(abandoned())),
        }
    }
}

/// The error of a change whose thread went away before it ended.
fn abandoned() -> io::Error {
    io::Error::other("the job record's writer stopped")
}

impl Pending {
    /// Waits for the newest change.
    fn watch(&mut self) -> Option<oneshot::Receiver<io::Result<()>>> {
        let queued = self.queued.as_mut().map(|(_, waiters)| waiters);
        let (waiter, saved) = oneshot::channel();
        queued.or(self.writing.as_mut())?.push(waiter);
        Some(saved)
    }
}

impl Shared {
    fn queue(self: &Arc<Self>, id: JobId, change: Change, waiter: Option<Waiter>) {
        {
            let mut jobs = self.lock();
            let known = jobs.contains_key(&id);
            let pending = jobs.entry(id.clone()).or_default();
            // Who waited for a change that never was written waits for the
            // one in its place.
            let waiters = pending.queued.take().map(|(_, waiters)| waiters);
            let waiters = waiters.into_iter().flatten().chain(waiter).collect();
            pending.queued = Some((change, waiters));
            if known {
                return;
            }
        }
        let (shared, job) = (Arc::clone(self), id.clone());
        let thread = std::thread::Builder::new()
            .name("job-record".into())
            .spawn(move || shared.write_out(&job));
        if thread.is_err() {
            self.write_out(&id);
        }
    }

    /// Puts job `id`'s changes on disk until none is queued.
    fn write_out(&self, id: &JobId) {
        while let Some(change) = self.next(id) {
            let ended = match &change {
                Change::Write(record) => self.store.write(record).inspect_err(|error| {
                    tracing::error!(job = %id, state = %record.state, %error, "could not write job record");
                }),
                Change::Remove => self.store.remove(id).inspect_err(|error| {
                    tracing::error!(job = %id, %error, "could not delete job record");
                }),
            };
            let mut jobs = self.lock();
            let written = jobs.get_mut(id).and_then(|pending| pending.writing.take());
            for waiter in written.into_iter().flatten() {
                // One that stopped waiting is not told.
                let _ = waiter.send(match &ended {
                    Ok(()) => Ok(()),
                    Err(error) => Err(io::Error::new(error.kind(), error.to_string())),
                });
            }
        }
    }

    /// Job `id`'s queued change, now on its way to disk. With none, the job
    /// leaves the queue, and its next change starts another thread.
    fn next(&self, id: &JobId) -> Option<Change> {
        let mut jobs = self.lock();
        // Under the lock, so nobody checks and then sleeps through it.
        self.settled.notify_all();
        let pending = jobs.get_mut(id)?;
        let Some((change, waiters)) = pending.queued.take() else {
            jobs.remove(id);
            return None;
        };
        pending.writing = Some(waiters);
        Some(change)
    }

    /// Blocks this thread until `ended` says how, looking after every change.
    /// Lets a runtime worker's other tasks move to another thread first.
    fn block_until<T>(&self, mut ended: impl FnMut(&HashMap<JobId, Pending>) -> Option<T>) -> T {
        crate::blocking::in_place(|| {
            let mut jobs = self.lock();
            loop {
                if let Some(ended) = ended(&jobs) {
                    return ended;
                }
                jobs = (self.settled.wait(jobs)).unwrap_or_else(PoisonError::into_inner);
            }
        })
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<JobId, Pending>> {
        // No step under the lock can panic halfway.
        self.jobs.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
#[path = "writer_tests.rs"]
mod tests;
