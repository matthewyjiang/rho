//! Telling linked machines this one is going to sleep, before it does, so
//! they show it asleep rather than unreachable (`rho/mesh/away`), and
//! dialing them again once it wakes. Best effort: the operating system's
//! notice comes from logind on Linux (`logind.rs`) and IOKit on macOS
//! (`iokit.rs`); elsewhere, or when the notice can't be had, the links learn
//! as they would of any machine gone quiet.

#[cfg(any(target_os = "linux", target_os = "macos"))]
use rho_protocol::AwayReason;

use super::supervisor::Links;

#[cfg(target_os = "macos")]
mod iokit;
#[cfg(target_os = "linux")]
mod logind;

/// What the operating system's notice does to the links.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(Clone)]
struct Sleeper {
    links: Links,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Sleeper {
    /// The machine is about to sleep: says goodbye to every linked machine
    /// connected now ([`Links::say_away`]).
    async fn going_to_sleep(&self) {
        tracing::info!(target: "rho_coding_agent::app::mesh::power", "this machine is going to sleep; telling linked machines");
        self.links.say_away(AwayReason::Sleep).await;
    }

    /// The machine woke: its connections may have died while it slept
    /// without either side seeing it, so they are dialed again at once
    /// ([`Links::redial`]).
    fn woke(&self) {
        tracing::info!(target: "rho_coding_agent::app::mesh::power", "this machine woke; connecting to linked machines again");
        self.links.redial();
    }
}

/// Watches for the machine going to sleep and waking, for `links`, for as
/// long as the daemon runs.
pub(crate) fn watch(links: Links) {
    #[cfg(target_os = "linux")]
    tokio::spawn(logind::watch(Sleeper { links }));
    #[cfg(target_os = "macos")]
    iokit::watch(Sleeper { links }, tokio::runtime::Handle::current());
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let _ = links;
}
