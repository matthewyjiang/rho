//! What keeps a stopped daemon stopped. A service manager may already have
//! a process waiting for the daemon's lock, or start one every minute, as
//! Task Scheduler does; the marker tells such a process that the daemon was
//! stopped. It also says whether a person asked for that, or rho did for a
//! moment, as an update does.

use std::{
    fs, io,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use crate::daemon::DaemonPaths;

/// What the marker of a stop that rho made for itself ends with.
const BY_RHO: &str = " rho";

/// Notes that a person stopped the daemon. Written while it still holds its
/// lock, so whoever gets the lock next finds it. A stop that cannot be noted
/// still goes on, and the log says so.
pub(crate) fn mark_stopped(paths: &DaemonPaths) {
    mark(paths, "");
}

/// [`mark_stopped`], for a stop rho made to put something in the daemon's
/// place, so whoever needs the daemon may start it again.
pub(crate) fn mark_stopped_by_rho(paths: &DaemonPaths) {
    mark(paths, BY_RHO);
}

/// Notes that the daemon ends now, stopped by whom the marker already says,
/// if someone noted that as they asked it to.
pub(crate) fn mark_ending(paths: &DaemonPaths) {
    let by_rho = read(paths).is_some_and(|marker| marker.ends_with(BY_RHO));
    mark(paths, if by_rho { BY_RHO } else { "" });
}

fn mark(paths: &DaemonPaths, by: &str) {
    if let Err(error) = write(paths, by) {
        tracing::warn!(%error, "could not note that the daemon was stopped; its service may start it again");
    }
}

fn write(paths: &DaemonPaths, by: &str) -> io::Result<()> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    crate::config_writer::write_bytes_atomically_with_durability(
        &paths.stop_marker(),
        format!("{}{by}", now.as_millis()).as_bytes(),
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

/// Whether a person stopped the daemon after this process started, and none
/// ran since.
pub(crate) fn stopped_by_person_since_this_process(paths: &DaemonPaths) -> bool {
    stopped_by_person_since(paths, super::process::started())
}

pub(super) fn stopped_by_person_since(paths: &DaemonPaths, since: SystemTime) -> bool {
    stopped_since(paths, since) && read(paths).is_some_and(|marker| !marker.ends_with(BY_RHO))
}

/// When the daemon was stopped, unless one ran since.
fn stopped_at(paths: &DaemonPaths) -> Option<SystemTime> {
    let marker = read(paths)?;
    let millis = marker.strip_suffix(BY_RHO).unwrap_or(&marker);
    Some(UNIX_EPOCH + Duration::from_millis(millis.parse().ok()?))
}

fn read(paths: &DaemonPaths) -> Option<String> {
    let marker = fs::read_to_string(paths.stop_marker()).ok()?;
    Some(marker.trim_end().to_owned())
}
