//! CLIProxyAPI shares the custom adapters, not the credentials or cached list
//! of a custom host that happens to have the same name.

use std::sync::Arc;

use sha2::{Digest, Sha256};
use url::Url;

use super::{
    intern, intern_custom_openai_compatible_providers, leak_str, lock_write, publish,
    CustomProviderSpec, OpenAiCompatibleApi, ProviderDescriptor,
};
use crate::{
    credentials::{CredentialResult, CredentialStore},
    model::ModelError,
};

/// Where inference would get its credential for one CLIProxyAPI base.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CliProxyApiKey {
    Keyless,
    Stored,
    Environment,
}

/// An explicitly configured CLIProxyAPI endpoint. Not a reserved provider name.
#[derive(Clone, Copy)]
pub struct CliProxyApi<'a> {
    pub base_url: &'a Url,
    pub api: OpenAiCompatibleApi,
}

impl CliProxyApi<'_> {
    pub const NAME: &'static str = "cliproxyapi";

    /// Inspect a proposed base without publishing or permanently interning it.
    pub fn key_source(self, store: &dyn CredentialStore) -> CredentialResult<CliProxyApiKey> {
        let (account, variable) = credentials(&digest(self.base_url.as_str()));
        let present = |value: String| !value.trim().is_empty();
        if store.environment_variable(&variable).is_some_and(present) {
            Ok(CliProxyApiKey::Environment)
        } else if store.get_secret_fresh(&account)?.is_some_and(present) {
            Ok(CliProxyApiKey::Stored)
        } else {
            Ok(CliProxyApiKey::Keyless)
        }
    }

    pub(super) fn is_endpoint_key(name: &str) -> bool {
        name.split_once(':').is_some_and(|(provider, hash)| {
            provider == Self::NAME && hex::decode_to_slice(hash, &mut [0; 32]).is_ok()
        })
    }

    /// Intern this endpoint alongside the other hosts for a thread or task scope.
    pub fn intern_with<'a>(
        self,
        hosts: impl Iterator<Item = CustomProviderSpec<'a>>,
    ) -> anyhow::Result<Arc<[String]>> {
        anyhow::ensure!(
            matches!(
                self.api,
                OpenAiCompatibleApi::Responses | OpenAiCompatibleApi::ChatCompletions
            ),
            "unsupported CLIProxyAPI wire API"
        );
        let hosts: Vec<_> = hosts.collect();
        anyhow::ensure!(
            !hosts.iter().any(|spec| spec.name == Self::NAME),
            "duplicate CLIProxyAPI host"
        );
        let mut names = intern_custom_openai_compatible_providers(hosts)?.to_vec();
        let hash = digest(self.base_url.as_str());
        let key = format!("{}:{hash}:{}", Self::NAME, self.api.as_str());
        let mut registry = lock_write();
        if !registry.interned.contains_key(&key) {
            let endpoint = BoundEndpoint {
                cache_key: leak_str(format!("{}:{hash}", Self::NAME)),
                hash: leak_str(hash),
            };
            intern(
                CustomProviderSpec::new(Self::NAME, None).with_api(self.api),
                &key,
                Some(endpoint),
                &mut registry,
            );
        }
        names.push(key);
        Ok(names.into())
    }

    /// Publish this endpoint and the other configured hosts as the foreground set.
    pub fn install_with<'a>(
        self,
        hosts: impl Iterator<Item = CustomProviderSpec<'a>>,
    ) -> anyhow::Result<()> {
        publish(&self.intern_with(hosts)?);
        Ok(())
    }
}

fn digest(base: &str) -> String {
    hex::encode(Sha256::digest(base.trim_end_matches('/').as_bytes()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BoundEndpoint {
    pub(crate) cache_key: &'static str,
    hash: &'static str,
}

impl BoundEndpoint {
    pub(super) fn credentials(self) -> (&'static str, &'static str) {
        let (account, variable) = credentials(self.hash);
        (leak_str(account), leak_str(variable))
    }
}

fn credentials(hash: &str) -> (String, String) {
    (
        format!("provider:cliproxyapi:inference:{hash}"),
        format!("RHO__CLIPROXYAPI_{hash}_API_KEY"),
    )
}

impl ProviderDescriptor {
    /// Discovery and inference must use the same base as credential selection.
    pub(crate) fn endpoint_client(
        self,
        builder: reqwest::ClientBuilder,
        base: Option<&Url>,
    ) -> Result<reqwest::ClientBuilder, ModelError> {
        let Some(endpoint) = self.bound_endpoint else {
            return Ok(builder);
        };
        if base.is_none_or(|url| digest(url.as_str()) != endpoint.hash) {
            return Err(ModelError::InvalidResponse(
                "configured provider endpoint changed".into(),
            ));
        }
        Ok(builder.redirect(reqwest::redirect::Policy::none()))
    }
}
