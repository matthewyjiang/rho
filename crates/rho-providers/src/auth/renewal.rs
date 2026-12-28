//! The task owns the exchange and save. Dropping a turn only drops its wait.
use crate::credentials::process_lock::{LockError, RETRY};
use std::{
    future::Future,
    sync::{Arc, LazyLock, OnceLock},
    time::Duration,
};
use tokio::sync::watch;

use crate::{
    credentials::{CredentialError, CredentialStore},
    model::{ModelError, ProviderReportedErrorKind},
};

/// Codex CLI allows 45 seconds for the refresh request. This is a policy
/// limit, not a measurement; it excludes waiting for a store or another task.
pub const RENEWAL_TIMEOUT: Duration = Duration::from_secs(45);

static PROCESS_KIND: OnceLock<&'static str> = OnceLock::new();

pub(crate) fn process_kind() -> &'static str {
    match PROCESS_KIND.get().copied() {
        Some(kind @ ("daemon" | "workflow" | "rho run")) => kind,
        _ => "rho",
    }
}

// Never open the credential directory from the timer: the filesystem
// itself may be what is holding up the renewal.
tokio::task_local! { static WAITING: watch::Sender<Option<String>>; }

fn lock_error(error: LockError) -> ModelError {
    ModelError::Io(std::io::Error::other(error))
}

/// Names the host for renewal diagnostics, for example `daemon`, `rho run`
/// or `workflow`. The first call sets the name for this process.
pub fn set_renewal_process_kind(kind: &'static str) {
    let _ = PROCESS_KIND.set(kind);
}

// Match the sign-in request budget (auth/codex_oauth.rs REQUEST_TIMEOUT),
// not measured latency. Include waiting for the provider's local token lock.
const TURN_WAIT: Duration = Duration::from_secs(30);
pub(crate) const WAIT_TIMEOUT: &str = "renewal_wait_timeout";

pub(crate) fn wait_timeout_message() -> String {
    format!(
        "still renewing your sign-in after {} seconds; try again",
        TURN_WAIT.as_secs()
    )
}

pub(crate) async fn wait_for_turn<T>(
    auth: impl Future<Output = Result<T, ModelError>>,
) -> Result<T, ModelError> {
    let waiting = watch::Sender::new(None);
    tokio::time::timeout(TURN_WAIT, WAITING.scope(waiting.clone(), auth))
        .await
        .map_err(|_| {
            if let Some(holder) = waiting.borrow().clone() {
                lock_error(LockError::timeout(TURN_WAIT, Some(holder)))
            } else {
                ModelError::ProviderReported {
                    kind: ProviderReportedErrorKind::Timeout,
                    error_type: WAIT_TIMEOUT.into(),
                    message: wait_timeout_message(),
                }
            }
        })?
}

pub(crate) async fn exchange<T>(
    request: impl Future<Output = Result<T, ModelError>>,
) -> Result<T, ModelError> {
    tokio::time::timeout(RENEWAL_TIMEOUT, request)
        .await
        .map_err(|_| timed_out())?
}

pub(super) fn timed_out() -> ModelError {
    let host = PROCESS_KIND.get().copied().unwrap_or("the provider");
    ModelError::ProviderReported {
        kind: ProviderReportedErrorKind::Timeout,
        error_type: "renewal_timeout".into(),
        message: format!(
            "{host} took longer than {} seconds to renew the sign-in; try again",
            RENEWAL_TIMEOUT.as_secs()
        ),
    }
}

// Subscribe before checking shutdown: either shutdown sees the task or
// the task sees shutdown and never sends a request.
static STOPPING: LazyLock<watch::Sender<bool>> = LazyLock::new(|| watch::Sender::new(false));

/// Permanently stop accepting provider renewals and wait for existing tasks
/// to exit, including their saves. Call before stopping the runtime. Bound
/// this wait at the host, since a credential store can block indefinitely.
pub async fn finish_renewals() {
    STOPPING.send_replace(true);
    wait_for_saves().await;
}

