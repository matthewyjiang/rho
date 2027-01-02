//! OAuth 2.1 authorization for Streamable HTTP MCP servers.
//!
//! rmcp owns the protocol: RFC 9728 protected resource metadata, RFC 8414
//! authorization server metadata, RFC 7591 dynamic client registration,
//! PKCE with S256, the RFC 8707 `resource` indicator, issuer binding, and
//! refresh. This module owns the parts that are Rho's: when authorization
//! applies at all, where the tokens live, which scopes to ask for, and the
//! budgets that keep a stalled login from hanging anything.
//!
//! A server's start never opens a browser on its own, with one exception: a
//! server with an `oauth` table, started by `rho run` in a terminal, logs in
//! there as it always has. Everywhere else a server with no stored tokens
//! fails as [`McpLoginRequired`], and a person signs it in with
//! [`login::McpLogin`], which the daemon runs for `rho/mcp/login`.

use std::{collections::HashMap, sync::Arc};

use anyhow::{bail, Context};
use http::{HeaderName, HeaderValue};
use rmcp::transport::auth::{
    AuthClient, AuthorizationManager, AuthorizationMetadata, AuthorizationMetadataSource,
};

use crate::config::mcp::validate;
use crate::config::mcp::{McpOAuth, McpOAuthConfig};

pub(crate) mod callback;
pub(crate) mod login;
pub(crate) mod store;

/// Discovery, stored-credential load, and refresh are machine-to-machine work.
/// A minute is generous for them and still bounds an unresponsive server.
const DISCOVERY_BUDGET: std::time::Duration = std::time::Duration::from_secs(60);

/// Whether this process may hand the user a browser login.
///
/// Session startup blocks on the answer, so it is decided by the caller that
/// knows the context rather than sniffed deep in the transport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpAuthorizationMode {
    /// A person is at the terminal and can finish a browser login.
    Interactive,
    /// Batch, CI, inventory, or daemon context: refuse rather than block.
    NonInteractive,
}

/// A server signs in with OAuth and no stored tokens let it connect. Only
/// a person's sign-in fixes it, which no server start opens by itself.
#[derive(Debug, thiserror::Error)]
#[error(
    "`{identity}` needs a sign-in: no usable OAuth tokens are stored for it; sign it in with `/mcp login {identity}` in the TUI or from Rho UI, or give it an `oauth` table and start it once with `rho run` in a terminal"
)]
pub(crate) struct McpLoginRequired {
    identity: String,
}

/// Whether the process still has a terminal on both ends of the conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TerminalAttachment {
    Attached,
    Detached,
}

/// Whether the process looks like an automated runner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CiEnvironment {
    Detected,
    Absent,
}

impl McpAuthorizationMode {
    /// Decide from injected facts so the rule stays testable.
    ///
    /// CI runners often keep a pseudo-terminal, so an explicit CI marker
    /// refuses on its own.
    pub(crate) fn resolve(terminal: TerminalAttachment, ci: CiEnvironment) -> Self {
        match (terminal, ci) {
            (TerminalAttachment::Attached, CiEnvironment::Absent) => Self::Interactive,
            (TerminalAttachment::Detached, _) | (_, CiEnvironment::Detected) => {
                Self::NonInteractive
            }
        }
    }

    /// Read the facts from the running process, at the edge.
    pub(crate) fn from_process() -> Self {
        use std::io::IsTerminal;

        let terminal = if crate::stdio::stdin_is_terminal() && std::io::stderr().is_terminal() {
            TerminalAttachment::Attached
        } else {
            TerminalAttachment::Detached
        };
        let ci = match std::env::var("CI") {
            Ok(value) if !value.trim().is_empty() && value != "0" && value != "false" => {
                CiEnvironment::Detected
            }
            Ok(_) | Err(_) => CiEnvironment::Absent,
        };
        Self::resolve(terminal, ci)
    }
}

/// The HTTP client a Streamable HTTP session should run on.
pub(super) enum McpHttpClient {
    /// No OAuth. Configured headers alone carry any credential.
    Default,
    /// An OAuth-bearing client that attaches the access token and refreshes it
    /// when it expires.
    Authorized(Box<AuthClient<reqwest::Client>>),
}

