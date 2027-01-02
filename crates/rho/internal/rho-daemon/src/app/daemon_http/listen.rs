//! `rho/mesh/listen`: turning this machine's bridge on, so the machines
//! linked with it reach it, as part of linking (`docs/mesh.md`). It sets
//! the bridge up as `rho daemon bridge setup` does with no flags, on this
//! machine's Tailscale or NetBird address, port 8766, as a service that
//! survives reboots, but rotates no token and prints no pairing string:
//! a link brings its own token.
//!
//! It converges, so a client asks every time it links: a bridge setup
//! installed that serves is left as it is, and one that is stopped is
//! started. What it cannot do alone, as with no overlay address, the port
//! taken, or a bridge it cannot read, it refuses as a [`ListenRefusal`] a
//! person can act on; it never replaces a bridge it cannot read.
//!
//! Whether the bridge serves it learns from the bridge's record, which a
//! refused connection or a free port overrules as stale (`self_check`): a
//! machine may not reach its own overlay address at all. When it can't,
//! the answer carries a note saying so, and the bridge still listens for
//! the machines that can.
//!
//! Where setup has no service manager, as on the BSDs, nothing is set up:
//! a bridge a person started counts, as its record says where it listens.

use rho_protocol::{BridgeUrl, ListenRefusal, MeshListenResponse};

use super::self_check::Serving;

/// Has this machine's bridge listen, as the module says, with a note
/// when the macOS or Windows firewall keeps other machines from it.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub(crate) async fn listen() -> Result<MeshListenResponse, ListenFailed> {
    let listening = with_service_manager::listen().await?;
    #[cfg(any(target_os = "macos", windows))]
    let listening = {
        let mut listening = listening;
        listening.notes.extend(firewall_warning().await);
        listening
    };
    Ok(listening)
}

/// What the firewall does to the bridge setup installed, as
/// [`super::macos_firewall::bridge_warning`] or
/// [`super::windows_firewall::bridge_warning`] says; none, with a debug
/// log, when the installed bridge cannot be read.
#[cfg(any(target_os = "macos", windows))]
async fn firewall_warning() -> Option<String> {
    use super::setup::{bridge_service, pair_with};

    let service = match bridge_service() {
        Ok((service, _)) => service,
        Err(error) => {
            tracing::debug!(target: "rho_coding_agent::app::daemon_http::listen", error = %format!("{error:#}"), "could not read the bridge's service for the firewall check");
            return None;
        }
    };
    let listen = pair_with(&service).ok()?.listen;
    #[cfg(target_os = "macos")]
    let program = super::setup::installed_rho().ok()?;
    #[cfg(target_os = "macos")]
    let warning = super::macos_firewall::bridge_warning(&program, listen.ip());
    #[cfg(windows)]
    let warning = super::windows_firewall::bridge_warning(listen, serving_pid(listen));
    warning.await
}

