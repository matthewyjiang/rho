//! A prompt's lifecycle. A host starts each prompt with
//! [`SessionRuntime::begin_prompt`] and holds the returned [`PromptScope`]
//! until the prompt ends. Every in-prompt call (a turn, `/compact`,
//! `/workflow:`, an `/agent:` rebind, the plan handoff) takes the scope, so
//! the type, not a convention, keeps them within a prompt. Everything else a
//! prompt's end needs is the runtime's own: a turn notes a credential
//! failure for the next prompt to renew, and a turn that reached the model's
//! answer asks to name the session (see `title.rs`).

use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, PoisonError,
    },
    time::Instant,
};

use rho_protocol::{TurnError, TurnErrorKind};
use rho_sdk::CancellationToken;

use super::{
    prompt_gate::{ActiveWork, CancelCause, PromptGeneration},
    SessionHandle, SessionRuntime,
};
use crate::{
    config::Config,
    session::{
        settled_turn::{SettledTurn, TurnEnd},
        tree::MessageKey,
    },
};

/// Why a turn that ran out of its persistent reasoning's time failed.
pub(crate) const REASONING_DEADLINE_REACHED: &str =
    "persistent reasoning deadline reached; send a new prompt to continue";

/// One prompt the runtime started, held for the whole prompt. Dropping it
/// ends the prompt, however the prompt returns, so a cancel aimed at it does
/// not reach the next one.
///
/// Each scope belongs to one prompt generation: a scope dropped only after
/// a newer prompt began never ends that prompt, and reads its own as
/// cancelled.
#[must_use = "dropping a PromptScope ends the prompt at once"]
pub(crate) struct PromptScope {
    pub(super) reasoning: Option<rho_sdk::provider::PersistentReasoningTurn>,
    cancellation: CancellationToken,
    handle: SessionHandle,
    generation: PromptGeneration,
    /// Whether the prompt's start attached the session's deferred tool
    /// sources, which changed its tool list.
    attached_tool_sources: bool,
    /// The key the prompt's user message is saved under, which its first
    /// save takes (see [`Self::key_user_message`]).
    user_key: Mutex<Option<MessageKey>>,
    /// When the prompt began.
    began: Instant,
    /// Whether a turn of the prompt settled already, which the next one,
    /// as an approved plan's implementation, goes on from.
    settled: AtomicBool,
}

impl PromptScope {
    pub(crate) fn set_reasoning_turn(
        &mut self,
        turn: Option<rho_sdk::provider::PersistentReasoningTurn>,
    ) {
        self.reasoning = turn;
    }

    /// Opens the next prompt on `handle`'s gate.
    pub(super) fn begin(handle: &SessionHandle) -> Self {
        let (cancellation, generation) = handle.gate().begin();
        Self {
            cancellation,
            handle: handle.clone(),
            generation,
            reasoning: None,
            attached_tool_sources: false,
            user_key: Mutex::new(None),
            began: Instant::now(),
            settled: AtomicBool::new(false),
        }
    }

    /// Saves the prompt's user message under `key`, so a reload replays
    /// it under the id the host shows it under live, which the host derives
    /// from the prompt's idempotency key to know the prompt again. Only the
    /// prompt's first saved message takes it, not the user message of a
    /// plan's implementation turn that follows in the same prompt.
    pub(crate) fn key_user_message(&self, key: MessageKey) {
        *self.user_key.lock().unwrap_or_else(PoisonError::into_inner) = Some(key);
    }

    /// The key the prompt's user message is saved under, for the save that
    /// saves it.
    pub(super) fn take_user_key(&self) -> Option<MessageKey> {
        self.user_key
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// Whether the session's tool list changed as the prompt started,
    /// because its deferred tool sources attached then.
    pub(crate) fn attached_tool_sources(&self) -> bool {
        self.attached_tool_sources
    }

    /// Trips when the prompt is cancelled before its first run starts, and
    /// is already cancelled when the session is closing, so work the host
    /// does first, such as expanding a command, can stop.
    pub(crate) fn cancellation(&self) -> &CancellationToken {
        &self.cancellation
    }

    /// What the save that settles the prompt's turn now records, for a turn
    /// that ended as `end`: a cancelled one as what cancelled it.
    pub(super) fn settle(&self, end: TurnEnd) -> SettledTurn {
        let cause = self.handle.gate().cancel_cause(self.generation);
        let end = match (end, cause) {
            (TurnEnd::Cancelled, Some(CancelCause::TimeLimit)) => TurnEnd::TimedOut,
            (TurnEnd::Cancelled, Some(CancelCause::ReasoningDeadline)) => {
                TurnEnd::ReasoningDeadline
            }
            (end, _) => end,
        };
        let failure = (end == TurnEnd::ReasoningDeadline).then(|| TurnError {
            kind: TurnErrorKind::Other,
            message: REASONING_DEADLINE_REACHED.to_owned(),
        });
        SettledTurn {
            end,
            took_ms: Some(u64::try_from(self.began.elapsed().as_millis()).unwrap_or(u64::MAX)),
            continues: self.settled.swap(true, Ordering::Relaxed),
            failure,
        }
    }

    /// Whether this prompt was cancelled, at any point so far, or the
    /// session is closing.
    pub(super) fn is_cancelled(&self) -> bool {
        self.handle.gate().is_cancelled(self.generation)
    }

    /// Makes `work` what this prompt runs now, so a cancel reaches it, and
    /// one that already landed cancels it at once; a model run's steering
    /// goes to [`SessionHandle::steer`].
    pub(super) fn activate(&self, work: ActiveWork) {
        self.handle.gate().activate(self.generation, work);
    }
}

impl Drop for PromptScope {
    fn drop(&mut self) {
        self.handle.gate().finish(self.generation);
    }
}

impl SessionRuntime {
    /// Starts a prompt: refuses it while a compaction's rewrite is unsaved,
    /// opens the window in which a cancel reaches it, rebuilds what the
    /// session built on providers `process_config` changed (see
    /// `providers.rs`), renews credentials a logout or a refused request
    /// left stale, and waits for tool sources
    /// the session still loads. Hold the returned scope
    /// for the whole prompt and pass it to each of the prompt's calls.
    pub(crate) async fn begin_prompt(
        &mut self,
        process_config: &Config,
    ) -> anyhow::Result<PromptScope> {
        // Its host checked as it opened the session, to refuse it there.
        self.check_model_prompt()?;
        if self.unsaved_compaction {
            return Err(super::UnsavedCompaction.into());
        }
        let mut scope = PromptScope::begin(&self.handle);
        // Providers first: a changed host leaves the provider stale for the
        // renewal to rebuild.
        let renewed = match self.refresh_providers(process_config).await {
            Ok(()) => self.renew_stale_credentials(process_config).await,
            Err(error) => Err(error),
        };
        // With nothing to renew from, as after a logout, the renewal's read
        // cached the miss in the OS store, and the login that fixes it may
        // run in another process: the next prompt rereads.
        self.note_credential_failure(&renewed);
        renewed?;
        // The prompt's tools must be there before it runs. A cancel stops
        // the wait, and the prompt then ends as cancelled. Last, so a
        // prompt whose start attached them returns the scope that says so.
        if let Some(loaded) = self.tool_sources_loaded() {
            tokio::select! {
                () = scope.cancellation().cancelled() => {}
                () = loaded => {}
            }
        }
        scope.attached_tool_sources = self.attach_loaded_tool_sources(process_config).await?;
        Ok(scope)
    }
}
