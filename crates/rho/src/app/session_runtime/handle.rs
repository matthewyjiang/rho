//! The handle a host shares with whoever acts on a session without holding
//! its runtime: cancelling or steering its prompt, withdrawing a steer,
//! closing it, or reading its saved tree.

use std::{future::Future, sync::Arc};

use rho_protocol::MessageOrigin;
use rho_sdk::{SteeringId, SteeringRetraction, UserInput};

use super::{
    persist::KeptSteer,
    prompt_gate::{CancelCause, PromptGate},
    tree::SavedTree,
};
use crate::session::tree::MessageKey;

/// Why [`SessionHandle::steer`] staged nothing, or
/// [`SessionHandle::retract`] asked nothing.
#[derive(Debug, thiserror::Error)]
pub(crate) enum SteerError {
    /// No model run takes input: no prompt runs, it is still starting or
    /// was cancelled, its run already ended, or it runs a command such as
    /// `/compact`.
    #[error("session has no running model turn to steer")]
    NotRunning,
    /// The running model turn refused the input, as when its command queue
    /// is full.
    #[error(transparent)]
    Refused(rho_sdk::Error),
}

impl SteerError {
    /// Why the SDK refused a steer, a retraction, or one's receipt: a run
    /// that already finished takes no input; anything else refused it.
    pub(crate) fn from_sdk(error: rho_sdk::Error) -> Self {
        match error {
            rho_sdk::Error::RunFinished => Self::NotRunning,
            error => Self::Refused(error),
        }
    }
}

/// A cloneable handle on one runtime. A host keeps it beside the runtime,
/// as the daemon does for each loaded session, so a cancel, steer, or close
/// acts at once instead of waiting for the running prompt to give the
/// runtime back.
/// Clones are the same handle.
#[derive(Clone)]
pub(crate) struct SessionHandle {
    gate: Arc<PromptGate>,
    tree: SavedTree,
}

impl SessionHandle {
    pub(super) fn new(tree: SavedTree) -> Self {
        Self {
            gate: Arc::new(PromptGate::new()),
            tree,
        }
    }

    /// A handle on no runtime, for a session another engine than Rho's
    /// loop runs: nothing steers it, its cancel reaches nothing, and it has
    /// no tree.
    pub(in crate::app) fn without_runtime() -> Self {
        Self::new(SavedTree::default())
    }

    /// A handle on no runtime, for host tests that publish an empty slot.
    #[cfg(test)]
    pub(in crate::app) fn detached_for_tests() -> Self {
        Self::without_runtime()
    }

    pub(super) fn gate(&self) -> &PromptGate {
        &self.gate
    }

    /// The session's saved tree, which reads without waiting for the
    /// running prompt.
    pub(crate) fn saved_tree(&self) -> &SavedTree {
        &self.tree
    }

    /// Cancels the running prompt; a no-op while none runs.
    pub(crate) fn cancel(&self) {
        self.cancel_for(CancelCause::Stopped);
    }

    /// [`Self::cancel`], for `cause`, which the turn's save keeps.
    pub(crate) fn cancel_for(&self, cause: CancelCause) {
        self.gate.cancel(cause);
    }

    /// Stages `input`, written by `origin` when the person did not, for the
    /// running prompt's next provider turn, as a delegated child's parent
    /// does. The receipt resolves to the id the
    /// run accepted it under, which its `SteeringApplied` event names, or
    /// fails if the run ends first. Never waits, so a caller may hold a lock
    /// across it.
    pub(crate) fn steer(
        &self,
        input: UserInput,
        origin: Option<MessageOrigin>,
    ) -> Result<impl Future<Output = Result<SteeringId, rho_sdk::Error>> + Send + 'static, SteerError>
    {
        self.gate
            .steer(input, origin, /*kept*/ None)
            .ok_or(SteerError::NotRunning)?
            .map_err(SteerError::from_sdk)
    }

    /// [`Self::steer`] with a message that its host keeps
    /// until the conversation has it, as `kept` says.
    pub(crate) fn steer_kept(
        &self,
        input: UserInput,
        origin: Option<MessageOrigin>,
        kept: KeptSteer,
    ) -> Result<impl Future<Output = Result<SteeringId, rho_sdk::Error>> + Send + 'static, SteerError>
    {
        self.gate
            .steer(input, origin, Some(kept))
            .ok_or(SteerError::NotRunning)?
            .map_err(SteerError::from_sdk)
    }

    /// The run accepted the steer kept under `key` as `id`.
    pub(crate) fn kept_accepted(&self, key: &MessageKey, id: SteeringId) {
        self.gate
            .with_checkpoint(|checkpoint| checkpoint.accept_kept(key, id));
    }

    /// The steer kept under `key` was withdrawn: no save writes it.
    pub(crate) fn kept_withdrawn(&self, key: &MessageKey) {
        self.gate
            .with_checkpoint(|checkpoint| checkpoint.forget_kept(key));
    }

    /// Asks the running prompt's model run to withdraw steer `id`. The
    /// receipt resolves to what became of it, which the run decides against
    /// applying it, or fails if the run ends first. Never waits, as
    /// [`Self::steer`] does not.
    pub(crate) fn retract(
        &self,
        id: SteeringId,
    ) -> Result<
        impl Future<Output = Result<SteeringRetraction, rho_sdk::Error>> + Send + 'static,
        SteerError,
    > {
        self.gate
            .retract(id)
            .ok_or(SteerError::NotRunning)?
            .map_err(SteerError::from_sdk)
    }

    /// Cancels the running prompt and every later one, for a session that
    /// is being torn down.
    pub(crate) fn close(&self) {
        self.gate.close();
    }
}

#[cfg(test)]
#[path = "handle_tests.rs"]
mod tests;
