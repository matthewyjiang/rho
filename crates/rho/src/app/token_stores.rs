//! Which credential store the token commands write to: the one the daemon's
//! open addresses, or a server a person runs, read the tokens from. A token
//! written to another would never work, and one revoked in another would go
//! on working. The shell's own choice may be another one, as neither the
//! daemon nor a service has its environment.

use std::{path::PathBuf, sync::Arc};

use anyhow::Context as _;
use rho_providers::credentials::{CredentialStore, CredentialStoreBackend};

use super::{
    daemon_http::{
        bridge_store,
        tokens::{DaemonTokenRecord, DaemonTokenSet},
    },
    daemon_listen::record::{self, Serves},
    mcp_server::{
        running_http,
        token_store::{self, StoredSet},
        tokens::{TokenRecord, TokenSet},
        watch,
    },
};
use crate::{
    credential_store,
    daemon::{self, DaemonPaths},
};

/// A set of tokens, each with a name and a secret's hash.
pub(super) trait Tokens: StoredSet {
    type Token: Clone;

    fn named(&mut self, name: &str) -> Option<&mut Self::Token>;
}

impl Tokens for TokenSet {
    type Token = TokenRecord;

    fn named(&mut self, name: &str) -> Option<&mut TokenRecord> {
        self.tokens.iter_mut().find(|token| token.name == name)
    }
}

impl Tokens for DaemonTokenSet {
    type Token = DaemonTokenRecord;

