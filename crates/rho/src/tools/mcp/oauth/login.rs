//! One browser sign-in to one MCP server: the authorization code flow with
//! PKCE, started only when a person chose to sign in.
//!
//! [`McpLogin::start`] discovers the server's authorization server, registers
//! a client unless the config names one, and builds the authorization URL
//! for the person to open. The browser comes back to a loopback redirect:
//! the listener this process binds ([`Redirect::Loopback`]), or one the
//! client runs on its own machine ([`Redirect::Client`]), which hands the
//! redirect over. Either way this process keeps the PKCE verifier, checks
//! the CSRF state, exchanges the code, and stores the tokens.

use std::{collections::HashMap, net::IpAddr, sync::Arc};

use anyhow::{bail, Context};
use http::{HeaderName, HeaderValue};
use rmcp::transport::auth::{
    AuthorizationCallback, AuthorizationManager, OAuthClientConfig, WWWAuthenticateParams,
};
use tokio::sync::oneshot;

use super::{
    authorization_trace_origin,
    callback::{redirect_state, LoopbackRedirect},
    discover_server, Discovery, Lookup, DISCOVERY_BUDGET,
};
use crate::tools::mcp::config::McpOAuthConfig;

/// Client name offered during dynamic client registration.
const CLIENT_NAME: &str = "Rho";
/// A browser login involves a person. Five minutes is the usual grant window;
/// past that the login fails rather than waiting forever.
pub(crate) const LOGIN_BUDGET: std::time::Duration = std::time::Duration::from_secs(300);

/// One server as a sign-in reaches it.
pub(crate) struct McpServerAuth<'a> {
    pub(crate) identity: &'a str,
    pub(crate) url: &'a str,
    pub(crate) config: &'a McpOAuthConfig,
    /// Its configured headers, sent with the unauthenticated request whose
    /// 401 starts discovery.
    pub(crate) headers: &'a HashMap<HeaderName, HeaderValue>,
    /// Where its tokens are kept: the credentials of the sessions it runs in.
    pub(crate) tokens: Arc<dyn rho_providers::credentials::CredentialStore>,
}

/// Where the browser comes back to once the person approved.
#[derive(Clone, Debug)]
pub(crate) enum Redirect {
    /// A listener this process binds on its own loopback.
    Loopback,
    /// A listener the client runs on its own machine, where its browser is.
    Client(ClientRedirect),
}

/// A client's loopback listener, as RFC 8252 asks of a native app's
/// redirect: plain `http` to a loopback IP literal with an explicit port,
/// on the exact callback path, and nothing else.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ClientRedirect(url::Url);

/// Why a client's redirect address was refused.
#[derive(Debug, thiserror::Error)]
#[error("redirect_uri must be http://127.0.0.1:<port>{path} or http://[::1]:<port>{path}", path = super::callback::CALLBACK_PATH)]
pub(crate) struct InvalidRedirect;

impl ClientRedirect {
    pub(crate) fn parse(text: &str) -> Result<Self, InvalidRedirect> {
        let url = url::Url::parse(text).map_err(|_| InvalidRedirect)?;
        let loopback = match url.host() {
            Some(url::Host::Ipv4(ip)) => IpAddr::V4(ip) == IpAddr::from([127, 0, 0, 1]),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            Some(url::Host::Domain(_)) | None => false,
        };
        let plain = url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none();
        if url.scheme() != "http"
            || !loopback
            || url.port().is_none()
            || url.path() != super::callback::CALLBACK_PATH
            || !plain
        {
            return Err(InvalidRedirect);
        }
        Ok(Self(url))
    }

    fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

/// A login's end of `rho/mcp/login/complete`: what a redirect its client
/// hands over must match, the login's listener address and path and its
/// CSRF state, and where the one that does goes.
#[derive(Debug)]
pub(crate) struct ClientCallback {
    redirect: ClientRedirect,
    state: String,
    /// Taken by the first redirect that matches.
    sender: Option<oneshot::Sender<String>>,
}

/// Why a handed-over redirect is not this login's.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum CallbackMismatch {
    #[error("the redirect is not to this login's redirect_uri")]
    Elsewhere,
    #[error("the redirect's state does not match this login's")]
    WrongState,
}

impl ClientCallback {
    fn new(redirect: ClientRedirect, state: String) -> (Self, oneshot::Receiver<String>) {
        let (sender, receiver) = oneshot::channel();
        let callback = Self {
            redirect,
            state,
            sender: Some(sender),
        };
        (callback, receiver)
    }

    /// Whether the login still waits for its client's redirect.
    pub(crate) fn waiting(&self) -> bool {
        self.sender.is_some()
    }

