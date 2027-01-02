use std::{ffi::OsString, sync::Arc, time::Duration};

use anyhow::Context;
use rho_protocol::AwayReason;
use rho_sessions::app::config_repository::ConfigRepository;
use rho_sessions::credential_store::{self, under_way};
use rho_sessions::workspace::ProjectTrusts;

use super::{
    daemon_host::{DaemonHost, JobRecords},
    daemon_listen::Follower,
};
use crate::logging::{self, LogSink};
use rho_daemon_link::daemon::{
    self, DaemonPaths, Ending, Executable, Handed, Served, Shutdown, StopRequests,
};

/// Runs the daemon until it stops, unloading each session once it sat idle
/// for `unload_idle_after`. A daemon restarted in place takes over its
/// predecessor's lock and socket from `handoff`, the token it was run with.
pub async fn run_foreground(
    paths: &DaemonPaths,
    unload_idle_after: Duration,
    handoff: Option<&str>,
) -> anyhow::Result<()> {
    // Without it the daemon runs on, only unable to restart in place.
    let executable = Executable::of_this_process()
        .inspect_err(|error| {
            tracing::warn!(target: "rho_coding_agent::app::daemon_cli", %error, "could not find the daemon's executable; it cannot upgrade or restart in place");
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
    let store_environment = credential_store::environment_backend()
        .context("RHO_CREDENTIAL_STORE in the daemon's environment")
        .inspect_err(|error| tracing::error!(target: "rho_coding_agent::app::daemon_cli", error = %format!("{error:#}"), "not starting"))?;
    // Before #1779 these set every session's trust; a unit that still
    // carries them would otherwise lose it without a word.
    if ProjectTrusts::of_this_process() != ProjectTrusts::UNTRUSTED {
        tracing::warn!(target: "rho_coding_agent::app::daemon_cli",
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
        tracing::warn!(target: "rho_coding_agent::app::daemon_cli",
            variables = credentials.join(", "),
            "credential variables in the daemon's environment sign in no session: each session reads those of the client that opens it, else the credential store"
        );
    }
    // A panicking request handler is answered with an internal error, and an
    // auto-spawned daemon's stderr goes nowhere, so the log is the only place
    // the panic can surface.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!(target: "rho_coding_agent::app::daemon_cli", %info, "daemon panicked");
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
    // Another Rho's daemon can have moved it before this one had the lock.
    anyhow::ensure!(
        rho_other_agents::paths::daemon_state_dir(&paths.home) == paths.state_dir,
        "another rho daemon moved {}; start this one again",
        paths.state_dir.display()
    );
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
    let jobs = JobRecords::open(&lock, &paths.state_dir, &paths.home).with_context(|| {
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
    #[cfg(unix)]
    host.scan_processes().await;
    // Not awaited: a credential store that waits, as a keychain asking to
    // trust a new binary does, must not hold the daemon's start. Until it
    // reads, hellos don't name push.
    tokio::spawn({
        let host = Arc::clone(&host);
        async move { host.load_push().await }
    });
    // For what a killed process or a lost write left out of the session index.
    rho_sessions::session::catalog::reconcile_behind();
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
    #[cfg(unix)]
    let processes = {
        let host = Arc::clone(&host);
        tokio::spawn(async move { host.recover_processes(unload_idle_after).await })
    };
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
                tracing::warn!(target: "rho_coding_agent::app::daemon_cli", %signal, "exiting without waiting for in-flight requests");
                std::process::exit(1);
            }
            tracing::info!(target: "rho_coding_agent::app::daemon_cli", %signal, "shutting down on signal");
            on_signal.begin_stop();
        }
    });
    // A test sandbox's daemon stops with the test, however the test ended.
    #[cfg(debug_assertions)]
    rho_host_process::test_owner::stop_when_gone({
        let host = Arc::clone(&host);
        move || host.begin_stop()
    });
    let (pipes, pipe_listener) = daemon::pipes();
    let own_store = move || credential_store::current_selection(store_environment).backend;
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
                tracing::error!(target: "rho_coding_agent::app::daemon_cli", %error, "listening for other machines broke off");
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
    #[cfg(unix)]
    processes.abort();
    lost_tasks.abort();
    bot.abort();
    worktree_prunes.abort();
    if let Some(upgrades) = upgrades {
        upgrades.abort();
    }
    // Keep the lock until the rotated sign-in is saved: the next daemon, also
    // the one a restart re-executes as, would else read the spent one.
    #[cfg(not(windows))]
    if credential_store::renewals::finish().await.is_err() {
        tracing::warn!(target: "rho_coding_agent::app::daemon_cli", limit = ?rho_providers::auth::RENEWAL_TIMEOUT, "sign-in renewal did not finish before exit; you may need to sign in again");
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
    host.save_records();
    let ended = match (served, shutdown.ending(), executable) {
        (Served::Restarting(restarting), Ending::Restart, Some(executable)) if drained => {
            rho_sessions::program_run::stop_all().await;
            // What changed meanwhile: the re-executed daemon reads it.
            host.save_records();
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
    credential_store::renewals::finish_under_watchdog().await;
    ended
}

/// How long a stopped daemon's process may take to end once it let go of its
/// lock.
//
// Tripwire: ending the runtime drops every task at once and then waits for
// its blocking threads, which finish in milliseconds unless one hangs, as on
// a slow disk or a keychain that asks the user.
const UNFINISHED_WORK_GRACE: Duration = credential_store::renewals::EXIT_GRACE;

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
        if credential_store::renewals::pending() {
            tracing::warn!(target: "rho_coding_agent::app::daemon_cli", limit = ?UNFINISHED_WORK_GRACE, "sign-in renewal did not finish before exit; you may need to sign in again");
            std::process::exit(code);
        }
        match (under_way::reads(), under_way::writing()) {
            (0, true) => {}
            (0, false) => tracing::warn!(target: "rho_coding_agent::app::daemon_cli",
                "gave up on a call other than a credential read that did not end within UNFINISHED_WORK_GRACE ({UNFINISHED_WORK_GRACE:?})"
            ),
            (reads, _) => tracing::warn!(target: "rho_coding_agent::app::daemon_cli",
                reads,
                "gave up on credential reads that did not end within UNFINISHED_WORK_GRACE ({UNFINISHED_WORK_GRACE:?})"
            ),
        }
        let written = under_way::finish_writes(
            || {
                tracing::warn!(target: "rho_coding_agent::app::daemon_cli",
                    "waiting to exit until a credential is saved, or another daemon runs"
                )
            },
            || !daemon::STARTS_BESIDE_A_STOPPED_ONE || daemon::successor_runs(&paths),
        );
        if written == under_way::Writes::GivenUp {
            tracing::warn!(target: "rho_coding_agent::app::daemon_cli", "gave up on saving a credential: another daemon runs, or can start only once this process ends");
        }
        std::process::exit(code);
    });
}

/// The arguments that run `rho daemon run` again in this daemon's place, as
/// it ran, with the `handoff` token that passes the new run the daemon's
/// lock and socket where the platform's restart keeps them.
pub fn rerun_args(unload_idle_after: Duration, handoff: Option<String>) -> Vec<OsString> {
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
        tracing::warn!(target: "rho_coding_agent::app::daemon_cli", error = %format!("{error:#}"), "could not open the credential store");
    }
}
