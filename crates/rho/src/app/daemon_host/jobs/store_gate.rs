//! A store whose disk a test slows down or breaks.

use std::{
    io,
    sync::{Arc, Condvar, Mutex, PoisonError},
    time::Duration,
};

use tokio::sync::watch;

use super::{JobId, JobStore};

/// What every write and removal of a gated store passes before it touches
/// the disk.
pub(in crate::app::daemon_host) struct StoreGate {
    disk: Mutex<Disk>,
    changed: Condvar,
    /// The jobs whose change reached the gate, in order.
    arrived: watch::Sender<Vec<JobId>>,
    /// How many removals reached the gate.
    removals: watch::Sender<usize>,
}

enum Disk {
    Works,
    /// Changes of this job wait, or of every job with `None`.
    Hangs(Option<JobId>),
    Fails,
    /// Removals wait; writes go through.
    HangsRemovals,
    /// The next change fails, those after it don't.
    FailsOnce,
}

/// A disk that hangs until this drops. Declare it after the registry, whose
/// drop waits for the disk.
pub(in crate::app::daemon_host) struct Hanging(Arc<StoreGate>);

impl Drop for Hanging {
    fn drop(&mut self) {
        self.0.set(Disk::Works);
    }
}

/// Bounds the wait on an explicit signal; never the way a test syncs.
const TEST_BUDGET: Duration = Duration::from_secs(10);

impl StoreGate {
    /// A gate that lets everything through, before `store`.
    pub(in crate::app::daemon_host) fn before(store: JobStore) -> (Arc<Self>, JobStore) {
        let gate = Arc::new(Self {
            disk: Mutex::new(Disk::Works),
            changed: Condvar::new(),
            arrived: watch::Sender::default(),
            removals: watch::Sender::default(),
        });
        let store = store.behind(Arc::clone(&gate));
        (gate, store)
    }

    fn set(&self, disk: Disk) {
        *self.disk.lock().unwrap_or_else(PoisonError::into_inner) = disk;
        self.changed.notify_all();
    }

    /// Hangs the changes of job `id`, or of every job. Forgets what arrived.
    pub(in crate::app::daemon_host) fn hang(self: &Arc<Self>, id: Option<&JobId>) -> Hanging {
        self.arrived.send_replace(Vec::new());
        self.set(Disk::Hangs(id.cloned()));
        Hanging(Arc::clone(self))
    }

    pub(in crate::app::daemon_host) fn hang_removals(&self) {
        self.set(Disk::HangsRemovals);
    }

    /// Resolves once a removal is at the gate.
    pub(in crate::app::daemon_host) async fn reached_by_a_removal(&self) {
        let mut removals = self.removals.subscribe();
        tokio::time::timeout(TEST_BUDGET, removals.wait_for(|removals| *removals > 0))
            .await
            .expect("the removal goes to disk")
            .unwrap();
    }

    pub(in crate::app::daemon_host) fn fail(&self) {
        self.set(Disk::Fails);
    }

    pub(in crate::app::daemon_host) fn fail_once(&self) {
        self.set(Disk::FailsOnce);
    }

    pub(in crate::app::daemon_host) fn mend(&self) {
        self.set(Disk::Works);
    }

    pub(in crate::app::daemon_host) fn arrivals(&self) -> Vec<JobId> {
        self.arrived.borrow().clone()
    }

    /// Resolves once a change of job `id` is at the gate.
    pub(in crate::app::daemon_host) async fn reached_by(&self, id: &JobId) {
        let mut arrived = self.arrived.subscribe();
        let reached = arrived.wait_for(|arrived| arrived.contains(id));
        tokio::time::timeout(TEST_BUDGET, reached)
            .await
            .expect("the change goes to disk")
            .unwrap();
    }

    pub(super) fn pass_removal(&self, id: &JobId) -> io::Result<()> {
        self.removals.send_modify(|removals| *removals += 1);
        let disk = self.disk.lock().unwrap_or_else(PoisonError::into_inner);
        let hangs = |disk: &mut Disk| matches!(disk, Disk::HangsRemovals);
        let waited = self.changed.wait_while(disk, hangs);
        drop(waited.unwrap_or_else(PoisonError::into_inner));
        self.pass(id)
    }

    pub(super) fn pass(&self, id: &JobId) -> io::Result<()> {
        self.arrived.send_modify(|arrived| arrived.push(id.clone()));
        let mut disk = self.disk.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            match &*disk {
                Disk::Works | Disk::HangsRemovals => return Ok(()),
                Disk::Fails => return Err(io::Error::other("the disk is broken")),
                Disk::FailsOnce => {
                    *disk = Disk::Works;
                    return Err(io::Error::other("the disk failed once"));
                }
                Disk::Hangs(only) if only.as_ref().is_some_and(|only| only != id) => return Ok(()),
                Disk::Hangs(_) => {
                    disk = self
                        .changed
                        .wait(disk)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            }
        }
    }
}
