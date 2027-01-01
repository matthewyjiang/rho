//! `/login` and `/logout` against a daemon session (#1662): the daemon
//! writes the credential store its sessions read, so it checks and saves a
//! key, runs a provider's interactive login, and signs out. The TUI keeps
//! what it shows: the pickers, the key prompt, the login's URL, and the
//! browser, which opens here.
//!
//! A login does not swap the running provider: the daemon's sessions pick
//! the credential up at their next prompt. A logout of the profile in use
//! marks the session signed out here, so the header says so and a prompt
//! offers `/login` rather than failing; that is this TUI's reading of the
//! shared credential store, checked again before each prompt it would hold
//! back. A login does not make the session's provider and model the
//! config's defaults either: only the default provider's auth profile
//! follows it.
//! A login its provider cannot confirm (Ollama Cloud's device key) is
//! recorded by the daemon as soon as the daemon runs it. So this process
//! shows its prompt (`login_pending.rs`), which records nothing, and has
//! the daemon run the login only on Enter: Esc before that is a real
//! cancel. The prompt shown here names this process's device key, and the
//! daemon records its own, which is the same file only when both resolve
//! one key directory (`OLLAMA_DEVICE_KEY_DIR`, else each process's
//! `~/.ollama`). So the daemon's prompt is compared with the one shown, and
//! shown too when it names another key.
//!
//! `/mcp login` has the daemon sign one of its MCP servers in the same
//! way: the daemon runs the OAuth flow and listens for the browser, whose
//! prompt shows here. Its prompt can wait on the server's discovery, so
//! the TUI does not: the pending login holds the composer from the start,
//! where Esc cancels it. An approval that takes the composer meanwhile
//! keeps it, and `/mcp login` shows the login again.

use rho_protocol::{ErrorCode, LoginId, LoginOutcome, ModelListRefresh, ModelRefreshTarget};
use rho_providers::{
    auth::{
        browser::{self, BrowserAvailability},
        login_dispatch::{InteractiveLoginMode, ProviderAuthentication},
    },
    model::{catalog::LoginTarget, registry},
    provider::{resolve_auth_mode, ProviderAuthKind},
};

use super::{
    daemon_events::LoginUpdate,
    daemon_failure::DaemonFailure,
    login::{KeyLogin, RemovedLogin},
    login_presentation,
    model_switch::{SwitchOutcome, SwitchRequest, SwitchTrigger},
    setup_screen::NoticeTone,
    App, ComposerMode, DaemonSession, DefaultTerminal, Entry, PendingLoginComposer,
    PendingLoginFinish, PendingLoginStage,
};
use rho_daemon_link::login_wire;
use rho_sessions::{
    app::endpoint_login::{HostLogin, SavedHost},
    credential_store::AppCredentialStore,
};

/// What became of a signed-in provider's model lists.
pub(super) enum LoginModelLists {
    /// The daemon saved the credential, then fetched them; how each fetch
    /// went.
    Fetched(Vec<ModelListRefresh>),
    /// A setup response is explicitly scoped to the submitted method.
    Selected(Vec<ModelListRefresh>),
    Unchecked(Vec<ModelListRefresh>),
    /// This process saved what the login needs, so the daemon does not
    /// know to fetch them yet.
    Unfetched,
}

pub(super) mod selection;
pub(super) use selection::LoginModel;

/// The interactive login the daemon runs for this TUI.
pub(super) struct DaemonLogin {
    id: LoginId,
    target: LoginSubject,
    prompt: PromptSource,
    /// Esc asked the daemon to cancel it; its end has not arrived yet.
    cancelling: bool,
    /// The composer it shows, kept so that starting it again shows it
    /// again once an approval took the composer.
    shown: Option<PendingLoginComposer>,
    /// Settings saved for the daemon to read (Bedrock's profile and
    /// region), put back when this is dropped before the login succeeded.
    host: Option<SavedHost>,
}

/// What a login the daemon runs signs in.
#[derive(Clone)]
enum LoginSubject {
    /// A provider, as its auth profile.
    Provider(LoginTarget),
    /// An MCP server of the daemon's config, by identity.
    McpServer(String),
}

