//! The devices paired with the bridge, as `rho/device/list`,
//! `rho/device/revoke`, revoking a client everywhere
//! ([`revoke_client`]) and `rho/device/push/*` see them: one per daemon
//! HTTP token ([`DaemonTokenSet`]), with its push registration
//! ([`PushRegistrations`]) and where it came from ([`DeviceOrigins`]), in
//! the credential store the bridge reads its tokens from
//! ([`super::bridge_store`]). The list shows each machine
//! linked with this one too ([`LinkSet`]), whose token opens the bridge
//! as a device's does; unlinking it, not revoking, removes it.

use std::collections::{BTreeSet, HashSet};

use rho_protocol::{check_push_key, DaemonId, Device, DeviceClientId, DeviceKind, PushEnvironment};
use rho_providers::credentials::CredentialStore;

use super::{
    device_origins::DeviceOrigins,
    pairing_codes::PairingCodeSet,
    push_registrations::{self, NewRegistration, NotPaired, PushRegistrations},
    tokens::{unix_now, DaemonTokenSet},
};
use crate::app::{mcp_server::token_store, mesh::store::LinkSet};

/// What has a connection open through the bridge now.
#[derive(Debug, Default)]
pub(crate) struct Connected {
    /// The devices, by their tokens' names.
    pub(crate) devices: BTreeSet<String>,
    /// The linked machines, by their daemons' ids.
    pub(crate) machines: BTreeSet<DaemonId>,
}

/// Every device paired in `store`, and every machine linked there, by
/// name, marked connected when `connected` names it.
pub(crate) fn list(
    store: &dyn CredentialStore,
    connected: &Connected,
) -> anyhow::Result<Vec<Device>> {
    let tokens: DaemonTokenSet = token_store::load(store)?;
    let pushes: PushRegistrations = token_store::load(store)?;
    // The devices still list when their origins or the links can't be
    // read, without them.
    let origins: DeviceOrigins = token_store::load(store).unwrap_or_else(|error| {
        tracing::warn!("listing the devices without where they came from: {error:#}");
        DeviceOrigins::default()
    });
    let links: LinkSet = token_store::load(store).unwrap_or_else(|error| {
        tracing::warn!("listing the devices without the linked machines: {error:#}");
        LinkSet::default()
    });
    Ok(devices(&tokens, pushes, origins, &links, connected))
}

/// The devices `tokens` pair, with their registrations in `pushes` and
/// their origins in `origins`, and the machines `links` links, sorted by
/// name.
pub(super) fn devices(
    tokens: &DaemonTokenSet,
    pushes: PushRegistrations,
    origins: DeviceOrigins,
    links: &LinkSet,
    connected: &Connected,
) -> Vec<Device> {
    let pushes = push_registrations::live(pushes, tokens);
    let origins = origins.live(tokens);
    let linked: HashSet<&DaemonId> = links.kept().map(|link| &link.peer.id).collect();
    let mut devices: Vec<Device> = tokens
        .tokens
        .iter()
        .map(|token| {
            let push = pushes
                .iter()
                .find(|push| push.device == token.name)
                .map(|push| push.environment);
            let origin = origins.iter().find(|origin| origin.device == token.name);
            let device = Device::new(&token.name)
                .with_client_id(origin.map(|origin| origin.client_id.clone()))
                .with_vouched_by(origin.and_then(|origin| origin.vouched_by.clone()))
                .with_also_on(origin.map_or_else(Vec::new, |origin| {
                    origin.also_on(|machine| linked.contains(machine))
                }))
                .with_kind(DeviceKind::App)
                .with_platform(token.platform.clone())
                .with_paired_at(token.paired_at)
                .with_last_seen(token.last_seen)
                .with_push(push);
            if connected.devices.contains(&token.name) {
                device.connected_now()
            } else {
                device
            }
        })
        .collect();
    devices.extend(links.listed().into_iter().map(|link| {
        let machine = Device::new(link.name)
            .with_kind(DeviceKind::Peer)
            .with_paired_at(Some(link.linked_at));
        if connected.machines.contains(&link.identity.id) {
            machine.connected_now()
        } else {
            machine
        }
    }));
    devices.sort_by(|left, right| left.name.cmp(&right.name));
    devices
}

/// Deletes device `name`'s token from `store`; whether it was paired
/// there. Its connections close once the bridge reads the tokens again.
pub(crate) fn revoke(store: &dyn CredentialStore, name: &str) -> anyhow::Result<bool> {
    token_store::update_in(store, |tokens: &mut DaemonTokenSet| Ok(tokens.revoke(name)))
}

/// The names of the live devices client `client_id` paired as in `store`.
pub(crate) fn devices_of(
    store: &dyn CredentialStore,
    client_id: &DeviceClientId,
) -> anyhow::Result<Vec<String>> {
    let tokens: DaemonTokenSet = token_store::load(store)?;
    let origins: DeviceOrigins = token_store::load(store)?;
    Ok(named(origins, &tokens, client_id))
}

/// The names of the live devices of `origins` in `tokens` that client
/// `client_id` paired as.
fn named(
    origins: DeviceOrigins,
    tokens: &DaemonTokenSet,
    client_id: &DeviceClientId,
) -> Vec<String> {
    origins
        .live(tokens)
        .into_iter()
        .filter(|origin| origin.client_id == *client_id)
        .map(|origin| origin.device)
        .collect()
}

