//! The wire API an OpenAI-compatible host speaks.

/// Wire API an OpenAI-compatible table row speaks.
///
/// Custom hosts persist Chat Completions or Responses via `api`.
/// The others are declared by built-in providers and are no config values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OpenAiCompatibleApi {
    /// POST `{base}/chat/completions`.
    #[default]
    ChatCompletions,
    /// POST `{base}/responses`.
    Responses,
    /// POST `{base}/messages` with Anthropic `x-api-key` auth.
    AnthropicMessages,
    /// POST `{base}/models/{model}:generateContent` with `x-goog-api-key` auth.
    GeminiGenerateContent,
}

impl OpenAiCompatibleApi {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ChatCompletions => "chat-completions",
            Self::Responses => "responses",
            Self::AnthropicMessages => "anthropic-messages",
            Self::GeminiGenerateContent => "gemini-generate-content",
        }
    }

    /// Value written to custom-host `api` config.
    ///
    /// Only built-in providers declare [`Self::AnthropicMessages`] and
    /// [`Self::GeminiGenerateContent`], so those are omitted as the default is.
    pub fn persisted_custom_host_value(self) -> Option<&'static str> {
        match self {
            Self::ChatCompletions | Self::AnthropicMessages | Self::GeminiGenerateContent => None,
            Self::Responses => Some(self.as_str()),
        }
    }
}

impl std::str::FromStr for OpenAiCompatibleApi {
    type Err = OpenAiCompatibleApiParseError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim() {
            "" | "chat-completions" => Ok(Self::ChatCompletions),
            "responses" => Ok(Self::Responses),
            _ => Err(OpenAiCompatibleApiParseError),
        }
    }
}

/// Unknown `api` value for a custom OpenAI-compatible host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpenAiCompatibleApiParseError;

impl std::fmt::Display for OpenAiCompatibleApiParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("must be \"chat-completions\" or \"responses\"")
    }
}

impl std::error::Error for OpenAiCompatibleApiParseError {}
