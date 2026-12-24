//! What a real chrome-headless-shell downloads through the manager. Set
//! `RHO_BROWSER_EXECUTABLE` to one and run with
//! `cargo test -p rho-browser --test live_downloads -- --ignored`.

use pretty_assertions::assert_eq;
use rho_browser::cdp::runtime::Evaluate;
use rho_browser::downloads::{
    DownloadOptions, Downloads, Failure, Outcome, PrepareDir, Reports, Space, STALL_LIMIT,
};
use rho_browser::manager::{Context, Executable, Manager, ManagerOptions};
use rho_browser::proxy::Destination;
use rho_browser::tab::{LoadError, Tab, Viewport};
use rho_browser::Sandbox;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const LIMIT: Duration = Duration::from_secs(20);

/// The page every other path serves: one link for each way to download.
const PAGE: &str = r##"<title>links</title>
<a id="link" href="/file/link">a</a>
<a id="attribute" download="named.txt" href="/file/attribute">a</a>
<a id="popup" target="_blank" href="/file/popup">a</a>
<a id="redirect" download href="/redirect/file/redirect">a</a>
<a id="blob" download="blob.txt">a</a>
<a id="data" download="data.txt" href="data:text/plain,data">a</a>
<a id="endless" href="/endless">a</a>
<a id="slow" href="/slow">a</a>
<a id="stalled" href="/stalled">a</a>
<a id="refused" href="http://refused.test/file/x">a</a>
<a id="refused-attribute" download href="http://refused.test/file/x">a</a>
<a id="refused-popup" target="_blank" href="http://refused.test/file/x">a</a>
<a id="refused-redirect" download href="/redirect-out">a</a>
<script>document.getElementById("blob").href = URL.createObjectURL(new Blob(["blob"]))</script>"##;

/// How long the browser goes unused before it closes, and a download may
/// stall, where a test needs either short: `/slow` outlasts both.
const SHORT: Duration = Duration::from_secs(1);
/// What `/slow` sends each tenth of [`SHORT`], and `/stalled` once. The
/// browser starts no download before it has read enough to tell the type of
/// the file, which one byte is not.
const CHUNK: [u8; 1024] = [b'x'; 1024];
/// How many bytes `/slow` sends: thirty of [`CHUNK`].
const SLOW_BYTES: u64 = 30 * CHUNK.len() as u64;

/// Serves [`PAGE`], and files at `/file/`, `/redirect/file/`, `/endless`,
/// which sends until its reader goes, `/slow`, and `/stalled`, which stops
/// partway without closing.
async fn serve() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(answer(stream));
        }
    });
    address
}

