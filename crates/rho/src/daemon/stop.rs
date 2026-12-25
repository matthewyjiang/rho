//! Stopping the running daemon from a command: `rho daemon stop`, and the
//! commands that replace the daemon or remove rho.

use std::time::Duration;

use rho_protocol::{methods, ClientError, DaemonFeature, ReplaceParams, StopParams};

use super::{
    connect, lock_holder, own_service, terminate_recorded_daemon, wait_until_released, ConnectAs,
    ConnectError, DaemonPaths, LockHolder,
};

/// How long `rho daemon stop` waits for the daemon to exit after it
/// acknowledges the request.
//
// Tripwire. Measured with the debug binary from `rho daemon stop` to process
// exit with no sessions, 15 runs each: median 20 ms idle, max 44 ms with all
// 24 cores saturated. A daemon with turns under way also waits up to
// `DRAIN_TIMEOUT` (4 s, in `daemon_host::sessions`) for them to save, which
// this covers: that wait runs from the stop request. An upgrade waits for
// its turns to finish before it asks to restart, so it needs no budget.
const DAEMON_STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// What follows a command's stop of the daemon, which the daemon tells its
/// clients (`rho/daemon/stopping`).
#[derive(Clone, Copy, Debug)]
pub(crate) enum AfterStop {
    /// Nothing starts it again by itself: `rho daemon stop`, an uninstall.
    Nothing,
    /// As [`Self::Nothing`], but nobody asked for the stop itself: an update
    /// replaces the executable the daemon holds.
    Update,
    /// Another daemon takes its place: the command starts it, or the next
    /// client that connects does.
    Replacement,
}

/// `rho daemon stop`, and the stop of the commands that replace the daemon:
/// asks the daemon to stop and waits until it exited.
pub(crate) async fn stop(paths: &DaemonPaths, after: AfterStop) -> anyhow::Result<()> {
    let pid = match connect(paths, ConnectAs::Command.hello()).await {
        Ok(connection) => {
            mark_before(paths, after);
            if let Err(error) = ask_to_stop(&connection.client, after).await {
                forget_stop(paths);
                return Err(error.into());
            }
            connection.hello.daemon.pid
        }
        // An incompatible daemon cannot take requests. Asking it outside the
        // protocol triggers the same graceful shutdown, so the
        // version-mismatch advice to run `rho daemon restart`, which stops
        // it this way, still works. A signal ends it as a stop, whatever
        // `after` says.
        Err(error) if error.is_incompatible() => {
            mark_before(paths, after);
            match terminate_recorded_daemon(paths) {
                Ok(asked) => asked.ok_or(ConnectError::NotRunning)?,
                Err(error) => {
                    forget_stop(paths);
                    return Err(error);
                }
            }
        }
        Err(ConnectError::NotRunning) => {
            if matches!(after, AfterStop::Nothing) {
                stop_service_tries(paths).await?;
            }
            return Err(ConnectError::NotRunning.into());
        }
        Err(error) => return Err(error.into()),
    };
    match wait_until_released(paths, pid, DAEMON_STOP_TIMEOUT).await? {
        Some(_) => {
            println!("rho daemon stopped (pid {pid})");
            Ok(())
        }
        None => anyhow::bail!(
            "rho daemon (pid {pid}) did not exit within DAEMON_STOP_TIMEOUT ({DAEMON_STOP_TIMEOUT:?}); see {}",
            paths.log_file.display()
        ),
    }
}

/// Notes a stop before the daemon is asked: one from before the service does
/// not note it itself, and the service's process may wait for its lock.
fn mark_before(paths: &DaemonPaths, after: AfterStop) {
    match after {
        AfterStop::Nothing => own_service::mark_stopped(paths),
        AfterStop::Update => own_service::mark_stopped_by_rho(paths),
        AfterStop::Replacement => {}
    }
}

/// Takes back [`mark_before`] where the daemon could not be asked to stop,
/// which is the error to report.
fn forget_stop(paths: &DaemonPaths) {
    if let Err(error) = own_service::clear_stop(paths) {
        tracing::warn!(%error, "could not forget the stop; the rho service may stay stopped");
    }
}

/// Ends the service's tries to start a daemon that fails at every start.
async fn stop_service_tries(paths: &DaemonPaths) -> anyhow::Result<()> {
    let paths = paths.clone();
    tokio::task::spawn_blocking(move || {
        if lock_holder(&paths) != LockHolder::Nobody {
            return;
        }
        let Ok(service) = own_service::OwnService::of(&paths) else {
            return;
        };
        if matches!(service.state(), Ok(own_service::ServiceState::On { .. })) {
            own_service::mark_stopped(&paths);
            if let Err(error) = service.stop() {
                tracing::warn!(%error, "could not stop the rho service");
            }
        }
    })
    .await?;
    Ok(())
}

/// Asks the daemon to stop, as one being replaced when `after` says so and
/// the daemon serves `rho/daemon/replace`, which it names as
/// `stopping_notice`; an earlier daemon is stopped.
async fn ask_to_stop(client: &rho_protocol::Client, after: AfterStop) -> Result<(), ClientError> {
    let replaces = client
        .daemon_features()
        .contains(&DaemonFeature::StoppingNotice);
    match after {
        AfterStop::Replacement if replaces => client
            .request::<methods::Replace>(&ReplaceParams::default())
            .await
            .map(drop),
        AfterStop::Replacement | AfterStop::Nothing | AfterStop::Update => client
            .request::<methods::Stop>(&StopParams {})
            .await
            .map(drop),
    }
}

#[cfg(test)]
#[path = "stop_tests.rs"]
mod tests;
