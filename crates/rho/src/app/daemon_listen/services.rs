//! The one bridge and the one MCP server behind the addresses: each starts
//! with the first address that serves it and ends with the last, on the
//! credential store and the settings the record named then.

use std::{path::PathBuf, sync::Arc, time::Duration};

use rho_providers::credentials::{CredentialStore, CredentialStoreBackend};
use tokio::task::{JoinHandle, JoinSet};

use super::{
    hosted::Hosted,
    record::{ListenRecord, Serves},
};
use crate::{
    app::{
        daemon_http::{
            bridge_store::OpenedOnUse,
            hosted::{HostedBridge, RECHECK_INTERVAL},
        },
        mcp_server::{self, token_store::Accounts, HttpMcp, Settings},
    },
    daemon::Pipes,
};

/// The daemon's own credential store now, read from its config. Blocking.
pub(super) type OwnStore = Arc<dyn Fn() -> CredentialStoreBackend + Send + Sync>;

/// What the services run on.
pub(super) struct Services {
    home: PathBuf,
    state_dir: PathBuf,
    pipes: Pipes,
    own_store: OwnStore,
    hosted: Hosted,
    /// Of every token, code and link, from the first address on until the
    /// last is gone.
    store: Option<Store>,
    /// What the MCP server that runs was set to.
    mcp_settings: Option<Settings>,
    /// The MCP server being started, which may hold the webhook watches
    /// already: a change can be cut short meanwhile.
    starting_mcp: Option<JoinHandle<HttpMcp>>,
    /// Each keeps the reasons a service refuses its clients true, and ends as
    /// it drops.
    watching_bridge: JoinSet<()>,
    watching_mcp: JoinSet<()>,
}

struct Store {
    backend: CredentialStoreBackend,
    store: Arc<dyn CredentialStore>,
}

/// What of the record waits for a restart of the daemon, as an address that
/// stays as it is uses what was there before.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Waits {
    pub(super) store: bool,
    pub(super) mcp: bool,
}

impl Services {
    pub(super) fn new(
        home: PathBuf,
        state_dir: PathBuf,
        pipes: Pipes,
        own_store: OwnStore,
    ) -> Self {
        Self {
            home,
            state_dir,
            pipes,
            own_store,
            hosted: Hosted::new(/*bridge*/ None, /*mcp*/ None),
            store: None,
            mcp_settings: None,
            starting_mcp: None,
            watching_bridge: JoinSet::new(),
            watching_mcp: JoinSet::new(),
        }
    }

    pub(super) fn hosted(&self) -> &Hosted {
        &self.hosted
    }

    /// Where the tokens, codes and links are, while an address is served.
    pub(super) fn backend(&self) -> Option<CredentialStoreBackend> {
        self.store.as_ref().map(|store| store.backend)
    }

    /// The store the MCP server reads, while one runs.
    pub(super) fn mcp_store(&self) -> Option<Arc<dyn CredentialStore>> {
        self.hosted.mcp.as_ref()?;
        self.store.as_ref().map(|store| Arc::clone(&store.store))
    }

    /// Runs what `record` asks for and nothing else, but what `kept`, served
    /// by the addresses that stay as they are, still uses, and says what waits
    /// for those. Ending a service waits at most `limit` for the disk.
    pub(super) async fn fit(
        &mut self,
        record: &ListenRecord,
        kept: &[Serves],
        limit: Duration,
    ) -> anyhow::Result<Waits> {
        let mut waits = Waits::default();
        let (bridge, mcp) = (record.serves(Serves::bridge), record.serves(Serves::mcp));
        if !bridge && !mcp {
            self.end(limit).await;
            return Ok(waits);
        }
        let backend = match record.credential_store {
            Some(backend) => backend,
            None => {
                let own_store = Arc::clone(&self.own_store);
                tokio::task::spawn_blocking(move || own_store()).await?
            }
        };
        if self.backend().is_some_and(|now| now != backend) {
            if !kept.is_empty() {
                waits.store = true;
            } else {
                self.end(limit).await;
            }
        }
        if !bridge {
            self.end_bridge();
        }
        let runs = self.mcp_settings.as_ref();
        if runs.is_some_and(|settings| !mcp || *settings != record.mcp) {
            if kept.iter().any(|kept| kept.mcp()) {
                waits.mcp = true;
            } else {
                self.end_mcp(limit).await;
            }
        }
        let store = self.store.get_or_insert_with(|| Store {
            backend,
            store: Arc::new(OpenedOnUse::new(self.home.clone(), backend)),
        });
        // Not `backend`, where that waits.
        let backend = store.backend;
        let accounts = Accounts::of(Arc::clone(&store.store));
        if bridge && self.hosted.bridge.is_none() {
            let bridge =
                HostedBridge::new(self.pipes.clone(), accounts.clone(), self.state_dir.clone());
            let tokens = Arc::clone(bridge.tokens());
            self.watching_bridge
                .spawn(tokens.watch("connections from other machines", RECHECK_INTERVAL));
            self.hosted.bridge = Some(bridge);
        }
        if mcp && self.hosted.mcp.is_none() {
            let settings = record.mcp.clone();
            let dir = self.home.join(mcp_server::watch::DIR);
            // Reads the config and the webhook watches.
            let starting = self.starting_mcp.insert(tokio::task::spawn_blocking({
                let settings = settings.clone();
                move || {
                    let terms = settings.resolve(/*config*/ None);
                    HttpMcp::in_daemon(accounts, backend, terms, dir)
                }
            }));
            let started = starting.await;
            self.starting_mcp = None;
            let mcp = Arc::new(started?);
            let tokens = Arc::clone(mcp.tokens());
            self.watching_mcp
                .spawn(tokens.watch("MCP clients", RECHECK_INTERVAL));
            self.hosted.mcp = Some(mcp);
            self.mcp_settings = Some(settings);
        }
        Ok(waits)
    }

    fn end_bridge(&mut self) {
        self.watching_bridge = JoinSet::new();
        self.hosted.bridge = None;
    }

    /// Ends the MCP server, also one just starting, which gives up its
    /// webhook watches, so that the next one resumes them: of this daemon, or
    /// of the next, which may start once this one's lock is gone. Waits at
    /// most `limit` for the disk. Dropped before it ends, it can be called
    /// again.
    async fn end_mcp(&mut self, limit: Duration) {
        self.watching_mcp = JoinSet::new();
        let given_up = tokio::time::timeout(limit, async {
            if let Some(starting) = &mut self.starting_mcp {
                let started = starting.await;
                self.starting_mcp = None;
                self.hosted.mcp = Some(Arc::new(started?));
            }
            match self.hosted.mcp.clone() {
                Some(mcp) => tokio::task::spawn_blocking(move || mcp.close()).await,
                None => Ok(()),
            }
        });
        match given_up.await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::error!(%error, "giving up the webhook watches broke off"),
            Err(_elapsed) => tracing::warn!(
                "still writing the webhook watches after CLOSE_TIMEOUT ({limit:?}); the next MCP server may start without them"
            ),
        }
        self.starting_mcp = None;
        self.hosted.mcp = None;
        self.mcp_settings = None;
    }

    /// Ends every service, and waits at most `limit` for the webhook watches.
    pub(super) async fn end(&mut self, limit: Duration) {
        self.end_bridge();
        self.end_mcp(limit).await;
        self.store = None;
    }
}
