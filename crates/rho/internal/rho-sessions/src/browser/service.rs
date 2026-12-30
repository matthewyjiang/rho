//! The daemon's browser, shared by its sessions: one [`Manager`] keyed by
//! session, so each session has a browser context of its own, its cookies
//! and tabs out of the others' reach.
//!
//! The manager follows `[browser]` as the config is at each browser call.
//! When the table changed, the browser closes and the call starts the one
//! it now names, so the fix a failed start suggests, such as
//! `sandbox = false`, works without restarting the daemon.

use super::config::BrowserConfig;
use super::downloads::Unfinished;
use super::drive::{PersonTabs, Refused};
use super::view::{BrowserState, BrowserView, Driver};
use super::watch::{Pointer, Watches};
use super::{start, ReadConfig, VIEWPORT};
use input::PersonInput;
use rho_browser::cdp::{BrowserContextId, TargetId};
use rho_browser::downloads::Downloads;
use rho_browser::manager::{Context, Manager, ManagerOptions};
use rho_browser::screencast::Fit;
use rho_browser::tab::Viewport;
use rho_browser::{CloseReason, Connection};
use rho_protocol::DaemonEndpoint;
use rho_protocol::{
    BrowserDestination, BrowserFrames, BrowserTabAction, BrowserWatchId, BrowserWatchResponse,
    ConnectionId,
};
use rho_sdk::SessionId;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use tokio::sync::watch;

/// The daemon's browser service.
pub struct Browsers {
    rho_home: PathBuf,
    read_config: ReadConfig,
    current: tokio::sync::Mutex<Service>,
    watches: Watches,
    unfinished: Arc<Unfinished>,
}

/// What a browser call answers once the daemon is stopping.
const STOPPING: &str = "the daemon is stopping";

/// Where the service stands.
enum Service {
    /// No browser call has come yet.
    NotStarted,
    Running(Current),
    /// The daemon is stopping: no browser starts again.
    Closed,
}

/// The manager, and the config it was built from.
struct Current {
    config: BrowserConfig,
    manager: Manager<SessionId>,
}

impl Browsers {
    /// The service of a daemon in `home` whose `[browser]` is `config`, as
    /// a test sets it up.
    #[cfg(any(test, feature = "test-support"))]
    pub fn for_tests(home: &Path, config: BrowserConfig) -> Arc<Self> {
        Self::for_daemon(
            home,
            Box::new(move || Box::pin(std::future::ready(config.clone()))),
        )
        .expect("a daemon built with the browser has a browser service")
    }

    /// The service of the daemon of `rho_home`, its canonical path, which
    /// reads `[browser]` with `read_config`. Nothing starts until a session
    /// asks for its context.
    pub fn for_daemon(rho_home: &Path, read_config: ReadConfig) -> Option<Arc<Self>> {
        Some(Arc::new(Self {
            unfinished: Unfinished::new(rho_home),
            rho_home: rho_home.to_path_buf(),
            read_config,
            current: tokio::sync::Mutex::new(Service::NotStarted),
            watches: Watches::default(),
        }))
    }

    /// The handle `session`'s browser tools use, when the daemon has a
    /// browser service. Its clones share the session's [`BrowserView`].
    pub fn session(this: Option<&Arc<Self>>, session: &SessionId) -> Option<SessionBrowser> {
        this.map(|browsers| SessionBrowser {
            browsers: Arc::clone(browsers),
            session: session.clone(),
            downloads: browsers.unfinished.of_session(session),
            view: Arc::new(watch::Sender::new(BrowserView::default())),
            watched: Arc::default(),
            control: Arc::default(),
            person_tabs: Arc::default(),
            following: Arc::default(),
            input: Arc::default(),
            pointer: Arc::new(watch::Sender::new(None)),
        })
    }

    /// Records that `watch`'s client drew frame `seq` and those before it,
    /// returning whether the watch runs.
    pub fn ack_frame(&self, watch: &BrowserWatchId, seq: u64) -> bool {
        self.watches.ack(watch, seq)
    }

    /// Ends `watch`, if it runs.
    pub fn unwatch(&self, watch: &BrowserWatchId) {
        self.watches.unwatch(watch);
    }

