//! Explicit delegation selections use the same catalog and alias vocabulary as
//! `/model`, without modifying the agent definition or inheriting its auth pin.

use rho_providers::{
    credentials::{self, CredentialStore},
    model::catalog,
};

use crate::config::{AuthOrigin, Config, ConversationModel};

/// New references choose an available auth profile; resumed selections must
/// validate and keep the exact profile that the child already used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ModelOverride<'a> {
    Reference(&'a str),
    Saved {
        provider: &'a str,
        model: &'a str,
        auth: &'a str,
    },
}

pub(super) fn bind_config(
    agent_id: &str,
    model_override: ModelOverride<'_>,
    host: &Config,
    store: &dyn CredentialStore,
) -> anyhow::Result<Config> {
    let reference = match model_override {
        ModelOverride::Reference(reference) => reference,
        ModelOverride::Saved {
            provider,
            model,
            auth,
        } => {
            return restore_config(agent_id, provider, model, auth, host, store);
        }
    };
    let resolve = || -> anyhow::Result<Config> {
        let resolved = host.model_aliases.resolve(reference)?;
        let available = credentials::available_auth_modes(store);
        // The catalog takes an empty host provider and auth for none.
        let (host_provider, host_auth) = host
            .conversation_model
            .as_ref()
            .map_or(("", ""), |chosen| (&*chosen.provider, &*chosen.auth));
        let auth_context = catalog::SelectionAuthContext {
            current: Some(host_auth),
            available: &available,
        };
        let mut selection = match resolved.provider.as_deref() {
            Some(provider) => catalog::resolve_model_selection_for_provider(
                provider,
                &resolved.model,
                auth_context,
            )?,
            None if resolved.alias.is_some() => catalog::resolve_model_selection_for_provider(
                host_provider,
                &resolved.model,
                auth_context,
            )?,
            None => catalog::resolve_model_selection_for_auths(
                &resolved.model,
                host_provider,
                host_auth,
                &available,
            )?,
        };
        // On another provider than the parent's, the auth the file names for it
        // wins, unless the reference is a retired name, which has its own.
        let named_provider = resolved
            .provider
            .as_deref()
            .or_else(|| Some(resolved.model.split_once('/')?.0.trim()));
        let names_auth = named_provider.is_some_and(|provider| {
            rho_providers::provider::legacy_provider_alias(provider).is_some()
        });
        if selection.provider != host_provider && !names_auth {
            if let Some(named) = host
                .named_auth(&selection.provider)
                .filter(|named| available.iter().any(|auth| auth == named))
            {
                selection.auth = named.to_owned();
            }
        }
        if !credentials::auth_has_credentials(store, &selection.auth)? {
            anyhow::bail!(
                "no credentials available for {}/{} with auth '{}'; log in to the selected provider",
                selection.provider, selection.model, selection.auth
            );
        }
        Ok(Config {
            conversation_model: Some(ConversationModel {
                provider: selection.provider,
                model: selection.model,
                auth: selection.auth,
                auth_origin: AuthOrigin::Configured,
                alias: resolved.alias,
            }),
            ..host.clone()
        })
    };
    resolve().map_err(|error| {
        anyhow::anyhow!("agent '{agent_id}' model override '{reference}': {error}")
    })
}

/// Constrain catalog validation to the saved auth, including keyless `none`.
/// An optional key appearing later must not make a valid session unloadable.
fn restore_config(
    agent_id: &str,
    provider: &str,
    model: &str,
    auth: &str,
    host: &Config,
    store: &dyn CredentialStore,
) -> anyhow::Result<Config> {
    rho_providers::provider::resolve_profile_exact(provider, auth)?;
    let available = [auth.to_owned()];
    let selection = catalog::resolve_model_selection_for_provider(
        provider,
        model,
        catalog::SelectionAuthContext {
            current: Some(auth),
            available: &available,
        },
    )?;
    anyhow::ensure!(
        (selection.provider.as_str(), selection.model.as_str(), selection.auth.as_str())
            == (provider, model, auth),
        "agent '{agent_id}': saved model selection {provider}/{model} with auth '{auth}' is no longer supported"
    );
    anyhow::ensure!(
        credentials::auth_has_credentials(store, auth)?,
        "agent '{agent_id}': no credentials available for saved {provider}/{model} with auth '{auth}'"
    );
    // Chosen when the override was first resolved, so it stays chosen.
    Ok(Config {
        conversation_model: Some(ConversationModel::new(
            selection.provider,
            selection.model,
            selection.auth,
            AuthOrigin::Configured,
        )),
        ..host.clone()
    })
}

#[cfg(test)]
#[path = "agent_binding_model_override_tests.rs"]
mod tests;
