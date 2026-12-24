use crate::tui::DefaultTerminal;

use super::sessions_hub_tasks::SessionsDelete;
use super::{app_state::PointerAction, composer_pointer::ChoiceClick, config_row::ConfigRow};
use super::{App, ComposerMode, InlineChoiceKeyOutcome, InlineChoicePending};

impl App {
    pub(super) async fn handle_inline_choice_key(
        &mut self,
        key: crossterm::event::KeyEvent,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<bool> {
        if self.retarget_model_switch(key)? {
            return Ok(true);
        }
        let outcome = match self.input_ui.composer_mut() {
            ComposerMode::InlineChoice(modal) => modal.choice.handle_key(key),
            _ => return Ok(false),
        };

        match outcome {
            InlineChoiceKeyOutcome::Selected(value) => {
                if !self.resolve_inline_choice(value, terminal).await? {
                    return Ok(true);
                }
            }
            InlineChoiceKeyOutcome::Cancelled => {
                let ComposerMode::InlineChoice(modal) = self.input_ui.take_composer() else {
                    unreachable!("inline choice checked above");
                };
                match modal.pending {
                    InlineChoicePending::ProxyApi(_)
                    | InlineChoicePending::CredentialStore { .. }
                    | InlineChoicePending::BedrockLogin(_) => {
                        if let Some(parent) = modal.parent_picker {
                            self.set_status_quiet(parent.title.clone());
                            self.input_ui.set_composer(ComposerMode::Picker(*parent));
                        } else {
                            self.restore_after_cancelled_login();
                        }
                    }
                    InlineChoicePending::ClaudeCodeLogin
                    | InlineChoicePending::ClaudeCodeRelogin => {
                        self.restore_after_cancelled_login();
                    }
                    InlineChoicePending::ClaudeCodeLogout => {
                        self.set_status(self.busy_status_label());
                    }
                    InlineChoicePending::DeleteSession { .. }
                    | InlineChoicePending::DeleteDirectorySessions { .. }
                    | InlineChoicePending::CleanupMissingSessionDirectories { .. } => {
                        self.restore_session_choice_parent(modal.parent_picker);
                    }
                    InlineChoicePending::DeleteAgent(_) => {
                        self.restore_agent_delete_parent(modal.parent_picker);
                    }
                    InlineChoicePending::DeleteWorkflowPlan { .. }
                    | InlineChoicePending::DeleteWorkflowRun { .. } => {
                        self.open_workflow_hub_or_report();
                    }
                    InlineChoicePending::ClearPromptHistory => {
                        self.reopen_config_root(&ConfigRow::ClearPromptHistory.encode());
                    }
                    InlineChoicePending::LowerPromptHistoryLimit { .. } => {
                        self.restore_choice_parent_picker(modal.parent_picker);
                    }
                    InlineChoicePending::SwitchModel(pending) => {
                        self.cancel_model_switch(pending, modal.parent_picker)?;
                    }
                }
            }
            InlineChoiceKeyOutcome::Handled => {}
        }
        self.input_ui.clear_paste_burst();
        self.ctrl_c_streak = 0;
        Ok(true)
    }

    /// A click focuses an available option. A double click also asks the idle
    /// loop to confirm it like Enter, since [`Self::resolve_inline_choice`]
    /// needs the terminal the pointer handler does not have.
    pub(super) fn click_inline_choice(&mut self, index: usize, click: ChoiceClick) {
        let ComposerMode::InlineChoice(modal) = self.input_ui.composer_mut() else {
            return;
        };
        if !modal.choice.focus_option(index) {
            return;
        }
        match click {
            ChoiceClick::Single => {}
            ChoiceClick::Double => self
                .input_ui
                .request_pointer_action(PointerAction::ConfirmInlineChoice),
        }
    }

    /// Confirms the open inline choice with `value`, as Enter does, then
    /// closes it and runs its pending action. Keys and pointer double clicks
    /// share this. `false` when nothing resolved: no inline choice is open.
    pub(super) async fn resolve_inline_choice(
        &mut self,
        value: String,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<bool> {
        if !matches!(self.input_ui.composer(), ComposerMode::InlineChoice(_)) {
            return Ok(false);
        }
        let ComposerMode::InlineChoice(modal) = self.input_ui.take_composer() else {
            unreachable!("inline choice checked above");
        };
        match modal.pending {
            InlineChoicePending::ProxyApi(setup) => self.select_proxy_api(*setup, &value),
            InlineChoicePending::BedrockLogin(login) => {
                let (host, target) = *login;
                self.confirm_bedrock_login(host, target, terminal).await?;
            }
            InlineChoicePending::CredentialStore { next } => {
                // Resume login with its navigation context, so a subsequent
                // flow picker can attach to the original provider picker.
                if let Some(parent) = modal.parent_picker {
                    self.input_ui.set_composer(ComposerMode::Picker(*parent));
                }
                self.submit_credential_store_choice(modal.choice, next, terminal)
                    .await?;
                self.close_ended_setup_choice();
            }
            InlineChoicePending::ClaudeCodeLogin => {
                self.submit_claude_code_login_choice(modal.choice, terminal)
                    .await?;
            }
            InlineChoicePending::ClaudeCodeRelogin => {
                self.submit_claude_code_relogin_choice(modal.choice, terminal)
                    .await?;
            }
            InlineChoicePending::ClaudeCodeLogout => {
                self.submit_claude_code_logout_choice(modal.choice).await?;
            }
            InlineChoicePending::DeleteSession { target } => {
                self.submit_sessions_delete_choice(
                    &value,
                    SessionsDelete::One(target),
                    modal.parent_picker,
                );
            }
            InlineChoicePending::DeleteDirectorySessions { cwd, targets } => {
                self.submit_sessions_delete_choice(
                    &value,
                    SessionsDelete::Directory { cwd, targets },
                    modal.parent_picker,
                );
            }
            InlineChoicePending::CleanupMissingSessionDirectories { targets } => {
                self.submit_sessions_delete_choice(
                    &value,
                    SessionsDelete::CleanupMissing(targets),
                    modal.parent_picker,
                );
            }
            InlineChoicePending::DeleteAgent(target) => {
                self.submit_delete_agent_choice(&value, target, modal.parent_picker);
            }
            InlineChoicePending::DeleteWorkflowPlan { plan_id } => {
                self.submit_delete_workflow_plan_choice(&value, &plan_id)?;
            }
            InlineChoicePending::DeleteWorkflowRun { run_id } => {
                self.submit_delete_workflow_run_choice(&value, &run_id)?;
            }
            InlineChoicePending::ClearPromptHistory => {
                self.submit_clear_prompt_history_choice(&value)?;
            }
            InlineChoicePending::LowerPromptHistoryLimit { change } => {
                self.submit_lower_prompt_history_limit(&value, change, modal.parent_picker);
            }
            InlineChoicePending::SwitchModel(pending) => {
                self.confirm_model_switch(pending, modal.parent_picker)?;
            }
        }
        Ok(true)
    }
}
