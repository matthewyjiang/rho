//! `rho/worktree/list` and `rho/worktree/delete`, with which a person
//! deletes the worktrees the daemon keeps: the [`WorktreeService`] that
//! answers them, which [`crate::HostService::worktrees`] hands out. Neither
//! an agent's connection nor a linked machine's reaches it
//! (`Declared::permit`).

use std::future::Future;

use crate::methods::*;
use crate::{server_codec::unsupported, RpcError};

/// Lists and deletes the folders in the daemon's worktree directory. Each
/// method answers [`crate::ErrorCode::MethodNotFound`] unless overridden; a
/// daemon that serves both names [`DaemonFeature::WorktreeDelete`].
pub trait WorktreeService: Send + Sync {
    /// Answers `rho/worktree/list`: each folder, with what deleting it
    /// loses, or why it can't be deleted.
    fn list(
        &self,
        params: WorktreeListParams,
    ) -> impl Future<Output = Result<WorktreeListResponse, RpcError>> + Send {
        let _ = params;
        unsupported(WORKTREE_LIST)
    }

    /// Handles `rho/worktree/delete`: delete each folder that may be deleted
    /// and is still as its `seen` says, checked right before, and report
    /// each. An implementor leaves no folder half deleted, however the call
    /// ends.
    fn delete(
        &self,
        params: WorktreeDeleteParams,
    ) -> impl Future<Output = Result<WorktreeDeleteResponse, RpcError>> + Send {
        let _ = params;
        unsupported(WORKTREE_DELETE)
    }
}