/// Deletes the token of every device client `client_id` paired as in
/// `store`, after taking each code vouched for it not yet redeemed, then
/// forgetting their vouches, so none pairs it again: the names of the
/// devices revoked. Their connections close once the bridge reads the
/// tokens again.
///
/// The codes go before their vouches, so a failure between leaves the
/// vouches for the next try to find; a code whose vouch is forgotten
/// first pairs nothing at a bridge of this rho, but would pair as a
/// device paired directly at an earlier one.
pub(crate) fn revoke_client(
    store: &dyn CredentialStore,
    client_id: &DeviceClientId,
) -> anyhow::Result<Vec<String>> {
    let vouched = token_store::load::<DeviceOrigins>(store)?.vouched_codes(client_id);
    if !vouched.is_empty() {
        token_store::update_in(store, |codes: &mut PairingCodeSet| {
            codes.forget(&vouched);
            Ok(())
        })?;
    }
    token_store::update_in(store, |origins: &mut DeviceOrigins| {
        origins.forget_vouched(client_id);
        Ok(())
    })?;
    token_store::update_in(store, |tokens: &mut DaemonTokenSet| {
        let revoked = named(token_store::load(store)?, tokens, client_id);
        for device in &revoked {
            tokens.revoke(device);
        }
        Ok(revoked)
    })
}

/// The longest push token a device may register.
const PUSH_TOKEN_MAX: usize = 512;

/// Why a device's push registration was refused.
#[derive(Debug, thiserror::Error)]
pub(crate) enum PushRefused {
    /// The params are not a registration: say which.
    #[error("{0}")]
    Invalid(String),
    /// The device is not paired, as when its token was revoked meanwhile.
    #[error(transparent)]
    NotPaired(#[from] NotPaired),
    /// Reading or saving the tokens failed.
    #[error(transparent)]
    Failed(anyhow::Error),
}

/// Registers device `device`, paired in `store`, for push to `token` in
/// `environment`, sealed to `key`; the device the push token moved from,
/// if any.
pub(crate) fn register_push(
    store: &dyn CredentialStore,
    device: &str,
    token: String,
    environment: PushEnvironment,
    key: String,
) -> Result<Option<String>, PushRefused> {
    if token.is_empty()
        || token.len() > PUSH_TOKEN_MAX
        // A sender puts it in a URL's path: nothing may change which path.
        || !token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(PushRefused::Invalid(format!(
            "the push token must be 1 to {PUSH_TOKEN_MAX} ASCII letters, digits, '-' or '_'"
        )));
    }
    if environment == PushEnvironment::Unknown {
        return Err(PushRefused::Invalid(
            "the push environment must be `sandbox` or `production`".to_owned(),
        ));
    }
    check_push_key(&key).map_err(|_| {
        PushRefused::Invalid(
            "the push key must be 32 bytes of X25519 public key in unpadded base64url".to_owned(),
        )
    })?;
    let new = NewRegistration {
        token,
        environment,
        key,
        registered_at: unix_now(),
    };
    // A device not paired is an error inside the update, so nothing is
    // saved for it.
    token_store::update_in(store, |pushes: &mut PushRegistrations| {
        let tokens: DaemonTokenSet = token_store::load(store)?;
        pushes
            .register(&tokens, device, new)
            .map_err(anyhow::Error::new)
    })
    .map_err(|error| match error.downcast::<NotPaired>() {
        Ok(not_paired) => PushRefused::NotPaired(not_paired),
        Err(error) => PushRefused::Failed(error),
    })
}

/// Removes device `device`'s push registration from `store`; whether it
/// had one.
pub(crate) fn unregister_push(store: &dyn CredentialStore, device: &str) -> anyhow::Result<bool> {
    token_store::update_in(store, |pushes: &mut PushRegistrations| {
        let tokens: DaemonTokenSet = token_store::load(store)?;
        Ok(pushes.unregister(&tokens, device, /*token*/ None))
    })
}

/// Every device registered for push, as `store` holds them.
pub(crate) fn push_targets(
    store: &dyn rho_providers::credentials::CredentialStore,
) -> anyhow::Result<Vec<crate::app::push::Target>> {
    let tokens: DaemonTokenSet = token_store::load(store)?;
    let pushes: PushRegistrations = token_store::load(store)?;
    Ok(push_registrations::live(pushes, &tokens)
        .into_iter()
        .map(|push| crate::app::push::Target {
            device: push.device,
            token: push.token,
            environment: push.environment,
            key: push.key,
        })
        .collect())
}

/// Drops `device`'s push registration if it still holds push `token`, as
/// when APNs refused that token as dead: one registered since is kept.
pub(crate) fn drop_dead_push(
    store: &dyn rho_providers::credentials::CredentialStore,
    device: &str,
    token: &str,
) -> anyhow::Result<bool> {
    token_store::update_in(store, |pushes: &mut PushRegistrations| {
        let tokens: DaemonTokenSet = token_store::load(store)?;
        Ok(pushes.unregister(&tokens, device, Some(token)))
    })
}

#[cfg(test)]
#[path = "devices_tests.rs"]
mod tests;
