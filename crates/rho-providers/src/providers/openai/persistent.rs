//! Persistent reasoning on OpenAI Responses (beta). The wire duration is
//! repeated, not renewed: only the original turn owns the clock.

use crate::model::ModelIdentity;
use rho_sdk::provider::{ModelRequestOptions, PersistentReasoningTurn};
use serde_json::{json, Value};

/// Check the effective provider's identity after routing and auth resolution,
/// not the requested model alias. Codex support is experimental and unverified.
pub fn supports_persistent_reasoning(identity: &ModelIdentity) -> bool {
    identity.api == super::codex_request::RESPONSES_API
        && matches!(identity.provider.as_str(), "openai" | "openai-codex")
        && identity.model == "gpt-6.3-astra"
}

/// The live handle receives deadline changes during streaming.
#[derive(Clone, Copy)]
pub(super) struct StreamOptions<'a> {
    pub(super) request: ModelRequestOptions,
    pub(super) turn: Option<&'a PersistentReasoningTurn>,
}

/// OpenAI accepts only `24h` and rejects effort alongside it.
pub(super) fn reasoning_param(summary: Option<&str>) -> Value {
    let mut reasoning = json!({ "experimental": { "persistent": { "deadline": "24h" } } });
    if let Some(summary) = summary.filter(|value| !value.eq_ignore_ascii_case("none")) {
        reasoning["summary"] = json!(summary);
    }
    reasoning
}

#[cfg(test)]
#[path = "persistent_tests.rs"]
mod tests;
