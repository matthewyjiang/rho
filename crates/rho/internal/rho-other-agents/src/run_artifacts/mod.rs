//! Shared run-artifact contract for delegated agents.
//!
//! Owns `result.json` status writes, the `events.jsonl` attachment journal, and
//! replaceable `tool-previews.json` live argument cards.
//! Runtime adapters (Rho SDK, ACP) translate into this surface;
//! the TUI only reads and renders it.

mod journal;
mod previews;
mod sink;

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

pub use journal::{
    prompt_summary, read_prompt, AttachmentEvent, AttachmentReader, AttachmentWriter, JournalStart,
    PromptRecord,
};
pub use sink::{LiveRunTitle, RunArtifactIdentity, RunArtifactSink};
