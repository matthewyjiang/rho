//! Drives a real chrome-headless-shell. Set `RHO_BROWSER_EXECUTABLE` to one
//! and run with `cargo test -p rho-browser --test live_browser -- --ignored`.

use pretty_assertions::assert_eq;
use rho_browser::capture::{Capture, OpenRequest, Resource};
use rho_browser::cdp::input::{DispatchMouseEvent, Modifiers, MouseButton, MouseEventKind};
use rho_browser::cdp::page::{self, DialogKind, JavascriptDialogOpening, LoadEventFired};
use rho_browser::cdp::runtime::Evaluate;
use rho_browser::cdp::target;
use rho_browser::screencast::{Fit, Screencast};
use rho_browser::tab::{Dialogs, Effect, LoadError, Step, StillLoading, Tab, Unfinished, Viewport};
use rho_browser::{guard, proxy, Browser, CdpError, LaunchOptions};
use std::collections::BTreeSet;
use std::time::Duration;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};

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
    // Port 4, which is assigned to nothing. The system could hand a port
    // just given up to another program before Chrome connects, and Chrome
    // refuses some low ports, such as 1, without connecting.
    assert_eq!(
        tab.load("http://127.0.0.1:4/", LIMIT).await,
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

// Covers: after an input, the tab waits for the page it led to when the
// input starts a navigation, to a new document or within its own; a click
// that navigates nowhere, or to a download, which brings no new document,
// leaves the page where it was without waiting out the limit.
// Owner: tab, end to end
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn an_input_is_waited_for_until_it_takes_effect() {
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
    let server = serve(|path| {
        let (headers, body) = match path {
            "/" => (
                "content-type: text/html",
                "<style>a, button { position: absolute; left: 0; width: 200px; height: 40px; }</style>\
                 <a href=\"/next\" style=\"top: 0\">next</a>\
                 <a href=\"#here\" style=\"top: 50px\">anchor</a>\
                 <a href=\"/file\" style=\"top: 100px\">file</a>\
                 <button style=\"top: 150px\" onclick=\"document.title = 'clicked'\">nothing</button>",
            ),
            "/busy" => (
                "content-type: text/html",
                "<img src=\"/hang\"><a href=\"/next\" style=\"position: absolute; left: 0; top: 0; width: 200px; height: 40px\">next</a>",
            ),
            "/file" => (
                "content-type: text/plain\r\ncontent-disposition: attachment; filename=file.txt",
                "a file",
            ),
            _ => ("content-type: text/html", "<title>next</title>"),
        };
        format!(
            "HTTP/1.1 200 OK\r\n{headers}\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        )
    })
    .await;
    let start = format!("http://{server}/");
    let busy = format!("http://{server}/busy");
    let cases = [
        (
            &start,
            20.0,
            Effect::Navigated,
            format!("http://{server}/next"),
        ),
        (
            &start,
            70.0,
            Effect::Navigated,
            format!("http://{server}/#here"),
        ),
        (&start, 120.0, Effect::Stopped, start.clone()),
        (&start, 170.0, Effect::Stayed, start.clone()),
        // Ready at an almost idle network while its image still loads, so
        // the frame is loading when the click starts a navigation: Chrome
        // 158 still sent frameStartedLoading, from the browser's side.
        (
            &busy,
            20.0,
            Effect::Navigated,
            format!("http://{server}/next"),
        ),
    ];
    for (page, y, expected, url) in cases {
        tab.load(page, LIMIT).await.unwrap();
        let watch = tab.watch();
        for kind in [MouseEventKind::Pressed, MouseEventKind::Released] {
            within(tab.page().call(&DispatchMouseEvent {
                kind,
                x: 100.0,
                y,
                button: Some(MouseButton::Left),
                click_count: Some(1),
                modifiers: Modifiers::NONE,
                delta_x: None,
                delta_y: None,
            }))
            .await
            .unwrap();
        }
        let drawn = async {
            let _ = tab
                .page()
                .call(&Evaluate {
                    expression: "new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)))".to_owned(),
                    context_id: None,
                    return_by_value: true,
                    await_promise: true,
                    timeout: None,
                })
                .await;
        };
        let effect = watch.settle(drawn, LIMIT).await;
        assert_eq!(
            (effect, within(tab.info()).await.unwrap().url),
            (Ok(expected), url),
            "y {y}"
        );
    }
    within(browser.close()).await.expect("the exit status");
}

// Covers: a page whose scripts or pictures never come holding up a wait to its
// limit although its text, or its frame's, is there; or the wait not saying
// what is missing.
// Owner: tab, end to end
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_page_that_never_finishes_is_returned_once_it_can_be_read() {
    const LIMIT: Duration = Duration::from_secs(30);
    let profile = tempfile::tempdir().unwrap();
    let browser = launch(&profile).await;
    let connection = browser.connection();
    Capture::of(connection, str::to_owned).await.unwrap();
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
    let server = serve(|path| {
        let body = match path {
            "/article" => format!(
                "<p>{}</p><script defer src={HANG}></script>",
                "word ".repeat(400)
            ),
            // Its only text is in a frame.
            "/framed" => format!(
                "<iframe src=/inside></iframe><img src={HANG}1><img src={HANG}2><img src={HANG}3>"
            ),
            _ => "<p>text</p>".to_owned(),
        };
        format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        )
    })
    .await;
    let hanging = |resource, which: &str| OpenRequest {
        resource,
        url: format!("http://{server}{HANG}{which}"),
    };
    let cases = [
        ("/article", vec![hanging(Resource::Script, "")]),
        (
            "/framed",
            ["1", "2", "3"]
                .map(|which| hanging(Resource::Image, which))
                .to_vec(),
        ),
        ("/finishes", Vec::new()),
    ];
    for (path, requests) in cases {
        let loaded = tab.load(&format!("http://{server}{path}"), LIMIT).await;
        let expected =
            (!requests.is_empty()).then_some(Unfinished::Loading(StillLoading { requests }));
        assert_eq!(
            (loaded, tab.take_unfinished()),
            (Ok(()), expected),
            "{path}"
        );
    }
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
        Duration::from_secs(30),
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

// Covers: a frame from another site runs in the page's process, where a flaw
// in Chrome that the frame exploits opens the page's data to it.
// Owner: browser launch, end to end
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_frame_from_another_site_gets_a_process_of_its_own() {
    let profile = tempfile::tempdir().unwrap();
    let browser = launch(&profile).await;
    let tab = blank_tab(&browser).await;
    let server = serve(|path| {
        let body = match path.strip_prefix("/around?") {
            Some(port) => format!(
                "<iframe src=/same></iframe><iframe src=http://localhost:{port}/other></iframe>"
            ),
            None => "a frame".to_owned(),
        };
        format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        )
    })
    .await;
    let port = server.port();
    let page = format!("http://127.0.0.1:{port}/around?{port}");

    tab.load(&page, Duration::from_secs(30)).await.unwrap();
    // `load` may return before slow frames are in; the page's load event comes
    // after theirs.
    within(tab.page().call(&Evaluate {
        expression: "document.readyState === 'complete' || new Promise(done => addEventListener('load', () => done(true)))".to_owned(),
        context_id: None,
        return_by_value: true,
        await_promise: true,
        timeout: None,
    }))
    .await
    .unwrap();

    // A frame is a target only when it runs apart from the page around it.
    let targets: BTreeSet<_> = within(browser.connection().call(&target::GetTargets {}))
        .await
        .unwrap()
        .target_infos
        .into_iter()
        .map(|target| (target.kind, target.url))
        .collect();
    within(browser.close()).await.expect("the exit status");
    let expected = [
        ("page".to_owned(), page),
        (
            "iframe".to_owned(),
            format!("http://localhost:{port}/other"),
        ),
    ];
    assert_eq!(targets, BTreeSet::from(expected));
}

/// How a path begins that [`serve`] never answers, keeping the request open.
const HANG: &str = "/hang";

/// Serves HTTP on this machine, answering each request for a path with
/// `respond(path)`, a whole response.
async fn serve(respond: fn(&str) -> String) -> std::net::SocketAddr {
    serve_later(move |path| async move {
        if path.starts_with(HANG) {
            return std::future::pending().await;
        }
        respond(&path)
    })
    .await
}

/// As [`serve`], with each response sent once its future gives it.
async fn serve_later<F>(
    respond: impl Fn(String) -> F + Send + Sync + 'static,
) -> std::net::SocketAddr
where
    F: std::future::Future<Output = String> + Send + 'static,
{
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let respond = std::sync::Arc::new(respond);
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let respond = std::sync::Arc::clone(&respond);
            tokio::spawn(async move {
                let mut request = vec![0; 4096];
                let read = stream.read(&mut request).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&request[..read]).into_owned();
                let path = request.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let response = respond(path).await;
                let _ = stream.write_all(response.as_bytes()).await;
            });
        }
    });
    address
}

