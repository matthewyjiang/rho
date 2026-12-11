//! Persistent reasoning on OpenAI Responses (beta). The wire duration is
//! repeated, not renewed: only the original turn owns the clock.

use std::time::{Duration, SystemTime};

use chrono::DateTime;
use rho_sdk::provider::{
    ModelRequestOptions, PersistentReasoningDeadline, PersistentReasoningTurn,
};
use serde_json::{json, Value};

use crate::model::{ModelError, ModelEvent, ModelIdentity, ProviderReportedErrorKind};
use crate::protocol::openai_responses::{
    COMPACTION_OUTPUT_ITEM_KIND, REASONING_DEADLINE_EXCEEDED, REASONING_DEADLINE_ITEM,
};

/// Check the effective provider's identity after routing and auth resolution,
/// not the requested model alias. Codex support is experimental and unverified.
pub fn supports_persistent_reasoning(identity: &ModelIdentity) -> bool {
    identity.api == super::codex_request::RESPONSES_API
        && matches!(identity.provider.as_str(), "openai" | "openai-codex")
        && identity.model == "gpt-6.3-astra"
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TurnReasoning {
    Effort,
    Persistent(PersistentReasoningDeadline),
}

impl TurnReasoning {
    pub(super) fn for_request(
        identity: &ModelIdentity,
        options: &ModelRequestOptions,
    ) -> Result<Self, ModelError> {
        let Some(deadline) = options.persistent_reasoning() else {
            return Ok(Self::Effort);
        };
        if !supports_persistent_reasoning(identity) {
            return Err(ModelError::InvalidResponse(
                "persistent reasoning requires OpenAI or Codex GPT-6.3 Astra".into(),
            ));
        }
        check_deadline(deadline)?;
        Ok(Self::Persistent(deadline))
    }

    pub(super) fn deadline(self) -> Option<PersistentReasoningDeadline> {
        match self {
            Self::Effort => None,
            Self::Persistent(deadline) => Some(deadline),
        }
    }

    // The enclosing absolute timer also covers busy streams and HTTP setup.
    pub(super) fn stream_idle_timeout(self) -> Duration {
        match self {
            Self::Effort => crate::provider_backend::stream_timeout::STREAM_IDLE_TIMEOUT,
            Self::Persistent(deadline) => deadline.remaining(),
        }
    }
}

// NEXT_MAJOR(rho-providers): add a typed reasoning-deadline error to ModelError.
pub(super) fn expired() -> ModelError {
    ModelError::ProviderReported {
        kind: ProviderReportedErrorKind::Timeout,
        error_type: REASONING_DEADLINE_EXCEEDED.into(),
        message: "persistent reasoning deadline reached; send a message to continue".into(),
    }
}

pub(super) fn check_deadline(deadline: PersistentReasoningDeadline) -> Result<(), ModelError> {
    if deadline.remaining().is_zero() {
        Err(expired())
    } else {
        Ok(())
    }
}

pub(super) fn observe(
    turn: &PersistentReasoningTurn,
    event: &ModelEvent,
) -> Result<(), ModelError> {
    if let ModelEvent::ProviderContext { kind, data, .. } = event {
        if kind == COMPACTION_OUTPUT_ITEM_KIND && data["type"] == REASONING_DEADLINE_ITEM {
            let cutoff = data["deadline"]
                .as_str()
                .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
                .map(SystemTime::from)
                .unwrap_or(SystemTime::UNIX_EPOCH);
            turn.shorten_to(cutoff);
        }
    }
    check_deadline(turn.deadline())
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
