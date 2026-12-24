//! The manager's lifecycle against fake browsers on real pipes.

use super::*;
use pretty_assertions::assert_eq;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, PipeReader, PipeWriter, Write};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Far longer than any test, so its deadline never comes and tests check
/// idleness themselves at chosen instants. The background check still runs
/// when a context is let go of, and closes a browser that has none left.
const IDLE: Duration = Duration::from_secs(3600);

/// Starts fake browsers that answer every command, and records what each
/// was sent.
#[derive(Default)]
struct Fakes {
    launched: Mutex<Vec<FakeHandle>>,
    /// Browsers launched from now on read commands but never answer, as a
    /// hung browser does.
    hung: std::sync::atomic::AtomicBool,
    /// The next browser holds its answer to `Target.createBrowserContext`
    /// until this receives.
    create_gate: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
    /// Notified as a browser reads `Target.createBrowserContext`.
    create_seen: Arc<tokio::sync::Notify>,
    /// The next browser's close finishes only once this receives.
    close_gate: Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
    /// Notified as a browser starts to close.
    close_seen: Arc<tokio::sync::Notify>,
    /// Browsers launched from now on answer this method with an error.
    refuse: Mutex<Option<&'static str>>,
}

/// The test's hold on one fake browser.
#[derive(Clone)]
struct FakeHandle {
    /// Taking it ends the browser's side of the pipe, as a crash does.
    replies: Arc<Mutex<Option<PipeWriter>>>,
    sent: Arc<Mutex<Vec<Value>>>,
    /// Set once the manager has closed the browser.
    closed: Arc<std::sync::atomic::AtomicBool>,
}

impl Fakes {
    fn launches(&self) -> usize {
        self.launched.lock().unwrap().len()
    }

    fn browser(&self, launch: usize) -> FakeHandle {
        self.launched.lock().unwrap()[launch].clone()
    }
}

struct FakeBrowser {
    connection: Connection,
    handle: FakeHandle,
    close_gate: Option<tokio::sync::oneshot::Receiver<()>>,
    close_seen: Arc<tokio::sync::Notify>,
}

impl Engine for Arc<Fakes> {
    type Browser = FakeBrowser;

    async fn launch(&self) -> Result<FakeBrowser, ManagerError> {
        let (browser_reads, to_browser) = std::io::pipe().unwrap();
        let (from_browser, browser_writes) = std::io::pipe().unwrap();
        let handle = FakeHandle {
            replies: Arc::new(Mutex::new(Some(browser_writes))),
            sent: Arc::default(),
            closed: Arc::default(),
        };
        let script = Script {
            contexts: AtomicUsize::new(0),
            hung: self.hung.load(Ordering::Relaxed),
            create_gate: self.create_gate.lock().unwrap().take(),
            create_seen: Arc::clone(&self.create_seen),
            refuse: *self.refuse.lock().unwrap(),
        };
        std::thread::spawn({
            let handle = handle.clone();
            move || answer(browser_reads, &handle, &script)
        });
        self.launched.lock().unwrap().push(handle.clone());
        Ok(FakeBrowser {
            connection: Connection::spawn(from_browser, to_browser).unwrap(),
            handle,
            close_gate: self.close_gate.lock().unwrap().take(),
            close_seen: Arc::clone(&self.close_seen),
        })
    }
}

impl Running for FakeBrowser {
    fn connection(&self) -> &Connection {
        &self.connection
    }

    async fn close(self) {
        self.close_seen.notify_one();
        if let Some(gate) = self.close_gate {
            let _ = gate.await;
        }
        self.handle.closed.store(true, Ordering::Relaxed);
    }
}

/// How one fake browser answers.
struct Script {
    contexts: AtomicUsize,
    hung: bool,
    create_gate: Option<std::sync::mpsc::Receiver<()>>,
    create_seen: Arc<tokio::sync::Notify>,
    refuse: Option<&'static str>,
}