/// A browser whose connections all go through a proxy that refuses the
/// hosts `refused` names, connects the rest directly, and reports every
/// destination it is asked for.
async fn proxied(
    profile: &tempfile::TempDir,
    refused: fn(&str) -> bool,
    extra_args: &[&str],
) -> (Browser, proxy::Proxy, UnboundedReceiver<String>) {
    let (asked, destinations) = unbounded_channel();
    let connect: proxy::Connect = std::sync::Arc::new(move |destination: proxy::Destination| {
        let asked = asked.clone();
        Box::pin(async move {
            let host = destination.host.to_string();
            let _ = asked.send(format!("{host} {}", destination.port));
            if refused(&host) {
                return Err(std::io::ErrorKind::PermissionDenied.into());
            }
            let host = host.trim_matches(['[', ']']).to_owned();
            tokio::net::TcpStream::connect((host, destination.port)).await
        })
    });
    let proxy = proxy::Proxy::start(connect).await.unwrap();
    let executable = std::env::var_os("RHO_BROWSER_EXECUTABLE").expect(NEEDS_BROWSER);
    let mut options = LaunchOptions::new(executable, profile.path());
    options.extra_args = proxy.switches();
    options
        .extra_args
        .extend(extra_args.iter().map(|arg| (*arg).to_owned()));
    let browser = Browser::launch(&options)
        .await
        .expect("the browser should start");
    (browser, proxy, destinations)
}

