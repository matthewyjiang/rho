use agent_client_protocol::v1::schema::SessionConfigOption;
use pretty_assertions::assert_eq;
use serde_json::{json, Value};

use super::*;
use crate::{acp_runtime::person::Attendance, permission::PermissionMode};

const SESSION: &str = "sess-ours";

fn fence(mode: PermissionMode) -> KiroFence {
    KiroFence::new(mode, Attendance::Attended).expect("a mode Kiro takes")
}

/// Kiro's options with each `(id, current value)` given.
fn options(current: &[(&str, &str)]) -> Vec<SessionConfigOption> {
    current
        .iter()
        .map(|(id, value)| {
            serde_json::from_value(json!({
                "id": id, "name": id, "type": "select", "currentValue": value,
                "options": [{"value": value, "name": value}],
            }))
            .expect("a select option")
        })
        .collect()
}

fn tags(session: &str, tags: &[&str]) -> (&'static str, Value) {
    let tags: Vec<_> = tags
        .iter()
        .map(|tag| json!({"source": "builtin", "tag": tag}))
        .collect();
    (TOOLS_CHANGED, json!({"sessionId": session, "tags": tags}))
}

fn not_found(session: &str, agent: &str) -> (&'static str, Value) {
    (
        AGENT_NOT_FOUND,
        json!({"sessionId": session, "requestedAgent": agent, "fallbackAgent": "vibe"}),
    )
}

// Covers: a run is fenced only while Kiro says its session is on rho's agent
// with autopilot as the mode has it, knows that agent, and gives a run in
// Plan no tool that changes anything; what it says of another session or
// another agent, or said before its latest word, does not count.
// Owner: Kiro runtime
#[test]
fn a_run_is_fenced_only_as_kiro_last_says_its_own_session_is() {
    use PermissionMode::{Bypass, Plan, Supervised};
    let ours = [("mode", AGENT_ID), ("autopilot", "off")];
    let reading = ["read", "web"];
    let all = ["read", "write", "shell", "web"];
    let cases = [
        (
            "on rho's agent",
            Plan,
            &ours[..],
            vec![tags(SESSION, &reading)],
            true,
        ),
        ("no autopilot offered", Plan, &ours[..1], vec![], true),
        (
            "every tool, asked for",
            Supervised,
            &ours[..],
            vec![tags(SESSION, &all)],
            true,
        ),
        ("no word of the agent", Plan, &ours[1..], vec![], false),
        ("fell back", Plan, &[("mode", "vibe")], vec![], false),
        (
            "fell back in Bypass",
            Bypass,
            &[("mode", "vibe")],
            vec![],
            false,
        ),
        (
            "autopilot on",
            Supervised,
            &[("mode", AGENT_ID), ("autopilot", "on")],
            vec![],
            false,
        ),
        ("autopilot off in Bypass", Bypass, &ours[..], vec![], false),
        (
            "agent unknown",
            Supervised,
            &ours[..],
            vec![not_found(SESSION, AGENT_ID)],
            false,
        ),
        (
            "a person's agent unknown",
            Plan,
            &ours[..],
            vec![not_found(SESSION, "mine")],
            true,
        ),
        (
            "another session's agent",
            Plan,
            &ours[..],
            vec![not_found("other", AGENT_ID)],
            true,
        ),
        (
            "a shell in Plan",
            Plan,
            &ours[..],
            vec![tags(SESSION, &["read", "shell"])],
            false,
        ),
        (
            "another session's tools",
            Plan,
            &ours[..],
            vec![tags("other", &all)],
            true,
        ),
        (
            "the tools of the agent before",
            Plan,
            &ours[..],
            vec![tags(SESSION, &all), tags(SESSION, &reading)],
            true,
        ),
    ];
    let checked: Vec<_> = cases
        .iter()
        .map(|(name, mode, current, heard, _)| {
            let mut watch = FenceWatch::default();
            for (method, params) in heard {
                watch.hear(method, params);
            }
            let checked = watch.check(fence(*mode), SESSION, &options(current));
            (*name, checked.is_ok())
        })
        .collect();
    let expected: Vec<_> = cases.iter().map(|case| (case.0, case.4)).collect();
    assert_eq!(checked, expected);
}
