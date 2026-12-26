//! Downloads through a session's browser tools, against a real
//! chrome-headless-shell. Set `RHO_BROWSER_EXECUTABLE` to one and run with
//! `cargo test -p rho-coding-agent --lib tools::browser::downloads -- --ignored`.

use super::super::session_tabs;
use crate::browser::config::BrowserConfig;
use crate::browser::Browsers;
use crate::permission::{PermissionMode, SessionWriteLog};
use crate::session_temp_dir::{temp_root, SessionTempDir};
use crate::tools::sdk_registry::ToolBundle;
use pretty_assertions::assert_eq;
use rho_sdk::{SessionId, ToolHost, ToolHostCall, Workspace};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// A link that fills the top left of the viewport, to a file with a name
/// that would leave the directory.
const PAGE: &str = r##"<title>start</title><a href="/file" style="position: absolute; left: 0; top: 0; width: 200px; height: 100px">get</a>"##;

/// A frame from another site, which downloads a file that never ends.
const EMBEDS: &str = r##"<iframe src="http://localhost:PORT/downloads"></iframe>"##;
const DOWNLOADS: &str = "<script>location = '/hangs'</script>";

/// What each file starts with. The browser starts no download before it has
/// read enough to tell the type of the file, which a few bytes are not.
const START: [u8; 1024] = [b'x'; 1024];

/// Serves [`PAGE`], [`EMBEDS`] at `/embeds`, a file at `/file`, at `/slow` one
/// that takes longer than a call waits for, and at `/hangs` one that never ends.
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
                let attachment = "content-disposition: attachment; filename=\"../notes.txt\"";
                let page = match path {
                    "/" => Some(PAGE.to_owned()),
                    "/embeds" => Some(EMBEDS.replace("PORT", &address.port().to_string())),
                    "/downloads" => Some(DOWNLOADS.to_owned()),
                    _ => None,
                };
                if let Some(page) = page {
                    let page = format!("{}\r\n{page}", head("text/html", page.len()));
                    let _ = stream.write_all(page.as_bytes()).await;
                    return;
                }
                let start = format!(
                    "{}{attachment}\r\n\r\n",
                    head("application/octet-stream", START.len() + 3)
                );
                let _ = stream.write_all(start.as_bytes()).await;
                let _ = stream.write_all(&START).await;
                if path == "/slow" {
                    // timing-ok: the file must take longer than a call waits for one
                    tokio::time::sleep(super::GRACE * 3).await;
                }
                if path == "/hangs" {
                    // Open until the browser lets go.
                    let _ = stream.read(&mut [0]).await;
                    return;
                }
                let _ = stream.write_all(b"end").await;
            });
        }
    });
    address
}

