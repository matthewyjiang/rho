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
//! loading left to go on. A page may also send the tab on to another, and
//! [`journey`] says when a wait goes along. [`Tab::take_unfinished`] says what
//! the wait left open.

use crate::capture::{TabCapture, UnderWay};
use crate::cdp::emulation::SetDeviceMetricsOverride;
use crate::cdp::page::{
    self, DialogKind, FrameStartedLoading, FrameStartedNavigating, GetFrameTree,
    GetNavigationHistory, HandleJavaScriptDialog, JavascriptDialogOpening, NavigateToHistoryEntry,
    SetLifecycleEventsEnabled, StopLoading,
};
use crate::cdp::runtime::Evaluate;
use crate::cdp::target::{
    CloseTarget, CreateTarget, GetTargetInfo, InspectorTargetCrashed, TargetInfo,
};
use crate::cdp::{BrowserContextId, EventKind, FrameId, TargetId};
use crate::{CdpError, Connection, EventStream, PageSession, StreamEnd};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

mod early;
mod journey;
mod still_loading;

use journey::{Ended, First, Goal, Journey, Stage, MOST_PAGES};
use still_loading::Noted;
pub use still_loading::{StillLoading, Unfinished};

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
    /// The page at `from` sent the tab on to `to`, which did not load, so the
    /// tab shows an error page.
    #[error("{from} went on to {to}, which did not load")]
    NextFailed {
        from: String,
        to: String,
        /// Such as `net::ERR_BLOCKED_BY_CLIENT`, if the tab is captured.
        reason: Option<String>,
    },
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
    /// The page's process died. [`PageSession::crash`] says how.
    #[error("the page's process died while it loaded")]
    Crashed,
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
    /// What the latest wait for a page left open.
    unfinished: Arc<Mutex<Option<Unfinished>>>,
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
            unfinished: Arc::default(),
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
        self.capture().map(|capture| capture.isolated_frames())
    }

    /// The tab's main frame.
    pub fn frame(&self) -> &FrameId {
        &self.frame
    }

    /// Loads `url` and waits until the page is ready, or can be read while it
    /// [goes on loading](Tab::take_unfinished), for at most `limit`
    /// in all: `Page.navigate` itself answers only once the server does. A
    /// move within the current document, such as to an anchor, is ready at
    /// once. A page that is ready is left to go on wherever it leads.
    pub async fn load(&self, url: &str, limit: Duration) -> Result<(), LoadError> {
        self.load_for(Goal::FirstReady, url, limit).await
    }

    /// As [`Tab::load`], but if a page that is ready sends the tab on to
    /// another, the wait is for that one, within the same `limit`. If that is
    /// still loading by then, it is stopped, so that the page before can be
    /// read; a refresh that is only due goes ahead. A tab that
    /// [keeps moving](Unfinished::KeepsMoving) is stopped before the limit.
    pub async fn load_and_follow(&self, url: &str, limit: Duration) -> Result<(), LoadError> {
        self.load_for(Goal::Last, url, limit).await
    }

    async fn load_for(&self, goal: Goal, url: &str, limit: Duration) -> Result<(), LoadError> {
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
                Some(loader) => {
                    let journey = self.journey(First::Loader(loader), goal);
                    self.settle(events, journey, &noted).await
                }
                None => Ok(Effect::Navigated),
            }
        })
        .await
        .map(drop)
    }

    /// Takes `step` and waits until the page it lands on is ready, for at
    /// most `limit` in all.
    pub async fn go(&self, step: Step, limit: Duration) -> Result<(), LoadError> {
        self.go_for(Goal::FirstReady, step, limit).await
    }

    /// As [`Tab::go`], but follows the page as [`Tab::load_and_follow`] does.
    pub async fn go_and_follow(&self, step: Step, limit: Duration) -> Result<(), LoadError> {
        self.go_for(Goal::Last, step, limit).await
    }

    async fn go_for(&self, goal: Goal, step: Step, limit: Duration) -> Result<(), LoadError> {
        let noted = Noted::default();
        self.within(limit, &noted, self.step(goal, step, &noted))
            .await
            .map(drop)
    }

    async fn step(&self, goal: Goal, step: Step, noted: &Noted) -> Result<Effect, LoadError> {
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
        self.settle(events, self.journey(First::NextDocument, goal), noted)
            .await
    }

    fn journey(&self, first: First, goal: Goal) -> Journey {
        Journey::new(self.frame.clone(), first, goal)
    }

    /// `load`, or [`LoadError::TimedOut`] once `limit` passes, unless the tab
    /// then shows a page to return. A load that is not done by then, or whose
    /// caller gives up on it, is stopped: a navigation still waiting for its
    /// server holds up the page's other commands. A page that is ready, with no
    /// other on its way, is left alone.
    async fn within(
        &self,
        limit: Duration,
        noted: &Noted,
        load: impl std::future::Future<Output = Result<Effect, LoadError>>,
    ) -> Result<Effect, LoadError> {
        let mut unfinished = StopOnDrop {
            page: Some(self.page.clone()),
            noted,
        };
        let loaded = tokio::time::timeout(limit, load).await;
        let page = unfinished.page.take().expect("set above");
        let left = noted.take();
        self.set_unfinished(left.unfinished);
        match loaded {
            Ok(loaded) => loaded,
            Err(_) => {
                if !left.is_at_rest {
                    stop_loading(&page).await;
                }
                left.at_limit.unwrap_or(Err(LoadError::TimedOut(limit)))
            }
        }
    }

    /// Waits on `events` until the tab arrives where `journey` leads. Ends
    /// early on a page that is still loading but can be read.
    async fn settle(
        &self,
        mut events: EventStream,
        mut journey: Journey,
        noted: &Noted,
    ) -> Result<Effect, LoadError> {
        loop {
            let stage = journey.stage();
            let ended = self.leg(&stage, &mut events, &mut journey, noted).await?;
            match ended {
                None => {}
                Some(Ended::Arrived) => return Ok(Effect::Navigated),
                Some(Ended::Stopped) => return Ok(Effect::Stopped),
                Some(Ended::KeepsMoving) => {
                    // As for any page on its way to another, but with more to say.
                    noted.start(&journey.stage());
                    noted.leave(Some(Unfinished::KeepsMoving { pages: MOST_PAGES }));
                    let held = tokio::time::timeout(HOLD_LIMIT, self.hold(&mut events)).await;
                    return held.unwrap_or(Ok(())).map(|()| Effect::Navigated);
                }
                Some(Ended::NextFailed { from, to, loader }) => {
                    noted.fail(LoadError::NextFailed {
                        from: from.clone(),
                        to: to.clone(),
                        reason: None,
                    });
                    // The capture hears why on a session of its own, so maybe
                    // later.
                    let reason = self.failed(&loader, |_| true);
                    let reason = tokio::time::timeout(ANSWER_LIMIT, reason).await.ok();
                    return Err(LoadError::NextFailed { from, to, reason });
                }
            }
        }
    }

    /// Stops the tab, again each time it moves on within [`STILL`]: a page that
    /// begins just as the stop comes is not stopped by it. Gives up after
    /// [`MOST_STOPS`].
    async fn hold(&self, events: &mut EventStream) -> Result<(), LoadError> {
        for _ in 0..MOST_STOPS {
            // A new navigation can queue after Chrome replies but before we resume.
            while let Ok(Some(_)) = events.queued() {}
            stop_loading(&self.page).await;
            let moves = async {
                loop {
                    match events.recv().await {
                        Ok(event) if self.is_moved_by(&event) => return Ok(()),
                        Ok(_) => {}
                        Err(end) => return Err(end),
                    }
                }
            };
            match tokio::time::timeout(STILL, moves).await {
                Ok(Ok(())) => {}
                Ok(Err(StreamEnd::Closed)) => return Err(LoadError::Closed),
                Ok(Err(StreamEnd::Lagged)) | Err(_) => return Ok(()),
            }
        }
        Ok(())
    }

    /// Whether `event` says that the tab goes to another page.
    fn is_moved_by(&self, event: &crate::Event) -> bool {
        match event.parse::<FrameStartedNavigating>() {
            Some(Ok(started)) => started.frame_id == self.frame && !started.is_within_document(),
            _ => false,
        }
    }

    /// Waits while `journey` is at `stage`, and says how the wait ended, if it
    /// did.
    async fn leg(
        &self,
        stage: &Stage,
        events: &mut EventStream,
        journey: &mut Journey,
        noted: &Noted,
    ) -> Result<Option<Ended>, LoadError> {
        let meanwhile = self.meanwhile(stage, noted);
        tokio::pin!(meanwhile);
        // How `stage` ended without an event, once it has. Events the browser
        // sent before that still count.
        let mut over = None;
        loop {
            let event = match over {
                None => tokio::select! {
                    biased;
                    event = events.recv() => event,
                    ended = &mut meanwhile => {
                        over = Some(ended);
                        continue;
                    }
                },
                Some(ref mut ended) => match events.queued() {
                    Ok(Some(event)) => Ok(event),
                    Ok(None) => {
                        let ended = ended.take();
                        if ended.is_none() {
                            journey.gave_up();
                        }
                        return Ok(ended);
                    }
                    Err(end) => Err(end),
                },
            };
            let ended = match event {
                // The browser gives up any navigation with it.
                Ok(event) if event.method == InspectorTargetCrashed::METHOD => {
                    return Err(LoadError::Crashed);
                }
                Ok(event) => journey.take(&event),
                // The page sent thousands of events since the load began, so it
                // is well under way; waiting longer could only end at the limit.
                Err(StreamEnd::Lagged) => Some(Ended::Arrived),
                Err(StreamEnd::Closed) => return Err(LoadError::Closed),
            };
            if ended.is_some() {
                noted.leave(None);
            }
            if ended.is_some() || journey.stage() != *stage {
                return Ok(ended);
            }
        }
    }

    /// Resolves once `stage` ends without an event that says so: with how the
    /// wait ends then, or `None` if a navigation came to nothing. Notes what it
    /// leaves open.
    async fn meanwhile(&self, stage: &Stage, noted: &Noted) -> Option<Ended> {
        noted.start(stage);
        match stage {
            Stage::Loading { loader } => {
                still_loading::readable(self, loader, noted).await;
                Some(Ended::Arrived)
            }
            Stage::Ready { loader } => {
                still_loading::last_look(self, loader, noted).await;
                Some(Ended::Arrived)
            }
            Stage::Stopped => {
                self.round_trip().await;
                Some(Ended::Stopped)
            }
            Stage::Coming {
                loader: Some(loader),
                ..
            } => {
                self.failed(loader, |reason| reason == "net::ERR_ABORTED")
                    .await;
                None
            }
            Stage::Coming { loader: None, .. } | Stage::Refresh { .. } => {
                std::future::pending().await
            }
        }
    }

    /// Resolves once the capture of the tab, if there is one, has seen the
    /// document of `loader` fail for a reason that `is_it` takes. Chrome sends
    /// the tab no event for a navigation that came to nothing while the page
    /// still loads something, such as a frame.
    async fn failed(&self, loader: &str, is_it: impl Fn(&str) -> bool) -> String {
        loop {
            let failure = self
                .capture()
                .and_then(|capture| capture.document_failure(loader));
            match failure {
                Some(reason) if is_it(&reason) => return reason,
                _ => tokio::time::sleep(still_loading::BETWEEN).await,
            }
        }
    }

    /// Returns once the page has answered, so that the browser has said what
    /// happened before, or after [`ANSWER_LIMIT`].
    async fn round_trip(&self) {
        let nothing = Evaluate {
            expression: "0".to_owned(),
            context_id: None,
            return_by_value: true,
            await_promise: false,
            timeout: None,
        };
        // A page that is gone has said all it will.
        let _ = tokio::time::timeout(ANSWER_LIMIT, self.page.call(&nothing)).await;
    }

    fn capture(&self) -> Option<TabCapture> {
        let capture = self.connection.capture_cell().get()?;
        capture.tab(self.page.target_id())
    }

    /// What the page waits for, if the tab is captured.
    fn under_way(&self) -> Option<UnderWay> {
        Some(self.capture()?.under_way())
    }

    fn set_unfinished(&self, to: Option<Unfinished>) {
        *self
            .unfinished
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = to;
    }

    /// What the latest wait for a page, such as by [`Tab::load`] or
    /// [`Watch::settle`], left open. `None` if nothing, as far as could be
    /// seen, or if the page sent events faster than they were read, if none was
    /// waited for, or on a second call.
    pub fn take_unfinished(&self) -> Option<Unfinished> {
        self.unfinished
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// Starts watching for a navigation an input sets off, such as a click
    /// on a link. Call it before sending the input, then wait with
    /// [`Watch::settle`].
    pub fn watch(&self) -> Watch {
        self.set_unfinished(None);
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

    /// The tab's current title and URL. The URL is empty for a tab that has
    /// shown no page yet, such as one opened for a page that never answers.
    pub async fn info(&self) -> Result<TargetInfo, CdpError> {
        let mut info = self
            .connection
            .call(&GetTargetInfo {
                target_id: self.page.target_id().clone(),
            })
            .await?
            .target_info;
        // For some milliseconds after a new page is there, Chrome gives no URL
        // for the tab, but its frame has one.
        if info.url.is_empty() {
            let tree = self.page.call(&GetFrameTree {});
            if let Ok(Ok(mut tree)) = tokio::time::timeout(URL_LIMIT, tree).await {
                let frame = tree.frame_tree.0.swap_remove(0);
                info.url = frame.unreachable_url.unwrap_or(frame.url);
            }
        }
        Ok(info)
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
    /// ready to read, if maybe [still loading](Tab::take_unfinished).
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
    /// as [`Tab::load_and_follow`] does, for at most `limit`. A navigation that ends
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
        // It says which navigation has started just before that one has.
        let mut journey = self.tab.journey(First::Started, Goal::Last);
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
                        } else if event.parse::<FrameStartedNavigating>().is_some() {
                            journey.take(&event);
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
        tab.within(limit, &noted, tab.settle(self.events, journey, &noted))
            .await
    }
}

/// How long a page that is ready has to answer before the wait for it ends. One
/// whose scripts keep it busy for longer would not answer a read either.
const ANSWER_LIMIT: Duration = Duration::from_secs(1);

/// How long the page has to give the URL that Chrome does not give for the tab.
/// Chrome gave it itself within 12 ms. Short, as a tab list asks tab after tab,
/// and one that never showed a page may share a process that is busy for good.
const URL_LIMIT: Duration = Duration::from_millis(100);

/// How long stopping a load may take. `Page.stopLoading` answered within
/// 2 ms while a navigation waited on a silent server; a page too busy to
/// answer in 500 times that is left as it is.
const STOP_LIMIT: Duration = Duration::from_secs(1);

/// How often a tab that keeps moving is stopped, how long it must be still after
/// a stop, and how long that may take in all. Of 60 such tabs, one stop left 56
/// with a page that could be read; up to three, all 60, within 320 ms.
const MOST_STOPS: usize = 5;
const STILL: Duration = Duration::from_millis(100);
const HOLD_LIMIT: Duration = Duration::from_secs(1);

async fn stop_loading(page: &PageSession) {
    let _ = tokio::time::timeout(STOP_LIMIT, page.call(&StopLoading {})).await;
}

/// Stops the page's load when dropped holding it, as when the caller of
/// [`Tab::load`] gives up before the load ends, unless the wait has noted that
/// there is nothing to stop.
struct StopOnDrop<'a> {
    page: Option<PageSession>,
    noted: &'a Noted,
}

impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        let Some(page) = self.page.take().filter(|_| !self.noted.is_at_rest()) else {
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
