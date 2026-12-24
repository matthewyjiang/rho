//! One browser shared by many users, such as rho's sessions. It starts on
//! first use, gives each user a browser context of its own, where downloads
//! are denied unless the user brings a place for them, starts again after it
//! exits, and closes once no user has a context in it, or nothing has used it
//! for a while.

use crate::cdp::browser::{DownloadBehavior, SetDownloadBehavior};
use crate::cdp::target::{CreateBrowserContext, DisposeBrowserContext};
use crate::cdp::BrowserContextId;
use crate::diagnose::{diagnose, Problem};
use crate::downloads::{Downloads, Incoming, Monitor};
use crate::guard::{self, NavigationCheck};
use crate::install::{Install, InstallError, Platform};
use crate::proxy::{Connect, Proxy};
use crate::{Browser, CdpError, Connection, LaunchError, LaunchOptions, Sandbox};
use std::collections::HashMap;
use std::future::Future;
use std::hash::Hash;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;
use tokio::time::Instant;

/// How long creating or disposing of a browser context may take before the
/// browser is taken for hung, closed, and started again on the next call.
/// Creating one took 19-20 ms with chrome-headless-shell 158 on Linux; this
/// allows 500 times that.
pub const CONTEXT_CALL_LIMIT: Duration = Duration::from_secs(10);

/// How the [`Manager`] starts the browser.
#[derive(Clone)]
pub struct ManagerOptions {
    pub executable: Executable,
    /// Where each launch gets a fresh, empty profile, removed once that
    /// browser closes.
    pub profiles_dir: PathBuf,
    pub sandbox: Sandbox,
    /// How long the browser may go unused before it is closed. It is in use
    /// while any [`Context`] is held. Unused and with no user's context left
    /// in it, it closes at once.
    pub unload_idle_after: Duration,
    /// Checks every page and frame each browser loads; see [`guard`].
    pub navigation: NavigationCheck,
    /// Opens every connection each browser makes; see [`proxy`].
    pub connect: Connect,
}

impl std::fmt::Debug for ManagerOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ManagerOptions")
            .field("executable", &self.executable)
            .field("profiles_dir", &self.profiles_dir)
            .field("sandbox", &self.sandbox)
            .field("unload_idle_after", &self.unload_idle_after)
            .finish_non_exhaustive()
    }
}

/// Which browser to start.
#[derive(Debug, Clone)]
pub enum Executable {
    /// The browser at this path, such as a system Chrome, started with
    /// `--headless`.
    Path(PathBuf),
    /// The pinned chrome-headless-shell, downloaded on first use if it is not
    /// installed. Time limits on the download come from `client`.
    Pinned {
        install: Install,
        client: reqwest::Client,
    },
}

