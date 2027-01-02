use super::{
    daemon_login::LoginModelLists, setup_screen::NoticeTone, InlineChoice, InlineChoiceModal,
    InlineChoiceOption, InlineChoicePending, *,
};
use {
    rho_providers::auth::login_dispatch::{
        AuthenticationMethod, InteractiveLoginMode, ProviderAuthentication,
    },
    rho_providers::provider,
};

#[derive(Clone, Debug)]
pub(super) enum StoreChoiceNext {
    Setup(String),
    Form(Box<super::provider_setup::Form>),
}

fn unavailable_form_store(file_available: bool) -> anyhow::Result<InlineChoice> {
    let mut options = vec![InlineChoiceOption::without_shortcut(
        "retry",
        "Try password store again",
    )];
    if file_available {
        let mut file = InlineChoiceOption::without_shortcut("file", "Save keys in a file");
        file.detail = "Keys saved in the file aren't encrypted.".into();
        options.push(file);
    }
    let mut choice = InlineChoice::new("System password store isn't available.", "", options)?;
    choice.escape_verb = Some("back");
    Ok(choice)
}

fn credential_store_inline_choice(
    request: rho_sessions::credential_store::StoreChoiceRequest,
) -> anyhow::Result<InlineChoice> {
    use rho_providers::credentials::CredentialStoreBackend;

    let options = request
        .options()
        .into_iter()
        .enumerate()
        .map(|(index, option)| {
            let (label, detail) = match option.backend {
                CredentialStoreBackend::Os => (
                    "OS credential store",
                    if option.available {
                        "Recommended · system keychain / secret service".to_string()
                    } else {
                        format!("Unavailable · {}", request.detail_for(option.backend))
                    },
                ),
                CredentialStoreBackend::File => (
                    "Local file",
                    if option.available {
                        "Owner-only under ~/.rho/credentials · not encrypted at rest".to_string()
                    } else {
                        format!("Unavailable · {}", request.detail_for(option.backend))
                    },
                ),
            };
            let build = if option.available {
                InlineChoiceOption::available
            } else {
                InlineChoiceOption::unavailable
            };
            build(
                option.backend.as_str(),
                char::from(b'1' + index as u8),
                label,
                detail,
            )
            .with_alternate_shortcut(match option.backend {
                CredentialStoreBackend::Os => 'o',
                CredentialStoreBackend::File => 'f',
            })
        })
        .collect();
    InlineChoice::new(
        "Where should Rho store provider credentials?",
        "This is saved to config and used for future logins on this machine.",
        options,
    )
    .map_err(|_| {
        anyhow::anyhow!(
            "no credential store backend is available (os: {}; file: {})",
            request.os.detail,
            request.file.detail
        )
    })
}

fn selected_credential_store_backend(
    choice: &InlineChoice,
) -> rho_providers::credentials::CredentialStoreBackend {
    rho_providers::credentials::CredentialStoreBackend::parse(choice.selected_value())
        .expect("credential store choices contain valid backends")
}

/// The notice and status after a logout left the session's own provider
/// without credentials.
pub(super) const ACTIVE_PROVIDER_SIGNED_OUT: &str =
    "the active provider no longer has credentials. Run /login or switch with /model.";
pub(super) const NO_PROVIDER_STATUS: &str = "no providers configured; run /login";

impl App {
    /// Whether the external Claude Code binary currently reports signed in.
    pub(super) async fn claude_signed_in() -> bool {
        matches!(
            rho_other_agents::claude_runtime::auth::query().await,
            Ok(status) if status.logged_in
        )
    }

    pub(super) async fn execute_login_command(
        &mut self,
        invocation: CommandInvocation,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        if invocation.args.is_empty() {
            self.open_login_picker(provider_picker::LoginPurpose::AnySignIn);
            return Ok(());
        }
        self.start_sign_in(
            login_target::SignInTarget::parse(&invocation.args),
            terminal,
        )
        .await
    }

