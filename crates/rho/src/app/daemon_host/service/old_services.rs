//! Moving the services of older servers into rho's own
//! ([`crate::app::old_servers`]): when the daemon may.

use rho_providers::credentials::CredentialStoreBackend;

use super::super::{work::MoveUnderWay, DaemonHost};
use crate::{
    app::old_servers::{Watch, LOOK_EVERY},
    daemon::own_service,
    daemon_service,
};

impl DaemonHost {
    /// Looks for old servers for as long as the daemon runs, and takes the
    /// place of each it can. For that it first moves into rho's own service,
    /// which it turns on where a person did not decide otherwise: the one
    /// after it, which the service started, then takes the addresses.
    /// `own_store` reads the credential store the daemon uses.
    pub(in crate::app) async fn replace_old_services(
        &self,
        own_store: impl Fn() -> CredentialStoreBackend + Send + Sync + 'static,
    ) {
        let (Some(service), Some(network)) = (&self.service, &self.network) else {
            return;
        };
        let old_servers = service.old_servers();
        let mut watch = Watch::new(own_store);
        let mut asked_for_service = false;
        loop {
            if own_service::in_service() {
                if let Some(_under_way) = self.begin_move() {
                    old_servers.resume(network).await;
                }
            }
            tokio::time::sleep(LOOK_EVERY).await;
            let ready = old_servers.look(&mut watch).await;
            if ready.is_empty() {
                continue;
            }
            if !own_service::in_service() {
                // Once, as one that did not work would not a minute later.
                if !asked_for_service {
                    asked_for_service = true;
                    // Its failure is logged.
                    let _ = service.change(daemon_service::turn_on_if_open).await;
                }
                continue;
            }
            for ready in ready {
                let Some(_under_way) = self.begin_move() else {
                    break;
                };
                old_servers.take(ready, &watch, network).await;
            }
        }
    }

    /// Has a restart that waits for the daemon to be idle wait for a move too,
    /// until what this returns drops. `None` while an update of rho runs or
    /// waits, whose restart would break the move off.
    fn begin_move(&self) -> Option<MoveUnderWay> {
        if self.upgrades.pending().is_some() || self.shutdown.is_requested() {
            return None;
        }
        self.machine
            .updates()
            .unless_held(|| self.work.moves.begin())
    }

    /// As an older rho waits to run in this one's place: has the old services
    /// start again by themselves, so that this machine stays reachable
    /// however this daemon ends. Whether nothing is left to do about it.
    pub(in crate::app::daemon_host) async fn prepare_older(&self) -> bool {
        let older = self
            .upgrades
            .pending()
            .is_some_and(|next| crate::update::version_is_newer(env!("CARGO_PKG_VERSION"), &next));
        match &self.service {
            Some(service) if older => service.old_servers().prepare_older().await,
            _ => true,
        }
    }
}
