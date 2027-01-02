//! The tokens of an account someone signed in to, and their renewal.
use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use rho_script::language::AccountKey;
use serde::Serialize;
use tokio::sync::Mutex;

use crate::{
    auth::account_login::{self, AccountError},
    credentials::{
        load_sign_in, save_refreshed_tokens, save_sign_in, AccountTokens, CredentialResult,
        CredentialStore, SavedKey,
    },
    model::{ModelError, ProviderReportedErrorKind},
    provider_script::ProviderFunction,
};

/// An account that a provider's file describes: where to sign in with a
/// device code, and where the tokens are renewed and kept.
#[derive(Debug, PartialEq, Eq)]
pub struct AccountSignIn {
    pub(crate) name: &'static str,
    /// Its auth profile, for `/login`.
    pub(crate) id: &'static str,
    pub(crate) env_var: &'static str,
    /// Where the credential store keeps the tokens.
    pub(crate) account: &'static str,
    pub(crate) missing_message: &'static str,
    pub(crate) client_id: &'static str,
    pub(crate) scope: Option<&'static str>,
    pub(crate) device_url: &'static str,
    pub(crate) token_url: &'static str,
    /// Trades the account's token for the API key that requests carry.
    pub(crate) key: Option<KeyTrade>,
}

/// A file's `account_key(...)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct KeyTrade {
    pub(crate) key: &'static AccountKey,
    /// The function that finds the key in the answer.
    pub(crate) read: ProviderFunction,
}

#[cfg(test)]
impl KeyTrade {
    /// The same trade at another address.
    pub(crate) fn at(self, url: String) -> Self {
        let key = AccountKey {
            url,
            body: self.key.body.clone(),
            headers: self.key.headers.clone(),
            read: self.key.read.clone(),
        };
        Self {
            key: Box::leak(Box::new(key)),
            ..self
        }
    }
}

/// What a request to an account's provider carries, and where it goes.
#[derive(Clone)]
pub(crate) struct AccessToken {
    pub(crate) token: String,
    /// Replaces the provider's address.
    pub(crate) api_base: Option<String>,
}

impl From<String> for AccessToken {
    fn from(token: String) -> Self {
        Self {
            token,
            api_base: None,
        }
    }
}

impl From<&AccountTokens> for AccessToken {
    fn from(tokens: &AccountTokens) -> Self {
        Self {
            token: tokens.access_token.clone(),
            api_base: tokens.api_base.clone(),
        }
    }
}

