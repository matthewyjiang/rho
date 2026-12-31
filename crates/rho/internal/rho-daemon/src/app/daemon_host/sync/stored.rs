//! The secrets MCP servers read from the credential store, saved together
//! with the servers that read them: what both a set and a revert do once
//! they know which values each server's secrets go from and to.
//!
//! A server reads a secret by its own identity and the secret's name, so a
//! secret on disk beside the wrong server is sent to wherever that server
//! points. [`SecretSync::save_servers`] therefore deletes the secrets the
//! servers held before it saves `config.toml`, and writes the new ones
//! after, with the file locked throughout. A crash between two steps leaves
//! a server that waits for its secret, never one with another's.

use std::sync::Arc;

use rho_protocol::{ConfigRevision, RpcError};
use rho_providers::credentials::CredentialStore;
use zeroize::Zeroizing;

use super::{journal::StoredSecret, SecretSync};
use crate::app::daemon_host::{mcp_secrets::store_error, settings::AppliedMcpEdit};
use rho_sessions::{
    app::credential_writes::redacted,
    tools::mcp::{secrets, McpSightings},
};

/// One stored secret that changes with its server.
pub(super) struct StoredChange {
    pub(super) server: String,
    pub(super) name: String,
    /// The value the store holds now.
    pub(super) held: Option<Zeroizing<String>>,
    /// The value to hold once the server is saved; `None` for none.
    pub(super) next: Option<Zeroizing<String>>,
}

impl StoredChange {
    fn delete(&self, store: &dyn CredentialStore) -> Result<(), RpcError> {
        secrets::delete(store, &self.server, &self.name)
            .map(drop)
            .map_err(store_error)
    }

    fn write(&self, store: &dyn CredentialStore, value: &str) -> Result<(), RpcError> {
        secrets::store(store, &self.server, &self.name, value).map_err(|error| {
            let mut error = store_error(error);
            error.message = redacted(error.message, value);
            error
        })
    }
}

/// Why [`SecretSync::save_servers`] did not save the servers.
pub(super) struct NotSaved {
    pub(super) error: RpcError,
    /// Whether the file and every secret are as they were. When not, a
    /// secret that was replaced may be gone from the store.
    pub(super) put_back: bool,
}

/// The value the store holds for secret `name` of `server`.
pub(super) fn read(
    store: &dyn CredentialStore,
    server: &str,
    name: &str,
) -> Result<Option<Zeroizing<String>>, RpcError> {
    secrets::stored(store, server, name).map_err(store_error)
}

/// The stored secrets a sync wrote for one server, as they are now.
pub(super) struct Journaled {
    /// Whether each still holds what the sync wrote.
    pub(super) unchanged: bool,
    /// Each going back to what it held before the sync.
    pub(super) restores: Vec<StoredChange>,
}

/// Reads what `store` holds for `secrets`, which a sync wrote for `server`.
pub(super) fn journaled(
    store: &dyn CredentialStore,
    server: &str,
    secrets: &[StoredSecret],
) -> Result<Journaled, RpcError> {
    let mut read = Journaled {
        unchanged: true,
        restores: Vec::with_capacity(secrets.len()),
    };
    for secret in secrets {
        let held = self::read(store, server, &secret.name)?;
        read.unchanged &= secret.unchanged(held.as_deref().map(String::as_str));
        read.restores.push(StoredChange {
            server: server.to_owned(),
            name: secret.name.clone(),
            held,
            next: secret.previous.clone().map(Zeroizing::new),
        });
    }
    Ok(read)
}

/// Takes the change out of the file after a save that failed, which may
/// have left it there. Returns whether the file is now without what rho
/// wrote.
fn undo_failed_save(applied: &mut AppliedMcpEdit<'_>) -> bool {
    applied
        .undo()
        .inspect_err(|error| {
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::sync::stored", error = %error.message, "could not take back an MCP write that failed");
        })
        .is_ok()
}

impl SecretSync {
    /// Saves `applied` with `changes`, the stored secrets of the servers it
    /// edits. A step that fails takes back the ones before it. The file
    /// stays locked until all of that is done.
    pub(super) async fn save_servers(
        &self,
        mut applied: AppliedMcpEdit<'_>,
        changes: Vec<StoredChange>,
    ) -> Result<ConfigRevision, NotSaved> {
        if changes.is_empty() {
            return applied.save().map_err(|error| NotSaved {
                error,
                put_back: undo_failed_save(&mut applied),
            });
        }
        let changes = Arc::new(changes);
        let saved = self.save_with_secrets(&mut applied, &changes).await;
        // Failed or not, the secrets changed for a while, and a server
        // started meanwhile says nothing of its next start.
        for change in changes.iter() {
            McpSightings::process().forget(&change.server);
        }
        saved
    }

    async fn save_with_secrets(
        &self,
        applied: &mut AppliedMcpEdit<'_>,
        changes: &Arc<Vec<StoredChange>>,
    ) -> Result<ConfigRevision, NotSaved> {
        let cleared = self
            .each(changes, |change, store| match &change.held {
                Some(_) => change.delete(store),
                None => Ok(()),
            })
            .await;
        if let Err(error) = cleared {
            return Err(self.put_back(changes, error).await);
        }
        let revision = match applied.save() {
            Ok(revision) => revision,
            Err(error) => {
                // The old secrets must not join new servers rho left in the
                // file. A server someone wrote there themselves stays.
                return Err(if undo_failed_save(applied) {
                    self.put_back(changes, error).await
                } else {
                    NotSaved {
                        error,
                        put_back: false,
                    }
                });
            }
        };
        let written = self
            .each(changes, |change, store| match &change.next {
                Some(value) => change.write(store, value),
                None => Ok(()),
            })
            .await;
        let Err(error) = written else {
            return Ok(revision);
        };
        // Each step only once the one before it worked: the old servers must
        // not come back beside a new secret, nor the old secrets beside the
        // new servers.
        let undone = match self.each(changes, StoredChange::delete).await {
            Ok(()) => applied.undo(),
            Err(error) => Err(error),
        };
        match undone {
            Ok(()) => Err(self.put_back(changes, error).await),
            Err(undo) => {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sync::stored", error = %undo.message, "could not take back an MCP write whose secrets were not stored");
                Err(NotSaved {
                    error,
                    put_back: false,
                })
            }
        }
    }

    /// Stores again what each of `changes` held, after `error` stopped the
    /// write and with the old servers in the file.
    async fn put_back(&self, changes: &Arc<Vec<StoredChange>>, error: RpcError) -> NotSaved {
        let put_back = self
            .each(changes, |change, store| match &change.held {
                Some(value) => change.write(store, value),
                None => Ok(()),
            })
            .await;
        if let Err(error) = &put_back {
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::sync::stored", error = %error.message, "could not put back an MCP secret after a failed write");
        }
        NotSaved {
            error,
            put_back: put_back.is_ok(),
        }
    }

    /// Runs `step` on every one of `changes`, off the async workers, and
    /// returns the first error.
    async fn each(
        &self,
        changes: &Arc<Vec<StoredChange>>,
        step: impl Fn(&StoredChange, &dyn CredentialStore) -> Result<(), RpcError> + Send + 'static,
    ) -> Result<(), RpcError> {
        let changes = Arc::clone(changes);
        self.offload(move |stores, _| {
            // Every one is tried, so one failure strands as little as it can.
            changes
                .iter()
                .map(|change| step(change, stores.untracked))
                .fold(Ok(()), Result::and)
        })
        .await
    }
}
