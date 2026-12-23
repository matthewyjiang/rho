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

use crate::cdp::log::{EnableConsole, EntryAdded, MessageAdded};
use crate::cdp::network::{self, GetRequestPostData, GetResponseBody, PostData, ResponseBody};
use crate::cdp::page::{
    self, AddScriptToEvaluateOnNewDocument, DialogKind, FrameNavigated, HandleJavaScriptDialog,
    JavascriptDialogOpening,
};
use crate::cdp::runtime::{self, ExceptionThrown, RunIfWaitingForDebugger};
use crate::cdp::target::{AttachedToTarget, SetAutoAttach};
use crate::cdp::{SessionId, TargetId};
use crate::{CdpError, Connection, Event, PageSession, StreamEnd};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::watch;

pub use store::{
    Console, Document, Entry, Failure, Frame, Level, Network, Origin, Place, Request, RequestId,
    Source, CONSOLE_BYTES, NETWORK_BYTES, TEXT_BYTES,
};
use store::{Report, Store};

mod store;

/// How many bytes of response bodies the browser keeps for a tab's
/// documents, in all and for one response, for [`TabCapture::response_body`].
const BODIES_BYTES: u64 = 4 * 1024 * 1024;
const BODY_BYTES: u64 = 1024 * 1024;

/// How many messages and exceptions the browser keeps of a document for
/// [`TabCapture::stacks`]: it replayed the last 1,000 of 5,000
/// (chrome-headless-shell 158).
pub const REPLAY_LIMIT: usize = 1000;

const PAGE_SCRIPT: &str = include_str!("capture/page_script.js");

/// Hides the secrets in a text that is about to be cut, since a cut one may
/// no longer look like one.
pub type Redact = fn(&str) -> String;

/// The capture of every tab of one browser.
#[derive(Clone)]
pub struct Capture {
    tabs: Arc<watch::Sender<HashMap<TargetId, TabCapture>>>,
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

    /// The capture of tab `target`, if it has one.
    pub fn tab(&self, target: &TargetId) -> Option<TabCapture> {
        self.tabs.borrow().get(target).cloned()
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
                continue;
            };
            sessions.retain(|_, tab| !tab.is_closed());
            let session = connection.session(&attached.target_info.target_id, &attached.session_id);
            let parent = event.session().and_then(|parent| sessions.get(parent));
            let (tab, origin) = match parent {
                Some(tab) => (tab.clone(), Origin::of(&attached.target_info)),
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
            run_immediately: true,
        };
        let network = network::Enable {
            max_total_buffer_size: BODIES_BYTES,
            max_resource_buffer_size: BODY_BYTES,
        };
        let _ = tokio::join!(
            session.call(&page::Enable {}),
            session.call(&network),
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
        let mut last_report = None;
        loop {
            match events.recv().await {
                Ok(event) => {
                    if let Some(Ok(dialog)) = event.parse::<JavascriptDialogOpening>() {
                        // With `Page` on, a dialog waits for an answer, and a
                        // popup may have no `Tab` yet to give one. Both
                        // answer alike, so either may come first.
                        let session = session.clone();
                        let accept = dialog.kind == DialogKind::Beforeunload;
                        tokio::spawn(async move {
                            let _ = session.call(&HandleJavaScriptDialog { accept }).await;
                        });
                        continue;
                    }
                    let mut held = tab.lock();
                    if let Some(Ok(message)) = event.parse::<MessageAdded>() {
                        match message.message.text.strip_prefix(&marker) {
                            Some(report) => {
                                if let Some(report) = Report::parse(report, &mut last_report) {
                                    held.store.exception(report, &origin);
                                }
                            }
                            None => held.store.message(message.message, &origin),
                        }
                    } else if let Some(Ok(entry)) = event.parse::<EntryAdded>() {
                        held.store.browser_entry(entry.entry, &origin);
                    } else if let Some(Ok(navigated)) = event.parse::<FrameNavigated>() {
                        if origin == Origin::Page && navigated.frame.parent_id.is_none() {
                            held.store
                                .navigated(navigated.frame.url, navigated.frame.loader_id);
                        }
                    } else {
                        held.store.network_event(&event, &session, &origin);
                    }
                }
                Err(StreamEnd::Lagged) => {
                    events = session.events();
                    tab.lock().store.lagged();
                }
                Err(StreamEnd::Closed) => break,
            }
        }
        let mut held = tab.lock();
        held.sessions
            .retain(|open| open.session_id() != session.session_id());
        if origin == Origin::Page {
            held.closed = true;
            drop(held);
            self.tabs.send_modify(|tabs| {
                tabs.remove(&target);
            });
        }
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
}

#[derive(Debug)]
struct Held {
    store: Store,
    /// The live sessions of the tab, its frames and its workers.
    sessions: Vec<PageSession>,
    closed: bool,
}

impl TabCapture {
    fn new(redact: Redact) -> Self {
        Self {
            held: Arc::new(Mutex::new(Held {
                store: Store::new(redact),
                sessions: Vec::new(),
                closed: false,
            })),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_closed(&self) -> bool {
        self.lock().closed
    }

    /// What the tab logged after `after`, a number an earlier read gave.
    pub fn console(&self, after: u64) -> Console {
        self.lock().store.console(after)
    }

    /// The tab's requests that began, or changed, after `after`.
    pub fn network(&self, after: u64) -> Network {
        self.lock().store.network(after)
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
    /// shows now, with their stacks, and how many messages and exceptions
    /// the browser replayed for the fullest of them: at [`REPLAY_LIMIT`],
    /// older ones are gone.
    ///
    /// The page can notice this read, since it turns `Runtime` on; it is off
    /// again once this returns, fails or is dropped.
    pub async fn stacks(&self) -> Result<(Vec<ExceptionThrown>, usize), CdpError> {
        let sessions = self.lock().sessions.clone();
        let mut thrown = Vec::new();
        let mut fullest = 0;
        for session in sessions {
            let mut events = session.events();
            let on = RuntimeOn(Some(session.clone()));
            let enabled = session.call(&runtime::Enable {}).await;
            let disabled = on.off().await;
            match enabled.and(disabled) {
                Ok(()) => {}
                // A frame or worker that went away meanwhile.
                Err(CdpError::Detached { .. }) => continue,
                Err(error) => return Err(error),
            }
            let mut replayed = 0;
            // All it replays came before the answer to `disable`.
            while let Some(event) = events.queued() {
                if let Some(Ok(exception)) = event.parse::<ExceptionThrown>() {
                    replayed += 1;
                    thrown.push(exception);
                } else if event.method == "Runtime.consoleAPICalled" {
                    replayed += 1;
                }
            }
            fullest = fullest.max(replayed);
        }
        thrown.sort_by(|a, b| a.timestamp.total_cmp(&b.timestamp));
        Ok((thrown, fullest))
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