/// Names the variant only. The authorized client holds live credentials, and
/// nothing that holds credentials gets a derived `Debug`.
impl std::fmt::Debug for McpHttpClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Default => formatter.write_str("McpHttpClient::Default"),
            Self::Authorized(_) => formatter.write_str("McpHttpClient::Authorized"),
        }
    }
}

/// How the authorization URL reaches the person who must approve it.
///
/// Production opens the desktop browser. Tests capture the URL so the flow can
/// run end to end without launching one.
enum AuthorizationPrompt {
    DesktopBrowser,
    #[cfg(test)]
    Captured(tokio::sync::mpsc::UnboundedSender<String>),
}

impl AuthorizationPrompt {
    fn present(&self, url: &str) -> anyhow::Result<()> {
        match self {
            Self::DesktopBrowser => {
                let availability =
                    rho_providers::auth::browser::BrowserAvailability::from_process();
                let prompt = rho_providers::auth::login_prompt::LoginPrompt::browser_flow(
                    url,
                    "Open this URL to authorize this MCP server.",
                )
                .with_browser(rho_providers::auth::browser::try_open(url, availability));
                crate::login_prompt_print::eprint_login_prompt("MCP", &prompt);
                Ok(())
            }
            #[cfg(test)]
            Self::Captured(sender) => sender
                .send(url.to_string())
                .context("authorization URL had no reader"),
        }
    }
}

/// Why OAuth applies to a server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OptIn {
    /// The user's config has an `oauth` table for it.
    Configured,
    /// The user's config has none, so it applies once the server's 401
    /// points at OAuth metadata.
    Discovered,
}

/// How hard discovery looks for a server's OAuth metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lookup {
    /// The server signs in with OAuth: look at the well-known paths whatever
    /// its unauthenticated request answered, and fail when nothing is there.
    Always,
    /// The server may: only a 401 that leads to vetted metadata makes it
    /// sign in, and anything else, a timeout included, connects it plain.
    IfChallenged,
}

impl OptIn {
    fn lookup(self) -> Lookup {
        match self {
            Self::Configured => Lookup::Always,
            Self::Discovered => Lookup::IfChallenged,
        }
    }
}

/// Whether OAuth applies to one Streamable HTTP server.
#[derive(Debug, PartialEq, Eq)]
enum AuthorizationPlan<'a> {
    /// A plugin's or a host's server, or the user already named the
    /// credential to send.
    Skip,
    Run(std::borrow::Cow<'a, McpOAuthConfig>, OptIn),
}

/// Decide whether to authorize, and say why when the answer is no.
///
/// A configured `Authorization` header wins outright: the user told Rho which
/// credential to use, and starting a browser login behind their back would
/// mint a second one they never asked for.
fn authorization_plan<'a>(
    identity: &str,
    oauth: &'a McpOAuth,
    headers: &HashMap<HeaderName, HeaderValue>,
) -> AuthorizationPlan<'a> {
    let opt_in = match oauth {
        McpOAuth::Off => return AuthorizationPlan::Skip,
        McpOAuth::Discover => OptIn::Discovered,
        McpOAuth::Configured(_) => OptIn::Configured,
    };
    if headers.contains_key(&http::header::AUTHORIZATION) {
        if opt_in == OptIn::Configured {
            tracing::info!(target: "rho_coding_agent::tools::mcp::oauth",
                server = %identity,
                "MCP server has a configured Authorization header; its OAuth configuration is unused"
            );
        }
        return AuthorizationPlan::Skip;
    }
    match oauth.config() {
        Some(config) => AuthorizationPlan::Run(config, opt_in),
        None => AuthorizationPlan::Skip,
    }
}

/// Whether authorizing a server may wait on a person's browser login: only
/// one with an `oauth` table, started where a person can finish one.
/// Everything else authorizing does is machine-to-machine, so a server's
/// start counts it inside its startup budget.
pub(super) fn may_wait_for_a_person(oauth: &McpOAuth, mode: McpAuthorizationMode) -> bool {
    matches!(
        (oauth, mode),
        (McpOAuth::Configured(_), McpAuthorizationMode::Interactive)
    )
}

/// What a server's start runs on once authorization settled.
#[derive(Debug)]
pub(super) enum Prepared {
    Client(McpHttpClient),
    /// It signs in with OAuth and no stored tokens let it connect.
    NeedsLogin(McpLoginRequired),
}

