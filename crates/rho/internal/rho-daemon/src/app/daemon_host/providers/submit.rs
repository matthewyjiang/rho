//! A submit stages configuration and discovery locally, then confirms the
//! original public form and selected credential under the config edit lock.
use super::super::DaemonHost;
use super::{
    auth::{self, off_workers, repository},
    draft::{conflict, failed, invalid, Draft},
};
use rho_protocol::{
    LoginStream, ModelRef, ProviderSetupParams as Params, ProviderSetupResponse as Response,
    RpcError, SetupKind,
};
use rho_providers::{
    credentials::CredentialStoreBackend,
    model::{
        catalog,
        provider_models::{cached_provider_models, provider_models_are_fresh, PreparedModels},
        ModelError,
    },
    provider::{self, scope_custom_openai_compatible_providers, ProviderModelSource},
};
use rho_sessions::{
    app::session_options::model_choices, config::unchosen_auth,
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
            .map_err(|_| failed())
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
        return Ok((
            Response::LoginStarted {
                login: response.login,
            },
            Some(stream),
        ));
    }
    let names = draft
        .config
        .providers
        .intern_names()
        .map_err(|_| super::config_error())?;
    let outcome =
        scope_custom_openai_compatible_providers(names, submit(draft, params, daemon)).await?;
    if matches!(
        outcome,
        Response::Connected { .. } | Response::Unchecked { .. }
    ) {
        auth::credentials_changed(&host.sessions).await;
    }
    Ok((outcome, None))
}

enum Discovery {
    Listed(PreparedModels),
    Static,
    Decision,
    Manual,
}

async fn discover(draft: &Draft, params: &Params) -> Result<Discovery, Response> {
    let descriptor = provider::provider_descriptor(&draft.provider).ok_or_else(conflict)?;
    if !descriptor.serves_chat() {
        return Ok(Discovery::Decision);
    }
    if !descriptor.supports_model_refresh() {
        return Ok(match descriptor.model_source {
            ProviderModelSource::StaticCatalog => Discovery::Static,
            ProviderModelSource::CachedProviderModels => Discovery::Manual,
        });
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
                ModelError::Request(e) => e.status(),
                _ => None,
            };
            match status.map(|s| s.as_u16()) {
                Some(400 | 401) => Err(invalid(
                    "key",
                    "Key was rejected or lacks access. Check your key and try again.",
                )),
                Some(403..=405) | None
                    if descriptor.model_source == ProviderModelSource::CachedProviderModels
                        && (status.is_some()
                            || (!params.values.contains_key("address")
                                && matches!(error, ModelError::Request(_)))) =>
                {
                    Ok(Discovery::Manual)
                }
                Some(300..=399) => Err(invalid(
                    "address",
                    "That address redirected. Enter the final address directly.",
                )),
                _ => Err(invalid(
                    "address",
                    "Couldn't reach that address. Check it and try again.",
                )),
            }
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
        .map_err(|_| super::config_error())?;
    let result = off_workers(move || {
        let _scope = provider::CustomProviderThreadScope::enter(names);
        let unchecked = if matches!(discovery, Discovery::Manual) {
            let Some(model) = params.model.as_deref() else {
                return Ok(Response::Manual {
                    reason: "Rho can't list models here or check whether this name is right."
                        .into(),
                });
            };
            if model.is_empty()
                || model.starts_with('@')
                || model
                    .chars()
                    .any(|ch| ch.is_control() || ch.is_whitespace())
                || (provider_models_are_fresh(&draft.provider)
                    && !cached_provider_models(&draft.provider).is_empty())
                || unchosen_auth(
                    &draft.provider,
                    model,
                    /*ran_on*/ None,
                    std::slice::from_ref(&draft.auth),
                ) != Some(draft.auth.as_str())
            {
                return Err(invalid("model", "Enter a model name with no spaces."));
            }
            Some(ModelRef {
                provider: draft.provider.clone(),
                model: model.into(),
            })
        } else {
            None
        };
        commit(&draft, &params, daemon)?;
        if let Some(model) = unchecked {
            return Ok(Response::Unchecked { model });
        }
        if let Discovery::Listed(prepared) = discovery {
            prepared.publish().map_err(|_| failed())?;
        }
        let available = catalog::available_models_for_auths(std::slice::from_ref(&draft.auth))
            .into_iter()
            .filter(|entry| entry.provider == draft.provider)
            .collect();
        Ok(Response::Connected {
            provider: draft.provider,
            models: model_choices(&draft.config.favorite_models, available),
        })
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
            if key.is_empty() {
                draft
                    .credentials
                    .delete_secret(account)
                    .map_err(|_| failed())?;
            } else {
                draft
                    .credentials
                    .set_secret(account, key)
                    .map_err(|_| failed())?;
            }
            changed = Some(account);
        }
        current.providers = draft.config.providers.clone();
        Ok(())
    });
    match result {
        Ok(outcome) => outcome?,
        Err(_) => {
            if let Some(account) = changed {
                match draft.previous_key.as_deref() {
                    Some(previous) => draft.credentials.set_secret(account, previous),
                    None => draft.credentials.delete_secret(account).map(|_| ()),
                }
                .map_err(|_| failed())?;
            }
            return Err(failed());
        }
    }
    if draft.config.providers != draft.original {
        draft.config.providers.activate().map_err(|_| failed())?;
        AppCredentialStore::note_changed();
    }
    Ok(())
}
