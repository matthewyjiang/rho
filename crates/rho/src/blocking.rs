//! Waits that block a thread in the middle of async code.

use rho_protocol::RpcError;

/// Runs blocking file work off the runtime's threads.
pub(crate) async fn host_work<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, RpcError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(rho_host_process::host_work_stopped)
}
