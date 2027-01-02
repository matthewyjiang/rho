use super::{form::Form, SaveFailure, SetupFailure};
use crate::tui::{
    background_tasks::{SessionOutput, TaskId},
    daemon_failure::ask_on,
    daemon_login::LoginModelLists,
    line_editor::LineEditor,
    login::StoreChoiceNext,
    App, ComposerMode, DefaultTerminal, InlineChoice, InlineChoicePending,
};
use rho_protocol::{
    methods::ProviderSetup, LoginFlow, ModelListKind, ModelListRefresh, ModelRef,
    ModelRefreshOutcome, ProviderSetupResponse, SetupInput, SetupKey, SetupKeyScope, SetupKind,
    SetupMethod,
};
use rho_providers::{
    auth::browser::BrowserAvailability,
    model::catalog::{self, LoginTarget},
};
use zeroize::Zeroize;

/// What the config holds for a method, by field.
fn saved(method: &SetupMethod) -> Vec<Option<&str>> {
    method
        .fields
        .iter()
        .map(|field| field.input.default_value())
        .collect()
}

impl App {
    pub(in crate::tui) async fn select_setup_method(
        &mut self,
        method: SetupMethod,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        if method.key().is_some_and(|key| {
            key.state == SetupKey::Unknown || key.scope == SetupKeyScope::Unknown
        }) || !matches!(method.kind, SetupKind::Form | SetupKind::Login)
            || method.fields.iter().any(|f| {
                !matches!(
                    f.input,
                    SetupInput::Text { .. }
                        | SetupInput::Address { .. }
                        | SetupInput::Region { .. }
                        | SetupInput::Choice { .. }
                        | SetupInput::Key(_)
                )
            })
        {
            self.report_setup_failure(SetupFailure::Unsupported);
            return Ok(());
        }
        let login = method.kind == SetupKind::Login && method.fields.is_empty();
        let needs_key = method.fields.iter().any(|field| {
            field.required
                && matches!(&field.input, SetupInput::Key(key) if key.state != SetupKey::Environment)
        });
        if (login || needs_key)
            && self.begin_store_choice_if_needed(StoreChoiceNext::Setup(method.id.clone()))
        {
            return Ok(());
        }
        if login {
            if let Some(target) = method
                .auth
                .as_deref()
                .and_then(catalog::login_target_for_auth)
            {
                return self.start_login_for_target(target, terminal).await;
            }
        }
        let title = if method.edit || method.provider.is_none() {
            method.label.clone()
        } else {
            self.provider_offers
                .iter()
                .find(|entry| {
                    entry
                        .setup
                        .as_ref()
                        .is_some_and(|offer| offer.methods.contains(&method))
                })
                .map_or_else(|| method.label.clone(), |entry| entry.name.clone())
        };
        self.open_provider_form(Box::new(Form::new(method, title)));
        Ok(())
    }

    pub(in crate::tui) async fn resume_provider_form(
        &mut self,
        mut form: Box<Form>,
    ) -> anyhow::Result<()> {
        self.provider_offers = match self.fetch_provider_offers().await {
            Ok(entries) => entries,
            Err(failure) => {
                self.report_setup_failure(failure);
                self.retry_provider_read("Select provider to login", StoreChoiceNext::Form(form))?;
                return Ok(());
            }
        };
        if let Some(method) = self
            .setup_method(&form.method.id)
            .filter(|method| saved(method) == saved(&form.method))
        {
            form.method = method;
            let mut choice = form.choice();
            choice.focus_option(choice.options.len() - 1);
            self.show_login_choice(choice, InlineChoicePending::ProviderForm(form));
        } else {
            self.report_setup_failure(SetupFailure::Changed);
        }
        Ok(())
    }

    pub(in crate::tui) fn open_provider_form(&mut self, mut form: Box<Form>) {
        match self.input_ui.take_composer() {
            ComposerMode::Picker(picker) => form.parent = Some(Box::new(picker)),
            composer => self.input_ui.set_composer(composer),
        }
        self.show_login_choice(form.choice(), InlineChoicePending::ProviderForm(form));
    }

    /// Esc on the form: back to the picker it was opened from, if any.
    pub(in crate::tui) fn leave_provider_form(&mut self, mut form: Box<Form>) {
        match form.parent.take() {
            Some(picker) => {
                self.set_status_quiet(picker.title.clone());
                self.input_ui.set_composer(ComposerMode::Picker(*picker));
            }
            None => self.restore_after_cancelled_login(),
        }
    }