/// Resolve the HTTP client for one Streamable HTTP server before its session
/// starts: its stored OAuth tokens when it signs in with OAuth, and a plain
/// client otherwise. Its tokens are kept in `tokens`, the credentials of the
/// session the server belongs to, whose writes rebuild no provider.
pub(super) async fn prepare_http_client(
    identity: &str,
    url: &str,
    oauth: &McpOAuth,
    headers: &HashMap<HeaderName, HeaderValue>,
    mode: McpAuthorizationMode,
    tokens: Arc<dyn rho_providers::credentials::CredentialStore>,
) -> anyhow::Result<Prepared> {
    let (config, opt_in) = match authorization_plan(identity, oauth, headers) {
        AuthorizationPlan::Skip => return Ok(Prepared::Client(McpHttpClient::Default)),
        AuthorizationPlan::Run(config, opt_in) => (config, opt_in),
    };
    let server = login::McpServerAuth {
        identity,
        url,
        config: &config,
        headers,
        tokens,
    };
    authorize(&server, opt_in, mode, AuthorizationPrompt::DesktopBrowser)
        .await
        .with_context(|| format!("MCP server `{identity}` could not be authorized"))
}

/// Drive discovery, reuse, and login for one server.
///
/// Split from `prepare_http_client` so tests can supply their own credential
/// store and browser stand-in instead of the process-wide ones.
async fn authorize(
    server: &login::McpServerAuth<'_>,
    opt_in: OptIn,
    mode: McpAuthorizationMode,
    prompt: AuthorizationPrompt,
) -> anyhow::Result<Prepared> {
    let Discovery::Found {
        mut manager,
        challenge,
        scopes_supported,
    } = discover_server(server, opt_in.lookup()).await?
    else {
        return Ok(Prepared::Client(McpHttpClient::Default));
    };
    let needs_login = || {
        Prepared::NeedsLogin(McpLoginRequired {
            identity: server.identity.to_owned(),
        })
    };
    let stored = tokio::time::timeout(DISCOVERY_BUDGET, stored_tokens(&mut manager))
        .await
        .with_context(|| {
            format!(
                "reading or refreshing stored OAuth credentials exceeded {} seconds",
                DISCOVERY_BUDGET.as_secs()
            )
        })??;
    match stored {
        StoredTokens::Usable => {
            tracing::debug!(target: "rho_coding_agent::tools::mcp::oauth", server = %server.identity, "reusing stored MCP OAuth credentials");
            return Ok(Prepared::Client(authorized_client(*manager)?));
        }
        StoredTokens::None => {}
    }
    // Only an `oauth` table the user wrote, in a terminal, logs in on its
    // own: a discovered server waits for a person to choose to sign in.
    match (mode, opt_in) {
        (McpAuthorizationMode::Interactive, OptIn::Configured) => {}
        (McpAuthorizationMode::NonInteractive, _) | (_, OptIn::Discovered) => {
            return Ok(needs_login())
        }
    }
    let found = login::Found {
        manager: *manager,
        challenge: challenge.as_deref(),
        scopes_supported: scopes_supported.as_deref(),
    };
    let pending = login::McpLogin::begin(server, found, login::Redirect::Loopback).await?;
    prompt.present(pending.url())?;
    let manager = pending.finish().await?;
    Ok(Prepared::Client(authorized_client(manager)?))
}

/// Whether the store holds tokens a session can start with.
enum StoredTokens {
    Usable,
    /// None, or an expired access token that no longer refreshes.
    None,
}

/// Loads the stored tokens into `manager` and makes sure the access token
/// works now, refreshing an expired one, so a login that lapsed reads as
/// needing a sign-in rather than as a failed start.
async fn stored_tokens(manager: &mut AuthorizationManager) -> anyhow::Result<StoredTokens> {
    let loaded = manager
        .initialize_from_store()
        .await
        .context("stored OAuth credentials could not be reused")?;
    if !loaded {
        return Ok(StoredTokens::None);
    }
    match manager.get_access_token().await {
        Ok(_) => Ok(StoredTokens::Usable),
        Err(rmcp::transport::auth::AuthError::AuthorizationRequired) => Ok(StoredTokens::None),
        Err(error) => {
            Err(anyhow::anyhow!(error)).context("stored OAuth credentials could not be refreshed")
        }
    }
}

fn authorized_client(manager: AuthorizationManager) -> anyhow::Result<McpHttpClient> {
    Ok(McpHttpClient::Authorized(Box::new(AuthClient::new(
        transport_http_client()?,
        manager,
    ))))
}

