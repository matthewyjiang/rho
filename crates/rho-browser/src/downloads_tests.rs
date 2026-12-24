//! The downloads of one context against a scripted browser: the test sends
//! its events and makes the files it would.

use super::*;
use crate::cdp::BrowserContextId;
use crate::Connection;
use pretty_assertions::assert_eq;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, PipeWriter, Write};
use std::sync::atomic::{AtomicU64, Ordering};

const FILE: u64 = 100;
const TOTAL: u64 = 250;
const RESERVE: u64 = 50;

struct Fixture {
    root: tempfile::TempDir,
    browser: Arc<Mutex<PipeWriter>>,
    downloads: Downloads,
    incoming: PathBuf,
    monitor: Option<Monitor>,
}

impl Fixture {
    /// A context's monitor, over a browser that answers every command with
    /// `{}`, and reports a download it is told to cancel as cancelled.
    fn new() -> Self {
        Self::with_stall_limit(STALL_LIMIT)
    }

    fn with_stall_limit(stall_limit: Duration) -> Self {
        Self::with(stall_limit, Space::unlimited())
    }

    /// One whose downloads are to leave [`RESERVE`] of what the returned
    /// number says is free.
    fn with_free(bytes: u64) -> (Self, Arc<AtomicU64>) {
        let free = Arc::new(AtomicU64::new(bytes));
        let measured = Arc::clone(&free);
        let measure = move |_: &std::path::Path| {
            Ok(Free {
                bytes: measured.load(Ordering::Relaxed),
                of: Resource::FileSystem,
            })
        };
        let space = Space::new(RESERVE, Arc::new(measure));
        (Self::with(STALL_LIMIT, space), free)
    }

    fn with(stall_limit: Duration, space: Space) -> Self {
        let (browser_reads, to_browser) = std::io::pipe().unwrap();
        let (from_browser, browser_writes) = std::io::pipe().unwrap();
        let browser = Arc::new(Mutex::new(browser_writes));
        std::thread::spawn({
            let browser = Arc::clone(&browser);
            move || {
                let mut requests = BufReader::new(browser_reads);
                loop {
                    let mut frame = Vec::new();
                    if requests.read_until(0, &mut frame).unwrap_or(0) == 0 {
                        return;
                    }
                    frame.pop();
                    let request: Value = serde_json::from_slice(&frame).unwrap();
                    send(&browser, &json!({ "id": request["id"], "result": {} }));
                    if request["method"] == "Browser.cancelDownload" {
                        let guid = request["params"]["guid"].as_str().unwrap();
                        send(&browser, &progress(guid, 0, "canceled"));
                    }
                }
            }
        });
        let connection = Connection::spawn(from_browser, to_browser).unwrap();
        let root = tempfile::tempdir().unwrap();
        let dir = |name: &str| -> PrepareDir {
            let dir = root.path().join(name);
            Arc::new(move || {
                std::fs::create_dir_all(&dir)?;
                Ok(dir.clone())
            })
        };
        let downloads = Downloads::new(DownloadOptions {
            file_limit: FILE,
            total_limit: TOTAL,
            stall_limit,
            ..DownloadOptions::new(dir("incoming"), dir("saved"), space)
        });
        let incoming = Incoming::prepare(&connection, &downloads).unwrap();
        let path = PathBuf::from(incoming.path().unwrap());
        let monitor = Monitor::start(
            connection,
            BrowserContextId::from("C0"),
            incoming,
            downloads.clone(),
            || (),
        );
        Self {
            root,
            browser,
            downloads,
            incoming: path,
            monitor: Some(monitor),
        }
    }

    /// Download `guid` of `frame` begins as `name`, with `bytes` so far.
    fn begin(&self, guid: &str, name: &str, bytes: u64) {
        self.write(guid, bytes);
        self.announce(guid, name);
    }

    /// The browser has `bytes` of download `guid`.
    fn write(&self, guid: &str, bytes: u64) {
        let partial = self.incoming.join(format!("{guid}.crdownload"));
        std::fs::write(partial, body(bytes)).unwrap();
    }

