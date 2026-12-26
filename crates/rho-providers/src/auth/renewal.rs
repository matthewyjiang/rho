//! The task owns the exchange and save. Dropping a turn only drops its wait.
use std::{future::Future, sync::Arc, time::Duration};

use crate::{
    credentials::{CredentialError, CredentialStore},
    model::{ModelError, ProviderReportedErrorKind},
};

// Codex CLI allows 45 seconds for the refresh request. This is a policy
// limit, not a measurement; it excludes waiting for a store or another task.
pub(super) const NETWORK_LIMIT: Duration = Duration::from_secs(45);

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
    tokio::time::timeout(TURN_WAIT, auth)
        .await
        .map_err(|_| ModelError::ProviderReported {
            kind: ProviderReportedErrorKind::Timeout,
            error_type: WAIT_TIMEOUT.into(),
            message: wait_timeout_message(),
        })?
}

pub(crate) async fn exchange<T>(
    request: impl Future<Output = Result<T, ModelError>>,
) -> Result<T, ModelError> {
    tokio::time::timeout(NETWORK_LIMIT, request)
        .await
        .map_err(|_| timed_out())?
}

pub(super) fn timed_out() -> ModelError {
    ModelError::ProviderReported {
        kind: ProviderReportedErrorKind::Timeout,
        error_type: "renewal_timeout".into(),
        message: format!(
            "renewing the sign-in took longer than {} seconds; try again",
            NETWORK_LIMIT.as_secs()
        ),
    }
}

pub(crate) async fn run<T: Send + 'static>(
    work: impl Future<Output = Result<T, ModelError>> + Send + 'static,
) -> Result<T, ModelError> {
    tokio::spawn(work)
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
        let (gate, pinned) = store.renewal_gate(account)?;
        Ok(Self {
            _guard: gate.lock_owned().await,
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
