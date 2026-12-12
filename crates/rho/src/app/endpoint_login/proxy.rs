//! A CLIProxyAPI sign-in is bound to the API base shown at the key prompt.

use anyhow::Context;
use rho_protocol::{ClientError, ErrorCode};
use rho_providers::{
    auth::login_dispatch::ProviderAuthentication,
    model::catalog::{self, LoginTarget},
    provider::{CliProxyApi, KEYLESS_AUTH},
};

use crate::{
    app::config_repository::ConfigRepository, config::ProxySetup,
    credential_store::AppCredentialStore,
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
    Keep,
    Environment,
}

impl ProxyLogin {
    /// Resolve in a private overlay, not the process's active provider set.
    pub(crate) fn prepare(
        repository: &ConfigRepository,
        setup: ProxySetup,
    ) -> anyhow::Result<Self> {
        let mut providers = repository.load()?.providers;
        setup.apply(&mut providers)?;
        let _scope = providers.thread_scope()?;
        let target = catalog::login_target_for_provider(CliProxyApi::NAME)
            .context("could not resolve the CLIProxyAPI key for this endpoint")?;
        AppCredentialStore::reread_external_logins();
        let blank = if ProviderAuthentication::has_environment_override(&target.auth) {
            Blank::Environment
        } else if ProviderAuthentication::has_stored_credentials(&AppCredentialStore, &target.auth)?
        {
            Blank::Keep
        } else {
            Blank::Keyless
        };
        Ok(Self {
            setup,
            target,
            blank,
        })
    }

    pub(crate) fn prompt(&self) -> &'static str {
        match self.blank {
            Blank::Keyless => "API key (blank: no key)",
            Blank::Keep => "API key (blank: keep current key)",
            Blank::Environment => "API key overridden by environment (blank: use environment)",
        }
    }

    pub(crate) fn commit(
        &self,
        repository: &ConfigRepository,
        key: &str,
    ) -> anyhow::Result<LoginTarget> {
        if self.blank == Blank::Environment && !key.is_empty() {
            anyhow::bail!("unset the CLIProxyAPI environment key before saving a new key");
        }
        let mut target = self.target.clone();
        if key.is_empty() {
            if Self::prepare(repository, self.setup.clone())?.blank != self.blank {
                anyhow::bail!("CLIProxyAPI credentials changed during login; start again");
            }
            if self.blank == Blank::Keyless {
                target.auth = KEYLESS_AUTH.into();
            }
        }
        let providers = repository.update(|config| {
            self.setup.apply(&mut config.providers)?;
            Ok::<_, anyhow::Error>(config.providers.clone())
        })??;
        providers.activate()?;
        Ok(target)
    }

    /// A lost connection is not a refusal: the daemon can still finish a write.
    pub(crate) fn key_failure(
        &self,
        repository: &ConfigRepository,
        error: &anyhow::Error,
    ) -> anyhow::Error {
        let reason = match error.downcast_ref::<ClientError>().and_then(ClientError::error_code) {
            Some(ErrorCode::KeyRefused) => "the endpoint refused the key",
            Some(ErrorCode::EnvironmentOverride) => "an environment key overrides the saved key",
            Some(ErrorCode::InvalidParams) => "the endpoint is no longer available",
            Some(ErrorCode::CredentialStoreUnavailable) => "the credential store is unavailable",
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
            Err(err) => anyhow::anyhow!("could not save the CLIProxyAPI key: {reason}; could not restore the previous endpoint: {err}"),
        }
    }
}