// Covers: a resized tab lays its page out at the new size, and its
// screencast's frames say which viewport each shows: the old one until the
// tab draws at the new size, then the new one, at that size. A watcher
// maps a person's clicks through the frame's viewport, so a wrong one
// sends them to the wrong place.
// Owner: tab and screencast, end to end
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_resized_tab_lays_out_and_draws_at_its_new_size() {
    let profile = tempfile::tempdir().unwrap();
    let browser = launch(&profile).await;
    let tab = blank_tab(&browser).await;
    let animated = "data:text/html,<style>@keyframes s{to{transform:rotate(1turn)}}\
        div{width:300px;height:300px;background:linear-gradient(red,blue);\
        animation:s 1s linear infinite}</style><div></div>";
    within(tab.load(animated, Duration::from_secs(10)))
        .await
        .unwrap();
    let fit = Fit {
        max_width: 2000,
        max_height: 2000,
    };
    let mut screencast = within(Screencast::start(
        browser.connection(),
        tab.page().target_id(),
        fit,
        60,
    ))
    .await
    .unwrap();
    let before = within(screencast.next()).await.unwrap();
    within(screencast.ack(before.ack)).await.unwrap();
    let panel = Viewport {
        width: 400,
        height: 700,
    };

    within(tab.resize(panel)).await.unwrap();
    let after = within(async {
        loop {
            let frame = screencast.next().await.expect("the tab should draw");
            screencast.ack(frame.ack).await.unwrap();
            if frame.viewport == Some(panel) {
                return frame;
            }
        }
    })
    .await;
    let laid_out = within(tab.page().call(&Evaluate {
        expression: "[innerWidth, innerHeight]".to_owned(),
        context_id: None,
        return_by_value: true,
        await_promise: false,
        timeout: None,
    }))
    .await
    .unwrap()
    .result
    .value;
    screencast.stop().await;
    within(browser.close()).await.unwrap();

    assert_eq!(
        (before.viewport, (after.width, after.height), laid_out),
        (
            Some(Viewport {
                width: 640,
                height: 400
            }),
            (400, 700),
            Some(serde_json::json!([400, 700]))
        )
    );
}

