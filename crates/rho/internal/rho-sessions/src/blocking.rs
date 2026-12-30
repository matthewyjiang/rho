//! Waits that block a thread in the middle of async code.

use rho_protocol::RpcError;
use tokio::{sync::Semaphore, task::JoinError};

/// Runs blocking file work off the runtime's threads.
pub async fn host_work<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, RpcError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(rho_host_process::host_work_stopped)
}

/// Calls that wait for the disk, run off the runtime's threads. Only a few run
/// at once, over all sessions: with a disk that hangs, those of many sessions
/// would otherwise fill the pool that everything else saves on.
pub struct DiskCalls(Semaphore);

impl DiskCalls {
    /// Each takes a millisecond at most on a disk that answers.
    const AT_ONCE: usize = 8;

    pub const fn few_at_once() -> Self {
        Self(Semaphore::const_new(Self::AT_ONCE))
    }

    /// Runs `work` in its turn. It keeps its place until it ends, also when
    /// the caller stops waiting.
    pub async fn run<T: Send + 'static>(
        &'static self,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, JoinError> {
        // Fails only once closed, which nothing does.
        let place = self.0.acquire().await.ok();
        tokio::task::spawn_blocking(move || {
            let _place = place;
            work()
        })
        .await
    }
}
