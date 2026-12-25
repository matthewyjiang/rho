//! One tab: opened at a viewport it keeps until resized, it loads pages and
//! waits until each is ready to read.
//!
//! A page is ready at its `load` event or once its network is almost idle
//! (no more than two requests open for 500 ms), whichever comes first, so a
//! page that keeps loading ads or a stream does not hold the caller until
//! its limit.
//!
//! One that is neither, because something it asked for never answers, may
//! still be readable: [`early`] says when a wait for it ends all the same, its
//! loading left to go on. [`Tab::take_still_loading`] then says what for.

use crate::capture::UnderWay;
use crate::cdp::emulation::SetDeviceMetricsOverride;
use crate::cdp::page::{
    self, DialogKind, FrameStartedLoading, FrameStoppedLoading, GetFrameTree, GetNavigationHistory,
    HandleJavaScriptDialog, JavascriptDialogOpening, LifecycleEvent, NavigateToHistoryEntry,
    NavigatedWithinDocument, SetLifecycleEventsEnabled, StopLoading,
};
use crate::cdp::target::{CloseTarget, CreateTarget, GetTargetInfo, TargetInfo};
use crate::cdp::{BrowserContextId, FrameId, TargetId};
use crate::{CdpError, Connection, Event, EventStream, PageSession, StreamEnd};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

mod early;
mod still_loading;

use still_loading::Noted;
pub use still_loading::StillLoading;

/// A tab's size in CSS pixels, whatever the browser's window size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Viewport {
    pub width: u32,
    pub height: u32,
}

/// A move through a tab's history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Back,
    Forward,
    Reload,
}

/// Why a page did not become ready.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LoadError {
    #[error(transparent)]
    Cdp(#[from] CdpError),
    /// Chrome could not load the page, such as for
    /// `net::ERR_NAME_NOT_RESOLVED`. The tab shows Chrome's error page.
    #[error("the page failed to load: {0}")]
    Failed(String),
    /// The address is a download, which the browser saves or refuses as its
    /// context says. The tab stays on the page it showed.
    #[error("the address is a download, not a page")]
    Download,
    /// The page was still loading at the caller's limit. Its loading was
    /// stopped, so the tab answers other commands again; it shows what it
    /// had drawn by then.
    #[error("the page did not finish loading within {} s", .0.as_secs())]
    TimedOut(Duration),
    /// There is no earlier page to go back to, or later one to go forward
    /// to.
    #[error("there is no page to go {} to in this tab's history", direction(*.0))]
    NoHistory(Step),
    /// The tab closed, or the browser exited, while the page loaded.
    #[error("the tab closed while the page loaded")]
    Closed,
}

fn direction(step: Step) -> &'static str {
    match step {
        Step::Back => "back",
        Step::Forward => "forward",
        Step::Reload => "reload",
    }
}

/// An open tab, attached.
#[derive(Debug, Clone)]
pub struct Tab {
    connection: Connection,
    page: PageSession,
    frame: FrameId,
    /// Dialogs the page opened, and the tab answered, since the last
    /// [`Tab::take_dialogs`].
    dialogs: Arc<Mutex<Dialogs>>,
    /// What the page still waited for when the latest wait for one ended.
    still_loading: Arc<Mutex<Option<StillLoading>>>,
}

/// How many answered dialogs a tab keeps until they are taken; it counts
/// the rest. A tripwire for a page that opens one after another in a loop,
/// which would otherwise grow the list without end.
pub const DIALOGS_KEPT: usize = 10;

/// The dialogs a page opened, each already answered.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Dialogs {
    /// The first [`DIALOGS_KEPT`] of them.
    pub kept: Vec<JavascriptDialogOpening>,
    /// How many more there were.
    pub dropped: usize,
}

impl Dialogs {
    fn push(&mut self, dialog: JavascriptDialogOpening) {
        if self.kept.len() < DIALOGS_KEPT {
            self.kept.push(dialog);
        } else {
            self.dropped += 1;
        }
    }

    pub fn is_empty(&self) -> bool {
        self.kept.is_empty()
    }
}

