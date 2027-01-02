use super::{
    fetch_model_records, provider, replace_cached_provider_model_records, CandidateKey,
    CredentialStore, ModelError, ProviderModelEndpoint, ProviderModelRecord, ProviderModelRefresh,
};

/// A discovery result kept private while its login is still a draft.
/// Dropping it leaves the active provider's list and aliases unchanged.
#[non_exhaustive]
pub struct PreparedModels {
    provider: &'static provider::ProviderDescriptor,
    records: Vec<ProviderModelRecord>,
}

impl PreparedModels {
    /// Discover on the selected profile, optionally using only the typed key.
    pub async fn fetch(
        provider: &str,
        auth: &str,
        store: &dyn CredentialStore,
        endpoint: ProviderModelEndpoint<'_>,
        candidate_key: Option<&str>,
    ) -> Result<Self, ModelError> {
        let candidate;
        let store = if let Some(key) = candidate_key {
            let profile = provider::resolve_profile(provider, auth)
                .map_err(|error| ModelError::InvalidResponse(error.to_string()))?;
            candidate = CandidateKey {
                descriptor: profile.provider,
                key,
            };
            &candidate as &dyn CredentialStore
        } else {
            store
        };
        let (provider, records) = fetch_model_records(provider, auth, store, endpoint).await?;
        Ok(Self { provider, records })
    }

    /// Publish only after the matching credential and destination have been accepted.
    pub fn publish(self) -> Result<ProviderModelRefresh, ModelError> {
        let Self { provider, records } = self;
        replace_cached_provider_model_records(
            provider
                .bound_endpoint
                .map_or(provider.name, |e| e.cache_key),
            &records,
        )?;
        Ok(ProviderModelRefresh {
            provider: provider.name.to_string(),
            models: records.into_iter().map(|record| record.model).collect(),
        })
    }
}
