//! The only client input to a quota collector is the same credential view
//! the model picker uses. A CLI always runs in the machine profile or not at all.

use std::sync::Arc;

use rho_protocol::{
    ClientEnvironment, ErrorCode, LimitsReadParams, LimitsReadResponse, LimitsScope, RpcError,
};
use rho_providers::{
    credentials::{CredentialStore, CredentialStoreBackend},
    provider_limits::ProviderLimits,
};

use super::auth::client_credentials;
pub(super) use crate::usage_limits::cliproxyapi::Audience;
use crate::usage_limits::Limits;
use rho_other_agents::client_variables::find;
use rho_sessions::credential_store::{self, ENV_BACKEND};

// Private projection markers, not client environment names or values.
const NO_CLAUDE: &str = "rho.limits.no-claude";
const NO_AGY: &str = "rho.limits.no-agy";
const HTTP_INPUTS: &[&str] = &[
    ENV_BACKEND,
    "CODEX_ACCESS_TOKEN",
    "CODEX_ACCOUNT_ID",
    "OPENCODE_API_KEY",
    "XAI_ACCESS_TOKEN",
];

/// Keep no client paths, CLI secrets or project settings. A nondefault
/// profile prevents a probe; it never tells the daemon how to launch one.
pub(super) fn project(models: &ClientEnvironment) -> Option<ClientEnvironment> {
    super::sessions::session_environment(models).ok()?;
    let value = |key: &str| find(models.iter(), key);
    let files = ProviderLimits::all()
        .iter()
        .flat_map(|limits| limits.provider.auth_modes())
        .filter_map(|mode| mode.auth_kind.env_var());
    let credentials = HTTP_INPUTS
        .iter()
        .copied()
        .chain(files)
        .filter_map(|key| value(key).map(|v| (key.to_owned(), v.to_owned())));
    let different_home = ["HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA"]
        .iter()
        .any(|key| {
            value(key).is_some_and(|v| std::env::var_os(key).as_deref() != Some(v.as_ref()))
        });
    let overridden = |keys: &[&str]| {
        different_home
            || keys
                .iter()
                .any(|key| value(key).is_some_and(|v| !v.is_empty()))
    };
    let blocked = [
        (
            NO_CLAUDE,
            overridden(&[
                "CLAUDE_CONFIG_DIR",
                "CLAUDE_CODE_OAUTH_TOKEN",
                "ANTHROPIC_AUTH_TOKEN",
                "ANTHROPIC_API_KEY",
            ]),
        ),
        (
            NO_AGY,
            overridden(&["AGY_CLI_DIR", "GOOGLE_APPLICATION_CREDENTIALS"]),
        ),
    ];
    Some(
        credentials
            .chain(
                blocked
                    .into_iter()
                    .filter(|(_, blocked)| *blocked)
                    .map(|(key, _)| (key.to_owned(), String::new())),
            )
            .collect(),
    )
}

fn credentials(environment: ClientEnvironment) -> Option<Arc<dyn CredentialStore>> {
    // Pin the backend across a possibly slow request and its OAuth write-back.
    let backend = match find(environment.iter(), ENV_BACKEND)
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        Some(value) => CredentialStoreBackend::parse(value).ok()?,
        None => match credential_store::environment_backend().ok()? {
            Some(backend) => backend,
            None => credential_store::saved_policy_backend(None)
                .ok()?
                .unwrap_or_default(),
        },
    };
    let pinned = environment
        .into_iter()
        .chain([(ENV_BACKEND.to_owned(), backend.as_str().to_owned())])
        .collect();
    client_credentials(&pinned).ok()
}

pub(super) async fn read(
    limits: &Limits,
    params: LimitsReadParams,
    models: Option<ClientEnvironment>,
    audience: Audience,
) -> Result<LimitsReadResponse, RpcError> {
    let environment = match params.scope {
        LimitsScope::Stored => ClientEnvironment::default(),
        LimitsScope::Models => models.ok_or_else(|| {
            RpcError::new(
                ErrorCode::InvalidParams,
                "list models first on this connection",
            )
        })?,
        _ => {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "unknown limits scope",
            ))
        }
    };
    let allowed = |profile| find(environment.iter(), profile).is_none();
    let profiles = crate::usage_limits::Profiles {
        audience,
        claude: allowed(NO_CLAUDE),
        agy: allowed(NO_AGY),
    };
    let credentials = crate::usage_limits::Credentials {
        pinned: find(environment.iter(), ENV_BACKEND).is_some_and(|value| !value.trim().is_empty()),
        resolve: Arc::new(move || credentials(environment.clone())),
    };
    limits.read(params.refresh, credentials, profiles).await
}