impl Tab {
    /// Opens a blank tab in `context` that renders at `viewport`.
    pub async fn open(
        connection: &Connection,
        context: &BrowserContextId,
        viewport: Viewport,
    ) -> Result<Self, CdpError> {
        let created = connection
            .call(&CreateTarget {
                url: "about:blank".to_owned(),
                browser_context_id: Some(context.clone()),
            })
            .await?;
        match Self::adopt(connection, &created.target_id, viewport).await {
            Ok(tab) => Ok(tab),
            Err(error) => {
                // Best effort: the error says what went wrong either way.
                let _ = connection
                    .call(&CloseTarget {
                        target_id: created.target_id,
                    })
                    .await;
                Err(error)
            }
        }
    }

    /// Takes over the page `target`, which the browser already has, such
    /// as a tab a page opened, and renders it at `viewport`. A page it is
    /// loading goes on loading.
    pub async fn adopt(
        connection: &Connection,
        target: &TargetId,
        viewport: Viewport,
    ) -> Result<Self, CdpError> {
        let page = connection.attach(target).await?;
        let dialogs = Arc::default();
        answer_dialogs(page.clone(), Arc::clone(&dialogs));
        page.call(&page::Enable {}).await?;
        page.call(&SetLifecycleEventsEnabled { enabled: true })
            .await?;
        render_at(&page, viewport).await?;
        let frame = page
            .call(&GetFrameTree {})
            .await?
            .frame_tree
            .0
            .swap_remove(0)
            .id;
        // The page answered, so a dialog that opened before `Page` was on
        // here is closed, and this tab hears of every later one.
        if let Some(capture) = connection.capture_cell().get() {
            capture.leave_dialogs(target);
        }
        Ok(Self {
            connection: connection.clone(),
            page,
            frame,
            dialogs,
            still_loading: Arc::default(),
        })
    }

    /// Renders the tab at `viewport` from now on: the page lays itself out
    /// again, as for a window resized to it.
    pub async fn resize(&self, viewport: Viewport) -> Result<(), CdpError> {
        render_at(&self.page, viewport).await
    }

    /// The tab's session, for calls this type does not wrap.
    pub fn page(&self) -> &PageSession {
        &self.page
    }

    /// The frames that Chrome runs apart from the frame around them, each with
    /// that frame and its own session, or `None` if capture does not cover
    /// the tab, so that there may be some.
    pub(crate) fn isolated_frames(&self) -> Option<Vec<(FrameId, PageSession)>> {
        self.connection
            .capture_cell()
            .get()
            .and_then(|capture| capture.tab(self.page.target_id()))
            .map(|capture| capture.isolated_frames())
    }

    /// The tab's main frame.
    pub fn frame(&self) -> &FrameId {
        &self.frame
    }

    /// Loads `url` and waits until the page is ready, or can be read while it
    /// [goes on loading](Tab::take_still_loading), for at most `limit`
    /// in all: `Page.navigate` itself answers only once the server does. A
    /// move within the current document, such as to an anchor, is ready at
    /// once.
    pub async fn load(&self, url: &str, limit: Duration) -> Result<(), LoadError> {
        let noted = Noted::default();
        self.within(limit, &noted, async {
            let events = self.page.events();
            let navigated = self
                .page
                .call(&page::Navigate {
                    url: url.to_owned(),
                })
                .await?;
            if navigated.is_download {
                return Err(LoadError::Download);
            }
            if let Some(error) = navigated.error_text {
                return Err(LoadError::Failed(error));
            }
            match navigated.loader_id {
                Some(loader) => self
                    .settle(events, Ready::of(loader), &noted)
                    .await
                    .map(drop),
                None => Ok(()),
            }
        })
        .await
    }

    /// Takes `step` and waits until the page it lands on is ready, for at
    /// most `limit` in all.
    pub async fn go(&self, step: Step, limit: Duration) -> Result<(), LoadError> {
        let noted = Noted::default();
        self.within(limit, &noted, self.step(step, &noted)).await
    }