    /// Closes the browser, if it is running, as the daemon stops. No
    /// browser starts after this: a call still running gets an error.
    pub async fn close(&self) {
        let service = std::mem::replace(&mut *self.current.lock().await, Service::Closed);
        if let Service::Running(current) = service {
            current.manager.close().await;
        }
    }

    /// The manager for `[browser]` as it is now, closing the browser of a
    /// manager built from an older config.
    async fn manager(&self) -> Result<Manager<SessionId>, String> {
        let (manager, replaced) = {
            let mut service = self.current.lock().await;
            // Read under the lock, so calls racing a config edit agree on
            // which config is current instead of swapping it back and forth.
            let config = (self.read_config)().await.launch();
            match &*service {
                Service::Closed => return Err(STOPPING.to_owned()),
                Service::Running(current) if current.config == config => {
                    return Ok(current.manager.clone());
                }
                Service::Running(_) | Service::NotStarted => {}
            }
            let manager = Manager::new(self.options(&config)?);
            let running = Service::Running(Current {
                config,
                manager: manager.clone(),
            });
            (manager, std::mem::replace(&mut *service, running))
        };
        if let Service::Running(replaced) = replaced {
            replaced.manager.close().await;
        }
        Ok(manager)
    }

    fn options(&self, config: &BrowserConfig) -> Result<ManagerOptions, String> {
        // The daemon placed its runtime directory from the same environment.
        let root = rho_host_process::child_env::daemon_runtime_root(|name| std::env::var_os(name))
            .map(std::path::PathBuf::from);
        let paths = DaemonEndpoint::locate(&self.rho_home, root.as_deref())
            .map_err(|error| format!("could not place the browser's profiles: {error}"))?;
        let client = start::download_client()
            .map_err(|error| format!("could not set up the browser download: {error}"))?;
        let executable = start::executable(config, &self.rho_home, client);
        start::manager_options(config, &paths.runtime_dir, executable)
    }
}

/// One session's way to the daemon's browser.
#[derive(Clone)]
pub struct SessionBrowser {
    browsers: Arc<Browsers>,
    session: SessionId,
    /// What the session's browser downloads.
    downloads: Downloads,
    view: Arc<watch::Sender<BrowserView>>,
    /// The context whose browser [`watch_close`] waits on, so one watcher
    /// runs per context, and a watcher whose context was replaced stays
    /// quiet.
    watched: Arc<Mutex<Option<BrowserContextId>>>,
    /// Who controls the browser, kept in step with the view's driver.
    control: Arc<Mutex<Control>>,
    /// The tabs of each tool set the session built that still lives, oldest
    /// first: a person drives the newest. While an agent rebind builds a new
    /// tool set, the session runs on the old one, whose tabs a person
    /// drives again if the new one fails and drops.
    person_tabs: Arc<Mutex<Vec<Weak<dyn PersonTabs>>>>,
    /// Whether the view follows a person's driving
    /// ([`PersonTabs::follow`]).
    following: Arc<AtomicBool>,
    /// A person's input on its way to the tabs, their moves and wheel
    /// events merged.
    input: Arc<PersonInput>,
    /// The page's cursor under the person's pointer, which the watches of
    /// its tab send: none until the person's mouse input of their turn to
    /// drive, so every turn sends its first cursor.
    pointer: Arc<watch::Sender<Option<Pointer>>>,
}

/// The person in control of a session's browser, and how often one took
/// it over.
#[derive(Default)]
struct Control {
    /// The connection whose person drives the browser, if one does.
    person: Option<ConnectionId>,
    /// How many times a person has taken the browser over.
    takeovers: u64,
    /// The viewport the person's client views the tabs at, while a person
    /// drives and their client named one; the agent's otherwise. Set with
    /// the driver, so the size never outlives the person it was for.
    person_viewport: Option<Viewport>,
    /// The context a person who drives holds, which keeps the browser open,
    /// as a watch's does, so idle unload cannot stop it under them. Set by
    /// their take-over, then by each [`SessionBrowser::context`] while they
    /// drive, so it follows the session to a browser started since. Dropped
    /// with the driver.
    person_hold: Option<Arc<Context>>,
}