async fn answer(mut stream: TcpStream) {
    let mut request = vec![0; 8192];
    let read = stream.read(&mut request).await.unwrap_or(0);
    let request = String::from_utf8_lossy(&request[..read]).into_owned();
    let path = request.split_whitespace().nth(1).unwrap_or("/");
    let reply = |head: &str, body: &str| {
        format!(
            "HTTP/1.1 {head}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
    };
    let attachment = "200 OK\r\ncontent-type: application/octet-stream\r\ncontent-disposition: attachment; filename=\"file.txt\"";
    let response = if path == "/endless" {
        let head = format!("HTTP/1.1 {attachment}\r\nconnection: close\r\n\r\n");
        let _ = stream.write_all(head.as_bytes()).await;
        while stream.write_all(&[b'x'; 1024]).await.is_ok() {
            // timing-ok: paces a file with no end; no test depends on how fast
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        return;
    } else if path == "/slow" || path == "/stalled" {
        let head = format!(
            "HTTP/1.1 {attachment}\r\ncontent-length: {SLOW_BYTES}\r\nconnection: close\r\n\r\n"
        );
        let _ = stream.write_all(head.as_bytes()).await;
        let chunks = match path {
            "/slow" => SLOW_BYTES / CHUNK.len() as u64,
            _ => 1,
        };
        for _ in 0..chunks {
            let _ = stream.write_all(&CHUNK).await;
            // timing-ok: the file must take longer than the idle limit to send
            tokio::time::sleep(SHORT / 10).await;
        }
        // Open until the browser lets go.
        let _ = stream.read(&mut [0]).await;
        return;
    } else if let Some(name) = path.strip_prefix("/file/") {
        reply(attachment, name)
    } else if path == "/redirect-out" {
        reply("302 Found\r\nlocation: http://refused.test/file/x", "")
    } else if let Some(to) = path.strip_prefix("/redirect") {
        reply(&format!("302 Found\r\nlocation: {to}"), "")
    } else {
        reply("200 OK\r\ncontent-type: text/html", PAGE)
    };
    let _ = stream.write_all(response.as_bytes()).await;
}

/// One user's context in a browser whose every connection is made here:
/// `site.test`, which no DNS knows, is the test's server, and any other
/// host is refused, as rho refuses a metadata address.
struct Fixture {
    root: tempfile::TempDir,
    manager: Manager<&'static str>,
    /// The hold on the browser of a call that uses it.
    context: Option<Context>,
    downloads: Downloads,
    tab: Tab,
    /// The hosts the browser asked to connect to.
    asked: Arc<Mutex<Vec<String>>>,
}

/// The limits a test sets.
struct Limits {
    file: u64,
    stall: Duration,
    unload_idle_after: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            file: 1 << 20,
            stall: STALL_LIMIT,
            unload_idle_after: Duration::from_secs(3600),
        }
    }
}

impl Fixture {
    async fn new(limits: Limits) -> Self {
        let server = serve().await;
        let asked = Arc::new(Mutex::new(Vec::new()));
        let root = tempfile::tempdir().unwrap();
        let dir = |name: &str| -> PrepareDir {
            let dir = root.path().join(name);
            Arc::new(move || {
                std::fs::create_dir_all(&dir)?;
                Ok(dir.clone())
            })
        };
        let executable = std::env::var_os("RHO_BROWSER_EXECUTABLE")
            .expect("needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE");
        let manager = Manager::new(ManagerOptions {
            executable: Executable::Path(executable.into()),
            profiles_dir: root.path().join("profiles"),
            sandbox: Sandbox::Enabled,
            unload_idle_after: limits.unload_idle_after,
            // Everything passes, so what is refused is refused by the proxy.
            navigation: Arc::new(|_| Box::pin(async { Ok(()) })),
            connect: Arc::new({
                let asked = Arc::clone(&asked);
                move |to: Destination| {
                    let host = to.host.to_string();
                    asked.lock().unwrap().push(host.clone());
                    Box::pin(async move {
                        match host.as_str() {
                            "site.test" => TcpStream::connect(server).await,
                            _ => Err(std::io::ErrorKind::PermissionDenied.into()),
                        }
                    })
                }
            }),
        });
        let downloads = Downloads::new(DownloadOptions {
            file_limit: limits.file,
            stall_limit: limits.stall,
            ..DownloadOptions::new(dir("incoming"), dir("saved"), Space::unlimited())
        });
        let context = manager.context_saving(&"me", &downloads).await.unwrap();
        let viewport = Viewport {
            width: 800,
            height: 600,
        };
        let tab = Tab::open(context.connection(), context.id(), viewport)
            .await
            .unwrap();
        tab.load("http://site.test/", LIMIT).await.unwrap();
        Self {
            root,
            manager,
            context: Some(context),
            downloads,
            tab,
            asked,
        }
    }

    async fn click(&self, id: &str) {
        self.tab
            .page()
            .call(&Evaluate {
                expression: format!("document.getElementById({id:?}).click()"),
                context_id: None,
                return_by_value: true,
                await_promise: false,
                timeout: None,
            })
            .await
            .unwrap();
    }

