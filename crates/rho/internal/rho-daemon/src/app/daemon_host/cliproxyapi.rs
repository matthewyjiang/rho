//! Inference setup. A proposed host stays private until the user confirms
//! it and any replacement key passes the same check as `rho/auth/key`.

use std::sync::Arc;

use rho_protocol::{
    CliProxyApiEndpoint, CliProxyApiGetParams, CliProxyApiGetResponse, CliProxyApiKeyState,
    CliProxyApiPreview, CliProxyApiSetParams, CliProxyApiSetResponse, CliProxyApiWire,
    ClientEnvironment, ErrorCode, RpcError, StoreSelectedBy,
};
use rho_providers::{
    credentials::{CredentialStore, CredentialStoreBackend},
    model::catalog,
    provider::{
        scope_custom_openai_compatible_providers, CliProxyApi, CliProxyApiKey, OpenAiCompatibleApi,
        KEYLESS_AUTH,
    },
};

use super::{
    auth::{self, off_workers, repository},
    sessions::Sessions,
};
use rho_sessions::{
    app::{credential_writes::ApiKeyAuth, endpoint_login::ProxyLogin, model_refresh},
    config::{Config, ProxySetup},
    credential_store::{self, AppCredentialStore, StoreSelection, ENV_BACKEND},
};

pub(super) async fn get(
    params: CliProxyApiGetParams,
    daemon: Option<CredentialStoreBackend>,
) -> Result<CliProxyApiGetResponse, RpcError> {
    off_workers(move || {
        let config = repository().load().map_err(config_error)?;
        let preview = Draft::read(
            &config,
            &params.environment,
            daemon,
            params.candidate.as_ref(),
        )?
        .map(|draft| draft.preview);
        Ok(CliProxyApiGetResponse::new(preview))
    })
    .await?
}

struct Draft {
    setup: ProxySetup,
    preview: CliProxyApiPreview,
    credentials: Arc<dyn CredentialStore>,
}

impl Draft {
    fn read(
        config: &Config,
        environment: &ClientEnvironment,
        daemon: Option<CredentialStoreBackend>,
        candidate: Option<&CliProxyApiEndpoint>,
    ) -> Result<Option<Self>, RpcError> {
        let Some(mut setup) = ProxySetup::start(&config.providers).map_err(config_error)? else {
            return Ok(None);
        };
        let current = config.providers.proxy().map(endpoint).transpose()?;
        if let Some(candidate) = candidate {
            setup
                .set_base(&candidate.base_url)
                .map_err(|e| RpcError::new(ErrorCode::InvalidParams, e.to_string()))?;
            setup
                .set_api(match candidate.api {
                    CliProxyApiWire::Responses => "responses",
                    CliProxyApiWire::ChatCompletions => "chat-completions",
                    _ => {
                        return Err(RpcError::new(
                            ErrorCode::InvalidParams,
                            "unknown CLIProxyAPI API",
                        ))
                    }
                })
                .map_err(config_error)?;
        }
        let proxy = setup.destination();
        let client = auth::client_credentials(environment)?.environment_variable(ENV_BACKEND);
        let backend = credential_store::parse_environment(client.as_deref())
            .map_err(|_| RpcError::new(ErrorCode::InvalidParams, "invalid RHO_CREDENTIAL_STORE"))?;
        let chosen = credential_store::chosen_backend(config.credential_store)
            .map_err(|e| config_error(e.into()))?;
        let selection = StoreSelection::resolve(backend.or(daemon), chosen);
        // Pin the selected store across the async key check and discovery,
        // even if another client changes the process default meanwhile.
        let pinned = environment
            .clone()
            .into_iter()
            .chain([(ENV_BACKEND.into(), selection.backend.as_str().into())])
            .collect();
        let credentials = auth::client_credentials(&pinned)?;
        let key_state = match proxy.key_source(credentials.as_ref()) {
            Ok(CliProxyApiKey::Keyless) => CliProxyApiKeyState::Keyless,
            Ok(CliProxyApiKey::Stored) => CliProxyApiKeyState::Stored,
            Ok(CliProxyApiKey::Environment) => CliProxyApiKeyState::Environment,
            Err(_) => CliProxyApiKeyState::StoreUnavailable,
        };
        let unavailable = (key_state == CliProxyApiKeyState::StoreUnavailable)
            .then(|| "could not read the CLIProxyAPI key".into());
        let store = credential_store::wire::status(selection, unavailable);
        let preview = CliProxyApiPreview::new(current, endpoint(proxy)?, key_state, store);
        Ok(Some(Self {
            setup,
            preview,
            credentials,
        }))
    }

