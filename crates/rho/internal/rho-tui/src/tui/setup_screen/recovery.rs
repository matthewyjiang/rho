//! Only this sign-in's list can supply rows. A failed refresh leaves the
//! previous account's models on disk.
use super::{App, ComposerMode, NoticeTone, SetupStep, View};
use crate::tui::{
    background_tasks::{SessionOutput, TaskId},
    daemon_login::{selection, LoginModel},
    daemon_settings::SettingsNamespace,
    line_editor::LineEditor,
    model_picker::{self, ModelPickerScope},
    text_input::{TextInput, TextInputTarget},
    Entry, InlineChoice, InlineChoiceOption, InlineChoicePending,
};
use rho_protocol::{ModelListRefresh, ModelRef, ModelRefreshTarget, SettingKey};
use rho_providers::{
    model::{
        catalog::{self, LoginTarget},
        provider_models::{cached_provider_models, provider_models_are_fresh},
    },
    provider::{provider_descriptor, ProviderModelSource},
};

pub(in crate::tui) fn provider_name(target: &LoginTarget) -> &str {
    provider_descriptor(&target.provider).map_or(&target.provider, |p| p.display_name)
}

impl App {
    pub(in crate::tui) fn setup_login(&self) -> Option<&LoginTarget> {
        let View::Setup(screen) = self.window.focused() else {
            return None;
        };
        screen.login.as_deref()
    }

    /// Start on this provider even if another provider has pins or the
    /// session still advertises its old, signed-out current model.
    pub(in crate::tui) fn pick_login_models(&mut self, target: &LoginTarget) -> bool {
        let mut rows = catalog::available_models_for_auths(std::slice::from_ref(&target.auth));
        rows.retain(|row| row.provider == target.provider);
        if rows.is_empty() {
            return false;
        }
        let mut picker =
            model_picker::offered_model_picker(&self.info.runtime, rows, ModelPickerScope::All);
        // The provider is already above the list. Repeating a long endpoint
        // name in every row can hide the entire model ID on a narrow terminal.
        if self.setup_step().is_some() {
            for item in &mut picker.items {
                if let Some((_, id)) = item.value.split_once('/') {
                    item.label = id.to_owned();
                    item.search_terms.push(item.value.clone());
                }
                item.detail = None;
            }
            picker.title.clear();
        } else {
            picker.title = format!("Choose a model from {}", provider_name(target));
        }
        self.input_ui.set_composer(ComposerMode::Picker(picker));
        self.set_status_quiet("select model");
        true
    }

    pub(in crate::tui) fn setup_login_models(&mut self, target: LoginTarget, model: LoginModel) {
        let listed = matches!(model, LoginModel::Listed(_) | LoginModel::Choose)
            && self.pick_login_models(&target);
        if let View::Setup(screen) = self.window.focused_mut() {
            screen.step = SetupStep::ChooseModel;
            screen.notice = None;
            screen.login = Some(Box::new(target));
            if listed {
                screen.progress = Default::default();
            } else {
                screen.progress.recovery = Some(model);
            }
        }
        if !listed {
            self.show_model_recovery();
        }
    }

    pub(in crate::tui) fn show_model_recovery(&mut self) {
        let View::Setup(screen) = self.window.focused() else {
            return;
        };
        let Some(target) = &screen.login else { return };
        let reason = match screen.progress.recovery.as_ref() {
            Some(LoginModel::Ambiguous) => {
                "Can't tell if the list is for this sign-in. Try again to load its models.".into()
            }
            Some(LoginModel::Empty) => format!(
                "{} lists no models for this account.",
                provider_name(target)
            ),
            Some(LoginModel::Missing | LoginModel::Listed(_) | LoginModel::Choose) | None => {
                "Couldn't load the list of models.".into()
            }
        };
        let option = InlineChoiceOption::without_shortcut;
        let mut actions = vec![
            option("retry", "Try again"),
            option("provider", "Use another provider"),
        ];
        if self.can_enter_model(target) {
            actions.push(option("manual", "Enter a model name"));
        }
        actions.push(option("skip", "Skip for now"));
        let mut choice = InlineChoice::new(reason, "", actions).expect("setup always offers Skip");
        choice.escape_verb = Some(super::SETUP_ESCAPE_VERB);
        self.show_login_choice(choice, InlineChoicePending::SetupModel);
    }

    pub(super) fn cancel_setup_retry(&mut self) {
        self.tasks.abort(|id| *id == TaskId::SetupModels);
    }

