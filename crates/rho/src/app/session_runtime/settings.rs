//! A session's reasoning level and fast mode: per-session choices a host
//! applies between prompts, which later turns use. Also the one error every
//! setting change returns, these and the permission mode and model switches.

use rho_providers::{
    model::{
        models_dev::cached_reasoning_capabilities, ReasoningRequestSource, ReasoningResolution,
    },
    providers::fast_mode::{supports_fast_mode, GROK_4_7},
};
use rho_sdk::{model::ServiceTier, ReasoningLevel};

use super::{model_scoped_config, CurrentModel, SessionRuntime};
use crate::{app::runtime_builder::refresh_session_compaction, config::Config};

/// Why a setting change (permission mode, model, reasoning level, or fast
/// mode) did not apply. The session keeps its old setting either way.
#[derive(Debug, thiserror::Error)]
pub(crate) enum SettingChangeError {
    /// The session's config or model cannot take the setting, such as auto
    /// mode without a classifier model, or a reasoning level the model
    /// lacks. The requester can fix it.
    #[error("{0}")]
    Unsupported(String),
    /// The SDK refused the change as `SessionBusy`: a run holds the session.
    /// Defensive: the setters take `&mut self`, which a host holds only
    /// between prompts, so no run is normally in flight. The change can be
    /// sent again once the run ends.
    #[error("the session has a running turn")]
    Busy,
    /// Applying the setting failed: rebuilding the SDK runtime, building or
    /// installing a provider, or saving the change.
    #[error("{0}")]
    Apply(anyhow::Error),
}

impl From<rho_sdk::Error> for SettingChangeError {
    fn from(error: rho_sdk::Error) -> Self {
        match error {
            rho_sdk::Error::SessionBusy => Self::Busy,
            error => Self::Apply(error.into()),
        }
    }
}

impl SessionRuntime {
    pub(crate) fn reasoning_level(&self) -> ReasoningLevel {
        self.built.session.reasoning_level()
    }

    /// Whether later turns ask for the priority service tier.
    pub(crate) fn fast_mode(&self) -> bool {
        self.built.session.service_tier() == Some(ServiceTier::Priority)
    }

    /// Applies `wanted` at the nearest level the current model takes, and
    /// says whether it took one: a model whose reasoning is not
    /// configurable stays as it is. It reads the capabilities
    /// [`Self::set_reasoning_level`] checks against, so the level it picks
    /// is never refused.
    pub(crate) fn set_reasoning_level_nearest(
        &mut self,
        wanted: ReasoningLevel,
        process_config: &Config,
    ) -> Result<bool, SettingChangeError> {
        let CurrentModel {
            provider, model, ..
        } = self.current_model();
        let resolved = cached_reasoning_capabilities(&provider, &model)
            .resolve(wanted, ReasoningRequestSource::PersistedOrDefault)
            .effective();
        match resolved {
            Some(level) => self
                .set_reasoning_level(level, process_config)
                .map(|()| true),
            None => Ok(false),
        }
    }

    /// Applies `requested` to later turns when the current model supports
    /// it, never normalizing it to another level, and rebuilds the
    /// compactor to match.
    pub(crate) fn set_reasoning_level(
        &mut self,
        requested: ReasoningLevel,
        process_config: &Config,
    ) -> Result<(), SettingChangeError> {
        let current = self.built.session.reasoning_level();
        if requested == current {
            return Ok(());
        }
        let model = self.current_model();
        let config = model_scoped_config(&model, process_config);
        let level = supported_level(&model, requested)?;
        let session = &self.built.session;
        session.set_reasoning_level(level)?;
        let refreshed = refresh_session_compaction(session, self.compaction_setup(&config, level));
        if let Err(error) = refreshed {
            // Restore the previous level so a failed compaction rebuild does
            // not leave the session on a level its compactor does not match.
            // The session was idle to get here; ignore a restore error
            // rather than mask the compaction failure.
            let _ = session.set_reasoning_level(current);
            return Err(error.into());
        }
        self.build
            .host
            .cache_warming
            .reasoning_changed(&self.built.provider.identity());
        self.publish_running_on();
        Ok(())
    }

    /// Turns fast mode on or off for later turns. Turning it on for a model
    /// without fast mode is refused, even when a tier kept across a model
    /// switch already matches, as the TUI's `/fast on` does; turning it off
    /// always succeeds.
    pub(crate) fn set_fast_mode(&mut self, enabled: bool) -> Result<(), SettingChangeError> {
        let current = self.current_model();
        if enabled && !supports_fast_mode(&current.provider, &current.model, &current.auth) {
            let message = if current.provider == "xai" && current.model == GROK_4_7 {
                "fast mode for xai/grok-4.7 requires SpaceXSI OAuth".to_string()
            } else {
                format!(
                    "fast mode is not available for {}/{}",
                    current.provider, current.model
                )
            };
            return Err(SettingChangeError::Unsupported(message));
        }
        if enabled == self.fast_mode() {
            return Ok(());
        }
        self.built
            .session
            .set_service_tier(enabled.then_some(ServiceTier::Priority))?;
        Ok(())
    }
}

/// `requested` if `model` supports it as an explicit choice.
fn supported_level(
    model: &CurrentModel,
    requested: ReasoningLevel,
) -> Result<ReasoningLevel, SettingChangeError> {
    let CurrentModel {
        provider, model, ..
    } = model;
    let capabilities = cached_reasoning_capabilities(provider, model);
    match capabilities.resolve(requested, ReasoningRequestSource::Explicit) {
        ReasoningResolution::Exact(level) | ReasoningResolution::Unknown(level) => Ok(level),
        ReasoningResolution::NotConfigurable => Err(SettingChangeError::Unsupported(format!(
            "provider '{provider}' model '{model}' does not expose configurable reasoning"
        ))),
        ReasoningResolution::UnsupportedExplicit(requested) => {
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
            Err(SettingChangeError::Unsupported(format!(
                "provider '{provider}' model '{model}' does not support reasoning level '{requested}'; supported levels: {supported}"
            )))
        }
        ReasoningResolution::Normalized { .. } => Err(SettingChangeError::Apply(anyhow::anyhow!(
            "an explicit reasoning level must not be normalized"
        ))),
    }
}

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;