    fn confirmed(
        config: &Config,
        params: &CliProxyApiSetParams,
        daemon: Option<CredentialStoreBackend>,
    ) -> Result<Self, RpcError> {
        let draft = Self::read(
            config,
            &params.environment,
            daemon,
            Some(&params.preview.destination),
        )?
        .filter(|draft| draft.preview == params.preview)
        .ok_or_else(conflict)?;
        let key = params.key.as_deref();
        if key.is_some_and(|value| value.trim().is_empty()) {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "omit the key to keep the current sign-in",
            ));
        }
        // ApiKeyAuth::resolve reports the overriding variable, even if no
        // store has been chosen yet.
        if draft.preview.key_state == CliProxyApiKeyState::StoreUnavailable
            || (key.is_some()
                && draft.preview.key_state != CliProxyApiKeyState::Environment
                && draft.preview.store.selected_by == StoreSelectedBy::Default)
        {
            return Err(RpcError::new(
                ErrorCode::CredentialStoreUnavailable,
                "choose an available credential store before saving",
            ));
        }
        Ok(draft)
    }
}

pub(super) async fn set(
    params: CliProxyApiSetParams,
    daemon: Option<CredentialStoreBackend>,
    sessions: &Sessions,
) -> Result<CliProxyApiSetResponse, RpcError> {
    let (lock, config, draft, params) = off_workers(move || {
        let repository = repository();
        let lock = ProxyLogin::lock(&repository).map_err(config_error)?;
        let mut config = repository.load().map_err(config_error)?;
        let draft = Draft::confirmed(&config, &params, daemon)?;
        draft
            .setup
            .apply(&mut config.providers)
            .map_err(|_| conflict())?;
        Ok::<_, RpcError>((lock, config, draft, params))
    })
    .await??;
    let names = config.providers.intern_names().map_err(config_error)?;
    scope_custom_openai_compatible_providers(names, async move {
        let target = catalog::login_target_for_provider(CliProxyApi::NAME).ok_or_else(conflict)?;
        let credentials = draft.credentials;
        let replacement = if let Some(key) = &params.key {
            let login = ApiKeyAuth::resolve(&target.auth, credentials.as_ref())?;
            let check = login.check(key.trim(), &config).await?;
            Some((login, check))
        } else {
            None
        };
        let keyless =
            replacement.is_none() && draft.preview.key_state == CliProxyApiKeyState::Keyless;
        let (unchecked, _lock) = off_workers(move || {
            let unchecked = commit(params, daemon, replacement)?;
            Ok::<_, RpcError>((unchecked, lock))
        })
        .await??;
        AppCredentialStore::reread_external_logins();
        let auth = if keyless { KEYLESS_AUTH } else { &target.auth };
        let refreshed =
            model_refresh::refresh_provider(CliProxyApi::NAME, auth, credentials.as_ref(), &config)
                .await;
        sessions.models_changed().await;
        Ok(CliProxyApiSetResponse::new(unchecked, refreshed))
    })
    .await
}

/// Recheck after HTTP under the shared config edit lock. An uncertain store
/// write is not a refusal and cannot safely be rolled back.
fn commit(
    params: CliProxyApiSetParams,
    daemon: Option<CredentialStoreBackend>,
    replacement: Option<(ApiKeyAuth, rho_sessions::app::credential_writes::KeyCheck)>,
) -> Result<Option<rho_protocol::UncheckedKey>, RpcError> {
    let (providers, store) = repository()
        .update(|config| {
            let draft = Draft::confirmed(config, &params, daemon)?;
            draft
                .setup
                .apply(&mut config.providers)
                .map_err(|_| conflict())?;
            Ok::<_, RpcError>((config.providers.clone(), draft.credentials))
        })
        .map_err(config_error)??;
    providers.activate().map_err(config_error)?;
    let Some((login, check)) = replacement else {
        return Ok(None);
    };
    let _scope = providers.thread_scope().map_err(config_error)?;
    let key = params.key.as_deref().expect("checked replacement key");
    login.save(key.trim(), store.as_ref()).map_err(|_| RpcError::new(
        ErrorCode::InternalError,
        "CLIProxyAPI profile saved; could not confirm the key write, check the store before retrying",
    ))?;
    Ok(auth::unchecked(check))
}

fn endpoint(proxy: CliProxyApi<'_>) -> Result<CliProxyApiEndpoint, RpcError> {
    let api = match proxy.api {
        OpenAiCompatibleApi::Responses => CliProxyApiWire::Responses,
        OpenAiCompatibleApi::ChatCompletions => CliProxyApiWire::ChatCompletions,
        OpenAiCompatibleApi::AnthropicMessages => {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "unsupported CLIProxyAPI API",
            ))
        }
    };
    Ok(CliProxyApiEndpoint::new(proxy.base_url.as_str(), api))
}

fn config_error(error: anyhow::Error) -> RpcError {
    if error
        .downcast_ref::<std::io::Error>()
        .is_some_and(|source| source.kind() == std::io::ErrorKind::WouldBlock)
    {
        return conflict();
    }
    if let Some(save) = error.downcast_ref() {
        return RpcError::new(super::settings::save_error_code(save), format!("{error:#}"));
    }
    if rho_sessions::settled_file::is_still_saving(&error) {
        return RpcError::new(ErrorCode::ConfigConflict, format!("{error:#}"));
    }
    RpcError::new(
        ErrorCode::InternalError,
        "could not load or edit CLIProxyAPI configuration",
    )
}

fn conflict() -> RpcError {
    RpcError::new(
        ErrorCode::ConfigConflict,
        "CLIProxyAPI changed or a login is in progress; read setup again",
    )
}
