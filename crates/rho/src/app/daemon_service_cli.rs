//! `rho daemon service on` and `off`. The running daemon does it, as its
//! environment is what the service keeps; without one that can, this
//! command does.

use anyhow::Context as _;
use rho_protocol::{
    methods, ClientError, DaemonServiceOffParams, DaemonServiceOnParams, ErrorCode,
};

use crate::{
    app::{
        daemon_listen::{
            changes::{self, NOT_CHANGED},
            record,
        },
        old_servers::{self, StillServing},
    },
    cli::DaemonServiceCommand,
    daemon::{
        self, own_service::Daemon, replaced_services, ConnectAs, ConnectError, DaemonPaths,
        LockHolder, SpawnError,
    },
    daemon_service,
};

pub(super) async fn run(command: DaemonServiceCommand, paths: &DaemonPaths) -> anyhow::Result<()> {
    // As a person's frontend: an agent's connection may not change it.
    let client = match daemon::connect(paths, ConnectAs::Frontend.hello()).await {
        Ok(connection) => Some(connection.client),
        Err(ConnectError::NotRunning) => None,
        Err(error) if error.is_incompatible() => None,
        Err(error) => return Err(error.into()),
    };
    match command {
        DaemonServiceCommand::On => {
            // Before the daemon can make way for the service.
            let other_unit = here(paths, |paths, _| Ok(daemon_service::other_unit(paths))).await?;
            let answered = match &client {
                Some(client) => unless_unknown(
                    client
                        .request::<methods::DaemonServiceOn>(&DaemonServiceOnParams::default())
                        .await,
                )?,
                None => None,
            };
            let after_logout = match answered {
                Some(answer) => answer.after_logout,
                None => {
                    listens_here(paths)?;
                    here(paths, daemon_service::turn_on).await?
                }
            };
            println!("service on");
            if let Some(text) = daemon_service::after_logout_text(after_logout) {
                println!("{text}");
            }
            if let Some(unit) = other_unit {
                println!(
                    "rho also runs from {unit}; disable that unit, as this service takes its place"
                );
            }
        }
        DaemonServiceCommand::Off => {
            // From before, as `off` gives these services back.
            let under_way = here(paths, |paths, _| old_servers::under_way(paths)).await;
            let answered = match &client {
                Some(client) => unless_unknown(
                    client
                        .request::<methods::DaemonServiceOff>(&DaemonServiceOffParams::default())
                        .await,
                )?,
                None => None,
            };
            // One that answered closed its addresses before it did.
            let closed = answered.is_some();
            let stopped_listening = match answered {
                Some(answer) => answer.stopped_listening,
                None => {
                    if client.is_none() {
                        listens_here(paths)?;
                    }
                    // From before the record changes, as in the daemon.
                    let _held = here(paths, |paths, _| replaced_services::hold(paths)).await;
                    // Tries both, as the daemon does.
                    let stopped = here(paths, |paths, _| stop_listening(paths)).await;
                    here(paths, old_servers::decline).await?;
                    stopped?
                }
            };
            let (still, daemon_runs) = here(paths, move |paths, _| {
                let holder = daemon::lock_holder(paths);
                let runs = holder != LockHolder::Nobody;
                let pid = holder.record().map(|record| record.pid);
                let still = old_servers::still_serving(paths, under_way, pid);
                Ok((still, runs))
            })
            .await?;
            if !closed && (still.daemon || (stopped_listening && daemon_runs)) {
                say_who_serves(&still);
                anyhow::bail!(
                    "service off, but rho still accepts connections until you run `rho daemon restart`"
                );
            }
            let bridge = still.servers.iter().any(|server| server.bridge);
            if stopped_listening && !bridge && still.unsure.is_empty() {
                println!("service off; paired devices and linked machines can no longer connect");
            } else {
                println!("service off");
            }
            say_who_serves(&still);
        }
    }
    Ok(())
}

/// Names each server of its own that still accepts connections.
fn say_who_serves(still: &StillServing) {
    for server in &still.servers {
        match server.address {
            Some(address) => {
                println!("{} still accepts connections on {address}", server.name);
            }
            None => println!("{} still accepts connections", server.name),
        }
    }
    for error in &still.unsure {
        println!("could not check for older servers: {error:#}");
    }
}

/// Has the next daemon listen nowhere; whether this one was to.
fn stop_listening(paths: &DaemonPaths) -> anyhow::Result<bool> {
    record::change(&paths.state_dir, |record| Ok(changes::clear(record))).context(NOT_CHANGED)
}

/// Refuses where a daemon runs that this shell looks for elsewhere: the
/// service would move it to this shell's socket, away from its clients.
pub(super) fn listens_here(paths: &DaemonPaths) -> Result<(), SpawnError> {
    match daemon::lock_holder(paths).record() {
        Some(record) if record.socket != paths.socket => Err(SpawnError::OtherSocket {
            pid: record.pid,
            socket: record.socket,
            expected: paths.socket.clone(),
        }),
        Some(_) | None => Ok(()),
    }
}

/// Does `change` in this process. A daemon that runs all the same may be
/// the service's, as a rho from before the service could be started by it.
async fn here<T: Send + 'static>(
    paths: &DaemonPaths,
    change: impl FnOnce(&DaemonPaths, Daemon) -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    let paths = paths.clone();
    tokio::task::spawn_blocking(move || {
        let daemon = match daemon::lock_holder(&paths) {
            LockHolder::Nobody => Daemon::Elsewhere,
            LockHolder::Unrecorded | LockHolder::Daemon(_) => Daemon::MayBeInService,
        };
        change(&paths, daemon)
    })
    .await?
}

/// The daemon's answer; `None` from one that does not know the request.
fn unless_unknown<T>(answer: Result<T, ClientError>) -> anyhow::Result<Option<T>> {
    match answer {
        Ok(answer) => Ok(Some(answer)),
        Err(ClientError::Rpc { error, .. }) => match error.error_code() {
            Some(ErrorCode::MethodNotFound) => Ok(None),
            // Its message is the whole sentence.
            _ => Err(anyhow::anyhow!(error.message)),
        },
        Err(error) => Err(error.into()),
    }
}