    /// Checks that `callback_url` came back to this login's listener with
    /// its state, as this process's own listener checks a browser's
    /// request.
    pub(crate) fn check(&self, callback_url: &str) -> Result<(), CallbackMismatch> {
        let url = url::Url::parse(callback_url).map_err(|_| CallbackMismatch::Elsewhere)?;
        let expected = &self.redirect.0;
        if url.scheme() != expected.scheme()
            || url.host() != expected.host()
            || url.port() != expected.port()
            || url.path() != expected.path()
        {
            return Err(CallbackMismatch::Elsewhere);
        }
        match redirect_state(&url) {
            Some(state) if state == self.state => Ok(()),
            Some(_) | None => Err(CallbackMismatch::WrongState),
        }
    }

    /// Hands `callback_url` to the login once [`Self::check`] accepts it.
    /// A mismatch leaves the login waiting for the right one.
    pub(crate) fn hand_over(&mut self, callback_url: String) -> Result<(), CallbackMismatch> {
        self.check(&callback_url)?;
        if let Some(sender) = self.sender.take() {
            // The login reads it, unless it ended on the same instant.
            let _ = sender.send(callback_url);
        }
        Ok(())
    }
}

/// What discovery found that a sign-in starts from.
pub(super) struct Found<'a> {
    pub(super) manager: AuthorizationManager,
    /// The server's 401 `WWW-Authenticate`, if it sent one.
    pub(super) challenge: Option<&'a str>,
    /// The scopes its authorization server lists.
    pub(super) scopes_supported: Option<&'a [String]>,
}

/// A sign-in whose authorization URL is ready for the person to open.
pub(crate) struct McpLogin {
    manager: AuthorizationManager,
    url: String,
    back: Back,
    /// Its end of `rho/mcp/login/complete`, for a login whose browser comes
    /// back to the client, until the daemon takes it.
    client_callback: Option<ClientCallback>,
}

/// Where this sign-in's browser comes back.
enum Back {
    /// This process's listener, which checks the state itself.
    Loopback {
        listener: LoopbackRedirect,
        state: String,
    },
    /// The client's, whose redirect arrives once [`ClientCallback`]
    /// accepted it.
    Client(oneshot::Receiver<String>),
}

impl McpLogin {
    /// Discovers `server`'s authorization server and prepares the sign-in.
    /// A person chose to sign in, so the server is discovered from the
    /// well-known paths even when it let an unauthenticated request in.
    pub(crate) async fn start(
        server: &McpServerAuth<'_>,
        redirect: Redirect,
    ) -> anyhow::Result<Self> {
        let Discovery::Found {
            manager,
            challenge,
            scopes_supported,
        } = discover_server(server, Lookup::Always).await?
        else {
            bail!("`{}` published no OAuth metadata", server.identity);
        };
        let found = Found {
            manager: *manager,
            challenge: challenge.as_deref(),
            scopes_supported: scopes_supported.as_deref(),
        };
        Self::begin(server, found, redirect).await
    }

    /// Registers a client unless the config names one, and builds the
    /// authorization URL with the scopes [`requested_scopes`] picks, within
    /// [`DISCOVERY_BUDGET`]: machine-to-machine work, like discovery.
    pub(super) async fn begin(
        server: &McpServerAuth<'_>,
        found: Found<'_>,
        redirect: Redirect,
    ) -> anyhow::Result<Self> {
        tokio::time::timeout(DISCOVERY_BUDGET, Self::prepare(server, found, redirect))
            .await
            .with_context(|| {
                format!(
                    "registering with the authorization server exceeded {} seconds",
                    DISCOVERY_BUDGET.as_secs()
                )
            })?
    }

    async fn prepare(
        server: &McpServerAuth<'_>,
        found: Found<'_>,
        redirect: Redirect,
    ) -> anyhow::Result<Self> {
        let Found {
            mut manager,
            challenge,
            scopes_supported,
        } = found;
        // The loopback listener binds first so the redirect URI registered
        // with the authorization server is one Rho already listens on.
        let listener = match &redirect {
            Redirect::Loopback => Some(LoopbackRedirect::bind().await?),
            Redirect::Client(_) => None,
        };
        let redirect_uri = match (&listener, &redirect) {
            (Some(listener), _) => listener.redirect_uri().to_owned(),
            (None, Redirect::Client(client)) => client.as_str().to_owned(),
            (None, Redirect::Loopback) => unreachable!("a loopback redirect bound its listener"),
        };
        let scopes = requested_scopes(server.config, challenge, server.url, scopes_supported);
        let scope_refs: Vec<&str> = scopes.iter().map(String::as_str).collect();
        match &server.config.client_id {
            Some(client_id) => manager
                .configure_client(
                    OAuthClientConfig::new(client_id.clone(), redirect_uri.clone())
                        .with_scopes(scopes.clone()),
                )
                .context("the configured OAuth client could not be used")?,
            None => {
                manager
                    .register_client(CLIENT_NAME, &redirect_uri, &scope_refs)
                    .await
                    .context("dynamic client registration failed")?;
            }
        }
        let url = manager
            .get_authorization_url(&scope_refs)
            .await
            .context("the authorization request could not be prepared")?;
        tracing::info!(
            server = %server.identity,
            origin = %authorization_trace_origin(&url),
            "MCP authorization URL"
        );
        let state = super::callback::state_from_authorization_url(&url)?;
        let (back, client_callback) = match (listener, redirect) {
            (Some(listener), _) => (Back::Loopback { listener, state }, None),
            (None, Redirect::Client(client)) => {
                let (callback, receiver) = ClientCallback::new(client, state);
                (Back::Client(receiver), Some(callback))
            }
            (None, Redirect::Loopback) => unreachable!("a loopback redirect bound its listener"),
        };
        Ok(Self {
            manager,
            url,
            back,
            client_callback,
        })
    }

