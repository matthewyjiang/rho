//! `rho/mcp/login`: an MCP server's OAuth sign-in, which the daemon runs
//! when a person asks for it from a client, and relays to that client as
//! it relays a provider's login (`logins.rs`).
//!
//! A session never opens a browser: a server it starts without stored
//! tokens reports that it needs a sign-in. This is the sign-in. The daemon
//! discovers the server's authorization server, registers a client, and
//! sends the authorization page as the login's prompt. The browser comes
//! back to the daemon's own loopback listener, or, when the client named a
//! `redirect_uri`, to the client's, which hands the redirect over with
//! `rho/mcp/login/complete` (`Logins::complete`). Either way the daemon
//! keeps the PKCE verifier and exchanges the code, then stores the tokens
//! in the asking client's credential store, which its sessions read, and
//! reloads the servers of every loaded session waiting on this one before
//! the login ends.
//!
//! A login ends when the tokens are stored or it fails, a client cancels
//! it with `rho/auth/login_cancel`, the connection that started it closes,
//! or the browser has not come back within five minutes (`LOGIN_BUDGET`).

use std::sync::Arc;

use rho_protocol::{
    login_relay, ErrorCode, LoginId, LoginOutcome, LoginPrompt, LoginRelay, LoginStream,
    McpLoginParams, McpLoginResponse, RpcError,
};
use rho_sdk::CancellationToken;

use super::{
    logins::{drive_login, FromClient, LoginKey, Logins, Slot},
    mcp_probe::saved_server,
    sessions::{session_environment, Sessions},
    settings::ConfigStore,
};
use rho_sessions::config::mcp::McpSignIn;
use rho_sessions::{
    session_environment::SessionEnvironment,
    tools::mcp::{
        begin_login, ClientRedirect, McpAuthorizationMode, McpLoginRedirect,
        McpLoginRedirected as Redirected, McpRoots, McpSessionOptions, McpSightings,
    },
};

/// Starts `params`' sign-in in a task of its own, which relays it to the
/// stream this returns. Refuses a server that cannot sign in, and a
/// `redirect_uri` that is not a loopback listener, before any network.
pub(super) async fn start(
    logins: &Arc<Logins>,
    params: McpLoginParams,
    settings: &ConfigStore,
    sessions: Arc<Sessions>,
) -> Result<(McpLoginResponse, LoginStream), RpcError> {
    let invalid = |message: String| RpcError::new(ErrorCode::InvalidParams, message);
    let environment = SessionEnvironment::new(session_environment(&params.environment)?);
    let config = settings
        .config_to_open()
        .await
        .map_err(|error| RpcError::new(ErrorCode::InternalError, error.to_string()))?;
    let identity = params.identity;
    let server = saved_server(&config.mcp, &identity)?
        .transport
        .sign_in()
        .map_err(|why| invalid(format!("`{identity}` cannot sign in here: {why}")))?;
    let redirect = match params.redirect_uri.as_deref().map(ClientRedirect::parse) {
        None => McpLoginRedirect::Loopback,
        Some(Ok(client)) => McpLoginRedirect::Client(client),
        Some(Err(error)) => return Err(invalid(error.to_string())),
    };
    // Its secrets, environment and token store, as a session it opens
    // reads them.
    let options = McpSessionOptions::new(
        config.max_output_bytes,
        McpRoots::default(),
        McpAuthorizationMode::NonInteractive,
        environment,
    );
    let login = LoginId::new(uuid::Uuid::new_v4().to_string());
    let cancel = CancellationToken::new();
    let slot = logins.claim(LoginKey::McpServer(identity.clone()), &login, &cancel)?;
    let (relay, stream) = login_relay();
    tracing::info!(target: "rho_coding_agent::app::daemon_host::mcp_logins", server = %identity, "MCP sign-in started");
    let signing_in = SigningIn {
        identity,
        server,
        options,
        redirect,
        logins: Arc::clone(logins),
    };
    tokio::spawn(run(signing_in, slot, cancel, relay, sessions));
    Ok((McpLoginResponse::new(login), stream))
}

/// What one sign-in's task holds.
struct SigningIn {
    identity: String,
    server: McpSignIn,
    options: McpSessionOptions,
    redirect: McpLoginRedirect,
    logins: Arc<Logins>,
}

/// Runs one sign-in to its end and tells its client how it ended. Once the
/// browser came back, the exchange is not cancelled: the code is single
/// use, and the tokens it brings are what the person approved.
async fn run(
    signing_in: SigningIn,
    slot: Slot,
    cancel: CancellationToken,
    relay: LoginRelay,
    sessions: Arc<Sessions>,
) {
    let identity = signing_in.identity.as_str();
    let failed = |error: anyhow::Error| LoginOutcome::Failed {
        message: format!("signing in to `{identity}` failed: {error:#}"),
    };
    drive_login(
        slot,
        cancel,
        relay,
        &format!("mcp:{identity}"),
        async |relay: &LoginRelay| wait(&signing_in, relay).await.map_err(failed),
        async |redirected: Redirected| {
            redirected.exchange().await.map_err(failed)?;
            // What the last session found no longer holds.
            McpSightings::process().forget(identity);
            sessions.mcp_signed_in(identity).await;
            Ok(Vec::new())
        },
    )
    .await;
}

/// Prepares the sign-in, sends its page to the client, and waits for the
/// browser to come back.
async fn wait(signing_in: &SigningIn, relay: &LoginRelay) -> anyhow::Result<Redirected> {
    let SigningIn {
        identity,
        server,
        options,
        redirect,
        logins,
    } = signing_in;
    let mut login = begin_login(identity, server, options, redirect.clone()).await?;
    if let Some(callback) = login.take_client_callback() {
        logins.take_from_client(
            &LoginKey::McpServer(identity.clone()),
            FromClient::Redirect(callback),
        );
    }
    relay.prompt(LoginPrompt {
        url: login.url().to_owned(),
        user_code: None,
        url_with_code: None,
        instruction: format!("Sign in to {identity} in your browser."),
    });
    login.redirected().await
}
