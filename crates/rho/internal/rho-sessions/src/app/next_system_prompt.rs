//! The system prompt a compaction moves its session to, shared by the
//! session runtime, which prepares it (`session_runtime/instructions.rs`),
//! and the session's compactors, which put it at the head of what they
//! compacted to, so the SDK commits both in one step. The request that
//! writes a summary still sends the prompt the session ran on, whose prefix
//! its provider has cached.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rho_sdk::{model::Message, CompactionOutput, Error};

/// Empty while the session keeps its prompt. Clones share it, so a
/// compactor built before the prompt was prepared leads with it.
#[derive(Clone, Default)]
pub(crate) struct NextSystemPrompt(Arc<Mutex<Option<String>>>);

impl NextSystemPrompt {
    /// Has later compactions move the session to `prompt`, or keep its own.
    pub(crate) fn set(&self, prompt: Option<String>) {
        *self.lock() = prompt;
    }

    /// `output` led by this prompt in place of its own leading one. Takes
    /// it before any metadata is added, which the SDK gives no way to read
    /// back.
    pub(super) fn lead(&self, output: CompactionOutput) -> Result<CompactionOutput, Error> {
        // Kept for a compactor the SDK calls again after a retryable error.
        let Some(next) = self.lock().clone() else {
            return Ok(output);
        };
        if !matches!(output.messages().first(), Some(Message::System(own)) if *own != next) {
            return Ok(output);
        }
        let usage = output.usage().clone();
        let mut messages = output.into_messages();
        messages[0] = Message::System(next);
        CompactionOutput::with_usage(messages, usage)
    }

    fn lock(&self) -> MutexGuard<'_, Option<String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
