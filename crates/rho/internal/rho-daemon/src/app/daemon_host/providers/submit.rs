//! A submit stages configuration and discovery locally, then confirms the
//! original public form and selected credential under the config edit lock.
use super::super::DaemonHost;
use super::{
    auth::{self, off_workers, repository},
    draft::{conflict, failed, invalid, Draft},
};
use rho_protocol::{
    LoginStream, ProviderSetupParams as Params, ProviderSetupResponse as Response, RpcError,
    SetupConnected, SetupKind,
};
use rho_providers::{
    credentials::CredentialStoreBackend,
    model::{catalog, provider_models::PreparedModels, ModelError},
    provider::{self, scope_custom_openai_compatible_providers, ProviderModelSource},
};
use rho_sessions::{
    app::{
        credential_writes::{failed_check, redacted},
        session_options::model_choices,
    },
    config::unchosen_auth,
    credential_store::AppCredentialStore,
};
use std::sync::Arc;

pub(in crate::app::daemon_host) async fn setup(
    host: &DaemonHost,
    params: Params,
) -> Result<(Response, Option<LoginStream>), RpcError> {
    let daemon = host.store_environment;
    let (draft, params) = off_workers(move || {
        let draft = repository()
            .load()
            .map_err(failed)
            .and_then(|config| Draft::read(config, &params, daemon));
        (draft, params)
    })
    .await?;
    let draft = match draft {
        Ok(draft) => draft,
        Err(reason) => return Ok((reason, None)),
    };
    if draft.kind == SetupKind::Login {
        let (response, stream) = host
            .logins
            .start_setup(
                draft,
                params.flow.unwrap_or_default(),
                Arc::clone(&host.sessions),
            )
            .await?;
        return Ok((Response::login_started(response.login), Some(stream)));
    }
    let names = draft
        .config
        .providers
        .intern_names()
        .map_err(super::config_error)?;
    let outcome =
        scope_custom_openai_compatible_providers(names, submit(draft, params, daemon)).await?;
    if matches!(outcome, Response::Connected(_)) {
        auth::credentials_changed(&host.sessions).await;
    }
    Ok((outcome, None))
}

enum Discovery {
    /// The provider took the credential.
    Listed(PreparedModels),
    /// Nobody checked it, and the person needs no list to go on.
    Unasked,
    /// Nobody checked it, and the person has to name a model.
    Manual,
}

async fn discover(draft: &Draft, params: &Params) -> Result<Discovery, Response> {
    let descriptor = provider::provider_descriptor(&draft.provider).ok_or_else(conflict)?;
    let unchecked = if descriptor.serves_chat()
        && descriptor.model_source == ProviderModelSource::CachedProviderModels
    {
        Discovery::Manual
    } else {
        Discovery::Unasked
    };
    if !descriptor.serves_chat() || !descriptor.supports_model_refresh() {
        return Ok(unchecked);
    }
    let base = draft.config.resolved_provider_endpoint(&draft.provider);
    let endpoint = draft
        .config
        .provider_model_endpoint(&draft.provider, base.as_ref());
    let candidate = draft
        .new_key
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty());
    match PreparedModels::fetch(
        &draft.provider,
        &draft.auth,
        draft.credentials.as_ref(),
        endpoint,
        candidate,
    )
    .await
    {
        Ok(models) => Ok(Discovery::Listed(models)),
        Err(ModelError::CredentialCommand(_)) => Err(invalid(
            "auth",
            "Sign-in command failed. Check your setup and try again.",
        )),
        Err(error) => {
            let status = match &error {
                ModelError::HttpStatus { status, .. } => Some(*status),
                ModelError::Request(error) => error.status(),
                _ => None,
            };
            failed_check(&error, descriptor.display_name, candidate).map_err(|_| {
                invalid(
                    "key",
                    "Key was rejected or lacks access. Check your key and try again.",
                )
            })?;
            // Only a person who typed the address can have it wrong.
            if params.values.contains_key("address") {
                if status.is_none() {
                    return Err(invalid(
                        "address",
                        "Couldn't reach that address. Check it and try again.",
                    ));
                }
                if status.is_some_and(|status| status.is_redirection()) {
                    return Err(invalid(
                        "address",
                        "That address redirected. Enter the final address directly.",
                    ));
                }
            }
            tracing::info!(
                provider = descriptor.name,
                ?status,
                "could not check a sign-in"
            );
            Ok(unchecked)
        }
    }
}