    async fn step(&self, step: Step, noted: &Noted) -> Result<(), LoadError> {
        let events = self.page.events();
        match step {
            Step::Reload => {
                self.page.call(&page::Reload {}).await?;
            }
            Step::Back | Step::Forward => {
                let history = self.page.call(&GetNavigationHistory {}).await?;
                let index = match step {
                    Step::Back => history.current_index.checked_sub(1),
                    Step::Forward | Step::Reload => history.current_index.checked_add(1),
                };
                let entry = index
                    .and_then(|index| history.entries.get(index))
                    .ok_or(LoadError::NoHistory(step))?;
                self.page
                    .call(&NavigateToHistoryEntry { entry_id: entry.id })
                    .await?;
            }
        }
        self.settle(events, Ready::next_document(), noted)
            .await
            .map(drop)
    }

    /// `load`, or [`LoadError::TimedOut`] once `limit` passes. A load
    /// that times out, or whose caller gives up on it, is stopped: a
    /// navigation still waiting for its server holds up the page's other
    /// commands.
    async fn within<T>(
        &self,
        limit: Duration,
        noted: &Noted,
        load: impl std::future::Future<Output = Result<T, LoadError>>,
    ) -> Result<T, LoadError> {
        let mut unfinished = StopOnDrop(Some(self.page.clone()));
        let loaded = tokio::time::timeout(limit, load).await;
        let page = unfinished.0.take().expect("set above");
        self.set_still_loading(noted.take());
        match loaded {
            Ok(loaded) => loaded,
            Err(_) => {
                stop_loading(&page).await;
                Err(LoadError::TimedOut(limit))
            }
        }
    }

    /// Waits on `events` until `ready` is reached, or for a started
    /// navigation, until it stops with no new document. Ends early on a page
    /// that is still loading but can be read.
    async fn settle(
        &self,
        mut events: EventStream,
        mut ready: Ready,
        noted: &Noted,
    ) -> Result<Effect, LoadError> {
        let loader = loop {
            if let Some(loader) = ready.loader() {
                break loader.to_owned();
            }
            if let Some(effect) = self.next(&mut events, &mut ready).await? {
                return Ok(effect);
            }
        };
        let readable = still_loading::readable(self, &loader, noted);
        tokio::pin!(readable);
        loop {
            tokio::select! {
                biased;
                ended = self.next(&mut events, &mut ready) => {
                    if let Some(effect) = ended? {
                        noted.set(None);
                        return Ok(effect);
                    }
                }
                () = &mut readable => return Ok(Effect::Navigated),
            }
        }
    }

    /// How the wait for `ready` ends at the next of `events`, if it does.
    async fn next(
        &self,
        events: &mut EventStream,
        ready: &mut Ready,
    ) -> Result<Option<Effect>, LoadError> {
        match events.recv().await {
            Ok(event) => Ok(ready.ends(&event, &self.frame)),
            // The page sent thousands of events since the load began, so it is
            // well under way; waiting longer could only end at the limit.
            Err(StreamEnd::Lagged) => Ok(Some(Effect::Navigated)),
            Err(StreamEnd::Closed) => Err(LoadError::Closed),
        }
    }

    /// What the page waits for, if the tab is captured.
    fn under_way(&self) -> Option<UnderWay> {
        let capture = self.connection.capture_cell().get()?;
        Some(capture.tab(self.page.target_id())?.under_way())
    }

    fn set_still_loading(&self, to: Option<StillLoading>) {
        *self
            .still_loading
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = to;
    }

