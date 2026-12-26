//! `rho/triggers/*`: the [`TriggerService`] that answers them, which
//! [`crate::HostService::triggers`] hands out.

use std::{future::Future, sync::Arc};

use serde_json::Value;
use tokio::sync::watch;

use crate::methods::*;
use crate::{
    server_calls::{answer, Answer},
    server_codec::{decode_params, unsupported},
    ErrorCode, RpcError,
};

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

    /// Handles `rho/triggers/limit`.
    fn limit(
        &self,
        params: TriggersLimitParams,
    ) -> impl Future<Output = Result<TriggersLimitResponse, RpcError>> + Send {
        let _ = params;
        unsupported(TRIGGERS_LIMIT)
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

/// A `rho/triggers/*` request, other than `rho/triggers/list`, whose params decoded.
pub(crate) enum TriggerCall {
    Save(TriggersSaveParams),
    Remove(TriggersRemoveParams),
    Pause(TriggersPauseParams),
    Limit(TriggersLimitParams),
    Run(TriggersRunParams),
}

impl TriggerCall {
    /// What the name of each of its methods starts with.
    pub(crate) const PREFIX: &str = "rho/triggers/";

    /// Decodes a request for a method named under [`Self::PREFIX`], or
    /// refuses one the protocol does not define.
    pub(crate) fn decode(method: &str, params: Option<Value>) -> Result<Self, RpcError> {
        match method {
            TRIGGERS_SAVE => decode_params::<TriggersSave>(params).map(Self::Save),
            TRIGGERS_REMOVE => decode_params::<TriggersRemove>(params).map(Self::Remove),
            TRIGGERS_PAUSE => decode_params::<TriggersPause>(params).map(Self::Pause),
            TRIGGERS_LIMIT => decode_params::<TriggersLimit>(params).map(Self::Limit),
            TRIGGERS_RUN => decode_params::<TriggersRun>(params).map(Self::Run),
            method => Err(RpcError::new(
                ErrorCode::MethodNotFound,
                format!("unknown method {method}"),
            )),
        }
    }

    /// The [`Answer`] to the call.
    pub(crate) fn run(self, service: &impl TriggerService) -> Answer<'_> {
        match self {
            Self::Save(params) => answer::<TriggersSave, _>(|| service.save(params)),
            Self::Remove(params) => answer::<TriggersRemove, _>(|| service.remove(params)),
            Self::Pause(params) => answer::<TriggersPause, _>(|| service.pause(params)),
            Self::Limit(params) => answer::<TriggersLimit, _>(|| service.limit(params)),
            Self::Run(params) => answer::<TriggersRun, _>(|| service.run(params)),
        }
    }
}
