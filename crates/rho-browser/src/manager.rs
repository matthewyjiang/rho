//! One browser shared by many users, such as rho's sessions. It starts on
//! first use, gives each user a browser context of its own, starts again
//! after it exits, and closes once nothing has used it for a while.

use crate::cdp::target::{CreateBrowserContext, DisposeBrowserContext};
use crate::cdp::BrowserContextId;
use crate::diagnose::{diagnose, Problem};
use crate::install::{Install, InstallError, Platform};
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
#[derive(Debug, Clone)]
pub struct ManagerOptions {
    pub executable: Executable,
    /// Where each launch gets a fresh, empty profile, removed once that
    /// browser closes.
    pub profiles_dir: PathBuf,
    pub sandbox: Sandbox,
    /// How long the browser may go unused before it is closed. It is in use
    /// while any [`Context`] is held.
    pub unload_idle_after: Duration,
}

/// Which browser to start.
#[derive(Debug, Clone)]
pub enum Executable {
    /// The browser at this path, such as a system Chrome.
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
    #[error("could not create a browser context: {0}")]
    Context(#[from] CdpError),
    /// The browser did not answer within [`CONTEXT_CALL_LIMIT`]; it was
    /// closed, and the next call starts a new one.
    #[error("the browser did not answer within {limit:?} (CONTEXT_CALL_LIMIT), so it was closed")]
    Hung { limit: Duration },
}

/// Starts the browser when it is first needed and gives each user, keyed by
/// `K`, its own browser context: its own cookies, storage and cache. The
/// browser closes after [`ManagerOptions::unload_idle_after`] without use,
/// and starts again on the next [`Manager::context`]. Cloning is cheap and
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
    /// held.
    pub async fn context(&self, user: &K) -> Result<Context, ManagerError> {
        self.core.context(user).await
    }

    /// Disposes of `user`'s browser context, closing its tabs, such as when
    /// the user's session ends.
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

/// A launched chrome-headless-shell and its profile, which is removed once
/// the browser is gone: `browser` drops first.
struct Launched {
    browser: Browser,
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
        let mut launch = LaunchOptions::new(&executable, profile.path());
        launch.sandbox = self.options.sandbox;
        match launch.sandbox {
            Sandbox::Enabled => {}
            Sandbox::Disabled => tracing::warn!("starting the browser without Chrome's sandbox"),
        }
        match Browser::launch(&launch).await {
            Ok(browser) => Ok(Launched {
                browser,
                _profile: profile,
            }),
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
        let Self { browser, _profile } = self;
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
}

struct State<K, B> {
    running: Option<B>,
    /// Counts launches; the running browser, if any, is the latest.
    generation: u64,
    contexts: HashMap<K, Held>,
}

/// A user's context, and the launch it belongs to.
struct Held {
    id: BrowserContextId,
    generation: u64,
}

/// What [`Core::unload_if_idle`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IdleCheck {
    /// The browser closed, idle.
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
        })
    }

    pub(crate) async fn context(self: &Arc<Self>, user: &K) -> Result<Context, ManagerError> {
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
        let created = tokio::time::timeout(
            CONTEXT_CALL_LIMIT,
            connection.call(&CreateBrowserContext {}),
        )
        .await;
        let created = match created {
            Ok(created) => created?,
            Err(_) => {
                let hung = state.running.take();
                drop(state);
                if let Some(browser) = hung {
                    browser.close().await;
                }
                return Err(ManagerError::Hung {
                    limit: CONTEXT_CALL_LIMIT,
                });
            }
        };
        let id = created.browser_context_id;
        state.contexts.insert(
            user.clone(),
            Held {
                id: id.clone(),
                generation,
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
            browser.close().await;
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
        ));
        Ok((connection, generation))
    }

    pub(crate) async fn release(&self, user: &K) {
        let mut state = self.state.lock().await;
        let Some(held) = state.contexts.remove(user) else {
            return;
        };
        // A context from an earlier launch went with that browser.
        if let Some(browser) = &state.running {
            if state.generation == held.generation {
                let dispose = DisposeBrowserContext {
                    browser_context_id: held.id,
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

    pub(crate) async fn close(&self) {
        let mut state = self.state.lock().await;
        if let Some(browser) = state.running.take() {
            browser.close().await;
            tracing::info!(generation = state.generation, "closed the browser");
        }
    }

    /// Closes launch `generation` of the browser if nothing has held a
    /// context for [`ManagerOptions::unload_idle_after`] as of `now`.
    pub(crate) async fn unload_if_idle(&self, generation: u64, now: Instant) -> IdleCheck {
        let mut state = self.state.lock().await;
        if state.running.is_none() || state.generation != generation {
            return IdleCheck::Gone;
        }
        let Some(idle_since) = self.activity.idle_since() else {
            return IdleCheck::Wait(later(now, self.unload_idle_after));
        };
        let deadline = later(idle_since, self.unload_idle_after);
        if now < deadline {
            return IdleCheck::Wait(deadline);
        }
        let idle = state.running.take();
        // Closed outside the lock, so a call that arrives meanwhile starts a
        // new browser instead of waiting out this one's exit.
        drop(state);
        if let Some(browser) = idle {
            browser.close().await;
        }
        tracing::info!(
            generation,
            unload_idle_after = ?self.unload_idle_after,
            "closed the idle browser"
        );
        IdleCheck::Unloaded
    }
}

/// Closes launch `generation` once it has been idle long enough, checking
/// first at `deadline`. It holds the manager weakly, so dropping the
/// manager still kills the browser.
async fn unload_when_idle<K, E>(core: Weak<Core<K, E>>, generation: u64, mut deadline: Instant)
where
    K: Eq + Hash + Clone + Send + Sync + 'static,
    E: Engine,
{
    loop {
        tokio::time::sleep_until(deadline).await;
        let Some(core) = core.upgrade() else {
            return;
        };
        match core.unload_if_idle(generation, Instant::now()).await {
            IdleCheck::Wait(next) => deadline = next,
            IdleCheck::Unloaded | IdleCheck::Gone => return,
        }
    }
}

/// `after` past `instant`, or a year past it when that is beyond what an
/// [`Instant`] holds, as for an idle limit of centuries.
fn later(instant: Instant, after: Duration) -> Instant {
    const YEAR: Duration = Duration::from_secs(365 * 24 * 60 * 60);
    instant.checked_add(after).unwrap_or(instant + YEAR)
}

/// How many contexts are held, and since when none has been.
#[derive(Debug)]
struct Activity {
    usage: Mutex<Usage>,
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

    /// When the last context was let go, or `None` while one is held.
    fn idle_since(&self) -> Option<Instant> {
        let usage = self.lock();
        (usage.leases == 0).then_some(usage.last_used)
    }

    /// The critical sections only add, subtract and copy, so a poisoned lock
    /// holds nothing half-updated.
    fn lock(&self) -> std::sync::MutexGuard<'_, Usage> {
        self.usage.lock().unwrap_or_else(PoisonError::into_inner)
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
    }
}

#[cfg(test)]
#[path = "manager_tests.rs"]
mod tests;