pub(crate) async fn wait_for_saves() {
    STOPPING.closed().await;
}

pub(crate) async fn run<T: Send + 'static>(
    work: impl Future<Output = Result<T, ModelError>> + Send + 'static,
) -> Result<T, ModelError> {
    let pending = STOPPING.subscribe();
    if *pending.borrow() {
        return Err(ModelError::Interrupted);
    }
    // A synchronous keychain prompt must not occupy the executor worker
    // driving the network and shutdown timers.
    let waiting = WAITING
        .try_with(Clone::clone)
        .unwrap_or_else(|_| watch::Sender::new(None));
    tokio::task::spawn_blocking(move || {
        let _pending = pending;
        tokio::runtime::Handle::current().block_on(WAITING.scope(waiting, work))
    })
    .await
    .map_err(|_| ModelError::Interrupted)?
}

pub(crate) struct Renewal<'a> {
    _guard: tokio::sync::OwnedMutexGuard<()>,
    original: &'a dyn CredentialStore,
    pinned: Option<Arc<dyn CredentialStore>>,
    account: &'static str,
}

impl<'a> Renewal<'a> {
    pub(crate) async fn begin(
        store: &'a dyn CredentialStore,
        account: &'static str,
    ) -> Result<Self, ModelError> {
        let ((gate, pinned), pending) = crate::credentials::renewal::resolve(store, account)?;
        let guard = if let Some(pending) = pending {
            let waiting = WAITING
                .try_with(Clone::clone)
                .unwrap_or_else(|_| watch::Sender::new(None));
            tokio::time::timeout(RENEWAL_TIMEOUT, async {
                let guard = gate.lock_owned().await;
                loop {
                    let pending = pending.clone();
                    let (acquired, holder) = tokio::task::spawn_blocking(move || {
                        let acquired = pending.acquire().map_err(lock_error)?;
                        let holder = if acquired {
                            None
                        } else {
                            pending.path.holder()
                        };
                        Ok::<_, ModelError>((acquired, holder))
                    })
                    .await
                    .map_err(|_| ModelError::Interrupted)??;
                    waiting.send_replace(holder);
                    if acquired {
                        break;
                    }
                    tokio::time::sleep(RETRY).await;
                }
                Ok::<_, ModelError>(guard)
            })
            .await
            .map_err(|_| {
                lock_error(LockError::timeout(
                    RENEWAL_TIMEOUT,
                    waiting.borrow().clone(),
                ))
            })??
        } else {
            gate.lock_owned().await
        };
        Ok(Self {
            _guard: guard,
            original: store,
            pinned,
            account,
        })
    }

    pub(crate) fn store(&self) -> &dyn CredentialStore {
        self.pinned.as_deref().unwrap_or(self.original)
    }

    // Model discovery borrows a store. Rho's adapters give us an owned handle
    // so only the exchange and save outlive cancellation, not publication of
    // the model list. Embedders with borrowed-only stores own the outer task.
    pub(super) async fn finish<T: Send + 'static>(
        self,
        work: impl FnOnce(
                &dyn CredentialStore,
            ) -> futures_util::future::BoxFuture<'_, Result<T, ModelError>>
            + Send
            + 'static,
    ) -> Result<T, ModelError> {
        if let Some(store) = self.pinned {
            let guard = self._guard;
            run(async move {
                let _guard = guard;
                work(store.as_ref()).await
            })
            .await
        } else {
            work(self.original).await
        }
    }

    pub(crate) fn newer<T: serde::de::DeserializeOwned + PartialEq>(
        &self,
        previous: &T,
        login: &'static str,
    ) -> Result<Option<T>, ModelError> {
        let secret = self
            .store()
            .get_secret_fresh(self.account)?
            .ok_or_else(|| crate::model::registry::missing_credentials_error(login))?;
        let current = serde_json::from_str(&secret).map_err(|_| {
            CredentialError::InvalidData(format!(
                "the saved sign-in is damaged; run /login {login} to sign in again"
            ))
        })?;
        Ok((&current != previous).then_some(current))
    }
}