    /// What the page still waited for when the latest wait for one ended, by
    /// [`Tab::load`], [`Tab::go`] or [`Watch::settle`]: early, as it could be
    /// read, or at its limit. `None` if the page was ready, or sent events
    /// faster than they were read, if none was waited for, or on a second call.
    pub fn take_still_loading(&self) -> Option<StillLoading> {
        self.still_loading
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// Starts watching for a navigation an input sets off, such as a click
    /// on a link. Call it before sending the input, then wait with
    /// [`Watch::settle`].
    pub fn watch(&self) -> Watch {
        self.set_still_loading(None);
        Watch {
            events: self.page.events(),
            tab: self.clone(),
        }
    }

    /// The dialogs the page opened since the last call, each already
    /// answered.
    pub fn take_dialogs(&self) -> Dialogs {
        std::mem::take(&mut *self.dialogs.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// The tab's current title and URL.
    pub async fn info(&self) -> Result<TargetInfo, CdpError> {
        Ok(self
            .connection
            .call(&GetTargetInfo {
                target_id: self.page.target_id().clone(),
            })
            .await?
            .target_info)
    }

    /// Closes the tab.
    pub async fn close(&self) -> Result<(), CdpError> {
        self.connection
            .call(&CloseTarget {
                target_id: self.page.target_id().clone(),
            })
            .await
            .map(|_| ())
    }
}

/// Renders `page` at `viewport`, whatever its window's size, one CSS pixel
/// to a device pixel. A higher scale factor would not sharpen a watch's
/// frames: a screencast at 2 and 3 drew JPEGs the same size as at 1
/// (chrome-headless-shell 158).
async fn render_at(page: &PageSession, viewport: Viewport) -> Result<(), CdpError> {
    page.call(&SetDeviceMetricsOverride {
        width: viewport.width,
        height: viewport.height,
        device_scale_factor: 1.0,
        mobile: false,
    })
    .await
    .map(drop)
}

/// What an input, such as a click or a key, did to its tab's page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// The page stayed where it was.
    Stayed,
    /// The tab started a navigation that ended with no new document, as one
    /// that becomes a download does, so the page stayed where it was.
    Stopped,
    /// The tab navigated, within its document or to a new one, which is
    /// ready to read, if maybe [still loading](Tab::take_still_loading).
    Navigated,
}

/// A watch for the navigation an input may set off, from [`Tab::watch`].
#[derive(Debug)]
pub struct Watch {
    tab: Tab,
    events: EventStream,
}

impl Watch {
    /// Waits for the input sent since [`Tab::watch`] to take effect: until
    /// `drawn` resolves, which the caller makes resolve once the page has
    /// drawn a frame or two since the input, unless the tab starts a
    /// navigation first. Then it waits until the page it leads to is ready,
    /// as [`Tab::load`] does, for at most `limit`. A navigation that ends
    /// with no new document, such as one that became a download, leaves the
    /// page where it was.
    ///
    /// A navigation the page starts later, such as from a timer, is not
    /// waited for. One that starts at once may hold `drawn` up, as a page
    /// waiting for its next document may stop drawing.
    pub async fn settle(
        mut self,
        drawn: impl std::future::Future<Output = ()>,
        limit: Duration,
    ) -> Result<Effect, LoadError> {
        let frame = self.tab.frame.clone();
        tokio::pin!(drawn);
        loop {
            tokio::select! {
                // Events first: one that came before `drawn` resolved is
                // already queued when it does.
                biased;
                event = self.events.recv() => match event {
                    Ok(event) => {
                        if let Some(Ok(started)) = event.parse::<FrameStartedLoading>() {
                            if started.frame_id == frame {
                                break;
                            }
                        }
                    }
                    // Thousands of events since the input: whatever it set
                    // off is well under way.
                    Err(StreamEnd::Lagged) => return Ok(Effect::Navigated),
                    Err(StreamEnd::Closed) => return Err(LoadError::Closed),
                },
                () = &mut drawn => return Ok(Effect::Stayed),
            }
        }
        let tab = self.tab;
        let noted = Noted::default();
        tab.within(
            limit,
            &noted,
            tab.settle(self.events, Ready::started(), &noted),
        )
        .await
    }
}

/// The lifecycle events at which a page is ready to read.
const READY_AT: [&str; 2] = ["load", "networkAlmostIdle"];

/// Which document a wait is for, and what it has seen of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Ready {
    /// The document of this loader, from a navigation that named it.
    Loader(String),
    /// Whatever the frame does next: a new document, whose loader its
    /// `init` event names, or a move within the current one.
    NextDocument { loader: Option<String> },
    /// As [`Ready::NextDocument`], for a navigation the frame has started,
    /// which may yet stop with no new document, as a download does.
    Started { loader: Option<String> },
}

impl Ready {
    pub(crate) fn of(loader: String) -> Self {
        Self::Loader(loader)
    }

