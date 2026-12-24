//! A CLIProxyAPI sign-in is bound to the API base shown at the key prompt.

use anyhow::Context;
use rho_protocol::ErrorCode;
use rho_providers::{
    auth::login_dispatch::ProviderAuthentication,
    model::catalog::{self, LoginTarget},
    provider::{CliProxyApi, KEYLESS_AUTH},
};

use crate::{
    app::config_repository::ConfigRepository,
    config::ProxySetup,
    credential_store::{self, AppCredentialStore},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProxyLogin {
    setup: ProxySetup,
    target: LoginTarget,
    blank: Blank,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Blank {
    Keyless,
    Keep(rho_providers::credentials::CredentialStoreBackend),
    Environment,
    Unreadable,
}

impl ProxyLogin {
    /// Resolve in a private overlay, not the process's active provider set.
    pub(crate) fn prepare(
        repository: &ConfigRepository,
        setup: ProxySetup,
    ) -> anyhow::Result<Self> {
        let config = repository.load()?;
        credential_store::activate_from_config(&config, &repository.configured_path()?)?;
        let selection = credential_store::StoreSelection::resolve(
            credential_store::environment_backend()?,
            credential_store::chosen_backend(config.credential_store)?,
        );
        let mut providers = config.providers;
        setup.apply(&mut providers)?;
        let _scope = providers.thread_scope()?;
        let target = catalog::login_target_for_provider(CliProxyApi::NAME)
            .context("could not resolve the CLIProxyAPI key for this endpoint")?;
        AppCredentialStore::reread_external_logins();
        let blank = if ProviderAuthentication::has_environment_override(&target.auth) {
            Blank::Environment
        } else {
            match ProviderAuthentication::has_stored_credentials(&AppCredentialStore, &target.auth)
            {
                Ok(true) => Blank::Keep(selection.backend),
                Ok(false) => Blank::Keyless,
                Err(_) if selection.selected_by == credential_store::SelectedBy::Default => {
                    Blank::Unreadable
                }
                Err(_) => anyhow::bail!(
                    "could not read the CLIProxyAPI key; check the selected credential store"
                ),
            }
        };
        Ok(Self {
            setup,
            target,
            blank,
        })
    }

    pub(crate) fn prompt(&self) -> &'static str {
        match self.blank {
            Blank::Unreadable => "API key (store unavailable; blank: choose store for keyless use)",
            Blank::Keyless => "API key (blank: no key)",
            Blank::Keep(_) => "API key (blank: keep current key)",
            Blank::Environment => "API key overridden by environment (blank: use environment)",
        }
    }

    pub(crate) fn needs_store(&self, key: &str) -> anyhow::Result<bool> {
        if self.blank == Blank::Environment && !key.is_empty() {
            anyhow::bail!("unset the CLIProxyAPI environment key before saving a new key");
        }
        Ok(!key.is_empty() || self.blank == Blank::Unreadable)
    }

    pub(crate) fn lock(
        repository: &ConfigRepository,
    ) -> anyhow::Result<crate::config_writer::edit_lock::EditFileLock> {
        let path = repository
            .configured_path()?
            .with_file_name(".cliproxyapi-login.lock");
        crate::config_writer::edit_lock::acquire_lock_file(&path)
            .context("could not start CLIProxyAPI login; check for another login in progress")
    }

    /// Keep simultaneous logins from confirming the same profile while an earlier
    /// submission can still roll it back. Other config edits remain independent.
    pub(crate) fn commit(
        &self,
        repository: &ConfigRepository,
        key: &str,
        daemon_store: &rho_protocol::CredentialStoreStatus,
    ) -> anyhow::Result<(LoginTarget, crate::config_writer::edit_lock::EditFileLock)> {
        let lock = Self::lock(repository)?;
        let mut target = self.target.clone();
        if key.is_empty() {
            let current = Self::prepare(repository, self.setup.clone())?.blank;
            if current == Blank::Unreadable {
                anyhow::bail!("could not read the CLIProxyAPI key; check the credential store");
            }
            if current != self.blank
                && !(self.blank == Blank::Unreadable && current == Blank::Keyless)
            {
                anyhow::bail!("CLIProxyAPI credentials changed during login; start again");
            }
            if current == Blank::Keyless {
                target.auth = KEYLESS_AUTH.into();
            }
        }
        let providers = repository.update(|config| {
            let environment = credential_store::environment_backend()?;
            let selected = credential_store::StoreSelection::resolve(environment, credential_store::chosen_backend(config.credential_store)?);
            let same_store = credential_store::wire::kind(selected.backend) == daemon_store.store;
            if same_store && daemon_store.unreachable.is_some() && (!key.is_empty() || matches!(self.blank, Blank::Keep(_))) {
                anyhow::bail!("the daemon cannot reach the credential store; check the selected store and restart login");
            }
            if environment.is_none() && !same_store {
                anyhow::bail!("the daemon uses a different credential store; set RHO_CREDENTIAL_STORE to match your intended store and restart login");
            }
            self.setup.apply(&mut config.providers)?;
            Ok::<_, anyhow::Error>(config.providers.clone())
        })??;
        providers.activate()?;
        Ok((target, lock))
    }

    /// The error of a key the daemon did not save, with the previous
    /// endpoint restored when `refusal`, the code it refused the key with,
    /// says it won't. A lost connection is not a refusal: the daemon can
    /// still finish a write.
    pub(crate) fn key_failure(
        &self,
        repository: &ConfigRepository,
        refusal: Option<ErrorCode>,
    ) -> anyhow::Error {
        let reason = match refusal {
            Some(ErrorCode::KeyRefused) => "the endpoint refused the key",
            Some(ErrorCode::EnvironmentOverride) => "an environment key overrides the saved key",
            Some(ErrorCode::InvalidParams) => "the endpoint is no longer available",
            _ => return anyhow::anyhow!("could not confirm the CLIProxyAPI key save; check the endpoint and key before retrying"),
        };
        let restore = repository
            .update(|config| {
                self.setup.restore(&mut config.providers)?;
                Ok::<_, anyhow::Error>(config.providers.clone())
            })
            .and_then(|result| result)
            .and_then(|providers| providers.activate());
        match restore {
            Ok(()) => anyhow::anyhow!("could not save the CLIProxyAPI key: {reason}"),
            Err(err) => anyhow::anyhow!("could not save the CLIProxyAPI key: {reason}; could not restore the previous endpoint: {err:#}"),
        }
    }
}