#[derive(Serialize)]
#[serde(untagged)]
enum Saved<'a> {
    Tokens(&'a AccountTokens),
    Key(SavedKey<'a>),
}

impl AccountSignIn {
    #[cfg(test)]
    pub(crate) fn find(auth: &str) -> Option<&'static Self> {
        match crate::provider::resolve_auth_mode(auth)?.1.auth_kind {
            crate::provider::ProviderAuthKind::Account(sign_in) => Some(sign_in),
            _ => None,
        }
    }

    /// The token in the environment, else the saved ones.
    pub(crate) fn tokens(
        &self,
        store: &dyn CredentialStore,
    ) -> CredentialResult<Option<(AccountTokenSource, AccountTokens)>> {
        let env = store.environment_variable(self.env_var);
        if let Some(access_token) = env.filter(|token| !token.trim().is_empty()) {
            let tokens = AccountTokens {
                access_token,
                refresh_token: None,
                expires_at_unix: None,
                scope: String::new(),
                token_type: "Bearer".into(),
                expires_in: None,
                api_base: None,
            };
            return Ok(Some((AccountTokenSource::Env, tokens)));
        }
        Ok(self
            .saved_tokens(store)?
            .map(|tokens| (AccountTokenSource::Store, tokens)))
    }

    pub(crate) fn saved_tokens(
        &self,
        store: &dyn CredentialStore,
    ) -> CredentialResult<Option<AccountTokens>> {
        load_sign_in(store, self.account, self.name, self.id)
    }

    pub(crate) fn save(
        &self,
        store: &dyn CredentialStore,
        tokens: &AccountTokens,
    ) -> CredentialResult<()> {
        save_sign_in(store, self.account, &self.saved(tokens))
    }

    fn saved<'a>(&self, tokens: &'a AccountTokens) -> Saved<'a> {
        if self.key.is_none() {
            return Saved::Tokens(tokens);
        }
        let account_token = tokens.refresh_token.as_deref().unwrap_or_default();
        Saved::Key(SavedKey {
            identity_token: account_token,
            github_access_token: account_token,
            api_key: &tokens.access_token,
            api_key_expires_at_unix: tokens.expires_at_unix.unwrap_or_default(),
            api_base: tokens.api_base.as_deref(),
        })
    }

    /// Saves renewed tokens only if the sign-in they renew is still current.
    /// A logout or a replacement login wins over a late renewal.
    pub(crate) fn save_renewed(
        &self,
        store: &dyn CredentialStore,
        previous: &AccountTokens,
        renewed: &AccountTokens,
    ) -> CredentialResult<()> {
        save_refreshed_tokens(store, self.account, previous, &self.saved(renewed))
    }

    /// Trades `refresh_token` for new tokens, and saves nothing.
    async fn renew(
        &self,
        client: &reqwest::Client,
        refresh_token: &str,
    ) -> Result<AccountTokens, AccountError> {
        account_login::renew(client, self, refresh_token).await
    }

    fn missing(&self) -> ModelError {
        ModelError::MissingCredentials(self.missing_message)
    }
}

const MIN_REFRESH_THRESHOLD_SECONDS: i64 = 300;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountTokenSource {
    Env,
    Store,
}

pub struct AccountAuthManager {
    client: reqwest::Client,
    sign_in: &'static AccountSignIn,
    store: Arc<dyn CredentialStore>,
    source: AccountTokenSource,
    tokens: Mutex<AccountTokens>,
}

impl AccountAuthManager {
    pub(crate) fn from_tokens(
        sign_in: &'static AccountSignIn,
        store: Arc<dyn CredentialStore>,
        source: AccountTokenSource,
        tokens: AccountTokens,
    ) -> Self {
        Self {
            client: crate::reqwest_client(),
            sign_in,
            store,
            source,
            tokens: Mutex::new(tokens),
        }
    }

    pub(crate) async fn access_token(&self) -> Result<AccessToken, ModelError> {
        let mut tokens = self.tokens.lock().await;
        if self.source == AccountTokenSource::Store && token_is_expiring(&tokens) {
            *tokens = self.renew(tokens.clone(), Renew::WhenDue).await?;
        }
        Ok(AccessToken::from(&*tokens))
    }

    async fn renew(
        &self,
        mut tokens: AccountTokens,
        when: Renew,
    ) -> Result<AccountTokens, ModelError> {
        let client = self.client.clone();
        let store = self.store.clone();
        let sign_in = self.sign_in;
        super::renewal::run(async move {
            match when {
                Renew::WhenDue => {
                    ensure_fresh(&client, store.as_ref(), sign_in, &mut tokens).await?
                }
                Renew::Now => refresh_locked(&client, store.as_ref(), sign_in, &mut tokens).await?,
            }
            Ok(tokens)
        })
        .await
    }

    pub(crate) async fn identity(&self) -> serde_json::Value {
        let from_env = self.source == AccountTokenSource::Env;
        serde_json::json!([from_env, &*self.tokens.lock().await])
    }

    pub(crate) async fn force_refresh(
        &self,
        rejected: &AccessToken,
    ) -> Result<Option<AccessToken>, ModelError> {
        if self.source == AccountTokenSource::Env {
            return Ok(None);
        }
        let mut tokens = self.tokens.lock().await;
        if tokens.access_token == rejected.token {
            *tokens = self.renew(tokens.clone(), Renew::Now).await?;
        }
        Ok(Some(AccessToken::from(&*tokens)))
    }
}

