use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex},
};

use base64::Engine;
use http::{HeaderName, HeaderValue};
use pretty_assertions::assert_eq;
use rho_providers::credentials::{CredentialStore, MemoryCredentialStore};
use sha2::Digest;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;
use crate::tools::mcp::config::{McpOAuth, McpOAuthConfig};

const IDENTITY: &str = "docs";

/// A prompt that fails instead of opening a browser.
///
/// Every test that must not reach a login uses this, so a regression that
/// starts one fails the test rather than opening a window on the machine.
fn no_browser() -> AuthorizationPrompt {
    let (sender, receiver) = tokio::sync::mpsc::unbounded_channel::<String>();
    drop(receiver);
    AuthorizationPrompt::Captured(sender)
}

fn header_map(pairs: &[(&str, &str)]) -> HashMap<HeaderName, HeaderValue> {
    pairs
        .iter()
        .map(|(name, value)| {
            (
                HeaderName::try_from(*name).unwrap(),
                HeaderValue::try_from(*value).unwrap(),
            )
        })
        .collect()
}

/// Authorizes the MCP endpoint at `url` as `opt_in` says, sending no headers.
async fn authorize_at(
    url: &str,
    opt_in: OptIn,
    mode: McpAuthorizationMode,
    tokens: Arc<MemoryCredentialStore>,
    prompt: AuthorizationPrompt,
) -> anyhow::Result<Prepared> {
    let (config, headers) = (McpOAuthConfig::default(), header_map(&[]));
    let server = login::McpServerAuth {
        identity: IDENTITY,
        url,
        config: &config,
        headers: &headers,
        tokens,
    };
    authorize(&server, opt_in, mode, prompt).await
}

// Failure mode: Rho starts a browser login even though the user already told
// it which credential to send, minting a second identity nobody asked for, or
// a plugin's server asks for a sign-in only the user's config may ask for.
// Owner layer: the MCP OAuth authorization plan.
#[test]
fn a_configured_authorization_header_suppresses_the_oauth_flow() {
    let table = McpOAuthConfig {
        client_id: Some("issued".into()),
        scopes: Vec::new(),
    };
    let configured = McpOAuth::Configured(table.clone());
    let run = |config: McpOAuthConfig, opt_in| {
        AuthorizationPlan::Run(std::borrow::Cow::Owned(config), opt_in)
    };
    let cases = [
        (
            "no oauth table is discovered",
            McpOAuth::Discover,
            header_map(&[]),
            run(McpOAuthConfig::default(), OptIn::Discovered),
        ),
        (
            "oauth table alone",
            configured.clone(),
            header_map(&[]),
            run(table.clone(), OptIn::Configured),
        ),
        (
            "a plugin's server never signs in",
            McpOAuth::Off,
            header_map(&[]),
            AuthorizationPlan::Skip,
        ),
        (
            "explicit Authorization header wins",
            configured.clone(),
            header_map(&[("authorization", "Bearer configured-token")]),
            AuthorizationPlan::Skip,
        ),
        (
            "and wins over discovery",
            McpOAuth::Discover,
            header_map(&[("Authorization", "Bearer configured-token")]),
            AuthorizationPlan::Skip,
        ),
        (
            "an unrelated header does not suppress",
            configured.clone(),
            header_map(&[("x-tenant", "acme")]),
            run(table.clone(), OptIn::Configured),
        ),
    ];

    for (label, oauth, headers, expected) in cases {
        assert_eq!(
            authorization_plan(IDENTITY, &oauth, &headers),
            expected,
            "{label}"
        );
    }
}

// Failure mode: a batch command or CI job blocks on a browser nobody will ever
// open, so `rho mcp list --connect` hangs instead of reporting.
// Owner layer: authorization-mode resolution.
#[test]
fn a_browser_login_needs_a_terminal_and_no_ci_marker() {
    let cases = [
        (
            TerminalAttachment::Attached,
            CiEnvironment::Absent,
            McpAuthorizationMode::Interactive,
        ),
        (
            TerminalAttachment::Attached,
            CiEnvironment::Detected,
            McpAuthorizationMode::NonInteractive,
        ),
        (
            TerminalAttachment::Detached,
            CiEnvironment::Absent,
            McpAuthorizationMode::NonInteractive,
        ),
        (
            TerminalAttachment::Detached,
            CiEnvironment::Detected,
            McpAuthorizationMode::NonInteractive,
        ),
    ];

    for (terminal, ci, expected) in cases {
        assert_eq!(
            McpAuthorizationMode::resolve(terminal, ci),
            expected,
            "{terminal:?} with {ci:?}"
        );
    }
}

