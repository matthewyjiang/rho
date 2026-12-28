use std::time::Duration;

use pretty_assertions::assert_eq;
use rmcp::{
    model::{CallToolRequestParams, CallToolResponse, CallToolResult},
    service::RequestContext,
    transport::async_rw::AsyncRwTransport,
    ErrorData,
};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;

/// A server whose tool, named by a number, takes that many seconds.
struct Slow;

impl ServerHandler for Slow {
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        // timing-ok: the tests' clock is paused.
        tokio::time::sleep(Duration::from_secs(request.name.parse().unwrap())).await;
        Ok(CallToolResult::success(Vec::new()).into())
    }
}

/// The ids answered to a host that writes a call of each of `seconds` and
/// closes stdin at once, how many seconds the server ran on, and whether it
/// ended well.
async fn answered(seconds: &[u64]) -> (Vec<u64>, u64, bool) {
    let (host, server) = tokio::io::duplex(64 * 1024);
    let (mut from_server, mut to_server) = tokio::io::split(host);
    let (stdin, stdout) = tokio::io::split(server);
    let mut lines = vec![
        json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "host", "version": "1"},
        }}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    ];
    lines.extend((1u64..).zip(seconds).map(|(id, seconds)| {
        json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {"name": seconds.to_string()}})
    }));
    for line in lines {
        to_server
            .write_all(format!("{line}\n").as_bytes())
            .await
            .unwrap();
    }
    to_server.shutdown().await.unwrap();

    let started = Instant::now();
    let served = serve(Slow, AsyncRwTransport::new_server(stdin, stdout)).await;
    let ran = started.elapsed().as_secs();

    let mut answers = String::new();
    from_server.read_to_string(&mut answers).await.unwrap();
    let ids = answers
        .lines()
        .map(|line| {
            serde_json::from_str::<Value>(line).unwrap()["id"]
                .as_u64()
                .unwrap()
        })
        .collect();
    (ids, ran, served.is_ok())
}

#[tokio::test(start_paused = true)]
async fn the_calls_read_before_stdin_closed_are_answered() {
    assert_eq!(answered(&[70, 0, 7]).await, (vec![0, 2, 3, 1], 70, true));
}

#[tokio::test(start_paused = true)]
async fn a_closed_stdin_ends_the_server_though_a_call_never_answers() {
    assert_eq!(answered(&[3600, 1]).await, (vec![0, 2], 75, false));
}