#[derive(Clone, Copy)]
enum Renew {
    WhenDue,
    /// The provider refused the token.
    Now,
}

/// Renews a token that is past half its life. If the provider can't for now,
/// the token stays in use until it expires. Every other failure counts: a
/// sign-in that is refused or gone, or a renewed one that could not be saved.
pub(crate) async fn ensure_fresh(
    client: &reqwest::Client,
    store: &dyn CredentialStore,
    sign_in: &'static AccountSignIn,
    tokens: &mut AccountTokens,
) -> Result<(), ModelError> {
    if !token_is_expiring(tokens) {
        return Ok(());
    }
    match refresh_locked(client, store, sign_in, tokens).await {
        Err(ModelError::InvalidResponse(_) | ModelError::ProviderReported { .. })
            if tokens
                .expires_at_unix
                .is_some_and(|expires| expires > now_unix()) =>
        {
            Ok(())
        }
        renewed => renewed,
    }
}

async fn refresh_locked(
    client: &reqwest::Client,
    store: &dyn CredentialStore,
    sign_in: &'static AccountSignIn,
    tokens: &mut AccountTokens,
) -> Result<(), ModelError> {
    let renewal = super::renewal::Renewal::begin(store, sign_in.account).await?;
    if let Some(current) = renewal.newer(tokens, sign_in.id)? {
        *tokens = current;
        if !token_is_expiring(tokens) {
            return Ok(());
        }
    }
    let client = client.clone();
    let previous = tokens.clone();
    let refreshed = renewal
        .finish(move |store| {
            Box::pin(async move {
                let refresh_token = previous
                    .refresh_token
                    .as_deref()
                    .ok_or_else(|| sign_in.missing())?;
                let refreshed = sign_in
                    .renew(&client, refresh_token)
                    .await
                    .map_err(|error| match error {
                        AccountError::Timeout => super::renewal::timed_out(),
                        AccountError::Unauthorized(_) => sign_in.missing(),
                        AccountError::RateLimited => ModelError::ProviderReported {
                            kind: ProviderReportedErrorKind::RateLimit,
                            error_type: "rate_limit".into(),
                            message: format!("{} {error}", sign_in.name),
                        },
                        AccountError::Request(_)
                        | AccountError::Device(_)
                        | AccountError::NoKey(_)
                        | AccountError::InvalidToken(_) => {
                            ModelError::InvalidResponse(format!("{} {error}", sign_in.name))
                        }
                    })?;
                sign_in.save_renewed(store, &previous, &refreshed)?;
                Ok(refreshed)
            })
        })
        .await?;
    *tokens = refreshed;
    Ok(())
}

/// A new token for a request that was sent with `refused`. `None` if the
/// sign-in can't be renewed.
pub(crate) async fn renew_refused(
    client: &reqwest::Client,
    store: &dyn CredentialStore,
    sign_in: &'static AccountSignIn,
    refused: &AccessToken,
) -> Result<Option<AccessToken>, ModelError> {
    let Some((AccountTokenSource::Store, mut tokens)) = sign_in.tokens(store)? else {
        return Ok(None);
    };
    if tokens.access_token == refused.token {
        refresh_locked(client, store, sign_in, &mut tokens).await?;
    }
    Ok(Some(AccessToken::from(&tokens)))
}

fn token_is_expiring(tokens: &AccountTokens) -> bool {
    let threshold = tokens
        .expires_in
        .and_then(|seconds| i64::try_from(seconds / 2).ok())
        .unwrap_or_default()
        .max(MIN_REFRESH_THRESHOLD_SECONDS);
    tokens
        .expires_at_unix
        .is_some_and(|expires| expires <= now_unix() + threshold)
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

#[cfg(test)]
#[path = "account_token_tests.rs"]
mod tests;
