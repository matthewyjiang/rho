use std::fmt;
use std::time::Duration;

use crate::tool::ToolError;
use crate::{floor_char_boundary, DIAGNOSTIC_TRUNCATION_MARKER};

/// Underlying cause carried by message-only [`Error`] variants.
pub type ErrorSource = Box<dyn std::error::Error + Send + Sync + 'static>;

/// Stable top-level SDK error classification.
///
/// In the message-only variants, `message` is complete display text and
/// `source` holds the underlying error, when one exists, so callers can reach
/// it through [`std::error::Error::source`] and downcast it.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// Builder, session, or call configuration is invalid.
    InvalidConfiguration {
        message: String,
        source: Option<ErrorSource>,
    },
    /// Provider credentials were missing or rejected.
    Authentication { message: String },
    /// The model provider failed; see [`ProviderError::kind`].
    Provider(ProviderError),
    /// A provider-free [`ToolHost`](crate::ToolHost) call failed. Tool failures
    /// inside a model run become tool results instead.
    Tool(ToolError),
    /// A snapshot could not be serialized, parsed, or stored.
    Persistence {
        message: String,
        source: Option<ErrorSource>,
    },
    /// A host policy denied the operation.
    PolicyDenied { message: String },
    /// The runtime was shut down before the operation started.
    RuntimeShutdown,
    /// The session already has an active run or operation.
    SessionBusy,
    /// The operation was cancelled by the host.
    Cancelled,
    /// A task or event consumer stopped before the operation finished.
    Interrupted {
        message: String,
        source: Option<ErrorSource>,
    },
    /// The host supplied invalid data, such as a response that does not fit
    /// its question or an empty compaction replacement.
    InvalidHostResponse { message: String },
    /// The host answered a host input request without answers.
    HostInputRefused { refusal: crate::HostInputRefusal },
    /// The run or tool call already ended, so it can no longer accept
    /// commands or yield its outcome again.
    RunFinished,
}

impl Error {
    /// Returns whether retrying the failed operation may succeed unchanged.
    pub fn is_retryable(&self) -> bool {
        matches!(self, Self::Provider(error) if error.is_retryable())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfiguration { message, .. } => {
                write!(formatter, "invalid configuration: {message}")
            }
            Self::Authentication { message } => {
                write!(formatter, "authentication failed: {message}")
            }
            Self::Provider(error) => error.fmt(formatter),
            Self::Tool(error) => error.fmt(formatter),
            Self::Persistence { message, .. } => write!(formatter, "persistence failed: {message}"),
            Self::PolicyDenied { message } => {
                write!(formatter, "policy denied operation: {message}")
            }
            Self::RuntimeShutdown => formatter.write_str("runtime has been shut down"),
            Self::SessionBusy => formatter.write_str("session already has an active run"),
            Self::Cancelled => formatter.write_str("operation cancelled"),
            Self::Interrupted { message, .. } => {
                write!(formatter, "operation interrupted: {message}")
            }
            Self::InvalidHostResponse { message } => {
                write!(formatter, "invalid host response: {message}")
            }
            Self::RunFinished => formatter.write_str("run has already finished"),
            Self::HostInputRefused { refusal } => match refusal {
                crate::HostInputRefusal::Declined => {
                    formatter.write_str("the user declined to answer")
                }
                crate::HostInputRefusal::Dismissed => {
                    formatter.write_str("the user dismissed the question without answering")
                }
                crate::HostInputRefusal::Unattended => formatter.write_str(
                    "nobody is there to answer; do without the answer, or say in your last message what you could not do",
                ),
            },
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Provider(error) => Some(error),
            Self::Tool(error) => Some(error),
            Self::InvalidConfiguration { source, .. }
            | Self::Persistence { source, .. }
            | Self::Interrupted { source, .. } => source
                .as_deref()
                .map(|source| source as &(dyn std::error::Error + 'static)),
            Self::Authentication { .. }
            | Self::PolicyDenied { .. }
            | Self::RuntimeShutdown
            | Self::SessionBusy
            | Self::Cancelled
            | Self::InvalidHostResponse { .. }
            | Self::HostInputRefused { .. }
            | Self::RunFinished => None,
        }
    }
}

impl From<ProviderError> for Error {
    fn from(error: ProviderError) -> Self {
        Self::Provider(error)
    }
}

impl From<ToolError> for Error {
    fn from(error: ToolError) -> Self {
        Self::Tool(error)
    }
}

/// Provider failure category independent of a provider's wire protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProviderErrorKind {
    /// Credentials were missing, expired, or rejected.
    Authentication,
    /// The provider throttled the request.
    RateLimit,
    /// The request or stream exceeded a deadline.
    Timeout,
    /// The provider returned a response the adapter could not interpret.
    InvalidResponse,
    /// The provider or model is temporarily unavailable.
    Unavailable,
    /// The connection or stream ended early.
    Interrupted,
    /// Any failure without a more specific category.
    Other,
    /// The request did not fit the model's context window. Retrying unchanged
    /// cannot succeed; the runtime may compact history and retry once.
    ContextOverflow,
}

