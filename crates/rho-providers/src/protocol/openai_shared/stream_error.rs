//! Error events shared by Chat Completions and Responses.
use crate::model::ProviderReportedErrorKind;
use serde_json::Value;

/// Providers may put the code and message on the event or under `error`.
/// The outer `type` names the event itself, not the error.
pub(super) fn error_fields(event: &Value, fallback: (&str, &str)) -> (String, String) {
    let error = &event["error"];
    let code = [&error["code"], &event["code"]]
        .into_iter()
        .find_map(|code| match code {
            Value::String(text) if !text.is_empty() => Some(text.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        });
    // A 503 is actionable even with an unfamiliar type. A generic 400 is less
    // useful than llama.cpp's `exceed_context_size_error` alongside it.
    let kind = error["type"].as_str().filter(|s| !s.is_empty());
    let code = match (code, kind) {
        _ if crate::protocol::reports_insufficient_quota(event) => {
            crate::protocol::INSUFFICIENT_QUOTA.to_owned()
        }
        (Some(code), Some(kind)) if code == "400" => kind.to_owned(),
        (Some(code), _) => code,
        (None, kind) => kind.unwrap_or(fallback.0).to_owned(),
    };
    let message = error["message"]
        .as_str()
        .or_else(|| error.as_str())
        .or_else(|| event["message"].as_str())
        .unwrap_or(fallback.1);
    (code, message.to_owned())
}

pub(super) fn provider_reported_kind(error_type: &str) -> ProviderReportedErrorKind {
    match error_type {
        "rate_limit_exceeded" | "rate_limit_error" | "429" => ProviderReportedErrorKind::RateLimit,
        "timeout" | "request_timeout" | "408" | "504" => ProviderReportedErrorKind::Timeout,
        "server_error"
        | "api_error"
        | "service_unavailable"
        | "stream_error"
        | "websocket_error"
        | "server_is_overloaded" => ProviderReportedErrorKind::Unavailable,
        code if matches!(code.parse::<u16>(), Ok(500..=599)) => {
            ProviderReportedErrorKind::Unavailable
        }
        _ => ProviderReportedErrorKind::InvalidResponse,
    }
}
