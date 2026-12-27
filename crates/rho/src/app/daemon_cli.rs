//! CLI handler for `rho daemon`.
//!
//! `rho daemon run` wires the daemon host (`app::daemon_host`) to the generic
//! transport (`crate::daemon`). It reads the logging environment (`RHO_LOG`,
//! `JOURNAL_STREAM`); [`DaemonPaths::of_this_process`] reads where the
//! daemon's files go (`RHO_HOME`, `XDG_RUNTIME_DIR`). `start` is the clients' ensure
//! running path ([`connect`]) as a command; `status` and `stop` never start a
//! daemon. `restart` re-executes the running daemon in place (#1713), as a
//! replaced executable does once the daemon is idle.

use crate::cli::{Cli, Command, DaemonCommand};

use {
    super::{
        config_repository::ConfigRepository,
        daemon_host::{DaemonHost, JobRecords, UNLOAD_IDLE_AFTER},
        daemon_http,
        daemon_listen::Follower,
        daemon_start_report::StartReport,
    },
    crate::credential_store::under_way,
    crate::daemon::{
        self, AfterStop, ConnectAs, DaemonPaths, Ending, Executable, Handed, Served, Shutdown,
        StopRequests, DAEMON_RESTART_TIMEOUT,
    },
    crate::logging::{self, LogSink},
    anyhow::Context,
    rho_protocol::{
        methods, AwayReason, ClientError, DaemonStatus, DaemonStatusAnswer, JobListParams,
        JobSummary, PendingUpgrade, RestartParams, StatusParams, VersionMismatch,
    },
    std::{ffi::OsString, path::PathBuf, sync::Arc, time::Duration},
};

pub(super) async fn run(command: Option<DaemonCommand>, cli: &Cli) -> anyhow::Result<()> {
    let paths = DaemonPaths::of_this_process()?;
    let run = DaemonCommand::Run {
        unload_idle_after: None,
        exec_handoff: None,
    };
    match command.unwrap_or(run) {
        DaemonCommand::Run {
            unload_idle_after,
            exec_handoff,
        } => {
            let unload_idle_after = unload_idle_after.unwrap_or(UNLOAD_IDLE_AFTER);
            run_foreground(&paths, unload_idle_after, exec_handoff.as_deref()).await
        }
        DaemonCommand::Start { json } => start(json).await,
        DaemonCommand::Status { json } => status(&paths, json).await,
        DaemonCommand::Stop => {
            daemon::stop(&paths, AfterStop::Nothing).await?;
            if let Some(unit) = daemon_http::setup::kept_running_by() {
                eprintln!(
                    "{unit} starts it again within a minute; `rho daemon service off` ends that"
                );
            }
            Ok(())
        }
        DaemonCommand::Service { command } => {
            tokio::task::spawn_blocking(move || daemon_http::setup::service(&command)).await?
        }
        DaemonCommand::Restart => restart(&paths).await,
        DaemonCommand::Serve(args) => daemon_http::cli::serve(&args, cli).await,
        DaemonCommand::Token { command } => daemon_http::cli::token(&command, cli),
        DaemonCommand::Bridge { command } => daemon_http::cli::bridge(&command, cli).await,
        DaemonCommand::CliProxyApi { command } => {
            use crate::{cli::ProxyMonitorCommand, usage_limits::cliproxyapi};
            anyhow::ensure!(
                cli.config.is_none(),
                "monitoring uses the daemon's config, not --config"
            );
            match command {
                ProxyMonitorCommand::Setup => {
                    eprintln!("This daemon's /limits will query all current and future eligible accounts.\nTrust the v8 service and its plugins. It can contact Claude and Codex for usage.\nIf a CLIProxyAPI inference profile is configured, use its management service: paired frontends that can use its models can read and refresh this quota. Without a profile, monitoring stays local.\nThis monitor stays on that service even if you change inference providers.");
                    use super::secret_input::read_for;
                    let snapshot = cliproxyapi::Snapshot::inspect().await?;
                    anyhow::ensure!(snapshot.state() == rho_protocol::MonitorState::Off, "monitoring is already configured; use rho daemon cliproxyapi forget before replacing it");
                    if let Some(base) = &snapshot.base {
                        eprintln!("Inference profile: {base}");
                    }
                    let root = read_for(
                        "management URL ending in /management.html or /v8/management",
                        "preview",
                    )
                    .await?;
                    let setup = cliproxyapi::Setup::prepare(snapshot, &root)?;
                    eprintln!(
                        "Test management access at {} (read only, no save)",
                        setup.destination()
                    );
                    let key = read_for("dedicated management key", "test").await?;
                    let ready = setup
                        .validate(key)
                        .await?
                        .map_err(|failure| anyhow::anyhow!("{}", monitor_failure(failure)))?;
                    eprintln!(
                        "Quota monitoring: {} eligible, {} skipped",
                        ready.eligible, ready.skipped
                    );
                    anyhow::ensure!(
                        read_for("enable to turn on monitoring", "confirm").await? == "enable",
                        "cancelled"
                    );
                    if ready.enable().await?.cleanup_pending {
                        eprintln!("credential cleanup pending; check the daemon credential store");
                    }
                    println!("enabled CLIProxyAPI monitoring for this daemon");
                }
                ProxyMonitorCommand::Forget => {
                    cliproxyapi::forget()?;
                    println!("CLIProxyAPI monitoring is off for this daemon");
                }
            }
            Ok(())
        }
        DaemonCommand::Push { command } => crate::app::push::cli::push(&command).await,
    }
}