/// Whether retrying an operation unchanged may succeed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Retryability {
    /// Retrying unchanged may succeed.
    Retryable,
    /// Retrying unchanged will fail again.
    Permanent,
}

/// Provider-returned details intended only for direct display to the user.
///
/// Values are bounded to 16 KiB and their `Debug` output is redacted because
/// they may contain user data or secrets.
#[derive(Clone, PartialEq, Eq)]
pub struct ProviderDiagnostic(String);

impl ProviderDiagnostic {
    const MAX_BYTES: usize = 16 * 1024;

    /// Wraps provider details, truncating them on a char boundary to 16 KiB.
    pub fn new(diagnostic: impl Into<String>) -> Self {
        let diagnostic = diagnostic.into();
        if diagnostic.len() <= Self::MAX_BYTES {
            return Self(diagnostic);
        }

        let content_bytes = Self::MAX_BYTES - DIAGNOSTIC_TRUNCATION_MARKER.len();
        let boundary = floor_char_boundary(&diagnostic, content_bytes);
        let mut bounded = diagnostic[..boundary].to_owned();
        bounded.push_str(DIAGNOSTIC_TRUNCATION_MARKER);
        Self(bounded)
    }

    /// The bounded diagnostic text, for direct display only.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ProviderDiagnostic {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ProviderDiagnostic([redacted])")
    }
}

/// Sanitized provider failure exposed to SDK hosts.
///
/// The message and `Debug` output must not include credentials, authorization
/// headers, or raw provider payloads. Provider adapters may attach a bounded
/// diagnostic separately for direct, local display to the user.
#[derive(Clone, PartialEq, Eq)]
pub struct ProviderError {
    kind: ProviderErrorKind,
    message: String,
    retryability: Retryability,
    diagnostic: Option<ProviderDiagnostic>,
    /// Provider-supplied wait hint from `Retry-After` or an equivalent field.
    retry_after: Option<Duration>,
    /// Status of the HTTP response the failure came with.
    http_status: Option<u16>,
    empty_response: bool,
    content_filtered: bool,
}

impl ProviderError {
    pub fn new(
        kind: ProviderErrorKind,
        message: impl Into<String>,
        retryability: Retryability,
    ) -> Self {
        Self {
            kind,
            message: message.into(),
            retryability,
            diagnostic: None,
            retry_after: None,
            http_status: None,
            empty_response: false,
            content_filtered: false,
        }
    }

    /// The model ended its answer without text or a tool call. Provider
    /// adapters report every such answer with this, so that a run whose host
    /// allows it ([`crate::BoundaryInputRequest::respond_or_end`]) can end there.
    /// Elsewhere it is retried as a temporary failure.
    pub fn empty_response(diagnostic: impl Into<String>) -> Self {
        Self {
            empty_response: true,
            ..Self::new(
                ProviderErrorKind::InvalidResponse,
                "provider returned a temporary invalid response",
                Retryability::Retryable,
            )
            .with_diagnostic(diagnostic)
        }
    }

