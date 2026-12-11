//! An MCP server's OAuth sign-in (`rho/mcp/login`) through the real binary
//! and its socket, against a loopback server that is its own authorization
//! server, shaped as hosted MCP servers publish theirs: a 401 naming its
//! protected resource metadata, dynamic client registration, PKCE S256, a
//! public client, and the redirect's `iss`.

use std::{
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Child, Command, Stdio},
};

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{AuthLoginCancel, McpLogin, McpLoginComplete, McpProbe, SessionMcp},
    AuthLoginCancelParams, AuthLoginFinishedParams, ClientEnvironment, DaemonNotification,
    ErrorCode, LoginId, LoginOutcome, LoginPrompt, McpLoginCompleteParams, McpLoginParams,
    McpProbeOutcome, McpProbeParams, McpProbeServer, Notifications, SessionMcpParams,
    SessionMcpStatus,
};
use serde_json::Value;

use super::{
    mcp_reload::{bash_true, run},
    sessions::{Sandbox, DEADLINE},
};

/// The fake: the MCP endpoint answers 401 without its access token, and
/// `/authorize` approves at once, as a person clicking Allow, redirecting
/// with the code, the state and the issuer. Its metadata lists scopes the
/// 401 names none of. Prints its port, and appends each registration and
/// each authorization request's query, as JSON, to the file it is given.
const SERVER: &str = r#"import json, sys, urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
TOKEN = "fake-access-token"
record = sys.argv[1]
def note(kind, value):
    with open(record, "a") as f:
        f.write(json.dumps({"kind": kind, "value": value}) + "\n")
class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass
    def reply(self, status, body, headers=()):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("content-type", "application/json")
        for name, value in headers:
            self.send_header(name, value)
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
    def do_GET(self):
        path, _, query = self.path.partition("?")
        origin = "http://127.0.0.1:%d" % self.server.server_port
        if path.startswith("/.well-known/oauth-protected-resource"):
            self.reply(200, {"resource": origin + "/mcp", "authorization_servers": [origin],
                             "scopes_supported": ["memory", "files", "gmail", "stripe"]})
        elif path == "/.well-known/oauth-authorization-server":
            self.reply(200, {"issuer": origin, "authorization_endpoint": origin + "/authorize",
                             "token_endpoint": origin + "/token",
                             "registration_endpoint": origin + "/register",
                             "scopes_supported": ["memory", "files", "gmail", "stripe"],
                             "response_types_supported": ["code"],
                             "code_challenge_methods_supported": ["S256"],
                             "token_endpoint_auth_methods_supported": ["none"],
                             "authorization_response_iss_parameter_supported": True})
        elif path == "/authorize":
            params = dict(urllib.parse.parse_qsl(query))
            note("authorize", params)
            back = params["redirect_uri"] + "?" + urllib.parse.urlencode(
                {"code": "granted-code", "state": params["state"], "iss": origin})
            self.send_response(302)
            self.send_header("location", back)
            self.send_header("content-length", "0")
            self.end_headers()
        else:
            self.reply(404, {})
    def do_POST(self):
        path = self.path.partition("?")[0]
        body = self.rfile.read(int(self.headers.get("content-length") or 0)).decode()
        origin = "http://127.0.0.1:%d" % self.server.server_port
        if path == "/register":
            registration = json.loads(body)
            note("register", registration)
            self.reply(201, dict(registration, client_id="fake-client"))
        elif path == "/token":
            self.reply(200, {"access_token": TOKEN, "token_type": "Bearer", "expires_in": 3600,
                             "refresh_token": "fake-refresh"})
        elif path == "/mcp" and self.headers.get("authorization") != "Bearer " + TOKEN:
            self.reply(401, {"error": "invalid_token"}, [("www-authenticate",
                'Bearer error="invalid_token", resource_metadata="%s/.well-known/oauth-protected-resource/mcp"' % origin)])
        elif path == "/mcp":
            message = json.loads(body)
            if "id" not in message:
                self.send_response(202)
                self.send_header("content-length", "0")
                self.end_headers()
                return
            method = message.get("method")
            if method == "initialize":
                result = {"protocolVersion": message["params"]["protocolVersion"],
                          "capabilities": {"tools": {}}, "serverInfo": {"name": "fake", "version": "1"}}
            elif method == "tools/list":
                result = {"tools": [{"name": "remember", "inputSchema": {"type": "object"}}]}
            else:
                result = {}
            self.reply(200, {"jsonrpc": "2.0", "id": message["id"], "result": result})
        else:
            self.reply(404, {})
    def do_DELETE(self):
        self.send_response(200)
        self.send_header("content-length", "0")
        self.end_headers()
