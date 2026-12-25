use std::{sync::Arc, time::Duration};

mod advisor;
mod agent_config;
mod agent_follow_up;
mod agent_message;
mod agent_prompt;
mod attach;
mod boundary_notifications;
mod calibrated_context;
mod codemode_stream;
mod compact;
mod docs_demo;
mod edit;
mod init;
mod keep_warm;
mod plan_exit;
mod quiet_subagent;
mod release;
mod remember;
mod response_scenarios;
mod sessions;
mod stream_scenarios;
mod streaming_controls;
mod suggestion;
mod surface;
mod todo;
mod tools;
mod workflow;
mod write_stream;

#[cfg(test)]
#[path = "tui_fixture/semantic_tests.rs"]
mod semantic_tests;

use rho_sdk::{
    model::{
        ContentBlock, Message, ModelEvent, ModelIdentity, ModelRequest, ModelResponse,
        SemanticMessage, ToolCall,
    },
    provider::{
        ModelProvider, ModelRequestOptions, NativeCompactionFuture, ProviderEventSender,
        ProviderFuture, ProviderSteeringReceiver, ProviderTurnContext,
    },
    CancellationToken, ProviderError,
};

const MODE_ENV: &str = "RHO_TUI_TEST_MODE";
const MATRIX_MODE: &str = "matrix";
const TOOL_CALL_ID: &str = "tui-fixture-tool";
const HOVER_TOOL_CALL_ID: &str = "tui-fixture-hover-tool";
const LONG_APPROVAL_CALL_ID: &str = "tui-fixture-long-approval";
const QUESTIONNAIRE_CALL_ID: &str = "tui-fixture-questionnaire";
const PROGRESS_CALL_ID: &str = "tui-fixture-progress";
const CODEMODE_CALL_ID: &str = "tui-fixture-codemode";
const CONCURRENT_SLOW_CALL_ID: &str = "tui-fixture-concurrent-slow";
const CONCURRENT_FAST_CALL_ID: &str = "tui-fixture-concurrent-fast";
const BACKGROUND_AGENT_CALL_ID: &str = "tui-fixture-background-agent";
const SUBAGENT_RAIL_AGENT_CALL_ID: &str = "tui-fixture-subagent-rail-agent";
const PROCESS_RAIL_CALL_ID: &str = "tui-fixture-process-rail";
const BACKGROUND_QUESTIONNAIRE_AGENT_CALL_ID: &str = "tui-fixture-background-questionnaire-agent";
const CLAUDE_AGENT_CALL_ID: &str = "tui-fixture-claude-agent";
const CLAUDE_AGENT_ERROR_CALL_ID: &str = "tui-fixture-claude-agent-error";
const BACKGROUND_CLAUDE_AGENT_CALL_ID: &str = "tui-fixture-background-claude-agent";
const ANTIGRAVITY_AGENT_CALL_ID: &str = "tui-fixture-antigravity-agent";
const AGENTS_LIST_CALL_ID: &str = "tui-fixture-agents-list";
const BACKGROUND_QUESTIONNAIRE_COMPLETION: &str =
    "background agent questionnaire completed with color blue";

pub(super) fn from_env(
    provider: &str,
    model: &str,
) -> Result<Option<Arc<dyn ModelProvider>>, String> {
    let Some(mode) = std::env::var_os(MODE_ENV) else {
        return Ok(None);
    };
    let mode = mode
        .into_string()
        .map_err(|_| format!("{MODE_ENV} must be valid UTF-8"))?;
    if mode != MATRIX_MODE {
        return Err(format!("unknown {MODE_ENV} value '{mode}'"));
    }
    Ok(Some(Arc::new(TuiFixtureProvider {
        identity: ModelIdentity::new(provider, "tui-test-fixture", model),
    })))
}

struct TuiFixtureProvider {
    identity: ModelIdentity,
}

impl ModelProvider for TuiFixtureProvider {
    fn identity(&self) -> ModelIdentity {
        self.identity.clone()
    }

    /// So keep-warm scenarios can ping; the fixture's replies are short anyway.
    fn honors_max_output_tokens(&self) -> bool {
        true
    }

    fn send_turn<'a>(&'a self, request: ModelRequest<'a>) -> ProviderFuture<'a> {
        Box::pin(async move {
            let messages = super::fixture_message_stamps::without_stamps(request.messages);
            let request = ModelRequest {
                messages: &messages,
                ..request
            };
            if let Some(response) = compact::held_summary(&request).await {
                return response;
            }
            fixture_response(&request)
        })
    }

