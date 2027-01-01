use super::{agent_picker::InternalAgentModelPickerOrigin, App, ComposerMode, Entry};
use rho_other_agents::permission::PermissionMode;
use rho_sessions::config::{agent_keys::PERMISSION_CLASSIFIER_AGENT_ID, Config};

#[derive(Clone, Copy)]
pub(super) enum SaveWait {
    Wait,
    RefuseRecent,
}

const SELECT_CLASSIFIER_MODEL_STARTUP_STATUS: &str =
    "select a permission classifier model for Auto mode";
const SELECT_CLASSIFIER_MODEL_STATUS: &str =
    "select a permission classifier model to turn Auto mode on";

/// Why the Auto gate dropped a session to Supervised.
#[derive(Clone, Copy)]
enum AutoClassifierDemote {
    /// The person dismissed the classifier picker.
    NotSelected,
    /// No model could serve as the classifier.
    NoneAvailable,
}

impl AutoClassifierDemote {
    fn status(self) -> &'static str {
        match self {
            Self::NotSelected => "permission mode set to supervised: no classifier model selected",
            Self::NoneAvailable => {
                "permission mode set to supervised: no classifier model available; run /refresh-models"
            }
        }
    }
}

impl App {
    /// Takes the classifier and screen models `config.toml` names now,
    /// however they were saved (`/permissions auto`, `/agents`, `/config`,
    /// an editor), as the session reads them for a mode change, and says
    /// whether a classifier model is set. This screen's copy of the config
    /// learns only of its own pickers' picks otherwise; a file that does not
    /// load leaves it as it was.
    pub(super) fn refresh_permission_classifier_models(&mut self) -> bool {
        // Callers that must tell a failed read from no classifier use the
        // load itself.
        let _ = self.load_permission_classifier_models();
        self.permission_classifier_model_configured()
    }

    /// [`Self::refresh_permission_classifier_models`], or why the config
    /// does not load. Return the same snapshot for the setting change.
    pub(super) fn load_permission_classifier_models(
        &mut self,
    ) -> anyhow::Result<std::sync::Arc<Config>> {
        let saved = self.permission_config(SaveWait::Wait)?;
        rho_sessions::config::take_permission_classifier_models(
            &mut self.info.runtime.internal_agents,
            &saved,
        );
        Ok(saved)
    }

    pub(super) fn permission_config(
        &self,
        wait: SaveWait,
    ) -> anyhow::Result<std::sync::Arc<Config>> {
        let path = self.info.services.config_repository.configured_path()?;
        let (saved, warnings) = match wait {
            SaveWait::Wait => Config::load_with_warnings(&path),
            SaveWait::RefuseRecent => Config::load_unless_saving(&path),
        }?;
        for warning in warnings {
            tracing::warn!(target: "rho_coding_agent::tui::permission_mode", path = %path.display(), "{}", warning.message());
        }
        Ok(std::sync::Arc::new(saved))
    }

    pub(super) fn permission_classifier_model_configured(&self) -> bool {
        self.info
            .runtime
            .internal_agents
            .contains_key(PERMISSION_CLASSIFIER_AGENT_ID)
    }

    /// Keeps interactive Auto consistent with a configured classifier model.
    ///
    /// Call from idle transitions that land on a free composer (startup, resume,
    /// setup finish, full picker dismiss, close of the list over a new
    /// session). Drains a pending startup-dismiss demote first, then opens
    /// the classifier picker when Auto is active without a model. No-op while
    /// setup or another picker owns the composer.
    pub(super) fn reconcile_auto_classifier_gate(&mut self) -> anyhow::Result<()> {
        let Some(demote) = self.auto_classifier_gate() else {
            return Ok(());
        };
        let mode = PermissionMode::Supervised;
        if let Err(error) = self
            .info
            .services
            .config_repository
            .update(|config| config.permission_mode = mode)
        {
            self.insert_entry(&Entry::Error(format!(
                "could not save the permission mode: {error:#}"
            )));
        }
        self.configure_daemon(rho_protocol::SessionChange::PermissionMode { mode: mode.into() })?;
        self.set_status(demote.status());
        Ok(())
    }

    /// The list of sessions closed and the new session under it stays, so
    /// the gate, which waits for a free composer, runs for it.
    pub(super) fn gate_unstarted_session(&mut self) {
        if self.info.session.daemon.id().is_some() {
            return;
        }
        if let Err(error) = self.reconcile_auto_classifier_gate() {
            self.insert_entry(&Entry::Error(format!(
                "could not set the permission mode: {error:#}"
            )));
        }
    }