/// Answers each command until rho's end of the pipe closes:
/// `Target.createBrowserContext` with a new id, anything else with `{}`.
fn answer(requests: PipeReader, browser: &FakeHandle, script: &Script) {
    let mut requests = BufReader::new(requests);
    loop {
        let mut frame = Vec::new();
        if requests.read_until(0, &mut frame).unwrap_or(0) == 0 {
            return;
        }
        frame.pop();
        let request: Value = serde_json::from_slice(&frame).unwrap();
        let result = match request["method"].as_str() {
            Some("Target.createBrowserContext") => {
                script.create_seen.notify_one();
                if let Some(gate) = &script.create_gate {
                    let _ = gate.recv();
                }
                let n = script.contexts.fetch_add(1, Ordering::Relaxed);
                json!({ "browserContextId": format!("C{n}") })
            }
            _ => json!({}),
        };
        let reply = if request["method"].as_str() == script.refuse {
            json!({ "id": request["id"], "error": { "code": -32000, "message": "refused" } })
        } else {
            json!({ "id": request["id"], "result": result })
        };
        browser.sent.lock().unwrap().push(request);
        if script.hung {
            continue;
        }
        let mut replies = browser.replies.lock().unwrap();
        let Some(replies) = replies.as_mut() else {
            return;
        };
        let _ = replies.write_all(format!("{reply}\0").as_bytes());
    }
}

fn manager() -> (Arc<Core<&'static str, Arc<Fakes>>>, Arc<Fakes>) {
    let fakes = Arc::new(Fakes::default());
    (Core::new(Arc::clone(&fakes), IDLE), fakes)
}

async fn within<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), future)
        .await
        .expect("the fake browser should answer")
}

fn id(context: &Context) -> String {
    context.id().to_string()
}

// Covers: nothing starts until a user needs the browser; users arriving
// together share one launch; each user gets its own context and keeps it
// across calls.
// Owner: browser manager
#[tokio::test]
async fn starts_once_on_first_use_with_a_context_per_user() {
    let (core, fakes) = manager();
    assert_eq!(fakes.launches(), 0);

    let (a, b) = within(async { tokio::join!(core.context(&"a"), core.context(&"b")) }).await;
    let (a, b) = (a.unwrap(), b.unwrap());
    let again = within(core.context(&"a")).await.unwrap();

    assert_eq!(fakes.launches(), 1);
    assert_eq!((a.opened(), b.opened()), (Opened::New, Opened::New));
    assert_ne!(id(&a), id(&b));
    assert_eq!((again.opened(), id(&again)), (Opened::Reused, id(&a)));
}

// Covers: the browser never closes while a context is held, and closes
// once none has been held for the idle limit.
// Owner: browser manager
#[tokio::test]
async fn closes_only_after_going_unused_for_the_idle_limit() {
    let (core, _fakes) = manager();
    let held = within(core.context(&"a")).await.unwrap();
    let generation = core.generation().await.unwrap();

    let far_future = Instant::now() + 10 * IDLE;
    assert!(matches!(
        core.unload_if_idle(generation, far_future).await,
        IdleCheck::Wait(_)
    ));
    let before_release = Instant::now();
    drop(held);
    let released = Instant::now();

    let check = core
        .unload_if_idle(generation, before_release + IDLE - Duration::from_millis(1))
        .await;
    let IdleCheck::Wait(deadline) = check else {
        panic!("still within the limit: {check:?}");
    };
    assert!(
        (before_release + IDLE..=released + IDLE).contains(&deadline),
        "the deadline is the idle limit after the release"
    );
    assert_eq!(
        core.unload_if_idle(generation, released + IDLE).await,
        IdleCheck::Unloaded
    );
    assert_eq!(core.generation().await, None);
}

/// How a test loses the browser.
#[derive(Debug, Clone, Copy)]
enum Loss {
    Idle,
    Crash,
}

