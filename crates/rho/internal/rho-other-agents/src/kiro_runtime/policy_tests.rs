use agent_client_protocol::v1::schema::{ToolCall, ToolCallUpdate, ToolCallUpdateFields};
use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;

fn policy() -> KiroAcpPolicy {
    KiroAcpPolicy::new(
        /*model*/ None,
        PermissionMode::Plan,
        Attendance::Unattended,
        "/work".into(),
        PromptPolicy::Extend(String::new()),
    )
}

fn meta(kiro: Value) -> Meta {
    json!({ "kiro": kiro }).as_object().cloned().unwrap()
}

// Covers: an ask is for one of rho's tools only when Kiro itself says its
// server is rho's: a title that reads like one, as a command could have, or a
// server whose name only starts like rho's, is not; the tool's name comes
// from the ask, and for a card from the call's title.
// Owner: Kiro policy (how it names rho's tools); approving them is the
// shared deciders'.
#[test]
fn only_a_tool_kiro_says_is_rhos_is_rhos() {
    let policy = policy();
    let ask = |title: &str, kiro: Value| {
        let call = ToolCallUpdate::new("call", ToolCallUpdateFields::new().title(title));
        let ask = RequestPermissionRequest::new("s", call, vec![]).meta(meta(kiro));
        policy.agent_tool((&ask).into()).map(str::to_owned)
    };
    let identity = |server: &str| json!({"mcpTool": {"identity": {"serverName": server, "toolName": "agent"}}});
    let card = |title: &str, server: &str| {
        let call = ToolCall::new("call", title)
            .kind(ToolKind::Other)
            .meta(meta(json!({"serverName": server})));
        policy.agent_tool((&call).into()).map(str::to_owned)
    };
    assert_eq!(
        [
            ask("@rho/agent", identity("rho")),
            ask("@rho/agent", identity("rho-other")),
            ask("@rho/agent", json!({"toolId": "run_command"})),
            card("@rho/agent", "rho"),
            card("@other/agent", "other"),
            card("@rho/agent", "other"),
        ],
        [
            Some("agent".into()),
            None,
            None,
            Some("agent".into()),
            None,
            None
        ]
    );
}