    pub(in crate::tui) fn choose_model_recovery(&mut self, action: &str) {
        let Some(target) = self.setup_login() else {
            return;
        };
        match action {
            "retry" => {
                let only = ModelRefreshTarget {
                    provider: target.provider.clone(),
                    auth: target.auth.clone(),
                };
                let refresh = self.info.session.daemon.refresh_models(Some(only));
                self.tasks.spawn(TaskId::SetupModels, refresh, |result| {
                    let lists = match result {
                        Ok(Ok(response)) => response.lists,
                        _ => Vec::new(),
                    };
                    SessionOutput::SetupModels(lists).into()
                });
                self.show_login_choice(
                    InlineChoice::notice("Loading models…", ""),
                    InlineChoicePending::SetupModel,
                );
            }
            "provider" => {
                self.cancel_setup_retry();
                if let View::Setup(screen) = self.window.focused_mut() {
                    screen.step = SetupStep::SignIn;
                    screen.login = None;
                }
                self.open_setup_step(SetupStep::SignIn);
            }
            "manual" => {
                let label = format!("Model name for {}:", provider_name(target));
                self.input_ui
                    .set_composer(ComposerMode::TextInput(TextInput {
                        target: TextInputTarget::SetupModel(label),
                        editor: LineEditor::new(""),
                    }));
            }
            "skip" if self.tasks.contains(|id| *id == TaskId::SetupModels) => {
                self.cancel_setup_retry();
                self.show_model_recovery();
            }
            "skip" => {
                self.dismiss_setup_screen();
                if !self.daemon_session_names_model() {
                    let message = if self.daemon_setup_can_choose_model() {
                        "No model yet. Type /model to choose one."
                    } else {
                        "No model yet. Type /refresh-models, then /model."
                    };
                    self.insert_entry(&Entry::Notice(message.into()));
                    self.set_status_quiet("select model");
                }
            }
            _ => unreachable!("setup model actions"),
        }
    }

    pub(in crate::tui) fn finish_setup_retry(&mut self, lists: Vec<ModelListRefresh>) {
        let Some(target) = self.setup_login().cloned() else {
            return;
        };
        self.login_refreshes(&lists);
        self.model_lists_refreshed();
        let model = selection::after_login(&target, &lists, std::slice::from_ref(&target.auth));
        self.setup_login_models(target, model);
    }

    fn can_enter_model(&self, target: &LoginTarget) -> bool {
        let provider = &target.provider;
        let Some(descriptor) = provider_descriptor(provider) else {
            return false;
        };
        let key = SettingKey::new(rho_protocol::methods::CONVERSATION_MODEL);
        if !self.info.session.daemon.is_draft()
            || self.daemon_session_names_model()
            || self
                .daemon_settings
                .as_ref()
                .is_none_or(|s| s.value(SettingsNamespace::Agent, &key).is_some())
            || !descriptor.serves_chat()
            || descriptor.model_source != ProviderModelSource::CachedProviderModels
        {
            return false;
        }
        // Even stale rows can change which credential an ID uses. Check the
        // exact ID on submit, but never bypass a usable fresh list.
        if !cached_provider_models(provider).is_empty() {
            return !provider_models_are_fresh(provider);
        }
        rho_sessions::config::provider_auth_with_credentials(
            descriptor,
            /*preferred_auth*/ None,
            &self.available_auths,
        ) == target.auth
    }

    pub(in crate::tui) fn submit_setup_name(&mut self, value: String) {
        if value.is_empty()
            || value.starts_with('@')
            || value.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            self.note_in_setup(NoticeTone::Error, "Enter a model name with no spaces.");
            return;
        }
        self.refresh_available_auths();
        let Some(target) = self.setup_login() else {
            return;
        };
        if !self.can_enter_model(target)
            || rho_sessions::config::unchosen_auth(
                &target.provider,
                &value,
                /*ran_on*/ None,
                &self.available_auths,
            ) != Some(target.auth.as_str())
        {
            let message = "Can't enter a model name here. Load this provider's list, or use another provider.";
            self.note_in_setup(NoticeTone::Error, message);
            self.show_model_recovery();
            return;
        }
        let model = ModelRef {
            provider: target.provider.clone(),
            model: value,
        };
        self.finish_with_named_model(model);
    }

    /// Ends setup on a model the person named, once it may be used.
    pub(in crate::tui) fn finish_with_named_model(&mut self, model: ModelRef) {
        self.input_ui.set_composer(ComposerMode::Input);
        self.finish_setup_screen();
        self.save_setup_model(&model, Some("Model set. Name not checked.".into()));
    }
}
