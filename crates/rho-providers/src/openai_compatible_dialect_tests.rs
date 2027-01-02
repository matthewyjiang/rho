use pretty_assertions::assert_eq;

use super::*;
use crate::protocol::openai_chat::ChatToolCallPolicy;

// Covers: custom hosts and Qwen must keep accepting omitted tool-call ids
// Owner: openai-compatible dialect
#[test]
fn chat_tool_call_policy_opts_unknown_hosts_into_lenient() {
    assert_eq!(
        OpenAiCompatibleDialect::Custom.chat_tool_call_policy(),
        ChatToolCallPolicy::Lenient
    );
    assert_eq!(
        builtin_dialect("qwen-token-plan").chat_tool_call_policy(),
        ChatToolCallPolicy::Lenient
    );
    assert_eq!(
        OpenAiCompatibleDialect::Standard.chat_tool_call_policy(),
        ChatToolCallPolicy::Strict
    );
}