    fn announce(&self, guid: &str, name: &str) {
        send(
            &self.browser,
            &json!({ "method": "Browser.downloadWillBegin", "params": {
                "frameId": format!("frame-{guid}"),
                "guid": guid,
                "url": format!("https://site.test/{guid}"),
                "suggestedFilename": name,
            } }),
        );
    }

    /// Download `guid` is complete with `bytes`.
    fn complete(&self, guid: &str, bytes: u64) {
        let partial = self.incoming.join(format!("{guid}.crdownload"));
        std::fs::write(&partial, body(bytes)).unwrap();
        std::fs::rename(partial, self.incoming.join(guid)).unwrap();
        send(&self.browser, &progress(guid, bytes, "completed"));
    }

    /// What [`Fixture::told`] says once `begun` downloads have begun and none
    /// runs.
    async fn reports(&self, begun: u64) -> Vec<(String, Ended)> {
        self.downloads.settled(begun, Duration::from_secs(10)).await;
        self.told()
    }

    /// The reports now, with each one's name and how it ended.
    fn told(&self) -> Vec<(String, Ended)> {
        let reports = self.downloads.take_reports();
        let ended = reports.kept.into_iter().map(|report| {
            let ended = match report.outcome {
                Outcome::Saved { path, bytes } => {
                    let name = path.strip_prefix(self.root.path().join("saved")).unwrap();
                    Ended::Saved(name.display().to_string(), bytes)
                }
                Outcome::Failed(failure) => Ended::Failed(failure),
                Outcome::Running { .. } => Ended::Runs,
            };
            (report.name, ended)
        });
        ended.collect()
    }

    /// Waits until download `name` stands at `outcome`, as last looked at.
    async fn stands(&self, name: &str, outcome: Outcome) {
        let mut seen = Vec::new();
        let stands = tokio::time::timeout(Duration::from_secs(10), async {
            while !seen
                .iter()
                .any(|one: &Report| one.name == name && one.outcome == outcome)
            {
                tokio::task::yield_now().await;
                seen = self.downloads.take_reports().kept;
            }
        });
        assert!(stands.await.is_ok(), "{name} should stand at {outcome:?}");
    }

    fn saved(&self) -> Vec<String> {
        names(&self.root.path().join("saved"))
    }
}

#[derive(Debug, PartialEq)]
enum Ended {
    Saved(String, u64),
    Failed(Failure),
    Runs,
}

