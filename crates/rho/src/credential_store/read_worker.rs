use std::time::{Duration, Instant};

use rho_providers::credentials::{CredentialError, CredentialResult};

const READ_BUDGET: Duration = Duration::from_secs(4);

/// Bounds how long a request waits for a read-only credential operation.
/// A started blocking task can't be cancelled; OS reads must also have their own deadline.
pub(crate) async fn read_off_workers<T: Send + 'static>(
    operation: impl FnOnce() -> T + Send + 'static,
) -> CredentialResult<T> {
    let started = Instant::now();
    let mut read = tokio::task::spawn_blocking(operation);
    match tokio::time::timeout(READ_BUDGET, &mut read).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
        Ok(Err(error)) => Err(CredentialError::StoreUnavailable(error.to_string())),
        Err(_) => {
            read.abort();
            let elapsed = started.elapsed();
            tracing::warn!(?elapsed, limit = ?READ_BUDGET, "credential read deadline exceeded");
            Err(CredentialError::StoreUnavailable(format!(
                "credential reads exceeded their {READ_BUDGET:?} deadline (elapsed: {elapsed:?}); unlock the OS keyring or set `behavior.credential_store = \"file\"` in config.toml"
            )))
        }
    }
}
