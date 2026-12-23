//! Where the browser's downloads go: unfinished ones to a directory of the
//! daemon's, and each session's finished ones to `downloads` in the
//! session's temp directory, which its commands have as `TMPDIR`.

use crate::session_temp_dir::{temp_root, SessionTempDir};
use rho_browser::downloads::{DownloadOptions, Downloads};
use rho_sdk::SessionId;
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

/// The daemon's directory for unfinished downloads. What a daemon that
/// crashed left there is deleted before this one first uses it: a daemon has
/// its rho home, which names the directory, to itself.
pub(super) struct Unfinished {
    rho_home: PathBuf,
    cleared: Mutex<bool>,
    /// Each session's downloads, which outlive the session's unload, so one
    /// opened again is told what the unload cut off.
    sessions: Mutex<HashMap<SessionId, Downloads>>,
}

impl Unfinished {
    pub(super) fn new(rho_home: &Path) -> Arc<Self> {
        Arc::new(Self {
            rho_home: rho_home.to_path_buf(),
            cleared: Mutex::new(false),
            sessions: Mutex::default(),
        })
    }

    fn prepare(&self) -> io::Result<PathBuf> {
        // Held throughout, so no context's directory is made before the
        // rest is deleted.
        let mut cleared = self.cleared.lock().unwrap_or_else(PoisonError::into_inner);
        let prepare = || {
            SessionTempDir::unfinished_downloads(&temp_root(), &self.rho_home)
                .map_err(io::Error::other)
        };
        let dir = prepare()?;
        if *cleared {
            return Ok(dir);
        }
        std::fs::remove_dir_all(&dir)?;
        *cleared = true;
        prepare()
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
        ))
    }
}