// Covers: a page that keeps changing while its frames wait for their acks,
// then comes to rest, shows where it did: the acks bring its last draw.
// Otherwise a person who scrolls over a slow link is left looking at an old
// scroll position, and clicks on what is no longer there.
// Owner: screencast, end to end
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_watcher_that_acks_late_still_gets_the_pages_last_draw() {
    let profile = tempfile::tempdir().unwrap();
    let browser = launch(&profile).await;
    let tab = blank_tab(&browser).await;
    let fit = Fit {
        max_width: 640,
        max_height: 400,
    };
    let mut screencast = within(Screencast::start(
        browser.connection(),
        tab.page().target_id(),
        fit,
        60,
    ))
    .await
    .unwrap();
    // More draws than the browser sends unacked, a rest, and one last change,
    // so that no earlier draw passes for it; answers with the time before it.
    let changes = "(async () => {
        const drawn = async (times) => {
            for (let n = 0; n < times; n++) await new Promise(requestAnimationFrame);
        };
        const paint = (red) => { document.body.style.background = `rgb(${red}, 0, 0)`; };
        for (let n = 0; n < 20; n++) { paint(n * 10); await drawn(2); }
        await drawn(10);
        const at = Date.now();
        paint(255);
        await drawn(4);
        return at;
    })()";
    let last_change = within(tab.page().call(&Evaluate {
        expression: changes.to_owned(),
        context_id: None,
        return_by_value: true,
        await_promise: true,
        timeout: None,
    }))
    .await
    .unwrap()
    .result
    .value
    .and_then(|at| at.as_u64())
    .expect("the page should say when it last changed");

    let last_draw = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let frame = screencast.next().await.expect("the tab should stay open");
            if frame.at >= last_change {
                break;
            }
            screencast.ack(frame.ack).await.unwrap();
        }
    })
    .await;
    screencast.stop().await;
    within(browser.close()).await.unwrap();

    assert!(last_draw.is_ok(), "the page's last draw never came");
}

// Covers: a screencast asked for while the browser swaps the tab's page waits
// for the new page and shows it. Otherwise a person who has the Browser panel
// open as the agent opens a page is told that it can't be shown.
// Owner: screencast, end to end
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_screencast_waits_for_the_page_being_swapped_in() {
    let profile = tempfile::tempdir().unwrap();
    let browser = launch(&profile).await;
    let tab = blank_tab(&browser).await;
    let (holds, mut held) = unbounded_channel();
    let server = serve_later(move |path| {
        let holds = holds.clone();
        async move {
            if path == "/hold" {
                let (release, released) = tokio::sync::oneshot::channel::<()>();
                let _ = holds.send(release);
                let _ = released.await;
            }
            "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: 11\r\n\
             connection: close\r\n\r\n<p>page</p>"
                .to_owned()
        }
    })
    .await;
    let url = format!("http://{server}/");
    within(tab.load(&url, Duration::from_secs(30)))
        .await
        .unwrap();
    // The page's renderer also takes the next page of its site, but not while
    // this request keeps its only thread waiting.
    let busy = tab.page().clone();
    tokio::spawn(async move {
        busy.call(&Evaluate {
            expression: "const held = new XMLHttpRequest();\
                held.open('GET', '/hold', false); held.send()"
                .to_owned(),
            context_id: None,
            return_by_value: true,
            await_promise: false,
            timeout: None,
        })
        .await
    });
    let release = within(held.recv()).await.unwrap();
    // Answers once the server has, with the new page still to be swapped in.
    within(tab.page().call(&page::Navigate { url }))
        .await
        .unwrap();
    let on_swap = within(tab.page().call(&page::StartScreencast {
        format: page::ImageFormat::Jpeg,
        quality: 60,
        max_width: 640,
        max_height: 400,
        send_last_frame: true,
    }))
    .await;

    let fit = Fit {
        max_width: 640,
        max_height: 400,
    };
    let started = Screencast::start(browser.connection(), tab.page().target_id(), fit, 60);
    let release = async {
        // The browser answers in order, so by then it has answered the
        // screencast's attach and its first start.
        for _ in 0..5 {
            tab.info().await.unwrap();
        }
        release.send(()).unwrap();
    };
    let (started, ()) = within(async { tokio::join!(started, release) }).await;
    let shown = match started {
        Ok(mut screencast) => Ok(within(screencast.next()).await.is_some()),
        Err(error) => Err(error),
    };
    within(browser.close()).await.unwrap();

    assert!(
        matches!(&on_swap, Err(CdpError::Protocol { message, .. })
            if message == "Not attached to an active page"),
        "the browser was not swapping the page: {on_swap:?}"
    );
    assert_eq!(shown, Ok(true));
}

