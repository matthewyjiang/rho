//! What each tab logs and requests, from the moment it opens.
//!
//! The browser attaches a session of capture's own to every tab as it opens,
//! a popup too, and pauses the tab until capture listens. A session of its
//! own keeps a chatty page's events off the stream [`Tab`](crate::tab::Tab)
//! waits on for a load. The tab's cross-site frames and workers are captured
//! the same way, from the tab's session.
//!
//! The browser doesn't pause one kind of frame, a sandboxed `srcdoc` one that
//! moves to its own process. The requests it sent before capture listened, and
//! the exceptions of its first document, are missed. Its console is not.
//!
//! A page can tell when `Runtime.enable` is on, so capture leaves it off:
//! `Console` and `Log` give the messages, and [`page_script.js`](self) the
//! exceptions, without stacks. [`TabCapture::stacks`] turns it on for one
//! read.

use crate::cdp::log::EnableConsole;
use crate::cdp::network::{self, GetRequestPostData, GetResponseBody, PostData, ResponseBody};
use crate::cdp::page::{
    self, AddScriptToEvaluateOnNewDocument, DialogKind, FrameNavigated, HandleJavaScriptDialog,
    JavascriptDialogOpening,
};
use crate::cdp::runtime::{self, ExceptionThrown, RunIfWaitingForDebugger};
use crate::cdp::target::{AttachedToTarget, SetAutoAttach};
use crate::cdp::{FrameId, SessionId, TargetId};
use crate::connection::Answered;
use crate::{CdpError, Connection, Event, PageSession, StreamEnd};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, Once, PoisonError};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::watch;
use tokio::task::{JoinError, JoinSet};

use console::Report;
pub use console::{Console, Entry, Level, Place, Source, CONSOLE_BYTES};
use isolation::PageSite;
pub use requests::{
    Failure, Frame, Gap, Header, Network, Request, RequestId, NETWORK_BYTES, SOCKET_BYTES,
};
pub use restart::{RESTART_AFTER, RESTART_AT_LATEST};
use store::Store;
pub use store::{redacted_for, whole_words, Document, Lost, Origin, Redacted, TEXT_BYTES};
pub(crate) use under_way::UnderWay;
pub use under_way::{OpenRequest, Resource};

mod console;
mod isolation;
mod requests;
mod restart;
mod store;
mod under_way;

