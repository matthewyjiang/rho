//! The `advisor` tool: a reviewer model reads the session and advises the executor.
//!
//! The tool takes no arguments. Rho serializes the session itself, so nothing
//! the executor writes reaches the advisor. The advisor runs as a one-shot Rho
//! agent with no tools and returns only advice text. While the request is in
//! flight, live phase and text snapshots stream into the tool card.

mod transcript;

use crate::config::agent_keys::{internal_agent_requires_model, ADVISOR_AGENT_ID};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use rho_sdk::{
    model::{ModelUsage, ToolSpec},
    tool::{
        OperationKind, Tool as SdkTool, ToolContext, ToolError, ToolErrorKind, ToolFuture,
        ToolInvocation, ToolMetadata, ToolOutput, ToolProgress, ToolProgressSender, ToolSecurity,
    },
    CancellationToken, Session, SessionId,
};
use serde_json::json;
use tokio::sync::watch;

use crate::{
    agent::{
        effective_internal_agent_reasoning, internal_definition, run_one_shot_with_provider,
        OneShotAgentRequest,
    },
    config::{Config, InternalAgentModelConfig, InternalAgentTarget, ProviderConfigs},
    credential_store::build_provider,
    session_environment::SessionEnvironment,
};
use rho_other_agents::{
    ambient::Ambient,
    one_shot_progress::{OneShotPhase, OneShotUpdate},
};

use transcript::{TranscriptBudget, DEFAULT_TRANSCRIPT_BUDGET};

pub(crate) const TOOL_NAME: &str = "advisor";

const USAGE_PURPOSE: &str = "advisor";

const TOOL_DESCRIPTION: &str = "Consult a stronger reviewer model about this session. Takes NO parameters: your whole conversation history, including the task, every tool call you made, and every result you saw, is forwarded automatically. Returns strategic guidance on what to do next.\n\nDo not call advisor as your first action. Explore first - read the relevant files, reproduce the issue, understand the shape of the task - then consult before committing to an approach.\n\nAlso call advisor:\n- When stuck: errors recurring, approach not converging, results that do not fit.\n- When considering a change of approach.\n- When you believe the task is complete. BEFORE this call, make your deliverable durable: write the file, save the result, commit the change.\n\nOn short reactive tasks where the next action follows from tool output you just read, skip advisor. Do not call it just because it exists.\n\nGive the advice serious weight. If you follow a step and it fails in practice, or you have primary-source evidence that contradicts a specific claim, adapt. If you have already retrieved data pointing one way and the advisor points another, do not switch silently: surface the conflict in one more advisor call.";

const NO_MODEL_MESSAGE: &str =
    "advisor mode has no advisor model. Choose one with /agents or /advisor, then call advisor again.";

const NO_SESSION_MESSAGE: &str = "the advisor is not attached to a live session";

const NO_WORKSPACE_MESSAGE: &str = "the advisor requires a configured workspace";

const NO_GUIDANCE_MESSAGE: &str = "the advisor model returned no guidance";

/// The advisor's configured model, or `None` when the user has not chosen one.
///
/// The advisor is the one internal agent with no conversation-model fallback
/// (see [`internal_agent_requires_model`]): an advisor that mirrors the
/// executor adds nothing, so an unset model stays unset.
pub fn advisor_model(config: &Config) -> Option<&InternalAgentModelConfig> {
    debug_assert!(internal_agent_requires_model(ADVISOR_AGENT_ID));
    config.internal_agent_model(ADVISOR_AGENT_ID)
}

/// Reasoning level the advisor run will use.
///
/// Explicit config wins. Otherwise the reserved advisor definition default
/// applies (medium), normalized to the selection's model capabilities.
pub(crate) fn advisor_effective_reasoning(
    model: &InternalAgentModelConfig,
) -> rho_providers::reasoning::ReasoningLevel {
    effective_internal_agent_reasoning(ADVISOR_AGENT_ID, model)
}

/// Whether the `advisor` tool can run under this configuration.
///
/// Advisor mode on with no advisor model is a real state; the tool stays off
/// until the user picks a model.
pub fn advisor_available(config: &Config) -> bool {
    config.advisor_mode && advisor_model(config).is_some()
}