    fn send_turn_stream<'a>(
        &'a self,
        request: ModelRequest<'a>,
        context: ProviderTurnContext,
    ) -> ProviderFuture<'a> {
        let ProviderTurnContext {
            events, steering, ..
        } = context;
        Box::pin(async move {
            let messages = super::fixture_message_stamps::without_stamps(request.messages);
            let request = ModelRequest {
                messages: &messages,
                ..request
            };
            let prompt = last_user_text(&request).unwrap_or_default();
            let after_steer = match prompt.as_str() {
                "fixture mid-turn steer" => Some(Duration::from_secs(2)),
                // Only a cancel ends it.
                "fixture mid-turn steer then cancel" => Some(Duration::MAX),
                _ => None,
            };
            if let Some(after_steer) = after_steer {
                if let Some(mut steering) = steering {
                    return stream_mid_turn_steer(request, events, &mut steering, after_steer)
                        .await;
                }
            } else {
                drop(steering);
            }
            fixture_stream(request, events).await
        })
    }

    fn native_compact<'a>(
        &'a self,
        request: ModelRequest<'a>,
        _options: ModelRequestOptions,
    ) -> Option<NativeCompactionFuture<'a>> {
        compact::native_compact(request)
    }
}

async fn fixture_stream(
    request: ModelRequest<'_>,
    events: ProviderEventSender,
) -> Result<ModelResponse, ProviderError> {
    if let Some(response) = compact::held_summary(&request).await {
        return response;
    }
    let prompt = last_user_text(&request).unwrap_or_default();
    if let Some(response) = keep_warm::intercept(&prompt, &request, &events).await {
        return response;
    }
    if let Some(response) = agent_config::intercept(&prompt, &request) {
        return response;
    }
    if let Some(response) = remember::intercept(&prompt, &request) {
        return response;
    }
    if let Some(response) = tools::intercept(&prompt, &request) {
        return response;
    }
    if let Some(response) = sessions::intercept(&prompt, &request) {
        return streamed(response?, &events).await;
    }
    if let Some(response) = boundary_notifications::intercept(&request) {
        return response;
    }
    if let Some(response) = title_response(&request) {
        return response;
    }
    if let Some(response) = suggestion::intercept(&request) {
        return response;
    }
    if let Some(phase) = prompt.strip_prefix("fixture system prompt probe ") {
        let present = matches!(
            request.messages.first(),
            Some(Message::System(text))
                if !text.is_empty()
        );
        let status = if present { "present" } else { "missing" };
        return completed(format!("system prompt {status}: {phase}"));
    }
    if let Some(response) = agent_follow_up::intercept(&prompt, &request).await {
        return response;
    }
    if let Some(response) = agent_message::intercept(&prompt, &request).await {
        return response;
    }
    if let Some(response) = agent_prompt::intercept(&prompt, &request, &events).await {
        return response;
    }
    if let Some(response) = quiet_subagent::intercept(&prompt, &request, &events).await {
        return response;
    }
    if let Some(response) = docs_demo::intercept(&prompt, &request, &events).await {
        return response;
    }
    if let Some(response) = attach::intercept(&prompt, &request, &events).await {
        return response;
    }
    if let Some(response) = plan_exit::intercept_child(&prompt, &request).await {
        return response;
    }
    if let Some(response) = plan_exit::intercept_held(&prompt, &request).await {
        return response;
    }
    if prompt == "fixture streaming controls" {
        return streaming_controls::stream(&request, &events).await;
    }
    if let Some(response) = calibrated_context::intercept(&prompt, &events).await {
        return response;
    }
    if let Some(response) = codemode_stream::intercept(&prompt, &request, &events).await {
        return response;
    }
    if let Some(response) = stream_scenarios::intercept(&prompt, &request, &events).await {
        return response;
    }
    if let Some(response) = edit::intercept(&prompt, &request, &events).await {
        return response;
    }
    if let Some(response) = todo::intercept(&prompt, &request, &events).await {
        return response;
    }
    if let Some(response) = write_stream::intercept(&prompt, &request, &events).await {
        return response;
    }
    if let Some(response) = advisor::intercept(&prompt, &request, &events).await {
        return response;
    }
    if prompt == "fixture background questionnaire" {
        // The PTY releases this only after observing the child's open form.
        // Child startup can outlast any fixed delay on a loaded CI worker.
        release::wait_for_release_or_cancel(
            ".rho-fixture-release-questionnaire-parent",
            &request.cancellation,
        )
        .await?;
    }
    let refused = tool_result(&request, QUESTIONNAIRE_CALL_ID)
        .is_some_and(|result| result.status == rho_sdk::model::ToolResultStatus::Failed);
    if prompt == "fixture child questionnaire" && refused {
        // A child whose question was cancelled finishes only once released,
        // so its result cannot reach the parent's turn before the PTY checks
        // how that turn went on.
        release::wait_for_release_or_cancel(
            ".rho-fixture-release-refused-child",
            &request.cancellation,
        )
        .await?;
    }
    surface::hold(&prompt, &request).await?;
    streamed(fixture_response(&request)?, &events).await
}