    pub(crate) fn next_document() -> Self {
        Self::NextDocument { loader: None }
    }

    pub(crate) fn started() -> Self {
        Self::Started { loader: None }
    }

    /// The loader of the document this waits for, once that has begun.
    fn loader(&self) -> Option<&str> {
        match self {
            Self::Loader(loader) => Some(loader),
            Self::NextDocument { loader } | Self::Started { loader } => loader.as_deref(),
        }
    }

    /// How the wait ends at `event`, if it does: at the page being ready,
    /// or, for a started navigation, at `frame` stopping loading before a
    /// new document began. A back, forward or reload may stop loading the
    /// document it leaves first, so it waits on.
    pub(crate) fn ends(&mut self, event: &Event, frame: &FrameId) -> Option<Effect> {
        if self.reached(event, frame) {
            return Some(Effect::Navigated);
        }
        let stopped = matches!(self, Self::Started { loader: None })
            && event
                .parse::<FrameStoppedLoading>()
                .and_then(Result::ok)
                .is_some_and(|stopped| stopped.frame_id == *frame);
        stopped.then_some(Effect::Stopped)
    }

    /// Whether `event` makes `frame`'s page ready. Events of other frames,
    /// and of the document the frame is leaving, do not.
    fn reached(&mut self, event: &Event, frame: &FrameId) -> bool {
        if let Some(Ok(moved)) = event.parse::<NavigatedWithinDocument>() {
            return moved.frame_id == *frame && self.loader().is_none();
        }
        let Some(Ok(step)) = event.parse::<LifecycleEvent>() else {
            return false;
        };
        if step.frame_id != *frame {
            return false;
        }
        match self {
            Self::Loader(loader)
            | Self::NextDocument {
                loader: Some(loader),
            }
            | Self::Started {
                loader: Some(loader),
            } => *loader == step.loader_id && READY_AT.contains(&step.name.as_str()),
            Self::NextDocument { loader } | Self::Started { loader } => {
                if step.name == "init" {
                    *loader = Some(step.loader_id);
                }
                false
            }
        }
    }
}

/// How long stopping a load may take. `Page.stopLoading` answered within
/// 2 ms while a navigation waited on a silent server; a page too busy to
/// answer in 500 times that is left as it is.
const STOP_LIMIT: Duration = Duration::from_secs(1);

async fn stop_loading(page: &PageSession) {
    let _ = tokio::time::timeout(STOP_LIMIT, page.call(&StopLoading {})).await;
}

/// Stops the page's load when dropped holding it, as when the caller of
/// [`Tab::load`] gives up before the load ends.
struct StopOnDrop(Option<PageSession>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        let Some(page) = self.0.take() else {
            return;
        };
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move { stop_loading(&page).await });
        }
    }
}

/// Answers each dialog `page` opens, for as long as the tab is open, and
/// records it in `dialogs`. An open dialog stops the page answering every
/// other command, so nothing could read it. A leave-page prompt is accepted,
/// so the navigation that raised it goes ahead; any other dialog is
/// dismissed, as Cancel would.
fn answer_dialogs(page: PageSession, dialogs: Arc<Mutex<Dialogs>>) {
    let mut events = page.events();
    tokio::spawn(async move {
        loop {
            match events.recv().await {
                Ok(event) => {
                    let Some(Ok(dialog)) = event.parse::<JavascriptDialogOpening>() else {
                        continue;
                    };
                    let accept = dialog.kind == DialogKind::Beforeunload;
                    // Recorded before it is answered, so a load the dialog
                    // held up never finishes before its record is there.
                    dialogs
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(dialog);
                    // A tab that closed meanwhile has no dialog to answer.
                    let _ = page.call(&HandleJavaScriptDialog { accept }).await;
                }
                // A stream that fell behind is cut off; a dialog among the
                // events it missed is left open.
                Err(StreamEnd::Lagged) => events = page.events(),
                Err(StreamEnd::Closed) => return,
            }
        }
    });
}

#[cfg(test)]
#[path = "tab_tests.rs"]
mod tests;
