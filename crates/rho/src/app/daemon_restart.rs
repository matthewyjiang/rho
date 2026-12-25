//! `rho daemon restart`: in place where the daemon can, else by replacing it.

use anyhow::Context as _;
use rho_protocol::{methods, RestartParams};

use super::daemon_cli::{connect, connect_starting, AfterStopped};
use crate::{
    daemon::{self, AfterStop, ConnectAs, DaemonPaths, DAEMON_RESTART_TIMEOUT},
    daemon_service::Which,
};

/// `rho daemon restart`: asks the daemon to re-execute in place, then waits
/// until the restarted daemon answers. A daemon of an incompatible protocol
/// cannot take the request, so it is stopped and a new one started, as is
/// one when none runs. So is a restarted daemon older than this `rho`, or
/// of another build: its executable is not the one this `rho` was
/// installed as, as when an installer switched a symlink to a new version's
/// directory, or a rebuilt `rho` sits at another path. So is a daemon
/// outside the user's GUI login, as one started from an ssh login on macOS,
/// when one started now would run in it: a restart in place keeps the
/// daemon's login session.
pub(super) async fn restart(paths: &DaemonPaths) -> anyhow::Result<()> {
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
    match client.request::<methods::Restart>(&RestartParams {}).await {
        // It already makes way for the next one, as for rho's service.
        Err(error) if daemon::is_connection_lost(&error) => {}
        asked => {
            asked?;
        }
    }
    let pid = hello.daemon.pid;
    let restarted = tokio::time::timeout(DAEMON_RESTART_TIMEOUT, async {
        // The daemon closes this connection as it restarts. The restarted
        // daemon answers on the same socket.
        while notifications.recv().await.is_some() {}
        drop(client);
        daemon::connect_restarting(paths, ConnectAs::Command.hello()).await
    })
    .await;
    match restarted {
        Ok(Ok(restarted)) => {
            let daemon::Connection { hello, .. } = restarted;
            let daemon = hello.daemon;
            let still = if crate::update::version_is_newer(env!("CARGO_PKG_VERSION"), &daemon.version)
            {
                Some(daemon.version.clone())
            } else {
                hello.skew.map(|_| format!("another build ({})", daemon.build))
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
            println!(
                "rho daemon restarted (pid {}, version {})",
                daemon.pid, daemon.version
            );
            Ok(())
        }
        Ok(Err(error)) => Err(anyhow::Error::new(error).context(format!(
            "rho daemon (pid {pid}) did not come back after restarting; see {}",
            paths.log_file.display()
        ))),
        Err(_) => anyhow::bail!(
            "rho daemon (pid {pid}) did not answer within DAEMON_RESTART_TIMEOUT ({DAEMON_RESTART_TIMEOUT:?}) of restarting; see {}",
            paths.log_file.display()
        ),
    }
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
    let executable = std::env::current_exe().context("could not find the rho executable")?;
    Ok(connect_starting(
        paths,
        executable,
        ConnectAs::Command,
        Which::ThisBuild,
        AfterStopped::Starts,
    )
    .await?)
}