fn monitor_failure(failure: rho_protocol::MonitorFailure) -> String {
    use rho_protocol::MonitorFailure::*;
    match failure {
        TooLarge {
            budget,
            limit,
            observed,
        } => return format!("{budget}: {observed} B > {limit} B"),
        TimedOut { seconds } => return format!("management test exceeded {seconds} s"),
        Certificate => {
            "certificate verification failed; check the hostname, validity, chain \
             and daemon trust store"
        }
        Connection => {
            "connection failed; check the address, port and network from the daemon machine"
        }
        Denied => "access denied; check the management key and access rules",
        Unsupported => "no eligible accounts; check the management URL and v8 quota support",
        Redirect => "redirect refused; use the final management address",
        RateLimited => "rate limited; retry later",
        Incomplete => "incomplete account list; check the management service",
        _ => "management check failed; check the service",
    }
    .into()
}

/// Why [`connect`] reached no daemon: the socket path is over the
/// platform's limit, the daemon could not start or did not accept
/// connections in time (the reason names its log file), or its protocol
/// is incompatible (the reason says which side to change and, for an older
/// daemon someone is using, what a restart would cost).
#[derive(Debug, thiserror::Error)]
#[error("could not reach the rho daemon: {reason}; see https://matthewyjiang.github.io/rho/daemon")]
pub(crate) struct Unreachable {
    reason: String,
    /// The handshake's failure, when a daemon was there but it failed.
    handshake: Option<Box<ClientError>>,
}

impl Unreachable {
    fn new(reason: String) -> Self {
        Self {
            reason,
            handshake: None,
        }
    }

    fn of_connect(error: daemon::ConnectError) -> Self {
        Self {
            reason: error.to_string(),
            handshake: error.into_handshake().map(Box::new),
        }
    }

    pub(super) fn of_spawn(error: daemon::SpawnError) -> Self {
        Self {
            reason: error.to_string(),
            handshake: error.into_handshake().map(Box::new),
        }
    }

    /// Whether a daemon runs that this build cannot talk to, so connecting
    /// again would fail the same.
    pub(crate) fn is_incompatible(&self) -> bool {
        self.handshake()
            .is_some_and(daemon::is_incompatible_handshake)
    }

    /// What failed, without how to look into it.
    pub(crate) fn reason(&self) -> &str {
        &self.reason
    }

    /// What the daemon said when it refused the handshake over its
    /// protocol version, if that is why it was not reached.
    pub(super) fn mismatch(&self) -> Option<VersionMismatch> {
        match self.handshake()? {
            ClientError::VersionMismatch(mismatch) => Some(*mismatch),
            _ => None,
        }
    }

    /// How the handshake with the daemon failed, if that is why it was not
    /// reached.
    pub(crate) fn handshake(&self) -> Option<&ClientError> {
        self.handshake.as_deref()
    }
}

/// Whether connecting may start the daemon.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Reach {
    /// Start one when none runs, as the commands that are its clients do.
    #[default]
    StartIfNeeded,
    /// Only reach one already running, as an agent's `sessions` tool does:
    /// a tool call never starts a long-lived daemon on its own.
    Running,
}

/// Connects to this rho home's daemon, starting one when none runs, for
/// the commands that answer no session's requests: `rho run --detach`,
/// `rho login`, and `rho daemon start`.
pub(super) async fn connect() -> Result<daemon::Connection, Unreachable> {
    connect_with(Reach::StartIfNeeded, ConnectAs::Command).await
}

/// Opens a raw stream to this rho home's daemon without performing `rho/hello`,
/// starting the daemon from the rho at `executable` first if none is
/// running. Used by `rho daemon serve` so remote WebSocket clients complete
/// the handshake end-to-end with the daemon. A bridge that runs from a copy
/// passes the installed rho, so the daemon runs from a copy of its own.
pub(super) async fn connect_raw_or_start(executable: PathBuf) -> anyhow::Result<daemon::RawStream> {
    let paths = DaemonPaths::of_this_process()?;
    match daemon::connect_raw(&paths).await {
        Ok(stream) => return Ok(stream),
        Err(daemon::ConnectError::NotRunning) => {}
        Err(error) => return Err(error.into()),
    }
    // Ensure the daemon is running via the standard serialized spawn path,
    // then open a fresh unhandshaken stream for the remote client.
    drop(connect_starting(&paths, executable, ConnectAs::Command).await?);
    Ok(daemon::connect_raw(&paths).await?)
}

