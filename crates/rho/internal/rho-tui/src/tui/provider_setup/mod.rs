//! Load setup policy from the daemon on explicit entry to first run or `/login`.
mod actions;
mod form;
mod render;
use super::{
    background_tasks::{SessionOutput, TaskId},
    daemon_failure::ask_on,
    login_target::{self, LoginPlacement, SignInTarget},
    provider_picker::{self, LoginPurpose},
    App, ComposerMode, DefaultTerminal, InlineChoice, InlineChoicePending, PickerItem, UiPicker,
};
pub(super) use form::Form;
use rho_protocol::{
    methods::ProviderList, ClientEnvironment, ErrorCode, ProviderEntry, ProviderListParams,
    SetupMethod, SetupPurpose,
};

pub(super) enum SaveFailure {
    Refused(String),
    Unknown,
}

pub(super) struct Loaded {
    purpose: LoginPurpose,
    requested: Option<String>,
    result: anyhow::Result<Vec<ProviderEntry>>,
}

impl App {
    pub(super) fn load_providers(&mut self, purpose: LoginPurpose, requested: Option<String>) {
        self.tasks.abort(|id| *id == TaskId::Providers);
        self.provider_offers.clear();
        self.show_login_choice(
            InlineChoice::notice("Connecting…", ""),
            InlineChoicePending::Providers,
        );
        let link = self.info.session.daemon.connected_link();
        self.tasks.spawn(
            TaskId::Providers,
            async move {
                let link = link.await?;
                let params = ProviderListParams::for_setup(ClientEnvironment::of_this_process());
                match ask_on::<ProviderList>(&link, &params).await {
                    Ok(response) => Ok(response.providers),
                    Err(error) if error.error_code() == Some(ErrorCode::MethodNotFound) => {
                        Ok(Vec::new())
                    }
                    Err(error) => Err(error.into()),
                }
            },
            move |result| {
                SessionOutput::Providers(Loaded {
                    purpose,
                    requested,
                    result: result.unwrap_or_else(|e| Err(e.into())),
                })
                .into()
            },
        );
    }

    pub(super) async fn providers_loaded(
        &mut self,
        loaded: Loaded,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        if !matches!(self.input_ui.composer(), ComposerMode::InlineChoice(modal) if matches!(modal.pending, InlineChoicePending::Providers))
        {
            return Ok(());
        }
        let entries = match loaded.result {
            Ok(entries) => entries,
            Err(error) => {
                self.fail_sign_in("login failed", error.to_string());
                self.show_login_choice(
                    InlineChoice::new(
                        "Select provider to login",
                        "",
                        vec![super::InlineChoiceOption::without_shortcut(
                            "retry",
                            "Try again",
                        )],
                    )?,
                    InlineChoicePending::RetryProviders {
                        purpose: loaded.purpose,
                        requested: loaded.requested,
                    },
                );
                return Ok(());
            }
        };
        if !entries.iter().any(|entry| entry.setup.is_some()) {
            if let Some(value) = loaded.requested {
                return self
                    .start_sign_in(SignInTarget::parse(&value), terminal)
                    .await;
            }
            self.input_ui
                .set_composer(ComposerMode::Picker(provider_picker::login_group_picker(
                    loaded.purpose,
                )));
            return Ok(());
        }
        self.provider_offers = entries;
        if let Some(value) = loaded.requested {
            if let Some(method) = self.setup_method(&value) {
                return self.select_setup_method(method, terminal).await;
            }
            if self.open_setup_methods(&value, terminal).await? {
                return Ok(());
            }
            return self
                .start_sign_in(SignInTarget::parse(&value), terminal)
                .await;
        }
        let mut items = self
            .provider_offers
            .iter()
            .filter_map(|entry| {
                let offer = entry.setup.as_ref()?;
                if loaded.purpose == LoginPurpose::RhoModels
                    && offer.purpose == SetupPurpose::Decision
                {
                    return None;
                }
                let mut item = PickerItem::new(entry.name.clone(), entry.id.clone());
                item.search_terms = provider_picker::login_group_search_terms(
                    &entry.id,
                    offer
                        .methods
                        .iter()
                        .filter_map(|method| method.auth.as_deref()),
                );
                for method in &offer.methods {
                    let generic = method
                        .auth
                        .as_deref()
                        .and_then(rho_providers::model::catalog::generic_login_method_prompt);
                    if !generic.is_some_and(|prompt| prompt.eq_ignore_ascii_case(&method.label)) {
                        item.search_terms.push(method.label.clone());
                    }
                    item.search_terms.extend(method.provider.iter().cloned());
                    for field in &method.fields {
                        if let rho_protocol::SetupInput::Choice { options, .. } = &field.input {
                            item.search_terms
                                .extend(options.iter().map(|o| o.label.clone()));
                        }
                    }
                }
                Some(item)
            })
            .collect::<Vec<_>>();
        if loaded.purpose == LoginPurpose::AnySignIn {
            items.extend(
                login_target::external_login_methods()
                    .into_iter()
                    .filter(|m| m.placement == LoginPlacement::OwnRow)
                    .map(provider_picker::external_login_picker_item),
            );
        }
        super::sort_items_by_ascii_label(&mut items);
        self.input_ui
            .set_composer(ComposerMode::Picker(UiPicker::login_group(
                "Select provider to login",
                items,
            )));
        self.set_status("select provider to login");
        Ok(())
    }

    pub(super) fn setup_method(&self, value: &str) -> Option<SetupMethod> {
        let methods = || {
            self.provider_offers
                .iter()
                .filter_map(|entry| entry.setup.as_ref())
                .flat_map(|offer| &offer.methods)
        };
        if let Some(method) =
            methods().find(|m| m.target.id == value || m.auth.as_deref() == Some(value))
        {
            return Some(method.clone());
        }
        let mut matching = methods().filter(|m| m.provider.as_deref() == Some(value));
        let first = matching.next()?;
        matching.next().is_none().then(|| first.clone())
    }

    pub(super) async fn open_setup_methods(
        &mut self,
        value: &str,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<bool> {
        let Some(entry) = self.provider_offers.iter().find(|entry| entry.id == value) else {
            return Ok(false);
        };
        let Some(offer) = entry.setup.as_ref() else {
            return Ok(false);
        };
        if !matches!(
            offer.purpose,
            SetupPurpose::Conversation | SetupPurpose::Decision
        ) {
            self.fail_sign_in(
                "login failed",
                "Update Rho to use this sign-in method.".into(),
            );
            return Ok(true);
        }
        let mut items = offer
            .methods
            .iter()
            .map(|method| {
                let mut item = PickerItem::new(method.label.clone(), method.target.id.clone());
                if let Some(login) = method
                    .auth
                    .as_deref()
                    .and_then(rho_providers::model::catalog::login_target_for_auth)
                {
                    item.search_terms.push(login.label);
                }
                item
            })
            .collect::<Vec<_>>();
        items.extend(
            provider_picker::runtime_methods(value)
                .map(provider_picker::external_login_picker_item),
        );
        if items.len() == 1 && offer.methods.len() == 1 {
            self.select_setup_method(offer.methods[0].clone(), terminal)
                .await?;
        } else {
            let picker =
                UiPicker::login_provider(format!("Select {} login method", entry.name), items);
            if matches!(self.input_ui.composer(), ComposerMode::Picker(_)) {
                self.open_child_picker(picker);
            } else {
                self.set_status_quiet(picker.title.clone());
                self.input_ui.set_composer(ComposerMode::Picker(picker));
            }
        }
        Ok(true)
    }
}
