//! Provider and model switches for one idle session: a host's model
//! selection, and the rebuild that renews stale credentials.

use std::{path::Path, sync::Arc};

use rho_providers::{
    credentials::CredentialStore,
    model::{catalog::ModelSelection, models_dev, ReasoningRequestSource},
    provider::model_reference,
};

use super::{
    model_context_window, saved_settings::SettingsPolicy, SessionRuntime, SettingChangeError,
};
use crate::{
    app::conversation_switch::{
        apply_conversation_switch, resolve_model_switch_reasoning, ConversationSwitch,
    },
    compaction::CompactionConfig,
    config::{unchosen_auth, AuthOrigin, Config},
    credential_store::{
        build_provider_from_config_ensuring_catalog, AppCredentialStore, CredentialGeneration,
    },
};

/// A selection's provider, built as a switch to it would build it
/// ([`SessionRuntime::build_selection`]).
pub(super) struct BuiltSelection {
    pub(super) provider: Arc<dyn rho_sdk::provider::ModelProvider>,
    /// The config it runs under, at the reasoning level it takes.
    pub(super) config: Config,
    /// The credentials it read.
    read: CredentialGeneration,
}

/// `process_config` running its conversation on `selection`, whose auth came
/// from `origin`, at `reasoning` as it carries over. A proxy's is read from
/// the file at `config_path` again, and must still serve the model from
/// `installed_proxy`, where the session reached it.
pub(super) fn selection_config(
    (selection, origin): (&ModelSelection, AuthOrigin),
    reasoning: rho_sdk::ReasoningLevel,
    process_config: &Config,
    config_path: &Path,
    installed_proxy: Option<&url::Url>,
) -> Result<Config, SettingChangeError> {
    let reasoning = resolve_switch_reasoning(selection, reasoning)?;
    let mut config = process_config.clone();
    if selection.provider == rho_providers::provider::CliProxyApi::NAME
        && !config.providers.custom.contains_key(&selection.provider)
    {
        let latest =
            Config::load(Some(config_path.to_path_buf())).map_err(SettingChangeError::Apply)?;
        config
            .providers
            .refresh_proxy(latest.providers)
            .map_err(SettingChangeError::Apply)?;
        config
            .providers
            .require_proxy_model(installed_proxy, &selection.model)
            .map_err(SettingChangeError::Apply)?;
    }
    config
        .run_conversation_on(
            selection.provider.clone(),
            selection.model.clone(),
            selection.auth.clone(),
        )
        .auth_origin = origin;
    config.reasoning = reasoning;
    Ok(config)
}

/// The provider `config` names, signed in with `credentials`, which its login
/// record in the file at `config_path` may leave out.
pub(super) async fn build_on(
    config: Config,
    config_path: &Path,
    credentials: Arc<dyn CredentialStore>,
) -> Result<BuiltSelection, SettingChangeError> {
    let read = AppCredentialStore::generation();
    // A keyless login lives in config, which `logout` edits on disk.
    let login_config = crate::app::endpoint_login::with_disk_login(&config, config_path)
        .map_err(SettingChangeError::Apply)?;
    let provider = build_provider_from_config_ensuring_catalog(&login_config, credentials)
        .await
        .map_err(|error| SettingChangeError::Apply(error.into()))?;
    Ok(BuiltSelection {
        provider,
        config,
        read,
    })
}

impl SessionRuntime {
    /// Moves the session to the auth it would start on now that
    /// `available` are the auths with credentials (see
    /// [`crate::config::ConversationModel::settle_inferred_auth`]), as a credential write calls for:
    /// only while it follows its config and that config, as bound for the
    /// session's agent, chose no auth, and only when the rules now pick
    /// another: off an auth that lost its credentials, off keyless access
    /// once a key is saved, or, before its first prompt, off a key once
    /// someone signs in. A session a host changed a setting of
    /// keeps what it runs on.
    pub async fn follow_credentials(
        &mut self,
        process_config: &Config,
        available: &[String],
    ) -> Result<(), SettingChangeError> {
        if self.settings == SettingsPolicy::Keep || self.auth_origin == AuthOrigin::Configured {
            return Ok(());
        }
        let current = self.current_model();
        // One nobody prompted is still a new conversation.
        let ran_on = self.has_conversation().then_some(current.auth.as_str());
        let settled = unchosen_auth(&current.provider, &current.model, ran_on, available);
        let Some(settled) = settled.filter(|auth| *auth != current.auth) else {
            return Ok(());
        };
        let selection = ModelSelection {
            provider: current.provider,
            model: current.model,
            auth: settled.into(),
            from_catalog: false,
        };
        self.switch_model(&selection, AuthOrigin::Inferred, process_config)
            .await
    }

    /// Switches the session to `selection`'s model and its auth, which came
    /// from `origin`, keeping its
    /// reasoning level, then saves a call override's new selection. The host
    /// holds the runtime between prompts, so none is in flight. A new model
    /// that cannot keep the reasoning level is
    /// [`SettingChangeError::Unsupported`]. Keeps the history as it is; a
    /// host that hands the conversation off runs [`Self::hand_off`] between
    /// [`Self::prepare_model_switch`] and [`Self::apply_model_switch`].
    pub(crate) async fn switch_model(
        &mut self,
        selection: &ModelSelection,
        origin: AuthOrigin,
        process_config: &Config,
    ) -> Result<(), SettingChangeError> {
        let switch = self
            .prepare_model_switch(selection, origin, process_config)
            .await?;
        self.apply_model_switch(switch)
    }