// Covers: the browser says when it drew a frame on the clock that keeps a
// screencast's frames in order. If a new browser drops or renames it, late
// frames are shown again and nothing else says so.
// Owner: screencast, end to end
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_frame_carries_its_monotonic_draw_time() {
    let profile = tempfile::tempdir().unwrap();
    let browser = launch(&profile).await;
    let tab = blank_tab(&browser).await;
    let mut events = tab.page().events();
    within(tab.page().call(&page::StartScreencast {
        format: page::ImageFormat::Jpeg,
        quality: 60,
        max_width: 640,
        max_height: 400,
        send_last_frame: true,
    }))
    .await
    .unwrap();

    let frame = within(async {
        loop {
            let event = events.recv().await.expect("the tab should stay open");
            if let Some(frame) = event.parse::<page::ScreencastFrame>() {
                return frame.unwrap();
            }
        }
    })
    .await;
    within(browser.close()).await.unwrap();

    assert!(frame.metadata.monotonic_timestamp.is_some());
}

async fn blank_tab(browser: &Browser) -> Tab {
    let connection = browser.connection();
    let context = within(connection.call(&target::CreateBrowserContext {}))
        .await
        .unwrap()
        .browser_context_id;
    let viewport = Viewport {
        width: 640,
        height: 400,
    };
    within(Tab::open(connection, &context, viewport))
        .await
        .unwrap()
}

// Covers: the browser makes every connection through the proxy, including
// a page on loopback, a WebSocket, a fetch and an image, and link-local
// addresses, which Chrome would otherwise connect to directly, written in
// any of the forms a URL allows.
// Owner: browser proxy routing, end to end
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn every_connection_goes_through_the_proxy() {
    let profile = tempfile::tempdir().unwrap();
    let (browser, _proxy, mut destinations) = proxied(
        &profile,
        // Chrome sends an IP literal as a name, an IPv6 one without
        // brackets.
        |host| {
            ["169.254.", "fe80:", "::ffff:"]
                .iter()
                .any(|refused| host.starts_with(refused))
        },
        &[],
    )
    .await;
    let tab = blank_tab(&browser).await;
    let server = serve(|_| {
        let page = "<script>new WebSocket('ws://169.254.169.254:81/socket');\
                    fetch('http://169.254.169.254/latest/').catch(() => {});\
                    fetch('http://2852039166:82/').catch(() => {});</script>\
                    <img src=\"http://[::ffff:169.254.169.254]:83/pixel\">\
                    <img src=\"http://[fe80::1]/pixel\">";
        format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\n\r\n{page}",
            page.len()
        )
    })
    .await;

    tab.load(&format!("http://{server}/"), Duration::from_secs(30))
        .await
        .unwrap();
    let expected = BTreeSet::from([
        format!("127.0.0.1 {}", server.port()),
        "169.254.169.254 80".to_owned(),
        "169.254.169.254 81".to_owned(),
        // Written as a number, and as an IPv4-mapped IPv6 address: Chrome
        // hands both on in their canonical forms.
        "169.254.169.254 82".to_owned(),
        "::ffff:a9fe:a9fe 83".to_owned(),
        "fe80::1 80".to_owned(),
    ]);
    let mut seen = BTreeSet::new();
    let waited = tokio::time::timeout(Duration::from_secs(30), async {
        while !expected.is_subset(&seen) {
            seen.insert(destinations.recv().await.unwrap());
        }
    })
    .await;

    assert_eq!((waited.is_ok(), seen), (true, expected));
    within(browser.close()).await.expect("the exit status");
}

