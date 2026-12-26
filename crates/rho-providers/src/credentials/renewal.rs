use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex, Weak},
};

use super::{
    process_lock::{Lease, LockPath, RETRY},
    CredentialError, CredentialResult, CredentialStore,
};
use crate::auth::renewal::RENEWAL_TIMEOUT;

type Lock = tokio::sync::Mutex<()>;
pub(crate) type RenewalGate = (Arc<Lock>, Option<Arc<dyn CredentialStore>>);

#[derive(Eq, Hash, PartialEq)]
pub(super) enum StoreKey {
    Os,
    File(PathBuf),
    Instance(usize),
}

pub(super) fn gate(store: StoreKey, account: &str) -> RenewalGate {
    type Gates = HashMap<(StoreKey, String), Weak<Lock>>;
    static GATES: LazyLock<Mutex<Gates>> = LazyLock::new(Mutex::default);
    let mut gates = GATES.lock().unwrap_or_else(|err| err.into_inner());
    gates.retain(|_, lock| lock.strong_count() != 0);
    let slot = gates.entry((store, account.to_owned())).or_default();
    let lock = slot.upgrade().unwrap_or_else(|| {
        let lock = Arc::new(Lock::new(()));
        *slot = Arc::downgrade(&lock);
        lock
    });
    (lock, None)
}

// The synchronous trait also serves usage checks on blocking threads. A
// provider can instead defer the wait until it holds the async mutex.
tokio::task_local! { static DEFER: std::cell::OnceCell<Arc<Pending>>; }

pub(crate) struct Pending {
    pub(crate) path: LockPath,
    lease: std::sync::OnceLock<Lease>,
    started: std::time::Instant,
}

impl Pending {
    pub(crate) fn acquire(&self) -> Result<bool, super::process_lock::LockError> {
        let Some(lease) = self.path.acquire()? else {
            return Ok(false);
        };
        let _ = self.lease.set(lease);
        Ok(true)
    }
}

pub(crate) fn resolve(
    store: &dyn CredentialStore,
    account: &str,
) -> CredentialResult<(RenewalGate, Option<Arc<Pending>>)> {
    DEFER.sync_scope(Default::default(), || {
        let gate = store.renewal_gate(account)?;
        Ok((gate, DEFER.with(|cell| cell.get().cloned())))
    })
}

pub(super) fn persistent_gate(
    key: StoreKey,
    account: &str,
    store: impl CredentialStore + 'static,
) -> CredentialResult<RenewalGate> {
    let directory = match &key {
        StoreKey::File(dir) => Some(dir.as_path()),
        StoreKey::Os => None,
        StoreKey::Instance(_) => unreachable!(),
    };
    let failed = |error: super::process_lock::LockError| {
        CredentialError::StoreUnavailable(error.to_string())
    };
    let pending = Arc::new(Pending {
        path: LockPath::new(directory, account).map_err(failed)?,
        lease: Default::default(),
        started: std::time::Instant::now(),
    });
    let _ = DEFER.try_with(|slot| slot.set(pending.clone()));
    let (mutex, _) = gate(key, account);
    Ok((mutex, Some(Arc::new(Pinned { store, pending }))))
}

struct Pinned<S> {
    store: S,
    pending: Arc<Pending>,
}

impl<S> Pinned<S> {
    fn lease(&self) -> CredentialResult<&Lease> {
        let failed = |error: super::process_lock::LockError| {
            CredentialError::StoreUnavailable(error.to_string())
        };
        loop {
            if let Some(lease) = self.pending.lease.get() {
                return Ok(lease);
            }
            if self.pending.started.elapsed() >= RENEWAL_TIMEOUT {
                return Err(failed(super::process_lock::LockError::timeout(
                    RENEWAL_TIMEOUT,
                    self.pending.path.holder(),
                )));
            }
            if !self.pending.acquire().map_err(failed)? {
                std::thread::sleep(RETRY);
            }
        }
    }
}

impl<S: CredentialStore> CredentialStore for Pinned<S> {
    fn get_secret(&self, account: &str) -> CredentialResult<Option<String>> {
        self.get_secret_fresh(account)
    }
    fn get_secret_fresh(&self, account: &str) -> CredentialResult<Option<String>> {
        let lease = self.lease()?;
        lease.store();
        let result = self.store.get_secret_fresh(account);
        lease.provider();
        result
    }
    fn set_secret(&self, account: &str, secret: &str) -> CredentialResult<()> {
        self.lease()?.store();
        self.store.set_secret(account, secret)
    }
    fn delete_secret(&self, account: &str) -> CredentialResult<bool> {
        self.store.delete_secret(account)
    }
}
