//! What each tab logs and requests, from the moment it opens.
//!
//! The browser attaches a session of capture's own to every tab as it opens,
//! a popup too, and pauses the tab until capture listens. A session of its
//! own keeps a chatty page's events off the stream [`Tab`](crate::tab::Tab)
//! waits on for a load. The tab's cross-site frames and workers are captured
//! the same way, from the tab's session.
//!
//! A page can tell when `Runtime.enable` is on, so capture leaves it off:
//! `Console` and `Log` give the messages, and [`page_script.js`](self) the
//! exceptions, without stacks. [`TabCapture::stacks`] turns it on for one
//! read.

use crate::cdp::log::EnableConsole;
use crate::cdp::network::{self, GetRequestPostData, GetResponseBody, PostData, ResponseBody};
use crate::cdp::page::{
    self, AddScriptToEvaluateOnNewDocument, DialogKind, HandleJavaScriptDialog,
    JavascriptDialogOpening,
};
use crate::cdp::runtime::{self, ExceptionThrown, RunIfWaitingForDebugger};
use crate::cdp::target::{AttachedToTarget, SetAutoAttach};
use crate::cdp::{SessionId, TargetId};
use crate::{CdpError, Connection, Event, PageSession, StreamEnd};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::watch;
use tokio::task::JoinSet;

use console::Report;
pub use console::{Console, Entry, Level, Place, Source, CONSOLE_BYTES};
pub use requests::{
    Failure, Frame, Network, Request, RequestId, Restarted, NETWORK_BYTES, SOCKET_BYTES,
};
use restart::Restarts;
pub use restart::{RESTART_AFTER, RESTART_AT_LATEST};
use store::Store;
pub use store::{redacted_for, whole_words, Document, Lost, Origin, Redacted, TEXT_BYTES};

mod console;
mod requests;
mod restart;
mod store;

/// How many bytes of response bodies the browser keeps for a tab's
/// documents, in all and for one response, for [`TabCapture::response_body`].
/// After 2,000 answers of 2 KB, which fill it, a tab's renderer held 8 MB more
/// than with no buffer (chrome-headless-shell 158, one run).
const BODIES_BYTES: u64 = 4 * 1024 * 1024;
const BODY_BYTES: u64 = 1024 * 1024;

/// How many messages and exceptions the browser keeps of a document for
/// [`TabCapture::stacks`]: it replayed the last 1,000 of 5,000
/// (chrome-headless-shell 158).
pub const REPLAY_LIMIT: usize = 1000;

/// How many bytes of exceptions one read of [`TabCapture::stacks`] takes in:
/// twenty times what the tool that reads them shows.
pub const STACKS_BYTES: usize = 1024 * 1024;

const PAGE_SCRIPT: &str = include_str!("capture/page_script.js");

/// Hides the secrets in a text that is about to be cut, since a cut one may
/// no longer look like one.
pub type Redact = fn(&str) -> String;

/// The capture of every tab of one browser.
#[derive(Clone)]
pub struct Capture {
    tabs: Arc<watch::Sender<HashMap<TargetId, TabCapture>>>,
    /// The tabs whose dialogs a [`Tab`](crate::tab::Tab) answers.
    answered: Arc<Mutex<HashSet<TargetId>>>,
}

impl std::fmt::Debug for Capture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Capture").finish_non_exhaustive()
    }
}

impl Capture {
    /// Captures every tab `connection`'s browser opens from now on, or
    /// returns the capture already running.
    pub async fn of(connection: &Connection, redact: Redact) -> Result<Self, CdpError> {
        connection
            .capture_cell()
            .get_or_try_init(|| Self::start(connection, redact))
            .await
            .cloned()
    }

    async fn start(connection: &Connection, redact: Redact) -> Result<Self, CdpError> {
        let capture = Self {
            tabs: Arc::new(watch::Sender::new(HashMap::new())),
            answered: Arc::default(),
        };
        let paused = connection.paused_targets();
        tokio::spawn(capture.clone().run(connection.clone(), paused, redact));
        connection
            .call(&SetAutoAttach { only: Some("page") })
            .await?;
        Ok(capture)
    }

    /// The capture of tab `target`, once it listens. A tab that opened
    /// before capture started never does, so bound the wait.
    pub async fn listening(&self, target: &TargetId) -> TabCapture {
        let mut tabs = self.tabs.subscribe();
        let tabs = tabs
            .wait_for(|tabs| tabs.contains_key(target))
            .await
            .expect("this capture holds the sender");
        tabs[target].clone()
    }

