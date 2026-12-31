use pretty_assertions::assert_eq;
use serde_json::{json, Map, Value};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

use super::{call, Asked, Remote, RemoteError};
use rho_sessions::caller_context::CallerContext;
use rho_sessions::session::command::Action;

/// The JSON-RPC request `stream` carries; `None` for a request without one.
async fn asked(stream: &mut TcpStream) -> Option<Value> {
    let mut request = Vec::new();
    loop {
        if let Some(end) = request.windows(4).position(|window| window == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&request[..end]).to_lowercase();
            let length = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .map_or(0, |length| length.trim().parse().unwrap());
            if request.len() >= end + 4 + length {
                return serde_json::from_slice(&request[end + 4..]).ok();
            }
        }
        let mut chunk = [0; 4096];
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => return None,
            Ok(read) => request.extend_from_slice(&chunk[..read]),
        }
    }
}

/// A remote behind a proxy that loses the answer to `lost`, a method: it
/// answers that one 502, and `initialize` as a server does.
async fn remote_losing(lost: &'static str) -> Remote {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let request = asked(&mut stream).await.unwrap_or_default();
                let (status, body) = match request["method"].as_str() {
                    Some(method) if method == lost => ("502 Bad Gateway", String::new()),
                    Some("initialize") => (
                        "200 OK",
                        json!({"jsonrpc": "2.0", "id": request["id"], "result": {
                            "protocolVersion": request["params"]["protocolVersion"],
                            "capabilities": {"tools": {}},
                            "serverInfo": {"name": "remote", "version": "0"},
                        }})
                        .to_string(),
                    ),
                    Some(_) => ("202 Accepted", String::new()),
                    None => ("405 Method Not Allowed", String::new()),
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
            });
        }
    });
    Remote {
        name: "lab-box".into(),
        url,
        secret: "rho_mcp_secret".into(),
    }
}

// Covers: a message forwarded to a remote whose answer is lost once it was
// sent may have arrived, and the error says so; one the hub never sent, as
// it could not connect, did not, and a `wait` sends none. A miss has an
// agent send its message to another machine twice.
// Owner: hub routing, a call on a remote.
#[tokio::test]
async fn a_forwarded_message_whose_answer_is_lost_may_have_arrived() {
    rho_providers::ensure_rustls_ring_provider();
    let cases = [
        (Action::Prompt, "tools/call", true),
        (Action::Steer, "tools/call", true),
        (Action::Prompt, "initialize", false),
        (Action::Wait, "tools/call", false),
    ];
    let mut read = Vec::new();
    for (action, lost, _) in cases {
        let remote = remote_losing(lost).await;
        let arguments = Map::from_iter([("session".to_owned(), json!("s1"))]);
        let error = call(
            &remote,
            action,
            arguments,
            &CallerContext::ROOT,
            Asked::ByCall,
        )
        .await
        .unwrap_err();
        let may_have_arrived = match &error {
            RemoteError::Failed { message, .. } => message.contains("may have arrived"),
            RemoteError::Unreachable { .. } => false,
            RemoteError::Refused { .. } => panic!("{error}"),
        };
        read.push((action, lost, may_have_arrived));
    }

    assert_eq!(read, cases);
}
