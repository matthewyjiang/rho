//! The sockets a daemon of this process serves, for code of the same process
//! that connects to one as any client does, as the session control its
//! sessions and MCP hosts call. Such a call goes through [`super::connect`],
//! which asks here.
//!
//! A daemon that restarts keeps its socket, where whoever connects waits for
//! the restarted one. The daemon itself must not: that one starts only once
//! this one answered the requests it read, which would wait for a connection
//! only that one takes. So here the socket counts as gone from when the
//! daemon was asked to end.
//!
//! `connect_raw` doesn't ask: it returns without waiting for an answer. Nor
//! does `connect_restarting`, whose callers want the restarted daemon: other
//! processes, and the webhook watches of the daemon's own MCP server, which
//! no restart waits for.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
};

use rho_sdk::CancellationToken;

use super::paths::DaemonPaths;

/// By socket, what is cancelled once its daemon was asked to end.
static SERVED: Mutex<BTreeMap<PathBuf, CancellationToken>> = Mutex::new(BTreeMap::new());

fn served() -> MutexGuard<'static, BTreeMap<PathBuf, CancellationToken>> {
    SERVED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A daemon of this process that has `socket`, until dropped.
pub(super) struct ServedHere {
    socket: PathBuf,
}

impl ServedHere {
    /// `socket`'s daemon, which was asked to end once `ending` is cancelled.
    /// The daemon's lock makes it the socket's only one.
    pub(super) fn new(socket: &Path, ending: CancellationToken) -> Self {
        served().insert(socket.to_owned(), ending);
        Self {
            socket: socket.to_owned(),
        }
    }
}

impl Drop for ServedHere {
    fn drop(&mut self) {
        served().remove(&self.socket);
    }
}

/// Resolves once a daemon of this process that has `socket` was asked to
/// end; never for another process's.
pub(super) async fn ending(socket: &Path) {
    let ending = served().get(socket).cloned();
    match ending {
        Some(ending) => ending.cancelled().await,
        None => std::future::pending().await,
    }
}

/// Resolves once this process was asked to end as this rho home's daemon,
/// for a request it runs that would wait for something else past that;
/// never in a process that is not the daemon.
pub(crate) async fn ending_here() {
    match DaemonPaths::of_this_process() {
        Ok(paths) => ending(&paths.socket).await,
        Err(_) => std::future::pending().await,
    }
}

#[cfg(test)]
#[path = "served_here_tests.rs"]
mod tests;