// Failure mode: a discovery document moves the token exchange onto plaintext
// HTTP, so the authorization code and the access token cross the network in
// the clear.
// Owner layer: OAuth metadata validation.
#[test]
fn a_plaintext_oauth_endpoint_is_refused() {
    let secure = |authorization: &str, token: &str, registration: Option<&str>, issuer: &str| {
        let metadata: AuthorizationMetadata = serde_json::from_value(serde_json::json!({
            "authorization_endpoint": authorization,
            "token_endpoint": token,
            "registration_endpoint": registration,
            "issuer": issuer,
        }))
        .expect("metadata fixture must parse");
        validate_metadata(&metadata).is_ok()
    };

    assert!(secure(
        "https://auth.example.com/authorize",
        "https://auth.example.com/token",
        Some("https://auth.example.com/register"),
        "https://auth.example.com",
    ));
    // Loopback keeps the same exemption the MCP URL itself gets.
    assert!(secure(
        "http://127.0.0.1:7777/authorize",
        "http://127.0.0.1:7777/token",
        None,
        "http://127.0.0.1:7777",
    ));
    assert!(!secure(
        "https://auth.example.com/authorize",
        "http://auth.example.com/token",
        None,
        "https://auth.example.com",
    ));
    assert!(!secure(
        "http://auth.example.com/authorize",
        "https://auth.example.com/token",
        None,
        "https://auth.example.com",
    ));
    assert!(!secure(
        "https://auth.example.com/authorize",
        "https://auth.example.com/token",
        Some("http://auth.example.com/register"),
        "https://auth.example.com",
    ));
}

// Failure mode: a context that cannot open a browser waits for one anyway, or
// a server the config never opted into OAuth opens a browser by itself, from
// a terminal's `rho run` or anywhere else, instead of waiting for a person to
// choose to sign in.
// Owner layer: the MCP OAuth entry point.
#[tokio::test]
async fn only_a_person_starts_a_browser_login() {
    for (opt_in, mode) in [
        (OptIn::Configured, McpAuthorizationMode::NonInteractive),
        (OptIn::Discovered, McpAuthorizationMode::Interactive),
        (OptIn::Discovered, McpAuthorizationMode::NonInteractive),
    ] {
        let server = FakeAuthorizationServer::start(ProtectedResourceDocument::Wellformed).await;
        let prepared = authorize_at(
            &server.mcp_url(),
            opt_in,
            mode,
            Arc::new(MemoryCredentialStore::default()),
            no_browser(),
        )
        .await
        .expect("a server without tokens needs a sign-in");

        assert!(
            matches!(prepared, Prepared::NeedsLogin(_)),
            "{opt_in:?} in {mode:?}: {prepared:?}"
        );
        assert_eq!(
            (server.registrations().len(), server.token_requests().len()),
            (0, 0),
            "{opt_in:?} in {mode:?}: nothing may be registered or exchanged without a login"
        );
    }
}

// Failure mode: a server whose config has no `oauth` table, and that needs no
// OAuth, stops connecting because Rho now looks for OAuth first.
// Owner layer: OAuth discovery of servers without an `oauth` table.
#[tokio::test]
async fn a_server_that_needs_no_oauth_connects_as_configured() {
    for document in [
        ProtectedResourceDocument::NoAuthorization,
        ProtectedResourceDocument::Malformed,
    ] {
        let server = FakeAuthorizationServer::start(document).await;
        let client = authorize_at(
            &server.mcp_url(),
            OptIn::Discovered,
            McpAuthorizationMode::Interactive,
            Arc::new(MemoryCredentialStore::default()),
            no_browser(),
        )
        .await
        .expect("it connects as configured");

        assert!(
            matches!(client, Prepared::Client(McpHttpClient::Default)),
            "{document:?}: {client:?}"
        );
    }
}