    /// Resolves and builds what a switch to `selection` runs on, changing
    /// nothing yet, so a provider that cannot be built fails the switch
    /// before a handoff spends a summary on it.
    pub async fn prepare_model_switch(
        &self,
        selection: &ModelSelection,
        origin: AuthOrigin,
        process_config: &Config,
    ) -> Result<ModelSwitch, SettingChangeError> {
        let current = self.current_model();
        let same_model = model_reference(&selection.provider, &selection.model)
            == model_reference(&current.provider, &current.model);
        if same_model && selection.auth == current.auth {
            return Ok(ModelSwitch::Keep);
        }
        let BuiltSelection {
            provider,
            config,
            read,
        } = self
            .build_selection(selection, origin, process_config)
            .await?;
        let next = self
            .next_provider(provider, config, read)
            .map_err(SettingChangeError::Apply)?;
        Ok(if same_model {
            ModelSwitch::Auth(next)
        } else {
            ModelSwitch::Model(next)
        })
    }

    /// The provider `selection` runs on, at the session's reasoning level
    /// as it carries over, with the config it runs under and the
    /// credentials it read; changes nothing about the session.
    pub(super) async fn build_selection(
        &self,
        selection: &ModelSelection,
        origin: AuthOrigin,
        process_config: &Config,
    ) -> Result<BuiltSelection, SettingChangeError> {
        let config = selection_config(
            (selection, origin),
            self.built.session.reasoning_level(),
            process_config,
            &self.build.launch.config_path,
            self.installed_proxy_base(),
        )?;
        self.validate_model_override_switch(&config)
            .map_err(SettingChangeError::Apply)?;
        build_on(
            config,
            &self.build.launch.config_path,
            self.build.host.environment.credentials(),
        )
        .await
    }

    /// Installs what `switch` prepared, then saves a call override's new
    /// selection.
    pub fn apply_model_switch(&mut self, switch: ModelSwitch) -> Result<(), SettingChangeError> {
        if let ModelSwitch::Auth(next) | ModelSwitch::Model(next) = switch {
            self.install_provider(next)
                .map_err(SettingChangeError::Apply)?;
            // Another model's prompt sizes and choices measure it, not the
            // compaction.
            self.built.diagnostics.end_compaction_follow_up();
        }
        self.persist_model_override().map_err(|error| {
            SettingChangeError::Apply(anyhow::anyhow!(
                "model changed but could not save session: {error}"
            ))
        })
    }

    /// Installs an already-resolved provider on the idle session, for a
    /// model switch or renewed credentials. Kept separate from credential
    /// discovery so the session transaction can be exercised with a scripted
    /// provider. `read` is [`AppCredentialStore::generation`] from before
    /// `provider` was built.
    pub(super) fn switch_provider(
        &mut self,
        provider: Arc<dyn rho_sdk::provider::ModelProvider>,
        config: &Config,
        read: CredentialGeneration,
    ) -> anyhow::Result<()> {
        let next = self.next_provider(provider, config.clone(), read)?;
        self.install_provider(next)
    }

    /// What installing `provider` on `config` takes, its model's prompt
    /// file read, which may fail, before anything changes.
    pub(super) fn next_provider(
        &self,
        provider: Arc<dyn rho_sdk::provider::ModelProvider>,
        config: Config,
        read: CredentialGeneration,
    ) -> anyhow::Result<NextProvider> {
        let model = config.require_conversation_model()?;
        let model = rho_protocol::ModelRef {
            provider: model.provider.clone(),
            model: model.model.clone(),
        };
        let prompt_model =
            crate::model_identity::PromptModel::from_sdk_identity(&provider.identity());
        // The prompt depends only on the model, so an auth-only change (such
        // as renewed credentials) keeps the one the session already has.
        let model_changed = prompt_model
            != crate::model_identity::PromptModel::from_sdk_identity(
                &self.built.provider.identity(),
            );
        let model_prompt = self
            .built
            .prompt_template
            .as_ref()
            .filter(|_| model_changed)
            .map(|template| template.select(&prompt_model))
            .transpose()?;
        Ok(NextProvider {
            provider,
            config,
            model,
            read,
            model_prompt,
        })
    }