    /// The page the person opens to approve the sign-in.
    pub(crate) fn url(&self) -> &str {
        &self.url
    }

    /// Its end of `rho/mcp/login/complete`, for whoever takes the client's
    /// redirects; `None` when this process listens for the browser itself,
    /// or once taken.
    pub(crate) fn take_client_callback(&mut self) -> Option<ClientCallback> {
        self.client_callback.take()
    }

    /// Waits up to [`LOGIN_BUDGET`] for the browser to come back, then
    /// exchanges the code it carries for tokens.
    pub(crate) async fn finish(self) -> anyhow::Result<AuthorizationManager> {
        self.redirected().await?.exchange().await
    }

    /// Waits up to [`LOGIN_BUDGET`] for the browser to come back.
    pub(crate) async fn redirected(self) -> anyhow::Result<Redirected> {
        let Self { manager, back, .. } = self;
        let redirected = async {
            match back {
                Back::Loopback { listener, state } => listener.wait_for_redirect(&state).await,
                Back::Client(receiver) => receiver
                    .await
                    .context("the client stopped handing over redirects"),
            }
        };
        let callback_url = tokio::time::timeout(LOGIN_BUDGET, redirected)
            .await
            .map_err(|_| {
                anyhow::anyhow!(
                    "the browser did not come back within {} seconds",
                    LOGIN_BUDGET.as_secs()
                )
            })??;
        Ok(Redirected {
            manager,
            callback_url,
        })
    }
}

/// A sign-in the browser came back to, with its single-use code.
pub(crate) struct Redirected {
    manager: AuthorizationManager,
    callback_url: String,
}

impl Redirected {
    /// Exchanges the code for tokens, which the manager stores, after
    /// checking its issuer when the server sends one.
    pub(crate) async fn exchange(self) -> anyhow::Result<AuthorizationManager> {
        let callback = AuthorizationCallback::from_redirect_url(&self.callback_url)
            .map_err(|error| anyhow::anyhow!(error))
            .context("the authorization response could not be read")?;
        self.manager
            .exchange_code_for_token_with_issuer(
                &callback.code,
                &callback.csrf_token,
                callback.issuer.as_deref(),
            )
            .await
            .map_err(|error| anyhow::anyhow!(error))
            .context("the authorization code could not be exchanged for a token")?;
        Ok(self.manager)
    }
}

/// The scopes a sign-in asks for: the config's `scopes`, else those the
/// server's 401 named, else none, leaving the choice to the authorization
/// server. Never every scope the server's metadata lists, which can be far
/// more than the person means to grant. A sign-in that asks for scopes also
/// asks for `offline_access` when the authorization server lists it, as
/// SEP-2207 says, so an OpenID-style server issues a refresh token.
pub(crate) fn requested_scopes(
    config: &McpOAuthConfig,
    challenge: Option<&str>,
    mcp_url: &str,
    scopes_supported: Option<&[String]>,
) -> Vec<String> {
    let mut scopes = if config.scopes.is_empty() {
        challenged_scopes(challenge, mcp_url)
    } else {
        config.scopes.clone()
    };
    let offline = "offline_access";
    let offered = scopes_supported.is_some_and(|supported| supported.iter().any(|s| s == offline));
    if offered && !scopes.is_empty() && !scopes.iter().any(|scope| scope == offline) {
        scopes.push(offline.to_owned());
    }
    scopes
}

/// The scopes a 401's `WWW-Authenticate` names.
fn challenged_scopes(challenge: Option<&str>, mcp_url: &str) -> Vec<String> {
    let (Some(challenge), Ok(base)) = (challenge, url::Url::parse(mcp_url)) else {
        return Vec::new();
    };
    WWWAuthenticateParams::parse(challenge, &base)
        .scope
        .map(|scope| scope.split_whitespace().map(str::to_owned).collect())
        .unwrap_or_default()
}

#[cfg(test)]
#[path = "login_tests.rs"]
mod tests;
