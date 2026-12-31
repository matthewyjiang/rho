//! The settings a host chose for a session (model, reasoning level, fast
//! mode, permission mode), kept in its file so every host that reopens it
//! restores them: the daemon reopens a session it unloaded while idle, and
//! without them the session would fall back to the config's.
//!
//! Like a delegated agent's model override (`agent.rs`), the record rides
//! in snapshot metadata and every durable save rewrites it. It is a separate
//! key because the override also decides how a delegated child binds, which
//! a root's settings must not.
//!
//! A session keeps its settings once a host records them
//! ([`SessionRuntime::keep_settings`]), and from then on, in whichever host
//! opens it, every save records the settings as they are then, a plan
//! approval's mode switch included. A session no host recorded settings for
//! follows the config each time it opens.

use anyhow::Context;
use rho_providers::model::catalog::ModelSelection;
use rho_sdk::{model::ServiceTier, ReasoningLevel, SessionSnapshot};
use serde::{Deserialize, Serialize};

use super::{
    switch::NextProvider, CurrentModel, SessionRuntime, SettingChangeError, StartedSessions,
};
use crate::{
    config::{AuthOrigin, Config},
    prompt::model_prompts::ModelPromptProblem,
    session::Session as StoredSession,
};
use rho_other_agents::permission::PermissionMode;

/// The snapshot metadata key of a session's [`SavedSettings`].
const SETTINGS_METADATA: &str = StoredSession::SETTINGS_METADATA;

/// Whether a session's saves record its settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SettingsPolicy {
    /// Nothing recorded: the session takes the config's settings when it
    /// opens.
    FollowConfig,
    /// Every save records the settings as they are then.
    Keep,
}

impl SettingsPolicy {
    /// The policy of a session whose file is `stored`: kept when the file
    /// already records settings, so a host that did not record them still
    /// keeps the record current.
    pub(super) fn of(stored: Option<&StoredSession>) -> Self {
        match stored.map(|stored| stored.session_metadata(SETTINGS_METADATA)) {
            Some(Ok(Some(_))) => Self::Keep,
            Some(Ok(None)) | None => Self::FollowConfig,
            Some(Err(error)) => {
                tracing::warn!(target: "rho_coding_agent::app::session_runtime::saved_settings",
                    error = format!("{error:#}"),
                    "could not read the session's saved settings; following the config"
                );
                Self::FollowConfig
            }
        }
    }
}

/// What one save records of a session's settings.
#[derive(Clone, Debug)]
pub(super) enum SettingsRecord {
    /// Nothing; see [`SettingsPolicy::FollowConfig`].
    FollowConfig,
    Keep(SavedSettings),
}

impl SettingsRecord {
    /// `snapshot` with these settings in its metadata.
    pub(super) fn decorate(&self, snapshot: SessionSnapshot) -> SessionSnapshot {
        match self {
            Self::FollowConfig => snapshot,
            Self::Keep(settings) => snapshot.with_metadata(
                SETTINGS_METADATA,
                serde_json::to_string(settings).expect("saved settings contain only plain values"),
            ),
        }
    }
}

/// A session's settings as its file keeps them. The auth is a profile id,
/// never a credential.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct SavedSettings {
    provider: String,
    model: String,
    auth: String,
    reasoning: ReasoningLevel,
    fast_mode: bool,
    /// [`PermissionMode::as_str`].
    permission_mode: String,
}

impl SavedSettings {
    /// Those `config` names, in its mode, for a session no runtime runs yet.
    pub(super) fn named_by(config: &Config, fast_mode: bool) -> anyhow::Result<Self> {
        let CurrentModel {
            provider,
            model,
            auth,
        } = config.require_conversation_model()?.into();
        Ok(Self {
            provider,
            model,
            auth,
            reasoning: config.reasoning,
            fast_mode,
            permission_mode: config.permission_mode.as_str().to_owned(),
        })
    }

    pub(super) fn reasoning(&self) -> ReasoningLevel {
        self.reasoning
    }

    pub(super) fn fast_mode(&self) -> bool {
        self.fast_mode
    }

    fn of(runtime: &SessionRuntime) -> Self {
        Self::on(runtime, runtime.current_model(), runtime.reasoning_level())
    }

    /// The settings of `runtime` once it runs `model` at `reasoning`, with
    /// the fast-mode preference and permission mode it keeps.
    fn on(runtime: &SessionRuntime, model: CurrentModel, reasoning: ReasoningLevel) -> Self {
        let CurrentModel {
            provider,
            model,
            auth,
        } = model;
        Self {
            provider,
            model,
            auth,
            reasoning,
            fast_mode: runtime.fast_mode(),
            permission_mode: runtime.permission_mode().as_str().to_owned(),
        }
    }
}

impl SessionRuntime {
    /// What the session's next save records of its settings.
    pub(super) fn settings_record(&self) -> SettingsRecord {
        match self.settings {
            SettingsPolicy::FollowConfig => SettingsRecord::FollowConfig,
            SettingsPolicy::Keep => SettingsRecord::Keep(SavedSettings::of(self)),
        }
    }

    /// What a handoff's node records of the session's settings: those it
    /// runs with once `next`'s switch is installed, which it keeps from
    /// then on, as after any switch. The switch saves them only after the
    /// node, so a reopen in between restores the model the handoff moved
    /// the session to, not the one it left.
    pub(super) fn settings_after_switch(
        &self,
        next: &NextProvider,
    ) -> anyhow::Result<SavedSettings> {
        let model = CurrentModel::from(next.config.require_conversation_model()?);
        Ok(SavedSettings::on(self, model, next.config.reasoning))
    }

