//! Devices' push registrations (`rho/device/push/*`), kept in rho's
//! credential store under an account of their own, apart from the bridge's
//! tokens ([`super::tokens`]).
//!
//! Apart, because a rho that predates push rewrites the token set, as its
//! bridge does about once a minute to note when it last saw a device, and
//! would drop a field it doesn't know. Here it never looks.
//!
//! Each registration is bound to the hash of the device's token secret when
//! it registered. A registration whose device no longer holds that secret,
//! revoked or rotated by any rho since, is no one's: [`live`] leaves it
//! out, and the next change prunes it. So one registration reaches only
//! the device that made it, whichever rho changed the tokens.

use rho_protocol::PushEnvironment;
use serde::{Deserialize, Serialize};

use super::tokens::DaemonTokenSet;
use crate::app::mcp_server::token_store::StoredSet;

/// Credential-store account for push registrations.
const ACCOUNT: &str = "daemon-push-registrations";

/// Cross-process lock file for push registration updates. Its own: a
/// change reads the tokens without their lock, and a registration that
/// binds to a secret rotated meanwhile is simply not [`live`], as one
/// rotated just after would be.
const LOCK_FILE: &str = ".rho-daemon-push-registrations.lock";

/// Every device's push registration, as saved.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PushRegistrations {
    registrations: Vec<PushRegistration>,
}

impl StoredSet for PushRegistrations {
    const ACCOUNT: &'static str = ACCOUNT;
    const WHAT: &'static str = "daemon push registrations";
    const LOCK_FILE: &'static str = LOCK_FILE;
    const GUARDED: &'static str = "daemon push registrations";
}

/// One device's push registration: nothing in it names the service that
/// sends, so a relay can send in place of the user's own APNs key.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PushRegistration {
    /// The device's name, its bridge token's.
    pub(crate) device: String,
    /// The hex SHA-256 of the device's token secret when it registered: the
    /// registration holds only while the device still holds that secret.
    token_sha256: String,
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
            .field("device", &self.device)
            .field("token", &"..")
            .field("environment", &self.environment)
            .field("key", &self.key)
            .field("registered_at", &self.registered_at)
            .finish()
    }
}

/// What a device registers, before it is bound to its token.
pub(crate) struct NewRegistration {
    pub(crate) token: String,
    pub(crate) environment: PushEnvironment,
    pub(crate) key: String,
    pub(crate) registered_at: u64,
}

/// No device of that name is paired.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("device {0:?} is not paired")]
pub(crate) struct NotPaired(pub(crate) String);

/// Each registration in `saved` that still holds: its device still holds
/// the token secret it registered with.
pub(crate) fn live(saved: PushRegistrations, tokens: &DaemonTokenSet) -> Vec<PushRegistration> {
    saved
        .registrations
        .into_iter()
        .filter(|registration| holds(registration, tokens))
        .collect()
}

fn holds(registration: &PushRegistration, tokens: &DaemonTokenSet) -> bool {
    tokens.secret_hash(&registration.device) == Some(registration.token_sha256.as_str())
}

impl PushRegistrations {
    /// Drops every registration that no longer holds in `tokens`.
    fn prune(&mut self, tokens: &DaemonTokenSet) {
        self.registrations
            .retain(|registration| holds(registration, tokens));
    }

    /// Registers device `name` for push as `new`, replacing its own, and
    /// taking the push token from another device holding it: one push token
    /// reaches one device. Returns the device it moved from, or `None`;
    /// [`NotPaired`] when `tokens` has no device `name`, as when it was
    /// revoked meanwhile.
    pub(crate) fn register(
        &mut self,
        tokens: &DaemonTokenSet,
        name: &str,
        new: NewRegistration,
    ) -> Result<Option<String>, NotPaired> {
        let token_sha256 = tokens
            .secret_hash(name)
            .ok_or_else(|| NotPaired(name.to_owned()))?
            .to_owned();
        self.prune(tokens);
        let moved_from = self
            .registrations
            .iter()
            .find(|registration| registration.device != name && registration.token == new.token)
            .map(|registration| registration.device.clone());
        self.registrations
            .retain(|registration| registration.device != name && registration.token != new.token);
        self.registrations.push(PushRegistration {
            device: name.to_owned(),
            token_sha256,
            token: new.token,
            environment: new.environment,
            key: new.key,
            registered_at: new.registered_at,
        });
        Ok(moved_from)
    }

    /// Removes device `name`'s registration, if it holds `token` when one
    /// is given; whether a live one was removed.
    pub(crate) fn unregister(
        &mut self,
        tokens: &DaemonTokenSet,
        name: &str,
        token: Option<&str>,
    ) -> bool {
        self.prune(tokens);
        let before = self.registrations.len();
        self.registrations.retain(|registration| {
            registration.device != name || token.is_some_and(|token| registration.token != token)
        });
        self.registrations.len() != before
    }
}

#[cfg(test)]
#[path = "push_registrations_tests.rs"]
mod tests;