server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
print(server.server_port, flush=True)
server.serve_forever()
"#;

/// The fake OAuth MCP server, stopped when dropped.
struct FakeServer {
    child: Child,
    record: PathBuf,
    url: String,
}

impl FakeServer {
    fn start(sandbox: &Sandbox) -> Self {
        let root = sandbox.workspace.parent().unwrap();
        let (script, record) = (root.join("oauth_mcp.py"), root.join("oauth_mcp.jsonl"));
        std::fs::write(&script, SERVER).unwrap();
        let mut child = Command::new("python3")
            .arg(&script)
            .arg(&record)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut port = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut port)
            .unwrap();
        let url = format!("http://127.0.0.1:{}/mcp", port.trim());
        Self { child, record, url }
    }

    /// Its server's table, without an `oauth` table: discovered from its 401.
    fn table(&self) -> String {
        format!(
            "[mcp.servers.upsy]\ntransport = \"streamable_http\"\nurl = {:?}\n",
            self.url
        )
    }

    /// What it recorded of `kind`, in order.
    fn recorded(&self, kind: &str) -> Vec<Value> {
        std::fs::read_to_string(&self.record)
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|entry| entry["kind"] == kind)
            .map(|entry| entry["value"].clone())
            .collect()
    }
}

impl Drop for FakeServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

async fn next_login(notifications: &mut Notifications) -> DaemonNotification {
    loop {
        let notification = tokio::time::timeout(DEADLINE, notifications.recv())
            .await
            .expect("the daemon relays the login")
            .expect("the connection stays open");
        if matches!(
            notification,
            DaemonNotification::LoginPrompt(_) | DaemonNotification::LoginFinished(_)
        ) {
            return notification;
        }
    }
}

async fn next_prompt(notifications: &mut Notifications, login: &LoginId) -> LoginPrompt {
    match next_login(notifications).await {
        DaemonNotification::LoginPrompt(params) if &params.login == login => params.prompt,
        other => panic!("expected login {login}'s prompt, got {other:?}"),
    }
}

async fn next_finished(notifications: &mut Notifications) -> AuthLoginFinishedParams {
    match next_login(notifications).await {
        DaemonNotification::LoginFinished(params) => params,
        other => panic!("expected a login's end, got {other:?}"),
    }
}

/// Opens `url` as a browser would, approving at once, and returns where
/// the authorization server sent it back to, without going there.
async fn approve(url: &str) -> String {
    rho_providers::ensure_rustls_ring_provider();
    let browser = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let response = browser.get(url).send().await.unwrap();
    response.headers()["location"].to_str().unwrap().to_owned()
}

/// The saved server's probe outcome.
async fn probed(client: &rho_protocol::Client) -> McpProbeOutcome {
    let params = McpProbeParams::new(
        McpProbeServer::Saved {
            identity: "upsy".to_owned(),
        },
        ClientEnvironment::default(),
    );
    match client.request::<McpProbe>(&params).await.unwrap().outcome {
        McpProbeOutcome::Connected { tools, .. } => McpProbeOutcome::Connected {
            server_name: None,
            server_version: None,
            tools,
            elapsed_ms: 0,
        },
        McpProbeOutcome::NeedsLogin { .. } => McpProbeOutcome::NeedsLogin {
            error: String::new(),
        },
        outcome => outcome,
    }
}