    /// Keeps the session's settings with its file from now on, so a reopen
    /// can restore them ([`Self::restore_settings`]), and saves them now if
    /// the session has a file; a new session's first save writes them.
    pub fn keep_settings(&mut self) -> anyhow::Result<()> {
        self.settings = SettingsPolicy::Keep;
        self.save_state()
    }

    /// When the session keeps its settings, saves them now as a revision
    /// of their own. Call after a change no host requested, such as a plan
    /// approval's mode switch: the turn that follows may not also change
    /// them in its save.
    pub(super) fn save_changed_settings(&mut self) -> anyhow::Result<()> {
        match self.settings {
            SettingsPolicy::Keep => self.save_state(),
            SettingsPolicy::FollowConfig => Ok(()),
        }
    }

    /// Applies the settings the session's file keeps, if any host recorded
    /// them, through the same cores a host's changes use. A setting the
    /// session can no longer take, such as a model whose credentials are
    /// gone, is logged and left as the config has it; the session's next
    /// save then records what it runs with. Also takes back what the
    /// sessions it starts open with, which its file keeps apart (see
    /// `started_sessions.rs`), whether or not it keeps its settings.
    ///
    /// Fails, leaving the session on the config's model, only when the saved
    /// model's prompt file is broken: running another model instead would
    /// ignore that file silently.
    pub(super) async fn restore_settings(&mut self, process_config: &Config) -> anyhow::Result<()> {
        let Some(stored) = self.storage.file() else {
            return Ok(());
        };
        let saved = saved_settings(stored);
        let choice = super::ChildChoice::saved_in(stored)?;
        self.restore_child_choice(choice);
        self.apply_saved_settings(saved, process_config).await
    }

    /// [`Self::restore_settings`] from the file of `source`, the session a
    /// fork starts from.
    pub(super) async fn restore_settings_of(
        &mut self,
        source: &StoredSession,
        process_config: &Config,
    ) -> anyhow::Result<()> {
        self.restore_child_choice(super::ChildChoice::Own(StartedSessions::saved_in(source)));
        self.apply_saved_settings(saved_settings(source), process_config)
            .await
    }

    async fn apply_saved_settings(
        &mut self,
        saved: anyhow::Result<Option<SavedSettings>>,
        process_config: &Config,
    ) -> anyhow::Result<()> {
        let saved = match saved {
            Ok(Some(saved)) => saved,
            Ok(None) => return Ok(()),
            Err(error) => {
                tracing::warn!(target: "rho_coding_agent::app::session_runtime::saved_settings",
                    error = format!("{error:#}"),
                    "could not read the session's saved settings; keeping the config's"
                );
                return Ok(());
            }
        };
        let SavedSettings {
            provider,
            model,
            auth,
            reasoning,
            fast_mode,
            permission_mode,
        } = saved;
        let selection = ModelSelection {
            provider,
            model,
            auth,
            from_catalog: false,
        };
        // The model first: a switch keeps the level it can, which the saved
        // level then replaces.
        let model = self
            .switch_model(&selection, AuthOrigin::Configured, process_config)
            .await;
        match model {
            Err(SettingChangeError::Apply(error)) if error.is::<ModelPromptProblem>() => {
                return Err(error);
            }
            model => warn_unrestored("model", model),
        }
        let reasoning = self.set_reasoning_level(reasoning, process_config);
        warn_unrestored("reasoning level", reasoning);
        // The preference itself, which a model switch keeps even on a model
        // without fast mode, so a switch back to one shows it again.
        let tier = self
            .built
            .session
            .set_service_tier(fast_mode.then_some(ServiceTier::Priority));
        warn_unrestored("fast mode", tier.map_err(Into::into));
        let mode = match PermissionMode::ALL
            .into_iter()
            .find(|mode| mode.as_str() == permission_mode)
        {
            Some(mode) => self.set_permission_mode(mode, process_config).await,
            None => Err(SettingChangeError::Unsupported(format!(
                "unknown permission mode '{permission_mode}'"
            ))),
        };
        warn_unrestored("permission mode", mode);
        Ok(())
    }
}

/// The model `stored`'s file keeps as the session's own, which it reopens on
/// even while the conversation model is unset: [`kept_model`], or a call's
/// override when the settings do not read, which
/// [`SessionRuntime::restore_settings`] reports as it opens.
pub fn saved_model(stored: &StoredSession) -> Option<CurrentModel> {
    kept_model(stored).unwrap_or_else(|_| super::agent::saved_model_override(stored))
}

/// The model of the settings a host kept in `stored`'s file, else a
/// delegated call's model override; `None` when it keeps neither. An error
/// when it keeps settings that do not read, so nothing says on which model.
pub fn kept_model(stored: &StoredSession) -> anyhow::Result<Option<CurrentModel>> {
    let saved = saved_settings(stored).context("could not read the session's saved settings")?;
    Ok(match saved {
        Some(saved) => Some(CurrentModel {
            provider: saved.provider,
            model: saved.model,
            auth: saved.auth,
        }),
        None => super::agent::saved_model_override(stored),
    })
}

/// The settings `stored`'s file keeps, or `None` when it keeps none.
pub(super) fn saved_settings(stored: &StoredSession) -> anyhow::Result<Option<SavedSettings>> {
    let Some(encoded) = stored.session_metadata(SETTINGS_METADATA)? else {
        return Ok(None);
    };
    Ok(Some(serde_json::from_str(&encoded)?))
}

fn warn_unrestored(setting: &str, restored: Result<(), SettingChangeError>) {
    if let Err(error) = restored {
        tracing::warn!(target: "rho_coding_agent::app::session_runtime::saved_settings",
            setting,
            %error,
            "could not restore a saved session setting; keeping the config's"
        );
    }
}

#[cfg(test)]
#[path = "saved_settings_tests.rs"]
mod tests;
