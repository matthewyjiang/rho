//! `rho/mesh/listen` where `rho daemon bridge setup` of an earlier rho left a
//! bridge with a service of its own: it stays as it is, and one that is
//! stopped is started, so the machines linked with this one reach it. Without
//! one, the daemon listens itself (`daemon_host::service::listening`).
//!
//! What it cannot do alone, as with the port taken or a bridge it cannot
//! read, it refuses as a [`ListenRefusal`] a person can act on; it never
//! replaces a bridge it cannot read.
//!
//! Whether the bridge serves it learns from the bridge's record, which a
//! refused connection or a free port overrules as stale (`self_check`): a
//! machine may not reach its own overlay address at all. When it can't,
//! the answer carries a note saying so, and the bridge still listens for
//! the machines that can.

use std::{net::SocketAddr, path::Path};

use rho_protocol::{BridgeUrl, ListenRefusal, MeshListenResponse};

use super::{
    bridge_store, firewall,
    reached::is_taken,
    self_check::{self, Check, Serving, PROBE_TIMEOUT},
    setup::{self, keep_running_after_logout, keyring_warning, Linger, SetUp},
    setup_service::{self, NoPairWith, PairWith, Unpairable},
};
use crate::daemon::ServiceFiles;

/// Has the bridge of this machine that has a service of its own listen, for
/// the daemon at `rho_home`, with a note when the macOS or Windows firewall
/// keeps other machines from it; `None` where none has one.
pub(crate) async fn existing(rho_home: &Path) -> Result<Option<MeshListenResponse>, ListenFailed> {
    let Some(set_up) = setup::set_up()? else {
        return Ok(None);
    };
    let mut listening = turn_on(&set_up, rho_home).await?;
    if let Ok(PairWith { listen, .. }) = set_up.installed.pair_with() {
        let program = || set_up.installed.program();
        let warning = firewall::warning(listen, program, || serving_pid(rho_home, listen)).await;
        listening.notes.extend(warning);
    }
    Ok(Some(listening))
}

/// The pid of the bridge serving on `listen`, as its record says; none,
/// with a debug log, when the record cannot be read.
fn serving_pid(rho_home: &Path, listen: SocketAddr) -> Option<u32> {
    match bridge_store::running_on(rho_home) {
        Ok(recorded) => recorded?.serving(listen),
        Err(error) => {
            tracing::debug!(error = %format!("{error:#}"), "could not read the bridge's record for the firewall check");
            None
        }
    }
}

/// The answer for the bridge that is `serving`, reached at `url`, as it
/// did before the call: whether this machine reaches it.
fn already(url: BridgeUrl, serving: Serving) -> MeshListenResponse {
    let notes = serving.unreached.map(|unreached| unreached.to_string());
    MeshListenResponse::already(url.to_string()).with_notes(notes.into_iter().collect())
}

/// Why the bridge was not turned on.
#[derive(Debug)]
pub(crate) enum ListenFailed {
    /// Something on this machine for a person to enable.
    Refused(ListenRefusal),
    /// Reading what is installed, or writing it, failed.
    Failed(anyhow::Error),
}

impl From<anyhow::Error> for ListenFailed {
    fn from(error: anyhow::Error) -> Self {
        Self::Failed(error)
    }
}