impl SessionBrowser {
    /// The session's browser context, starting the browser first if it is
    /// not running. The browser stays open while the context is held, and a
    /// person who drives holds it too from here on. The error says what to
    /// tell the agent, with the fix when rho knows one.
    pub async fn context(&self) -> Result<Arc<Context>, String> {
        let before = self.view.borrow().state;
        if before != BrowserState::Running {
            self.show(|view| view.state = BrowserState::Starting);
        }
        let mut starting = Starting {
            view: &self.view,
            before: Some(before),
        };
        let context = Arc::new(self.open_context().await?);
        starting.before = None;
        self.running(&context);
        let mut control = lock(&self.control);
        if control.person.is_some() {
            control.person_hold = Some(Arc::clone(&context));
        }
        drop(control);
        Ok(context)
    }

    async fn open_context(&self) -> Result<Context, String> {
        let manager = self.browsers.manager().await?;
        let context = manager
            .context_saving(&self.session, &self.downloads)
            .await
            .map_err(|error| start::failure_text(&error))?;
        // The service closed while this call started a browser, after its
        // close had run: close that one too.
        if let Service::Closed = &*self.browsers.current.lock().await {
            drop(context);
            manager.close().await;
            return Err(STOPPING.to_owned());
        }
        Ok(context)
    }

    /// What the session's browser downloads.
    pub(crate) fn downloads(&self) -> &Downloads {
        &self.downloads
    }

    /// The session's browser as its clients see it, from now on.
    pub fn view(&self) -> watch::Receiver<BrowserView> {
        self.view.subscribe()
    }

    /// Changes the session's [`BrowserView`] with `change`, telling its
    /// clients only if it changed.
    pub fn show(&self, change: impl FnOnce(&mut BrowserView)) {
        self.view.send_if_modified(|view| {
            let before = view.clone();
            change(view);
            *view != before
        });
    }

    /// Changes the session's [`BrowserView`] as [`Self::show`] does, as
    /// long as the browser of `context` has not closed: a call that read
    /// its tabs before the close cannot list them after it.
    pub(crate) fn show_in(
        &self,
        context: &BrowserContextId,
        change: impl FnOnce(&mut BrowserView),
    ) {
        let watched = self.watched.lock().unwrap_or_else(PoisonError::into_inner);
        if watched.as_ref() == Some(context) {
            self.show(change);
        }
    }

    /// Tells the session's clients the browser of `context` runs, and
    /// starts waiting on it, unless a watcher waits on it already, to tell
    /// them when it closes. Under the watcher's lock, so the close of the
    /// context this one replaced cannot overwrite it.
    fn running(&self, context: &Context) {
        let mut watched = self.watched.lock().unwrap_or_else(PoisonError::into_inner);
        self.show(|view| view.state = BrowserState::Running);
        if watched.as_ref() == Some(context.id()) {
            return;
        }
        *watched = Some(context.id().clone());
        tokio::spawn(watch_close(
            context.connection().clone(),
            context.id().clone(),
            Arc::downgrade(&self.view),
            Arc::clone(&self.watched),
        ));
    }

    /// Lets a person drive the session's tabs through `tabs`, as the
    /// session's tool set does once it holds them, whether or not the agent
    /// has the browser tools.
    pub fn drive_with(&self, tabs: Weak<dyn PersonTabs>) {
        let mut registered = lock(&self.person_tabs);
        registered.retain(|tabs| tabs.strong_count() > 0);
        registered.push(tabs);
    }

    /// Forgets `tabs`, whose tool set is shutting down. With no other tool
    /// set's to drive, as when the session unloads, the person lets go of
    /// the browser: their connection leaving reaches only loaded sessions.
    pub(crate) fn stop_driving(&self, tabs: &Weak<dyn PersonTabs>) {
        lock(&self.person_tabs).retain(|driven| !driven.ptr_eq(tabs));
        // Looked for under the control lock, as a take-over does: it finds
        // none, or this lets go of what it held.
        let mut control = lock(&self.control);
        if self.person_tabs().is_none() {
            self.let_go(&mut control);
        }
    }

    /// The session's tabs, to drive for a person, while a tool set of the
    /// session runs: the newest one's.
    fn person_tabs(&self) -> Option<Arc<dyn PersonTabs>> {
        lock(&self.person_tabs).iter().rev().find_map(Weak::upgrade)
    }

