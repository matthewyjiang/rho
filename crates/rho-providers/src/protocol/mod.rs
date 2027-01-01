//! Wire protocols implemented by model providers.
//!
//! Protocol modules translate Rho's canonical model request and response types
//! to API-specific wire shapes. They do not own credentials, endpoint selection,
//! retry policy, or provider registration.

mod aborted_replay;
pub(crate) mod anthropic_messages;
mod cost;
pub(crate) mod gemini_generate_content;
mod late_tool_results;
pub(crate) mod openai_chat;
pub(crate) mod openai_responses;
mod openai_shared;
pub(crate) mod shared_content;
mod tool_images;

pub(crate) const INSUFFICIENT_QUOTA: &str = "insufficient_quota";

/// Match only a provider's explicit code or type, never text in the message.
pub(crate) fn reports_insufficient_quota(event: &serde_json::Value) -> bool {
    [&event["error"], event]
        .into_iter()
        .any(|error| error["code"] == INSUFFICIENT_QUOTA || error["type"] == INSUFFICIENT_QUOTA)
}