/// Has the bridge listen: where it does, whether this call started it, and
/// what a person should know about how it keeps running.
async fn turn_on(set_up: &SetUp, rho_home: &Path) -> Result<MeshListenResponse, ListenFailed> {
    let SetUp {
        service,
        home,
        installed,
    } = set_up;
    let refused_at = |refusal: fn(String) -> ListenRefusal| {
        ListenFailed::Refused(refusal(service.definition.display().to_string()))
    };
    match installed.pair_with() {
        Ok(PairWith { url, listen }) => {
            // Its overlay's address went, as when Tailscale is down: no
            // bridge serves there, and starting it would only wait out
            // PROBE_TIMEOUT.
            match self_check::check(rho_home, listen).await? {
                Check::AddressGone => return Err(address_gone(listen)),
                Check::Serving(serving) => return Ok(already(url, serving)),
                Check::NotServing => {}
            }
            // Another program took its port, as surely as starting the
            // bridge would find, but at once.
            if is_taken(listen) {
                // A bridge binds before it records itself, so one
                // starting may have recorded itself since; else it is
                // taken as another program.
                return match self_check::check(rho_home, listen).await? {
                    Check::Serving(serving) => Ok(already(url, serving)),
                    Check::AddressGone => Err(address_gone(listen)),
                    Check::NotServing => Err(ListenFailed::Refused(ListenRefusal::PortTaken {
                        address: listen.to_string(),
                    })),
                };
            }
            let starting = service.clone();
            run_blocking(move || starting.start().map_err(anyhow::Error::from))
                .await
                .map_err(not_started)?;
            once_started(service, home, rho_home, listen, url).await
        }
        Err(NoPairWith::Unpairable(Unpairable::ByHand)) => {
            Err(refused_at(|path| ListenRefusal::SavedByHand { path }))
        }
        Err(NoPairWith::Unpairable(Unpairable::Unrecorded)) => {
            Err(refused_at(|path| ListenRefusal::SetUpByEarlierRho { path }))
        }
        Err(NoPairWith::Unreadable(error)) => {
            tracing::warn!(
                error = %format!("{error:#}"),
                "could not read the bridge's setup record"
            );
            Err(refused_at(|path| ListenRefusal::SetUpByEarlierRho { path }))
        }
    }
}

/// The answer once the service manager started the bridge `service`,
/// reached at `url`: when it serves on `listen`, with what keeps it
/// running and whether this machine reaches it.
async fn once_started(
    service: &ServiceFiles,
    home: &Path,
    rho_home: &Path,
    listen: SocketAddr,
    url: BridgeUrl,
) -> Result<MeshListenResponse, ListenFailed> {
    let serving = started(service, home, rho_home, listen).await?;
    let mut notes = keep_running(service).await?;
    notes.extend(serving.unreached.map(|unreached| unreached.to_string()));
    Ok(MeshListenResponse::started(url.to_string()).with_notes(notes))
}

/// Has the bridge `service` keep running after logout and start at
/// boot, as setup does: what a person should know about it.
async fn keep_running(service: &ServiceFiles) -> Result<Vec<String>, ListenFailed> {
    let keeping = service.clone();
    run_blocking(move || {
        let linger = keep_running_after_logout(&keeping);
        if let Linger::Off(error) = &linger {
            tracing::warn!(%error, "could not turn on systemd linger for the bridge");
        }
        // The bridge runs by now, so a config that can't be read only
        // costs the warning.
        let keyring = keyring_warning(keeping.manager).unwrap_or_else(|error| {
            tracing::warn!(error = %format!("{error:#}"), "could not read the credential store setting");
            None
        });
        Ok(linger.note().into_iter().chain(keyring.map(str::to_owned)).collect())
    })
    .await
}

/// Waits until the bridge `service` started serves on `listen`, at
/// most [`PROBE_TIMEOUT`].
async fn started(
    service: &ServiceFiles,
    home: &Path,
    rho_home: &Path,
    listen: SocketAddr,
) -> Result<Serving, ListenFailed> {
    match self_check::wait_serving(rho_home, listen).await? {
        Check::Serving(serving) => Ok(serving),
        Check::AddressGone => Err(address_gone(listen)),
        Check::NotServing => Err(ListenFailed::Refused(ListenRefusal::NotStarted {
            why: format!(
                "it did not serve on {listen} within PROBE_TIMEOUT ({PROBE_TIMEOUT:?}); see {}",
                setup_service::log_location(service, home)
            ),
        })),
    }
}

fn address_gone(listen: SocketAddr) -> ListenFailed {
    ListenFailed::Refused(ListenRefusal::AddressGone {
        address: listen.ip().to_string(),
    })
}

fn not_started(error: impl Into<anyhow::Error>) -> ListenFailed {
    ListenFailed::Refused(ListenRefusal::NotStarted {
        why: format!("{:#}", error.into()),
    })
}

/// Runs `work`, which asks the service manager and waits for it, off
/// the async workers.
async fn run_blocking<T: Send + 'static, E: From<anyhow::Error> + Send + 'static>(
    work: impl FnOnce() -> Result<T, E> + Send + 'static,
) -> Result<T, E> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| E::from(anyhow::Error::from(error)))?
}