    /// Starts tab `tab` loading `to` for a person, once the page it leaves
    /// has the input that came before.
    pub async fn person_navigate(
        &self,
        tab: String,
        to: BrowserDestination,
    ) -> Result<(), Refused> {
        // Not keeping the guard: a slow name lookup holds up no other client.
        let (_, tabs) = self.after_input().await?;
        tabs.navigate(tab, to).await?;
        self.follow_person();
        Ok(())
    }

    /// Opens, closes or switches to a tab for a person, once the tabs have
    /// the input that came before, answering the id of a tab it opened.
    pub async fn person_tab(&self, action: BrowserTabAction) -> Result<Option<String>, Refused> {
        let (_, tabs) = self.after_input().await?;
        let opened = tabs.tab(action).await?;
        self.follow_person();
        Ok(opened)
    }

    /// Closes the session's tabs and their browser context, whoever
    /// drives, dropping the person's input that still waits.
    pub async fn close_tabs(&self) -> Result<(), Refused> {
        let tabs = self.person_tabs().ok_or(Refused::Closing)?;
        self.close_dropping_input(tabs.as_ref()).await;
        Ok(())
    }

    /// The session's tabs, while a person drives them.
    fn driven_by_person(&self) -> Result<Arc<dyn PersonTabs>, Refused> {
        if self.driver() != Driver::Person {
            return Err(Refused::NotDriver);
        }
        self.person_tabs().ok_or(Refused::Closing)
    }

    /// Whether the session's view lists tab `id`, as it does every tab of
    /// a running browser.
    pub(crate) fn shows_tab(&self, id: &str) -> bool {
        self.view.borrow().tabs.iter().any(|tab| tab.id == id)
    }

    /// Who drives the session's browser.
    pub fn driver(&self) -> Driver {
        self.view.borrow().driver
    }

    /// Hands the browser to the person at `connection`, with the tabs at
    /// `viewport` when their client named one, and answers the viewport the
    /// tabs are sized for. Starts the browser first if it is not running
    /// (never started, unloaded or crashed), as an agent's call does, with
    /// the same config and sandbox, so the tabs the person opens there open
    /// at the viewport. The person holds the browser it started or found
    /// running, and any their actions start after it, until they hand it
    /// back, their connection leaves or the session closes. Refused,
    /// changing nothing, when the session is closing, its tabs gone, or the
    /// browser cannot start.
    pub async fn take_over(
        &self,
        connection: ConnectionId,
        viewport: Option<Viewport>,
    ) -> Result<Viewport, Refused> {
        self.person_tabs().ok_or(Refused::Closing)?;
        let hold = if self.view.borrow().state == BrowserState::Running {
            // Held as it runs, not restarted for a config edit as an agent's
            // call would. `None` when it is closing, its view not yet told:
            // the person holds the one their next action starts.
            self.running_context().await.map(Arc::new)
        } else {
            Some(self.context().await.map_err(Refused::Browser)?)
        };
        let control = lock(&self.control);
        // Again, as the session may have closed while the browser started.
        self.person_tabs().ok_or(Refused::Closing)?;
        Ok(self.hand_over(control, connection, viewport, hold))
    }

    /// Sizes the session's tabs for `viewport`, the size the person driving
    /// views them at. The tabs follow without the caller waiting, as soon
    /// as no agent call holds them.
    pub fn person_resize(&self, viewport: Viewport) -> Result<(), Refused> {
        let mut control = lock(&self.control);
        if control.person.is_none() {
            return Err(Refused::NotDriver);
        }
        self.person_tabs().ok_or(Refused::Closing)?;
        control.person_viewport = Some(viewport);
        drop(control);
        self.fit_tabs();
        Ok(())
    }

    /// The viewport the session's tabs are sized for: the person's while
    /// one drives and their client named it, the agent's [`VIEWPORT`]
    /// otherwise. A tab may lag it until the browser tools fit it.
    pub fn viewport(&self) -> Viewport {
        lock(&self.control).person_viewport.unwrap_or(VIEWPORT)
    }

    /// Hands the browser back to the agent, its tabs sized for it again.
    pub fn hand_back(&self) {
        self.let_go(&mut lock(&self.control));
        self.fit_tabs();
    }