// Covers: the reply to a click or a navigate that downloads says where the
// file is, under a safe name of its own; one that takes longer is told as
// still downloading and its end by the wait it finishes in; a session opened
// again after its unload is told once of the one that cut off, of which no
// file stays; and deleting the session deletes them. Without the path in a
// reply the agent cannot find a file it was just told it has.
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
    let tabs = session_tabs(browser);
    let bundle = tabs.agent_bundle(/*max_output_bytes*/ 50_000, &config);
    let host_of = |bundle: &dyn ToolBundle| {
        let policy = PermissionMode::Supervised
            .workspace_policy(SessionWriteLog::default(), None)
            .expect("a checked mode");
        let mut host = ToolHost::builder()
            .workspace(Workspace::new(home.path()).unwrap())
            .workspace_policy(policy);
        for tool in bundle.tools() {
            host = host.tool_shared(std::sync::Arc::clone(tool));
        }
        host.build().unwrap()
    };
    let call = async |host: &ToolHost, name: &str, arguments: Value| {
        let mut run = host.start(ToolHostCall::new(name, arguments)).unwrap();
        while run.next_event().await.is_some() {}
        run.outcome().await.unwrap().content().to_owned()
    };
    let host = host_of(&bundle);
    let site = format!("http://{}", serve().await);

    call(&host, "navigate", json!({ "url": site })).await;
    let clicked = call(
        &host,
        "left_click",
        json!({ "target": { "type": "coordinate", "x": 50, "y": 50 } }),
    )
    .await;
    let navigated = call(&host, "navigate", json!({ "url": format!("{site}/file") })).await;
    let slow = call(&host, "navigate", json!({ "url": format!("{site}/slow") })).await;
    // The file is done well before this wait is.
    let done = call(&host, "wait", json!({ "duration": 5 })).await;
    let hangs = call(&host, "navigate", json!({ "url": format!("{site}/hangs") })).await;
    // As when the daemon unloads the session, then opens it again.
    tabs.shutdown().await;
    drop((host, bundle, tabs));
    let browser = Browsers::session(Some(&browsers), &session).unwrap();
    let reopened = session_tabs(browser).agent_bundle(/*max_output_bytes*/ 50_000, &config);
    let host = host_of(&reopened);
    let cut_off = call(&host, "wait", json!({ "duration": 1 })).await;
    let told_once = call(&host, "wait", json!({ "duration": 0 })).await;
    let unfinished = SessionTempDir::unfinished_downloads(&temp_root(), home.path()).unwrap();
    let left = std::fs::read_dir(&unfinished)
        .unwrap()
        .flat_map(|context| {
            std::fs::read_dir(context.unwrap().path())
                .into_iter()
                .flatten()
        })
        .count();
    browsers.close().await;

    let dir = SessionTempDir::downloads(&temp_root(), &session).unwrap();
    let saved = |name: &str, path: &str| {
        format!(
            "- saved {} (1027 bytes), from \"{site}{path}\"",
            dir.join(name).display()
        )
    };
    for (reply, line) in [
        (&clicked, saved("_notes.txt", "/file")),
        (&navigated, saved("_notes (1).txt", "/file")),
        (&done, saved("_notes (2).txt", "/slow")),
    ] {
        assert!(reply.contains(&line), "{reply}\nshould have\n{line}");
    }
    assert!(
        navigated.contains("is a download, not a page"),
        "{navigated}"
    );
    for reply in [&slow, &hangs] {
        assert!(
            reply.contains("- still downloading \"_notes.txt\""),
            "{reply}"
        );
        assert!(reply.contains("call wait"), "{reply}");
    }
    let lost = "- did not save \"_notes.txt\", from";
    assert!(
        cut_off.contains(lost) && cut_off.contains("unloaded"),
        "{cut_off}"
    );
    assert!(!told_once.contains(lost), "{told_once}");
    assert_eq!(left, 0);
    assert_eq!(
        std::fs::read(dir.join("_notes (2).txt")).unwrap(),
        [&START[..], b"end"].concat()
    );
    SessionTempDir::delete_downloads(&temp_root(), &session).unwrap();
    assert!(!dir.exists());
}

// Covers: closing a tab cancels what a frame in a process of its own
// downloads, as for the page itself. Otherwise the file goes on arriving, and
// keeps the browser open, for a tab that is gone.
// Owner: browser tools, as a session runs them
#[cfg(unix)]
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn closing_a_tab_cancels_the_downloads_of_its_isolated_frames() {
    use crate::tools::browser::recipient::live_tests::isolating;
    use crate::tools::browser::tabs::{SessionTabs, CALL_LIMIT};
    let executable = std::env::var_os("RHO_BROWSER_EXECUTABLE")
        .expect("needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE");
    let home = tempfile::tempdir().unwrap();
    let config = BrowserConfig {
        executable: Some(isolating(executable.as_ref(), home.path())),
        ..BrowserConfig::default()
    };
    let browsers = Browsers::for_tests(home.path(), config);
    let session = SessionId::new();
    let browser = Browsers::session(Some(&browsers), &session).unwrap();
    let tabs = SessionTabs::new(browser.clone());
    let site = format!("http://{}", serve().await);

    let mut held = tabs.hold().await.unwrap();
    let context = std::sync::Arc::clone(&held.context);
    let open = held.tabs.open(&context).await.unwrap();
    let id = open.id.clone();
    open.load(&format!("{site}/embeds")).await.unwrap();
    let downloads = browser.downloads();
    let began = async {
        while !downloads.is_running() {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(CALL_LIMIT, began)
        .await
        .expect("the frame should start a download");
    held.tabs.close(&id, downloads).await.unwrap();
    let told = super::tell(&downloads.take_reports()).unwrap_or_default();
    drop(held);
    browsers.close().await;

    assert!(told.contains("its tab was closed"), "{told}");
    SessionTempDir::delete_downloads(&temp_root(), &session).unwrap();
}
