//! `rho/auth/login` and `rho/auth/login_cancel`: interactive logins the
//! daemon runs for a client and relays to it (#1662).
//!
//! The provider's own flow runs here, the one the TUI's `/login` and ACP's
//! `authenticate` start in their processes until they become daemon clients
//! (#1667, #1670), with no browser: its prompt goes to the client that
//! asked, which opens the URL. `login/drive.rs` drives the flow, as it does
//! for the in-process logins. Once the provider approves, the daemon saves
//! the credential to the store its config selects then, so every session it
//! runs uses it from its next prompt, fetches the provider's model lists
//! with it ([`super::models`]), and refreshes the sessions' options and the
//! clients' model lists ([`super::auth::credentials_changed`]).
//!
//! An MCP server's OAuth sign-in (`rho/mcp/login`) runs in `mcp_logins.rs`
//! and takes its place here beside them: one per server at a time, stopped
//! by the same `rho/auth/login_cancel`. So does the sign-in of a runtime's
//! agent (`rho/runtime/login`), in `runtime_logins.rs`: one per runtime.
//!
//! One login per auth profile runs at a time, whichever client started it,
//! so two cannot race to save one profile or to bind one callback port.
//! That also bounds how many run at once by the profiles that take an
//! interactive login (eight built in: Codex, GitHub Copilot, Kimi, Meta,
//! SpaceXSI, Ollama Cloud, OpenRouter, and Bedrock's AWS login), so no
//! other limit is needed.
//!
//! A login ends when the provider approves or fails, a client cancels it,
//! or the connection that started it closes. Ending drops the provider's
//! flow, which closes a browser login's callback port.

