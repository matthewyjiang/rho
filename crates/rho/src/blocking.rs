//! Waits that block a thread in the middle of async code.

use rho_protocol::{ErrorCode, RpcError};
use tokio::runtime::{Handle, RuntimeFlavor};

/// Runs `work`, which blocks, on this thread, letting a runtime worker's
/// other tasks move to another thread first. The calling task waits for it.
pub(crate) fn in_place<T>(work: impl FnOnce() -> T) -> T {
    match Handle::try_current().map(|handle| handle.runtime_flavor()) {
        Ok(RuntimeFlavor::MultiThread) => tokio::task::block_in_place(work),
        // It panics on a current-thread runtime, which has no other thread.
        _ => work(),
    }
}

/// Runs blocking file work off the runtime's threads.
pub(crate) async fn host_work<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, RpcError> {
    tokio::task::spawn_blocking(work).await.map_err(|error| {
        RpcError::new(
            ErrorCode::InternalError,
            format!("the work on the daemon's machine stopped: {error}"),
        )
    })
}
