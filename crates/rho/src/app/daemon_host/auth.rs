//! `rho/auth/list`, `rho/auth/key`, and `rho/auth/logout`: the auth
//! profiles a client can sign in to, and the daemon writing the credential
//! store its sessions read (#1662). Interactive logins are `logins.rs`'s.
//!
//! [`crate::app::credential_writes`] does the work, checking and saving
//! keys and signing out against the store the daemon's config selects
//! when the request runs. Every write
//! moves the process's credential generation, so each running session uses
//! a new key, or drops a deleted one, from its next prompt, and
//! [`credentials_changed`] refreshes the options of each session not in a
//! turn, whose models to switch to follow the store. Config and the OS
//! keyring block, so those steps run off the async workers.
//!
//! A key reaches the daemon only over its private socket. Nothing here logs
//! a request's params, and errors that could quote a key have it removed
//! before they leave [`crate::app::credential_writes`].

use std::sync::Arc;

use rho_protocol::{
    AuthKeyParams, AuthKeyResponse, AuthKind, AuthListParams, AuthListResponse, AuthLogoutParams,
    AuthLogoutResponse, AuthStatus, AuthSummary, ClientEnvironment, ErrorCode, RpcError,
    UncheckedKey, UncheckedReason,
};
use rho_providers::{
    auth::login_dispatch::{AuthenticationMethod, ProviderAuthentication},
    credentials::{available_auth_modes, CredentialStore},
    model::catalog::{self, LoginTarget},
};

use super::sessions::{session_environment, Sessions};
use crate::{
    app::{
        config_repository::ConfigRepository,
        credential_writes::{self, ApiKeyAuth, CredentialWriteError, KeyCheck},
    },
    config::Config,
    credential_store::AppCredentialStore,
};

/// The credentials of the client that sent `environment` with a sign-in
/// request: the ones its sessions read (see
/// [`crate::credential_store::ClientCredentialStore`]), so what it saves or
/// deletes is what they then find.
pub(super) fn client_credentials(
    environment: &ClientEnvironment,
) -> Result<Arc<dyn CredentialStore>, RpcError> {
    Ok(session_environment(environment)?.credentials())
}

/// The config the daemon reads, found as a session open finds it.
pub(super) fn repository() -> ConfigRepository {
    ConfigRepository::new(None)
}

/// The auth profiles a client can sign in to: the login targets the TUI's
/// `/login` picker offers, which are ACP's auth methods too, with the
/// custom providers of the daemon's config.
pub(super) async fn list(params: AuthListParams) -> Result<AuthListResponse, RpcError> {
    let credentials = client_credentials(&params.environment)?;
    let (config, mut signed_in) = config_and_auths(Arc::clone(&credentials)).await?;
    signed_in.retain(|auth| !config.providers.awaits_config_login(auth));
    if !aws_login_status::signed_in(&config, credentials) {
        signed_in.retain(|auth| !is_aws_login(auth));
    }
    Ok(AuthListResponse {
        auths: offered(&signed_in),
    })
}

/// Whether an AWS login still works, for `rho/auth/list`, which must not
/// wait for the AWS CLI. It answers from the last check and starts the
/// next in the background, one at a time, so an expired SSO session shows
/// signed out from the list after it, and the login is offered again.
/// Nothing runs while Bedrock is not set up, or for whoever signs in to it
/// with an API key.
pub(super) mod aws_login_status {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, PoisonError,
    };

    use rho_providers::{
        auth::{aws_login::AwsLogin, login_dispatch::ProviderAuthentication},
        credentials::CredentialStore,
    };

    use crate::config::Config;

    /// The profile last checked, and whether the CLI exported its
    /// credentials then.
    static LAST: Mutex<Option<(Option<String>, bool)>> = Mutex::new(None);
    static CHECKING: AtomicBool = AtomicBool::new(false);

    pub(super) fn signed_in(config: &Config, credentials: Arc<dyn CredentialStore>) -> bool {
        let Some((_, profile)) = config.providers.bedrock_login() else {
            return false;
        };
        if ProviderAuthentication::has_credentials(credentials.as_ref(), "aws-bedrock-api-key")
            .unwrap_or(false)
        {
            return true;
        }
        let profile = profile.map(str::to_owned);
        let last = LAST
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .filter(|(checked, _)| *checked == profile)
            .is_none_or(|(_, signed_in)| signed_in);
        if !CHECKING.swap(true, Ordering::AcqRel) {
            tokio::spawn(async move {
                let signed_in = AwsLogin::for_store(credentials.as_ref())
                    .signed_in(profile.as_deref())
                    .await;
                *LAST.lock().unwrap_or_else(PoisonError::into_inner) = Some((profile, signed_in));
                CHECKING.store(false, Ordering::Release);
            });
        }
        last
    }

    /// An AWS login to `profile` just worked.
    pub(in crate::app::daemon_host) fn signed_in_now(profile: Option<&str>) {
        *LAST.lock().unwrap_or_else(PoisonError::into_inner) =
            Some((profile.map(str::to_owned), true));
    }
}

