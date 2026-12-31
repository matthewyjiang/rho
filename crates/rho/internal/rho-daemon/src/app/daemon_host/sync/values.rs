//! What each kind of sealed item holds on this daemon: an API key in the
//! credential store, a header or env value of an MCP server in
//! `config.toml`, or a secret such a server reads from the credential
//! store. Export reads them to seal; compare reads them to match.

use std::collections::HashSet;

use rho_protocol::{
    CompareState, McpSecretKind, McpSecretSlot, RpcError, SecretComparison, SecretItem,
};
use zeroize::Zeroizing;

use super::{digest, invalid, keys::Stores, stored};
use rho_sessions::{
    app::credential_writes::{self, CredentialWriteError},
    config::mcp::validate::{validate_identity, validate_secret_name},
    config::{mcp_secret, ConfigDocument},
};

/// What [`saved_values`] found: the items that have a saved value, with
/// those values in the same order, and the items that have none.
pub(super) struct Saved {
    pub(super) items: Vec<SecretItem>,
    pub(super) values: Zeroizing<Vec<String>>,
    pub(super) missing: Vec<SecretItem>,
}

/// Reads each item's saved value from `stores` or `doc`, refusing an item
/// this daemon cannot export. A blank saved key reads as none; an MCP
/// server's value is taken as the file holds it.
pub(super) fn saved_values(
    stores: Stores,
    doc: &ConfigDocument,
    items: Vec<SecretItem>,
) -> Result<Saved, RpcError> {
    check_items(&items)?;
    let mut saved = Saved {
        items: Vec::new(),
        values: Zeroizing::new(Vec::new()),
        missing: Vec::new(),
    };
    for item in items {
        let value = held(stores, doc, &item)?;
        match value {
            Some(mut value) => {
                saved.items.push(item);
                saved.values.push(std::mem::take(&mut *value));
            }
            None => saved.missing.push(item),
        }
    }
    Ok(saved)
}

/// How each of `values`, one per item of `items`, compares with the value
/// `stores` or `doc` holds for it.
pub(super) fn compare_values(
    stores: Stores,
    doc: &ConfigDocument,
    items: Vec<SecretItem>,
    values: &[String],
) -> Result<Vec<SecretComparison>, RpcError> {
    items
        .into_iter()
        .zip(values)
        .map(|(item, value)| {
            let held = match held(stores, doc, &item) {
                // A profile the target does not know yet, such as a custom
                // provider only the source defines, holds nothing here.
                Err(HeldError::Key(CredentialWriteError::UnknownAuth { .. })) => None,
                held => held?,
            };
            // Comparing digests keeps the time it takes from telling how
            // much of a guessed value is right.
            let state = match held {
                None => CompareState::Absent,
                Some(held) if digest(&held) == digest(value) => CompareState::Same,
                Some(_) => CompareState::Differs,
            };
            Ok(SecretComparison::new(item, state))
        })
        .collect()
}

/// Why [`held`] read nothing.
enum HeldError {
    Key(CredentialWriteError),
    Other(RpcError),
}

impl From<HeldError> for RpcError {
    fn from(error: HeldError) -> Self {
        match error {
            HeldError::Key(error) => error.into(),
            HeldError::Other(error) => error,
        }
    }
}

/// The value this daemon holds for `item`, if any, in `stores` or `doc`.
fn held(
    stores: Stores,
    doc: &ConfigDocument,
    item: &SecretItem,
) -> Result<Option<Zeroizing<String>>, HeldError> {
    if let Some((server, slot)) = mcp_slot(item) {
        return Ok(mcp_secret(doc, server, &slot).map(Zeroizing::new));
    }
    if let Some((server, name)) = stored_secret(item) {
        return stored::read(stores.untracked, server, name).map_err(HeldError::Other);
    }
    let auth = api_key_auth(item).map_err(HeldError::Other)?;
    credential_writes::saved_api_key(auth, stores.keys)
        .map(|key| key.map(Zeroizing::new))
        .map_err(HeldError::Key)
}

/// The auth profile whose saved API key `item` names.
pub(super) fn api_key_auth(item: &SecretItem) -> Result<&str, RpcError> {
    match item {
        SecretItem::ApiKey { auth, .. } => Ok(auth),
        // An MCP server's value, `Unknown`, or a kind a newer protocol adds.
        _ => Err(invalid("that item is not a saved API key")),
    }
}

/// The sealed item that carries `slot` of MCP server `identity`; `None` for
/// a kind of secret this daemon does not know.
pub(super) fn mcp_item(identity: &str, slot: &McpSecretSlot) -> Option<SecretItem> {
    match slot.kind {
        McpSecretKind::Header => Some(SecretItem::mcp_header(identity, &slot.name)),
        McpSecretKind::Env => Some(SecretItem::mcp_env(identity, &slot.name)),
        // `Unknown`, or a kind a newer protocol adds.
        _ => None,
    }
}

/// The MCP server and the name of the secret it reads from the credential
/// store that `item` carries; `None` for any other item.
pub(super) fn stored_secret(item: &SecretItem) -> Option<(&str, &str)> {
    match item {
        SecretItem::McpStored { server, name, .. } => Some((server, name)),
        _ => None,
    }
}

/// Whether `items` name a secret MCP servers read from the credential store.
pub(super) fn any_stored(items: &[SecretItem]) -> bool {
    items.iter().any(|item| stored_secret(item).is_some())
}

/// Refuses `items` that name a secret twice, which would leave which value
/// wins, and what a revert restores, to their order, or a stored MCP secret
/// by a name `rho/mcp/secret/set` would refuse.
pub(super) fn check_items(items: &[SecretItem]) -> Result<(), RpcError> {
    let mut seen = HashSet::new();
    if !items.iter().all(|item| seen.insert(item)) {
        return Err(invalid("the items name a secret twice"));
    }
    for (server, name) in items.iter().filter_map(stored_secret) {
        validate_identity(server)
            .and_then(|()| validate_secret_name(name))
            .map_err(|error| invalid(&format!("{error:#}")))?;
    }
    Ok(())
}

/// The MCP server and slot `item` carries; `None` for an item that is not
/// a value of an MCP server's `config.toml` entry.
pub(super) fn mcp_slot(item: &SecretItem) -> Option<(&str, McpSecretSlot)> {
    match item {
        SecretItem::McpHeader { server, name, .. } => {
            Some((server, McpSecretSlot::new(McpSecretKind::Header, name)))
        }
        SecretItem::McpEnv { server, name, .. } => {
            Some((server, McpSecretSlot::new(McpSecretKind::Env, name)))
        }
        _ => None,
    }
}