/// Who shows the prompt of a login the daemon runs.
enum PromptSource {
    /// The daemon's prompt is shown when it arrives: the notices and status
    /// name it `label`, and the composer `heading`, which names a provider
    /// as its in-process login does.
    Daemon { label: String, heading: String },
    /// This process showed it, at `url`, before asking the daemon, whose
    /// copy is dropped when it names the same URL: the person already
    /// confirmed that one.
    ShownHere { url: String },
}

impl App {
    pub(super) fn is_proxy_profile(&self, provider: &str) -> bool {
        provider == rho_providers::provider::CliProxyApi::NAME
            && self
                .info
                .services
                .config_repository
                .load()
                .is_ok_and(|config| config.providers.proxy().is_some())
    }

    pub(super) async fn commit_proxy_login(
        &mut self,
        sign_in: super::custom_provider_login::ProxySignIn,
        key: String,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        self.cancel_limits_command().await;
        self.cancel_doctor_command().await;
        if !key.is_empty() {
            self.show_key_check(rho_providers::provider::CliProxyApi::NAME, terminal)?;
        }
        let store = self.daemon_session().credential_store_status().await;
        match store.and_then(|store| {
            sign_in
                .login
                .commit(&self.info.services.config_repository, &key, &store)
        }) {
            Ok((target, _lock)) if key.is_empty() => {
                self.finish_proxy_login(target, LoginModelLists::Unfetched, sign_in.base, terminal)
                    .await
            }
            Ok((target, _lock)) => {
                match self.check_daemon_key(&target, key).await {
                    Ok(lists) => {
                        self.finish_proxy_login(target, lists, sign_in.base, terminal)
                            .await?;
                    }
                    Err(error) => {
                        let refusal = error
                            .downcast_ref::<DaemonFailure>()
                            .and_then(DaemonFailure::error_code);
                        self.proxy_login_error(
                            sign_in
                                .login
                                .key_failure(&self.info.services.config_repository, refusal),
                        );
                    }
                }
                Ok(())
            }
            Err(error) => {
                self.proxy_login_error(error);
                Ok(())
            }
        }
    }

    /// Has the daemon check and save `key` for `login`, then finishes the
    /// login. A key the provider refuses opens the field again with what
    /// was `typed` in it.
    pub(super) async fn save_daemon_api_key(
        &mut self,
        login: KeyLogin,
        key: String,
        typed: String,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        self.cancel_limits_command().await;
        self.cancel_doctor_command().await;
        self.show_key_check(&login.target.provider, terminal)?;
        let Some(saved) = self.save_host(login.host.as_deref().cloned()) else {
            return Ok(());
        };
        match self.check_daemon_key(&login.target, key).await {
            Ok(lists) => {
                if let Some(saved) = saved {
                    saved.keep();
                }
                self.announce_login_host(&login);
                self.finish_daemon_login(login.target, lists, terminal)
                    .await
            }
            Err(error) => {
                let provider = &login.target.provider;
                let failure = error.downcast_ref::<DaemonFailure>();
                let reason = if failure.is_some_and(DaemonFailure::was_unanswered) {
                    // The daemon may still save the key, which must not go
                    // to the address the host had before.
                    if let Some(saved) = saved {
                        saved.keep();
                    }
                    format!(
                        "could not confirm that the {provider} key was saved; sign in again: {error:#}"
                    )
                } else {
                    drop(saved);
                    format!("could not save the {provider} key: {error:#}")
                };
                if failure.and_then(DaemonFailure::error_code) == Some(ErrorCode::KeyRefused) {
                    self.retry_key(login, typed, reason);
                } else {
                    self.fail_sign_in("login failed", reason);
                }
                Ok(())
            }
        }
    }

    /// Shows that `provider`'s key is being checked. Before anything is
    /// saved for the login, as painting can fail.
    fn show_key_check(
        &mut self,
        provider: &str,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        self.set_status(format!("checking the {provider} key"));
        self.paint(terminal)?;
        Ok(())
    }

