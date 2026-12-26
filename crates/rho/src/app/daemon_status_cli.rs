//! `rho daemon status`.

use std::time::Duration;

use rho_protocol::{
    methods, DaemonStatus, DaemonStatusAnswer, JobKind, JobListParams, JobSummary, PendingUpgrade,
    ServiceStatus, StatusParams,
};

use super::{daemon_listen, old_servers};
use crate::daemon::{self, ConnectAs, DaemonPaths};

/// Prints what the running daemon says of itself; never starts one.
pub(super) async fn run(paths: &DaemonPaths, json: bool) -> anyhow::Result<()> {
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
                    job.kind == JobKind::Session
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
    let service = match &answer.service {
        Some(ServiceStatus::On) => "\n  service      on".to_owned(),
        Some(ServiceStatus::Off) => "\n  service      off".to_owned(),
        Some(ServiceStatus::Unavailable { reason, .. }) => {
            format!("\n  service      not available: {reason}")
        }
        // From an earlier daemon, or a state this rho does not know.
        _ => String::new(),
    };
    let network = daemon_listen::status_text::rows(answer.network.as_ref());
    let old_services = old_servers::status_text::rows(answer.old_services.as_ref());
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
        "rho daemon is running{machine}\n  pid          {pid}\n  version      {version}\n  protocol     {protocol}\n  uptime       {uptime}\n  jobs         {jobs}{clients}{upgrade}{service}{old_services}\n  socket       {}\n  credentials  {store} store, chosen {chosen}{reach}{network}{worktrees}\n",
        socket.display()
    )
}
