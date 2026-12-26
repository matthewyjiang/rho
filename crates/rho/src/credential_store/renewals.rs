//! Usage and search renew inside blocking tasks, outside provider turns.
use std::{future::Future, sync::LazyLock, time::Duration};
use tokio::sync::watch;

static STOPPING: LazyLock<watch::Sender<bool>> = LazyLock::new(|| watch::Sender::new(false));

pub(crate) fn begin() -> Option<watch::Receiver<bool>> {
    let pending = STOPPING.subscribe();
    let stopping = *pending.borrow();
    (!stopping).then_some(pending)
}

// Windows must exit inside the existing daemon watchdog, including the
// wait for a replacement to take over its named pipes.
pub(crate) const GRACE: Duration = if cfg!(windows) {
    Duration::from_secs(2)
} else {
    rho_providers::auth::RENEWAL_TIMEOUT
};

pub(crate) async fn finish() -> Result<(), tokio::time::error::Elapsed> {
    drain(&STOPPING, rho_providers::auth::finish_renewals()).await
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
