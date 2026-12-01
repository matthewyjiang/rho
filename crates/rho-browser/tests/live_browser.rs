//! Drives a real chrome-headless-shell. Set `RHO_BROWSER_EXECUTABLE` to one
//! and run with `cargo test -p rho-browser --test live_browser -- --ignored`.

use pretty_assertions::assert_eq;
use rho_browser::cdp::page::{self, DialogKind, JavascriptDialogOpening, LoadEventFired};
use rho_browser::cdp::target;
use rho_browser::tab::{Dialogs, LoadError, Step, Tab, Viewport};
use rho_browser::{guard, Browser, LaunchOptions};
use std::time::Duration;

const NEEDS_BROWSER: &str = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE";

async fn launch(profile: &tempfile::TempDir) -> Browser {
    let executable = std::env::var_os("RHO_BROWSER_EXECUTABLE").expect(NEEDS_BROWSER);
    Browser::launch(&LaunchOptions::new(executable, profile.path()))
        .await
        .expect("the browser should start")
}

async fn within<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(30), future)
        .await
        .expect("the browser should answer")
}

// Covers: the pipe transport carries a whole page round trip with a real
// browser, in an isolated context, and a graceful close exits cleanly.
// Owner: launch and connection, end to end
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn drives_a_page_over_the_pipe() {
    let profile = tempfile::tempdir().unwrap();
    let browser = launch(&profile).await;
    let connection = browser.connection();
    assert!(browser.version().product.starts_with("HeadlessChrome/"));

    let context = within(connection.call(&target::CreateBrowserContext {}))
        .await
        .unwrap();
    let tab = within(connection.call(&target::CreateTarget {
        url: "about:blank".to_owned(),
        browser_context_id: Some(context.browser_context_id.clone()),
    }))
    .await
    .unwrap();
    let page = within(connection.attach(&tab.target_id)).await.unwrap();
    within(page.call(&page::Enable {})).await.unwrap();
    let mut events = page.events();
    let navigated = within(page.call(&page::Navigate {
        url: "data:text/html,<h1>rho</h1>".to_owned(),
    }))
    .await
    .unwrap();
    assert_eq!(navigated.error_text, None);
    assert!(navigated.loader_id.is_some(), "a new document has a loader");
    within(async {
        loop {
            let event = events.recv().await.expect("the page should load");
            if let Some(loaded) = event.parse::<LoadEventFired>() {
                loaded.expect("the load event should decode");
                break;
            }
        }
    })
    .await;
    let shot = within(page.call(&page::CaptureScreenshot::default()))
        .await
        .unwrap();
    // A PNG's base64 starts with its signature, `\x89PNG\r\n\x1a\n`.
    assert!(shot.data.starts_with("iVBORw0KGgo"));

    within(connection.call(&target::DisposeBrowserContext {
        browser_context_id: context.browser_context_id,
    }))
    .await
    .unwrap();
    let status = within(browser.close()).await.expect("the exit status");
    assert!(status.success(), "{status:?}");
}

// Covers: a tab is ready once each page loads, steps back and forward
// through its history, says when a page fails or there is nowhere to go,
// and renders at the viewport it was opened with.
// Owner: tab, end to end
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_tab_loads_pages_and_steps_through_history() {
    const LIMIT: Duration = Duration::from_secs(30);
    let profile = tempfile::tempdir().unwrap();
    let browser = launch(&profile).await;
    let connection = browser.connection();
    let context = within(connection.call(&target::CreateBrowserContext {}))
        .await
        .unwrap()
        .browser_context_id;
    let viewport = Viewport {
        width: 640,
        height: 400,
    };
    let tab = within(Tab::open(connection, &context, viewport))
        .await
        .unwrap();
    let url = async || within(tab.info()).await.unwrap().url;
    let first = "data:text/html,<title>one</title>";
    let second = "data:text/html,<title>two</title>";

    tab.load(first, LIMIT).await.unwrap();
    tab.load(second, LIMIT).await.unwrap();
    assert_eq!(url().await, second);
    tab.go(Step::Back, LIMIT).await.unwrap();
    assert_eq!(url().await, first);
    // A new tab starts on about:blank, which is an entry of its own.
    tab.go(Step::Back, LIMIT).await.unwrap();
    assert_eq!(url().await, "about:blank");
    assert_eq!(
        tab.go(Step::Back, LIMIT).await,
        Err(LoadError::NoHistory(Step::Back))
    );
    tab.go(Step::Forward, LIMIT).await.unwrap();
    tab.go(Step::Forward, LIMIT).await.unwrap();
    tab.go(Step::Reload, LIMIT).await.unwrap();
    assert_eq!(url().await, second);
    // A port just bound and released has nothing listening on it. Chrome
    // refuses low ports such as 1 before connecting.
    let closed = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    assert_eq!(
        tab.load(&format!("http://{closed}/"), LIMIT).await,
        Err(LoadError::Failed("net::ERR_CONNECTION_REFUSED".to_owned()))
    );
    // A server that takes the connection and never answers: the limit
    // covers the wait for `Page.navigate`'s own answer too, and the tab
    // answers again afterwards, as the layout read below shows.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let short = Duration::from_secs(2);
    assert_eq!(
        tab.load(&format!("http://{}/", silent.local_addr().unwrap()), short)
            .await,
        Err(LoadError::TimedOut(short))
    );

    let width = within(tab.page().call(&page::GetLayoutMetrics {}))
        .await
        .unwrap()
        .css_visual_viewport
        .client_width;
    assert_eq!(width, 640.0);
    within(tab.close()).await.unwrap();
    within(browser.close()).await.expect("the exit status");
}

