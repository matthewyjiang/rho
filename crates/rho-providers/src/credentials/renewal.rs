use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex, Weak},
};

use super::CredentialStore;

type Lock = tokio::sync::Mutex<()>;
pub(super) type RenewalGate = (Arc<Lock>, Option<Arc<dyn CredentialStore>>);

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
