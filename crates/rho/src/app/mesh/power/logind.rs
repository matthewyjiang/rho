//! The machine going to sleep, as logind says over D-Bus: `PrepareForSleep`
//! with `true` before, `false` after waking. A delay lock taken beforehand
//! holds the sleep off until the goodbye is said, for at most logind's
//! `InhibitDelayMaxSec`, 5 seconds by default.

use std::os::fd::OwnedFd;

use futures_util::StreamExt as _;
use zbus::proxy::CacheProperties;

use super::Sleeper;

#[zbus::proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1"
)]
trait Manager {
    /// Takes a lock of `what`, released when the returned descriptor
    /// closes.
    fn inhibit(
        &self,
        what: &str,
        who: &str,
        why: &str,
        mode: &str,
    ) -> zbus::Result<zbus::zvariant::OwnedFd>;

    #[zbus(signal)]
    fn prepare_for_sleep(&self, start: bool) -> zbus::Result<()>;
}

/// Tells `sleeper` each time the machine goes to sleep and wakes, until
/// logind stops saying.
pub(super) async fn watch(sleeper: Sleeper) {
    match run(&sleeper).await {
        Ok(()) => tracing::info!(
            "linked machines won't hear when this machine goes to sleep: logind stopped saying"
        ),
        Err(error) => {
            tracing::info!(%error, "linked machines won't hear when this machine goes to sleep")
        }
    }
}

async fn run(sleeper: &Sleeper) -> zbus::Result<()> {
    let bus = zbus::Connection::system().await?;
    let manager = ManagerProxy::builder(&bus)
        .cache_properties(CacheProperties::No)
        .build()
        .await?;
    let mut changes = manager.receive_prepare_for_sleep().await?;
    let mut held = delay_sleep(&manager).await;
    while let Some(change) = changes.next().await {
        let Ok(args) = change.args() else {
            continue;
        };
        if *args.start() {
            sleeper.going_to_sleep().await;
            // Lets the machine sleep.
            drop(held.take());
        } else {
            sleeper.woke();
            held = delay_sleep(&manager).await;
        }
    }
    Ok(())
}

/// A lock that delays the next sleep until it is dropped, if logind grants
/// one; without it, the machine may sleep before the goodbye is said.
///
/// zbus receives the descriptor without close-on-exec, so it is copied to
/// one with it and the original closed: a process this daemon starts, or
/// the daemon it re-executes into, must never hold the lock on, delaying
/// every sleep while it runs. A process started in the moment between could
/// still inherit it, which only a zbus that receives descriptors
/// close-on-exec would rule out.
async fn delay_sleep(manager: &ManagerProxy<'_>) -> Option<OwnedFd> {
    let taken = manager
        .inhibit(
            "sleep",
            "rho",
            "tell linked machines this one is going to sleep",
            "delay",
        )
        .await;
    let kept = taken.and_then(|lock| Ok(OwnedFd::from(lock).try_clone()?));
    match kept {
        Ok(lock) => Some(lock),
        Err(error) => {
            tracing::info!(%error, "could not delay sleep to tell linked machines first");
            None
        }
    }
}
