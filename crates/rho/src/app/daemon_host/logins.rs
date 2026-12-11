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
//! by the same `rho/auth/login_cancel`.
//!
//! One login per auth profile runs at a time, whichever client started it,
//! so two cannot race to save one profile or to bind one callback port.
//! That also bounds how many run at once by the profiles that take an
//! interactive login (seven built in: Codex, GitHub Copilot, Kimi, Meta,
//! SpaceXSI, Ollama Cloud, and OpenRouter), so no other limit is needed.
//!
//! A login ends when the provider approves or fails, a client cancels it,
//! or the connection that started it closes. Ending drops the provider's
//! flow, which closes a browser login's callback port.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use rho_protocol::{
    login_relay, AuthLoginCancelParams, AuthLoginCancelResponse, AuthLoginParams,
    AuthLoginResponse, ErrorCode, LoginFlow, LoginId, LoginOutcome, LoginRelay, LoginStream,
    McpLoginCompleteParams, McpLoginCompleteResponse, ModelListRefresh, RpcError,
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

use super::{
    auth::{client_credentials, credentials_changed, off_workers, repository},
    models::refresh_after_sign_in,
    sessions::Sessions,
};
use crate::{
    app::{
        credential_writes::{self, CredentialWrite},
        login::{
            drive::{self, Approval},
            relay_wire::{flow_from_wire, prompt_to_wire},
        },
    },
    config::Config,
    tools::mcp::ClientCallback,
};

/// The logins under way.
pub(super) struct Logins {
    /// One login per auth profile, and per MCP server, at a time.
    under_way: Mutex<HashMap<LoginKey, UnderWay>>,
}

/// What a login signs in.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum LoginKey {
    /// An auth profile, by id.
    Auth(&'static str),
    /// An MCP server of `config.toml`, by identity (`mcp_logins.rs`).
    McpServer(String),
}

/// One login under way.
struct UnderWay {
    login: LoginId,
    cancel: CancellationToken,
    /// An MCP login's end of `rho/mcp/login/complete`, when its browser
    /// comes back to its client, once its URL is out.
    from_client: Option<ClientCallback>,
}

impl Logins {
    pub(super) fn new() -> Self {
        Self {
            under_way: Mutex::new(HashMap::new()),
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
        let login = LoginId::new(uuid::Uuid::new_v4().to_string());
        let cancel = CancellationToken::new();
        let slot = self.claim(LoginKey::Auth(target.auth), &login, &cancel)?;
        let (relay, stream) = login_relay();
        tracing::info!(auth = target.auth, "login started");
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

    /// Records login `login` as `key`'s, unless one is already under way.
    pub(super) fn claim(
        self: &Arc<Self>,
        key: LoginKey,
        login: &LoginId,
        cancel: &CancellationToken,
    ) -> Result<Slot, RpcError> {
        let mut under_way = self.lock();
        if under_way.contains_key(&key) {
            let what = match &key {
                LoginKey::Auth(auth) => format!("'{auth}'"),
                LoginKey::McpServer(identity) => format!("MCP server `{identity}`"),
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

    /// Lets the login under way for `key` take the redirect its client
    /// hands over.
    /// `key` is the login's own, which no other login holds while it runs.
    pub(super) fn take_from_client(&self, key: &LoginKey, callback: ClientCallback) {
        if let Some(under_way) = self.lock().get_mut(key) {
            under_way.from_client = Some(callback);
        }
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
            .and_then(|under_way| under_way.from_client.as_mut())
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
}

impl LoginAuth {
    /// Checks that `auth` takes an interactive login whose credential the
    /// daemon's sessions would read, and that the daemon can reach the
    /// store it would save it in. Loads the config and its store first, as
    /// every credential write does. Blocks.
    fn resolve(auth: &str, credentials: Arc<dyn CredentialStore>) -> Result<Self, RpcError> {
        credential_writes::load_config_and_store(&repository())?;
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
        credential_writes::refuse_unreachable_store(credentials.as_ref())?;
        Ok(Self {
            auth: mode.id,
            provider_label,
            descriptor,
            credentials,
        })
    }
}

/// Runs one login to its end and tells its client how it ended: `wait`,
/// which a cancel or the client's leaving stops, then `finish` with what it
/// gave, which nothing stops, so what the person approved is saved even
/// when they cancel a moment later. `subject` names the login in the log.
/// The login's `slot` is given up before the client hears the end, so a
/// login it starts next is not refused as busy. A client that left hears
/// nothing, since nobody is left to read it.
pub(super) async fn drive_login<T>(
    slot: Slot,
    cancel: CancellationToken,
    relay: LoginRelay,
    subject: &str,
    wait: impl AsyncFnOnce(&LoginRelay) -> Result<T, LoginOutcome>,
    finish: impl AsyncFnOnce(T) -> Result<Vec<ModelListRefresh>, LoginOutcome>,
) {
    let waited = tokio::select! {
        // A wait that is over wins, so a login the person approved is saved
        // even when a cancel or a disconnect lands on the same poll.
        biased;
        waited = wait(&relay) => waited,
        () = cancel.cancelled() => Err(LoginOutcome::Cancelled),
        () = relay.closed() => {
            tracing::info!(login = subject, "login cancelled: the client that started it left");
            return;
        }
    };
    let ended = match waited {
        Ok(value) => finish(value).await,
        Err(outcome) => Err(outcome),
    };
    match &ended {
        Ok(_) => tracing::info!(login = subject, "login succeeded"),
        Err(LoginOutcome::Cancelled) => tracing::info!(login = subject, "login cancelled"),
        Err(_) => tracing::info!(login = subject, "login failed"),
    }
    drop(slot);
    match ended {
        Ok(refreshed) => relay.succeed(refreshed),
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
        Ok(config)
    })
    .await;
    let auth = target.auth;
    let saved = match saved {
        Ok(Ok(config)) => {
            tracing::info!(auth, "login saved");
            Ok(refresh_after_sign_in(auth, target.credentials.as_ref(), &config).await)
        }
        Ok(Err(error)) => {
            tracing::warn!(auth, "could not save a login: {error:#}");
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
