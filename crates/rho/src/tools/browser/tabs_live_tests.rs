//! A session's tabs against a real chrome-headless-shell. Set
//! `RHO_BROWSER_EXECUTABLE` to one and run with
//! `cargo test -p rho-coding-agent --lib tools::browser::tabs -- --ignored`.

use super::*;
use crate::browser::config::BrowserConfig;
use crate::browser::Browsers;
use crate::tools::browser::actions::{self, Act, Pointer, Target};
use pretty_assertions::assert_eq;
use rho_browser::cdp::input::Modifiers;
use rho_sdk::SessionId;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// A link that opens a new tab, a plain link, and a button that opens one
/// from script, each 40 pixels high down the left edge.
const OPENERS: &str = r##"<style>a, button { position: absolute; left: 0; width: 200px; height: 40px; }</style>
<a href="/blank" target="_blank" style="top: 0">blank</a>
<a href="/plain" style="top: 50px">plain</a>
<button style="top: 100px" onclick="window.open('/scripted')">scripted</button>"##;

/// Serves [`OPENERS`] at `/` and an empty page anywhere else.
async fn serve() -> std::net::SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut request = vec![0; 4096];
                let read = stream.read(&mut request).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&request[..read]).into_owned();
                let body = match request.split_whitespace().nth(1) {
                    Some("/") => OPENERS,
                    _ => "<title>opened</title>",
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
            });
        }
    });
    address
}

/// Clicks the current tab at `(100, y)` with `pointer`.
async fn click(tabs: &mut Tabs, pointer: Pointer, y: u32) {
    let act = Act::Point {
        pointer,
        target: Target::Point { x: 100, y },
        modifiers: Modifiers::NONE,
    };
    actions::run(tabs.get(None).unwrap(), &act).await.unwrap();
}

// Covers: a tab a page opens, by a target="_blank" link, a middle click or
// window.open, becomes one of the session's tabs the model can reach, the
// current tab staying current; once the session has TAB_LIMIT tabs, one
// more is closed and reported once rather than left open outside the limit.
// Owner: session tabs, end to end
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn tabs_pages_open_are_taken_in_up_to_the_limit() {
    let executable = std::env::var_os("RHO_BROWSER_EXECUTABLE")
        .expect("needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE");
    let home = tempfile::tempdir().unwrap();
    let config = BrowserConfig {
        executable: Some(executable.into()),
        ..BrowserConfig::default()
    };
    let browsers = Browsers::for_daemon(
        home.path(),
        Box::new(move || Box::pin(std::future::ready(config.clone()))),
    )
    .unwrap();
    let browser = Browsers::session(Some(&browsers), &SessionId::new()).unwrap();
    let session = SessionTabs::new(browser);
    let start = format!("http://{}/", serve().await);
    let mut held = session.hold().await.unwrap();
    let context = &held.context;
    let tabs = &mut held.tabs;
    tabs.open(context).await.unwrap();
    tabs.get(None).unwrap().load(&start).await.unwrap();

    let mut seen = Vec::new();
    for (pointer, y) in [
        (Pointer::Left, 20),
        (Pointer::Middle, 70),
        (Pointer::Left, 120),
    ] {
        click(tabs, pointer, y).await;
        seen.push(tabs.take_in(context).await);
    }
    seen.push(tabs.take_in(context).await);
    let urls: Vec<_> = tabs
        .lines()
        .await
        .into_iter()
        .map(|line| line.url)
        .collect();
    let current = tabs.current().map(str::to_owned);
    while tabs.open.len() < TAB_LIMIT {
        tabs.open(context).await.unwrap();
    }
    tabs.switch("tab-1").unwrap();
    // Reports each tab the browser closes from now on.
    let connection = context.connection();
    let mut events = connection.events();
    connection
        .call_raw(
            "Target.setDiscoverTargets",
            serde_json::json!({ "discover": true }),
        )
        .await
        .unwrap();
    click(tabs, Pointer::Left, 120).await;
    seen.push(tabs.take_in(context).await);
    // At once, while the browser may still list the tab it is closing: in
    // one of two runs it did. Gone or still going, it is not reported again.
    seen.push(tabs.take_in(context).await);
    let destroyed = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let event = events.recv().await.unwrap();
            if event.method == "Target.targetDestroyed" {
                return event.params["targetId"].as_str().unwrap().to_owned();
            }
        }
    })
    .await
    .expect("the tab over the limit should close");
    let known = tabs
        .open
        .iter()
        .any(|open| open.tab.page().target_id().to_string() == destroyed);
    let kept = tabs.open.len();

    let taken = |id: &str| Opened {
        taken: vec![id.to_owned()],
        closed: 0,
    };
    assert_eq!(
        (seen, urls, current, kept, known),
        (
            vec![
                taken("tab-2"),
                taken("tab-3"),
                taken("tab-4"),
                Opened::default(),
                Opened {
                    taken: Vec::new(),
                    closed: 1
                },
                Opened::default(),
            ],
            vec![
                start.clone(),
                format!("{start}blank"),
                format!("{start}plain"),
                format!("{start}scripted"),
            ],
            Some("tab-1".to_owned()),
            TAB_LIMIT,
            false,
        )
    );
    drop(held);
    browsers.close().await;
}