/// Why the [`Manager`] could not give out a context.
#[derive(Debug, thiserror::Error)]
pub enum ManagerError {
    /// Chrome for Testing has no chrome-headless-shell for this platform;
    /// use [`Executable::Path`] with a system Chrome there.
    #[error("there is no chrome-headless-shell build for this platform")]
    UnsupportedPlatform,
    #[error("could not install chrome-headless-shell: {0}")]
    Install(#[from] InstallError),
    /// The proxy the browser connects through could not start.
    #[error("could not start the browser's proxy: {0}")]
    Proxy(#[source] std::io::Error),
    #[error("could not create a browser profile in {}: {source}", path.display())]
    Profile {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The browser did not start. `problems` are the likely causes
    /// [`diagnose`] found on this host.
    #[error("could not start the browser: {error}")]
    Launch {
        executable: PathBuf,
        #[source]
        error: LaunchError,
        problems: Vec<Problem>,
    },
    /// The directory for unfinished downloads could not be made.
    #[error("could not make a directory for the browser's downloads: {0}")]
    Downloads(#[source] std::io::Error),
    #[error("could not create a browser context: {0}")]
    Context(#[from] CdpError),
    /// The browser started, but would not check the pages it loads, so it
    /// was closed.
    #[error("could not set up the browser's checks on the pages it loads: {0}")]
    Guard(CdpError),
    /// The browser did not answer within [`CONTEXT_CALL_LIMIT`]; it was
    /// closed, and the next call starts a new one.
    #[error("the browser did not answer within {limit:?} (CONTEXT_CALL_LIMIT), so it was closed")]
    Hung { limit: Duration },
}

/// Starts the browser when it is first needed and gives each user, keyed by
/// `K`, its own browser context: its own cookies, storage and cache. The
/// browser closes after [`ManagerOptions::unload_idle_after`] without use,
/// or as soon as its last context is released and none is held any more, and
/// starts again on the next [`Manager::context`]. Cloning is cheap and
/// shares the browser; dropping the last clone kills it, but may remove its
/// profile before it has exited, so shut down with [`Manager::close`].
///
/// Calls take turns: a call that has to start the browser, which on first
/// use includes downloading it, holds up the calls behind it, including
/// [`Manager::close`].
pub struct Manager<K> {
    core: Arc<Core<K, Chrome>>,
}

impl<K> Clone for Manager<K> {
    fn clone(&self) -> Self {
        Self {
            core: Arc::clone(&self.core),
        }
    }
}

impl<K> std::fmt::Debug for Manager<K> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Manager").finish_non_exhaustive()
    }
}

impl<K: Eq + Hash + Clone + Send + Sync + 'static> Manager<K> {
    pub fn new(options: ManagerOptions) -> Self {
        let unload_idle_after = options.unload_idle_after;
        Self {
            core: Core::new(Chrome { options }, unload_idle_after),
        }
    }

    /// `user`'s browser context, starting the browser first if it is not
    /// running. The browser stays open while the returned [`Context`] is
    /// held. Its downloads are denied.
    pub async fn context(&self, user: &K) -> Result<Context, ManagerError> {
        self.core.context(user).await
    }

    /// As [`Manager::context`], with what the context downloads saved to
    /// and reported by `downloads`. One that runs keeps the browser open,
    /// and is cancelled when `user` is released. A context keeps what it
    /// was created with, so pass the same `downloads` for every call.
    pub async fn context_saving(
        &self,
        user: &K,
        downloads: &Downloads,
    ) -> Result<Context, ManagerError> {
        self.core.context_saving(user, Some(downloads)).await
    }

    /// `user`'s browser context from an earlier call, tabs and all, if the
    /// browser that has it still runs. Never starts the browser.
    pub async fn existing_context(&self, user: &K) -> Option<Context> {
        self.core.existing_context(user).await
    }

    /// Disposes of `user`'s browser context, closing its tabs, such as when
    /// the user's session ends. The browser closes after its last one, without
    /// this call waiting for it.
    pub async fn release(&self, user: &K) {
        self.core.release(user).await;
    }

    /// Closes the browser, if it is running. The next
    /// [`Manager::context`] starts it again.
    pub async fn close(&self) {
        self.core.close().await;
    }
}

/// A user's browser context and the connection to reach it.
#[derive(Debug)]
pub struct Context {
    connection: Connection,
    id: BrowserContextId,
    opened: Opened,
    _lease: Lease,
}

impl Context {
    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    pub fn id(&self) -> &BrowserContextId {
        &self.id
    }

    pub fn opened(&self) -> Opened {
        self.opened
    }
}

/// How [`Manager::context`] came by a context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opened {
    /// The user had none, so one was created.
    New,
    /// The user's context from an earlier call, tabs and all.
    Reused,
    /// The user's earlier context was lost with its tabs, because the
    /// browser closed while idle or exited; this one is new.
    Replaced,
}

/// What the manager needs to start a browser. [`Chrome`] starts
/// chrome-headless-shell; tests start a fake one over in-process pipes.
pub(crate) trait Engine: Send + Sync + 'static {
    type Browser: Running;

    fn launch(&self) -> impl Future<Output = Result<Self::Browser, ManagerError>> + Send;
}