/// Connects to this rho home's daemon as `reach` allows, declaring what
/// `connect_as` does.
pub(super) async fn connect_with(
    reach: Reach,
    connect_as: ConnectAs,
) -> Result<daemon::Connection, Unreachable> {
    let paths =
        DaemonPaths::of_this_process().map_err(|error| Unreachable::new(format!("{error:#}")))?;
    if reach == Reach::Running {
        return daemon::connect(&paths, connect_as.hello())
            .await
            .map_err(Unreachable::of_connect);
    }
    let executable = std::env::current_exe()
        .map_err(|error| Unreachable::new(format!("could not find the rho executable: {error}")))?;
    connect_starting(&paths, executable, connect_as).await
}

/// Connects to the daemon at `paths`, declaring what `connect_as` does,
/// starting one from the rho at `executable` when none runs.
async fn connect_starting(
    paths: &DaemonPaths,
    executable: PathBuf,
    connect_as: ConnectAs,
) -> Result<daemon::Connection, Unreachable> {
    let run_from = daemon::RunFrom::of(&executable);
    let spawner = daemon::ProcessSpawner::new(executable, run_from);
    daemon::connect_or_spawn(paths, connect_as.hello(), &CheckedSpawner(spawner))
        .await
        .map_err(Unreachable::of_spawn)
}

/// Connects to this rho home's daemon once it answers again after a
/// restart in place, waiting up to [`DAEMON_RESTART_TIMEOUT`], declaring
/// what `connect_as` does. Never starts one.
pub(super) async fn connect_restarted(
    connect_as: ConnectAs,
) -> Result<daemon::Connection, Unreachable> {
    let paths =
        DaemonPaths::of_this_process().map_err(|error| Unreachable::new(format!("{error:#}")))?;
    match tokio::time::timeout(
        DAEMON_RESTART_TIMEOUT,
        daemon::connect_restarting(&paths, connect_as.hello()),
    )
    .await
    {
        Ok(connected) => connected.map_err(Unreachable::of_connect),
        Err(_elapsed) => Err(Unreachable::new(format!(
            "it did not answer within DAEMON_RESTART_TIMEOUT ({DAEMON_RESTART_TIMEOUT:?}) of restarting"
        ))),
    }
}

/// Starts the daemon once this process's own credential store choice is one
/// rho knows. The daemon does not inherit `RHO_CREDENTIAL_STORE` (#1779),
/// but it refuses every session and sign-in of a client whose environment
/// names an unknown store, so a daemon is not started for one: the mistake
/// is reported here, at once. A client of a running daemon hears it from
/// that daemon at its first such request.
struct CheckedSpawner(daemon::ProcessSpawner);

impl daemon::DaemonSpawner for CheckedSpawner {
    fn check<'a>(&'a self, paths: &'a DaemonPaths) -> daemon::SpawnFuture<'a> {
        if let Err(error) = crate::credential_store::environment_backend() {
            let error = std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("RHO_CREDENTIAL_STORE in this environment: {error}"),
            );
            return Box::pin(std::future::ready(Err(error)));
        }
        self.0.check(paths)
    }

    fn spawn<'a>(&'a self, paths: &'a DaemonPaths) -> daemon::SpawnFuture<'a> {
        self.0.spawn(paths)
    }
}

/// Whether this invocation runs the daemon, which installs its own always-on
/// subscriber instead of the `RHO_LOG`-gated terminal one.
pub(super) fn runs_daemon(command: Option<&Command>) -> bool {
    matches!(
        command,
        Some(Command::Daemon {
            command: None | Some(DaemonCommand::Run { .. })
        })
    )
}

