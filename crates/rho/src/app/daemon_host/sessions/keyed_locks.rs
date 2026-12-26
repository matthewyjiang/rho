//! A lock for each of many things, made as it is asked for.

use std::{
    collections::HashMap,
    hash::Hash,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use tokio::sync::OwnedMutexGuard;

type Locks<K> = HashMap<K, Arc<tokio::sync::Mutex<()>>>;

/// One lock per key. A key's lock is removed once nothing holds or waits on
/// it.
pub(super) struct KeyedLocks<K: Clone + Eq + Hash>(Mutex<Locks<K>>);

impl<K: Clone + Eq + Hash> Default for KeyedLocks<K> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<K: Clone + Eq + Hash> KeyedLocks<K> {
    /// Waits for `key`'s lock, held until the guard drops.
    pub(super) async fn lock(&self, key: &K) -> KeyGuard<'_, K> {
        let lock = Arc::clone(self.map().entry(key.clone()).or_default());
        KeyGuard {
            locks: self,
            key: key.clone(),
            held: lock.lock_owned().await,
        }
    }

    /// A download may abandon its request, so it never registers a waiter.
    pub(super) fn try_lock(&self, key: &K) -> Option<KeyGuard<'_, K>> {
        let mut map = self.map();
        let held = Arc::clone(map.entry(key.clone()).or_default())
            .try_lock_owned()
            .ok()?;
        Some(KeyGuard {
            locks: self,
            key: key.clone(),
            held,
        })
    }

    fn map(&self) -> MutexGuard<'_, Locks<K>> {
        // Only inserted into and removed from whole.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether something waits for `key`'s lock, which the caller holds.
    #[cfg(test)]
    pub(super) fn is_waited_for(&self, key: &K) -> bool {
        // The map's clone and the holder's guard are the others.
        self.map()
            .get(key)
            .is_some_and(|lock| Arc::strong_count(lock) > 2)
    }

    #[cfg(test)]
    fn is_empty(&self) -> bool {
        self.map().is_empty()
    }
}

/// A held [`KeyedLocks`] lock.
pub(super) struct KeyGuard<'a, K: Clone + Eq + Hash> {
    locks: &'a KeyedLocks<K>,
    key: K,
    held: OwnedMutexGuard<()>,
}

impl<K: Clone + Eq + Hash> KeyGuard<'_, K> {
    /// What this holds the lock of.
    pub(super) fn id(&self) -> &K {
        &self.key
    }
}

impl<K: Clone + Eq + Hash> Drop for KeyGuard<'_, K> {
    fn drop(&mut self) {
        let mut map = self.locks.map();
        // The map's and this guard's are the only clones unless a request
        // waits on the lock, and clones are taken only under the map's lock,
        // held here. Removing a lock someone waits on would let the next
        // request in beside that waiter. The transport runs every request to
        // its end, so a waiter gives up only once the daemon stops. That, or
        // the sweeper aborted at the daemon's exit, can leave one entry, which
        // nothing reads then.
        if Arc::strong_count(OwnedMutexGuard::mutex(&self.held)) == 2 {
            map.remove(&self.key);
        }
    }
}

#[cfg(test)]
#[path = "keyed_locks_tests.rs"]
mod tests;