/// Sends `response`'s text as output deltas first, as a streaming provider
/// does. Clients see a reply only through its deltas until its turn ends,
/// so text the turn goes on past, as when a notice arrives at its end, must
/// stream or it never shows.
async fn streamed(
    response: ModelResponse,
    events: &ProviderEventSender,
) -> Result<ModelResponse, ProviderError> {
    let ModelResponse::Assistant(blocks) = &response;
    for block in blocks {
        if let ContentBlock::Text(text) = block {
            events.send(ModelEvent::OutputDelta(text.clone())).await?;
        }
    }
    Ok(response)
}

fn fixture_response(request: &ModelRequest<'_>) -> Result<ModelResponse, ProviderError> {
    if let Some(response) = title_response(request) {
        return response;
    }
    if let Some(review) = advisor::review(request) {
        return review;
    }
    if let Some(response) = response_scenarios::compaction(request) {
        return response;
    }
    if let Some(response) = init::intercept(request) {
        return response;
    }
    let prompt = last_user_text(request).unwrap_or_default();
    if let Some(response) = workflow::intercept(&prompt, request) {
        return response;
    }
    if let Some(response) = plan_exit::intercept(&prompt, request) {
        return response;
    }
    if let Some(response) =
        surface::call(&prompt, request).or_else(|| surface::completion(request, &prompt))
    {
        return response;
    }
    if let Some(response) = response_scenarios::intercept(request) {
        return response;
    }
    completed(format!("fixture response: {prompt}"))
}

/// A first message holding this is never titled: the title agent answers
/// with nothing, so the session keeps the name it shows until titled.
const UNTITLED_SESSION: &str = "fixture-untitled-session";

// Decode the title request envelope rather than matching its system instructions.
fn title_response(request: &ModelRequest<'_>) -> Option<Result<ModelResponse, ProviderError>> {
    let prompt = last_user_text(request)?;
    let source =
        prompt.strip_prefix("Name the work described in this JSON-quoted source material:\n")?;
    let source: String = serde_json::from_str(source).ok()?;
    let title = if let Some(title) = docs_demo::session_title(&source) {
        title
    } else if source.contains(UNTITLED_SESSION) || agent_message::is_untitled_task(&source) {
        ""
    } else if source.starts_with("First message:") {
        "Fixture session title"
    } else {
        "Fixture run title"
    };
    Some(completed(title))
}

/// How the daemon's word to a fork's model starts (`MODEL_CONTEXT` in
/// rho's `daemon_host/sessions/fork.rs`), which goes ahead of the person's
/// first message there; the fixture answers the message alone.
const FORK_CONTEXT_START: &str = "You are in a side chat: a fork of the conversation above";

fn last_user_text(request: &ModelRequest<'_>) -> Option<String> {
    request.messages.iter().rev().find_map(user_text)
}

/// The text a person's message gives, less the context a fork's first turn
/// puts before it; none for any other message, or one with no text.
fn user_text(message: &Message) -> Option<String> {
    let (Message::User(content) | Message::BoundaryInput(content)) = message else {
        return None;
    };
    let text = content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text(text) if !text.starts_with(FORK_CONTEXT_START) => {
                Some(text.as_str())
            }
            ContentBlock::Text(_) | ContentBlock::Image(_) | ContentBlock::ToolCall(_) => None,
        })
        .collect::<String>();
    (!text.is_empty()).then_some(text)
}

/// Entries that end the current fixture turn when walking history backwards.
fn starts_turn(message: &Message) -> bool {
    matches!(
        message,
        Message::User(_) | Message::BoundaryInput(_) | Message::CompactionSummary(_)
    )
}

fn tool_result_for_name<'a>(
    request: &'a ModelRequest<'_>,
    name: &str,
) -> Option<&'a rho_sdk::model::ToolResult> {
    let current_turn = request
        .messages
        .iter()
        .rev()
        .take_while(|message| !starts_turn(message))
        .collect::<Vec<_>>();
    let call_id = current_turn.iter().find_map(|message| {
        message
            .completed_assistant_content()?
            .iter()
            .find_map(|block| match block {
                ContentBlock::ToolCall(call) if call.name == name => Some(call.id.as_str()),
                ContentBlock::Text(_) | ContentBlock::Image(_) | ContentBlock::ToolCall(_) => None,
            })
    })?;
    current_turn.iter().find_map(|message| match message {
        Message::ToolResult(result) if result.id == call_id => Some(&**result),
        _ => None,
    })
}

