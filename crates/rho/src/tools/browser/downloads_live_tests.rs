//! Downloads through a session's browser tools, against a real
//! chrome-headless-shell. Set `RHO_BROWSER_EXECUTABLE` to one and run with
//! `cargo test -p rho-coding-agent --lib tools::browser::downloads -- --ignored`.

use super::super::session_tabs;
use crate::browser::config::BrowserConfig;
use crate::browser::Browsers;
use crate::permission::{PermissionMode, SessionWriteLog};
use crate::session_temp_dir::{temp_root, SessionTempDir};
use pretty_assertions::assert_eq;
use rho_sdk::{SessionId, ToolHost, ToolHostCall, Workspace};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// A link that fills the top left of the viewport, to a file with a name
/// that would leave the directory and hide in it.
const PAGE: &str = r##"<title>start</title><a href="/file" style="position: absolute; left: 0; top: 0; width: 200px; height: 100px">get</a>"##;

/// Serves [`PAGE`], a file at `/file`, and at `/slow` one that takes longer
/// than a call waits for.
async fn serve() -> std::net::SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut request = vec![0; 4096];
                let read = stream.read(&mut request).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&request[..read]).into_owned();
                let path = request.split_whitespace().nth(1).unwrap_or("/");
                let head = |kind: &str, length: usize| {
                    format!("HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\ncontent-length: {length}\r\nconnection: close\r\n")
                };
                let attachment = "content-disposition: attachment; filename=\"../.profile\"";
                if path == "/" {
                    let page = format!("{}\r\n{PAGE}", head("text/html", PAGE.len()));
                    let _ = stream.write_all(page.as_bytes()).await;
                    return;
                }
                let start = format!(
                    "{}{attachment}\r\n\r\nab",
                    head("application/octet-stream", 4)
                );
                let _ = stream.write_all(start.as_bytes()).await;
                if path == "/slow" {
                    tokio::time::sleep(super::GRACE * 3).await;
                }
                let _ = stream.write_all(b"cd").await;
            });
        }
    });
    address
}

// Covers: the reply to a click or a navigate that downloads says where the
// file is, under a safe name of its own; one that takes longer is told as
// still downloading and its end by a later wait; and deleting the session
// deletes them. Without the path in a reply the agent cannot find a file it
// was just told it has.
// Owner: browser tools, as a session runs them
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn replies_say_where_downloads_were_saved() {
    let executable = std::env::var_os("RHO_BROWSER_EXECUTABLE")
        .expect("needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE");
    let home = tempfile::tempdir().unwrap();
    let config = BrowserConfig {
        executable: Some(executable.into()),
        ..BrowserConfig::default()
    };
    let browsers = Browsers::for_tests(home.path(), config.clone());
    let session = SessionId::new();
    let browser = Browsers::session(Some(&browsers), &session).unwrap();
    let bundle = session_tabs(browser).agent_bundle(/*max_output_bytes*/ 50_000, &config);
    let policy = PermissionMode::Supervised
        .workspace_policy(SessionWriteLog::default(), None)
        .expect("a checked mode");
    let mut host = ToolHost::builder()
        .workspace(Workspace::new(home.path()).unwrap())
        .workspace_policy(policy);
    for tool in crate::tools::sdk_registry::ToolBundle::tools(&bundle) {
        host = host.tool_shared(std::sync::Arc::clone(tool));
    }
    let host = host.build().unwrap();
    let call = async |name: &str, arguments: Value| {
        let mut run = host.start(ToolHostCall::new(name, arguments)).unwrap();
        while run.next_event().await.is_some() {}
        run.outcome().await.unwrap().content().to_owned()
    };
    let site = format!("http://{}", serve().await);

    call("navigate", json!({ "url": site })).await;
    let clicked = call(
        "left_click",
        json!({ "target": { "type": "coordinate", "x": 50, "y": 50 } }),
    )
    .await;
    let navigated = call("navigate", json!({ "url": format!("{site}/file") })).await;
    let slow = call("navigate", json!({ "url": format!("{site}/slow") })).await;
    let mut done = String::new();
    while !done.contains("- saved") {
        done = call("wait", json!({ "duration": 1 })).await;
    }
    browsers.close().await;

    let dir = SessionTempDir::downloads(&temp_root(), &session).unwrap();
    let saved = |name: &str, path: &str| {
        format!(
            "- saved {} (4 bytes), from \"{site}{path}\"",
            dir.join(name).display()
        )
    };
    for (reply, line) in [
        (&clicked, saved("profile", "/file")),
        (&navigated, saved("profile (1)", "/file")),
        (&done, saved("profile (2)", "/slow")),
    ] {
        assert!(reply.contains(&line), "{reply}\nshould have\n{line}");
    }
    assert!(
        navigated.contains("is a download, not a page"),
        "{navigated}"
    );
    assert!(slow.contains("- still downloading \"profile\""), "{slow}");
    assert_eq!(
        std::fs::read_to_string(dir.join("profile (2)")).unwrap(),
        "abcd"
    );
    SessionTempDir::delete_downloads(&temp_root(), &session).unwrap();
    assert!(!dir.exists());
}