use std::{
    collections::HashMap,
    future::Future,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use rho_protocol::{
    login_relay, AuthLoginCancelParams, AuthLoginCancelResponse, AuthLoginParams,
    AuthLoginResponse, ErrorCode, LoginFlow, LoginId, LoginOutcome, LoginRelay, LoginStream,
    McpLoginCompleteParams, McpLoginCompleteResponse, ModelListRefresh, RpcError,
    RuntimeLoginCodeParams, RuntimeLoginCodeResponse,
};
use rho_providers::{
    auth::{
        browser::BrowserAvailability,
        login_dispatch::{AuthenticationMethod, ProviderAuthentication},
    },
    credentials::CredentialStore,
    provider::{self, ProviderDescriptor},
};
use rho_sdk::CancellationToken;
use tokio::sync::{oneshot, watch};

use super::{
    auth::{client_credentials, credentials_changed, off_workers, repository},
    machine_update::stopping,
    models::refresh_after_sign_in,
    sessions::Sessions,
};
use crate::app::login::drive::{self, Approval};
use rho_daemon_link::{
    daemon::Shutdown,
    login_wire::{flow_from_wire, prompt_to_wire},
};
use rho_other_agents::agent_runtime::AgentRuntime;
use rho_sessions::{
    app::credential_writes::{self, CredentialWrite},
    config::Config,
    tools::mcp::ClientCallback,
};

/// The logins under way.
pub(super) struct Logins {
    /// One login per auth profile, MCP server and runtime at a time.
    under_way: Mutex<HashMap<LoginKey, UnderWay>>,
    /// Told each time one gave up its place.
    ended: watch::Sender<()>,
    /// Requested once the daemon stops: no runtime's agent starts to sign
    /// in after it.
    shutdown: Shutdown,
}

/// What a login signs in.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum LoginKey {
    /// An auth profile, by id.
    Auth(&'static str),
    /// An MCP server of `config.toml`, by identity (`mcp_logins.rs`).
    McpServer(String),
    /// The agent of a runtime (`runtime_logins.rs`).
    Runtime(AgentRuntime),
}

/// One login under way.
struct UnderWay {
    login: LoginId,
    cancel: CancellationToken,
    /// What it waits for its client to hand over, if anything.
    from_client: Option<FromClient>,
}

/// What a login takes from its client once its URL is out.
pub(super) enum FromClient {
    /// An MCP login's end of `rho/mcp/login/complete`, when its browser
    /// comes back to its client.
    Redirect(ClientCallback),
    /// Takes the code of `rho/runtime/login_code`, one.
    Code(oneshot::Sender<String>),
}

impl Logins {
    /// None yet, for a daemon that `shutdown` stops.
    pub(super) fn new(shutdown: Shutdown) -> Self {
        Self {
            under_way: Mutex::new(HashMap::new()),
            ended: watch::Sender::new(()),
            shutdown,
        }
    }

    /// Starts `params`' login in a task of its own, which relays it to the
    /// stream this returns, and saves its credential before telling every
    /// one of `sessions` (see the module docs).
    pub(super) async fn start(
        self: &Arc<Self>,
        params: AuthLoginParams,
        sessions: Arc<Sessions>,
    ) -> Result<(AuthLoginResponse, LoginStream), RpcError> {
        let AuthLoginParams {
            auth,
            flow,
            environment,
        } = params;
        let flow = flow.unwrap_or_default();
        let credentials = client_credentials(&environment)?;
        let target = off_workers(move || LoginAuth::resolve(&auth, credentials)).await??;
        self.begin(target, flow, sessions)
    }

    pub(super) async fn start_setup(
        self: &Arc<Self>,
        draft: super::providers::draft::Draft,
        flow: LoginFlow,
        sessions: Arc<Sessions>,
    ) -> Result<(AuthLoginResponse, LoginStream), RpcError> {
        let target = off_workers(move || {
            let mut target = LoginAuth::resolve(&draft.auth, draft.credentials)?;
            if let Some(aws) = &mut target.aws {
                if aws.recorded != draft.original.login_record(&draft.provider) {
                    return Err(RpcError::new(
                        ErrorCode::ConfigConflict,
                        "Settings changed elsewhere. Reopen to review before saving.",
                    ));
                }
                let (region, profile) = draft.config.providers.bedrock_login().unwrap_or_default();
                aws.region = region.map(str::to_owned);
                aws.profile = profile.map(str::to_owned);
            }
            Ok::<_, RpcError>(target)
        })
        .await??;
        self.begin(target, flow, sessions)
    }

    fn begin(
        self: &Arc<Self>,
        target: LoginAuth,
        flow: LoginFlow,
        sessions: Arc<Sessions>,
    ) -> Result<(AuthLoginResponse, LoginStream), RpcError> {
        let login = LoginId::new(uuid::Uuid::new_v4().to_string());
        let cancel = CancellationToken::new();
        let slot = self.claim(LoginKey::Auth(target.auth), &login, &cancel)?;
        let (relay, stream) = login_relay();
        tracing::info!(target: "rho_coding_agent::app::daemon_host::logins", auth = target.auth, "login started");
        tokio::spawn(run(target, flow, cancel, relay, slot, sessions));
        Ok((AuthLoginResponse { login }, stream))
    }

    /// How many logins are under way, which keep an upgrade waiting: the
    /// restart would end them.
    pub(super) fn under_way(&self) -> usize {
        self.lock().len()
    }

    /// Asks login `params.login` to stop; its task tells its client how it
    /// ended.
    pub(super) fn cancel(
        &self,
        params: AuthLoginCancelParams,
    ) -> Result<AuthLoginCancelResponse, RpcError> {
        let under_way = self.lock();
        let Some(found) = under_way
            .values()
            .find(|under_way| under_way.login == params.login)
        else {
            return Err(RpcError::new(
                ErrorCode::LoginNotFound,
                format!("no login under way has the id {}", params.login),
            ));
        };
        found.cancel.cancel();
        Ok(AuthLoginCancelResponse {})
    }

    /// Resolves once the sign-ins of runtimes' agents, which each end as
    /// the daemon's stop is requested ([`Self::stopping`]), have ended their
    /// programs, for that daemon: a restart keeps the daemon's children.
    pub(super) async fn agents_stopped(&self) {
        let mut ended = self.ended.subscribe();
        loop {
            let running = self
                .lock()
                .keys()
                .any(|key| matches!(key, LoginKey::Runtime(_)));
            if !running {
                return;
            }
            // Never fails: `self` holds the sender.
            let _ = ended.changed().await;
        }
    }

    /// Resolves once the daemon's stop is requested.
    pub(super) async fn stopping(&self) {
        self.shutdown.requested().await;
    }

    /// Records login `login` as `key`'s, unless one is already under way.
    pub(super) fn claim(
        self: &Arc<Self>,
        key: LoginKey,
        login: &LoginId,
        cancel: &CancellationToken,
    ) -> Result<Slot, RpcError> {
        let mut under_way = self.lock();
        // Under the lock, so none starts once `agents_stopped` looked.
        if matches!(key, LoginKey::Runtime(_)) && self.shutdown.is_requested() {
            return Err(stopping("signs nothing in"));
        }
        if under_way.contains_key(&key) {
            let what = match &key {
                LoginKey::Auth(auth) => format!("'{auth}'"),
                LoginKey::McpServer(identity) => format!("MCP server `{identity}`"),
                LoginKey::Runtime(runtime) => {
                    return Err(RpcError::new(
                        ErrorCode::LoginBusy,
                        format!(
                            "a sign-in or sign-out is already running for {}",
                            runtime.display_name()
                        ),
                    ))
                }
            };
            return Err(RpcError::new(
                ErrorCode::LoginBusy,
                format!(
                    "the daemon is already signing in to {what}; wait for that login to finish"
                ),
            ));
        }
        under_way.insert(
            key.clone(),
            UnderWay {
                login: login.clone(),
                cancel: cancel.clone(),
                from_client: None,
            },
        );
        Ok(Slot {
            logins: Arc::clone(self),
            key,
        })
    }

    /// Lets the login under way for `key` take what its client hands over.
    /// `key` is the login's own, which no other login holds while it runs.
    pub(super) fn take_from_client(&self, key: &LoginKey, from_client: FromClient) {
        if let Some(under_way) = self.lock().get_mut(key) {
            under_way.from_client = Some(from_client);
        }
    }

    /// Hands the code a person pasted to the sign-in `params.login` of a
    /// runtime's agent, which waits for one until it takes it.
    /// `runtime_logins` checked the code.
    pub(super) fn hand_code(
        &self,
        params: RuntimeLoginCodeParams,
    ) -> Result<RuntimeLoginCodeResponse, RpcError> {
        let waiting = self
            .lock()
            .values_mut()
            .find(|under_way| under_way.login == params.login)
            .and_then(|under_way| {
                under_way
                    .from_client
                    .take_if(|from_client| matches!(from_client, FromClient::Code(_)))
            });
        let taken = match waiting {
            // Fails when the login ended on the same instant.
            Some(FromClient::Code(sender)) => sender.send(params.code).is_ok(),
            Some(FromClient::Redirect(_)) | None => false,
        };
        if !taken {
            return Err(RpcError::new(
                ErrorCode::LoginNotFound,
                format!("no login waiting for a code has the id {}", params.login),
            ));
        }
        Ok(RuntimeLoginCodeResponse::default())
    }

    /// Hands the redirect a client's listener received to the MCP login
    /// `params.login`, once it matches the login's listener and state; a
    /// redirect that does not leaves the login waiting for the right one.
    pub(super) fn complete(
        &self,
        params: McpLoginCompleteParams,
    ) -> Result<McpLoginCompleteResponse, RpcError> {
        let mut under_way = self.lock();
        let callback = under_way
            .values_mut()
            .find(|under_way| under_way.login == params.login)
            .and_then(|under_way| match &mut under_way.from_client {
                Some(FromClient::Redirect(callback)) => Some(callback),
                Some(FromClient::Code(_)) | None => None,
            })
            .filter(|callback| callback.waiting())
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::LoginNotFound,
                    format!(
                        "no MCP login waiting for its client's redirect has the id {}",
                        params.login
                    ),
                )
            })?;
        callback
            .hand_over(params.callback_url)
            .map_err(|mismatch| RpcError::new(ErrorCode::InvalidParams, mismatch.to_string()))?;
        Ok(McpLoginCompleteResponse::new())
    }

    /// Nothing panics while holding the lock, so a poisoned one is still
    /// consistent.
    fn lock(&self) -> MutexGuard<'_, HashMap<LoginKey, UnderWay>> {
        self.under_way
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// A login's place in [`Logins`], given up when dropped, however the
/// login's task ends, a panic included.
pub(super) struct Slot {
    logins: Arc<Logins>,
    key: LoginKey,
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.logins.lock().remove(&self.key);
        self.logins.ended.send_replace(());
    }
}