// Covers: a dialog a page opens is answered for it, so the tab still loads
// and reads, and the caller learns what the dialog said.
// Owner: tab, end to end
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_page_that_opens_a_dialog_still_loads_and_reads() {
    const LIMIT: Duration = Duration::from_secs(30);
    let profile = tempfile::tempdir().unwrap();
    let browser = launch(&profile).await;
    let connection = browser.connection();
    let context = within(connection.call(&target::CreateBrowserContext {}))
        .await
        .unwrap()
        .browser_context_id;
    let viewport = Viewport {
        width: 640,
        height: 400,
    };
    let tab = within(Tab::open(connection, &context, viewport))
        .await
        .unwrap();

    tab.load(
        "data:text/html,<script>alert('hi'); confirm('sure?')</script><p>after</p>",
        LIMIT,
    )
    .await
    .unwrap();
    let frames = within(tab.page().call(&page::GetFrameTree {})).await;

    assert!(frames.is_ok(), "{frames:?}");
    assert_eq!(
        tab.take_dialogs(),
        Dialogs {
            kept: vec![
                JavascriptDialogOpening {
                    message: "hi".to_owned(),
                    kind: DialogKind::Alert,
                },
                JavascriptDialogOpening {
                    message: "sure?".to_owned(),
                    kind: DialogKind::Confirm,
                },
            ],
            dropped: 0,
        }
    );
    within(tab.close()).await.unwrap();
    within(browser.close()).await.expect("the exit status");
}

// Covers: a load whose caller gives up while the server has not answered
// is stopped, so the tab answers other commands again.
// Owner: tab, end to end
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_load_given_up_on_stops_so_the_tab_answers() {
    let profile = tempfile::tempdir().unwrap();
    let browser = launch(&profile).await;
    let connection = browser.connection();
    let context = within(connection.call(&target::CreateBrowserContext {}))
        .await
        .unwrap()
        .browser_context_id;
    let viewport = Viewport {
        width: 640,
        height: 400,
    };
    let tab = within(Tab::open(connection, &context, viewport))
        .await
        .unwrap();
    // Takes the connection and never answers.
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", silent.local_addr().unwrap());

    let connected = tokio::select! {
        loaded = tab.load(&url, Duration::from_secs(30)) => panic!("the silent server answered: {loaded:?}"),
        accepted = silent.accept() => accepted.unwrap(),
    };
    let frames = tokio::time::timeout(
        Duration::from_secs(5),
        tab.page().call(&page::GetFrameTree {}),
    )
    .await;

    assert!(matches!(frames, Ok(Ok(_))), "{frames:?}");
    drop(connected);
    within(tab.close()).await.unwrap();
    within(browser.close()).await.expect("the exit status");
}

// Covers: the browser refuses a load the navigation check refuses, whether
// asked for directly or reached by a server redirect, and still loads the
// pages it allows.
// Owner: navigation guard, end to end
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn the_browser_checks_every_page_it_loads() {
    const LIMIT: Duration = Duration::from_secs(30);
    let profile = tempfile::tempdir().unwrap();
    let browser = launch(&profile).await;
    let connection = browser.connection();
    let metadata: guard::NavigationCheck = std::sync::Arc::new(|url: String| {
        Box::pin(async move {
            if url.starts_with("http://169.254.169.254/") {
                Err("metadata".to_owned())
            } else {
                Ok(())
            }
        })
    });
    within(guard::install(connection, metadata)).await.unwrap();
    let context = within(connection.call(&target::CreateBrowserContext {}))
        .await
        .unwrap()
        .browser_context_id;
    let viewport = Viewport {
        width: 640,
        height: 400,
    };
    let tab = within(Tab::open(connection, &context, viewport))
        .await
        .unwrap();
    let server = serve(|path| match path {
        "/redirect" => "HTTP/1.1 302 Found\r\nlocation: http://169.254.169.254/latest/meta-data/\r\ncontent-length: 0\r\n\r\n".to_owned(),
        _ => "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: 2\r\n\r\nok".to_owned(),
    })
    .await;
    let blocked = Err(LoadError::Failed("net::ERR_BLOCKED_BY_CLIENT".to_owned()));

    let direct = tab
        .load("http://169.254.169.254/latest/meta-data/", LIMIT)
        .await;
    let redirected = tab.load(&format!("http://{server}/redirect"), LIMIT).await;
    let local = tab.load(&format!("http://{server}/"), LIMIT).await;

    assert_eq!(
        (direct, redirected, local),
        (blocked.clone(), blocked, Ok(()))
    );
    within(tab.close()).await.unwrap();
    within(browser.close()).await.expect("the exit status");
}

/// Serves HTTP on this machine, answering each request for a path with
/// `respond(path)`, a whole response.
async fn serve(respond: fn(&str) -> String) -> std::net::SocketAddr {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut request = vec![0; 4096];
                let read = stream.read(&mut request).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&request[..read]).into_owned();
                let path = request.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let _ = stream.write_all(respond(&path).as_bytes()).await;
            });
        }
    });
    address
}