/// Runs the daemon until it stops, unloading each session once it sat idle
/// for `unload_idle_after`. A daemon restarted in place takes over its
/// predecessor's lock and socket from `handoff`, the token it was run with.
async fn run_foreground(
    paths: &DaemonPaths,
    unload_idle_after: Duration,
    handoff: Option<&str>,
) -> anyhow::Result<()> {
    // Without it the daemon runs on, only unable to restart in place.
    let executable = Executable::of_this_process()
        .inspect_err(|error| {
            tracing::warn!(%error, "could not find the daemon's executable; it cannot upgrade or restart in place");
        })
        .ok()
        .map(Arc::new);
    paths.prepare_runtime_dir()?;
    // Read once: changing the filter or the sink needs a daemon restart.
    let filter = std::env::var("RHO_LOG")
        .ok()
        .filter(|filter| !filter.trim().is_empty())
        .unwrap_or_else(|| "info".to_owned());
    let journald = std::env::var_os("JOURNAL_STREAM")
        .is_some_and(|stream| daemon::stderr_is_journal_stream(&stream));
    let sink = if journald {
        LogSink::Journal
    } else {
        let file = paths
            .open_log_file()
            .with_context(|| format!("could not open daemon log {}", paths.log_file.display()))?;
        LogSink::File(file)
    };
    logging::install(&filter, sink);
    daemon::raise_open_file_limit();
    // Every rho process refuses a store it does not know rather than pick
    // one, so the daemon does before serving anyone. An auto-spawned
    // daemon's stderr goes nowhere, so the log says why it stopped.
    let store_environment = crate::credential_store::environment_backend()
        .context("RHO_CREDENTIAL_STORE in the daemon's environment")
        .inspect_err(|error| tracing::error!(error = %format!("{error:#}"), "not starting"))?;
    // Before #1779 these set every session's trust; a unit that still
    // carries them would otherwise lose it without a word.
    if crate::workspace::ProjectTrusts::of_this_process()
        != crate::workspace::ProjectTrusts::UNTRUSTED
    {
        tracing::warn!(
            "RHO_TRUST_PROJECT_* in the daemon's environment grants nothing: each session takes the project trust of the client that opens it"
        );
    }
    // Likewise for credentials: before #1779 a key here signed every session
    // in. Custom providers' variables are known only once a config is read,
    // so this names the built-in ones, any `RHO_*_API_KEY`, and the ones
    // no provider owns.
    let credentials: Vec<String> = rho_providers::credential_env_vars()
        .into_iter()
        .chain(["GITHUB_TOKEN", "GH_TOKEN", "CODEX_ACCOUNT_ID"].map(str::to_owned))
        .filter(|variable| std::env::var_os(variable).is_some())
        .collect();
    if !credentials.is_empty() {
        tracing::warn!(
            variables = credentials.join(", "),
            "credential variables in the daemon's environment sign in no session: each session reads those of the client that opens it, else the credential store"
        );
    }
    // A panicking request handler is answered with an internal error, and an
    // auto-spawned daemon's stderr goes nowhere, so the log is the only place
    // the panic can surface.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!(%info, "daemon panicked");
        default_hook(info);
    }));

    let handed = match handoff {
        None => Handed {
            lock: daemon::acquire_lock(paths)?,
            socket: None,
            network: Vec::new(),
        },
        Some(handoff) => daemon::take_handoff(paths, handoff)
            .context("could not take over the restarted daemon's lock and socket")?,
    };
    let Handed {
        lock,
        socket: inherited,
        network: handed_network,
    } = handed;
    // Listen before the socket exists so an early request to stop still
    // shuts down cleanly.
    let mut stops = StopRequests::listen(paths)?;
    // Everything the host cannot do without is open before the socket is
    // published, so a client never reaches a daemon that cannot serve it.
    let jobs = JobRecords::open(&lock, &paths.state_dir).with_context(|| {
        format!(
            "could not open the daemon's job records in {}",
            paths.state_dir.display()
        )
    })?;
    let identity = crate::app::mesh::identity::load_or_create(
        &paths.state_dir,
        crate::app::daemon_http::device_pair::host_name,
    )?;
    let bound = match inherited {
        None => daemon::bind(paths, lock)?,
        Some(socket) => daemon::rebind(paths, lock, socket)?,
    };
    // Reads the config, which can wait for seconds while someone saves it.
    // So the daemon listens first: the client that started it gives up on
    // one that does not listen in time, but waits for the answer of one that
    // does, and no one is answered before this and the host's own read.
    open_credential_store();
    if !journald {
        eprintln!(
            "rho daemon running (pid {}); logs: {}",
            std::process::id(),
            paths.log_file.display()
        );
    }

    let shutdown = Shutdown::default();
    let network = Follower::read(&paths.state_dir);
    let host = Arc::new(
        DaemonHost::new(
            jobs,
            &paths.home,
            paths.socket.clone(),
            bound.started_at(),
            shutdown.clone(),
            store_environment,
            crate::app::mesh::identity::ThisMachine::new(paths.state_dir.clone(), identity),
        )
        .with_network(network.state()),
    );
    // Connections made meanwhile wait: serving starts after.
    host.recover_worktree_deletes().await;
    // Not awaited: a credential store that waits, as a keychain asking to
    // trust a new binary does, must not hold the daemon's start. Until it
    // reads, hellos don't name push.
    tokio::spawn({
        let host = Arc::clone(&host);
        async move { host.load_push().await }
    });
    let unloads = {
        let host = Arc::clone(&host);
        tokio::spawn(async move { host.unload_idle_sessions(unload_idle_after).await })
    };
    // One pass at start; after that, the `rho/sync/*` methods that read the
    // journal sweep it as they read it.
    tokio::spawn({
        let host = Arc::clone(&host);
        async move { host.sweep_sync_journal().await }
    });
    tokio::spawn({
        let host = Arc::clone(&host);
        async move { host.sweep_guest_installs().await }
    });
    let pull_request_polls = {
        let host = Arc::clone(&host);
        // The same grace: both leave a client time to come back.
        tokio::spawn(async move { host.poll_pull_requests(unload_idle_after).await })
    };
    let triggers = {
        let host = Arc::clone(&host);
        tokio::spawn(async move { host.run_triggers(unload_idle_after).await })
    };
    // Ends by itself, at the latest as the daemon stops.
    tokio::spawn({
        let host = Arc::clone(&host);
        async move { host.run_saved_queues(unload_idle_after).await }
    });
    let lost_tasks = {
        let host = Arc::clone(&host);
        tokio::spawn(async move { host.wake_for_lost_tasks(unload_idle_after).await })
    };
    let bot = {
        let host = Arc::clone(&host);
        tokio::spawn(async move { host.run_bot().await })
    };
    let worktree_prunes = {
        let host = Arc::clone(&host);
        tokio::spawn(async move { host.prune_worktrees_daily().await })
    };
    let links = host.links().clone();
    crate::app::mesh::power::watch(links.clone());
    let kept_up = {
        let links = links.clone();
        tokio::spawn(async move { links.keep_up().await })
    };
    let upgrades = executable.clone().map(|executable| {
        let host = Arc::clone(&host);
        tokio::spawn(async move { host.upgrade_when_replaced(&executable).await })
    });
    let on_signal = Arc::clone(&host);
    // The first signal asks for a graceful shutdown. Shutdown waits for every
    // request already read and for the turns under way to save, so a signal
    // that arrives once it is under way, whether a signal or `rho daemon
    // stop` began it, forces the exit instead.
    let signal_task = tokio::spawn(async move {
        loop {
            let signal = stops.recv().await;
            if on_signal.stopping() {
                tracing::warn!(%signal, "exiting without waiting for in-flight requests");
                std::process::exit(1);
            }
            tracing::info!(%signal, "shutting down on signal");
            on_signal.begin_stop();
        }
    });
    // A test sandbox's daemon stops with the test, however the test ended.
    #[cfg(debug_assertions)]
    daemon::test_owner::stop_when_gone({
        let host = Arc::clone(&host);
        move || host.begin_stop()
    });
    let (pipes, pipe_listener) = daemon::pipes();
    let own_store = move || crate::credential_store::current_selection(store_environment).backend;
    let listening = network.listen(
        handed_network,
        paths.clone(),
        pipes,
        own_store,
        shutdown.clone(),
    );
    // Beside serving, as it reads the config and the watches on disk.
    let listening = tokio::spawn(listening);
    // `stop_requested` is when the stop was asked for, whether by `rho
    // daemon stop` or a signal: the turns' drain budget runs from then, and
    // only a restart's from when the requests in flight finished.
    let (served, stop_requested) = tokio::join!(
        async {
            let reverse = {
                let links = links.clone();
                Arc::new(move |peer, stream| links.accept_reverse(peer, stream))
            };
            let goodbye = links.clone();
            let served = bound
                .serve(
                    Arc::clone(&host),
                    shutdown.clone(),
                    pipe_listener,
                    reverse,
                    // While the connections a link runs on are still open,
                    // so linked machines show this one stopped once they
                    // end. A restart is soon back, and dials
                    // them again; a replaced daemon's successor is a
                    // client's to start, so it may be a while.
                    |ending| async move {
                        match ending {
                            Ending::Stop | Ending::Replace => {
                                goodbye.say_away(AwayReason::Stopping).await;
                            }
                            Ending::Restart => {}
                        }
                    },
                )
                .await;
            // Serving ends only once the stop was asked for; asking here
            // keeps the join from hanging if that ever changes.
            if !shutdown.is_requested() {
                shutdown.request(Ending::Stop, |_| {});
            }
            served
        },
        async {
            shutdown.requested().await;
            tokio::time::Instant::now()
        },
    );
    // Still holding the lock, so no other daemon starts, and `rho daemon
    // stop` keeps waiting, until the turns are saved and recorded.
    // Also waits for a session the idle unload is tearing down.
    let (drained, network) = tokio::join!(host.stop_sessions(stop_requested), async {
        let sockets = match listening.await {
            Ok(Some(listening)) => listening.close().await,
            Ok(None) => Vec::new(),
            Err(error) => {
                tracing::error!(%error, "listening for other machines broke off");
                Vec::new()
            }
        };
        // Asked only with something to hand on, as it runs the binary.
        match &executable {
            Some(executable) if !sockets.is_empty() && executable.takes_network_sockets().await => {
                sockets
            }
            _ => Vec::new(),
        }
    });
    unloads.abort();
    links.stop();
    kept_up.abort();
    pull_request_polls.abort();
    triggers.abort();
    lost_tasks.abort();
    bot.abort();
    worktree_prunes.abort();
    if let Some(upgrades) = upgrades {
        upgrades.abort();
    }
    // Keep the lock until the rotated sign-in is saved: the next daemon, also
    // the one a restart re-executes as, would else read the spent one.
    #[cfg(not(windows))]
    if crate::credential_store::renewals::finish().await.is_err() {
        tracing::warn!(limit = ?rho_providers::auth::RENEWAL_TIMEOUT, "sign-in renewal did not finish before exit; you may need to sign in again");
    }
    // An abort doesn't interrupt a save already under way. Wait for it while
    // the lock is held, or it could overwrite what the next daemon saves, and
    // while a second signal can still force the exit.
    let _ = triggers.await;
    signal_task.abort();
    // A cancelled task resolves only once its future is dropped, and with
    // it what the daemon listens for stops on. A successor that started
    // before then could find that still taken.
    let _ = signal_task.await;
    let ended = match (served, shutdown.ending(), executable) {
        (Served::Restarting(restarting), Ending::Restart, Some(executable)) if drained => {
            crate::program_run::stop_all().await;
            let args = |handoff| rerun_args(unload_idle_after, handoff);
            restarting
                .relaunch(&executable, network, args)
                .context("could not re-execute the rho daemon")
        }
        // A turn stuck past the drain budget holds processes only exiting
        // ends, as a stop does; the next client starts a new daemon.
        (served, ..) => served.release().map_err(Into::into),
    };
    exit_past_unfinished_work(paths, i32::from(ended.is_err()));
    #[cfg(windows)]
    crate::credential_store::renewals::finish_under_watchdog().await;
    ended
}