    /// Has the person at `connection` drive, neither starting the browser
    /// nor holding it as [`Self::take_over`] does, for tests of whose turn
    /// it is.
    #[cfg(test)]
    pub(crate) fn drive_unheld(&self, connection: ConnectionId) {
        self.hand_over(
            lock(&self.control),
            connection,
            /*viewport*/ None,
            /*hold*/ None,
        );
    }

    /// Hands the browser to the person at `connection`, who holds it open
    /// with `hold`, sizing the tabs for `viewport` when they take it with
    /// one, and answers the viewport they are sized for.
    fn hand_over(
        &self,
        mut control: std::sync::MutexGuard<'_, Control>,
        connection: ConnectionId,
        viewport: Option<Viewport>,
        hold: Option<Arc<Context>>,
    ) -> Viewport {
        control.person = Some(connection);
        control.takeovers += 1;
        if viewport.is_some() {
            control.person_viewport = viewport;
        }
        // With none to hold, one a call set meanwhile stays.
        if hold.is_some() {
            control.person_hold = hold;
        }
        self.show_driver(Driver::Person);
        let sized_for = control.person_viewport.unwrap_or(VIEWPORT);
        drop(control);
        self.follow_person();
        self.fit_tabs();
        sized_for
    }

    /// Lets go of what a person who drove held, and shows the agent
    /// driving. The caller fits the tabs, if any are left.
    fn let_go(&self, control: &mut Control) {
        control.person = None;
        control.person_viewport = None;
        control.person_hold = None;
        self.show_driver(Driver::Agent);
    }

    /// Shows `driver` driving, under the control lock: each turn starts
    /// with no cursor, so a watch shows none of the last turn's and the
    /// first of this one goes out.
    fn show_driver(&self, driver: Driver) {
        self.show(|view| view.driver = driver);
        self.pointer.send_replace(None);
    }

    /// Has the browser tools fit the tabs to [`Self::viewport`], without
    /// waiting: they do once no agent call holds the tabs. An agent call
    /// sizes them for the agent itself before it acts.
    fn fit_tabs(&self) {
        if let Some(tabs) = self.person_tabs() {
            tokio::spawn(async move { tabs.fit().await });
        }
    }

    /// While a person drives, has the session's view follow what their
    /// driving does to its tabs, unless it does already. Runs after each of
    /// their actions too: a browser that started since has no follower.
    fn follow_person(&self) {
        if self.driver() != Driver::Person {
            return;
        }
        let Some(tabs) = self.person_tabs() else {
            return;
        };
        if self.following.swap(true, Ordering::AcqRel) {
            return;
        }
        let following = Arc::clone(&self.following);
        tokio::spawn(async move {
            tabs.follow().await;
            following.store(false, Ordering::Release);
        });
    }

    /// Hands the browser back to the agent if the person at `connection`
    /// drives it, as when their client left, letting go of what it held.
    pub fn connection_left(&self, connection: ConnectionId) {
        let mut control = lock(&self.control);
        if control.person == Some(connection) {
            self.let_go(&mut control);
            drop(control);
            self.fit_tabs();
        }
    }

    /// The browser's target of tab `id`, if the session's view lists it.
    pub(super) fn target_of(&self, id: &str) -> Option<TargetId> {
        let view = self.view.borrow();
        let tab = view.tabs.iter().find(|tab| tab.id == id)?;
        Some(tab.target.clone())
    }

    /// Waits until the agent drives the browser. A person may take it over
    /// again right after: [`Self::agent_drives`] says for sure.
    pub(crate) async fn agent_turn(&self) {
        // The view lives as long as this handle.
        let _ = self
            .view
            .subscribe()
            .wait_for(|view| view.driver == Driver::Agent)
            .await;
    }

    /// How many times a person has taken the browser over.
    pub(crate) fn takeovers(&self) -> u64 {
        lock(&self.control).takeovers
    }

    /// How many times a person has taken the browser over, if the agent
    /// drives it now, so a caller that remembers the count can tell whether
    /// a person drove since it last looked.
    pub(crate) fn agent_drives(&self) -> Option<u64> {
        let control = lock(&self.control);
        control.person.is_none().then_some(control.takeovers)
    }