    /// Installs `next` on the idle session.
    fn install_provider(&mut self, next: NextProvider) -> anyhow::Result<()> {
        let NextProvider {
            provider,
            config,
            read,
            model_prompt,
            ..
        } = next;
        // Rendered now: a handoff since the switch was prepared may have moved
        // the session to its agent's current instructions.
        let prepared_prompt =
            self.built
                .prompt_template
                .as_ref()
                .zip(model_prompt)
                .map(|(template, selected)| {
                    let running =
                        crate::model_identity::PromptModel::from_sdk_identity(&provider.identity());
                    template.render_selected(&running, selected)
                });
        let previous_context_window = self.configured_context_window();
        let next = config.require_conversation_model()?;
        let context_window = model_context_window(&next.provider, &next.model);
        let switched = apply_conversation_switch(ConversationSwitch {
            prepared_prompt: prepared_prompt.as_ref(),
            session: &self.built.session,
            tools: &self.built.tools,
            previous_provider: Arc::clone(&self.built.provider),
            new_provider: Arc::clone(&provider),
            new_reasoning: config.reasoning,
            running_on: next,
            compaction: CompactionConfig::from(&config),
            context_window,
            previous_context_window,
            usage_recording: self.built.runtime.usage_recording(),
            diagnostics: self.built.diagnostics.clone(),
            next_prompt: self.built.next_prompt.clone(),
        });
        if let Err(error) = switched {
            self.provider_changed();
            return Err(error.into());
        }
        self.build.host.cache_warming.bind(provider.as_ref());
        self.built.provider = provider;
        self.provider_changed();
        self.credentials.mark_read(read);
        // A login can install a provider ahead of the next-turn config (which
        // also drives the advisor and classifier). Recheck even if the file
        // reverts to that snapshot before the first prompt on the new base.
        if next.provider == rho_providers::provider::CliProxyApi::NAME
            && self.providers.host(&next.provider) != config.providers.host(&next.provider)
        {
            if let Some(proxy) = config.providers.proxy() {
                self.credentials =
                    super::SessionCredentials::PendingProxy(Box::new(proxy.base_url.clone()));
            }
        }
        if let Some(prompt) = prepared_prompt {
            self.built.prompt.adopt(
                crate::app::active_prompt::ActivePrompt::from_prepared(prompt),
                &self.built.diagnostics,
                self.built.tools.advisor(),
            );
            self.report_prompt_problems();
        }
        self.auth = next.auth.clone();
        self.publish_running_on();
        Ok(())
    }
}

/// A switch [`SessionRuntime::prepare_model_switch`] resolved and built,
/// not installed yet.
pub enum ModelSwitch {
    /// It keeps the model and auth the session runs on.
    Keep,
    /// The same model on another auth.
    Auth(NextProvider),
    /// Another model, which a conversation under way is handed off to.
    Model(NextProvider),
}

/// The provider a switch installs, with the config it runs on and the
/// system prompt it takes when the model changes.
pub struct NextProvider {
    pub(super) provider: Arc<dyn rho_sdk::provider::ModelProvider>,
    pub(super) config: Config,
    /// The model it runs, as the config names it.
    pub(super) model: rho_protocol::ModelRef,
    read: CredentialGeneration,
    /// Its model's prompt file; `None` when the switch keeps the prompt.
    model_prompt: Option<crate::prompt::model_prompts::SelectedModelPrompt>,
}

impl ModelSwitch {
    /// Whether it moves the session to another model.
    pub fn changes_model(&self) -> bool {
        match self {
            Self::Model(_) => true,
            Self::Keep | Self::Auth(_) => false,
        }
    }
}

impl SessionRuntime {
    /// A switch from the session's model to `provider`, which a test built,
    /// on `process_config` running its model with the config's auth: a new
    /// auth when it names the session's model, else a new model.
    #[cfg(any(test, feature = "test-support"))]
    pub fn switch_to_provider_for_tests(
        &self,
        provider: Arc<dyn rho_sdk::provider::ModelProvider>,
        process_config: &Config,
    ) -> ModelSwitch {
        let identity = provider.identity();
        let current = self.current_model();
        let same_model =
            (&identity.provider, &identity.model) == (&current.provider, &current.model);
        let mut config = process_config.clone();
        let auth = config.expect_conversation_model().auth.clone();
        config.run_conversation_on(identity.provider.clone(), identity.model.clone(), auth);
        let next = NextProvider {
            provider,
            config,
            model: rho_protocol::ModelRef {
                provider: identity.provider,
                model: identity.model,
            },
            read: AppCredentialStore::generation(),
            model_prompt: None,
        };
        if same_model {
            ModelSwitch::Auth(next)
        } else {
            ModelSwitch::Model(next)
        }
    }
}

/// The reasoning level a switch to `selection` keeps `requested` at, or
/// rounds it to; [`SettingChangeError::Unsupported`] when the model cannot
/// take it.
pub fn resolve_switch_reasoning(
    selection: &ModelSelection,
    requested: rho_sdk::ReasoningLevel,
) -> Result<rho_sdk::ReasoningLevel, SettingChangeError> {
    let capabilities =
        models_dev::current_reasoning_capabilities(&selection.provider, &selection.model);
    match resolve_model_switch_reasoning(
        &capabilities,
        requested,
        ReasoningRequestSource::PersistedOrDefault,
    ) {
        Ok(resolved) => Ok(resolved.effective),
        Err(level) => {
            let model = model_reference(&selection.provider, &selection.model);
            Err(SettingChangeError::Unsupported(format!(
                "reasoning level '{level}' is not supported for '{model}'"
            )))
        }
    }
}

#[cfg(test)]
#[path = "switch_tests.rs"]
mod tests;