    pub(crate) fn content_filtered(diagnostic: Option<&str>) -> Self {
        let error = Self {
            content_filtered: true,
            ..Self::new(
                ProviderErrorKind::InvalidResponse,
                "the provider's content filter stopped the answer",
                Retryability::Permanent,
            )
        };
        match diagnostic {
            Some(diagnostic) => error.with_diagnostic(diagnostic),
            None => error,
        }
    }

    /// Adds bounded provider details intended for direct display to the user.
    ///
    /// Diagnostics may contain provider-returned data. Hosts must not add them
    /// to model context, automated reports, or telemetry.
    pub fn with_diagnostic(mut self, diagnostic: impl Into<String>) -> Self {
        self.diagnostic = Some(ProviderDiagnostic::new(diagnostic));
        self
    }

    /// Records a provider-supplied wait before the next attempt may succeed.
    pub fn with_retry_after(mut self, retry_after: Duration) -> Self {
        self.retry_after = Some(retry_after);
        self
    }

    /// Records the status of the HTTP response the provider failed with.
    pub fn with_http_status(mut self, status: u16) -> Self {
        self.http_status = Some(status);
        self
    }

    pub fn kind(&self) -> ProviderErrorKind {
        self.kind
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    /// Returns provider details for direct user diagnostics only.
    pub fn diagnostic(&self) -> Option<&str> {
        self.diagnostic.as_ref().map(ProviderDiagnostic::as_str)
    }

    /// Provider-supplied wait before retrying may succeed.
    pub fn retry_after(&self) -> Option<Duration> {
        self.retry_after
    }

    /// Status of the HTTP response the provider failed with. `None` when no
    /// response came, as when the request could not be sent or signed.
    pub fn http_status(&self) -> Option<u16> {
        self.http_status
    }

    pub fn is_retryable(&self) -> bool {
        self.retryability == Retryability::Retryable
    }

    /// Whether this is an [`Self::empty_response`].
    pub fn is_empty_response(&self) -> bool {
        self.empty_response
    }

    /// The provider's content filter stopped the turn before it returned a usable answer.
    pub fn is_content_filtered(&self) -> bool {
        self.content_filtered
    }

    pub fn interrupted(message: impl Into<String>) -> Self {
        Self::new(
            ProviderErrorKind::Interrupted,
            message,
            Retryability::Permanent,
        )
    }
}

impl fmt::Debug for ProviderError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderError")
            .field("kind", &self.kind)
            .field("message", &self.message)
            .field("retryability", &self.retryability)
            .field("diagnostic_available", &self.diagnostic.is_some())
            .field("retry_after", &self.retry_after)
            .field("http_status", &self.http_status)
            .field("empty_response", &self.empty_response)
            .field("content_filtered", &self.content_filtered)
            .finish()
    }
}

impl fmt::Display for ProviderError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "provider failed: {}", self.message)
    }
}

impl std::error::Error for ProviderError {}

/// Formats a provider wait hint for user-facing text (`12s`, `5m`, `1h 30m`).
pub fn format_retry_after(delay: Duration) -> String {
    let secs = delay.as_secs();
    if secs == 0 {
        return if delay.is_zero() {
            "now".into()
        } else {
            "1s".into()
        };
    }
    if secs < 60 {
        return format!("{secs}s");
    }
    let minutes = secs / 60;
    let rem_secs = secs % 60;
    if minutes < 60 {
        return if rem_secs == 0 {
            format!("{minutes}m")
        } else {
            format!("{minutes}m {rem_secs}s")
        };
    }
    let hours = minutes / 60;
    let rem_minutes = minutes % 60;
    if rem_minutes == 0 {
        format!("{hours}h")
    } else {
        format!("{hours}h {rem_minutes}m")
    }
}

#[cfg(test)]
#[path = "error_tests.rs"]
mod tests;
