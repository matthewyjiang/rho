//! Which credential store the token commands write to: the one the daemon's
//! open addresses, or a server a person runs, read the tokens from. A token
//! written to another would never work, and one revoked in another would go
//! on working. The shell's own choice may be another one, as neither the
//! daemon nor a service has its environment.

use std::{path::PathBuf, sync::Arc};

use rho_providers::credentials::{CredentialStore, CredentialStoreBackend};

use super::{
    daemon_http::bridge_store,
    daemon_listen::record,
    mcp_server::{
        running_http,
        token_store::{self, StoredSet},
        watch,
    },
};
use crate::{
    credential_store,
    daemon::{self, DaemonPaths},
};

/// The stores of one kind of tokens.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct TokenStores {
    home: PathBuf,
    /// Never empty. The first is where a new token goes. The others are read
    /// too, or may be, so a token is removed from each.
    backends: Vec<CredentialStoreBackend>,
}

impl TokenStores {
    /// Those of devices and linked machines, read by a bridge. `own` is the
    /// store this command would use.
    pub(super) fn of_devices(own: CredentialStoreBackend) -> anyhow::Result<Self> {
        let paths = DaemonPaths::of_this_process()?;
        let running = bridge_store::running_on(&paths.home)?.map(|bridges| bridges.backend);
        let recorded = recorded(&paths, |entry| entry.serves_bridge())?;
        let read = running.into_iter().chain(recorded);
        Ok(Self::first_of(paths.home, read, own))
    }

    /// Those of MCP clients, and what else an MCP server reads: its webhooks
    /// and remotes.
    pub(super) fn of_mcp(own: CredentialStoreBackend) -> anyhow::Result<Self> {
        let paths = DaemonPaths::of_this_process()?;
        let running = running_http(&paths.home.join(watch::DIR))?;
        let daemon = daemon::lock_holder(&paths)
            .record()
            .map(|daemon| daemon.pid);
        let (daemons, apart): (Vec<_>, Vec<_>) = running
            .servers
            .into_iter()
            .partition(|server| Some(server.pid) == daemon);
        let unsure = running.unread > 0
            || daemons
                .iter()
                .chain(&apart)
                .any(|server| server.credential_store.is_none());
        let of = |server: &super::mcp_server::RunningHttp| server.credential_store;
        let read = daemons
            .iter()
            .filter_map(of)
            .chain(recorded(&paths, |entry| entry.serves_mcp())?)
            .chain(apart.iter().filter_map(of));
        let mut stores = Self::first_of(paths.home, read, own);
        if unsure {
            stores.also(CredentialStoreBackend::Os);
            stores.also(CredentialStoreBackend::File);
        }
        Ok(stores)
    }

    fn first_of(
        home: PathBuf,
        read: impl Iterator<Item = CredentialStoreBackend>,
        own: CredentialStoreBackend,
    ) -> Self {
        let backends = Vec::new();
        let mut stores = Self { home, backends };
        for backend in read {
            stores.also(backend);
        }
        // Where the command put tokens before anything read them, and where
        // a server that just restarts, so is in no list, may read them.
        stores.also(own);
        stores
    }

    fn also(&mut self, backend: CredentialStoreBackend) {
        if !self.backends.contains(&backend) {
            self.backends.push(backend);
        }
    }

    /// The store new tokens go to, opened.
    pub(super) fn store(&self) -> anyhow::Result<Arc<dyn CredentialStore>> {
        self.open(self.backends[0])
    }

    /// Changes the set in the store new tokens go to.
    pub(super) fn update<S: StoredSet, T>(
        &self,
        change: impl FnOnce(&mut S) -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
        token_store::update_in(&*self.store()?, change)
    }

    /// Has `remove` take something out of the set in every store; whether it
    /// was in one. Fails where a store could not be changed, once it was
    /// taken out of the others.
    pub(super) fn remove<S: StoredSet>(
        &self,
        remove: impl Fn(&mut S) -> bool,
    ) -> anyhow::Result<bool> {
        let mut removed = false;
        let mut failed = None;
        for &backend in &self.backends {
            let taken = self
                .open(backend)
                .and_then(|store| token_store::update_in(&*store, |set| Ok(remove(set))));
            match taken {
                Ok(taken) => removed |= taken,
                Err(error) => {
                    failed = Some(error.context(format!(
                        "could not look in the {} credential store",
                        backend.as_str()
                    )));
                }
            }
        }
        failed.map_or(Ok(removed), Err)
    }

    fn open(&self, backend: CredentialStoreBackend) -> anyhow::Result<Arc<dyn CredentialStore>> {
        Ok(bridge_store::open_backend(&self.home, backend)?)
    }
}

/// The store the daemon reads, or its next start will, where its listen
/// record has an address that `serves`.
fn recorded(
    paths: &DaemonPaths,
    serves: fn(&record::ListenAddress) -> bool,
) -> anyhow::Result<Option<CredentialStoreBackend>> {
    let record = record::read(&paths.state_dir)?;
    Ok(record
        .filter(|record| record.addresses.iter().any(serves))
        .map(|record| {
            // The daemon's own: not this shell's `RHO_CREDENTIAL_STORE`.
            record
                .credential_store
                .unwrap_or_else(|| credential_store::current_selection(None).backend)
        }))
}

/// Whether something beside the daemon, whose pid is `daemon`, serves MCP
/// over HTTP: a server that runs, or the service the docs have a person save.
/// Blocking.
pub(super) fn mcp_served_apart(
    home: &std::path::Path,
    daemon: Option<u32>,
) -> anyhow::Result<bool> {
    let running = running_http(&home.join(watch::DIR))?;
    if running
        .servers
        .iter()
        .any(|server| Some(server.pid) != daemon)
    {
        return Ok(true);
    }
    let Some(home) = crate::paths::home_dir() else {
        return Ok(false);
    };
    let xdg_config_home = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    Ok(daemon::find_services(&home, xdg_config_home)
        .iter()
        .any(daemon::ServiceFiles::runs_mcp_server))
}

#[cfg(test)]
#[path = "token_stores_tests.rs"]
mod tests;
