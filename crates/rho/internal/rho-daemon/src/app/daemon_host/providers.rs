//! The daemon's side of `rho/provider/list`: the providers a setup screen
//! offers, as a person picks them, and how to sign in to each.
//!
//! Listing activates no provider and asks none.

use rho_protocol::ClientEnvironment;
use rho_providers::credentials::{CredentialStore, CredentialStoreBackend};
use rho_sessions::{
    config::Config,
    credential_store::{self, StoreSelection, ENV_BACKEND},
};
use std::sync::Arc;
pub(super) mod draft;
mod fields;
mod offers;
mod submit;
use rho_protocol::{ErrorCode, ProviderListParams, ProviderListResponse, RpcError};
use rho_providers::provider::ProviderAuthKind;
pub(super) use submit::setup;

use super::auth::{self, off_workers, repository};

/// Answers `rho/provider/list` from the built-in providers and those of the
/// daemon's config. Config blocks, so it runs off the async workers.
pub(super) async fn list(
    params: ProviderListParams,
    daemon: Option<CredentialStoreBackend>,
) -> Result<ProviderListResponse, RpcError> {
    off_workers(move || {
        let config = repository().load().map_err(config_error)?;
        let _scope = config.providers.thread_scope().map_err(config_error)?;
        let (selection, store) = pinned_store(&config, &params.environment, daemon)?;
        let catalog = offers::Catalog {
            config: &config,
            store: store.as_ref(),
            selection,
        };
        Ok(ProviderListResponse::new(catalog.entries()?))
    })
    .await?
}

/// How a setup screen presents an auth mode.
struct Offer {
    /// A short label read beside the entry's name.
    label: &'static str,
    /// Whether it comes before the entry's other methods.
    leads: bool,
}

/// The setup screen's policy for an auth mode of `auth_kind`. The long
/// labels of `rho/auth/list` serve screens that show a profile alone.
fn offer(auth_kind: ProviderAuthKind) -> Offer {
    let (label, leads) = match auth_kind {
        // Nothing to ask for, so a machine with only this finishes first.
        ProviderAuthKind::None => ("No sign-in", true),
        ProviderAuthKind::Command { .. } => ("Sign-in command", true),
        ProviderAuthKind::ApiKey { .. } => ("API key", false),
        // How most people pay for OpenAI, so it comes before the API key.
        ProviderAuthKind::CodexOAuth { .. } => ("ChatGPT account", true),
        ProviderAuthKind::GithubCopilotDevice { .. } | ProviderAuthKind::OllamaDeviceKey { .. } => {
            ("Device login", false)
        }
        ProviderAuthKind::MetaOAuth { .. } => ("Subscription", false),
        // Picks a profile of the AWS CLI, signing in to it when needed.
        ProviderAuthKind::AwsCli { .. } => ("AWS login", true),
        _ => ("Account", false),
    };
    Offer { label, leads }
}

/// `cause` goes to the log only: it may name what the config holds.
fn config_error(cause: impl std::fmt::Display) -> RpcError {
    tracing::warn!("could not load provider configuration: {cause:#}");
    RpcError::new(
        ErrorCode::InternalError,
        "could not load provider configuration",
    )
}

pub(super) fn pinned_store(
    config: &Config,
    environment: &ClientEnvironment,
    daemon: Option<CredentialStoreBackend>,
) -> Result<(StoreSelection, Arc<dyn CredentialStore>), RpcError> {
    let client = auth::client_credentials(environment)?.environment_variable(ENV_BACKEND);
    let backend = credential_store::parse_environment(client.as_deref())
        .map_err(|_| RpcError::new(ErrorCode::InvalidParams, "invalid RHO_CREDENTIAL_STORE"))?;
    let chosen = credential_store::chosen_backend(config.credential_store).map_err(config_error)?;
    let selection = StoreSelection::resolve(backend.or(daemon), chosen);
    // Pin the selected store across the async key check and discovery,
    // even if another client changes the process default meanwhile.
    let pinned = environment
        .clone()
        .into_iter()
        .chain([(ENV_BACKEND.into(), selection.backend.as_str().into())])
        .collect();
    let credentials = auth::client_credentials(&pinned)?;
    Ok((selection, credentials))
}

#[cfg(test)]
#[path = "providers_tests.rs"]
mod tests;
