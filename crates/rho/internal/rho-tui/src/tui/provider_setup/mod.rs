//! Load setup policy from the daemon on explicit entry to first run or `/login`.
mod actions;
mod form;
mod render;
use super::{
    background_tasks::{SessionOutput, TaskId},
    daemon_failure::ask_on,
    login_target,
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

pub(super) enum SetupFailure {
    Changed,
    Unconfirmed,
    Unsupported,
    Catalog,
    /// The daemon predates `setup` in `rho/provider/list`.
    OldDaemon,
}

pub(super) struct Loaded {
    purpose: LoginPurpose,
    requested: Option<String>,
    result: Result<Vec<ProviderEntry>, SetupFailure>,
}

impl App {
    pub(super) fn report_setup_failure(&mut self, failure: SetupFailure) {
        let (notice, transcript) = match failure {
            SetupFailure::Changed => (
                "Settings changed elsewhere. Reopen to review before saving.",
                "could not save provider settings: settings changed elsewhere; reopen to review before saving",
            ),
            SetupFailure::Unconfirmed => (
                "Connection lost while saving; it may still have saved. Check settings before trying again.",
                "could not confirm provider settings: connection lost while saving; it may still have saved, so check settings before trying again",
            ),
            SetupFailure::Unsupported => (
                "Update Rho to use this sign-in method.",
                "could not start sign-in: update Rho to use this sign-in method",
            ),
            SetupFailure::Catalog => (
                "Couldn't load providers. Try again.",
                "could not load providers: Rho did not return the list; try again",
            ),
            SetupFailure::OldDaemon => (
                "Rho is still running an older version. Run rho daemon restart, then try again.",
                "could not load providers: Rho is still running an older version; run rho daemon restart, then try again",
            ),
        };
        self.note_in_setup(super::setup_screen::NoticeTone::Error, notice);
        self.insert_entry(&super::Entry::Error(transcript.into()));
        self.set_status("login failed");
    }

    fn fetch_provider_offers(
        &self,
    ) -> impl std::future::Future<Output = Result<Vec<ProviderEntry>, SetupFailure>> + use<> {
        let link = self.info.session.daemon.connected_link();
        async move {
            let link = link.await.map_err(|_| SetupFailure::Catalog)?;
            let params = ProviderListParams::for_setup(ClientEnvironment::of_this_process());
            match ask_on::<ProviderList>(&link, &params).await {
                Ok(response) if response.providers.iter().any(|entry| entry.setup.is_some()) => {
                    Ok(response.providers)
                }
                Ok(_) => Err(SetupFailure::OldDaemon),
                Err(error) if error.error_code() == Some(ErrorCode::MethodNotFound) => {
                    Err(SetupFailure::OldDaemon)
                }
                Err(_) => Err(SetupFailure::Catalog),
            }
        }
    }

    pub(super) fn load_providers(&mut self, purpose: LoginPurpose, requested: Option<String>) {
        self.tasks.abort(|id| *id == TaskId::Providers);
        self.provider_offers.clear();
        self.set_status("select provider to login");
        self.show_login_choice(
            InlineChoice::notice("Connecting…", ""),
            InlineChoicePending::Providers,
        );
        let offers = self.fetch_provider_offers();
        self.tasks.spawn(TaskId::Providers, offers, move |result| {
            SessionOutput::Providers(Loaded {
                purpose,
                requested,
                result: result.unwrap_or(Err(SetupFailure::Catalog)),
            })
            .into()
        });
    }

    pub(super) async fn providers_loaded(
        &mut self,
        loaded: Loaded,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        let parent = match self.input_ui.composer_mut() {
            ComposerMode::InlineChoice(modal)
                if matches!(modal.pending, InlineChoicePending::Providers) =>
            {
                modal.parent_picker.take()
            }
            _ => return Ok(()),
        };
        // What opens next keeps the way back to the picker this began in.
        self.input_ui.set_composer(
            parent.map_or(ComposerMode::Input, |picker| ComposerMode::Picker(*picker)),
        );
        let entries = match loaded.result {
            Ok(entries) => entries,
            Err(failure) => {
                self.report_setup_failure(failure);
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
        self.provider_offers = entries;
        if let Some(value) = loaded.requested {
            if let Some(method) = self.setup_method(&value) {
                return self.select_setup_method(method, terminal).await;
            }
            if self.open_setup_methods(&value, terminal).await? {
                return Ok(());
            }
            self.report_unknown_provider(&value);
            return Ok(());
        }
        let items = provider_picker::provider_rows(&self.provider_offers, loaded.purpose);
        self.input_ui
            .set_composer(ComposerMode::Picker(UiPicker::login_group(
                "Select provider to login",
                items,
            )));
        Ok(())
    }

    fn report_unknown_provider(&mut self, value: &str) {
        let commands = self
            .provider_offers
            .iter()
            .map(|entry| entry.id.as_str())
            .filter(|id| !id.starts_with('+'))
            .chain(
                login_target::external_login_methods()
                    .iter()
                    .map(|method| method.value),
            )
            .map(|id| format!("/login {id}"))
            .collect::<Vec<_>>()
            .join(", ");
        self.fail_sign_in(
            "login failed",
            format!("could not sign in: unknown provider '{value}'; use {commands}"),
        );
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
            self.report_setup_failure(SetupFailure::Unsupported);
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
            let name = &entry.name;
            let picker = UiPicker::login_provider(format!("Select {name} login method"), items);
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