    /// Has the daemon check `key` with `target`'s provider and save it. The
    /// error is the daemon's, or of reaching it.
    async fn check_daemon_key(
        &mut self,
        target: &LoginTarget,
        key: String,
    ) -> anyhow::Result<LoginModelLists> {
        let saved = self.daemon_session().save_key(&target.auth, key).await?;
        if let Some(unchecked) = saved.unchecked {
            if self.setup_step().is_none() {
                self.insert_entry(&Entry::Notice(format!(
                    "saved the {} key without checking it: {}",
                    target.provider, unchecked.message
                )));
            }
            return Ok(LoginModelLists::Unchecked(saved.refreshed));
        }
        Ok(LoginModelLists::Fetched(saved.refreshed))
    }

    /// Starts `target`'s interactive login in the daemon, which reads the
    /// settings `host` saves for it, if any. Its prompt and end arrive as
    /// views; see [`Self::show_daemon_login`].
    pub(super) async fn start_daemon_login(
        &mut self,
        target: LoginTarget,
        provider_label: &'static str,
        mode: InteractiveLoginMode,
        host: Option<HostLogin>,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        let flow = login_wire::flow_to_wire(mode);
        let auth = target.auth.clone();
        self.begin_daemon_login(
            LoginSubject::Provider(target),
            provider_label.to_owned(),
            host,
            async |session: &mut DaemonSession| session.start_login(&auth, flow).await,
            terminal,
        )
        .await
    }

    pub(super) async fn start_setup_login(
        &mut self,
        target: LoginTarget,
        params: rho_protocol::ProviderSetupParams,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        let label = target.label.clone();
        self.begin_daemon_login(
            LoginSubject::Provider(target),
            label,
            /*host*/ None,
            async move |session: &mut DaemonSession| session.start_setup_login(params).await,
            terminal,
        )
        .await
    }

    /// Starts MCP server `identity`'s OAuth sign-in in the daemon, for
    /// `/mcp login`, the one place the TUI opens a browser for a server.
    /// The daemon listens for the browser on its own loopback, which this
    /// machine's browser reaches. Its end arrives as a view; see
    /// [`Self::show_daemon_login`].
    pub(super) async fn start_mcp_login(
        &mut self,
        identity: &str,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        self.begin_daemon_login(
            LoginSubject::McpServer(identity.to_owned()),
            format!("MCP server {identity}"),
            /*host*/ None,
            async |session: &mut DaemonSession| session.start_mcp_login(identity).await,
            terminal,
        )
        .await
    }

    /// Start listening before the first prompt, so Esc can cancel the
    /// login while the provider or MCP server prepares it.
    async fn begin_daemon_login(
        &mut self,
        target: LoginSubject,
        label: String,
        host: Option<HostLogin>,
        start: impl AsyncFnOnce(&mut DaemonSession) -> anyhow::Result<LoginId>,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        let Some(host) = self.prepare_daemon_login(host) else {
            return Ok(());
        };
        self.set_status(format!("starting {label} login"));
        self.paint(terminal)?;
        match start(self.daemon_session_mut()).await {
            Ok(id) => {
                let heading = match &target {
                    LoginSubject::Provider(target) => target.label.clone(),
                    LoginSubject::McpServer(_) => label.clone(),
                };
                self.daemon_login = Some(DaemonLogin {
                    id,
                    target,
                    prompt: PromptSource::Daemon {
                        label,
                        heading: heading.clone(),
                    },
                    cancelling: false,
                    shown: None,
                    host,
                });
                self.show_daemon_login_composer(PendingLoginComposer {
                    label: heading,
                    stage: PendingLoginStage::Preparing,
                });
                Ok(())
            }
            Err(error) => {
                self.fail_sign_in(
                    "login failed",
                    format!("could not start the {label} login: {error:#}"),
                );
                Ok(())
            }
        }
    }

    /// Saves `host` for a login about to start. `None`, once said why, when
    /// that failed or another login runs, whose settings stay as they are.
    fn prepare_daemon_login(&mut self, host: Option<HostLogin>) -> Option<Option<SavedHost>> {
        if self.refuse_second_daemon_login() {
            return None;
        }
        self.save_host(host)
    }