// Failure mode: a broken or missing discovery document is read as "this server
// needs no authorization", so Rho invents endpoints or connects unauthorized.
// Owner layer: OAuth metadata discovery.
#[tokio::test]
async fn a_malformed_discovery_document_fails_with_a_reason() {
    let server = FakeAuthorizationServer::start(ProtectedResourceDocument::Malformed).await;
    let error = authorize_at(
        &server.mcp_url(),
        OptIn::Configured,
        McpAuthorizationMode::Interactive,
        Arc::new(MemoryCredentialStore::default()),
        no_browser(),
    )
    .await
    .expect_err("a malformed document must not be treated as success");

    let reported = format!("{error:#}");
    assert!(
        reported.contains("published no OAuth metadata"),
        "unexpected reason: {reported}"
    );
}

// Failure mode: the 401 challenge is ignored, so discovery never finds the
// protected resource metadata, or the login runs without PKCE S256 and without
// the RFC 8707 resource indicator that binds the token to this server.
// Owner layer: the MCP OAuth login flow end to end.
#[tokio::test]
async fn the_browser_login_derives_an_s256_challenge_and_stores_the_token() {
    let server = FakeAuthorizationServer::start(ProtectedResourceDocument::Wellformed).await;
    let credentials = Arc::new(MemoryCredentialStore::default());
    let (prompt_sender, mut prompt_receiver) = tokio::sync::mpsc::unbounded_channel::<String>();

    let browser = tokio::spawn(async move {
        let authorize_url = prompt_receiver.recv().await.expect("an authorization URL");
        let parsed = url::Url::parse(&authorize_url).unwrap();
        let query: HashMap<String, String> = parsed
            .query_pairs()
            .map(|(name, value)| (name.into_owned(), value.into_owned()))
            .collect();
        let redirect_uri = query.get("redirect_uri").expect("a redirect URI").clone();
        let state = query.get("state").expect("CSRF state").clone();
        // Stand in for the user approving the request.
        let redirect = url::Url::parse(&redirect_uri).unwrap();
        let callback = format!(
            "GET {}?code=granted-code&state={state} HTTP/1.1\r\nhost: loopback\r\n\r\n",
            redirect.path()
        );
        let mut stream = tokio::net::TcpStream::connect(format!(
            "{}:{}",
            redirect.host_str().unwrap(),
            redirect.port().unwrap()
        ))
        .await
        .unwrap();
        stream.write_all(callback.as_bytes()).await.unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await.unwrap();
        query
    });

    let client = authorize_at(
        &server.mcp_url(),
        OptIn::Configured,
        McpAuthorizationMode::Interactive,
        credentials.clone(),
        AuthorizationPrompt::Captured(prompt_sender),
    )
    .await
    .expect("the login must succeed");

    let authorize_query = browser.await.unwrap();
    let token_request = server.token_requests().pop().expect("a token exchange");
    let token_form = form_fields(&token_request);

    assert_eq!(
        authorize_query
            .get("code_challenge_method")
            .map(String::as_str),
        Some("S256"),
        "PKCE must use S256"
    );
    assert_eq!(
        authorize_query.get("resource").map(String::as_str),
        Some(server.mcp_url().as_str()),
        "the RFC 8707 resource indicator must name this MCP server"
    );
    assert_eq!(
        authorize_query.get("scope").map(String::as_str),
        Some("mcp"),
        "the scopes the 401 named, not every scope the metadata lists"
    );
    let verifier = token_form.get("code_verifier").expect("a PKCE verifier");
    let derived = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(sha2::Sha256::digest(verifier.as_bytes()));
    assert_eq!(
        Some(&derived),
        authorize_query.get("code_challenge"),
        "the challenge must be BASE64URL(SHA256(verifier))"
    );
    assert_eq!(
        token_form.get("grant_type").map(String::as_str),
        Some("authorization_code")
    );
    assert_eq!(
        token_form.get("resource").map(String::as_str),
        Some(server.mcp_url().as_str())
    );
    assert_eq!(
        server.registrations().len(),
        1,
        "no client id was configured, so the client registers dynamically"
    );

    // The token is usable and persisted, so the next session does not log in
    // or register again.
    let Prepared::Client(McpHttpClient::Authorized(authorized)) = client else {
        panic!("an OAuth server must produce an authorized client");
    };
    assert_eq!(
        authorized.get_access_token().await.unwrap(),
        "first-access-token"
    );
    let stored = credentials
        .get_secret(&store::account_name(IDENTITY))
        .unwrap()
        .expect("credentials are persisted");
    assert!(stored.contains("registered-client-id"));
}

