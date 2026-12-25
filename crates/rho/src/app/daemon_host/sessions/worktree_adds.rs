//! The git commands that add worktrees, so that a stop ends them in order:
//! whoever asked for one may be dropped as the daemon stops, as a trigger's
//! open is, before git ended and what it had made went again.

use std::{future::Future, sync::Arc};

use tokio::sync::watch;

/// How many worktrees are being added, or added back.
#[derive(Default)]
pub(super) struct AddsUnderWay(Arc<watch::Sender<usize>>);

struct Counted(Arc<watch::Sender<usize>>);

impl Drop for Counted {
    fn drop(&mut self) {
        self.0.send_modify(|adding| *adding -= 1);
    }
}

impl AddsUnderWay {
    /// Runs `adding`, which must end by itself once the daemon stops, in a
    /// task of its own: dropping this leaves that to finish.
    pub(super) async fn run<T: Send + 'static>(
        &self,
        adding: impl Future<Output = T> + Send + 'static,
    ) -> T {
        self.0.send_modify(|adding| *adding += 1);
        let counted = Counted(Arc::clone(&self.0));
        let task = tokio::spawn(async move {
            let _counted = counted;
            adding.await
        });
        match task.await.map_err(tokio::task::JoinError::try_into_panic) {
            Ok(added) => added,
            Err(Ok(panic)) => std::panic::resume_unwind(panic),
            // Nobody cancels it but the runtime as it ends, and all with it.
            Err(Err(_)) => std::future::pending().await,
        }
    }

    /// Resolves once none is being added.
    pub(super) async fn none(&self) {
        // Its sender is this one's own.
        let _ = self.0.subscribe().wait_for(|adding| *adding == 0).await;
    }

    pub(super) fn count(&self) -> usize {
        *self.0.borrow()
    }
}