    /// Saves the settings `host` holds, if any, for the login that needs
    /// them. `None`, once said why, when that failed.
    pub(super) fn save_host(&mut self, host: Option<HostLogin>) -> Option<Option<SavedHost>> {
        let Some(host) = host else {
            return Some(None);
        };
        let name = host.name().to_owned();
        match SavedHost::save(host, &self.info.services.config_repository) {
            Ok(saved) => Some(Some(saved)),
            Err(error) => {
                self.fail_sign_in("login failed", format!("could not save {name}: {error:#}"));
                None
            }
        }
    }

    /// Whether a login already runs, which the daemon would refuse a
    /// second one beside; shows its composer again when something else
    /// took it, else says so.
    pub(super) fn refuse_second_daemon_login(&mut self) -> bool {
        if self.show_hidden_daemon_login() {
            return true;
        }
        let Some(login) = &self.daemon_login else {
            return false;
        };
        // A cancelled login is over once the daemon says how it ended:
        // one its provider approved first is still saved.
        let reason = if login.cancelling {
            "The last login is still being cancelled; try again in a moment."
        } else {
            "Interactive login is already in progress."
        };
        self.note_in_setup(NoticeTone::Info, reason);
        self.insert_entry(&Entry::Notice(reason.into()));
        true
    }

    /// Shows the login under way again once what took its composer closed.
    /// Returns whether it did.
    pub(super) fn show_hidden_daemon_login(&mut self) -> bool {
        let Some(DaemonLogin {
            cancelling: false,
            shown: Some(shown),
            ..
        }) = &self.daemon_login
        else {
            return false;
        };
        if !self.message_focused() {
            return false;
        }
        let shown = shown.clone();
        self.show_daemon_login_composer(shown);
        true
    }

    /// Enter on a login the provider cannot confirm, whose prompt this
    /// process showed: the daemon runs the login, which records it at
    /// once, and its end finishes the login here
    /// ([`Self::show_daemon_login`]). A refusal keeps the pending login
    /// open, so Enter retries.
    pub(super) async fn record_daemon_login(
        &mut self,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        let ComposerMode::InteractivePending(PendingLoginComposer {
            stage:
                PendingLoginStage::Prompted {
                    prompt,
                    finish: finish @ PendingLoginFinish::UserConfirms { target, .. },
                },
            ..
        }) = self.input_ui.composer()
        else {
            return Ok(());
        };
        // A second Enter while the daemon records the first.
        if self.daemon_login.is_some() {
            return Ok(());
        }
        let (target, finish) = (target.clone(), finish.clone());
        let url = prompt.copyable_url().to_string();
        self.set_status(format!("recording the {} login", target.provider));
        self.paint(terminal)?;
        // The provider has one flow, so the daemon ignores this one.
        let flow = rho_protocol::LoginFlow::default();
        match self
            .daemon_session_mut()
            .start_login(&target.auth, flow)
            .await
        {
            Ok(id) => {
                self.daemon_login = Some(DaemonLogin {
                    id,
                    target: LoginSubject::Provider(target),
                    prompt: PromptSource::ShownHere { url },
                    cancelling: false,
                    shown: None,
                    host: None,
                });
                Ok(())
            }
            Err(error) => {
                self.fail_sign_in(
                    format!(
                        "login failed · {}",
                        login_presentation::login_key_hint(&finish)
                    ),
                    format!("could not record login: {error:#}"),
                );
                Ok(())
            }
        }
    }

