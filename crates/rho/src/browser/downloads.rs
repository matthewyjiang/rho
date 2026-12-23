//! Where the browser's downloads go: unfinished ones to a directory of the
//! daemon's, and each session's finished ones to `downloads` in the
//! session's temp directory, which its commands have as `TMPDIR`.

use crate::session_temp_dir::{temp_root, SessionTempDir};
use rho_browser::downloads::{DownloadOptions, Downloads};
use rho_sdk::SessionId;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

/// The daemon's directory for unfinished downloads. What a daemon that
/// crashed left there is deleted before this one first uses it: a daemon has
/// its rho home, which names the directory, to itself.
pub(super) struct Unfinished {
    rho_home: PathBuf,
    cleared: Mutex<bool>,
}

impl Unfinished {
    pub(super) fn new(rho_home: &Path) -> Arc<Self> {
        Arc::new(Self {
            rho_home: rho_home.to_path_buf(),
            cleared: Mutex::new(false),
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

    /// Session `session`'s downloads, unfinished here.
    pub(super) fn of_session(self: &Arc<Self>, session: &SessionId) -> Downloads {
        let unfinished = Arc::clone(self);
        let session = session.clone();
        Downloads::new(DownloadOptions::new(
            Arc::new(move || unfinished.prepare()),
            Arc::new(move || {
                SessionTempDir::downloads(&temp_root(), &session).map_err(io::Error::other)
            }),
        ))
    }
}