    /// Opens the classifier picker when the gate needs it, or says why
    /// Auto must fall back to Supervised. Startup Auto without a classifier
    /// cannot run gated tools; Supervised keeps the same capability gate and
    /// asks a human instead.
    fn auto_classifier_gate(&mut self) -> Option<AutoClassifierDemote> {
        if self.pending_auto_classifier_demote {
            self.pending_auto_classifier_demote = false;
            if self.info.runtime.permission_mode != PermissionMode::Auto {
                return None;
            }
            if !self.refresh_permission_classifier_models() {
                return Some(AutoClassifierDemote::NotSelected);
            }
            // A draft reads the classifier on open. An unconditional Auto request
            // here could overwrite a newer mode chosen by another client.
            if self.info.session.daemon.id().is_some() {
                self.set_status(
                    "run /permissions auto to use the saved classifier in this session",
                );
            }
            return None;
        }
        if self.exclusive.setup_step().is_some() {
            return None;
        }
        if !matches!(self.input_ui.composer(), ComposerMode::Input) {
            return None;
        }
        if self.info.runtime.permission_mode != PermissionMode::Auto {
            return None;
        }
        if self.refresh_permission_classifier_models() {
            return None;
        }
        if self.open_internal_agent_model_picker(
            PERMISSION_CLASSIFIER_AGENT_ID,
            InternalAgentModelPickerOrigin::PermissionModeStartup,
        ) {
            self.set_status(SELECT_CLASSIFIER_MODEL_STARTUP_STATUS);
            return None;
        }
        // Empty model catalog: Auto would fail closed on every gated tool.
        Some(AutoClassifierDemote::NoneAvailable)
    }

    /// Settles the startup classifier picker once a model was picked: Auto
    /// was already on, and setting it again makes the session read the
    /// model the picker saved.
    pub(super) fn finish_permission_classifier_startup_selection(
        &mut self,
        selected: bool,
    ) -> anyhow::Result<()> {
        // `selected == false` means model resolve failed after confirm, not Esc.
        // Cancel/demote lives only in cancel_permission_classifier_model_prompt.
        if !selected {
            return Ok(());
        }
        self.pending_auto_classifier_demote = false;
        self.configure_daemon(rho_protocol::SessionChange::PermissionMode {
            mode: PermissionMode::Auto.into(),
        })?;
        self.set_status("permission mode: auto");
        Ok(())
    }

    /// `/permissions auto` with no classifier model: the daemon offers Auto
    /// only with one, so the person picks it first.
    pub(super) fn offer_auto_classifier_setup(&mut self) {
        if self.open_internal_agent_model_picker(
            PERMISSION_CLASSIFIER_AGENT_ID,
            InternalAgentModelPickerOrigin::PermissionModeCommand,
        ) {
            self.set_status(SELECT_CLASSIFIER_MODEL_STATUS);
        } else {
            self.set_status(
                "could not enable auto: no classifier model available; run /refresh-models",
            );
        }
    }

    /// Settles the `/permissions auto` classifier picker once a model was
    /// picked: turns Auto on, which makes the session read the model the
    /// picker saved, then offers the permission screen's model.
    pub(super) fn finish_permission_classifier_command_selection(
        &mut self,
        selected: bool,
    ) -> anyhow::Result<()> {
        if !selected {
            return Ok(());
        }
        self.configure_daemon(rho_protocol::SessionChange::PermissionMode {
            mode: PermissionMode::Auto.into(),
        })?;
        let picker =
            self.screen_model_picker(InternalAgentModelPickerOrigin::PermissionScreenSetup);
        self.input_ui.set_composer(ComposerMode::Picker(picker));
        // The session says whether it took Auto; mid-turn, the status says
        // the change waits for the turn's end.
        if !self.turn.is_provider_turn() {
            self.set_status("choose a screen model for Auto, or Esc to keep the current one");
        }
        Ok(())
    }

    /// Settles the screen picker `/permissions auto` offered: setting Auto
    /// again makes the session read the screen model the picker saved.
    pub(super) fn finish_permission_screen_setup(&mut self, selected: bool) -> anyhow::Result<()> {
        if !selected {
            return Ok(());
        }
        self.configure_daemon(rho_protocol::SessionChange::PermissionMode {
            mode: PermissionMode::Auto.into(),
        })
    }

    /// Dismisses a pending classifier prompt opened to enable Auto. A
    /// startup dismiss only marks a demote, which
    /// [`Self::reconcile_auto_classifier_gate`] applies on the next idle
    /// pass; a `/permissions auto` dismiss keeps the mode as it was.
    pub(super) fn cancel_permission_classifier_model_prompt(
        &mut self,
        restore_input: bool,
    ) -> bool {
        let origin = match self.internal_agent_model_target.as_ref() {
            Some(target) if target.id == PERMISSION_CLASSIFIER_AGENT_ID => target.origin,
            _ => return false,
        };
        match origin {
            InternalAgentModelPickerOrigin::PermissionModeStartup => {
                self.pending_auto_classifier_demote = true;
                self.set_status("");
            }
            InternalAgentModelPickerOrigin::PermissionModeCommand => self.set_status(format!(
                "permission mode stays {}: no classifier model selected",
                self.info.runtime.permission_mode.as_str()
            )),
            InternalAgentModelPickerOrigin::AgentsPicker
            | InternalAgentModelPickerOrigin::PermissionScreenSetup => return false,
        };
        self.internal_agent_model_target = None;
        if restore_input {
            self.input_ui.set_composer(ComposerMode::Input);
        }
        true
    }
}

#[cfg(test)]
#[path = "permission_mode_tests.rs"]
mod tests;
