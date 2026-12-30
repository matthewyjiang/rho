//! Where the browser's downloads go: unfinished ones to a directory of the
//! daemon's, and each session's finished ones to `downloads` in the
//! session's temp directory, which its commands have as `TMPDIR`.

use super::free_space::{free_space, FREE_RESERVE};
use crate::session_temp_dir::{temp_root, SessionTempDir};
use rho_browser::downloads::{DownloadOptions, Downloads, Space};
use rho_sdk::SessionId;
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

/// The daemon's directory for unfinished downloads. What a daemon that
/// crashed left there is deleted when this one first uses it: a daemon has
/// its rho home, which names the directory, to itself.
pub(super) struct Unfinished {
    rho_home: PathBuf,
    cleared: Mutex<bool>,
    /// What every session's downloads leave free.
    space: Space,
    /// Each session's downloads, which outlive the session's unload, so one
    /// opened again is told what the unload cut off.
    sessions: Mutex<HashMap<SessionId, Downloads>>,
}

impl Unfinished {
    pub(super) fn new(rho_home: &Path) -> Arc<Self> {
        Arc::new(Self {
            rho_home: rho_home.to_path_buf(),
            cleared: Mutex::new(false),
            space: Space::new(FREE_RESERVE, Arc::new(free_space)),
            sessions: Mutex::default(),
        })
    }

    fn prepare(&self) -> io::Result<PathBuf> {
        // Held throughout, so no context's directory is among those listed.
        let mut cleared = self.cleared.lock().unwrap_or_else(PoisonError::into_inner);
        let dir = SessionTempDir::unfinished_downloads(&temp_root(), &self.rho_home)
            .map_err(io::Error::other)?;
        if !*cleared {
            let left: Vec<PathBuf> = std::fs::read_dir(&dir)?
                .filter_map(|entry| Some(entry.ok()?.path()))
                .collect();
            // No context waits for it: there may be gigabytes, and one that
            // cannot be deleted, as while a browser that outlived its daemon
            // has it open on Windows, is in nobody's way.
            std::thread::spawn(move || {
                for left in left {
                    if let Err(error) = std::fs::remove_dir_all(&left) {
                        tracing::warn!(target: "rho_coding_agent::browser::downloads", path = %left.display(), %error, "could not delete unfinished downloads of an earlier daemon");
                    }
                }
            });
            *cleared = true;
        }
        Ok(dir)
    }

    /// Session `session`'s downloads, unfinished here: those it had when it
    /// was last open in this daemon, if it was not told of them all.
    pub(super) fn of_session(self: &Arc<Self>, session: &SessionId) -> Downloads {
        let mut sessions = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        sessions.retain(|_, downloads| !downloads.is_spent());
        sessions
            .entry(session.clone())
            .or_insert_with(|| self.new_downloads(session))
            .clone()
    }

    fn new_downloads(self: &Arc<Self>, session: &SessionId) -> Downloads {
        // Weak, as `sessions` holds what this returns.
        let unfinished = Arc::downgrade(self);
        let session = session.clone();
        Downloads::new(DownloadOptions::new(
            Arc::new(move || match unfinished.upgrade() {
                Some(unfinished) => unfinished.prepare(),
                None => Err(io::Error::other("the browser service is gone")),
            }),
            Arc::new(move || {
                SessionTempDir::downloads(&temp_root(), &session).map_err(io::Error::other)
            }),
            self.space.clone(),
        ))
    }
}