// Failure mode: an expired access token is sent anyway, so every tool call
// fails with 401 until the user logs in again by hand.
// Owner layer: stored-credential reuse and refresh.
#[tokio::test]
async fn an_expired_access_token_is_refreshed_without_a_browser() {
    let server = FakeAuthorizationServer::start(ProtectedResourceDocument::Wellformed).await;
    let credentials = Arc::new(MemoryCredentialStore::default());
    let expired = serde_json::json!({
        "client_id": "registered-client-id",
        "token_response": {
            "access_token": "stale-access-token",
            "token_type": "bearer",
            "expires_in": 60,
            "refresh_token": "stored-refresh-token",
        },
        "granted_scopes": ["mcp"],
        // Issued long enough ago that the recorded lifetime has run out.
        "token_received_at": 1_700_000_000_u64,
        "issuer": serde_json::Value::Null,
    });
    credentials
        .set_secret(&store::account_name(IDENTITY), &expired.to_string())
        .unwrap();

    // No prompt is wired up: needing one here would fail the test rather than
    // silently open a browser.
    let client = authorize_at(
        &server.mcp_url(),
        OptIn::Discovered,
        McpAuthorizationMode::NonInteractive,
        credentials.clone(),
        no_browser(),
    )
    .await
    .expect("stored credentials must be reused");

    let Prepared::Client(McpHttpClient::Authorized(authorized)) = client else {
        panic!("an OAuth server must produce an authorized client");
    };
    assert_eq!(
        authorized.get_access_token().await.unwrap(),
        "refreshed-access-token"
    );

    let token_request = server.token_requests().pop().expect("a refresh exchange");
    let token_form = form_fields(&token_request);
    assert_eq!(
        token_form.get("grant_type").map(String::as_str),
        Some("refresh_token")
    );
    assert_eq!(
        token_form.get("refresh_token").map(String::as_str),
        Some("stored-refresh-token")
    );
    assert_eq!(
        token_form.get("resource").map(String::as_str),
        Some(server.mcp_url().as_str()),
        "RFC 8707 binds the refreshed token to this server too"
    );
    assert_eq!(
        server.registrations().len(),
        0,
        "a stored registration must not be repeated"
    );
    let stored = credentials
        .get_secret(&store::account_name(IDENTITY))
        .unwrap()
        .expect("the refreshed token is persisted");
    assert!(stored.contains("refreshed-access-token"));
}

// Failure mode: a login that lapsed, an expired access token with no
// refresh token, reads as stored tokens, so the server fails to start
// instead of asking for the sign-in that would fix it.
// Owner layer: stored-credential reuse and refresh.
#[tokio::test]
async fn a_login_that_no_longer_refreshes_needs_a_sign_in() {
    let server = FakeAuthorizationServer::start(ProtectedResourceDocument::Wellformed).await;
    let credentials = Arc::new(MemoryCredentialStore::default());
    let lapsed = serde_json::json!({
        "client_id": "registered-client-id",
        "token_response": {
            "access_token": "stale-access-token",
            "token_type": "bearer",
            "expires_in": 60,
        },
        "granted_scopes": ["mcp"],
        "token_received_at": 1_700_000_000_u64,
        "issuer": serde_json::Value::Null,
    });
    credentials
        .set_secret(&store::account_name(IDENTITY), &lapsed.to_string())
        .unwrap();

    let prepared = authorize_at(
        &server.mcp_url(),
        OptIn::Discovered,
        McpAuthorizationMode::NonInteractive,
        credentials,
        no_browser(),
    )
    .await
    .expect("a lapsed login is not an error");

    assert!(matches!(prepared, Prepared::NeedsLogin(_)), "{prepared:?}");
}

// Failure mode: a token reaches the config inventory or `rho mcp list --json`,
// where it lands in logs, bug reports, and shared terminals.
// Owner layer: MCP config and session-report serialization.
#[test]
fn tokens_never_reach_the_serialized_inventory() {
    let toml = r#"
transport = "streamable_http"
url = "https://mcp.example.com/mcp"

[oauth]
client_id = "configured-client"
scopes = ["mcp"]
"#;
    let server: crate::tools::mcp::config::McpServerConfig = toml::from_str(toml).unwrap();
    let report = crate::tools::mcp::McpServerReport::disabled(IDENTITY.to_string(), &server);

    let serialized = format!(
        "{}{}",
        serde_json::to_string(&server).unwrap(),
        serde_json::to_string(&report).unwrap()
    );

    for secret in [
        "access_token",
        "refresh_token",
        "Bearer",
        "first-access-token",
        "client_secret",
    ] {
        assert!(
            !serialized.contains(secret),
            "`{secret}` must not appear in the inventory: {serialized}"
        );
    }
    // The non-secret opt-in still shows, so `rho mcp show` can explain itself.
    assert!(serialized.contains("configured-client"));
}

