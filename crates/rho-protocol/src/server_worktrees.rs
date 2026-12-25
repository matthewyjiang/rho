//! `rho/worktree/list` and `rho/worktree/delete`, with which a person
//! deletes the worktrees the daemon keeps, and what `rho/session/new` says of
//! those it adds: the [`WorktreeService`] that answers them, which
//! [`crate::HostService::worktrees`] hands out. Neither an agent's connection
//! nor a linked machine's reaches the two methods (`Declared::permit`).

use std::future::{ready, Future};

use crate::methods::*;
use crate::{server_codec::unsupported, RpcError, SessionId};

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

    /// Each worktree added for `session`, which `rho/session/new` just
    /// opened in one or in a folder of them, for its answer
    /// ([`SessionNewAnswer::worktrees`]). None by default.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): add worktrees to SessionNewResponse and remove SessionNewAnswer, SessionNewAnswered and WorktreeService::added_for.
    fn added_for(
        &self,
        session: &SessionId,
    ) -> impl Future<Output = Vec<RepositoryWorktree>> + Send {
        let _ = session;
        ready(Vec::new())
    }
}

/// The answer of `rho/session/new` to what `opening` opens, with the
/// `worktrees` added for it.
pub(crate) async fn with_worktrees(
    worktrees: &impl WorktreeService,
    opening: impl Future<Output = Result<SessionNewResponse, RpcError>>,
) -> Result<SessionNewAnswer, RpcError> {
    let response = opening.await?;
    let added = match &response.worktree {
        Some(_) => worktrees.added_for(&response.session).await,
        None => Vec::new(),
    };
    Ok(SessionNewAnswer::new(response, added))
}
