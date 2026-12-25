//! What keeps a stopped daemon stopped. A service manager may already have
//! a process waiting for the daemon's lock, or start one every minute, as
//! Task Scheduler does; the marker tells such a process that a person
//! stopped the daemon.

use std::{
    fs, io,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use crate::daemon::DaemonPaths;

/// Notes that the daemon was asked to stop. Written while it still holds its
/// lock, so whoever gets the lock next finds it. A stop that cannot be noted
/// still goes on, and the log says so.
pub(crate) fn mark_stopped(paths: &DaemonPaths) {
    if let Err(error) = write(paths) {
        tracing::warn!(%error, "could not note that the daemon was stopped; its service may start it again");
    }
}

fn write(paths: &DaemonPaths) -> io::Result<()> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    crate::config_writer::write_bytes_atomically_with_durability(
        &paths.stop_marker(),
        now.as_millis().to_string().as_bytes(),
        // A power loss ends the login the marker holds for.
        crate::config_writer::WriteDurability::Replaceable,
    )
}

/// Forgets the stop: a daemon runs, or a person's command starts one.
pub(crate) fn clear(paths: &DaemonPaths) -> io::Result<()> {
    match fs::remove_file(paths.stop_marker()) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Whether the daemon was stopped, and none ran since.
pub(crate) fn is_stopped(paths: &DaemonPaths) -> bool {
    stopped_at(paths).is_some()
}

/// Whether the daemon was stopped after `since`, and none ran since. A stop
/// from before a reboot can seem later than that where the clock lost time,
/// but then also later than now.
pub(super) fn stopped_since(paths: &DaemonPaths, since: SystemTime) -> bool {
    stopped_at(paths).is_some_and(|stopped| (since..=SystemTime::now()).contains(&stopped))
}

/// When the daemon was stopped, unless one ran since.
fn stopped_at(paths: &DaemonPaths) -> Option<SystemTime> {
    let millis = fs::read_to_string(paths.stop_marker()).ok()?;
    Some(UNIX_EPOCH + Duration::from_millis(millis.trim().parse().ok()?))
}
