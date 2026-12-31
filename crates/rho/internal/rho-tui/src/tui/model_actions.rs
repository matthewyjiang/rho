use rho_providers::credentials::available_auth_modes;

use rho_sessions::config::agent_keys::ADVISOR_AGENT_ID;
use rho_sessions::{
    agent::carry_internal_agent_reasoning,
    config::{AuthSource, InternalAgentModelConfig},
};

use super::{
    agent_picker::InternalAgentModelPickerOrigin, catalog, favorites, App, ComposerMode, Entry,
    InteractiveModelSelection, ModelSelection,
};

impl App {
    /// `/model` and config model pickers with an empty cache: keep the refresh
    /// path in the transcript after the 2-second toast is gone.
    ///
    /// Transcript notices wait for an ordered stream boundary during a turn.
    /// Refresh is blocked while the session is busy, so the
    /// wait clause follows `self.turn.is_busy()` rather than the caller.
    /// Repeating the same empty picker from an open `/config` menu re-toasts
    /// without stacking identical transcript rows.
    pub(super) fn report_missing_cached_provider_models(&mut self) {
        let notice = if self.turn.is_busy() {
            "no cached provider models. Run /refresh-models after the current turn ends."
        } else {
            "no cached provider models. Run /refresh-models."
        };
        self.insert_notice_once(notice);
        self.set_status(notice);
    }

    pub(super) fn resolve_model_selection(
        &self,
        reference: &str,
        current_provider: &str,
        current_auth: &str,
    ) -> anyhow::Result<InteractiveModelSelection> {
        let resolved = self.info.runtime.model_aliases.resolve(reference)?;
        let alias = resolved.alias;
        let selection = match resolved.provider {
            Some(provider) => catalog::resolve_model_selection_for_provider(
                &provider,
                &resolved.model,
                catalog::SelectionAuthContext {
                    current: Some(current_auth),
                    available: &self.available_auths,
                },
            )?,
            None if alias.is_some() => catalog::resolve_model_selection_for_provider(
                current_provider,
                &resolved.model,
                catalog::SelectionAuthContext {
                    current: Some(current_auth),
                    available: &self.available_auths,
                },
            )?,
            None => catalog::resolve_model_selection_for_auths(
                &resolved.model,
                current_provider,
                current_auth,
                &self.available_auths,
            )?,
        };
        Ok(InteractiveModelSelection { selection, alias })
    }

    pub(super) fn toggle_selected_model_favorite(&mut self) -> anyhow::Result<()> {
        let (value, filter) = match self.input_ui.composer() {
            ComposerMode::Picker(picker) if picker.is_model_list() => (
                picker
                    .selected_item()
                    .map(|item| item.value.clone())
                    .unwrap_or_default(),
                picker.filter.clone(),
            ),
            _ => return Ok(()),
        };
        // Only chat-model rows pin; the permission screen's picker also lists
        // decision models and a classifier row.
        if !matches!(
            super::model_picker::parse_internal_agent_model_row(&value),
            super::model_picker::InternalAgentModelRow::RhoModel(_)
        ) {
            return Ok(());
        }
        let Some(favorite) = favorites::favorite_model_from_value(&value) else {
            return Ok(());
        };

        let save_result = self.info.services.config_repository.update(|config| {
            let pinned = favorites::toggle_favorite(
                &mut config.favorite_models,
                &favorite.provider,
                &favorite.model,
            );
            (pinned, config.favorite_models.clone())
        });
        let (pinned, favorite_models) = match save_result {
            Ok(saved) => saved,
            Err(err) => {
                self.insert_entry(&Entry::Error(format!(
                    "could not save pinned models: {err:#}"
                )));
                self.set_status("config save failed");
                return Ok(());
            }
        };
        self.info.runtime.favorite_models = favorite_models;

        self.refresh_available_auths();
        // The pinned view degrades to all on its own when the last usable pin
        // goes away, so no scope reconciliation is needed here.
        self.rebuild_open_model_picker(&value, filter);
        let action = if pinned { "pinned" } else { "unpinned" };
        self.set_status(format!("{action} {value}"));
        Ok(())
    }

    pub(super) fn select_internal_agent_model(
        &mut self,
        id: &str,
        selection: Option<ModelSelection>,
    ) -> anyhow::Result<()> {
        let config = selection.map(|selection| self.picked_internal_agent_model(id, selection));
        self.store_internal_agent_model(id, config)
    }

    /// The entry a picked model makes for agent `id`. Only an auth its entry
    /// already named counts as chosen; the one worked out for the pick is
    /// settled again by each run and not saved.
    pub(super) fn picked_internal_agent_model(
        &self,
        id: &str,
        picked: ModelSelection,
    ) -> InternalAgentModelConfig {
        let entry = self.info.runtime.internal_agents.get(id);
        let named = entry
            .and_then(InternalAgentModelConfig::rho)
            .filter(|rho| rho.provider == picked.provider)
            .and_then(|rho| rho.configured_auth());
        let source = if named == Some(picked.auth.as_str()) {
            AuthSource::Entry
        } else {
            AuthSource::Provider
        };
        InternalAgentModelConfig::on_rho(picked.provider, picked.model, picked.auth, source)
    }