/// How many bytes of response bodies the browser keeps for a tab's
/// documents, in all and for one response, for [`TabCapture::response_body`].
/// After 2,000 answers of 2 KB, which fill it, a tab's renderer held 8 MB more
/// than with no buffer (chrome-headless-shell 158, one run).
const BODIES_BYTES: u64 = 4 * 1024 * 1024;
pub const BODY_BYTES: u64 = 1024 * 1024;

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
    /// The tab each live session belongs to, for its frames and workers.
    sessions: Arc<Mutex<HashMap<SessionId, TabCapture>>>,
    /// The tabs whose dialogs a [`Tab`](crate::tab::Tab) answers.
    answered: Arc<Mutex<HashSet<TargetId>>>,
    /// The warning that the browser does not keep sites apart.
    shares_warned: Arc<Once>,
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
            sessions: Arc::default(),
            answered: Arc::default(),
            shares_warned: Arc::new(Once::new()),
        };
        // Only so that a page whose process died can be told of with a reason.
        if let Err(error) = connection.tell_crashes().await {
            tracing::warn!(%error, "the browser will not say how a page's process died");
        }
        let attached = connection.attached_targets();
        tokio::spawn(capture.clone().run(connection.clone(), attached, redact));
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

    fn sessions(&self) -> MutexGuard<'_, HashMap<SessionId, TabCapture>> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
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

    /// Takes on each target the browser attaches to, and lets it go.
    async fn run(
        self,
        connection: Connection,
        mut targets: UnboundedReceiver<Event>,
        redact: Redact,
    ) {
        while let Some(event) = targets.recv().await {
            let Some(Ok(attached)) = event.parse::<AttachedToTarget>() else {
                tracing::warn!("could not read which target the browser attached to");
                // Let go uncaptured, rather than left to hold up its opener.
                if let Some(session) = event.params["sessionId"].as_str() {
                    let session = connection.session(&"".into(), &session.into());
                    tokio::spawn(async move { session.call(&RunIfWaitingForDebugger {}).await });
                }
                continue;
            };
            let session = connection.session(&attached.target_info.target_id, &attached.session_id);
            let parent = event
                .session()
                .and_then(|parent| self.sessions().get(parent).cloned());
            let (tab, origin) = match parent {
                Some(tab) => (tab, Origin::of(&attached.target_info, redact)),
                None => (TabCapture::new(redact), Origin::Page),
            };
            self.sessions().insert(attached.session_id, tab.clone());
            let target = attached.target_info;
            tab.lock().sessions.push(Attached {
                session: session.clone(),
                // A worker may name the frame that started it.
                parent_frame: target.parent_frame_id.filter(|_| target.kind == "iframe"),
            });
            tokio::spawn(self.clone().listen(session, tab, origin));
        }
    }

    /// Captures `session` until it ends.
    async fn listen(self, session: PageSession, tab: TabCapture, origin: Origin) {
        let mut events = session.events();
        let marker = marker();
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
            page_site: PageSite::default(),
            restart: Restart::None,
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
                    listener.restart_ended(restarted, events.waiting());
                }
            }
            if restarting.is_empty() && listener.wants_restart() {
                listener.restart = Restart::Sent;
                restarting.spawn(restart_network(session.clone()));
            }
        }
        self.sessions().remove(session.session_id());
        let mut held = tab.lock();
        held.sessions
            .retain(|open| open.session.session_id() != session.session_id());
        held.store.requests.target_gone(&session);
        drop(held);
        if origin == Origin::Page {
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
/// as little as can be between them. The session's events get the answer in
/// its place, which tells the requests before the restart from those after.
async fn restart_network(session: PageSession) -> Result<(), CdpError> {
    let (_, enabled) = tokio::join!(
        session.call(&network::Disable {}),
        session.call_among_events(&NETWORK),
    );
    match enabled {
        // Tried once more, as nothing else would turn it on.
        Err(CdpError::Protocol { .. }) => session.call(&NETWORK).await.map(drop),
        other => other.map(drop),
    }
}

/// Where a session's restart is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Restart {
    None,
    /// Its answer is to come among the events.
    Sent,
    /// Its answer came, and is still among the events not read.
    Answered,
    /// Events were lost since it was sent, maybe the answer too.
    SentThenLagged,
    /// As that, and it is answered: if not lost, the answer is among this
    /// many events.
    AnsweredWithin(usize),
}

/// Stores what one session of a tab says.
struct Listener {
    capture: Capture,
    session: PageSession,
    tab: TabCapture,
    origin: Origin,
    marker: String,
    last_report: Option<Report>,
    page_site: PageSite,
    restart: Restart,
}

impl Listener {
    fn take(&mut self, event: &Event) {
        self.store(event);
        if let Restart::AnsweredWithin(waiting) = &mut self.restart {
            *waiting -= 1;
            if *waiting == 0 {
                self.restarted();
            }
        }
    }

    fn store(&mut self, event: &Event) {
        if let Some(Ok(dialog)) = event.parse::<JavascriptDialogOpening>() {
            let accept = dialog.kind == DialogKind::Beforeunload;
            self.capture.answer_dialog(&self.session, accept);
            return;
        }
        if Answered::is(event) {
            self.restarted();
            return;
        }
        if self.origin == Origin::Page {
            self.warn_if_shared(event);
        }
        self.tab.lock().store.event(
            event,
            &self.session,
            &mut self.origin,
            &self.marker,
            &mut self.last_report,
        );
    }

    /// Warns once per browser when a frame from another site runs in the
    /// page's process: with site isolation, one never comes from the page's
    /// session.
    fn warn_if_shared(&mut self, event: &Event) {
        let Some(Ok(FrameNavigated { frame })) = event.parse() else {
            return;
        };
        if self.page_site.shares_with(&frame) {
            self.capture.shares_warned.call_once(|| {
                tracing::warn!("the browser runs without site isolation: a frame from another site shares the process of the page around it");
            });
        }
    }

