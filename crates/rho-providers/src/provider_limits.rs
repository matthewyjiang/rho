//! What `/limits` shows for a provider whose file reads it: the file says what
//! to ask the provider and turns its answer into bars. The request is signed
//! in as a model request is, so the file never sees the key.
use std::{
    sync::{Arc, LazyLock},
    time::Duration,
};

use anyhow::bail;
use reqwest::{header::ACCEPT, StatusCode};
use rho_script::Call;
use serde_json::Value as Json;

pub use rho_script::language::{Bar, BarWindow};

use crate::{
    auth::{
        provider_credentials::{ApplicationCredentialSource, ProviderCredentialSource as _},
        renewal::wait_for_turn,
    },
    credentials::CredentialStore,
    model::ModelError,
    provider::{ProviderDescriptor, ResolvedProviderProfile},
    providers::{builder::ProviderCredential, openai_compatible::CompatibleAuth},
};

static GLOBALS: LazyLock<rho_script::Globals> =
    LazyLock::new(|| rho_script::globals(rho_script::provider));

/// A tripwire, as for the functions of command extensions.
const DEADLINE: Duration = Duration::from_secs(2);

/// A file's `limits(...)`.
#[derive(Debug)]
pub struct ProviderLimits {
    pub provider: &'static ProviderDescriptor,
    pub(crate) url: &'static str,
    /// The function that reads the answer.
    pub(crate) read: &'static str,
    /// The file's name and text.
    pub(crate) file: (&'static str, &'static str),
}

/// A provider's sign-in, for its limits.
pub struct LimitsLogin(CompatibleAuth);

impl ProviderLimits {
    /// Every built-in provider whose file reads its limits.
    pub fn all() -> &'static [Self] {
        &crate::provider::LIMITS
    }

    /// The sign-in a new conversation would use, if there is one.
    pub fn login(
        &self,
        store: Arc<dyn CredentialStore>,
    ) -> Result<Option<LimitsLogin>, ModelError> {
        let profile = ResolvedProviderProfile {
            provider: self.provider,
            auth: self.provider.discovery_auth(store.as_ref()),
        };
        match ApplicationCredentialSource::new(store).acquire(profile) {
            Ok(ProviderCredential::OpenAiCompatible(auth)) => Ok(Some(LimitsLogin(auth))),
            Ok(
                ProviderCredential::OpenAi { .. }
                | ProviderCredential::AnthropicApiKey(_)
                | ProviderCredential::GoogleApiKey(_)
                | ProviderCredential::GitHubCopilot(_)
                | ProviderCredential::Xai(_)
                | ProviderCredential::Aws(_),
            ) => Err(ModelError::UnsupportedProvider(self.provider.name.into())),
            Err(ModelError::MissingCredentials(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Asks the provider. A refused sign-in is renewed once. `client` must not
    /// follow redirects, which could carry the key to another address.
    pub async fn request(
        &self,
        client: &reqwest::Client,
        login: &LimitsLogin,
    ) -> Result<reqwest::Response, ModelError> {
        let send = |token: String| async move {
            let request = client.get(self.url).bearer_auth(token);
            request.header(ACCEPT, "application/json").send().await
        };
        match &login.0 {
            CompatibleAuth::ApiKey(key) => Ok(send(key.clone()).await?),
            CompatibleAuth::Account(auth) => {
                let token = wait_for_turn(auth.access_token()).await?;
                let response = send(token.clone()).await?;
                if response.status() != StatusCode::UNAUTHORIZED {
                    return Ok(response);
                }
                match wait_for_turn(auth.force_refresh(&token)).await? {
                    Some(renewed) => Ok(send(renewed).await?),
                    None => Ok(response),
                }
            }
            CompatibleAuth::None
            | CompatibleAuth::MetaOAuth(_)
            | CompatibleAuth::OllamaDevice(_)
            | CompatibleAuth::Command(_) => {
                Err(ModelError::UnsupportedProvider(self.provider.name.into()))
            }
        }
    }

    /// What the file's function makes of the provider's answer. `None` is a bar
    /// it couldn't read.
    pub async fn bars(&self, answer: Json) -> anyhow::Result<Vec<Option<Bar>>> {
        let (name, source) = self.file;
        let ast = rho_script::parse(name, source.to_owned())?;
        let script = Arc::new(rho_script::Script::load_with(ast, &GLOBALS)?);
        let question = rho_script::Question::new(
            self.read,
            [rho_script::Argument::Data(answer)],
            Arc::new(|_| Box::pin(async { bail!("a provider's file can't run programs") })),
        );
        match script.ask(question, DEADLINE).await {
            Ok(bars) => {
                let bars: Vec<Option<Call<Bar>>> = serde_json::from_str(&bars)?;
                Ok(bars.into_iter().map(|bar| Some(bar?.0)).collect())
            }
            Err(rho_script::Unanswered::Broken(error)) => Err(error),
            Err(other) => bail!("{}: {other:?}", self.read),
        }
    }
}

impl LimitsLogin {
    /// Differs for another sign-in, and after a renewal. Holds secrets.
    pub async fn identity(&self) -> Json {
        match &self.0 {
            CompatibleAuth::ApiKey(key) => key.as_str().into(),
            CompatibleAuth::Account(auth) => auth.identity().await,
            CompatibleAuth::None
            | CompatibleAuth::MetaOAuth(_)
            | CompatibleAuth::OllamaDevice(_)
            | CompatibleAuth::Command(_) => Json::Null,
        }
    }
}

#[cfg(test)]
#[path = "provider_limits_tests.rs"]
mod tests;
