//! CLI handler for `rho daemon`.
//!
//! `rho daemon run` wires the daemon host (`rho_daemon::app::daemon_host`) to the generic
//! transport (`rho_daemon_link::daemon`). It reads the logging environment (`RHO_LOG`,
//! `JOURNAL_STREAM`); [`DaemonPaths::of_this_process`] reads where the
//! daemon's files go (`RHO_HOME`, `XDG_RUNTIME_DIR`). `start` is the clients' ensure
//! running path ([`connect`]) as a command; `status` and `stop` never start a
//! daemon. `restart` re-executes the running daemon in place (#1713), as a
//! replaced executable does once the daemon is idle.

mod http;
mod push;
pub(super) mod setup;
mod status_text;

use std::time::Duration;

use anyhow::Context;
use rho_protocol::{
    methods, DaemonStatus, DaemonStatusAnswer, JobListParams, JobSummary, PendingUpgrade,
    RestartParams, StatusParams,
};
use rho_sessions::credential_store;

use super::daemon_start_report::StartReport;
use crate::cli::{Cli, Command, DaemonCommand};
use rho_daemon::app::{
    daemon_foreground::run_foreground, daemon_host::UNLOAD_IDLE_AFTER,
    daemon_http::setup::kept_running_by,
};
use rho_daemon_link::daemon::{
    self, AfterStop, ConnectAs, DaemonPaths, LockHolder, DAEMON_RESTART_TIMEOUT,
};
use rho_daemon_link::daemon_connect::connect;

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
            // One restarted in place still holds the lock itself. Before the
            // log is opened: Windows moves no folder with an open file in it.
            if exec_handoff.is_some() || daemon::lock_holder(&paths) == LockHolder::Nobody {
                rho_sessions::home_lock::move_into_state(&paths.home);
            }
            let paths = DaemonPaths::of_this_process()?;
            run_foreground(&paths, unload_idle_after, exec_handoff.as_deref()).await
        }
        DaemonCommand::Start { json } => start(json).await,
        DaemonCommand::Status { json } => status(&paths, json).await,
        DaemonCommand::Stop => {
            daemon::stop(&paths, AfterStop::Nothing).await?;
            if let Some(unit) = kept_running_by() {
                eprintln!(
                    "{unit} starts it again within a minute; `rho daemon service off` ends that"
                );
            }
            Ok(())
        }
        DaemonCommand::Service { command } => {
            use crate::cli::DaemonServiceCommand;
            use setup::Service;
            setup::service(match command {
                DaemonServiceCommand::On => Service::On,
                DaemonServiceCommand::Off => Service::Off,
            })
            .await
        }
        DaemonCommand::Restart => restart(&paths).await,
        DaemonCommand::Serve { .. } => super::removed_servers::daemon_serve().await,
        DaemonCommand::Token { command } => http::token(&command, cli),
        DaemonCommand::Bridge { command } => http::bridge(&command, cli).await,
        DaemonCommand::CliProxyApi { command } => {
            use crate::cli::ProxyMonitorCommand;
            use rho_daemon::usage_limits::cliproxyapi;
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
        DaemonCommand::Push { command } => push::push(&command).await,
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
        let worktrees: Vec<_> = match client
            .request::<methods::JobList>(&JobListParams::default())
            .await
        {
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
    let network = status_text::rows(answer.network.as_ref());
    let (store, chosen) = credential_store::wire::words(credential_store);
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
    let still =
        if rho_daemon_link::version::version_is_newer(env!("CARGO_PKG_VERSION"), &daemon.version) {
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
#[path = "daemon_foreground_tests.rs"]
mod foreground_tests;
