//! `rho/mcp/config/set`. A set may
//! fill secret values from a bundle sealed to this daemon and journal each
//! server's whole entry under a sync, so the target, which alone holds the
//! secret values, can put it back.
//!
//! The bundle may also carry secrets a server reads from the credential
//! store. Those are only stored beside a put of the server that lists them,
//! in the same request, so the client that chose the server's destination
//! chose the secret's too; and only journaled, so they revert with it. A
//! secret the server lists and the bundle lacks is left as this daemon
//! holds it.
//!
//! A journaled set takes the journal lock before `config.toml`'s, as every
//! journaled write takes them, and saves the journal before the secrets and
//! the file ([`Draft`], [`super::stored`]).

use std::{collections::HashSet, time::Instant};

use rho_protocol::{
    ConfigRevision, McpConfigSetParams, McpConfigSetResponse, McpServerChange, RpcError,
    SealedSecrets, SecretItem, SecretSource, SyncId,
};
use zeroize::Zeroizing;

use super::{
    invalid,
    journal::{Draft, Place},
    open_values, store_error,
    stored::{self, NotSaved, StoredChange},
    values::{mcp_item, mcp_slot, stored_secret},
    SecretSync,
};
use crate::app::daemon_host::settings::{AppliedMcpEdit, ConfigStore};
use rho_sessions::config::{apply_mcp_changes, mcp_server, mcp_server_from_json, SealedValues};

/// Each server a set changes, by identity, with its entry from before as
/// [`mcp_server`] gives it.
type Before = Vec<(String, Option<String>)>;

/// The stored secrets a bundle holds: each one's server, name and value.
type StoredValues = Vec<(String, String, Zeroizing<String>)>;

impl SecretSync {
    /// Answers `rho/mcp/config/set`: applies the changes while the servers
    /// are still at the params' revision, filling sealed secrets from
    /// `sealed`, and journals each server's old entry under `sync`, if any.
    pub(in crate::app::daemon_host) async fn set_mcp(
        &self,
        params: McpConfigSetParams,
        settings: &ConfigStore,
    ) -> Result<McpConfigSetResponse, RpcError> {
        let McpConfigSetParams {
            revision,
            changes,
            sealed,
            sync,
            ..
        } = params;
        refuse_unasked(&changes, sealed.as_ref())?;
        refuse_stray_stored(&changes, sealed.as_ref(), sync.as_ref())?;
        let Some(sync) = sync else {
            let (mut applied, ..) = self
                .apply_mcp(settings, &revision, &changes, sealed.as_ref())
                .await?;
            return applied.save().map(McpConfigSetResponse::new);
        };
        let _held = self.journal.lock().await;
        let mut draft = self
            .offload(move |stores, now| {
                Draft::begin(stores.untracked, &sync, now).map_err(store_error)
            })
            .await?;
        let (applied, before, stored) = self
            .apply_mcp(settings, &revision, &changes, sealed.as_ref())
            .await?;
        for (identity, previous) in before {
            let written = mcp_server(applied.doc(), &identity);
            draft
                .journal
                .record(Place::McpServer { identity }, previous, written.as_deref());
        }
        let (draft, stored) = self
            .offload(move |stores, _| {
                let mut changes = Vec::with_capacity(stored.len());
                for (server, name, value) in stored {
                    let held = stored::read(stores.untracked, &server, &name)?;
                    let previous = held.as_deref().map(String::as_str);
                    draft
                        .journal
                        .record_stored(&server, &name, previous, &value);
                    changes.push(StoredChange {
                        server,
                        name,
                        held,
                        next: Some(value),
                    });
                }
                draft.save(stores.untracked).map_err(store_error)?;
                Ok((draft, changes))
            })
            .await?;
        match self.save_servers(applied, stored).await {
            Ok(revision) => Ok(McpConfigSetResponse::new(revision)),
            // The journal alone may still hold a replaced secret, so it stays,
            // and the client must not replace it with another sync's.
            Err(NotSaved {
                mut error,
                put_back: false,
            }) => {
                error.message.push_str(
                    "; what it replaced could not be put back either: revert this sync with `overwrite`, or send the set again under the same `sync`",
                );
                Err(error)
            }
            Err(NotSaved {
                error,
                put_back: true,
            }) => {
                let abandoned = self
                    .offload(move |stores, _| draft.abandon(stores.untracked).map_err(store_error))
                    .await;
                if let Err(abandoned) = abandoned {
                    // Its servers read as changed, so a revert leaves them
                    // unless told to overwrite.
                    tracing::warn!(target: "rho_coding_agent::app::daemon_host::sync::mcp", error = %abandoned.message, "could not put back the sync journal after a failed MCP write");
                }
                Err(error)
            }
        }
    }

