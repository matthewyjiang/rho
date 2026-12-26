//! Usage and search renew inside blocking tasks, outside provider turns.
use futures_util::FutureExt;
use std::{future::Future, sync::LazyLock, time::Duration};
use tokio::sync::watch;

static STOPPING: LazyLock<watch::Sender<bool>> = LazyLock::new(|| watch::Sender::new(false));

pub(crate) async fn usage_renewal(
    gate: std::sync::Arc<tokio::sync::Mutex<()>>,
) -> rho_providers::credentials::CredentialResult<tokio::sync::OwnedMutexGuard<()>> {
    let limit = rho_providers::auth::RENEWAL_TIMEOUT;
    tokio::time::timeout(limit, gate.lock_owned())
        .await
        .map_err(|_| {
            rho_providers::credentials::CredentialError::StoreUnavailable(format!(
                "waited {} seconds for this process to renew the sign-in; try again",
                limit.as_secs()
            ))
        })
}

pub(crate) async fn run_blocking<F, T>(work: impl FnOnce() -> F + Send + 'static) -> Option<T>
where
    F: Future<Output = T>,
    T: Send + 'static,
{
    let pending = STOPPING.subscribe();
    if *pending.borrow() {
        return None;
    }
    tokio::task::spawn_blocking(move || {
        let _pending = pending;
        tokio::runtime::Handle::current().block_on(work())
    })
    .await
    .ok()
}

// Windows must exit inside the existing daemon watchdog, including the
// wait for a replacement to take over its named pipes.
pub(crate) const EXIT_GRACE: Duration = Duration::from_secs(2);
const GRACE: Duration = if cfg!(windows) {
    EXIT_GRACE
} else {
    rho_providers::auth::RENEWAL_TIMEOUT
};

pub(crate) async fn finish() -> Result<(), tokio::time::error::Elapsed> {
    drain(&STOPPING, rho_providers::auth::finish_renewals()).await
}

#[cfg(windows)]
pub(crate) async fn finish_under_watchdog() {
    STOPPING.send_replace(true);
    tokio::join!(rho_providers::auth::finish_renewals(), STOPPING.closed());
}

pub(crate) fn pending() -> bool {
    STOPPING.receiver_count() != 0
        || rho_providers::auth::finish_renewals()
            .now_or_never()
            .is_none()
}

/// Ends the CLI runtime. The daemon already drained while it owned the lock
/// (on Windows, under its exit watchdog). Never spend that budget twice.
pub fn shutdown_runtime(runtime: tokio::runtime::Runtime) {
    let drained = *STOPPING.borrow();
    if !drained && runtime.block_on(finish()).is_err() {
        eprintln!("Sign-in renewal did not finish within {GRACE:?}; you may need to sign in again");
    }
    if pending() {
        // Runtime::drop joins even a blocking task stuck in the keychain.
        runtime.shutdown_background();
        super::under_way::finish_writes(/*waiting*/ || {}, /*give_up*/ || false);
    }
}

async fn drain(
    stopping: &watch::Sender<bool>,
    providers: impl Future<Output = ()>,
) -> Result<(), tokio::time::error::Elapsed> {
    stopping.send_replace(true);
    tokio::time::timeout(GRACE, async {
        tokio::join!(providers, stopping.closed());
    })
    .await
}

#[cfg(test)]
#[path = "renewals_tests.rs"]
mod tests;