/// Builds the `advisor` tool, whose Claude Code advisor runs in the session's
/// `environment`.
///
/// It owns no resources beyond the store and needs no shutdown, so the tool set
/// registers it directly instead of through a bundle. That also lets advisor
/// mode register and remove it mid-session without rebuilding the tool set.
pub(super) fn advisor_tool(
    ledger: crate::usage::Ledger,
    store: AdvisorSessionStore,
    environment: SessionEnvironment,
) -> Arc<dyn SdkTool> {
    Arc::new(AdvisorTool::new(
        ledger,
        store,
        DEFAULT_TRANSCRIPT_BUDGET,
        environment,
    ))
}

/// Live session state the `advisor` tool reads when the executor calls it.
///
/// Built with the tool set, before a session exists, then bound afterwards the
/// way `WebAccessStore` and `SubagentManager` are. Holds a [`Session`] handle
/// rather than a copy of the history, so a replaced session rebinds in one
/// place and the tool always reads current state.
#[derive(Clone, Default)]
pub struct AdvisorSessionStore {
    state: Arc<Mutex<AdvisorSessionState>>,
}

#[derive(Default)]
struct AdvisorSessionState {
    session: Option<Session>,
    system_prompt: Option<String>,
    model: Option<InternalAgentModelConfig>,
    /// The session's configured providers, which a Rho advisor model is
    /// looked up on. The session refreshes them when its config's change
    /// (see `SessionRuntime::begin_prompt`), between turns, so a call reads
    /// those of the turn it runs in.
    providers: ProviderConfigs,
    /// Provider-reported advisor spend not yet folded into the parent TUI total.
    unclaimed_cost_usd_micros: u64,
}

impl AdvisorSessionStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Points the advisor at the session the executor is running.
    ///
    /// Changing the session id drops unclaimed advisor spend so a new
    /// conversation never inherits cost from the previous one. Same-id rebinds
    /// (runtime policy rebuilds) keep the accumulator.
    pub fn bind_session(&self, session: Session) {
        let mut state = self.lock();
        let same_session = state
            .session
            .as_ref()
            .is_some_and(|current| current.id() == session.id());
        if !same_session {
            state.unclaimed_cost_usd_micros = 0;
        }
        state.session = Some(session);
    }

    /// Records the executor system prompt, which the advisor reviews alongside
    /// the messages.
    pub fn bind_system_prompt(&self, prompt: Option<String>) {
        self.lock().system_prompt = prompt;
    }

    /// Replaces the advisor model, so a `/advisor` model change applies to the
    /// next call without rebuilding the tool set.
    pub fn set_model(&self, model: Option<InternalAgentModelConfig>) {
        self.lock().model = model;
    }

    /// Currently configured advisor model, if any.
    pub fn model(&self) -> Option<InternalAgentModelConfig> {
        self.lock().model.clone()
    }

    /// Replaces the configured providers a Rho advisor model is looked up
    /// on, for the next call.
    pub(crate) fn set_providers(&self, providers: ProviderConfigs) {
        self.lock().providers = providers;
    }

    /// Fold provider-reported cost from a finished advisor call into the
    /// unclaimed total.
    ///
    /// Only `cost_usd_micros` counts — same contract as subagent terminal
    /// costs. Tokens-only providers and models without a provider cost stay
    /// silent; the TUI does not estimate advisor spend from metadata.
    pub fn note_usage(&self, usage: &ModelUsage) {
        let Some(cost) = usage.cost_usd_micros.filter(|cost| *cost > 0) else {
            return;
        };
        let mut state = self.lock();
        state.unclaimed_cost_usd_micros = state.unclaimed_cost_usd_micros.saturating_add(cost);
    }

    #[cfg(test)]
    fn unclaimed_cost_usd_micros(&self) -> u64 {
        self.lock().unclaimed_cost_usd_micros
    }

    #[cfg(test)]
    pub fn system_prompt(&self) -> Option<String> {
        self.lock().system_prompt.clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, AdvisorSessionState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn request(&self, budget: TranscriptBudget) -> Result<AdvisorRequest, ToolError> {
        let state = self.lock();
        let model = state
            .model
            .clone()
            .ok_or_else(|| execution_error(NO_MODEL_MESSAGE))?;
        let session = state
            .session
            .as_ref()
            .ok_or_else(|| execution_error(NO_SESSION_MESSAGE))?;
        // Live history, not committed history: the advisor is called from
        // inside the turn it must review.
        let messages = session.live_history();
        Ok(AdvisorRequest {
            model,
            providers: state.providers.clone(),
            session_id: session.id().clone(),
            transcript: transcript::render_transcript(
                state.system_prompt.as_deref(),
                &messages,
                budget,
            ),
        })
    }
}