    /// Opens the MCP servers at `revision`, then `sealed`, and applies
    /// `changes`. Opening waits for the revision check, so a stale one
    /// leaves the recipient usable.
    async fn apply_mcp<'a>(
        &self,
        settings: &'a ConfigStore,
        revision: &ConfigRevision,
        changes: &[McpServerChange],
        sealed: Option<&SealedSecrets>,
    ) -> Result<(AppliedMcpEdit<'a>, Before, StoredValues), RpcError> {
        let edit = settings.edit_mcp_at(revision).await?;
        let values = match sealed {
            Some(sealed) => open_values(&self.recipients, Instant::now(), sealed)?,
            None => Zeroizing::new(Vec::new()),
        };
        let filled = sealed
            .iter()
            .flat_map(|sealed| &sealed.items)
            .zip(values.iter())
            .filter_map(|(item, value)| {
                mcp_slot(item).map(|(server, slot)| ((server.to_owned(), slot), value.as_str()))
            })
            .collect::<SealedValues>();
        let stored = sealed
            .iter()
            .flat_map(|sealed| &sealed.items)
            .zip(values.iter())
            .filter_map(|(item, value)| stored_secret(item).map(|named| (named, value)))
            .map(|((server, name), value)| {
                if value.is_empty() {
                    return Err(invalid(&format!("MCP secret `{name}` must not be empty")));
                }
                let value = Zeroizing::new(value.clone());
                Ok((server.to_owned(), name.to_owned(), value))
            })
            .collect::<Result<StoredValues, _>>()?;
        let mut identities = changes
            .iter()
            .map(McpServerChange::identity)
            .collect::<Vec<_>>();
        identities.sort_unstable();
        identities.dedup();
        let before = identities
            .into_iter()
            .map(|identity| (identity.to_owned(), mcp_server(edit.doc(), identity)))
            .collect();
        let applied = edit.apply(|doc| apply_mcp_changes(doc, changes, &filled))?;
        Ok((applied, before, stored))
    }
}

/// Refuses, before opening, a bundle whose items, stored secrets aside, are
/// not exactly the secrets the puts take from it, so its recipient stays
/// usable.
fn refuse_unasked(
    changes: &[McpServerChange],
    sealed: Option<&SealedSecrets>,
) -> Result<(), RpcError> {
    let asked = changes
        .iter()
        .flat_map(|change| match change {
            McpServerChange::Put {
                identity, secrets, ..
            } => secrets
                .iter()
                .filter(|secret| secret.source == SecretSource::Sealed)
                .filter_map(|secret| mcp_item(identity, &secret.slot))
                .collect(),
            McpServerChange::Remove { .. } => Vec::new(),
        })
        .collect::<HashSet<SecretItem>>();
    let sent = sealed
        .iter()
        .flat_map(|sealed| &sealed.items)
        .filter(|item| stored_secret(item).is_none())
        .cloned()
        .collect::<HashSet<_>>();
    if asked != sent {
        return Err(invalid(
            "`sealed` must hold exactly the secrets the puts take from it",
        ));
    }
    Ok(())
}

/// Refuses, before opening, a bundle holding a stored secret of a server
/// that `changes` do not leave put and listing it, or any with no `sync` to
/// journal under.
fn refuse_stray_stored(
    changes: &[McpServerChange],
    sealed: Option<&SealedSecrets>,
    sync: Option<&SyncId>,
) -> Result<(), RpcError> {
    let stored = sealed
        .iter()
        .flat_map(|sealed| &sealed.items)
        .filter_map(stored_secret);
    for (server, name) in stored {
        if sync.is_none() {
            return Err(invalid(
                "a stored MCP secret is written only with `sync`, so it can be reverted",
            ));
        }
        // The last change to a server is the one that stands.
        let last = changes
            .iter()
            .rev()
            .find(|change| change.identity() == server);
        let lists = match last {
            Some(McpServerChange::Put { value, .. }) => {
                let put = mcp_server_from_json(value)
                    .map_err(|error| invalid(&format!("`{server}` would not load: {error}")))?;
                put.transport
                    .secret_names()
                    .iter()
                    .any(|listed| listed == name)
            }
            Some(McpServerChange::Remove { .. }) | None => false,
        };
        if !lists {
            return Err(invalid(&format!(
                "stored secret `{name}` of `{server}` needs a put of that server that lists it in `env_from_secret` or `headers_from_secret`"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "mcp_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "mcp_stored_tests.rs"]
mod stored_tests;
