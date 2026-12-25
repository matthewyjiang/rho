//! A sign-in to a custom host or Ollama, which has an address to save as
//! well as a key, or to Bedrock, which has an AWS profile and region. It is
//! held here until the key prompt is answered, and taken back when the
//! daemon refuses the key or the AWS login fails, so config never keeps a
//! host nobody signed in to, nor replaces a working one.

use anyhow::Context;
use rho_providers::{
    model::catalog::{self, LoginTarget},
    provider::OpenAiCompatibleApi,
};

use crate::{
    app::config_repository::ConfigRepository,
    config::{LoginRecord, ProviderConfigs},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HostLogin {
    name: String,
    previous: Option<LoginRecord>,
    proposed: LoginRecord,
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

    /// Bedrock's AWS `profile` (`None` for the one the environment
    /// selects) and `region`, for its AWS login `target`.
    pub(crate) fn bedrock_aws(
        repository: &ConfigRepository,
        target: LoginTarget,
        profile: Option<&str>,
        region: &str,
    ) -> anyhow::Result<(Self, LoginTarget)> {
        let name = target.provider.clone();
        let (login, _) = Self::edited(repository, &name, |providers| {
            Ok(providers.set_bedrock_aws_login(profile, region)?)
        })?;
        Ok((login, target))
    }

    /// Bedrock's `region`, for its API key login `target`; a profile an
    /// AWS login recorded stays.
    pub(crate) fn bedrock_key(
        repository: &ConfigRepository,
        target: LoginTarget,
        region: &str,
    ) -> anyhow::Result<(Self, LoginTarget)> {
        let name = target.provider.clone();
        let (login, _) = Self::edited(repository, &name, |providers| {
            Ok(providers.set_bedrock_region(region)?)
        })?;
        Ok((login, target))
    }

    /// Checks the edit and finds the host's key login, writing nothing.
    fn prepare(
        repository: &ConfigRepository,
        name: &str,
        edit: impl FnOnce(&mut ProviderConfigs) -> anyhow::Result<()>,
    ) -> anyhow::Result<(Self, LoginTarget)> {
        let (login, providers) = Self::edited(repository, name, edit)?;
        // A new host is known only inside this overlay until it is saved.
        let _scope = providers.thread_scope()?;
        let target = catalog::login_target_for_provider(name)
            .with_context(|| format!("{name} has no API key login"))?;
        Ok((login, target))
    }

    /// `name`'s record before and after `edit`, and the edited providers.
    fn edited(
        repository: &ConfigRepository,
        name: &str,
        edit: impl FnOnce(&mut ProviderConfigs) -> anyhow::Result<()>,
    ) -> anyhow::Result<(Self, ProviderConfigs)> {
        let mut providers = repository.load()?.providers;
        let previous = providers.login_record(name);
        edit(&mut providers)?;
        let proposed = providers
            .login_record(name)
            .with_context(|| format!("could not set up {name}"))?;
        let login = Self {
            name: name.to_owned(),
            previous,
            proposed,
        };
        Ok((login, providers))
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// What the login saves, for a person: the address, or Bedrock's
    /// profile and region.
    pub(crate) fn describe(&self) -> String {
        match &self.proposed {
            LoginRecord::Host(endpoint) => endpoint.base_url.to_string(),
            LoginRecord::Bedrock(_) => match self.bedrock_settings() {
                (Some(profile), Some(region)) => format!("profile {profile}, region {region}"),
                (None, Some(region)) => format!("region {region}"),
                (Some(profile), None) => format!("profile {profile}"),
                (None, None) => "the AWS settings of the environment".into(),
            },
        }
    }

    /// Bedrock's proposed profile and region.
    fn bedrock_settings(&self) -> (Option<&str>, Option<&str>) {
        match &self.proposed {
            LoginRecord::Bedrock(bedrock) => (bedrock.profile(), bedrock.region()),
            LoginRecord::Host(_) => (None, None),
        }
    }

    /// Saves the host, which the daemon needs to check a key with it.
    pub(crate) fn save(&self, repository: &ConfigRepository) -> anyhow::Result<()> {
        let providers = repository.update(|config| {
            if config.providers.login_record(&self.name) != self.previous {
                anyhow::bail!("{} changed during the login; start again", self.name);
            }
            config
                .providers
                .set_login_record(&self.name, Some(self.proposed.clone()));
            Ok(config.providers.clone())
        })??;
        providers.activate()
    }

    /// Puts back what [`Self::save`] replaced, unless the host was edited
    /// since.
    pub(crate) fn undo(&self, repository: &ConfigRepository) -> anyhow::Result<()> {
        let providers = repository.update(|config| {
            if config.providers.login_record(&self.name).as_ref() == Some(&self.proposed) {
                config
                    .providers
                    .set_login_record(&self.name, self.previous.clone());
            }
            config.providers.clone()
        })?;
        providers.activate()
    }
}

/// A [`HostLogin`] saved while its login runs. Dropping it puts back what
/// the login replaced, so whatever ends the login early does, unless the
/// login succeeded ([`Self::keep`]).
#[must_use]
pub(crate) struct SavedHost {
    login: HostLogin,
    repository: ConfigRepository,
    kept: bool,
}

impl SavedHost {
    pub(crate) fn save(login: HostLogin, repository: &ConfigRepository) -> anyhow::Result<Self> {
        login.save(repository)?;
        Ok(Self {
            login,
            repository: repository.clone(),
            kept: false,
        })
    }

    /// The login succeeded, so what it saved stays.
    pub(crate) fn keep(mut self) {
        self.kept = true;
    }
}

impl Drop for SavedHost {
    fn drop(&mut self) {
        if self.kept {
            return;
        }
        if let Err(error) = self.login.undo(&self.repository) {
            tracing::warn!(
                provider = self.login.name(),
                "could not put back the settings a login replaced: {error:#}"
            );
        }
    }
}

#[cfg(test)]
#[path = "host_tests.rs"]
mod tests;