#[derive(Debug)]
struct AdvisorRequest {
    model: InternalAgentModelConfig,
    providers: ProviderConfigs,
    session_id: SessionId,
    transcript: String,
}

pub(crate) struct AdvisorTool {
    ledger: crate::usage::Ledger,
    store: AdvisorSessionStore,
    budget: TranscriptBudget,
    /// The session's environment, which a Claude Code advisor runs in as it
    /// is when called (#1659).
    environment: SessionEnvironment,
}

impl AdvisorTool {
    pub(crate) fn new(
        ledger: crate::usage::Ledger,
        store: AdvisorSessionStore,
        budget: TranscriptBudget,
        environment: SessionEnvironment,
    ) -> Self {
        Self {
            ledger,
            store,
            budget,
            environment,
        }
    }
}

impl SdkTool for AdvisorTool {
    fn spec(&self) -> ToolSpec {
        // Deliberately model-agnostic. A `/advisor` model change lands on the
        // store without rebuilding the tool set, so naming the reviewer here
        // would rewrite what the executor was already told, or go stale. The
        // reviewer is named in the system prompt and in switch notices instead.
        ToolSpec {
            name: TOOL_NAME.into(),
            description: TOOL_DESCRIPTION.into(),
            input_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {}
            }),
        }
    }

    fn security(&self) -> ToolSecurity {
        ToolSecurity::built_in([])
    }

    // The advisor reviews the turn it was called from, which only the
    // published in-flight history contains.
    fn reads_live_history(&self) -> bool {
        true
    }

    fn call<'a>(&'a self, _invocation: ToolInvocation, context: ToolContext) -> ToolFuture<'a> {
        Box::pin(async move {
            let workspace_path = context
                .workspace_root()
                .map(std::path::Path::to_path_buf)
                .ok_or_else(|| execution_error(NO_WORKSPACE_MESSAGE))?;
            let request = self.store.request(self.budget)?;
            let (advice, usage) = consult_advisor(
                self.ledger,
                request,
                workspace_path,
                &self.environment,
                context.cancellation().clone(),
                context.progress().clone(),
            )
            .await?;
            // Note before the empty-guidance check: the provider already spent.
            self.store.note_usage(&usage);
            if advice.is_empty() {
                return Err(execution_error(NO_GUIDANCE_MESSAGE));
            }
            Ok(ToolOutput::text(advice)
                .metadata(ToolMetadata::new().operation(OperationKind::Read)))
        })
    }
}

/// Runs the advisor and returns its guidance plus provider usage.
///
/// Every failure comes back as a tool error, never as a run failure, so a
/// broken advisor leaves the executor's turn intact. Successful provider runs
/// (including empty text) return usage so the caller can fold cost into the
/// parent session total. Live updates stream into `progress` as plain guidance
/// text plus a phase in metadata; the final tool output stays plain guidance.
async fn consult_advisor(
    ledger: crate::usage::Ledger,
    request: AdvisorRequest,
    workspace_path: PathBuf,
    environment: &SessionEnvironment,
    cancellation: CancellationToken,
    progress: ToolProgressSender,
) -> Result<(String, ModelUsage), ToolError> {
    let AdvisorRequest {
        model,
        providers,
        session_id,
        transcript,
    } = request;
    let reasoning = advisor_effective_reasoning(&model);
    match &model.target {
        InternalAgentTarget::Rho(selection) => {
            let reference = model.display_reference();
            let credentials = environment.credentials();
            let provider = build_provider(
                &providers,
                &selection.provider,
                &selection.model,
                reasoning,
                &selection.auth_for(&providers, credentials.as_ref()),
                credentials,
            )
            .await
            .map_err(|error| {
                execution_error(format!(
                    "advisor model {reference} could not start: {error}. Choose another advisor model with /agents or /advisor."
                ))
            })?;
            consult_advisor_with_provider(
                ledger,
                provider.as_ref(),
                &session_id,
                &workspace_path,
                transcript,
                reasoning,
                cancellation,
                progress,
            )
            .await
        }
        InternalAgentTarget::ClaudeCli { model } => {
            consult_advisor_with_claude_cli(
                model.clone(),
                reasoning,
                &workspace_path,
                environment.current(),
                transcript,
                cancellation,
                progress,
            )
            .await
        }
    }
}

