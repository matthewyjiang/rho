//! What slows down a service that fails at every start.

use std::time::Duration;

use crate::daemon::{platform, service::ServiceManager, DaemonPaths, StopRequests};

/// How long the service's process stays after a start that failed, before it
/// ends and its manager starts it again.
//
// The manager is told to start a crashed daemon again after a second, and
// systemd before 254 can't make later tries slower. Without this wait, a
// damaged `identity.json` cost 24 starts in 30 s on systemd 249: up to 2% of
// a core with a debug build, 18 MB of daemon log a day and 14 MB of the
// manager's. A minute is what Task Scheduler takes between its tries.
const FAILED_START_WAIT: Duration = Duration::from_secs(60);

/// What the service's process does about a start that failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FailedStart {
    /// Ends as failed, so its manager starts it again.
    TryAgain,
    /// Ends as stopped: it was asked to while it waited.
    Stop,
}

/// Waits [`FAILED_START_WAIT`] in the service's process, whose manager would
/// start it again within seconds. It holds no lock meanwhile: a client that
/// needs a daemon gives up on the service after a few seconds and starts one
/// itself, which moves into the service later.
pub(crate) async fn wait_after_failed_start(paths: &DaemonPaths) -> FailedStart {
    let waits_itself = matches!(
        platform::service_manager(),
        Ok(ServiceManager::TaskScheduler)
    );
    if !super::in_service() || waits_itself {
        return FailedStart::TryAgain;
    }
    // A runtime that listened for signals once no longer ends by them.
    let mut stops = match StopRequests::listen(paths) {
        Ok(stops) => stops,
        Err(error) => {
            tracing::warn!(%error, "could not listen for a stop; not waiting before the next start");
            return FailedStart::TryAgain;
        }
    };
    tracing::warn!("the rho service tries again after FAILED_START_WAIT ({FAILED_START_WAIT:?})");
    tokio::select! {
        signal = stops.recv() => {
            tracing::info!(%signal, "stopped before the next start");
            FailedStart::Stop
        }
        () = tokio::time::sleep(FAILED_START_WAIT) => FailedStart::TryAgain,
    }
}
