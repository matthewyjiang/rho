//! `rho mcp serve --http` saying the requests it refuses on stderr, which a
//! service's journal keeps, through the real binary.

use pretty_assertions::assert_eq;
use reqwest::Method;
use serde_json::json;
#[cfg(unix)]
use std::os::unix::process::CommandExt as _;
#[cfg(unix)]
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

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
    rho_providers::ensure_rustls_ring_provider();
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

// Covers: a host's connection, quiet between two calls, stays open while
// connections without a token are more than the server takes, which a low
// hard limit on open files makes fewer.
// Owner: rho mcp serve --http, which tells the newcomers' limit who signed
// in, through the actual binary.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_flood_without_a_token_leaves_a_hosts_connection_open() {
    const FILES: libc::rlim_t = 128;
    // More than the server takes with that many files, a quarter of them.
    const FLOOD: usize = 40;
    let sandbox = Sandbox::new();
    let allowed = sandbox.workspace.display().to_string();
    let secret = rotate(&sandbox, "host", &["--workspace", &allowed]);
    let mut rho = sandbox.rho("tool-call");
    // SAFETY: setrlimit is async-signal-safe and only reads its argument.
    unsafe {
        rho.pre_exec(|| {
            let limit = libc::rlimit {
                rlim_cur: FILES,
                rlim_max: FILES,
            };
            match libc::setrlimit(libc::RLIMIT_NOFILE, &limit) {
                0 => Ok(()),
                _ => Err(std::io::Error::last_os_error()),
            }
        });
    }
    let (_server, _stderr, url) = listening(rho, &[]).await;
    let address = url
        .trim_start_matches("http://")
        .trim_end_matches("/mcp")
        .to_owned();
    // Answered 400, with no session: enough to tell that it is answered.
    let call = format!(
        "GET /mcp HTTP/1.1\r\nhost: {address}\r\nauthorization: Bearer {secret}\r\naccept: text/event-stream\r\n\r\n"
    );
    let mut host = TcpStream::connect(&address).await.unwrap();
    is_answered(&mut host, &call).await;

    let mut flood = Vec::new();
    for _ in 0..FLOOD {
        let mut held = TcpStream::connect(&address).await.unwrap();
        held.write_all(b"POST /mcp HTTP/1.1\r\n").await.unwrap();
        flood.push(held);
    }
    // Ends once the server closed the oldest, so it was full.
    let _ = flood[0].read_to_end(&mut Vec::new()).await;

    is_answered(&mut host, &call).await;
}

/// Sends `call` on `host` and reads its answer, which leaves it open.
#[cfg(unix)]
async fn is_answered(host: &mut TcpStream, call: &str) {
    host.write_all(call.as_bytes()).await.unwrap();
    let mut read = Vec::new();
    while !read.ends_with(b"Session ID is required") {
        assert_ne!(
            host.read_buf(&mut read).await.unwrap(),
            0,
            "closed after {:?}",
            String::from_utf8_lossy(&read)
        );
    }
}