    /// Shows a step of the login under way: its prompt, with the browser
    /// opened here, or its end.
    pub(super) async fn show_daemon_login(
        &mut self,
        update: LoginUpdate,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        let Some(login) = &mut self.daemon_login else {
            return Ok(());
        };
        match update {
            LoginUpdate::Prompt { login: id, prompt } if id == login.id => {
                self.show_daemon_login_prompt(prompt);
                Ok(())
            }
            LoginUpdate::Finished {
                login: id,
                outcome,
                refreshed,
            } if id == login.id => {
                let (target, cancelling) = (login.target.clone(), login.cancelling);
                if matches!(outcome, LoginOutcome::Succeeded) {
                    if let Some(host) = login.host.take() {
                        host.keep();
                    }
                }
                self.end_daemon_login();
                match outcome {
                    // Also one the provider approved before a cancel
                    // reached the daemon.
                    LoginOutcome::Succeeded => match target {
                        LoginSubject::Provider(target) => {
                            if cancelling {
                                // Setup says it was cancelled.
                                let signed_in = format!("signed in to {}", target.provider);
                                self.note_in_setup(NoticeTone::Info, signed_in);
                            }
                            let lists = LoginModelLists::Fetched(refreshed);
                            self.finish_daemon_login(target, lists, terminal).await
                        }
                        // The daemon restarted it in the sessions that
                        // waited for it before it said so.
                        LoginSubject::McpServer(identity) => {
                            self.set_status(format!("signed in to MCP server {identity}"));
                            Ok(())
                        }
                    },
                    LoginOutcome::Cancelled => {
                        self.set_status("login cancelled");
                        Ok(())
                    }
                    LoginOutcome::Failed { message } => {
                        self.fail_daemon_login(message);
                        Ok(())
                    }
                    // `Unknown`, or an outcome a newer daemon added.
                    _ => {
                        self.fail_daemon_login(
                            "the login ended in a way this rho does not know".into(),
                        );
                        Ok(())
                    }
                }
            }
            LoginUpdate::Lost => {
                self.end_daemon_login();
                self.fail_daemon_login(
                    "lost the connection to the rho daemon during the login".into(),
                );
                Ok(())
            }
            // Another login's, which this TUI no longer waits for.
            LoginUpdate::Prompt { .. } | LoginUpdate::Finished { .. } => Ok(()),
        }
    }

    /// Shows the prompt of the login under way, and opens its browser here,
    /// unless Esc cancelled it first.
    fn show_daemon_login_prompt(&mut self, prompt: rho_protocol::LoginPrompt) {
        let Some(login) = &self.daemon_login else {
            return;
        };
        let (label, heading) = match &login.prompt {
            PromptSource::Daemon { label, heading } => (label.clone(), heading.clone()),
            PromptSource::ShownHere { url } => {
                // The daemon recorded the login it prompts for. A
                // prompt at another URL names a key the person has
                // not approved, which is the one its sessions sign
                // with.
                if *url != prompt.url {
                    self.insert_entry(&Entry::Error(format!(
                        "the rho daemon signs in with a different device key than the one shown above; approve it too: {}",
                        prompt.url
                    )));
                }
                return;
            }
        };
        // Esc cancelled it while the daemon prepared this.
        if login.cancelling {
            return;
        }
        let prompt = login_wire::prompt_from_wire(prompt);
        // The browser opens here, so this process's display decides.
        let opened = browser::try_open(prompt.copyable_url(), BrowserAvailability::from_process());
        let prompt = prompt.with_browser(opened);
        for line in login_presentation::notice_lines(&label, &prompt) {
            self.insert_entry(&Entry::Notice(line));
        }
        let finish = PendingLoginFinish::ProviderCallback;
        let composer = PendingLoginComposer {
            label: heading,
            stage: PendingLoginStage::Prompted { prompt, finish },
        };
        // An approval or a message that took the composer meanwhile keeps
        // it: the transcript has the URL, the browser comes back the same,
        // and the command shows the prompt again, where Esc cancels it.
        let composer_free = match self.input_ui.composer() {
            ComposerMode::Input => {
                self.window.panel().is_none()
                    && self.chat.focus.on_composer()
                    && !self.input_ui.has_pending_draft()
            }
            ComposerMode::InteractivePending(PendingLoginComposer { stage, .. }) => {
                matches!(stage, PendingLoginStage::Preparing)
            }
            _ => false,
        };
        if !composer_free {
            if let Some(login) = &mut self.daemon_login {
                login.shown = Some(composer);
                let command = match &login.target {
                    LoginSubject::Provider(target) => format!("/login {}", target.auth),
                    LoginSubject::McpServer(identity) => format!("/mcp login {identity}"),
                };
                self.set_status(format!("waiting for {label} login · {command} shows it"));
            }
            return;
        }
        self.show_daemon_login_composer(composer);
    }