    pub(super) async fn execute_logout_command(
        &mut self,
        invocation: CommandInvocation,
    ) -> anyhow::Result<()> {
        // The daemon wrote the store since this process last read it.
        rho_sessions::credential_store::AppCredentialStore::reread_external_logins();
        if invocation.args.is_empty() {
            let claude_signed_in = Self::claude_signed_in().await;
            let Some(config) = self.config_or_error() else {
                self.set_status("logout failed");
                return Ok(());
            };
            match provider_picker::logout_provider_picker(
                self.credential_store.as_ref(),
                &config.providers,
                claude_signed_in,
            ) {
                Ok(picker) => {
                    self.input_ui.set_composer(ComposerMode::Picker(picker));
                    self.set_status("select provider to logout");
                }
                Err(err) => {
                    self.insert_entry(&Entry::Error(err.to_string()));
                    self.set_status("logout failed");
                }
            }
            return Ok(());
        }
        self.start_sign_out(login_target::SignInTarget::parse(&invocation.args))
            .await
    }

    /// Sign out of a parsed [`login_target::SignInTarget`], for `/logout`
    /// and the logout picker alike.
    pub(super) async fn start_sign_out(
        &mut self,
        target: login_target::SignInTarget,
    ) -> anyhow::Result<()> {
        match target {
            login_target::SignInTarget::ClaudeCode => self.execute_claude_code_logout().await,
            login_target::SignInTarget::Antigravity => {
                self.report_antigravity_logout_unsupported();
                Ok(())
            }
            login_target::SignInTarget::Devin => {
                self.report_devin_logout_unsupported();
                Ok(())
            }
            login_target::SignInTarget::Kiro => {
                self.report_kiro_logout_unsupported();
                Ok(())
            }
            login_target::SignInTarget::Provider(provider) => self.logout_provider(&provider).await,
        }
    }

    /// Reports a sign-in that failed: `reason` in the transcript and, while
    /// first-run setup covers it, on the setup screen.
    pub(super) fn fail_sign_in(&mut self, status: impl AsRef<str>, reason: String) {
        self.note_in_setup(NoticeTone::Error, reason.clone());
        self.insert_entry(&Entry::Error(reason));
        self.set_status(status);
    }

    pub(super) fn open_login_picker(&mut self, purpose: provider_picker::LoginPurpose) {
        self.load_providers(purpose, /*requested*/ None);
    }

    pub(super) fn show_login_choice(&mut self, choice: InlineChoice, pending: InlineChoicePending) {
        let parent_picker = match self.input_ui.take_composer() {
            ComposerMode::Picker(picker) => Some(Box::new(picker)),
            _ => None,
        };
        self.input_ui
            .set_composer(ComposerMode::InlineChoice(InlineChoiceModal {
                choice,
                pending,
                parent_picker,
            }));
    }

    pub(super) fn begin_store_choice_if_needed(&mut self, next: StoreChoiceNext) -> bool {
        let Some(config) = self.config_or_error() else {
            self.set_status("login failed");
            return true;
        };
        let Some(request) = rho_sessions::credential_store::choice_request(&config) else {
            return false;
        };
        let choice = match &next {
            StoreChoiceNext::Form(_) if !request.os.available => {
                unavailable_form_store(request.file.available)
            }
            StoreChoiceNext::Form(form) if !form.writes_key() => return false,
            _ => credential_store_inline_choice(request),
        };
        match choice {
            Ok(choice) => {
                self.show_login_choice(choice, InlineChoicePending::CredentialStore { next });
                self.set_status("choose credential store before login");
            }
            Err(err) => self.fail_sign_in("login failed", err.to_string()),
        }
        true
    }

