use std::sync::Arc;

use tokio::sync::Mutex;

use crate::{
    auth::meta_oauth::{
        mint_meta_tokens, now_unix, MetaOAuthError, API_KEY_MINT_URL, SESSION_EXPIRED,
    },
    credentials::{save_refreshed_tokens, CredentialStore, MetaTokens},
    model::{ModelError, ProviderReportedErrorKind},
    provider::META_MUSE_TOKENS_ACCOUNT,
};

/// Remint this long before the assumed 24 hour key lifetime.
const REFRESH_MARGIN_SECONDS: i64 = 300;

/// Stored Muse session.
///
/// A `META_API_KEY` override is a static Model API key, not a session. Callers
/// resolve that key before constructing this manager so it cannot be saved back
/// as an identity-less token.
pub struct MetaAuthManager {
    client: reqwest::Client,
    store: Arc<dyn CredentialStore>,
    tokens: Mutex<MetaTokens>,
    mint_url: String,
}

impl MetaAuthManager {
    pub(crate) fn from_tokens(store: Arc<dyn CredentialStore>, tokens: MetaTokens) -> Self {
        Self::from_tokens_at(store, tokens, API_KEY_MINT_URL)
    }

    fn from_tokens_at(
        store: Arc<dyn CredentialStore>,
        tokens: MetaTokens,
        mint_url: impl Into<String>,
    ) -> Self {
        Self {
            client: crate::reqwest_client(),
            store,
            tokens: Mutex::new(tokens),
            mint_url: mint_url.into(),
        }
    }

    pub(crate) async fn access_token(&self) -> Result<String, ModelError> {
        let mut tokens = self.tokens.lock().await;
        if meta_api_key_is_expiring(&tokens, now_unix()) {
            *tokens = self.remint(tokens.clone(), /*force*/ false).await?;
        }
        Ok(tokens.api_key.clone())
    }

    async fn remint(&self, mut tokens: MetaTokens, force: bool) -> Result<MetaTokens, ModelError> {
        let client = self.client.clone();
        let store = self.store.clone();
        let url = self.mint_url.clone();
        super::renewal::run(async move {
            if force {
                refresh_locked(&client, store.as_ref(), &mut tokens, &url).await?;
            } else {
                ensure_fresh(&client, store.as_ref(), &mut tokens, &url).await?;
            }
            Ok(tokens)
        })
        .await
    }

    pub(crate) async fn force_refresh(
        &self,
        rejected_key: &str,
    ) -> Result<Option<String>, ModelError> {
        let mut tokens = self.tokens.lock().await;
        if tokens.api_key != rejected_key {
            return Ok(Some(tokens.api_key.clone()));
        }
        *tokens = self.remint(tokens.clone(), /*force*/ true).await?;
        Ok(Some(tokens.api_key.clone()))
    }
}

/// Non-blank `META_API_KEY`, when set in the environment of `store`'s
/// party. This key is not a Muse session.
pub(crate) fn env_api_key(store: &dyn CredentialStore, env_var: &str) -> Option<String> {
    store
        .environment_variable(env_var)
        .filter(|key| !key.trim().is_empty())
}

pub(crate) fn meta_api_key_is_expiring(tokens: &MetaTokens, now: i64) -> bool {
    tokens.api_key_expires_at_unix <= now.saturating_add(REFRESH_MARGIN_SECONDS)
}

pub(crate) async fn ensure_fresh(
    client: &reqwest::Client,
    store: &dyn CredentialStore,
    tokens: &mut MetaTokens,
    mint_url: &str,
) -> Result<(), ModelError> {
    let now = now_unix();
    if !meta_api_key_is_expiring(tokens, now) {
        return Ok(());
    }
    // The 24 hour lifetime is assumed. A key Meta has not expired yet still
    // works if the proactive mint is rate limited or blips.
    let still_accepted = tokens.api_key_expires_at_unix > now;
    match refresh_locked(client, store, tokens, mint_url).await {
        Ok(()) => Ok(()),
        Err(_) if still_accepted => Ok(()),
        Err(error) => Err(error),
    }
}

pub(crate) async fn refresh_locked(
    client: &reqwest::Client,
    store: &dyn CredentialStore,
    tokens: &mut MetaTokens,
    mint_url: &str,
) -> Result<(), ModelError> {
    let renewal = super::renewal::Renewal::begin(store, META_MUSE_TOKENS_ACCOUNT).await?;
    if let Some(current) = renewal.newer(tokens, "meta-muse")? {
        *tokens = current;
        if !meta_api_key_is_expiring(tokens, now_unix()) {
            return Ok(());
        }
    }
    let client = client.clone();
    let previous = tokens.clone();
    let url = mint_url.to_owned();
    *tokens = renewal
        .finish(move |store| {
            Box::pin(async move {
                let refreshed =
                    super::renewal::exchange(refresh_meta_tokens(&client, &previous, &url)).await?;
                save_refreshed_tokens(store, META_MUSE_TOKENS_ACCOUNT, &previous, &refreshed)?;
                Ok(refreshed)
            })
        })
        .await?;
    Ok(())
}

async fn refresh_meta_tokens(
    client: &reqwest::Client,
    tokens: &MetaTokens,
    mint_url: &str,
) -> Result<MetaTokens, ModelError> {
    let identity = tokens.identity_token.trim();
    if identity.is_empty() {
        return Err(missing());
    }
    mint_meta_tokens(client, identity, mint_url)
        .await
        .map_err(|error| match error {
            MetaOAuthError::Unauthorized(_) => ModelError::missing_credentials(SESSION_EXPIRED),
            MetaOAuthError::RateLimited => ModelError::ProviderReported {
                kind: ProviderReportedErrorKind::RateLimit,
                error_type: "rate_limit".into(),
                message: error.to_string(),
            },
            error => ModelError::InvalidResponse(error.to_string()),
        })
}

fn missing() -> ModelError {
    crate::model::registry::missing_credentials_error("meta-muse")
}

#[cfg(test)]
#[path = "meta_token_tests.rs"]
mod tests;