/// How long a stopped daemon's process may take to end once it let go of its
/// lock.
//
// Tripwire: ending the runtime drops every task at once and then waits for
// its blocking threads, which finish in milliseconds unless one hangs, as on
// a slow disk or a keychain that asks the user.
const UNFINISHED_WORK_GRACE: Duration = crate::credential_store::renewals::EXIT_GRACE;

/// Exits with `code` [`UNFINISHED_WORK_GRACE`] from now, unless the process
/// ended by then, and says in the log what it gave up. Whoever watches this
/// process, as a service manager does, would else think it never stopped. A
/// signal ends it at once.
///
/// A credential write under way is still waited for, until it ends or
/// another daemon runs: a sign-in saved through that one must not be
/// replaced by this older write. Where another can start only once this
/// process is gone, a write is given up with the rest.
fn exit_past_unfinished_work(paths: &DaemonPaths, code: i32) {
    let paths = paths.clone();
    std::thread::spawn(move || {
        // First, so that no signal ends the process halfway through a swap.
        let _no_swap = crate::update::hold_swaps();
        StopRequests::end_the_process();
        // Also for a write while another daemon runs already: a client
        // starts one within milliseconds, but a person signs in through it
        // only seconds later.
        std::thread::sleep(UNFINISHED_WORK_GRACE);
        #[cfg(windows)]
        if crate::credential_store::renewals::pending() {
            tracing::warn!(limit = ?UNFINISHED_WORK_GRACE, "sign-in renewal did not finish before exit; you may need to sign in again");
            std::process::exit(code);
        }
        match (under_way::reads(), under_way::writing()) {
            (0, true) => {}
            (0, false) => tracing::warn!(
                "gave up on a call other than a credential read that did not end within UNFINISHED_WORK_GRACE ({UNFINISHED_WORK_GRACE:?})"
            ),
            (reads, _) => tracing::warn!(
                reads,
                "gave up on credential reads that did not end within UNFINISHED_WORK_GRACE ({UNFINISHED_WORK_GRACE:?})"
            ),
        }
        let written = under_way::finish_writes(
            || {
                tracing::warn!(
                    "waiting to exit until a credential is saved, or another daemon runs"
                )
            },
            || !daemon::STARTS_BESIDE_A_STOPPED_ONE || daemon::successor_runs(&paths),
        );
        if written == under_way::Writes::GivenUp {
            tracing::warn!("gave up on saving a credential: another daemon runs, or can start only once this process ends");
        }
        std::process::exit(code);
    });
}