    fn named(&mut self, name: &str) -> Option<&mut DaemonTokenRecord> {
        self.tokens.iter_mut().find(|token| token.name == name)
    }
}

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
        let running = bridge_store::running_on(&paths.home);
        let known = daemon_pid(&paths)
            .zip(running.as_ref().ok().and_then(Option::as_ref))
            .is_some_and(|(daemon, bridges)| bridges.names(daemon));
        let read = match running {
            Ok(bridges) => bridges.map(|bridges| Some(bridges.backend)),
            Err(_) => Some(None),
        };
        let recorded = recorded(&paths, Serves::bridge, known);
        let read = read.into_iter().chain(recorded).chain(remembered(&paths));
        Ok(Self::read_by(paths.home, read, own))
    }

    /// Those of MCP clients, and what else an MCP server reads: its webhooks
    /// and remotes.
    pub(super) fn of_mcp(own: CredentialStoreBackend) -> anyhow::Result<Self> {
        let paths = DaemonPaths::of_this_process()?;
        let daemon = daemon_pid(&paths);
        let running = running_http(&paths.home.join(watch::DIR));
        let (servers, unread) = match running {
            Ok(running) => (running.servers, running.unread > 0),
            Err(_) => (Vec::new(), true),
        };
        let (daemons, apart): (Vec<_>, Vec<_>) = servers
            .into_iter()
            .partition(|server| Some(server.pid) == daemon);
        let known = daemons.iter().any(|there| there.credential_store.is_some());
        let recorded = recorded(&paths, Serves::mcp, known);
        let of = |server: super::mcp_server::RunningHttp| server.credential_store;
        let read = daemons
            .into_iter()
            .map(of)
            .chain(recorded)
            .chain(apart.into_iter().map(of))
            .chain(unread.then_some(None))
            .chain(remembered(&paths));
        Ok(Self::read_by(paths.home, read, own))
    }

    /// The stores `read`, each `None` one of a reader that does not say which,
    /// so any store may be it, and `own`: where the command put tokens before
    /// anything read them, and where a server that just restarts, so is in no
    /// list, may read them.
    fn read_by(
        home: PathBuf,
        read: impl Iterator<Item = Option<CredentialStoreBackend>>,
        own: CredentialStoreBackend,
    ) -> Self {
        let (known, unknown): (Vec<_>, Vec<_>) = read.partition(Option::is_some);
        let any = [CredentialStoreBackend::Os, CredentialStoreBackend::File];
        let any = any.into_iter().filter(|_| !unknown.is_empty());
        let mut backends = Vec::new();
        for backend in known.into_iter().flatten().chain([own]).chain(any) {
            if !backends.contains(&backend) {
                backends.push(backend);
            }
        }
        Self { home, backends }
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

    /// Has `rotate` give the token `name` a new secret in the store new tokens
    /// go to, and what it answers. Another store that has the token gets the
    /// same one, so what reads that store takes the new secret too, and the
    /// old one nowhere; the second answer says where that failed.
    pub(super) fn rotate<S: Tokens, T>(
        &self,
        name: &str,
        rotate: impl FnOnce(&mut S) -> anyhow::Result<T>,
    ) -> anyhow::Result<(T, anyhow::Result<()>)> {
        let (made, token) = self.update(|set: &mut S| {
            let made = rotate(set)?;
            let token = set.named(name).context("no token was made")?.clone();
            Ok((made, token))
        })?;
        let elsewhere = self.each(&self.backends[1..], |set: &mut S| {
            if let Some(there) = set.named(name) {
                *there = token.clone();
            }
        });
        Ok((made, elsewhere))
    }

    /// Moves the MCP token `name`, made while its stores were `made_in`, to
    /// the store new tokens go to by now: once the daemon serves MCP clients,
    /// that is the one it reads, which it does not say before. None is left
    /// behind, as revoking it later might not look there. The second answer
    /// says where that failed.
    pub(super) fn take_over(
        &self,
        name: &str,
        made_in: &Self,
    ) -> anyhow::Result<anyhow::Result<()>> {
        let before = made_in.backends[0];
        if self.backends[0] == before {
            return Ok(Ok(()));
        }
        let mut made = TokenSet::load(&*made_in.store()?)?;
        // Revoked since.
        let Some(token) = made.named(name) else {
            return Ok(Ok(()));
        };
        self.update(|set: &mut TokenSet| {
            set.tokens.retain(|there| there.name != name);
            set.tokens.push(token.clone());
            Ok(())
        })?;
        Ok(self.each(&[before], |set: &mut TokenSet| {
            set.tokens.retain(|there| there.name != name);
        }))
    }

    /// Has `remove` take something out of the set in every store; whether it
    /// was in one. Fails where a store could not be changed, once it was
    /// taken out of the others.
    pub(super) fn remove<S: StoredSet>(
        &self,
        remove: impl Fn(&mut S) -> bool,
    ) -> anyhow::Result<bool> {
        let mut removed = false;
        self.each(&self.backends, |set| removed |= remove(set))?;
        Ok(removed)
    }

    /// Has `change` change the set in each store of `backends`. Fails where
    /// one could not be changed, once the others are.
    fn each<S: StoredSet>(
        &self,
        backends: &[CredentialStoreBackend],
        mut change: impl FnMut(&mut S),
    ) -> anyhow::Result<()> {
        let mut failed = Ok(());
        for &backend in backends {
            let changed = self.open(backend).and_then(|store| {
                token_store::update_in(&*store, |set| {
                    change(set);
                    Ok(())
                })
            });
            if let Err(error) = changed {
                failed = Err(error.context(format!(
                    "could not look in the {} credential store",
                    backend.as_str()
                )));
            }
        }
        failed
    }

    fn open(&self, backend: CredentialStoreBackend) -> anyhow::Result<Arc<dyn CredentialStore>> {
        Ok(bridge_store::open_backend(&self.home, backend)?)
    }
}

/// The running daemon's pid.
fn daemon_pid(paths: &DaemonPaths) -> Option<u32> {
    daemon::lock_holder(paths).record().map(|daemon| daemon.pid)
}

/// The store the daemon reads, or its next start will, where its listen
/// record has an address that `serves`; `Some(None)` where the record does
/// not read. A record that leaves it to the daemon names none where the
/// running one's is `known`, as only that one has its environment.
fn recorded(
    paths: &DaemonPaths,
    serves: fn(Serves) -> bool,
    known: bool,
) -> Option<Option<CredentialStoreBackend>> {
    let Ok(record) = record::read(&paths.state_dir) else {
        return Some(None);
    };
    let record = record.filter(|record| record.serves(serves))?;
    match record.credential_store {
        None if known => None,
        // Not this shell's `RHO_CREDENTIAL_STORE`.
        None => Some(Some(credential_store::current_selection(None).backend)),
        named => Some(named),
    }
}

/// The store that keeps the tokens while the machine listens nowhere, for
/// when it does again.
fn remembered(paths: &DaemonPaths) -> Option<Option<CredentialStoreBackend>> {
    let record = record::read(&paths.state_dir).ok().flatten();
    let record = record.filter(|record| record.addresses.is_empty())?;
    record.credential_store.map(Some)
}

#[cfg(test)]
#[path = "token_stores_tests.rs"]
mod tests;
