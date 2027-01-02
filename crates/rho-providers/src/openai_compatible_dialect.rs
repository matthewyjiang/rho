use crate::{
    protocol::openai_chat::{ChatReasoningReplay, ChatToolCallPolicy},
    provider::DeclaredThinking,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenAiCompatibleDialect {
    /// Config-defined Chat Completions hosts (vLLM, CLIProxyAPI, and similar).
    ///
    /// Unknown implementations often omit tool-call ids, use sparse indexes, or
    /// skip `{}` for zero-argument tools. Those quirks must not rewrite
    /// first-party dialects.
    Custom,
    /// What a provider file says its host does its own way.
    Declared {
        lenient_tool_calls: bool,
        /// Replaces the catalog's levels and `reasoning_effort`.
        thinking: Option<DeclaredThinking>,
        past_thinking: ChatReasoningReplay,
    },
}

impl OpenAiCompatibleDialect {
    /// Of a provider file that says nothing special.
    #[cfg(test)]
    pub(crate) const PLAIN: Self = Self::Declared {
        lenient_tool_calls: false,
        thinking: None,
        past_thinking: ChatReasoningReplay::ReasoningContent,
    };

    /// How aggressively to normalize incomplete chat tool-call payloads.
    pub(crate) fn chat_tool_call_policy(self) -> ChatToolCallPolicy {
        match self {
            Self::Custom
            | Self::Declared {
                lenient_tool_calls: true,
                ..
            } => ChatToolCallPolicy::Lenient,
            Self::Declared { .. } => ChatToolCallPolicy::Strict,
        }
    }

    /// Whether chat requests carry OpenAI's `prompt_cache_key` extension.
    ///
    /// Config-defined hosts can be strict schema validators (Groq returns 400
    /// for any undeclared field), so they do not get it. Custom hosts that
    /// need a session cache key can speak Responses, where the field is part
    /// of the request shape.
    pub(crate) fn sends_prompt_cache_key(self) -> bool {
        match self {
            Self::Custom => false,
            Self::Declared { .. } => true,
        }
    }

    /// Which field replayed reasoning goes back in.
    ///
    /// Config-defined hosts can be strict validators (Groq streams `reasoning`
    /// and rejects `reasoning_content`), so they get the field they streamed.
    /// Built-in hosts keep the `reasoning_content` they have always been sent.
    pub(crate) fn reasoning_replay(self) -> ChatReasoningReplay {
        match self {
            Self::Custom => ChatReasoningReplay::AsStreamed,
            Self::Declared { past_thinking, .. } => past_thinking,
        }
    }
}

/// The dialect a built-in provider is registered with.
#[cfg(test)]
pub(crate) fn builtin_dialect(provider: &str) -> OpenAiCompatibleDialect {
    match crate::provider::provider_descriptor(provider)
        .unwrap()
        .runtime
    {
        crate::provider::ProviderRuntime::OpenAiCompatible { dialect, .. } => dialect,
        runtime => panic!("{provider} has no dialect: {runtime:?}"),
    }
}

#[cfg(test)]
#[path = "openai_compatible_dialect_tests.rs"]
mod tests;
