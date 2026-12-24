use std::sync::OnceLock;

use crate::{
    model::ModelIdentity,
    protocol::anthropic_messages::{
        collect_anthropic_sse_response, convert_anthropic_response, split_system_and_messages,
        to_anthropic_tool, AnthropicCacheControl, AnthropicContentBlock, AnthropicConversation,
        AnthropicMessage, AnthropicRequest, AnthropicResponse, AnthropicRole, AnthropicSystemBlock,
        AnthropicThinkingConfig, ProviderContextReplay,
    },
    provider_backend::{ModelError, ModelEvent, ModelRequest, ModelResponse},
};

#[cfg(test)]
use crate::provider_backend::stream_timeout::provider_client;

#[cfg(test)]
const ANTHROPIC_API_BASE: &str = "https://api.anthropic.com/v1";
const ANTHROPIC_VERSION: &str = "2023-06-01";
pub const DEFAULT_MAX_TOKENS: u32 = 4096;
/// First-party output ceiling while neither catalog knows the model. Thinking
/// counts against `max_tokens` even when its text is omitted, so a
/// thinking-off-sized fallback truncates always-thinking Claude models.
///
/// Sized to the smallest `max_output_tokens` on any current `/v1/models` row
/// (claude-opus-4-1: 32,000; Claude 4.5+ and 5.x rows report 64k-128k), so a
/// later hydrate raises rather than lowers it. Hosted Messages adapters keep
/// [`DEFAULT_MAX_TOKENS`] because their caps are unknown.
const ANTHROPIC_COLD_CATALOG_MAX_TOKENS: u32 = 32_000;
pub(crate) const ANTHROPIC_ANSWER_RESERVE_TOKENS: u32 = 1_024;

mod per_message_effort;
mod thinking;

pub struct AnthropicProvider {
    client: reqwest::Client,
    api_key: String,
    api_base: String,
    identity_provider: &'static str,
    model: String,
    /// `max_tokens` sent while neither model catalog knows the model.
    cold_max_tokens: u32,
    /// Fixed max-tokens for tests; `None` resolves from the model catalog per request.
    max_tokens_override: Option<u32>,
    /// Test-only thinking snapshot. Production resolves per request so a
    /// catalog hydrate that finishes after construction still applies.
    thinking_override: Option<thinking::ThinkingSource>,
    /// First live `max_tokens` used to clamp a thinking budget. Later catalog
    /// hydrates may raise the request `max_tokens`, but the budget stays put so
    /// a hydrate cannot rewrite thinking params and bust the message cache. See
    /// [`Self::thinking_budget_ceiling`] for a hydrate that lowers it.
    thinking_budget_ceiling: OnceLock<u32>,
    session_headers: super::opencode::SessionHeaders,
    compression: super::request_body::EndpointCompression,
    /// Set for Bedrock, which takes the same body over a signed AWS
    /// transport instead of `x-api-key` on `api_base`.
    bedrock: Option<super::bedrock::BedrockTransport>,
}

