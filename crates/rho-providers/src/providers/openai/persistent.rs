//! Persistent reasoning on OpenAI Responses (beta), for GPT-6.3 Astra.
//!
//! A persistent turn swaps `reasoning.effort` for a server deadline: the model
//! keeps working, checking the hosted `clock` tool, until it answers or the
//! deadline passes. The server reports the deadline in `reasoning_deadline`
//! output items. Those and the other timing items replay verbatim with the
//! turn's native items (`codex_sse` keeps them), because a storeless request
//! must send them back.
//!
//! OpenAI documents the API-key Responses API
//! (<https://developers.openai.com/api/docs/guides/persistent-reasoning>). The
//! ChatGPT desktop app offers it through the Codex sign-in backend, but Rho
//! has not verified this request shape on that endpoint.

use std::time::Duration;

use chrono::{DateTime, Utc};
use rho_sdk::provider::ModelRequestOptions;
use serde_json::{json, Value};

use crate::model::{Message, ModelError, ModelIdentity, ProviderReportedErrorKind};
use crate::protocol::openai_responses::COMPACTION_OUTPUT_ITEM_KIND;

use super::configuration_update::{assistant_context, is_assistant_turn};

/// Returns whether `model` on `provider` takes persistent reasoning.
///
/// OpenAI documents it only for `gpt-6.3-astra`.
pub fn supports_persistent_reasoning(provider: &str, model: &str) -> bool {
    matches!(provider, "openai" | "openai-codex") && model == "gpt-6.3-astra"
}

/// The only deadline OpenAI accepts.
const DEADLINE: &str = "24h";

/// Output item carrying the deadline in force (`reason`: `activated`,
/// `turn_start`, or `updated`).
const REASONING_DEADLINE_ITEM: &str = "reasoning_deadline";

/// Stream idle limit for persistent turns, in place of the 120 s
/// `STREAM_IDLE_TIMEOUT` other turns use.
///
/// A placeholder, not a measurement. While Codex is "Resting" between checks
/// it uses no tokens, and nothing documents how long the stream stays silent
/// then. OpenAI's long-running-work page shows a whole Persistent run of about
/// 25 minutes, so one silence longer than 30 minutes exceeds any documented
/// run. Replace it once a probe measures Resting silences.
pub(super) const PERSISTENT_STREAM_IDLE_LIMIT: Duration = Duration::from_secs(30 * 60);

/// `error_type` of the error a persistent turn fails with when it hits
/// [`PERSISTENT_STREAM_IDLE_LIMIT`].
pub(super) const PERSISTENT_IDLE_LIMIT_ERROR: &str = "persistent_stream_idle_limit";

/// How one Responses turn carries its reasoning.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TurnReasoning {
    /// `reasoning.effort` from the session's reasoning level.
    Effort,
    /// A persistent deadline; the request sends no effort.
    Persistent,
}

impl TurnReasoning {
    /// Persistent when the host asked for it and the model takes it;
    /// otherwise the request keeps its effort, as fast mode does for models
    /// without a priority tier.
    pub(super) fn for_request(provider: &str, model: &str, options: &ModelRequestOptions) -> Self {
        if options.persistent_reasoning() && supports_persistent_reasoning(provider, model) {
            Self::Persistent
        } else {
            Self::Effort
        }
    }

    pub(super) fn stream_idle_timeout(self) -> Duration {
        match self {
            Self::Effort => crate::provider_backend::stream_timeout::STREAM_IDLE_TIMEOUT,
            Self::Persistent => PERSISTENT_STREAM_IDLE_LIMIT,
        }
    }

    /// Names [`PERSISTENT_STREAM_IDLE_LIMIT`] in a persistent turn's idle
    /// timeout, so the person sees which limit stopped the turn.
    pub(super) fn name_idle_timeout(self, error: ModelError) -> ModelError {
        match (self, error) {
            (Self::Persistent, ModelError::StreamIdleTimeout { timeout }) => {
                ModelError::ProviderReported {
                    kind: ProviderReportedErrorKind::Timeout,
                    error_type: PERSISTENT_IDLE_LIMIT_ERROR.into(),
                    message: format!(
                        "the stream sent nothing for {} minutes, Rho's idle limit for \
                         persistent reasoning turns (PERSISTENT_STREAM_IDLE_LIMIT); the \
                         limit is a placeholder until Resting silences are measured",
                        timeout.as_secs() / 60
                    ),
                }
            }
            (_, error) => error,
        }
    }
}

/// `reasoning` for a persistent turn. OpenAI rejects `effort` alongside the
/// deadline; the summary setting is independent of both.
pub(super) fn reasoning_param(summary: Option<&str>) -> Value {
    let mut reasoning = json!({ "experimental": { "persistent": { "deadline": DEADLINE } } });
    if let Some(summary) = summary.filter(|value| !value.eq_ignore_ascii_case("none")) {
        reasoning["summary"] = json!(summary);
    }
    reasoning
}

/// The hosted clock a persistent turn checks; every request repeats it.
pub(super) fn clock_tool() -> Value {
    json!({ "type": "clock" })
}

/// The input item that renews the deadline for this request, if one is due.
///
/// A tool result returned after the deadline gets HTTP 400 unless the same
/// input ends with a renewal. A new user turn renews on its own
/// (`turn_start`), so only a trailing segment that continues a turn with tool
/// results needs one.
pub(super) fn renewal_item(
    messages: &[Message],
    identity: &ModelIdentity,
    now: DateTime<Utc>,
) -> Option<Value> {
    let trailing_start = messages
        .iter()
        .rposition(is_assistant_turn)
        .map_or(0, |index| index + 1);
    let continues_turn = messages[trailing_start..]
        .iter()
        .any(|message| matches!(message, Message::ToolResult(_)));
    let expired = latest_deadline(messages, identity).is_some_and(|deadline| deadline <= now);
    (continues_turn && expired).then(|| {
        json!({
            "type": "configuration_update",
            "reasoning": { "experimental": { "persistent": { "deadline": DEADLINE } } },
        })
    })
}

/// The latest deadline the server reported to `identity` in this history.
/// Deadlines only move forward, so the latest one is in force.
fn latest_deadline(messages: &[Message], identity: &ModelIdentity) -> Option<DateTime<Utc>> {
    messages
        .iter()
        .filter_map(assistant_context)
        .flatten()
        .filter(|block| block.kind == COMPACTION_OUTPUT_ITEM_KIND && block.identity == *identity)
        .filter(|block| {
            block.data.get("type").and_then(Value::as_str) == Some(REASONING_DEADLINE_ITEM)
        })
        .filter_map(|block| block.data.get("deadline").and_then(Value::as_str))
        .filter_map(|deadline| DateTime::parse_from_rfc3339(deadline).ok())
        .map(|deadline| deadline.with_timezone(&Utc))
        .max()
}

#[cfg(test)]
#[path = "persistent_tests.rs"]
mod tests;