    /// Shows `composer` for the login under way, and keeps it for
    /// [`Self::refuse_second_daemon_login`] to show again.
    fn show_daemon_login_composer(&mut self, composer: PendingLoginComposer) {
        let Some(login) = &mut self.daemon_login else {
            return;
        };
        login.shown = Some(composer.clone());
        // The status names it as the notices do.
        let label = match &login.prompt {
            PromptSource::Daemon { label, .. } => label.clone(),
            PromptSource::ShownHere { .. } => composer.label.clone(),
        };
        self.set_status(match &composer.stage {
            PendingLoginStage::Preparing => format!("starting {label} login · Esc cancel"),
            PendingLoginStage::Prompted { finish, .. } => format!(
                "waiting for {label} login · {}",
                login_presentation::login_key_hint(finish)
            ),
        });
        self.input_ui
            .set_composer(ComposerMode::InteractivePending(composer));
    }

    /// Esc on the pending login: the daemon is asked to cancel it, and
    /// says how it ended.
    pub(super) fn cancel_daemon_login(&mut self) {
        let Some(login) = &mut self.daemon_login else {
            return;
        };
        login.cancelling = true;
        let id = login.id.clone();
        self.daemon_session().cancel_login(id);
    }

    /// Forgets the login of a session the TUI stops following, and puts back
    /// the settings it saved: closing its connection cancels it in the daemon.
    pub(super) fn drop_daemon_login(&mut self) {
        self.daemon_login = None;
    }

    /// Whether the daemon runs an interactive login for this TUI.
    pub(super) fn daemon_login_pending(&self) -> bool {
        self.daemon_login.is_some()
    }

    /// Whether the daemon has yet to end the login this TUI asked it to
    /// cancel.
    pub(super) fn daemon_login_cancelling(&self) -> bool {
        self.daemon_login
            .as_ref()
            .is_some_and(|login| login.cancelling)
    }

    /// Marks the session signed out when the logout of `target` left its
    /// auth without credentials, which the header hints, the statusline,
    /// and a prompt's detour to `/login` follow (`setup_state`). Reports
    /// whether it did.
    fn mark_signed_out_after_logout(&mut self, target: &LoginTarget) -> bool {
        let runtime = &self.info.runtime;
        if runtime.provider != target.provider
            || runtime.auth != target.auth
            || self.session_auth_has_credentials()
        {
            return false;
        }
        self.info.services.auth_unavailable =
            Some(registry::missing_credentials_error(&target.provider).to_string());
        true
    }

    fn session_auth_has_credentials(&self) -> bool {
        ProviderAuthentication::has_credentials(
            self.credential_store.as_ref(),
            &self.info.runtime.auth,
        )
        .unwrap_or(false)
    }

    /// Whether a prompt should be held for `/login` rather than sent: the
    /// session reads as signed out and the store, read again, still has
    /// nothing for its auth. A login made elsewhere since, such as
    /// `rho login` in another terminal, lets the prompt through.
    pub(super) fn daemon_prompt_needs_login(&mut self) -> bool {
        if self.setup_state().signed_in {
            return false;
        }
        AppCredentialStore::reread_external_logins();
        if self.session_auth_has_credentials() {
            self.info.services.auth_unavailable = None;
            return false;
        }
        true
    }

    /// What a logout of `target` removes, as this process reads the store
    /// and the config before the daemon changes them: the daemon's answer
    /// does not say.
    fn login_to_remove(&self, target: &LoginTarget) -> RemovedLogin {
        let forgot_login = rho_providers::provider::provider_descriptor(&target.provider)
            .is_some_and(|descriptor| {
                descriptor.records_login_in_config()
                    && self
                        .info
                        .services
                        .config_repository
                        .load()
                        .is_ok_and(|config| !config.providers.awaits_endpoint_login(*descriptor))
            });
        // A keyless profile counts as having credentials, but a logout
        // finds none of its own to delete.
        let keyless = resolve_auth_mode(&target.auth)
            .is_some_and(|(_, mode)| matches!(mode.auth_kind, ProviderAuthKind::None));
        let deleted = !keyless
            && ProviderAuthentication::has_stored_credentials(
                self.credential_store.as_ref(),
                &target.auth,
            )
            .unwrap_or(false);
        RemovedLogin {
            forgot_login,
            deleted,
        }
    }