// Covers: after the browser closed while idle or crashed, the next call
// starts a new one, and a user who had a context learns that it, and its
// tabs, are gone.
// Owner: browser manager
#[tokio::test]
async fn a_lost_browser_starts_again_and_says_the_context_was_replaced() {
    for loss in [Loss::Idle, Loss::Crash] {
        let (core, fakes) = manager();
        let first = within(core.context(&"a")).await.unwrap();
        let connection = first.connection().clone();
        drop(first);
        match loss {
            Loss::Idle => {
                let generation = core.generation().await.unwrap();
                let idle = core.unload_if_idle(generation, Instant::now() + IDLE).await;
                assert_eq!(idle, IdleCheck::Unloaded, "{loss:?}");
            }
            Loss::Crash => {
                let mut events = connection.events();
                fakes.browser(0).replies.lock().unwrap().take();
                assert_eq!(
                    within(events.recv()).await.unwrap_err(),
                    crate::StreamEnd::Closed
                );
            }
        }

        let next = within(core.context(&"a")).await.unwrap();

        assert_eq!(fakes.launches(), 2, "{loss:?}");
        assert_eq!(next.opened(), Opened::Replaced, "{loss:?}");
    }
}

// Covers: a user's existing context is handed back, tabs and all, only
// while the browser that has it runs, and asking never starts a browser:
// not before the first start, not for a user who has no context, not after
// the browser closed, and not from an earlier launch once another user
// started the browser again. Owner: browser manager
#[tokio::test]
async fn an_existing_context_never_starts_the_browser() {
    let (core, fakes) = manager();
    let before_start = within(core.existing_context(&"a")).await.map(|c| id(&c));
    let first = within(core.context(&"a")).await.unwrap();
    let running = within(core.existing_context(&"a"))
        .await
        .map(|c| (c.opened(), id(&c)));
    let other_user = within(core.existing_context(&"b")).await.map(|c| id(&c));
    let first_id = id(&first);
    drop(first);
    let generation = core.generation().await.unwrap();
    let idle = core.unload_if_idle(generation, Instant::now() + IDLE).await;
    let after_close = within(core.existing_context(&"a")).await.map(|c| id(&c));
    let restarted = within(core.context(&"b")).await.unwrap();
    let earlier_launch = within(core.existing_context(&"a")).await.map(|c| id(&c));
    drop(restarted);

    assert_eq!(
        (
            before_start,
            running,
            other_user,
            idle,
            after_close,
            earlier_launch,
            fakes.launches()
        ),
        (
            None,
            Some((Opened::Reused, first_id)),
            None,
            IdleCheck::Unloaded,
            None,
            None,
            2
        )
    );
}

// Covers: a user's context denies downloads, so a page cannot write files
// even through a full Chrome that would save them to the user's Downloads.
// Owner: browser manager
#[tokio::test]
async fn a_context_denies_downloads() {
    let (core, fakes) = manager();
    let context = within(core.context(&"a")).await.unwrap();

    let sent = fakes.browser(0).sent.lock().unwrap().clone();
    let set: Vec<&Value> = sent
        .iter()
        .filter(|request| request["method"] == "Browser.setDownloadBehavior")
        .map(|request| &request["params"])
        .collect();
    assert_eq!(
        set,
        [&json!({ "behavior": "deny", "browserContextId": id(&context) })]
    );
}

// Covers: a user who brings a place for downloads gets them saved there by
// guid, in a directory of the context's that goes when the user lets the
// context go.
// Owner: browser manager
#[tokio::test]
async fn a_context_saves_downloads_only_for_a_user_who_takes_them() {
    let (core, fakes) = manager();
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().to_path_buf();
    let prepare: crate::downloads::PrepareDir = Arc::new(move || Ok(dir.clone()));
    let downloads = Downloads::new(crate::downloads::DownloadOptions::new(
        Arc::clone(&prepare),
        prepare,
        crate::downloads::Space::unlimited(),
    ));
    let context = within(core.context_saving(&"a", Some(&downloads)))
        .await
        .unwrap();

    let sent = fakes.browser(0).sent.lock().unwrap().clone();
    let set = sent
        .iter()
        .find(|request| request["method"] == "Browser.setDownloadBehavior")
        .map(|request| request["params"].clone())
        .unwrap();
    let incoming = PathBuf::from(set["downloadPath"].as_str().unwrap());
    assert_eq!(
        (set, incoming.is_dir(), incoming.parent()),
        (
            json!({
                "behavior": "allowAndName",
                "browserContextId": id(&context),
                "downloadPath": incoming,
                "eventsEnabled": true,
            }),
            true,
            Some(root.path())
        )
    );
    drop(context);
    within(core.release(&"a")).await;
    within(async {
        while incoming.exists() {
            tokio::task::yield_now().await;
        }
    })
    .await;
}