// Failure mode: a misspelled or unusable `oauth` key is accepted quietly, so
// the first sign of trouble is a bare error from the token endpoint.
// Owner layer: the MCP configuration parser.
#[test]
fn the_oauth_table_is_parsed_strictly() {
    let parse = |table: &str| {
        toml::from_str::<crate::tools::mcp::config::McpServerConfig>(&format!(
            "transport = \"streamable_http\"\nurl = \"https://mcp.example.com/mcp\"\n{table}"
        ))
    };

    let accepted = parse("[oauth]\nclient_id = \"c\"\nscopes = [\"a\", \"b\"]\n").unwrap();
    let crate::tools::mcp::config::McpTransport::StreamableHttp { oauth, .. } = accepted.transport
    else {
        panic!("expected a streamable-http transport");
    };
    assert_eq!(
        oauth,
        McpOAuth::Configured(McpOAuthConfig {
            client_id: Some("c".into()),
            scopes: vec!["a".into(), "b".into()],
        })
    );

    // An empty table is the bare opt-in.
    assert!(parse("[oauth]\n").is_ok());
    // No table at all leaves OAuth to discovery.
    assert!(matches!(
        parse("").unwrap().transport,
        crate::tools::mcp::config::McpTransport::StreamableHttp {
            oauth: McpOAuth::Discover,
            ..
        }
    ));

    for rejected in [
        "[oauth]\nclientid = \"c\"\n",
        "[oauth]\nclient_secret = \"s\"\n",
        "[oauth]\nclient_id = \"  \"\n",
        "[oauth]\nscopes = [\"\"]\n",
        "[oauth]\nscopes = [\"read write\"]\n",
        "[oauth]\nscopes = [\"mcp \"]\n",
        "[oauth]\nscopes = [\" mcp\"]\n",
    ] {
        assert!(parse(rejected).is_err(), "must reject: {rejected}");
    }
}

/// Decode an `application/x-www-form-urlencoded` request body.
fn form_fields(body: &str) -> HashMap<String, String> {
    url::form_urlencoded::parse(body.as_bytes())
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect()
}

/// Whether the protected resource metadata document parses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProtectedResourceDocument {
    Wellformed,
    Malformed,
    /// The MCP endpoint lets an unauthenticated request in.
    NoAuthorization,
}

#[derive(Default)]
struct ServerRecord {
    token_requests: Vec<String>,
    registrations: Vec<String>,
}

/// A loopback MCP endpoint that also plays its own authorization server.
///
/// Real sockets rather than mocks, so the discovery, registration, and token
/// requests under test are the ones Rho actually sends.
struct FakeAuthorizationServer {
    address: SocketAddr,
    record: Arc<Mutex<ServerRecord>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for FakeAuthorizationServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl FakeAuthorizationServer {
    async fn start(document: ProtectedResourceDocument) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let record = Arc::new(Mutex::new(ServerRecord::default()));
        let task = tokio::spawn({
            let record = Arc::clone(&record);
            async move {
                loop {
                    let Ok((mut stream, _)) = listener.accept().await else {
                        return;
                    };
                    let record = Arc::clone(&record);
                    tokio::spawn(async move {
                        let Some((method, target, body)) = read_request(&mut stream).await else {
                            return;
                        };
                        let response = route(&method, &target, &body, address, document, &record);
                        let _ = stream.write_all(response.as_bytes()).await;
                    });
                }
            }
        });
        Self {
            address,
            record,
            task,
        }
    }

    fn mcp_url(&self) -> String {
        format!("http://{}/mcp", self.address)
    }

    fn token_requests(&self) -> Vec<String> {
        self.record.lock().unwrap().token_requests.clone()
    }

    fn registrations(&self) -> Vec<String> {
        self.record.lock().unwrap().registrations.clone()
    }
}