/// The pid of the bridge serving on `listen`, as its record says; none,
/// with a debug log, when the record cannot be read.
#[cfg(windows)]
fn serving_pid(listen: std::net::SocketAddr) -> Option<u32> {
    let recorded = rho_daemon_link::daemon::DaemonPaths::of_this_process()
        .and_then(|paths| super::bridge_store::running_on(&paths.home));
    match recorded {
        Ok(recorded) => recorded?.serving(listen),
        Err(error) => {
            tracing::debug!(target: "rho_coding_agent::app::daemon_http::listen", error = %format!("{error:#}"), "could not read the bridge's record for the firewall check");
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

/// `rho daemon bridge setup` runs only with systemd, launchd or Task
/// Scheduler, so here a
/// bridge listens only if a person started one (`docs/bridge.md`, By
/// hand): one that recorded an address off loopback, and serves there as
/// [`super::self_check::check`] tells, counts, as one setup installed
/// does. Without one, it refuses as [`ListenRefusal::Unsupported`], whose
/// message says what to run.
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(crate) async fn listen() -> Result<MeshListenResponse, ListenFailed> {
    use super::{
        by_hand,
        self_check::{self, Check},
        server::ws_url,
    };

    let rho_home = rho_daemon_link::daemon::DaemonPaths::of_this_process()?.home;
    let refused = || ListenFailed::Refused(ListenRefusal::Unsupported);
    let listen = by_hand::reachable(&rho_home)?.ok_or_else(refused)?;
    match self_check::check(&rho_home, listen).await? {
        Check::Serving(serving) => {
            tracing::debug!(target: "rho_coding_agent::app::daemon_http::listen",
                pid = serving.pid,
                credential_store = serving.backend.as_str(),
                %listen,
                "a bridge started by hand listens for other machines"
            );
            Ok(already(ws_url(listen)?, serving))
        }
        // Its record is stale, or its address went: no bridge serves.
        Check::NotServing | Check::AddressGone => Err(refused()),
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
mod with_service_manager {
    use std::{net::SocketAddr, path::Path};

    use rho_protocol::{BridgeUrl, ListenRefusal, MeshListenResponse};

    use super::{already, ListenFailed};
    use crate::app::daemon_http::{
        self_check::{self, Check, Serving, PROBE_TIMEOUT},
        setup::{
            bridge_service, keep_running_after_logout, keyring_warning, pair_with, plan,
            run_blocking, turn_on, InstallFailed, Linger, Listen,
        },
        setup_overlay::find_overlay,
        setup_service::{self, Installed, NoPairWith, PairWith, Unpairable},
    };
    use rho_daemon_link::daemon::ServiceFiles;

    /// Has this machine's bridge listen, as the module says: where it
    /// does, whether this call started it, and what a person should know
    /// about how it keeps running.
    pub(crate) async fn listen() -> Result<MeshListenResponse, ListenFailed> {
        // One at a time: a second call that read no bridge installed would
        // find the first's new bridge on the port and call it taken.
        static LISTENING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let _one = LISTENING.lock().await;
        let (service, home) = bridge_service()?;
        // The rho home this daemon serves, whose bridges record themselves
        // there.
        let rho_home = rho_daemon_link::daemon::DaemonPaths::of_this_process()?.home;
        let refused_at = |refusal: fn(String) -> ListenRefusal| {
            ListenFailed::Refused(refusal(service.definition.display().to_string()))
        };
        match pair_with(&service) {
            Ok(PairWith { url, listen }) => {
                // Its overlay's address went, as when Tailscale is down: no
                // bridge serves there, and starting it would only wait out
                // PROBE_TIMEOUT.
                match self_check::check(&rho_home, listen).await? {
                    Check::AddressGone => return Err(address_gone(listen)),
                    Check::Serving(serving) => return Ok(already(url, serving)),
                    Check::NotServing => {}
                }
                // Another program took its port, as surely as starting the
                // bridge would find, but at once.
                if std::net::TcpListener::bind(listen)
                    .is_err_and(|error| error.kind() == std::io::ErrorKind::AddrInUse)
                {
                    // A bridge binds before it records itself, so one
                    // starting may have recorded itself since; else it is
                    // taken as another program.
                    return match self_check::check(&rho_home, listen).await? {
                        Check::Serving(serving) => Ok(already(url, serving)),
                        Check::AddressGone => Err(address_gone(listen)),
                        Check::NotServing => Err(ListenFailed::Refused(ListenRefusal::PortTaken {
                            address: listen.to_string(),
                        })),
                    };
                }
                // With the service off, the daemon listens by itself soon.
                if !service.definition.exists() {
                    let serving = started(&service, &home, &rho_home, listen).await?;
                    return Ok(already(url, serving));
                }
                let starting = service.clone();
                run_blocking(move || Ok(starting.start()?))
                    .await
                    .map_err(not_started)?;
                let serving = started(&service, &home, &rho_home, listen).await?;
                answer(&service, serving, url).await
            }
            Err(NoPairWith::Unpairable(Unpairable::NotInstalled)) => {
                install_on_overlay(&service, &home).await
            }
            Err(NoPairWith::Unpairable(Unpairable::ByHand)) => {
                Err(refused_at(|path| ListenRefusal::SavedByHand { path }))
            }
            Err(NoPairWith::Unpairable(Unpairable::Unrecorded)) => {
                Err(refused_at(|path| ListenRefusal::SetUpByEarlierRho { path }))
            }
            Err(NoPairWith::Unreadable(error)) => Err(ListenFailed::Failed(error)),
        }
    }

    /// Sets the bridge up, where none is, on this machine's overlay
    /// address, and starts it.
    async fn install_on_overlay(
        service: &ServiceFiles,
        home: &Path,
    ) -> Result<MeshListenResponse, ListenFailed> {
        let overlay = find_overlay()
            .await
            .map_err(|why| ListenFailed::Refused(ListenRefusal::NoOverlayAddress { why }))?;
        let plan = plan(Listen::Overlay, Some(Ok(overlay)), &[])?;
        let serving = turn_on(service, home, &plan, /*store*/ None)
            .await
            .map_err(|failed| match failed {
                InstallFailed::ByHand(path) => ListenFailed::Refused(ListenRefusal::SavedByHand {
                    path: path.display().to_string(),
                }),
                InstallFailed::PortTaken(address, _) => {
                    ListenFailed::Refused(ListenRefusal::PortTaken {
                        address: address.to_string(),
                    })
                }
                InstallFailed::AddressGone(listen) => address_gone(listen),
                failed => not_started(failed),
            })?;
        answer(service, serving, plan.url).await
    }

    /// The answer for the bridge this call started, now `serving` at `url`:
    /// what keeps it running and whether this machine reaches it.
    async fn answer(
        service: &ServiceFiles,
        serving: Serving,
        url: BridgeUrl,
    ) -> Result<MeshListenResponse, ListenFailed> {
        let mut notes = keep_running(service).await?;
        notes.extend(serving.unreached.map(|unreached| unreached.to_string()));
        Ok(MeshListenResponse::started(url.to_string()).with_notes(notes))
    }

    /// Has the bridge `service` keep running after logout and start at
    /// boot, as setup does: what a person should know about it.
    async fn keep_running(service: &ServiceFiles) -> Result<Vec<String>, ListenFailed> {
        let keeping = service.clone();
        let notes = run_blocking(move || {
            let linger = keep_running_after_logout(&keeping);
            if let Linger::Off(error) = &linger {
                tracing::warn!(target: "rho_coding_agent::app::daemon_http::listen::with_service_manager", %error, "could not turn on systemd linger for the bridge");
            }
            // The bridge runs by now, so a config that can't be read only
            // costs the warning.
            let keyring = keyring_warning(&keeping).unwrap_or_else(|error| {
                tracing::warn!(target: "rho_coding_agent::app::daemon_http::listen::with_service_manager", error = %format!("{error:#}"), "could not read the credential store setting");
                None
            });
            Ok(linger
                .note()
                .into_iter()
                .chain(keyring.map(str::to_owned))
                .collect())
        });
        Ok(notes.await?)
    }

    /// Waits until the bridge `service` started serves on `listen`, at
    /// most [`PROBE_TIMEOUT`].
    async fn started(
        service: &ServiceFiles,
        home: &Path,
        rho_home: &Path,
        listen: SocketAddr,
    ) -> Result<Serving, ListenFailed> {
        // Only an earlier rho's service runs the bridge itself.
        let log = match Installed::of(service)? {
            Installed::Bridge(_) => setup_service::log_location(service, home),
            Installed::Absent | Installed::ByHand | Installed::Rho => {
                rho_daemon_link::daemon::DaemonPaths::shown_log()
            }
        };
        match self_check::wait_serving(rho_home, listen).await? {
            Check::Serving(serving) => Ok(serving),
            Check::AddressGone => Err(address_gone(listen)),
            Check::NotServing => Err(ListenFailed::Refused(ListenRefusal::NotStarted {
                why: format!(
                    "it did not serve on {listen} within PROBE_TIMEOUT ({PROBE_TIMEOUT:?}); see {log}"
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
}