/// Match the transport client rmcp builds for itself: no automatic redirects,
/// so headers and bearer tokens cannot be replayed to a redirect target, and
/// no idle pooling, which stalls on Linux delayed ACK. Plain and OAuth
/// sessions both send requests through it.
pub(super) fn transport_http_client() -> anyhow::Result<reqwest::Client> {
    rho_providers::reqwest_client_builder()
        .pool_max_idle_per_host(0)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .context("reqwest client with static settings could not build")
}

/// What discovery found for one server.
enum Discovery {
    /// It signs in with OAuth: `manager` knows its vetted metadata,
    /// `challenge` is its 401's `WWW-Authenticate`, if it sent one, and
    /// `scopes_supported` what its authorization server lists.
    Found {
        /// Boxed: it is large, and most servers are `Plain`.
        manager: Box<AuthorizationManager>,
        challenge: Option<String>,
        scopes_supported: Option<Vec<String>>,
    },
    /// A server whose config has no `oauth` table let an unauthenticated
    /// request in, or could not be asked: it connects as configured.
    Plain,
}

/// Ask the server one unauthenticated question, then discover its
/// authorization server from the answer, within [`DISCOVERY_BUDGET`].
/// [`Lookup::IfChallenged`] turns every way of not finding OAuth into
/// [`Discovery::Plain`]; [`Lookup::Always`] fails instead.
async fn discover_server(
    server: &login::McpServerAuth<'_>,
    lookup: Lookup,
) -> anyhow::Result<Discovery> {
    let found = tokio::time::timeout(DISCOVERY_BUDGET, find_metadata(server, lookup)).await;
    match (found, lookup) {
        (Ok(Ok(discovery)), _) => Ok(discovery),
        (Ok(Err(error)), Lookup::Always) => Err(error),
        (Err(_), Lookup::Always) => bail!(
            "OAuth discovery exceeded DISCOVERY_BUDGET ({} seconds)",
            DISCOVERY_BUDGET.as_secs()
        ),
        // A server that only might sign in connects as configured, and
        // fails there with its own reason.
        (Ok(Err(error)), Lookup::IfChallenged) => {
            tracing::debug!(target: "rho_coding_agent::tools::mcp::oauth",
                server = %server.identity,
                error = %format!("{error:#}"),
                "MCP server's 401 points at no usable OAuth metadata; connecting without OAuth"
            );
            Ok(Discovery::Plain)
        }
        (Err(_), Lookup::IfChallenged) => {
            tracing::info!(target: "rho_coding_agent::tools::mcp::oauth",
                server = %server.identity,
                budget_secs = DISCOVERY_BUDGET.as_secs(),
                "MCP server's OAuth check exceeded DISCOVERY_BUDGET; connecting without OAuth"
            );
            Ok(Discovery::Plain)
        }
    }
}

async fn find_metadata(
    server: &login::McpServerAuth<'_>,
    lookup: Lookup,
) -> anyhow::Result<Discovery> {
    let challenge = match (
        protected_resource_challenge(server.url, server.headers).await,
        lookup,
    ) {
        (Challenge::NotUnauthorized, Lookup::IfChallenged) => return Ok(Discovery::Plain),
        (Challenge::NotUnauthorized, Lookup::Always) => None,
        (Challenge::Unauthorized(header), _) => header,
    };
    let store = store::McpOAuthCredentialStore::new(server.identity, Arc::clone(&server.tokens));
    let (manager, scopes_supported) =
        discover(server.identity, server.url, challenge.as_deref(), store).await?;
    Ok(Discovery::Found {
        manager: Box::new(manager),
        challenge,
        scopes_supported,
    })
}

