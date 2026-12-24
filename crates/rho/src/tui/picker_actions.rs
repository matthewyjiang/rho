//! Feature execution for picker confirm, escape, and row-delete.
//!
//! Picker widget state lives in [`super::picker`]. This module is the one App
//! layer that matches [`PickerAction`] and calls owning features.

use crate::tui::DefaultTerminal;
use rho_providers::model::catalog;

use super::{
    config_row::ConfigRow,
    login_target::SignInTarget,
    model_picker,
    model_switch::{SwitchOutcome, SwitchTrigger},
    picker::{ConfigParentRow, DuringTurnSelect, PickerAction, PickerTurn},
    provider_picker,
    session_attach::AttachPhase,
    App, ComposerMode, Entry, UiPicker,
};

enum PickerCommit<'a> {
    Idle { terminal: &'a mut DefaultTerminal },
    DuringTurn,
}

impl PickerCommit<'_> {
    fn turn(&self) -> PickerTurn {
        match self {
            Self::Idle { .. } => PickerTurn::Idle,
            Self::DuringTurn => PickerTurn::DuringTurn,
        }
    }
}

impl App {
    pub(in crate::tui) async fn submit_picker_selection(
        &mut self,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        self.commit_picker(PickerCommit::Idle { terminal }).await
    }

    pub(in crate::tui) async fn submit_picker_selection_during_turn(
        &mut self,
    ) -> anyhow::Result<()> {
        self.commit_picker(PickerCommit::DuringTurn).await
    }

    async fn commit_picker(&mut self, mut commit: PickerCommit<'_>) -> anyhow::Result<()> {
        let turn = commit.turn();
        let Some((action, value)) = self.active_picker_selection() else {
            // Setup is its picker: a search without a match stays to be
            // edited rather than close it.
            if self.setup_step().is_some() {
                return Ok(());
            }
            self.input_ui.set_composer(ComposerMode::Input);
            self.set_status(match turn {
                PickerTurn::Idle => "ready",
                PickerTurn::DuringTurn => "running",
            });
            return Ok(());
        };

        // A model pick that hands off asks over the picker, which stays
        // open under the question, its `/config` page with it.
        if let PickerAction::SelectModel = action {
            return match self.select_daemon_model(&value, SwitchTrigger::Picker)? {
                Some(SwitchOutcome::Asked) => Ok(()),
                Some(SwitchOutcome::Sent | SwitchOutcome::Busy) | None => self.close_model_picker(),
            };
        }
        // A theme that does not load keeps the picker open. One that could
        // not be saved says so on the page it returns to.
        if let PickerAction::SelectTheme = action {
            if self.apply_theme(&value) {
                self.close_to_config_parent(&action)?;
                self.save_theme();
            }
            return Ok(());
        }

        let restore_parent = self.take_picker_parent_after_selection(&action);

        if let PickerTurn::DuringTurn = turn {
            match action.during_turn_select() {
                DuringTurnSelect::Unavailable(message) => {
                    if !action.keeps_composer_open(turn) {
                        self.input_ui.set_composer(ComposerMode::Input);
                    }
                    self.set_status(message);
                    return self
                        .restore_config_parent(restore_parent, /*preserve_status*/ false);
                }
                DuringTurnSelect::CloseOnly => {
                    if !action.keeps_composer_open(turn) {
                        self.input_ui.set_composer(ComposerMode::Input);
                    }
                    self.set_status("running");
                    return self
                        .restore_config_parent(restore_parent, /*preserve_status*/ false);
                }
                DuringTurnSelect::Apply => {}
            }
        }

        if !action.keeps_composer_open(turn) {
            self.input_ui.set_composer(ComposerMode::Input);
        }

        let result = self
            .execute_picker_action(action, &value, &mut commit)
            .await;
        if result.is_ok() {
            self.close_ended_setup_choice();
            let preserve_status = matches!(turn, PickerTurn::Idle);
            self.restore_config_parent(restore_parent, preserve_status)?;
        }
        result
    }

