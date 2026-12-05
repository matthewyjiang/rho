//! Bearer tokens accepted by `rho daemon serve --http`, kept in rho's
//! credential store under a dedicated account separate from MCP server tokens.
//!
//! Because raw `rho-protocol` gives full user-level control over the daemon
//! (opening sessions in any workspace, answering approvals, changing config,
//! and stopping/restarting the daemon), daemon HTTP tokens are completely
//! distinct from workspace-scoped `rho mcp token` credentials.

use anyhow::Context as _;
use rho_protocol::{BridgeToken, PushEnvironment};
use rho_providers::credentials::CredentialStore;
use serde::{Deserialize, Serialize};

use crate::app::{
    http_guard::{find_by_secret, new_secret, sha256_hex, validate_name},
    mcp_server::token_store::{self, StoredSet},
};

/// Credential-store account for daemon HTTP bearer tokens.
pub(crate) const ACCOUNT: &str = "daemon-http-tokens";

/// Cross-process lock file for daemon HTTP token updates.
const LOCK_FILE: &str = ".rho-daemon-tokens.lock";

/// Every bearer token `rho daemon serve --http` accepts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct DaemonTokenSet {
    pub(crate) tokens: Vec<DaemonTokenRecord>,
}

/// One daemon HTTP token: its name and the hex SHA-256 of its secret, and
/// what is known of the device holding it (`rho/device/list`). Each field
/// after the hash is optional, so a record an earlier rho saved loads, and
/// describes the token's current secret: a rotation clears what was known
/// of the device that held the last one, its push registration included.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct DaemonTokenRecord {
    pub(crate) name: String,
    sha256: String,
    /// What the device said it runs when it redeemed a pairing code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) platform: Option<String>,
    /// Unix seconds when the token got its secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) paired_at: Option<u64>,
    /// Unix seconds when the bridge last saw the token, at most about once
    /// a minute ([`DaemonTokenSet::mark_seen`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) last_seen: Option<u64>,
    /// Where to push notifications for the device, once it registered
    /// (`rho/device/push/register`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) push: Option<PushRegistration>,
}

/// A device's push registration: nothing in it names the service that
/// sends, so a relay can send in place of the user's own APNs key.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PushRegistration {
    /// The push service's token for the device.
    pub(crate) token: String,
    pub(crate) environment: PushEnvironment,
    /// The X25519 public key notifications' content is sealed to.
    pub(crate) key: String,
    /// Unix seconds when the device registered.
    pub(crate) registered_at: u64,
}

impl std::fmt::Debug for PushRegistration {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PushRegistration")
            .field("token", &"..")
            .field("environment", &self.environment)
            .field("key", &self.key)
            .field("registered_at", &self.registered_at)
            .finish()
    }
}

impl StoredSet for DaemonTokenSet {
    const ACCOUNT: &'static str = ACCOUNT;
    const WHAT: &'static str = "daemon HTTP tokens";
    const LOCK_FILE: &'static str = LOCK_FILE;
    const GUARDED: &'static str = "daemon HTTP tokens";
}

impl DaemonTokenSet {
    /// Loads the saved token set from `store`; empty when none exists.
    pub(crate) fn load(store: &dyn CredentialStore) -> anyhow::Result<Self> {
        token_store::load(store)
    }

    /// Gives token `name` a fresh 256-bit secret, creating it if needed, and
    /// returns the secret once. Any previous secret stops working immediately.
    /// The secret is a [`BridgeToken`], the shape a pairing string carries,
    /// whose `rho_daemon_` prefix makes a leak recognizable and distinct
    /// from `rho_mcp_` tokens.
    pub(crate) fn rotate(&mut self, name: &str) -> anyhow::Result<BridgeToken> {
        self.rotate_at(name, unix_now())
    }

    /// [`Self::rotate`], at `now`, in Unix seconds, which the token's
    /// record keeps as when it was paired. What was known of the device
    /// that held the token before is cleared.
    pub(crate) fn rotate_at(&mut self, name: &str, now: u64) -> anyhow::Result<BridgeToken> {
        validate_name("token", name)?;
        let secret: BridgeToken = new_secret(BridgeToken::PREFIX)
            .parse()
            .context("minted a daemon token clients would refuse")?;
        let record = DaemonTokenRecord {
            name: name.to_owned(),
            sha256: sha256_hex(secret.secret()),
            platform: None,
            paired_at: Some(now),
            last_seen: None,
            push: None,
        };
        match self.tokens.iter_mut().find(|token| token.name == name) {
            Some(token) => *token = record,
            None => self.tokens.push(record),
        }
        Ok(secret)
    }

    /// Records that the device holding token `name` runs `platform`.
    pub(crate) fn set_platform(&mut self, name: &str, platform: Option<String>) {
        if let Some(token) = self.tokens.iter_mut().find(|token| token.name == name) {
            token.platform = platform;
        }
    }

    /// Registers device `name` for push as `registration`, replacing its
    /// own, and taking the push token from another device holding it: one
    /// push token reaches one device. Returns the device it moved from,
    /// or `None`; an error when no device is named `name`.
    pub(crate) fn register_push(
        &mut self,
        name: &str,
        registration: PushRegistration,
    ) -> anyhow::Result<Option<String>> {
        if !self.contains(name) {
            anyhow::bail!("device {name:?} is not paired");
        }
        let mut moved_from = None;
        for token in &mut self.tokens {
            let holds = token
                .push
                .as_ref()
                .is_some_and(|push| push.token == registration.token);
            if token.name != name && holds {
                token.push = None;
                moved_from = Some(token.name.clone());
            }
        }
        if let Some(token) = self.tokens.iter_mut().find(|token| token.name == name) {
            token.push = Some(registration);
        }
        Ok(moved_from)
    }

    /// Removes device `name`'s push registration; whether it had one.
    pub(crate) fn unregister_push(&mut self, name: &str) -> bool {
        self.tokens
            .iter_mut()
            .find(|token| token.name == name)
            .and_then(|token| token.push.take())
            .is_some()
    }

    /// Records that the token whose secret is `presented` was seen at
    /// `now`. Matched by secret, not name, so a socket of a token rotated
    /// meanwhile stamps nothing on its new holder; returns whether one
    /// matched.
    pub(crate) fn mark_seen(&mut self, presented: &str, now: u64) -> bool {
        let Some(name) = self.authenticate(presented).map(|token| token.name.clone()) else {
            return false;
        };
        if let Some(token) = self.tokens.iter_mut().find(|token| token.name == name) {
            token.last_seen = Some(now);
        }
        true
    }

    /// Whether token `name` exists.
    pub(crate) fn contains(&self, name: &str) -> bool {
        self.tokens.iter().any(|token| token.name == name)
    }

    /// Removes token `name`; returns whether it existed.
    pub(crate) fn revoke(&mut self, name: &str) -> bool {
        let before = self.tokens.len();
        self.tokens.retain(|token| token.name != name);
        self.tokens.len() != before
    }

    /// Returns the matching token record in constant time across all tokens.
    pub(crate) fn authenticate(&self, presented: &str) -> Option<&DaemonTokenRecord> {
        find_by_secret(&self.tokens, presented, |token| &token.sha256)
    }
}

/// Now, in Unix seconds.
pub(super) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or_default()
}

#[cfg(test)]
#[path = "tokens_tests.rs"]
mod tests;