// Covers: a running download keeps the browser open after the call that
// started it let its context go, and no longer once it is done. Otherwise
// one longer than the idle limit is cut off whenever no other call comes.
// Owner: browser manager
#[tokio::test]
async fn a_running_download_holds_the_browser_open() {
    let (core, fakes) = manager();
    let root = tempfile::tempdir().unwrap();
    let dir = |name: &str| -> crate::downloads::PrepareDir {
        let dir = root.path().join(name);
        std::fs::create_dir(&dir).unwrap();
        Arc::new(move || Ok(dir.clone()))
    };
    let downloads = Downloads::new(crate::downloads::DownloadOptions::new(
        dir("incoming"),
        dir("saved"),
        crate::downloads::Space::unlimited(),
    ));
    let context = within(core.context_saving(&"a", Some(&downloads)))
        .await
        .unwrap();
    let generation = core.generation().await.unwrap();
    let incoming = std::fs::read_dir(root.path().join("incoming"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let send = |message: Value| {
        let browser = fakes.browser(0);
        let mut replies = browser.replies.lock().unwrap();
        let pipe = replies.as_mut().unwrap();
        pipe.write_all(format!("{message}\0").as_bytes()).unwrap();
    };

    std::fs::write(incoming.join("g.crdownload"), "x").unwrap();
    send(json!({ "method": "Browser.downloadWillBegin", "params": {
        "frameId": "F", "guid": "g", "url": "https://site.test/a", "suggestedFilename": "a",
    } }));
    within(async {
        while downloads.begun() == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await;
    drop(context);
    let past_idle = Instant::now() + 2 * IDLE;
    let while_running = core.unload_if_idle(generation, past_idle).await;

    std::fs::rename(incoming.join("g.crdownload"), incoming.join("g")).unwrap();
    send(json!({ "method": "Browser.downloadProgress", "params": {
        "guid": "g", "totalBytes": 1, "receivedBytes": 1, "state": "completed",
    } }));
    within(downloads.settled(1, IDLE)).await;
    let past_idle = Instant::now() + 2 * IDLE;
    let once_done = core.unload_if_idle(generation, past_idle).await;

    assert!(
        matches!(while_running, IdleCheck::Wait(_)),
        "{while_running:?}"
    );
    assert_eq!(once_done, IdleCheck::Unloaded);
}

// Covers: a context whose downloads could not be denied is disposed of,
// not handed out or left behind in the browser.
// Owner: browser manager
#[tokio::test]
async fn a_context_that_cannot_deny_downloads_is_disposed_of() {
    let (core, fakes) = manager();
    *fakes.refuse.lock().unwrap() = Some("Browser.setDownloadBehavior");

    let refused = within(core.context(&"a")).await;

    assert!(
        matches!(refused, Err(ManagerError::Context(_))),
        "{refused:?}"
    );
    let sent = fakes.browser(0).sent.lock().unwrap().clone();
    let disposed: Vec<&Value> = sent
        .iter()
        .filter(|request| request["method"] == "Target.disposeBrowserContext")
        .map(|request| &request["params"])
        .collect();
    assert_eq!(disposed, [&json!({ "browserContextId": "C0" })]);
}

// Covers: releasing a user disposes of its context in the browser, so its
// tabs close, and its next call gets a new context.
// Owner: browser manager
#[tokio::test]
async fn releasing_a_user_disposes_of_its_context() {
    let (core, fakes) = manager();
    let context = within(core.context(&"a")).await.unwrap();
    let released_id = id(&context);
    drop(context);

    within(core.release(&"a")).await;
    let next = within(core.context(&"a")).await.unwrap();

    let sent = fakes.browser(0).sent.lock().unwrap().clone();
    let disposed: Vec<&Value> = sent
        .iter()
        .filter(|request| request["method"] == "Target.disposeBrowserContext")
        .map(|request| &request["params"])
        .collect();
    assert_eq!(disposed, [&json!({ "browserContextId": released_id })]);
    assert_eq!(next.opened(), Opened::New);
}

// Covers: the browser closes by itself, long before the idle limit, once its
// last context is released and nothing holds one, whichever comes last; not
// while another user has a context, used or not. One remembered from an
// earlier launch doesn't count. A call that comes while the browser is still
// exiting gets a new one.
// Owner: browser manager
#[tokio::test]
async fn closes_as_soon_as_its_last_context_is_let_go() {
    for released_while_held in [true, false] {
        let (core, fakes) = manager();
        drop(within(core.context(&"earlier")).await.unwrap());
        let generation = core.generation().await.unwrap();
        let earlier = core.unload_if_idle(generation, Instant::now() + IDLE).await;
        assert_eq!(earlier, IdleCheck::Unloaded);
        within(fakes.close_seen.notified()).await;

        let (finish, gate) = tokio::sync::oneshot::channel();
        *fakes.close_gate.lock().unwrap() = Some(gate);
        drop(within(core.context(&"a")).await.unwrap());
        let held = within(core.context(&"b")).await.unwrap();
        let generation = core.generation().await.unwrap();
        let check = || core.unload_if_idle(generation, Instant::now());

        if released_while_held {
            within(core.release(&"a")).await;
            within(core.release(&"b")).await;
            let still_held = check().await;
            assert!(matches!(still_held, IdleCheck::Wait(_)), "{still_held:?}");
            drop(held);
        } else {
            drop(held);
            within(core.release(&"a")).await;
            let still_kept = check().await;
            assert!(matches!(still_kept, IdleCheck::Wait(_)), "{still_kept:?}");
            within(core.release(&"b")).await;
        }
        within(fakes.close_seen.notified()).await;
        let next = within(core.context(&"b")).await.unwrap();
        let next_works = next.connection().closed().is_none();
        finish.send(()).unwrap();
        within(core.close()).await;

        assert_eq!(
            (next.opened(), next_works, fakes.launches()),
            (Opened::New, true, 3),
            "released while held: {released_while_held}"
        );
        for launch in 0..3 {
            let closed = fakes.browser(launch).closed.load(Ordering::Relaxed);
            assert!(closed, "launch {launch} was left running");
        }
    }
}

// Covers: a browser that stops answering is closed after the visible limit
// instead of holding up every user behind the manager's lock, and the next
// call starts a new one.
// Owner: browser manager
#[tokio::test]
async fn a_hung_browser_is_closed_and_started_again() {
    let (core, fakes) = manager();
    fakes.hung.store(true, Ordering::Relaxed);

    // Nothing else is pending, so the paused clock jumps straight to the
    // limit; the clock runs again for the healthy browser.
    tokio::time::pause();
    let first = core.context(&"a").await.unwrap_err();
    tokio::time::resume();
    fakes.hung.store(false, Ordering::Relaxed);
    let next = within(core.context(&"a")).await.unwrap();

    assert!(
        matches!(first, ManagerError::Hung { limit } if limit == CONTEXT_CALL_LIMIT),
        "{first:?}"
    );
    assert!(
        fakes.browser(0).closed.load(Ordering::Relaxed),
        "the hung browser was closed"
    );
    assert_eq!((fakes.launches(), next.opened()), (2, Opened::New));
}

// Covers: a caller that gives up while the browser creates its context
// leaves no context the manager lost track of: its next call gets that one
// back, and no second one is created.
// Owner: browser manager
#[tokio::test]
async fn a_context_whose_caller_gave_up_is_kept() {
    let (core, fakes) = manager();
    let (answer, gate) = std::sync::mpsc::channel();
    *fakes.create_gate.lock().unwrap() = Some(gate);

    tokio::select! {
        _ = core.context(&"a") => panic!("the browser has not answered yet"),
        () = fakes.create_seen.notified() => {}
    }
    answer.send(()).unwrap();
    let again = within(core.context(&"a")).await.unwrap();

    let creates = fakes
        .browser(0)
        .sent
        .lock()
        .unwrap()
        .iter()
        .filter(|request| request["method"] == "Target.createBrowserContext")
        .count();
    assert_eq!(
        (again.opened(), id(&again), creates),
        (Opened::Reused, "C0".to_owned(), 1)
    );
}

// Covers: closing the manager waits for a browser it was already closing,
// as when it went idle, so no browser or profile outlives the close.
// Owner: browser manager
#[tokio::test]
async fn close_waits_for_a_browser_already_closing() {
    let (core, fakes) = manager();
    let (finish, gate) = tokio::sync::oneshot::channel();
    *fakes.close_gate.lock().unwrap() = Some(gate);
    drop(within(core.context(&"a")).await.unwrap());
    let generation = core.generation().await.unwrap();
    let unload = tokio::spawn({
        let core = Arc::clone(&core);
        async move { core.unload_if_idle(generation, Instant::now() + IDLE).await }
    });
    within(fakes.close_seen.notified()).await;

    // Every task waits on the gate, so the paused clock jumps to the
    // timeout: the close is still waiting there.
    tokio::time::pause();
    let early = tokio::time::timeout(Duration::from_secs(1), core.close()).await;
    tokio::time::resume();
    assert!(
        early.is_err(),
        "close returned while the idle browser was closing"
    );
    finish.send(()).unwrap();
    within(core.close()).await;

    assert!(fakes.browser(0).closed.load(Ordering::Relaxed));
    assert_eq!(within(unload).await.unwrap(), IdleCheck::Unloaded);
}

// Covers: an idle limit too long for the clock to hold never closes the
// browser early.
// Owner: browser manager
#[tokio::test]
async fn an_endless_idle_limit_never_closes_the_browser() {
    let fakes = Arc::new(Fakes::default());
    let core = Core::new(Arc::clone(&fakes), Duration::MAX);
    drop(within(core.context(&"a")).await.unwrap());
    let generation = core.generation().await.unwrap();

    let years_later = Instant::now() + Duration::from_secs(10 * 365 * 24 * 60 * 60);
    let check = core.unload_if_idle(generation, years_later).await;
    assert!(
        matches!(check, IdleCheck::Wait(next) if next > years_later),
        "the browser waits, and checks again later rather than at once: {check:?}"
    );
}

// Covers: a close whose caller gave up still finishes, and a later close
// waits for it, so no browser or profile outlives the close.
// Owner: browser manager
#[tokio::test]
async fn a_close_whose_caller_gave_up_still_finishes() {
    let (core, fakes) = manager();
    let (finish, gate) = tokio::sync::oneshot::channel();
    *fakes.close_gate.lock().unwrap() = Some(gate);
    drop(within(core.context(&"a")).await.unwrap());

    tokio::select! {
        () = core.close() => panic!("the browser has not closed yet"),
        () = fakes.close_seen.notified() => {}
    }
    // Every task waits on the gate, so the paused clock jumps to the
    // timeout: the second close is still waiting for the first.
    tokio::time::pause();
    let early = tokio::time::timeout(Duration::from_secs(1), core.close()).await;
    tokio::time::resume();
    assert!(
        early.is_err(),
        "close returned while the browser was closing"
    );
    finish.send(()).unwrap();
    within(core.close()).await;

    assert!(fakes.browser(0).closed.load(Ordering::Relaxed));
}

// Covers: only a browser killed by SIGTRAP while starting is blamed on the
// user-namespace restriction, so a typo'd executable or a plain exit on
// Ubuntu 24.04 is not answered with "turn the sandbox off".
// Owner: browser manager
#[cfg(unix)]
#[test]
fn only_a_sigtrap_is_blamed_on_the_sandbox() {
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;

    let sigtrap = ExitStatus::from_raw(libc::SIGTRAP);
    let exit_1 = ExitStatus::from_raw(1 << 8);
    let missing = Problem::MissingLibraries(vec!["libnss3.so".to_owned()]);
    let cases = [
        (Problem::UserNamespacesRestricted, sigtrap, true),
        (Problem::UserNamespacesRestricted, exit_1, false),
        (missing.clone(), sigtrap, true),
        (missing, exit_1, true),
    ];
    for (problem, status, expected) in cases {
        assert_eq!(
            could_cause(&problem, status),
            expected,
            "{problem:?} {status}"
        );
    }
}