    /// The reports once the download that began after `before` has ended.
    async fn ended(&self, before: u64) -> Reports {
        self.downloads.settled(before + 1, LIMIT).await;
        self.downloads.take_reports()
    }

    /// Waits until a download that began after `before` has a file.
    async fn running(&self, before: u64) {
        tokio::time::timeout(LIMIT, async {
            while self.downloads.begun() == before {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the download should begin");
    }

    fn files(&self) -> Vec<(String, String)> {
        contents(&self.root.path().join("saved"))
    }

    /// Waits until the browser, told to cancel them, has deleted what it had
    /// of every unfinished download.
    async fn no_unfinished(&self) {
        tokio::time::timeout(LIMIT, async {
            while !self.unfinished().is_empty() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the unfinished files should go");
    }

    /// The files left of unfinished downloads.
    fn unfinished(&self) -> Vec<PathBuf> {
        std::fs::read_dir(self.root.path().join("incoming"))
            .into_iter()
            .flatten()
            .flat_map(|context| std::fs::read_dir(context.unwrap().path()).unwrap())
            .map(|file| file.unwrap().path())
            .collect()
    }
}

/// The name and text of each file in `dir`.
fn contents(dir: &Path) -> Vec<(String, String)> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .map(|file| {
            let path = file.unwrap().path();
            let name = path.file_name().unwrap().to_str().unwrap().to_owned();
            (name, std::fs::read_to_string(path).unwrap())
        })
        .collect();
    files.sort();
    files
}

fn outcomes(reports: Reports) -> Vec<Outcome> {
    reports
        .kept
        .into_iter()
        .map(|report| report.outcome)
        .collect()
}

// Covers: every way a page can start a download saves its file, each
// without replacing the last, and each that uses the network asks rho's
// proxy to connect: `site.test` has no other address. The same ways to a
// host the proxy refuses save nothing. A download that went around the
// proxy could read a cloud machine's credentials into a file.
// Owner: browser downloads, end to end
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn every_download_goes_through_the_proxy() {
    let fixture = Fixture::new(Limits::default()).await;
    let navigated = fixture.tab.load("http://site.test/file/typed", LIMIT).await;
    fixture.ended(0).await;
    let title = fixture.tab.info().await.unwrap().title;
    for id in ["link", "attribute", "popup", "redirect", "blob", "data"] {
        let before = fixture.downloads.begun();
        fixture.click(id).await;
        fixture.ended(before).await;
    }
    let saved = fixture.files();

    let mut refused = Vec::new();
    for id in [
        "refused",
        "refused-attribute",
        "refused-popup",
        "refused-redirect",
    ] {
        fixture.tab.load("http://site.test/", LIMIT).await.unwrap();
        fixture.asked.lock().unwrap().clear();
        fixture.click(id).await;
        // Until the browser asked for the host and was refused it.
        let asked = tokio::time::timeout(LIMIT, async {
            while !fixture
                .asked
                .lock()
                .unwrap()
                .contains(&"refused.test".to_owned())
            {
                tokio::task::yield_now().await;
            }
        })
        .await;
        refused.push((id, asked.is_ok()));
    }
    // One more that is saved, so any the refused links started came first.
    fixture.tab.load("http://site.test/", LIMIT).await.unwrap();
    let begun = fixture.downloads.begun();
    fixture.click("data").await;
    fixture.ended(begun).await;
    let after = fixture.files();
    fixture.manager.close().await;

    let file = |name: &str, text: &str| (name.to_owned(), text.to_owned());
    let mut expected = vec![
        file("blob.txt", "blob"),
        file("data.txt", "data"),
        file("file (1).txt", "link"),
        file("file (2).txt", "attribute"),
        file("file (3).txt", "popup"),
        file("file (4).txt", "redirect"),
        file("file.txt", "typed"),
    ];
    assert_eq!(
        (navigated, title),
        (Err(LoadError::Download), "links".to_owned())
    );
    assert_eq!(saved, expected);
    assert_eq!(
        refused,
        [
            ("refused", true),
            ("refused-attribute", true),
            ("refused-popup", true),
            ("refused-redirect", true),
        ]
    );
    expected.push(file("data (1).txt", "data"));
    expected.sort();
    assert_eq!(after, expected);
}

// Covers: a download past the limit, one whose tab closes, and one whose
// user is released all stop, leaving no file, finished or not. The browser
// alone would go on with the second after its tab closed.
// Owner: browser downloads, end to end
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_download_that_may_not_finish_leaves_no_file() {
    const FILE_LIMIT: u64 = 50_000;
    let fixture = Fixture::new(Limits {
        file: FILE_LIMIT,
        ..Limits::default()
    })
    .await;
    fixture.click("endless").await;
    let too_large = outcomes(fixture.ended(0).await);
    fixture.no_unfinished().await;
    fixture.manager.close().await;

    // With room for the rest to be ended before they reach the limit.
    let fixture = Fixture::new(Limits {
        file: u64::MAX,
        ..Limits::default()
    })
    .await;
    fixture.click("endless").await;
    fixture.running(0).await;
    fixture
        .downloads
        .close_tab(std::slice::from_ref(fixture.tab.frame()));
    fixture.tab.close().await.unwrap();
    let tab_closed = outcomes(fixture.ended(0).await);
    fixture.no_unfinished().await;

    let context = fixture.context.as_ref().unwrap();
    let tab = Tab::open(
        context.connection(),
        context.id(),
        Viewport {
            width: 800,
            height: 600,
        },
    )
    .await
    .unwrap();
    let downloading = tab.load("http://site.test/endless", LIMIT).await;
    fixture.running(1).await;
    fixture.manager.release(&"me").await;
    let released = outcomes(fixture.ended(1).await);
    fixture.manager.close().await;
    let after = fixture.files();

    let [Outcome::Failed(Failure::FileTooLarge { limit, bytes })] = too_large.as_slice() else {
        panic!("{too_large:?}");
    };
    assert!(*limit == FILE_LIMIT && bytes > limit, "{too_large:?}");
    assert_eq!(tab_closed, [Outcome::Failed(Failure::TabClosed)]);
    assert_eq!(downloading, Err(LoadError::Download));
    assert_eq!(released, [Outcome::Failed(Failure::Released)]);
    assert_eq!(after, Vec::new());
}

// Covers: with no call using the browser, a download longer than both the
// idle limit and the stall limit finishes, since it runs and bytes keep
// coming; one that stops partway is ended. The browser stays open for each
// and closes as idle after it.
// Owner: browser downloads, end to end
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_download_holds_the_browser_until_it_ends_or_stalls() {
    let mut ended = Vec::new();
    for link in ["slow", "stalled"] {
        // The one that stalls does so for longer than the idle limit.
        let mut fixture = Fixture::new(Limits {
            stall: SHORT * 2,
            unload_idle_after: SHORT,
            ..Limits::default()
        })
        .await;
        fixture.click(link).await;
        fixture.running(0).await;
        let connection = fixture.context.take().unwrap().connection().clone();
        let outcomes = outcomes(fixture.ended(0).await);
        let open = connection.closed().is_none();
        tokio::time::timeout(LIMIT, connection.wait_closed())
            .await
            .expect("the browser should close once idle");
        ended.push((outcomes, open, fixture.files()));
        fixture.manager.close().await;
    }

    let [(slow, true, saved), (stalled, true, none)] = ended.as_slice() else {
        panic!("{ended:?}");
    };
    assert!(
        matches!(
            slow.as_slice(),
            [Outcome::Saved {
                bytes: SLOW_BYTES,
                ..
            }]
        ),
        "{slow:?}"
    );
    assert_eq!(saved.len(), 1);
    assert_eq!(
        *stalled,
        [Outcome::Failed(Failure::Stalled { limit: SHORT * 2 })]
    );
    assert!(none.is_empty(), "{none:?}");
}
