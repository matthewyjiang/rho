//! `read_console` and `read_network` against a real chrome-headless-shell.
//! Set `RHO_BROWSER_EXECUTABLE` to one and run with
//! `cargo test -p rho-coding-agent --lib tools::browser::captured -- --ignored`.

use super::*;
use crate::browser::config::BrowserConfig;
use crate::browser::Browsers;
use crate::tools::browser::tabs::SessionTabs;
use pretty_assertions::assert_eq;
use rho_sdk::SessionId;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const LIMIT: usize = 50_000;

/// A page that fails as it loads, and leaks secrets while at it.
const BROKEN: &str = r#"<title>broken</title>
<script>
alert('a dialog before anyone could answer');
fetch('/api/items?token=hunter2hunter2', {
  method: 'POST', headers: { authorization: 'Bearer hunter2hunter2' },
  body: JSON.stringify({ password: 'hunter2hunter2', item: 7 }),
});
</script>
<script src="/missing.js"></script>
<script>function start() { app.run() } start()</script>"#;

/// Logs and throws half an emoji, which is no Unicode text.
const HALF: &str = r#"<title>half</title><script>
console.log('logged ' + '😀'.slice(0, 1));
throw new Error('thrown ' + '😀'.slice(0, 1));
</script>"#;

/// Logs far more messages than a stream of events may fall behind, then
/// loads an image that comes late. The page is ready only once it has.
const CHATTY: &str = r#"<title>chatty</title><script>
for (let i = 0; i < 20000; i++) console.log('line ' + i);
</script><img src="/late.png" onload="document.title = 'late'" onerror="document.title = 'late'">"#;

/// Holds a request open while it makes enough others for capture to restart
/// at the latest, eight at a time, and another one from shortly before that.
const BUSY: &str = r#"<title>busy</title><script>
fetch('/held');
let left = COUNT;
async function poll() {
  while (left-- > 0) {
    if (left === 100) fetch('/late').then(late => late.text()).then(text => { document.title = text });
    await (await fetch('/ok')).text();
  }
}
for (let i = 0; i < 8; i++) poll();
</script>"#;

/// Serves the pages above, `/opener`, whose script opens [`BROKEN`], and a
/// 500 with a JSON body for the API.
async fn serve() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let busy: &str = Box::leak(BUSY.replace("COUNT", &RESTART_AT_LATEST.to_string()).into());
    let release = std::sync::Arc::new(tokio::sync::Notify::new());
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let release = std::sync::Arc::clone(&release);
            tokio::spawn(async move {
                let mut request = vec![0; 8192];
                let read = stream.read(&mut request).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&request[..read]).into_owned();
                let path = request.split_whitespace().nth(1).unwrap_or_default();
                let (status, kind, body) = match path {
                    "/broken" => ("200 OK", "text/html", BROKEN),
                    "/busy" => ("200 OK", "text/html", busy),
                    "/ok" => ("200 OK", "text/plain", "ok"),
                    "/held" | "/late" => {
                        release.notified().await;
                        ("200 OK", "text/plain", "let go")
                    }
                    "/release" => {
                        release.notify_waiters();
                        ("200 OK", "text/plain", "ok")
                    }
                    "/half" => ("200 OK", "text/html; charset=utf-8", HALF),
                    "/chatty" => ("200 OK", "text/html", CHATTY),
                    "/opener" => (
                        "200 OK",
                        "text/html",
                        "<script>window.open('/broken')</script>",
                    ),
                    _ if path.starts_with("/api/") => (
                        "500 Internal Server Error",
                        "application/json",
                        r#"{"error":"no such table: items","session_token":"hunter2hunter2"}"#,
                    ),
                    _ => ("404 Not Found", "text/plain", "nothing here"),
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
            });
        }
    });
    format!("http://{address}")
}

struct Started {
    _home: tempfile::TempDir,
    _browsers: std::sync::Arc<Browsers>,
    session: SessionTabs,
    site: String,
}