/// Learn where to authorize from the 401 challenge, then resolve and vet
/// the authorization server metadata. Also gives the scopes it lists.
async fn discover(
    identity: &str,
    url: &str,
    challenge: Option<&str>,
    store: store::McpOAuthCredentialStore,
) -> anyhow::Result<(AuthorizationManager, Option<Vec<String>>)> {
    // rmcp builds its own reqwest client here; install the TLS provider first.
    rho_providers::ensure_rustls_ring_provider();
    let mut manager = AuthorizationManager::new(url)
        .await
        .context("could not start OAuth discovery")?;
    manager.set_credential_store(store);

    let resolution = manager
        .resolve_metadata_from_challenge(challenge)
        .await
        .context("authorization server metadata could not be read")?;
    match resolution.source {
        AuthorizationMetadataSource::ProtectedResourceMetadata
        | AuthorizationMetadataSource::AuthorizationServerMetadata => {}
        AuthorizationMetadataSource::LegacyEndpointFallback => bail!(
            "server published no OAuth metadata; \
             Rho does not guess authorization endpoints from the MCP URL"
        ),
        // rmcp marks the enum non-exhaustive. A discovery route Rho has not
        // vetted is refused rather than trusted by default.
        source => bail!("OAuth metadata came from an unrecognized source: {source:?}"),
    }
    validate_metadata(&resolution.metadata)?;
    tracing::debug!(target: "rho_coding_agent::tools::mcp::oauth",
        server = %identity,
        issuer = resolution.metadata.issuer.as_deref().unwrap_or("-"),
        "resolved MCP authorization server metadata"
    );
    let scopes_supported = resolution.metadata.scopes_supported.clone();
    manager.set_metadata(resolution.metadata);
    Ok((manager, scopes_supported))
}

/// Every OAuth endpoint must clear the same bar as the MCP URL itself.
///
/// rmcp binds the metadata to its issuer during discovery; this refuses a
/// document that would move any leg of the exchange onto plaintext HTTP.
fn validate_metadata(metadata: &AuthorizationMetadata) -> anyhow::Result<()> {
    validate::parse_oauth_endpoint(&metadata.authorization_endpoint, "authorization endpoint")?;
    validate::parse_oauth_endpoint(&metadata.token_endpoint, "token endpoint")?;
    if let Some(registration_endpoint) = &metadata.registration_endpoint {
        validate::parse_oauth_endpoint(registration_endpoint, "registration endpoint")?;
    }
    if let Some(issuer) = &metadata.issuer {
        validate::parse_oauth_endpoint(issuer, "issuer")?;
    }
    Ok(())
}

/// What one unauthenticated request to the MCP endpoint answered.
#[derive(Debug, PartialEq, Eq)]
enum Challenge {
    /// 401, with its `WWW-Authenticate` header when it sent a readable one.
    Unauthorized(Option<String>),
    /// Anything else, or no answer at all.
    NotUnauthorized,
}

/// Ask the MCP endpoint one unauthenticated question and keep the
/// `WWW-Authenticate` challenge from its 401.
///
/// The challenge names the protected resource metadata document and the scopes
/// the operation needs, which is what the authorization spec asks clients to
/// discover from. A 401 without one leaves discovery to the well-known paths.
async fn protected_resource_challenge(
    url: &str,
    headers: &HashMap<HeaderName, HeaderValue>,
) -> Challenge {
    let client = match transport_http_client() {
        Ok(client) => client,
        Err(error) => {
            tracing::debug!(target: "rho_coding_agent::tools::mcp::oauth",
                error = %error,
                "MCP authorization HTTP client could not be built; falling back to well-known discovery"
            );
            return Challenge::NotUnauthorized;
        }
    };
    let mut request = client
        .post(url)
        .header(http::header::CONTENT_TYPE, "application/json")
        .header(http::header::ACCEPT, "application/json, text/event-stream")
        .json(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": 0,
            "method": "ping",
        }));
    for (name, value) in headers {
        request = request.header(name.clone(), value.clone());
    }
    let response = match request.send().await {
        Ok(response) => response,
        Err(error) => {
            tracing::debug!(target: "rho_coding_agent::tools::mcp::oauth", error = %error, "MCP authorization probe failed; falling back to well-known discovery");
            return Challenge::NotUnauthorized;
        }
    };
    if response.status() != http::StatusCode::UNAUTHORIZED {
        return Challenge::NotUnauthorized;
    }
    Challenge::Unauthorized(
        response
            .headers()
            .get(http::header::WWW_AUTHENTICATE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string),
    )
}

/// Origin-only form of an authorization URL for traces. Query (CSRF `state`,
/// PKCE, callback) stays off the log line.
fn authorization_trace_origin(auth_url: &str) -> String {
    url::Url::parse(auth_url)
        .map(|parsed| parsed.origin().ascii_serialization())
        .unwrap_or_else(|_| "unknown".to_string())
}

#[cfg(test)]
#[path = "oauth_tests.rs"]
mod tests;
