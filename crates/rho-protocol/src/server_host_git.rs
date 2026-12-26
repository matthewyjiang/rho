//! The `rho/git/*` host calls ([`crate::methods::GIT_REPOS`] and the rest):
//! the [`GitService`] that answers them, and decoding and running them for
//! [`crate::server_host::HostCall`], behind one of its variants.

use std::future::Future;

use serde_json::Value;

use crate::methods::*;
use crate::{
    server_codec::{decode_params, unsupported, Encoded},
    server_host::Caller,
    ErrorCode, RpcError,
};

/// The daemon's answers to `rho/git/*`, which [`crate::HostService::git`]
/// hands out. Each method answers [`ErrorCode::MethodNotFound`] unless
/// overridden. They are host calls: see [`crate::HostService`].
pub trait GitService: Send + Sync {
    /// Answers `rho/git/repos`.
    fn repos(
        &self,
        caller: Caller,
        params: GitReposParams,
    ) -> impl Future<Output = Result<GitReposResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(GIT_REPOS)
    }

    /// Answers `rho/git/diff`.
    fn diff(
        &self,
        caller: Caller,
        params: GitDiffParams,
    ) -> impl Future<Output = Result<GitDiff, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(GIT_DIFF)
    }

    /// Answers `rho/git/clone`.
    fn clone_repo(
        &self,
        caller: Caller,
        params: GitCloneParams,
    ) -> impl Future<Output = Result<GitCloneResponse, RpcError>> + Send {
        let _ = (caller, params);
        unsupported(GIT_CLONE)
    }
}

/// An `rho/git/*` call whose params decoded.
pub(crate) enum GitCall {
    Repos(GitReposParams),
    Diff(GitDiffParams),
    Clone(GitCloneParams),
}

impl GitCall {
    /// Every method named under it is a git call.
    pub(crate) const PREFIX: &str = "rho/git/";

    /// Decodes a request for a method named under [`Self::PREFIX`], or
    /// refuses one this crate does not know.
    pub(crate) fn decode(method: &str, params: Option<Value>) -> Result<Self, RpcError> {
        match method {
            GIT_REPOS => decode_params::<GitRepos>(params).map(Self::Repos),
            GIT_DIFF => decode_params::<GitDiffMethod>(params).map(Self::Diff),
            GIT_CLONE => decode_params::<GitClone>(params).map(Self::Clone),
            method => Err(RpcError::new(
                ErrorCode::MethodNotFound,
                format!("unknown method {method}"),
            )),
        }
    }

    /// Runs the call, which `caller` made, returning its answer.
    pub(crate) async fn run(
        self,
        git: &impl GitService,
        caller: Caller,
    ) -> Result<Encoded, RpcError> {
        let call = caller.clone();
        match self {
            Self::Repos(params) => call.answer::<GitRepos>(git.repos(caller, params).await),
            Self::Diff(params) => call.answer::<GitDiffMethod>(git.diff(caller, params).await),
            Self::Clone(params) => call.answer::<GitClone>(git.clone_repo(caller, params).await),
        }
    }
}
