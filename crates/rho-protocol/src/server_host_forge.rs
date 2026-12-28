//! The `rho/forge/*` host calls ([`crate::methods::FORGE_LIST`] and the
//! rest): the [`ForgeService`] that answers them, and decoding and running
//! them for [`crate::server_host::HostCall`], behind one of its variants.

use std::future::Future;

use serde_json::Value;

use crate::methods::*;
use crate::{
    server_codec::{decode_params, unsupported},
    server_host::Caller,
    ErrorCode, RpcError,
};

/// The daemon's answers to `rho/forge/*`, which
/// [`crate::HostService::forge`] hands out. Each method answers
/// [`ErrorCode::MethodNotFound`] unless overridden. They are host calls:
/// see [`crate::HostService`].
pub trait ForgeService: Send + Sync {
    /// Answers `rho/forge/list`.
    fn list(
        &self,
        caller: Caller,
        params: ForgeListParams,
    ) -> impl Future<Output = Result<ForgeListResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(FORGE_LIST)
    }

    /// Answers `rho/forge/act`.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): rename ForgeService::act_by_host to act once rho/forge/pull_request/act, whose method holds the name, is removed.
    fn act_by_host(
        &self,
        caller: Caller,
        params: ForgeActParams,
    ) -> impl Future<Output = Result<ForgeActResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(FORGE_ACT)
    }

    /// Answers `rho/forge/diff`.
    fn diff(
        &self,
        caller: Caller,
        params: ForgeDiffParams,
    ) -> impl Future<Output = Result<ForgeDiff, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(FORGE_DIFF)
    }

    /// Answers `rho/forge/artifacts`.
    fn artifacts(
        &self,
        caller: Caller,
        params: ForgeArtifactsParams,
    ) -> impl Future<Output = Result<ForgeArtifactsResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(FORGE_ARTIFACTS)
    }

    /// Answers `rho/forge/show`.
    fn show(
        &self,
        caller: Caller,
        params: ForgeShowParams,
    ) -> impl Future<Output = Result<PullRequestDetail, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(FORGE_SHOW)
    }

    /// Answers `rho/forge/status`.
    fn status(
        &self,
        caller: Caller,
        params: ForgeStatusParams,
    ) -> impl Future<Output = Result<GhStatus, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(FORGE_STATUS)
    }

    /// Answers `rho/forge/pull_request/act`.
    fn act(
        &self,
        caller: Caller,
        params: ForgePullRequestActParams,
    ) -> impl Future<Output = Result<ForgePullRequestActResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(FORGE_PULL_REQUEST_ACT)
    }

    /// Answers `rho/forge/fetch`.
    fn fetch(
        &self,
        caller: Caller,
        params: ForgeFetchParams,
    ) -> impl Future<Output = Result<ForgeFetchResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(FORGE_FETCH)
    }
}

/// An `rho/forge/*` call whose params decoded.
pub(crate) enum ForgeCall {
    List(ForgeListParams),
    ActByHost(ForgeActParams),
    Diff(ForgeDiffParams),
    Artifacts(ForgeArtifactsParams),
    Show(ForgeShowParams),
    Status(ForgeStatusParams),
    Act(ForgePullRequestActParams),
    Fetch(ForgeFetchParams),
}

impl ForgeCall {
    /// Every method named under it is a forge call.
    pub(crate) const PREFIX: &str = "rho/forge/";

    /// Decodes a request for a method named under [`Self::PREFIX`], or
    /// refuses one this crate does not know.
    pub(crate) fn decode(method: &str, params: Option<Value>) -> Result<Self, RpcError> {
        match method {
            FORGE_LIST => decode_params::<ForgeList>(params).map(Self::List),
            FORGE_ACT => decode_params::<ForgeAct>(params).map(Self::ActByHost),
            FORGE_DIFF => decode_params::<ForgeDiffMethod>(params).map(Self::Diff),
            FORGE_ARTIFACTS => decode_params::<ForgeArtifacts>(params).map(Self::Artifacts),
            FORGE_SHOW => decode_params::<ForgeShow>(params).map(Self::Show),
            FORGE_STATUS => decode_params::<ForgeStatus>(params).map(Self::Status),
            FORGE_PULL_REQUEST_ACT => decode_params::<ForgePullRequestAct>(params).map(Self::Act),
            FORGE_FETCH => decode_params::<ForgeFetch>(params).map(Self::Fetch),
            method => Err(RpcError::new(
                ErrorCode::MethodNotFound,
                format!("unknown method {method}"),
            )),
        }
    }

    /// Runs the call, which `caller` made, returning its answer.
    pub(crate) async fn run(
        self,
        forge: &impl ForgeService,
        caller: Caller,
    ) -> Result<Value, RpcError> {
        let call = caller.clone();
        match self {
            Self::List(params) => call.answer::<ForgeList>(forge.list(caller, params).await),
            Self::ActByHost(params) => {
                call.answer::<ForgeAct>(forge.act_by_host(caller, params).await)
            }
            Self::Diff(params) => call.answer::<ForgeDiffMethod>(forge.diff(caller, params).await),
            Self::Artifacts(params) => {
                call.answer::<ForgeArtifacts>(forge.artifacts(caller, params).await)
            }
            Self::Show(params) => call.answer::<ForgeShow>(forge.show(caller, params).await),
            Self::Status(params) => call.answer::<ForgeStatus>(forge.status(caller, params).await),
            Self::Act(params) => {
                call.answer::<ForgePullRequestAct>(forge.act(caller, params).await)
            }
            Self::Fetch(params) => call.answer::<ForgeFetch>(forge.fetch(caller, params).await),
        }
    }
}
