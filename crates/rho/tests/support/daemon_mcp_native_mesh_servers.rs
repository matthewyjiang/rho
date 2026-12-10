//! `rho mcp serve` across machines: the daemon runs a server's calls
//! (`rho/session_control/act`), so a stdio server on `a` reaches the
//! machines `a` links as the `sessions` tool does, while a token, which
//! names no machine it may reach, keeps to `a`'s own sessions, as in
//! [`super`].

use pretty_assertions::assert_eq;
use serde_json::{json, Value};

use super::{super::started, on_b, Linked};
use crate::mcp::{call, http_client, http_server, rotate};

// Covers: a stdio server on `a` lists `b`'s sessions by `machine` and reads
// one, which `a`'s agent started there, by its qualified id, but may start
// none there, having no session to start it from; an HTTP
// server's write token on `a` is refused the same list, naming the machine,
// though it reaches every workspace on `a`, and its list of every machine
// lists `a`'s alone, naming no other.
// Owner: the daemon's session-control core for front ends, through
// rho mcp serve and two linked daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_reaches_linked_machines_only_without_a_token() {
    let linked = Linked::start(rho_protocol::LinkGrant::default()).await;
    let b_workspace = linked.b.workspace.canonicalize().unwrap();
    let worker = started(
        &linked
            .ask(json!({"action": "new", "machine": "b", "workspace": b_workspace, "prompt": "hello"}))
            .await,
    );
    linked.done(&worker).await;
    let listed = call(&linked.host, "list", json!({"machine": "b"}))
        .await
        .unwrap();
    let read = call(&linked.host, "read", json!({"session": worker}))
        .await
        .map(drop);
    let no_start = call(
        &linked.host,
        "new",
        json!({"machine": "b", "workspace": b_workspace, "prompt": "hello"}),
    )
    .await;

    let secret = rotate(&linked.a, "hub", &["--scope", "write", "--workspace", "/"]);
    let (_server, url) = http_server(&linked.a, &[], &[]).await;
    let token = http_client(&url, &secret).await;
    let refused = call(&token, "list", json!({"machine": "b"})).await;
    let every = call(&token, "list", json!({"machine": "*"})).await.unwrap();

    let sessions = |listed: &Value| -> Vec<Value> {
        listed["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["session"].clone())
            .collect()
    };
    assert_eq!(
        (
            sessions(&listed),
            read,
            no_start,
            refused,
            every.get("unreachable").cloned()
        ),
        (
            vec![json!(worker)],
            Ok(()),
            Err("only a session starts sessions on b; this caller has none here".into()),
            Err("an MCP server token reaches this machine's sessions only, never b's".into()),
            None,
        ),
        "b's session {}; a's log:\n{}",
        on_b(&worker),
        linked.a.isolated.daemon_log()
    );
}