    /// The capture of tab `target`, if it listens already.
    pub fn tab(&self, target: &TargetId) -> Option<TabCapture> {
        self.tabs.borrow().get(target).cloned()
    }

    /// Leaves the dialogs of `target` to its [`Tab`](crate::tab::Tab) from
    /// now on. An answer names no dialog, so a second one could close the
    /// next dialog instead.
    pub(crate) fn leave_dialogs(&self, target: &TargetId) {
        self.answered().insert(target.clone());
    }

    fn answered(&self) -> MutexGuard<'_, HashSet<TargetId>> {
        self.answered.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Answers the dialog open in `session`'s tab, which has no
    /// [`Tab`](crate::tab::Tab) yet, as a popup's may: with `Page` on, a
    /// dialog holds up the page, and its opener, until it is answered.
    fn answer_dialog(&self, session: &PageSession, accept: bool) {
        if self.answered().contains(session.target_id()) {
            return;
        }
        let session = session.clone();
        tokio::spawn(async move {
            // Without a dialog, the browser refuses this and nothing happens.
            let _ = session.call(&HandleJavaScriptDialog { accept }).await;
        });
    }

    /// Takes on each target the browser pauses, and lets it go.
    async fn run(
        self,
        connection: Connection,
        mut paused: UnboundedReceiver<Event>,
        redact: Redact,
    ) {
        // The capture each session belongs to, for its frames and workers.
        let mut sessions: HashMap<SessionId, TabCapture> = HashMap::new();
        while let Some(event) = paused.recv().await {
            let Some(Ok(attached)) = event.parse::<AttachedToTarget>() else {
                tracing::warn!("could not read which target the browser paused");
                // Let go uncaptured, rather than left to hold up its opener.
                if let Some(session) = event.params["sessionId"].as_str() {
                    let session = connection.session(&"".into(), &session.into());
                    tokio::spawn(async move { session.call(&RunIfWaitingForDebugger {}).await });
                }
                continue;
            };
            sessions.retain(|_, tab| !tab.is_closed());
            let session = connection.session(&attached.target_info.target_id, &attached.session_id);
            let parent = event.session().and_then(|parent| sessions.get(parent));
            let (tab, origin) = match parent {
                Some(tab) => (tab.clone(), Origin::of(&attached.target_info, redact)),
                None => (TabCapture::new(redact), Origin::Page),
            };
            sessions.insert(attached.session_id, tab.clone());
            tokio::spawn(self.clone().listen(session, tab, origin));
        }
    }

    /// Captures `session` until it ends.
    async fn listen(self, session: PageSession, tab: TabCapture, origin: Origin) {
        let mut events = session.events();
        let marker = marker();
        tab.lock().sessions.push(session.clone());
        // Sent in this order without waiting for an answer in between, so
        // the target is let go whatever becomes of the rest. A worker has no
        // `Page` domain and refuses its commands.
        let script = AddScriptToEvaluateOnNewDocument {
            source: PAGE_SCRIPT.replace("MARKER", &marker),
        };
        let _ = tokio::join!(
            session.call(&page::Enable {}),
            session.call(&NETWORK),
            session.call(&crate::cdp::log::Enable {}),
            session.call(&EnableConsole {}),
            session.call(&script),
            session.call(&SetAutoAttach { only: None }),
            session.call(&RunIfWaitingForDebugger {}),
        );
        let target = session.target_id().clone();
        if origin == Origin::Page {
            self.tabs.send_modify(|tabs| {
                tabs.insert(target.clone(), tab.clone());
            });
        }
        let mut listener = Listener {
            capture: self.clone(),
            session: session.clone(),
            tab: tab.clone(),
            origin: origin.clone(),
            marker,
            last_report: None,
            restarts: Restarts::default(),
        };
        let mut restarting = JoinSet::new();
        loop {
            tokio::select! {
                event = events.recv() => match event {
                    Ok(event) => listener.take(&event),
                    Err(StreamEnd::Lagged) => {
                        events = session.events();
                        listener.lagged();
                    }
                    Err(StreamEnd::Closed) => break,
                },
                Some(restarted) = restarting.join_next() => {
                    // What came before the answer is queued by now.
                    while let Ok(Some(event)) = events.queued() {
                        listener.take(&event);
                    }
                    listener.restarted(restarted.unwrap_or(Ok(())));
                }
            }
            if restarting.is_empty() && listener.restarts.is_due() {
                restarting.spawn(restart_network(session.clone()));
            }
        }
        let mut held = tab.lock();
        held.sessions
            .retain(|open| open.session_id() != session.session_id());
        if origin == Origin::Page {
            drop(held);
            tab.closed.store(true, Ordering::Release);
            self.answered().remove(&target);
            self.tabs.send_modify(|tabs| {
                tabs.remove(&target);
            });
        }
    }
}

