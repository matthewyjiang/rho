//! The manager's lifecycle against fake browsers on real pipes.

use super::*;
use pretty_assertions::assert_eq;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, PipeReader, PipeWriter, Write};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Far longer than any test, so the background idle check never fires and
/// tests check idleness themselves at chosen instants.
const IDLE: Duration = Duration::from_secs(3600);

/// Starts fake browsers that answer every command, and records what each
/// was sent.
#[derive(Default)]
struct Fakes {
    launched: Mutex<Vec<FakeHandle>>,
    /// Browsers launched from now on read commands but never answer, as a
    /// hung browser does.
    hung: std::sync::atomic::AtomicBool,
}

/// The test's hold on one fake browser.
#[derive(Clone)]
struct FakeHandle {
    /// Taking it ends the browser's side of the pipe, as a crash does.
    replies: Arc<Mutex<Option<PipeWriter>>>,
    sent: Arc<Mutex<Vec<Value>>>,
}

impl Fakes {
    fn launches(&self) -> usize {
        self.launched.lock().unwrap().len()
    }

    fn browser(&self, launch: usize) -> FakeHandle {
        self.launched.lock().unwrap()[launch].clone()
    }
}

struct FakeBrowser(Connection);

impl Engine for Arc<Fakes> {
    type Browser = FakeBrowser;

    async fn launch(&self) -> Result<FakeBrowser, ManagerError> {
        let (browser_reads, to_browser) = std::io::pipe().unwrap();
        let (from_browser, browser_writes) = std::io::pipe().unwrap();
        let handle = FakeHandle {
            replies: Arc::new(Mutex::new(Some(browser_writes))),
            sent: Arc::default(),
        };
        let contexts = AtomicUsize::new(0);
        let hung = self.hung.load(Ordering::Relaxed);
        std::thread::spawn({
            let handle = handle.clone();
            move || answer(browser_reads, &handle, &contexts, hung)
        });
        self.launched.lock().unwrap().push(handle);
        Ok(FakeBrowser(
            Connection::spawn(from_browser, to_browser).unwrap(),
        ))
    }
}

impl Running for FakeBrowser {
    fn connection(&self) -> &Connection {
        &self.0
    }

    async fn close(self) {}
}

/// Answers each command until rho's end of the pipe closes:
/// `Target.createBrowserContext` with a new id, anything else with `{}`.
fn answer(requests: PipeReader, browser: &FakeHandle, contexts: &AtomicUsize, hung: bool) {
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
                let n = contexts.fetch_add(1, Ordering::Relaxed);
                json!({ "browserContextId": format!("C{n}") })
            }
            _ => json!({}),
        };
        let reply = json!({ "id": request["id"], "result": result });
        browser.sent.lock().unwrap().push(request);
        if hung {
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
    assert_eq!((fakes.launches(), next.opened()), (2, Opened::New));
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
