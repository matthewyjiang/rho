//! The devices paired with the bridge, as `rho/device/list`,
//! `rho/device/revoke` and `rho/device/push/*` see them: one per daemon
//! HTTP token ([`DaemonTokenSet`]), in the credential store rho opened.

use std::collections::BTreeSet;

use rho_protocol::{check_push_key, Device, PushEnvironment};

use super::tokens::{unix_now, DaemonTokenSet, PushRegistration};
use crate::app::mcp_server::token_store;

/// Every paired device, by name, `connected` naming those with a
/// connection open through the bridge now.
pub(crate) fn list(connected: &BTreeSet<String>) -> anyhow::Result<Vec<Device>> {
    let tokens: DaemonTokenSet =
        token_store::load(&crate::credential_store::UntrackedCredentialStore)?;
    Ok(devices(&tokens, connected))
}

/// The devices `tokens` pair, sorted by name.
pub(super) fn devices(tokens: &DaemonTokenSet, connected: &BTreeSet<String>) -> Vec<Device> {
    let mut devices: Vec<Device> = tokens
        .tokens
        .iter()
        .map(|token| {
            Device::new(&token.name)
                .with_platform(token.platform.clone())
                .with_times(token.paired_at, token.last_seen)
                .with_push(token.push.as_ref().map(|push| push.environment))
                .connected(connected.contains(&token.name))
        })
        .collect();
    devices.sort_by(|left, right| left.name.cmp(&right.name));
    devices
}

/// Deletes device `name`'s token; whether it was paired. Its connections
/// close once the bridge reads the tokens again.
pub(crate) fn revoke(name: &str) -> anyhow::Result<bool> {
    token_store::update(|tokens: &mut DaemonTokenSet| Ok(tokens.revoke(name)))
}

/// The longest push token a device may register.
const PUSH_TOKEN_MAX: usize = 512;

/// Why a device's push registration was refused.
#[derive(Debug, thiserror::Error)]
pub(crate) enum PushRefused {
    /// The params are not a registration: say which.
    #[error("{0}")]
    Invalid(&'static str),
    /// The device is not paired, as when its token was revoked meanwhile.
    #[error("device {0:?} is not paired")]
    NotPaired(String),
    /// Reading or saving the tokens failed.
    #[error(transparent)]
    Failed(anyhow::Error),
}

/// Registers device `device` for push to `token` in `environment`, sealed
/// to `key`; the device the push token moved from, if any.
pub(crate) fn register_push(
    device: &str,
    token: String,
    environment: PushEnvironment,
    key: String,
) -> Result<Option<String>, PushRefused> {
    if token.is_empty()
        || token.len() > PUSH_TOKEN_MAX
        || !token.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return Err(PushRefused::Invalid(
            "the push token must be 1 to 512 printable ASCII characters",
        ));
    }
    if environment == PushEnvironment::Unknown {
        return Err(PushRefused::Invalid(
            "the push environment must be `sandbox` or `production`",
        ));
    }
    check_push_key(&key).map_err(|_| {
        PushRefused::Invalid(
            "the push key must be 32 bytes of X25519 public key in unpadded base64url",
        )
    })?;
    let registration = PushRegistration {
        token,
        environment,
        key,
        registered_at: unix_now(),
    };
    let mut paired = true;
    let moved = token_store::update(|tokens: &mut DaemonTokenSet| {
        paired = tokens.contains(device);
        if !paired {
            return Ok(None);
        }
        tokens.register_push(device, registration)
    })
    .map_err(PushRefused::Failed)?;
    if !paired {
        return Err(PushRefused::NotPaired(device.to_owned()));
    }
    Ok(moved)
}

/// Removes device `device`'s push registration; whether it had one.
pub(crate) fn unregister_push(device: &str) -> anyhow::Result<bool> {
    token_store::update(|tokens: &mut DaemonTokenSet| Ok(tokens.unregister_push(device)))
}

/// Every device registered for push, as `store` holds them.
pub(crate) fn push_targets(
    store: &dyn rho_providers::credentials::CredentialStore,
) -> anyhow::Result<Vec<crate::app::push::Target>> {
    let tokens: DaemonTokenSet = token_store::load(store)?;
    Ok(tokens
        .tokens
        .into_iter()
        .filter_map(|token| {
            let push = token.push?;
            Some(crate::app::push::Target {
                device: token.name,
                token: push.token,
                environment: push.environment,
                key: push.key,
            })
        })
        .collect())
}

/// Drops `device`'s push registration if it still holds push `token`, as
/// when APNs refused that token as dead: one registered since is kept.
pub(crate) fn drop_dead_push(device: &str, token: &str) -> anyhow::Result<bool> {
    token_store::update(|tokens: &mut DaemonTokenSet| {
        let holds = tokens.tokens.iter().any(|record| {
            record.name == device && record.push.as_ref().is_some_and(|push| push.token == token)
        });
        Ok(holds && tokens.unregister_push(device))
    })
}

#[cfg(test)]
#[path = "devices_tests.rs"]
mod tests;
