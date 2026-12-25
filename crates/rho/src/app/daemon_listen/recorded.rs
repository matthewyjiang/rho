//! The daemon recorded as the bridge on the addresses it serves one on
//! ([`bridge_store`]), so that whatever acts on its devices and links reads
//! and writes the store it reads.

use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

use anyhow::Context as _;
use rho_providers::credentials::CredentialStoreBackend;
use rho_sdk::CancellationToken;

use crate::app::daemon_http::bridge_store::{self, Recording};

/// The addresses the daemon is recorded as the bridge on. A change of the
/// record can hang, and runs on when whoever asked for it no longer waits.
#[derive(Clone)]
pub(super) struct RecordedAddresses {
    state_dir: PathBuf,
    /// Held while the record changes, so only ever locked where blocking is
    /// fine. `None` once the daemon took its addresses back: a change that
    /// comes later must not record them again.
    kept: Arc<Mutex<Option<Kept>>>,
}

#[derive(Default)]
struct Kept {
    listed: Vec<Listed>,
    /// Where the tokens are of the address recorded last, whose store stays
    /// named once none is left.
    backend: Option<CredentialStoreBackend>,
}

#[derive(Clone)]
struct Listed {
    claim: Claim,
    address: SocketAddr,
}

/// The place in the record of one address the daemon was asked to listen
/// on. Its own, though another be bound to the same address: the one that
/// takes its socket over.
#[derive(Clone)]
pub(super) struct Claim(Arc<ClaimedFor>);

struct ClaimedFor {
    /// Where its tokens are.
    backend: CredentialStoreBackend,
    /// Cancelled once it is taken away.
    gone: CancellationToken,
}

impl Claim {
    pub(super) fn new(backend: CredentialStoreBackend, gone: CancellationToken) -> Self {
        Self(Arc::new(ClaimedFor { backend, gone }))
    }

    fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl RecordedAddresses {
    pub(super) fn new(state_dir: PathBuf) -> Self {
        Self {
            state_dir,
            kept: Arc::new(Mutex::new(Some(Kept::default()))),
        }
    }

    /// Records `address` as that of `claim`, unless that was taken away
    /// meanwhile: the record may name another store by then.
    pub(super) async fn add(&self, claim: &Claim, address: SocketAddr) -> anyhow::Result<()> {
        let claim = claim.clone();
        self.change(move |state_dir, kept| {
            if claim.0.gone.is_cancelled() {
                return Ok(());
            }
            let backend = claim.0.backend;
            let mut now = kept.listed.clone();
            now.retain(|listed| !listed.claim.is(&claim));
            now.push(Listed { claim, address });
            write(state_dir, backend, &now)?;
            *kept = Kept {
                listed: now,
                backend: Some(backend),
            };
            Ok(())
        })
        .await
    }

    /// Takes back what is recorded for `claims`. The store of the address
    /// recorded last stays named.
    pub(super) async fn remove(&self, claims: Vec<Claim>) {
        let removed = self.change(move |state_dir, kept| {
            let before = kept.listed.len();
            // Not listed any more though this write fails: the next leaves
            // it out.
            kept.listed
                .retain(|listed| !claims.iter().any(|claim| claim.is(&listed.claim)));
            match kept.backend {
                Some(backend) if kept.listed.len() < before => {
                    write(state_dir, backend, &kept.listed)
                }
                _ => Ok(()),
            }
        });
        if let Err(error) = removed.await {
            tracing::warn!("could not take back a listening address: {error:#}");
        }
    }

    async fn change(
        &self,
        change: impl FnOnce(&Path, &mut Kept) -> anyhow::Result<()> + Send + 'static,
    ) -> anyhow::Result<()> {
        let Self { state_dir, kept } = self.clone();
        tokio::task::spawn_blocking(move || {
            let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
            change(&state_dir, kept.as_mut().context("the daemon is stopping")?)
        })
        .await?
    }

    /// Takes back every address, for good, as the daemon stops serving.
    pub(super) async fn withdraw(&self) {
        let Self { state_dir, kept } = self.clone();
        let withdrawn = tokio::task::spawn_blocking(move || {
            let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
            *kept = None;
            bridge_store::withdraw(&state_dir, std::process::id())
        });
        if let Err(error) = withdrawn.await.map_err(Into::into).and_then(|done| done) {
            tracing::warn!("could not take back where the daemon listened: {error:#}");
        }
    }
}

/// Records the daemon as the bridge on the addresses `listed`, reading its
/// tokens from `backend`.
fn write(
    state_dir: &Path,
    backend: CredentialStoreBackend,
    listed: &[Listed],
) -> anyhow::Result<()> {
    // One whose socket another took over is there twice, until it is removed.
    let mut addresses: Vec<_> = listed.iter().map(|listed| listed.address).collect();
    addresses.sort_unstable();
    addresses.dedup();
    let daemon = Recording {
        backend,
        pid: std::process::id(),
        predecessor: None,
    };
    bridge_store::record(state_dir, daemon, &addresses)
}
