//! Installs on the daemon's machine that a person's frontend asks for: of a
//! runtime's program (`runtime_installs.rs`) and of the guest pack
//! (`sessions/guest/install.rs`).
//!
//! An install runs in a task of the daemon's, so it goes on when the
//! connection that asked closes, and a call for the same one meanwhile joins
//! it. It counts as work in progress ([`super::work::Work`]), so an upgrade
//! that waits until nothing would be cut short waits for it. A stop, or a
//! restart a person asked for, does not: it cancels the token each install is
//! handed, and the daemon waits for the installs to end before it exits or
//! re-executes itself ([`Installs::stopped`]).

use std::{
    collections::BTreeMap,
    future::Future,
    sync::{Mutex, MutexGuard, PoisonError},
};

use rho_protocol::RpcError;
use rho_sdk::CancellationToken;
use tokio::sync::watch;

use super::machine_update::stopping;

/// The installs under way, each known by what it installs, `K`, and ending
/// with a `T`.
pub(super) struct Installs<K, T> {
    /// Cancelled once the daemon stops: none starts after it.
    stop: CancellationToken,
    under_way: Mutex<BTreeMap<K, Install<T>>>,
}

/// An install, running or over.
#[derive(Clone)]
pub(super) struct Install<T>(watch::Receiver<Option<T>>);

impl<T: Clone> Install<T> {
    fn is_over(&self) -> bool {
        // One whose task panicked dropped its sender without saying.
        self.0.has_changed().is_err() || self.0.borrow().is_some()
    }

    /// How it ended, once it did; `None` if its task panicked.
    pub(super) async fn outcome(mut self) -> Option<T> {
        self.0
            .wait_for(Option::is_some)
            .await
            .ok()
            .and_then(|outcome| outcome.clone())
    }
}

impl<K: Ord, T: Clone + Send + Sync + 'static> Installs<K, T> {
    pub(super) fn new(stop: CancellationToken) -> Self {
        Self {
            stop,
            under_way: Mutex::default(),
        }
    }

    /// Joins the install of `what` under way, or starts one that does `run`,
    /// which ends early once its token is cancelled. Refused once the daemon
    /// stops.
    pub(super) fn start_or_join<F>(
        &self,
        what: K,
        run: impl FnOnce(CancellationToken) -> F,
    ) -> Result<Install<T>, RpcError>
    where
        F: Future<Output = T> + Send + 'static,
    {
        let mut under_way = self.lock();
        // Under the lock, so none starts once `stopped` looked.
        if self.stop.is_cancelled() {
            return Err(stopping("installs nothing"));
        }
        under_way.retain(|_, install| !install.is_over());
        if let Some(install) = under_way.get(&what) {
            return Ok(install.clone());
        }
        let (finished, over) = watch::channel(None);
        let work = run(self.stop.clone());
        tokio::spawn(async move {
            finished.send_replace(Some(work.await));
        });
        let install = Install(over);
        under_way.insert(what, install.clone());
        Ok(install)
    }

    /// How many run now.
    pub(super) fn under_way(&self) -> usize {
        self.lock()
            .values()
            .filter(|install| !install.is_over())
            .count()
    }

    /// Resolves once none runs, for a daemon whose stop was requested.
    pub(super) async fn stopped(&self) {
        let running = std::mem::take(&mut *self.lock());
        for install in running.into_values() {
            // One that panicked is over too.
            let _ = install.outcome().await;
        }
    }

    fn lock(&self) -> MutexGuard<'_, BTreeMap<K, Install<T>>> {
        // Entries go in and out whole, so a panic leaves nothing half-made.
        self.under_way
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}
