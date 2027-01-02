//! An MCP server's OAuth sign-in (`rho/mcp/login`) through the real binary
//! and its socket, against a loopback server that is its own authorization
//! server, shaped as hosted MCP servers publish theirs: a 401 naming its
//! protected resource metadata, dynamic client registration, PKCE S256, a
//! public client, and the redirect's `iss`.

use std::{
    os::unix::process::ExitStatusExt,
    process::{Child, ExitStatus},
};

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{AuthLoginCancel, McpLogin, McpLoginComplete, McpProbe, SessionMcp, Stop},
    AuthLoginCancelParams, AuthLoginFinishedParams, Client, ClientEnvironment, DaemonNotification,
    ErrorCode, LoginId, LoginOutcome, LoginPrompt, McpLoginCompleteParams, McpLoginParams,
    McpProbeOutcome, McpProbeParams, McpProbeServer, McpToolInfo, Notifications, SessionMcpParams,
    SessionMcpStatus, StopParams,
};
use rho_tui_pty::fake_oauth_mcp::FakeOAuthMcp;

use super::{
    mcp_reload::{bash_true, run},
    sessions::{Sandbox, DEADLINE},
};

/// `fake`'s server table, without an `oauth` table: discovered from its 401.
fn table(fake: &FakeOAuthMcp) -> String {
    format!(
        "[mcp.servers.upsy]\ntransport = \"streamable_http\"\nurl = {:?}\n",
        fake.url()
    )
}

/// The fake, its files beside `sandbox`'s workspace.
fn start_fake(sandbox: &Sandbox) -> FakeOAuthMcp {
    FakeOAuthMcp::start(sandbox.workspace.parent().unwrap()).unwrap()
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
async fn probed(client: &Client) -> McpProbeOutcome {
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

/// What [`probed`] finds once the server is signed in.
fn signed_in() -> McpProbeOutcome {
    McpProbeOutcome::Connected {
        server_name: None,
        server_version: None,
        tools: vec![McpToolInfo::new(
            "remember",
            /*read_only*/ Some(false),
            /*read_only_hint*/ None,
        )],
        elapsed_ms: 0,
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
    let fake = start_fake(&sandbox);
    sandbox.set_config("bypass", &table(&fake));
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
    let registered_before = fake.recorded("register").unwrap().len();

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
    let authorized = fake.recorded("authorize").unwrap();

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
            LoginOutcome::Succeeded {
                refreshed: Vec::new()
            },
            vec![(SessionMcpStatus::Connected, 1)],
            signed_in(),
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
    let fake = start_fake(&sandbox);
    sandbox.set_config(
        "bypass",
        &format!(
            "{}\n[mcp.servers.own]\ntransport = \"streamable_http\"\nurl = {:?}\nheaders_from_env = {{ Authorization = \"OWN_TOKEN\" }}\n",
            table(&fake),
            fake.url()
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
            (
                login,
                LoginOutcome::Succeeded {
                    refreshed: Vec::new()
                }
            ),
            signed_in(),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// Starts signing `upsy` in at `sandbox`'s daemon and returns where the
/// browser goes to finish it, with what keeps the sign-in's client open.
async fn sign_in(sandbox: &Sandbox) -> (Client, Notifications, String) {
    let (client, mut notifications) = sandbox.connect_following().await;
    let login = client
        .request::<McpLogin>(&McpLoginParams::new("upsy", ClientEnvironment::default()))
        .await
        .unwrap()
        .login;
    let back = approve(&next_prompt(&mut notifications, &login).await.url).await;
    (client, notifications, back)
}

/// A daemon that stopped serving and waits to exit until it saved the
/// sign-in to `upsy`, which it does once the returned file drops.
async fn stopped_while_saving(sandbox: &Sandbox) -> (Child, std::fs::File) {
    let (stopped, client) = sandbox.spawn_daemon(sandbox.rho("tool-call"), &[]).await;
    let (_client, _notifications, back) = sign_in(sandbox).await;
    let held = sandbox.hold_credentials().await;
    // Answered or cut off by the stop: the save is what counts.
    let landing = tokio::spawn(reqwest::get(back));
    sandbox.credentials_asked().await;
    client.request::<Stop>(&StopParams {}).await.unwrap();
    sandbox
        .poll_until("the stopped daemon to wait for the save", async || {
            sandbox
                .isolated
                .daemon_log()
                .contains("until a credential is saved")
                .then_some(())
        })
        .await;
    landing.abort();
    (stopped, held)
}

/// Waits until the stopped daemon's process ended.
async fn ended(sandbox: &Sandbox, stopped: &mut Child) -> ExitStatus {
    sandbox
        .poll_until("the stopped daemon's process to end", async || {
            stopped.try_wait().unwrap()
        })
        .await
}

// Covers: a daemon stopped while it saves a sign-in, as while a keychain
// asks the user, waits for that save, however late it ends: the provider
// already took the sign-in before it back.
// Owner: daemon stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_daemon_finishes_the_sign_in_it_is_saving() {
    let sandbox = Sandbox::new();
    let fake = start_fake(&sandbox);
    sandbox.set_config("bypass", &table(&fake));

    let (mut stopped, held) = stopped_while_saving(&sandbox).await;
    drop(held);
    let exited = ended(&sandbox, &mut stopped).await;
    let client = sandbox.start_daemon("tool-call").await;

    assert_eq!(
        (exited.success(), probed(&client).await),
        (true, signed_in()),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a stopped daemon still saving a sign-in gives that up once
// another daemon runs, so that a keychain answered hours later cannot
// replace the sign-in made through that one, which starts and signs in as
// ever.
// Owner: daemon stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sign_in_a_stopped_daemon_still_saves_never_replaces_a_newer_one() {
    let sandbox = Sandbox::new();
    let fake = start_fake(&sandbox);
    sandbox.set_config("bypass", &table(&fake));

    let (mut stopped, held) = stopped_while_saving(&sandbox).await;
    let client = sandbox.start_daemon("tool-call").await;
    let exited = ended(&sandbox, &mut stopped).await;
    drop(held);
    let saved_late = probed(&client).await;
    let (_client, mut notifications, back) = sign_in(&sandbox).await;
    reqwest::get(&back).await.unwrap();
    let finished = next_finished(&mut notifications).await.outcome;

    assert_eq!(
        (
            exited.success(),
            saved_late,
            finished,
            probed(&client).await
        ),
        (
            true,
            McpProbeOutcome::NeedsLogin {
                error: String::new()
            },
            LoginOutcome::Succeeded {
                refreshed: Vec::new()
            },
            signed_in(),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a signal ends a stopped daemon that waits to save a sign-in, as
// when launchd boots its agent out for another start, or a person presses
// Ctrl+C again.
// Owner: daemon stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_signal_ends_a_stopped_daemon_that_is_still_saving() {
    let sandbox = Sandbox::new();
    let fake = start_fake(&sandbox);
    sandbox.set_config("bypass", &table(&fake));

    let (mut stopped, _held) = stopped_while_saving(&sandbox).await;
    // SAFETY: the call takes no pointers, and `stopped` is not reaped yet.
    assert_eq!(
        unsafe { libc::kill(stopped.id() as libc::pid_t, libc::SIGTERM) },
        0
    );

    assert_eq!(
        ended(&sandbox, &mut stopped).await.signal(),
        Some(libc::SIGTERM)
    );
}
