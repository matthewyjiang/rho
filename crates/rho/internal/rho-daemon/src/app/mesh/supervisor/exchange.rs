//! What the daemon exchanges with a linked machine while the two are
//! connected ([`Exchange`]). The supervisor knows only when it may run: it
//! starts with each connection and is dropped as soon as that connection is
//! no longer the link, or its machine no longer linked.

use std::{collections::BTreeMap, future::Future, sync::Arc};

use futures_util::future::BoxFuture;
use rho_protocol::{Client, DaemonId, DaemonIdentity, LinkGrant};
use tokio::sync::watch;

use super::Inner;
use crate::app::mesh::store::LinkSet;

/// What this machine lets each linked machine do here, by its daemon's id.
pub(super) type Grants = BTreeMap<DaemonId, LinkGrant>;

/// Runs over each live connection. One that returns runs no more on that
/// connection, which stays up.
pub(crate) type Exchange = Arc<dyn Fn(Exchanging) -> BoxFuture<'static, ()> + Send + Sync>;

/// The connection an [`Exchange`] runs over.
pub(crate) struct Exchanging {
    /// The machine at the other end, as this machine's link names it.
    pub(crate) machine: DaemonIdentity,
    pub(crate) client: Arc<Client>,
    /// Changes whenever a machine is linked or unlinked, or may do more or
    /// less here than before.
    pub(crate) grants: GrantsChanged,
}

/// Tells when what any machine may do here changes, not what it may do:
/// that is read from the links as it is needed.
pub(crate) struct GrantsChanged(watch::Receiver<Grants>);

impl GrantsChanged {
    /// Resolves once a grant changed since this last did.
    pub(crate) async fn changed(&mut self) {
        if self.0.changed().await.is_err() {
            // The links are gone, and so is whatever runs over them.
            std::future::pending().await
        }
    }
}

impl Inner {
    /// Tells every exchange when what `links` lets machines do here
    /// changed.
    pub(super) fn note_grants(&self, links: &LinkSet) {
        let grants: Grants = links
            .kept()
            .map(|link| (link.peer.id.clone(), link.may_here.clone()))
            .collect();
        self.grants.send_if_modified(|noted| {
            let changed = *noted != grants;
            *noted = grants;
            changed
        });
    }

    /// The daemon's exchange with `machine` over `client`, for as long as
    /// it is polled.
    pub(super) fn exchange(
        &self,
        machine: &DaemonIdentity,
        client: &Arc<Client>,
    ) -> impl Future<Output = ()> + Send + 'static {
        let exchange = (self.exchange)(Exchanging {
            machine: machine.clone(),
            client: Arc::clone(client),
            grants: GrantsChanged(self.grants.subscribe()),
        });
        async move {
            exchange.await;
            // The end of any upkeep ends the connection (`carry`).
            std::future::pending().await
        }
    }
}
