//! A credential store for `POST /pair` tests that counts what reaches the
//! pairing codes' account, and can hold a redeem inside it until the test
//! lets it go.

use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Condvar, Mutex, PoisonError,
};

use rho_providers::credentials::{CredentialResult, CredentialStore, MemoryCredentialStore};
use tempfile::TempDir;
use tokio::sync::watch;

use super::pairing_codes::PairingCodeSet;
use crate::app::mcp_server::token_store::{Accounts, StoredSet};

/// What reached the pairing codes' account, and whether a read of it waits.
#[derive(Default)]
pub(super) struct CodesStore {
    inner: MemoryCredentialStore,
    held: Mutex<bool>,
    released: Condvar,
    /// Reads of the codes, each counted as it starts.
    reads: watch::Sender<usize>,
    writes: AtomicUsize,
}

impl CodesStore {
    /// A store and its accounts, whose lock files the `TempDir` holds.
    pub(super) fn accounts() -> (Arc<Self>, Accounts, TempDir) {
        let store = Arc::new(Self::default());
        let locks = TempDir::new().unwrap();
        let accounts = Accounts::at(store.clone(), locks.path().to_owned());
        (store, accounts, locks)
    }

    /// Holds every read of the codes until the returned guard drops, as
    /// it does when a test fails, so no redeem is left waiting.
    #[must_use]
    pub(super) fn hold(&self) -> Held<'_> {
        *self.held.lock().unwrap() = true;
        Held(self)
    }

    /// Resolves once `count` reads of the codes started.
    pub(super) async fn read_started(&self, count: usize) {
        let mut reads = self.reads.subscribe();
        reads.wait_for(|reads| *reads >= count).await.unwrap();
    }

    /// How many times the codes were read, and written.
    pub(super) fn reads_and_writes(&self) -> (usize, usize) {
        (*self.reads.borrow(), self.writes.load(Ordering::SeqCst))
    }
}

/// Reads of the codes wait while this lives.
pub(super) struct Held<'a>(&'a CodesStore);

impl Drop for Held<'_> {
    fn drop(&mut self) {
        *self.0.held.lock().unwrap_or_else(PoisonError::into_inner) = false;
        self.0.released.notify_all();
    }
}

fn is_codes(account: &str) -> bool {
    account == <PairingCodeSet as StoredSet>::ACCOUNT
}

impl CredentialStore for CodesStore {
    fn get_secret(&self, account: &str) -> CredentialResult<Option<String>> {
        if is_codes(account) {
            self.reads.send_modify(|reads| *reads += 1);
            let held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
            drop(
                self.released
                    .wait_while(held, |held| *held)
                    .unwrap_or_else(PoisonError::into_inner),
            );
        }
        self.inner.get_secret(account)
    }

    fn set_secret(&self, account: &str, secret: &str) -> CredentialResult<()> {
        if is_codes(account) {
            self.writes.fetch_add(1, Ordering::SeqCst);
        }
        self.inner.set_secret(account, secret)
    }

    fn delete_secret(&self, account: &str) -> CredentialResult<bool> {
        self.inner.delete_secret(account)
    }
}