    /// The saved config, for a command that acts on it, or `None` once the
    /// transcript says why there is none, as while it is being saved.
    pub(super) fn config_or_error(&mut self) -> Option<rho_sessions::config::Config> {
        match self.info.services.config_repository.load() {
            Ok(config) => Some(config),
            Err(error) => {
                let reason = format!("could not load config: {error:#}");
                self.note_in_setup(NoticeTone::Error, reason.clone());
                self.insert_entry(&Entry::Error(reason));
                None
            }
        }
    }

    pub(super) async fn submit_credential_store_choice(
        &mut self,
        choice: InlineChoice,
        next: StoreChoiceNext,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        if let StoreChoiceNext::Form(form) = &next {
            if choice.selected_value() == "retry" {
                if !self.begin_store_choice_if_needed(next.clone()) {
                    self.resume_provider_form(form.clone()).await?;
                }
                return Ok(());
            }
            // The store may have been pinned while this choice was open.
            let Some(config) = self.config_or_error() else {
                return Ok(());
            };
            if rho_sessions::credential_store::choice_request(&config).is_none()
                || self
                    .info
                    .session
                    .daemon
                    .credential_store_status()
                    .await?
                    .selected_by
                    != rho_protocol::StoreSelectedBy::Default
            {
                self.report_setup_failure(super::provider_setup::SetupFailure::Changed);
                self.open_provider_form(form.clone());
                return Ok(());
            }
        }
        let backend = selected_credential_store_backend(&choice);
        let config_path = match self.info.services.config_repository.configured_path() {
            Ok(path) => Some(path),
            Err(err) => {
                self.fail_sign_in("credential store selection failed", err.to_string());
                return Ok(());
            }
        };
        match rho_sessions::credential_store::set_backend(backend, config_path) {
            Ok(_) if self.setup_step().is_some() => {}
            Ok(path) => {
                self.insert_entry(&Entry::Notice(format!(
                    "credential store set to {} in {}",
                    backend.as_str(),
                    path.display()
                )));
            }
            Err(err) => {
                self.fail_sign_in("credential store selection failed", err.to_string());
                return Ok(());
            }
        }

        if let host_view::View::Setup(screen) = self.window.focused_mut() {
            screen.store_needs_read = true;
        }
        self.continue_provider_login(next, terminal).await
    }

    pub(super) fn retry_provider_read(
        &mut self,
        title: &str,
        next: StoreChoiceNext,
    ) -> anyhow::Result<()> {
        let choice = InlineChoice::new(
            title,
            "",
            vec![InlineChoiceOption::without_shortcut("retry", "Try again")],
        )?;
        self.show_login_choice(choice, InlineChoicePending::RefreshSetupSettings(next));
        Ok(())
    }

    /// A failed read holds the pending login, not the store write. A login
    /// started after Esc also comes through here, without the old key.
    pub(super) async fn continue_provider_login(
        &mut self,
        next: StoreChoiceNext,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        if let Err(error) = self.refresh_setup_settings().await {
            tracing::warn!(%error, "could not refresh settings after choosing a credential store");
            return self.retry_provider_read(
                "Saved your choice, but couldn't read settings. Sign-in isn't saved yet.",
                next,
            );
        }

        match next {
            StoreChoiceNext::Setup(id) => {
                self.load_providers(provider_picker::LoginPurpose::AnySignIn, Some(id));
                Ok(())
            }
            StoreChoiceNext::Form(form) => self.resume_provider_form(form).await,
        }
    }

    /// Begin login for a parsed [`login_target::SignInTarget`].
    pub(super) async fn start_sign_in(
        &mut self,
        target: login_target::SignInTarget,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        match target {
            login_target::SignInTarget::ClaudeCode => {
                self.execute_claude_code_login(terminal).await
            }
            login_target::SignInTarget::Antigravity => {
                self.execute_antigravity_login(terminal).await
            }
            login_target::SignInTarget::Devin => self.execute_devin_login(terminal).await,
            login_target::SignInTarget::Kiro => self.execute_kiro_login(terminal).await,
            login_target::SignInTarget::Provider(id) => {
                self.load_providers(provider_picker::LoginPurpose::AnySignIn, Some(id));
                Ok(())
            }
        }
    }