/// A browser an [`Engine`] started.
pub(crate) trait Running: Send + Sync + 'static {
    fn connection(&self) -> &Connection;

    /// Closes the browser and waits for it to exit.
    fn close(self) -> impl Future<Output = ()> + Send;
}

struct Chrome {
    options: ManagerOptions,
}

/// A launched chrome-headless-shell, the proxy it connects through, and its
/// profile, which is removed once the browser is gone: `browser` drops
/// first.
struct Launched {
    browser: Browser,
    _proxy: Proxy,
    _profile: tempfile::TempDir,
}

impl Engine for Chrome {
    type Browser = Launched;

    async fn launch(&self) -> Result<Launched, ManagerError> {
        let executable = match &self.options.executable {
            Executable::Path(path) => path.clone(),
            Executable::Pinned { install, client } => {
                let platform = Platform::current().ok_or(ManagerError::UnsupportedPlatform)?;
                install.ensure(platform, client, |_| {}).await?
            }
        };
        let profiles_dir = &self.options.profiles_dir;
        let profile = std::fs::create_dir_all(profiles_dir)
            .and_then(|()| {
                tempfile::Builder::new()
                    .prefix("profile-")
                    .tempdir_in(profiles_dir)
            })
            .map_err(|source| ManagerError::Profile {
                path: profiles_dir.clone(),
                source,
            })?;
        let proxy = Proxy::start(Arc::clone(&self.options.connect))
            .await
            .map_err(ManagerError::Proxy)?;
        let mut launch = LaunchOptions::new(&executable, profile.path());
        launch.sandbox = self.options.sandbox;
        launch.extra_args.extend(proxy.switches());
        if let Executable::Path(_) = &self.options.executable {
            // A full Chrome opens a window without it, and fails on a host
            // with no display; chrome-headless-shell accepts it as well.
            launch.extra_args.push("--headless".to_owned());
        }
        match launch.sandbox {
            Sandbox::Enabled => {}
            Sandbox::Disabled => tracing::warn!("starting the browser without Chrome's sandbox"),
        }
        match Browser::launch(&launch).await {
            Ok(browser) => {
                let guarded =
                    guard::install(browser.connection(), Arc::clone(&self.options.navigation))
                        .await;
                let launched = Launched {
                    browser,
                    _proxy: proxy,
                    _profile: profile,
                };
                match guarded {
                    Ok(()) => Ok(launched),
                    Err(error) => {
                        launched.close().await;
                        Err(ManagerError::Guard(error))
                    }
                }
            }
            Err(error) => {
                // Only a browser that died while starting can have a cause on
                // the host; one that could not be run, or hung, has none.
                let problems = match &error {
                    LaunchError::Exited { status } => {
                        let mut problems = diagnose(&executable, self.options.sandbox).await;
                        problems.retain(|problem| could_cause(problem, *status));
                        problems
                    }
                    LaunchError::Pipe(_)
                    | LaunchError::Spawn { .. }
                    | LaunchError::Handshake(_)
                    | LaunchError::HandshakeTimeout { .. } => Vec::new(),
                };
                Err(ManagerError::Launch {
                    executable,
                    error,
                    problems,
                })
            }
        }
    }
}

/// Whether `problem` could have ended a browser that exited with `status`
/// while starting. A sandbox that cannot create its user namespace ends
/// Chrome with `SIGTRAP`, so any other exit rules that out, even on a host
/// that restricts user namespaces.
fn could_cause(problem: &Problem, status: std::process::ExitStatus) -> bool {
    match problem {
        Problem::MissingLibraries(_) => true,
        Problem::UserNamespacesRestricted => {
            #[cfg(unix)]
            {
                use std::os::unix::process::ExitStatusExt;
                status.signal() == Some(libc::SIGTRAP)
            }
            #[cfg(not(unix))]
            {
                let _ = status;
                true
            }
        }
    }
}

impl Running for Launched {
    fn connection(&self) -> &Connection {
        self.browser.connection()
    }