    async fn execute_picker_action(
        &mut self,
        action: PickerAction,
        value: &str,
        commit: &mut PickerCommit<'_>,
    ) -> anyhow::Result<()> {
        match action {
            // Taken by `commit_picker`, as it may ask over the picker.
            PickerAction::SelectModel => Ok(()),
            // Likewise, as it may stay open.
            PickerAction::SelectTheme => Ok(()),
            PickerAction::SelectInternalAgentModel => self.commit_internal_agent_model(value).await,
            PickerAction::LoginGroup => {
                let PickerCommit::Idle { terminal } = commit else {
                    unreachable!("login group commit is idle-only");
                };
                self.commit_login_group(value, terminal).await
            }
            PickerAction::LoginProvider => {
                let PickerCommit::Idle { terminal } = commit else {
                    unreachable!("login provider commit is idle-only");
                };
                self.start_sign_in(SignInTarget::parse(value), terminal)
                    .await
            }
            PickerAction::LoginFlow(target) => {
                let PickerCommit::Idle { terminal } = commit else {
                    unreachable!("login flow commit is idle-only");
                };
                self.submit_login_flow_selection(value, *target, terminal)
                    .await
            }
            PickerAction::BedrockLogin(step) => {
                let PickerCommit::Idle { terminal } = commit else {
                    unreachable!("bedrock login commit is idle-only");
                };
                self.submit_bedrock_selection(value, *step, terminal).await
            }
            PickerAction::LogoutProvider => self.start_sign_out(SignInTarget::parse(value)).await,
            PickerAction::InsertSkillCommand => {
                if matches!(commit.turn(), PickerTurn::Idle) {
                    self.input_ui.set_shell_mode(None);
                }
                let text = format!("${value} ");
                let cursor = text.chars().count();
                self.input_ui.set_text_and_cursor(text, cursor);
                self.input_ui.set_command_palette_dismissed(true);
                self.set_status("skill command inserted");
                Ok(())
            }
            PickerAction::RecallPrompt => {
                self.recall_searched_prompt(value);
                Ok(())
            }
            PickerAction::ResumeSession => {
                let PickerCommit::Idle { terminal } = commit else {
                    unreachable!("resume commit is idle-only");
                };
                self.submit_resume_selection(value, terminal).await
            }
            PickerAction::ManageSessions => {
                let PickerCommit::Idle { terminal } = commit else {
                    unreachable!("sessions commit is idle-only");
                };
                self.submit_sessions_selection(value, terminal).await
            }
            PickerAction::SelectTreeNode => {
                let PickerCommit::Idle { terminal } = commit else {
                    unreachable!("tree commit is idle-only");
                };
                self.submit_tree_selection(value, terminal).await
            }
            PickerAction::CopyOutput => {
                self.copy_text(value, std::time::Instant::now());
                Ok(())
            }
            PickerAction::SelectRewindCheckpoint => self.submit_rewind_preview(value),
            PickerAction::ConfirmRewindCheckpoint => {
                let PickerCommit::Idle { terminal } = commit else {
                    unreachable!("rewind confirm is idle-only");
                };
                self.submit_rewind_confirmation(value, terminal).await
            }
            PickerAction::Config => self.commit_daemon_config(value),
            PickerAction::ViewAgent => self.submit_view_agent_selection(value),
            PickerAction::EditAgent => {
                let PickerCommit::Idle { terminal } = commit else {
                    unreachable!("agent editor commit is idle-only");
                };
                self.submit_edit_agent_selection(value, terminal).await
            }
            PickerAction::Workflow => {
                let PickerCommit::Idle { terminal } = commit else {
                    unreachable!("workflow commit is idle-only");
                };
                self.submit_workflow_selection(value, terminal).await
            }
            PickerAction::AttachAgent => {
                let phase = match commit {
                    PickerCommit::Idle { terminal } => AttachPhase::Idle { terminal },
                    PickerCommit::DuringTurn => AttachPhase::DuringTurn,
                };
                self.submit_attach_selection(value, phase).await;
                Ok(())
            }
            PickerAction::Dismiss | PickerAction::ViewMcpServers | PickerAction::ViewDiff => Ok(()),
        }
    }

