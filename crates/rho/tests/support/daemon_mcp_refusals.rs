//! `rho mcp serve --http` saying the requests it refuses on stderr, which a
//! service's journal keeps, through the real binary.

use pretty_assertions::assert_eq;
use reqwest::Method;
use serde_json::json;

use super::{http_request, initialize, listening, next_line, rotate, Sandbox};

// Covers: a request without a token, one without a session ID, and one
// with a session the server does not know are each said on stderr with
// their status and reason, naming the token but never its secret or the
// session ID; a repeat of a refusal just said is counted, not said. Before
// this, a host stuck without its session after an upgrade failed every
// call for an hour, and the service's journal had nothing.
// Owner: rho mcp serve --http refusal log, through the actual binary.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn http_says_the_requests_it_refuses() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let sandbox = Sandbox::new();
    let allowed = sandbox.workspace.display().to_string();
    let bearer = format!(
        "Bearer {}",
        rotate(&sandbox, "grok", &["--workspace", &allowed])
    );
    let (_server, mut stderr, url) = listening(sandbox.rho("tool-call"), &[]).await;
    let list = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}).to_string();
    let token = [("Authorization", bearer.as_str())];
    let stale = [
        ("Authorization", bearer.as_str()),
        ("Mcp-Session-Id", "stale-session"),
    ];

    let statuses = [
        initialize(&url, &[]).await,
        http_request(&url, Method::POST, &token, &list).await,
        http_request(&url, Method::POST, &token, &list).await,
        http_request(&url, Method::POST, &stale, &list).await,
    ]
    .map(|response| response.status().as_u16());
    let lines = [
        next_line(&mut stderr).await,
        next_line(&mut stderr).await,
        next_line(&mut stderr).await,
    ];

    assert_eq!(
        (statuses, lines),
        (
            [401, 400, 400, 404],
            [
                "rho mcp serve: refused POST /mcp: 401 missing bearer token".to_owned(),
                "rho mcp serve: refused POST /mcp: 400 Bad Request: Session ID is required (token grok)".to_owned(),
                "rho mcp serve: refused POST /mcp: 404 Not Found: Session not found (token grok)".to_owned(),
            ]
        )
    );
}
