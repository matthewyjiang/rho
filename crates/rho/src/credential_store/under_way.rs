//! What this process has under way in its credential stores, for a daemon
//! that exits past work that does not end. A read or a write can wait for as
//! long as a macOS keychain asks the user whether rho may. The exit gives up
//! the reads and says how many, but lets a write that began finish: one cut
//! short can lose a token its provider has already replaced, which signs the
//! user out.

use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, RecvTimeoutError},
        Arc, PoisonError, RwLock, TryLockError,
    },
    thread,
    time::Duration,
};

use rho_providers::credentials::{
    open_credential_store, CredentialResult, CredentialStore, CredentialStoreBackend,
};

static READS: AtomicUsize = AtomicUsize::new(0);
/// Each write holds it shared, and [`finish_writes`] alone.
static WRITES: RwLock<()> = RwLock::new(());

/// How often [`finish_writes`] asks whether to give up. It must see a new
/// daemon before anyone signed in through it, which takes a person seconds;
/// each look reads one small file.
const GIVE_UP_POLL: Duration = Duration::from_millis(100);

/// Opens `backend`, [`watched`], as this crate opens every store it keeps
/// credentials in.
pub(crate) fn open(backend: CredentialStoreBackend) -> CredentialResult<Arc<dyn CredentialStore>> {
    open_credential_store(backend).map(watched)
}

/// `store`, whose reads and writes are known here.
pub(crate) fn watched(store: Arc<dyn CredentialStore>) -> Arc<dyn CredentialStore> {
    Arc::new(Watched(store))
}

/// How many reads run now.
pub(crate) fn reads() -> usize {
    READS.load(Ordering::Relaxed)
}

/// Whether a write runs now.
pub(crate) fn writing() -> bool {
    matches!(WRITES.try_write(), Err(TryLockError::WouldBlock))
}

/// How [`finish_writes`] ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Writes {
    Finished,
    GivenUp,
}

/// Lets no credential write begin from now on, and waits for those under
/// way until they end or `give_up` says so. Calls `waiting` once if it
/// has to wait for any. For a process about to exit: nothing is saved after it.
pub(crate) fn finish_writes(waiting: impl FnOnce(), mut give_up: impl FnMut() -> bool) -> Writes {
    let (finished, finishes) = mpsc::channel();
    thread::spawn(move || {
        let _none_begins = WRITES.write().unwrap_or_else(PoisonError::into_inner);
        if finished.send(()).is_ok() {
            loop {
                thread::park();
            }
        }
    });
    let mut waiting = Some(waiting);
    loop {
        match finishes.recv_timeout(GIVE_UP_POLL) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => return Writes::Finished,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if give_up() {
            return Writes::GivenUp;
        }
        if let Some(waiting) = waiting.take() {
            waiting();
        }
    }
}

struct Watched(Arc<dyn CredentialStore>);

impl Watched {
    fn read<T>(&self, read: impl FnOnce(&dyn CredentialStore) -> T) -> T {
        struct Reading;
        impl Drop for Reading {
            fn drop(&mut self) {
                READS.fetch_sub(1, Ordering::Relaxed);
            }
        }
        READS.fetch_add(1, Ordering::Relaxed);
        let _reading = Reading;
        read(self.0.as_ref())
    }

    fn write<T>(&self, write: impl FnOnce(&dyn CredentialStore) -> T) -> T {
        let _writing = WRITES.read().unwrap_or_else(PoisonError::into_inner);
        write(self.0.as_ref())
    }
}

impl CredentialStore for Watched {
    fn renewal_gate(&self, account: &str) -> CredentialResult<super::RenewalGate> {
        let (gate, pinned) = self.0.renewal_gate(account)?;
        // The renewal task owns this pinned store through its save. Counting
        // that write again here would turn its deadline into an unbounded
        // wait. Ordinary sign-ins still go through Watched::write.
        Ok((gate, Some(pinned.unwrap_or_else(|| self.0.clone()))))
    }

    fn get_secret(&self, account: &str) -> CredentialResult<Option<String>> {
        self.read(|store| store.get_secret(account))
    }

    fn get_secret_fresh(&self, account: &str) -> CredentialResult<Option<String>> {
        self.read(|store| store.get_secret_fresh(account))
    }

    fn set_secret(&self, account: &str, secret: &str) -> CredentialResult<()> {
        self.write(|store| store.set_secret(account, secret))
    }

    fn delete_secret(&self, account: &str) -> CredentialResult<bool> {
        self.write(|store| store.delete_secret(account))
    }

    fn environment_variable(&self, name: &str) -> Option<String> {
        self.0.environment_variable(name)
    }

    fn environment(&self) -> Option<Vec<(String, String)>> {
        self.0.environment()
    }
}
