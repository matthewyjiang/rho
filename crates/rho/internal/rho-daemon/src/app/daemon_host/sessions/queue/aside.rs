//! Queue files that did not read, as one a newer Rho saved does not in an
//! older one. Each is set aside under a name of its own, so neither the
//! session's next queue nor another such file replaces it, and the session
//! says so once, to the first person who opens it.

use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};

use rho_protocol::SessionEvent;

use super::Queues;
use crate::app::daemon_host::sessions::LoadedSession;

/// The extension of a file set aside; one after the first has a number too.
pub(super) const ASIDE: &str = "unreadable";
/// What the name of the empty file beside it adds, once its session said so.
pub(super) const TOLD: &str = ".told";

/// Moves the queue file `path` to the first name that neither a file nor the
/// marker of one that is gone takes: its session's `<id>.unreadable`, then
/// `<id>.unreadable-2`. Only the starting daemon does, one file at a time.
/// One that can't be renamed, as while another program holds it open, is
/// copied, since the session's next queue replaces it; until then, each start
/// finds it again. Returns the name.
pub(super) fn set_aside(path: &Path) -> io::Result<PathBuf> {
    let mut aside = path.with_extension(ASIDE);
    let mut count = 1;
    while aside.try_exists()? || is_told(&aside) {
        count += 1;
        aside = path.with_extension(format!("{ASIDE}-{count}"));
    }
    if fs::rename(path, &aside).is_err() {
        if let Err(error) = fs::copy(path, &aside) {
            // Part of it would read as a file set aside.
            let _ = fs::remove_file(&aside);
            return Err(error);
        }
    }
    Ok(aside)
}

/// Whether the session of the file set `aside` told of it.
pub(super) fn is_told(aside: &Path) -> bool {
    marker(aside).exists()
}

fn marker(aside: &Path) -> PathBuf {
    let mut marker = OsString::from(aside);
    marker.push(TOLD);
    marker.into()
}

fn mark_told(aside: &Path) -> io::Result<()> {
    fs::write(marker(aside), "")?;
    aside.parent().map_or(Ok(()), rho_atomic_file::sync_dir)
}

impl Queues {
    /// Tells `session`'s clients of each of its queue files that did not
    /// read, once. Call as a person's client attached, under the turn lock:
    /// it follows the session by then, so it hears this whatever its replay
    /// holds.
    pub(in crate::app::daemon_host::sessions) fn tell_set_aside(&self, session: &LoadedSession) {
        let files = self.untold().remove(&session.id).unwrap_or_default();
        for file in files {
            session.feed.publish([SessionEvent::Notice {
                text: format!(
                    "could not read this session's waiting messages, which a newer rho may have saved; they won't run, and are kept in {}",
                    file.display()
                ),
            }]);
            // After: one said twice is better than one never said.
            if let Err(error) = mark_told(&file) {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::queue::aside", path = %file.display(), %error, "could not note that a session told of its unreadable queue");
            }
            session.jobs.work_moved(&session.job);
        }
    }
}