    /// Points an internal agent at the Claude Code CLI. `model` is passed
    /// through as the Claude session `model`; `None` lets Claude Code choose.
    pub(super) fn select_internal_agent_claude_model(
        &mut self,
        id: &str,
        model: Option<String>,
    ) -> anyhow::Result<()> {
        self.store_internal_agent_model(id, Some(InternalAgentModelConfig::claude_cli(model)))
    }

    /// Saves an agent's `[internal_agents]` selection, or clears it with
    /// `None` so the agent falls back: an internal agent to the conversation
    /// model, a catalog (plugin) agent to the model its file names.
    fn store_internal_agent_model(
        &mut self,
        id: &str,
        config: Option<InternalAgentModelConfig>,
    ) -> anyhow::Result<()> {
        let (subject, fallback) = if rho_sessions::config::agent_keys::is_internal_agent_id(id) {
            (format!("internal agent {id}"), "conversation model")
        } else {
            (format!("agent {id}"), "its default model")
        };
        let label = config
            .as_ref()
            .map(|config| self.model_names().internal_agent(config))
            .unwrap_or_else(|| fallback.into());
        let previous = self.info.runtime.internal_agents.get(id).cloned();
        let save_result = match config {
            Some(mut config) => {
                config.reasoning = carry_internal_agent_reasoning(&config, previous.as_ref());
                self.info
                    .runtime
                    .internal_agents
                    .insert(id.to_string(), config.clone());
                self.info.services.config_repository.update(|saved| {
                    saved.set_internal_agent_model_config(id, config);
                })
            }
            None => {
                self.info.runtime.internal_agents.remove(id);
                self.info
                    .services
                    .config_repository
                    .update(|config| config.clear_internal_agent_model(id))
            }
        };
        match save_result {
            Ok(()) => {
                // The session reads the saved config itself: the advisor's
                // model before its next turn, any other agent's only when a
                // session opens.
                let applies = if id == ADVISOR_AGENT_ID {
                    "this session uses it from the next turn"
                } else {
                    "sessions opened from now on use it"
                };
                self.set_status(format!(
                    "{subject} now uses {label}; saved to config; {applies}"
                ));
            }
            Err(err) => {
                self.insert_entry(&Entry::Error(format!(
                    "{subject} now uses {label} for this session, but saving config failed: {err:#}"
                )));
                self.set_status("config save failed");
            }
        }
        if id == ADVISOR_AGENT_ID {
            self.statusline.update_model(&self.info.runtime);
        }
        Ok(())
    }

    /// Returns to where an internal-agent model picker was opened: the agents
    /// picker reopens, and the classifier and screen pickers of the Auto
    /// setup settle the mode.
    pub(in crate::tui) fn finish_internal_agent_model_flow(
        &mut self,
        target: super::agent_picker::AgentModelTarget,
        selected: bool,
    ) -> anyhow::Result<()> {
        match target.origin {
            InternalAgentModelPickerOrigin::AgentsPicker => {
                let status = self.status().to_string();
                self.execute_agents_command()?;
                self.set_status(status);
            }
            InternalAgentModelPickerOrigin::PermissionModeStartup => {
                self.internal_agent_model_target = None;
                self.finish_permission_classifier_startup_selection(selected)?;
            }
            InternalAgentModelPickerOrigin::PermissionModeCommand => {
                self.internal_agent_model_target = None;
                self.finish_permission_classifier_command_selection(selected)?;
            }
            InternalAgentModelPickerOrigin::PermissionScreenSetup => {
                self.internal_agent_model_target = None;
                self.finish_permission_screen_setup(selected)?;
            }
        }
        Ok(())
    }

    pub(super) fn refresh_available_auths(&mut self) {
        self.available_auths = available_auth_modes(self.credential_store.as_ref());
        // A session not opened yet lists the models they offer, as an
        // opened one's options follow a credential write.
        self.info
            .session
            .daemon
            .set_draft_auths(&self.available_auths);
    }

    /// Provider and auth context for resolving a partially-qualified Rho model
    /// reference against an agent's current selection.
    ///
    /// A delegating selection carries no Rho provider or auth, so the
    /// conversation's stack is the answer here: this is the path that switches
    /// an agent off Claude Code and back onto a Rho model.
    pub(super) fn internal_agent_rho_model_or_conversation(
        &self,
        id: &str,
    ) -> rho_sessions::config::RhoInternalAgentModel {
        self.info
            .runtime
            .internal_agents
            .get(id)
            .and_then(InternalAgentModelConfig::rho)
            .cloned()
            .unwrap_or_else(|| {
                self.conversation_internal_agent_model()
                    .rho()
                    .cloned()
                    .expect("conversation selection is always a rho selection")
            })
    }

    fn conversation_internal_agent_model(&self) -> InternalAgentModelConfig {
        InternalAgentModelConfig::new(
            self.info.runtime.provider.clone(),
            self.info.runtime.model.clone(),
            self.info.runtime.auth.clone(),
        )
    }
}

#[cfg(test)]
#[path = "model_actions_tests.rs"]
mod tests;