/// `Network`, as capture turns it on.
const NETWORK: network::Enable = network::Enable {
    max_total_buffer_size: BODIES_BYTES,
    max_resource_buffer_size: BODY_BYTES,
};

/// Turns `Network` off and on again. Both commands go out at once, to leave
/// as little as can be between them.
async fn restart_network(session: PageSession) -> Result<(), CdpError> {
    let (disabled, enabled) =
        tokio::join!(session.call(&network::Disable {}), session.call(&NETWORK));
    disabled.and(enabled).map(drop)
}

/// Stores what one session of a tab says.
struct Listener {
    capture: Capture,
    session: PageSession,
    tab: TabCapture,
    origin: Origin,
    marker: String,
    last_report: Option<Report>,
    restarts: Restarts,
}

impl Listener {
    fn take(&mut self, event: &Event) {
        if let Some(Ok(dialog)) = event.parse::<JavascriptDialogOpening>() {
            let accept = dialog.kind == DialogKind::Beforeunload;
            self.capture.answer_dialog(&self.session, accept);
            return;
        }
        self.restarts.event(event);
        self.tab.lock().store.event(
            event,
            &self.session,
            &self.origin,
            &self.marker,
            &mut self.last_report,
        );
    }

    fn lagged(&mut self) {
        self.restarts.lagged();
        self.tab.lock().store.lagged();
        // A dialog may be among what was lost.
        self.capture.answer_dialog(&self.session, /*accept*/ false);
    }

    fn restarted(&mut self, result: Result<(), CdpError>) {
        self.restarts.restarted();
        if let Err(error) = result {
            tracing::warn!(%error, "could not restart a tab's network capture");
        }
        self.tab.lock().store.restarted(&self.session);
    }
}

/// What starts each of the page script's reports: random, so that a page
/// cannot print one. It cannot read the script's source either.
fn marker() -> String {
    use std::hash::{BuildHasher, RandomState};
    let random = || RandomState::new().hash_one(0_u8);
    format!("rho:{:016x}{:016x}:", random(), random())
}

/// One tab's capture. Clones share it.
#[derive(Clone, Debug)]
pub struct TabCapture {
    held: Arc<Mutex<Held>>,
    /// Apart from `held`, so that taking on a new target never waits for a
    /// tab that is storing much.
    closed: Arc<AtomicBool>,
}

#[derive(Debug)]
struct Held {
    store: Store,
    /// The live sessions of the tab, its frames and its workers.
    sessions: Vec<PageSession>,
}