// Covers: the browser hands a host name to the proxy instead of looking it
// up, so the proxy's lookup is the only one: a name the proxy refuses does
// not load, though Chrome's own resolver would have found the server.
// Owner: browser proxy routing, end to end (DNS rebinding)
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn the_proxy_does_the_only_lookup() {
    let profile = tempfile::tempdir().unwrap();
    let (browser, _proxy, mut destinations) = proxied(
        &profile,
        |host| host == "rebind.test",
        &["--host-resolver-rules=MAP rebind.test 127.0.0.1"],
    )
    .await;
    let tab = blank_tab(&browser).await;
    let server = serve(|_| {
        "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: 2\r\n\r\nok".to_owned()
    })
    .await;

    let loaded = tab
        .load(
            &format!("http://rebind.test:{}/", server.port()),
            Duration::from_secs(30),
        )
        .await;

    // The proxy was asked for the name, not the address Chrome's own
    // rules give it, and refusing it left Chrome no way around.
    assert_eq!(
        (loaded, destinations.try_recv()),
        (
            Err(LoadError::Failed(
                "net::ERR_SOCKS_CONNECTION_FAILED".to_owned()
            )),
            Ok(format!("rebind.test {}", server.port()))
        )
    );
    within(browser.close()).await.expect("the exit status");
}

// Covers: a page that sends the tab on by script or refresh holding a wait to
// its limit, or the page before the last being returned as the last; a next
// page that is refused, or never answers, passing for one that loaded; any
// address on the way escaping the browser's check; a wait that ends by stopping
// a page that is ready, so that its refresh never comes; a tab that never stops
// moving held to the limit, or left with nothing to read; and a finished form
// taken for a page with more to come, or one that shows progress for done.
// Owner: tab, end to end
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_wait_goes_along_when_a_page_sends_the_tab_on() {
    const LIMIT: Duration = Duration::from_secs(20);
    const METADATA: &str = "http://169.254.169.254/latest/";
    let profile = tempfile::tempdir().unwrap();
    let browser = launch(&profile).await;
    let connection = browser.connection();
    let (checked, mut addresses) = unbounded_channel();
    let check: guard::NavigationCheck = std::sync::Arc::new(move |url: String| {
        let _ = checked.send(url.clone());
        Box::pin(async move {
            match url.as_str() {
                METADATA => Err("metadata".to_owned()),
                _ => Ok(()),
            }
        })
    });
    within(guard::install(connection, check)).await.unwrap();
    Capture::of(connection, str::to_owned).await.unwrap();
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
    let server = serve(|path| {
        let body = match path {
            // It never finishes loading, and is replaced after a request.
            "/sign-in" => format!(
                "Signing you in<img src={HANG}1><img src={HANG}2><img src={HANG}3>\
                 <script>fetch('/ok').then(() => location.replace('/callback'))</script>"
            ),
            "/callback" => "<script>onload = () => location.href = '/there'</script>".to_owned(),
            "/refresh" => "<meta http-equiv=refresh content='1;url=/there'>".to_owned(),
            "/endless" => "Moment<script>location.reload()</script>".to_owned(),
            "/soon" => "<meta http-equiv=refresh content='5;url=/there'>".to_owned(),
            "/status" => "<meta http-equiv=refresh content='1;url=?again'>All well".to_owned(),
            "/to-metadata" => format!("<script>location.href = '{METADATA}'</script>"),
            "/to-silence" => {
                format!("Here<script>onload = () => location.href = '{HANG}'</script>")
            }
            "/waits" => format!("Moment<script>fetch('{HANG}')</script>"),
            // With its places for dialogs and messages, still empty.
            "/form" => format!(
                "<input><button>Log in</button><div></div><div role=status></div>\
                 <script>fetch('{HANG}')</script>"
            ),
            "/progress" => format!(
                "<button>Cancel</button><div role=progressbar>0 %</div>\
                 <script>fetch('{HANG}')</script>"
            ),
            "/spinner" => format!(
                "<style>@keyframes turn {{ to {{ rotate: 1turn }} }}</style><button>Cancel</button>\
                 <p style='animation: turn 1s infinite'>o</p><script>fetch('{HANG}')</script>"
            ),
            _ => "<p>text</p>".to_owned(),
        };
        format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        )
    })
    .await;
    let at = |path: &str| format!("http://{server}{path}");
    let refused = LoadError::NextFailed {
        from: at("/to-metadata"),
        to: METADATA.to_owned(),
        reason: Some("net::ERR_BLOCKED_BY_CLIENT".to_owned()),
    };
    let data = StillLoading {
        requests: vec![OpenRequest {
            resource: Resource::Data,
            url: at(HANG),
        }],
    };
    let cases = [
        ("/sign-in", LIMIT, Ok(()), None, vec!["/callback", "/there"]),
        ("/refresh", LIMIT, Ok(()), None, vec!["/there"]),
        ("/status", LIMIT, Ok(()), None, vec![]),
        (
            "/waits",
            LIMIT,
            Ok(()),
            Some(Unfinished::LittleText(data.clone())),
            vec![],
        ),
        ("/form", LIMIT, Ok(()), None, vec![]),
        (
            "/progress",
            LIMIT,
            Ok(()),
            Some(Unfinished::LittleText(data.clone())),
            vec![],
        ),
        (
            "/spinner",
            LIMIT,
            Ok(()),
            Some(Unfinished::LittleText(data)),
            vec![],
        ),
        ("/to-metadata", LIMIT, Err(refused), None, vec![METADATA]),
        (
            "/to-silence",
            Duration::from_secs(3),
            Ok(()),
            Some(Unfinished::WentOn { to: at(HANG) }),
            vec![HANG],
        ),
    ];
    for (path, limit, loaded, unfinished, then) in cases {
        while addresses.try_recv().is_ok() {}
        let ended = tab.load_and_follow(&at(path), limit).await;
        let left = tab.take_unfinished();
        let shown = within(tab.info()).await.unwrap().url;
        let mut asked = Vec::new();
        while let Ok(url) = addresses.try_recv() {
            asked.push(url);
        }
        let mut way = vec![at(path)];
        way.extend(then.iter().map(|to| match *to {
            METADATA => METADATA.to_owned(),
            path => at(path),
        }));
        // The tab stays on the page before one that never came.
        let last = way.iter().rfind(|url| **url != at(HANG)).unwrap().clone();
        assert_eq!(
            (ended, left, shown, asked),
            (loaded, unfinished, last, way),
            "{path}"
        );
    }
    // Stopped, so that the page it was on answers.
    let page = within(tab.page_frame()).await.unwrap();
    assert_eq!(
        within(page.evaluate("document.body.innerText.trim()"))
            .await
            .unwrap(),
        "Here"
    );
    // Given up on, and still enough to be read.
    let endless = tab.load_and_follow(&at("/endless"), LIMIT).await;
    let moving = Unfinished::KeepsMoving { pages: 20 };
    assert_eq!((endless, tab.take_unfinished()), (Ok(()), Some(moving)));
    let page = within(tab.page_frame()).await.unwrap();
    let text = within(page.evaluate("document.body.innerText.trim()")).await;
    assert_eq!(text.unwrap(), "Moment");
    // Not followed, and not stopped at the limit either.
    let soon = Unfinished::GoesOn { to: at("/there") };
    let limit = Duration::from_secs(2);
    let first = tab.load(&at("/soon"), LIMIT).await;
    assert_eq!((first, tab.take_unfinished()), (Ok(()), None));
    let last = tab.load_and_follow(&at("/soon"), limit).await;
    assert_eq!((last, tab.take_unfinished()), (Ok(()), Some(soon)));
    while within(addresses.recv()).await.unwrap() != at("/there") {}
    within(browser.close()).await.expect("the exit status");
}