    async fn close(self) {
        let Self {
            browser,
            _proxy,
            _profile,
        } = self;
        browser.close().await;
    }
}

/// The manager's state behind its cheap handle, generic over the engine so
/// tests can drive it without a real browser.
pub(crate) struct Core<K, E: Engine> {
    engine: E,
    unload_idle_after: Duration,
    activity: Arc<Activity>,
    state: tokio::sync::Mutex<State<K, E::Browser>>,
    /// How many browsers taken out of `state` are still closing, which
    /// [`Core::close`] waits out.
    closing: tokio::sync::watch::Sender<usize>,
}

struct State<K, B> {
    running: Option<B>,
    /// Counts launches; the running browser, if any, is the latest.
    generation: u64,
    contexts: HashMap<K, Held>,
}

impl<K, B> State<K, B> {
    /// Whether any user has a context in the latest launch. Those of earlier
    /// ones are only remembered, to tell their users they were replaced.
    fn has_context(&self) -> bool {
        self.contexts
            .values()
            .any(|held| held.generation == self.generation)
    }
}

/// A user's context, and the launch it belongs to.
struct Held {
    id: BrowserContextId,
    generation: u64,
    /// Follows its downloads, when they are saved, until it is let go.
    monitor: Option<Monitor>,
}

/// What [`Core::unload_if_idle`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IdleCheck {
    /// The browser closed, idle or with no context left.
    Unloaded,
    /// The browser is in use, or idle for less than the limit; check again
    /// at this instant.
    Wait(Instant),
    /// That launch of the browser is already gone.
    Gone,
}

