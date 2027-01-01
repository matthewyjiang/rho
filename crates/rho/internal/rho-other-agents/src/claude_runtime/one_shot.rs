//! Ask Claude one no-tools question over ACP and return its text.
//!
//! Delegated subagents go through [`super::session`], which owns the run
//! directory, status file, and attachment contract. Rho's own internal agents
//! (the advisor) need none of that: they ask one question, stream the answer
//! into a tool card, and keep nothing, so the session is not persisted. A
//! question about a conversation Claude had resumes that one, and leaves
//! Claude's own copy of it as it was.

use std::path::PathBuf;

use rho_sdk::{model::ModelUsage, CancellationToken};
use tokio::sync::watch;

use crate::prompt_policy::PromptPolicy;
use crate::{
    acp_runtime::one_shot::{self, OneShotError, OneShotProgress},
    ambient::Ambient,
    one_shot_progress::{OneShotPhase, OneShotUpdate},
};

use super::{
    policy::{ClaudeAcpPolicy, ClaudeSessionShape},
    session::SessionPersistence,
};

/// Where a one-shot question is asked.
pub enum ClaudeConversation {
    /// In a new conversation, on this system prompt in place of Claude's.
    New { system_prompt: String },
    /// In the conversation Claude keeps under this session id.
    Resumed { id: String },
}

/// A single Claude question with no tools and no follow-up turn.
pub struct ClaudeOneShotRequest {
    pub conversation: ClaudeConversation,
    /// The user turn.
    pub input: String,
    /// Pass-through Claude model; `None` inherits Claude's.
    pub model: Option<String>,
    /// Bound reasoning; `None` inherits Claude's effort.
    pub reasoning: Option<rho_providers::reasoning::ReasoningLevel>,
    pub cwd: PathBuf,
    /// The environment Claude runs in: the asking session's (#1659).
    pub environment: Ambient,
    pub cancellation: CancellationToken,
}

/// Text and usage from a finished one-shot Claude call.
pub struct ClaudeOneShotResult {
    pub text: String,
    /// Claude reports spend, not token counts, over ACP.
    pub usage: ModelUsage,
}

/// Run the request to completion. Assistant text streams into `updates`;
/// reasoning only moves the phase to [`OneShotPhase::Thinking`].
pub async fn run_one_shot(
    request: ClaudeOneShotRequest,
    updates: Option<watch::Sender<OneShotUpdate>>,
) -> Result<ClaudeOneShotResult, OneShotError> {
    let publish = |phase, text: &str| {
        if let Some(updates) = &updates {
            let _ = updates.send(OneShotUpdate::new(phase, text));
        }
    };
    publish(OneShotPhase::WaitingForProvider, "");
    let (system_prompt, resume) = match request.conversation {
        ClaudeConversation::New { system_prompt } => (PromptPolicy::Replace(system_prompt), None),
        ClaudeConversation::Resumed { id } => (PromptPolicy::Extend(String::new()), Some(id)),
    };
    let policy = ClaudeAcpPolicy::headless(
        ClaudeSessionShape {
            system_prompt,
            model: request.model,
            reasoning: request.reasoning,
            // Parity with the Rho one-shot path, which exposes no tools.
            tools: Vec::new(),
            max_turns: 1,
            persistence: SessionPersistence::Discard,
        },
        request.cwd,
    );
    let mut answer_so_far = String::new();
    let answer = one_shot::run_one_shot(
        policy,
        resume.as_deref(),
        &request.input,
        &request.environment,
        &request.cancellation,
        |progress| match progress {
            OneShotProgress::Thinking => publish(OneShotPhase::Thinking, &answer_so_far),
            OneShotProgress::Answer(text) => {
                answer_so_far = text.to_owned();
                publish(OneShotPhase::Responding, text);
            }
        },
    )
    .await?;
    Ok(ClaudeOneShotResult {
        text: answer.text.trim().to_owned(),
        usage: ModelUsage {
            // The usage ledger and the parent session total count micros.
            cost_usd_micros: answer
                .cost_usd
                .filter(|cost| *cost > 0.0)
                .map(|cost| (cost * 1_000_000.0).round() as u64),
            ..ModelUsage::default()
        },
    })
}
