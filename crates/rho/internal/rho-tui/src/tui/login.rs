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

pub(super) use super::login_secret_input::{
    secret_input_frame, ApiKeySubmission, BlankKey, KeyLogin, SecretInput,
};

/// Blank optional key: keep a reachable key, otherwise run keyless. Never deletes.
fn resolve_blank_optional_key(mut target: LoginTarget, has_reachable_key: bool) -> LoginTarget {
    if has_reachable_key {
        return target;
    }
    target.auth = provider::KEYLESS_AUTH.into();
    target.label = target.provider.clone();
    target
}

#[derive(Clone, Debug)]
pub(super) enum StoreChoiceNext {
    Setup(String),
    Form(Box<super::provider_setup::Form>),
    Proxy {
        login: Box<super::custom_provider_login::ProxySignIn>,
        key: String,
    },
    /// Continue login for a normal Rho provider after the store is chosen.
    Provider(String),
    CustomHost(provider::OpenAiCompatibleApi),
    /// Persist an already-collected API key after the store is chosen.
    SaveApiKey {
        login: KeyLogin,
        key: String,
    },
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
        let target = login_target::SignInTarget::parse(&invocation.args);
        if let login_target::SignInTarget::Provider(id) = target {
            self.load_providers(provider_picker::LoginPurpose::AnySignIn, Some(id));
            return Ok(());
        }
        self.start_sign_in(target, terminal).await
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
            // Nothing is stored for a host that was never created.
            login_target::SignInTarget::NewCustomHost { .. } => Ok(()),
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
            StoreChoiceNext::Proxy { login, key } => {
                self.commit_proxy_login(*login, key, terminal).await
            }
            StoreChoiceNext::Provider(provider) => {
                self.begin_provider_login(&provider, terminal).await
            }
            StoreChoiceNext::CustomHost(api) => {
                self.start_custom_provider_onboarding(api);
                Ok(())
            }
            StoreChoiceNext::SaveApiKey { login, key } => {
                let typed = key.clone();
                self.save_daemon_api_key(login, key, typed, terminal).await
            }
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
            login_target::SignInTarget::NewCustomHost { api } => {
                self.continue_provider_login(StoreChoiceNext::CustomHost(api), terminal)
                    .await
            }
            login_target::SignInTarget::Provider(provider) => {
                self.start_login_for_provider(&provider, terminal).await
            }
        }
    }

    /// Begin login for a Rho provider credential.
    ///
    /// Callers resolve [`login_target::SignInTarget`] first, so external
    /// runtimes never reach this path.
    pub(super) async fn start_login_for_provider(
        &mut self,
        provider: &str,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        self.continue_provider_login(StoreChoiceNext::Provider(provider.to_owned()), terminal)
            .await
    }

    async fn begin_provider_login(
        &mut self,
        provider: &str,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        let provider = provider.trim();
        if provider.eq_ignore_ascii_case(provider::CliProxyApi::NAME) && self.start_proxy_login() {
            return Ok(());
        }
        // A fully keyless provider has no login target or group, so it would
        // otherwise fall through to the unsupported-provider error below.
        // `AuthenticationMethod::None` reports the same thing for targets that
        // do resolve.
        if provider::provider_descriptor(provider).is_some_and(|descriptor| descriptor.is_keyless())
        {
            self.report_login_not_required(provider);
            return Ok(());
        }
        // Resolve in this order:
        // 1. exact auth profile id (method picker values, `/login ollama-cloud-device`)
        // 2. unique provider login target (`/login openai` → api-key only)
        // 3. login group method picker (multi-mode providers / multi-product groups)
        //
        // Group lookup must not win over a unique provider target: the OpenAI
        // group also offers Codex, but `/login openai` means the OpenAI provider.
        if let Some(target) = catalog::login_target_for_auth(provider)
            .or_else(|| catalog::login_target_for_provider(provider))
        {
            return self.start_resolved_login(target, terminal).await;
        }
        if let Some(group) = catalog::login_group(provider) {
            match super::provider_picker::login_group_next(group) {
                super::provider_picker::LoginGroupNext::Provider(value) => {
                    let Some(target) = catalog::login_target_for_auth(&value)
                        .or_else(|| catalog::login_target_for_provider(&value))
                    else {
                        self.fail_sign_in(
                            "login failed",
                            format!("unsupported login provider '{value}'"),
                        );
                        return Ok(());
                    };
                    return self.start_resolved_login(target, terminal).await;
                }
                super::provider_picker::LoginGroupNext::MethodPicker(picker) => {
                    self.input_ui.set_composer(ComposerMode::Picker(*picker));
                    self.set_status(format!("select {} login method", provider));
                    return Ok(());
                }
            }
        }
        let mut providers = catalog::login_targets()
            .into_iter()
            .map(|target| format!("/login {}", target.provider))
            .collect::<Vec<_>>();
        providers.sort();
        providers.dedup();
        providers.extend(
            login_target::external_login_methods()
                .into_iter()
                .map(|method| format!("/login {}", method.value)),
        );
        let providers = providers.join(", ");
        self.fail_sign_in(
            "login failed",
            format!("unsupported login provider '{provider}'. Use {providers}"),
        );
        Ok(())
    }

    /// After a target is known: persist an endpoint if this host needs one,
    /// then choose a credential store only when a key may be stored.
    async fn start_resolved_login(
        &mut self,
        target: LoginTarget,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        if provider::provider_descriptor(&target.provider)
            .is_some_and(|descriptor| descriptor.collects_login_endpoint())
        {
            self.start_endpoint_onboarding(&target.provider);
            return Ok(());
        }
        if provider::provider_descriptor(&target.provider)
            .is_some_and(|descriptor| descriptor.enabled_by_config_table())
        {
            // An AWS login stores nothing, so it chooses no store.
            let stores_a_key = ProviderAuthentication::method(&target.auth)
                .is_ok_and(|method| matches!(method, AuthenticationMethod::ApiKey { .. }));
            if stores_a_key
                && self.begin_store_choice_if_needed(StoreChoiceNext::Provider(target.auth.clone()))
            {
                return Ok(());
            }
            self.start_bedrock_login(target);
            return Ok(());
        }
        if self.begin_store_choice_if_needed(StoreChoiceNext::Provider(target.provider.clone())) {
            return Ok(());
        }
        self.start_login_for_target(target, terminal).await
    }

    fn report_login_not_required(&mut self, provider: &str) {
        self.set_status(format!(
            "{provider} does not require login. Refresh its model list with /refresh-models, then choose a model with /model."
        ));
    }

    pub(super) async fn start_login_for_target(
        &mut self,
        target: LoginTarget,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        match ProviderAuthentication::method(&target.auth)
            .expect("catalog returned unsupported login provider")
        {
            AuthenticationMethod::None => {
                self.report_login_not_required(&target.provider);
                Ok(())
            }
            AuthenticationMethod::ApiKey { .. } => {
                let keyless_host = provider::provider_descriptor(&target.provider)
                    .is_some_and(|descriptor| descriptor.has_none_auth());
                let store = self.credential_store.as_ref();
                // Reuse is a shortcut: if the store cannot be read, ask for the key.
                let blank =
                    match ProviderAuthentication::reusable_api_key_source(store, &target.auth) {
                        _ if keyless_host => BlankKey::LeaveUnset,
                        Ok(Some(source)) => BlankKey::Reuse(source),
                        Ok(None) | Err(_) => BlankKey::Reject,
                    };
                let secret = SecretInput::with_blank(target, blank);
                self.set_status(secret.prompt());
                self.input_ui
                    .set_composer(ComposerMode::SecretInput(secret));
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

    pub(super) async fn submit_api_key_login(
        &mut self,
        submission: ApiKeySubmission,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        match submission {
            ApiKeySubmission::Proxy { login, key } => {
                let needs_store = match login.login.needs_store(&key) {
                    Ok(value) => value,
                    Err(error) => {
                        self.proxy_login_error(error);
                        return Ok(());
                    }
                };
                if needs_store
                    && self.begin_store_choice_if_needed(StoreChoiceNext::Proxy {
                        login: login.clone(),
                        key: key.clone(),
                    })
                {
                    return Ok(());
                }
                self.commit_proxy_login(*login, key, terminal).await
            }
            ApiKeySubmission::Rejected { login } => {
                self.retry_key(login, String::new(), "API key cannot be empty".into());
                Ok(())
            }
            ApiKeySubmission::LeaveUnset { login } => {
                self.finish_without_new_key(login, terminal).await
            }
            ApiKeySubmission::Save { login, key } => {
                if self.begin_store_choice_if_needed(StoreChoiceNext::SaveApiKey {
                    login: login.clone(),
                    key: key.clone(),
                }) {
                    return Ok(());
                }
                let typed = key.clone();
                self.save_daemon_api_key(login, key, typed, terminal).await
            }
            // A reusable key means a store was already chosen, so no store choice.
            ApiKeySubmission::Reuse { login, source } => {
                let store = self.credential_store.as_ref();
                let auth = &login.target.auth;
                let detail = match ProviderAuthentication::shared_api_key(store, source, auth) {
                    Ok(Some(key)) => {
                        let typed = String::new();
                        return self.save_daemon_api_key(login, key, typed, terminal).await;
                    }
                    Ok(None) => "it is no longer stored".to_string(),
                    Err(err) => err.to_string(),
                };
                let label = source.login_label;
                self.fail_sign_in("login failed", format!("could not reuse {label}: {detail}"));
                Ok(())
            }
        }
    }

    /// Reports why a key was not taken and opens its field again, holding
    /// what was `typed`.
    pub(super) fn retry_key(&mut self, login: KeyLogin, typed: String, reason: String) {
        self.fail_sign_in("login failed", reason);
        self.input_ui
            .set_composer(ComposerMode::SecretInput(SecretInput::for_login(
                login, typed,
            )));
    }

    /// Finishes a login whose optional key was left blank.
    async fn finish_without_new_key(
        &mut self,
        login: KeyLogin,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        let Some(saved) = self.save_host(login.host.as_deref().cloned()) else {
            return Ok(());
        };
        let store = self.credential_store.as_ref();
        match ProviderAuthentication::has_credentials(store, &login.target.auth) {
            Ok(has_key) => {
                if let Some(saved) = saved {
                    saved.keep();
                }
                self.announce_login_host(&login);
                // Nothing was saved in the daemon; the endpoint is this
                // process's config write.
                let target = resolve_blank_optional_key(login.target, has_key);
                self.finish_daemon_login(target, LoginModelLists::Unfetched, terminal)
                    .await
            }
            Err(err) => {
                drop(saved);
                self.fail_sign_in("login failed", err.to_string());
                Ok(())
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

    /// Delete a Rho provider credential. See [`Self::start_login_for_provider`]
    /// for why the external runtime cannot arrive here.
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
