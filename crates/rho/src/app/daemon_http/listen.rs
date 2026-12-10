//! `rho/mesh/listen`: turning this machine's bridge on, so the machines
//! linked with it reach it, as part of linking (`docs/mesh.md`). It sets
//! the bridge up as `rho daemon bridge setup` does with no flags, on this
//! machine's Tailscale or NetBird address, port 8766, as a service that
//! survives reboots, but rotates no token and prints no pairing string:
//! a link brings its own token.
//!
//! It converges, so a client asks every time it links: a bridge setup
//! installed that answers is left as it is, and one that is stopped is
//! started. What it cannot do alone, as with no overlay address, the port
//! taken, or a bridge it cannot read, it refuses as a [`ListenRefusal`] a
//! person can act on; it never replaces a bridge it cannot read.

use rho_protocol::ListenRefusal;

/// Has this machine's bridge listen, as the module says, with a note
/// when the macOS firewall keeps other machines from it.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) async fn listen() -> Result<rho_protocol::MeshListenResponse, ListenFailed> {
    let listening = with_service_manager::listen().await?;
    #[cfg(target_os = "macos")]
    let listening = {
        let mut listening = listening;
        listening.notes.extend(firewall_warning().await);
        listening
    };
    Ok(listening)
}

/// What the macOS firewall does to the bridge setup installed, as
/// [`super::macos_firewall::bridge_warning`] says; none, with a debug log,
/// when the installed bridge cannot be read.
#[cfg(target_os = "macos")]
async fn firewall_warning() -> Option<String> {
    use super::{setup::bridge_service, setup_service::Installed};

    let installed = match bridge_service().and_then(|(service, _)| Installed::of(&service)) {
        Ok(installed) => installed,
        Err(error) => {
            tracing::debug!(error = %format!("{error:#}"), "could not read the bridge's service for the firewall check");
            return None;
        }
    };
    let program = installed.program()?;
    let listen = installed.pair_with().ok()?.listen;
    super::macos_firewall::bridge_warning(&program, listen.ip()).await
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

/// `rho daemon bridge setup` runs only with systemd or launchd, so there is
/// no bridge service to turn on.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) async fn listen() -> Result<rho_protocol::MeshListenResponse, ListenFailed> {
    Err(ListenFailed::Refused(ListenRefusal::Unsupported))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod with_service_manager {
    use std::{net::SocketAddr, path::Path};

    use rho_protocol::{BridgeUrl, ListenRefusal, MeshListenResponse};

    use super::ListenFailed;
    use crate::{
        app::daemon_http::{
            bridge_store,
            setup::{
                bridge_service, install, keep_running_after_logout, keyring_warning, plan,
                service_spec, InstallFailed, Linger, Listen, LISTENING_TIMEOUT, PROBE_INTERVAL,
                PROBE_TIMEOUT,
            },
            setup_overlay::find_overlay,
            setup_service::{self, Installed, NoPairWith, PairWith, Unpairable},
        },
        daemon::ServiceFiles,
    };

    /// Has this machine's bridge listen, as the module says: where it
    /// does, whether this call started it, and what a person should know
    /// about how it keeps running.
    pub(crate) async fn listen() -> Result<MeshListenResponse, ListenFailed> {
        // One at a time: a second call that read no bridge installed would
        // find the first's new bridge on the port and call it taken.
        static LISTENING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let _one = LISTENING.lock().await;
        let (service, home) = bridge_service()?;
        let refused_at = |refusal: fn(String) -> ListenRefusal| {
            ListenFailed::Refused(refusal(service.definition.display().to_string()))
        };
        match Installed::of(&service)?.pair_with() {
            Ok(PairWith { url, listen }) => {
                // Its overlay's address went, as when Tailscale is down:
                // nothing here answers there, and starting it would only wait
                // out PROBE_TIMEOUT.
                if let Err(error) = std::net::TcpListener::bind(SocketAddr::new(listen.ip(), 0)) {
                    if error.kind() == std::io::ErrorKind::AddrNotAvailable {
                        return Err(ListenFailed::Refused(ListenRefusal::AddressGone {
                            address: listen.ip().to_string(),
                        }));
                    }
                }
                if answers(listen).await {
                    return bridge_answers(listen)
                        .map(|()| MeshListenResponse::already(url.to_string()));
                }
                let starting = service.clone();
                run_blocking(move || starting.start().map_err(anyhow::Error::from))
                    .await
                    .map_err(not_started)?;
                once_started(&service, &home, listen, url).await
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
            Err(NoPairWith::Unreadable(error)) => {
                tracing::warn!(
                    error = %format!("{error:#}"),
                    "could not read the bridge's setup record"
                );
                Err(refused_at(|path| ListenRefusal::SetUpByEarlierRho { path }))
            }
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
        let text = setup_service::render(service, &service_spec(&plan, None)?, home)?;
        let installing = service.clone();
        let listen = plan.listen;
        run_blocking(move || {
            install(&installing, &text, listen).map_err(|failed| match failed {
                InstallFailed::ByHand(path) => ListenFailed::Refused(ListenRefusal::SavedByHand {
                    path: path.display().to_string(),
                }),
                InstallFailed::PortTaken(address, _) => {
                    ListenFailed::Refused(ListenRefusal::PortTaken {
                        address: address.to_string(),
                    })
                }
                InstallFailed::Unreadable(error) => ListenFailed::Failed(error),
                InstallFailed::NotStarted(error) => not_started(error),
            })
        })
        .await?;
        once_started(service, home, plan.listen, plan.url).await
    }

    /// The answer once the service manager started the bridge `service`,
    /// reached at `url`: when it takes connections on `listen`, with what
    /// keeps it running.
    async fn once_started(
        service: &ServiceFiles,
        home: &Path,
        listen: SocketAddr,
        url: BridgeUrl,
    ) -> Result<MeshListenResponse, ListenFailed> {
        started(service, home, listen).await?;
        let notes = keep_running(service).await?;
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
            let keyring = keyring_warning(&keeping).unwrap_or_else(|error| {
                tracing::warn!(error = %format!("{error:#}"), "could not read the credential store setting");
                None
            });
            Ok(linger.note().into_iter().chain(keyring.map(str::to_owned)).collect())
        })
        .await
    }

    /// Whether something takes a connection on `listen` now.
    async fn answers(listen: SocketAddr) -> bool {
        matches!(
            tokio::time::timeout(LISTENING_TIMEOUT, tokio::net::TcpStream::connect(listen)).await,
            Ok(Ok(_))
        )
    }

    /// Waits until the bridge `service` started takes connections on
    /// `listen`, at most [`PROBE_TIMEOUT`].
    async fn started(
        service: &ServiceFiles,
        home: &Path,
        listen: SocketAddr,
    ) -> Result<(), ListenFailed> {
        let started = std::time::Instant::now();
        while started.elapsed() < PROBE_TIMEOUT {
            if answers(listen).await {
                return bridge_answers(listen);
            }
            tokio::time::sleep(PROBE_INTERVAL).await;
        }
        Err(ListenFailed::Refused(ListenRefusal::NotStarted {
            why: format!(
                "it took no connection on {listen} within PROBE_TIMEOUT ({PROBE_TIMEOUT:?}); see {}",
                setup_service::log_location(service, home)
            ),
        }))
    }

    /// Whether what took a connection on `listen` is this rho home's
    /// bridge, which records its store before it listens, and not another
    /// program on its port.
    fn bridge_answers(listen: SocketAddr) -> Result<(), ListenFailed> {
        let paths = crate::daemon::DaemonPaths::of_this_process()?;
        if bridge_store::runs(&paths.home)? {
            Ok(())
        } else {
            Err(ListenFailed::Refused(ListenRefusal::PortTaken {
                address: listen.to_string(),
            }))
        }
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
}