/// Whether `auth` signs in through the AWS CLI.
fn is_aws_login(auth: &str) -> bool {
    rho_providers::provider::resolve_auth_mode(auth).is_some_and(|(_, mode)| {
        matches!(
            mode.auth_kind,
            rho_providers::provider::ProviderAuthKind::AwsCli { .. }
        )
    })
}

/// Every profile `rho/auth/list` offers, given the auths `signed_in`.
pub(super) fn offered(signed_in: &[String]) -> Vec<AuthSummary> {
    catalog::login_targets()
        .into_iter()
        .filter_map(|target| summary(target, signed_in))
        .collect()
}

/// How a client signs in to `auth`: `None` for a profile that takes no
/// credential, or one rho does not know.
pub(super) fn kind(auth: &str) -> Option<AuthKind> {
    match ProviderAuthentication::method(auth).ok()? {
        AuthenticationMethod::None => None,
        AuthenticationMethod::ApiKey { .. } => Some(AuthKind::ApiKey),
        AuthenticationMethod::Interactive { .. } => Some(AuthKind::Login),
    }
}

/// The daemon's config, with the credential store it selects opened, and
/// the auths `credentials` has credentials for. Config and the OS keyring
/// block, so it runs off the async workers.
pub(super) async fn config_and_auths(
    credentials: Arc<dyn CredentialStore>,
) -> Result<(Config, Vec<String>), RpcError> {
    off_workers(move || -> Result<_, CredentialWriteError> {
        let config = credential_writes::load_config_and_store(&repository())?;
        // The TUI and ACP still sign in in their own processes until they
        // become daemon clients (#1667, #1670), so their logins are new to
        // the OS store's cache.
        AppCredentialStore::reread_external_logins();
        Ok((config, available_auth_modes(credentials.as_ref())))
    })
    .await?
    .map_err(RpcError::from)
}

/// `target` as `rho/auth/list` reports it, given the auths `signed_in`;
/// `None` for one that takes no credential.
fn summary(target: LoginTarget, signed_in: &[String]) -> Option<AuthSummary> {
    let kind = kind(&target.auth)?;
    let status = if signed_in.contains(&target.auth) {
        AuthStatus::SignedIn
    } else {
        AuthStatus::SignedOut
    };
    let LoginTarget {
        provider,
        auth,
        label,
    } = target;
    Some(AuthSummary {
        auth,
        provider,
        label,
        kind,
        status,
    })
}

/// What every credential write is followed by: forget the OS store's
/// cached reads, so the refresh sees this write and any login another
/// process saved since (the TUI's or ACP's, until #1667 and #1670), then
/// refresh every loaded session's options and every client's model list,
/// whose models follow the store.
pub(super) async fn credentials_changed(sessions: &Sessions) {
    AppCredentialStore::reread_external_logins();
    sessions.models_changed().await;
}