/// An auth profile that takes an interactive login.
struct LoginAuth {
    auth: &'static str,
    /// What the provider calls itself in a login, such as `Codex`.
    provider_label: &'static str,
    descriptor: &'static ProviderDescriptor,
    /// The credentials of the client that started the login, which the
    /// approved credential is saved to.
    credentials: Arc<dyn CredentialStore>,
    /// For an AWS login, the profile and region `[providers.aws-bedrock]`
    /// records.
    aws: Option<drive::AwsLoginTarget>,
}

impl LoginAuth {
    /// Checks that `auth` takes an interactive login whose credential the
    /// daemon's sessions would read, and that the daemon can reach the
    /// store it would save it in. Loads the config and its store first, as
    /// every credential write does. Blocks.
    fn resolve(auth: &str, credentials: Arc<dyn CredentialStore>) -> Result<Self, RpcError> {
        let config = credential_writes::load_config_and_store(&repository())?;
        let invalid = |message: String| RpcError::new(ErrorCode::InvalidParams, message);
        let Some((descriptor, mode)) = provider::resolve_auth_mode(auth) else {
            return Err(invalid(format!("unknown auth profile '{auth}'")));
        };
        let method =
            ProviderAuthentication::method(mode.id).map_err(|error| invalid(error.to_string()))?;
        let provider_label = match method {
            AuthenticationMethod::Interactive { provider_label } => provider_label,
            AuthenticationMethod::ApiKey { .. } => {
                return Err(invalid(format!(
                    "'{auth}' takes an API key; send it with rho/auth/key"
                )));
            }
            AuthenticationMethod::None => {
                return Err(invalid(format!("'{auth}' needs no sign-in")));
            }
        };
        // A credential in the client's environment wins over a saved one,
        // so the login would change nothing for its sessions.
        credential_writes::refuse_environment_override(
            mode.id,
            CredentialWrite::Login,
            credentials.as_ref(),
        )?;
        // The credential is saved only once the provider approved, so a
        // store that would not take it is refused before the user is asked.
        // An AWS login saves none.
        if !matches!(mode.auth_kind, provider::ProviderAuthKind::AwsCli { .. }) {
            credential_writes::refuse_unreachable_store(credentials.as_ref())?;
        }
        let aws = matches!(mode.auth_kind, provider::ProviderAuthKind::AwsCli { .. }).then(|| {
            let (region, profile) = config.providers.bedrock_login().unwrap_or_default();
            drive::AwsLoginTarget {
                profile: profile.map(str::to_owned),
                region: region.map(str::to_owned),
                recorded: config.providers.login_record(descriptor.name),
            }
        });
        Ok(Self {
            auth: mode.id,
            provider_label,
            descriptor,
            credentials,
            aws,
        })
    }
}

