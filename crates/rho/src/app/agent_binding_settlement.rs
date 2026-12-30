//! Settle a bound agent's model for the account that will run it.

use std::sync::Arc;

use rho_providers::{
    credentials::CredentialStore,
    model::{
        models_dev::{cached_reasoning_capabilities, current_reasoning_capabilities},
        provider_models::{
            provider_model_capabilities_need_refresh, refresh_provider_models_with_store,
        },
    },
};

use super::{AgentRole, BoundAgent};
use crate::{
    config::{provider_auths_with_credentials, Config, ConversationModel},
    diagnostics::RuntimeDiagnostics,
};

pub(in crate::app) enum ProviderRefreshStatus {
    NotAttempted,
    Attempted { provider: String },
}

impl ProviderRefreshStatus {
    fn was_attempted_for(&self, provider: &str) -> bool {
        matches!(self, Self::Attempted { provider: attempted } if attempted == provider)
    }
}

/// Settles `config`'s reasoning level on a level its model offers;
/// whether it moved. With no model set up there are no levels to check:
/// the session that binds on it fails with `ModelRequired`, and an agent's
/// own model is settled once bound.
pub(in crate::app) fn normalize_reasoning(
    config: &mut Config,
    source: rho_providers::model::ReasoningRequestSource,
) -> anyhow::Result<bool> {
    let Some(chosen) = &config.conversation_model else {
        return Ok(false);
    };
    let (provider, model) = (&chosen.provider, &chosen.model);
    let capabilities = if source == rho_providers::model::ReasoningRequestSource::Explicit {
        current_reasoning_capabilities(provider, model)
    } else {
        cached_reasoning_capabilities(provider, model)
    };
    let resolution = capabilities.resolve(config.reasoning, source);
    if let rho_providers::model::ReasoningResolution::UnsupportedExplicit(requested) = resolution {
        let supported = capabilities
            .levels()
            .map(|levels| {
                levels
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_else(|| "none".to_string());
        anyhow::bail!(
            "provider '{provider}' model '{model}' does not support reasoning level '{requested}'; supported levels: {supported}"
        );
    }
    if source == rho_providers::model::ReasoningRequestSource::Explicit
        && resolution == rho_providers::model::ReasoningResolution::NotConfigurable
    {
        anyhow::bail!(
            "provider '{provider}' model '{model}' does not expose configurable reasoning"
        );
    }
    Ok(apply_reasoning_resolution(config, resolution))
}

pub(in crate::app) async fn prepare_model_metadata(
    config: &Config,
    store: Arc<dyn CredentialStore>,
    provider_refresh: &ProviderRefreshStatus,
) {
    let Some(chosen) = &config.conversation_model else {
        return;
    };
    if needs_startup_capability_refresh(config, chosen, provider_refresh) {
        let config = config.clone();
        let provider = chosen.provider.clone();
        let auth = chosen.auth.clone();
        let runtime = tokio::runtime::Handle::current();
        // Native discovery reads the credential store as it authenticates.
        let result = tokio::task::spawn_blocking(move || {
            let endpoint = config.resolved_provider_endpoint(&provider);
            runtime.block_on(refresh_provider_models_with_store(
                &provider,
                &auth,
                store.as_ref(),
                config.provider_model_endpoint(&provider, endpoint.as_ref()),
            ))
        })
        .await;
        if let Err(error) = result {
            tracing::warn!(target: "rho_coding_agent::app::cli_config", %error, "model metadata refresh worker did not finish");
        }
    }
    // models.dev metadata is optional and fetched asynchronously by the TUI.
    // Blocking automation and background-agent startup on the full catalog makes
    // cold or offline launches depend on an unrelated network request. Provider-
    // native discovery remains synchronous above because Kimi and Anthropic use
    // it as the authoritative capability source.
}

/// A bound agent's config, settled for its session, and the diagnostics a
/// session on it reports.
pub(in crate::app) struct SettledConfig {
    pub(in crate::app) config: Config,
    pub(in crate::app) diagnostics: RuntimeDiagnostics,
}

/// Settles `config`, the config a session of `agent` runs with. Every Rho
/// launch settles its bound agent here: the CLI, ACP, subagents, and daemon
/// sessions.
///
/// An auth nothing chose is first settled on the provider's auth that
/// `credentials` can use ([`ConversationModel::settle_inferred_auth`]); a
/// child's stays on the one it was bound on while that has credentials.
///
/// The model's capabilities are fetched when the cache lacks them and
/// `provider_refresh` did not just fetch them, and the reasoning is
/// normalized to what the model supports, or refused when an `Explicit`
/// request does not fit. Custom providers must be active already. The fetch
/// signs in with `credentials`, those of whoever the session runs for.
pub(in crate::app) async fn settle_bound_config(
    mut config: Config,
    agent: &BoundAgent,
    credentials: Arc<dyn CredentialStore>,
    provider_refresh: &ProviderRefreshStatus,
    reasoning: rho_providers::model::ReasoningRequestSource,
) -> anyhow::Result<SettledConfig> {
    if let Some(chosen) = &mut config.conversation_model {
        if chosen.auth_origin == crate::config::AuthOrigin::Inferred {
            let provider = chosen.provider.clone();
            let store = Arc::clone(&credentials);
            let auths = rho_other_agents::read_worker::read_off_workers(move || {
                provider_auths_with_credentials(&provider, store.as_ref())
            })
            .await?;
            match agent.role() {
                AgentRole::InteractiveRoot | AgentRole::DaemonRoot | AgentRole::AutomationRoot => {
                    chosen.settle_inferred_auth(&auths);
                }
                // Bound on its parent's account, or the one its plan froze.
                AgentRole::Delegated | AgentRole::Workflow => {
                    let bound_on = chosen.auth.clone();
                    chosen.keep_inferred_auth(&bound_on, &auths);
                }
            }
        }
    }
    prepare_model_metadata(&config, credentials, provider_refresh).await;
    normalize_reasoning(&mut config, reasoning)?;
    let diagnostics = RuntimeDiagnostics::new(&config);
    diagnostics.update_agent(agent.id().as_str(), &agent.fingerprint().to_string());
    Ok(SettledConfig {
        config,
        diagnostics,
    })
}

fn needs_startup_capability_refresh(
    config: &Config,
    chosen: &ConversationModel,
    provider_refresh: &ProviderRefreshStatus,
) -> bool {
    !provider_refresh.was_attempted_for(&chosen.provider)
        && config
            .providers
            .require_endpoint_login(&chosen.provider)
            .is_ok()
        && provider_model_capabilities_need_refresh(&chosen.provider, &chosen.model)
}

fn apply_reasoning_resolution(
    config: &mut Config,
    resolution: rho_providers::model::ReasoningResolution,
) -> bool {
    let Some(reasoning) = resolution.effective() else {
        return false;
    };
    if reasoning == config.reasoning {
        return false;
    }
    config.reasoning = reasoning;
    true
}

#[cfg(test)]
#[path = "agent_binding_settlement_tests.rs"]
mod tests;
