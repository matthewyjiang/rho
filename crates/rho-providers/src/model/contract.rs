use std::time::Duration;

pub use rho_sdk::model::AbortedAssistant;
pub use rho_sdk::model::{
    AssistantMessage, ContentBlock, ImageContent, Message, ModelEvent, ModelIdentity, ModelRequest,
    ModelResponse, ModelUsage, PartialToolCall, ProviderContextBlock, ReasoningShift, ReplayScope,
    ToolCall, ToolResult, ToolResultStatus, ToolSpec, WireMessage,
};
use thiserror::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderReportedErrorKind {
    Timeout,
    RateLimit,
    Unavailable,
    InvalidResponse,
}

/// Why a model request failed.
///
/// # Next major
///
/// NEXT_MAJOR(rho-providers): mark ModelError #[non_exhaustive].
///
/// Without it, a variant added in a minor breaks a `match` that names every
/// variant; keep a wildcard arm until then.
#[derive(Debug, Error)]
pub enum ModelError {
    /// Missing API key, OAuth token, or other provider credentials.
    ///
    /// The message is owned by the provider descriptor table so new providers do
    /// not need dedicated error variants.
    #[error("{0}")]
    MissingCredentials(&'static str),
    #[error("credential store error: {0}")]
    Credentials(String),
    /// A provider's own sign-in step could not give credentials, as when
    /// the AWS CLI is missing or its export fails, or Bedrock has no
    /// region. The message is Rho's, naming the step and how it ended but
    /// never what it printed, and says how to fix it, so a failed turn
    /// shows it.
    #[error("{0}")]
    SignIn(String),
    /// A custom host's credential command gave no credential. The text is
    /// rho's own, naming the program and how it ended, never what the
    /// program printed, so it is shown to the user.
    #[error("{0}")]
    CredentialCommand(String),
    /// Transport failed before a usable HTTP status arrived.
    #[error("request failed: {0}")]
    Request(#[source] super::TransportError),
    #[error("request failed: HTTP {status}: {body}")]
    HttpStatus {
        status: http::StatusCode,
        body: String,
        /// Parsed from the response `Retry-After` header when present.
        retry_after: Option<Duration>,
    },
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("provider stream interrupted")]
    Interrupted,
    #[error("provider stream received no data for {timeout:?}; the connection may be stale")]
    StreamIdleTimeout { timeout: std::time::Duration },
    #[error("provider stream failed after emitting output: {message}")]
    StreamFailedAfterOutput { message: String },
    #[error("provider returned invalid response: {0}")]
    InvalidResponse(String),
    #[error("provider returned retryable invalid response {error_type}: {message}")]
    RetryableInvalidResponse { error_type: String, message: String },
    #[error("provider reported {error_type}: {message}")]
    ProviderReported {
        kind: ProviderReportedErrorKind,
        error_type: String,
        message: String,
    },
    #[error(
        "provider '{provider}' model '{model}' does not support reasoning level '{requested}'"
    )]
    UnsupportedReasoning {
        provider: &'static str,
        model: String,
        requested: crate::reasoning::ReasoningLevel,
    },
    #[error("unsupported provider '{0}'")]
    UnsupportedProvider(String),
}

const EMPTY_ASSISTANT: &str = "empty_assistant";

impl ModelError {
    pub fn credentials(error: impl std::fmt::Display) -> Self {
        Self::Credentials(error.to_string())
    }

    pub fn missing_credentials(message: &'static str) -> Self {
        Self::MissingCredentials(message)
    }

    pub(crate) fn from_reqwest(error: reqwest::Error) -> Self {
        Self::Request(super::TransportError::from_reqwest(error))
    }

    pub(crate) fn stream_ended_before(terminal: &str) -> Self {
        Self::StreamFailedAfterOutput {
            message: format!("stream ended before {terminal}"),
        }
    }

    /// Empty assistant turns are transient: a later attempt often produces
    /// text or tool calls. Permanent classification kills the run on the
    /// first thinking-only or blank completion.
    ///
    /// Every protocol reports one with this, so that the SDK can tell it from
    /// other temporary failures ([`Self::is_empty_assistant`]).
    pub(crate) fn empty_assistant() -> Self {
        Self::empty_assistant_because("assistant message had no content or tool calls".into())
    }

    /// [`Self::empty_assistant`] with a protocol-specific explanation, such
    /// as a structural stream summary, for the user-facing diagnostic.
    pub(crate) fn empty_assistant_because(message: String) -> Self {
        Self::RetryableInvalidResponse {
            error_type: EMPTY_ASSISTANT.into(),
            message,
        }
    }

    pub(crate) fn is_empty_assistant(&self) -> bool {
        matches!(self, Self::RetryableInvalidResponse { error_type, .. } if error_type == EMPTY_ASSISTANT)
    }
}
