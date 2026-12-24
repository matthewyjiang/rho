//! Keeps some space free where downloads are kept.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::time::Instant;

/// How long after one download was cancelled for want of space no other is,
/// so that the space of its file can come back first: the browser may still
/// have the file open. Half of 15 files of 400 MB took over 0.13 s on ext4,
/// and over 0.56 s with the browser's two cores shared with eight busy
/// processes (chrome-headless-shell 158, Linux). The largest file is five
/// times that.
const BACK_WITHIN: Duration = Duration::from_secs(3);

/// What is left where downloads are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Free {
    pub bytes: u64,
    pub of: Resource,
}

/// What a download can use up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Resource {
    #[error("the file system downloads are on")]
    FileSystem,
    /// Where files are kept in memory, as on tmpfs.
    #[error("the memory of this machine, where downloads are kept,")]
    Memory,
}

/// Says what is free for files in a directory.
pub type MeasureFree = Arc<dyn Fn(&Path) -> std::io::Result<Free> + Send + Sync>;

/// What downloads are to leave free. Its clones share when one was last
/// cancelled for want of space.
#[derive(Clone)]
pub struct Space {
    pub(super) reserve: u64,
    measure: MeasureFree,
    cancelled: Arc<Mutex<Option<Instant>>>,
}

impl Space {
    /// Has downloads leave `reserve` bytes of what `measure` says is free.
    pub fn new(reserve: u64, measure: MeasureFree) -> Self {
        Self {
            reserve,
            measure,
            cancelled: Arc::default(),
        }
    }

    /// Space without end, for tests of something else.
    pub fn unlimited() -> Self {
        let free = Free {
            bytes: u64::MAX,
            of: Resource::FileSystem,
        };
        Self::new(0, Arc::new(move |_| Ok(free)))
    }

    /// What is free in `dir`. `None` if that is unknown, and then nothing is
    /// kept free.
    pub(super) fn free(&self, dir: &Path) -> Option<Free> {
        (self.measure)(dir).ok()
    }

    /// Whether a download may be cancelled for want of space with `free`
    /// left, which the caller then does. Below half the reserve it may be
    /// at any time, so that waiting for space does not use it all up.
    pub(super) fn may_cancel(&self, free: Free) -> bool {
        let mut cancelled = self
            .cancelled
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let may =
            free.bytes < self.reserve / 2 || cancelled.is_none_or(|at| at.elapsed() >= BACK_WITHIN);
        if may {
            *cancelled = Some(Instant::now());
        }
        may
    }
}

#[cfg(test)]
#[path = "space_tests.rs"]
mod tests;
