//! `rho/triggers/*`: the [`TriggerService`] that answers them, which
//! [`crate::HostService::triggers`] hands out.

use std::{future::Future, sync::Arc};

use tokio::sync::watch;

use crate::methods::*;
use crate::{server_codec::unsupported, RpcError};

/// Every trigger the daemon keeps, published whole each time one changes.
/// [`TriggerService::list`] returns one; the connection answers with its
/// current list, then sends each later one that differs as a
/// `rho/triggers/changed` notification.
pub struct TriggerWatch(pub(crate) watch::Receiver<Arc<TriggerList>>);

impl TriggerWatch {
    pub fn new(receiver: watch::Receiver<Arc<TriggerList>>) -> Self {
        Self(receiver)
    }
}

/// Keeps the machine's triggers and runs them. Each method answers
/// [`crate::ErrorCode::MethodNotFound`] unless overridden; a daemon that
/// serves them all names [`DaemonFeature::Triggers`].
pub trait TriggerService: Send + Sync {
    /// Answers `rho/triggers/list`, and tells of later changes.
    fn list(
        &self,
        params: TriggersListParams,
    ) -> impl Future<Output = Result<TriggerWatch, RpcError>> + Send {
        let _ = params;
        unsupported(TRIGGERS_LIST)
    }

    /// Handles `rho/triggers/save`: runs a new or changed check once, and
    /// keeps nothing when it fails.
    fn save(
        &self,
        params: TriggersSaveParams,
    ) -> impl Future<Output = Result<TriggersSaveResponse, RpcError>> + Send {
        let _ = params;
        unsupported(TRIGGERS_SAVE)
    }

    /// Handles `rho/triggers/remove`.
    fn remove(
        &self,
        params: TriggersRemoveParams,
    ) -> impl Future<Output = Result<TriggersRemoveResponse, RpcError>> + Send {
        let _ = params;
        unsupported(TRIGGERS_REMOVE)
    }

    /// Handles `rho/triggers/pause`.
    fn pause(
        &self,
        params: TriggersPauseParams,
    ) -> impl Future<Output = Result<TriggersPauseResponse, RpcError>> + Send {
        let _ = params;
        unsupported(TRIGGERS_PAUSE)
    }

    /// Handles `rho/triggers/run`.
    fn run(
        &self,
        params: TriggersRunParams,
    ) -> impl Future<Output = Result<TriggerRunAnswer, RpcError>> + Send {
        let _ = params;
        unsupported(TRIGGERS_RUN)
    }
}