async fn read_request(stream: &mut tokio::net::TcpStream) -> Option<(String, String, String)> {
    let mut request = Vec::new();
    let mut chunk = [0_u8; 4096];
    let headers_end = loop {
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        request.extend_from_slice(&chunk[..read]);
        if let Some(end) = request.windows(4).position(|window| window == b"\r\n\r\n") {
            break end;
        }
    };
    let headers = String::from_utf8_lossy(&request[..headers_end]).into_owned();
    let content_length = headers
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    let body_start = headers_end + 4;
    while request.len() < body_start + content_length {
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            break;
        }
        request.extend_from_slice(&chunk[..read]);
    }
    let mut request_line = headers
        .lines()
        .next()
        .unwrap_or_default()
        .split_whitespace();
    let method = request_line.next()?.to_string();
    let target = request_line.next()?.to_string();
    let body = String::from_utf8_lossy(&request[body_start..]).into_owned();
    Some((method, target, body))
}

fn route(
    method: &str,
    target: &str,
    body: &str,
    address: SocketAddr,
    document: ProtectedResourceDocument,
    record: &Mutex<ServerRecord>,
) -> String {
    let path = target.split('?').next().unwrap_or(target);
    let origin = format!("http://{address}");
    match (method, path) {
        // The unauthenticated probe: a 401 pointing at the protected resource
        // metadata document, exactly as the authorization spec describes.
        ("POST", "/mcp") if document == ProtectedResourceDocument::NoAuthorization => {
            json_response(&serde_json::json!({"jsonrpc": "2.0", "id": 0, "result": {}}))
        }
        ("POST", "/mcp") => format!(
            "HTTP/1.1 401 Unauthorized\r\nwww-authenticate: Bearer resource_metadata=\"{origin}/.well-known/oauth-protected-resource\", scope=\"mcp\"\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
        ),
        ("GET", "/.well-known/oauth-protected-resource")
        | ("GET", "/.well-known/oauth-protected-resource/mcp") => match document {
            ProtectedResourceDocument::Wellformed
            | ProtectedResourceDocument::NoAuthorization => json_response(&serde_json::json!({
                "resource": format!("{origin}/mcp"),
                "authorization_servers": [origin],
                "scopes_supported": ["mcp"],
            })),
            ProtectedResourceDocument::Malformed => text_response("200 OK", "{ \"resource\": "),
        },
        // A malformed protected resource document is the only lead this server
        // gives, so nothing else answers either.
        ("GET", "/.well-known/oauth-authorization-server")
            if document == ProtectedResourceDocument::Malformed =>
        {
            text_response("404 Not Found", "no such endpoint")
        }
        ("GET", "/.well-known/oauth-authorization-server") => json_response(&serde_json::json!({
            "issuer": origin,
            "authorization_endpoint": format!("{origin}/authorize"),
            "token_endpoint": format!("{origin}/token"),
            "registration_endpoint": format!("{origin}/register"),
            "response_types_supported": ["code"],
            "code_challenge_methods_supported": ["S256"],
            "scopes_supported": ["mcp"],
        })),
        ("POST", "/register") => {
            record.lock().unwrap().registrations.push(body.to_string());
            json_response(&serde_json::json!({
                "client_id": "registered-client-id",
                "redirect_uris": [],
            }))
        }
        ("POST", "/token") => {
            record.lock().unwrap().token_requests.push(body.to_string());
            let refreshing = body.contains("grant_type=refresh_token");
            json_response(&serde_json::json!({
                "access_token": if refreshing { "refreshed-access-token" } else { "first-access-token" },
                "token_type": "bearer",
                "expires_in": 3600,
                "refresh_token": "next-refresh-token",
                "scope": "mcp",
            }))
        }
        _ => text_response("404 Not Found", "no such endpoint"),
    }
}

fn json_response(body: &serde_json::Value) -> String {
    let body = body.to_string();
    format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn text_response(status: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

// Covers: traces must not include query/state from the MCP authorize URL
// Owner: MCP OAuth
#[test]
fn authorization_trace_origin_drops_query() {
    assert_eq!(
        authorization_trace_origin(
            "https://auth.example/authorize?state=secret&code_challenge=abc"
        ),
        "https://auth.example"
    );
    assert_eq!(authorization_trace_origin("not a url"), "unknown");
}
