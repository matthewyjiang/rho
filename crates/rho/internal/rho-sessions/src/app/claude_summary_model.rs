//! Claude Code as the model that writes a handoff's summary, when a session
//! moves to it and nothing on rho's side can: a person often switches
//! because the old model is out of usage or can't be reached.

use std::path::PathBuf;

use rho_other_agents::{
    acp_runtime::one_shot::OneShotError,
    ambient::Ambient,
    claude_runtime::one_shot::{run_one_shot, ClaudeOneShotRequest},
};
use rho_sdk::{
    model::{ContentBlock, Message, ModelEvent, ModelIdentity, ModelRequest, ModelResponse},
    provider::{ModelProvider, ProviderCancellationMode, ProviderFuture, ProviderTurnContext},
    ProviderError, ProviderErrorKind, Retryability,
};

/// Answers a transcript summary's request, a system prompt and one user
/// text, with one run of Claude Code that has no tools and saves no
/// conversation.
pub(crate) struct ClaudeSummaryModel {
    /// The Claude model the session moves to.
    pub(crate) model: String,
    pub(crate) cwd: PathBuf,
    /// The session's, which finds and signs in Claude Code.
    pub(crate) environment: Ambient,
}

impl ClaudeSummaryModel {
    async fn ask(
        &self,
        request: ModelRequest<'_>,
    ) -> Result<(ModelResponse, rho_sdk::model::ModelUsage), ProviderError> {
        let (mut system_prompt, mut input) = (String::new(), String::new());
        for message in request.messages {
            match message {
                Message::System(text) => system_prompt.push_str(text),
                Message::User(content) => input.extend(content.iter().filter_map(text_of)),
                // A transcript summary's request has no other message.
                _ => return Err(failed("Claude Code can't summarize this request")),
            }
        }
        let answer = run_one_shot(
            ClaudeOneShotRequest {
                system_prompt,
                input,
                model: Some(self.model.clone()),
                // The session's level is one its old model takes.
                reasoning: None,
                cwd: self.cwd.clone(),
                environment: self.environment.clone(),
                cancellation: request.cancellation,
            },
            /*updates*/ None,
        )
        .await
        .map_err(|error| match error {
            OneShotError::Cancelled => ProviderError::interrupted("the summary was cancelled"),
            OneShotError::Failed(detail) => {
                failed(format!("Claude Code could not write the summary: {detail}"))
            }
        })?;
        let response = ModelResponse::Assistant(vec![ContentBlock::Text(answer.text)]);
        Ok((response, answer.usage))
    }
}

impl ModelProvider for ClaudeSummaryModel {
    /// Awaited, so its process is ended with it.
    fn cancellation_mode(&self) -> ProviderCancellationMode {
        ProviderCancellationMode::Cooperative
    }

    fn identity(&self) -> ModelIdentity {
        ModelIdentity::new("claude-code", "acp", &self.model)
    }

    fn send_turn<'a>(&'a self, request: ModelRequest<'a>) -> ProviderFuture<'a> {
        Box::pin(async move { Ok(self.ask(request).await?.0) })
    }

    fn send_turn_stream<'a>(
        &'a self,
        request: ModelRequest<'a>,
        context: ProviderTurnContext,
    ) -> ProviderFuture<'a> {
        Box::pin(async move {
            let (response, usage) = self.ask(request).await?;
            context.events.send(ModelEvent::Usage(usage)).await?;
            Ok(response)
        })
    }
}

fn text_of(block: &ContentBlock) -> Option<&str> {
    match block {
        ContentBlock::Text(text) => Some(text),
        ContentBlock::Image(_) | ContentBlock::ToolCall(_) => None,
    }
}

/// Permanent: a retry would run the whole handoff again, the old model first.
fn failed(message: impl Into<String>) -> ProviderError {
    ProviderError::new(ProviderErrorKind::Other, message, Retryability::Permanent)
}
