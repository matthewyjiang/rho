//! The folders sessions and runs are opening in, from before a worktree
//! is added for one until its job names the folder. Deleting a worktree
//! asks, since nothing else knows of them yet.

use std::{
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
};

/// Every [`Opening`] of this process, a folder once for each.
static OPENING: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

fn all() -> MutexGuard<'static, Vec<PathBuf>> {
    // Only pushed to and removed from whole.
    OPENING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Something opening in a folder. Hold it until a job, or a loaded session,
/// names the folder.
#[derive(Debug)]
#[must_use]
pub(crate) struct Opening(PathBuf);

/// Says that something opens in `folder`, canonical, until the guard drops.
pub(crate) fn opening(folder: &Path) -> Opening {
    all().push(folder.to_owned());
    Opening(folder.to_owned())
}

/// Whether something is opening in `folder`, or anywhere inside it.
pub(crate) fn is_opening_in(folder: &Path) -> bool {
    all().iter().any(|opening| opening.starts_with(folder))
}

impl Drop for Opening {
    fn drop(&mut self) {
        let mut all = all();
        if let Some(index) = all.iter().position(|opening| *opening == self.0) {
            all.swap_remove(index);
        }
    }
}
