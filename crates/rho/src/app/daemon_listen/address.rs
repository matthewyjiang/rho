//! One address the record asks for: the task that listens on it, and how it
//! is taken away.

use std::{future::Future, net::TcpListener, sync::Arc};

use anyhow::Context as _;
use rho_providers::credentials::CredentialStoreBackend;
use rho_sdk::CancellationToken;
use tokio::task::JoinHandle;

use super::{
    hosted::HostedOn,
    record::ListenAddress,
    recorded::{Claim, RecordedAddresses},
    state::AddressState,
    RETRY_INTERVAL,
};
use crate::{app::daemon_http::hosted::AddressEnd, daemon::Shutdown};

/// An address the record asked for as this one was set up.
pub(super) struct Open {
    pub(super) entry: ListenAddress,
    pub(super) state: Arc<AddressState>,
    /// `None` for an entry that cannot be served, which `state` says.
    serving: Option<Serving>,
}

struct Serving {
    /// Cancelled to have `task` give up its socket.
    gone: CancellationToken,
    end: AddressEnd,
    claim: Claim,
    /// Ends with the socket, if the address was listened on then.
    task: JoinHandle<Option<TcpListener>>,
}

/// What an address leaves as it is taken away.
pub(super) struct Left {
    /// The socket, if it was listened on, where the connections made
    /// meanwhile wait.
    pub(super) socket: Option<TcpListener>,
    /// What ends the connections taken so far.
    pub(super) end: AddressEnd,
    /// Its place in the bridge's record.
    pub(super) claim: Claim,
}

impl Open {
    /// Has `entry` served as `served` says, whose tokens are in the store it
    /// says, recorded in `recorded`, on `handed` first if there is
    /// one, until the daemon stops serving or [`Self::stop`].
    pub(super) fn serve(
        entry: ListenAddress,
        served: anyhow::Result<(HostedOn, CredentialStoreBackend)>,
        recorded: RecordedAddresses,
        shutdown: &Shutdown,
        handed: Option<TcpListener>,
    ) -> Self {
        let serves = served.as_ref().ok().map(|(served, _)| served.refusing());
        let state = Arc::new(AddressState::new(&entry, serves));
        let serving = match served {
            Ok((served, backend)) => {
                let gone = CancellationToken::new();
                let end = served.end().clone();
                let claim = Claim::new(backend, gone.clone());
                let address = Address {
                    served,
                    state: Arc::clone(&state),
                    recorded,
                    claim: claim.clone(),
                    shutdown: shutdown.clone(),
                    gone: gone.clone(),
                };
                Some(Serving {
                    gone,
                    end,
                    claim,
                    task: tokio::spawn(address.serve(handed)),
                })
            }
            Err(error) => {
                state.down(format!("{error:#}"));
                None
            }
        };
        Self {
            entry,
            state,
            serving,
        }
    }

    /// Whether anything runs for it.
    pub(super) fn is_served(&self) -> bool {
        self.serving.is_some()
    }

    /// Resolves once it first listened, or could not, or was stopped.
    pub(super) fn tried(&self) -> impl Future<Output = ()> + Send + 'static {
        let state = Arc::clone(&self.state);
        let gone = self.serving.as_ref().map(|serving| serving.gone.clone());
        async move {
            let Some(gone) = gone else { return };
            tokio::select! {
                () = state.tried() => {}
                () = gone.cancelled() => {}
            }
        }
    }

    /// Stops taking connections. `None` for one that is not served, or was
    /// stopped already; dropped before it ends, it can be called again.
    pub(super) async fn stop(&mut self) -> Option<Left> {
        let serving = self.serving.as_mut()?;
        serving.gone.cancel();
        // It ends as it is told to, whatever it waits for then, and cut off
        // would lose its socket.
        let socket = (&mut serving.task).await.unwrap_or_else(|error| {
            // Not this task's to end with: sessions are saved beside it.
            tracing::error!(%error, "serving a network address broke off");
            None
        });
        let Serving { end, claim, .. } = self.serving.take()?;
        Some(Left { socket, end, claim })
    }
}

/// One address's task.
struct Address {
    served: HostedOn,
    state: Arc<AddressState>,
    recorded: RecordedAddresses,
    claim: Claim,
    shutdown: Shutdown,
    gone: CancellationToken,
}

impl Address {
    /// Resolves once the daemon stops serving, or the address was taken away.
    async fn ending(&self) {
        tokio::select! {
            () = self.shutdown.requested() => {}
            () = self.gone.cancelled() => {}
        }
    }

    /// Serves the address, on `handed` first if there is one, until its end,
    /// and gives its socket back, where connections wait meanwhile for
    /// whoever listens on it next.
    async fn serve(self, mut handed: Option<TcpListener>) -> Option<TcpListener> {
        loop {
            match self.serve_once(handed.take()).await {
                Ok(listener) => {
                    return listener
                        .into_std()
                        .inspect_err(
                            |error| tracing::warn!(%error, "could not hand on a network socket"),
                        )
                        .ok();
                }
                Err(error) => self.state.down(format!("{error:#}; trying again")),
            }
            tokio::select! {
                () = self.ending() => return None,
                () = tokio::time::sleep(RETRY_INTERVAL) => {}
            }
        }
    }

    /// Serves the address until its end, which returns its listener, or until
    /// that fails.
    async fn serve_once(
        &self,
        handed: Option<TcpListener>,
    ) -> anyhow::Result<tokio::net::TcpListener> {
        let listener = match handed {
            Some(socket) => tokio::net::TcpListener::from_std(socket),
            None => tokio::net::TcpListener::bind(self.state.asked).await,
        }
        .context("could not listen there")?;
        let bound = listener.local_addr()?;
        if self.served.bridge() {
            // Before the first connection, as a bridge does: whatever acts on
            // its devices reads the store it reads.
            tokio::select! {
                biased;
                // The record can hang, as while another process holds its lock.
                // The socket is there all the same, to be handed on.
                () = self.ending() => return Ok(listener),
                added = self.recorded.add(&self.claim, bound) => added?,
            }
        }
        // A home that hangs, as one on a network can, must not hold the stop.
        let _registration = tokio::select! {
            biased;
            () = self.ending() => return Ok(listener),
            registration = self.served.register(bound) => registration,
        };
        tracing::info!(address = %bound, "listening for other machines");
        self.state.listening(bound);
        let served = self.served.serve(&listener, self.ending()).await;
        if let Err(error) = served {
            tokio::select! {
                () = self.ending() => {}
                () = self.recorded.remove(vec![self.claim.clone()]) => {}
            }
            return Err(error).context("it stopped taking connections");
        }
        Ok(listener)
    }
}