    fn lagged(&mut self) {
        self.page_site.lost();
        match self.restart {
            Restart::None | Restart::SentThenLagged => {}
            Restart::Sent => self.restart = Restart::SentThenLagged,
            // Every event before the lag was read, so the answer was lost.
            Restart::Answered | Restart::AnsweredWithin(_) => self.restarted(),
        }
        self.tab.lock().store.lagged(&self.session);
        // A dialog may be among what was lost.
        self.capture.answer_dialog(&self.session, /*accept*/ false);
    }

    fn wants_restart(&self) -> bool {
        let store = &self.tab.lock().store;
        self.restart == Restart::None && store.requests.is_restart_due(&self.session)
    }

    /// Every event from here on came after the restart.
    fn restarted(&mut self) {
        if self.restart != Restart::None {
            self.restart = Restart::None;
            self.tab.lock().store.requests.restarted(&self.session);
        }
    }

    /// The restart is answered, with `waiting` events not read yet.
    fn restart_ended(&mut self, result: Result<Result<(), CdpError>, JoinError>, waiting: usize) {
        match self.restart {
            Restart::None | Restart::Answered | Restart::AnsweredWithin(_) => {}
            Restart::Sent => self.restart = Restart::Answered,
            Restart::SentThenLagged if waiting == 0 => self.restarted(),
            Restart::SentThenLagged => self.restart = Restart::AnsweredWithin(waiting),
        }
        let error = match result {
            // Without its session there is nothing to turn on.
            Ok(Ok(()) | Err(CdpError::Detached { .. } | CdpError::Closed { .. })) => return,
            Ok(Err(error)) => error.to_string(),
            Err(error) => error.to_string(),
        };
        tracing::warn!(%error, "could not turn a tab's network capture back on");
        self.tab.lock().store.requests.stopped(&self.origin);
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
    sessions: Vec<Attached>,
}

#[derive(Debug)]
struct Attached {
    session: PageSession,
    /// The frame around it, for a frame.
    parent_frame: Option<FrameId>,
}

impl TabCapture {
    fn new(redact: Redact) -> Self {
        Self {
            held: Arc::new(Mutex::new(Held {
                store: Store::new(redact),
                sessions: Vec::new(),
            })),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The tab's frames with sessions of their own, each with the frame around
    /// it.
    pub(crate) fn isolated_frames(&self) -> Vec<(FrameId, PageSession)> {
        let held = self.lock();
        let mut seen = HashSet::new();
        // One that moves to another process has two for a moment, the newer
        // one last.
        let newest = held.sessions.iter().rev().filter_map(|attached| {
            let parent = attached.parent_frame.clone()?;
            seen.insert(attached.session.target_id())
                .then(|| (parent, attached.session.clone()))
        });
        newest.collect()
    }

    /// What the tab logged after `after`, a number an earlier read gave.
    pub fn console(&self, after: u64) -> Console {
        self.lock().store.console(after)
    }

    /// The tab's requests that began, or changed, after `after`.
    pub fn network(&self, after: u64) -> Network {
        self.lock().store.network(after)
    }

    /// What its page waits for now.
    pub(crate) fn under_way(&self) -> UnderWay {
        self.lock().store.under_way()
    }

    /// Why the document `loader` was to load did not come, such as
    /// `net::ERR_CONNECTION_REFUSED`, if it was seen to fail.
    pub(crate) fn document_failure(&self, loader: &str) -> Option<String> {
        self.lock().store.document_failure(loader)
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
            let sessions: Vec<PageSession> = held
                .sessions
                .iter()
                .map(|attached| attached.session.clone())
                .collect();
            (sessions, held.store.redact())
        };
        let mut stacks = Stacks::default();
        for session in sessions {
            match stacks.read(&session, redact).await {
                // A frame or worker that went away meanwhile, or whose process
                // died.
                Ok(()) | Err(CdpError::Detached { .. } | CdpError::Crashed { .. }) => {}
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
            let mut thrown = details.exception.as_mut();
            if let Some(thrown) = &mut thrown {
                // A string that was thrown, of any length. Its message has it.
                thrown.value = None;
            }
            let description = thrown.and_then(|value| value.description.as_mut());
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
