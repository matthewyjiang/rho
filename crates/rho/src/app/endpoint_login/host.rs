//! A sign-in to a custom host or Ollama, which has an address to save as
//! well as a key. It is held here until the key prompt is answered, and
//! taken back when the daemon refuses the key, so config never keeps a host
//! nobody signed in to.

use anyhow::Context;
use rho_providers::{
    model::catalog::{self, LoginTarget},
    provider::OpenAiCompatibleApi,
};

use crate::{
    app::config_repository::ConfigRepository,
    config::{ProviderConfigs, ProviderEndpointConfig},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HostLogin {
    name: String,
    previous: Option<ProviderEndpointConfig>,
    proposed: ProviderEndpointConfig,
}

impl HostLogin {
    /// A new custom host, or another address for the one called `name`.
    pub(crate) fn custom(
        repository: &ConfigRepository,
        name: &str,
        base_url: &str,
        api: OpenAiCompatibleApi,
    ) -> anyhow::Result<(Self, LoginTarget)> {
        Self::prepare(repository, name, |providers| {
            providers.set_custom_endpoint(name, base_url, api)
        })
    }

    /// The address of a built-in host whose login collects one.
    pub(crate) fn builtin(
        repository: &ConfigRepository,
        name: &str,
        base_url: &str,
    ) -> anyhow::Result<(Self, LoginTarget)> {
        Self::prepare(repository, name, |providers| {
            providers.set_endpoint(name, base_url)
        })
    }

    /// Checks the edit and finds the host's key login, writing nothing.
    fn prepare(
        repository: &ConfigRepository,
        name: &str,
        edit: impl FnOnce(&mut ProviderConfigs) -> anyhow::Result<()>,
    ) -> anyhow::Result<(Self, LoginTarget)> {
        let mut providers = repository.load()?.providers;
        let previous = providers.host(name).cloned();
        edit(&mut providers)?;
        let proposed = providers
            .host(name)
            .cloned()
            .with_context(|| format!("could not set the address of {name}"))?;
        // A new host is known only inside this overlay until it is saved.
        let _scope = providers.thread_scope()?;
        let target = catalog::login_target_for_provider(name)
            .with_context(|| format!("{name} has no API key login"))?;
        let login = Self {
            name: name.to_owned(),
            previous,
            proposed,
        };
        Ok((login, target))
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn base_url(&self) -> &str {
        self.proposed.base_url.as_str()
    }

    /// Saves the host, which the daemon needs to check a key with it.
    pub(crate) fn save(&self, repository: &ConfigRepository) -> anyhow::Result<()> {
        let providers = repository.update(|config| {
            if config.providers.host(&self.name) != self.previous.as_ref() {
                anyhow::bail!("{} changed during the login; start again", self.name);
            }
            self.set(&mut config.providers, Some(self.proposed.clone()));
            Ok(config.providers.clone())
        })??;
        providers.activate()
    }

    /// Puts back what [`Self::save`] replaced, unless the host was edited
    /// since.
    pub(crate) fn undo(&self, repository: &ConfigRepository) -> anyhow::Result<()> {
        let providers = repository.update(|config| {
            if config.providers.host(&self.name) == Some(&self.proposed) {
                self.set(&mut config.providers, self.previous.clone());
            }
            config.providers.clone()
        })?;
        providers.activate()
    }

    fn set(&self, providers: &mut ProviderConfigs, endpoint: Option<ProviderEndpointConfig>) {
        if self.name == "ollama" {
            providers.ollama = endpoint;
            return;
        }
        match endpoint {
            Some(endpoint) => {
                providers.custom.insert(self.name.clone(), endpoint);
            }
            None => {
                providers.custom.remove(&self.name);
            }
        }
    }
}