/// Runs one login to its end and tells its client how it ended: `wait`
/// under [`until_stopped`], then `finish` as [`conclude`] does.
pub(super) async fn drive_login<T>(
    slot: Slot,
    cancel: CancellationToken,
    relay: LoginRelay,
    subject: &str,
    wait: impl AsyncFnOnce(&LoginRelay) -> Result<T, LoginOutcome>,
    finish: impl AsyncFnOnce(T) -> Result<Vec<ModelListRefresh>, LoginOutcome>,
) {
    let waited = until_stopped(&cancel, &relay, wait(&relay)).await;
    conclude(slot, relay, subject, waited, finish).await;
}

/// Why a login's wait for its person gave nothing.
pub(super) enum Unfinished {
    /// It ended so, a cancel included.
    Ended(LoginOutcome),
    /// The client that started it left.
    ClientLeft,
    /// The daemon stops, which its client is told on its own.
    DaemonStops,
}

/// Waits for `wait`, which a cancel or the client's leaving stops by
/// dropping it.
pub(super) async fn until_stopped<T>(
    cancel: &CancellationToken,
    relay: &LoginRelay,
    wait: impl Future<Output = Result<T, LoginOutcome>>,
) -> Result<T, Unfinished> {
    tokio::select! {
        // A wait that is over wins, so a login the person approved is saved
        // even when a cancel or a disconnect lands on the same poll.
        biased;
        waited = wait => waited.map_err(Unfinished::Ended),
        () = cancel.cancelled() => Err(Unfinished::Ended(LoginOutcome::Cancelled)),
        () = relay.closed() => Err(Unfinished::ClientLeft),
    }
}