impl TabCapture {
    fn new(redact: Redact) -> Self {
        Self {
            held: Arc::new(Mutex::new(Held {
                store: Store::new(redact),
                sessions: Vec::new(),
            })),
            closed: Arc::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// What the tab logged after `after`, a number an earlier read gave.
    pub fn console(&self, after: u64) -> Console {
        self.lock().store.console(after)
    }

    /// The tab's requests that began, or changed, after `after`.
    pub fn network(&self, after: u64) -> Network {
        self.lock().store.network(after)
    }

    /// What never reached the store.
    pub fn lost(&self) -> Lost {
        self.lock().store.lost()
    }

    /// One request, if it is still kept.
    pub fn request(&self, id: RequestId) -> Option<Request> {
        self.lock().store.request(id)
    }

    /// A response's body, from the browser. It lets go of one when the page
    /// navigates, or when newer ones fill its buffer.
    pub async fn response_body(&self, request: &Request) -> Result<ResponseBody, CdpError> {
        let command = GetResponseBody {
            request_id: request.browser_id.clone(),
        };
        request.session.call(&command).await
    }

    /// A request's body, from the browser, as for
    /// [`TabCapture::response_body`].
    pub async fn request_body(&self, request: &Request) -> Result<PostData, CdpError> {
        let command = GetRequestPostData {
            request_id: request.browser_id.clone(),
        };
        request.session.call(&command).await
    }

    /// The exceptions and unhandled rejections of the documents the tab
    /// shows now, with their stacks.
    ///
    /// The page can notice this read, since it turns `Runtime` on; it is off
    /// again once this returns, fails or is dropped.
    pub async fn stacks(&self) -> Result<Stacks, CdpError> {
        let (sessions, redact) = {
            let held = self.lock();
            (held.sessions.clone(), held.store.redact())
        };
        let mut stacks = Stacks::default();
        for session in sessions {
            match stacks.read(&session, redact).await {
                // A frame or worker that went away meanwhile.
                Ok(()) | Err(CdpError::Detached { .. }) => {}
                Err(error) => return Err(error),
            }
        }
        stacks
            .thrown
            .sort_by(|a, b| a.timestamp.total_cmp(&b.timestamp));
        Ok(stacks)
    }
}

/// What [`TabCapture::stacks`] read.
#[derive(Debug, Default)]
pub struct Stacks {
    /// Their texts are cut as [`TEXT_BYTES`] says.
    pub thrown: Vec<ExceptionThrown>,
    /// How many came once `thrown` held [`STACKS_BYTES`].
    pub dropped: usize,
    bytes: usize,
    /// Whether a document reached [`REPLAY_LIMIT`], so that its older
    /// stacks are gone.
    pub full: bool,
    /// Whether events came faster than they were read, and an unknown number
    /// of stacks was lost.
    pub lagged: bool,
}

impl Stacks {
    async fn read(&mut self, session: &PageSession, redact: Redact) -> Result<(), CdpError> {
        let mut events = session.events();
        let mut replayed = 0;
        let on = RuntimeOn(Some(session.clone()));
        let replay = async {
            let enabled = session.call(&runtime::Enable {}).await;
            enabled.and(on.off().await)
        };
        tokio::pin!(replay);
        // Read while it replays, so that a page that logs meanwhile does not
        // cut the stream off. All it replays comes before the last answer.
        let done = loop {
            tokio::select! {
                event = events.recv() => match event {
                    Ok(event) => self.take(&event, &mut replayed, redact),
                    Err(StreamEnd::Lagged) => {
                        self.lagged = true;
                        events = session.events();
                    }
                    Err(StreamEnd::Closed) => break replay.await,
                },
                done = &mut replay => break done,
            }
        };
        loop {
            match events.queued() {
                Ok(Some(event)) => self.take(&event, &mut replayed, redact),
                Err(StreamEnd::Lagged) => {
                    self.lagged = true;
                    break;
                }
                Ok(None) | Err(StreamEnd::Closed) => break,
            }
        }
        self.full |= replayed >= REPLAY_LIMIT;
        done
    }

    fn take(&mut self, event: &Event, replayed: &mut usize, redact: Redact) {
        if let Some(Ok(mut exception)) = event.parse::<ExceptionThrown>() {
            *replayed += 1;
            if self.bytes > STACKS_BYTES {
                self.dropped += 1;
                return;
            }
            let details = &mut exception.exception_details;
            let value = details.exception.as_mut();
            let description = value.and_then(|value| value.description.as_mut());
            let texts = [Some(&mut details.text), details.url.as_mut(), description];
            for text in texts.into_iter().flatten() {
                *text = store::bounded(std::mem::take(text), TEXT_BYTES, redact);
                self.bytes += text.len();
            }
            self.thrown.push(exception);
        } else if event.method == "Runtime.consoleAPICalled" {
            *replayed += 1;
        }
    }
}

/// `Runtime`, on in a session until [`RuntimeOn::off`], or until this drops,
/// as when the read is cancelled.
struct RuntimeOn(Option<PageSession>);

impl RuntimeOn {
    async fn off(mut self) -> Result<(), CdpError> {
        let session = self.0.clone().expect("set until this returns");
        let disabled = session.call(&runtime::Disable {}).await;
        self.0 = None;
        disabled.map(drop)
    }
}

impl Drop for RuntimeOn {
    fn drop(&mut self) {
        let Some(session) = self.0.take() else {
            return;
        };
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let _ = session.call(&runtime::Disable {}).await;
            });
        }
    }
}
