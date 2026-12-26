//! Running git for a worktree until the daemon stops: a stop ends git and the
//! hooks it runs instead of waiting for them. What they had made of the
//! worktree is the caller's to undo.

use std::{future::Future, pin::pin, process::Output};

use rho_sdk::CancellationToken;
use tokio::process::Command;

use super::WorktreeError;
use crate::process_tree::{output_until, LeftRunning};

/// What `command`, a git command, printed and how it ended. Once `stopping`
/// it is ended with all it started, which fails as [`WorktreeError::Stopping`].
pub(super) async fn until_stopped(
    command: &mut Command,
    left_running: LeftRunning,
    stopping: &CancellationToken,
) -> Result<Output, WorktreeError> {
    if stopping.is_cancelled() {
        return Err(WorktreeError::Stopping);
    }
    output_until(command, left_running, stopping.cancelled())
        .await
        .map_err(WorktreeError::NoGit)?
        .ok_or(WorktreeError::Stopping)
}

/// Runs `run`, which ends once `give_up`, and tells it to once `stopping`.
pub(super) async fn giving_up_at<T>(
    stopping: &CancellationToken,
    give_up: &CancellationToken,
    run: impl Future<Output = T>,
) -> T {
    let mut run = pin!(run);
    tokio::select! {
        biased;
        () = stopping.cancelled() => give_up.cancel(),
        ended = &mut run => return ended,
    }
    run.await
}

#[cfg(all(test, unix))]
#[path = "cut_short_tests.rs"]
mod tests;
