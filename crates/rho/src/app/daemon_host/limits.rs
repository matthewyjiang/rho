//! The only client input to a quota collector is the same credential view
//! the model picker uses. A CLI always runs in the machine profile or not at all.

use std::sync::Arc;

use rho_protocol::{
    ClientEnvironment, ErrorCode, LimitsReadParams, LimitsReadResponse, LimitsScope, RpcError,
};
use rho_providers::credentials::{CredentialStore, CredentialStoreBackend};

use super::auth::client_credentials;
use crate::{
    client_variables::find,
    credential_store::{self, AppCredentialStore, ENV_BACKEND},
    usage_limits::Limits,
};

const HTTP_INPUTS: &[&str] = &[
    ENV_BACKEND,
    "CODEX_ACCESS_TOKEN",
    "CODEX_ACCOUNT_ID",
    "KIMI_ACCESS_TOKEN",
    "OPENCODE_API_KEY",
    "XAI_ACCESS_TOKEN",
];

/// Keep no client paths, CLI secrets or project settings. A nondefault
/// profile prevents a probe; it never tells the daemon how to launch one.
pub(super) fn project(models: &ClientEnvironment) -> ClientEnvironment {
    let value = |key: &str| find(models.iter(), key);
    let credentials = HTTP_INPUTS
        .iter()
        .filter_map(|key| value(key).map(|v| ((*key).to_owned(), v.to_owned())));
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
            "claude",
            overridden(&[
                "CLAUDE_CONFIG_DIR",
                "CLAUDE_CODE_OAUTH_TOKEN",
                "ANTHROPIC_AUTH_TOKEN",
                "ANTHROPIC_API_KEY",
            ]),
        ),
        (
            "agy",
            overridden(&["AGY_CLI_DIR", "GOOGLE_APPLICATION_CREDENTIALS"]),
        ),
    ];
    credentials
        .chain(
            blocked
                .into_iter()
                .filter(|(_, blocked)| *blocked)
                .map(|(key, _)| (key.to_owned(), String::new())),
        )
        .collect()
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
    AppCredentialStore::reread_external_logins();
    client_credentials(&pinned).ok()
}

pub(super) async fn read(
    limits: &Limits,
    params: LimitsReadParams,
    models: Option<ClientEnvironment>,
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
        claude: allowed("claude"),
        agy: allowed("agy"),
    };
    let store = tokio::task::spawn_blocking(move || credentials(environment))
        .await
        .ok()
        .flatten();
    limits.read(params.refresh, store, profiles).await
}