async fn submit(
    draft: Draft,
    params: Params,
    daemon: Option<CredentialStoreBackend>,
) -> Result<Response, RpcError> {
    let discovery = match discover(&draft, &params).await {
        Ok(result) => result,
        Err(failure) => return Ok(failure),
    };
    let names = draft
        .config
        .providers
        .intern_names()
        .map_err(super::config_error)?;
    let result = off_workers(move || {
        let _scope = provider::CustomProviderThreadScope::enter(names);
        let model = if matches!(discovery, Discovery::Manual) {
            let Some(model) = params.model.as_deref() else {
                return Ok(Response::manual(
                    "Rho couldn't load a model list, so it can't check this name.",
                ));
            };
            if model.is_empty()
                || model.starts_with('@')
                || model
                    .chars()
                    .any(|ch| ch.is_control() || ch.is_whitespace())
                || unchosen_auth(
                    &draft.provider,
                    model,
                    /*ran_on*/ None,
                    std::slice::from_ref(&draft.auth),
                ) != Some(draft.auth.as_str())
            {
                return Err(invalid("model", "Enter a model name with no spaces."));
            }
            Some(model.to_owned())
        } else {
            None
        };
        commit(&draft, &params, daemon)?;
        let checked = match discovery {
            Discovery::Listed(prepared) => {
                // It is saved, so a list that isn't is no reason to say otherwise.
                if let Err(error) = prepared.publish() {
                    tracing::warn!(provider = draft.provider, %error, "could not save a model list");
                }
                true
            }
            Discovery::Unasked | Discovery::Manual => false,
        };
        let available = catalog::available_models_for_auths(std::slice::from_ref(&draft.auth))
            .into_iter()
            .filter(|entry| entry.provider == draft.provider)
            .collect();
        let models = model_choices(&draft.config.favorite_models, available);
        let mut connected = SetupConnected::new(draft.provider, draft.auth, models, checked);
        connected.model = model;
        Ok(Response::Connected(connected))
    })
    .await?;
    Ok(result.unwrap_or_else(|failure| failure))
}

fn commit(
    draft: &Draft,
    params: &Params,
    daemon: Option<CredentialStoreBackend>,
) -> Result<(), Response> {
    let mut changed = None;
    let result = repository().update(|current| {
        if current.providers != draft.original {
            return Err(conflict());
        }
        let check = Draft::read(current.clone(), params, daemon)?;
        if check.selection != draft.selection
            || check.previous_key != draft.previous_key
            || check.new_key != draft.new_key
            || check.auth != draft.auth
            || check.account != draft.account
        {
            return Err(conflict());
        }
        if let Some(account) = draft.account {
            let key = draft.new_key.as_deref().ok_or_else(conflict)?.trim();
            write_key(draft, account, Some(key))?;
            changed = Some(account);
        }
        current.providers = draft.config.providers.clone();
        Ok(())
    });
    match result {
        Ok(outcome) => outcome?,
        Err(error) => {
            if let Some(account) = changed {
                write_key(draft, account, draft.previous_key.as_deref())?;
            }
            return Err(failed(error));
        }
    }
    if draft.config.providers != draft.original {
        // Saved already: the next read of the config publishes it.
        if let Err(error) = draft.config.providers.activate() {
            tracing::warn!("could not publish the saved providers: {error:#}");
        }
        AppCredentialStore::note_changed();
    }
    Ok(())
}

fn write_key(draft: &Draft, account: &str, key: Option<&str>) -> Result<(), Response> {
    let store = &draft.credentials;
    match key.filter(|key| !key.is_empty()) {
        Some(key) => store
            .set_secret(account, key)
            .map_err(|error| failed(redacted(error.to_string(), key))),
        None => store.delete_secret(account).map(drop).map_err(failed),
    }
}