    /// Has the daemon sign out of `target` and reports it.
    pub(super) async fn sign_out_of_daemon(&mut self, target: &LoginTarget) -> anyhow::Result<()> {
        // The OS store caches reads, misses included, and the daemon may
        // have saved this login since the last one.
        AppCredentialStore::reread_external_logins();
        let removed = self.login_to_remove(target);
        match self.daemon_session().sign_out(&target.auth).await {
            Ok(()) => {
                AppCredentialStore::reread_external_logins();
                self.refresh_available_auths();
                self.insert_entry(&Entry::Notice(removed.notice(target)));
                if self.mark_signed_out_after_logout(target) {
                    self.insert_entry(&Entry::Notice(
                        super::login::ACTIVE_PROVIDER_SIGNED_OUT.into(),
                    ));
                    self.set_status(super::login::NO_PROVIDER_STATUS);
                } else {
                    self.set_status("logout complete");
                }
            }
            Err(error) => {
                self.insert_entry(&Entry::Error(format!(
                    "could not log out of {}: {error:#}",
                    target.provider
                )));
                self.set_status("logout failed");
            }
        }
        Ok(())
    }

    /// What follows a credential saved for `target`: this process reads
    /// the store again, shows how the daemon's fetches of the provider's
    /// model lists went, having it fetch them when it did not save the
    /// credential itself, and the daemon's sessions offer its models.
    pub(super) async fn finish_daemon_login(
        &mut self,
        target: LoginTarget,
        lists: LoginModelLists,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        let model = self.refresh_login(&target, lists, terminal).await?;
        self.resume_login(target, model, terminal).await
    }

