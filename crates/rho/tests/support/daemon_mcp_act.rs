//! `rho mcp serve` sends every call to its daemon, which runs it through
//! its own session-control core (`rho/session_control/act`): one table in
//! the daemon counts each holder's sessions, whichever server made its
//! calls, and a check nobody's call asked for reaches only a daemon already
//! running.

use pretty_assertions::assert_eq;
use rmcp::{
    model::{
        CallToolRequest, CallToolRequestParams, ClientRequest, RequestMetaObject, ServerResult,
    },
    service::PeerRequestOptions,
};
use serde_json::{json, Map, Value};

use super::{bash, call, stdio_server, McpClient, Sandbox, BLOCKED, DEADLINE};

/// Calls `tool` with no arguments as a hub's watch forwards it, on nobody's
/// call: whether it answered without an error.
async fn call_as_a_watch(client: &McpClient, tool: &str) -> Result<(), String> {
    let meta = Map::from_iter([("rho/forwarded".to_owned(), Value::from("watch"))]);
    let request = ClientRequest::CallToolRequest(CallToolRequest::new(
        CallToolRequestParams::new(tool.to_owned()).with_arguments(Map::new()),
    ));
    let options = PeerRequestOptions::no_options().with_meta(RequestMetaObject(meta.into()));
    let answered = tokio::time::timeout(DEADLINE, async {
        client
            .send_request_with_option(request, options)
            .await
            .unwrap()
            .await_response()
            .await
            .unwrap()
    })
    .await
    .expect("the tool answers");
    let ServerResult::CallToolResult(result) = answered else {
        panic!("a tool result, not {answered:?}");
    };
    match result.is_error {
        Some(true) => Err(format!("{:?}", result.content)),
        _ => Ok(()),
    }
}

// Covers: two servers' calls for one holder count against its cap in the
// daemon's one table: a start through a second server is refused while the
// first server's session runs, naming the budget, and admitted once it
// ended.
// Owner: the daemon's session-control core, through rho mcp serve.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_holders_cap_counts_its_sessions_across_servers() {
    let sandbox = Sandbox::new();
    sandbox.set_permission_mode("bypass");
    let first = stdio_server(&sandbox, "tool-call", &["--max-sessions", "1"], &[]).await;
    let second = stdio_server(&sandbox, "tool-call", &["--max-sessions", "1"], &[]).await;
    let new = |prompt: String| json!({"workspace": sandbox.workspace, "prompt": prompt});

    let running = call(
        &first,
        "new",
        new(bash(&format!("touch started; {BLOCKED}"))),
    )
    .await
    .unwrap();
    let session = running["session"].clone();
    let refused = call(&second, "new", new("hello".into())).await;
    call(&first, "cancel", json!({"session": session}))
        .await
        .unwrap();
    let settled = call(
        &first,
        "wait",
        json!({"session": session, "timeout_secs": 50}),
    )
    .await
    .unwrap();
    let freed = call(&second, "new", new("hello".into())).await;

    assert_eq!(
        (refused, settled["state"].clone(), freed.map(drop)),
        (
            Err(
                "concurrent sessions budget for this machine's stdio caller: limit 1, asked 2"
                    .into()
            ),
            json!("cancelled"),
            Ok(()),
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a call a hub's watch forwards, on nobody's call, finds no daemon
// when none runs and starts none; a caller's own call then starts it, as
// any client does.
// Owner: rho mcp serve's daemon reach.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_watchs_call_never_starts_the_daemon() {
    let sandbox = Sandbox::new();
    let server = stdio_server(&sandbox, "tool-call", &[], &[]).await;

    let by_watch = call_as_a_watch(&server, "list").await;
    let after_watch = sandbox.isolated.daemon_socket();
    let by_call = call(&server, "list", json!({})).await.map(drop);
    let after_call = sandbox.isolated.daemon_socket();

    assert_eq!(
        (
            by_watch.is_err(),
            after_watch,
            by_call,
            after_call.is_some()
        ),
        (true, None, Ok(()), true),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