    async fn commit_internal_agent_model(&mut self, value: &str) -> anyhow::Result<()> {
        let Some(target) = self.internal_agent_model_target.clone() else {
            self.set_status("agent model selection expired");
            return Ok(());
        };
        let id = target.id.as_str();
        if id == crate::permission_classifier::DECISION_SCREEN_ID {
            let selected =
                self.commit_screen_model(model_picker::parse_internal_agent_model_row(value))?;
            return self.finish_internal_agent_model_flow(target, selected);
        }
        let selected = match model_picker::parse_internal_agent_model_row(value) {
            model_picker::InternalAgentModelRow::ClearOverride => {
                self.select_internal_agent_model(id, None)?;
                true
            }
            model_picker::InternalAgentModelRow::ClaudeCode { model } => {
                self.select_internal_agent_claude_model(id, model)?;
                true
            }
            // Only the permission screen's picker lists decision models.
            model_picker::InternalAgentModelRow::Decision { .. } => {
                self.set_status(format!("agent {id} cannot use a decision model"));
                false
            }
            model_picker::InternalAgentModelRow::RhoModel(reference) => {
                self.refresh_available_auths();
                let current = self.internal_agent_rho_model_or_conversation(id);
                match self.resolve_model_selection(&reference, &current.provider, &current.auth) {
                    Ok(selection) => {
                        self.select_internal_agent_model(id, Some(selection.selection))?;
                        true
                    }
                    Err(err) => {
                        self.insert_entry(&Entry::Error(err.to_string()));
                        self.set_status("agent model switch failed");
                        false
                    }
                }
            }
        };
        self.finish_internal_agent_model_flow(target, selected)
    }

    async fn commit_login_group(
        &mut self,
        value: &str,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        // A single-method group short-circuits to that method's value,
        // which may name the external runtime or new-host onboarding
        // rather than a group id.
        let value = match SignInTarget::parse(value) {
            SignInTarget::Provider(provider) => provider,
            target => return self.start_sign_in(target, terminal).await,
        };
        if value == rho_providers::provider::CliProxyApi::NAME {
            return self.start_login_for_provider(&value, terminal).await;
        }
        let Some(group) = catalog::login_group(&value) else {
            self.fail_sign_in(
                "login failed",
                format!("unsupported login provider group '{value}'"),
            );
            return Ok(());
        };
        match provider_picker::login_group_next(group) {
            provider_picker::LoginGroupNext::Provider(provider) => {
                self.start_login_for_provider(&provider, terminal).await
            }
            provider_picker::LoginGroupNext::MethodPicker(child) => {
                self.open_child_picker(*child);
                Ok(())
            }
        }
    }

    fn take_picker_parent_after_selection(
        &mut self,
        action: &PickerAction,
    ) -> Option<(UiPicker, String)> {
        let selected_value = config_parent_value(action.config_parent_row()?);
        match self.input_ui.composer_mut() {
            ComposerMode::Picker(picker) => {
                picker.take_parent().map(|parent| (parent, selected_value))
            }
            _ => None,
        }
    }

    /// Closes the model picker once its pick is made, back to the
    /// `/config` page it was opened from, if any.
    pub(super) fn close_model_picker(&mut self) -> anyhow::Result<()> {
        self.close_to_config_parent(&PickerAction::SelectModel)
    }

    /// Closes the picker of `action`, back to the `/config` page it was
    /// opened from, if any.
    fn close_to_config_parent(&mut self, action: &PickerAction) -> anyhow::Result<()> {
        let restore_parent = self.take_picker_parent_after_selection(action);
        self.input_ui.set_composer(ComposerMode::Input);
        let preserve_status = !self.is_provider_turn_ui();
        self.restore_config_parent(restore_parent, preserve_status)
    }

