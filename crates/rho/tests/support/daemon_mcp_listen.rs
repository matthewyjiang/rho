//! The MCP server the daemon runs itself, on the addresses it listens on:
//! the tools reach the daemon they run in, before and after it restarts.

use pretty_assertions::assert_eq;
use rho_protocol::{methods::McpGet, McpGetParams, McpServeServer, McpServeTransport};
use serde_json::json;

use super::{bash, call, http_client, initialize, rotate, Sandbox, BLOCKED};
use crate::network::{listen_as, listening};

/// The secret of a new token that reaches the sandbox's workspace.
fn token(sandbox: &Sandbox) -> String {
    let workspace = sandbox.workspace.display().to_string();
    rotate(
        sandbox,
        "host",
        &["--scope", "write", "--workspace", &workspace],
    )
}

/// The MCP servers the daemon knows of.
async fn servers(sandbox: &Sandbox) -> Vec<McpServeServer> {
    let client = sandbox.connect().await;
    client
        .request::<McpGet>(&McpGetParams::default())
        .await
        .unwrap()
        .servers
}

// Covers: an MCP host starts sessions through the daemon's own address, held
// to the record's cap; each address answers only for what it serves; the
// daemon lists itself as the server on each that serves MCP; and a
// restarted one serves the host's token again, with no session of its own
// left over from before.
// Owner: daemon_listen's MCP server, over the daemon's own socket.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_daemon_serves_mcp_on_its_own_addresses() {
    rho_providers::ensure_rustls_ring_provider();
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    listen_as(
        &sandbox,
        json!({"max_sessions": 1}),
        &[
            ("127.0.0.1:0", "both"),
            ("127.0.0.1:0", "mcp"),
            ("127.0.0.1:0", "bridge"),
        ],
    )
    .await;
    let _client = sandbox.start_daemon("tool-call").await;
    let mut addresses = Vec::new();
    for at in 0..3 {
        addresses.push(listening(&sandbox, at).await);
    }
    let token = token(&sandbox);
    let bearer = format!("Bearer {token}");
    let url = |at: usize| format!("http://{}/mcp", addresses[at]);

    let mut answered = Vec::new();
    for address in &addresses {
        let mut statuses = Vec::new();
        for path in ["mcp", "ws"] {
            let url = format!("http://{address}/{path}");
            let answer = initialize(&url, &[("Authorization", &bearer)]).await;
            statuses.push(answer.status().as_u16() != 404);
        }
        answered.push(statuses);
    }
    assert_eq!(
        answered,
        [[true, true], [true, false], [false, true]],
        "whether each address has /mcp and /ws"
    );
    let mut listed: Vec<_> = servers(&sandbox)
        .await
        .into_iter()
        .map(|server| server.transport)
        .collect();
    let mut served = [0, 1].map(|at| McpServeTransport::http(url(at)));
    listed.sort_by_key(|transport| format!("{transport:?}"));
    served.sort_by_key(|transport| format!("{transport:?}"));
    assert_eq!(listed, served);

    let new = |prompt: String| json!({"workspace": sandbox.workspace, "prompt": prompt});
    let client = http_client(&url(0), &token).await;
    let running = call(&client, "new", new(bash(BLOCKED))).await.unwrap();
    let elsewhere = http_client(&url(1), &token).await;
    assert_eq!(
        call(&elsewhere, "new", new("hello".to_owned())).await,
        Err("concurrent sessions budget for token \"host\": limit 1, asked 2".to_owned())
    );
    let session = json!({"session": running["session"]});
    call(&client, "cancel", session.clone()).await.unwrap();

    let restarted = tokio::process::Command::from(sandbox.rho("tool-call"))
        .args(["daemon", "restart"])
        .status()
        .await
        .unwrap();
    assert!(restarted.success());

    let again = format!("http://{}/mcp", listening(&sandbox, 0).await);
    let client = http_client(&again, &token).await;
    call(&client, "read", session).await.unwrap();
    assert_eq!(servers(&sandbox).await.len(), 2);
}

// Covers: saved webhook watches that do not read stop neither the daemon nor
// its MCP server, which says it keeps none, quotes nothing of them in the
// log, and leaves the file for a person to mend, after which it keeps them.
// Owner: the daemon's own MCP server.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_daemon_with_damaged_watches_serves_everything_else() {
    rho_providers::ensure_rustls_ring_provider();
    let sandbox = Sandbox::new();
    listen_as(&sandbox, json!({}), &[("127.0.0.1:0", "mcp")]).await;
    let watches = sandbox.isolated.rho_home().join("mcp-serve/watches.json");
    std::fs::create_dir_all(watches.parent().unwrap()).unwrap();
    let damaged = r#"{"watches": "sEcret"}"#;
    std::fs::write(&watches, damaged).unwrap();
    let _client = sandbox.start_daemon("tool-call").await;
    let url = format!("http://{}/mcp", listening(&sandbox, 0).await);
    let client = http_client(&url, &token(&sandbox)).await;

    // Refused whatever the server keeps, but for the webhook once it keeps any.
    let watch = json!({"session": "none", "webhook": "none"});
    let refused = call(&client, "watch", watch.clone()).await.unwrap_err();
    call(&client, "list", json!({})).await.unwrap();
    assert_eq!(std::fs::read_to_string(&watches).unwrap(), damaged);
    let log = sandbox.isolated.daemon_log();
    assert!(log.contains("watches.json does not parse"), "{log}");
    assert!(!log.contains("sEcret"), "{log}");

    std::fs::write(&watches, "{}").unwrap();
    let restarted = tokio::process::Command::from(sandbox.rho("tool-call"))
        .args(["daemon", "restart"])
        .status()
        .await
        .unwrap();
    assert!(restarted.success());
    let url = format!("http://{}/mcp", listening(&sandbox, 0).await);
    let client = http_client(&url, &token(&sandbox)).await;
    let mended = call(&client, "watch", watch).await.unwrap_err();
    assert_ne!(mended, refused, "watches are still off");
}