/// The arguments that run `rho daemon run` again in this daemon's place, as
/// it ran, with the `handoff` token that passes the new run the daemon's
/// lock and socket where the platform's restart keeps them.
fn rerun_args(unload_idle_after: Duration, handoff: Option<String>) -> Vec<OsString> {
    let unload_idle_after = humantime::format_duration(unload_idle_after).to_string();
    let run = ["daemon", "run", "--unload-idle-after"].map(str::to_owned);
    let handoff = handoff
        .into_iter()
        .flat_map(|handoff| ["--exec-handoff".to_owned(), handoff]);
    run.into_iter()
        .chain([unload_idle_after])
        .chain(handoff)
        .map(OsString::from)
        .collect()
}

/// Opens the credential store every session's provider reads as the
/// daemon starts, like every rho process; a session open and a sign-in
/// open the one config selects then.
/// A config that does not load is logged, and sessions then fail to open
/// with the same error.
fn open_credential_store() {
    if let Err(error) = ConfigRepository::new(None).open_credential_store() {
        tracing::warn!(error = %format!("{error:#}"), "could not open the credential store");
    }
}

/// `rho daemon start`: connects to the running daemon, or starts one and
/// waits until it answers. Idempotent, so a daemon that already runs counts
/// as started. With `json`, it prints a [`StartReport`] instead of text,
/// also for a daemon that refused it over its protocol version.
async fn start(json: bool) -> anyhow::Result<()> {
    let connected = connect().await;
    if json {
        if let Some(report) = StartReport::of(&connected) {
            println!("{}", serde_json::to_string(&report)?);
        }
    } else if let Ok(connection) = &connected {
        println!(
            "rho daemon is running (pid {})",
            connection.hello.daemon.pid
        );
    }
    connected?;
    Ok(())
}

