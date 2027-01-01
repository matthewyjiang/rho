//! Error events shared by Chat Completions and Responses.
use crate::model::ProviderReportedErrorKind;
use serde_json::Value;

/// Providers may put the code and message on the event or under `error`.
/// The outer `type` names the event itself, not the error.
pub(super) fn error_fields(event: &Value, fallback: (&str, &str)) -> (String, String) {
    let error = &event["error"];
    let code = [&error["code"], &error["type"], &event["code"]]
        .into_iter()
        .filter_map(Value::as_str)
        .find(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| error["code"].as_u64().map(|n| n.to_string()))
        .unwrap_or_else(|| fallback.0.to_owned());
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
        | "websocket_error"
        | "server_is_overloaded" => ProviderReportedErrorKind::Unavailable,
        code if matches!(code.parse::<u16>(), Ok(500..=599)) => {
            ProviderReportedErrorKind::Unavailable
        }
        _ => ProviderReportedErrorKind::InvalidResponse,
    }
}