    pub(super) async fn refresh_login(
        &mut self,
        target: &LoginTarget,
        lists: LoginModelLists,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<LoginModel> {
        // The OS store caches reads, misses included.
        AppCredentialStore::reread_external_logins();
        self.persist_default_login_auth(target);
        self.refresh_available_auths();
        if let super::host_view::View::Setup(screen) = self.window.focused_mut() {
            screen.record_login(matches!(lists, LoginModelLists::Unchecked(_)).then_some(target));
        }
        let selected = matches!(lists, LoginModelLists::Selected(_));
        let refreshed = match lists {
            LoginModelLists::Selected(refreshed)
            | LoginModelLists::Fetched(refreshed)
            | LoginModelLists::Unchecked(refreshed) => refreshed,
            LoginModelLists::Unfetched => self.fetch_login_model_lists(target, terminal).await?,
        };
        self.login_refreshes(&refreshed);
        self.model_lists_refreshed();
        Ok(selection::after_login(
            target,
            &refreshed,
            if selected {
                std::slice::from_ref(&target.auth)
            } else {
                &self.available_auths
            },
        ))
    }

    pub(super) async fn resume_login(
        &mut self,
        target: LoginTarget,
        login_model: LoginModel,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        if self.finish_decision_host_login(&target).await {
            return Ok(());
        }
        let in_use =
            target.provider == self.info.runtime.provider && target.auth == self.info.runtime.auth;
        // A signed-out session moves to the provider just signed in to,
        // asking first when that hands its conversation off.
        if in_use {
            self.info.services.auth_unavailable = None;
        }
        // Changing the API base invalidates the previous endpoint's auth id.
        // Keep the model and history, but replace that id even on a signed-in session.
        let changed_endpoint = !in_use
            && self.info.runtime.provider == target.provider
            && self.is_proxy_profile(&target.provider);
        let switched_to = if changed_endpoint && !self.info.runtime.model.is_empty() {
            Some(LoginModel::Listed(self.info.runtime.model.clone()))
        } else if self.setup_step().is_some() {
            self.setup_login_models(target, login_model);
            self.report_resting_herdr_state().await;
            return Ok(());
        } else if in_use || (self.setup_state().signed_in && !self.info.runtime.model.is_empty()) {
            None
        } else {
            Some(login_model)
        };
        let status = match switched_to {
            Some(LoginModel::Listed(model)) => {
                let reference = rho_providers::provider::model_reference(&target.provider, &model);
                let request = SwitchRequest {
                    model: rho_protocol::ModelRef {
                        provider: target.provider.clone(),
                        model,
                    },
                    auth: Some(target.auth.clone()),
                };
                match self.request_model_switch(request, SwitchTrigger::SignIn)? {
                    SwitchOutcome::Asked => format!("stored credentials for {}", target.provider),
                    SwitchOutcome::Sent => format!(
                        "stored credentials for {} and selected {reference}",
                        target.provider
                    ),
                    SwitchOutcome::Busy => format!(
                        "stored credentials for {}. Switch models with /model when you want to use it.",
                        target.provider
                    ),
                }
            }
            Some(
                reason @ (LoginModel::Choose
                | LoginModel::Ambiguous
                | LoginModel::Empty
                | LoginModel::Missing),
            ) => {
                if !matches!(reason, LoginModel::Choose | LoginModel::Ambiguous)
                    || !self.pick_login_models(&target)
                {
                    let provider = super::setup_screen::provider_name(&target);
                    let text = if reason == LoginModel::Empty {
                        format!("{provider} lists no models. Use /login to try another provider.")
                    } else {
                        format!("Couldn't load models for {provider}. Try /refresh-models, then /model.")
                    };
                    self.insert_entry(&Entry::Notice(text));
                    self.set_status_quiet("select model");
                    self.announce_held_prompt_after_login();
                }
                self.report_resting_herdr_state().await;
                return Ok(());
            }
            None if target.auth == rho_providers::provider::KEYLESS_AUTH => format!(
                "{} is ready. Switch models with /model when you want to use it.",
                target.provider
            ),
            None if in_use => format!(
                "stored credentials for {}; the session uses them from its next prompt",
                target.provider
            ),
            None => format!(
                "stored credentials for {}. Switch models with /model when you want to use it.",
                target.provider
            ),
        };
        self.set_status(status);
        self.announce_held_prompt_after_login();
        self.advance_setup_screen_after_login(terminal);
        self.report_resting_herdr_state().await;
        Ok(())
    }

    fn end_daemon_login(&mut self) {
        self.daemon_login = None;
        self.daemon_session_mut().end_login();
        // Esc already closed it when the person cancelled.
        if matches!(
            self.input_ui.composer(),
            ComposerMode::InteractivePending(_)
        ) {
            self.input_ui.set_composer(ComposerMode::Input);
        }
    }

    fn fail_daemon_login(&mut self, message: String) {
        self.fail_sign_in("login failed", message);
    }

    /// Has the daemon fetch `target`'s provider's model lists, for a login
    /// this process saved; none, said why, when the daemon could not.
    async fn fetch_login_model_lists(
        &mut self,
        target: &LoginTarget,
        terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<Vec<ModelListRefresh>> {
        self.set_status(format!("refreshing {} model list", target.provider));
        self.paint(terminal)?;
        let only = ModelRefreshTarget {
            provider: target.provider.clone(),
            auth: target.auth.clone(),
        };
        match self.daemon_session().refresh_models(Some(only)).await {
            Ok(response) => Ok(response.lists),
            Err(error) => {
                let provider = &target.provider;
                self.insert_entry(&Entry::Error(format!(
                    "stored credentials for {provider}, but could not refresh its model list: {error:#}"
                )));
                Ok(Vec::new())
            }
        }
    }

    fn daemon_session(&self) -> &super::DaemonSession {
        &self.info.session.daemon
    }

    fn daemon_session_mut(&mut self) -> &mut super::DaemonSession {
        &mut self.info.session.daemon
    }
}

#[cfg(test)]
#[path = "daemon_login_tests.rs"]
mod tests;