impl<K: Eq + Hash + Clone + Send + Sync + 'static, E: Engine> Core<K, E> {
    pub(crate) fn new(engine: E, unload_idle_after: Duration) -> Arc<Self> {
        Arc::new(Self {
            engine,
            unload_idle_after,
            activity: Arc::new(Activity::default()),
            state: tokio::sync::Mutex::new(State {
                running: None,
                generation: 0,
                contexts: HashMap::new(),
            }),
            closing: tokio::sync::watch::Sender::new(0),
        })
    }

    /// `user`'s context. The work runs in a task of its own, so a caller
    /// that gives up partway does not leave a context the browser created
    /// and the manager never recorded: the task records it, and the user's
    /// next call gets it back.
    pub(crate) async fn context_saving(
        self: &Arc<Self>,
        user: &K,
        downloads: Option<&Downloads>,
    ) -> Result<Context, ManagerError> {
        let core = Arc::clone(self);
        let user = user.clone();
        let downloads = downloads.cloned();
        detached(async move { core.open_context(&user, downloads).await }).await
    }

    /// `user`'s context, with its downloads denied.
    pub(crate) async fn context(self: &Arc<Self>, user: &K) -> Result<Context, ManagerError> {
        self.context_saving(user, /*downloads*/ None).await
    }

    async fn open_context(
        self: &Arc<Self>,
        user: &K,
        downloads: Option<Downloads>,
    ) -> Result<Context, ManagerError> {
        // Leased before the browser is started, so it cannot close as idle
        // while this call waits for it.
        let lease = self.activity.lease();
        let mut state = self.state.lock().await;
        let (connection, generation) = self.running(&mut state).await?;
        let opened = match state.contexts.get(user) {
            Some(held) if held.generation == generation => {
                return Ok(Context {
                    connection,
                    id: held.id.clone(),
                    opened: Opened::Reused,
                    _lease: lease,
                });
            }
            Some(_) => Opened::Replaced,
            None => Opened::New,
        };
        let incoming = downloads
            .map(|downloads| {
                let incoming = Incoming::prepare(&connection, &downloads)?;
                let behavior = DownloadBehavior::AllowAndName {
                    download_path: incoming.path()?,
                    events_enabled: true,
                };
                Ok::<_, std::io::Error>((downloads, incoming, behavior))
            })
            .transpose()
            .map_err(ManagerError::Downloads)?;
        // A full Chrome run as `Executable::Path` would save a page's
        // downloads to the user's own Downloads folder.
        let behavior = incoming
            .as_ref()
            .map_or(DownloadBehavior::Deny, |(_, _, behavior)| behavior.clone());
        let created = tokio::time::timeout(CONTEXT_CALL_LIMIT, async {
            let id = connection
                .call(&CreateBrowserContext {})
                .await?
                .browser_context_id;
            let set = connection
                .call(&SetDownloadBehavior {
                    behavior,
                    browser_context_id: id.clone(),
                })
                .await;
            if let Err(error) = set {
                // Not handed out, so not kept either.
                let _ = connection
                    .call(&DisposeBrowserContext {
                        browser_context_id: id,
                    })
                    .await;
                return Err(error);
            }
            Ok::<_, CdpError>(id)
        })
        .await;
        let created = match created {
            Ok(created) => created?,
            Err(_) => {
                let hung = state.running.take().map(|browser| self.closing(browser));
                drop(state);
                if let Some(hung) = hung {
                    hung.close().await;
                }
                return Err(ManagerError::Hung {
                    limit: CONTEXT_CALL_LIMIT,
                });
            }
        };
        let id = created;
        let monitor = incoming.map(|(downloads, incoming, _)| {
            let activity = Arc::clone(&self.activity);
            Monitor::start(
                connection.clone(),
                id.clone(),
                incoming,
                downloads,
                move || activity.lease(),
            )
        });
        state.contexts.insert(
            user.clone(),
            Held {
                id: id.clone(),
                generation,
                monitor,
            },
        );
        Ok(Context {
            connection,
            id,
            opened,
            _lease: lease,
        })
    }

    /// The running browser's connection and generation, starting it first
    /// if none is running or the last one exited.
    async fn running(
        self: &Arc<Self>,
        state: &mut State<K, E::Browser>,
    ) -> Result<(Connection, u64), ManagerError> {
        if let Some(browser) = state.running.take() {
            let Some(reason) = browser.connection().closed() else {
                let connection = browser.connection().clone();
                state.running = Some(browser);
                return Ok((connection, state.generation));
            };
            let generation = state.generation;
            tracing::warn!(generation, %reason, "the browser closed unexpectedly; starting it again");
            self.closing(browser).close().await;
        }
        let browser = self.engine.launch().await?;
        let connection = browser.connection().clone();
        state.generation += 1;
        let generation = state.generation;
        state.running = Some(browser);
        tracing::info!(generation, "started the browser");
        tokio::spawn(unload_when_idle(
            Arc::downgrade(self),
            generation,
            later(Instant::now(), self.unload_idle_after),
            self.activity.let_go.subscribe(),
        ));
        Ok((connection, generation))
    }

    pub(crate) async fn existing_context(&self, user: &K) -> Option<Context> {
        let state = self.state.lock().await;
        let browser = state.running.as_ref()?;
        let held = state.contexts.get(user)?;
        if held.generation != state.generation || browser.connection().closed().is_some() {
            return None;
        }
        Some(Context {
            connection: browser.connection().clone(),
            id: held.id.clone(),
            opened: Opened::Reused,
            // Leased under the state's lock, so the browser cannot close as
            // idle in between.
            _lease: self.activity.lease(),
        })
    }

    /// Disposes of `user`'s context, in a task of its own for the reason
    /// [`Core::context`] gives.
    pub(crate) async fn release(self: &Arc<Self>, user: &K) {
        let core = Arc::clone(self);
        let user = user.clone();
        detached(async move { core.dispose(&user).await }).await;
    }

    async fn dispose(&self, user: &K) {
        let mut state = self.state.lock().await;
        let Some(held) = state.contexts.remove(user) else {
            return;
        };
        // It may have been the browser's last. The check this wakes waits
        // for the state's lock, so it comes after the disposal.
        self.activity.let_go.send_replace(());
        if let Some(monitor) = &held.monitor {
            monitor.release();
        }
        // A context from an earlier launch went with that browser.
        if let Some(browser) = &state.running {
            if state.generation == held.generation {
                let dispose = DisposeBrowserContext {
                    browser_context_id: held.id.clone(),
                };
                let disposed =
                    tokio::time::timeout(CONTEXT_CALL_LIMIT, browser.connection().call(&dispose))
                        .await;
                match disposed {
                    Ok(Ok(_)) => {}
                    Ok(Err(error)) => {
                        tracing::warn!(%error, "could not dispose of a browser context");
                    }
                    Err(_) => {
                        tracing::warn!(limit = ?CONTEXT_CALL_LIMIT, "the browser did not dispose of a context in time; closing it");
                        if let Some(hung) = state.running.take() {
                            let hung = self.closing(hung);
                            drop(state);
                            hung.close().await;
                        }
                    }
                }
            }
        }
    }

    /// The running browser's launch, for tests to check it for idleness.
    #[cfg(test)]
    pub(crate) async fn generation(&self) -> Option<u64> {
        let state = self.state.lock().await;
        state.running.as_ref().map(|_| state.generation)
    }

    /// Closes the running browser, and waits for any other this manager is
    /// closing, as when it went idle, so no browser is left exiting. The
    /// close runs in a task of its own, so a caller that gives up does not
    /// leave the browser half closed and uncounted.
    pub(crate) async fn close(self: &Arc<Self>) {
        let core = Arc::clone(self);
        detached(async move { core.shut_down().await }).await;
    }

    async fn shut_down(&self) {
        let mut state = self.state.lock().await;
        if let Some(browser) = state.running.take() {
            self.closing(browser).close().await;
            tracing::info!(generation = state.generation, "closed the browser");
        }
        drop(state);
        let _ = self
            .closing
            .subscribe()
            .wait_for(|closing| *closing == 0)
            .await;
    }

    /// `browser`, counted as closing until it has.
    fn closing(&self, browser: E::Browser) -> Closing<'_, E::Browser> {
        self.closing.send_modify(|closing| *closing += 1);
        Closing {
            browser: Some(browser),
            count: &self.closing,
        }
    }

    /// Closes launch `generation` of the browser if nothing has held a
    /// context for [`ManagerOptions::unload_idle_after`] as of `now`, or
    /// nothing holds one and no user has one: what a browser keeps for a user
    /// goes with their context, so there is nothing left to wait for.
    pub(crate) async fn unload_if_idle(&self, generation: u64, now: Instant) -> IdleCheck {
        let mut state = self.state.lock().await;
        if state.running.is_none() || state.generation != generation {
            return IdleCheck::Gone;
        }
        let limit = if state.has_context() {
            self.unload_idle_after
        } else {
            Duration::ZERO
        };
        let idle = {
            // Under the lock a lease takes, so a call that leases the
            // browser either comes before this check, which sees it, or
            // after the browser is taken, and starts a new one.
            let usage = self.activity.lock();
            if usage.leases > 0 {
                return IdleCheck::Wait(later(now, self.unload_idle_after));
            }
            // Compared as durations, so a limit too long for an `Instant`
            // to reach never closes the browser early, and the next check is
            // scheduled from now, so it is never in the past.
            let idle_for = now.saturating_duration_since(usage.last_used);
            if idle_for < limit {
                return IdleCheck::Wait(later(now, limit - idle_for));
            }
            state.running.take().map(|browser| self.closing(browser))
        };
        // Closed outside the lock, so a call that arrives meanwhile starts a
        // new browser instead of waiting out this one's exit.
        drop(state);
        if let Some(idle) = idle {
            idle.close().await;
        }
        tracing::info!(generation, idle_limit = ?limit, "closed the unused browser");
        IdleCheck::Unloaded
    }
}