    pub(in crate::tui) async fn provider_action(
        &mut self,
        mut form: Box<Form>,
        mut choice: InlineChoice,
        value: &str,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        let submit = matches!(value, "save" | "model") || form.secret_field(value);
        if value == "name" || submit {
            if let Some(name) = form.editors.get("name") {
                let name = name.value.trim();
                if let Some(existing) = self
                    .setup_method(name)
                    .filter(|method| method.provider.as_deref() == Some(name) && method.edit)
                {
                    return self.select_setup_method(existing, terminal).await;
                }
            }
        }
        if value == "clear" {
            form.clear = true;
            form.secret.value.zeroize();
            form.secret = LineEditor::new("");
            choice = form.choice();
            choice.focus_option(choice.options.len() - 1);
        } else if submit {
            if form.needs_store_check()
                && self.begin_store_choice_if_needed(StoreChoiceNext::Form(form.clone()))
            {
                return Ok(());
            }
            let mut params = form.params();
            if form.method.kind == SetupKind::Login {
                params.flow = Some(match BrowserAvailability::from_process() {
                    BrowserAvailability::Graphical => LoginFlow::Browser,
                    BrowserAvailability::Headless => LoginFlow::DeviceCode,
                });
                let target = LoginTarget {
                    provider: form.method.provider.clone().unwrap_or_default(),
                    auth: form.method.auth.clone().unwrap_or_default(),
                    label: form.title.clone(),
                };
                return self.start_setup_login(target, params, terminal).await;
            }
            self.show_login_choice(
                InlineChoice::progress(if form.manual.is_some() {
                    "Saving model…"
                } else {
                    "Connecting…"
                }),
                InlineChoicePending::ConnectingProvider(form),
            );
            let link = self.info.session.daemon.connected_link();
            self.tasks.spawn(
                TaskId::ConnectProvider,
                async move {
                    let link = link
                        .await
                        .map_err(|error| SaveFailure::Refused(error.to_string()))?;
                    ask_on::<ProviderSetup>(&link, &params)
                        .await
                        .map_err(|error| {
                            if error.may_have_applied() {
                                SaveFailure::Unknown
                            } else {
                                SaveFailure::Refused(error.brief())
                            }
                        })
                },
                |result| {
                    SessionOutput::ConnectedProvider(result.unwrap_or(Err(SaveFailure::Unknown)))
                        .into()
                },
            );
            return Ok(());
        } else if let Some(index) = choice
            .options
            .iter()
            .position(|option| option.value == value)
        {
            choice.focus_option(index + 1);
        }
        self.show_login_choice(choice, InlineChoicePending::ProviderForm(form));
        Ok(())
    }

    pub(in crate::tui) async fn provider_connected(
        &mut self,
        result: Result<ProviderSetupResponse, SaveFailure>,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        if !matches!(self.input_ui.composer(), ComposerMode::InlineChoice(modal) if matches!(modal.pending, InlineChoicePending::ConnectingProvider(_)))
        {
            return Ok(());
        }
        let ComposerMode::InlineChoice(modal) = self.input_ui.take_composer() else {
            unreachable!()
        };
        let InlineChoicePending::ConnectingProvider(mut form) = modal.pending else {
            unreachable!()
        };
        match result {
            Ok(ProviderSetupResponse::Invalid { field, message, .. }) => {
                let field = field.filter(|id| {
                    form.field(id).is_some() || (form.manual.is_some() && id == "model")
                });
                if field.as_deref() != Some("model") {
                    form.manual = None;
                }
                form.error = Some((field, message));
            }
            Ok(ProviderSetupResponse::Manual { reason, .. }) => {
                form.error = None;
                form.manual = Some((LineEditor::new(""), reason));
            }
            Ok(ProviderSetupResponse::Connected(connected)) => {
                let config = self.info.services.config_repository.load()?;
                config.providers.activate()?;
                let target = LoginTarget {
                    provider: connected.provider,
                    auth: connected.auth,
                    label: form.title.clone(),
                };
                if let Some(model) = connected.model {
                    let model = ModelRef {
                        provider: target.provider.clone(),
                        model,
                    };
                    self.finish_daemon_login(target, LoginModelLists::Unchecked(vec![]), terminal)
                        .await?;
                    if self.setup_step().is_some() {
                        self.finish_with_named_model(model);
                    }
                    return Ok(());
                }
                let refreshed = vec![ModelListRefresh {
                    provider: target.provider.clone(),
                    list: ModelListKind::Chat,
                    outcome: ModelRefreshOutcome::Refreshed {
                        models: connected.models.len().try_into().unwrap_or(u32::MAX),
                    },
                }];
                let lists = if connected.checked {
                    LoginModelLists::Selected(refreshed)
                } else {
                    LoginModelLists::Unchecked(refreshed)
                };
                if self.is_proxy_profile(&target.provider) {
                    let address = form.editors["address"].value.trim().to_owned();
                    return self
                        .finish_proxy_login(target, lists, address, terminal)
                        .await;
                }
                return self.finish_daemon_login(target, lists, terminal).await;
            }
            Err(SaveFailure::Refused(message)) => form.error = Some((None, message)),
            Err(SaveFailure::Unknown) => {
                self.report_setup_failure(SetupFailure::Unconfirmed);
                if let Some(step) = self.setup_step() {
                    self.open_setup_step(step);
                }
                return Ok(());
            }
            _ => form.error = Some((None, "Update Rho to use this sign-in method.".into())),
        }

        self.open_provider_form(form);
        Ok(())
    }
}
