//! The machine going to sleep, as logind says over D-Bus: `PrepareForSleep`
//! with `true` before, `false` after waking. A delay lock taken beforehand
//! holds the sleep off until the goodbye is said, for at most logind's
//! `InhibitDelayMaxSec`, 5 seconds by default.

use futures_util::StreamExt as _;
use zbus::zvariant::OwnedFd;

use super::Sleeper;

#[zbus::proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1"
)]
trait Manager {
    /// Takes a lock of `what`, released when the returned descriptor
    /// closes.
    fn inhibit(&self, what: &str, who: &str, why: &str, mode: &str) -> zbus::Result<OwnedFd>;

    #[zbus(signal)]
    fn prepare_for_sleep(&self, start: bool) -> zbus::Result<()>;
}

/// Tells `sleeper` each time the machine goes to sleep and wakes, until
/// logind can't be reached.
pub(super) async fn watch(sleeper: Sleeper) {
    if let Err(error) = run(&sleeper).await {
        tracing::info!(%error, "linked machines won't hear when this machine goes to sleep: logind could not be reached");
    }
}

async fn run(sleeper: &Sleeper) -> zbus::Result<()> {
    let bus = zbus::Connection::system().await?;
    let manager = ManagerProxy::new(&bus).await?;
    let mut changes = manager.receive_prepare_for_sleep().await?;
    let mut held = delay_sleep(&manager).await;
    while let Some(change) = changes.next().await {
        if *change.args()?.start() {
            sleeper.going_to_sleep().await;
            // Lets the machine sleep.
            held = None;
        } else {
            sleeper.woke();
            held = delay_sleep(&manager).await;
        }
    }
    drop(held);
    Ok(())
}

/// A lock that delays the next sleep until it is dropped, if logind grants
/// one; without it, the machine may sleep before the goodbye is said.
async fn delay_sleep(manager: &ManagerProxy<'_>) -> Option<OwnedFd> {
    let taken = manager
        .inhibit(
            "sleep",
            "rho",
            "tell linked machines this one is going to sleep",
            "delay",
        )
        .await;
    match taken {
        Ok(lock) => Some(lock),
        Err(error) => {
            tracing::info!(%error, "could not delay sleep to tell linked machines first");
            None
        }
    }
}