/// Ends a login whose wait gave `waited` and tells its client how it ended,
/// once `finish` is done with what the wait gave, which nothing stops, so
/// what the person approved is saved even when they cancel a moment later.
/// `subject` names the login in the log. The login's `slot` is given up
/// before the client hears the end, so a login it starts next is not
/// refused as busy. A client that left hears nothing, since nobody is left
/// to read it.
pub(super) async fn conclude<T>(
    slot: Slot,
    relay: LoginRelay,
    subject: &str,
    waited: Result<T, Unfinished>,
    finish: impl AsyncFnOnce(T) -> Result<Vec<ModelListRefresh>, LoginOutcome>,
) {
    let ended = match waited {
        Ok(value) => finish(value).await,
        Err(Unfinished::Ended(outcome)) => Err(outcome),
        Err(Unfinished::DaemonStops) => {
            tracing::info!(target: "rho_coding_agent::app::daemon_host::logins", login = subject, "login cancelled: the daemon stops");
            return;
        }
        Err(Unfinished::ClientLeft) => {
            tracing::info!(target: "rho_coding_agent::app::daemon_host::logins",
                login = subject,
                "login cancelled: the client that started it left"
            );
            return;
        }
    };
    match &ended {
        Ok(_) => {
            tracing::info!(target: "rho_coding_agent::app::daemon_host::logins", login = subject, "login succeeded")
        }
        Err(LoginOutcome::Cancelled) => {
            tracing::info!(target: "rho_coding_agent::app::daemon_host::logins", login = subject, "login cancelled")
        }
        Err(_) => {
            tracing::info!(target: "rho_coding_agent::app::daemon_host::logins", login = subject, "login failed")
        }
    }
    drop(slot);
    match ended {
        Ok(refreshed) => relay.finish(LoginOutcome::Succeeded { refreshed }),
        Err(outcome) => relay.finish(outcome),
    }
}

/// Runs one provider login to its end. Saving is not cancelled: once the
/// provider approved, the credential is saved and the login reports it.
async fn run(
    target: LoginAuth,
    flow: LoginFlow,
    cancel: CancellationToken,
    relay: LoginRelay,
    slot: Slot,
    sessions: Arc<Sessions>,
) {
    let auth = target.auth;
    drive_login(
        slot,
        cancel,
        relay,
        auth,
        async |relay: &LoginRelay| {
            // The client opens the URL, so the daemon launches no browser.
            drive::approve(
                target.credentials.as_ref(),
                auth,
                flow_from_wire(flow),
                BrowserAvailability::Headless,
                target.aws.as_ref(),
                |prompt| relay.prompt(prompt_to_wire(prompt)),
            )
            .await
            .map_err(|error| LoginOutcome::Failed {
                message: format!("the {} login failed: {error}", target.provider_label),
            })
        },
        async |approval| {
            save(&target, approval, &sessions)
                .await
                .map_err(|message| LoginOutcome::Failed { message })
        },
    )
    .await;
}

/// Saves what the provider approved to the store the daemon's config
/// selects now, records the login of a provider logged in through its
/// endpoint as `rho login` always has, fetches the provider's model lists
/// with the new credential, and tells every session. The fetches' reports
/// once saved, or why the save failed, for a person.
async fn save(
    target: &LoginAuth,
    approval: Approval,
    sessions: &Sessions,
) -> Result<Vec<ModelListRefresh>, String> {
    let descriptor = *target.descriptor;
    let credentials = Arc::clone(&target.credentials);
    let saved = off_workers(move || -> anyhow::Result<Config> {
        // The config may have chosen another store since the login started.
        let config = credential_writes::load_config_and_store(&repository())?;
        // A provider that sends no confirmation (Ollama Cloud's device key)
        // already told the user what to approve in its prompt.
        approval.save(descriptor, &repository(), credentials.as_ref())?;
        // Read back what the login recorded (Bedrock's region), so the model
        // lists are fetched where the sessions will go.
        Ok(repository().load().unwrap_or(config))
    })
    .await;
    let auth = target.auth;
    let saved = match saved {
        Ok(Ok(config)) => {
            tracing::info!(target: "rho_coding_agent::app::daemon_host::logins", auth, "login saved");
            Ok(refresh_after_sign_in(auth, Arc::clone(&target.credentials), &config).await)
        }
        Ok(Err(error)) => {
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::logins", auth, "could not save a login: {error:#}");
            Err(format!(
                "could not save the {} credentials: {error:#}",
                target.provider_label
            ))
        }
        Err(error) => Err(error.message),
    };
    // Even a failed save may have written part of an entry.
    credentials_changed(sessions).await;
    saved
}