/// Runs the advisor on Claude Code, over `claude-agent-acp`.
///
/// Same contract as the Rho path: one turn, no tools, guidance text back. The
/// call bills to the user's Claude subscription, so the cost Claude reports
/// folds into the parent total exactly as a provider's does.
async fn consult_advisor_with_claude_cli(
    model: Option<String>,
    reasoning: rho_providers::reasoning::ReasoningLevel,
    workspace_path: &Path,
    environment: Ambient,
    transcript: String,
    cancellation: CancellationToken,
    progress: ToolProgressSender,
) -> Result<(String, ModelUsage), ToolError> {
    let (updates_tx, updates_rx) =
        watch::channel(OneShotUpdate::new(OneShotPhase::WaitingForProvider, ""));
    let started = rho_other_agents::claude_runtime::one_shot::run_one_shot(
        rho_other_agents::claude_runtime::one_shot::ClaudeOneShotRequest {
            system_prompt: crate::agent::ADVISOR_PROMPT,
            input: transcript,
            model,
            reasoning: Some(reasoning),
            cwd: workspace_path.to_path_buf(),
            environment,
            cancellation,
        },
        Some(updates_tx),
    );
    let forward_progress = forward_advisor_progress(updates_rx, progress);
    let (result, ()) = tokio::join!(started, forward_progress);
    let result = result.map_err(|error| match error {
        rho_other_agents::acp_runtime::one_shot::OneShotError::Cancelled => {
            execution_error("the advisor request was cancelled")
        }
        rho_other_agents::acp_runtime::one_shot::OneShotError::Failed(detail) => {
            execution_error(format!("the advisor request failed: {detail}"))
        }
    })?;
    Ok((result.text, result.usage))
}

async fn consult_advisor_with_provider(
    ledger: crate::usage::Ledger,
    provider: &dyn rho_sdk::provider::ModelProvider,
    session_id: &SessionId,
    workspace_path: &Path,
    transcript: String,
    reasoning: rho_providers::reasoning::ReasoningLevel,
    cancellation: CancellationToken,
    progress: ToolProgressSender,
) -> Result<(String, ModelUsage), ToolError> {
    let usage_recording = ledger.recording().await;
    let (updates_tx, updates_rx) =
        watch::channel(OneShotUpdate::new(OneShotPhase::WaitingForProvider, ""));
    let started = run_one_shot_with_provider(
        provider,
        OneShotAgentRequest {
            definition: internal_definition(ADVISOR_AGENT_ID),
            usage_purpose: USAGE_PURPOSE,
            reasoning: Some(reasoning),
            input: vec![rho_sdk::model::ContentBlock::Text(transcript)],
            cancellation,
            session_id,
            workspace_path,
        },
        usage_recording,
        Some(updates_tx),
    );
    let forward_progress = forward_advisor_progress(updates_rx, progress);
    let (result, ()) = tokio::join!(started, forward_progress);
    let result =
        result.map_err(|error| execution_error(format!("the advisor request failed: {error}")))?;
    let advice = result.texts.join("\n").trim().to_owned();
    Ok((advice, result.usage))
}

/// Forwards latest-wins one-shot snapshots into tool progress.
///
/// Guidance stays in the progress message. Phase rides in `command_summary`
/// metadata so the presenter can set the header without a private text codec.
async fn forward_advisor_progress(
    mut updates: watch::Receiver<OneShotUpdate>,
    progress: ToolProgressSender,
) {
    let initial = updates.borrow().clone();
    if !send_advisor_progress(&progress, &initial).await {
        return;
    }
    while updates.changed().await.is_ok() {
        let update = updates.borrow().clone();
        if !send_advisor_progress(&progress, &update).await {
            return;
        }
    }
}

async fn send_advisor_progress(progress: &ToolProgressSender, update: &OneShotUpdate) -> bool {
    progress.send(advisor_progress_message(update)).await
}

fn advisor_progress_message(update: &OneShotUpdate) -> ToolProgress {
    ToolProgress::new(update.text.to_string()).with_metadata(
        ToolMetadata::new().command_summary(crate::title::one_shot_label(update.phase)),
    )
}

fn execution_error(message: impl Into<String>) -> ToolError {
    ToolError::new(ToolErrorKind::Execution, message)
}

#[cfg(test)]
#[path = "advisor_tests.rs"]
mod tests;
