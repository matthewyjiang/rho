use crate::tui::DefaultTerminal;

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
            ComposerMode::InlineChoice(modal) => {
                if let InlineChoicePending::ProviderForm(form) = &mut modal.pending {
                    if form.key(&mut modal.choice, key) {
                        return Ok(true);
                    }
                }
                modal.choice.handle_key(key)
            }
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
                    InlineChoicePending::Providers | InlineChoicePending::RetryProviders { .. } => {
                        self.tasks
                            .abort(|id| *id == super::background_tasks::TaskId::Providers);
                        if let Some(parent) = modal.parent_picker {
                            self.set_status_quiet(parent.title.clone());
                            self.input_ui.set_composer(ComposerMode::Picker(*parent));
                        } else {
                            self.dismiss_setup_screen();
                        }
                    }
                    InlineChoicePending::ConnectingProvider(_) => {
                        unreachable!("progress takes no actions")
                    }
                    InlineChoicePending::ProviderForm(form) => self.leave_provider_form(form),
                    InlineChoicePending::CredentialStore {
                        next: super::login::StoreChoiceNext::Form(form),
                    } => self.open_provider_form(form),
                    InlineChoicePending::SetupModel => self.choose_model_recovery("skip"),
                    InlineChoicePending::RefreshSetupSettings(_)
                    | InlineChoicePending::CredentialStore { .. } => {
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
                    InlineChoicePending::EnableExtension(_) => {
                        self.restore_choice_parent(modal.parent_picker);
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
                    InlineChoicePending::LowerPromptHistoryLimit { .. }
                    | InlineChoicePending::Machines(_)
                    | InlineChoicePending::SyncAnswer(_)
                    | InlineChoicePending::SyncStart(_)
                    | InlineChoicePending::SyncShareKept(_)
                    | InlineChoicePending::SyncStop(_) => {
                        self.restore_choice_parent_picker(modal.parent_picker);
                    }
                    InlineChoicePending::TrustHooks { hooks } => {
                        self.close_hooks_trust_question(hooks, modal.parent_picker);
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

    /// Whether the open choice is one a running turn doesn't hold up.
    fn choice_resolves_during_turn(&self) -> bool {
        matches!(
            self.input_ui.composer(),
            ComposerMode::InlineChoice(modal) if modal.pending.resolves_during_turn()
        )
    }

    /// Takes `key` for the open choice while a turn runs. Returns whether
    /// one that a turn doesn't hold up was open.
    pub(super) async fn handle_running_choice_key(
        &mut self,
        key: crossterm::event::KeyEvent,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<bool> {
        if !self.choice_resolves_during_turn() {
            return Ok(false);
        }
        self.handle_inline_choice_key(key, terminal).await
    }

    /// Confirms the open choice's focused option while a turn runs, as a
    /// double click does, unless the turn holds it up.
    pub(super) async fn confirm_running_choice(
        &mut self,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        if self.choice_resolves_during_turn() {
            let enter = crossterm::event::KeyCode::Enter.into();
            self.handle_inline_choice_key(enter, terminal).await?;
        }
        Ok(())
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
            InlineChoicePending::Providers | InlineChoicePending::ConnectingProvider(_) => {
                unreachable!("loading notice has no actions")
            }
            InlineChoicePending::RetryProviders { purpose, requested } => {
                if let Some(parent) = modal.parent_picker {
                    self.input_ui.set_composer(ComposerMode::Picker(*parent));
                }
                self.load_providers(purpose, requested)
            }
            InlineChoicePending::ProviderForm(form) => {
                self.provider_action(form, modal.choice, &value, terminal)
                    .await?
            }
            InlineChoicePending::SetupModel => self.choose_model_recovery(&value),
            InlineChoicePending::CredentialStore { next } => {
                // Resume login with its navigation context, so a subsequent
                // flow picker can attach to the original provider picker.
                if let Some(parent) = modal.parent_picker {
                    self.input_ui.set_composer(ComposerMode::Picker(*parent));
                }
                self.submit_credential_store_choice(modal.choice, next)
                    .await?;
                self.close_ended_setup_choice();
            }
            InlineChoicePending::RefreshSetupSettings(next) => {
                if let Some(parent) = modal.parent_picker {
                    self.input_ui.set_composer(ComposerMode::Picker(*parent));
                }
                self.continue_provider_login(next).await?;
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
            InlineChoicePending::EnableExtension(change) => match value.as_str() {
                "yes" => self.change_extension(change),
                "disable" => self.change_extension(change.revoke()),
                _ => {
                    self.restore_choice_parent(modal.parent_picker);
                }
            },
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
            InlineChoicePending::Machines(answers) => {
                self.submit_machines_choice(&value, modal.choice, answers, modal.parent_picker);
            }
            InlineChoicePending::SyncAnswer(setting) => {
                self.submit_sync_answer(&value, *setting, modal.parent_picker);
            }
            InlineChoicePending::SyncStart(shown) => self.turn_sync_on(shown, modal.parent_picker),
            InlineChoicePending::SyncShareKept(settles) => {
                self.submit_share_kept(&value, settles, modal.parent_picker);
            }
            InlineChoicePending::SyncStop(view) => {
                self.submit_sync_stop(&value, *view, modal.parent_picker);
            }
            InlineChoicePending::TrustHooks { hooks } => {
                self.submit_hooks_trust(&value, hooks, modal.parent_picker);
            }
            InlineChoicePending::SwitchModel(pending) => {
                self.confirm_model_switch(pending, modal.parent_picker)?;
            }
        }
        Ok(true)
    }
}