    /// Starts a client's watch of tab `tab`, its frames scaled to `fit`.
    /// The watch keeps the browser open while it runs.
    pub async fn watch(
        &self,
        tab: &str,
        fit: Fit,
    ) -> Result<(BrowserWatchResponse, BrowserFrames), WatchRefused> {
        let target = self.target_of(tab).ok_or(WatchRefused::NoTab)?;
        // A watch never starts the browser: one that closed since the view
        // listed the tab took the tab along.
        let context = self.running_context().await.ok_or(WatchRefused::NoTab)?;
        self.browsers
            .watches
            .start(
                context,
                &target,
                fit,
                self.viewport(),
                self.pointer.subscribe(),
            )
            .await
            .map_err(|error| WatchRefused::Browser(error.to_string()))
    }

    /// The session's browser context, if its browser runs and has one,
    /// without starting either.
    pub async fn running_context(&self) -> Option<Context> {
        let manager = match &*self.browsers.current.lock().await {
            Service::Running(current) => Some(current.manager.clone()),
            Service::NotStarted | Service::Closed => None,
        };
        manager?.existing_context(&self.session).await
    }

    /// Closes the session's context and its tabs, such as when the session
    /// ends.
    pub(crate) async fn release(&self) {
        let manager = match &*self.browsers.current.lock().await {
            Service::Running(current) => Some(current.manager.clone()),
            Service::NotStarted | Service::Closed => None,
        };
        if let Some(manager) = manager {
            manager.release(&self.session).await;
        }
    }
}

/// Why a watch did not start.
#[derive(Debug, PartialEq, Eq)]
pub enum WatchRefused {
    /// The session has no such tab.
    NoTab,
    /// The browser failed, as this says.
    Browser(String),
}

/// Waits for the browser of `context` to close, then tells the session's
/// clients, through `view`, whether it closed as rho asked, as when it went
/// unused, or on its own, its tabs gone with it. Holds no context, so it
/// never keeps the browser open, and the view weakly, so it never keeps a
/// gone session's.
async fn watch_close(
    connection: Connection,
    context: BrowserContextId,
    view: Weak<watch::Sender<BrowserView>>,
    watched: Arc<Mutex<Option<BrowserContextId>>>,
) {
    let reason = connection.wait_closed().await;
    let mut watched = watched.lock().unwrap_or_else(PoisonError::into_inner);
    // A later call moved the session to another context.
    if watched.as_ref() != Some(&context) {
        return;
    }
    *watched = None;
    let state = closed_state(&reason);
    tracing::debug!(target: "rho_coding_agent::browser::service", %reason, ?state, "a session's browser closed");
    if let Some(view) = view.upgrade() {
        // Whoever drove the browser still does, so a person keeps it when it
        // starts again.
        view.send_modify(|view| {
            *view = BrowserView {
                state,
                driver: view.driver,
                ..BrowserView::default()
            };
        });
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A [`SessionBrowser::context`] call starting the browser. Unless it got
/// the context, it puts the state from before back as it ends, failed or
/// dropped, as when its tool call was cancelled; unless the browser's
/// close was told meanwhile.
struct Starting<'a> {
    view: &'a watch::Sender<BrowserView>,
    /// The state to put back; `None` once the call got the context.
    before: Option<BrowserState>,
}

impl Drop for Starting<'_> {
    fn drop(&mut self) {
        if let Some(before) = self.before {
            self.view.send_if_modified(|view| {
                let starting = view.state == BrowserState::Starting;
                if starting {
                    view.state = before;
                }
                starting && before != BrowserState::Starting
            });
        }
    }
}

/// What a browser that closed for `reason` is to the session's clients.
/// rho closes the browser by asking it, and it exits cleanly; a browser
/// that crashed, was killed, or broke its pipe did not.
fn closed_state(reason: &CloseReason) -> BrowserState {
    match reason {
        CloseReason::Exited(status) if status.success() => BrowserState::Unloaded,
        CloseReason::Exited(_)
        | CloseReason::PipeClosed
        | CloseReason::Io(_)
        | CloseReason::Malformed(_) => BrowserState::Crashed,
    }
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;

#[cfg(all(test, unix))]
#[path = "service_hold_tests.rs"]
mod hold_tests;

#[path = "service_input.rs"]
mod input;
