//! The login record of a host logged in through its endpoint (Ollama), or
//! through its config table (Bedrock's AWS profile and region).
//!
//! `[providers.<name>]` records that login, with or without a key. Every
//! login path records it and every logout path forgets it, so this module is
//! the one place the TUI, `rho login`, ACP, and the daemon change it. Each
//! change moves the credential generation (#1662), since providers build
//! from the record as they do from a stored key.

use std::{borrow::Cow, path::Path};

use rho_providers::provider::ProviderDescriptor;

use super::config_repository::ConfigRepository;
use crate::{
    config::{Config, ProviderConfigs},
    credential_store::AppCredentialStore,
};

/// `config` with the login record of its provider taken from the config
/// file at `config_path`, for building that provider. Refuses, as a missing
/// credential, when the file records no login.
///
/// A long-lived process (ACP, a TUI session) holds config loaded at startup,
/// but a logout or login since then (an ACP `logout`, another process)
/// changes the file. Reading it here makes that count the way a deleted or
/// saved key does, and builds against the endpoint the login chose. Other
/// providers, and every other setting, keep `config` as given.
pub(crate) fn with_disk_login<'a>(
    config: &'a Config,
    config_path: &Path,
) -> anyhow::Result<Cow<'a, Config>> {
    let Some(provider) = config
        .conversation_model
        .as_ref()
        .map(|chosen| &chosen.provider)
        .filter(|provider| {
            rho_providers::provider::provider_descriptor(provider)
                .is_some_and(|descriptor| descriptor.records_login_in_config())
        })
    else {
        return Ok(Cow::Borrowed(config));
    };
    let descriptor = *rho_providers::provider::provider_descriptor(provider)
        .expect("filtered to a known provider above");
    let on_disk = ConfigRepository::new(Some(config_path.to_path_buf())).load()?;
    let mut login_config = config.clone();
    login_config
        .providers
        .adopt_login(on_disk.providers, descriptor);
    login_config.providers.require_endpoint_login(provider)?;
    Ok(Cow::Owned(login_config))
}

/// Records a finished login to a host logged in through its endpoint, at
/// its default API base when none is set. `rho login` and ACP sign-in collect
/// no URL, but the login must count the same as the TUI's, key or no key.
/// Leaves config untouched for every other provider.
pub fn record(repository: &ConfigRepository, descriptor: ProviderDescriptor) -> anyhow::Result<()> {
    if !repository
        .load()?
        .providers
        .awaits_endpoint_login(descriptor)
    {
        return Ok(());
    }
    if repository.update(|config| config.providers.record_login(descriptor))?? {
        AppCredentialStore::note_changed();
    }
    Ok(())
}

/// Records `descriptor`'s login as `settled` holds it, unless the config
/// already records one: for a provider whose login needs a setting, which
/// [`record`] cannot choose.
pub(crate) fn record_settled(
    repository: &ConfigRepository,
    descriptor: ProviderDescriptor,
    settled: &ProviderConfigs,
) -> anyhow::Result<()> {
    let recorded = repository.update(|config| {
        let awaits = config.providers.awaits_endpoint_login(descriptor);
        if awaits {
            config.providers.adopt_login(settled.clone(), descriptor);
        }
        awaits
    })?;
    if recorded {
        AppCredentialStore::note_changed();
    }
    Ok(())
}

/// Forgets a login to a host logged in through its endpoint and drops its
/// cached models, so pickers stop listing it at once. Returns whether a
/// login was recorded; other providers are left untouched. Dropping the
/// cache is best-effort once the login is gone: a leftover list is purged
/// at the next start, so it only logs.
pub(crate) fn forget(
    repository: &ConfigRepository,
    descriptor: ProviderDescriptor,
) -> anyhow::Result<bool> {
    if !descriptor.records_login_in_config()
        || repository
            .load()?
            .providers
            .awaits_endpoint_login(descriptor)
    {
        return Ok(false);
    }
    repository.update(|config| config.providers.forget_login(descriptor))?;
    AppCredentialStore::note_changed();
    if let Err(error) =
        rho_providers::model::provider_models::forget_provider_models(descriptor.name)
    {
        tracing::warn!(target: "rho_coding_agent::app::endpoint_login", provider = descriptor.name, %error, "could not drop cached models");
    }
    Ok(true)
}

mod host;
mod proxy;
pub use host::{HostLogin, SavedHost};
pub use proxy::ProxyLogin;