async fn status(paths: &DaemonPaths, json: bool) -> anyhow::Result<()> {
    let client = daemon::connect(paths, ConnectAs::Command.hello())
        .await?
        .client;
    let status = client
        .request::<methods::StatusAnswered>(&StatusParams {})
        .await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&status)?);
    } else {
        // Only what is still on disk: the daemon removed the merged ones,
        // and a person may have removed others. A list the daemon cannot
        // give drops the row, not the status.
        let worktrees: Vec<_> = match client.request::<methods::JobList>(&JobListParams {}).await {
            Ok(jobs) => jobs
                .jobs
                .into_iter()
                // A subagent run's worktree is not a session's to report.
                .filter(|job| {
                    job.kind == rho_protocol::JobKind::Session
                        && job
                            .worktree
                            .as_ref()
                            .is_some_and(|worktree| worktree.path.exists())
                })
                .collect(),
            Err(error) => {
                tracing::debug!(%error, "could not list the daemon's jobs");
                Vec::new()
            }
        };
        print!("{}", status_text(&status, &worktrees));
    }
    Ok(())
}

/// The status text, with the worktrees of `worktree_jobs`, the session
/// jobs whose worktree is still there, flagging stale ones (#1673).
fn status_text(answer: &DaemonStatusAnswer, worktree_jobs: &[JobSummary]) -> String {
    let DaemonStatus {
        pid,
        version,
        protocol,
        uptime_secs,
        jobs,
        in_progress: _,
        socket,
        credential_store,
        upgrade,
        started_at: _,
    } = &answer.status;
    let uptime = humantime::format_duration(Duration::from_secs(*uptime_secs));
    let machine = match &answer.identity {
        None => String::new(),
        Some(identity) => format!("\n  machine      {} ({})", identity.name, identity.id),
    };
    // Other than this command's connection.
    let clients = match answer.clients {
        None => String::new(),
        Some(clients) => format!("\n  clients      {clients}"),
    };
    let upgrade = match upgrade {
        None => String::new(),
        Some(PendingUpgrade {
            version,
            waiting_for,
        }) => {
            format!("\n  upgrade      pending to {version} ({waiting_for} in progress)")
        }
    };
    let network = crate::app::daemon_listen::status_text::rows(answer.network.as_ref());
    let (store, chosen) = crate::credential_store::wire::words(credential_store);
    let reach = match &credential_store.unreachable {
        None => String::new(),
        Some(reason) => format!("\n  unreachable  {reason}"),
    };
    let worktrees: String = worktree_jobs
        .iter()
        .filter_map(|job| Some((job.worktree.as_ref()?, job.worktree_stale)))
        .enumerate()
        .map(|(at, (worktree, stale))| {
            let label = if at == 0 { "worktrees" } else { "" };
            let stale = if stale { " (stale)" } else { "" };
            format!(
                "\n  {label:<12} {} {}{stale}",
                worktree.branch,
                worktree.path.display()
            )
        })
        .collect();
    format!(
        "rho daemon is running{machine}\n  pid          {pid}\n  version      {version}\n  protocol     {protocol}\n  uptime       {uptime}\n  jobs         {jobs}{clients}{upgrade}\n  socket       {}\n  credentials  {store} store, chosen {chosen}{reach}{network}{worktrees}\n",
        socket.display()
    )
}