/// Closes launch `generation` once it has been idle long enough or has no
/// context left, checking at `deadline` and whenever `let_go` says one was
/// let go. It holds the manager weakly, so dropping the manager still kills
/// the browser.
async fn unload_when_idle<K, E>(
    core: Weak<Core<K, E>>,
    generation: u64,
    mut deadline: Instant,
    mut let_go: tokio::sync::watch::Receiver<()>,
) where
    K: Eq + Hash + Clone + Send + Sync + 'static,
    E: Engine,
{
    loop {
        tokio::select! {
            () = tokio::time::sleep_until(deadline) => {}
            // It fails only once the manager is gone, as the upgrade finds.
            _ = let_go.changed() => {}
        }
        let Some(core) = core.upgrade() else {
            return;
        };
        match core.unload_if_idle(generation, Instant::now()).await {
            IdleCheck::Wait(next) => deadline = next,
            IdleCheck::Unloaded | IdleCheck::Gone => return,
        }
    }
}

/// When to check next for an idle limit of `after` from `instant`: then, or
/// a year on when that is beyond what an [`Instant`] holds, as for a limit
/// of centuries. Only a schedule: the check itself compares durations.
fn later(instant: Instant, after: Duration) -> Instant {
    const YEAR: Duration = Duration::from_secs(365 * 24 * 60 * 60);
    instant.checked_add(after).unwrap_or(instant + YEAR)
}