impl AnthropicProvider {
    // Tests construct unresolved and inject capabilities explicitly via
    // `with_thinking` and a fixed max-tokens, so they never touch the on-disk
    // model cache.
    #[cfg(test)]
    pub fn new(model: String, api_key: String) -> Self {
        let thinking_override = Some(thinking::ThinkingSource::unresolved(&model));
        Self {
            client: provider_client(),
            api_key,
            api_base: ANTHROPIC_API_BASE.into(),
            identity_provider: "anthropic",
            model,
            cold_max_tokens: ANTHROPIC_COLD_CATALOG_MAX_TOKENS,
            max_tokens_override: Some(DEFAULT_MAX_TOKENS),
            thinking_override,
            session_headers: super::opencode::SessionHeaders::new("anthropic"),
            compression: super::request_body::EndpointCompression::Verified,
            thinking_budget_ceiling: OnceLock::new(),
            bedrock: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_thinking(mut self, thinking: thinking::ThinkingSource) -> Self {
        self.thinking_override = Some(thinking);
        self
    }

    #[cfg(test)]
    pub(crate) fn set_max_tokens_override(&mut self, tokens: u32) {
        self.max_tokens_override = Some(tokens);
    }

    /// First-party Anthropic API.
    pub(crate) fn new_with_transport(
        model: String,
        api_key: String,
        client: reqwest::Client,
        api_base: String,
    ) -> Self {
        Self::with_cold_max_tokens(
            model,
            api_key,
            client,
            api_base,
            "anthropic",
            ANTHROPIC_COLD_CATALOG_MAX_TOKENS,
        )
    }

    /// Hosted Anthropic Messages adapter registered under `identity_provider`.
    pub(crate) fn new_with_identity(
        model: String,
        api_key: String,
        client: reqwest::Client,
        api_base: String,
        identity_provider: &'static str,
    ) -> Self {
        Self::with_cold_max_tokens(
            model,
            api_key,
            client,
            api_base,
            identity_provider,
            DEFAULT_MAX_TOKENS,
        )
    }

    /// Anthropic models on Bedrock, registered under `identity_provider`.
    pub(crate) fn new_bedrock(
        model: String,
        client: reqwest::Client,
        transport: super::bedrock::BedrockTransport,
        identity_provider: &'static str,
    ) -> Self {
        let mut provider = Self::with_cold_max_tokens(
            model,
            String::new(),
            client,
            String::new(),
            identity_provider,
            DEFAULT_MAX_TOKENS,
        );
        provider.bedrock = Some(transport);
        provider
    }

    /// Replaces the built-in endpoint allowlist for Messages request bodies.
    pub(crate) fn with_request_compression(
        mut self,
        compression: super::request_body::EndpointCompression,
    ) -> Self {
        self.compression = compression;
        self
    }

    fn with_cold_max_tokens(
        model: String,
        api_key: String,
        client: reqwest::Client,
        api_base: String,
        identity_provider: &'static str,
        cold_max_tokens: u32,
    ) -> Self {
        Self {
            client,
            api_key,
            api_base,
            identity_provider,
            model,
            cold_max_tokens,
            max_tokens_override: None,
            thinking_override: None,
            session_headers: super::opencode::SessionHeaders::new(identity_provider),
            compression: super::request_body::EndpointCompression::Verified,
            thinking_budget_ceiling: OnceLock::new(),
            bedrock: None,
        }
    }

    /// The Anthropic id that keys model policy: the model itself, or the one
    /// a Bedrock id serves.
    fn policy_model(&self) -> &str {
        match &self.bedrock {
            Some(_) => super::bedrock::anthropic_model_id(&self.model).unwrap_or(&self.model),
            None => &self.model,
        }
    }

    fn thinking_source(&self) -> thinking::ThinkingSource {
        self.thinking_override.clone().unwrap_or_else(|| {
            thinking::ThinkingSource::resolve(self.identity_provider, self.policy_model())
        })
    }

    /// Resolved per request so a catalog hydrate that finishes after
    /// construction still supplies the real output budget.
    fn max_tokens(&self) -> u32 {
        if let Some(tokens) = self.max_tokens_override {
            return tokens;
        }
        crate::model::provider_models::cached_provider_model(self.identity_provider, &self.model)
            .and_then(|metadata| metadata.max_output_tokens)
            .or_else(|| {
                crate::model::models_dev::cached_model_metadata(self.identity_provider, &self.model)
                    .and_then(|metadata| metadata.max_output_tokens)
            })
            .and_then(|tokens| u32::try_from(tokens).ok())
            .unwrap_or(self.cold_max_tokens)
    }

    /// Ceiling used to clamp `budget_tokens`. Latched on the first request so a
    /// later catalog hydrate can still raise `max_tokens` without rewriting the
    /// thinking params that sit next to the cached message prefix. A hydrate
    /// that lowers `max_tokens` below the latch wins: a budget at or above
    /// `max_tokens` is a 400, which is worse than one cache miss.
    fn thinking_budget_ceiling(&self, live_max_tokens: u32) -> u32 {
        (*self.thinking_budget_ceiling.get_or_init(|| live_max_tokens)).min(live_max_tokens)
    }

    fn request_body(
        &self,
        request: ModelRequest<'_>,
        stream: bool,
    ) -> Result<AnthropicRequest, ModelError> {
        let target = self.model_identity();
        let max_tokens = self.max_tokens();
        let thinking_source = self.thinking_source();
        let budget_ceiling = self.thinking_budget_ceiling(max_tokens);
        let (thinking, output_config) = thinking::thinking_config_for(
            &thinking_source,
            request.reasoning_level,
            budget_ceiling,
        )?;
        let AnthropicConversation {
            system,
            mut messages,
            reasoning_shifts,
        } = split_system_and_messages(
            request.messages,
            &target,
            provider_context_replay(thinking.as_ref()),
        )?;
        let output_config = per_message_effort::apply(
            self.policy_model(),
            output_config,
            &reasoning_shifts,
            |level| {
                thinking::thinking_config_for(&thinking_source, level, budget_ceiling)
                    .ok()
                    .and_then(|(_, config)| config)
                    .map(|config| config.effort)
            },
            &mut messages,
        );
        mark_cache_control_points(&mut messages);
        let mut tools = request
            .tools
            .iter()
            .cloned()
            .map(to_anthropic_tool)
            .collect::<Vec<_>>();
        if let Some(tool) = tools.last_mut() {
            tool.cache_control = Some(AnthropicCacheControl::ephemeral());
        }
        Ok(AnthropicRequest {
            model: self.model.clone(),
            max_tokens,
            system: system.map(|text| {
                vec![AnthropicSystemBlock::text(
                    text,
                    Some(AnthropicCacheControl::ephemeral()),
                )]
            }),
            messages,
            tools: (!tools.is_empty()).then_some(tools),
            cache_control: None,
            thinking,
            output_config,
            stream,
        })
    }

    pub(crate) fn model_identity(&self) -> ModelIdentity {
        ModelIdentity::new(self.identity_provider, "anthropic-messages", &self.model)
    }

    /// Completes one turn using inherent async methods so the future is `Send`.
    pub(crate) async fn complete_turn(
        &self,
        request: ModelRequest<'_>,
    ) -> Result<ModelResponse, ModelError> {
        self.send_messages(request).await
    }

    /// Streams one turn through a `Send` callback for the public SDK adapter.
    pub(crate) async fn stream_turn(
        &self,
        request: ModelRequest<'_>,
        on_event: &mut (dyn FnMut(ModelEvent) -> Result<(), ModelError> + Send),
        _on_request_event: &mut (dyn FnMut(rho_sdk::provider::ProviderRequestEvent) -> Result<(), ModelError>
                  + Send),
    ) -> Result<ModelResponse, ModelError> {
        self.send_messages_stream(request, on_event).await
    }

    async fn send_messages(&self, request: ModelRequest<'_>) -> Result<ModelResponse, ModelError> {
        if let Some(bedrock) = &self.bedrock {
            let body = bedrock_body(self.request_body(request, false)?)?;
            return bedrock_response(bedrock.invoke(&self.model, body).await?);
        }
        let headers = self.session_headers.headers(request.prompt_cache_key);
        let body = self.request_body(request, false)?;
        let response = super::request_body::send(
            self.messages_request(&body).headers(headers).json(&body),
            self.compression,
        )
        .await?;
        let response = crate::provider_backend::http_error::error_for_status(response).await?;
        let response: AnthropicResponse = response.json().await?;
        convert_anthropic_response(response)
    }

    async fn send_messages_stream(
        &self,
        request: ModelRequest<'_>,
        on_event: &mut (dyn FnMut(ModelEvent) -> Result<(), ModelError> + Send),
    ) -> Result<ModelResponse, ModelError> {
        if let Some(bedrock) = &self.bedrock {
            let body = bedrock_body(self.request_body(request, true)?)?;
            if let Some(response) = bedrock.invoke_stream(&self.model, &body, on_event).await? {
                return Ok(response);
            }
            return bedrock_response(bedrock.invoke(&self.model, body).await?);
        }
        let headers = self.session_headers.headers(request.prompt_cache_key);
        let body = self.request_body(request, true)?;
        let response = super::request_body::send(
            self.messages_request(&body).headers(headers).json(&body),
            self.compression,
        )
        .await?;
        let response = crate::provider_backend::http_error::error_for_status(response).await?;
        collect_anthropic_sse_response(response, on_event).await
    }

    fn messages_url(&self) -> String {
        format!("{}/messages", self.api_base.trim_end_matches('/'))
    }

    fn messages_request(&self, body: &AnthropicRequest) -> reqwest::RequestBuilder {
        let request = self
            .client
            .post(self.messages_url())
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", ANTHROPIC_VERSION);
        match per_message_effort::beta_header(&body.messages) {
            Some(beta) => request.header("anthropic-beta", beta),
            None => request,
        }
    }
}

/// `body` as Bedrock takes it, with the beta its messages need.
fn bedrock_body(body: AnthropicRequest) -> Result<serde_json::Value, ModelError> {
    let beta = per_message_effort::beta_header(&body.messages);
    let value = serde_json::to_value(&body)
        .map_err(|error| ModelError::InvalidResponse(error.to_string()))?;
    Ok(super::bedrock::invoke_body(value, beta))
}

fn bedrock_response(value: serde_json::Value) -> Result<ModelResponse, ModelError> {
    let response: AnthropicResponse = serde_json::from_value(value).map_err(|error| {
        ModelError::InvalidResponse(format!("invalid Bedrock Messages response: {error}"))
    })?;
    convert_anthropic_response(response)
}

fn provider_context_replay(thinking: Option<&AnthropicThinkingConfig>) -> ProviderContextReplay {
    match thinking {
        Some(
            AnthropicThinkingConfig::Enabled { .. } | AnthropicThinkingConfig::Adaptive { .. },
        ) => ProviderContextReplay::Enabled,
        Some(AnthropicThinkingConfig::Disabled) | None => ProviderContextReplay::Disabled,
    }
}

fn mark_cache_control_points(messages: &mut [AnthropicMessage]) {
    // Writes occur only at marked breakpoints. Anthropic looks 20 content
    // blocks upstream of each one, so a fat tool-result user turn can miss the
    // previous write if only the tail is marked. Mark the last shared block of
    // the previous user message (the prior write) and the new tail. Tools and
    // system still use the other two of the four breakpoints.
    // A trailing user text block is the per-request suffix and stays unmarked.
    let mut points = Vec::new();
    for (message_index, message) in messages.iter().enumerate() {
        if message.role != AnthropicRole::User {
            continue;
        }
        for (block_index, block) in message.content.iter().enumerate() {
            if is_cacheable_user_block(block) {
                points.push((message_index, block_index));
            }
        }
    }
    if let Some(&(message_index, block_index)) = points.last() {
        let last_message_points = points
            .iter()
            .filter(|(index, _)| *index == message_index)
            .count();
        if last_message_points > 1
            && is_user_text_block(&messages[message_index].content[block_index])
        {
            points.pop();
        }
    }
    if let Some(&(tail_message, tail_block)) = points.last() {
        set_user_breakpoint(&mut messages[tail_message].content[tail_block]);
        if let Some(&(prefix_message, prefix_block)) = points
            .iter()
            .rev()
            .find(|(message_index, _)| *message_index < tail_message)
        {
            set_user_breakpoint(&mut messages[prefix_message].content[prefix_block]);
        }
        return;
    }

    for message in messages.iter_mut().rev() {
        if message.role != AnthropicRole::Assistant {
            continue;
        }
        if let Some(AnthropicContentBlock::Text { cache_control, .. }) = message
            .content
            .iter_mut()
            .rev()
            .find(|block| matches!(block, AnthropicContentBlock::Text { .. }))
        {
            *cache_control = Some(AnthropicCacheControl::ephemeral());
            return;
        }
    }
}

fn set_user_breakpoint(block: &mut AnthropicContentBlock) {
    match block {
        AnthropicContentBlock::Text { cache_control, .. }
        | AnthropicContentBlock::ToolResult { cache_control, .. } => {
            *cache_control = Some(AnthropicCacheControl::ephemeral());
        }
        AnthropicContentBlock::Thinking { .. }
        | AnthropicContentBlock::RedactedThinking { .. }
        | AnthropicContentBlock::Image { .. }
        | AnthropicContentBlock::ToolUse { .. } => {}
    }
}

fn is_cacheable_user_block(block: &AnthropicContentBlock) -> bool {
    matches!(
        block,
        AnthropicContentBlock::Text { .. } | AnthropicContentBlock::ToolResult { .. }
    )
}

fn is_user_text_block(block: &AnthropicContentBlock) -> bool {
    matches!(block, AnthropicContentBlock::Text { .. })
}

crate::impl_sdk_model_provider!(AnthropicProvider);

#[cfg(test)]
#[path = "provider_tests.rs"]
mod tests;