fn current_turn_tool_results<'a>(
    request: &'a ModelRequest<'_>,
) -> impl Iterator<Item = &'a rho_sdk::model::ToolResult> + 'a {
    request
        .messages
        .iter()
        .rev()
        .take_while(|message| !starts_turn(message))
        .filter_map(|message| match message {
            Message::ToolResult(result) => Some(&**result),
            _ => None,
        })
}

fn tool_result<'a>(
    request: &'a ModelRequest<'_>,
    id: &str,
) -> Option<&'a rho_sdk::model::ToolResult> {
    current_turn_tool_results(request).find(|result| result.id == id)
}

fn completed(text: impl Into<String>) -> Result<ModelResponse, ProviderError> {
    Ok(ModelResponse::Assistant(vec![ContentBlock::Text(
        text.into(),
    )]))
}

fn completed_tool_call(
    id: &str,
    name: &str,
    arguments: serde_json::Value,
) -> Result<ModelResponse, ProviderError> {
    Ok(ModelResponse::Assistant(vec![ContentBlock::ToolCall(
        ToolCall::new(id.into(), name.into(), arguments),
    )]))
}

/// A `codemode` call whose script calls `name` with `arguments` and prints
/// its content, as a model calls a tool that is not declared. The script
/// fails when the call does, so the result's status is the call's.
/// `arguments` is written into the script as JSON, which Starlark reads
/// only while it holds no `true`, `false` or `null`.
fn completed_codemode_call(
    id: &str,
    name: &str,
    arguments: serde_json::Value,
) -> Result<ModelResponse, ProviderError> {
    let script = format!(
        "result = call_tool({name:?}, {arguments})\nprint(result[\"content\"])\nif result[\"is_error\"]:\n    fail(result[\"content\"])"
    );
    completed_tool_call(id, "codemode", serde_json::json!({ "script": script }))
}

async fn stream_mid_turn_steer(
    request: ModelRequest<'_>,
    events: ProviderEventSender,
    steering: &mut ProviderSteeringReceiver,
    after_steer: Duration,
) -> Result<ModelResponse, ProviderError> {
    events
        .send(ModelEvent::OutputDelta("waiting for mid-turn steer".into()))
        .await?;
    if let Some(request) = steering.recv().await {
        if request.claim() {
            request.accept();
        }
    }
    fixture_sleep(&request.cancellation, after_steer).await?;
    completed("waiting for mid-turn steer")
}

async fn fixture_sleep(
    cancellation: &CancellationToken,
    duration: Duration,
) -> Result<(), ProviderError> {
    tokio::select! {
        () = tokio::time::sleep(duration) => Ok(()),
        () = cancellation.cancelled() => {
            Err(ProviderError::interrupted("fixture provider cancelled"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_steering_and_compaction_requests_without_network_access() {
        let cancellation = CancellationToken::new();
        let steering_messages = [Message::user_text("fixture steer detail")];
        let steering = ModelRequest {
            messages: &steering_messages,
            tools: &[],
            cancellation: cancellation.clone(),
            reasoning_level: rho_sdk::ReasoningLevel::Medium,
            prompt_cache_key: None,
        };
        assert_eq!(
            fixture_response(&steering).unwrap(),
            ModelResponse::Assistant(vec![ContentBlock::Text(
                "steering applied exactly once: fixture steer detail".into()
            )])
        );

        let compaction_messages = [Message::System(
            "Summarize the compacted conversation history for continuation.".into(),
        )];
        let compaction = ModelRequest {
            messages: &compaction_messages,
            tools: &[],
            cancellation,
            reasoning_level: rho_sdk::ReasoningLevel::Medium,
            prompt_cache_key: None,
        };
        assert_eq!(
            fixture_response(&compaction).unwrap(),
            ModelResponse::Assistant(vec![ContentBlock::Text(
                "deterministic compacted conversation summary".into()
            )])
        );
    }

    #[test]
    fn questionnaire_count_is_scoped_to_the_current_user_turn() {
        let messages = vec![
            Message::user_text("fixture questionnaire"),
            Message::ToolResult(
                rho_sdk::model::ToolResult::succeeded(QUESTIONNAIRE_CALL_ID, "old answer").into(),
            ),
            Message::user_text("fixture questionnaire"),
            Message::ToolResult(
                rho_sdk::model::ToolResult::succeeded(QUESTIONNAIRE_CALL_ID, "current answer")
                    .into(),
            ),
        ];
        let request = ModelRequest {
            messages: &messages,
            tools: &[],
            cancellation: CancellationToken::new(),
            reasoning_level: rho_sdk::ReasoningLevel::Medium,
            prompt_cache_key: None,
        };

        assert_eq!(
            fixture_response(&request).unwrap(),
            ModelResponse::Assistant(vec![ContentBlock::Text(
                "questionnaire response observed exactly 1 time(s): current answer".into()
            )])
        );
    }
}
