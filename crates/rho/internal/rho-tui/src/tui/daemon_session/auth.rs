//! Signing the daemon in and out for the TUI (#1662): the daemon writes the
//! credential store its sessions read, so a key, a login, or a logout made
//! here applies to them from their next prompt.
//!
//! The requests go on the connection the session is attached on, never a
//! new one, since an interactive login belongs to its connection: the
//! daemon cancels it when that connection closes.

use crate::tui::daemon_failure::ask_on;
use std::sync::Arc;

use rho_protocol::{
    methods::{AuthKey, AuthLogin, AuthLoginCancel, AuthLogout, McpLogin},
    AuthKeyParams, AuthKeyResponse, AuthLoginCancelParams, AuthLoginParams, AuthLogoutParams,
    ClientEnvironment, LoginFlow, LoginId, McpLoginParams,
};
use tokio::sync::mpsc;

use super::{DaemonSession, Link, Target};
use crate::tui::daemon_events::LoginUpdate;
use rho_daemon_link::daemon_client::LoginEvent;

/// The next step of the login under way; never resolves without one.
pub(super) async fn next_login(
    logins: &mut Option<mpsc::UnboundedReceiver<LoginEvent>>,
) -> Option<LoginUpdate> {
    let event = match logins {
        Some(logins) => logins.recv().await?,
        None => std::future::pending().await,
    };
    Some(update(event))
}

/// The steps of the login under way that already arrived, without waiting.
pub(super) fn take_logins(
    logins: &mut Option<mpsc::UnboundedReceiver<LoginEvent>>,
) -> impl Iterator<Item = LoginUpdate> + '_ {
    std::iter::from_fn(move || logins.as_mut()?.try_recv().ok().map(update))
}

fn update(event: LoginEvent) -> LoginUpdate {
    match event {
        LoginEvent::Prompt { login, prompt } => LoginUpdate::Prompt { login, prompt },
        LoginEvent::Finished {
            login,
            outcome,
            refreshed,
        } => LoginUpdate::Finished {
            login,
            outcome,
            refreshed,
        },
        LoginEvent::Lost => LoginUpdate::Lost,
    }
}

impl DaemonSession {
    pub(in crate::tui) async fn credential_store_status(
        &self,
    ) -> anyhow::Result<rho_protocol::CredentialStoreStatus> {
        let link = self.connected_link().await?;
        let status =
            ask_on::<rho_protocol::methods::Status>(&link, &rho_protocol::StatusParams {}).await?;
        Ok(status.credential_store)
    }

    /// Has the daemon check `key` with its provider and save it for `auth`.
    pub(in crate::tui) async fn save_key(
        &self,
        auth: &str,
        key: String,
    ) -> anyhow::Result<AuthKeyResponse> {
        let params = AuthKeyParams {
            auth: auth.to_owned(),
            key,
            environment: ClientEnvironment::of_this_process(),
        };
        let link = self.connected_link().await?;
        Ok(ask_on::<AuthKey>(&link, &params).await?)
    }

    /// Has the daemon delete `auth`'s saved credentials.
    pub(in crate::tui) async fn sign_out(&self, auth: &str) -> anyhow::Result<()> {
        let params = AuthLogoutParams {
            auth: auth.to_owned(),
            environment: ClientEnvironment::of_this_process(),
        };
        let link = self.connected_link().await?;
        ask_on::<AuthLogout>(&link, &params).await?;
        Ok(())
    }

    /// Starts a provider login. Even the first step arrives as a
    /// `DaemonView::Login`: acquiring a device code can take a round trip.
    pub(in crate::tui) async fn start_login(
        &mut self,
        auth: &str,
        flow: LoginFlow,
    ) -> anyhow::Result<LoginId> {
        let params = AuthLoginParams {
            auth: auth.to_owned(),
            flow: Some(flow),
            environment: ClientEnvironment::of_this_process(),
        };
        self.start_relayed_login(async |link: Arc<Link>| {
            Ok(ask_on::<AuthLogin>(&link, &params).await?.login)
        })
        .await
    }

    pub(in crate::tui) async fn start_setup_login(
        &mut self,
        params: rho_protocol::ProviderSetupParams,
    ) -> anyhow::Result<LoginId> {
        self.start_relayed_login(async |link: Arc<Link>| {
            match ask_on::<rho_protocol::methods::ProviderSetup>(&link, &params).await? {
                rho_protocol::ProviderSetupResponse::LoginStarted { login } => Ok(login),
                rho_protocol::ProviderSetupResponse::Invalid { message, .. } => {
                    anyhow::bail!(message)
                }
                _ => anyhow::bail!("Update Rho to use this sign-in method."),
            }
        })
        .await
    }

    /// Starts MCP server `identity`'s OAuth sign-in in the daemon, on the
    /// daemon's own loopback listener, which this machine's browser
    /// reaches. Its steps all arrive as `DaemonView::Login`: the first
    /// waits on the server's metadata and registration, for up to a
    /// minute, which the TUI does not sit through.
    pub(in crate::tui) async fn start_mcp_login(
        &mut self,
        identity: &str,
    ) -> anyhow::Result<LoginId> {
        let params = McpLoginParams::new(identity, ClientEnvironment::of_this_process());
        self.start_relayed_login(async |link: Arc<Link>| {
            Ok(ask_on::<McpLogin>(&link, &params).await?.login)
        })
        .await
    }

    /// Listens for a login's steps, then has `start` start it. Listening
    /// first, so its first step cannot arrive before anything reads it.
    async fn start_relayed_login(
        &mut self,
        start: impl AsyncFnOnce(Arc<Link>) -> anyhow::Result<LoginId>,
    ) -> anyhow::Result<LoginId> {
        let link = self.connected_link().await?;
        let (sender, logins) = mpsc::unbounded_channel();
        self.daemon.route_login(sender);
        self.logins = Some(logins);
        start(link).await.inspect_err(|_| self.end_login())
    }

    /// Stops listening for the login that ended.
    pub(in crate::tui) fn end_login(&mut self) {
        self.daemon.unroute_login();
        self.logins = None;
    }

    /// Asks the daemon to cancel `login`. Its end still arrives as a view:
    /// a login its provider approved first is saved all the same.
    pub(in crate::tui) fn cancel_login(&self, login: LoginId) {
        let link = match &*self.target.borrow() {
            Target::Attached { link, .. } => Some(Arc::clone(link)),
            Target::Unopened => None,
            Target::Reconnecting | Target::Ended => return,
        };
        let daemon = Arc::clone(&self.daemon);
        tokio::spawn(async move {
            // Before the session opened, the login runs on the daemon's
            // own connection.
            let Some(link) = (match link {
                Some(link) => Some(link),
                None => daemon.current().await,
            }) else {
                return;
            };
            let _ = ask_on::<AuthLoginCancel>(&link, &AuthLoginCancelParams { login }).await;
        });
    }
}