/// How many contexts are held, and since when none has been.
#[derive(Debug)]
struct Activity {
    usage: Mutex<Usage>,
    /// Sent as the last lease is dropped, and as a context is let go of:
    /// whichever comes last may leave a browser nobody has a use for.
    let_go: tokio::sync::watch::Sender<()>,
}

#[derive(Debug)]
struct Usage {
    leases: usize,
    last_used: Instant,
}

impl Default for Activity {
    fn default() -> Self {
        Self {
            usage: Mutex::new(Usage {
                leases: 0,
                last_used: Instant::now(),
            }),
            let_go: tokio::sync::watch::Sender::new(()),
        }
    }
}

impl Activity {
    fn lease(self: &Arc<Self>) -> Lease {
        let mut usage = self.lock();
        usage.leases += 1;
        usage.last_used = Instant::now();
        Lease(Arc::clone(self))
    }

    /// The critical sections only add, subtract and copy, so a poisoned lock
    /// holds nothing half-updated.
    fn lock(&self) -> std::sync::MutexGuard<'_, Usage> {
        self.usage.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A browser being closed, counted in [`Core::closing`] until it has, or
/// until its close is dropped, which drops the browser and with it the
/// process.
struct Closing<'a, B: Running> {
    browser: Option<B>,
    count: &'a tokio::sync::watch::Sender<usize>,
}

impl<B: Running> Closing<'_, B> {
    async fn close(mut self) {
        if let Some(browser) = self.browser.take() {
            browser.close().await;
        }
    }
}

impl<B: Running> Drop for Closing<'_, B> {
    fn drop(&mut self) {
        self.count.send_modify(|closing| *closing -= 1);
    }
}

/// Runs `work` in a task of its own and returns what it does, so dropping
/// the caller does not stop it partway. A panic in it resumes here.
async fn detached<T: Send + 'static>(work: impl Future<Output = T> + Send + 'static) -> T {
    match tokio::spawn(work).await {
        Ok(done) => done,
        Err(error) => match error.try_into_panic() {
            Ok(panic) => std::panic::resume_unwind(panic),
            // Only a runtime shutting down cancels the task, and it drops
            // this caller with it.
            Err(error) => unreachable!("the manager's task was cancelled: {error}"),
        },
    }
}

/// Keeps the browser in use while held.
#[derive(Debug)]
struct Lease(Arc<Activity>);

impl Drop for Lease {
    fn drop(&mut self) {
        let mut usage = self.0.lock();
        usage.leases -= 1;
        usage.last_used = Instant::now();
        let last = usage.leases == 0;
        drop(usage);
        if last {
            self.0.let_go.send_replace(());
        }
    }
}

#[cfg(test)]
#[path = "manager_tests.rs"]
mod tests;
