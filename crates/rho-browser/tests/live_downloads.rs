//! What a real chrome-headless-shell downloads through the manager. Set
//! `RHO_BROWSER_EXECUTABLE` to one and run with
//! `cargo test -p rho-browser --test live_downloads -- --ignored`.

use pretty_assertions::assert_eq;
use rho_browser::cdp::runtime::Evaluate;
use rho_browser::downloads::{DownloadOptions, Downloads, Failure, Outcome, PrepareDir, Reports};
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
<a id="refused" href="http://refused.test/file/x">a</a>
<a id="refused-attribute" download href="http://refused.test/file/x">a</a>
<a id="refused-popup" target="_blank" href="http://refused.test/file/x">a</a>
<a id="refused-redirect" download href="/redirect-out">a</a>
<script>document.getElementById("blob").href = URL.createObjectURL(new Blob(["blob"]))</script>"##;

/// Serves [`PAGE`], and files at `/file/`, `/redirect/file/` and
/// `/endless`, which sends until its reader goes.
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
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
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
    context: Context,
    downloads: Downloads,
    tab: Tab,
    /// The hosts the browser asked to connect to.
    asked: Arc<Mutex<Vec<String>>>,
}

impl Fixture {
    async fn new(file_limit: u64) -> Self {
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
            unload_idle_after: Duration::from_secs(3600),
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
            file_limit,
            ..DownloadOptions::new(dir("incoming"), dir("saved"))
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
            context,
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
        self.downloads.settled(before, LIMIT).await;
        self.downloads.take_reports()
    }

    /// Waits until a download that began after `before` has a file.
    async fn running(&self, before: u64) {
        tokio::time::timeout(LIMIT, async {
            while self.downloads.begun() == before {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the download should begin");
    }

    fn files(&self) -> Vec<(String, String)> {
        contents(&self.root.path().join("saved"))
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

fn failures(reports: Reports) -> Vec<Outcome> {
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
    let fixture = Fixture::new(1 << 20).await;
    let navigated = fixture.tab.load("http://site.test/file/typed", LIMIT).await;
    fixture.ended(0).await;
    let title = fixture.tab.info().await.unwrap().title;
    for id in ["link", "attribute", "popup", "redirect", "blob", "data"] {
        let before = fixture.downloads.begun();
        fixture.click(id).await;
        fixture.ended(before).await;
    }
    let saved = fixture.files();
    let begun = fixture.downloads.begun();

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
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await;
        refused.push((id, asked.is_ok()));
    }
    // One more that is saved, so any the refused links started came first.
    fixture.tab.load("http://site.test/", LIMIT).await.unwrap();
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
    let fixture = Fixture::new(FILE_LIMIT).await;
    fixture.click("endless").await;
    let too_large = failures(fixture.ended(0).await);

    fixture.click("endless").await;
    fixture.running(1).await;
    fixture
        .downloads
        .close_tab(std::slice::from_ref(fixture.tab.frame()));
    fixture.tab.close().await.unwrap();
    let tab_closed = failures(fixture.ended(1).await);
    let left = fixture.unfinished();

    let tab = Tab::open(
        fixture.context.connection(),
        fixture.context.id(),
        Viewport {
            width: 800,
            height: 600,
        },
    )
    .await
    .unwrap();
    let downloading = tab.load("http://site.test/endless", LIMIT).await;
    fixture.running(2).await;
    fixture.manager.release(&"me").await;
    let released = failures(fixture.ended(2).await);
    let after = (fixture.files(), fixture.unfinished());
    fixture.manager.close().await;

    let [Outcome::Failed(Failure::FileTooLarge { limit, bytes })] = too_large.as_slice() else {
        panic!("{too_large:?}");
    };
    assert!(*limit == FILE_LIMIT && bytes > limit, "{too_large:?}");
    assert_eq!(tab_closed, [Outcome::Failed(Failure::TabClosed)]);
    assert_eq!(left, Vec::<PathBuf>::new());
    assert_eq!(downloading, Err(LoadError::Download));
    assert!(
        matches!(
            released.as_slice(),
            [Outcome::Failed(
                Failure::Interrupted | Failure::BrowserClosed
            )]
        ),
        "{released:?}"
    );
    assert_eq!(after, (Vec::new(), Vec::new()));
}
