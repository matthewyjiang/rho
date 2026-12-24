//! What the end of a Responses stream means: the kind of a provider's error,
//! and a `response.incomplete` by its reason.
use rho_sdk::model::ModelStopReason;
use serde_json::Value;

use crate::model::{ModelError, ProviderReportedErrorKind};

/// `error_type` of an answer the provider ended early.
pub(crate) const RESPONSE_INCOMPLETE: &str = "response_incomplete";

const CONTENT_FILTER: &str = "content_filter";
const MAX_OUTPUT_TOKENS: &str = "max_output_tokens";
/// Stands in for a reason the provider did not give.
pub(super) const UNKNOWN_REASON: &str = "unknown";
const REASON_PREFIX: &str = "incomplete response returned, reason: ";

/// Map an OpenAI Responses error code/type to the retryability-kind surface.
///
/// The Anthropic transport has its own error-code vocabulary and its own
/// mapper: `anthropic_error_kind` in `protocol/anthropic_messages/stream.rs`.
/// Keep the two in sync in spirit (rate limit / unavailable / timeout are
/// retryable, everything else is permanent) but do not merge them; the code
/// strings differ per provider.
pub(super) fn provider_reported_kind(error_type: &str) -> ProviderReportedErrorKind {
    match error_type {
        "rate_limit_exceeded" => ProviderReportedErrorKind::RateLimit,
        "server_error" | "service_unavailable" | "websocket_error" | "server_is_overloaded" => {
            ProviderReportedErrorKind::Unavailable
        }
        "timeout" | "request_timeout" => ProviderReportedErrorKind::Timeout,
        _ => ProviderReportedErrorKind::InvalidResponse,
    }
}

pub(super) fn incomplete_reason(value: &Value) -> Option<&str> {
    value["response"]["incomplete_details"]["reason"].as_str()
}

pub(super) fn is_steered_incomplete(value: &Value) -> bool {
    value["type"] == "response.incomplete" && incomplete_reason(value) == Some("steered")
}

/// The stop to report for a `response.incomplete` that ends the turn with the
/// answer so far, as `content_filter` and `length` do in Chat Completions, and
/// the provider's name for it.
pub(super) fn early_stop(value: &Value) -> Option<(ModelStopReason, &str)> {
    if value["type"] != "response.incomplete" {
        return None;
    }
    let reason = incomplete_reason(value)?;
    let stop = match reason {
        CONTENT_FILTER => ModelStopReason::Refusal,
        MAX_OUTPUT_TOKENS => ModelStopReason::MaxTokens,
        _ => return None,
    };
    Some((stop, reason))
}

/// Whether the response ended before the model finished `item`. A tool call
/// cut off like that must not run, and no such item is sent back.
pub(super) fn is_cut_off(item: &Value) -> bool {
    item["status"] == "incomplete"
}

/// `(error_type, message)` of an answer that ended early for `reason`.
pub(super) fn incomplete_failure(reason: &str) -> (String, String) {
    (
        RESPONSE_INCOMPLETE.to_owned(),
        format!("{REASON_PREFIX}{reason}"),
    )
}

pub(super) fn incomplete_error(reason: &str) -> ModelError {
    let (error_type, message) = incomplete_failure(reason);
    ModelError::ProviderReported {
        kind: ProviderReportedErrorKind::InvalidResponse,
        error_type,
        message,
    }
}

/// What a person reads for a [`RESPONSE_INCOMPLETE`] error with `message`.
/// Names a reason only when it looks like one, since provider text may hold
/// private content.
pub(crate) fn public_incomplete_message(message: &str) -> String {
    let is_name = |reason: &&str| {
        (1..=64).contains(&reason.len())
            && reason
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    };
    match message.strip_prefix(REASON_PREFIX).filter(is_name) {
        Some(CONTENT_FILTER) => "the provider's content filter stopped the answer".into(),
        Some(MAX_OUTPUT_TOKENS) => {
            "the answer was cut off at the provider's output token limit".into()
        }
        Some(UNKNOWN_REASON) | None => {
            "the provider ended the answer early without a known reason".into()
        }
        Some(reason) => format!("the provider ended the answer early: {reason}"),
    }
}