// Covers: a click on a link that opens a mail program, or answers with
// nothing, held to the limit by a frame of the page that never loads.
// Owner: tab, end to end
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_navigation_that_brings_nothing_ends_though_a_frame_still_loads() {
    let profile = tempfile::tempdir().unwrap();
    let browser = launch(&profile).await;
    let connection = browser.connection();
    Capture::of(connection, str::to_owned).await.unwrap();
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
    let server = serve(|path| {
        if path == "/nothing" {
            return "HTTP/1.1 204 No Content\r\n\r\n".to_owned();
        }
        let body = format!("text<iframe src={HANG}></iframe>");
        format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        )
    })
    .await;
    tab.load(&format!("http://{server}/"), Duration::from_secs(20))
        .await
        .unwrap();
    for to in ["mailto:a@a.test", "/nothing"] {
        let watch = tab.watch();
        let go = Evaluate {
            expression: format!("location.href = '{to}'"),
            context_id: None,
            return_by_value: true,
            await_promise: false,
            timeout: None,
        };
        within(tab.page().call(&go)).await.unwrap();
        let settled = watch
            .settle(std::future::pending(), Duration::from_secs(20))
            .await;
        assert_eq!(settled, Ok(Effect::Stopped), "{to}");
    }
    within(browser.close()).await.expect("the exit status");
}