/// `rho daemon restart`: asks the daemon to re-execute in place, then waits
/// until the restarted daemon answers. A daemon of an incompatible protocol
/// cannot take the request, so it is stopped and a new one started, as is
/// one when none runs. So is a restarted daemon older than this `rho`, or
/// of another build: its executable is not the one this `rho` was
/// installed as, as when an installer switched a symlink to a new version's
/// directory, or a rebuilt `rho` sits at another path. So is a daemon
/// outside the user's GUI login, as one started from an ssh login on macOS,
/// when one started now would run in it: a restart in place keeps the
/// daemon's login session. One that exits instead of coming back, as when its
/// sessions don't close in time, is followed by a new one.
async fn restart(paths: &DaemonPaths) -> anyhow::Result<()> {
    let daemon::Connection {
        client,
        mut notifications,
        hello,
    } = match daemon::connect(paths, ConnectAs::Command.hello()).await {
        Ok(connection) => connection,
        Err(daemon::ConnectError::NotRunning) => {
            let started = connect().await?;
            println!(
                "rho daemon was not running; started it (pid {})",
                started.hello.daemon.pid
            );
            return Ok(());
        }
        Err(error) if error.is_incompatible() => {
            let started = replace(paths).await?;
            println!("rho daemon started (pid {})", started.hello.daemon.pid);
            return Ok(());
        }
        Err(error) => return Err(error.into()),
    };
    if moves_into_gui(paths, hello.daemon.pid) {
        drop((client, notifications));
        return move_into_gui(paths).await;
    }
    client
        .request::<methods::Restart>(&RestartParams {})
        .await?;
    let pid = hello.daemon.pid;
    let restarted = tokio::time::timeout(DAEMON_RESTART_TIMEOUT, async {
        // The daemon closes this connection as it restarts. The restarted
        // daemon answers on the same socket.
        while notifications.recv().await.is_some() {}
        drop(client);
        daemon::connect_restarting(paths, ConnectAs::Command.hello()).await
    })
    .await;
    let (daemon::Connection { hello, .. }, came_back) = match restarted {
        Ok(Ok(restarted)) => (restarted, true),
        Ok(Err(error)) if error.daemon_exited() => (connect_after_exit(paths, pid).await?, false),
        // On Windows a daemon that exits looks like one that is not back yet.
        Err(_) if daemon::lock_holder(paths) == daemon::LockHolder::Nobody => {
            (connect_after_exit(paths, pid).await?, false)
        }
        Ok(Err(error)) => {
            return Err(anyhow::Error::new(error).context(format!(
                "rho daemon (pid {pid}) did not come back after restarting; see {}",
                paths.log_file.display()
            )))
        }
        Err(_) => anyhow::bail!(
            "rho daemon (pid {pid}) did not answer within DAEMON_RESTART_TIMEOUT ({DAEMON_RESTART_TIMEOUT:?}) of restarting; see {}",
            paths.log_file.display()
        ),
    };
    let daemon = hello.daemon;
    let still = if crate::update::version_is_newer(env!("CARGO_PKG_VERSION"), &daemon.version) {
        Some(daemon.version.clone())
    } else {
        hello
            .skew
            .map(|_| format!("another build ({})", daemon.build))
    };
    if let Some(still) = still {
        let started = replace(paths).await?;
        println!(
            "rho daemon restarted as this rho (pid {}, version {}); it was still {still}",
            started.hello.daemon.pid, started.hello.daemon.version,
        );
        return Ok(());
    }
    // A daemon from before it recorded its login session records it
    // only now.
    if moves_into_gui(paths, daemon.pid) {
        return move_into_gui(paths).await;
    }
    let (new, version) = (daemon.pid, daemon.version);
    if came_back || new == pid {
        println!("rho daemon restarted (pid {new}, version {version})");
    } else {
        println!("the old rho daemon (pid {pid}) exited instead of coming back, as it does when sessions don't close in time (see {}); a new one is running (pid {new}, version {version})", paths.log_file.display());
    }
    Ok(())
}

/// Connects to the daemon that follows the one that ran as `pid` and exited
/// instead of coming back: this rho's, unless another client, such as an open
/// TUI, started one first.
async fn connect_after_exit(paths: &DaemonPaths, pid: u32) -> anyhow::Result<daemon::Connection> {
    connect().await.with_context(|| {
        format!(
            "rho daemon (pid {pid}) exited instead of coming back, and no new one answered; see {}",
            paths.log_file.display()
        )
    })
}

/// Whether the daemon running as `pid` is outside the user's GUI login
/// while one started now would run in it, as its record says.
fn moves_into_gui(paths: &DaemonPaths, pid: u32) -> bool {
    daemon::lock_holder(paths)
        .record()
        .is_some_and(|record| record.pid == pid && daemon::restart_moves_into_gui(&record))
}

/// Replaces the daemon running outside the user's GUI login with one in
/// it, and says where the new one landed: launchd may refuse, or another
/// client start it first.
async fn move_into_gui(paths: &DaemonPaths) -> anyhow::Result<()> {
    let pid = replace(paths).await?.hello.daemon.pid;
    let session = daemon::lock_holder(paths)
        .record()
        .filter(|record| record.pid == pid)
        .and_then(|record| record.session);
    if session == Some(daemon::LoginSession::Gui) {
        println!("rho daemon restarted in your GUI login (pid {pid})");
        return Ok(());
    }
    anyhow::bail!(
        "rho daemon restarted (pid {pid}) but is still outside your GUI login, so it cannot use the login keychain; see {}",
        paths.log_file.display()
    )
}

/// Stops the running daemon as one being replaced and starts this rho's
/// in its place.
async fn replace(paths: &DaemonPaths) -> anyhow::Result<daemon::Connection> {
    daemon::stop(paths, AfterStop::Replacement).await?;
    Ok(connect().await?)
}

#[cfg(test)]
#[path = "daemon_cli_tests.rs"]
mod tests;
