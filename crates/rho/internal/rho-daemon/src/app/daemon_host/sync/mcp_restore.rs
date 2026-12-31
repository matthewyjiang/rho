//! The MCP servers a revert restores: each one's whole `config.toml` entry,
//! with the stored secrets the sync wrote for it.

use rho_protocol::{RevertOutcome, RpcError};
use rho_providers::credentials::CredentialStore;

use super::{
    revert::Pending,
    stored::{self, Journaled, NotSaved},
    SecretSync,
};
use crate::app::daemon_host::settings::ConfigStore;
use rho_sessions::config::{mcp_server, restore_mcp_servers, ConfigDocument};

/// A server a revert may restore, with its stored secrets.
struct Restoring {
    identity: String,
    pending: Pending,
    secrets: Journaled,
}

impl Restoring {
    /// Whether it still is, secrets included, what the sync wrote to `doc`.
    fn unchanged(&self, doc: &ConfigDocument) -> bool {
        let entry = mcp_server(doc, &self.identity);
        self.secrets.unchanged && self.pending.journaled.unchanged(entry.as_deref())
    }
}

impl SecretSync {
    /// Restores each of `servers`, by identity, that still holds what the
    /// sync wrote, its stored secrets included, or that its revert
    /// overwrites. They are saved together, so a file that would not load
    /// with them, or a secret that cannot be stored, fails each; when none
    /// is restored the file is left as it is.
    pub(super) async fn restore_servers(
        &self,
        settings: &ConfigStore,
        servers: Vec<(String, Pending)>,
    ) -> Vec<(usize, RevertOutcome)> {
        if servers.is_empty() {
            return Vec::new();
        }
        let all = servers
            .iter()
            .map(|(_, pending)| pending.index)
            .collect::<Vec<_>>();
        let edit = match settings.edit_mcp().await {
            Ok(edit) => edit,
            Err(error) => return failed(&all, &error.message),
        };
        // Read with the file locked, so what is compared is what is replaced.
        let read = self
            .offload(move |stores, _| Ok(read_secrets(stores.untracked, servers)))
            .await;
        let (read, mut outcomes) = match read {
            Ok(read) => read,
            Err(error) => return failed(&all, &error.message),
        };
        let (restoring, changed): (Vec<_>, Vec<_>) = read
            .into_iter()
            .partition(|server| server.pending.overwrite || server.unchanged(edit.doc()));
        outcomes.extend(
            changed
                .iter()
                .map(|server| (server.pending.index, RevertOutcome::Changed)),
        );
        if restoring.is_empty() {
            return outcomes;
        }
        let entries = restoring
            .iter()
            .map(|server| {
                let previous = server.pending.journaled.previous.clone();
                (server.identity.clone(), previous)
            })
            .collect::<Vec<_>>();
        let indexes = restoring
            .iter()
            .map(|server| server.pending.index)
            .collect::<Vec<_>>();
        let secrets = restoring
            .into_iter()
            .flat_map(|server| server.secrets.restores)
            .collect();
        let saved = match edit.apply(|doc| restore_mcp_servers(doc, &entries)) {
            Ok(applied) => self.save_servers(applied, secrets).await,
            Err(error) => Err(NotSaved {
                error,
                put_back: true,
            }),
        };
        outcomes.extend(match saved {
            Ok(_) => indexes
                .into_iter()
                .map(|index| (index, RevertOutcome::Restored))
                .collect(),
            Err(NotSaved {
                error,
                put_back: true,
            }) => failed(&indexes, &error.message),
            Err(NotSaved {
                error,
                put_back: false,
            }) => failed(
                &indexes,
                &format!(
                    "{}; what was there could not be put back either: revert it again with `overwrite`",
                    error.message
                ),
            ),
        });
        outcomes
    }
}

/// Reads what `store` holds for the secrets each of `servers` restores with.
/// One whose secrets cannot be read fails alone.
fn read_secrets(
    store: &dyn CredentialStore,
    servers: Vec<(String, Pending)>,
) -> (Vec<Restoring>, Vec<(usize, RevertOutcome)>) {
    let mut read = Vec::with_capacity(servers.len());
    let mut unread = Vec::new();
    for (identity, pending) in servers {
        match stored::journaled(store, &identity, pending.journaled.place.stored_secrets()) {
            Ok(secrets) => read.push(Restoring {
                identity,
                pending,
                secrets,
            }),
            Err(RpcError { message, .. }) => unread.extend(failed(&[pending.index], &message)),
        }
    }
    (read, unread)
}

/// The outcome of each server at `indexes`, none restored because of
/// `message`.
fn failed(indexes: &[usize], message: &str) -> Vec<(usize, RevertOutcome)> {
    indexes
        .iter()
        .map(|index| {
            let message = format!("could not restore it: {message}");
            (*index, RevertOutcome::Failed { message })
        })
        .collect()
}