async fn started() -> Started {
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
    Started {
        _home: home,
        _browsers: browsers,
        session: SessionTabs::new(browser),
        site: serve().await,
    }
}

const ALL: ConsoleFilter = ConsoleFilter {
    level: Level::Debug,
    text: None,
    after: 0,
    stacks: false,
};

fn failed() -> NetworkQuery {
    NetworkQuery::List(NetworkFilter {
        failed: true,
        kind: None,
        text: None,
        after: 0,
    })
}

/// Reads the console and the failed requests until they show everything
/// that went wrong on [`BROKEN`]: the 500's answer may end after the load.
async fn diagnosed(open: &mut OpenTab, capture: &TabCapture) -> (String, String) {
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        loop {
            let console = console(open, capture, &ALL, LIMIT).await.unwrap().text;
            let network = network(open, capture, &failed(), LIMIT).await.unwrap().text;
            if console.contains("app is not defined")
                && console.contains("status of 500")
                && network.contains("/missing.js")
                && network
                    .lines()
                    .any(|line| line.contains(" 500 ") && line.contains(" ms "))
            {
                return (console, network);
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the console and network should show what went wrong")
}

// Covers: a page's load errors missing from the two tools, for a page the
// agent opens and one a page opens, whose load is over before the agent
// looks; and its secrets shown in the lists or in the request in full.
// Owner: browser capture tools, end to end
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_broken_load_is_diagnosed_without_its_secrets() {
    let started = started().await;
    for page in ["/broken", "/opener"] {
        let mut held = started.session.hold().await.unwrap();
        let context = std::sync::Arc::clone(&held.context);
        let tabs = &mut held.tabs;
        let mut id = tabs.open(&context).await.unwrap().id.clone();
        let url = format!("{}{page}", started.site);
        tabs.get(None).unwrap().load(&url).await.unwrap();
        if page == "/opener" {
            id = tokio::time::timeout(std::time::Duration::from_secs(10), async {
                loop {
                    if let Some(id) = tabs.take_in(&context).await.taken.pop() {
                        return id;
                    }
                }
            })
            .await
            .expect("the page should open its popup");
        }
        let capture = &tabs.capture_of(Some(&id)).await.unwrap();
        let open = tabs.get(Some(&id)).unwrap();
        let (console, network) = diagnosed(open, capture).await;
        let once = console.matches("app is not defined").count();
        assert_eq!(once, 1, "{page}: {console}");
        let api = network
            .lines()
            .find(|line| line.contains("/api/items"))
            .unwrap();
        let request = NetworkQuery::One(RequestId(api.split(' ').next().unwrap().parse().unwrap()));
        let full = super::network(open, capture, &request, LIMIT)
            .await
            .unwrap()
            .text;
        assert!(full.contains("no such table: items"), "{page}: {full}");
        assert!(full.contains(r#""item":7"#), "{page}: {full}");
        for text in [&console, &network, &full] {
            assert!(!text.contains("hunter2"), "{page}: {text}");
        }
        let stacks = ConsoleFilter {
            stacks: true,
            ..ALL
        };
        let stacks = super::console(open, capture, &stacks, LIMIT)
            .await
            .unwrap()
            .text;
        assert!(stacks.contains("at start ("), "{page}: {stacks}");
    }
}

// Covers: a page's messages cutting off the events a load waits on, so that
// navigate returns before the page is ready; and messages lost to a limit
// without the read saying so.
// Owner: browser capture, end to end
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_chatty_page_is_loaded_whole_and_its_losses_are_told() {
    let started = started().await;
    let mut held = started.session.hold().await.unwrap();
    let context = std::sync::Arc::clone(&held.context);
    held.tabs.open(&context).await.unwrap();
    let capture = &held.tabs.capture_of(None).await.unwrap();
    let open = held.tabs.get(None).unwrap();
    open.load(&format!("{}/chatty", started.site))
        .await
        .unwrap();
    assert_eq!(open.evaluate("document.title").await.unwrap(), "late");
    let read = console(open, capture, &ALL, LIMIT).await.unwrap().text;
    assert!(
        read.contains("were dropped") || read.contains("Events were lost"),
        "{read}"
    );
}

// Covers: half an emoji in a message closing the browser for every session,
// or hiding the message; and an error that comes again after a reload taken
// for the one before.
// Owner: browser capture, end to end
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn each_load_shows_its_own_errors_even_with_half_a_character() {
    let started = started().await;
    let mut held = started.session.hold().await.unwrap();
    let context = std::sync::Arc::clone(&held.context);
    held.tabs.open(&context).await.unwrap();
    let capture = &held.tabs.capture_of(None).await.unwrap();
    let open = held.tabs.get(None).unwrap();
    for loads in 1..=2 {
        open.load(&format!("{}/half", started.site)).await.unwrap();
        let read = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            loop {
                let read = console(open, capture, &ALL, LIMIT).await.unwrap().text;
                if read.matches("thrown \u{fffd}").count() == loads {
                    return read;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("each load should show its exception");
        assert_eq!(read.matches("logged \u{fffd}").count(), loads, "{read}");
    }
}

// Covers: a request under way as capture restarts shown as merely pending,
// or never ending; and a body the restart lost given as a browser error.
// Owner: browser capture, end to end
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_request_that_spans_a_restart_says_so_and_still_ends() {
    let started = started().await;
    let mut held = started.session.hold().await.unwrap();
    let context = std::sync::Arc::clone(&held.context);
    held.tabs.open(&context).await.unwrap();
    let capture = &held.tabs.capture_of(None).await.unwrap();
    let open = held.tabs.get(None).unwrap();
    open.load(&format!("{}/busy", started.site)).await.unwrap();
    let within = std::time::Duration::from_secs(60);
    tokio::time::timeout(within, async {
        while capture.network(0).restarts == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("so many requests should restart capture");
    let requests = capture.network(0).requests;
    // The last to end before it: the page's newer requests push out the oldest.
    let ended = requests
        .iter()
        .rfind(|request| request.has_ended && request.bodies_gone);
    let query = NetworkQuery::One(ended.unwrap().id);
    let read = network(open, capture, &query, LIMIT).await.unwrap().text;
    assert!(read.contains("Response body: gone"), "{read}");
    let late = requests
        .iter()
        .find(|request| request.url.ends_with("/late"));
    let late = NetworkQuery::One(late.unwrap().id);
    let read = network(open, capture, &late, LIMIT).await.unwrap().text;
    assert!(read.contains("no end seen (capture restarted"), "{read}");

    open.evaluate("fetch('/release').then(() => 0)")
        .await
        .unwrap();
    let read = tokio::time::timeout(within, async {
        loop {
            let read = network(open, capture, &late, LIMIT).await.unwrap().text;
            if !read.contains("no end seen") {
                return read;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the request should end");
    assert!(read.contains("200 OK"), "{read}");
    assert!(read.contains("Response body: gone"), "{read}");
}

// Covers: a message from another site's frame names the frame's address, also
// in a process of its own, which has none yet as capture attaches to it.
// Otherwise the agent cannot tell which frame failed.
// Owner: browser capture tools, end to end
#[cfg(unix)]
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_message_from_a_frame_names_its_address() {
    use crate::tools::browser::recipient::live_tests::{Fixture, FRAME_HOST};
    let fixture = Fixture::new(/*isolated*/ true, "/logs").await;
    let mut held = fixture.tabs.hold().await.unwrap();
    let capture = &held.tabs.capture_of(None).await.unwrap();
    let open = held.tabs.get(None).unwrap();
    let logged = async {
        loop {
            let read = console(open, capture, &ALL, LIMIT).await.unwrap().text;
            if read.contains("from the frame") {
                return read;
            }
            tokio::task::yield_now().await;
        }
    };
    let within = std::time::Duration::from_secs(20);
    let read = tokio::time::timeout(within, logged)
        .await
        .expect("the frame should log");
    let frame = format!("in frame {}: ", fixture.address(FRAME_HOST, "/logged"));
    assert!(read.contains(&frame), "{read}");
}