fn names(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn body(bytes: u64) -> Vec<u8> {
    vec![b'x'; bytes as usize]
}

fn progress(guid: &str, bytes: u64, state: &str) -> Value {
    json!({ "method": "Browser.downloadProgress", "params": {
        "guid": guid, "totalBytes": 0, "receivedBytes": bytes, "state": state,
    } })
}

/// Download `guid` has `bytes` of the `total` its site states.
fn stated(guid: &str, bytes: u64, total: u64) -> Value {
    json!({ "method": "Browser.downloadProgress", "params": {
        "guid": guid, "totalBytes": total, "receivedBytes": bytes, "state": "inProgress",
    } })
}

fn too_little(free: u64, received: u64, bytes: u64) -> Outcome {
    Outcome::Failed(Failure::TooLittleFree {
        of: Resource::FileSystem,
        reserve: RESERVE,
        free,
        received,
        bytes,
    })
}

fn send(browser: &Mutex<PipeWriter>, message: &Value) {
    // A connection that closed reads nothing more.
    let _ = browser
        .lock()
        .unwrap()
        .write_all(format!("{message}\0").as_bytes());
}

// Covers: a complete download is saved under its site's name made safe, one
// of a name already taken gets a number instead of replacing it, and
// another context's download is neither reported nor touched.
// Owner: browser downloads
#[tokio::test]
async fn a_complete_download_is_saved_without_replacing_another() {
    let fixture = Fixture::new();
    let saved = fixture.root.path().join("saved");
    std::fs::create_dir(&saved).unwrap();
    std::fs::write(saved.join("a.txt"), "mine").unwrap();

    fixture.announce("other", "theirs.txt");
    fixture.begin("one", "../a.txt", 1);
    fixture.complete("one", 10);
    let first = fixture.reports(1).await;
    fixture.begin("two", "a.txt", 1);
    fixture.complete("two", 20);
    let second = fixture.reports(2).await;

    let name = || "a.txt".to_owned();
    assert_eq!(
        (first, second, fixture.saved()),
        (
            vec![(name(), Ended::Saved("a (1).txt".to_owned(), 10))],
            vec![(name(), Ended::Saved("a (2).txt".to_owned(), 20))],
            vec!["a (1).txt".to_owned(), "a (2).txt".to_owned(), name()],
        )
    );
    assert_eq!(
        std::fs::read_to_string(saved.join("a.txt")).unwrap(),
        "mine"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let file = saved.join("a (1).txt").metadata().unwrap();
        assert_eq!(file.permissions().mode() & 0o777, 0o600);
    }
}

// Covers: a download past the file limit is cancelled as it grows, though
// its site states no size and the browser reports none; one that would fill
// the directory past its limit is refused, and each says the limit it hit.
// Nothing of either is saved.
// Owner: browser downloads
#[tokio::test]
async fn a_download_past_a_limit_is_cancelled() {
    let fixture = Fixture::new();
    let saved = fixture.root.path().join("saved");
    std::fs::create_dir(&saved).unwrap();

    fixture.begin("grows", "grows.bin", FILE + 1);
    let too_large = fixture.reports(1).await;
    std::fs::write(saved.join("kept"), body(TOTAL - 10)).unwrap();
    fixture.begin("fills", "fills.bin", 11);
    let full = fixture.reports(2).await;

    assert_eq!(
        (too_large, full, fixture.saved()),
        (
            vec![(
                "grows.bin".to_owned(),
                Ended::Failed(Failure::FileTooLarge {
                    limit: FILE,
                    bytes: FILE + 1
                })
            )],
            vec![(
                "fills.bin".to_owned(),
                Ended::Failed(Failure::DirectoryFull {
                    limit: TOTAL,
                    held: TOTAL - 10,
                    bytes: 11
                })
            )],
            vec!["kept".to_owned()],
        )
    );
}

// Covers: downloads that run together share the directory's room in the
// order they began, so one a page starts later, whatever its size, does not
// end one that fits; and one whose beginning was missed is still limited,
// saved and told, though its name is lost.
// Owner: browser downloads
#[tokio::test]
async fn a_later_download_does_not_end_an_earlier_one() {
    let fixture = Fixture::new();
    let saved = fixture.root.path().join("saved");
    std::fs::create_dir(&saved).unwrap();
    std::fs::write(saved.join("kept"), body(100)).unwrap();

    // The later one's file is seen first, which must not put it first.
    fixture.announce("early", "early");
    fixture.begin("late", "late", 90);
    while fixture.downloads.begun() < 1 {
        tokio::task::yield_now().await;
    }
    fixture.write("early", 90);
    fixture.begin("huge", "huge", FILE + 1);
    // Until both later ones are refused, while the first still runs.
    let mut together = Vec::new();
    while together.len() < 2 {
        tokio::task::yield_now().await;
        let told = fixture.told().into_iter();
        together.extend(told.filter(|(_, ended)| *ended != Ended::Runs));
    }
    fixture.complete("early", 90);
    together.extend(fixture.reports(3).await);
    together.sort_by(|one, other| one.0.cmp(&other.0));
    fixture.complete("missed", 5);
    let missed = fixture.reports(4).await;

    let early = Ended::Saved("early".to_owned(), 90);
    let too_large = Failure::FileTooLarge {
        limit: FILE,
        bytes: FILE + 1,
    };
    let full = Failure::DirectoryFull {
        limit: TOTAL,
        held: 100,
        bytes: 180,
    };
    assert_eq!(
        (together, missed),
        (
            vec![
                ("early".to_owned(), early),
                ("huge".to_owned(), Ended::Failed(too_large)),
                ("late".to_owned(), Ended::Failed(full)),
            ],
            vec![(
                "download".to_owned(),
                Ended::Saved("download".to_owned(), 5)
            )],
        )
    );
}

// Covers: a download that fails, whose tab closes, or whose context goes
// ends as such, leaving nothing in the user's directory nor, once the
// context is gone, anywhere.
// Owner: browser downloads
#[tokio::test]
async fn an_unfinished_download_leaves_nothing() {
    let mut fixture = Fixture::new();
    fixture.begin("fails", "a", 1);
    send(&fixture.browser, &progress("fails", 0, "canceled"));
    let failed = fixture.reports(1).await;
    let left = names(&fixture.incoming);

    fixture.begin("tab", "b", 1);
    // Until it is known whose it is, no tab can end it.
    while fixture.downloads.begun() < 2 {
        tokio::task::yield_now().await;
    }
    fixture.downloads.close_tab(&[FrameId::from("frame-tab")]);
    let closed = fixture.reports(2).await;

    fixture.begin("context", "c", 1);
    while fixture.downloads.begun() < 3 {
        tokio::task::yield_now().await;
    }
    fixture.monitor = None;
    let gone = fixture.reports(3).await;
    while fixture.incoming.exists() {
        tokio::task::yield_now().await;
    }

    let ended = |name: &str, failure| vec![(name.to_owned(), Ended::Failed(failure))];
    assert_eq!(
        (failed, left, closed, gone, fixture.saved()),
        (
            ended("a", Failure::Interrupted),
            Vec::new(),
            ended("b", Failure::TabClosed),
            ended("c", Failure::BrowserClosed),
            Vec::new(),
        )
    );
}

// Covers: a download whose site stops sending is cancelled and says which
// limit it hit. Otherwise it would hold the browser open for good.
// Owner: browser downloads
#[tokio::test]
async fn a_stalled_download_is_cancelled() {
    let limit = Duration::from_millis(100);
    let fixture = Fixture::with_stall_limit(limit);
    fixture.begin("stalls", "a", 1);
    assert_eq!(
        (fixture.reports(1).await, fixture.saved()),
        (
            vec![("a".to_owned(), Ended::Failed(Failure::Stalled { limit }))],
            Vec::new()
        )
    );
}

// Covers: the file of a failed download that the browser still has open,
// which Windows does not delete, is deleted once it is closed, and until
// then does not end a download that began earlier. Otherwise a site could
// fill the disk with files no limit counts, or end the agent's downloads.
// Owner: browser downloads
#[cfg(windows)]
#[tokio::test]
async fn a_file_still_open_is_deleted_once_closed() {
    use std::os::windows::fs::OpenOptionsExt;
    const SHARE_READ_AND_WRITE: u32 = 0x1 | 0x2;
    let fixture = Fixture::new();
    let saved = fixture.root.path().join("saved");
    std::fs::create_dir(&saved).unwrap();
    std::fs::write(saved.join("kept"), body(100)).unwrap();

    fixture.begin("early", "early", 10);
    fixture.begin("fails", "fails", 70);
    let open = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(SHARE_READ_AND_WRITE)
        .open(fixture.incoming.join("fails.crdownload"))
        .unwrap();
    send(&fixture.browser, &progress("fails", 0, "canceled"));
    // Past the limit together with what is left of the one that failed.
    fixture.complete("early", 90);
    let mut ended = fixture.reports(2).await;
    ended.sort_by(|one, other| one.0.cmp(&other.0));
    assert_eq!(
        (ended, names(&fixture.incoming)),
        (
            vec![
                ("early".to_owned(), Ended::Saved("early".to_owned(), 90)),
                ("fails".to_owned(), Ended::Failed(Failure::Interrupted)),
            ],
            vec!["fails.crdownload".to_owned()],
        )
    );
    drop(open);
    tokio::time::timeout(Duration::from_secs(10), async {
        while !names(&fixture.incoming).is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the file should go once closed");
}

// Covers: a download is cancelled if what it still has to get would not
// leave the reserve free: at its start if its site states a size, as space
// runs out under it if not, and as it completes, for one that did so before
// it was looked at. One that just fits is saved.
// Owner: browser downloads
#[tokio::test]
async fn a_download_leaves_the_reserve_free() {
    let (fixture, _) = Fixture::with_free(RESERVE + 79);
    fixture.begin("stated", "stated", 10);
    send(&fixture.browser, &stated("stated", 10, 90));
    fixture
        .stands("stated", too_little(RESERVE + 79, 10, 90))
        .await;

    let (fixture, free) = Fixture::with_free(RESERVE);
    fixture.begin("unstated", "unstated", 20);
    let runs = Outcome::Running {
        received: 20,
        total: None,
    };
    fixture.stands("unstated", runs).await;
    free.store(RESERVE - 1, Ordering::Relaxed);
    fixture
        .stands("unstated", too_little(RESERVE - 1, 20, 20))
        .await;

    let (fixture, _) = Fixture::with_free(RESERVE - 1);
    fixture.begin("whole", "whole", 30);
    fixture.complete("whole", 30);
    let whole = fixture.reports(1).await;
    let Outcome::Failed(refused) = too_little(RESERVE - 1, 30, 30) else {
        unreachable!("it is a failure");
    };
    assert_eq!(whole, [("whole".to_owned(), Ended::Failed(refused))]);

    let (fixture, _) = Fixture::with_free(RESERVE + 80);
    fixture.begin("fits", "fits", 10);
    send(&fixture.browser, &stated("fits", 10, 90));
    fixture.complete("fits", 90);
    let fits = fixture.reports(1).await;
    assert_eq!(
        fits,
        [("fits".to_owned(), Ended::Saved("fits".to_owned(), 90))]
    );
}

// Covers: a shortage ends one download, the last that began, and the next
// one too only once so little is left that waiting could use up the disk.
// Owner: browser downloads
#[tokio::test]
async fn a_shortage_ends_one_download_unless_little_is_left() {
    let (fixture, free) = Fixture::with_free(RESERVE);
    let runs = |received| Outcome::Running {
        received,
        total: None,
    };
    fixture.begin("early", "early", 10);
    fixture.begin("late", "late", 20);
    fixture.stands("early", runs(10)).await;
    fixture.stands("late", runs(20)).await;
    let short = RESERVE / 2;
    free.store(short, Ordering::Relaxed);
    fixture.stands("late", too_little(short, 20, 20)).await;
    free.store(short - 1, Ordering::Relaxed);
    fixture.stands("early", too_little(short - 1, 10, 10)).await;
}

// Covers: other users' downloads, however many the browser goes on to start,
// hold up a user who started none for a moment only.
// Owner: browser downloads
#[tokio::test(start_paused = true)]
async fn others_downloads_do_not_hold_a_user_up() {
    let nowhere: PrepareDir = Arc::new(|| Err(std::io::Error::other("unused")));
    let downloads = Downloads::new(DownloadOptions::new(
        Arc::clone(&nowhere),
        nowhere,
        Space::unlimited(),
    ));
    downloads.started();
    let others = async {
        loop {
            // timing-ok: runs on tokio's paused clock
            tokio::time::sleep(CLAIM_WITHIN / 2).await;
            downloads.started();
        }
    };
    let began = Instant::now();
    let mine = tokio::select! {
        mine = tokio::time::timeout(CLAIM_WITHIN * 10, downloads.may_begin(0)) => mine,
        () = others => unreachable!("they never stop"),
    };
    // A timer may fire up to a millisecond late.
    let waited = began.elapsed();
    assert!(
        mine == Ok(false) && waited < CLAIM_WITHIN * 2,
        "{mine:?} after {waited:?}"
    );
}

// Covers: a page that starts downloads in a loop gets REPORTS_KEPT of them
// until they are reported; the rest are cancelled and counted.
// Owner: browser downloads
#[tokio::test]
async fn downloads_past_the_reports_kept_are_only_counted() {
    let fixture = Fixture::new();
    let kept = REPORTS_KEPT as u64;
    for n in 1..=kept + 2 {
        let guid = format!("g{n}");
        fixture.begin(&guid, "a", 1);
        while fixture.downloads.begun() < n {
            tokio::task::yield_now().await;
        }
        if n <= kept {
            fixture.complete(&guid, 1);
        }
    }
    fixture
        .downloads
        .settled(kept + 2, Duration::from_secs(10))
        .await;
    let reports = fixture.downloads.take_reports();

    assert_eq!(
        (reports.kept.len(), reports.unlisted, fixture.saved().len()),
        (REPORTS_KEPT, 2, REPORTS_KEPT)
    );
}