/// Checks `params.key` with its provider and saves it, then fetches the
/// provider's model lists with it. Only the provider's check and the fetch
/// run on the async workers.
pub(super) async fn save_key(params: AuthKeyParams) -> Result<AuthKeyResponse, RpcError> {
    let AuthKeyParams {
        auth,
        key,
        environment,
    } = params;
    let credentials = client_credentials(&environment)?;
    let asked = Arc::clone(&credentials);
    let (config, login, key) = off_workers(move || -> Result<_, CredentialWriteError> {
        let mut config = credential_writes::load_config_and_store(&repository())?;
        let login = ApiKeyAuth::resolve(&auth, asked.as_ref())?;
        let key = key.trim();
        if key.is_empty() {
            return Err(CredentialWriteError::BlankKey);
        }
        login.settle_region(&mut config, asked.as_ref())?;
        Ok((config, login, key.to_owned()))
    })
    .await??;
    let check = login.check(&key, &config).await?;
    let saved_to = Arc::clone(&credentials);
    let config = off_workers(move || {
        login.save(&key, saved_to.as_ref())?;
        login.record_login(&repository(), &config)?;
        Ok::<_, CredentialWriteError>(config)
    })
    .await??;
    tracing::info!(auth = %login.auth(), "saved an API key");
    let refreshed =
        super::models::refresh_after_sign_in(login.auth(), credentials.as_ref(), &config).await;
    Ok(AuthKeyResponse {
        unchecked: unchecked(check),
        refreshed,
    })
}

pub(super) fn unchecked(check: KeyCheck) -> Option<UncheckedKey> {
    match check {
        KeyCheck::Accepted => None,
        KeyCheck::NoModelListing => Some(UncheckedKey {
            reason: UncheckedReason::NoModelListing,
            message: "rho lists no models for this provider, so it cannot ask about a key".into(),
        }),
        KeyCheck::Unreachable(message) => Some(UncheckedKey {
            reason: UncheckedReason::Unreachable,
            message,
        }),
        KeyCheck::Forbidden => Some(UncheckedKey {
            reason: UncheckedReason::Forbidden,
            message: "the key may not list the provider's models (HTTP 403 Forbidden), so rho could not ask about it".into(),
        }),
    }
}

/// Deletes `params.auth`'s saved credentials.
pub(super) async fn logout(params: AuthLogoutParams) -> Result<AuthLogoutResponse, RpcError> {
    let AuthLogoutParams { auth, environment } = params;
    let credentials = client_credentials(&environment)?;
    let signed_out = auth.clone();
    off_workers(move || {
        credential_writes::sign_out_named(&auth, &repository(), credentials.as_ref())
    })
    .await??;
    tracing::info!(auth = %signed_out, "signed out");
    Ok(AuthLogoutResponse {})
}

/// Runs `operation`, which blocks on config or the credential store, on
/// tokio's blocking pool.
pub(super) async fn off_workers<T: Send + 'static>(
    operation: impl FnOnce() -> T + Send + 'static,
) -> Result<T, RpcError> {
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(|error| {
            RpcError::new(
                ErrorCode::InternalError,
                format!("the blocking task did not finish: {error}"),
            )
        })
}

impl From<CredentialWriteError> for RpcError {
    fn from(error: CredentialWriteError) -> Self {
        let code = match &error {
            CredentialWriteError::UnknownAuth { .. }
            | CredentialWriteError::NotAnApiKey { .. }
            | CredentialWriteError::NoCredentials { .. }
            | CredentialWriteError::NoRegion
            | CredentialWriteError::BlankKey => ErrorCode::InvalidParams,
            // A credential in the asking client's environment wins over a
            // saved one in that client's sessions, so the message says where
            // to unset it.
            CredentialWriteError::EnvironmentOverride {
                auth,
                variable,
                write,
            } => {
                let data = serde_json::to_value(rho_protocol::EnvironmentOverride {
                    variable: (*variable).to_owned(),
                })
                .expect("an environment override serializes");
                return RpcError::new(
                    ErrorCode::EnvironmentOverride,
                    format!(
                        "'{auth}' reads its credential from {variable} in this client's environment, which wins over a saved one; unset it there to {write}"
                    ),
                )
                .with_data(data);
            }
            CredentialWriteError::KeyRefused { .. } => ErrorCode::KeyRefused,
            CredentialWriteError::Config(_) => ErrorCode::InternalError,
            CredentialWriteError::Store(_) => ErrorCode::CredentialStoreUnavailable,
        };
        RpcError::new(code, error.to_string())
    }
}