    pub(super) async fn start_login_for_target(
        &mut self,
        target: LoginTarget,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        match ProviderAuthentication::method(&target.auth)
            .expect("catalog returned unsupported login provider")
        {
            AuthenticationMethod::None | AuthenticationMethod::ApiKey { .. } => {
                self.report_setup_failure(super::provider_setup::SetupFailure::Unsupported);
                Ok(())
            }
            AuthenticationMethod::Interactive { provider_label } => {
                if super::login_flow::offers_browser_and_device_login(&target.auth) {
                    if self.refuse_second_daemon_login() {
                        return Ok(());
                    }
                    self.open_login_flow_picker(target, provider_label);
                    return Ok(());
                }
                self.start_interactive_login_flow(
                    target,
                    provider_label,
                    InteractiveLoginMode::Browser,
                    terminal,
                )
                .await
            }
        }
    }

    /// Finishes a login to a host that serves decision models only, and
    /// says whether `target` is one. It has no chat models to switch to,
    /// and signing in to one does not finish a first-run sign-in, so setup
    /// stays on that step.
    pub(super) async fn finish_decision_host_login(&mut self, target: &LoginTarget) -> bool {
        if provider::provider_descriptor(&target.provider)
            .is_none_or(|descriptor| descriptor.serves_chat())
        {
            return false;
        }
        let status = format!(
            "stored credentials for {}. It serves decision models, not chat; see the decision-model screen in the permissions docs.",
            target.provider
        );
        self.note_in_setup(NoticeTone::Info, status.clone());
        self.set_status(status);
        self.announce_held_prompt_after_login();
        self.report_resting_herdr_state().await;
        true
    }

    /// Delete a Rho provider credential. Callers resolve
    /// [`login_target::SignInTarget`] first, so external runtimes never
    /// reach this path.
    pub(super) async fn logout_provider(&mut self, provider: &str) -> anyhow::Result<()> {
        let provider = provider.trim();
        if provider == provider::CliProxyApi::NAME {
            let Some(config) = self.config_or_error() else {
                return Ok(());
            };
            config.providers.activate()?;
        }
        let Some(target) = catalog::login_target_for_provider(provider) else {
            if let Some(group) = catalog::login_group(provider) {
                self.input_ui.set_composer(ComposerMode::Picker(
                    super::provider_picker::logout_method_picker(group),
                ));
                self.set_status(format!("select {provider} logout method"));
                return Ok(());
            }
            self.insert_entry(&Entry::Error(format!(
                "unsupported logout provider '{provider}'. Use /logout {}, /logout {}",
                catalog::implemented_providers().join(", /logout "),
                claude_login::CLAUDE_CODE_TARGET
            )));
            self.set_status("logout failed");
            return Ok(());
        };

        self.cancel_limits_command().await;
        self.cancel_doctor_command().await;
        self.sign_out_of_daemon(&target).await
    }
}

/// What a logout of a login target removed.
pub(super) struct RemovedLogin {
    /// It removed a login recorded in config (Ollama's endpoint, Bedrock's
    /// AWS profile and region), which signs out every auth mode of that
    /// provider, keyless included.
    pub(super) forgot_login: bool,
    /// It deleted stored credentials.
    pub(super) deleted: bool,
}

impl RemovedLogin {
    /// The transcript notice for this logout of `target`.
    pub(super) fn notice(&self, target: &LoginTarget) -> String {
        let provider = &target.provider;
        if ProviderAuthentication::has_environment_override(&target.auth) {
            format!(
                "deleted stored credentials for {provider}, but an env override is still active"
            )
        } else if self.forgot_login {
            format!("logged out of {provider}")
        } else if self.deleted {
            format!("deleted stored credentials for {provider}")
        } else {
            format!("no stored credentials for {provider} were present")
        }
    }
}

#[cfg(test)]
#[path = "login_tests.rs"]
mod tests;
