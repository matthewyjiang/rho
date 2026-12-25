//! `rho daemon service on` and `off`. The running daemon does it, as its
//! environment is what the service keeps; without one that can, this
//! command does.

use rho_protocol::{
    methods, AfterLogout, ClientError, DaemonServiceOffParams, DaemonServiceOnParams, ErrorCode,
};

use crate::{
    cli::DaemonServiceCommand,
    daemon::{
        self, own_service::Daemon, ConnectAs, ConnectError, DaemonPaths, LockHolder, SpawnError,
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
            match after_logout {
                AfterLogout::KeepsRunning => println!("rho keeps running after you log out"),
                AfterLogout::Stops => println!(
                    "rho stops when you log out; to change that: sudo loginctl enable-linger $USER"
                ),
                _ => {}
            }
            if let Some(unit) = other_unit {
                println!(
                    "rho also runs from {unit}; disable that unit, as this service takes its place"
                );
            }
        }
        DaemonServiceCommand::Off => {
            let answered = match &client {
                Some(client) => unless_unknown(
                    client
                        .request::<methods::DaemonServiceOff>(&DaemonServiceOffParams::default())
                        .await,
                )?,
                None => None,
            };
            if answered.is_none() {
                here(paths, daemon_service::turn_off).await?;
            }
            println!("service off");
        }
    }
    Ok(())
}

/// Refuses where a daemon runs that this shell looks for elsewhere: the
/// service would move it to this shell's socket, away from its clients.
fn listens_here(paths: &DaemonPaths) -> Result<(), SpawnError> {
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
    change: fn(&DaemonPaths, Daemon) -> anyhow::Result<T>,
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
