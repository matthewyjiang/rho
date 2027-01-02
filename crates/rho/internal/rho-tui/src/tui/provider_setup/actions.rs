use super::{form::Form, SaveFailure};
use crate::tui::{
    background_tasks::{SessionOutput, TaskId},
    daemon_failure::ask_on,
    daemon_login::LoginModelLists,
    line_editor::LineEditor,
    login::StoreChoiceNext,
    App, ComposerMode, DefaultTerminal, InlineChoice, InlineChoicePending,
};
use rho_protocol::{
    methods::ProviderSetup, ModelListKind, ModelListRefresh, ModelRefreshOutcome,
    ProviderSetupResponse, SetupInput, SetupKey, SetupKind, SetupMethod,
};
use rho_providers::{
    model::catalog::{self, LoginTarget},
    provider::KEYLESS_AUTH,
};

impl App {
    pub(in crate::tui) async fn select_setup_method(
        &mut self,
        method: SetupMethod,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        if !matches!(method.kind, SetupKind::Form | SetupKind::Login)
            || method.fields.iter().any(|f| {
                !matches!(
                    f.input,
                    SetupInput::Text { .. }
                        | SetupInput::Address { .. }
                        | SetupInput::Region { .. }
                        | SetupInput::Choice { .. }
                        | SetupInput::Key { .. }
                )
            })
        {
            self.fail_sign_in(
                "login failed",
                "Update Rho to use this sign-in method.".into(),
            );
            return Ok(());
        }
        let login = method.kind == SetupKind::Login && method.fields.is_empty();
        if (login
            || method
                .fields
                .iter()
                .any(|field| field.required && matches!(field.input, SetupInput::Key { .. })))
            && self.begin_store_choice_if_needed(StoreChoiceNext::Setup(method.target.id.clone()))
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
        let title = if method.target.saved.contains_key("api") || method.provider.is_none() {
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
        let link = self.info.session.daemon.connected_link().await?;
        let params = rho_protocol::ProviderListParams::for_setup(
            rho_protocol::ClientEnvironment::of_this_process(),
        );
        let entries = ask_on::<rho_protocol::methods::ProviderList>(&link, &params)
            .await?
            .providers;
        self.provider_offers = entries;
        if let Some(method) = self
            .setup_method(&form.method.target.id)
            .filter(|m| m.target.saved == form.method.target.saved)
        {
            form.method = method;
            let mut choice = form.choice();
            choice.focus_option(choice.options.len() - 1);
            self.show_login_choice(choice, InlineChoicePending::ProviderForm(form));
        } else {
            self.fail_sign_in(
                "login failed",
                "Settings changed elsewhere. Reopen to review before saving.".into(),
            );
        }
        Ok(())
    }

    fn open_provider_form(&mut self, form: Box<Form>) {
        self.show_login_choice(form.choice(), InlineChoicePending::ProviderForm(form));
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
                if let Some(existing) = self.setup_method(name).filter(|method| {
                    method.provider.as_deref() == Some(name)
                        && method.target.saved.contains_key("api")
                }) {
                    return self.select_setup_method(existing, terminal).await;
                }
            }
        }
        if value == "clear" {
            form.clear = true;
            form.secret = LineEditor::new("");
            choice = form.choice();
            choice.focus_option(choice.options.len() - 1);
        } else if value == "name" {
            choice.focus_option(1);
        } else if submit {
            let params = form.params();
            if params.key.as_ref().is_some_and(|key| !key.is_empty())
                && self.begin_store_choice_if_needed(StoreChoiceNext::Form(form.clone()))
            {
                return Ok(());
            }
            if form.method.kind == SetupKind::Login {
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
        if !matches!(self.input_ui.composer(),ComposerMode::InlineChoice(modal) if matches!(modal.pending,InlineChoicePending::ConnectingProvider(_)))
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
            Ok(ProviderSetupResponse::Invalid { field, message }) => {
                form.error = Some((field, message));
            }
            Ok(ProviderSetupResponse::Manual { .. }) => {
                form.error = None;
                form.manual = Some(LineEditor::new(""));
            }
            Ok(ProviderSetupResponse::Connected { provider, models }) => {
                let config = self.info.services.config_repository.load()?;
                config.providers.activate()?;
                let mut target = LoginTarget {
                    label: form.title.clone(),
                    provider: provider.clone(),
                    auth: form
                        .method
                        .auth
                        .clone()
                        .or_else(|| {
                            catalog::login_target_for_provider(&provider).map(|target| target.auth)
                        })
                        .unwrap_or_else(|| KEYLESS_AUTH.into()),
                };
                if rho_providers::provider::provider_descriptor(&provider)
                    .is_some_and(|d| d.has_none_auth())
                    && form.secret.value.is_empty()
                    && (form.clear || form.moved() || form.method.target.key == SetupKey::None)
                {
                    target.auth = KEYLESS_AUTH.into();
                }
                let lists = LoginModelLists::Selected(vec![ModelListRefresh {
                    provider: provider.clone(),
                    list: ModelListKind::Chat,
                    outcome: ModelRefreshOutcome::Refreshed {
                        models: models.len().try_into().unwrap_or(u32::MAX),
                    },
                }]);
                if self.is_proxy_profile(&provider) {
                    return self
                        .finish_proxy_login(
                            target,
                            lists,
                            form.editors["address"].value.trim().to_owned(),
                            terminal,
                        )
                        .await;
                }
                return self.finish_daemon_login(target, lists, terminal).await;
            }
            Ok(ProviderSetupResponse::Unchecked { model }) => {
                self.info
                    .services
                    .config_repository
                    .load()?
                    .providers
                    .activate()?;
                let target = LoginTarget {
                    provider: model.provider.clone(),
                    auth: form
                        .method
                        .auth
                        .clone()
                        .or_else(|| {
                            catalog::login_target_for_provider(&model.provider)
                                .map(|target| target.auth)
                        })
                        .unwrap_or_else(|| KEYLESS_AUTH.into()),
                    label: form.title.clone(),
                };
                self.finish_daemon_login(target, LoginModelLists::Unchecked(vec![]), terminal)
                    .await?;
                if self.setup_step().is_some() {
                    self.submit_setup_name(model.model);
                }
                return Ok(());
            }
            Err(SaveFailure::Refused(message)) => form.error = Some((None, message)),
            Err(SaveFailure::Unknown) => {
                self.fail_sign_in("login failed", "Connection lost while saving; it may still have saved. Check settings before trying again.".into());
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