    fn restore_config_parent(
        &mut self,
        return_picker: Option<(UiPicker, String)>,
        preserve_status: bool,
    ) -> anyhow::Result<()> {
        let Some((picker, selected_value)) = return_picker else {
            return Ok(());
        };
        let feedback = preserve_status.then(|| self.status().to_string());
        let filter = picker.filter.clone();
        let mut parent = self.refreshed_config_page(picker);
        Self::restore_picker_position(&mut parent, &selected_value, filter);
        self.input_ui.set_composer(ComposerMode::Picker(parent));
        if let Some(feedback) = feedback.filter(|feedback| !feedback.is_empty()) {
            self.set_status(feedback);
        }
        Ok(())
    }

    pub(in crate::tui) fn apply_picker_row_delete(&mut self) -> anyhow::Result<()> {
        let Some((action, _)) = self.active_picker_selection() else {
            return Ok(());
        };
        match action {
            PickerAction::ResumeSession => self.prompt_delete_selected_session(),
            PickerAction::ManageSessions => self.prompt_delete_selected_sessions_item(),
            PickerAction::Workflow => self.prompt_delete_selected_workflow_item(),
            PickerAction::ViewAgent => self.prompt_delete_selected_agent(),
            PickerAction::SelectModel
            | PickerAction::SelectInternalAgentModel
            | PickerAction::LoginGroup
            | PickerAction::LoginProvider
            | PickerAction::LoginFlow(_)
            | PickerAction::BedrockLogin(_)
            | PickerAction::LogoutProvider
            | PickerAction::InsertSkillCommand
            | PickerAction::RecallPrompt
            | PickerAction::ViewMcpServers
            | PickerAction::SelectTreeNode
            | PickerAction::CopyOutput
            | PickerAction::SelectRewindCheckpoint
            | PickerAction::ConfirmRewindCheckpoint
            | PickerAction::Config
            | PickerAction::SelectTheme
            | PickerAction::EditAgent
            | PickerAction::AttachAgent
            | PickerAction::ViewDiff
            | PickerAction::Dismiss => Ok(()),
        }
    }

    pub(in crate::tui) fn handle_picker_escape(&mut self, running: bool) -> anyhow::Result<()> {
        let leaving_edit_agent = matches!(
            self.input_ui.composer(),
            ComposerMode::Picker(picker) if picker.is_edit_agent()
        );
        if leaving_edit_agent {
            return self.handle_edit_agent_escape();
        }

        let leaving_theme = matches!(
            self.input_ui.composer(),
            ComposerMode::Picker(picker) if picker.is_theme()
        );
        if leaving_theme {
            self.cancel_theme_preview();
        }

        let sessions_picker = matches!(
            self.input_ui.composer(),
            ComposerMode::Picker(picker) if picker.is_manage_sessions()
        );
        let internal_agent_model_picker = matches!(
            self.input_ui.composer(),
            ComposerMode::Picker(picker) if picker.is_internal_agent_model()
        );
        if self.pop_picker_level() {
            if sessions_picker {
                self.sessions_hub_state.navigate_back();
            }
            if internal_agent_model_picker
                && !self.cancel_permission_classifier_model_prompt(/*restore_input*/ false)
            {
                self.cancel_screen_model_prompt(/*restore_input*/ false);
            }
        } else {
            if sessions_picker {
                self.sessions_hub_state.clear();
            }
            self.input_ui.set_composer(ComposerMode::Input);
            if !self.cancel_permission_classifier_model_prompt(/*restore_input*/ true)
                && !self.cancel_screen_model_prompt(/*restore_input*/ true)
            {
                self.set_status(if running { "running" } else { "ready" });
            }
            // Escaping the setup picker leaves setup. Escaping a pending
            // login does not take this path; that restore is
            // `restore_after_cancelled_login()`.
            self.dismiss_setup_screen();
        }
        Ok(())
    }
}

/// The row of the `/config` root a child page returns to.
fn config_parent_value(row: ConfigParentRow) -> String {
    match row {
        ConfigParentRow::ConversationModel => ConfigRow::SessionModel,
        ConfigParentRow::Theme => ConfigRow::Theme,
    }
    .encode()
}