// Covers: a URL server with no `oauth` table whose 401 points at OAuth
// metadata needs a sign-in in a session and a probe, which neither starts;
// a client on another machine than the daemon signs it in through its own
// loopback listener: the daemon refuses a redirect with another state,
// exchanges the right one, asks only for the scopes the 401 named (none),
// and the waiting session starts the server with the new tokens before
// the login ends.
// Owner: daemon MCP sign-in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_signs_a_discovered_server_in_through_its_own_listener() {
    const REDIRECT: &str = "http://127.0.0.1:47999/oauth/callback";
    let sandbox = Sandbox::new();
    let fake = FakeServer::start(&sandbox);
    sandbox.set_config("bypass", &fake.table());
    sandbox.start_daemon("tool-call").await;
    let (client, mut notifications) = sandbox.connect_following().await;
    let session = sandbox.new_session(&client).await;
    run(&sandbox, &client, &session, bash_true()).await;
    let status = async || {
        let inventory = client
            .request::<SessionMcp>(&SessionMcpParams {
                session: session.clone(),
            })
            .await
            .unwrap();
        inventory
            .servers
            .iter()
            .map(|server| (server.status, server.tool_count))
            .collect::<Vec<_>>()
    };
    let before = (status().await, probed(&client).await);
    let registered_before = fake.recorded("register").len();

    let login = client
        .request::<McpLogin>(
            &McpLoginParams::new("upsy", ClientEnvironment::default()).with_redirect_uri(REDIRECT),
        )
        .await
        .unwrap()
        .login;
    let prompt = next_prompt(&mut notifications, &login).await;
    let back = approve(&prompt.url).await;
    let forged = back.replace("state=", "state=forged");
    let refused = client
        .request::<McpLoginComplete>(&McpLoginCompleteParams::new(login.clone(), forged))
        .await
        .map_err(|error| error.error_code());
    client
        .request::<McpLoginComplete>(&McpLoginCompleteParams::new(login, back.clone()))
        .await
        .unwrap();
    let finished = next_finished(&mut notifications).await.outcome;
    // The login ends once the session waiting on the server started it.
    let after = status().await;
    let authorized = fake.recorded("authorize");

    assert_eq!(
        (
            before,
            registered_before,
            refused,
            back.starts_with(REDIRECT),
            finished,
            after,
            probed(&client).await,
            authorized.len(),
            authorized[0].get("scope"),
        ),
        (
            (
                vec![(SessionMcpStatus::NeedsLogin, 0)],
                McpProbeOutcome::NeedsLogin {
                    error: String::new()
                },
            ),
            0,
            Err(Some(ErrorCode::InvalidParams)),
            true,
            LoginOutcome::Succeeded,
            vec![(SessionMcpStatus::Connected, 1)],
            McpProbeOutcome::Connected {
                server_name: None,
                server_version: None,
                tools: vec!["remember".to_owned()],
                elapsed_ms: 0,
            },
            1,
            None,
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a client on the daemon's machine, as the TUI is, signs a server
// in through the daemon's own loopback listener: the browser's redirect to
// it finishes the login, and nothing needs handing over. One sign-in per
// server runs at a time, `rho/auth/login_cancel` ends one, and a server
// whose config sends its own `Authorization` header is refused before
// anything is fetched.
// Owner: daemon MCP sign-in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_signs_a_server_in_through_the_daemons_listener() {
    let sandbox = Sandbox::new();
    let fake = FakeServer::start(&sandbox);
    sandbox.set_config(
        "bypass",
        &format!(
            "{}\n[mcp.servers.own]\ntransport = \"streamable_http\"\nurl = {:?}\nheaders_from_env = {{ Authorization = \"OWN_TOKEN\" }}\n",
            fake.table(),
            fake.url
        ),
    );
    sandbox.start_daemon("tool-call").await;
    let (client, mut notifications) = sandbox.connect_following().await;
    let start = async |identity: &str| {
        client
            .request::<McpLogin>(&McpLoginParams::new(identity, ClientEnvironment::default()))
            .await
            .map(|response| response.login)
            .map_err(|error| error.error_code())
    };

    let refused = start("own").await.err();
    let cancelled = start("upsy").await.unwrap();
    next_prompt(&mut notifications, &cancelled).await;
    let busy = start("upsy").await.err();
    client
        .request::<AuthLoginCancel>(&AuthLoginCancelParams {
            login: cancelled.clone(),
        })
        .await
        .unwrap();
    let cancel_ended = next_finished(&mut notifications).await;
    let login = start("upsy").await.unwrap();
    let prompt = next_prompt(&mut notifications, &login).await;
    let back = approve(&prompt.url).await;
    let landed = reqwest::get(&back).await.unwrap().status();
    let finished = next_finished(&mut notifications).await;

    assert_eq!(
        (
            refused,
            busy,
            (cancel_ended.login, cancel_ended.outcome),
            landed.is_success(),
            (finished.login, finished.outcome),
            probed(&client).await,
        ),
        (
            Some(Some(ErrorCode::InvalidParams)),
            Some(Some(ErrorCode::LoginBusy)),
            (cancelled, LoginOutcome::Cancelled),
            true,
            (login, LoginOutcome::Succeeded),
            McpProbeOutcome::Connected {
                server_name: None,
                server_version: None,
                tools: vec!["remember".to_owned()],
                elapsed_ms: 0,
            },
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
